// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::rc::Rc;

use hyperwm_compositor::input::keys::{MODIFIER_META, MODIFIER_SHIFT};
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::keybinds::key::ResolvedKey;
use hyperwm_compositor::keybinds::match_resolver::{BindMatchCandidate, resolve_chord_matches};
use hyperwm_utils::memory::make_shared;
use hyperwm_xkb::keysym::xkb_keysym_from_name;
use hyperwm_xkb::xkbcommon::xkbcommon::XKB_KEYSYM_CASE_INSENSITIVE;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::XKB_KEY_Shift_L;

fn make_resolver_bind(keys: &[&str], flags: BindFlags) -> PBind {
    let bind = Bind::make(
        keys.iter().map(|k| k.to_string()).collect(),
        flags,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs::default(),
    );
    make_shared(bind.expect("a valid bind"))
}

fn resolver_key(name: &str, code: u32) -> ResolvedKey {
    ResolvedKey {
        sym: xkb_keysym_from_name(name, XKB_KEYSYM_CASE_INSENSITIVE),
        code,
        ..ResolvedKey::default()
    }
}

fn candidate(bind: &PBind, context: &BindEventContext) -> BindMatchCandidate {
    BindMatchCandidate {
        bind: bind.clone(),
        match_: bind.matches(context),
    }
}

#[test]
fn keybinds_match_resolver_longer_full_chord_suppresses_shorter_full_chord() {
    let short = make_resolver_bind(&["SUPER", "K"], 0);
    let long = make_resolver_bind(&["SUPER", "Q", "K"], 0);
    let q = resolver_key("Q", 24);
    let k = resolver_key("K", 45);
    let held = [q, k.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(k),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];

    let resolution = resolve_chord_matches(&candidates, &context);
    assert_eq!(resolution.immediate.len(), 1);
    assert!(resolution.immediate[0] == long);
    assert!(resolution.deferred.is_empty());
}

#[test]
fn keybinds_match_resolver_full_prefix_waits_for_longer_chord() {
    let short = make_resolver_bind(&["SUPER", "Q"], 0);
    let long = make_resolver_bind(&["SUPER", "Q", "K"], 0);
    let q = resolver_key("Q", 24);
    let held = [q.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(q),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];

    let resolution = resolve_chord_matches(&candidates, &context);
    assert!(resolution.immediate.is_empty());
    assert_eq!(resolution.deferred.len(), 1);
    assert!(resolution.deferred[0] == short);
}

#[test]
fn keybinds_match_resolver_out_of_order_sub_chord_does_not_wait_for_longer_chord() {
    let short = make_resolver_bind(&["SUPER", "Q"], 0);
    let long = make_resolver_bind(&["SUPER", "K", "Q"], 0);
    let q = resolver_key("Q", 24);
    let held = [q.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(q),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];

    let resolution = resolve_chord_matches(&candidates, &context);
    assert_eq!(resolution.immediate.len(), 1);
    assert!(resolution.immediate[0] == short);
    assert!(resolution.deferred.is_empty());
}

#[test]
fn keybinds_match_resolver_middle_sub_chord_waits_for_longer_chord() {
    let short = make_resolver_bind(&["SUPER", "D"], 0);
    let long = make_resolver_bind(&["SUPER", "X", "D", "F"], 0);
    let x = resolver_key("X", 53);
    let d = resolver_key("D", 40);
    let held = [x, d.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(d),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];
    let reversed_candidates = [candidate(&long, &context), candidate(&short, &context)];

    for candidates in [candidates, reversed_candidates] {
        let resolution = resolve_chord_matches(&candidates, &context);
        assert!(resolution.immediate.is_empty());
        assert_eq!(resolution.deferred.len(), 1);
        assert!(resolution.deferred[0] == short);
    }
}

#[test]
fn keybinds_match_resolver_sided_modifier_does_not_increase_chord_length() {
    let short = make_resolver_bind(&["SHIFT_L", "Q"], 0);
    let long = make_resolver_bind(&["SHIFT", "Q", "K"], 0);
    let shift = ResolvedKey {
        sym: XKB_KEY_Shift_L,
        code: 50,
        modifier: Some(MODIFIER_SHIFT),
        event: None,
    };
    let q = resolver_key("Q", 24);
    let held = [shift, q.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(q),
        modifiers_now: MODIFIER_SHIFT,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];

    let resolution = resolve_chord_matches(&candidates, &context);
    assert_eq!(short.chord_size(), 1);
    assert_eq!(long.chord_size(), 2);
    assert!(resolution.immediate.is_empty());
    assert_eq!(resolution.deferred.len(), 1);
    assert!(resolution.deferred[0] == short);
}

