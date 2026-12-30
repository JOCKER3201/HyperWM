// Ported from PipeWire 1.6.12 (MIT):
//   src/pipewire/core.c (pw_core: the core and client objects, the proxy
//   map, core events: ping, error, remove_id, bound_props, add_mem,
//   remove_mem), src/pipewire/proxy.c (pw_proxy_destroy, pw_proxy_error)
//   src/pipewire/context.c (pw_context_connect: hello, client properties)
//   src/modules/module-protocol-native.c (on_remote_data: dispatching,
//   footers, closing fds of messages nobody takes)
//   src/modules/module-protocol-native/protocol-native.c (the core and
//   client methods and events this client uses)
//   src/modules/module-protocol-native/protocol-footer.c (the generation
//   footer)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: hypertk-pipewire's Core keeps its object map, its sending and the
// PORT: daemon's memory (add_mem) private, so a client node cannot live on
// PORT: it; this is the part of pw_core a stream needs, on
// PORT: hypertk-pipewire's public Connection (framing, fds) and PODs.
// PORT: listeners are trait objects held weakly; the loop is hypertk-core's
// PORT: EventLoop (the socket is a Source whose interest follows the
// PORT: output queue), as hypertk-pipewire's Core does.
// PORT: client properties: the given ones plus application.process.id and
// PORT: application.process.binary (libpipewire's context adds more
// PORT: defaults).
// PORT: core.info, core.done and bound_id are not used by the stream and
// PORT: only logged; there is no registry and no sync.
// PORT: add_mem blocks are kept under the daemon's id (pw_mempool_import
// PORT: allocates the same id and checks it).
// PORT: the socket closing is reported to listeners as the core error
// PORT: (PW_ID_CORE, -EPIPE, "connection error"), as on_remote_data does,
// PORT: and the connection is closed.
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! The connection a stream's client node lives on (`pw_core`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::rc::{Rc, Weak};

use hypertk_core::{EventLoop, Interest, Readiness, Registration, Source};
use hypertk_pipewire::connection::{ConnectOptions, Connection, Message};
use hypertk_pipewire::{Pod, PodBuilder, PodParser, Properties};

use crate::Error;
use crate::mem::{MemBlock, MemMap};
use crate::spa::errno;

/// `PW_ID_CORE`.
pub(crate) const ID_CORE: u32 = 0;
/// The client object.
pub(crate) const ID_CLIENT: u32 = 1;
/// `PW_VERSION_CORE`.
const CORE_VERSION: i32 = 4;

/// `SPA_ASYNC_BIT`.
const ASYNC_BIT: u32 = 1 << 30;
/// `SPA_ASYNC_SEQ_MASK`.
const ASYNC_SEQ_MASK: u32 = ASYNC_BIT - 1;
/// `MAX_DICT`.
const MAX_DICT: i32 = 1024;

/// `PW_CORE_METHOD_*`.
mod core_method {
    pub const HELLO: u8 = 1;
    pub const PONG: u8 = 3;
    pub const ERROR: u8 = 4;
    pub const CREATE_OBJECT: u8 = 6;
    pub const DESTROY: u8 = 7;
}

/// `PW_CORE_EVENT_*`.
mod core_event {
    pub const INFO: u8 = 0;
    pub const DONE: u8 = 1;
    pub const PING: u8 = 2;
    pub const ERROR: u8 = 3;
    pub const REMOVE_ID: u8 = 4;
    pub const BOUND_ID: u8 = 5;
    pub const ADD_MEM: u8 = 6;
    pub const REMOVE_MEM: u8 = 7;
    pub const BOUND_PROPS: u8 = 8;
}

/// `PW_CLIENT_METHOD_UPDATE_PROPERTIES`.
const CLIENT_METHOD_UPDATE_PROPERTIES: u8 = 2;
/// `FOOTER_CORE_OPCODE_GENERATION` / `FOOTER_CLIENT_OPCODE_GENERATION`.
const FOOTER_OPCODE_GENERATION: u32 = 0;

/// What a proxy of this connection receives (`struct pw_proxy_events` and
/// the proxy's own interface events).
pub(crate) trait ProxyHandler {
    /// An event of the proxy's interface; `fds` are the message's fds (Fd
    /// PODs index them), taken as needed.
    fn dispatch(&self, opcode: u8, body: &[u8], fds: &mut [Option<OwnedFd>]);
    /// `bound_props`: the global id and its properties.
    fn bound_props(&self, global_id: u32, props: &Properties);
    /// `error` about this proxy.
    fn error(&self, seq: i32, res: i32, message: &str);
    /// `removed`: the daemon removed the proxy (`remove_id`).
    fn removed(&self);
}

