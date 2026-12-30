// Ported from libxkbcommon 1.13.2 (MIT):
//   include/xkbcommon/xkbcommon.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: only the public types, enums, flags and constants live here; the
// PORT: functions are ported next to their implementation (context.rs, keymap.rs, state.rs, ...).
// PORT: C enums become integer type aliases with the upstream constant names, because
// PORT: upstream stores and compares raw values (e.g. log levels parsed from the environment).
// PORT: `struct xkb_context`/`xkb_keymap`/`xkb_state` refcounting becomes `Rc`
// PORT: (`*_ref` is `Rc::clone`, `*_unref` is `drop`).

//! Public API types of libxkbcommon (`xkbcommon.h`).

/// A number used to represent a physical key on a keyboard (`xkb_keycode_t`).
pub type Keycode = u32;

/// A number used to represent the symbols generated from a key (`xkb_keysym_t`).
pub type Keysym = u32;

/// Index of a keyboard layout (`xkb_layout_index_t`).
pub type LayoutIndex = u32;
/// A mask of layout indices (`xkb_layout_mask_t`).
pub type LayoutMask = u32;

/// Index of a shift level (`xkb_level_index_t`).
pub type LevelIndex = u32;

/// Index of a modifier (`xkb_mod_index_t`).
pub type ModIndex = u32;
/// A mask of modifier indices (`xkb_mod_mask_t`).
pub type ModMask = u32;

/// Index of a keyboard LED (`xkb_led_index_t`).
pub type LedIndex = u32;
/// A mask of LED indices (`xkb_led_mask_t`).
pub type LedMask = u32;

pub const XKB_KEYCODE_INVALID: Keycode = 0xffff_ffff;
pub const XKB_LAYOUT_INVALID: LayoutIndex = 0xffff_ffff;
pub const XKB_LEVEL_INVALID: LevelIndex = 0xffff_ffff;
pub const XKB_MOD_INVALID: ModIndex = 0xffff_ffff;
pub const XKB_LED_INVALID: LedIndex = 0xffff_ffff;

pub const XKB_KEYCODE_MAX: Keycode = 0xffff_ffff - 1;

/// Maximum keysym value.
pub const XKB_KEYSYM_MAX: Keysym = 0x1fff_ffff;

/// Test whether a value is a valid extended keycode (`xkb_keycode_is_legal_ext`).
#[inline]
pub const fn xkb_keycode_is_legal_ext(key: Keycode) -> bool {
    key <= XKB_KEYCODE_MAX
}

/// Test whether a value is a valid X11 keycode (`xkb_keycode_is_legal_x11`).
#[inline]
pub const fn xkb_keycode_is_legal_x11(key: Keycode) -> bool {
    key >= 8 && key <= 255
}

/// Flags for `xkb_rmlvo_builder_new()` (`enum xkb_rmlvo_builder_flags`).
pub type RmlvoBuilderFlags = u32;
pub const XKB_RMLVO_BUILDER_NO_FLAGS: RmlvoBuilderFlags = 0;

/// Names to compile a keymap with, also known as RMLVO (`struct xkb_rule_names`).
///
/// `None` is upstream's `NULL`; the empty string is kept distinct.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleNames {
    pub rules: Option<String>,
    pub model: Option<String>,
    pub layout: Option<String>,
    pub variant: Option<String>,
    pub options: Option<String>,
}

/// Flags for keysym functions (`enum xkb_keysym_flags`).
pub type KeysymFlags = u32;
pub const XKB_KEYSYM_NO_FLAGS: KeysymFlags = 0;
pub const XKB_KEYSYM_CASE_INSENSITIVE: KeysymFlags = 1 << 0;

