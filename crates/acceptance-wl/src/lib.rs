// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! An out-of-process Wayland client toolkit for the HyperWM acceptance
//! harness.
//!
//! The test clients of the harness are separate programs that connect to the
//! compositor under test through `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`, exactly
//! like a real application. This crate gives them the generated protocol
//! bindings and the minimal client runtime of `hyperwm-test-client`, plus the
//! pieces every scenario needs:
//!
//! * [`Wl`]: the connection, the registry, [`Wl::bind`], round trips and a
//!   poll-based dispatch with timeouts;
//! * [`ShmBuffer`]: a shared-memory buffer filled with one colour;
//! * [`Toplevel`] and [`LayerSurface`]: ready-made desktop and layer surfaces
//!   that acknowledge configures and commit buffers of the configured size;
//! * [`Seat`]: keyboard and pointer listeners that report each event as one
//!   text line;
//! * [`StdinLines`], [`emit`] and [`run_loop`]: the line protocol with the
//!   test (commands on standard input, events on standard output) and a loop
//!   that waits for the Wayland socket and standard input together.
//!
//! Nothing in this crate talks to anything but the compositor named by the
//! environment; a client must only be started by the harness inside a private
//! instance.
//!
//! The generated bindings are re-exported as [`client`]; the wrapper types
//! (`CcWlSurface`, `CcXdgToplevel`, ...) are shared pointers ([`Sp`]) around
//! a proxy and take handlers through `set_<event>` methods. The [`bind!`]
//! macro binds a global straight into its wrapper type.

use std::cell::{Cell, RefCell};
use std::io::{self, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub use hyperwm_test_client::{Args, Connection, Fixed, Interface, Proxy, client, proxy};
pub use hyperwm_utils::memory::Sp;

use client::wayland::{CcWlCallback, CcWlDisplay, CcWlRegistry};

mod layer;
mod runloop;
mod seat;
mod shm;
mod stdin;
mod toplevel;

pub use layer::{Layer, LayerOptions, LayerSurface, parse_anchor, parse_keyboard};
pub use runloop::{Flow, Ready, run_loop, wait_ready};
pub use seat::Seat;
pub use shm::ShmBuffer;
pub use stdin::StdinLines;
pub use toplevel::{Toplevel, ToplevelOptions, state_names};

/// Where helpers send the text lines they produce (one event per call, no
/// trailing newline). [`stdout_sink`] is the usual choice.
pub type Sink = Rc<dyn Fn(&str)>;

/// Writes `line` and a newline to standard output and flushes it. Errors are
/// ignored: a client whose controlling pipe is gone keeps running until it is
/// killed.
pub fn emit(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// A [`Sink`] that calls [`emit`].
pub fn stdout_sink() -> Sink {
    Rc::new(emit)
}

/// Waits until one of the descriptors is ready. Returns the number of ready
/// descriptors (0 on timeout); `None` waits forever. Interrupted waits are
/// resumed with the remaining time.
pub(crate) fn poll_fds(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<usize> {
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        let ms: libc::c_int = match deadline {
            None => -1,
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                // Round up so that a wait never ends before its deadline.
                left.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int
            }
        };
        // SAFETY: `fds` is a valid, exclusively borrowed slice of pollfd
        // structures and the length passed is its length.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// A connection to the compositor, with the registry and its globals.
pub struct Wl {
    conn: Connection,
    display: Sp<CcWlDisplay>,
    registry: Sp<CcWlRegistry>,
    globals: Rc<RefCell<Vec<(u32, String, u32)>>>,
    poll_fd: OwnedFd,
}

impl Wl {
    /// Connects to `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY` (an absolute
    /// `WAYLAND_DISPLAY` is used as it is), fetches the registry and
    /// completes one round trip so that [`Wl::globals`] is filled.
    ///
    /// Fails when either variable is unset or empty: a client must never fall
    /// back to a default socket, because that could be the user's session.
    pub fn connect() -> io::Result<Wl> {
        let runtime = non_empty_env("XDG_RUNTIME_DIR")?;
        let display = non_empty_env("WAYLAND_DISPLAY")?;
        let path = if PathBuf::from(&display).is_absolute() {
            PathBuf::from(display)
        } else {
            PathBuf::from(runtime).join(display)
        };
        let stream = UnixStream::connect(&path)?;
        let poll_fd = OwnedFd::from(stream.try_clone()?);
        let conn = Connection::connect_to_fd(OwnedFd::from(stream));
        let display = CcWlDisplay::new(conn.display());
        let registry = CcWlRegistry::new(display.send_get_registry().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "wl_display.get_registry failed")
        })?);
        let globals = Rc::new(RefCell::new(Vec::new()));
        let added = globals.clone();
        registry.set_global(move |_, name, interface, version| {
            added
                .borrow_mut()
                .push((name, interface.to_owned(), version));
        });
        let removed = globals.clone();
        registry.set_global_remove(move |_, name| removed.borrow_mut().retain(|g| g.0 != name));
        let wl = Wl {
            conn,
            display,
            registry,
            globals,
            poll_fd,
        };
        wl.roundtrip(Duration::from_secs(5))?;
        Ok(wl)
    }

    /// The globals announced so far as `(name, interface, version)`.
    pub fn globals(&self) -> Vec<(u32, String, u32)> {
        self.globals.borrow().clone()
    }

    /// Whether a global with this interface name is announced.
    pub fn has_global(&self, interface: &str) -> bool {
        self.globals.borrow().iter().any(|g| g.1 == interface)
    }

    /// The registry, for handlers that need announcements after start-up.
    pub fn registry(&self) -> &Sp<CcWlRegistry> {
        &self.registry
    }

    /// The `wl_display` wrapper.
    pub fn display(&self) -> &Sp<CcWlDisplay> {
        &self.display
    }

    /// The underlying connection (protocol errors, known object ids).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// The socket descriptor, for polling it together with other descriptors
    /// (see [`wait_ready`]). Do not read from it.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.poll_fd.as_fd()
    }

    /// Binds the global with this interface at `version` (capped to what the
    /// compositor announces). Wrap the proxy with the generated wrapper's
    /// `new`, or use [`bind!`]. `None` when the global is not announced.
    pub fn bind(&self, interface: &'static Interface, version: u32) -> Option<Proxy> {
        let (name, _, announced) = self
            .globals
            .borrow()
            .iter()
            .find(|g| g.1 == interface.name)?
            .clone();
        self.registry
            .send_bind(name, interface, version.min(announced))
    }

    /// Binds every global with this interface (one proxy per announcement,
    /// for example one per output).
    pub fn bind_all(&self, interface: &'static Interface, version: u32) -> Vec<Proxy> {
        let found: Vec<(u32, u32)> = self
            .globals
            .borrow()
            .iter()
            .filter(|g| g.1 == interface.name)
            .map(|g| (g.0, g.2))
            .collect();
        found
            .into_iter()
            .filter_map(|(name, announced)| {
                self.registry
                    .send_bind(name, interface, version.min(announced))
            })
            .collect()
    }

    /// `wl_display.sync` and waiting for its callback while dispatching
    /// events. Fails with `TimedOut` after `timeout`, or with the protocol
    /// error the compositor reported.
    pub fn roundtrip(&self, timeout: Duration) -> io::Result<()> {
        let callback =
            CcWlCallback::new(self.display.send_sync().ok_or_else(|| {
                io::Error::new(io::ErrorKind::BrokenPipe, "wl_display.sync failed")
            })?);
        let done = Rc::new(Cell::new(false));
        let flag = done.clone();
        callback.set_done(move |_, _| flag.set(true));
        let deadline = Instant::now() + timeout;
        while !done.get() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "roundtrip timed out",
                ));
            }
            self.dispatch(left)?;
        }
        Ok(())
    }

    /// Waits up to `timeout` for events, then reads and dispatches everything
    /// that arrived. Returns the number of events handled (0 on timeout).
    /// Fails when the compositor hung up or reported a protocol error.
    pub fn dispatch(&self, timeout: Duration) -> io::Result<usize> {
        let mut fds = [libc::pollfd {
            fd: self.poll_fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if poll_fds(&mut fds, Some(timeout))? == 0 {
            return Ok(0);
        }
        self.pump()
    }

    /// Reads and dispatches what is available without waiting. Use it after
    /// [`wait_ready`] reported the socket readable.
    pub fn pump(&self) -> io::Result<usize> {
        let handled = self.conn.read_events();
        self.check_error()?;
        handled
    }

    /// Dispatches until `done` returns true; fails with `TimedOut` after
    /// `timeout`.
    pub fn dispatch_until(
        &self,
        timeout: Duration,
        mut done: impl FnMut() -> bool,
    ) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        while !done() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "wait timed out"));
            }
            self.dispatch(left)?;
        }
        Ok(())
    }

    /// The protocol error the compositor sent, as an I/O error.
    pub fn check_error(&self) -> io::Result<()> {
        match self.conn.protocol_error() {
            Some((object, code, message)) => Err(io::Error::other(format!(
                "protocol error on object {object}, code {code}: {message}"
            ))),
            None => Ok(()),
        }
    }
}