/// What listeners of the core receive (`struct pw_core_events`, the part
/// a stream listens to).
pub(crate) trait CoreListener {
    /// `error`.
    fn core_error(&self, id: u32, seq: i32, res: i32, message: &str);
}

/// A slot of the proxy map.
enum Slot {
    Free,
    Core,
    Client,
    Proxy(Weak<dyn ProxyHandler>),
    /// Destroyed by the client, `remove_id` not yet received.
    Zombie,
}

struct RemoteState {
    conn: Option<Connection>,
    registration: Option<Registration>,
    connected: bool,
    /// The `seq` of the next message sent.
    send_seq: u32,
    /// `pw_core.recv_seq`: the `seq` of the last message received.
    recv_seq: i32,
    /// `pw_core.recv_generation`.
    recv_generation: u64,
    /// The generation last sent in a footer.
    sent_generation: u64,
    objects: Vec<Slot>,
    mems: HashMap<u32, Rc<MemBlock>>,
    listeners: Vec<Weak<dyn CoreListener>>,
}

pub(crate) struct RemoteInner {
    event_loop: EventLoop,
    properties: Properties,
    state: RefCell<RemoteState>,
}

/// A connection to a PipeWire daemon that can host client nodes: the
/// `pw_core` of [`crate::VideoStream`]. Cheap to clone (clones are the
/// same connection); `!Send`. Lives on the thread's
/// `hypertk_core::EventLoop` like `hypertk_pipewire::Core`, and closes when
/// the last clone and every stream on it are gone, or at
/// [`Remote::disconnect`].
#[derive(Clone)]
pub struct Remote {
    pub(crate) inner: Rc<RemoteInner>,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote")
            .field("connected", &self.is_connected())
            .finish()
    }
}

impl Remote {
    /// Connects to the daemon `options` find (`pw_context_connect`): the
    /// socket from `hypertk_pipewire::socket_candidates`, then
    /// `core.hello(4)` and `client.update_properties` with
    /// `options.properties`.
    pub fn connect(options: &ConnectOptions) -> Result<Remote, Error> {
        let event_loop = current_loop()?;
        let connection =
            Connection::connect(options).map_err(|e| Error::PipeWire(e.to_string()))?;
        Remote::start(event_loop, connection, options.properties.clone())
    }

    /// Uses an already connected stream socket (tests: one end of a
    /// `socketpair` whose other end plays the daemon), then the same as
    /// [`Remote::connect`].
    pub fn from_fd(fd: OwnedFd, properties: Properties) -> Result<Remote, Error> {
        let event_loop = current_loop()?;
        let connection = Connection::new(fd).map_err(|e| Error::PipeWire(e.to_string()))?;
        Remote::start(event_loop, connection, properties)
    }

    /// Whether the connection is open.
    pub fn is_connected(&self) -> bool {
        self.inner.state.borrow().connected
    }

    /// Closes the connection (`pw_core_disconnect`); streams on it become
    /// unconnected.
    pub fn disconnect(&self) {
        self.inner.close(false);
    }

    /// The client's properties as sent in `client.update_properties`.
    pub fn properties(&self) -> Properties {
        self.inner.properties.clone()
    }

    fn start(
        event_loop: EventLoop,
        connection: Connection,
        mut properties: Properties,
    ) -> Result<Remote, Error> {
        if properties.get("application.process.id").is_none() {
            properties.insert("application.process.id", std::process::id().to_string());
        }
        if properties.get("application.process.binary").is_none()
            && let Some(binary) = std::env::current_exe().ok().and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        {
            properties.insert("application.process.binary", binary);
        }
        let inner = Rc::new(RemoteInner {
            event_loop: event_loop.clone(),
            properties,
            state: RefCell::new(RemoteState {
                conn: None,
                registration: None,
                connected: true,
                send_seq: 0,
                recv_seq: 0,
                recv_generation: 0,
                sent_generation: 0,
                objects: vec![Slot::Core, Slot::Client],
                mems: HashMap::new(),
                listeners: Vec::new(),
            }),
        });
        let registration = event_loop
            .add_source(
                connection.fd(),
                Interest::READABLE,
                RemoteSource {
                    remote: Rc::downgrade(&inner),
                },
            )
            .map_err(|e| Error::PipeWire(e.to_string()))?;
        {
            let mut state = inner.state.borrow_mut();
            state.conn = Some(connection);
            state.registration = Some(registration);
        }
        // pw_core_hello, then pw_client_update_properties.
        inner.send(
            ID_CORE,
            core_method::HELLO,
            message(|b| b.int(CORE_VERSION)),
            Vec::new(),
        )?;
        let body = message(|b| push_dict(b, &inner.properties));
        inner.send(ID_CLIENT, CLIENT_METHOD_UPDATE_PROPERTIES, body, Vec::new())?;
        Ok(Remote { inner })
    }
}

