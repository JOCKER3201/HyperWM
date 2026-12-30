// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// The concrete base class is the struct `GeometricMovableStatic`, embedded by the view deriving from it; `impl_geometric_movable_static!(View, field)` writes the delegating `IGeometric` and `IGeometricMovable` implementations.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Mut;

use crate::desktop::view::types::geometric::GeometricValueType;

/// The geometric movable static.
#[derive(Default)]
pub struct GeometricMovableStatic {
    /// The box.
    box_: Mut<CBox>,
}

impl GeometricMovableStatic {
    /// Creates the geometric movable static.
    pub fn new() -> GeometricMovableStatic {
        GeometricMovableStatic::default()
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

    /// Moves it.
    pub fn move_(&self, x: Vector2D) {
        let mut b = self.box_.borrow_mut();
        b.x = x.x;
        b.y = x.y;
    }

    /// The resize.
    pub fn resize(&self, x: Vector2D) {
        let mut b = self.box_.borrow_mut();
        b.w = x.x;
        b.h = x.y;
    }

    /// Sets the box.
    pub fn set_box(&self, x: CBox) {
        self.box_.set(x);
    }
}

/// Implements `IGeometric` and `IGeometricMovable` for a view that embeds
/// `GeometricMovableStatic`.
#[macro_export]
macro_rules! impl_geometric_movable_static {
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

        impl $crate::desktop::view::types::geometric_movable::IGeometricMovable for $ty {
            fn move_(&self, x: hyperwm_utils::math::Vector2D) {
                self.$field.move_(x)
            }

            fn resize(&self, x: hyperwm_utils::math::Vector2D) {
                self.$field.resize(x)
            }

            fn set_box(&self, x: hyperwm_utils::math::CBox) {
                self.$field.set_box(x)
            }
        }
    };
}
