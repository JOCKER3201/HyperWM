// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
//
// The descriptor callbacks are `EventLoop::add_fd` and `EventSource::fd_update`; the callbacks find their peer by the fd number they receive (the parent pointer is a captured `Wp<UnixImpl>`).
// The accept call passes no address buffer (the address of an `AF_UNIX` client is never read).
// A queued event is an `Rc<Vec<u8>>`: every peer's queue shares one allocation of the formatted line.
// `UnixImpl` is shared (`Sp`) because the event loop's callbacks reach it through a weak pointer; `IImplementation` is implemented for `Sp<UnixImpl>`.

use std::collections::VecDeque;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_wayland_server::{EventSource, FdMask};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};

use crate::compositor::G_COMPOSITOR;
use crate::ipc::s2::impl_::{IClient, IImplementation};
use crate::log;

/// A client with this many events waiting is dropped.
pub const MAX_QUEUED_EVENTS: usize = 64;

/// The unix peer.
pub struct UnixPeer {
    fd: OwnedFd,
    events: Mut<VecDeque<Rc<Vec<u8>>>>,
    event_source: Mut<Option<EventSource>>,
    write_offset: Mut<usize>,
}

impl Object for UnixPeer {
    fn destructor(&self) {
        if let Some(source) = self.event_source.take() {
            source.remove();
        }
    }
}

impl IClient for UnixPeer {
    fn id(&self) -> usize {
        self.fd.as_raw_fd() as usize
    }
}

impl UnixPeer {
    /// Creates a peer: watches the descriptor for hangups only (the
    /// server never reads from an event client).
    pub fn new(fd: OwnedFd, parent: Wp<UnixImpl>) -> UnixPeer {
        let event_loop = G_COMPOSITOR.pin().event_loop();
        let source = event_loop
            .add_fd(fd.as_fd(), FdMask(0), move |fd, mask| {
                match parent.try_pin() {
                    Some(parent) => parent.on_client_event(fd, mask),
                    None => 0,
                }
            })
            .ok();

        UnixPeer {
            fd,
            events: Mut::new(VecDeque::new()),
            event_source: Mut::new(source),
            write_offset: Mut::new(0),
        }
    }

    /// Writes the queued events; false closes the peer.
    pub fn flush(&self) -> bool {
        loop {
            let offset = self.write_offset.get();
            let Some((event, remaining)) = ({
                let events = self.events.borrow();
                events
                    .front()
                    .map(|event| (event.clone(), event.len() - offset))
            }) else {
                break;
            };

            match rustix::io::write(self.fd.as_fd(), &event[offset..offset + remaining]) {
                Ok(written) if written > 0 => {
                    let offset = offset + written;
                    if offset < event.len() {
                        self.write_offset.set(offset);
                        return true;
                    }

                    self.write_offset.set(0);
                    self.events.borrow_mut().pop_front();
                    continue;
                }
                Err(Errno::AGAIN) => return true,
                Err(Errno::INTR) => continue,
                Ok(_) => {
                    log!(
                        Err,
                        "[Socket2::UnixPeer] fd {} failed writing event: write returned 0",
                        self.fd.as_raw_fd()
                    );
                    return false;
                }
                Err(error) => {
                    log!(
                        Err,
                        "[Socket2::UnixPeer] fd {} failed writing event: {}",
                        self.fd.as_raw_fd(),
                        std::io::Error::from(error)
                    );
                    return false;
                }
            }
        }

        self.update_mask(FdMask(0));
        true
    }

    pub fn queue_size(&self) -> usize {
        self.events.borrow().len()
    }

    pub fn add_event(&self, x: &Rc<Vec<u8>>) -> bool {
        self.events.borrow_mut().push_back(x.clone());

        if !self.flush() {
            return false;
        }

        if !self.events.borrow().is_empty() && self.queue_size() <= 1 {
            self.update_mask(FdMask::WRITABLE);
        }

        true
    }

    fn update_mask(&self, mask: FdMask) {
        let source = self.event_source.borrow().clone();
        if let Some(source) = source {
            let _ = source.fd_update(mask);
        }
    }
}

/// The unix impl.
pub struct UnixImpl {
    socket: Mut<Option<OwnedFd>>,
    event_source: Mut<Option<EventSource>>,
    peers: Mut<Vec<Sp<UnixPeer>>>,
    /// The shared object itself (the event loop's callbacks capture it weakly).
    self_: Wp<UnixImpl>,
}

impl Object for UnixImpl {
    fn destructor(&self) {
        if let Some(source) = self.event_source.take() {
            source.remove();
        }
    }
}

