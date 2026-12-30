// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// The struct is `GeometricStatic` (its box is public to the crate: the object manages its own box itself); `impl_geometric_static!(View, field)` writes the delegating `IGeometric` implementation.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Mut;

use crate::desktop::view::types::geometric::GeometricValueType;

/// The geometric static.
#[derive(Default)]
pub struct GeometricStatic {
    /// Non-movable, the object manages its own box itself.
    pub(crate) box_: Mut<CBox>,
}

impl GeometricStatic {
    /// Creates the geometric static.
    pub fn new() -> GeometricStatic {
        GeometricStatic::default()
    }

    /// The position.
    pub fn position(&self, _t: GeometricValueType) -> Vector2D {
        self.box_.get().pos()
    }

    /// The size.
    pub fn size(&self, _t: GeometricValueType) -> Vector2D {
        self.box_.get().size()
    }

    /// The geometric box.
    pub fn geometric_box(&self, _t: GeometricValueType) -> CBox {
        self.box_.get()
    }
}

/// Implements `IGeometric` for a view that embeds `GeometricStatic`.
#[macro_export]
macro_rules! impl_geometric_static {
    ($ty:ty, $field:ident) => {
        impl $crate::desktop::view::types::geometric::IGeometric for $ty {
            fn position(
                &self,
                t: $crate::desktop::view::types::geometric::GeometricValueType,
            ) -> hyperwm_utils::math::Vector2D {
                self.$field.position(t)
            }

            fn size(
                &self,
                t: $crate::desktop::view::types::geometric::GeometricValueType,
            ) -> hyperwm_utils::math::Vector2D {
                self.$field.size(t)
            }

            fn geometric_box(
                &self,
                t: $crate::desktop::view::types::geometric::GeometricValueType,
            ) -> hyperwm_utils::math::CBox {
                self.$field.geometric_box(t)
            }
        }
    };
}
