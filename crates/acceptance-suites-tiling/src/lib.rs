// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Acceptance suites of the tiling layouts: dwindle and master. The group
//! binary `hyperwm-acceptance-group-tiling` runs both.

#[macro_use]
mod support;

mod dwindle;
mod fullscreen;
mod master;

use hyperwm_acceptance::Suite;

/// Every suite of the group, in the order they run.
pub fn suites() -> Vec<Suite> {
    vec![dwindle::suite(), master::suite()]
}
