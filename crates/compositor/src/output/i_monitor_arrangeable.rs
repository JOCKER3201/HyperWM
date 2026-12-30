// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.

use hyperwm_utils::math::Vector2D;

use crate::config::shared::monitor::monitor_rule::AutoDirs;
use crate::output::i_monitor_identifiable::IMonitorIdentifiable;
use crate::output::i_monitor_mutable_geometry::IMonitorMutableGeometry;

/// The monitor's arrangement: identity and mutable geometry.
pub trait IMonitorArrangeable: IMonitorIdentifiable + IMonitorMutableGeometry {
    fn explicit_position(&self) -> Option<Vector2D>;
    fn auto_direction(&self) -> AutoDirs;
    fn xwayland_position(&self) -> Vector2D;
    fn xwayland_scale(&self) -> f32;
    fn set_xwayland_position(&self, pos: &Vector2D);
    fn set_xwayland_scale(&self, scale: f32);
}
