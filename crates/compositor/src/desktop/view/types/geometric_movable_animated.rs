// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// `GeometricMovableAnimated` is the struct embedded by the views that animate their geometry (windows, layer surfaces); `impl_geometric_movable_animated!(View, field)` writes their `IGeometric` and `IGeometricMovable` implementations, which delegate to it.

use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Up};

use crate::desktop::view::types::geometric::GeometricValueType;
use crate::helpers::animated_variable::AnimVarUp;

/// The geometric movable animated.
pub struct GeometricMovableAnimated {
    /// Needs to be exposed so that the child can set up the animations.
    pub real_position: Mut<AnimVarUp<Vector2D>>,
    /// The real size.
    pub real_size: Mut<AnimVarUp<Vector2D>>,
}

impl Default for GeometricMovableAnimated {
    fn default() -> Self {
        GeometricMovableAnimated::new()
    }
}

impl GeometricMovableAnimated {
    /// The child creates the animated variables.
    pub fn new() -> GeometricMovableAnimated {
        GeometricMovableAnimated {
            real_position: Mut::new(Up::null()),
            real_size: Mut::new(Up::null()),
        }
    }

    /// The position.
    pub fn position(&self, t: GeometricValueType) -> Vector2D {
        match t {
            GeometricValueType::Goal => self.real_position.pin().goal(),
            GeometricValueType::Current => self.real_position.pin().value(),
        }
    }

    /// The size.
    pub fn size(&self, t: GeometricValueType) -> Vector2D {
        match t {
            GeometricValueType::Goal => self.real_size.pin().goal(),
            GeometricValueType::Current => self.real_size.pin().value(),
        }
    }

    /// The geometric box.
    pub fn geometric_box(&self, t: GeometricValueType) -> CBox {
        match t {
            GeometricValueType::Goal => {
                CBox::from_pos_size(self.real_position.pin().goal(), self.real_size.pin().goal())
            }
            GeometricValueType::Current => CBox::from_pos_size(
                self.real_position.pin().value(),
                self.real_size.pin().value(),
            ),
        }
    }

    /// Moves the view to a position through its animated position.
    pub fn move_(&self, x: Vector2D) {
        self.real_position.pin().assign(x);
    }

    /// Resizes the view through its animated size.
    pub fn resize(&self, x: Vector2D) {
        self.real_size.pin().assign(x);
    }

    /// Sets the box.
    pub fn set_box(&self, x: CBox) {
        self.real_position.pin().assign(x.pos());
        self.real_size.pin().assign(x.size());
    }

    /// The finish animation.
    pub fn finish_animation(&self) {
        self.real_position.pin().warp(true, true);
        self.real_size.pin().warp(true, true);
    }

    /// The position animation.
    pub fn position_animation(&self) -> &Mut<AnimVarUp<Vector2D>> {
        &self.real_position
    }

    /// The size animation.
    pub fn size_animation(&self) -> &Mut<AnimVarUp<Vector2D>> {
        &self.real_size
    }
}

/// Implements `IGeometric` and `IGeometricMovable` for a view that embeds
/// [`GeometricMovableAnimated`], delegating to its embedded
/// field.
#[macro_export]
macro_rules! impl_geometric_movable_animated {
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
