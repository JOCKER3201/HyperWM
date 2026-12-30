// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).

use hyperwm_utils::math::{CBox, Vector2D};

use crate::desktop::view::types::geometric::IGeometric;

/// The geometric movable.
pub trait IGeometricMovable: IGeometric {
    /// Moves it.
    fn move_(&self, x: Vector2D);

    /// The resize.
    fn resize(&self, x: Vector2D);

    /// Sets the box.
    fn set_box(&self, x: CBox);
}
