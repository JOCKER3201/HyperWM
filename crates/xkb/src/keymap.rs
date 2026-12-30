// Ported from libxkbcommon 1.13.2 (MIT):
//   src/keymap.h
//   src/keymap.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `struct xkb_keymap` is built as an owned `Keymap` by the compiler and then shared as
// PORT: `Rc<Keymap>` (`xkb_keymap_ref` is `Rc::clone`, `xkb_keymap_unref` is `drop`).
// PORT: pointer + count pairs become `Vec`s: `num_keys`, `num_types`, `num_sym_interprets`,
// PORT: `num_group_names`, `num_key_aliases`, `num_key_names`, `key->num_groups`,
// PORT: `type->num_entries`, `level->num_syms`/`num_actions` are the `len()` of the vector.
// PORT: `type->num_levels` stays a field (it may differ from `level_names.len()`).
// PORT: the `xkb_level` union of `upper`/`has_upper` keeps both fields; the single-sym and
// PORT: single-action inline storage is always the vector.
// PORT: `union xkb_action` is a `Copy` struct holding every member side by side; the shared
// PORT: header is the `type_` and `flags` fields (`a->mods.flags`, `a->group.flags`, ... all map
// PORT: to `a.flags`; `a->X.type` maps to `a.type_`; `a->internal.flags` stays `a.internal.flags`).
// PORT: `xkb_group::type` (a pointer into `keymap->types`) is the index `type_` into `Keymap::types`,
// PORT: so `XkbKeyNumLevels` takes the keymap.
// PORT: the `key_names`/`key_aliases` union keeps both vectors; `KeycodeMatch` bitfields are fields.
// PORT: the C enums are integer aliases with upstream constant names, like the public API.
// PORT: the foreach macros become functions returning slices or iterators.

//! Keymap data structures and the keymap query API.

use std::fs::File;
use std::rc::Rc;

use crate::atom::{Atom, XKB_ATOM_NONE};
use crate::context::{Context, xkb_atom_lookup, xkb_atom_text};
use crate::keymap_priv::{XkbModNameToIndex, XkbWrapGroupIntoRange, xkb_keymap_new};
use crate::messages_codes::XKB_LOG_MESSAGE_NO_ID;
use crate::rmlvo::RmlvoBuilder;
use crate::xkbcommon::xkbcommon::{
    Keycode, KeymapCompileFlags, KeymapFormat, KeymapSerializeFlags, Keysym, LayoutIndex,
    LayoutMask, LedIndex, LedMask, LevelIndex, ModIndex, ModMask, RuleNames, StateComponent,
    XKB_KEYCODE_INVALID, XKB_KEYMAP_COMPILE_NO_FLAGS, XKB_KEYMAP_FORMAT_TEXT_V1,
    XKB_KEYMAP_FORMAT_TEXT_V2, XKB_KEYMAP_SERIALIZE_KEEP_UNUSED, XKB_KEYMAP_SERIALIZE_NO_FLAGS,
    XKB_KEYMAP_SERIALIZE_PRETTY, XKB_KEYMAP_USE_ORIGINAL_FORMAT, XKB_LAYOUT_INVALID,
    XKB_LED_INVALID, XKB_MOD_INVALID,
};

/// The number of groups supported in the keymap. (V2 format)
pub const XKB_MAX_GROUPS: LayoutIndex = 32;

/// The mask of all groups.
pub const XKB_ALL_GROUPS: u64 = (1u64 << XKB_MAX_GROUPS) - 1;

/// The number of groups supported in the X11 protocol. (V1 format)
pub const XKB_MAX_GROUPS_X11: LayoutIndex = 4;

#[inline]
pub fn format_max_groups(format: KeymapFormat) -> LayoutIndex {
    if format == XKB_KEYMAP_FORMAT_TEXT_V1 {
        XKB_MAX_GROUPS_X11
    } else {
        XKB_MAX_GROUPS
    }
}

/// Don't allow more modifiers than we can hold in xkb_mod_mask_t.
pub const XKB_MAX_MODS: ModIndex = ModMask::BITS;

/// Don't allow more leds than we can hold in xkb_led_mask_t.
pub const XKB_MAX_LEDS: LedIndex = LedMask::BITS;

/// Special value to handle modMap None {…}.
pub const XKB_MOD_NONE: ModIndex = 0xffff_ffff;

/// Modifier type (`enum mod_type`).
pub type ModType = u32;
/// X11 core modifier
pub const MOD_REAL: ModType = 1 << 0;
/// A non-X11 core modifier
pub const MOD_VIRT: ModType = 1 << 1;
/// Any modifier
pub const MOD_BOTH: ModType = MOD_REAL | MOD_VIRT;

pub const MOD_REAL_MASK_ALL: ModMask = 0x0000_00ff;

/// Indices of the real modifiers (`enum real_mod_index`).
pub type RealModIndex = u32;
pub const XKB_MOD_INDEX_SHIFT: RealModIndex = 0;
pub const XKB_MOD_INDEX_CAPS: RealModIndex = 1;
pub const XKB_MOD_INDEX_CTRL: RealModIndex = 2;
pub const XKB_MOD_INDEX_MOD1: RealModIndex = 3;
pub const XKB_MOD_INDEX_MOD2: RealModIndex = 4;
pub const XKB_MOD_INDEX_MOD3: RealModIndex = 5;
pub const XKB_MOD_INDEX_MOD4: RealModIndex = 6;
pub const XKB_MOD_INDEX_MOD5: RealModIndex = 7;
pub const _XKB_MOD_INDEX_NUM_ENTRIES: RealModIndex = 8;

