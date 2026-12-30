// Ported from libxkbcommon 1.13.2 (MIT):
//   src/state.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// For HPND:
// Copyright (c) 1993 by Silicon Graphics Computer Systems, Inc.
//
// For MIT:
// Copyright © 2012 Intel Corporation
// Copyright © 2012 Ran Benita <ran234@gmail.com>
//
// SPDX-License-Identifier: HPND AND MIT
//
// Author: Daniel Stone <daniel@fooishbar.org>
//
// This is a bastardised version of xkbActions.c from the X server which
// does not support, for the moment:
//   - AccessX sticky/debounce/etc (will come later)
//   - pointer keys (may come later)
//   - key redirects (unlikely)
//   - messages (very unlikely)
//
// PORT: `struct xkb_state` is `State`: an `Rc<Keymap>` plus a `RefCell` with the mutable part, shared
// PORT: as `Rc<State>` like `Context` (`xkb_state_ref`/`unref` are `Rc::clone`/drop). The public
// PORT: functions take `&State`.
// PORT: the filter key pointer is a `FilterKey` (keycode or one of the synthetic keys); filter
// PORT: callbacks get the keymap, the state core (everything but the filters) and the filter.
// PORT: `xkb_filter_result` keeps the upstream value order; callers compare the enum.
// PORT: synthetic keys (`update_latch_modifiers`, `update_latch_group`) are `KeyRef` variants
// PORT: instead of fake `struct xkb_key` values; their only action is the internal one.
// PORT: `union group_latch_priv` is shifts and masks in a `u32` (low 2 bits: latch, high 30:
// PORT: signed group delta).
// PORT: `xkb_state_key_get_syms` returns a slice into the keymap; when a level has uppercase
// PORT: syms (`has_upper`), `Level::syms` holds the lower-case syms followed by the same
// PORT: number of upper-case syms, as the C array does, and the sym count is half its length.
// PORT: the variadic `xkb_state_mod_indices_are_active` and `xkb_state_mod_names_are_active`
// PORT: take slices (a `XKB_MOD_INVALID` index ends the list, as the C sentinel does).
// PORT: `xkb_state_key_get_utf8` keeps the buffer semantics; `xkb_state_key_get_utf8_string`
// PORT: is an owned-string convenience.

//! Keyboard state: modifiers, layouts, LEDs, key events, serialization and consumed modifiers.

use std::cell::RefCell;
use std::ptr;
use std::rc::Rc;

use crate::atom::XKB_ATOM_NONE;
use crate::keymap::{
    _ACTION_TYPE_NUM_ENTRIES, ACTION_ABSOLUTE_SWITCH, ACTION_LATCH_ON_PRESS, ACTION_LATCH_TO_LOCK,
    ACTION_LOCK_CLEAR, ACTION_LOCK_NO_LOCK, ACTION_LOCK_NO_UNLOCK, ACTION_LOCK_ON_RELEASE,
    ACTION_TYPE_CTRL_LOCK, ACTION_TYPE_CTRL_SET, ACTION_TYPE_GROUP_LATCH, ACTION_TYPE_GROUP_LOCK,
    ACTION_TYPE_GROUP_SET, ACTION_TYPE_INTERNAL, ACTION_TYPE_MOD_LATCH, ACTION_TYPE_MOD_LOCK,
    ACTION_TYPE_MOD_SET, ACTION_TYPE_NONE, ACTION_TYPE_PTR_BUTTON, ACTION_TYPE_PTR_LOCK,
    ACTION_TYPE_SWITCH_VT, ACTION_TYPE_TERMINATE, ACTION_TYPE_VOID, ACTION_UNLOCK_ON_PRESS, Action,
    ActionFlags, INTERNAL_BREAKS_GROUP_LATCH, INTERNAL_BREAKS_MOD_LATCH, InternalAction,
    InternalActionFlags, Key, KeyTypeEntry, Keymap, Level, MOD_REAL_MASK_ALL, RANGE_WRAP,
    XKB_MAX_GROUPS, XKB_MAX_MODS, XKB_MOD_INDEX_CAPS, XKB_MOD_INDEX_CTRL, XkbKey, entry_is_active,
    xkb_keymap_key_get_level, xkb_keymap_layout_get_index, xkb_keymap_led_get_index,
    xkb_keymap_mod_get_index, xkb_keymap_num_layouts_for_key, xkb_keymap_num_mods,
    xkb_leds_enumerate, xkb_vmods_enumerate,
};
use crate::keymap_priv::{
    XkbLevelsSameSyms, XkbWrapGroupIntoRange, xkb_keymap_key_get_actions_by_level,
};
use crate::keysym::XKB_KEYSYM_UTF8_MAX_SIZE;
use crate::keysym_case_mappings::xkb_keysym_to_upper;
use crate::keysym_utf::{xkb_keysym_to_utf8, xkb_keysym_to_utf32};
use crate::messages_codes::XKB_LOG_MESSAGE_NO_ID;
use crate::utf8::is_valid_utf8;
use crate::utils::one_bit_set;
use crate::xkbcommon::xkbcommon::{
    ConsumedMode, KeyDirection, Keycode, Keysym, LayoutIndex, LayoutMask, LedIndex, LevelIndex,
    ModIndex, ModMask, StateComponent, StateMatch, XKB_CONSUMED_MODE_GTK, XKB_CONSUMED_MODE_XKB,
    XKB_KEY_DOWN, XKB_KEY_UP, XKB_KEYMAP_FORMAT_TEXT_V1, XKB_LAYOUT_INVALID, XKB_LED_INVALID,
    XKB_LEVEL_INVALID, XKB_MOD_INVALID, XKB_STATE_LAYOUT_DEPRESSED, XKB_STATE_LAYOUT_EFFECTIVE,
    XKB_STATE_LAYOUT_LATCHED, XKB_STATE_LAYOUT_LOCKED, XKB_STATE_MATCH_ANY,
    XKB_STATE_MATCH_NON_EXCLUSIVE, XKB_STATE_MODS_DEPRESSED, XKB_STATE_MODS_EFFECTIVE,
    XKB_STATE_MODS_LATCHED, XKB_STATE_MODS_LOCKED,
};
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

/// Which key a filter was created for (`const struct xkb_key *key` of `struct xkb_filter`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FilterKey {
    /// `NULL`
    #[default]
    None,
    /// A key of the keymap, by keycode.
    Real(Keycode),
    /// `synthetic_key`
    Synthetic,
}

/// A key that can be fed to the filters: a real key or one of the synthetic keys.
#[derive(Clone, Copy)]
enum KeyRef<'a> {
    Real(&'a Key),
    /// `synthetic_key`: no groups.
    Synthetic,
    /// `synthetic_key_break_mod_latch`: one level with an internal action breaking the
    /// modifier latches that are in the given mask.
    BreakModLatch(ModMask),
    /// `synthetic_key_break_group_latch`.
    BreakGroupLatch,
}

impl KeyRef<'_> {
    fn id(&self) -> FilterKey {
        match self {
            KeyRef::Real(key) => FilterKey::Real(key.keycode),
            KeyRef::Synthetic => FilterKey::Synthetic,
            // Never stored in a filter: internal actions create none.
            KeyRef::BreakModLatch(_) | KeyRef::BreakGroupLatch => FilterKey::None,
        }
    }
}

/// `enum xkb_filter_result`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilterResult {
    /// The event is consumed by the filters.
    ///
    /// An event is always processed by all filters, but any filter can
    /// prevent it from being processed further by consuming it.
    Consume,
    /// The event may continue to be processed as far as this filter is
    /// concerned.
    Continue,
}

type FilterFunc =
    fn(&Keymap, &mut StateCore, &mut Filter, KeyRef<'_>, KeyDirection) -> FilterResult;
type FilterNew = fn(&mut StateCore, &mut Filter);

/// `struct xkb_filter`.
#[derive(Clone, Copy, Default)]
struct Filter {
    action: Action,
    key: FilterKey,
    priv_: u32,
    func: Option<FilterFunc>,
    refcnt: i32,
}

/// `struct state_components`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StateComponents {
    // These may be negative, because of -1 group actions.
    /// depressed
    base_group: i32,
    latched_group: i32,
    locked_group: i32,
    /// effective
    group: LayoutIndex,

    /// depressed
    base_mods: ModMask,
    latched_mods: ModMask,
    locked_mods: ModMask,
    /// effective
    mods: ModMask,

    leds: u32,
}

/// The part of `struct xkb_state` that the filters read and write.
#[derive(Clone, Debug)]
struct StateCore {
    // Before updating the state, we keep a copy of just this struct. This
    // allows us to report which components of the state have changed.
    components: StateComponents,

    // At each event, we accumulate all the needed modifications to the base
    // modifiers, and apply them at the end. These keep track of this state.
    set_mods: ModMask,
    clear_mods: ModMask,

    // We mustn't clear a base modifier if there's another depressed key
    // which affects it, e.g. given this sequence
    // < Left Shift down, Right Shift down, Left Shift Up >
    // the modifier should still be set. This keeps the count.
    mod_key_count: [i16; XKB_MAX_MODS as usize],
}

#[derive(Default)]
struct StateInner {
    core: StateCore,
    filters: Vec<Filter>,
}

