// Ported from libxkbcommon 1.13.2 (MIT):
//   test/state.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// Copyright © 2012 Intel Corporation
// Copyright © 2012 Ran Benita <ran234@gmail.com>
// SPDX-License-Identifier: MIT
//
// Author: Daniel Stone <daniel@fooishbar.org>
//
// PORT: the compiler and rules are other units' parts. The first half of this file is
// PORT: new: it drives the state machine on hand-built keymaps (a `Fixture`), so it runs
// PORT: without the compiler. The second half ports the upstream tests, which compile keymaps
// PORT: from RMLVO or text; they live in the `upstream` module.
// PORT: the C `assert(...)` is `assert!`; varargs calls take slices.

use std::rc::Rc;

use hyperwm_xkb::atom::Atom;
use hyperwm_xkb::context::{Context, xkb_atom_intern, xkb_context_new};
use hyperwm_xkb::keymap::*;
use hyperwm_xkb::keymap_priv::xkb_keymap_new;
use hyperwm_xkb::keysym::xkb_keysym_to_upper;
use hyperwm_xkb::state::*;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::*;
use hyperwm_xkb::*;

const KEY_A: Keycode = 9;
const KEY_1: Keycode = 10;
const KEY_Q: Keycode = 11;
const KEY_SHIFT: Keycode = 50;
const KEY_CTRL: Keycode = 37;
const KEY_CAPS: Keycode = 66;
const KEY_NUM: Keycode = 77;
const KEY_GROUP_LOCK: Keycode = 101;
const KEY_GROUP_SET: Keycode = 102;
const KEY_GROUP_LATCH: Keycode = 103;
const KEY_SHIFT_LATCH: Keycode = 104;
const KEY_SHIFT_LATCH_LOCK: Keycode = 105;
const KEY_PLAIN: Keycode = 106;
const KEY_PRESERVE: Keycode = 107;
const MAX_KEYCODE: Keycode = 110;

const SHIFT: ModMask = 1 << XKB_MOD_INDEX_SHIFT;
const LOCK: ModMask = 1 << XKB_MOD_INDEX_CAPS;
const CONTROL: ModMask = 1 << XKB_MOD_INDEX_CTRL;
const MOD2: ModMask = 1 << XKB_MOD_INDEX_MOD2;
/// Index of the virtual modifier "NumLock" (mapped to Mod2).
const VMOD_NUM: ModIndex = 8;

// Types
const TYPE_ONE_LEVEL: usize = 0;
const TYPE_TWO_LEVEL: usize = 1;
const TYPE_ALPHABETIC: usize = 2;
const TYPE_PRESERVE: usize = 3;

fn level(sym: Keysym, actions: Vec<Action>) -> Level {
    Level {
        upper: xkb_keysym_to_upper(sym),
        has_upper: false,
        syms: vec![sym],
        actions,
    }
}

fn mods_action(type_: ActionType, mask: ModMask, flags: ActionFlags) -> Action {
    Action {
        type_,
        flags,
        mods: ModAction {
            mods: Mods { mods: mask, mask },
        },
        ..Action::default()
    }
}

fn group_action(type_: ActionType, group: i32, flags: ActionFlags) -> Action {
    Action {
        type_,
        flags,
        group: GroupAction { group },
        ..Action::default()
    }
}

/// A keymap built by hand, with a keyboard-like set of keys.
struct Fixture {
    ctx: Rc<Context>,
    keymap: Rc<Keymap>,
}

fn atom(ctx: &Context, s: &str) -> Atom {
    xkb_atom_intern(ctx, s)
}

fn entry(level: LevelIndex, mods: ModMask, preserve: ModMask) -> KeyTypeEntry {
    KeyTypeEntry {
        level,
        mods: Mods { mods, mask: mods },
        preserve: Mods {
            mods: preserve,
            mask: preserve,
        },
    }
}

