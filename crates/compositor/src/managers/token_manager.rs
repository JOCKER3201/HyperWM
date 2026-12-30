// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// Contract (architect of fleet Desktop): the types and public methods. The
// unit window wrote the bodies early (the window's initial workspace token
// reaches every method); session-managers checked and keep them.
//
// The token data is an `Rc<dyn Any>`.
// The uuid is 16 bytes of /dev/urandom formatted as a random UUID (no libuuid).

use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

use crate::helpers::time::time::{SteadyDur, SteadyTp, steady_now};

/// The uuid token.
pub struct UuidToken {
    /// The token data (a `Mut`: it is reassigned; changed by window, whose
    /// initial workspace token rewrites the data of a persistent token).
    pub data: Mut<Rc<dyn Any>>,
    uuid: String,
    expires_at: SteadyTp,
}

impl Object for UuidToken {}
hyperwm_utils::impl_castable!(UuidToken);

impl UuidToken {
    pub fn new(uuid: &str, data: Rc<dyn Any>, expires: SteadyDur) -> UuidToken {
        UuidToken {
            data: Mut::new(data),
            uuid: uuid.to_string(),
            expires_at: steady_now() + expires,
        }
    }

    /// The uuid.
    pub fn get_uuid(&self) -> String {
        self.uuid.clone()
    }
}

/// The token manager.
#[derive(Default)]
pub struct TokenManager {
    tokens: Mut<HashMap<String, Sp<UuidToken>>>,
}

impl Object for TokenManager {}
hyperwm_utils::impl_castable!(TokenManager);

impl TokenManager {
    pub fn register_new_token(&self, data: Rc<dyn Any>, expires: SteadyDur) -> String {
        let uuid = self.get_random_uuid();

        let token = make_shared(UuidToken::new(&uuid, data, expires));
        let old = self.tokens.borrow_mut().insert(uuid.clone(), token); // leaf
        drop(old);
        uuid
    }

    /// The random uuid.
    pub fn get_random_uuid(&self) -> String {
        loop {
            let mut uuid_ = [0u8; 16];
            if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
                use std::io::Read;
                let _ = f.read_exact(&mut uuid_);
            }
            // uuid_generate_random sets the version (4) and the variant (RFC 4122)
            uuid_[6] = (uuid_[6] & 0x0f) | 0x40;
            uuid_[8] = (uuid_[8] & 0x3f) | 0x80;
            let u = &uuid_;
            let uuid = format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                u[0],
                u[1],
                u[2],
                u[3],
                u[4],
                u[5],
                u[6],
                u[7],
                u[8],
                u[9],
                u[10],
                u[11],
                u[12],
                u[13],
                u[14],
                u[15]
            );
            if !self.tokens.borrow().contains_key(&uuid) {
                return uuid;
            }
        }
    }

    pub fn get_token(&self, uuid: &str) -> Sp<UuidToken> {
        // cleanup expired tokens
        let now = steady_now();
        let expired: Vec<Sp<UuidToken>> = {
            let mut tokens = self.tokens.borrow_mut(); // leaf
            let keys: Vec<String> = tokens
                .iter()
                .filter(|(_, t)| t.expires_at < now)
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| tokens.remove(k)).collect()
        };
        drop(expired);

        match self.tokens.borrow().get(uuid) {
            Some(token) => token.clone(),
            None => Sp::null(),
        }
    }

    pub fn remove_token(&self, token: Sp<UuidToken>) {
        if !token.valid() {
            return;
        }
        let old = self.tokens.borrow_mut().remove(&token.uuid); // leaf
        drop(old);
    }
}

global!(
    pub static G_TOKEN_MANAGER: TokenManager
);
