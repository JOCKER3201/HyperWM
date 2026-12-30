// Ported from seatd 0.9.3 (MIT):
//   libseat/backend/seatd.c
//   include/backend.h (struct libseat_seat_listener use)
// See LICENSES/seatd-MIT.txt.
//
// PORT: `struct linked_list pending_events` is a `VecDeque<u16>`; `linked_list_insert` inserts at the head and `linked_list_take` keeps that order, so events are pushed to the front and run newest first, like upstream
// PORT: `destroy` is `Drop`: the socket and any queued fds close when the last `Libseat` handle goes away
// PORT: `seatd_connect` connects with `rustix` and `SEATD_DEFAULTPATH` is the meson default `/run/seatd.sock`
// PORT: `_open_seat` is public as `open_seat_on_fd` so a connected socket can be injected; `builtin_open_seat` (fork of an embedded server) is not ported
// PORT: open_device rejects a path with an interior NUL with EINVAL, where C would silently truncate it

//! The seatd backend: speaks the seatd protocol over a unix socket and
//! receives device fds as SCM_RIGHTS.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::rc::{Rc, Weak};

use rustix::event::PollFlags;
use rustix::io::Errno;
use rustix::net::{AddressFamily, Shutdown, SocketAddrUnix, SocketFlags, SocketType};

use super::poll_one;
use crate::connection::Connection;
use crate::libseat::{Libseat, Result, SeatImpl, SeatListener};
use crate::log::{log_error, log_info};
use crate::protocol::*;

/// `SEATD_DEFAULTPATH`.
const SEATD_DEFAULTPATH: &str = "/run/seatd.sock";

/// The mutable part of `struct backend_seatd`.
struct State {
    connection: Connection,
    pending_events: VecDeque<u16>,
    awaiting_pong: bool,
    error: bool,
}

/// `struct backend_seatd`.
pub struct BackendSeatd {
    state: RefCell<State>,
    seat_listener: SeatListener,
    self_: Weak<BackendSeatd>,
    seat_name: String,
}

fn seatd_connect() -> Result<OwnedFd> {
    let fd = match rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            log_error!("Could not create socket: {}", e);
            return Err(e);
        }
    };
    let path = std::env::var_os("SEATD_SOCK").unwrap_or_else(|| SEATD_DEFAULTPATH.into());
    let connected = SocketAddrUnix::new(path.as_os_str().as_bytes())
        .and_then(|addr| rustix::net::connect(&fd, &addr));
    if let Err(e) = connected {
        if e == Errno::NOENT {
            log_info!(
                "Could not connect to socket {}: {}",
                path.to_string_lossy(),
                e
            );
        } else {
            log_error!(
                "Could not connect to socket {}: {}",
                path.to_string_lossy(),
                e
            );
        }
        return Err(e);
    }
    Ok(fd)
}

impl State {
    fn cleanup(&mut self) {
        let _ = rustix::net::shutdown(self.connection.fd(), Shutdown::Both);
        self.connection.close_fds();
        self.pending_events.clear();
    }

    fn set_error(&mut self) {
        if self.error {
            return;
        }

        self.error = true;
        self.cleanup();
    }

    fn conn_put(&mut self, data: &[u8]) -> Result<()> {
        if let Err(e) = self.connection.put(data) {
            log_error!("Could not send request: {}", e);
            self.set_error();
            return Err(e);
        }
        Ok(())
    }

    fn conn_flush(&mut self) -> Result<()> {
        if let Err(e) = self.connection.flush() {
            log_error!("Could not flush connection: {}", e);
            self.set_error();
            return Err(e);
        }
        Ok(())
    }

    fn conn_get(&mut self, target: &mut [u8]) -> Result<()> {
        if self.connection.get(target).is_err() {
            log_error!("Invalid message: insufficient data received");
            self.set_error();
            return Err(Errno::BADMSG);
        }
        Ok(())
    }

    fn conn_get_fd(&mut self) -> Result<OwnedFd> {
        match self.connection.get_fd() {
            Ok(fd) => Ok(fd),
            Err(_) => {
                log_error!("Invalid message: insufficient data received");
                self.set_error();
                Err(Errno::BADMSG)
            }
        }
    }

