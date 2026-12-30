// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of the `confine_pointer` window rule next to a client's own pointer constraint
// (src/managers/input/pointer_constraint_controller.rs, src/protocols/pointer_constraints.rs): a
// window on a test backend, a simulated mouse on simulated evdev nodes, an in-process
// compositor and a client over a socketpair. Expected values come from the pointer-constraints
// protocol (a destroyed constraint stops constraining the pointer) and from the rule's meaning
// (the pointer stays inside the window's box), never from running the code under test.

mod input_support;

use std::cell::Cell;
use std::rc::Rc;

use hypertk_evdev::{EV_REL, REL_X};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_test_client::client::pointer_constraints_unstable_v1::{
    CcZwpConfinedPointerV1, CcZwpLockedPointerV1, CcZwpPointerConstraintsV1,
    ZWP_POINTER_CONSTRAINTS_V1_INTERFACE, ZwpPointerConstraintsV1Lifetime,
};
use hyperwm_utils::math::{CBox, Vector2D};
use input_support::*;

/// The window's box: 320x240 at (100, 100), so its right edge is at x = 420.
const WINDOW_BOX: (f64, f64, f64, f64) = (100.0, 100.0, 320.0, 240.0);
const WINDOW_RIGHT: f64 = 420.0;

struct Scene {
    f: Fixture,
    mouse: TestInputDevice,
    window: WindowSp,
    surf: Surf,
    constraints: hyperwm_utils::memory::Sp<CcZwpPointerConstraintsV1>,
}

/// A window under the pointer that has the keyboard focus, with a `confine_pointer` rule on it.
fn scene(name: &str) -> Scene {
    let mut f = Fixture::new(name, &[("input:force_no_accel", ConfigData::Int(1))]);
    f.bind_seat_devices();
    let _kb = f
        .devices
        .add(&InputDeviceSpec::keyboard(&format!("{name} keyboard")));
    let mouse = f
        .devices
        .add(&InputDeviceSpec::mouse(&format!("{name} mouse")));
    let (x, y, w, h) = WINDOW_BOX;
    let (window, surf) = f.window("org.example.confined", CBox::new(x, y, w, h));
    G_SEAT_MANAGER.pin().set_keyboard_focus(surf.server.clone());
    f.move_to(&mouse, 200.0, 200.0);
    f.roundtrip();
    assert!(G_SEAT_MANAGER.pin().state.borrow().pointer_focus == surf.server);
    assert!(G_SEAT_MANAGER.pin().state.borrow().keyboard_focus == surf.server);
    let constraints =
        CcZwpPointerConstraintsV1::new(f.bind(&ZWP_POINTER_CONSTRAINTS_V1_INTERFACE, 1));
    f.roundtrip();
    window
        .rule_applicator
        .confine_pointer()
        .borrow_mut()
        .set(true, OverridePriority::WindowRule);
    Scene {
        f,
        mouse,
        window,
        surf,
        constraints,
    }
}

fn pointer_position() -> Vector2D {
    G_INPUT_MANAGER.pin().get_mouse_coords_internal()
}

#[test]
fn the_rule_confines_the_pointer_to_the_window() {
    let s = scene("pcr-rule-only");
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    // the rule is no native constraint: `is_constrained` stays false
    assert!(!G_INPUT_MANAGER.pin().is_constrained());

    s.f.devices.send(&s.mouse, &[(EV_REL, REL_X, 900)]);
    let pos = pointer_position();
    assert!(
        pos.x <= WINDOW_RIGHT && pos.x >= WINDOW_RIGHT - 1.0,
        "{pos:?}"
    );
    assert_eq!(pos.y, 200.0);
    let _ = &s.window;
}

#[test]
fn a_native_lock_overrides_the_rule_and_the_rule_returns_when_it_is_destroyed() {
    let s = scene("pcr-lock-destroy");
    let unlocked = Rc::new(Cell::new(0));
    let lock = CcZwpLockedPointerV1::new(
        s.constraints
            .send_lock_pointer(
                &s.surf.surface,
                s.f.pointer.as_ref().expect("pointer"),
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("lock_pointer"),
    );
    let u = unlocked.clone();
    lock.set_unlocked(move |_| u.set(u.get() + 1));
    s.f.roundtrip();
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    s.f.roundtrip();
    assert!(G_INPUT_MANAGER.pin().is_locked());

    // the lock wins over the rule: the pointer does not move at all
    s.f.devices.send(&s.mouse, &[(EV_REL, REL_X, 50)]);
    assert_eq!(pointer_position(), Vector2D::new(200.0, 200.0));

    // the client destroys its lock: the rule takes hold at once, without any refocus
    lock.send_destroy();
    s.f.roundtrip();
    assert!(!G_INPUT_MANAGER.pin().is_locked());
    assert!(!s.surf.server.desktop_surface.pin().constraint().valid());

    s.f.devices.send(&s.mouse, &[(EV_REL, REL_X, 900)]);
    let pos = pointer_position();
    assert!(
        pos.x <= WINDOW_RIGHT && pos.x >= WINDOW_RIGHT - 1.0,
        "the confine_pointer rule must hold the pointer in the window again: {pos:?}"
    );
    assert_eq!(pos.y, 200.0);
    // a lock destroyed by the client is not told it was unlocked
    assert_eq!(unlocked.get(), 0);
}

#[test]
fn a_native_confinement_destroyed_by_the_client_leaves_the_rule_in_charge() {
    let s = scene("pcr-confine-destroy");
    let confine = CcZwpConfinedPointerV1::new(
        s.constraints
            .send_confine_pointer(
                &s.surf.surface,
                s.f.pointer.as_ref().expect("pointer"),
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("confine_pointer"),
    );
    s.f.roundtrip();
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    s.f.roundtrip();
    assert!(G_INPUT_MANAGER.pin().is_constrained());
    assert!(!G_INPUT_MANAGER.pin().is_locked());

    confine.send_destroy();
    s.f.roundtrip();
    assert!(!G_INPUT_MANAGER.pin().is_constrained());

    s.f.devices.send(&s.mouse, &[(EV_REL, REL_X, 900)]);
    let pos = pointer_position();
    assert!(
        pos.x <= WINDOW_RIGHT && pos.x >= WINDOW_RIGHT - 1.0,
        "{pos:?}"
    );
}

#[test]
fn a_destroyed_lock_without_the_rule_frees_the_pointer() {
    let s = scene("pcr-lock-destroy-no-rule");
    s.window
        .rule_applicator
        .confine_pointer()
        .borrow_mut()
        .unset(OverridePriority::WindowRule);
    let lock = CcZwpLockedPointerV1::new(
        s.constraints
            .send_lock_pointer(
                &s.surf.surface,
                s.f.pointer.as_ref().expect("pointer"),
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("lock_pointer"),
    );
    s.f.roundtrip();
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    s.f.roundtrip();
    assert!(G_INPUT_MANAGER.pin().is_locked());

    lock.send_destroy();
    s.f.roundtrip();
    assert!(!G_INPUT_MANAGER.pin().is_constrained());
    s.f.devices.send(&s.mouse, &[(EV_REL, REL_X, 400)]);
    assert_eq!(pointer_position(), Vector2D::new(600.0, 200.0));
}
