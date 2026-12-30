// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: crate root of the backend.

//! Backend orchestration, session, DRM/KMS, headless, null and nested Wayland
//! backends, allocators and swapchains: the compositor's backend.
//!
//! One module per area (docs/CONVENTIONS.md section 13); the DRM backend is
//! split by owner across `backend/drm/drm_*.rs` (see [`backend::drm`]).
//!
//! | module | contents |
//! |---|---|
//! | [`backend::backend`], [`backend::misc`], [`backend::frame_scheduler`], [`backend::logger`] | backend core, shared formats, frame scheduling, logging |
//! | [`backend::session`] (+ [`backend::session_environment`]) | seat, udev and libinput session |
//! | [`backend::headless`], [`backend::null`] | headless and null backends |
//! | [`backend::drm`] | DRM/KMS backend |
//! | [`backend::wayland`] | nested Wayland backend (on HyperTK's Wayland client core: hypertk-wayland-client, hypertk-protocols) |
//! | [`allocator`] (+ [`allocator::vulkan`] and [`allocator::gbm_loader`]) | buffer allocators |
//! | [`buffer::buffer`] | buffers |
//! | [`input::input`] | input devices |
//! | [`misc::attachment`] | attachments |
//! | [`output::output`], [`output::output_timing`] | outputs and their timing |
//! | [`utils::format_utils`], [`utils::shared`] | format helpers, shared definitions |
//!
//! PNP vendor names come from the system's pnp.ids at run time through
//! hyperwm-displayinfo (no table is compiled in).
//!
//! Which unit owns which file and the contracts between them are in
//! docs/FOUNDATION.md.

#![allow(clippy::module_inception)]
#![allow(clippy::too_many_arguments)]
// Nested `if`s keep each condition of the original statement structure visible.
#![allow(clippy::collapsible_if, clippy::collapsible_match)]

pub mod allocator;
pub mod backend;
pub mod buffer;
pub mod input;
pub mod misc;
pub mod output;
pub mod utils;