impl Fixture {
    fn new(format: KeymapFormat) -> Self {
        let ctx =
            xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
                .unwrap();
        let mut keymap = xkb_keymap_new(&ctx, format, XKB_KEYMAP_COMPILE_NO_FLAGS).unwrap();

        // Virtual modifier NumLock -> Mod2
        keymap.mods.mods[VMOD_NUM as usize] = Mod {
            name: atom(&ctx, "NumLock"),
            type_: MOD_VIRT,
            mapping: MOD2,
        };
        keymap.mods.num_mods = VMOD_NUM + 1;
        keymap.canonical_state_mask = MOD_REAL_MASK_ALL;

        // Key types
        let ktype = |name: &str, mods: ModMask, levels: LevelIndex, entries| KeyType {
            name: atom(&ctx, name),
            mods: Mods { mods, mask: mods },
            required: false,
            num_levels: levels,
            level_names: Vec::new(),
            entries,
        };
        keymap.types = vec![
            ktype("ONE_LEVEL", 0, 1, vec![]),
            ktype("TWO_LEVEL", SHIFT, 2, vec![entry(1, SHIFT, 0)]),
            ktype(
                "ALPHABETIC",
                SHIFT | LOCK,
                2,
                vec![entry(1, SHIFT, 0), entry(1, LOCK, 0)],
            ),
            // Shift -> level 2, Control+Shift -> level 3 preserving Control
            ktype(
                "PRESERVE",
                SHIFT | CONTROL,
                3,
                vec![entry(1, SHIFT, 0), entry(2, SHIFT | CONTROL, CONTROL)],
            ),
        ];

        // Keys
        keymap.min_key_code = 8;
        keymap.max_key_code = MAX_KEYCODE;
        keymap.num_keys_low = MAX_KEYCODE + 1;
        keymap.keys = (0..=MAX_KEYCODE)
            .map(|keycode| Key {
                keycode,
                ..Key::default()
            })
            .collect();
        keymap.num_groups = 2;
        keymap.group_names = vec![atom(&ctx, "Group1"), atom(&ctx, "Group2")];

        let group = |type_: usize, levels: Vec<Level>| Group {
            explicit_actions: false,
            explicit_type: false,
            type_,
            levels,
        };
        let one =
            |sym: Keysym, action: Action| group(TYPE_ONE_LEVEL, vec![level(sym, vec![action])]);
        let plain = |sym: Keysym| group(TYPE_ONE_LEVEL, vec![level(sym, vec![])]);
        let mut set = |kc: Keycode, groups: Vec<Group>| {
            keymap.keys[kc as usize].groups = groups;
        };

        set(
            KEY_A,
            vec![
                group(
                    TYPE_ALPHABETIC,
                    vec![level(XKB_KEY_a, vec![]), level(XKB_KEY_A, vec![])],
                ),
                group(
                    TYPE_ALPHABETIC,
                    vec![level(XKB_KEY_b, vec![]), level(XKB_KEY_B, vec![])],
                ),
            ],
        );
        set(
            KEY_1,
            vec![group(
                TYPE_TWO_LEVEL,
                vec![level(XKB_KEY_1, vec![]), level(XKB_KEY_exclam, vec![])],
            )],
        );
        set(
            KEY_Q,
            vec![group(
                TYPE_ALPHABETIC,
                vec![level(XKB_KEY_q, vec![]), level(XKB_KEY_Q, vec![])],
            )],
        );
        set(
            KEY_SHIFT,
            vec![one(
                XKB_KEY_Shift_L,
                mods_action(ACTION_TYPE_MOD_SET, SHIFT, 0),
            )],
        );
        set(
            KEY_CTRL,
            vec![one(
                XKB_KEY_Control_L,
                mods_action(ACTION_TYPE_MOD_SET, CONTROL, 0),
            )],
        );
        set(
            KEY_CAPS,
            vec![one(
                XKB_KEY_Caps_Lock,
                mods_action(ACTION_TYPE_MOD_LOCK, LOCK, 0),
            )],
        );
        set(
            KEY_NUM,
            vec![one(
                XKB_KEY_Num_Lock,
                mods_action(ACTION_TYPE_MOD_LOCK, MOD2, 0),
            )],
        );
        set(
            KEY_GROUP_LOCK,
            vec![one(
                XKB_KEY_ISO_Next_Group,
                group_action(ACTION_TYPE_GROUP_LOCK, 1, 0),
            )],
        );
        set(
            KEY_GROUP_SET,
            vec![one(
                XKB_KEY_ISO_Group_Shift,
                group_action(ACTION_TYPE_GROUP_SET, 1, 0),
            )],
        );
        set(
            KEY_GROUP_LATCH,
            vec![one(
                XKB_KEY_ISO_Group_Latch,
                group_action(ACTION_TYPE_GROUP_LATCH, 1, 0),
            )],
        );
        set(
            KEY_SHIFT_LATCH,
            vec![one(
                XKB_KEY_ISO_Level2_Latch,
                mods_action(ACTION_TYPE_MOD_LATCH, SHIFT, 0),
            )],
        );
        set(
            KEY_SHIFT_LATCH_LOCK,
            vec![one(
                XKB_KEY_ISO_Level2_Latch,
                mods_action(ACTION_TYPE_MOD_LATCH, SHIFT, ACTION_LATCH_TO_LOCK),
            )],
        );
        set(KEY_PLAIN, vec![plain(XKB_KEY_x)]);
        set(
            KEY_PRESERVE,
            vec![group(
                TYPE_PRESERVE,
                vec![
                    level(XKB_KEY_p, vec![]),
                    level(XKB_KEY_P, vec![]),
                    level(XKB_KEY_L, vec![]),
                ],
            )],
        );

        // LEDs: Caps Lock follows the locked Lock modifier.
        keymap.leds[0] = Led {
            name: atom(&ctx, "Caps Lock"),
            which_mods: XKB_STATE_MODS_LOCKED,
            mods: Mods {
                mods: LOCK,
                mask: LOCK,
            },
            ..Led::default()
        };
        // Group2 LED
        keymap.leds[1] = Led {
            name: atom(&ctx, "Group 2"),
            which_groups: XKB_STATE_LAYOUT_EFFECTIVE,
            groups: 1 << 1,
            ..Led::default()
        };
        keymap.num_leds = 2;

        Fixture {
            ctx,
            keymap: Rc::new(keymap),
        }
    }

    fn state(&self) -> Rc<State> {
        xkb_state_new(&self.keymap)
    }
}

fn tap(state: &State, kc: Keycode) {
    xkb_state_update_key(state, kc, XKB_KEY_DOWN);
    xkb_state_update_key(state, kc, XKB_KEY_UP);
}

fn syms(state: &State, kc: Keycode) -> Vec<Keysym> {
    xkb_state_key_get_syms(state, kc).to_vec()
}

fn utf8(state: &State, kc: Keycode) -> String {
    xkb_state_key_get_utf8_string(state, kc)
}

fn names_ok(fixture: &Fixture) {
    // The fixture keymap is sane for the queries below.
    assert_eq!(xkb_keymap_num_mods(&fixture.keymap), 9);
    assert_eq!(xkb_keymap_num_layouts(&fixture.keymap), 2);
    assert_eq!(xkb_keymap_mod_get_mask(&fixture.keymap, "NumLock"), MOD2);
    assert_eq!(xkb_keymap_led_get_index(&fixture.keymap, "Caps Lock"), 0);
    let _ = &fixture.ctx;
}

