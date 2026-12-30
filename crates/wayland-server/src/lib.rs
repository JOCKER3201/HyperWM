//! Rust implementation of the libwayland 1.26.0 server API (MIT) for HyperWM:
//! the wire format, connections, the event loop, displays, clients,
//! resources, globals, the three core interfaces (`wl_display`,
//! `wl_registry`, `wl_callback`), shm mappings with the SIGBUS guard, and the
//! support types for scanner-generated wrappers. The contract is
//! docs/API.md; the upstream license is LICENSES/wayland-MIT.txt.

mod client;
mod connection;
mod display;
mod event_loop;
mod global;
mod log;
pub mod protocol;
mod resource;
pub mod shm;
pub mod wire;
pub mod wrapper;

pub use client::{Client, ClientEvents, IterResult};
pub use display::{Display, DisplayEvents, GlobalFilter, ProtocolLogger};
pub use event_loop::{EventLoop, EventLoopEvents, EventSource};
pub use global::{Global, WithdrawnFunc, fixes_handle_ack_global_remove};
pub use log::{LogHandler, log_set_handler_server};
pub use resource::{Resource, ResourceEvents, SERVER_ID_START};
pub use wire::{
    ArgKind, ArgSpec, Args, Argument, DisplayError, FdMask, Fixed, Interface, Message,
    ProtocolLoggerMessage, ProtocolLoggerType, RawArgument,
};
