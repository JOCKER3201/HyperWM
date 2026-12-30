// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The input suites of the HyperWM acceptance harness: key bindings, keyboard
//! event handling, touchpad gestures, and the workspace and special workspace
//! swipes.

#[macro_use]
mod util;

pub mod gestures;
pub mod keybinds;
pub mod keyboard_input;
pub mod special_workspace_swipe;
pub mod workspace_swipe;

use hyperwm_acceptance::Suite;

/// Every suite of the `input` group, in run order.
pub fn suites() -> Vec<Suite> {
    vec![
        keybinds::suite(),
        keyboard_input::suite(),
        gestures::suite(),
        workspace_swipe::suite(),
        special_workspace_swipe::suite(),
    ]
}