    /// Reads a response header and checks it. Returns the message size, or the
    /// error the server reported.
    fn read_header(
        &mut self,
        expected_opcode: u16,
        expected_size: usize,
        variable: bool,
    ) -> Result<usize> {
        let mut raw = [0u8; ProtoHeader::SIZE];
        if let Err(e) = self.conn_get(&mut raw) {
            self.set_error();
            return Err(e);
        }
        let header = ProtoHeader::from_bytes(raw);
        if header.opcode != expected_opcode {
            if header.opcode != SERVER_ERROR || usize::from(header.size) != ProtoServerError::SIZE {
                log_error!(
                    "Unexpected response: expected opcode {} of length {}, received opcode {} of length {}",
                    expected_opcode,
                    ProtoServerError::SIZE,
                    header.opcode,
                    header.size
                );
                self.set_error();
                return Err(Errno::BADMSG);
            }
            let mut raw = [0u8; ProtoServerError::SIZE];
            if self.conn_get(&mut raw).is_err() {
                self.set_error();
                return Err(Errno::BADMSG);
            }
            // PORT: upstream stores any server-supplied code in `errno`; `Errno` only holds the kernel's range, so a code outside it is reported as `EBADMSG`
            let code = ProtoServerError::from_bytes(raw).error_code;
            return Err(Errno::try_from_raw_os_error(code).unwrap_or(Errno::BADMSG));
        }

        let size = usize::from(header.size);
        if (!variable && size != expected_size) || (variable && size < expected_size) {
            log_error!(
                "Invalid message: does not match expected size: variable: {}, header.size: {}, expected size: {}",
                variable as i32,
                header.size,
                expected_size
            );
            self.set_error();
            return Err(Errno::BADMSG);
        }
        Ok(size)
    }

    fn queue_event(&mut self, opcode: u16) {
        self.pending_events.push_front(opcode);
    }

    /// Reads whole background messages off the connection and queues them.
    /// With `opcode`, stops at the first other message and stores its opcode
    /// once the whole message has arrived. Returns the number of messages.
    fn read_and_queue(&mut self, mut opcode: Option<&mut u16>) -> Result<usize> {
        let mut packets = 0;
        let mut raw = [0u8; ProtoHeader::SIZE];
        while self.connection.get(&mut raw).is_ok() {
            let header = ProtoHeader::from_bytes(raw);
            packets += 1;
            match header.opcode {
                SERVER_PONG => {
                    // We care about whether or not the answer has been read from
                    // the connection, so handle it here instead of pushing it to
                    // the pending event list.
                    self.awaiting_pong = false;
                }
                SERVER_DISABLE_SEAT | SERVER_ENABLE_SEAT => self.queue_event(header.opcode),
                _ => {
                    // If we do not have an opcode pointer, the caller only
                    // expected to see background events so this would be an
                    // error and we might as well stop now. Otherwise, store the
                    // opcode once we have the full message.
                    let mut failed = false;
                    match opcode.as_deref_mut() {
                        None => {
                            log_error!(
                                "Unexpected response: expected background event, got opcode {}",
                                header.opcode
                            );
                            self.set_error();
                            failed = true;
                        }
                        Some(opcode) => {
                            if self.connection.pending() >= usize::from(header.size) {
                                *opcode = header.opcode;
                            }
                        }
                    }
                    self.connection.restore(ProtoHeader::SIZE);
                    return if failed {
                        Err(Errno::BADMSG)
                    } else {
                        Ok(packets)
                    };
                }
            }
        }
        Ok(packets)
    }

    fn poll_connection(&mut self, timeout: i32) -> Result<usize> {
        let revents = match poll_one(self.connection.fd(), PollFlags::IN, timeout) {
            Ok(revents) => revents,
            Err(Errno::AGAIN | Errno::INTR) => return Ok(0),
            Err(e) => return Err(e),
        };

        if revents.intersects(PollFlags::ERR | PollFlags::HUP) {
            self.set_error();
            return Err(Errno::PIPE);
        }

        let mut len = 0;
        if revents.contains(PollFlags::IN) {
            match self.connection.read() {
                Ok(0) => {
                    self.set_error();
                    return Err(Errno::IO);
                }
                Ok(read) => len = read,
                Err(Errno::AGAIN) => return Err(Errno::AGAIN),
                Err(e) => {
                    self.set_error();
                    return Err(e);
                }
            }
        }

        Ok(len)
    }

    fn read_until_response(&mut self) -> Result<()> {
        self.conn_flush()?;
        loop {
            let mut opcode = 0u16;
            if let Err(e) = self.read_and_queue(Some(&mut opcode)) {
                log_error!("Could not dispatch pending messages: {}", e);
                return Err(e);
            }
            if opcode != 0 {
                break;
            }
            if let Err(e) = self.poll_connection(-1) {
                log_error!("Could not poll connection: {}", e);
                return Err(e);
            }
        }
        Ok(())
    }

    fn send_ping(&mut self) -> Result<()> {
        let header = ProtoHeader {
            opcode: CLIENT_PING,
            size: 0,
        };
        self.conn_put(&header.to_bytes())?;
        self.conn_flush()
    }

