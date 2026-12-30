// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.

use hyperwm_backend::output::output::IOutput;
use hyperwm_utils::memory::Sp;

use crate::output::i_monitor_geometry::IMonitorGeometry;
use crate::output::i_monitor_identifiable::IMonitorIdentifiable;

/// The monitor's queryable state: identity and geometry.
pub trait IMonitorQueryable: IMonitorIdentifiable + IMonitorGeometry {
    fn enabled(&self) -> bool;
    fn has_output(&self) -> bool;
    fn output(&self) -> Sp<dyn IOutput>;
}
