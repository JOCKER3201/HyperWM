// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The `portal` section of `hyperde.lua`: the six values the portal read from
// its own configuration file before.

use hypertk_luaconf::value::Value;

/// The keys of the portal's old configuration file, with the Lua key each
/// became (booleans for the flags that were 0 and 1).
pub const PORTAL_CONF_KEYS: [(&str, &str); 6] = [
    (
        "general:toplevel_dynamic_bind",
        "portal.toplevel_dynamic_bind",
    ),
    ("screencopy:max_fps", "portal.screencopy.max_fps"),
    (
        "screencopy:allow_token_by_default",
        "portal.screencopy.allow_token_by_default",
    ),
    (
        "screencopy:custom_picker_binary",
        "portal.screencopy.custom_picker_binary",
    ),
    ("screencopy:force_shm", "portal.screencopy.force_shm"),
    ("screencopy:cursor_mode", "portal.screencopy.cursor_mode"),
];

/// The portal's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalSettings {
    /// `portal.toplevel_dynamic_bind`.
    pub toplevel_dynamic_bind: bool,
    /// `portal.screencopy.max_fps`.
    pub max_fps: i64,
    /// `portal.screencopy.allow_token_by_default`.
    pub allow_token_by_default: bool,
    /// `portal.screencopy.custom_picker_binary`.
    pub custom_picker_binary: String,
    /// `portal.screencopy.force_shm`.
    pub force_shm: bool,
    /// `portal.screencopy.cursor_mode`.
    pub cursor_mode: i64,
}

impl Default for PortalSettings {
    fn default() -> PortalSettings {
        PortalSettings {
            toplevel_dynamic_bind: false,
            max_fps: 120,
            allow_token_by_default: false,
            custom_picker_binary: String::new(),
            force_shm: false,
            cursor_mode: 0,
        }
    }
}

impl PortalSettings {
    /// Reads the settings through `get` (an effective value by its dotted
    /// key); a missing or mistyped value keeps the default.
    pub fn from_values(get: &dyn Fn(&str) -> Option<Value>) -> PortalSettings {
        let mut settings = PortalSettings::default();
        let flag = |key: &str, slot: &mut bool| {
            if let Some(Value::Bool(b)) = get(key) {
                *slot = b;
            }
        };
        let number = |key: &str, slot: &mut i64| {
            if let Some(Value::Int(i)) = get(key) {
                *slot = i;
            }
        };
        flag(
            "portal.toplevel_dynamic_bind",
            &mut settings.toplevel_dynamic_bind,
        );
        number("portal.screencopy.max_fps", &mut settings.max_fps);
        flag(
            "portal.screencopy.allow_token_by_default",
            &mut settings.allow_token_by_default,
        );
        if let Some(Value::Str(binary)) = get("portal.screencopy.custom_picker_binary") {
            settings.custom_picker_binary = binary;
        }
        flag("portal.screencopy.force_shm", &mut settings.force_shm);
        number("portal.screencopy.cursor_mode", &mut settings.cursor_mode);
        settings
    }
}
