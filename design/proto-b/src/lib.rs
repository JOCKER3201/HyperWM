//! Design prototype B for HyperWM: one Rust file per module on top of
//! Rust-native ownership (`Rc`/`Weak`, `Cell`/`RefCell` with one-expression
//! borrows), snapshot signals that cannot panic on re-entrant emission, and
//! resource dispatch through scanner-shaped generated code.
//!
//! Module map (prototype path -> real crate path):
//! - `memory`, `signal`, `global` -> hyperwm-utils (`memory/`, `signal/`, `macros/`)
//! - `server` -> hyperwm-wayland-server
//! - `generated::wayland` -> output of hyperwm-scanner for wayland.xml
//! - `protocols` -> crates/hyperwm/src/protocols (the protocol implementations)

// Files named like their directory (`view/window/window.rs`) are common; the lint is disabled crate-wide in the real crates too.
#![allow(clippy::module_inception)]

pub mod generated;
pub mod global;
pub mod memory;
pub mod protocols;
pub mod server;
pub mod signal;