#[test]
fn fixture_is_sane() {
    names_ok(&Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1));
}

#[test]
fn update_key_shift() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);
    assert_eq!(xkb_state_key_get_level(&state, KEY_A, 0), 0);
    assert_eq!(xkb_state_key_get_layout(&state, KEY_A), 0);

    let changed = xkb_state_update_key(&state, KEY_SHIFT, XKB_KEY_DOWN);
    assert_eq!(changed, XKB_STATE_MODS_DEPRESSED | XKB_STATE_MODS_EFFECTIVE);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_EFFECTIVE),
        SHIFT
    );
    assert_eq!(
        xkb_state_mod_name_is_active(&state, "Shift", XKB_STATE_MODS_DEPRESSED),
        1
    );
    assert_eq!(
        xkb_state_mod_name_is_active(&state, "Control", XKB_STATE_MODS_DEPRESSED),
        0
    );
    assert_eq!(
        xkb_state_mod_name_is_active(&state, "Bogus", XKB_STATE_MODS_DEPRESSED),
        -1
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_A]);
    assert_eq!(xkb_state_key_get_level(&state, KEY_A, 0), 1);
    assert_eq!(xkb_state_key_get_one_sym(&state, KEY_1), XKB_KEY_exclam);
    assert_eq!(utf8(&state, KEY_1), "!");

    // A key without actions does not change the state.
    assert_eq!(xkb_state_update_key(&state, KEY_A, XKB_KEY_DOWN), 0);
    assert_eq!(xkb_state_update_key(&state, KEY_A, XKB_KEY_UP), 0);

    let changed = xkb_state_update_key(&state, KEY_SHIFT, XKB_KEY_UP);
    assert_eq!(changed, XKB_STATE_MODS_DEPRESSED | XKB_STATE_MODS_EFFECTIVE);
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);

    // Unknown keycode
    assert_eq!(xkb_state_update_key(&state, 200, XKB_KEY_DOWN), 0);
    assert!(syms(&state, 200).is_empty());
    assert_eq!(xkb_state_key_get_level(&state, 200, 0), XKB_LEVEL_INVALID);
    assert_eq!(xkb_state_key_get_layout(&state, 200), XKB_LAYOUT_INVALID);
}

#[test]
fn repeated_modifier_keys() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    // Two keys setting Shift: it stays set until both are released.
    let mut keymap = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let km = Rc::get_mut(&mut keymap.keymap).unwrap();
    km.keys[KEY_Q as usize].groups = km.keys[KEY_SHIFT as usize].groups.clone();
    let state2 = keymap.state();
    xkb_state_update_key(&state2, KEY_SHIFT, XKB_KEY_DOWN);
    xkb_state_update_key(&state2, KEY_Q, XKB_KEY_DOWN);
    xkb_state_update_key(&state2, KEY_SHIFT, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_mods(&state2, XKB_STATE_MODS_EFFECTIVE),
        SHIFT
    );
    xkb_state_update_key(&state2, KEY_Q, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_mods(&state2, XKB_STATE_MODS_EFFECTIVE),
        0
    );
    drop(state);
}

#[test]
fn caps_lock_and_leds() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    assert_eq!(xkb_state_led_name_is_active(&state, "Caps Lock"), 0);
    assert_eq!(xkb_state_led_name_is_active(&state, "Scroll Lock"), -1);

    let changed = xkb_state_update_key(&state, KEY_CAPS, XKB_KEY_DOWN);
    assert_eq!(
        changed,
        XKB_STATE_MODS_DEPRESSED
            | XKB_STATE_MODS_LOCKED
            | XKB_STATE_MODS_EFFECTIVE
            | XKB_STATE_LEDS
    );
    assert_eq!(xkb_state_led_name_is_active(&state, "Caps Lock"), 1);
    xkb_state_update_key(&state, KEY_CAPS, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        LOCK
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_A]);
    assert_eq!(utf8(&state, KEY_A), "A");
    // The digits are not affected (their type ignores Lock).
    assert_eq!(syms(&state, KEY_1), [XKB_KEY_1]);

    // Lock again to unlock
    tap(&state, KEY_CAPS);
    assert_eq!(xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED), 0);
    assert_eq!(xkb_state_led_index_is_active(&state, 0), 0);
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);
}

#[test]
fn virtual_modifier_resolution() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    tap(&state, KEY_NUM);
    // The locked real modifier is Mod2, the vmod name resolves to it.
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        MOD2
    );
    assert_eq!(
        xkb_state_mod_name_is_active(&state, "NumLock", XKB_STATE_MODS_EFFECTIVE),
        1
    );
    assert_eq!(
        xkb_state_mod_name_is_active(&state, "Mod2", XKB_STATE_MODS_LOCKED),
        1
    );
    assert_eq!(mod_mask_get_effective(&f.keymap, 1 << VMOD_NUM), MOD2);
    assert_eq!(mod_mask_get_effective(&f.keymap, SHIFT), SHIFT);
}

