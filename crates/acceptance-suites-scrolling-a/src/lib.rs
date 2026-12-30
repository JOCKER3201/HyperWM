// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Acceptance suites for the scrolling layout, first half (the first 25 tests).

pub mod scrolling;

/// The suites of this group, in the order they run.
pub fn suites() -> Vec<hyperwm_acceptance::Suite> {
    vec![scrolling::suite()]
}