fn non_empty_env(name: &str) -> io::Result<std::ffi::OsString> {
    match std::env::var_os(name) {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{name} is not set"),
        )),
    }
}

/// Binds a global into its generated wrapper: `bind!(wl, CcWlShm)` binds at
/// the highest version the bindings know (capped to the announced one),
/// `bind!(wl, CcWlShm, 1)` at an explicit version. The result is
/// `Option<Sp<Wrapper>>`.
#[macro_export]
macro_rules! bind {
    ($wl:expr, $ty:ty) => {
        $crate::bind!(
            $wl,
            $ty,
            <$ty as $crate::proxy::ProxyWrapper>::INTERFACE.version
        )
    };
    ($wl:expr, $ty:ty, $version:expr) => {
        $wl.bind(<$ty as $crate::proxy::ProxyWrapper>::INTERFACE, $version)
            .map(<$ty>::new)
    };
}

/// Formats a number the way the line protocol prints positions and axis
/// values: integers without a fraction, otherwise the shortest exact form.
pub fn fmt_num(value: f64) -> String {
    format!("{value}")
}

/// Splits a command line into words, honouring single and double quotes (no
/// escapes). An unterminated quote runs to the end of the line.
pub fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(current);
    }
    words
}

/// Parses `WxH` (two non-negative integers).
pub fn parse_size(text: &str) -> Option<(i32, i32)> {
    let (w, h) = text.split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse::<i32>().ok()?, h.trim().parse::<i32>().ok()?);
    (w >= 0 && h >= 0).then_some((w, h))
}
