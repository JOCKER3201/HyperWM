// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The IPC suites of the HyperWM acceptance harness: `hyperctl` and the
//! request socket, miscellaneous options, spawned processes, the animation
//! listing, the solitary-client reasons and home.

use hyperwm_acceptance::Suite;

mod animations;
mod exec;
mod home;
mod hyperctl;
mod keyword;
mod lua;
mod misc;
mod solitary;
mod support;

/// Every suite of the `ipc` group, in the order they run.
pub fn suites() -> Vec<Suite> {
    vec![
        hyperctl::suite(),
        misc::suite(),
        exec::suite(),
        animations::suite(),
        solitary::suite(),
        home::suite(),
        keyword::suite(),
        lua::suite(),
    ]
}