/// Action type (`enum xkb_action_type`). Private actions may carry any value 0..=255.
pub type ActionType = u32;
pub const ACTION_TYPE_NONE: ActionType = 0;
/// libxkbcommon extension
pub const ACTION_TYPE_VOID: ActionType = 1;
pub const ACTION_TYPE_MOD_SET: ActionType = 2;
pub const ACTION_TYPE_MOD_LATCH: ActionType = 3;
pub const ACTION_TYPE_MOD_LOCK: ActionType = 4;
pub const ACTION_TYPE_GROUP_SET: ActionType = 5;
pub const ACTION_TYPE_GROUP_LATCH: ActionType = 6;
pub const ACTION_TYPE_GROUP_LOCK: ActionType = 7;
pub const ACTION_TYPE_PTR_MOVE: ActionType = 8;
pub const ACTION_TYPE_PTR_BUTTON: ActionType = 9;
pub const ACTION_TYPE_PTR_LOCK: ActionType = 10;
pub const ACTION_TYPE_PTR_DEFAULT: ActionType = 11;
pub const ACTION_TYPE_TERMINATE: ActionType = 12;
pub const ACTION_TYPE_SWITCH_VT: ActionType = 13;
pub const ACTION_TYPE_CTRL_SET: ActionType = 14;
pub const ACTION_TYPE_CTRL_LOCK: ActionType = 15;
pub const ACTION_TYPE_UNSUPPORTED_LEGACY: ActionType = 16;
pub const ACTION_TYPE_PRIVATE: ActionType = 17;
/// Action specific and internal to xkbcommon
pub const ACTION_TYPE_INTERNAL: ActionType = 18;
pub const _ACTION_TYPE_NUM_ENTRIES: ActionType = 19;

/// Action flags (`enum xkb_action_flags`).
pub type ActionFlags = u32;
pub const ACTION_LOCK_CLEAR: ActionFlags = 1 << 0;
pub const ACTION_LATCH_TO_LOCK: ActionFlags = 1 << 1;
pub const ACTION_LOCK_NO_LOCK: ActionFlags = 1 << 2;
pub const ACTION_LOCK_NO_UNLOCK: ActionFlags = 1 << 3;
pub const ACTION_MODS_LOOKUP_MODMAP: ActionFlags = 1 << 4;
pub const ACTION_ABSOLUTE_SWITCH: ActionFlags = 1 << 5;
pub const ACTION_ABSOLUTE_X: ActionFlags = 1 << 6;
pub const ACTION_ABSOLUTE_Y: ActionFlags = 1 << 7;
pub const ACTION_ACCEL: ActionFlags = 1 << 8;
pub const ACTION_SAME_SCREEN: ActionFlags = 1 << 9;
pub const ACTION_LOCK_ON_RELEASE: ActionFlags = 1 << 10;
pub const ACTION_UNLOCK_ON_PRESS: ActionFlags = 1 << 11;
pub const ACTION_LATCH_ON_PRESS: ActionFlags = 1 << 12;

/// Controls (`enum xkb_action_controls`).
pub type ActionControls = u32;
pub const CONTROL_REPEAT: ActionControls = 1 << 0;
pub const CONTROL_SLOW: ActionControls = 1 << 1;
pub const CONTROL_DEBOUNCE: ActionControls = 1 << 2;
pub const CONTROL_STICKY: ActionControls = 1 << 3;
pub const CONTROL_MOUSEKEYS: ActionControls = 1 << 4;
pub const CONTROL_MOUSEKEYS_ACCEL: ActionControls = 1 << 5;
pub const CONTROL_AX: ActionControls = 1 << 6;
pub const CONTROL_AX_TIMEOUT: ActionControls = 1 << 7;
pub const CONTROL_AX_FEEDBACK: ActionControls = 1 << 8;
pub const CONTROL_BELL: ActionControls = 1 << 9;
pub const CONTROL_IGNORE_GROUP_LOCK: ActionControls = 1 << 10;
pub const CONTROL_ALL: ActionControls = CONTROL_REPEAT
    | CONTROL_SLOW
    | CONTROL_DEBOUNCE
    | CONTROL_STICKY
    | CONTROL_MOUSEKEYS
    | CONTROL_MOUSEKEYS_ACCEL
    | CONTROL_AX
    | CONTROL_AX_TIMEOUT
    | CONTROL_AX_FEEDBACK
    | CONTROL_BELL
    | CONTROL_IGNORE_GROUP_LOCK;

/// Symbol interpretation match operation (`enum xkb_match_operation`).
pub type MatchOperation = u32;
pub const MATCH_NONE: MatchOperation = 0;
pub const MATCH_ANY_OR_NONE: MatchOperation = 1;
pub const MATCH_ANY: MatchOperation = 2;
pub const MATCH_ALL: MatchOperation = 3;
pub const MATCH_EXACTLY: MatchOperation = 4;

/// `struct xkb_mods`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    /// original real+virtual mods in definition
    pub mods: ModMask,
    /// computed effective mask
    pub mask: ModMask,
}

/// `struct xkb_mod_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModAction {
    pub mods: Mods,
}

/// `struct xkb_group_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupAction {
    pub group: i32,
}

/// `struct xkb_controls_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlsAction {
    pub ctrls: ActionControls,
}

/// `struct xkb_pointer_default_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerDefaultAction {
    pub value: i8,
}

/// `struct xkb_switch_screen_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwitchScreenAction {
    pub screen: i8,
}

/// `struct xkb_pointer_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerAction {
    pub x: i16,
    pub y: i16,
}

/// `struct xkb_pointer_button_action` (without the shared header).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerButtonAction {
    pub count: u8,
    pub button: u8,
}

/// `struct xkb_private_action` (without the shared `type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrivateAction {
    pub data: [u8; 7],
}