impl UnixImpl {
    /// Creates the transport: binds `.socket2.sock` in the instance directory and
    /// listens; a failure is logged and leaves a transport that serves
    /// nobody ("IPC will not work").
    pub fn new() -> Sp<UnixImpl> {
        make_shared_cyclic(|this| {
            let s = UnixImpl {
                socket: Mut::new(None),
                event_source: Mut::new(None),
                peers: Mut::new(Vec::new()),
                self_: this.clone(),
            };

            let Ok(socket) = rustix::net::socket_with(
                AddressFamily::UNIX,
                SocketType::STREAM,
                SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
                None,
            ) else {
                log!(
                    Err,
                    "[Socket2::UnixImpl] Couldn't start the HyperWM Socket 2. (1) IPC will not work."
                );
                return s;
            };

            let path = format!("{}/.socket2.sock", G_COMPOSITOR.pin().instance_path.get());
            let address = match SocketAddrUnix::new(path.as_str()) {
                Ok(address) if path.len() < 108 => address,
                _ => {
                    log!(
                        Err,
                        "[Socket2::UnixImpl] path is too long. (2) IPC will not work."
                    );
                    s.socket.set(Some(socket));
                    return s;
                }
            };

            if rustix::net::bind(&socket, &address).is_err() {
                log!(
                    Err,
                    "[Socket2::UnixImpl] Couldn't bind the HyperWM Socket 2. (3) IPC will not work."
                );
                s.socket.set(Some(socket));
                return s;
            }

            // 10 max queued.
            if rustix::net::listen(&socket, 10).is_err() {
                log!(
                    Err,
                    "[Socket2::UnixImpl] Couldn't listen on the HyperWM Socket 2. (4) IPC will not work."
                );
                s.socket.set(Some(socket));
                return s;
            }

            let this = this.clone();
            let event_loop = G_COMPOSITOR.pin().event_loop();
            let source = event_loop
                .add_fd(
                    socket.as_fd(),
                    FdMask::READABLE,
                    move |fd, mask| match this.try_pin() {
                        Some(this) => this.on_server_event(fd, mask),
                        None => 0,
                    },
                )
                .ok();
            s.event_source.set(source);
            s.socket.set(Some(socket));
            s
        })
    }

    pub fn on_server_event(&self, fd: i32, mask: FdMask) -> i32 {
        let _ = fd;
        if mask.contains(FdMask::ERROR) || mask.contains(FdMask::HANGUP) {
            log!(Err, "[Socket2::UnixImpl] hangup?? IPC broke");

            if let Some(source) = self.event_source.take() {
                source.remove();
            }
            self.socket.set(None);

            return 0;
        }

        let Some(socket) = self
            .socket
            .borrow()
            .as_ref()
            .and_then(|socket| socket.try_clone().ok())
        else {
            return 0;
        };

        let accepted_connection = match rustix::net::accept_with(
            socket.as_fd(),
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        ) {
            Ok(connection) => connection,
            Err(error) => {
                if error != Errno::AGAIN {
                    log!(
                        Err,
                        "[Socket2::UnixImpl] failed receiving connection, errno: {}",
                        error.raw_os_error()
                    );
                    if let Some(source) = self.event_source.take() {
                        source.remove();
                    }
                    self.socket.set(None);
                }

                return 0;
            }
        };

        log!(
            Debug,
            "[Socket2::UnixImpl] accepted a new client at FD {}",
            accepted_connection.as_raw_fd()
        );

        let this = self.self_.clone();
        self.peers
            .push(make_shared(UnixPeer::new(accepted_connection, this)));

        0
    }

    pub fn on_client_event(&self, fd: i32, mask: FdMask) -> i32 {
        if mask.contains(FdMask::ERROR) || mask.contains(FdMask::HANGUP) {
            log!(Debug, "[Socket2::UnixImpl] fd {} hung up", fd);
            self.remove_by_fd(fd);
            return 0;
        }

        if mask.contains(FdMask::WRITABLE) {
            let client = self.find_by_fd(fd);

            if let Some(client) = client
                && !client.flush()
            {
                self.peers.erase_if(|peer| peer.addr() == client.addr());
            }
        }

        0
    }

    fn remove_by_fd(&self, fd: i32) {
        if fd < 0 {
            return;
        }
        // peer ids are just fds
        self.peers.erase_if(|e| e.id() == fd as usize);
    }

    fn find_by_fd(&self, fd: i32) -> Option<Sp<UnixPeer>> {
        // peer ids are just fds
        self.peers.find(|e| e.id() == fd as usize)
    }

    /// The number of connected clients (HyperWM: for the tests).
    pub fn client_count(&self) -> usize {
        self.peers.len()
    }
}

impl IImplementation for Sp<UnixImpl> {
    fn send(&self, x: Vec<u8>) -> bool {
        let p = Rc::new(x);

        // the peers are walked on a copy: dropping one runs its destructor
        for peer in self.peers.snapshot() {
            if peer.queue_size() >= MAX_QUEUED_EVENTS {
                log!(
                    Err,
                    "[Socket2::UnixImpl] fd {} overflowed event queue, removing",
                    peer.id()
                );
                self.peers.erase_if(|e| e.addr() == peer.addr());
                continue;
            }

            if !peer.add_event(&p) {
                self.peers.erase_if(|e| e.addr() == peer.addr());
            }
        }

        true
    }
}
