// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.

use hyperwm_compositor::managers::input::pointer_constraint_state::{
    Lifetime, PointerConstraintState,
};

#[test]
fn pointer_constraint_state_persistent_reactivation() {
    let mut state = PointerConstraintState::default();

    assert!(!state.active());
    assert!(state.activate());
    assert!(state.active());
    assert!(state.deactivate());
    assert!(!state.active());
    assert!(!state.exhausted());
    assert!(state.activate());
    assert!(state.active());
}

#[test]
fn pointer_constraint_state_oneshot_cannot_reactivate() {
    let mut state = PointerConstraintState::new(Lifetime::Oneshot);

    assert!(state.activate());
    assert!(state.deactivate());
    assert!(state.exhausted());
    assert!(!state.activate());
    assert!(!state.active());
}

#[test]
fn pointer_constraint_state_inactive_oneshot_is_not_consumed() {
    let mut state = PointerConstraintState::new(Lifetime::Oneshot);

    assert!(!state.deactivate());
    assert!(!state.exhausted());
    assert!(state.activate());
}

#[test]
fn pointer_constraint_state_repeated_transitions_do_not_notify() {
    let mut state = PointerConstraintState::default();

    assert!(state.activate());
    assert!(!state.activate());
    assert!(state.active());
    assert!(state.deactivate());
    assert!(!state.deactivate());
}
