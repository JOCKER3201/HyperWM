// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.

use hyperwm_utils::math::Vector2D;

use crate::output::i_monitor_geometry::IMonitorGeometry;

/// The monitor's geometry, which can be changed.
pub trait IMonitorMutableGeometry: IMonitorGeometry {
    fn move_to(&self, pos: &Vector2D);
}