    fn check_pending_events(&mut self) {
        if self.read_and_queue(None).is_err() {
            return;
        }
        if self.pending_events.is_empty() {
            return;
        }
        if self.awaiting_pong {
            return;
        }

        // We have events pending execution, so a dispatch is required. However,
        // we likely already drained our socket, so there will not be anything
        // to read. Instead, send a ping request to seatd, so that the user will
        // be woken up by its response.
        if let Err(e) = self.send_ping() {
            log_error!("Could not send ping request: {}", e);
            return;
        }
        self.awaiting_pong = true;
    }

    /// Sends a request that has no payload beyond `msg` and waits for a
    /// response whose header is `expected` with no body.
    fn simple_request(&mut self, opcode: u16, msg: &[u8], expected: u16) -> Result<()> {
        let header = ProtoHeader {
            opcode,
            size: msg.len() as u16,
        };
        self.conn_put(&header.to_bytes())?;
        if !msg.is_empty() {
            self.conn_put(msg)?;
        }
        self.read_until_response()?;

        let res = self.read_header(expected, 0, false).map(|_| ());

        self.check_pending_events();
        res
    }
}

impl BackendSeatd {
    fn as_libseat(&self) -> Libseat {
        Libseat::new(
            self.self_
                .upgrade()
                .expect("backend is alive while running events"),
        )
    }

    fn execute_events(&self) -> usize {
        let list = std::mem::take(&mut self.state.borrow_mut().pending_events);
        let mut executed = 0;
        for opcode in list {
            match opcode {
                SERVER_DISABLE_SEAT => {
                    log_info!("Disabling seat");
                    (self.seat_listener.disable_seat.clone())(&self.as_libseat());
                }
                SERVER_ENABLE_SEAT => {
                    log_info!("Enabling seat");
                    (self.seat_listener.enable_seat.clone())(&self.as_libseat());
                }
                _ => {
                    log_error!("Invalid opcode: {}", opcode);
                    std::process::abort();
                }
            }
            executed += 1;
        }
        executed
    }
}

impl SeatImpl for BackendSeatd {
    fn get_fd(&self) -> Result<RawFd> {
        Ok(self.state.borrow().connection.fd().as_raw_fd())
    }

    fn dispatch(&self, timeout: i32) -> Result<usize> {
        if self.state.borrow().error {
            return Err(Errno::NOTCONN);
        }

        let predispatch = self.state.borrow_mut().read_and_queue(None);
        let mut predispatch = match predispatch {
            Ok(n) => n,
            Err(e) => {
                log_error!("Could not read and queue events: {}", e);
                return Err(e);
            }
        };
        predispatch += self.execute_events();

        // We don't want to block if we dispatched something, as the caller
        // might be waiting for the result. However, we'd also like to read
        // anything pending.
        let immediate_read = predispatch > 0 || timeout == 0;
        let read = if immediate_read {
            self.state.borrow_mut().connection.read()
        } else {
            self.state.borrow_mut().poll_connection(timeout)
        };

        match read {
            Ok(0) => return Ok(predispatch),
            Err(e) if e != Errno::AGAIN => {
                log_error!(
                    "Could not {} from connection: {}",
                    if immediate_read { "read" } else { "poll" },
                    e
                );
                return Err(e);
            }
            _ => {}
        }

        let postdispatch = self.state.borrow_mut().read_and_queue(None);
        let mut postdispatch = match postdispatch {
            Ok(n) => n,
            Err(e) => {
                log_error!("Could not read and queue events: {}", e);
                return Err(e);
            }
        };
        postdispatch += self.execute_events();

        Ok(predispatch + postdispatch)
    }

    fn close_seat(&self) -> Result<()> {
        let mut res = Ok(());
        {
            let mut st = self.state.borrow_mut();
            if st.error {
                res = Err(Errno::NOTCONN);
            } else {
                let header = ProtoHeader {
                    opcode: CLIENT_CLOSE_SEAT,
                    size: 0,
                };
                if let Err(e) = st
                    .conn_put(&header.to_bytes())
                    .and_then(|_| st.read_until_response())
                {
                    res = Err(e);
                }

                if let Err(e) = st.read_header(SERVER_SEAT_CLOSED, 0, false) {
                    res = Err(e);
                }
            }
        }

        self.execute_events();
        // `destroy`: the socket closes when the last handle drops.
        res
    }

    fn seat_name(&self) -> &str {
        &self.seat_name
    }