/// Internal action flags (`enum xkb_internal_action_flags`).
pub type InternalActionFlags = u32;
pub const INTERNAL_BREAKS_GROUP_LATCH: InternalActionFlags = 1 << 0;
pub const INTERNAL_BREAKS_MOD_LATCH: InternalActionFlags = 1 << 1;

/// Action specific and internal to xkbcommon (`struct xkb_internal_action`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InternalAction {
    pub flags: InternalActionFlags,
    /// flag == INTERNAL_BREAKS_MOD_LATCH
    pub clear_latched_mods: ModMask,
}

/// `union xkb_action`. Equality is `action_equal`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Action {
    /// `a->type`, `a->X.type`
    pub type_: ActionType,
    /// `a->mods.flags`, `a->group.flags`, `a->ctrls.flags`, `a->dflt.flags`,
    /// `a->screen.flags`, `a->ptr.flags`, `a->btn.flags`
    pub flags: ActionFlags,
    pub mods: ModAction,
    pub group: GroupAction,
    pub ctrls: ControlsAction,
    pub dflt: PointerDefaultAction,
    pub screen: SwitchScreenAction,
    pub ptr: PointerAction,
    pub btn: PointerButtonAction,
    pub priv_: PrivateAction,
    pub internal: InternalAction,
}

impl PartialEq for Action {
    fn eq(&self, other: &Self) -> bool {
        crate::keymap_priv::action_equal(self, other)
    }
}

impl Eq for Action {}

/// `struct xkb_key_type_entry`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyTypeEntry {
    pub level: LevelIndex,
    pub mods: Mods,
    pub preserve: Mods,
}

/// `struct xkb_key_type`.
#[derive(Clone, Debug, Default)]
pub struct KeyType {
    pub name: Atom,
    pub mods: Mods,
    pub required: bool,
    pub num_levels: LevelIndex,
    /// `num_level_names` is `level_names.len()`.
    pub level_names: Vec<Atom>,
    /// `num_entries` is `entries.len()`.
    pub entries: Vec<KeyTypeEntry>,
}

/// `xkb_action_count_t`.
pub type ActionCount = u16;
pub const MAX_ACTIONS_PER_LEVEL: ActionCount = u16::MAX;

/// `struct xkb_sym_interpret`.
#[derive(Clone, Debug, Default)]
pub struct SymInterpret {
    pub sym: Keysym,
    pub match_: MatchOperation,
    pub mods: ModMask,
    pub virtual_mod: ModIndex,
    pub level_one_only: bool,
    pub repeat: bool,
    pub required: bool,
    /// `num_actions` is `actions.len()`.
    pub actions: Vec<Action>,
}

/// `struct xkb_led`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Led {
    pub name: Atom,
    pub which_groups: StateComponent,
    pub groups: LayoutMask,
    pub which_mods: StateComponent,
    pub mods: Mods,
    pub ctrls: ActionControls,
}

/// `struct xkb_key_alias`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyAlias {
    pub real: Atom,
    pub alias: Atom,
}

/// `struct xkb_controls`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub groups_wrap: u8,
    pub internal: Mods,
    pub ignore_lock: Mods,
    pub repeat_delay: u16,
    pub repeat_interval: u16,
    pub slow_keys_delay: u16,
    pub debounce_delay: u16,
    pub ax_options: u16,
    pub ax_timeout: u16,
    pub axt_opts_mask: u16,
    pub axt_opts_values: u16,
    pub axt_ctrls_mask: u32,
    pub axt_ctrls_values: u32,
}

/// Such an awkward name.  Oh well. (`enum xkb_range_exceed_type`)
pub type RangeExceedType = u32;
pub const RANGE_WRAP: RangeExceedType = 0;
pub const RANGE_SATURATE: RangeExceedType = 1;
pub const RANGE_REDIRECT: RangeExceedType = 2;

/// `enum xkb_explicit_components`.
pub type ExplicitComponents = u32;
pub const EXPLICIT_SYMBOLS: ExplicitComponents = 1 << 0;
pub const EXPLICIT_INTERP: ExplicitComponents = 1 << 1;
pub const EXPLICIT_TYPES: ExplicitComponents = 1 << 2;
pub const EXPLICIT_VMODMAP: ExplicitComponents = 1 << 3;
pub const EXPLICIT_REPEAT: ExplicitComponents = 1 << 4;

/// `xkb_keysym_count_t`.
pub type KeysymCount = u16;
pub const MAX_KEYSYMS_PER_LEVEL: KeysymCount = u16::MAX;

/// A key level (`struct xkb_level`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Level {
    /// `num_syms == 1`: Upper keysym
    pub upper: Keysym,
    /// `num_syms > 1`: Indicate if `syms` contains the upper case keysyms
    /// after the lower ones.
    pub has_upper: bool,
    /// Keysyms. With `has_upper`, the upper-case keysyms follow the `num_syms` lower-case
    /// ones, so `syms.len()` is `2 * num_syms`; see [`Level::num_syms`].
    pub syms: Vec<Keysym>,
    /// Actions (`num_actions` is `actions.len()`)
    pub actions: Vec<Action>,
}

impl Level {
    /// `num_syms`: the number of lower-case keysyms.
    #[inline]
    pub fn num_syms(&self) -> KeysymCount {
        let len = self.syms.len();
        (if len > 1 && self.has_upper {
            len / 2
        } else {
            len
        }) as KeysymCount
    }

    /// `s.syms` (or `&s.sym`) with `num_syms` entries: the keysyms without the upper-case ones.
    #[inline]
    pub fn syms(&self) -> &[Keysym] {
        &self.syms[..usize::from(self.num_syms())]
    }