impl RemoteInner {
    /// Sends a method of object `id` with `fds` (Fd PODs index them);
    /// returns the message's `seq`.
    pub(crate) fn send(
        &self,
        id: u32,
        opcode: u8,
        mut body: Vec<u8>,
        fds: Vec<OwnedFd>,
    ) -> Result<u32, Error> {
        let mut state = self.state.borrow_mut();
        if !state.connected {
            return Err(Error::PipeWire("not connected".to_string()));
        }
        if state.recv_generation != state.sent_generation {
            // marshal_client_footers: the last generation received.
            state.sent_generation = state.recv_generation;
            append_generation_footer(&mut body, state.recv_generation);
        }
        let seq = state.send_seq;
        state.send_seq = (seq + 1) & ASYNC_SEQ_MASK;
        let Some(conn) = state.conn.as_mut() else {
            return Err(Error::PipeWire("not connected".to_string()));
        };
        match conn.send(Message {
            id,
            opcode,
            seq,
            body,
            fds,
        }) {
            Ok(()) => Ok(seq),
            Err(error) => {
                log::warn!("writing to PipeWire failed: {error}");
                drop(state);
                self.close(true);
                Err(Error::PipeWire(error.to_string()))
            }
        }
    }

    /// `pw_core_create_object`: a proxy of `type_name` made by the
    /// daemon's `factory`; returns the proxy id.
    pub(crate) fn create_object(
        &self,
        factory: &str,
        type_name: &str,
        version: u32,
        props: &Properties,
        handler: Weak<dyn ProxyHandler>,
    ) -> Result<u32, Error> {
        let new_id = {
            let mut state = self.state.borrow_mut();
            let id = alloc_id(&mut state.objects);
            state.objects[id as usize] = Slot::Proxy(handler);
            id
        };
        let body = message(|b| {
            b.string(Some(factory));
            b.string(Some(type_name));
            b.int(version as i32);
            push_dict(b, props);
            b.int(new_id as i32);
        });
        if let Err(error) = self.send(ID_CORE, core_method::CREATE_OBJECT, body, Vec::new()) {
            self.state.borrow_mut().objects[new_id as usize] = Slot::Free;
            return Err(error);
        }
        Ok(new_id)
    }

    /// `pw_proxy_destroy` of a proxy the daemon has not removed:
    /// `core.destroy(id)`; the id stays taken until `remove_id`.
    pub(crate) fn destroy_proxy(&self, id: u32) {
        {
            let mut state = self.state.borrow_mut();
            match state.objects.get(id as usize) {
                Some(Slot::Proxy(_)) => state.objects[id as usize] = Slot::Zombie,
                _ => return,
            }
            if !state.connected {
                return;
            }
        }
        let body = message(|b| b.int(id as i32));
        if let Err(error) = self.send(ID_CORE, core_method::DESTROY, body, Vec::new()) {
            log::debug!("cannot destroy PipeWire proxy {id}: {error:?}");
        }
    }

    /// `pw_proxy_error`: `core.error(id, recv_seq, res, message)`.
    pub(crate) fn proxy_error(&self, id: u32, res: i32, message_text: &str) {
        let seq = self.state.borrow().recv_seq;
        let body = message(|b| {
            b.int(id as i32);
            b.int(seq);
            b.int(res);
            b.string(Some(message_text));
        });
        if let Err(error) = self.send(ID_CORE, core_method::ERROR, body, Vec::new()) {
            log::debug!("cannot send a PipeWire error: {error:?}");
        }
    }

    /// Maps `size` bytes at `offset` of the block `mem_id`
    /// (`pw_mempool_map_id`); a negative errno when it fails.
    pub(crate) fn map(&self, mem_id: u32, offset: u32, size: u32) -> Result<Rc<MemMap>, i32> {
        let block = self
            .state
            .borrow()
            .mems
            .get(&mem_id)
            .cloned()
            .ok_or(-errno::ENOENT)?;
        MemMap::map(&block, offset, size).map(Rc::new)
    }