#[test]
fn keybinds_match_resolver_sided_modifier_sub_chord_is_suppressed() {
    let short = make_resolver_bind(&["SHIFT_L", "K"], 0);
    let long = make_resolver_bind(&["SHIFT", "Q", "K"], 0);
    let shift = ResolvedKey {
        sym: XKB_KEY_Shift_L,
        code: 50,
        modifier: Some(MODIFIER_SHIFT),
        event: None,
    };
    let q = resolver_key("Q", 24);
    let k = resolver_key("K", 45);
    let held = [shift, q, k.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(k),
        modifiers_now: MODIFIER_SHIFT,
        ..BindEventContext::default()
    };

    assert!(short.is_sub_chord_of(&long, &context));
}

#[test]
fn keybinds_match_resolver_long_press_prefix_is_deferred() {
    let short = make_resolver_bind(&["SUPER", "Q"], BIND_FLAG_LONG_PRESS);
    let long = make_resolver_bind(&["SUPER", "Q", "K"], 0);
    let q = resolver_key("Q", 24);
    let held = [q.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(q),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];

    let resolution = resolve_chord_matches(&candidates, &context);
    assert!(resolution.immediate.is_empty());
    assert_eq!(resolution.deferred.len(), 1);
    assert!(resolution.deferred[0] == short);
}

#[test]
fn keybinds_match_resolver_release_chord_arms_only_when_fully_held() {
    let bind = make_resolver_bind(&["SUPER", "Q", "K"], BIND_FLAG_RELEASE);
    let q = resolver_key("Q", 24);
    let k = resolver_key("K", 45);
    let k_only_held = [k.clone()];
    let incomplete = BindEventContext {
        held_keys: &k_only_held,
        trigger: Some(k.clone()),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    let fully_held = [q, k.clone()];
    let complete = BindEventContext {
        held_keys: &fully_held,
        trigger: Some(k),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };

    assert!(!bind.is_fully_held(&incomplete));
    assert!(bind.is_fully_held(&complete));
}

// HyperWM's own tests

#[test]
fn match_resolver_partial_matches_are_reported_and_none_is_dropped() {
    let full = make_resolver_bind(&["K"], 0);
    let partial = make_resolver_bind(&["A", "K"], 0);
    let none = make_resolver_bind(&["X"], 0);
    let a = resolver_key("A", 38);
    let k = resolver_key("K", 45);
    let held = [a, k.clone()];
    // A pressed first, then K: "A, K" is full and "K" is full too, the longer one wins
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(k),
        ..BindEventContext::default()
    };
    let candidates = [
        candidate(&full, &context),
        candidate(&partial, &context),
        candidate(&none, &context),
    ];
    assert_eq!(candidates[0].match_, BindMatch::Full);
    assert_eq!(candidates[1].match_, BindMatch::Full);
    assert_eq!(candidates[2].match_, BindMatch::None);

    let resolution = resolve_chord_matches(&candidates, &context);
    assert_eq!(resolution.immediate.len(), 1);
    assert!(resolution.immediate[0] == partial);
    assert!(resolution.partial.is_empty());
    assert!(resolution.deferred.is_empty());

    // with only A held, the two key chord is a partial match
    let a = resolver_key("A", 38);
    let held = [a.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(a),
        ..BindEventContext::default()
    };
    let candidates = [candidate(&partial, &context), candidate(&none, &context)];
    let resolution = resolve_chord_matches(&candidates, &context);
    assert_eq!(resolution.partial.len(), 1);
    assert!(resolution.partial[0] == partial);
    assert!(resolution.immediate.is_empty());
}

#[test]
fn match_resolver_a_release_does_not_defer() {
    // on a release, a full prefix of a longer chord fires at once
    let short = make_resolver_bind(&["SUPER", "Q"], BIND_FLAG_RELEASE);
    let long = make_resolver_bind(&["SUPER", "Q", "K"], 0);
    let q = resolver_key("Q", 24);
    let held = [q.clone()];
    let context = BindEventContext {
        held_keys: &held,
        trigger: Some(q),
        modifiers_now: MODIFIER_META,
        modifiers_at_press: MODIFIER_META,
        pressed: false,
        ..BindEventContext::default()
    };
    let candidates = [candidate(&short, &context), candidate(&long, &context)];
    assert_eq!(candidates[0].match_, BindMatch::Full);

    let resolution = resolve_chord_matches(&candidates, &context);
    assert_eq!(resolution.immediate.len(), 1);
    assert!(resolution.immediate[0] == short);
    assert!(resolution.deferred.is_empty());
}

#[test]
fn match_resolver_no_candidates_resolve_to_nothing() {
    let context = BindEventContext::default();
    let resolution = resolve_chord_matches(&[], &context);
    assert!(resolution.immediate.is_empty());
    assert!(resolution.deferred.is_empty());
    assert!(resolution.partial.is_empty());
}
