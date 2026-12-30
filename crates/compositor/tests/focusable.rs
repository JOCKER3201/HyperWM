// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The test class's mutable counters live in `Cell`s (handlers get `&self`).

use std::cell::Cell;

use hyperwm_compositor::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use hyperwm_compositor::desktop::view::focusable::focusable::{FocusableBase, IFocusable};

struct TestFocusable {
    base: FocusableBase,
    available: Cell<bool>,
    last_blocked_state: Cell<bool>,
    state_updates: Cell<i32>,
}

hyperwm_utils::impl_castable!(TestFocusable: dyn IFocusable);

impl TestFocusable {
    fn new() -> TestFocusable {
        TestFocusable {
            base: FocusableBase::new(),
            available: Cell::new(true),
            last_blocked_state: Cell::new(false),
            state_updates: Cell::new(0),
        }
    }

    fn set_available(&self, available: bool) {
        self.available.set(available);
    }

    fn state_updates(&self) -> i32 {
        self.state_updates.get()
    }

    fn last_blocked_state(&self) -> bool {
        self.last_blocked_state.get()
    }
}

impl IFocusable for TestFocusable {
    fn focusable_base(&self) -> &FocusableBase {
        &self.base
    }

    fn focus_available(&self) -> bool {
        self.available.get()
    }

    fn on_input_block_state_updated(&self, blocked: bool) {
        self.state_updates.set(self.state_updates.get() + 1);
        self.last_blocked_state.set(blocked);
    }
}

#[test]
fn focusable_combines_availability_and_block_state() {
    let focusable = TestFocusable::new();

    assert!(focusable.accepts_input());

    focusable.set_available(false);
    assert!(!focusable.accepts_input());

    focusable.set_available(true);
    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, true);
    assert!(!focusable.accepts_input());
    assert!(focusable.last_blocked_state());
    assert_eq!(focusable.state_updates(), 1);

    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, false);
    assert!(focusable.accepts_input());
    assert!(!focusable.last_blocked_state());
    assert_eq!(focusable.state_updates(), 2);
}

#[test]
fn focusable_tracks_independent_block_reasons() {
    let focusable = TestFocusable::new();

    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, true);
    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN, true);

    assert!(focusable.is_input_blocked());
    assert!(
        focusable.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE)
    );
    assert!(focusable.is_input_blocked_reason_any_of(
        FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE
            | FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN
    ));
    assert!(
        focusable.has_input_blocked_reasons_besides(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE)
    );
    assert!(
        !focusable.no_input_blocked_reasons_besides(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE)
    );
    assert_eq!(focusable.state_updates(), 2);

    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, false);

    assert!(focusable.is_input_blocked());
    assert!(
        focusable.no_input_blocked_reasons_besides(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN)
    );
    assert_eq!(focusable.state_updates(), 3);

    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN, false);

    assert!(!focusable.is_input_blocked());
    assert!(focusable.no_input_blocked_reasons_besides(FocusBlockReasons::FOCUS_BLOCK_NONE));
    assert_eq!(focusable.state_updates(), 4);
}

#[test]
fn focusable_ignores_none_reason() {
    let focusable = TestFocusable::new();

    focusable.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_NONE, true);

    assert!(!focusable.is_input_blocked());
    assert_eq!(focusable.state_updates(), 0);
}
