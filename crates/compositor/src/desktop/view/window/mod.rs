// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of src/desktop/view/window/; x11_backend is
// the Xwayland windows' backend (unit xwayland of fleet Picture and tools).

pub mod floating_offset;
pub mod wayland_backend;
#[allow(clippy::module_inception)]
pub mod window;
pub mod window_backend;
pub mod window_effects_controller;
pub mod window_fullscreen_policy;
pub mod window_group_membership;
pub mod window_metadata;
pub mod window_presentation;
pub mod window_state_tracker;
pub mod window_swallow_controller;
pub mod x11_backend;