    /// `num_actions`.
    #[inline]
    pub fn num_actions(&self) -> ActionCount {
        self.actions.len() as ActionCount
    }
}

/// A group in a key (`struct xkb_group`).
#[derive(Clone, Debug, Default)]
pub struct Group {
    /// Flag that indicates whether a group has explicit actions. In case it has,
    /// compatibility interpretations will not be used on it.
    /// See also EXPLICIT_INTERP flag at key level.
    pub explicit_actions: bool,
    /// Flag that indicates whether a group has an explicit key type. In case it
    /// has, type detection will not be used on it.
    pub explicit_type: bool,
    /// Key type of the group: index into `Keymap::types`.
    pub type_: usize,
    /// Array of group levels. Use `XkbKeyNumLevels` for the number of levels.
    pub levels: Vec<Level>,
}

/// A key in a keymap (`struct xkb_key`).
#[derive(Clone, Debug, Default)]
pub struct Key {
    pub keycode: Keycode,
    pub name: Atom,
    pub explicit: ExplicitComponents,
    pub modmap: ModMask,
    pub vmodmap: ModMask,
    pub repeats: bool,
    pub out_of_range_group_action: RangeExceedType,
    pub out_of_range_group_number: LayoutIndex,
    /// `num_groups` is `groups.len()`.
    pub groups: Vec<Group>,
}

impl Key {
    /// `key->num_groups`.
    #[inline]
    pub fn num_groups(&self) -> LayoutIndex {
        self.groups.len() as LayoutIndex
    }
}

/// `struct xkb_mod`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mod {
    pub name: Atom,
    pub type_: ModType,
    /// vmod -> real mod mapping
    pub mapping: ModMask,
}

/// `struct xkb_mod_set`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModSet {
    pub mods: [Mod; XKB_MAX_MODS as usize],
    pub num_mods: ModIndex,
    pub explicit_vmods: ModMask,
}

impl Default for ModSet {
    fn default() -> Self {
        Self {
            mods: [Mod::default(); XKB_MAX_MODS as usize],
            num_mods: 0,
            explicit_vmods: 0,
        }
    }
}

/// Maximum number of contiguous keycodes, starting from 0. Keycodes above it are
/// stored with a binary search.
pub const XKB_KEYCODE_MAX_CONTIGUOUS: Keycode = 0xfff;

/// Maximum supported level.
pub const XKB_LEVEL_MAX_IMPL: LevelIndex = 2048;

/// Keycode name lookup entry (`KeycodeMatch`). Upstream packs these in bitfields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeycodeMatch {
    /// If true, the index is valid
    pub found: bool,
    /// Whether the corresponding entry is an alias
    pub is_alias: bool,
    /// `key.low` (only if `is_alias = false`): whether the corresponding entry is stored in
    /// the low or high table of the keycode store
    pub low: bool,
    /// `key.index` (only if `is_alias = false`):
    /// - xkb_keycodes: index of the entry in the keycode store
    /// - xkb_symbols: index of the entry in xkb_keymap::keys array
    pub index: u32,
    /// `alias.real` (only if `is_alias = true`): Real name of the target key
    pub real: Atom,
}

/// Common keyboard description structure (`struct xkb_keymap`).
#[derive(Debug)]
pub struct Keymap {
    pub ctx: Rc<Context>,

    pub flags: KeymapCompileFlags,
    pub format: KeymapFormat,

    pub enabled_ctrls: ActionControls,

    pub min_key_code: Keycode,
    pub max_key_code: Keycode,
    /// Keys are divided into 2 ordered (possibly empty) lists:
    ///
    ///   Low keycodes (≤ XKB_KEYCODE_MAX_CONTIGUOUS)
    ///     Stored contiguously at indexes [0..num_keys_low).
    ///     Fast O(1) access.
    ///   High keycodes (> XKB_KEYCODE_MAX_CONTIGUOUS)
    ///     Stored noncontiguously at indexes [num_keys_low..num_keys).
    ///     Slow access via a binary search.
    pub num_keys_low: Keycode,
    /// `num_keys` is `keys.len()`.
    pub keys: Vec<Key>,

    /// Keycode name atom -> key index lookup table.
    /// ⚠️ Used only *during* compilation.
    pub key_names: Vec<KeycodeMatch>,
    /// Aliases in no particular order.
    /// ⚠️ Used only *after* compilation.
    pub key_aliases: Vec<KeyAlias>,

    pub types: Vec<KeyType>,

    pub sym_interprets: Vec<SymInterpret>,

    /// Modifiers configuration.
    /// This is *internal* to the keymap; other implementations may use different
    /// virtual modifiers indices. Ours depends on:
    ///   1. the order of the parsing of the keymap components;
    ///   2. the order of the virtual modifiers declarations;
    pub mods: ModSet,
    /// Modifier mask of the *canonical* state, i.e. the mask with the *smallest*
    /// population count that denotes all bits used to encode the modifiers in
    /// the keyboard state. It is equal to the bitwise OR of *real* modifiers and
    /// all *virtual* modifiers mappings.
    pub canonical_state_mask: ModMask,

    /// This field has 2 uses:
    /// • During parsing: Expected layouts count after RMLVO resolution, if any;
    /// • After parsing: Number of groups in the key with the most groups.
    pub num_groups: LayoutIndex,
    /// Not all groups must have names (`num_group_names` is `group_names.len()`).
    pub group_names: Vec<Atom>,

    pub leds: [Led; XKB_MAX_LEDS as usize],
    pub num_leds: LedIndex,

    pub keycodes_section_name: Option<String>,
    pub symbols_section_name: Option<String>,
    pub types_section_name: Option<String>,
    pub compat_section_name: Option<String>,
}

