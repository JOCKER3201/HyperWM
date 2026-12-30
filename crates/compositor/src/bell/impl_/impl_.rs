// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (an interface).

use hyperwm_utils::memory::Castable;

/// The interface of a bell implementation.
pub trait IBellImpl: Castable {
    /// Plays the bell sound.
    fn play(&self);
}
