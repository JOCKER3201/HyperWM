// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The last tests cover the keysym lookup in a keyboard's keymap.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use hyperwm_compositor::input::keys::{
    MODIFIER_ALT, MODIFIER_CAPS, MODIFIER_CTRL, MODIFIER_META, MODIFIER_MOD2, MODIFIER_MOD3,
    MODIFIER_MOD5, MODIFIER_NONE, MODIFIER_SHIFT,
};
use hyperwm_compositor::keybinds::resolver::{
    mod_mask_from_string, modifier_from_string, resolver,
};

mod keybinds_support;
use keybinds_support::*;

#[test]
fn keybinds_resolver_modifier_from_string() {
    assert_eq!(modifier_from_string("SHIFT"), Some(MODIFIER_SHIFT));
    assert_eq!(modifier_from_string("CONTROL"), Some(MODIFIER_CTRL));
    assert_eq!(modifier_from_string("MOD1"), Some(MODIFIER_ALT));
    assert_eq!(modifier_from_string("MOD4"), Some(MODIFIER_META));
    assert_eq!(modifier_from_string("shift"), None);
    assert_eq!(modifier_from_string("UNKNOWN"), None);
}

#[test]
fn keybinds_resolver_mod_mask_from_string() {
    assert_eq!(
        mod_mask_from_string("shift ctrl alt super"),
        MODIFIER_SHIFT | MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_META
    );
    assert_eq!(
        mod_mask_from_string("CAPS MOD2 MOD3 MOD5"),
        MODIFIER_CAPS | MODIFIER_MOD2 | MODIFIER_MOD3 | MODIFIER_MOD5
    );
    assert_eq!(mod_mask_from_string(""), MODIFIER_NONE);
}

#[test]
fn keybinds_resolver_explicit_keycode() {
    assert_eq!(resolver().resolve_keycode("42"), Ok(42));
    assert_eq!(resolver().resolve_keycode("code:7"), Ok(7));
    assert_eq!(resolver().resolve_keycode("mouse:272"), Ok(272));

    let invalid_mouse = resolver().resolve_keycode("mouse:271");
    assert_eq!(invalid_mouse, Err("invalid mouse button".to_string()));
}

// HyperWM's own tests

#[test]
fn resolver_small_numbers_are_keysym_names() {
    // "5" is not a keycode (only numbers above 9 are): it needs a keyboard
    let _env = Env::new();
    let r = resolver();
    r.clear_keycode_cache();
    // the number 5 is no key of the test keymap
    assert_eq!(r.resolve_keycode("5"), Err("key not found".to_string()));
}

#[test]
fn resolver_without_a_keyboard_cannot_resolve_names() {
    let _env = Env::new();
    hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER
        .pin()
        .keyboard
        .reset();
    assert_eq!(
        resolver().resolve_keycode("k"),
        Err("no keyboard".to_string())
    );
    // explicit codes need none
    assert_eq!(resolver().resolve_keycode("code:12"), Ok(12));
}

#[test]
fn resolver_finds_the_keycode_of_a_keysym() {
    let _env = Env::new();
    let r = resolver();
    r.clear_keycode_cache();

    assert_eq!(r.resolve_keycode("k"), Ok(KC_K));
    // the lookup is case insensitive
    assert_eq!(r.resolve_keycode("K"), Ok(KC_K));
    assert_eq!(r.resolve_keycode("Escape"), Ok(KC_ESC));
    assert_eq!(r.resolve_keycode("Super_L"), Ok(KC_LWIN));
    // cached: the second lookup answers the same
    assert_eq!(r.resolve_keycode("k"), Ok(KC_K));

    // the loop compares every keycode's symbol with the looked-up one: a name that
    // is no keysym is NoSymbol, which every key without a symbol "produces", and the last
    // such keycode of the keymap (one below the VT1 key, the highest keycode of the shared
    // test keymap, here) is kept
    assert_eq!(r.resolve_keycode("NoSuchKeyName"), Ok(KC_VT1 - 1));
    // the upper level keysym is on no key at level one
    assert_eq!(r.resolve_keycode("Q"), Ok(KC_Q));
    r.clear_keycode_cache();
}
