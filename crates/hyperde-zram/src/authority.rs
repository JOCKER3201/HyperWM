// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Who is calling and may they. The bus
// daemon tells who a unique name is (GetConnectionCredentials), polkit says
// whether that caller may do an action. Behind a trait so that tests answer
// for both.

//! The caller's identity and polkit.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::fdo;
use zbus::zvariant::Value;

/// Who is calling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Credentials {
    /// The caller's user.
    pub uid: u32,
    /// The caller's process, as the bus daemon knows it.
    pub pid: u32,
}

/// What the helper asks about a caller.
pub trait Authority: Send + Sync {
    /// The user and the process behind a unique bus name.
    fn credentials(&self, caller: &str) -> fdo::Result<Credentials>;

    /// Whether `caller` may do `action`; polkit may ask the user to
    /// authenticate first (and this call waits for the answer).
    fn is_authorized(&self, caller: &str, action: &str) -> fdo::Result<bool>;
}

/// The real thing, over a blocking connection to the system bus.
///
/// The connection must not be the one the helper serves on: a call made
/// from inside a method handler waits for its reply on a connection whose
/// executor is not the handler's.
pub struct BusAuthority {
    connection: Connection,
}

/// polkit's `AllowUserInteraction` flag of `CheckAuthorization`.
const ALLOW_USER_INTERACTION: u32 = 1;

impl BusAuthority {
    /// Asks over `connection`.
    pub fn new(connection: Connection) -> BusAuthority {
        BusAuthority { connection }
    }
}

impl Authority for BusAuthority {
    fn credentials(&self, caller: &str) -> fdo::Result<Credentials> {
        let bus = zbus::blocking::fdo::DBusProxy::new(&self.connection)
            .map_err(|e| fdo::Error::Failed(format!("the bus daemon: {e}")))?;
        let name = zbus::names::BusName::try_from(caller)
            .map_err(|e| fdo::Error::InvalidArgs(format!("the caller's name: {e}")))?;
        let credentials = bus
            .get_connection_credentials(name)
            .map_err(|e| fdo::Error::Failed(format!("the caller's credentials: {e}")))?;
        match (credentials.unix_user_id(), credentials.process_id()) {
            (Some(uid), Some(pid)) => Ok(Credentials { uid, pid }),
            _ => Err(fdo::Error::AccessDenied(
                "the bus daemon does not tell who the caller is".into(),
            )),
        }
    }

    fn is_authorized(&self, caller: &str, action: &str) -> fdo::Result<bool> {
        let subject_details: HashMap<&str, Value<'_>> =
            HashMap::from([("name", Value::from(caller))]);
        let subject = ("system-bus-name", subject_details);
        let details: HashMap<&str, &str> = HashMap::new();
        let reply = self
            .connection
            .call_method(
                Some("org.freedesktop.PolicyKit1"),
                "/org/freedesktop/PolicyKit1/Authority",
                Some("org.freedesktop.PolicyKit1.Authority"),
                "CheckAuthorization",
                &(subject, action, details, ALLOW_USER_INTERACTION, ""),
            )
            .map_err(|e| fdo::Error::Failed(format!("polkit: {e}")))?;
        let (authorized, _challenge, _details): (bool, bool, HashMap<String, String>) = reply
            .body()
            .deserialize()
            .map_err(|e| fdo::Error::Failed(format!("polkit's answer: {e}")))?;
        Ok(authorized)
    }
}