    /// The block `mem_id` (`pw_mempool_find_id`).
    pub(crate) fn mem_block(&self, mem_id: u32) -> Option<Rc<MemBlock>> {
        self.state.borrow().mems.get(&mem_id).cloned()
    }

    /// `pw_core_add_listener`.
    pub(crate) fn add_listener(&self, listener: Weak<dyn CoreListener>) {
        self.state.borrow_mut().listeners.push(listener);
    }

    /// The client's properties.
    pub(crate) fn properties(&self) -> &Properties {
        &self.properties
    }

    /// The loop the connection runs on.
    pub(crate) fn event_loop(&self) -> &EventLoop {
        &self.event_loop
    }

    /// Whether the connection is open.
    pub(crate) fn is_connected(&self) -> bool {
        self.state.borrow().connected
    }

    /// Closes the connection; `report` tells the listeners with the core
    /// error `-EPIPE` (a broken connection).
    fn close(&self, report: bool) {
        let (registration, listeners, seq) = {
            let Ok(mut state) = self.state.try_borrow_mut() else {
                return;
            };
            if !state.connected {
                return;
            }
            state.connected = false;
            state.conn = None;
            (
                state.registration.take(),
                state.listeners.clone(),
                state.recv_seq,
            )
        };
        drop(registration);
        if report {
            for listener in listeners.iter().filter_map(Weak::upgrade) {
                listener.core_error(ID_CORE, seq, -errno::EPIPE, "connection error");
            }
        } else {
            // pw_core_disconnect: the core's proxies go; streams see the
            // core gone as an unconnected state.
            for listener in listeners.iter().filter_map(Weak::upgrade) {
                listener.core_error(ID_CORE, seq, -errno::EPIPE, "disconnected");
            }
        }
    }

    /// The socket is ready.
    fn dispatch_socket(self: &Rc<Self>, readiness: Readiness) {
        if readiness.contains(Readiness::WRITABLE) {
            let failed = {
                let mut state = self.state.borrow_mut();
                match state.conn.as_mut() {
                    Some(conn) if conn.wants_write() => conn.flush().is_err(),
                    _ => false,
                }
            };
            if failed {
                self.close(true);
                return;
            }
        }
        if !(readiness.contains(Readiness::READABLE)
            || readiness.contains(Readiness::HANGUP)
            || readiness.contains(Readiness::ERROR))
        {
            return;
        }
        let received = {
            let mut state = self.state.borrow_mut();
            match state.conn.as_mut() {
                Some(conn) => conn.receive(),
                None => return,
            }
        };
        match received {
            Ok(messages) => {
                for message in messages {
                    if !self.is_connected() {
                        break;
                    }
                    self.process_message(message);
                }
            }
            Err(error) => {
                log::debug!("PipeWire connection ended: {error}");
                self.close(true);
            }
        }
    }

    /// `process_remote` for one message.
    fn process_message(self: &Rc<Self>, message: Message) {
        let Message {
            id,
            opcode,
            seq,
            body,
            fds,
        } = message;
        let mut fds: Vec<Option<OwnedFd>> = fds.into_iter().map(Some).collect();
        {
            let mut state = self.state.borrow_mut();
            state.recv_seq = seq as i32;
            // pre_demarshal: the core footer with the registry generation.
            if let Some(generation) = footer_generation(&body)
                && generation > state.recv_generation
            {
                state.recv_generation = generation;
            }
        }
        match id {
            ID_CORE => self.core_event(opcode, &body, &mut fds),
            ID_CLIENT => {
                // client.info / client.permissions: not used by a stream.
            }
            _ => {
                let handler = match self.state.borrow().objects.get(id as usize) {
                    Some(Slot::Proxy(handler)) => handler.upgrade(),
                    _ => None,
                };
                match handler {
                    Some(handler) => handler.dispatch(opcode, &body, &mut fds),
                    None => log::debug!("PipeWire message for unknown object {id}"),
                }
            }
        }
        // Fds nobody took are closed here (the Vec drops them).
    }