impl Keymap {
    /// `keymap->num_keys`.
    #[inline]
    pub fn num_keys(&self) -> Keycode {
        self.keys.len() as Keycode
    }
}

/// First index visited by `xkb_keys_foreach`:
/// - if there are some low keycodes, the index is min_key_code, because we
///   skip the previous undefined keycodes;
/// - else the first item is the first high keycode.
#[inline]
fn xkb_keys_first(keymap: &Keymap) -> usize {
    if keymap.num_keys_low == 0 {
        0
    } else {
        (keymap.min_key_code as usize).min(keymap.keys.len())
    }
}

/// `xkb_keys_foreach(iter, keymap)`.
pub fn xkb_keys_foreach(keymap: &Keymap) -> &[Key] {
    &keymap.keys[xkb_keys_first(keymap)..]
}

/// `xkb_keys_foreach(iter, keymap)` with mutable keys.
pub fn xkb_keys_foreach_mut(keymap: &mut Keymap) -> &mut [Key] {
    let first = xkb_keys_first(keymap);
    &mut keymap.keys[first..]
}

/// `xkb_mods_foreach(iter, mods_)`.
pub fn xkb_mods_foreach(mods: &ModSet) -> &[Mod] {
    &mods.mods[..mods.num_mods as usize]
}

/// `xkb_mods_mask_foreach(mask, iter, mods_)`: the modifiers whose bit is set in `mask`.
pub fn xkb_mods_mask_foreach(mask: ModMask, mods: &ModSet) -> impl Iterator<Item = &Mod> {
    xkb_mods_foreach(mods)
        .iter()
        .enumerate()
        .filter(move |(i, _)| *i < ModMask::BITS as usize && (mask >> i) & 0x1 != 0)
        .map(|(_, m)| m)
}

/// `xkb_mods_enumerate(idx, iter, mods_)`.
pub fn xkb_mods_enumerate(mods: &ModSet) -> impl Iterator<Item = (ModIndex, &Mod)> {
    xkb_mods_foreach(mods)
        .iter()
        .enumerate()
        .map(|(i, m)| (i as ModIndex, m))
}

/// `xkb_rmods_enumerate(idx, iter, mods_)`.
pub fn xkb_rmods_enumerate(mods: &ModSet) -> impl Iterator<Item = (ModIndex, &Mod)> {
    mods.mods[.._XKB_MOD_INDEX_NUM_ENTRIES as usize]
        .iter()
        .enumerate()
        .map(|(i, m)| (i as ModIndex, m))
}

/// `xkb_vmods_enumerate(idx, iter, mods_)`.
pub fn xkb_vmods_enumerate(mods: &ModSet) -> impl Iterator<Item = (ModIndex, &Mod)> {
    let end = (mods.num_mods as usize).max(_XKB_MOD_INDEX_NUM_ENTRIES as usize);
    mods.mods[_XKB_MOD_INDEX_NUM_ENTRIES as usize..end]
        .iter()
        .enumerate()
        .map(|(i, m)| ((i as ModIndex) + _XKB_MOD_INDEX_NUM_ENTRIES, m))
}

/// `xkb_leds_foreach(iter, keymap)`.
pub fn xkb_leds_foreach(keymap: &Keymap) -> &[Led] {
    &keymap.leds[..keymap.num_leds as usize]
}

/// `xkb_leds_enumerate(idx, iter, keymap)`.
pub fn xkb_leds_enumerate(keymap: &Keymap) -> impl Iterator<Item = (LedIndex, &Led)> {
    xkb_leds_foreach(keymap)
        .iter()
        .enumerate()
        .map(|(i, l)| (i as LedIndex, l))
}

/// `clear_level`: release the keysyms and actions of a level.
pub fn clear_level(leveli: &mut Level) {
    leveli.syms = Vec::new();
    leveli.actions = Vec::new();
}

/// Index of the key with keycode `kc` in `keymap.keys` (the lookup of `XkbKey`).
pub fn xkb_key_index(keymap: &Keymap, kc: Keycode) -> Option<usize> {
    if kc < keymap.min_key_code || kc > keymap.max_key_code {
        // Unsupported keycode
        None
    } else if kc < keymap.num_keys_low {
        // Low keycodes
        Some(kc as usize)
    } else {
        // High keycodes: use binary search
        let mut lower = keymap.num_keys_low as usize;
        let mut upper = keymap.keys.len();
        while lower < upper {
            let mid = lower + (upper - 1 - lower) / 2;
            let key = &keymap.keys[mid];
            if key.keycode < kc {
                lower = mid + 1;
            } else if key.keycode > kc {
                upper = mid;
            } else {
                return Some(mid);
            }
        }
        None
    }
}

/// `XkbKey`.
#[allow(non_snake_case)]
#[inline]
pub fn XkbKey(keymap: &Keymap, kc: Keycode) -> Option<&Key> {
    xkb_key_index(keymap, kc).map(|i| &keymap.keys[i])
}

/// `XkbKey` returning a mutable key.
#[allow(non_snake_case)]
#[inline]
pub fn XkbKeyMut(keymap: &mut Keymap, kc: Keycode) -> Option<&mut Key> {
    xkb_key_index(keymap, kc).map(|i| &mut keymap.keys[i])
}

/// `XkbKeyNumLevels`.
#[allow(non_snake_case)]
#[inline]
pub fn XkbKeyNumLevels(keymap: &Keymap, key: &Key, layout: LayoutIndex) -> LevelIndex {
    keymap.types[key.groups[layout as usize].type_].num_levels
}

