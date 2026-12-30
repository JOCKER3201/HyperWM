// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
//
// The descriptor callbacks are `EventLoop::add_fd` and `EventSource::fd_update`; the callback finds its peer by the fd number it receives (the parent pointer is a captured `Wp<UnixImpl>`).
// Only the Linux peer credential variant exists: `SO_PEERCRED` goes through `rustix::net::sockopt::socket_peercred` (docs/CONVENTIONS.md section 14).
// `UnixImpl` is shared (`Sp`) because the event loop's callbacks reach it through a weak pointer; `IImplementation` is implemented for `Sp<UnixImpl>`, which `Socket1` holds boxed.
// The bytes of a request are decoded lossily into the `String` the request handler takes (docs/CONVENTIONS.md section 8).

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{EventSource, FdMask};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};

use crate::compositor::G_COMPOSITOR;
use crate::debug::log::rolling_log_follow;
use crate::helpers::defer::promise::PromiseResult;
use crate::ipc::s1::impl_::{IImplementation, RequestHandler};
use crate::ipc::s1::s1::{ReplyMode, Response, ResponseResult};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;

/// The request handler, shared (the handler is called while a peer is read).
type SharedRequestHandler = Rc<dyn Fn(String, i32) -> Response>;

const REQUEST_LIMIT: usize = 1024 * 1024;
const FOLLOW_QUEUE_LIMIT: usize = 64 * 1024;

/// The peer state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PeerState {
    #[default]
    Reading,
    Deferred,
    Writing,
    Following,
}

fn peer_pid(fd: &OwnedFd) -> i32 {
    match rustix::net::sockopt::socket_peercred(fd) {
        Ok(credentials) => credentials.pid.as_raw_nonzero().get(),
        Err(error) => {
            log!(
                Err,
                "[Socket1::Unix] failed to get peer credentials: {}",
                std::io::Error::from(error)
            );
            0
        }
    }
}

/// The unix peer.
pub struct UnixPeer {
    fd: OwnedFd,
    pid: i32,
    parent: Wp<UnixImpl>,
    event_source: Mut<Option<EventSource>>,
    request_timer: Mut<Sp<EventLoopTimer>>,
    self_: Mut<Wp<UnixPeer>>,

    input: Mut<Vec<u8>>,
    output: Mut<Vec<u8>>,
    write_offset: Mut<usize>,
    state: Mut<PeerState>,
    reply_mode: Mut<ReplyMode>,
}

impl Object for UnixPeer {
    fn destructor(&self) {
        if self.state.get() == PeerState::Following {
            rolling_log_follow::stop_for(self.fd.as_raw_fd());
        }

        if let Some(source) = self.event_source.take() {
            source.remove();
        }
    }
}

impl UnixPeer {
    /// Creates a peer: watches the descriptor for requests.
    pub fn new(fd: OwnedFd, pid: i32, parent: Wp<UnixImpl>) -> UnixPeer {
        let watcher = parent.clone();
        let event_loop = G_COMPOSITOR.pin().event_loop();
        let source = event_loop
            .add_fd(
                fd.as_fd(),
                FdMask::READABLE,
                move |fd, mask| match watcher.try_pin() {
                    Some(parent) => parent.on_client_event(fd, mask),
                    None => 0,
                },
            )
            .ok();

        UnixPeer {
            fd,
            pid,
            parent,
            event_source: Mut::new(source),
            request_timer: Mut::new(Sp::null()),
            self_: Mut::new(Wp::default()),
            input: Mut::new(Vec::new()),
            output: Mut::new(Vec::new()),
            write_offset: Mut::new(0),
            state: Mut::new(PeerState::Reading),
            reply_mode: Mut::new(ReplyMode::Close),
        }
    }

    /// Remembers the shared peer and starts the 5 second
    /// request timer.
    pub fn init(&self, self_: &Sp<UnixPeer>) {
        self.self_.set(self_.downgrade());
        let weak = self.self_.get();
        let timer = make_shared_timer(weak);
        self.request_timer.set(timer.clone());
        G_EVENT_LOOP_MANAGER.pin().add_timer(timer);
    }

    pub fn good(&self) -> bool {
        self.event_source.is_some()
    }

