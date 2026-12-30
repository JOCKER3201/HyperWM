// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// D-Bus is zbus, the PipeWire stream is hyperwm-pipewire-stream on hypertk-pipewire, the Wayland client is hypertk-wayland-client, dmabufs are hyperwm-vulkan's exportable images, and the settings are the portal section of HyperDE's hyperde.lua, read through hyperde-config's lenient portal evaluator (crate::core::portal_config).
// The picker is a configurable program (default `hyperwm-share-picker`, HyperTK's) whose `[SELECTION]...` output is parsed in picker_data.rs.
//
// The portal's `.portal` file and D-Bus service file are in data/.

//! HyperWM's xdg-desktop-portal backend.
//!
//! [`run`] serves the portal on the calling thread until it terminates:
//! ScreenCast (version 6), Screenshot (2), GlobalShortcuts and InputCapture
//! (1) on `org.freedesktop.impl.portal.desktop.hyperwm`, capture through
//! HyperWM's Wayland protocols, frames into PipeWire streams.

pub mod core;
pub mod dbus_defines;
pub mod helpers;
pub mod picker_data;
pub mod portals;
pub mod protocols;
pub mod shared;

pub use crate::core::portal_manager::{BUS_NAME, PortalControl, PortalOptions, VERSION, run};