#[test]
fn group_lock_set_latch() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    // Lock
    assert_eq!(xkb_state_led_name_is_active(&state, "Group 2"), 0);
    let changed = xkb_state_update_key(&state, KEY_GROUP_LOCK, XKB_KEY_DOWN);
    assert_eq!(
        changed,
        XKB_STATE_LAYOUT_LOCKED | XKB_STATE_LAYOUT_EFFECTIVE | XKB_STATE_LEDS
    );
    xkb_state_update_key(&state, KEY_GROUP_LOCK, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_EFFECTIVE),
        1
    );
    assert_eq!(
        xkb_state_layout_index_is_active(&state, 1, XKB_STATE_LAYOUT_LOCKED),
        1
    );
    assert_eq!(
        xkb_state_layout_name_is_active(&state, "Group2", XKB_STATE_LAYOUT_EFFECTIVE),
        1
    );
    assert_eq!(
        xkb_state_layout_index_is_active(&state, 2, XKB_STATE_LAYOUT_LOCKED),
        -1
    );
    assert_eq!(xkb_state_led_name_is_active(&state, "Group 2"), 1);
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_b]);
    // A key with a single group wraps back to group 0.
    assert_eq!(xkb_state_key_get_layout(&state, KEY_1), 0);
    assert_eq!(syms(&state, KEY_1), [XKB_KEY_1]);
    // Lock wraps around
    tap(&state, KEY_GROUP_LOCK);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_EFFECTIVE),
        0
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);

    // Set: depressed while the key is held
    xkb_state_update_key(&state, KEY_GROUP_SET, XKB_KEY_DOWN);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_DEPRESSED),
        1
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_b]);
    xkb_state_update_key(&state, KEY_GROUP_SET, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_DEPRESSED),
        0
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);

    // Latch: tap, then the next key press breaks it
    tap(&state, KEY_GROUP_LATCH);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LATCHED),
        1
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_b]);
    xkb_state_update_key(&state, KEY_A, XKB_KEY_DOWN);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LATCHED),
        0
    );
    xkb_state_update_key(&state, KEY_A, XKB_KEY_UP);
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);
}

#[test]
fn group_latch_v1_breaks_with_another_key_held() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    // v1: pressing another key while the latch key is held prevents the latch.
    xkb_state_update_key(&state, KEY_GROUP_LATCH, XKB_KEY_DOWN);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_DEPRESSED),
        1
    );
    tap(&state, KEY_A);
    xkb_state_update_key(&state, KEY_GROUP_LATCH, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_EFFECTIVE),
        0
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LATCHED),
        0
    );
}

#[test]
fn mod_latch() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    tap(&state, KEY_SHIFT_LATCH);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED),
        SHIFT
    );
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_DEPRESSED),
        0
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_A]);

    // The next key press consumes the latch.
    xkb_state_update_key(&state, KEY_A, XKB_KEY_DOWN);
    assert_eq!(xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED), 0);
    xkb_state_update_key(&state, KEY_A, XKB_KEY_UP);
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_a]);

    // Latch, then press the latch key again: no latch-to-lock, so the latch stays pending
    // (it is promoted to a plain set) and goes away on release.
    tap(&state, KEY_SHIFT_LATCH);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED),
        SHIFT
    );
    xkb_state_update_key(&state, KEY_SHIFT_LATCH, XKB_KEY_DOWN);
    assert_eq!(xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED), 0);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_DEPRESSED),
        SHIFT
    );
    xkb_state_update_key(&state, KEY_SHIFT_LATCH, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_EFFECTIVE),
        0
    );

    // Another key held while the latch key is down: no latch (v1)
    xkb_state_update_key(&state, KEY_SHIFT_LATCH, XKB_KEY_DOWN);
    tap(&state, KEY_A);
    xkb_state_update_key(&state, KEY_SHIFT_LATCH, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_EFFECTIVE),
        0
    );
}

#[test]
fn mod_latch_to_lock() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    tap(&state, KEY_SHIFT_LATCH_LOCK);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED),
        SHIFT
    );
    // Second tap promotes the latch to a lock
    tap(&state, KEY_SHIFT_LATCH_LOCK);
    assert_eq!(xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED), 0);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        SHIFT
    );
    assert_eq!(syms(&state, KEY_A), [XKB_KEY_A]);

    // Third tap: the lock stays (there is no clear-locks flag), a new latch is started
    tap(&state, KEY_SHIFT_LATCH_LOCK);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        SHIFT
    );
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED),
        SHIFT
    );
}

#[test]
fn update_mask_roundtrip() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    let changed = xkb_state_update_mask(&state, SHIFT, 0, LOCK, 0, 0, 1);
    assert_eq!(
        changed,
        XKB_STATE_MODS_DEPRESSED
            | XKB_STATE_MODS_LOCKED
            | XKB_STATE_MODS_EFFECTIVE
            | XKB_STATE_LAYOUT_LOCKED
            | XKB_STATE_LAYOUT_EFFECTIVE
            | XKB_STATE_LEDS
    );
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_DEPRESSED),
        SHIFT
    );
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        LOCK
    );
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_EFFECTIVE),
        SHIFT | LOCK
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LOCKED),
        1
    );

    // Virtual modifiers are resolved to the real ones
    xkb_state_update_mask(&state, 0, 0, 1 << VMOD_NUM, 0, 0, 0);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        MOD2
    );

    // Idempotent
    assert_eq!(
        xkb_state_update_mask(&state, 0, 0, 1 << VMOD_NUM, 0, 0, 0),
        0
    );

    // Layouts are wrapped into range
    xkb_state_update_mask(&state, 0, 0, 0, 0, 0, 5);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LOCKED),
        1
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_EFFECTIVE),
        1
    );
}

