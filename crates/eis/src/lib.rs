// HyperWM: crate root of the libeis (libei 1.6.0, MIT)
// port. See LICENSES/libei-MIT.txt.

//! Port of the libeis (server) side of libei 1.6.0 to Rust: the emulated input server protocol.
//!
//! libei (MIT) is the library behind the `ei` wire protocol that lets a client send input
//! events to a compositor (sender) or receive captured input from it (receiver), used by
//! the remote desktop and input capture portals. Only the server half, libeis, is ported:
//! the EIS context, the socket and fd backends, the client handshake, seats, devices and
//! their capabilities (pointer, absolute pointer, keyboard with an XKB keymap fd, touch,
//! button, scroll, text), regions, events, ping/pong and descriptor passing over Unix
//! sockets. The `ei_*` protocol code is generated from `proto/protocol.xml` by `build.rs`.
//!
//! Naming follows libeis with the `eis_` prefix dropped (`eis_device_add` is
//! [`Device::add`], `eis_get_event` is [`Eis::get_event`]); conventions:
//!
//! - every `struct eis_*` is a cheap clonable handle; cloning is `eis_*_ref`, dropping is
//!   `eis_*_unref`, and handles compare equal when they are the same object;
//! - `void *user_data` is `Option<Rc<dyn Any>>`;
//! - a C function returning a negative errno returns [`rustix::io::Errno`] in the `Err`
//!   variant, and a function that returns `NULL` on failure returns an `Option`;
//! - the context and all its objects are single threaded (`!Send`), like libeis.
//!
//! Sources: libei `src/libeis*.c`, `src/brei-shared.c`, `src/util-*.c`, `proto/protocol.xml`
//! (see `LICENSES/libei-MIT.txt`).

#[macro_use]
mod libeis_log;

mod brei_shared;
pub mod ei_proto;
mod libeis;
mod libeis_callback;
mod libeis_client;
mod libeis_connection;
mod libeis_device;
mod libeis_event;
mod libeis_fd;
mod libeis_handshake;
mod libeis_ping;
mod libeis_pingpong;
mod libeis_region;
mod libeis_seat;
mod libeis_socket;
mod util_io;
mod util_sources;

pub use brei_shared::{BreiResult, HEADER_SIZE, Interface, Message};
pub use libeis::{ClockNowFunc, DeviceCapability, Eis, EisFlag, event_type_to_string};
pub use libeis_client::Client;
pub use libeis_device::{Device, DeviceType, Keymap, KeymapType, Touch};
pub use libeis_event::{Event, EventType};
pub use libeis_log::{LogHandler, LogPriority};
pub use libeis_ping::Ping;
pub use libeis_region::Region;
pub use libeis_seat::Seat;
