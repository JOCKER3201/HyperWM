// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The shell embedding suite of the HyperWM acceptance harness.
//!
//! HyperWM embeds its desktop shell through `hyperwm-embed` instead of
//! loading plugins. This crate holds:
//!
//! - [`shell`]: a test shell implementing [`hyperwm_embed::Shell`] that
//!   records what it sees in a [`journal`] and registers dispatchers
//!   (`testshell:*`) the suite drives it with; it commits the scene of a
//!   desktop shell ([`desktop`]: an element over the whole output on the
//!   desktop layer and a panel strip) and keeps pointer input only where the
//!   contract lets a shell keep it;
//! - [`ipc`]: the request `testshell` (journal, clear, state) on the
//!   compositor's request socket;
//! - [`suite`]: the suites of the group `embed`, run against the shell
//!   compositor (`hyperwm-acceptance-shell-compositor`);
//! - the binaries `hyperwm-acceptance-shell-compositor` (the headless
//!   compositor with the test shell, the probe and the `testshell` request)
//!   and `hyperwm-acceptance-group-embed` (the group binary).

pub mod desktop;
pub mod ipc;
pub mod journal;
pub mod shell;
pub mod suite;

pub use suite::suites;
