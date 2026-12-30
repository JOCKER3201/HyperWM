// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The D-Bus types are zbus's: `OwnedValue` for a variant and `OwnedObjectPath` for an object path; the helpers below wrap a value in a variant and read one back.

use std::collections::HashMap;

use zbus::fdo;
use zbus::zvariant::{OwnedValue, Value};

/// A D-Bus dictionary of variants (`a{sv}`).
pub type VariantMap = HashMap<String, OwnedValue>;

/// The reply of a portal request (`ua{sv}`): the response code and the
/// results.
pub type DbUasv = (u32, VariantMap);

/// The object every portal interface lives on.
pub const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";

/// The errors the portals return: `org.freedesktop.portal.Error.Failed` and
/// the generic D-Bus errors.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
pub enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    /// The call failed (`org.freedesktop.portal.Error.Failed`).
    Failed(String),
}

impl From<fdo::Error> for PortalError {
    fn from(e: fdo::Error) -> Self {
        PortalError::ZBus(zbus::Error::FDO(Box::new(e)))
    }
}

/// Registers `iface` on the portal object.
pub fn register_portal_interface<I: zbus::object_server::Interface>(iface: I) -> bool {
    let pm = crate::core::portal_manager::G_PORTAL_MANAGER.pin();
    let Some(conn) = pm.get_connection() else {
        return false;
    };
    match conn.object_server().at(OBJECT_PATH, iface) {
        Ok(added) => added,
        Err(e) => {
            crate::log!(Err, "[core] Couldn't register {} ({})", I::name(), e);
            false
        }
    }
}

/// Unregisters `I` from the portal object.
pub fn unregister_portal_interface<I: zbus::object_server::Interface>() {
    if let Some(pm) = crate::core::portal_manager::G_PORTAL_MANAGER.try_pin_if_alive()
        && let Some(conn) = pm.get_connection()
    {
        let _ = conn.object_server().remove::<I, _>(OBJECT_PATH);
    }
}

/// Emits `member` of `interface` on the portal object.
pub fn emit_portal_signal<B>(interface: &str, member: &str, body: &B)
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    emit_signal(OBJECT_PATH, interface, member, body);
}

/// Emits a signal on any of the portal's objects.
pub fn emit_signal<B>(path: &str, interface: &str, member: &str, body: &B)
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let pm = crate::core::portal_manager::G_PORTAL_MANAGER.pin();
    let Some(conn) = pm.get_connection() else {
        return;
    };
    if let Err(e) = conn.emit_signal(None::<()>, path, interface, member, body) {
        crate::log!(Err, "[core] Couldn't emit {}.{} ({})", interface, member, e);
    }
}

/// Wraps a value in a D-Bus variant.
pub fn variant<'a>(value: impl Into<Value<'a>>) -> OwnedValue {
    value
        .into()
        .try_to_owned()
        .expect("a variant without file descriptors")
}

/// The value of a variant as `T`, or an invalid-arguments error when the
/// types do not match.
pub fn get<T>(value: &OwnedValue) -> fdo::Result<T>
where
    T: TryFrom<Value<'static>>,
    <T as TryFrom<Value<'static>>>::Error: std::fmt::Display,
{
    let owned = value
        .try_clone()
        .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?;
    T::try_from(Value::from(owned)).map_err(|e| fdo::Error::InvalidArgs(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_round_trip() {
        let v = variant(7u32);
        assert_eq!(get::<u32>(&v).unwrap(), 7);
        assert!(get::<String>(&v).is_err());
        let s = variant("text");
        assert_eq!(get::<String>(&s).unwrap(), "text");
        let geo = variant((1u32, 2u32, 3u32, 4u32));
        assert_eq!(get::<(u32, u32, u32, u32)>(&geo).unwrap(), (1, 2, 3, 4));
    }
}
