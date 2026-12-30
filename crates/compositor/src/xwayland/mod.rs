// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of `crate::xwayland` (shared module list,
// targeted edits only). Owner (fleet Picture and tools): unit xwayland;
// docs/PICTURE.md. The X11 protocol is x11rb's RustConnection through
// hyperwm-x11 (crates/x11).

pub mod dnd;
pub mod server;
pub mod x_data_source;
pub mod x_surface;
#[allow(clippy::module_inception)]
pub mod xwayland;
pub mod xwm;