impl Default for StateCore {
    fn default() -> Self {
        Self {
            components: StateComponents::default(),
            set_mods: 0,
            clear_mods: 0,
            mod_key_count: [0; XKB_MAX_MODS as usize],
        }
    }
}

/// `struct xkb_state`.
pub struct State {
    inner: RefCell<StateInner>,
    keymap: Rc<Keymap>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("core", &self.inner.borrow().core)
            .finish_non_exhaustive()
    }
}

fn get_entry_for_mods(keymap: &Keymap, type_index: usize, mods: ModMask) -> Option<&KeyTypeEntry> {
    let type_ = &keymap.types[type_index];
    type_
        .entries
        .iter()
        .find(|entry| entry_is_active(entry) && entry.mods.mask == mods)
}

fn get_entry_for_key_state<'a>(
    keymap: &'a Keymap,
    core: &StateCore,
    key: &Key,
    group: LayoutIndex,
) -> Option<&'a KeyTypeEntry> {
    let type_index = key.groups[group as usize].type_;
    let active_mods = core.components.mods & keymap.types[type_index].mods.mask;
    get_entry_for_mods(keymap, type_index, active_mods)
}

fn state_key_get_level(
    keymap: &Keymap,
    core: &StateCore,
    key: &Key,
    layout: LayoutIndex,
) -> LevelIndex {
    if layout >= key.num_groups() {
        return XKB_LEVEL_INVALID;
    }

    // If we don't find an explicit match the default is 0.
    match get_entry_for_key_state(keymap, core, key, layout) {
        Some(entry) => entry.level,
        None => 0,
    }
}

/// Returns the level to use for the given key and state, or
/// `XKB_LEVEL_INVALID`.
pub fn xkb_state_key_get_level(state: &State, kc: Keycode, layout: LayoutIndex) -> LevelIndex {
    match XkbKey(&state.keymap, kc) {
        Some(key) => state_key_get_level(&state.keymap, &state.inner.borrow().core, key, layout),
        None => XKB_LEVEL_INVALID,
    }
}

fn state_key_get_layout(core: &StateCore, key: &Key) -> LayoutIndex {
    const _: () = assert!(XKB_MAX_GROUPS < i32::MAX as u32, "Max groups don't fit");
    XkbWrapGroupIntoRange(
        core.components.group as i32,
        key.num_groups(),
        key.out_of_range_group_action,
        key.out_of_range_group_number,
    )
}

/// Returns the layout to use for the given key and state, taking
/// wrapping/clamping/etc into account, or `XKB_LAYOUT_INVALID`.
pub fn xkb_state_key_get_layout(state: &State, kc: Keycode) -> LayoutIndex {
    match XkbKey(&state.keymap, kc) {
        Some(key) => state_key_get_layout(&state.inner.borrow().core, key),
        None => XKB_LAYOUT_INVALID,
    }
}

/// Empty action used for empty levels.
const DUMMY_ACTION: Action = Action {
    type_: ACTION_TYPE_NONE,
    flags: 0,
    mods: crate::keymap::ModAction {
        mods: crate::keymap::Mods { mods: 0, mask: 0 },
    },
    group: crate::keymap::GroupAction { group: 0 },
    ctrls: crate::keymap::ControlsAction { ctrls: 0 },
    dflt: crate::keymap::PointerDefaultAction { value: 0 },
    screen: crate::keymap::SwitchScreenAction { screen: 0 },
    ptr: crate::keymap::PointerAction { x: 0, y: 0 },
    btn: crate::keymap::PointerButtonAction {
        count: 0,
        button: 0,
    },
    priv_: crate::keymap::PrivateAction { data: [0; 7] },
    internal: InternalAction {
        flags: 0,
        clear_latched_mods: 0,
    },
};

/// The actions of a key for the current state.
enum KeyActions<'a> {
    Slice(&'a [Action]),
    One(Action),
}

impl KeyActions<'_> {
    fn as_slice(&self) -> &[Action] {
        match self {
            KeyActions::Slice(s) => s,
            KeyActions::One(a) => std::slice::from_ref(a),
        }
    }
}

fn internal_action(flags: InternalActionFlags, clear_latched_mods: ModMask) -> Action {
    Action {
        type_: ACTION_TYPE_INTERNAL,
        internal: InternalAction {
            flags,
            clear_latched_mods,
        },
        ..DUMMY_ACTION
    }
}

fn xkb_key_get_actions<'a>(
    keymap: &'a Keymap,
    core: &StateCore,
    key: KeyRef<'a>,
) -> KeyActions<'a> {
    let key = match key {
        KeyRef::Real(key) => key,
        // Layout is invalid: no group.
        KeyRef::Synthetic => return KeyActions::One(DUMMY_ACTION),
        // One group, one level, always selected.
        KeyRef::BreakModLatch(clear) => {
            return KeyActions::One(internal_action(INTERNAL_BREAKS_MOD_LATCH, clear));
        }
        KeyRef::BreakGroupLatch => {
            return KeyActions::One(internal_action(INTERNAL_BREAKS_GROUP_LATCH, 0));
        }
    };
    let layout = state_key_get_layout(core, key);
    let level = state_key_get_level(keymap, core, key, layout);
    if level != XKB_LEVEL_INVALID {
        let actions = xkb_keymap_key_get_actions_by_level(keymap, Some(key), layout, level);
        if !actions.is_empty() {
            return KeyActions::Slice(actions);
        }
    }

    // Use a dummy action if no corresponding level was found or if it is empty.
    // This is required e.g. to handle latches properly.
    KeyActions::One(DUMMY_ACTION)
}

fn xkb_filter_new(filters: &mut Vec<Filter>) -> &mut Filter {
    // Use available slot
    let index = match filters.iter().position(|f| f.func.is_none()) {
        Some(index) => index,
        None => {
            // No available slot: resize the filters array
            filters.push(Filter::default());
            filters.len() - 1
        }
    };

    let filter = &mut filters[index];
    filter.refcnt = 1;
    filter
}

// ===================================================================

/// Modify a group component, depending on the `ACTION_ABSOLUTE_SWITCH` flag.
fn apply_group_delta(filter: &Filter, component: &mut i32) {
    if filter.action.flags & ACTION_ABSOLUTE_SWITCH != 0 {
        *component = filter.action.group.group;
    } else {
        *component = component.wrapping_add(filter.action.group.group);
    }
}

fn xkb_filter_group_set_new(core: &mut StateCore, filter: &mut Filter) {
    filter.priv_ = core.components.base_group as u32;
    apply_group_delta(filter, &mut core.components.base_group);
}

fn xkb_filter_group_set_func(
    _keymap: &Keymap,
    core: &mut StateCore,
    filter: &mut Filter,
    key: KeyRef<'_>,
    direction: KeyDirection,
) -> FilterResult {
    if key.id() != filter.key {
        filter.action.flags &= !ACTION_LOCK_CLEAR;
        return FilterResult::Continue;
    }

    if direction == XKB_KEY_DOWN {
        filter.refcnt += 1;
        return FilterResult::Consume;
    } else {
        filter.refcnt -= 1;
        if filter.refcnt > 0 {
            return FilterResult::Consume;
        }
    }

    core.components.base_group = filter.priv_ as i32;

    if filter.action.flags & ACTION_LOCK_CLEAR != 0 {
        core.components.locked_group = 0;
    }

    filter.func = None;
    FilterResult::Continue
}

fn xkb_filter_group_lock_new(core: &mut StateCore, filter: &mut Filter) {
    if filter.action.flags & ACTION_LOCK_ON_RELEASE != 0 {
        // Lock on key release: do nothing on key press.
        //
        // This is a keymap format v2 extension.
    } else {
        // Lock on key press
        apply_group_delta(filter, &mut core.components.locked_group);
    }
}

fn xkb_filter_group_lock_func(
    _keymap: &Keymap,
    core: &mut StateCore,
    filter: &mut Filter,
    key: KeyRef<'_>,
    direction: KeyDirection,
) -> FilterResult {
    if key.id() != filter.key {
        if filter.action.flags & ACTION_LOCK_ON_RELEASE != 0 && direction == XKB_KEY_DOWN {
            // Another key has been pressed after the locking key:
            // cancel group lock on release.
            //
            // This is a keymap v2 extension.
            filter.action.flags &= !ACTION_LOCK_ON_RELEASE;
        }
        return FilterResult::Continue;
    }

    if direction == XKB_KEY_DOWN {
        filter.refcnt += 1;
        return FilterResult::Consume;
    }
    filter.refcnt -= 1;
    if filter.refcnt > 0 {
        return FilterResult::Consume;
    }

    if filter.action.flags & ACTION_LOCK_ON_RELEASE != 0 {
        // Lock on key release
        //
        // This is a keymap v2 extension.
        apply_group_delta(filter, &mut core.components.locked_group);
    } else {
        // Lock on key press: do nothing on key release.
    }
    filter.func = None;
    FilterResult::Continue
}