    fn core_event(self: &Rc<Self>, opcode: u8, body: &[u8], fds: &mut [Option<OwnedFd>]) {
        let parsed: Result<(), hypertk_pipewire::PodError> = (|| {
            let mut p = PodParser::new(body).push_struct()?;
            match opcode {
                core_event::INFO | core_event::DONE => {}
                core_event::PING => {
                    let id = p.int()?;
                    let seq = p.int()?;
                    let body = message(|b| {
                        b.int(id);
                        b.int(seq);
                    });
                    if let Err(error) = self.send(ID_CORE, core_method::PONG, body, Vec::new()) {
                        log::debug!("cannot answer a PipeWire ping: {error:?}");
                    }
                }
                core_event::ERROR => {
                    let id = p.int()? as u32;
                    let seq = p.int()?;
                    let res = p.int()?;
                    let text = p.string()?.unwrap_or_default();
                    log::debug!("PipeWire error on {id} ({seq}): {res} {text}");
                    let handler = match self.state.borrow().objects.get(id as usize) {
                        Some(Slot::Proxy(handler)) => handler.upgrade(),
                        _ => None,
                    };
                    if let Some(handler) = handler {
                        handler.error(seq, res, &text);
                    }
                    let listeners = self.state.borrow().listeners.clone();
                    for listener in listeners.iter().filter_map(Weak::upgrade) {
                        listener.core_error(id, seq, res, &text);
                    }
                }
                core_event::REMOVE_ID => {
                    let id = p.int()? as u32;
                    let handler = {
                        let mut state = self.state.borrow_mut();
                        let index = id as usize;
                        if index < 2 || index >= state.objects.len() {
                            return Ok(());
                        }
                        let slot = std::mem::replace(&mut state.objects[index], Slot::Free);
                        match slot {
                            Slot::Proxy(handler) => handler.upgrade(),
                            _ => None,
                        }
                    };
                    if let Some(handler) = handler {
                        handler.removed();
                    }
                }
                core_event::BOUND_ID => {
                    let id = p.int()?;
                    let global_id = p.int()?;
                    log::debug!("PipeWire proxy {id} bound to {global_id}");
                }
                core_event::ADD_MEM => {
                    let id = p.int()? as u32;
                    let mem_type = p.id()?;
                    let index = p.fd()?;
                    let flags = p.int()? as u32;
                    let fd = usize::try_from(index)
                        .ok()
                        .and_then(|index| fds.get_mut(index))
                        .and_then(Option::take);
                    match fd {
                        Some(fd) => {
                            self.state.borrow_mut().mems.insert(
                                id,
                                Rc::new(MemBlock {
                                    id,
                                    mem_type,
                                    flags,
                                    fd,
                                }),
                            );
                        }
                        None => log::warn!("PipeWire add_mem {id} without fd"),
                    }
                }
                core_event::REMOVE_MEM => {
                    let id = p.int()? as u32;
                    self.state.borrow_mut().mems.remove(&id);
                }
                core_event::BOUND_PROPS => {
                    let id = p.int()? as u32;
                    let global_id = p.int()? as u32;
                    let props = parse_dict(&mut p)?;
                    let handler = match self.state.borrow().objects.get(id as usize) {
                        Some(Slot::Proxy(handler)) => handler.upgrade(),
                        _ => None,
                    };
                    if let Some(handler) = handler {
                        handler.bound_props(global_id, &props);
                    }
                }
                _ => log::debug!("unknown PipeWire core event {opcode}"),
            }
            Ok(())
        })();
        if let Err(error) = parsed {
            log::warn!("invalid PipeWire core event {opcode}: {error}");
        }
    }
}

impl Drop for RemoteInner {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.registration.take();
            state.conn.take();
        }
    }
}

/// The socket's loop source.
struct RemoteSource {
    remote: Weak<RemoteInner>,
}

impl Source for RemoteSource {
    fn interest(&self) -> Option<Interest> {
        let remote = self.remote.upgrade()?;
        let state = remote.state.try_borrow().ok()?;
        match state.conn.as_ref() {
            Some(conn) if conn.wants_write() => Some(Interest::READABLE | Interest::WRITABLE),
            Some(_) => Some(Interest::READABLE),
            None => None,
        }
    }

    fn dispatch(&mut self, readiness: Readiness) {
        if readiness.is_empty() {
            return;
        }
        if let Some(remote) = self.remote.upgrade() {
            remote.dispatch_socket(readiness);
        }
    }
}

/// The calling thread's loop, or an error.
fn current_loop() -> Result<EventLoop, Error> {
    EventLoop::current()
        .ok_or_else(|| Error::PipeWire("no hypertk_core::EventLoop on this thread".to_string()))
}

