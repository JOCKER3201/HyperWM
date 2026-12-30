// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The focus group of the HyperWM acceptance suites: layer surfaces,
//! focus across monitors and workspaces, follow-mouse behaviour, window
//! dragging, snapping, workspace placement and window swallowing.

pub mod drag;
pub mod focus;
pub mod follow_mouse_shrink;
pub mod layer;
pub mod placement_state;
pub mod snap;
pub mod support;
pub mod swallow;

use hyperwm_acceptance::Suite;

/// Every suite of the group, in the order they run.
pub fn suites() -> Vec<Suite> {
    vec![
        layer::suite(),
        focus::suite(),
        follow_mouse_shrink::suite(),
        drag::suite(),
        snap::suite(),
        placement_state::suite(),
        swallow::suite(),
    ]
}
