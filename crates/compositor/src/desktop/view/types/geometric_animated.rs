// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// `GeometricAnimated` is the struct embedded by the view that animates its geometry; `impl_geometric_animated!(View, field)` writes the `IGeometric` implementation that delegates to it.

use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Up};

use crate::desktop::view::types::geometric::GeometricValueType;
use crate::helpers::animated_variable::AnimVarUp;

/// The geometric animated.
pub struct GeometricAnimated {
    /// The real position (managed by the child).
    pub real_position: Mut<AnimVarUp<Vector2D>>,
    /// The real size (managed by the child).
    pub real_size: Mut<AnimVarUp<Vector2D>>,
}

impl Default for GeometricAnimated {
    fn default() -> Self {
        GeometricAnimated::new()
    }
}

impl GeometricAnimated {
    /// The child creates the animated variables.
    pub fn new() -> GeometricAnimated {
        GeometricAnimated {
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

    /// The finish animation.
    pub fn finish_animation(&self) {
        self.real_position.pin().warp(true, true);
        self.real_size.pin().warp(true, true);
    }
}

/// Implements `IGeometric` for a view that embeds `GeometricAnimated`,
/// delegating to its embedded [`GeometricAnimated`] field.
#[macro_export]
macro_rules! impl_geometric_animated {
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