fn xkb_action_breaks_latch(action: &Action, flag: InternalActionFlags, mask: ModMask) -> bool {
    match action.type_ {
        ACTION_TYPE_NONE
        | ACTION_TYPE_VOID
        | ACTION_TYPE_PTR_BUTTON
        | ACTION_TYPE_PTR_LOCK
        | ACTION_TYPE_CTRL_SET
        | ACTION_TYPE_CTRL_LOCK
        | ACTION_TYPE_SWITCH_VT
        | ACTION_TYPE_TERMINATE => true,
        ACTION_TYPE_INTERNAL => {
            (action.internal.flags & flag) != 0
                && (action.internal.clear_latched_mods & mask) == mask
        }
        _ => {
            // Ensure to not miss `xkb_action_type` updates
            const _: () = assert!(
                ACTION_TYPE_INTERNAL == 18 && ACTION_TYPE_INTERNAL + 1 == _ACTION_TYPE_NUM_ENTRIES,
                "Missing action type"
            );
            false
        }
    }
}

/// `enum xkb_key_latch_state`.
const NO_LATCH: u32 = 0;
const LATCH_KEY_DOWN: u32 = 1;
const LATCH_PENDING: u32 = 2;
const _KEY_LATCH_STATE_NUM_ENTRIES: u32 = 3;

const MAX_XKB_KEY_LATCH_STATE_LOG2: u32 = 2;
const _: () = assert!(
    _KEY_LATCH_STATE_NUM_ENTRIES <= (1 << MAX_XKB_KEY_LATCH_STATE_LOG2)
        && -(XKB_MAX_GROUPS as i64) >= (i32::MIN >> MAX_XKB_KEY_LATCH_STATE_LOG2) as i64
        && XKB_MAX_GROUPS as i64 <= (i32::MAX >> MAX_XKB_KEY_LATCH_STATE_LOG2) as i64,
    "Cannot represent priv field of the group latch filter"
);

/// `union group_latch_priv`: holds the latch state *and* the group delta.
#[derive(Clone, Copy)]
struct GroupLatchPriv {
    /// `enum xkb_key_latch_state`
    latch: u32,
    /// signed, 30 bits
    group_delta: i32,
}

impl GroupLatchPriv {
    fn pack(self) -> u32 {
        (self.latch & ((1 << MAX_XKB_KEY_LATCH_STATE_LOG2) - 1))
            | ((self.group_delta as u32) << MAX_XKB_KEY_LATCH_STATE_LOG2)
    }

    fn unpack(priv_: u32) -> Self {
        Self {
            latch: priv_ & ((1 << MAX_XKB_KEY_LATCH_STATE_LOG2) - 1),
            group_delta: (priv_ as i32) >> MAX_XKB_KEY_LATCH_STATE_LOG2,
        }
    }
}

fn xkb_filter_group_latch_new(core: &mut StateCore, filter: &mut Filter) {
    let group_delta = if filter.action.flags & ACTION_ABSOLUTE_SWITCH != 0 {
        filter
            .action
            .group
            .group
            .wrapping_sub(core.components.base_group)
    } else {
        filter.action.group.group
    };
    filter.priv_ = GroupLatchPriv {
        latch: LATCH_KEY_DOWN,
        group_delta,
    }
    .pack();
    // Like group set
    apply_group_delta(filter, &mut core.components.base_group);
}

fn xkb_filter_group_latch_func(
    keymap: &Keymap,
    core: &mut StateCore,
    filter: &mut Filter,
    key: KeyRef<'_>,
    direction: KeyDirection,
) -> FilterResult {
    let mut priv_ = GroupLatchPriv::unpack(filter.priv_);
    let mut latch = priv_.latch;

    if direction == XKB_KEY_DOWN {
        let key_actions = xkb_key_get_actions(keymap, core, key);
        let actions = key_actions.as_slice();

        if latch == LATCH_KEY_DOWN {
            // Another key was pressed while we've still got the latching key
            // held down.
            //
            // The exact behavior depends on the keymap format version.
            // It results in either:
            // - No change.
            // - Prevent the latch to trigger and keep the base group set by
            //   xkb_filter_group_latch_new(), until the latch key is
            //   released.
            if keymap.format == XKB_KEYMAP_FORMAT_TEXT_V1 {
                // Keymap v1: unconditionally prevent the latch to trigger.
                latch = NO_LATCH;
            } else {
                // Keymap v2+: prevent the latch to trigger only if some of the
                // pressed key's actions breaks latches, mirroring the behavior
                // in the LATCH_PENDING state.
                //
                // This is an extension to the X11 XKB protocol.
                for action in actions {
                    if xkb_action_breaks_latch(action, INTERNAL_BREAKS_GROUP_LATCH, 0) {
                        latch = NO_LATCH;
                        break;
                    }
                }
            }
        } else if latch == LATCH_PENDING {
            // If this is a new keypress and we're awaiting our single latched
            // keypress, then either break the latch if any random key is
            // pressed, or promote it to a lock if it's the same group delta &
            // flags and latchToLock option is enabled.
            for action in actions {
                if action.type_ == ACTION_TYPE_GROUP_LATCH
                    && action.group.group == filter.action.group.group
                    && action.flags == filter.action.flags
                {
                    filter.action = *action;
                    if filter.action.flags & ACTION_LATCH_TO_LOCK != 0
                        && filter.action.group.group != 0
                    {
                        // Promote to lock
                        filter.action.type_ = ACTION_TYPE_GROUP_LOCK;
                        filter.func = Some(xkb_filter_group_lock_func);
                        xkb_filter_group_lock_new(core, filter);
                        core.components.latched_group = core
                            .components
                            .latched_group
                            .wrapping_sub(priv_.group_delta);
                        filter.key = key.id();
                        // XXX beep beep!
                        return FilterResult::Consume;
                    }
                    // Do nothing if `latchToLock` option is not activated; if
                    // the latch is not broken by the following actions and the
                    // key is not consumed, then another latch filter will be
                    // created.
                    continue;
                } else if xkb_action_breaks_latch(action, INTERNAL_BREAKS_GROUP_LATCH, 0) {
                    // Breaks the latch
                    core.components.latched_group = core
                        .components
                        .latched_group
                        .wrapping_sub(priv_.group_delta);
                    filter.func = None;
                    return FilterResult::Continue;
                }
            }
        } else {
            // Ignore press in NO_LATCH state
            debug_assert!(latch == NO_LATCH);
        }
    } else if direction == XKB_KEY_UP && key.id() == filter.key {
        // Our key got released.  If we've set it to clear locks, and we
        // currently have a group locked, then release it and
        // don't actually latch.  Else we've actually hit the latching
        // stage, so set PENDING and move our group from base to
        // latched.
        if filter.action.flags & ACTION_LOCK_CLEAR != 0 && core.components.locked_group != 0 {
            if latch == LATCH_PENDING {
                core.components.latched_group = core
                    .components
                    .latched_group
                    .wrapping_sub(priv_.group_delta);
            } else {
                core.components.base_group =
                    core.components.base_group.wrapping_sub(priv_.group_delta);
            }
            core.components.locked_group = 0;
            filter.func = None;
        }
        // Broken latch
        else if latch == NO_LATCH {
            core.components.base_group = core.components.base_group.wrapping_sub(priv_.group_delta);
            filter.func = None;
        }
        // We may already have reached the latch state if pressing the
        // key multiple times without latch-to-lock enabled.
        else if latch == LATCH_KEY_DOWN {
            latch = LATCH_PENDING;
            // Switch from set to latch
            core.components.base_group = core.components.base_group.wrapping_sub(priv_.group_delta);
            core.components.latched_group = core
                .components
                .latched_group
                .wrapping_add(priv_.group_delta);
            // XXX beep beep!
        }
    } else {
        // Ignore release of other keys
    }

    priv_.latch = latch;
    filter.priv_ = priv_.pack();

    FilterResult::Continue
}

fn xkb_filter_mod_set_new(core: &mut StateCore, filter: &mut Filter) {
    let unlock: ActionFlags = ACTION_UNLOCK_ON_PRESS | ACTION_LOCK_CLEAR;
    if filter.action.flags & unlock == unlock {
        // Unlock on press
        //
        // This is a keymap v2 extension.
        filter.priv_ = filter.action.mods.mods.mask & !core.components.locked_mods;
        core.components.locked_mods &= !filter.action.mods.mods.mask;
    } else {
        filter.priv_ = filter.action.mods.mods.mask;
    }

    core.set_mods |= filter.priv_;
}

fn xkb_filter_mod_set_func(
    _keymap: &Keymap,
    core: &mut StateCore,
    filter: &mut Filter,
    key: KeyRef<'_>,
    direction: KeyDirection,
) -> FilterResult {
    if key.id() != filter.key {
        filter.action.flags &= !ACTION_LOCK_CLEAR;
        return FilterResult::Continue;
    }

    if direction == XKB_KEY_DOWN {
        filter.refcnt += 1;
        return FilterResult::Consume;
    } else {
        filter.refcnt -= 1;
        if filter.refcnt > 0 {
            return FilterResult::Consume;
        }
    }

    core.clear_mods |= filter.priv_;
    let unlock: ActionFlags = ACTION_UNLOCK_ON_PRESS | ACTION_LOCK_CLEAR;
    if filter.action.flags & unlock == ACTION_LOCK_CLEAR {
        core.components.locked_mods &= !filter.action.mods.mods.mask;
    }

    filter.func = None;
    FilterResult::Continue
}

