// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// ICC profile handling lives in its own crate (hyperwm-icc, crates/icc, with an own matrix/TRC engine); this module re-exports it. Owner: helpers.

pub use hyperwm_icc::*;
