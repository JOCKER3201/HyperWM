// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the keybind records: the rules of `Bind::make`, devices,
// submaps and the other flags.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::rc::Rc;

use hyperwm_compositor::input::keys::{
    MODIFIER_ALT, MODIFIER_CAPS, MODIFIER_CTRL, MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT,
    ModifierMask,
};
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::keybinds::key::ResolvedKey;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_xkb::keysym::xkb_keysym_from_name;
use hyperwm_xkb::xkbcommon::xkbcommon::XKB_KEYSYM_CASE_INSENSITIVE;

mod keybinds_support;
use keybinds_support::TestHid;

fn resolved_key(name: &str, code: u32, modifier: Option<ModifierMask>) -> ResolvedKey {
    ResolvedKey {
        sym: xkb_keysym_from_name(name, XKB_KEYSYM_CASE_INSENSITIVE),
        code,
        modifier,
        event: None,
    }
}

fn tagged_hid_base(hid: &Sp<TestHid>) -> &hyperwm_compositor::devices::i_hid::HidBase {
    use hyperwm_compositor::devices::i_hid::IHID;
    hid.hid_base()
}

fn make_bind(keys: &[&str], flags: BindFlags) -> Result<Bind, String> {
    Bind::make(
        keys.iter().map(|k| k.to_string()).collect(),
        flags,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs::default(),
    )
}

#[test]
fn keybinds_sided_modifier_matches_correct_side() {
    let result = make_bind(&["SHIFT_L", "K"], 0).unwrap();

    let left_shift = resolved_key("SHIFT_L", 50, Some(MODIFIER_SHIFT));
    let right_shift = resolved_key("SHIFT_R", 62, Some(MODIFIER_SHIFT));
    let k = resolved_key("K", 45, None);

    let left_held = [left_shift.clone(), k.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &left_held,
            trigger: Some(k.clone()),
            modifiers_now: MODIFIER_SHIFT,
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );

    let right_held = [right_shift.clone(), k.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &right_held,
            trigger: Some(k.clone()),
            modifiers_now: MODIFIER_SHIFT,
            ..BindEventContext::default()
        }),
        BindMatch::None
    );

    let both_held = [left_shift, right_shift, k.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &both_held,
            trigger: Some(k),
            modifiers_now: MODIFIER_SHIFT,
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
}

#[test]
fn keybinds_sided_modifier_can_partially_match() {
    let result = make_bind(&["SHIFT_L", "K"], 0).unwrap();

    let left_shift = resolved_key("SHIFT_L", 50, Some(MODIFIER_SHIFT));
    let held = [left_shift.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(left_shift),
            modifiers_now: MODIFIER_NONE,
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );
}