fn xkb_filter_mod_lock_new(core: &mut StateCore, filter: &mut Filter) {
    filter.priv_ = core.components.locked_mods & filter.action.mods.mods.mask;

    if filter.priv_ != 0 && filter.action.flags & ACTION_UNLOCK_ON_PRESS != 0 {
        // Some of the target modifiers were locked before key press: unlock.
        //
        // This is a keymap v2 extension: unlock-on-press.
        if filter.action.flags & ACTION_LOCK_NO_UNLOCK == 0 {
            core.components.locked_mods &= !filter.priv_;
        }
        // No further action: cancel filter
        filter.func = None;
    } else {
        // Set base mods; lock mods if relevant (XKB 1.0 spec)
        core.set_mods |= filter.action.mods.mods.mask;
        if filter.action.flags & ACTION_LOCK_NO_LOCK == 0 {
            core.components.locked_mods |= filter.action.mods.mods.mask;
        }
    }
}

fn xkb_filter_mod_lock_func(
    _keymap: &Keymap,
    core: &mut StateCore,
    filter: &mut Filter,
    key: KeyRef<'_>,
    direction: KeyDirection,
) -> FilterResult {
    if key.id() != filter.key {
        return FilterResult::Continue;
    }

    if direction == XKB_KEY_DOWN {
        filter.refcnt += 1;
        return FilterResult::Consume;
    }
    filter.refcnt -= 1;
    if filter.refcnt > 0 {
        return FilterResult::Consume;
    }

    core.clear_mods |= filter.action.mods.mods.mask;
    if filter.action.flags & ACTION_LOCK_NO_UNLOCK == 0 {
        core.components.locked_mods &= !filter.priv_;
    }

    filter.func = None;
    FilterResult::Continue
}

fn xkb_filter_mod_latch_new(core: &mut StateCore, filter: &mut Filter) {
    // Latch-on-press + clear-locks imply unlock-on-press
    let unlock_on_press: ActionFlags = ACTION_UNLOCK_ON_PRESS | ACTION_LATCH_ON_PRESS;

    if filter.action.flags & ACTION_LOCK_CLEAR != 0
        && filter.action.flags & unlock_on_press != 0
        && (core.components.locked_mods & filter.action.mods.mods.mask)
            == filter.action.mods.mods.mask
    {
        // Unlock on press
        //
        // This is a keymap v2 extension: clear locks and do not latch.
        core.components.locked_mods &= !filter.action.mods.mods.mask;
        filter.func = None;
    } else if filter.action.flags & ACTION_LATCH_ON_PRESS != 0 {
        // Latch on key press
        //
        // This is a keymap format v2 extension.
        filter.priv_ = LATCH_PENDING;
        core.components.latched_mods |= filter.action.mods.mods.mask;
        // XXX beep beep!
    } else {
        // XKB standard latch action
        filter.priv_ = LATCH_KEY_DOWN;
        core.set_mods |= filter.action.mods.mods.mask;
    }
}

fn xkb_filter_mod_latch_func(
    keymap: &Keymap,
    core: &mut StateCore,
    filter: &mut Filter,
    key: KeyRef<'_>,
    direction: KeyDirection,
) -> FilterResult {
    let mut latch = filter.priv_;

    if direction == XKB_KEY_DOWN {
        let key_actions = xkb_key_get_actions(keymap, core, key);
        let actions = key_actions.as_slice();

        if latch == LATCH_KEY_DOWN {
            // Another key was pressed while we've still got the latching key
            // held down.
            //
            // The exact behavior depends on the keymap format version.
            // It results in either:
            // - No change.
            // - Prevent the latch to trigger and keep the base modifiers set
            //   by xkb_filter_mod_latch_new(), until the latch key is released.
            if keymap.format == XKB_KEYMAP_FORMAT_TEXT_V1 {
                // Keymap v1: unconditionally prevent the latch to trigger.
                latch = NO_LATCH;
            } else {
                // Keymap v2+: prevent the latch to trigger only if some of the
                // pressed key's actions breaks latches, mirroring the behavior
                // in the LATCH_PENDING state.
                //
                // This is an extension to the X11 XKB protocol.
                for action in actions {
                    if xkb_action_breaks_latch(
                        action,
                        INTERNAL_BREAKS_MOD_LATCH,
                        filter.action.mods.mods.mask,
                    ) {
                        latch = NO_LATCH;
                        break;
                    }
                }
            }
        } else if latch == LATCH_PENDING {
            // If this is a new keypress and we're awaiting our single latched
            // keypress, then either break the latch if any random key is pressed,
            // or promote it to a lock or plain base set if it's the same
            // modifier.
            for action in actions {
                if action.type_ == ACTION_TYPE_MOD_LATCH
                    && action.flags == filter.action.flags
                    && action.mods.mods.mask == filter.action.mods.mods.mask
                {
                    filter.action = *action;
                    if filter.action.flags & ACTION_LATCH_TO_LOCK != 0 {
                        // Mutate the action to LockMods()
                        filter.action.type_ = ACTION_TYPE_MOD_LOCK;
                        filter.func = Some(xkb_filter_mod_lock_func);
                        xkb_filter_mod_lock_new(core, filter);
                    } else {
                        // Mutate the action to SetMods()
                        filter.action.type_ = ACTION_TYPE_MOD_SET;
                        filter.func = Some(xkb_filter_mod_set_func);
                        xkb_filter_mod_set_new(core, filter);
                    }
                    filter.key = key.id();
                    // Clear latches
                    core.components.latched_mods &= !filter.action.mods.mods.mask;
                    // XXX beep beep!
                    return FilterResult::Consume;
                } else if xkb_action_breaks_latch(
                    action,
                    INTERNAL_BREAKS_MOD_LATCH,
                    filter.action.mods.mods.mask,
                ) {
                    // XXX: This may be totally broken, we might need to break the
                    //      latch in the next run after this press?
                    core.components.latched_mods &= !filter.action.mods.mods.mask;
                    filter.func = None;
                    return FilterResult::Continue;
                }
            }
        } else {
            // Ignore press in NO_LATCH state
            debug_assert!(latch == NO_LATCH);
        }
    } else if direction == XKB_KEY_UP && key.id() == filter.key {
        // Our key got released.  If we've set it to clear locks, and we
        // currently have the same modifiers locked, then release them and
        // don't actually latch.  Else we've actually hit the latching
        // stage, so set PENDING and move our modifier from base to
        // latched.

        // Latch-on-press + clear-locks imply unlock-on-press
        let unlock_on_press: ActionFlags = ACTION_UNLOCK_ON_PRESS | ACTION_LATCH_ON_PRESS;

        if filter.action.flags & ACTION_LOCK_CLEAR != 0
            && filter.action.flags & unlock_on_press == 0
            && (core.components.locked_mods & filter.action.mods.mods.mask)
                == filter.action.mods.mods.mask
        {
            // XXX: We might be a bit overenthusiastic about clearing
            //      mods other filters have set here?
            if latch == LATCH_PENDING {
                core.components.latched_mods &= !filter.action.mods.mods.mask;
            } else {
                core.clear_mods |= filter.action.mods.mods.mask;
            }
            core.components.locked_mods &= !filter.action.mods.mods.mask;
            filter.func = None;
        } else if latch == NO_LATCH {
            // Broken latch
            core.clear_mods |= filter.action.mods.mods.mask;
            filter.func = None;
        } else if filter.action.flags & ACTION_LATCH_ON_PRESS == 0 {
            latch = LATCH_PENDING;
            core.clear_mods |= filter.action.mods.mods.mask;
            core.components.latched_mods |= filter.action.mods.mods.mask;
            // XXX beep beep!
        }
    } else {
        // Ignore release of other keys
    }

    filter.priv_ = latch;

    FilterResult::Continue
}

/// `filter_action_funcs[type]`: the constructor and the callback of a filter action type.
fn filter_action_funcs(type_: u32) -> Option<(FilterNew, FilterFunc)> {
    match type_ {
        ACTION_TYPE_MOD_SET => Some((xkb_filter_mod_set_new, xkb_filter_mod_set_func)),
        ACTION_TYPE_MOD_LATCH => Some((xkb_filter_mod_latch_new, xkb_filter_mod_latch_func)),
        ACTION_TYPE_MOD_LOCK => Some((xkb_filter_mod_lock_new, xkb_filter_mod_lock_func)),
        ACTION_TYPE_GROUP_SET => Some((xkb_filter_group_set_new, xkb_filter_group_set_func)),
        ACTION_TYPE_GROUP_LATCH => Some((xkb_filter_group_latch_new, xkb_filter_group_latch_func)),
        ACTION_TYPE_GROUP_LOCK => Some((xkb_filter_group_lock_new, xkb_filter_group_lock_func)),
        _ => None,
    }
}

