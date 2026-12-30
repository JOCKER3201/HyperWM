// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of src/desktop/view/
// (fleet Desktop; shared module list, targeted edits only).

pub mod animation_controllers;
pub mod focusable;
pub mod global_view_methods;
pub mod group;
pub mod layer_surface;
pub mod popup;
pub mod session_lock;
pub mod subsurface;
pub mod surface_tree;
pub mod types;
#[allow(clippy::module_inception)]
pub mod view;
pub mod window;
pub mod wl_surface;
