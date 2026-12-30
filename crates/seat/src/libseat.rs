// Ported from seatd 0.9.3 (MIT):
//   libseat/libseat.c
//   include/libseat.h
//   include/backend.h
// See LICENSES/seatd-MIT.txt.
//
// PORT: `struct libseat` is the `Libseat` handle over `Rc<dyn SeatImpl>`; `struct seat_impl` is the `SeatImpl` trait
// PORT: `void *userdata` disappears; the listener closures capture what they need
// PORT: the NULL-listener `EINVAL` check disappears because the listener cannot be null
// PORT: -1 plus `errno` is `Result<_, Errno>`; `libseat_open_device` returns the device id and the fd together
// PORT: the `builtin` backend (embedded seatd server in a forked child) is not ported; `BUILTIN_ENABLED` is off in upstream's default configuration
// PORT: linux only; `seatd` and `logind` are always enabled, so upstream's `#error` for "no backend" cannot trigger

//! The public libseat API: open a seat, open and close devices, switch
//! sessions, and dispatch seat events.

use std::os::fd::{OwnedFd, RawFd};
use std::path::Path;
use std::rc::Rc;

use rustix::io::Errno;

use crate::backend::{logind, noop, seatd};
use crate::log::{log_error, log_info, log_init};

/// The result type of every libseat call: the `errno` of a failing call is the
/// error.
pub type Result<T> = std::result::Result<T, Errno>;

/// A seat event listener, given to [`open_seat`] (`struct libseat_seat_listener`).
#[derive(Clone)]
pub struct SeatListener {
    /// The seat has been enabled, and is now valid for use. Re-open all seat
    /// devices to ensure that they are operational, as existing fds may have
    /// had their functionality blocked or revoked.
    pub enable_seat: Rc<dyn Fn(&Libseat)>,
    /// The seat has been disabled. This event signals that the application is
    /// going to lose its seat access. The event *must* be acknowledged with
    /// [`Libseat::disable_seat`] shortly after receiving this event.
    ///
    /// If the recipient fails to acknowledge the event in time, seat devices
    /// may be forcibly revoked by the seat provider.
    pub disable_seat: Rc<dyn Fn(&Libseat)>,
}

impl SeatListener {
    pub fn new(
        enable_seat: impl Fn(&Libseat) + 'static,
        disable_seat: impl Fn(&Libseat) + 'static,
    ) -> SeatListener {
        SeatListener {
            enable_seat: Rc::new(enable_seat),
            disable_seat: Rc::new(disable_seat),
        }
    }
}

/// `struct seat_impl`: one seat backend instance.
pub trait SeatImpl {
    fn disable_seat(&self) -> Result<()>;
    fn close_seat(&self) -> Result<()>;
    fn seat_name(&self) -> &str;

    fn open_device(&self, path: &Path) -> Result<(i32, OwnedFd)>;
    fn close_device(&self, device_id: i32) -> Result<()>;
    fn switch_session(&self, session: i32) -> Result<()>;

    fn get_fd(&self) -> Result<RawFd>;
    fn dispatch(&self, timeout: i32) -> Result<usize>;
}

/// An opened seat, created by [`open_seat`] and destroyed by
/// [`Libseat::close_seat`] (`struct libseat`).
pub struct Libseat {
    pub(crate) impl_: Rc<dyn SeatImpl>,
}

/// `struct named_backend`.
struct NamedBackend {
    name: &'static str,
    open_seat: fn(SeatListener) -> Result<Libseat>,
    noop: bool,
}

const IMPLS: [NamedBackend; 3] = [
    NamedBackend {
        name: "seatd",
        open_seat: seatd::open_seat,
        noop: false,
    },
    NamedBackend {
        name: "logind",
        open_seat: logind::open_seat,
        noop: false,
    },
    NamedBackend {
        name: "noop",
        open_seat: noop::open_seat,
        noop: true,
    },
];