#[test]
fn keybinds_unsided_modifier_matches_either_side() {
    let result = make_bind(&["SHIFT", "K"], 0).unwrap();

    let right_shift = resolved_key("SHIFT_R", 62, Some(MODIFIER_SHIFT));
    let k = resolved_key("K", 45, None);
    let held = [right_shift, k.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k),
            modifiers_now: MODIFIER_SHIFT,
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_held_modifier_keysym_does_not_override_xkb_mask() {
    let control_bind = make_bind(&["SUPER", "CONTROL", "W"], 0).unwrap();
    let caps_bind = make_bind(&["SUPER", "CAPS", "W"], 0).unwrap();

    let super_ = resolved_key("SUPER_L", 133, Some(MODIFIER_META));
    let caps = resolved_key("Caps_Lock", 66, Some(MODIFIER_CAPS));
    let w = resolved_key("W", 25, None);
    let held = [super_, caps, w.clone()];

    // caps:ctrl_modifier keeps the Caps_Lock keysym but activates Control.
    let mut context = BindEventContext {
        held_keys: &held,
        trigger: Some(w),
        modifiers_now: MODIFIER_META | MODIFIER_CTRL,
        ..BindEventContext::default()
    };
    assert_eq!(control_bind.matches(&context), BindMatch::Full);
    assert_eq!(caps_bind.matches(&context), BindMatch::None);

    context.modifiers_now = MODIFIER_META | MODIFIER_CAPS;
    assert_eq!(control_bind.matches(&context), BindMatch::None);
    assert_eq!(caps_bind.matches(&context), BindMatch::Full);

    context.modifiers_now |= MODIFIER_CTRL;
    assert_eq!(control_bind.matches(&context), BindMatch::None);
    assert_eq!(caps_bind.matches(&context), BindMatch::None);
}

#[test]
fn keybinds_sided_modifier_after_ordinary_chord_keys_does_not_partially_match() {
    let result = make_bind(&["SHIFT_L", "A", "B"], 0).unwrap();

    let shift = resolved_key("SHIFT_L", 50, Some(MODIFIER_SHIFT));
    let a = resolved_key("A", 38, None);
    let b = resolved_key("B", 56, None);
    let held = [a, b, shift.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(shift),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
}

#[test]
fn keybinds_unsided_modifier_alone_does_not_partially_match() {
    let result = make_bind(&["SUPER", "K"], 0).unwrap();

    let super_ = resolved_key("SUPER_L", 133, Some(MODIFIER_META));
    let held = [super_.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(super_),
            modifiers_now: MODIFIER_META,
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
}

#[test]
fn keybinds_single_key_allows_other_held_keys() {
    let result = make_bind(&["K"], 0).unwrap();

    let a = resolved_key("A", 38, None);
    let k = resolved_key("K", 45, None);
    let held = [a, k.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k),
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_multi_key_matching_is_exact_and_ordered() {
    let result = make_bind(&["A", "K"], 0).unwrap();

    let a = resolved_key("A", 38, None);
    let k = resolved_key("K", 45, None);
    let x = resolved_key("X", 53, None);
    let partial = [a.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &partial,
            trigger: Some(a.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );

    let full = [a.clone(), k.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &full,
            trigger: Some(k.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &full,
            trigger: Some(a.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );

    let extra = [a, k.clone(), x];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &extra,
            trigger: Some(k),
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );
}

#[test]
fn keybinds_one_held_key_cannot_satisfy_two_patterns() {
    let result = make_bind(&["A", "code:38"], 0).unwrap();

    let a = resolved_key("A", 38, None);
    let held = [a.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(a),
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );
}

#[test]
fn keybinds_chord_partial_match_requires_ordered_prefix_trigger() {
    let result = make_bind(&["TAB", "T"], 0).unwrap();

    let tab = resolved_key("TAB", 23, None);
    let t = resolved_key("T", 28, None);
    let x = resolved_key("X", 53, None);
    let tab_held = [tab.clone()];
    let t_held = [t.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &tab_held,
            trigger: Some(tab.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &t_held,
            trigger: Some(t.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );

    let unrelated = [tab.clone(), x.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &unrelated,
            trigger: Some(x),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );

    let reversed = [t.clone(), tab.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &reversed,
            trigger: Some(tab.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );
    assert!(!result.is_fully_held(&BindEventContext {
        held_keys: &reversed,
        trigger: Some(t.clone()),
        ..BindEventContext::default()
    }));

    let full = [tab, t.clone()];
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &full,
            trigger: Some(t),
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_three_key_chord_requires_press_order() {
    let a = resolved_key("A", 38, None);
    let b = resolved_key("B", 56, None);
    let c = resolved_key("C", 54, None);
    let a_ = [a.clone()];
    let ab = [a.clone(), b.clone()];
    let ac = [a.clone(), c.clone()];
    let abc = [a.clone(), b.clone(), c.clone()];
    let bac = [b.clone(), a.clone(), c.clone()];
    let acb = [a.clone(), c.clone(), b.clone()];

    for flags in [0, BIND_FLAG_NON_CONSUMING, BIND_FLAG_RELEASE] {
        let result = make_bind(&["A", "B", "C"], flags).unwrap();

        let m = |held: &[ResolvedKey], trigger: &ResolvedKey| {
            result.matches(&BindEventContext {
                held_keys: held,
                trigger: Some(trigger.clone()),
                ..BindEventContext::default()
            })
        };
        let fully = |held: &[ResolvedKey], trigger: &ResolvedKey| {
            result.is_fully_held(&BindEventContext {
                held_keys: held,
                trigger: Some(trigger.clone()),
                ..BindEventContext::default()
            })
        };

        assert_eq!(m(&a_, &a), BindMatch::Partial);
        assert_eq!(m(&ab, &b), BindMatch::Partial);
        assert_eq!(m(&ac, &c), BindMatch::None);
        assert_eq!(
            m(&abc, &c),
            if flags == BIND_FLAG_RELEASE {
                BindMatch::Partial
            } else {
                BindMatch::Full
            }
        );
        assert_eq!(m(&bac, &c), BindMatch::None);
        assert_eq!(m(&acb, &b), BindMatch::Partial);
        assert!(fully(&abc, &c));
        assert!(!fully(&bac, &c));
        assert!(!fully(&acb, &c));
    }
}

#[test]
fn keybinds_ordered_chord_supports_keycode_patterns() {
    let result = make_bind(&["A", "code:38"], 0).unwrap();

    let first = resolved_key("A", 39, None);
    let second = resolved_key("A", 38, None);
    let full = [first.clone(), second.clone()];
    let reversed = [second.clone(), first.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &full,
            trigger: Some(second),
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &reversed,
            trigger: Some(first),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
}

#[test]
fn keybinds_release_chord_still_matches_after_prefix_is_released() {
    let result = make_bind(&["A", "B", "C"], BIND_FLAG_RELEASE).unwrap();

    let c = resolved_key("C", 54, None);
    let held = [c.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(c.clone()),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
    assert!(!result.is_fully_held(&BindEventContext {
        held_keys: &held,
        trigger: Some(c.clone()),
        ..BindEventContext::default()
    }));
    // The manager checks that the release chord was armed on an ordered full press.
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(c),
            pressed: false,
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_release_bind_completes_on_release() {
    let result = make_bind(&["K"], BIND_FLAG_RELEASE).unwrap();

    let k = resolved_key("K", 45, None);
    let held = [k.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k.clone()),
            pressed: true,
            ..BindEventContext::default()
        }),
        BindMatch::Partial
    );
    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k),
            pressed: false,
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_release_bind_uses_modifiers_at_press() {
    let result = make_bind(&["SUPER", "K"], BIND_FLAG_RELEASE).unwrap();

    let k = resolved_key("K", 45, None);
    let held = [k.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k),
            modifiers_now: MODIFIER_NONE,
            modifiers_at_press: MODIFIER_META,
            pressed: false,
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_release_bind_ignores_modifiers_pressed_after_trigger() {
    let result = make_bind(&["SUPER", "K"], BIND_FLAG_RELEASE).unwrap();

    let super_ = resolved_key("SUPER_L", 133, Some(MODIFIER_META));
    let k = resolved_key("K", 45, None);
    let held = [k.clone(), super_];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k),
            modifiers_now: MODIFIER_META,
            modifiers_at_press: MODIFIER_NONE,
            pressed: false,
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
}

#[test]
fn keybinds_modifier_release_bind_includes_trigger_modifier() {
    let result = make_bind(&["SUPER", "SUPER_L"], BIND_FLAG_RELEASE).unwrap();

    let super_ = resolved_key("SUPER_L", 133, Some(MODIFIER_META));
    let held = [super_.clone()];

    assert_eq!(
        result.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(super_),
            modifiers_now: MODIFIER_NONE,
            modifiers_at_press: MODIFIER_NONE,
            pressed: false,
            ..BindEventContext::default()
        }),
        BindMatch::Full
    );
}

#[test]
fn keybinds_catch_all_context_honors_submap_and_modifiers() {
    let result = Bind::make(
        vec!["SUPER".into(), "catchall".into()],
        BIND_FLAG_CATCH_ALL,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    )
    .unwrap();

    assert!(result.matches_context(&BindEventContext {
        modifiers_now: MODIFIER_META,
        submap: "resize".into(),
        ..BindEventContext::default()
    }));
    assert!(!result.matches_context(&BindEventContext {
        modifiers_now: MODIFIER_META,
        submap: "other".into(),
        ..BindEventContext::default()
    }));
    assert!(!result.matches_context(&BindEventContext {
        submap: "resize".into(),
        ..BindEventContext::default()
    }));
}

// HyperWM's tests: Bind::make

#[test]
fn bind_make_needs_a_callback() {
    let r = Bind::make(vec!["K".into()], 0, None, ExtraBindArgs::default());
    assert_eq!(r.err().as_deref(), Some("Bad callback"));
}

#[test]
fn bind_make_needs_a_trigger() {
    // only modifiers
    assert_eq!(
        make_bind(&["SUPER", "SHIFT"], 0).err().as_deref(),
        Some("A bind requires a trigger")
    );
    assert_eq!(
        make_bind(&[], 0).err().as_deref(),
        Some("A bind requires a trigger")
    );
}

#[test]
fn bind_make_rejects_modifiers_after_keys() {
    assert_eq!(
        make_bind(&["K", "SUPER"], 0).err().as_deref(),
        Some("Modifiers cannot appear after keys")
    );
    // a sided one too
    assert_eq!(
        make_bind(&["K", "SHIFT_L"], 0).err().as_deref(),
        Some("Modifiers cannot appear after keys")
    );
}

#[test]
fn bind_make_rejects_unknown_keys() {
    assert_eq!(
        make_bind(&["SUPER", "NotAKeyName"], 0).err().as_deref(),
        Some("Unknown key: NotAKeyName")
    );
    // a code that is no number
    assert_eq!(
        make_bind(&["code:abc"], 0).err().as_deref(),
        Some("Unknown key: code:abc")
    );
}

#[test]
fn bind_make_keeps_external_events_alone() {
    assert_eq!(
        make_bind(&["mouse:272", "K"], 0).err().as_deref(),
        Some("External events cannot be combined with other keys")
    );
    assert_eq!(
        make_bind(&["K", "mouse:272"], 0).err().as_deref(),
        Some("External events cannot be combined with other keys")
    );
    assert_eq!(
        make_bind(&["mouse:272", "mouse:273"], 0).err().as_deref(),
        Some("External events cannot be combined with other keys")
    );

    // one event, with modifiers
    let ok = make_bind(&["SUPER", "mouse:272"], 0).unwrap();
    assert_eq!(ok.modifier_mask(), MODIFIER_META);
    assert_eq!(ok.chord_size(), 1);
    assert!(make_bind(&["switch:Lid Switch"], 0).is_ok());
    assert!(make_bind(&["catchall"], BIND_FLAG_CATCH_ALL).is_ok());
    assert!(make_bind(&["mouse_up"], 0).is_ok());
}

#[test]
fn bind_make_collects_the_modifier_mask_and_names() {
    let b = make_bind(&["super", "Ctrl", "SHIFT_L", "K"], 0).unwrap();
    assert_eq!(
        b.modifier_mask(),
        MODIFIER_META | MODIFIER_CTRL | MODIFIER_SHIFT
    );
    // the unsided modifiers are not keys; the sided one is
    assert_eq!(b.key_names(), ["SHIFT_L", "K"]);
    assert_eq!(b.keys().len(), 2);
    // a sided modifier does not count to the chord
    assert_eq!(b.chord_size(), 1);

    // the other spellings of the sided names
    for name in [
        "ctrl_l",
        "CONTROL_R",
        "alt_l",
        "Super_R",
        "SHIFT_R",
        "ALT_R",
        "CTRL_R",
        "CONTROL_L",
        "SUPER_L",
    ] {
        let b = make_bind(&[name, "K"], 0).unwrap();
        assert_eq!(b.chord_size(), 1, "{name}");
        assert!(b.keys()[0].is_mod(), "{name}");
        assert_ne!(b.modifier_mask(), MODIFIER_NONE, "{name}");
    }
    assert_eq!(
        make_bind(&["ALT_L", "K"], 0).unwrap().modifier_mask(),
        MODIFIER_ALT
    );
}

#[test]
fn bind_enabled_and_flags() {
    let b = make_bind(&["K"], BIND_FLAG_REPEAT | BIND_FLAG_LOCKED).unwrap();
    assert!(b.enabled());
    b.set_enabled(false);
    assert!(!b.enabled());
    assert!(b.has_flag(BIND_FLAG_REPEAT));
    assert!(b.has_flag(BIND_FLAG_LOCKED));
    assert!(!b.has_flag(BIND_FLAG_RELEASE));
    assert_eq!(b.flags(), BIND_FLAG_REPEAT | BIND_FLAG_LOCKED);

    // a disabled bind matches nothing
    let k = resolved_key("K", 45, None);
    let held = [k.clone()];
    assert_eq!(
        b.matches(&BindEventContext {
            held_keys: &held,
            trigger: Some(k),
            ..BindEventContext::default()
        }),
        BindMatch::None
    );
}

#[test]
fn bind_invoke_returns_the_callback_result() {
    let b = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(|| BindResult {
            pass_event: true,
            success: false,
            error: "nope".into(),
            follow_up: BindFollowUp::TriggerRelease,
        })),
        ExtraBindArgs::default(),
    )
    .unwrap();

    let r = b.invoke();
    assert!(r.pass_event);
    assert!(!r.success);
    assert_eq!(r.error, "nope");
    assert_eq!(r.follow_up, BindFollowUp::TriggerRelease);
}

// matches_context: submaps, modifiers, devices

#[test]
fn bind_context_needs_the_binds_submap_unless_universal() {
    let k = resolved_key("K", 45, None);
    let held = [k.clone()];
    let ctx = |submap: &str| BindEventContext {
        held_keys: &held,
        trigger: Some(k.clone()),
        submap: submap.into(),
        ..BindEventContext::default()
    };

    let plain = make_bind(&["K"], 0).unwrap();
    assert_eq!(plain.matches(&ctx("")), BindMatch::Full);
    assert_eq!(plain.matches(&ctx("resize")), BindMatch::None);

    let universal = make_bind(&["K"], BIND_FLAG_SUBMAP_UNIVERSAL).unwrap();
    assert_eq!(universal.matches(&ctx("")), BindMatch::Full);
    assert_eq!(universal.matches(&ctx("resize")), BindMatch::Full);

    let in_resize = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    )
    .unwrap();
    assert_eq!(in_resize.matches(&ctx("resize")), BindMatch::Full);
    assert_eq!(in_resize.matches(&ctx("")), BindMatch::None);
}

#[test]
fn bind_context_modifiers_must_equal_unless_ignored() {
    let k = resolved_key("K", 45, None);
    let held = [k.clone()];
    let ctx = |mods: ModifierMask| BindEventContext {
        held_keys: &held,
        trigger: Some(k.clone()),
        modifiers_now: mods,
        ..BindEventContext::default()
    };

    let super_k = make_bind(&["SUPER", "K"], 0).unwrap();
    assert_eq!(super_k.matches(&ctx(MODIFIER_META)), BindMatch::Full);
    assert_eq!(super_k.matches(&ctx(MODIFIER_NONE)), BindMatch::None);
    assert_eq!(
        super_k.matches(&ctx(MODIFIER_META | MODIFIER_SHIFT)),
        BindMatch::None
    );

    let ignoring = make_bind(&["SUPER", "K"], BIND_FLAG_IGNORE_MODS).unwrap();
    assert_eq!(ignoring.matches(&ctx(MODIFIER_NONE)), BindMatch::Full);
    assert_eq!(
        ignoring.matches(&ctx(MODIFIER_ALT | MODIFIER_CTRL)),
        BindMatch::Full
    );

    // the modifiers at the press count on a release only
    let mut release_ctx = ctx(MODIFIER_NONE);
    release_ctx.pressed = false;
    release_ctx.modifiers_at_press = MODIFIER_META;
    let release = make_bind(&["SUPER", "K"], BIND_FLAG_RELEASE).unwrap();
    assert_eq!(release.matches(&release_ctx), BindMatch::Full);
    // a press whose modifiers are gone is no match
    let mut press_ctx = ctx(MODIFIER_NONE);
    press_ctx.modifiers_at_press = MODIFIER_META;
    assert_eq!(super_k.matches(&press_ctx), BindMatch::None);
}

#[test]
fn bind_devices_exclude_or_include() {
    let k = resolved_key("K", 45, None);
    let held = [k.clone()];
    let named = TestHid::new("my-keyboard");
    let tagged = TestHid::new("other-keyboard");
    tagged_hid_base(&tagged).device_tags.with_mut(|t| {
        t.insert("a-tag".to_string());
    });
    let device_named = TestHid::as_hid(&named);
    let device_tagged = TestHid::as_hid(&tagged);

    let ctx = |device: Sp<dyn hyperwm_compositor::devices::i_hid::IHID>| BindEventContext {
        held_keys: &held,
        trigger: Some(k.clone()),
        device,
        ..BindEventContext::default()
    };

    let devices = |names: &[&str]| ExtraBindArgs {
        devices: names.iter().map(|n| n.to_string()).collect(),
        ..ExtraBindArgs::default()
    };

    // exclusive (the default): listed devices do not trigger the bind
    let exclusive = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(BindResult::default)),
        devices(&["my-keyboard", "a-tag"]),
    )
    .unwrap();
    assert_eq!(
        exclusive.matches(&ctx(device_named.clone())),
        BindMatch::None
    );
    assert_eq!(
        exclusive.matches(&ctx(device_tagged.clone())),
        BindMatch::None
    );
    let unlisted = TestHid::new("third");
    assert_eq!(
        exclusive.matches(&ctx(TestHid::as_hid(&unlisted))),
        BindMatch::Full
    );
    // no device at all is not listed
    assert_eq!(exclusive.matches(&ctx(Sp::null())), BindMatch::Full);

    // inclusive: only the listed ones (by name or tag)
    let inclusive = Bind::make(
        vec!["K".into()],
        BIND_FLAG_DEVICE_INCLUSIVE,
        Some(Rc::new(BindResult::default)),
        devices(&["my-keyboard", "a-tag"]),
    )
    .unwrap();
    assert_eq!(inclusive.matches(&ctx(device_named)), BindMatch::Full);
    assert_eq!(inclusive.matches(&ctx(device_tagged)), BindMatch::Full);
    assert_eq!(
        inclusive.matches(&ctx(TestHid::as_hid(&unlisted))),
        BindMatch::None
    );
    assert_eq!(inclusive.matches(&ctx(Sp::null())), BindMatch::None);
    assert_eq!(inclusive.devices().len(), 2);
}

#[test]
fn bind_contains_key_and_sub_chords() {
    let b = make_bind(&["SUPER", "Q", "K"], 0).unwrap();
    assert!(b.contains_key(&resolved_key("Q", 24, None)));
    assert!(b.contains_key(&resolved_key("K", 45, None)));
    assert!(!b.contains_key(&resolved_key("A", 38, None)));

    let short = make_bind(&["SUPER", "Q"], 0).unwrap();
    let q = resolved_key("Q", 24, None);
    let k = resolved_key("K", 45, None);
    let held = [q.clone(), k.clone()];
    let ctx = BindEventContext {
        held_keys: &held,
        trigger: Some(k),
        modifiers_now: MODIFIER_META,
        ..BindEventContext::default()
    };
    assert!(short.is_sub_chord_of(&b, &ctx));
    // not the other way round, and not of itself
    assert!(!b.is_sub_chord_of(&short, &ctx));
    assert!(!short.is_sub_chord_of(&short, &ctx));

    // a chord whose keys are not held is no sub chord
    let other = make_bind(&["SUPER", "X"], 0).unwrap();
    assert!(!other.is_sub_chord_of(&b, &ctx));
}

#[test]
fn bind_is_shared_in_a_pointer() {
    // Bind lives behind an SP in the registry
    let bind: PBind = make_shared(make_bind(&["K"], 0).unwrap());
    assert!(bind.enabled());
}
