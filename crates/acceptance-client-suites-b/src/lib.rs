// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario suites of the second protocol group: each suite drives a purpose
//! built Wayland client (`hyperwm-test-*`) and checks what the compositor
//! reports about it over IPC.
//!
//! Clients: pointer warp, keyboard shortcuts inhibitor, surface scale and
//! transform, popup rendering and the wlr foreign toplevel manager.

use hyperwm_acceptance::Suite;

pub mod clientkit;
pub mod foreign_toplevel;
pub mod pointer_warp;
pub mod popup;
pub mod scale_transform;
pub mod shortcut_inhibitor;
mod support;

/// Every suite of the group `protocols-b`, in run order.
pub fn suites() -> Vec<Suite> {
    vec![
        pointer_warp::suite(),
        shortcut_inhibitor::suite(),
        scale_transform::suite(),
        popup::suite(),
        foreign_toplevel::suite(),
    ]
}
