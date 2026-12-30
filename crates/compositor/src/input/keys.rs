// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Written in full by the architect of the fleet Skeleton (dispatchers and
// gestures use the modifier mask); owner: compositor-init.
//
// The keyboard modifiers are the bit-set newtype `ModifierMask` with the `MODIFIER_*` constants (docs/CONVENTIONS.md, section 7: flag enums).

use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

/// The set of keyboard modifiers as a bit mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ModifierMask(pub u8);

pub const MODIFIER_NONE: ModifierMask = ModifierMask(0);
pub const MODIFIER_SHIFT: ModifierMask = ModifierMask(1 << 0);
pub const MODIFIER_CAPS: ModifierMask = ModifierMask(1 << 1);
pub const MODIFIER_CTRL: ModifierMask = ModifierMask(1 << 2);
pub const MODIFIER_ALT: ModifierMask = ModifierMask(1 << 3);
pub const MODIFIER_MOD2: ModifierMask = ModifierMask(1 << 4);
pub const MODIFIER_MOD3: ModifierMask = ModifierMask(1 << 5);
pub const MODIFIER_META: ModifierMask = ModifierMask(1 << 6);
pub const MODIFIER_MOD5: ModifierMask = ModifierMask(1 << 7);

impl ModifierMask {
    /// The raw bit mask.
    pub fn value(self) -> u8 {
        self.0
    }

    /// Whether any modifier is set.
    pub fn any(self) -> bool {
        self.0 != 0
    }
}

impl BitOr for ModifierMask {
    type Output = ModifierMask;
    fn bitor(self, rhs: ModifierMask) -> ModifierMask {
        ModifierMask(self.0 | rhs.0)
    }
}

impl BitAnd for ModifierMask {
    type Output = ModifierMask;
    fn bitand(self, rhs: ModifierMask) -> ModifierMask {
        ModifierMask(self.0 & rhs.0)
    }
}

impl Not for ModifierMask {
    type Output = ModifierMask;
    fn not(self) -> ModifierMask {
        ModifierMask(!self.0)
    }
}

impl BitOrAssign for ModifierMask {
    fn bitor_assign(&mut self, rhs: ModifierMask) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for ModifierMask {
    fn bitand_assign(&mut self, rhs: ModifierMask) {
        self.0 &= rhs.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_bits_have_the_documented_values() {
        // The modifier bits: SHIFT 1, CAPS 2, CTRL 4, ALT 8, MOD2 16, MOD3 32, META 64, MOD5 128
        let all = [
            (MODIFIER_SHIFT, 1u8),
            (MODIFIER_CAPS, 2),
            (MODIFIER_CTRL, 4),
            (MODIFIER_ALT, 8),
            (MODIFIER_MOD2, 16),
            (MODIFIER_MOD3, 32),
            (MODIFIER_META, 64),
            (MODIFIER_MOD5, 128),
        ];
        for (mask, bits) in all {
            assert_eq!(mask.value(), bits);
            assert!(mask.any());
        }
        assert_eq!(MODIFIER_NONE.value(), 0);
        assert!(!MODIFIER_NONE.any());
    }

    #[test]
    fn mask_operators() {
        let mut m = MODIFIER_SHIFT | MODIFIER_CTRL;
        assert_eq!(m.value(), 5);
        assert_eq!((m & MODIFIER_CTRL), MODIFIER_CTRL);
        assert!(!(m & MODIFIER_ALT).any());
        m |= MODIFIER_META;
        assert_eq!(m.value(), 69);
        m &= !MODIFIER_SHIFT;
        assert_eq!(m, MODIFIER_CTRL | MODIFIER_META);
        assert_eq!(ModifierMask::default(), MODIFIER_NONE);
    }
}