    fn open_device(&self, path: &Path) -> Result<(i32, OwnedFd)> {
        let mut st = self.state.borrow_mut();
        if st.error {
            return Err(Errno::NOTCONN);
        }
        let bytes = OsStr::as_bytes(path.as_os_str());
        if bytes.contains(&0) {
            return Err(Errno::INVAL);
        }
        let pathlen = bytes.len() + 1;
        if pathlen > MAX_PATH_LEN {
            return Err(Errno::INVAL);
        }

        let msg = ProtoClientOpenDevice {
            path_len: pathlen as u16,
        };
        let header = ProtoHeader {
            opcode: CLIENT_OPEN_DEVICE,
            size: (ProtoClientOpenDevice::SIZE + pathlen) as u16,
        };
        let mut path_z = bytes.to_vec();
        path_z.push(0);
        st.conn_put(&header.to_bytes())?;
        st.conn_put(&msg.to_bytes())?;
        st.conn_put(&path_z)?;
        st.read_until_response()?;

        let res = (|| {
            st.read_header(SERVER_DEVICE_OPENED, ProtoServerDeviceOpened::SIZE, false)?;
            let mut raw = [0u8; ProtoServerDeviceOpened::SIZE];
            st.conn_get(&mut raw)?;
            let fd = st.conn_get_fd()?;
            Ok((ProtoServerDeviceOpened::from_bytes(raw).device_id, fd))
        })();

        st.check_pending_events();
        res
    }

    fn close_device(&self, device_id: i32) -> Result<()> {
        let mut st = self.state.borrow_mut();
        if st.error {
            return Err(Errno::NOTCONN);
        }
        if device_id < 0 {
            return Err(Errno::INVAL);
        }

        let msg = ProtoClientCloseDevice { device_id };
        st.simple_request(CLIENT_CLOSE_DEVICE, &msg.to_bytes(), SERVER_DEVICE_CLOSED)
    }

    fn switch_session(&self, session: i32) -> Result<()> {
        let mut st = self.state.borrow_mut();
        if st.error {
            return Err(Errno::NOTCONN);
        }
        if session < 0 {
            return Err(Errno::INVAL);
        }

        let msg = ProtoClientSwitchSession { session };
        st.simple_request(
            CLIENT_SWITCH_SESSION,
            &msg.to_bytes(),
            SERVER_SESSION_SWITCHED,
        )
    }

    fn disable_seat(&self) -> Result<()> {
        let mut st = self.state.borrow_mut();
        if st.error {
            return Err(Errno::NOTCONN);
        }
        st.simple_request(CLIENT_DISABLE_SEAT, &[], SERVER_SEAT_DISABLED)
    }
}

/// `_open_seat`: opens a seat over an already connected, non-blocking stream
/// socket to a seatd server.
pub fn open_seat_on_fd(listener: SeatListener, fd: OwnedFd) -> Result<Libseat> {
    let mut st = State {
        connection: Connection::new(fd),
        pending_events: VecDeque::new(),
        awaiting_pong: false,
        error: false,
    };

    let header = ProtoHeader {
        opcode: CLIENT_OPEN_SEAT,
        size: 0,
    };
    st.conn_put(&header.to_bytes())?;
    st.read_until_response()?;

    let size = st.read_header(SERVER_SEAT_OPENED, ProtoServerSeatOpened::SIZE, true)?;
    let mut raw = [0u8; ProtoServerSeatOpened::SIZE];
    st.conn_get(&mut raw)?;
    let mut seat_name_len = ProtoServerSeatOpened::from_bytes(raw).seat_name_len;
    if usize::from(seat_name_len) != size - ProtoServerSeatOpened::SIZE {
        log_error!(
            "Invalid message: seat_name_len does not match remaining message size ({} != {})",
            seat_name_len,
            size
        );
        return Err(Errno::BADMSG);
    }
    if usize::from(seat_name_len) > MAX_SEAT_LEN {
        log_error!("Invalid message: seat_name too long ({})", seat_name_len);
        return Err(Errno::BADMSG);
    }
    let mut seat_name = [0u8; MAX_SEAT_LEN];
    st.conn_get(&mut seat_name[..usize::from(seat_name_len)])?;
    // handle old seatd gracefully (seat_name without null byte)
    if seat_name_len == 0
        || (usize::from(seat_name_len) < MAX_SEAT_LEN
            && seat_name[usize::from(seat_name_len) - 1] != 0)
    {
        seat_name[usize::from(seat_name_len)] = 0;
        seat_name_len += 1;
    }
    let len = usize::from(seat_name_len);
    let strnlen = seat_name[..len].iter().position(|&b| b == 0).unwrap_or(len);
    if strnlen != len - 1 {
        log_error!("Invalid message: seat_name not null terminated");
        return Err(Errno::BADMSG);
    }
    let seat_name = String::from_utf8_lossy(&seat_name[..len - 1]).into_owned();

    let backend = Rc::new_cyclic(|self_| BackendSeatd {
        state: RefCell::new(st),
        seat_listener: listener,
        self_: self_.clone(),
        seat_name,
    });
    backend.execute_events();
    Ok(Libseat::new(backend))
}

/// `open_seat` of `seatd_impl`: connects to `$SEATD_SOCK` or the default
/// socket path.
pub fn open_seat(listener: SeatListener) -> Result<Libseat> {
    let fd = seatd_connect()?;

    open_seat_on_fd(listener, fd)
}
