// HyperWM (crate root); the modules port seatd 0.9.3 (MIT), see LICENSES/seatd-MIT.txt.

//! Port of libseat (seatd 0.9.3, MIT) to Rust: the seatd, logind/elogind and
//! noop session backends behind the libseat API.
//!
//! See `docs/CONVENTIONS.md`. The backend's session code uses exactly this
//! surface: [`open_seat`], [`Libseat::seat_name`], [`Libseat::open_device`],
//! [`Libseat::close_device`], [`Libseat::disable_seat`],
//! [`Libseat::switch_session`], [`Libseat::get_fd`], [`Libseat::dispatch`],
//! [`Libseat::close_seat`], [`set_log_handler`] and [`set_log_level`].

pub mod backend;
pub mod connection;
pub mod libseat;
pub mod log;
pub mod protocol;

pub use libseat::{Libseat, Result, SeatImpl, SeatListener, open_seat};
pub use log::{LogLevel, log_level, set_log_handler, set_log_level};
pub use rustix::io::Errno;