/// If the virtual modifiers are not bound to anything, the entry
/// is not active and should be skipped. xserver does this with
/// cached entry->active field.
#[inline]
pub fn entry_is_active(entry: &KeyTypeEntry) -> bool {
    entry.mods.mods == 0 || entry.mods.mask != 0
}

/// Keymap format backend (`struct xkb_keymap_format_ops`).
pub struct KeymapFormatOps {
    pub keymap_new_from_rmlvo: Option<fn(&mut Keymap, &RmlvoBuilder) -> bool>,
    pub keymap_new_from_names: Option<fn(&mut Keymap, &RuleNames) -> bool>,
    pub keymap_new_from_string: Option<fn(&mut Keymap, &[u8]) -> bool>,
    pub keymap_new_from_file: Option<fn(&mut Keymap, &mut File) -> bool>,
    pub keymap_get_as_string: Option<KeymapGetAsStringFn>,
}

/// `keymap_get_as_string` of `struct xkb_keymap_format_ops`.
pub type KeymapGetAsStringFn = fn(&Keymap, KeymapFormat, KeymapSerializeFlags) -> Option<String>;

// --- keymap.c ---------------------------------------------------------------

fn get_keymap_format_ops(format: KeymapFormat) -> Option<&'static KeymapFormatOps> {
    match format {
        XKB_KEYMAP_FORMAT_TEXT_V1 | XKB_KEYMAP_FORMAT_TEXT_V2 => {
            Some(&crate::xkbcomp::xkbcomp::TEXT_V1_KEYMAP_FORMAT_OPS)
        }
        _ => None,
    }
}

/// `xkb_keymap_new_from_rmlvo`.
pub fn xkb_keymap_new_from_rmlvo(
    rmlvo: &RmlvoBuilder,
    format: KeymapFormat,
    flags: KeymapCompileFlags,
) -> Option<Rc<Keymap>> {
    let ctx = rmlvo.ctx.clone();
    let ops = get_keymap_format_ops(format);
    let Some(new_fn) = ops.and_then(|o| o.keymap_new_from_rmlvo) else {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_rmlvo",
            "unsupported keymap format: {}\n",
            format
        );
        return None;
    };

    if flags & !XKB_KEYMAP_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_rmlvo",
            "unrecognized keymap compilation flags: {:#x}\n",
            flags
        );
        return None;
    }

    let mut keymap = xkb_keymap_new(&ctx, format, flags)?;

    if !new_fn(&mut keymap, rmlvo) {
        return None;
    }

    Some(Rc::new(keymap))
}

/// `xkb_keymap_new_from_names2`.
pub fn xkb_keymap_new_from_names2(
    ctx: &Rc<Context>,
    rmlvo_in: Option<&RuleNames>,
    format: KeymapFormat,
    flags: KeymapCompileFlags,
) -> Option<Rc<Keymap>> {
    let ops = get_keymap_format_ops(format);
    let Some(new_fn) = ops.and_then(|o| o.keymap_new_from_names) else {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_names2",
            "unsupported keymap format: {}\n",
            format
        );
        return None;
    };

    if flags & !XKB_KEYMAP_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_names2",
            "unrecognized keymap compilation flags: {:#x}\n",
            flags
        );
        return None;
    }

    let mut keymap = xkb_keymap_new(ctx, format, flags)?;

    let mut rmlvo = rmlvo_in.cloned().unwrap_or_default();
    crate::context::xkb_context_sanitize_rule_names(ctx, &mut rmlvo);

    if !new_fn(&mut keymap, &rmlvo) {
        return None;
    }

    Some(Rc::new(keymap))
}

/// `xkb_keymap_new_from_names`.
pub fn xkb_keymap_new_from_names(
    ctx: &Rc<Context>,
    rmlvo_in: Option<&RuleNames>,
    flags: KeymapCompileFlags,
) -> Option<Rc<Keymap>> {
    xkb_keymap_new_from_names2(ctx, rmlvo_in, XKB_KEYMAP_FORMAT_TEXT_V2, flags)
}

/// `xkb_keymap_new_from_string`.
pub fn xkb_keymap_new_from_string(
    ctx: &Rc<Context>,
    string: &str,
    format: KeymapFormat,
    flags: KeymapCompileFlags,
) -> Option<Rc<Keymap>> {
    xkb_keymap_new_from_buffer(ctx, Some(string.as_bytes()), format, flags)
}

/// `xkb_keymap_new_from_buffer`.
pub fn xkb_keymap_new_from_buffer(
    ctx: &Rc<Context>,
    buffer: Option<&[u8]>,
    format: KeymapFormat,
    flags: KeymapCompileFlags,
) -> Option<Rc<Keymap>> {
    let ops = get_keymap_format_ops(format);
    let Some(new_fn) = ops.and_then(|o| o.keymap_new_from_string) else {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_buffer",
            "unsupported keymap format: {}\n",
            format
        );
        return None;
    };

    if flags & !XKB_KEYMAP_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_buffer",
            "unrecognized keymap compilation flags: {:#x}\n",
            flags
        );
        return None;
    }

    let Some(mut buffer) = buffer else {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_buffer",
            "no buffer specified\n"
        );
        return None;
    };

    let mut keymap = xkb_keymap_new(ctx, format, flags)?;

    // Allow a zero-terminated string as a buffer
    if let [rest @ .., 0] = buffer {
        buffer = rest;
    }

    if !new_fn(&mut keymap, buffer) {
        return None;
    }

    Some(Rc::new(keymap))
}