/// Applies any relevant filters to the key, first from the list of filters
/// that are currently active, then if no filter has claimed the key, possibly
/// apply a new filter from the key action.
fn xkb_filter_apply_all(
    keymap: &Keymap,
    inner: &mut StateInner,
    key: KeyRef<'_>,
    direction: KeyDirection,
) {
    let StateInner { core, filters } = inner;

    // First run through all the currently active filters and see if any of
    // them have consumed this event.
    let mut consumed = false;
    for filter in filters.iter_mut() {
        let Some(func) = filter.func else {
            continue;
        };

        if func(keymap, core, filter, key, direction) == FilterResult::Consume {
            consumed = true;
        }
    }
    if consumed || direction == XKB_KEY_UP {
        return;
    }

    // No filter consumed this event, so proceed with the key actions
    let key_actions = xkb_key_get_actions(keymap, core, key);

    // Process actions sequentially.
    //
    // NOTE: We rely on the parser to disallow multiple modifier or group
    // actions (see `CheckMultipleActionsCategories`). Allowing multiple such
    // actions requires a refactor of the state handling.
    for action in key_actions.as_slice() {
        // It's possible for the keymap to set action->type explicitly, like so:
        //     interpret XF86_Next_VMode {
        //         action = Private(type=0x86, data="+VMode");
        //     };
        // We don't handle those.
        if action.type_ >= _ACTION_TYPE_NUM_ENTRIES {
            continue;
        }

        // Go to next action if no corresponding action handler
        let Some((new_fn, func)) = filter_action_funcs(action.type_) else {
            continue;
        };

        // Add a new filter and run the corresponding initial action
        let filter = xkb_filter_new(filters);
        filter.key = key.id();
        filter.func = Some(func);
        filter.action = *action;
        new_fn(core, filter);
    }
}

/// `xkb_state_new`.
pub fn xkb_state_new(keymap: &Rc<Keymap>) -> Rc<State> {
    Rc::new(State {
        inner: RefCell::new(StateInner::default()),
        keymap: Rc::clone(keymap),
    })
}

/// `xkb_state_get_keymap`.
pub fn xkb_state_get_keymap(state: &State) -> &Rc<Keymap> {
    &state.keymap
}

/// Update the LED state to match the rest of the xkb_state.
fn xkb_state_led_update_all(keymap: &Keymap, core: &mut StateCore) {
    core.components.leds = 0;

    for (idx, led) in xkb_leds_enumerate(keymap) {
        if led.which_mods != 0 && led.mods.mask != 0 {
            let mut mod_mask: ModMask = 0;
            if led.which_mods & XKB_STATE_MODS_EFFECTIVE != 0 {
                mod_mask |= core.components.mods;
            }
            if led.which_mods & XKB_STATE_MODS_DEPRESSED != 0 {
                mod_mask |= core.components.base_mods;
            }
            if led.which_mods & XKB_STATE_MODS_LATCHED != 0 {
                mod_mask |= core.components.latched_mods;
            }
            if led.which_mods & XKB_STATE_MODS_LOCKED != 0 {
                mod_mask |= core.components.locked_mods;
            }

            if led.mods.mask & mod_mask != 0 {
                core.components.leds |= 1u32 << idx;
                continue;
            }
        }

        if led.which_groups != 0 {
            if led.groups != 0 {
                let mut group_mask: LayoutMask = 0;
                // Effective and locked groups have been brought into range
                debug_assert!(core.components.group < XKB_MAX_GROUPS);
                debug_assert!(
                    core.components.locked_group >= 0
                        && core.components.locked_group < XKB_MAX_GROUPS as i32
                );
                // Effective and locked groups are used as mask
                if led.which_groups & XKB_STATE_LAYOUT_EFFECTIVE != 0 {
                    group_mask |= 1u32 << core.components.group;
                }
                if led.which_groups & XKB_STATE_LAYOUT_LOCKED != 0 {
                    group_mask |= 1u32 << core.components.locked_group;
                }
                // Base and latched groups only have to be non-zero
                if led.which_groups & XKB_STATE_LAYOUT_DEPRESSED != 0
                    && core.components.base_group != 0
                {
                    group_mask |= led.groups;
                }
                if led.which_groups & XKB_STATE_LAYOUT_LATCHED != 0
                    && core.components.latched_group != 0
                {
                    group_mask |= led.groups;
                }

                if led.groups & group_mask != 0 {
                    core.components.leds |= 1u32 << idx;
                    continue;
                }
            } else {
                // Special case for Base and latched groups
                if (led.which_groups & XKB_STATE_LAYOUT_DEPRESSED != 0
                    && core.components.base_group == 0)
                    || (led.which_groups & XKB_STATE_LAYOUT_LATCHED != 0
                        && core.components.latched_group == 0)
                {
                    core.components.leds |= 1u32 << idx;
                    continue;
                }
            }
        }

        if led.ctrls & keymap.enabled_ctrls != 0 {
            core.components.leds |= 1u32 << idx;
            continue;
        }
    }
}

/// Calculates the derived state (effective mods/group and LEDs) from an
/// up-to-date xkb_state.
fn xkb_state_update_derived(keymap: &Keymap, core: &mut StateCore) {
    core.components.mods =
        core.components.base_mods | core.components.latched_mods | core.components.locked_mods;

    // TODO: Use groups_wrap control instead of always RANGE_WRAP.

    // Lock group must be adjusted, but not base nor latched groups
    let wrapped = XkbWrapGroupIntoRange(
        core.components.locked_group,
        keymap.num_groups,
        RANGE_WRAP,
        0,
    );
    const _: () = assert!(XKB_MAX_GROUPS < i32::MAX as u32, "Max groups don't fit");
    core.components.locked_group = if wrapped == XKB_LAYOUT_INVALID {
        0
    } else {
        wrapped as i32
    };

    // Effective group must be adjusted
    let wrapped = XkbWrapGroupIntoRange(
        core.components
            .base_group
            .wrapping_add(core.components.latched_group)
            .wrapping_add(core.components.locked_group),
        keymap.num_groups,
        RANGE_WRAP,
        0,
    );
    core.components.group = if wrapped == XKB_LAYOUT_INVALID {
        0
    } else {
        wrapped
    };

    xkb_state_led_update_all(keymap, core);
}

fn get_state_component_changes(a: &StateComponents, b: &StateComponents) -> StateComponent {
    let mut mask: StateComponent = 0;

    if a.group != b.group {
        mask |= XKB_STATE_LAYOUT_EFFECTIVE;
    }
    if a.base_group != b.base_group {
        mask |= XKB_STATE_LAYOUT_DEPRESSED;
    }
    if a.latched_group != b.latched_group {
        mask |= XKB_STATE_LAYOUT_LATCHED;
    }
    if a.locked_group != b.locked_group {
        mask |= XKB_STATE_LAYOUT_LOCKED;
    }
    if a.mods != b.mods {
        mask |= XKB_STATE_MODS_EFFECTIVE;
    }
    if a.base_mods != b.base_mods {
        mask |= XKB_STATE_MODS_DEPRESSED;
    }
    if a.latched_mods != b.latched_mods {
        mask |= XKB_STATE_MODS_LATCHED;
    }
    if a.locked_mods != b.locked_mods {
        mask |= XKB_STATE_MODS_LOCKED;
    }
    if a.leds != b.leds {
        mask |= crate::xkbcommon::xkbcommon::XKB_STATE_LEDS;
    }

    mask
}

/// Given a particular key event, updates the state structure to reflect the
/// new modifiers.
pub fn xkb_state_update_key(state: &State, kc: Keycode, direction: KeyDirection) -> StateComponent {
    let keymap = &*state.keymap;
    let Some(key) = XkbKey(keymap, kc) else {
        return 0;
    };

    let mut inner = state.inner.borrow_mut();
    let prev_components = inner.core.components;

    inner.core.set_mods = 0;
    inner.core.clear_mods = 0;

    xkb_filter_apply_all(keymap, &mut inner, KeyRef::Real(key), direction);

    let core = &mut inner.core;
    let mut i = 0usize;
    let mut bit: ModMask = 1;
    while core.set_mods != 0 {
        if core.set_mods & bit != 0 {
            core.mod_key_count[i] += 1;
            core.components.base_mods |= bit;
            core.set_mods &= !bit;
        }
        i += 1;
        bit <<= 1;
    }

    i = 0;
    bit = 1;
    while core.clear_mods != 0 {
        if core.clear_mods & bit != 0 {
            core.mod_key_count[i] -= 1;
            if core.mod_key_count[i] <= 0 {
                core.components.base_mods &= !bit;
                core.mod_key_count[i] = 0;
            }
            core.clear_mods &= !bit;
        }
        i += 1;
        bit <<= 1;
    }

    xkb_state_update_derived(keymap, core);

    get_state_component_changes(&prev_components, &core.components)
}

/// Transcription from xserver: XkbLatchModifiers.
fn update_latch_modifiers(
    keymap: &Keymap,
    inner: &mut StateInner,
    mask: ModMask,
    latches: ModMask,
) {
    // Clear affected latched modifiers
    let clear = mask & !latches;
    inner.core.components.latched_mods &= !clear;

    // Clear any pending latch to locks using ad hoc action:
    // only affect corresponding modifier latches and no group latch.
    xkb_filter_apply_all(keymap, inner, KeyRef::BreakModLatch(clear), XKB_KEY_DOWN);

    // Finally set the latched mods by simulate tapping a key with the
    // corresponding action
    let key = KeyRef::Synthetic;
    let latch_mods = Action {
        type_: ACTION_TYPE_MOD_LATCH,
        mods: crate::keymap::ModAction {
            mods: crate::keymap::Mods {
                mods: 0,
                mask: mask & latches,
            },
        },
        flags: 0,
        ..DUMMY_ACTION
    };
    let StateInner { core, filters } = inner;
    let filter = xkb_filter_new(filters);
    filter.key = key.id();
    filter.func = Some(xkb_filter_mod_latch_func);
    filter.action = latch_mods;
    xkb_filter_mod_latch_new(core, filter);
    // We added the filter manually, so only fire "up" event
    xkb_filter_mod_latch_func(keymap, core, filter, key, XKB_KEY_UP);
}

