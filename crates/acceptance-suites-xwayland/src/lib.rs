// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The Xwayland suites of the HyperWM acceptance harness: X11 programs
//! through the real Xwayland.
//!
//! Only this group's instances run Xwayland: the group binary sets
//! `HYPERWM_ACCEPTANCE_XWAYLAND=1`, so the launcher starts the X server
//! through its stand-in (private user, mount and network namespaces, a
//! private `/tmp`, no `/dev/dri`, glamor off), and the suites' instance
//! options enable `xwayland:enabled` with the abstract socket off. The X
//! sockets live in the instance's runtime directory; the X11 test client
//! (`hyperwm-test-x11-window`) connects to that path and nothing else.
//!
//! Suites: `server` (the server's isolation and life time), `x11_window`
//! (managed and override-redirect X11 windows) and `selection` (clipboard
//! and primary selection between Wayland and X11 clients).

use hyperwm_acceptance::Suite;

pub mod selection;
pub mod server;
pub mod support;
pub mod window;

/// Every suite of the `xwayland` group, in the order they run.
pub fn suites() -> Vec<Suite> {
    vec![server::suite(), window::suite(), selection::suite()]
}