/// `xkb_keymap_new_from_file`.
pub fn xkb_keymap_new_from_file(
    ctx: &Rc<Context>,
    file: Option<&mut File>,
    format: KeymapFormat,
    flags: KeymapCompileFlags,
) -> Option<Rc<Keymap>> {
    let ops = get_keymap_format_ops(format);
    let Some(new_fn) = ops.and_then(|o| o.keymap_new_from_file) else {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_file",
            "unsupported keymap format: {}\n",
            format
        );
        return None;
    };

    if flags & !XKB_KEYMAP_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_file",
            "unrecognized keymap compilation flags: {:#x}\n",
            flags
        );
        return None;
    }

    let Some(file) = file else {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_new_from_file",
            "no file specified\n"
        );
        return None;
    };

    let mut keymap = xkb_keymap_new(ctx, format, flags)?;

    if !new_fn(&mut keymap, file) {
        return None;
    }

    Some(Rc::new(keymap))
}

/// `xkb_keymap_get_as_string2`.
pub fn xkb_keymap_get_as_string2(
    keymap: &Keymap,
    mut format: KeymapFormat,
    flags: KeymapSerializeFlags,
) -> Option<String> {
    let valid_flags = XKB_KEYMAP_SERIALIZE_PRETTY | XKB_KEYMAP_SERIALIZE_KEEP_UNUSED;
    if flags & !valid_flags != 0 {
        log_err_func!(
            keymap.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_get_as_string2",
            "unrecognized serialization flags: {:#x}\n",
            flags
        );
        return None;
    }

    if format == XKB_KEYMAP_USE_ORIGINAL_FORMAT {
        format = keymap.format;
    }

    let ops = get_keymap_format_ops(format);
    let Some(get_fn) = ops.and_then(|o| o.keymap_get_as_string) else {
        log_err_func!(
            keymap.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_keymap_get_as_string2",
            "unsupported keymap format: {}\n",
            format
        );
        return None;
    };

    get_fn(keymap, format, flags)
}

/// `xkb_keymap_get_as_string`.
pub fn xkb_keymap_get_as_string(keymap: &Keymap, format: KeymapFormat) -> Option<String> {
    xkb_keymap_get_as_string2(keymap, format, XKB_KEYMAP_SERIALIZE_NO_FLAGS)
}

/// Returns the total number of modifiers active in the keymap.
pub fn xkb_keymap_num_mods(keymap: &Keymap) -> ModIndex {
    keymap.mods.num_mods
}

/// Return the name for a given modifier.
pub fn xkb_keymap_mod_get_name(keymap: &Keymap, idx: ModIndex) -> Option<Rc<str>> {
    if idx >= keymap.mods.num_mods {
        return None;
    }

    xkb_atom_text(&keymap.ctx, keymap.mods.mods[idx as usize].name)
}

/// Returns the index for a named modifier.
pub fn xkb_keymap_mod_get_index(keymap: &Keymap, name: &str) -> ModIndex {
    let atom = xkb_atom_lookup(&keymap.ctx, name);
    if atom == XKB_ATOM_NONE {
        XKB_MOD_INVALID
    } else {
        XkbModNameToIndex(&keymap.mods, atom, MOD_BOTH)
    }
}

/// Return the canonical mapping of a named modifier.
pub fn xkb_keymap_mod_get_mask(keymap: &Keymap, name: &str) -> ModMask {
    let idx = xkb_keymap_mod_get_index(keymap, name);
    if idx >= keymap.mods.num_mods {
        0
    } else {
        keymap.mods.mods[idx as usize].mapping
    }
}

/// Return the canonical mapping of a given modifier.
pub fn xkb_keymap_mod_get_mask2(keymap: &Keymap, idx: ModIndex) -> ModMask {
    if idx >= keymap.mods.num_mods {
        0
    } else {
        keymap.mods.mods[idx as usize].mapping
    }
}

/// Return the total number of active groups in the keymap.
pub fn xkb_keymap_num_layouts(keymap: &Keymap) -> LayoutIndex {
    keymap.num_groups
}

/// Returns the name for a given group.
pub fn xkb_keymap_layout_get_name(keymap: &Keymap, idx: LayoutIndex) -> Option<Rc<str>> {
    if idx as usize >= keymap.group_names.len() {
        return None;
    }

    xkb_atom_text(&keymap.ctx, keymap.group_names[idx as usize])
}

/// Returns the index for a named layout.
pub fn xkb_keymap_layout_get_index(keymap: &Keymap, name: &str) -> LayoutIndex {
    let atom = xkb_atom_lookup(&keymap.ctx, name);

    if atom == XKB_ATOM_NONE {
        return XKB_LAYOUT_INVALID;
    }

    for (i, &group_name) in keymap.group_names.iter().enumerate() {
        if group_name == atom {
            return i as LayoutIndex;
        }
    }

    XKB_LAYOUT_INVALID
}

/// Returns the number of layouts active for a particular key.
pub fn xkb_keymap_num_layouts_for_key(keymap: &Keymap, kc: Keycode) -> LayoutIndex {
    match XkbKey(keymap, kc) {
        None => 0,
        Some(key) => key.num_groups(),
    }
}

/// Returns the number of levels active for a particular key and layout.
pub fn xkb_keymap_num_levels_for_key(
    keymap: &Keymap,
    kc: Keycode,
    layout: LayoutIndex,
) -> LevelIndex {
    let Some(key) = XkbKey(keymap, kc) else {
        return 0;
    };

    let layout = XkbWrapGroupIntoRange(
        layout as i32,
        key.num_groups(),
        key.out_of_range_group_action,
        key.out_of_range_group_number,
    );
    if layout == XKB_LAYOUT_INVALID {
        return 0;
    }

    XkbKeyNumLevels(keymap, key, layout)
}

/// Return the total number of LEDs in the keymap.
pub fn xkb_keymap_num_leds(keymap: &Keymap) -> LedIndex {
    keymap.num_leds
}

