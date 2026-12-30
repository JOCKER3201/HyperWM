// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1). The owner maintains it.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Castable, Sp};

/// The geometric value type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GeometricValueType {
    #[default]
    Current = 0,
    Goal,
}

/// The geometric.
pub trait IGeometric: Castable {
    /// The position.
    fn position(&self, type_: GeometricValueType) -> Vector2D;

    /// The size.
    fn size(&self, type_: GeometricValueType) -> Vector2D;

    /// The geometric box.
    fn geometric_box(&self, type_: GeometricValueType) -> CBox;

    /// The geometric children.
    fn geometric_children(&self) -> Vec<Sp<dyn IGeometric>> {
        Vec::new()
    }
}
