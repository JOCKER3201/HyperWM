// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The session group of the acceptance harness: HyperDE's whole session on
// HyperWM, headless, started the way a login manager starts it.

//! The `session` group of the HyperWM acceptance harness.
//!
//! Every other group starts a compositor itself; this one starts `hyperde`
//! (HyperDE's session manager) in the runner's private environment and lets
//! it start everything else: its own session bus, `start-hyperwm --path
//! hyper-shell` (or `--path hyperwm` in the standalone mode), its services,
//! and on logout the end of all of it. The checks look at the session from
//! outside: the processes, HyperWM's three sockets, a test window, the
//! embedded shell's journal, HyperDE's control socket, the session's packaged
//! defaults, and that nothing is left once the session has logged out.
//!
//! - [`group`]: the group binary's main (the runner's `results.jsonl`
//!   format, timeouts, logs; the suites here need no compositor of the
//!   harness's own, so they do not go through
//!   [`hyperwm_acceptance::group_main`]);
//! - [`farm`]: the session's private install root (a link farm of the
//!   component prefixes HyperDE expects), its Lua settings and packaged
//!   defaults, and the session bus configuration;
//! - [`session`]: a running session and what the checks ask of it;
//! - [`suites`]: the tests.
//!
//! The binaries come from the runner's binary directory. The embedded
//! shell is one path ([`farm::shell_binary`]): the harness's test shell
//! binary `hyperwm-acceptance-session-shell` by default, or the program
//! `HYPERWM_ACCEPTANCE_SESSION_SHELL` names (for example the real
//! hyper-shell), linked into the farm as `hyper-shell/bin/hyper-shell`.

pub mod farm;
pub mod group;
pub mod session;
pub mod suites;