/// Transcription from xserver: XkbLatchGroup.
fn update_latch_group(keymap: &Keymap, inner: &mut StateInner, group: i32) {
    // Clear any pending latch to locks.
    xkb_filter_apply_all(keymap, inner, KeyRef::BreakGroupLatch, XKB_KEY_DOWN);

    // Simulate tapping a key with a group latch action, but in isolation: i.e.
    // without affecting the other filters.
    let key = KeyRef::Synthetic;
    let latch_group = Action {
        type_: ACTION_TYPE_GROUP_LATCH,
        flags: ACTION_ABSOLUTE_SWITCH,
        group: crate::keymap::GroupAction { group },
        ..DUMMY_ACTION
    };
    let StateInner { core, filters } = inner;
    let filter = xkb_filter_new(filters);
    filter.key = key.id();
    filter.func = Some(xkb_filter_group_latch_func);
    filter.action = latch_group;
    xkb_filter_group_latch_new(core, filter);
    // We added the filter manually, so only fire "up" event
    xkb_filter_group_latch_func(keymap, core, filter, key, XKB_KEY_UP);
}

/// Compute the resolved effective mask of an arbitrary input.
///
/// Contrary to `mod_mask_get_effective`, it resolves only modifiers not present
/// in the canonical mask, so that it enables `xkb_state_serialize_mods` to
/// round trip via `xkb_state_update_mask`.
#[inline]
fn resolve_to_canonical_mods(keymap: &Keymap, mods: ModMask) -> ModMask {
    // Keep canonical modifier mask.
    // It contains either real modifiers or canonical virtual modifiers.
    (mods & keymap.canonical_state_mask)
        // Resolve other modifiers
        | mod_mask_get_effective(keymap, mods & !keymap.canonical_state_mask)
}

/// `xkb_state_update_latched_locked`.
#[allow(clippy::too_many_arguments)]
pub fn xkb_state_update_latched_locked(
    state: &State,
    mut affect_latched_mods: ModMask,
    mut latched_mods: ModMask,
    affect_latched_layout: bool,
    latched_layout: i32,
    mut affect_locked_mods: ModMask,
    mut locked_mods: ModMask,
    affect_locked_layout: bool,
    locked_layout: i32,
) -> StateComponent {
    let keymap = &*state.keymap;
    let mut inner = state.inner.borrow_mut();
    let prev_components = inner.core.components;

    // Update locks
    affect_locked_mods = resolve_to_canonical_mods(keymap, affect_locked_mods);
    if affect_locked_mods != 0 {
        locked_mods = resolve_to_canonical_mods(keymap, locked_mods);
        inner.core.components.locked_mods &= !affect_locked_mods;
        inner.core.components.locked_mods |= locked_mods & affect_locked_mods;
    }
    if affect_locked_layout {
        inner.core.components.locked_group = locked_layout;
    }

    // Update latches
    affect_latched_mods = resolve_to_canonical_mods(keymap, affect_latched_mods);
    if affect_latched_mods != 0 {
        latched_mods = resolve_to_canonical_mods(keymap, latched_mods);
        update_latch_modifiers(keymap, &mut inner, affect_latched_mods, latched_mods);
    }
    if affect_latched_layout {
        update_latch_group(keymap, &mut inner, latched_layout);
    }

    xkb_state_update_derived(keymap, &mut inner.core);
    get_state_component_changes(&prev_components, &inner.core.components)
}

/// Updates the state from a set of explicit masks as gained from
/// xkb_state_serialize_mods and xkb_state_serialize_groups.  As noted in the
/// documentation for these functions in xkbcommon.h, this round-trip is
/// lossy, and should only be used to update a slave state mirroring the
/// master, e.g. in a client/server window system.
pub fn xkb_state_update_mask(
    state: &State,
    base_mods: ModMask,
    latched_mods: ModMask,
    locked_mods: ModMask,
    base_group: LayoutIndex,
    latched_group: LayoutIndex,
    locked_group: LayoutIndex,
) -> StateComponent {
    let keymap = &*state.keymap;
    let mut inner = state.inner.borrow_mut();
    let core = &mut inner.core;
    let prev_components = core.components;

    // Make sure the mods are fully resolved - since we get arbitrary
    // input, they might not be.
    //
    // It might seem more reasonable to do this only for components.mods
    // in xkb_state_update_derived(), rather than for each component
    // separately.  That would allow to distinguish between "really"
    // depressed mods (would be in MODS_DEPRESSED) and indirectly
    // depressed to to a mapping (would only be in MODS_EFFECTIVE).
    // However, the traditional behavior of xkb_state_update_key() is that
    // if a vmod is depressed, its mappings are depressed with it; so we're
    // expected to do the same here.  Also, LEDs (usually) look if a real
    // mod is locked, not just effective; otherwise it won't be lit.
    core.components.base_mods = resolve_to_canonical_mods(keymap, base_mods);
    core.components.latched_mods = resolve_to_canonical_mods(keymap, latched_mods);
    core.components.locked_mods = resolve_to_canonical_mods(keymap, locked_mods);

    const _: () = assert!(XKB_MAX_GROUPS < i32::MAX as u32, "Max groups don't fit");
    core.components.base_group = base_group as i32;
    core.components.latched_group = latched_group as i32;
    core.components.locked_group = locked_group as i32;

    xkb_state_update_derived(keymap, core);

    get_state_component_changes(&prev_components, &core.components)
}

// https://www.x.org/releases/current/doc/kbproto/xkbproto.html#Interpreting_the_Lock_Modifier
fn should_do_caps_transformation(state: &State, kc: Keycode) -> bool {
    xkb_state_mod_index_is_active(state, XKB_MOD_INDEX_CAPS, XKB_STATE_MODS_EFFECTIVE) > 0
        && xkb_state_mod_index_is_consumed(state, kc, XKB_MOD_INDEX_CAPS) == 0
}

// https://www.x.org/releases/current/doc/kbproto/xkbproto.html#Interpreting_the_Control_Modifier
fn should_do_ctrl_transformation(state: &State, kc: Keycode) -> bool {
    xkb_state_mod_index_is_active(state, XKB_MOD_INDEX_CTRL, XKB_STATE_MODS_EFFECTIVE) > 0
        && xkb_state_mod_index_is_consumed(state, kc, XKB_MOD_INDEX_CTRL) == 0
}

/// The number of keysyms of a level (`level->num_syms`). When `has_upper` is set,
/// `Level::syms` holds the lower-case keysyms followed by the upper-case ones.
pub fn level_num_syms(leveli: &Level) -> usize {
    if leveli.syms.len() > 1 && leveli.has_upper {
        leveli.syms.len() / 2
    } else {
        leveli.syms.len()
    }
}

/// The keysyms of a level, without the upper-case ones (`level->s.syms`, `num_syms` entries).
pub fn level_syms(leveli: &Level) -> &[Keysym] {
    &leveli.syms[..level_num_syms(leveli)]
}

/// `xkb_keymap_key_get_syms_by_level` with the keysym count of `level_num_syms`.
fn key_get_syms_by_level(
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
        Some(leveli) => level_syms(leveli),
    }
}

/// Provides the symbols to use for the given key and state.  Returns the
/// symbols (empty if there is none).
pub fn xkb_state_key_get_syms(state: &State, kc: Keycode) -> &[Keysym] {
    let layout = xkb_state_key_get_layout(state, kc);
    if layout == XKB_LAYOUT_INVALID {
        return &[];
    }

    let level = xkb_state_key_get_level(state, kc, layout);
    if level == XKB_LEVEL_INVALID {
        return &[];
    }

    let Some(key) = XkbKey(&state.keymap, kc) else {
        return &[];
    };

    let Some(leveli) = xkb_keymap_key_get_level(&state.keymap, key, layout, level) else {
        return &[];
    };

    let num_syms = level_num_syms(leveli);
    if num_syms == 0 {
        return &[];
    }

    if should_do_caps_transformation(state, kc) {
        // Only simple capitalization rules: keysyms count is unchanged.
        if num_syms > 1 {
            if leveli.has_upper {
                &leveli.syms[num_syms..2 * num_syms]
            } else {
                &leveli.syms[..num_syms]
            }
        } else {
            std::slice::from_ref(&leveli.upper)
        }
    } else {
        &leveli.syms[..num_syms]
    }
}