#[test]
fn update_latched_locked_api() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    // Lock Shift, lock layout 1
    let changed = xkb_state_update_latched_locked(&state, 0, 0, false, 0, SHIFT, SHIFT, true, 1);
    assert!(changed & XKB_STATE_MODS_LOCKED != 0);
    assert!(changed & XKB_STATE_LAYOUT_LOCKED != 0);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        SHIFT
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LOCKED),
        1
    );
    // Unlock it
    xkb_state_update_latched_locked(&state, 0, 0, false, 0, SHIFT, 0, true, 0);
    assert_eq!(xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED), 0);

    // Latch Control and a layout
    xkb_state_update_latched_locked(&state, CONTROL, CONTROL, true, 1, 0, 0, false, 0);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED),
        CONTROL
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LATCHED),
        1
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_EFFECTIVE),
        1
    );
    // Clear the latches
    xkb_state_update_latched_locked(&state, CONTROL, 0, true, 0, 0, 0, false, 0);
    assert_eq!(xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED), 0);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LATCHED),
        0
    );
}

#[test]
fn mod_names_and_indices_are_active() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    xkb_state_update_key(&state, KEY_SHIFT, XKB_KEY_DOWN);
    xkb_state_update_key(&state, KEY_CTRL, XKB_KEY_DOWN);

    let eff = XKB_STATE_MODS_EFFECTIVE;
    assert_eq!(
        xkb_state_mod_names_are_active(&state, eff, XKB_STATE_MATCH_ALL, &["Shift", "Control"]),
        1
    );
    assert_eq!(
        xkb_state_mod_names_are_active(&state, eff, XKB_STATE_MATCH_ALL, &["Shift"]),
        0
    );
    assert_eq!(
        xkb_state_mod_names_are_active(
            &state,
            eff,
            XKB_STATE_MATCH_ALL | XKB_STATE_MATCH_NON_EXCLUSIVE,
            &["Shift"]
        ),
        1
    );
    assert_eq!(
        xkb_state_mod_names_are_active(&state, eff, XKB_STATE_MATCH_ANY, &["Shift", "Mod1"]),
        0
    );
    assert_eq!(
        xkb_state_mod_names_are_active(
            &state,
            eff,
            XKB_STATE_MATCH_ANY | XKB_STATE_MATCH_NON_EXCLUSIVE,
            &["Shift", "Mod1"]
        ),
        1
    );
    assert_eq!(
        xkb_state_mod_names_are_active(&state, eff, XKB_STATE_MATCH_ALL, &["Shift", "Bogus"]),
        -1
    );
    assert_eq!(
        xkb_state_mod_indices_are_active(
            &state,
            eff,
            XKB_STATE_MATCH_ALL,
            &[
                XKB_MOD_INDEX_SHIFT,
                XKB_MOD_INDEX_CTRL,
                XKB_MOD_INVALID,
                XKB_MOD_INDEX_MOD1
            ]
        ),
        1
    );
    assert_eq!(
        xkb_state_mod_indices_are_active(&state, eff, XKB_STATE_MATCH_ALL, &[99]),
        -1
    );
    assert_eq!(xkb_state_mod_index_is_active(&state, 99, eff), -1);
}

#[test]
fn consumed_modifiers() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    // TWO_LEVEL: only Shift is consumed
    assert_eq!(xkb_state_key_get_consumed_mods(&state, KEY_1), SHIFT);
    assert_eq!(
        xkb_state_key_get_consumed_mods2(&state, KEY_1, XKB_CONSUMED_MODE_GTK),
        SHIFT
    );
    // ALPHABETIC: Shift and Lock
    assert_eq!(xkb_state_key_get_consumed_mods(&state, KEY_A), SHIFT | LOCK);
    assert_eq!(
        xkb_state_mod_index_is_consumed(&state, KEY_A, XKB_MOD_INDEX_SHIFT),
        1
    );
    assert_eq!(
        xkb_state_mod_index_is_consumed(&state, KEY_A, XKB_MOD_INDEX_CTRL),
        0
    );
    assert_eq!(
        xkb_state_mod_index_is_consumed(&state, 200, XKB_MOD_INDEX_CTRL),
        -1
    );
    assert_eq!(xkb_state_mod_index_is_consumed(&state, KEY_A, 99), -1);
    // Unconsumed mods are what remains
    assert_eq!(
        xkb_state_mod_mask_remove_consumed(&state, KEY_A, SHIFT | CONTROL | LOCK),
        CONTROL
    );
    // A key whose group has no level to select
    assert_eq!(xkb_state_key_get_consumed_mods(&state, KEY_PLAIN), 0);
    // Unknown key
    assert_eq!(xkb_state_key_get_consumed_mods(&state, 200), 0);
    // Invalid mode
    assert_eq!(xkb_state_key_get_consumed_mods2(&state, KEY_A, 77), 0);

    // PRESERVE: with Shift+Control held, Control is preserved, so it is not consumed.
    xkb_state_update_key(&state, KEY_SHIFT, XKB_KEY_DOWN);
    xkb_state_update_key(&state, KEY_CTRL, XKB_KEY_DOWN);
    assert_eq!(xkb_state_key_get_level(&state, KEY_PRESERVE, 0), 2);
    assert_eq!(syms(&state, KEY_PRESERVE), [XKB_KEY_L]);
    assert_eq!(xkb_state_key_get_consumed_mods(&state, KEY_PRESERVE), SHIFT);
    assert_eq!(
        xkb_state_key_get_consumed_mods2(&state, KEY_PRESERVE, XKB_CONSUMED_MODE_GTK),
        SHIFT
    );
}

