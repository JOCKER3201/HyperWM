// Ported from libxkbcommon 1.13.2 (MIT):
//   test/keyseq.c
//   test/common.c (`test_key_seq`, `test_get_context`, `test_compile_rules`)
// See LICENSES/libxkbcommon-MIT.txt.
//
// Copyright © 2012 Intel Corporation
// Copyright © 2012 Ran Benita <ran234@gmail.com>
// SPDX-License-Identifier: MIT
//
// Author: Daniel Stone <daniel@fooishbar.org>
//
// PORT: `test_key_seq`'s variadic `<KEY_*> <DOWN | UP | BOTH> <XKB_KEY_*...> <NEXT | FINISH>`
// PORT: is a slice of `Step`s. The keymaps are compiled from RMLVO with the test data of
// PORT: `tests/data` (the compiler and rules units provide it), so these tests need
// PORT: the compiler and the rules resolver.
// PORT: ported so far: `test_group_lock`, `test_mod_set`, `test_mod_lock`. The remaining upstream
// PORT: sections (`test_group_latch`, `test_mod_latch`, `test_explicit_actions`,
// PORT: `test_simultaneous_modifier_clear`, `test_keymaps`) are listed in the unit's result.

use std::rc::Rc;

use hyperwm_xkb::context::{Context, xkb_context_include_path_append, xkb_context_new};
use hyperwm_xkb::keymap::{Keymap, xkb_keymap_new_from_names2};
use hyperwm_xkb::keysym::xkb_keysym_get_name;
use hyperwm_xkb::state::{
    xkb_state_key_get_one_sym, xkb_state_key_get_syms, xkb_state_new, xkb_state_update_key,
};
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::*;
use hyperwm_xkb::*;

const EVDEV_OFFSET: u32 = 8;

const KEY_Y: u32 = 21;
const KEY_A: u32 = 30;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_LEFTALT: u32 = 56;
const KEY_CAPSLOCK: u32 = 58;

const KEYMAP_FORMATS: [KeymapFormat; 2] = [XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_FORMAT_TEXT_V2];

/// `DOWN`, `UP`, `BOTH`, `REPEAT` of `test.h`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Down,
    Up,
    Both,
    #[allow(dead_code)]
    Repeat,
}
use Op::{Both as BOTH, Down as DOWN, Up as UP};

/// One line of a `test_key_seq` call: the keycode (`KEY_*`), the direction and the keysyms
/// that the key must produce *before* the event is applied.
type Step<'a> = (u32, Op, &'a [Keysym]);

fn test_key_seq(keymap: &Rc<Keymap>, steps: &[Step<'_>]) -> bool {
    eprintln!("----");

    let state = xkb_state_new(keymap);

    for &(key, op, expected) in steps {
        let kc = key + EVDEV_OFFSET;

        let syms = xkb_state_key_get_syms(&state, kc).to_vec();
        let syms = if syms.len() == 1 {
            vec![xkb_state_key_get_one_sym(&state, kc)]
        } else {
            syms
        };

        if op == Op::Down || op == Op::Both {
            xkb_state_update_key(&state, kc, XKB_KEY_DOWN);
        }
        if op == Op::Up || op == Op::Both {
            xkb_state_update_key(&state, kc, XKB_KEY_UP);
        }

        let names: Vec<String> = syms
            .iter()
            .map(|&s| xkb_keysym_get_name(s).unwrap_or_default())
            .collect();
        eprintln!(
            "got {} syms for keycode {kc:3}: [{}]",
            syms.len(),
            names.join(", ")
        );

        // No keysym is the same as `XKB_KEY_NoSymbol`.
        let expected: Vec<Keysym> = if syms.is_empty() && expected == [XKB_KEY_NoSymbol] {
            vec![]
        } else {
            expected.to_vec()
        };
        if syms != expected {
            eprintln!("ERROR: expected {expected:x?}, got {syms:x?}");
            return false;
        }
    }
    true
}

/// `test_get_context(CONTEXT_NO_FLAG)`.
fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    xkb_context_include_path_append(&ctx, path);
    ctx
}