    /// The peer's descriptor.
    pub fn id(&self) -> usize {
        self.fd.as_raw_fd() as usize
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    fn update_mask(&self, mask: FdMask) {
        let source = self.event_source.borrow().clone();
        if let Some(source) = source {
            let _ = source.fd_update(mask);
        }
    }

    /// Reads what the client sent. False closes the
    /// peer; an empty `request` on true means that no request arrived yet.
    pub fn read_request(&self, request: &mut String) -> bool {
        let mut buffer = [0u8; 4096];

        loop {
            match rustix::io::read(self.fd.as_fd(), &mut buffer) {
                Ok(size) if size > 0 => {
                    self.input.borrow_mut().extend_from_slice(&buffer[..size]);
                    if self.input.borrow().len() > REQUEST_LIMIT {
                        return false;
                    }
                    continue;
                }
                Ok(_) => {
                    // EOF
                    if self.input.borrow().is_empty() {
                        return false;
                    }
                    break;
                }
                Err(Errno::INTR) => continue,
                Err(Errno::AGAIN) => break,
                Err(_) => break,
            }
        }

        if self.input.borrow().is_empty() {
            return true;
        }

        let input = self.input.take();
        *request = String::from_utf8_lossy(&input).into_owned();
        self.request_timer.reset();
        self.state.set(PeerState::Deferred);
        self.update_mask(FdMask(0));
        true
    }

    /// Sets the response.
    pub fn set_response(&self, response: Response) -> bool {
        self.reply_mode.set(response.mode);

        match response.result {
            ResponseResult::Promise(promise) => {
                self.state.set(PeerState::Deferred);
                let weak = self.self_.get();
                let mode = response.mode;
                promise.then(move |result| {
                    let Some(peer) = weak.try_pin() else {
                        return;
                    };
                    let Some(parent) = peer.parent.try_pin() else {
                        return;
                    };
                    parent.complete_deferred(&weak, result, mode);
                });
                true
            }
            ResponseResult::Text(text) => {
                self.output.set(text.into_bytes());
                self.state.set(PeerState::Writing);
                self.flush()
            }
        }
    }

    pub fn add_follow_data(&self, data: String) -> bool {
        if self.queued_bytes() + data.len() > FOLLOW_QUEUE_LIMIT {
            return false;
        }

        self.output.borrow_mut().extend_from_slice(data.as_bytes());
        self.flush()
    }

    /// Writes what the socket takes; false closes the peer.
    pub fn flush(&self) -> bool {
        loop {
            let offset = self.write_offset.get();
            let chunk: Vec<u8> = {
                let output = self.output.borrow();
                if offset >= output.len() {
                    break;
                }
                output[offset..].to_vec()
            };

            match rustix::io::write(self.fd.as_fd(), &chunk) {
                Ok(written) if written > 0 => {
                    self.write_offset.set(offset + written);
                    continue;
                }
                Err(Errno::INTR) => continue,
                Err(Errno::AGAIN) => {
                    self.update_mask(FdMask::WRITABLE);
                    return true;
                }
                _ => return false,
            }
        }

        self.output.borrow_mut().clear();
        self.write_offset.set(0);
        self.update_mask(FdMask(0));
        true
    }

    pub fn should_close(&self) -> bool {
        self.state.get() == PeerState::Writing
            && self.output.borrow().is_empty()
            && self.reply_mode.get() == ReplyMode::Close
    }

    pub fn should_follow(&self) -> bool {
        self.state.get() == PeerState::Writing
            && self.output.borrow().is_empty()
            && self.reply_mode.get() == ReplyMode::Follow
    }

    /// Whether following.
    pub fn is_following(&self) -> bool {
        self.state.get() == PeerState::Following
    }

    pub fn queued_bytes(&self) -> usize {
        self.output.borrow().len() - self.write_offset.get()
    }

    pub fn mark_following(&self) {
        self.state.set(PeerState::Following);
    }
}

/// The 5 second timer of `UnixPeer::init`: closes a peer that sent nothing.
fn make_shared_timer(weak: Wp<UnixPeer>) -> Sp<EventLoopTimer> {
    hyperwm_utils::memory::make_shared(EventLoopTimer::new(
        Some(Duration::from_secs(5)),
        Rc::new(move |_| {
            let Some(peer) = weak.try_pin() else {
                return;
            };

            if let Some(parent) = peer.parent.try_pin() {
                parent.remove_by_id(peer.id());
            }
        }),
    ))
}

/// The unix impl.
pub struct UnixImpl {
    socket: Mut<Option<OwnedFd>>,
    event_source: Mut<Option<EventSource>>,
    socket_path: Mut<String>,
    request_handler: Mut<Option<SharedRequestHandler>>,
    peers: Mut<Vec<Sp<UnixPeer>>>,
    follow_timer: Mut<Sp<EventLoopTimer>>,
    self_: Wp<UnixImpl>,
}

impl Object for UnixImpl {
    fn destructor(&self) {
        let peers = self.peers.take();
        drop(peers);
        self.follow_timer.reset();

        if let Some(source) = self.event_source.take() {
            source.remove();
        }

        let path = self.socket_path.get();
        if !path.is_empty() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl UnixImpl {
    /// Creates the socket; `start` binds it.
    pub fn new() -> Sp<UnixImpl> {
        make_shared_cyclic(|this| {
            let socket = rustix::net::socket_with(
                AddressFamily::UNIX,
                SocketType::STREAM,
                SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
                None,
            )
            .ok();

            UnixImpl {
                socket: Mut::new(socket),
                event_source: Mut::new(None),
                socket_path: Mut::new(String::new()),
                request_handler: Mut::new(None),
                peers: Mut::new(Vec::new()),
                follow_timer: Mut::new(Sp::null()),
                self_: this.clone(),
            }
        })
    }

    pub fn on_server_event(&self, mask: FdMask) -> i32 {
        if mask.contains(FdMask::ERROR) || mask.contains(FdMask::HANGUP) {
            log!(Err, "[Socket1::Unix] listener hung up");
            if let Some(source) = self.event_source.take() {
                source.remove();
            }
            self.socket.set(None);
            return 0;
        }

        loop {
            let Some(socket) = self
                .socket
                .borrow()
                .as_ref()
                .and_then(|socket| socket.try_clone().ok())
            else {
                break;
            };
            let accepted = rustix::net::accept_with(
                socket.as_fd(),
                SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            );
            let connection = match accepted {
                Ok(connection) => connection,
                Err(Errno::INTR) => continue,
                Err(Errno::AGAIN) => break,
                Err(error) => {
                    log!(
                        Err,
                        "[Socket1::Unix] failed to accept connection: {}",
                        std::io::Error::from(error)
                    );
                    break;
                }
            };

            let pid = peer_pid(&connection);
            let peer = hyperwm_utils::memory::make_shared(UnixPeer::new(
                connection,
                pid,
                self.self_.clone(),
            ));
            if !peer.good() {
                continue;
            }

            peer.init(&peer);
            let id = peer.id();
            self.peers.push(peer);
            log!(Debug, "[Socket1::Unix] accepted fd {} from pid {}", id, pid);
        }

        0
    }

    pub fn on_client_event(&self, fd: i32, mask: FdMask) -> i32 {
        let Some(peer) = self.find_by_fd(fd) else {
            return 0;
        };

        if mask.contains(FdMask::ERROR) || mask.contains(FdMask::HANGUP) {
            self.remove_by_id(peer.id());
            return 0;
        }

        if mask.contains(FdMask::READABLE) {
            let mut request = String::new();
            if !peer.read_request(&mut request) {
                self.remove_by_id(peer.id());
                return 0;
            }

            if !request.is_empty() {
                let handler = self.request_handler.get();
                let response = match handler {
                    Some(handler) => handler(request, peer.pid()),
                    None => Response::default(),
                };
                if !peer.set_response(response) {
                    self.remove_by_id(peer.id());
                    return 0;
                }
            }
        }

        if mask.contains(FdMask::WRITABLE) && !peer.flush() {
            self.remove_by_id(peer.id());
            return 0;
        }

        self.handle_response(&peer);
        0
    }

    fn find_by_fd(&self, fd: i32) -> Option<Sp<UnixPeer>> {
        self.peers.find(|candidate| candidate.id() == fd as usize)
    }

    pub fn remove_by_id(&self, id: usize) {
        self.peers.erase_if(|peer| peer.id() == id);
    }

    pub fn complete_deferred(
        &self,
        weak: &Wp<UnixPeer>,
        result: Sp<PromiseResult<String>>,
        mode: ReplyMode,
    ) {
        let peer = weak.lock();
        if peer.is_null() || !self.peers.any(|candidate| candidate.addr() == peer.addr()) {
            return;
        }

        let reply = if result.has_error() {
            result.error()
        } else {
            result.result()
        };
        if !peer.set_response(Response::text_with_mode(reply, mode)) {
            self.remove_by_id(peer.id());
            return;
        }

        self.handle_response(&peer);
    }

    fn handle_response(&self, peer: &Sp<UnixPeer>) {
        if peer.should_close() {
            self.remove_by_id(peer.id());
            return;
        }

        if peer.should_follow() {
            self.begin_following(peer);
        }
    }

    fn begin_following(&self, peer: &Sp<UnixPeer>) {
        peer.mark_following();
        rolling_log_follow::start_for(peer.id() as i32);

        let interval = Duration::from_millis(100);
        if self.follow_timer.is_null() {
            let this = self.self_.clone();
            let timer = hyperwm_utils::memory::make_shared(EventLoopTimer::new(
                Some(interval),
                Rc::new(move |timer| {
                    let Some(this) = this.try_pin() else {
                        return;
                    };
                    this.flush_followers();
                    timer.update_timeout(this.has_followers().then_some(interval));
                }),
            ));
            self.follow_timer.set(timer.clone());
            G_EVENT_LOOP_MANAGER.pin().add_timer(timer);
        } else {
            let timer = self.follow_timer.get();
            timer.update_timeout(Some(interval));
        }
    }

    fn flush_followers(&self) {
        let peers = self.peers.snapshot();
        for peer in peers {
            if !peer.is_following() || !self.peers.any(|candidate| candidate.addr() == peer.addr())
            {
                continue;
            }

            let data = rolling_log_follow::take_log(peer.id() as i32);
            if data.is_empty() {
                continue;
            }

            if !peer.add_follow_data(data) {
                self.remove_by_id(peer.id());
            }
        }
    }

    /// Whether it has followers.
    fn has_followers(&self) -> bool {
        self.peers.any(|peer| peer.is_following())
    }
}

impl IImplementation for Sp<UnixImpl> {
    fn start(&self, handler: RequestHandler) {
        let handler: SharedRequestHandler = Rc::from(handler);
        self.request_handler.set(Some(handler));

        // a duplicate of the listening descriptor: the original stays in the `socket` field
        let Some(socket_fd) = self
            .socket
            .borrow()
            .as_ref()
            .and_then(|socket| socket.try_clone().ok())
        else {
            log!(Err, "[Socket1::Unix] couldn't create socket");
            return;
        };

        let path = format!("{}/.socket.sock", G_COMPOSITOR.pin().instance_path.get());
        self.socket_path.set(path.clone());

        let address = match SocketAddrUnix::new(path.as_str()) {
            Ok(address) if path.len() < 108 => address,
            _ => {
                log!(Err, "[Socket1::Unix] socket path is too long");
                self.socket.set(None);
                return;
            }
        };

        if let Err(error) = rustix::net::bind(socket_fd.as_fd(), &address) {
            log!(
                Err,
                "[Socket1::Unix] couldn't bind socket: {}",
                std::io::Error::from(error)
            );
            self.socket.set(None);
            return;
        }

        if let Err(error) = rustix::net::listen(socket_fd.as_fd(), 10) {
            log!(
                Err,
                "[Socket1::Unix] couldn't listen on socket: {}",
                std::io::Error::from(error)
            );
            self.socket.set(None);
            return;
        }

        let this = self.self_.clone();
        let event_loop = G_COMPOSITOR.pin().event_loop();
        let source =
            event_loop.add_fd(
                socket_fd.as_fd(),
                FdMask::READABLE,
                move |_, mask| match this.try_pin() {
                    Some(this) => this.on_server_event(mask),
                    None => 0,
                },
            );
        match source {
            Ok(source) => self.event_source.set(Some(source)),
            Err(_) => {
                log!(
                    Err,
                    "[Socket1::Unix] couldn't register socket with the event loop"
                );
                self.socket.set(None);
                return;
            }
        }

        log!(
            Debug,
            "[Socket1::Unix] socket started at {}",
            self.socket_path.get()
        );
    }
}
