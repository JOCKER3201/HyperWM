// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::rc::Rc;

use hyperwm_compositor::input::keys::{MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT};
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::keybinds::registry::Registry;
use hyperwm_xkb::state::xkb_state_new;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::{XKB_KEY_a, XKB_KEY_k};

mod keybinds_support;
use keybinds_support::{KEYMAP, sym};

fn make_registry_bind(display_key: &str, submap: &str) -> Bind {
    Bind::make(
        vec!["SUPER".into(), "K".into()],
        0,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs {
            metadata: BindMetadata {
                display_key: display_key.into(),
                submap: submap.into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    )
    .expect("a valid bind")
}

fn bind_on(keys: &[&str], flags: BindFlags) -> Bind {
    Bind::make(
        keys.iter().map(|k| k.to_string()).collect(),
        flags,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs::default(),
    )
    .expect("a valid bind")
}

#[test]
fn keybinds_registry_removes_exact_bind() {
    let registry = Registry::default();
    let first = registry.add(make_registry_bind("SUPER + K", ""));
    let second = registry.add(make_registry_bind("SUPER + K", ""));

    assert!(registry.remove(&first));
    assert_eq!(registry.size(), 1);
    assert!(registry.binds()[0] == second);
}

#[test]
fn keybinds_registry_removes_normalized_display_key() {
    let registry = Registry::default();
    registry.add(make_registry_bind("SUPER + K", ""));
    registry.add(make_registry_bind("super+k", ""));
    registry.add(make_registry_bind("SUPER + A", ""));

    assert_eq!(registry.remove_by_display_key(" SuPeR + k "), 2);
    assert_eq!(registry.size(), 1);
    assert_eq!(registry.binds()[0].metadata().display_key, "SUPER + A");
}

#[test]
fn keybinds_registry_finds_submap() {
    let registry = Registry::default();
    registry.add(make_registry_bind("SUPER + K", "resize"));

    assert!(registry.has_submap("resize"));
    assert!(!registry.has_submap("missing"));
}

#[test]
fn keybinds_registry_finds_shortcut_with_sided_modifier() {
    let registry = Registry::default();
    let bind = registry.add(bind_on(&["SHIFT_L", "K"], 0));

    assert!(registry.find_shortcut_conflict(XKB_KEY_k, MODIFIER_SHIFT, None) == bind);
}

// HyperWM's own tests

#[test]
fn registry_find_by_display_key_is_normalized() {
    let registry = Registry::default();
    let first = registry.add(make_registry_bind("SUPER + K", ""));
    registry.add(make_registry_bind("SUPER + A", ""));
    let third = registry.add(make_registry_bind("super+k", ""));

    let found = registry.find_by_display_key("Super +\tk\n");
    assert_eq!(found.len(), 2);
    assert!(found[0] == first);
    assert!(found[1] == third);
    assert!(registry.find_by_display_key("SUPER + Q").is_empty());
}

#[test]
fn registry_contains_empty_size_and_clear() {
    let registry = Registry::default();
    assert!(registry.empty());
    let bind = registry.add(make_registry_bind("a", ""));
    assert!(!registry.empty());
    assert!(registry.contains(&bind));
    assert_eq!(registry.size(), 1);

    let removed = registry.add(make_registry_bind("b", ""));
    assert!(registry.remove(&removed));
    assert!(!registry.contains(&removed));
    // removing it twice finds nothing
    assert!(!registry.remove(&removed));

    registry.clear();
    assert!(registry.empty());
    assert!(!registry.contains(&bind));
}

#[test]
fn registry_conflict_needs_the_same_modifiers_and_one_trigger() {
    let registry = Registry::default();
    let super_k = registry.add(bind_on(&["SUPER", "K"], 0));
    registry.add(bind_on(&["SUPER", "A", "B"], 0));

    assert!(registry.find_shortcut_conflict(XKB_KEY_k, MODIFIER_META, None) == super_k);
    // other modifiers or keys do not conflict
    assert!(
        !registry
            .find_shortcut_conflict(XKB_KEY_k, MODIFIER_NONE, None)
            .valid()
    );
    assert!(
        !registry
            .find_shortcut_conflict(XKB_KEY_k, MODIFIER_SHIFT, None)
            .valid()
    );
    assert!(
        !registry
            .find_shortcut_conflict(XKB_KEY_a, MODIFIER_META, None)
            .valid()
    );
}

#[test]
fn registry_conflict_skips_disabled_mouse_and_submap_binds() {
    let registry = Registry::default();
    let disabled = registry.add(bind_on(&["SUPER", "K"], 0));
    disabled.set_enabled(false);
    registry.add(bind_on(&["SUPER", "mouse:272"], BIND_FLAG_MOUSE));
    registry.add(make_registry_bind("in a submap", "resize"));

    assert!(
        !registry
            .find_shortcut_conflict(XKB_KEY_k, MODIFIER_META, None)
            .valid()
    );

    disabled.set_enabled(true);
    assert!(registry.find_shortcut_conflict(XKB_KEY_k, MODIFIER_META, None) == disabled);
}

#[test]
fn registry_conflict_resolves_keycodes_through_the_state() {
    let registry = Registry::default();
    // keycode 45 is the K key of the test keymap
    let bind = registry.add(bind_on(&["SUPER", "code:45"], 0));

    // without a state the keycode has no symbol
    assert!(
        !registry
            .find_shortcut_conflict(XKB_KEY_k, MODIFIER_META, None)
            .valid()
    );

    let ctx = hyperwm_xkb::context::xkb_context_new(
        hyperwm_xkb::xkbcommon::xkbcommon::XKB_CONTEXT_NO_DEFAULT_INCLUDES,
    )
    .unwrap();
    let keymap = hyperwm_xkb::keymap::xkb_keymap_new_from_string(
        &ctx,
        KEYMAP,
        hyperwm_xkb::xkbcommon::xkbcommon::XKB_KEYMAP_FORMAT_TEXT_V1,
        hyperwm_xkb::xkbcommon::xkbcommon::XKB_KEYMAP_COMPILE_NO_FLAGS,
    )
    .unwrap();
    let state = xkb_state_new(&keymap);
    assert_eq!(sym("k"), XKB_KEY_k);
    assert!(registry.find_shortcut_conflict(XKB_KEY_k, MODIFIER_META, Some(&state)) == bind);
    assert!(
        !registry
            .find_shortcut_conflict(XKB_KEY_a, MODIFIER_META, Some(&state))
            .valid()
    );
}
