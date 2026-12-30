// Ported from libxkbcommon 1.13.2 (MIT):
//   include/xkbcommon/xkbcommon-names.h
// See LICENSES/libxkbcommon-MIT.txt.

//! Predefined names for common modifiers and LEDs.

pub const XKB_MOD_NAME_SHIFT: &str = "Shift";
pub const XKB_MOD_NAME_CAPS: &str = "Lock";
pub const XKB_MOD_NAME_CTRL: &str = "Control";
pub const XKB_MOD_NAME_MOD1: &str = "Mod1";
pub const XKB_MOD_NAME_MOD2: &str = "Mod2";
pub const XKB_MOD_NAME_MOD3: &str = "Mod3";
pub const XKB_MOD_NAME_MOD4: &str = "Mod4";
pub const XKB_MOD_NAME_MOD5: &str = "Mod5";

pub const XKB_VMOD_NAME_ALT: &str = "Alt";
pub const XKB_VMOD_NAME_HYPER: &str = "Hyper";
pub const XKB_VMOD_NAME_LEVEL3: &str = "LevelThree";
pub const XKB_VMOD_NAME_LEVEL5: &str = "LevelFive";
pub const XKB_VMOD_NAME_META: &str = "Meta";
pub const XKB_VMOD_NAME_NUM: &str = "NumLock";
pub const XKB_VMOD_NAME_SCROLL: &str = "ScrollLock";
pub const XKB_VMOD_NAME_SUPER: &str = "Super";

/// Deprecated alias of `XKB_MOD_NAME_MOD1`.
pub const XKB_MOD_NAME_ALT: &str = "Mod1";
/// Deprecated alias of `XKB_MOD_NAME_MOD4`.
pub const XKB_MOD_NAME_LOGO: &str = "Mod4";
/// Deprecated alias of `XKB_MOD_NAME_MOD2`.
pub const XKB_MOD_NAME_NUM: &str = "Mod2";

pub const XKB_LED_NAME_NUM: &str = "Num Lock";
pub const XKB_LED_NAME_CAPS: &str = "Caps Lock";
pub const XKB_LED_NAME_SCROLL: &str = "Scroll Lock";
pub const XKB_LED_NAME_COMPOSE: &str = "Compose";
pub const XKB_LED_NAME_KANA: &str = "Kana";
