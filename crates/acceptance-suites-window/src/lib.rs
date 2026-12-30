// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The window management acceptance suites.

pub mod activating_client;
pub mod geometry_client;
mod helpers;
mod window;

/// Every suite of the group.
pub fn suites() -> Vec<hyperwm_acceptance::Suite> {
    vec![window::suite()]
}