/// Flags for context creation (`enum xkb_context_flags`).
pub type ContextFlags = u32;
pub const XKB_CONTEXT_NO_FLAGS: ContextFlags = 0;
pub const XKB_CONTEXT_NO_DEFAULT_INCLUDES: ContextFlags = 1 << 0;
pub const XKB_CONTEXT_NO_ENVIRONMENT_NAMES: ContextFlags = 1 << 1;
pub const XKB_CONTEXT_NO_SECURE_GETENV: ContextFlags = 1 << 2;

/// Specifies a logging level (`enum xkb_log_level`).
pub type LogLevel = i32;
pub const XKB_LOG_LEVEL_CRITICAL: LogLevel = 10;
pub const XKB_LOG_LEVEL_ERROR: LogLevel = 20;
pub const XKB_LOG_LEVEL_WARNING: LogLevel = 30;
pub const XKB_LOG_LEVEL_INFO: LogLevel = 40;
pub const XKB_LOG_LEVEL_DEBUG: LogLevel = 50;

/// Flags for keymap compilation (`enum xkb_keymap_compile_flags`).
pub type KeymapCompileFlags = u32;
pub const XKB_KEYMAP_COMPILE_NO_FLAGS: KeymapCompileFlags = 0;

/// The possible keymap formats (`enum xkb_keymap_format`).
pub type KeymapFormat = i32;
pub const XKB_KEYMAP_FORMAT_TEXT_V1: KeymapFormat = 1;
pub const XKB_KEYMAP_FORMAT_TEXT_V2: KeymapFormat = 2;
/// Use the original format of the keymap when serializing.
pub const XKB_KEYMAP_USE_ORIGINAL_FORMAT: KeymapFormat = -1;

/// Flags to control keymap serialization (`enum xkb_keymap_serialize_flags`).
pub type KeymapSerializeFlags = u32;
pub const XKB_KEYMAP_SERIALIZE_NO_FLAGS: KeymapSerializeFlags = 0;
pub const XKB_KEYMAP_SERIALIZE_PRETTY: KeymapSerializeFlags = 1 << 0;
pub const XKB_KEYMAP_SERIALIZE_KEEP_UNUSED: KeymapSerializeFlags = 1 << 1;

/// Specifies the direction of the key (press / release) (`enum xkb_key_direction`).
pub type KeyDirection = u32;
pub const XKB_KEY_UP: KeyDirection = 0;
pub const XKB_KEY_DOWN: KeyDirection = 1;

/// Modifier and layout types for state objects (`enum xkb_state_component`).
pub type StateComponent = u32;
pub const XKB_STATE_MODS_DEPRESSED: StateComponent = 1 << 0;
pub const XKB_STATE_MODS_LATCHED: StateComponent = 1 << 1;
pub const XKB_STATE_MODS_LOCKED: StateComponent = 1 << 2;
pub const XKB_STATE_MODS_EFFECTIVE: StateComponent = 1 << 3;
pub const XKB_STATE_LAYOUT_DEPRESSED: StateComponent = 1 << 4;
pub const XKB_STATE_LAYOUT_LATCHED: StateComponent = 1 << 5;
pub const XKB_STATE_LAYOUT_LOCKED: StateComponent = 1 << 6;
pub const XKB_STATE_LAYOUT_EFFECTIVE: StateComponent = 1 << 7;
pub const XKB_STATE_LEDS: StateComponent = 1 << 8;

/// Match flags for `xkb_state_mod_indices_are_active()` and friends (`enum xkb_state_match`).
pub type StateMatch = u32;
pub const XKB_STATE_MATCH_ANY: StateMatch = 1 << 0;
pub const XKB_STATE_MATCH_ALL: StateMatch = 1 << 1;
pub const XKB_STATE_MATCH_NON_EXCLUSIVE: StateMatch = 1 << 16;

/// Consumed modifiers mode (`enum xkb_consumed_mode`).
pub type ConsumedMode = u32;
pub const XKB_CONSUMED_MODE_XKB: ConsumedMode = 0;
pub const XKB_CONSUMED_MODE_GTK: ConsumedMode = 1;
