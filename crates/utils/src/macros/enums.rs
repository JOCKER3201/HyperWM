// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The macro wraps an enum and converts arbitrary bit patterns into it, which a
// Rust enum cannot hold. The generated type therefore wraps the enum's
// underlying integer (named explicitly as the third macro argument) and the enum
// converts into it with `as`. `value()` returns that integer.
// New code should prefer `bitflags` (docs/CONVENTIONS.md section 7); this macro
// exists for call sites that need the enum-as-mask shape.

/// Exposes an enum as a mask type: `expose_enum_as_mask!(x, name, underlying)`.
///
/// `$x` must be a fieldless `Copy` enum whose discriminants fit `$under`.
/// Generates `pub struct $name($under)` with the mask operators, a
/// `From<$x>`, and `BitAnd`/`BitOr` between two `$x` values.
///
/// ```ignore
/// #[derive(Clone, Copy)]
/// #[repr(u32)]
/// enum LayerFlag { A = 1, B = 2 }
/// expose_enum_as_mask!(LayerFlag, LayerFlags, u32);
/// let m = LayerFlag::A | LayerFlag::B;
/// assert!((m & LayerFlag::A).is_set());
/// ```
#[macro_export]
macro_rules! expose_enum_as_mask {
    ($x:ty, $name:ident, $under:ty) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
        pub struct $name($under);

        impl $name {
            /// `constexpr explicit name(T value)` for integral `T`.
            pub const fn new(value: $under) -> Self {
                Self(value)
            }

            /// `explicit operator bool`: any bit set.
            pub const fn is_set(self) -> bool {
                self.0 != 0
            }

            /// `value()`: the raw mask (see the header of this file).
            pub const fn value(self) -> $under {
                self.0
            }

            /// `explicit operator T`.
            pub const fn bits(self) -> $under {
                self.0
            }
        }

        impl ::core::convert::From<$x> for $name {
            fn from(value: $x) -> Self {
                Self(value as $under)
            }
        }

        impl ::core::ops::BitAnd for $name {
            type Output = $name;
            fn bitand(self, rhs: $name) -> $name {
                $name(self.0 & rhs.0)
            }
        }

        impl ::core::ops::BitAnd<$x> for $name {
            type Output = $name;
            fn bitand(self, rhs: $x) -> $name {
                $name(self.0 & (rhs as $under))
            }
        }

        impl ::core::ops::BitOr for $name {
            type Output = $name;
            fn bitor(self, rhs: $name) -> $name {
                $name(self.0 | rhs.0)
            }
        }

        impl ::core::ops::BitOr<$x> for $name {
            type Output = $name;
            fn bitor(self, rhs: $x) -> $name {
                $name(self.0 | (rhs as $under))
            }
        }

        impl ::core::ops::Not for $name {
            type Output = $name;
            fn not(self) -> $name {
                $name(!self.0)
            }
        }

        impl ::core::ops::BitAndAssign for $name {
            fn bitand_assign(&mut self, rhs: $name) {
                self.0 &= rhs.0;
            }
        }

        impl ::core::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: $name) {
                self.0 |= rhs.0;
            }
        }

        impl ::core::ops::BitAnd for $x {
            type Output = $name;
            fn bitand(self, rhs: $x) -> $name {
                $name((self as $under) & (rhs as $under))
            }
        }

        impl ::core::ops::BitOr for $x {
            type Output = $name;
            fn bitor(self, rhs: $x) -> $name {
                $name((self as $under) | (rhs as $under))
            }
        }

        impl ::core::ops::Not for $x {
            type Output = $name;
            fn not(self) -> $name {
                $name(!(self as $under))
            }
        }
    };
}
