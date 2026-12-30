// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop.

use hyperwm_utils::memory::Castable;

/// The client mappable.
pub trait IClientMappable: Castable {
    /// Whether mapped.
    fn is_mapped(&self) -> bool;
}
