// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario suites of the third protocol group: each suite drives a purpose
//! built Wayland client (`hyperwm-test-*`) and checks what the compositor
//! reports about it over IPC and through the protocol.
//!
//! The clients live in `src/bin`; they share [`clientkit`].

use hyperwm_acceptance::Suite;

pub mod activation;
pub mod clientkit;
pub mod initial_maximize;
pub mod interactive;
mod support;
pub mod toplevel_capture;

/// Every suite of the group `protocols-c`, in run order.
pub fn suites() -> Vec<Suite> {
    vec![
        toplevel_capture::suite(),
        activation::suite(),
        initial_maximize::suite(),
        interactive::suite(),
    ]
}
