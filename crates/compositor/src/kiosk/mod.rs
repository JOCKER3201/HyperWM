// HyperWM: the kiosk outputs (docs/KIOSK.md). An
// output marked `kiosk` is cut off from the desktop and shows one program's
// window, started through its own Wayland socket. BSD-3-Clause, as the rest
// of the compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md section
// "Kiosk" (shared module list, targeted edits only).
//
//! Kiosk outputs.
//!
//! - [`kiosk_manager`] holds the kiosk outputs and answers the separation
//!   queries other parts of the compositor ask;
//! - [`policy`] is the window policy (the kiosk window, dialogs, no automatic
//!   focus);
//! - [`render`] draws a kiosk output (black, its program, black while locked);
//! - [`socket`] is the socket per output and the clients it creates;
//! - [`exec`] keeps `kiosk_exec` running;
//! - [`ipc`] is the IPC request `kiosk` and the `hyperwm kiosk` subcommands.

pub mod exec;
pub mod ipc;
pub mod kiosk_manager;
pub mod policy;
pub mod render;
pub mod socket;
