// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The layout suites of the HyperWM acceptance harness: monocle, general
//! layout behaviour, window groups, `moveintoorcreategroup` and window tags.
//! The group binary `hyperwm-acceptance-group-layouts` runs them all.

mod common;
pub mod groups;
pub mod layout;
pub mod monocle;
pub mod move_into_or_create_group;
pub mod tags;

use hyperwm_acceptance::Suite;

/// Every suite of the `layouts` group, in the order they run.
pub fn suites() -> Vec<Suite> {
    vec![
        monocle::suite(),
        layout::suite(),
        groups::suite(),
        move_into_or_create_group::suite(),
        tags::suite(),
    ]
}
