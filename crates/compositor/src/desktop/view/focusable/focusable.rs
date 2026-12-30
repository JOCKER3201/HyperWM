// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop: the supertrait of
// `IView` (docs/DESKTOP.md, section 4.1). The owner maintains it.
//
// The reasons live in `FocusableBase`, embedded by every view; the methods that are not required are default trait methods that are never overridden.

use hyperwm_utils::memory::{Castable, Mut};

use crate::desktop::view::focusable::focus_block_reasons::{FocusBlockReason, FocusBlockReasons};

/// The data member of `IFocusable`: the block reasons.
pub struct FocusableBase {
    /// The reasons.
    reasons: Mut<FocusBlockReasons>,
}

impl FocusableBase {
    /// Creates the focusable base.
    pub fn new() -> FocusableBase {
        FocusableBase {
            reasons: Mut::new(FocusBlockReasons::FOCUS_BLOCK_NONE),
        }
    }
}

impl Default for FocusableBase {
    fn default() -> Self {
        FocusableBase::new()
    }
}

/// The focusable.
pub trait IFocusable: Castable {
    /// The embedded data member of `IFocusable`.
    fn focusable_base(&self) -> &FocusableBase;

    /// Whether the surface intrinsically accepts input. Desktop state may still block it.
    fn focus_available(&self) -> bool;

    /// Whether the view accepts input. Never override.
    fn accepts_input(&self) -> bool {
        self.focus_available() && !self.is_input_blocked()
    }

    /// Sets or clears a block reason. Never override.
    fn set_input_blocked(&self, reason: FocusBlockReason, blocked: bool) {
        if reason == FocusBlockReasons::FOCUS_BLOCK_NONE {
            return;
        }

        if blocked {
            self.focusable_base().reasons.borrow_mut().0 |= reason.0;
        } else {
            self.focusable_base().reasons.borrow_mut().0 &= !reason.0;
        }

        self.on_input_block_state_updated(self.is_input_blocked());
    }

    /// Whether the input is blocked. Never override.
    fn is_input_blocked(&self) -> bool {
        self.focusable_base().reasons.get() != FocusBlockReasons::FOCUS_BLOCK_NONE
    }

    /// Whether the input is blocked by any of the reasons. Never override.
    fn is_input_blocked_reason_any_of(&self, reasons: FocusBlockReasons) -> bool {
        (self.focusable_base().reasons.get() & reasons).any()
    }

    /// Whether no input is blocked by reasons besides these. Never override.
    fn no_input_blocked_reasons_besides(&self, reasons: FocusBlockReasons) -> bool {
        !(self.focusable_base().reasons.get() & !reasons).any()
    }

    /// Whether input is blocked by reasons besides these. Never override.
    fn has_input_blocked_reasons_besides(&self, reasons: FocusBlockReasons) -> bool {
        !self.no_input_blocked_reasons_besides(reasons)
    }

    /// Handles the input block state updated.
    fn on_input_block_state_updated(&self, blocked: bool) {
        let _ = blocked;
    }
}
