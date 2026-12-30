// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.

use crate::output::i_monitor_addressable::IMonitorAddressable;
use crate::shared_defs::MonitorId;

/// The monitor's identity: its id and its address.
pub trait IMonitorIdentifiable: IMonitorAddressable {
    fn id(&self) -> MonitorId;
}