/// The lowest free id from 2 on (`pw_map_insert_new`).
fn alloc_id(objects: &mut Vec<Slot>) -> u32 {
    if let Some(index) = objects.iter().position(|slot| matches!(slot, Slot::Free)) {
        return index as u32;
    }
    objects.push(Slot::Free);
    (objects.len() - 1) as u32
}

/// A message body: a `Struct` with what `build` writes.
pub(crate) fn message(build: impl FnOnce(&mut PodBuilder)) -> Vec<u8> {
    let mut builder = PodBuilder::new();
    let frame = builder.push_struct();
    build(&mut builder);
    builder.pop(frame);
    builder.finish()
}

/// `push_dict`: a `Struct` of the count and the key/value strings; values
/// that start with `pointer:` are sent empty.
pub(crate) fn push_dict(builder: &mut PodBuilder, dict: &Properties) {
    let frame = builder.push_struct();
    builder.int(i32::try_from(dict.len()).unwrap_or(i32::MAX));
    for (key, value) in dict.iter() {
        push_item(builder, key, value);
    }
    builder.pop(frame);
}

/// `push_item`.
pub(crate) fn push_item(builder: &mut PodBuilder, key: &str, value: &str) {
    builder.string(Some(key));
    builder.string(Some(if value.starts_with("pointer:") {
        ""
    } else {
        value
    }));
}

/// `parse_dict` inside its `Struct`.
pub(crate) fn parse_dict(
    parser: &mut PodParser<'_>,
) -> Result<Properties, hypertk_pipewire::PodError> {
    let mut dict = parser.push_struct()?;
    let count = dict.int()?;
    if !(0..=MAX_DICT).contains(&count) {
        return Err(hypertk_pipewire::PodError::Invalid(format!(
            "dict of {count} items"
        )));
    }
    let mut properties = Properties::new();
    for _ in 0..count {
        let key = dict.string()?.unwrap_or_default();
        let value = dict.string()?.unwrap_or_default();
        let value = if value.starts_with("pointer:") {
            String::new()
        } else {
            value
        };
        properties.insert(key, value);
    }
    Ok(properties)
}

/// `marshal_client_footers`: appends the generation footer.
fn append_generation_footer(body: &mut Vec<u8>, generation: u64) {
    let mut builder = PodBuilder::new();
    let outer = builder.push_struct();
    builder.id(FOOTER_OPCODE_GENERATION);
    let inner = builder.push_struct();
    builder.long(generation as i64);
    builder.pop(inner);
    builder.pop(outer);
    body.extend_from_slice(&builder.finish());
}

/// `footer_core_demarshal`: the generation in the footer after the
/// arguments, if any; malformed footers are ignored, as upstream does.
fn footer_generation(body: &[u8]) -> Option<u64> {
    let (_, used) = Pod::parse(body).ok()?;
    let rest = body.get(used..)?;
    if rest.is_empty() {
        return None;
    }
    let (footer, _) = Pod::parse(rest).ok()?;
    let fields = footer.as_struct()?;
    let mut generation = None;
    for pair in fields.chunks(2) {
        if let [Pod::Id(opcode), Pod::Struct(args)] = pair
            && *opcode == FOOTER_OPCODE_GENERATION
            && let Some(Pod::Long(value)) = args.first()
        {
            generation = Some(generation.unwrap_or(0).max(*value as u64));
        }
    }
    generation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_round_trip() {
        let mut body = message(|b| b.int(7));
        assert_eq!(footer_generation(&body), None);
        append_generation_footer(&mut body, 42);
        assert_eq!(footer_generation(&body), Some(42));
    }

    #[test]
    fn dict_round_trip() {
        let props = Properties::from_pairs([("a", "1"), ("b", "pointer:0x1")]);
        let body = message(|b| push_dict(b, &props));
        let mut parser = PodParser::new(&body).push_struct().unwrap();
        let parsed = parse_dict(&mut parser).unwrap();
        assert_eq!(parsed.get("a"), Some("1"));
        assert_eq!(parsed.get("b"), Some(""));
    }

    #[test]
    fn ids_are_reused_lowest_first() {
        let mut objects = vec![Slot::Core, Slot::Client];
        assert_eq!(alloc_id(&mut objects), 2);
        objects[2] = Slot::Zombie;
        assert_eq!(alloc_id(&mut objects), 3);
        objects[3] = Slot::Zombie;
        objects[2] = Slot::Free;
        assert_eq!(alloc_id(&mut objects), 2);
    }
}
