// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/managers/token_manager.rs. Expected values come from the
// token manager's rules and from libuuid's `uuid_generate_random` (RFC 4122
// version 4 UUIDs), whose output is formatted as 8-4-4-4-12 lowercase hex digits.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

use std::any::Any;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager, UuidToken};
use hyperwm_utils::memory::{Sp, make_shared, make_unique};

fn data(v: u32) -> Rc<dyn Any> {
    Rc::new(v)
}

fn value_of(token: &Sp<UuidToken>) -> u32 {
    *token.data.get().downcast_ref::<u32>().expect("a u32 token")
}

#[test]
fn uuids_are_random_version_4_in_the_8_4_4_4_12_format() {
    let mgr = TokenManager::default();
    let mut seen = HashSet::new();
    for _ in 0..64 {
        let uuid = mgr.get_random_uuid();
        assert_eq!(uuid.len(), 36, "{uuid}");
        for (i, c) in uuid.chars().enumerate() {
            if [8, 13, 18, 23].contains(&i) {
                assert_eq!(c, '-', "{uuid}");
            } else {
                assert!(c.is_ascii_hexdigit() && !c.is_ascii_uppercase(), "{uuid}");
            }
        }
        // uuid_generate_random: version 4, RFC 4122 variant
        assert_eq!(&uuid[14..15], "4", "{uuid}");
        assert!("89ab".contains(&uuid[19..20]), "{uuid}");
        assert!(seen.insert(uuid));
    }
}

#[test]
fn a_registered_token_is_found_by_its_uuid() {
    let mgr = TokenManager::default();
    let first = mgr.register_new_token(data(7), Duration::from_secs(60));
    let second = mgr.register_new_token(data(9), Duration::from_secs(60));
    assert_ne!(first, second);

    let token = mgr.get_token(&first);
    assert!(token.valid());
    assert_eq!(token.get_uuid(), first);
    assert_eq!(value_of(&token), 7);
    assert_eq!(value_of(&mgr.get_token(&second)), 9);

    // the same token each time
    assert!(mgr.get_token(&first) == token);
    // the data can be replaced (window rewrites a persistent token's data)
    token.data.set(data(8));
    assert_eq!(value_of(&mgr.get_token(&first)), 8);

    // an unknown uuid
    assert!(
        mgr.get_token("00000000-0000-4000-8000-000000000000")
            .is_null()
    );
    assert!(mgr.get_token("").is_null());
}

#[test]
fn expired_tokens_are_dropped_on_lookup() {
    let mgr = TokenManager::default();
    let short = mgr.register_new_token(data(1), Duration::from_millis(1));
    let long = mgr.register_new_token(data(2), Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(20));

    // get_token cleans every expired token up first
    assert!(mgr.get_token(&short).is_null());
    assert!(mgr.get_token(&long).valid());

    // a token already handed out survives its removal from the manager
    let held = mgr.register_new_token(data(3), Duration::from_millis(1));
    let token = mgr.get_token(&held);
    assert!(token.valid());
    std::thread::sleep(Duration::from_millis(20));
    let _ = mgr.get_token(&long);
    assert!(mgr.get_token(&held).is_null());
    assert_eq!(value_of(&token), 3);
}

#[test]
fn remove_token_forgets_it() {
    let mgr = TokenManager::default();
    let uuid = mgr.register_new_token(data(5), Duration::from_secs(60));
    let other = mgr.register_new_token(data(6), Duration::from_secs(60));
    let token = mgr.get_token(&uuid);

    mgr.remove_token(token.clone());
    assert!(mgr.get_token(&uuid).is_null());
    assert!(mgr.get_token(&other).valid());
    // again, and a null token: nothing happens
    mgr.remove_token(token);
    mgr.remove_token(Sp::null());
    assert!(mgr.get_token(&other).valid());

    // a token the manager never had (same uuid string as a live one is not possible: it is unique)
    let stranger = make_shared(UuidToken::new(
        "not-a-registered-uuid",
        data(0),
        Duration::from_secs(1),
    ));
    mgr.remove_token(stranger);
    assert!(mgr.get_token(&other).valid());
}

#[test]
fn the_global_token_manager() {
    G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
    let uuid = G_TOKEN_MANAGER
        .pin()
        .register_new_token(data(42), Duration::from_secs(60));
    assert_eq!(value_of(&G_TOKEN_MANAGER.pin().get_token(&uuid)), 42);
    G_TOKEN_MANAGER.reset();
    assert!(!G_TOKEN_MANAGER.valid());
}