#[test]
fn control_and_caps_transformations() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    assert_eq!(xkb_state_key_get_utf32(&state, KEY_A), u32::from(b'a'));
    xkb_state_update_key(&state, KEY_CTRL, XKB_KEY_DOWN);
    // Control+a is ^A
    assert_eq!(utf8(&state, KEY_A), "\u{1}");
    assert_eq!(xkb_state_key_get_utf32(&state, KEY_A), 1);
    // The digit 1 has no control transformation
    assert_eq!(utf8(&state, KEY_1), "1");
    // The keysyms are not changed by the control transformation
    assert_eq!(xkb_state_key_get_one_sym(&state, KEY_A), XKB_KEY_a);
    xkb_state_update_key(&state, KEY_CTRL, XKB_KEY_UP);

    // Lock modifier: the keysym of a key which does not consume Lock is upper-cased.
    // Digit keys use TWO_LEVEL which does not consume Lock but has no upper case.
    tap(&state, KEY_CAPS);
    assert_eq!(xkb_state_key_get_one_sym(&state, KEY_1), XKB_KEY_1);
    assert_eq!(xkb_state_key_get_one_sym(&state, KEY_PLAIN), XKB_KEY_X);
    assert_eq!(utf8(&state, KEY_PLAIN), "X");
    assert_eq!(xkb_state_key_get_utf32(&state, KEY_PLAIN), u32::from(b'X'));
}

#[test]
fn get_utf8_buffer_semantics() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();

    let mut buf = [0xffu8; 8];
    assert_eq!(xkb_state_key_get_utf8(&state, KEY_A, &mut buf), 1);
    assert_eq!(&buf[..2], b"a\0");
    // Too small: the length is still returned, the string is truncated and terminated
    let mut tiny = [0xffu8; 1];
    assert_eq!(xkb_state_key_get_utf8(&state, KEY_A, &mut tiny), 1);
    assert_eq!(tiny, [0]);
    // Empty buffer: only the length
    let mut none: [u8; 0] = [];
    assert_eq!(xkb_state_key_get_utf8(&state, KEY_A, &mut none), 1);
    // Unknown key: nothing
    let mut buf = [0xffu8; 4];
    assert_eq!(xkb_state_key_get_utf8(&state, 200, &mut buf), 0);
    assert_eq!(buf[0], 0);
    assert_eq!(xkb_state_key_get_utf8_string(&state, 200), "");
}

#[test]
fn keymap_v2_group_latch_does_not_break_on_plain_key() {
    // In a v2 keymap, pressing a key with no breaking action (here an action-less key has a
    // dummy NONE action, which does break) -- the latch key itself keeps its set group.
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V2);
    let state = f.state();

    xkb_state_update_key(&state, KEY_GROUP_LATCH, XKB_KEY_DOWN);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_DEPRESSED),
        1
    );
    xkb_state_update_key(&state, KEY_GROUP_LATCH, XKB_KEY_UP);
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_LATCHED),
        1
    );
    assert_eq!(
        xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_DEPRESSED),
        0
    );
}

#[test]
fn keymap_compare_fixtures() {
    use hyperwm_xkb::keymap_compare::*;

    let a = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let b = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    // Same content, different contexts
    assert!(xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &b.keymap,
        XKB_KEYMAP_CMP_ALL
    ));
    assert!(xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &a.keymap,
        XKB_KEYMAP_CMP_ALL
    ));

    // A different virtual modifier mapping
    let mut c = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    Rc::get_mut(&mut c.keymap).unwrap().mods.mods[VMOD_NUM as usize].mapping = MOD2 << 1;
    assert!(!xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &c.keymap,
        XKB_KEYMAP_CMP_MODS
    ));
    assert!(xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &c.keymap,
        XKB_KEYMAP_CMP_TYPES
    ));

    // A different type entry
    let mut d = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    Rc::get_mut(&mut d.keymap).unwrap().types[TYPE_TWO_LEVEL].entries[0].level = 0;
    assert!(!xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &d.keymap,
        XKB_KEYMAP_CMP_TYPES
    ));
    assert!(!xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &d.keymap,
        XKB_KEYMAP_CMP_ALL
    ));
    assert!(xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &d.keymap,
        XKB_KEYMAP_CMP_LEDS
    ));

    // A different LED
    let mut e = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    Rc::get_mut(&mut e.keymap).unwrap().leds[0].which_mods = XKB_STATE_MODS_EFFECTIVE;
    assert!(!xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &e.keymap,
        XKB_KEYMAP_CMP_LEDS
    ));

    // A different keycode range
    let mut g = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    Rc::get_mut(&mut g.keymap).unwrap().min_key_code = 9;
    assert!(!xkb_keymap_compare(
        &a.ctx,
        &a.keymap,
        &g.keymap,
        XKB_KEYMAP_CMP_KEYCODES
    ));
}

#[test]
fn state_shares_the_keymap() {
    let f = Fixture::new(XKB_KEYMAP_FORMAT_TEXT_V1);
    let state = f.state();
    assert!(Rc::ptr_eq(xkb_state_get_keymap(&state), &f.keymap));
    // Several states over the same keymap are independent.
    let other = f.state();
    tap(&state, KEY_CAPS);
    assert_eq!(xkb_state_serialize_mods(&other, XKB_STATE_MODS_LOCKED), 0);
    assert_eq!(
        xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED),
        LOCK
    );
}

// ---------------------------------------------------------------------------------------------
// Upstream tests that compile keymaps
// ---------------------------------------------------------------------------------------------

mod upstream {
    use super::*;
    use hyperwm_xkb::context::xkb_context_include_path_append;
    use hyperwm_xkb::keysym::xkb_keysym_get_name;

