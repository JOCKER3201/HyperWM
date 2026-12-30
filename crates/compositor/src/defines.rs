// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: compositor-init.
//
// Rust modules import what they use; this module re-exports the commonly used paths (desktop types, colour and macros) in one place.

pub use crate::desktop::desktop_types::*;
pub use crate::helpers::color::*;
pub use crate::macros::*;