/// Verbatim from `libX11:src/xkb/XKBBind.c`.
///
/// The basic transformations are defined in "[Interpreting the Control Modifier]".
/// They correspond to the [caret notation], which maps the characters
/// `@ABC...XYZ[\]^_` by masking them with `0x1f`. Note that there is no
/// transformation for `?`, although `^?` is defined in the [caret notation].
///
/// For convenience, the range ```abc...xyz{|}~`` and the space character ` `
/// are processed the same way. This allow to produce control characters without
/// requiring the use of the `Shift` modifier for letters.
///
/// The transformation of the digits seems to originate from the [VT220 terminal],
/// as a compatibility for non-US keyboards. Indeed, these keyboards may not have
/// the punctuation characters available or in a convenient position. Some mnemonics:
///
/// - ^2 maps to ^@ because @ is on the key 2 in the US layout.
/// - ^6 maps to ^^ because ^ is on the key 6 in the US layout.
/// - characters 3, 4, 5, 6, and 7 seems to align with the sequence `[\]^_`.
/// - 8 closes the sequence and so maps to the last control character.
///
/// The `/` transformation seems to be defined for compatibility or convenience.
///
/// [Interpreting the Control Modifier]: https://www.x.org/releases/current/doc/kbproto/xkbproto.html#Interpreting_the_Control_Modifier
/// [caret notation]: https://en.wikipedia.org/wiki/Caret_notation
/// [VT220 terminal]: https://vt100.net/docs/vt220-rm/chapter3.html#T3-5
#[allow(non_snake_case)]
fn XkbToControl(ch: u8) -> u8 {
    let mut c = ch;

    if (b'@'..0x7f).contains(&c) || c == b' ' {
        c &= 0x1F;
    } else if c == b'2' {
        c = 0;
    } else if (b'3'..=b'7').contains(&c) {
        c -= b'3' - 0x1b;
    } else if c == b'8' {
        c = 0x7f;
    } else if c == b'/' {
        c = b'_' & 0x1F;
    }
    c
}

/// Provides either exactly one symbol, or `XKB_KEY_NoSymbol`.
pub fn xkb_state_key_get_one_sym(state: &State, kc: Keycode) -> Keysym {
    let syms = xkb_state_key_get_syms(state, kc);

    if syms.len() != 1 {
        XKB_KEY_NoSymbol
    } else {
        syms[0]
    }
}

/// The caps and ctrl transformations require some special handling,
/// so we cannot simply use xkb_state_get_one_sym() for them.
/// In particular, if Control is set, we must try very hard to find
/// some layout in which the keysym is ASCII and thus can be (maybe)
/// converted to a control character. libX11 allows to disable this
/// behavior with the XkbLC_ControlFallback (see XkbSetXlibControls(3)),
/// but it is enabled by default, yippee.
fn get_one_sym_for_string(state: &State, kc: Keycode) -> Keysym {
    let layout = xkb_state_key_get_layout(state, kc);
    let num_layouts = xkb_keymap_num_layouts_for_key(&state.keymap, kc);
    let level = xkb_state_key_get_level(state, kc, layout);
    if layout == XKB_LAYOUT_INVALID || num_layouts == 0 || level == XKB_LEVEL_INVALID {
        return XKB_KEY_NoSymbol;
    }

    let syms = key_get_syms_by_level(&state.keymap, kc, layout, level);
    if syms.len() != 1 {
        return XKB_KEY_NoSymbol;
    }
    let mut sym = syms[0];

    if should_do_ctrl_transformation(state, kc) && sym > 127 {
        for i in 0..num_layouts {
            let level = xkb_state_key_get_level(state, kc, i);
            if level == XKB_LEVEL_INVALID {
                continue;
            }

            let syms = key_get_syms_by_level(&state.keymap, kc, i, level);
            if syms.len() == 1 && syms[0] <= 127 {
                sym = syms[0];
                break;
            }
        }
    }

    if should_do_caps_transformation(state, kc) {
        sym = xkb_keysym_to_upper(sym);
    }

    sym
}

/// `xkb_state_key_get_utf8`: writes the UTF-8 string of the key and a NUL byte into `buffer`
/// (its length is upstream's `size`). Returns the length of the string without the NUL, even if
/// it was truncated; 0 (with an empty string written) on error.
pub fn xkb_state_key_get_utf8(state: &State, kc: Keycode, buffer: &mut [u8]) -> i32 {
    let size = buffer.len();
    let sym = get_one_sym_for_string(state, kc);
    let single;
    let syms: &[Keysym] = if sym != XKB_KEY_NoSymbol {
        single = [sym];
        &single
    } else {
        xkb_state_key_get_syms(state, kc)
    };

    // Make sure not to truncate in the middle of a UTF-8 sequence.
    let mut offset = 0usize;
    let mut tmp = [0u8; XKB_KEYSYM_UTF8_MAX_SIZE];
    for &s in syms {
        let ret = xkb_keysym_to_utf8(s, &mut tmp);
        if ret <= 0 {
            // err_bad
            if size > 0 {
                buffer[0] = 0;
            }
            return 0;
        }

        let ret = (ret - 1) as usize;
        if offset + ret <= size {
            buffer[offset..offset + ret].copy_from_slice(&tmp[..ret]);
        }
        offset += ret;
    }

    if offset >= size {
        // err_trunc
        if size > 0 {
            buffer[size - 1] = 0;
        }
        return offset as i32;
    }
    buffer[offset] = 0;

    if !is_valid_utf8(&buffer[..offset]) {
        // err_bad
        if size > 0 {
            buffer[0] = 0;
        }
        return 0;
    }

    if offset == 1 && buffer[0] <= 127 && should_do_ctrl_transformation(state, kc) {
        buffer[0] = XkbToControl(buffer[0]);
    }

    offset as i32
}

/// Convenience over `xkb_state_key_get_utf8`: the string of the key, empty where upstream
/// returns 0.
pub fn xkb_state_key_get_utf8_string(state: &State, kc: Keycode) -> String {
    let mut buffer = vec![0u8; 64];
    let mut len = xkb_state_key_get_utf8(state, kc, &mut buffer);
    if len as usize >= buffer.len() {
        buffer = vec![0u8; len as usize + 1];
        len = xkb_state_key_get_utf8(state, kc, &mut buffer);
    }
    String::from_utf8_lossy(&buffer[..len as usize]).into_owned()
}

/// `xkb_state_key_get_utf32`.
pub fn xkb_state_key_get_utf32(state: &State, kc: Keycode) -> u32 {
    let sym = get_one_sym_for_string(state, kc);
    let mut cp = xkb_keysym_to_utf32(sym);

    if cp <= 127 && should_do_ctrl_transformation(state, kc) {
        cp = u32::from(XkbToControl(cp as u8));
    }

    cp
}

/// Serialises the requested modifier state into an xkb_mod_mask_t, with all
/// the same disclaimers as in xkb_state_update_mask.
pub fn xkb_state_serialize_mods(state: &State, type_: StateComponent) -> ModMask {
    let inner = state.inner.borrow();
    serialize_mods(&inner.core, type_)
}

fn serialize_mods(core: &StateCore, type_: StateComponent) -> ModMask {
    let mut ret: ModMask = 0;

    if type_ & XKB_STATE_MODS_EFFECTIVE != 0 {
        return core.components.mods;
    }

    if type_ & XKB_STATE_MODS_DEPRESSED != 0 {
        ret |= core.components.base_mods;
    }
    if type_ & XKB_STATE_MODS_LATCHED != 0 {
        ret |= core.components.latched_mods;
    }
    if type_ & XKB_STATE_MODS_LOCKED != 0 {
        ret |= core.components.locked_mods;
    }

    ret
}

/// Serialises the requested group state, with all the same disclaimers as
/// in xkb_state_update_mask.
pub fn xkb_state_serialize_layout(state: &State, type_: StateComponent) -> LayoutIndex {
    let inner = state.inner.borrow();
    let components = &inner.core.components;
    let mut ret: LayoutIndex = 0;

    if type_ & XKB_STATE_LAYOUT_EFFECTIVE != 0 {
        return components.group;
    }

    if type_ & XKB_STATE_LAYOUT_DEPRESSED != 0 {
        ret = ret.wrapping_add(components.base_group as u32);
    }
    if type_ & XKB_STATE_LAYOUT_LATCHED != 0 {
        ret = ret.wrapping_add(components.latched_group as u32);
    }
    if type_ & XKB_STATE_LAYOUT_LOCKED != 0 {
        ret = ret.wrapping_add(components.locked_group as u32);
    }

    ret
}

/// Gets a modifier mask and returns the resolved effective mask; this
/// is needed because some modifiers can also map to other modifiers, e.g.
/// the "NumLock" modifier usually also sets the "Mod2" modifier.
pub fn mod_mask_get_effective(keymap: &Keymap, mods: ModMask) -> ModMask {
    // Initialize the effective mask with its corresponding real mods.
    let mut mask = mods & MOD_REAL_MASK_ALL;

    // Resolve the virtual modifiers
    for (i, mod_) in xkb_vmods_enumerate(&keymap.mods) {
        if mods & (1u32 << i) != 0 {
            mask |= mod_.mapping;
        }
    }

    mask
}

/// Returns 1 if the given modifier is active with the specified type(s), 0 if
/// not, or -1 if the modifier is invalid.
pub fn xkb_state_mod_index_is_active(state: &State, idx: ModIndex, type_: StateComponent) -> i32 {
    if idx >= xkb_keymap_num_mods(&state.keymap) {
        return -1;
    }

    let mapping = state.keymap.mods.mods[idx as usize].mapping;
    if mapping == 0 {
        // Modifier not mapped
        return 0;
    }
    // WARNING: this may overmatch for virtual modifiers
    i32::from(xkb_state_serialize_mods(state, type_) & mapping == mapping)
}