/// Returns the name for a given LED.
pub fn xkb_keymap_led_get_name(keymap: &Keymap, idx: LedIndex) -> Option<Rc<str>> {
    if idx >= keymap.num_leds {
        return None;
    }

    xkb_atom_text(&keymap.ctx, keymap.leds[idx as usize].name)
}

/// Returns the index for a named LED.
pub fn xkb_keymap_led_get_index(keymap: &Keymap, name: &str) -> LedIndex {
    let atom = xkb_atom_lookup(&keymap.ctx, name);

    if atom == XKB_ATOM_NONE {
        return XKB_LED_INVALID;
    }

    for (i, led) in xkb_leds_enumerate(keymap) {
        if led.name == atom {
            return i;
        }
    }

    XKB_LED_INVALID
}

/// `xkb_keymap_key_get_mods_for_level`.
pub fn xkb_keymap_key_get_mods_for_level(
    keymap: &Keymap,
    kc: Keycode,
    layout: LayoutIndex,
    level: LevelIndex,
    masks_out: &mut [ModMask],
) -> usize {
    let masks_size = masks_out.len();
    let Some(key) = XkbKey(keymap, kc) else {
        return 0;
    };

    let layout = XkbWrapGroupIntoRange(
        layout as i32,
        key.num_groups(),
        key.out_of_range_group_action,
        key.out_of_range_group_number,
    );
    if layout == XKB_LAYOUT_INVALID {
        return 0;
    }

    if level >= XkbKeyNumLevels(keymap, key, layout) {
        return 0;
    }

    let type_ = &keymap.types[key.groups[layout as usize].type_];

    let mut count = 0;

    // If the active set of modifiers doesn't match any explicit entry of
    // the key type, the resulting level is 0 (i.e. Level 1).
    // So, if we are asked to find the modifiers for level==0, we can offer
    // an ~infinite supply, which is not very workable.
    // What we do instead, is special case the empty set of modifiers for
    // this purpose. If the empty set isn't explicit mapped to a level, we
    // take it to map to Level 1.
    // This is almost always what we want. If applicable, given it priority
    // over other ways to generate the level.
    if level == 0 {
        let mut empty_mapped = false;
        for entry in &type_.entries {
            if count >= masks_size {
                break;
            }
            if entry_is_active(entry) && entry.mods.mask == 0 {
                empty_mapped = true;
                break;
            }
        }
        if !empty_mapped && count < masks_size {
            masks_out[count] = 0;
            count += 1;
        }
    }

    // Now search explicit mappings.
    for entry in &type_.entries {
        if count >= masks_size {
            break;
        }
        if entry_is_active(entry) && entry.level == level {
            masks_out[count] = entry.mods.mask;
            count += 1;
        }
    }

    count
}

/// `xkb_keymap_key_get_level`.
pub fn xkb_keymap_key_get_level<'a>(
    keymap: &'a Keymap,
    key: &'a Key,
    layout: LayoutIndex,
    level: LevelIndex,
) -> Option<&'a Level> {
    let layout = XkbWrapGroupIntoRange(
        layout as i32,
        key.num_groups(),
        key.out_of_range_group_action,
        key.out_of_range_group_number,
    );
    if layout == XKB_LAYOUT_INVALID {
        return None;
    }

    if level >= XkbKeyNumLevels(keymap, key, layout) {
        return None;
    }

    Some(&key.groups[layout as usize].levels[level as usize])
}

/// As below, but takes an explicit layout/level rather than state
/// (`xkb_keymap_key_get_syms_by_level`; the count is the slice length).
pub fn xkb_keymap_key_get_syms_by_level(
    keymap: &Keymap,
    kc: Keycode,
    layout: LayoutIndex,
    level: LevelIndex,
) -> &[Keysym] {
    let Some(key) = XkbKey(keymap, kc) else {
        return &[];
    };

    match xkb_keymap_key_get_level(keymap, key, layout, level) {
        None => &[],
        Some(leveli) => leveli.syms(),
    }
}

pub fn xkb_keymap_min_keycode(keymap: &Keymap) -> Keycode {
    keymap.min_key_code
}

pub fn xkb_keymap_max_keycode(keymap: &Keymap) -> Keycode {
    keymap.max_key_code
}

/// `xkb_keymap_key_for_each`.
pub fn xkb_keymap_key_for_each(keymap: &Keymap, mut iter: impl FnMut(&Keymap, Keycode)) {
    for key in xkb_keys_foreach(keymap) {
        iter(keymap, key.keycode);
    }
}

/// `xkb_keymap_key_get_name`.
pub fn xkb_keymap_key_get_name(keymap: &Keymap, kc: Keycode) -> Option<Rc<str>> {
    let key = XkbKey(keymap, kc)?;
    xkb_atom_text(&keymap.ctx, key.name)
}

/// `xkb_keymap_key_by_name`.
pub fn xkb_keymap_key_by_name(keymap: &Keymap, name: &str) -> Keycode {
    let mut atom = xkb_atom_lookup(&keymap.ctx, name);
    if atom != XKB_ATOM_NONE {
        for alias in &keymap.key_aliases {
            if alias.alias == atom {
                atom = alias.real;
            }
        }
    }

    if atom == XKB_ATOM_NONE {
        return XKB_KEYCODE_INVALID;
    }

    for key in xkb_keys_foreach(keymap) {
        if key.name == atom {
            return key.keycode;
        }
    }

    XKB_KEYCODE_INVALID
}

/// Simple boolean specifying whether or not the key should repeat.
pub fn xkb_keymap_key_repeats(keymap: &Keymap, kc: Keycode) -> bool {
    match XkbKey(keymap, kc) {
        None => false,
        Some(key) => key.repeats,
    }
}
