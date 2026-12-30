// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Name results are owned `String`s (implementors keep their names behind `Mut`).

use hyperwm_utils::memory::Castable;

/// The monitor addressable interface.
pub trait IMonitorAddressable: Castable {
    fn name(&self) -> String;
    fn description(&self) -> String;
    fn short_description(&self) -> String;
    fn matches_static_selector(&self, selector: &str) -> bool;
}