/// Opens a seat, taking control of it if possible (`libseat_open_seat`).
///
/// If `LIBSEAT_BACKEND` is set, the specified backend is used. Otherwise, the
/// first successful backend will be used. The available backends are `seatd`,
/// `logind` (systemd-logind and elogind) and `noop`; `noop` is only used when
/// asked for by name.
///
/// To use `noop`, the process must have permission to open and use the seat's
/// devices at the time of the call.
pub fn open_seat(listener: SeatListener) -> Result<Libseat> {
    log_init();

    if let Some(backend_type) = std::env::var_os("LIBSEAT_BACKEND") {
        let found = backend_type
            .to_str()
            .and_then(|name| IMPLS.iter().find(|b| b.name == name));
        let Some(found) = found else {
            log_error!(
                "No backend matched name '{}'",
                backend_type.to_string_lossy()
            );
            return Err(Errno::INVAL);
        };
        return match (found.open_seat)(listener) {
            Ok(backend) => {
                log_info!("Seat opened with backend '{}'", found.name);
                Ok(backend)
            }
            Err(e) => {
                log_error!("Backend '{}' failed to open seat: {}", found.name, e);
                Err(e)
            }
        };
    }

    for iter in IMPLS.iter() {
        if iter.noop {
            continue;
        }
        if let Ok(backend) = (iter.open_seat)(listener.clone()) {
            log_info!("Seat opened with backend '{}'", iter.name);
            return Ok(backend);
        }
        log_info!("Backend '{}' failed to open seat, skipping", iter.name);
    }

    log_error!("No backend was able to open a seat");
    Err(Errno::NOSYS)
}

impl Libseat {
    pub(crate) fn new(impl_: Rc<dyn SeatImpl>) -> Libseat {
        Libseat { impl_ }
    }

    /// A handle on a seat backend implemented outside this crate (HyperWM
    /// addition: the fake seat of `hyperwm-drm-mock` used by session tests).
    pub fn from_impl(impl_: Rc<dyn SeatImpl>) -> Libseat {
        Libseat { impl_ }
    }

    /// Disables a seat, used in response to a disable_seat event
    /// (`libseat_disable_seat`). After disabling the seat, the seat devices
    /// must not be used until enable_seat is received, and all requests on the
    /// seat will fail during this period.
    pub fn disable_seat(&self) -> Result<()> {
        self.impl_.disable_seat()
    }

    /// Closes the seat (`libseat_close_seat`). The handle is consumed on
    /// success and failure alike.
    pub fn close_seat(self) -> Result<()> {
        self.impl_.close_seat()
    }

    /// The name of the seat that is made available through this instance
    /// (`libseat_seat_name`).
    pub fn seat_name(&self) -> &str {
        self.impl_.seat_name()
    }

    /// Opens a device on the seat, returning its device ID and the fd
    /// (`libseat_open_device`).
    ///
    /// This will only succeed if the seat is active and the device is of a
    /// type permitted for opening on the backend, such as drm and evdev. The
    /// device may be revoked in some situations, such as when a seat session
    /// switch is being forced.
    ///
    /// Call [`Libseat::close_device`] before dropping the fd: the logind and
    /// noop backends use the fd number as the device ID.
    pub fn open_device(&self, path: &Path) -> Result<(i32, OwnedFd)> {
        self.impl_.open_device(path)
    }

    /// Closes a device that has been opened on the seat using the device ID
    /// from [`Libseat::open_device`] (`libseat_close_device`).
    pub fn close_device(&self, device_id: i32) -> Result<()> {
        self.impl_.close_device(device_id)
    }

    /// Requests that the seat switches session to the specified session number
    /// (`libseat_switch_session`). For seats that are VT-bound, the session
    /// number matches the VT number, and switching session results in a VT
    /// switch.
    ///
    /// A call to this function does not imply that a switch will occur, and
    /// the caller should assume that the session continues unaffected.
    pub fn switch_session(&self, session: i32) -> Result<()> {
        self.impl_.switch_session(session)
    }

    /// The pollable connection fd (`libseat_get_fd`). Poll it for readability
    /// and call [`Libseat::dispatch`] when it fires. The fd stays valid, and
    /// owned by libseat, until the seat is closed.
    pub fn get_fd(&self) -> Result<RawFd> {
        self.impl_.get_fd()
    }

    /// Reads and dispatches events on the libseat connection fd
    /// (`libseat_dispatch`).
    ///
    /// The timeout dictates how long libseat might wait for data if none is
    /// available: 0 means that no wait will occur, -1 means that libseat might
    /// wait indefinitely for data to arrive, while > 0 is the maximum wait in
    /// milliseconds that might occur.
    ///
    /// Returns the number of processed internal messages; 0 if none were.
    pub fn dispatch(&self, timeout: i32) -> Result<usize> {
        self.impl_.dispatch(timeout)
    }
}