/// Helper function for xkb_state_mod_indices_are_active and
/// xkb_state_mod_names_are_active.
fn match_mod_masks(
    state: &State,
    type_: StateComponent,
    match_: StateMatch,
    wanted: ModMask,
) -> bool {
    let active = xkb_state_serialize_mods(state, type_);

    if match_ & XKB_STATE_MATCH_NON_EXCLUSIVE == 0 && active & !wanted != 0 {
        return false;
    }

    if match_ & XKB_STATE_MATCH_ANY != 0 {
        return active & wanted != 0;
    }

    active & wanted == wanted
}

/// Returns 1 if the modifiers are active with the specified type(s), 0 if
/// not, or -1 if any of the modifiers are invalid. The list ends at the first
/// `XKB_MOD_INVALID`, like the C varargs sentinel.
pub fn xkb_state_mod_indices_are_active(
    state: &State,
    type_: StateComponent,
    match_: StateMatch,
    indices: &[ModIndex],
) -> i32 {
    let mut wanted: ModMask = 0;
    let num_mods = xkb_keymap_num_mods(&state.keymap);

    for &idx in indices {
        if idx == XKB_MOD_INVALID {
            break;
        }
        if idx >= num_mods {
            return -1;
        }
        wanted |= state.keymap.mods.mods[idx as usize].mapping;
    }

    if wanted == 0 {
        // Modifiers not mapped
        return 0;
    }

    i32::from(match_mod_masks(state, type_, match_, wanted))
}

/// Returns 1 if the given modifier is active with the specified type(s), 0 if
/// not, or -1 if the modifier is invalid.
pub fn xkb_state_mod_name_is_active(state: &State, name: &str, type_: StateComponent) -> i32 {
    let idx = xkb_keymap_mod_get_index(&state.keymap, name);

    if idx == XKB_MOD_INVALID {
        return -1;
    }

    xkb_state_mod_index_is_active(state, idx, type_)
}

/// Returns 1 if the modifiers are active with the specified type(s), 0 if
/// not, or -1 if any of the modifiers are invalid.
pub fn xkb_state_mod_names_are_active(
    state: &State,
    type_: StateComponent,
    match_: StateMatch,
    names: &[&str],
) -> i32 {
    let mut wanted: ModMask = 0;

    for name in names {
        let idx = xkb_keymap_mod_get_index(&state.keymap, name);
        if idx == XKB_MOD_INVALID {
            return -1;
        }
        wanted |= state.keymap.mods.mods[idx as usize].mapping;
    }

    if wanted == 0 {
        // Modifiers not mapped
        return 0;
    }

    i32::from(match_mod_masks(state, type_, match_, wanted))
}

/// Returns 1 if the given group is active with the specified type(s), 0 if
/// not, or -1 if the group is invalid.
pub fn xkb_state_layout_index_is_active(
    state: &State,
    idx: LayoutIndex,
    type_: StateComponent,
) -> i32 {
    if idx >= state.keymap.num_groups {
        return -1;
    }

    let inner = state.inner.borrow();
    let components = &inner.core.components;
    let mut ret = false;
    if type_ & XKB_STATE_LAYOUT_EFFECTIVE != 0 {
        ret |= components.group == idx;
    }
    if type_ & XKB_STATE_LAYOUT_DEPRESSED != 0 {
        ret |= components.base_group == idx as i32;
    }
    if type_ & XKB_STATE_LAYOUT_LATCHED != 0 {
        ret |= components.latched_group == idx as i32;
    }
    if type_ & XKB_STATE_LAYOUT_LOCKED != 0 {
        ret |= components.locked_group == idx as i32;
    }

    i32::from(ret)
}

/// Returns 1 if the given modifier is active with the specified type(s), 0 if
/// not, or -1 if the modifier is invalid.
pub fn xkb_state_layout_name_is_active(state: &State, name: &str, type_: StateComponent) -> i32 {
    let idx = xkb_keymap_layout_get_index(&state.keymap, name);

    if idx == XKB_LAYOUT_INVALID {
        return -1;
    }

    xkb_state_layout_index_is_active(state, idx, type_)
}

/// Returns 1 if the given LED is active, 0 if not, or -1 if the LED is invalid.
pub fn xkb_state_led_index_is_active(state: &State, idx: LedIndex) -> i32 {
    if idx >= state.keymap.num_leds || state.keymap.leds[idx as usize].name == XKB_ATOM_NONE {
        return -1;
    }

    i32::from(state.inner.borrow().core.components.leds & (1u32 << idx) != 0)
}

/// Returns 1 if the given LED is active, 0 if not, or -1 if the LED is invalid.
pub fn xkb_state_led_name_is_active(state: &State, name: &str) -> i32 {
    let idx = xkb_keymap_led_get_index(&state.keymap, name);

    if idx == XKB_LED_INVALID {
        return -1;
    }

    xkb_state_led_index_is_active(state, idx)
}

/// See:
/// - XkbTranslateKeyCode(3), mod_rtrn return value, from libX11.
/// - MyEnhancedXkbTranslateKeyCode(), a modification of the above, from GTK+.
fn key_get_consumed(keymap: &Keymap, core: &StateCore, key: &Key, mode: ConsumedMode) -> ModMask {
    let group = state_key_get_layout(core, key);
    if group == XKB_LAYOUT_INVALID {
        return 0;
    }

    let mut preserve: ModMask = 0;
    let mut consumed: ModMask = 0;

    let matching_entry = get_entry_for_key_state(keymap, core, key, group);
    if let Some(entry) = matching_entry {
        preserve = entry.preserve.mask;
    }

    let type_index = key.groups[group as usize].type_;
    let type_ = &keymap.types[type_index];
    match mode {
        XKB_CONSUMED_MODE_XKB => {
            consumed = type_.mods.mask;
        }

        XKB_CONSUMED_MODE_GTK => {
            let no_mods_entry = get_entry_for_mods(keymap, type_index, 0);
            let no_mods_leveli = no_mods_entry.map_or(0, |e| e.level);
            let no_mods_level = &key.groups[group as usize].levels[no_mods_leveli as usize];

            for entry in &type_.entries {
                if !entry_is_active(entry) {
                    continue;
                }

                let level = &key.groups[group as usize].levels[entry.level as usize];
                if XkbLevelsSameSyms(level, no_mods_level) {
                    continue;
                }

                if matching_entry.is_some_and(|m| ptr::eq(entry, m)) || one_bit_set(entry.mods.mask)
                {
                    consumed |= entry.mods.mask & !entry.preserve.mask;
                }
            }
        }

        _ => {}
    }

    consumed & !preserve
}

/// `xkb_state_mod_index_is_consumed2`.
pub fn xkb_state_mod_index_is_consumed2(
    state: &State,
    kc: Keycode,
    idx: ModIndex,
    mode: ConsumedMode,
) -> i32 {
    let keymap = &*state.keymap;
    let key = XkbKey(keymap, kc);

    let Some(key) = key else {
        return -1;
    };
    if idx >= xkb_keymap_num_mods(keymap) {
        return -1;
    }

    let mapping = keymap.mods.mods[idx as usize].mapping;
    if mapping == 0 {
        // Modifier not mapped
        return 0;
    }
    i32::from(mapping & key_get_consumed(keymap, &state.inner.borrow().core, key, mode) == mapping)
}

/// `xkb_state_mod_index_is_consumed`.
pub fn xkb_state_mod_index_is_consumed(state: &State, kc: Keycode, idx: ModIndex) -> i32 {
    xkb_state_mod_index_is_consumed2(state, kc, idx, XKB_CONSUMED_MODE_XKB)
}

/// `xkb_state_mod_mask_remove_consumed`.
pub fn xkb_state_mod_mask_remove_consumed(state: &State, kc: Keycode, mask: ModMask) -> ModMask {
    let keymap = &*state.keymap;
    let Some(key) = XkbKey(keymap, kc) else {
        return 0;
    };

    resolve_to_canonical_mods(keymap, mask)
        & !key_get_consumed(
            keymap,
            &state.inner.borrow().core,
            key,
            XKB_CONSUMED_MODE_XKB,
        )
}

/// `xkb_state_key_get_consumed_mods2`.
pub fn xkb_state_key_get_consumed_mods2(state: &State, kc: Keycode, mode: ConsumedMode) -> ModMask {
    match mode {
        XKB_CONSUMED_MODE_XKB | XKB_CONSUMED_MODE_GTK => {}
        _ => {
            log_err_func!(
                state.keymap.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "xkb_state_key_get_consumed_mods2",
                "unrecognized consumed modifiers mode: {}\n",
                mode
            );
            return 0;
        }
    }

    let keymap = &*state.keymap;
    let Some(key) = XkbKey(keymap, kc) else {
        return 0;
    };

    key_get_consumed(keymap, &state.inner.borrow().core, key, mode)
}

/// `xkb_state_key_get_consumed_mods`.
pub fn xkb_state_key_get_consumed_mods(state: &State, kc: Keycode) -> ModMask {
    xkb_state_key_get_consumed_mods2(state, kc, XKB_CONSUMED_MODE_XKB)
}
