// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Crate root of the compositor except what lives in crates of its own
// (docs/MAP.md, section 2). Owner: compositor-init (shared module list,
// targeted edits only). Layout, ownership and contracts: docs/SKELETON.md.

//! HyperWM: the compositor as a library.
//!
//! The library runs standalone (the `hyperwm` binary) or embedded in
//! `hyper-shell`, which passes a [`hyperwm_embed::ShellFactory`] to
//! [`main::main`] (docs/ARCHITECTURE.md, section 2).
//!
//! The modules follow the directory layout described in docs/CONVENTIONS.md,
//! section 13. `render` (on Vulkan), `xwayland`, `ipc`, the overlays and
//! screen sharing (`managers::screenshare` and the capture protocols) sit
//! next to HyperWM's own `kiosk` outputs and `home` (hidden windows); their
//! layout, owners and contracts are docs/PICTURE.md. `embed` is the
//! compositor's side of hyperwm-embed, the interface through which a shell
//! drives the compositor.

#![allow(clippy::module_inception)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::collapsible_if, clippy::collapsible_match)]
// `main` is the program entry as a library module (docs/CONVENTIONS.md,
// section 13); the binary is src/bin/hyperwm.rs (autobins = false).
#![allow(special_module_name)]

// The Lua API modules compiled in src/lua/bindings.rs name the compositor as
// `hyperwm_compositor::...` (they were written for the hyperwm-lua crate).
#[cfg(feature = "lua-api")]
extern crate self as hyperwm_compositor;

pub mod animation;
pub mod bell;
pub mod compositor;
pub mod config;
pub mod debug;
pub mod defines;
pub mod desktop;
pub mod devices;
pub mod embed;
pub mod error_overlay;
pub mod event;
pub mod helpers;
pub mod home;
pub mod hotkeys;
pub mod i18n;
pub mod init;
pub mod input;
pub mod ipc;
pub mod keybinds;
pub mod kiosk;
pub mod layout;
pub mod lua;
pub mod macros;
pub mod main;
pub mod managers;
pub mod notification;
pub mod output;
pub mod overview;
pub mod pointer;
pub mod protocols;
pub mod render;
pub mod shared_defs;
pub mod state;
pub mod version;
pub mod workspace;
pub mod xwayland;