/// `test_compile_rules`.
fn test_compile_rules(
    ctx: &Rc<Context>,
    format: KeymapFormat,
    rules: &str,
    model: &str,
    layout: &str,
    variant: &str,
    options: &str,
) -> Rc<Keymap> {
    let opt = |s: &str| {
        if s.is_empty() {
            None
        } else {
            Some(s.to_owned())
        }
    };
    let rmlvo = RuleNames {
        rules: opt(rules),
        model: opt(model),
        layout: opt(layout),
        variant: opt(variant),
        options: opt(options),
    };
    xkb_keymap_new_from_names2(ctx, Some(&rmlvo), format, XKB_KEYMAP_COMPILE_NO_FLAGS)
        .expect("keymap compilation failed")
}

#[test]
fn group_lock() {
    let ctx = test_get_context();

    // Group lock on press (all formats)
    // Implicit lockOnRelease=false (XKB spec)
    let test_group_lock_on_press = |keymap: &Rc<Keymap>| {
        assert!(test_key_seq(
            keymap,
            &[
                (KEY_Y, BOTH, &[XKB_KEY_y]),
                (KEY_LEFTALT, DOWN, &[XKB_KEY_Alt_L]),
                (KEY_LEFTSHIFT, BOTH, &[XKB_KEY_ISO_Next_Group]),
                // Group change on press
                (KEY_Y, BOTH, &[XKB_KEY_z]),
                (KEY_LEFTSHIFT, DOWN, &[XKB_KEY_ISO_Next_Group]),
                // Group change on press
                (KEY_Y, BOTH, &[XKB_KEY_y]),
                (KEY_LEFTSHIFT, UP, &[XKB_KEY_ISO_Next_Group]),
                (KEY_Y, BOTH, &[XKB_KEY_y]),
                (KEY_LEFTALT, UP, &[XKB_KEY_Alt_L]),
            ]
        ));
    };

    for format in KEYMAP_FORMATS {
        let keymap = test_compile_rules(
            &ctx,
            format,
            "evdev",
            "pc105",
            "us,de",
            "",
            "grp:alt_shift_toggle",
        );
        test_group_lock_on_press(&keymap);
    }

    // Group lock on press for format V2
    // Explicit lockOnRelease=false (XKB spec)
    let keymap = test_compile_rules(
        &ctx,
        XKB_KEYMAP_FORMAT_TEXT_V2,
        "evdev",
        "pc105",
        "us,de",
        "",
        "grp:alt_shift_toggle,grp:lockOnPress",
    );
    test_group_lock_on_press(&keymap);

    // Group lock on release for format V2
    // Explicit lockOnRelease=true (XKB extension)
    let keymap = test_compile_rules(
        &ctx,
        XKB_KEYMAP_FORMAT_TEXT_V2,
        "evdev",
        "pc105",
        "us,de",
        "",
        "grp:alt_shift_toggle,grp:lockOnRelease",
    );
    assert!(test_key_seq(
        &keymap,
        &[
            (KEY_Y, BOTH, &[XKB_KEY_y]),
            (KEY_LEFTALT, DOWN, &[XKB_KEY_Alt_L]),
            (KEY_LEFTSHIFT, BOTH, &[XKB_KEY_ISO_Next_Group]),
            // Group lock on release
            (KEY_Y, BOTH, &[XKB_KEY_z]),
            (KEY_LEFTSHIFT, DOWN, &[XKB_KEY_ISO_Next_Group]),
            // Key not released, no group change
            (KEY_Y, BOTH, &[XKB_KEY_z]),
            (KEY_LEFTSHIFT, UP, &[XKB_KEY_ISO_Next_Group]),
            // Group lock cancelled by intermediate key press
            (KEY_Y, BOTH, &[XKB_KEY_z]),
            (KEY_Y, DOWN, &[XKB_KEY_z]),
            (KEY_LEFTSHIFT, DOWN, &[XKB_KEY_ISO_Next_Group]),
            // Group lock not cancelled by intermediate key release
            (KEY_Y, UP, &[XKB_KEY_z]),
            (KEY_LEFTSHIFT, UP, &[XKB_KEY_ISO_Next_Group]),
            // Group lock on release
            (KEY_Y, BOTH, &[XKB_KEY_y]),
            (KEY_LEFTALT, UP, &[XKB_KEY_Alt_L]),
        ]
    ));
}

