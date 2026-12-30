// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// `override_controller()` is a thread-local `Sp` created on first use (docs/CONVENTIONS.md, section 5).
// The events are `SignalT<String>` signals.

use std::cell::RefCell;

use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_utils::signal::SignalT;

/// The cursor shape override group.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorShapeOverrideGroup {
    /// unknown group - lowest priority
    Unknown = 0,
    /// window edges for resizing from edge
    WindowEdge,
    /// Drag and drop
    Dnd,
    /// special action: drag, kill, etc.
    SpecialAction,
}

pub const CURSOR_OVERRIDE_END: usize = 4;

/// The shape override controller events.
#[derive(Default)]
pub struct ShapeOverrideControllerEvents {
    /// if string is empty, override was cleared
    pub override_changed: SignalT<String>,
}

/// The shape override controller.
pub struct ShapeOverrideController {
    pub events: ShapeOverrideControllerEvents,

    overrides: Mut<[String; CURSOR_OVERRIDE_END]>,
    override_shape: Mut<String>,
}

impl Default for ShapeOverrideController {
    fn default() -> Self {
        ShapeOverrideController {
            events: ShapeOverrideControllerEvents::default(),
            overrides: Mut::new(Default::default()),
            override_shape: Mut::new(String::new()),
        }
    }
}

impl Object for ShapeOverrideController {}
hyperwm_utils::impl_castable!(ShapeOverrideController);

impl ShapeOverrideController {
    /// Sets the override.
    pub fn set_override(&self, name: &str, group: CursorShapeOverrideGroup) {
        if self.overrides.borrow()[group as usize] == name {
            return;
        }

        self.overrides.borrow_mut()[group as usize] = name.to_owned();

        self.recheck_overrides_resend_if_changed();
    }

    pub fn unset_override(&self, group: CursorShapeOverrideGroup) {
        if self.overrides.borrow()[group as usize].is_empty() {
            return;
        }

        self.overrides.borrow_mut()[group as usize] = String::new();

        self.recheck_overrides_resend_if_changed();
    }

    fn recheck_overrides_resend_if_changed(&self) {
        let overrides = self.overrides.get();
        for s in overrides.iter().rev() {
            if s.is_empty() {
                continue;
            }

            if *s == self.override_shape.get() {
                return;
            }

            self.override_shape.set(s.clone());
            self.events.override_changed.emit(s.clone());
            return;
        }

        if self.override_shape.borrow().is_empty() {
            return;
        }

        self.override_shape.set(String::new());
        self.events.override_changed.emit(String::new());
    }

    /// The current override shape, for tests.
    pub fn override_shape(&self) -> String {
        self.override_shape.get()
    }
}

thread_local! {
    static OVERRIDE_CONTROLLER: RefCell<Sp<ShapeOverrideController>> = const { RefCell::new(Sp::null()) };
}

pub fn override_controller() -> Sp<ShapeOverrideController> {
    OVERRIDE_CONTROLLER.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_null() {
            *c = make_shared(ShapeOverrideController::default());
        }
        c.clone()
    })
}
