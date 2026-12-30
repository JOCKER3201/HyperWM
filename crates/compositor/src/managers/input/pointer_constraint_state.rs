// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.
//
// Test: crates/compositor/tests/pointer_constraint_state.rs.

/// The lifetime.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lifetime {
    #[default]
    Persistent = 0,
    Oneshot,
}

/// The pointer constraint state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerConstraintState {
    lifetime: Lifetime,
    active: bool,
    exhausted: bool,
}

impl PointerConstraintState {
    /// Creates a state with a lifetime (the persistent lifetime is the default).
    pub fn new(lifetime: Lifetime) -> PointerConstraintState {
        PointerConstraintState {
            lifetime,
            active: false,
            exhausted: false,
        }
    }

    pub fn activate(&mut self) -> bool {
        if self.active || self.exhausted {
            return false;
        }

        self.active = true;
        true
    }

    pub fn deactivate(&mut self) -> bool {
        if !self.active {
            return false;
        }

        self.active = false;
        self.exhausted = self.lifetime == Lifetime::Oneshot;
        true
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn exhausted(&self) -> bool {
        self.exhausted
    }
}