    // evdev-scancodes.h
    const EVDEV_OFFSET: u32 = 8;
    const KEY_ESC: u32 = 1;
    const KEY_1: u32 = 2;
    const KEY_6: u32 = 7;
    const KEY_7: u32 = 8;
    const KEY_8: u32 = 9;
    const KEY_A: u32 = 30;
    const KEY_B: u32 = 48;
    const KEY_C: u32 = 46;
    const KEY_Z: u32 = 44;
    const KEY_LEFTCTRL: u32 = 29;
    const KEY_RIGHTCTRL: u32 = 97;
    const KEY_LEFTSHIFT: u32 = 42;
    const KEY_NUMLOCK: u32 = 69;
    const KEY_DOWN: u32 = 108;
    const KEY_COMPOSE: u32 = 127;
    const KEY_KBDILLUMDOWN: u32 = 229;

    /// `test_get_context(CONTEXT_NO_FLAG)`: the test data is `tests/data`.
    fn test_get_context() -> Rc<Context> {
        let ctx =
            xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
                .unwrap();
        xkb_context_include_path_append(&ctx, concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data"));
        ctx
    }

    /// The keymap of upstream's `main`: `evdev`, `pc104`, `us,ru`, with the latch options.
    fn main_keymap(ctx: &Rc<Context>, rules: &str) -> Rc<Keymap> {
        let rmlvo = RuleNames {
            rules: Some(rules.into()),
            model: Some("pc104".into()),
            layout: Some("us,ru".into()),
            variant: None,
            options: Some(
                "grp:menu_toggle,grp:lwin_latch,grp:rwin_latch_lock_clear,grp:sclk_latch_no_lock,\
                 lv3:lsgt_latch,lv3:bksl_latch_no_lock"
                    .into(),
            ),
        };
        xkb_keymap_new_from_names2(ctx, Some(&rmlvo), XKB_KEYMAP_FORMAT_TEXT_V1, 0)
            .expect("keymap compilation failed")
    }

    fn test_key(state: &State, key: u32, expected_utf8: &str, expected_utf32: u32) {
        let kc = key + EVDEV_OFFSET;
        // `xkb_state_key_get_utf8(state, kc, NULL, 0)` is the length only
        assert_eq!(
            xkb_state_key_get_utf8(state, kc, &mut []) as usize,
            expected_utf8.len()
        );
        let mut buf = [0u8; 256];
        assert_eq!(
            xkb_state_key_get_utf8(state, kc, &mut buf) as usize,
            expected_utf8.len()
        );
        assert_eq!(
            &buf[..expected_utf8.len() + 1],
            [expected_utf8.as_bytes(), &[0]].concat()
        );
        assert_eq!(xkb_state_key_get_utf32(state, kc), expected_utf32);
    }

    #[test]
    fn repeat() {
        for rules in ["evdev", "evdev-pure-virtual-mods"] {
            let keymap = main_keymap(&test_get_context(), rules);
            assert!(!xkb_keymap_key_repeats(
                &keymap,
                KEY_LEFTSHIFT + EVDEV_OFFSET
            ));
            assert!(xkb_keymap_key_repeats(&keymap, KEY_A + EVDEV_OFFSET));
            assert!(xkb_keymap_key_repeats(&keymap, KEY_8 + EVDEV_OFFSET));
            assert!(xkb_keymap_key_repeats(&keymap, KEY_DOWN + EVDEV_OFFSET));
            assert!(xkb_keymap_key_repeats(
                &keymap,
                KEY_KBDILLUMDOWN + EVDEV_OFFSET
            ));
        }
    }

    #[test]
    fn keycode_range() {
        for rules in ["evdev", "evdev-pure-virtual-mods"] {
            let keymap = main_keymap(&test_get_context(), rules);
            assert_eq!(xkb_keymap_min_keycode(&keymap), 9);
            assert_eq!(xkb_keymap_max_keycode(&keymap), 569);

            let mut counter = xkb_keymap_min_keycode(&keymap);
            xkb_keymap_key_for_each(&keymap, |_, key| {
                assert_eq!(counter, key);
                counter += 1;
            });
            assert_eq!(counter, xkb_keymap_max_keycode(&keymap) + 1);
        }
    }

    #[test]
    fn get_utf8_utf32() {
        for rules in ["evdev", "evdev-pure-virtual-mods"] {
            let keymap = main_keymap(&test_get_context(), rules);
            let state = xkb_state_new(&keymap);

            // Simple ASCII.
            test_key(&state, KEY_A, "a", 0x61);
            test_key(&state, KEY_ESC, "\x1B", 0x1B);
            test_key(&state, KEY_1, "1", 0x31);

            // Invalid.
            test_key(&state, XKB_KEYCODE_INVALID - 8, "", 0);
            test_key(&state, 300, "", 0);

            // No string.
            test_key(&state, KEY_LEFTCTRL, "", 0);
            test_key(&state, KEY_NUMLOCK, "", 0);

            // Multiple keysyms.
            test_key(&state, KEY_6, "HELLO", 0);
            test_key(&state, KEY_7, "YES THIS IS DOG", 0);

            // Check truncation.
            let kc = KEY_6 + EVDEV_OFFSET;
            let mut buf = [b'X'; 256];
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..0]), 5);
            assert_eq!(buf[0], b'X');
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..1]), 5);
            assert_eq!(buf[0], 0);
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..2]), 5);
            assert_eq!(&buf[..2], b"H\0");
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..3]), 5);
            assert_eq!(&buf[..3], b"HE\0");
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..5]), 5);
            assert_eq!(&buf[..5], b"HELL\0");
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..6]), 5);
            assert_eq!(&buf[..6], b"HELLO\0");
            buf = [b'X'; 256];
            assert_eq!(xkb_state_key_get_utf8(&state, kc, &mut buf[..7]), 5);
            assert_eq!(&buf[..7], b"HELLO\0X");

            // Switch to ru layout
            xkb_state_update_key(&state, KEY_COMPOSE + EVDEV_OFFSET, XKB_KEY_DOWN);
            xkb_state_update_key(&state, KEY_COMPOSE + EVDEV_OFFSET, XKB_KEY_UP);
            assert_eq!(xkb_state_key_get_layout(&state, KEY_A + EVDEV_OFFSET), 1);

            // Non ASCII.
            test_key(&state, KEY_ESC, "\x1B", 0x1B);
            test_key(&state, KEY_A, "ф", 0x0444);
            test_key(&state, KEY_Z, "я", 0x044F);

            // Switch back to us layout
            xkb_state_update_key(&state, KEY_COMPOSE + EVDEV_OFFSET, XKB_KEY_DOWN);
            xkb_state_update_key(&state, KEY_COMPOSE + EVDEV_OFFSET, XKB_KEY_UP);
            assert_eq!(xkb_state_key_get_layout(&state, KEY_A + EVDEV_OFFSET), 0);

            xkb_state_update_key(&state, KEY_LEFTSHIFT + EVDEV_OFFSET, XKB_KEY_DOWN);
            test_key(&state, KEY_A, "A", 0x41);
            test_key(&state, KEY_ESC, "\x1B", 0x1B);
            test_key(&state, KEY_1, "!", 0x21);
            xkb_state_update_key(&state, KEY_LEFTSHIFT + EVDEV_OFFSET, XKB_KEY_UP);

            test_key(&state, KEY_6, "HELLO", 0);
            test_key(&state, KEY_7, "YES THIS IS DOG", 0);
        }
    }

    #[test]
    fn ctrl_string_transformation() {
        for rules in ["evdev", "evdev-pure-virtual-mods"] {
            let keymap = main_keymap(&test_get_context(), rules);
            let ctrl = xkb_keymap_mod_get_index(&keymap, XKB_MOD_NAME_CTRL);
            let state = xkb_state_new(&keymap);

            // See xkb_state_key_get_utf8() for what's this all about.

            // First without.
            test_key(&state, KEY_A, "a", 0x61);
            test_key(&state, KEY_B, "b", 0x62);
            test_key(&state, KEY_C, "c", 0x63);
            test_key(&state, KEY_ESC, "\x1B", 0x1B);
            test_key(&state, KEY_1, "1", 0x31);

            // And with.
            xkb_state_update_key(&state, KEY_RIGHTCTRL + EVDEV_OFFSET, XKB_KEY_DOWN);
            assert!(xkb_state_mod_index_is_active(&state, ctrl, XKB_STATE_MODS_EFFECTIVE) > 0);
            test_key(&state, KEY_A, "\x01", 0x01);
            test_key(&state, KEY_B, "\x02", 0x02);
            test_key(&state, KEY_C, "\x03", 0x03);
            test_key(&state, KEY_ESC, "\x1B", 0x1B);
            test_key(&state, KEY_1, "1", 0x31);
            xkb_state_update_key(&state, KEY_RIGHTCTRL + EVDEV_OFFSET, XKB_KEY_UP);

            // Switch to ru layout
            xkb_state_update_key(&state, KEY_COMPOSE + EVDEV_OFFSET, XKB_KEY_DOWN);
            xkb_state_update_key(&state, KEY_COMPOSE + EVDEV_OFFSET, XKB_KEY_UP);
            assert_eq!(xkb_state_key_get_layout(&state, KEY_A + EVDEV_OFFSET), 1);

            // Non ASCII.
            xkb_state_update_key(&state, KEY_RIGHTCTRL + EVDEV_OFFSET, XKB_KEY_DOWN);
            assert!(xkb_state_mod_index_is_active(&state, ctrl, XKB_STATE_MODS_EFFECTIVE) > 0);
            test_key(&state, KEY_A, "\x01", 0x01);
            test_key(&state, KEY_B, "\x02", 0x02);
            xkb_state_update_key(&state, KEY_RIGHTCTRL + EVDEV_OFFSET, XKB_KEY_UP);
        }
    }

    #[test]
    fn keysym_names_of_test_keys() {
        // A sanity check of the helper names used above (no compiler needed).
        assert_eq!(
            xkb_keysym_get_name(XKB_KEY_ISO_Next_Group).as_deref(),
            Some("ISO_Next_Group")
        );
    }

    /// HyperWM regression test: a level with several cased keysyms
    /// stores the upper-case ones after the lower-case ones, and the public getters must only
    /// return the `num_syms` lower-case keysyms (upstream `keymap.c` and `state.c`).
    #[test]
    fn multiple_cased_keysyms_per_level() {
        let ctx = test_get_context();
        let keymap_str = r#"xkb_keymap {
            xkb_keycodes { <A> = 38; };
            xkb_types { include "basic" };
            xkb_compat { include "basic" };
            xkb_symbols { key <A> { [ {a, b}, {A, B} ] }; };
        };"#;
        let keymap = xkb_keymap_new_from_string(&ctx, keymap_str, XKB_KEYMAP_FORMAT_TEXT_V1, 0)
            .expect("keymap compilation failed");
        let kc = KEY_A + EVDEV_OFFSET;
        assert_eq!(
            xkb_keymap_key_get_syms_by_level(&keymap, kc, 0, 0),
            [XKB_KEY_a, XKB_KEY_b]
        );
        assert_eq!(
            xkb_keymap_key_get_syms_by_level(&keymap, kc, 0, 1),
            [XKB_KEY_A, XKB_KEY_B]
        );
        let state = xkb_state_new(&keymap);
        assert_eq!(xkb_state_key_get_syms(&state, kc), [XKB_KEY_a, XKB_KEY_b]);
    }
}
