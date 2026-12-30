// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.

use hyperwm_utils::math::{CBox, Transform, Vector2D};
use hyperwm_utils::memory::Castable;

/// The monitor geometry interface.
pub trait IMonitorGeometry: Castable {
    fn position(&self) -> Vector2D;
    fn size(&self) -> Vector2D;
    fn pixel_size(&self) -> Vector2D;
    fn transformed_size(&self) -> Vector2D;
    fn scale(&self) -> f32;
    fn transform(&self) -> Transform;
    fn logical_box(&self) -> CBox;
    fn logical_box_minus_reserved(&self) -> CBox;
    fn middle(&self) -> Vector2D;
}