#[test]
fn mod_set() {
    let ctx = test_get_context();

    // Shift break caps: unlockOnPress=false
    let keymap = test_compile_rules(
        &ctx,
        XKB_KEYMAP_FORMAT_TEXT_V2,
        "evdev",
        "pc105",
        "us",
        "",
        "shift:breaks_caps",
    );
    assert!(test_key_seq(
        &keymap,
        &[
            (KEY_CAPSLOCK, BOTH, &[XKB_KEY_Caps_Lock]),
            (KEY_A, BOTH, &[XKB_KEY_A]),
            (KEY_LEFTSHIFT, DOWN, &[XKB_KEY_Shift_L]),
            (KEY_A, BOTH, &[XKB_KEY_a]),
            (KEY_LEFTSHIFT, UP, &[XKB_KEY_Shift_L]),
            // Caps still locked: key was operated before Shift release
            (KEY_A, BOTH, &[XKB_KEY_A]),
        ]
    ));

    // Shift break caps: unlockOnPress=true (XKB extension)
    let keymap = test_compile_rules(
        &ctx,
        XKB_KEYMAP_FORMAT_TEXT_V2,
        "evdev",
        "pc105",
        "us",
        "",
        "shift:breaks_caps-v2",
    );
    assert!(test_key_seq(
        &keymap,
        &[
            (KEY_CAPSLOCK, BOTH, &[XKB_KEY_Caps_Lock]),
            (KEY_A, BOTH, &[XKB_KEY_A]),
            (KEY_LEFTSHIFT, DOWN, &[XKB_KEY_Shift_L]),
            (KEY_A, BOTH, &[XKB_KEY_A]),
            (KEY_LEFTSHIFT, UP, &[XKB_KEY_Shift_L]),
            (KEY_A, BOTH, &[XKB_KEY_a]),
        ]
    ));
}

#[test]
fn mod_lock() {
    let ctx = test_get_context();

    // Caps unlocks on release (all formats)
    // Implicit unlockOnPress=false (XKB spec)
    let test_caps_unlocks_on_release = |keymap: &Rc<Keymap>| {
        assert!(test_key_seq(
            keymap,
            &[
                (KEY_Y, BOTH, &[XKB_KEY_y]),
                // Lock on press
                (KEY_CAPSLOCK, BOTH, &[XKB_KEY_Caps_Lock]),
                (KEY_Y, BOTH, &[XKB_KEY_Y]),
                (KEY_CAPSLOCK, DOWN, &[XKB_KEY_Caps_Lock]),
                // No unlock on press
                (KEY_Y, BOTH, &[XKB_KEY_Y]),
                (KEY_CAPSLOCK, UP, &[XKB_KEY_Caps_Lock]),
                // Unlock on release
                (KEY_Y, BOTH, &[XKB_KEY_y]),
            ]
        ));
    };

    for format in KEYMAP_FORMATS {
        let keymap = test_compile_rules(&ctx, format, "evdev", "pc105", "us", "", "");
        test_caps_unlocks_on_release(&keymap);
    }

    // Caps unlocks on press for format V2
    // Explicit unlockOnPress=false (XKB spec)
    let keymap = test_compile_rules(
        &ctx,
        XKB_KEYMAP_FORMAT_TEXT_V2,
        "evdev",
        "pc105",
        "us",
        "",
        "caps:unlock-on-release",
    );
    test_caps_unlocks_on_release(&keymap);

    // Caps unlocks on press for format V2
    // Explicit unlockOnPress=true (XKB extension)
    let keymap = test_compile_rules(
        &ctx,
        XKB_KEYMAP_FORMAT_TEXT_V2,
        "evdev",
        "pc105",
        "us",
        "",
        "caps:unlock-on-press",
    );
    // Upstream does not assert the result of this sequence
    test_key_seq(
        &keymap,
        &[
            (KEY_Y, BOTH, &[XKB_KEY_y]),
            (KEY_CAPSLOCK, BOTH, &[XKB_KEY_Caps_Lock]),
            // Lock on press
            (KEY_Y, BOTH, &[XKB_KEY_Y]),
            (KEY_CAPSLOCK, DOWN, &[XKB_KEY_Caps_Lock]),
            // Unlock on press
            (KEY_Y, BOTH, &[XKB_KEY_y]),
            (KEY_CAPSLOCK, UP, &[XKB_KEY_Caps_Lock]),
            (KEY_Y, BOTH, &[XKB_KEY_y]),
        ],
    );
}
