// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (a value type every view
// uses).
//
// The block reason and its mask `FocusBlockReasons` are one bit-set newtype (docs/CONVENTIONS.md, section 7); the enum's values are its constants.

use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

// shoutout Ford Focus Mk2 2007
/// The reasons that block the focus of a view, as a bit set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FocusBlockReasons(pub u8);

/// A block reason (the enum's values are [`FocusBlockReasons`]' constants).
pub type FocusBlockReason = FocusBlockReasons;

impl FocusBlockReasons {
    pub const FOCUS_BLOCK_NONE: FocusBlockReasons = FocusBlockReasons(0);
    pub const FOCUS_BLOCK_GROUP_INACTIVE: FocusBlockReasons = FocusBlockReasons(1 << 0);
    pub const FOCUS_BLOCK_MONOCLE_INACTIVE: FocusBlockReasons = FocusBlockReasons(1 << 1);
    pub const FOCUS_BLOCK_BELOW_FULLSCREEN: FocusBlockReasons = FocusBlockReasons(1 << 2);
    /// HyperWM: the window is hidden under the desktop or in the background
    /// (`crate::home::hidden_state`, docs/HOME.md section 2.2).
    pub const FOCUS_BLOCK_HIDDEN: FocusBlockReasons = FocusBlockReasons(1 << 3);
    pub const FOCUS_BLOCK_ALL: FocusBlockReasons = FocusBlockReasons(u8::MAX);

    /// Whether any bit is set.
    pub fn any(self) -> bool {
        self.0 != 0
    }
}

impl BitOr for FocusBlockReasons {
    type Output = FocusBlockReasons;
    fn bitor(self, rhs: FocusBlockReasons) -> FocusBlockReasons {
        FocusBlockReasons(self.0 | rhs.0)
    }
}

impl BitAnd for FocusBlockReasons {
    type Output = FocusBlockReasons;
    fn bitand(self, rhs: FocusBlockReasons) -> FocusBlockReasons {
        FocusBlockReasons(self.0 & rhs.0)
    }
}

impl BitOrAssign for FocusBlockReasons {
    fn bitor_assign(&mut self, rhs: FocusBlockReasons) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for FocusBlockReasons {
    fn bitand_assign(&mut self, rhs: FocusBlockReasons) {
        self.0 &= rhs.0;
    }
}

impl Not for FocusBlockReasons {
    type Output = FocusBlockReasons;
    fn not(self) -> FocusBlockReasons {
        FocusBlockReasons(!self.0)
    }
}
