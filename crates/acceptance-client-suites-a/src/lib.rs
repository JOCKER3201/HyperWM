// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario suites of the first protocol group: each suite drives a purpose
//! built Wayland client (`hyperwm-test-*`) and checks what the compositor
//! reports about it over IPC.

use hyperwm_acceptance::Suite;

pub mod child_window;
pub mod clientkit;
pub mod fullscreen_output;
pub mod keyboard_modifiers;
pub mod pointer_constraints;
pub mod pointer_scroll;
mod support;

/// Every suite of the group `protocols-a`, in run order.
pub fn suites() -> Vec<Suite> {
    vec![
        child_window::suite(),
        fullscreen_output::suite(),
        keyboard_modifiers::suite(),
        pointer_constraints::suite(),
        pointer_scroll::suite(),
    ]
}
