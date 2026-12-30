// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Acceptance suites for the scrolling layout, second half: the behaviour of
//! the scrolling view and its mouse, group and multi-monitor interactions.

pub mod scrolling;

/// Every suite of this group.
pub fn suites() -> Vec<hyperwm_acceptance::Suite> {
    vec![scrolling::suite()]
}
