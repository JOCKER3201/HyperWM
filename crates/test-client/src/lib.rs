// HyperWM test support: what in-process protocol
// tests need on the client side until HyperTK's Wayland client core is used
// (docs/SKELETON.md, "Testing"). Owner: protocol-core.

//! Test support: Wayland clients inside the test process.
//!
//! [`client`] holds the generated client bindings of every vendored protocol
//! (one module per XML, the same names as `hyperwm_protocols`, wrappers
//! `CcWlSurface`, ...); they run on the minimal synchronous runtime of this
//! crate ([`Connection`], [`Proxy`]). A test creates a socketpair, hands one
//! end to the compositor's `Display::create_client` and the other to
//! [`Connection::connect_to_fd`], and drives both ends from its thread.

#![allow(dead_code)]

// The generated client code names its runtime `::hyperwm_wayland_client`;
// until that crate exists, this crate plays it.
extern crate self as hyperwm_wayland_client;

mod client_runtime;
pub mod harness;

/// The server side, for tests that build their own globals.
pub use hyperwm_protocols as server;

pub use client_runtime::{
    Args, Argument, Connection, Fixed, Interface, Message, Proxy, RawArgument, proxy,
};

/// The generated client side, one module per vendored protocol.
pub mod client {
    include!(concat!(env!("OUT_DIR"), "/client_modules.rs"));
}
