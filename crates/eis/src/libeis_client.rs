// Ported from libei 1.6.0 (MIT):
//   src/libeis-client.c
//   src/libeis-client.h
//   src/brei-shared.c (brei_dispatch)
// See LICENSES/libei-MIT.txt.
//
// PORT: the C object lists (`proto_objects`, `seats`) are a `HashMap` and a `Vec` of strong handles;
// PORT: the unlink-on-destroy of the C objects is an explicit `unregister_object`.
// PORT: the `seats_pending` list is gone, nothing reads it.
// PORT: `brei_dispatch` keeps a receive buffer per client, so a message split over two reads is
// PORT: completed instead of failing as truncated.
// PORT: a partial `sendmsg` queues the rest of the message instead of dropping it.

use crate::brei_shared::{
    Arg, BreiResult, HEADER_SIZE, HandlerResult, Interface, Iobuf, MAX_MSGLEN, ProtoObject,
    demarshal, marshal_message,
};
use crate::ei_proto::{self, ei_connection};
use crate::libeis::{Eis, EisInner, queue_disconnect_event};
use crate::libeis_callback::Callback;
use crate::libeis_connection::Connection;
use crate::libeis_device::Device;
use crate::libeis_handshake::Handshake;
use crate::libeis_log::{LogPriority, Logger};
use crate::libeis_pingpong::Pingpong;
use crate::libeis_seat::Seat;
use crate::util_io::{read_with_fds, send_with_fds};
use crate::util_sources::Source;
use rustix::io::Errno;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::os::fd::OwnedFd;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU32, Ordering};

/// `enum eis_client_state`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientState {
    New,
    Connecting,
    Connected,
    RequestedDisconnect,
    Disconnected,
}

/// `struct eis_client_interface_versions`: the version of each interface, 0 for unsupported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct InterfaceVersions {
    pub ei_handshake: u32,
    pub ei_connection: u32,
    pub ei_callback: u32,
    pub ei_pingpong: u32,
    pub ei_seat: u32,
    pub ei_device: u32,
    pub ei_pointer: u32,
    pub ei_pointer_absolute: u32,
    pub ei_scroll: u32,
    pub ei_button: u32,
    pub ei_keyboard: u32,
    pub ei_touchscreen: u32,
    pub ei_text: u32,
}

impl InterfaceVersions {
    /// The entry for the interface with this protocol name, except `ei_handshake`.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut u32> {
        Some(match name {
            "ei_callback" => &mut self.ei_callback,
            "ei_pingpong" => &mut self.ei_pingpong,
            "ei_connection" => &mut self.ei_connection,
            "ei_seat" => &mut self.ei_seat,
            "ei_device" => &mut self.ei_device,
            "ei_pointer" => &mut self.ei_pointer,
            "ei_pointer_absolute" => &mut self.ei_pointer_absolute,
            "ei_button" => &mut self.ei_button,
            "ei_scroll" => &mut self.ei_scroll,
            "ei_keyboard" => &mut self.ei_keyboard,
            "ei_touchscreen" => &mut self.ei_touchscreen,
            "ei_text" => &mut self.ei_text,
            _ => return None,
        })
    }

    /// The order libeis announces the interface versions in `ei_handshake.finish`.
    pub fn in_announce_order(&self) -> [(&'static str, u32); 12] {
        [
            ("ei_callback", self.ei_callback),
            ("ei_connection", self.ei_connection),
            ("ei_pingpong", self.ei_pingpong),
            ("ei_seat", self.ei_seat),
            ("ei_device", self.ei_device),
            ("ei_pointer", self.ei_pointer),
            ("ei_pointer_absolute", self.ei_pointer_absolute),
            ("ei_button", self.ei_button),
            ("ei_scroll", self.ei_scroll),
            ("ei_keyboard", self.ei_keyboard),
            ("ei_touchscreen", self.ei_touchscreen),
            ("ei_text", self.ei_text),
        ]
    }
}

/// What a protocol object id refers to (`brei_object.implementation`).
#[derive(Clone)]
#[allow(dead_code)] // some variants only keep the object alive
pub(crate) enum Target {
    Handshake(Rc<Handshake>),
    Connection(Rc<Connection>),
    Callback(Rc<Callback>),
    Pingpong(Rc<Pingpong>),
    Seat(Seat),
    Device(Device),
    Pointer(Device),
    PointerAbsolute(Device),
    Scroll(Device),
    Button(Device),
    Keyboard(Device),
    Touchscreen(Device),
    Text(Device),
}

#[derive(Clone)]
struct ProtoEntry {
    object: ProtoObject,
    interface: &'static Interface,
    target: Target,
}

struct Unsent {
    data: Vec<u8>,
    fds: Vec<OwnedFd>,
}

pub(crate) struct ClientInner {
    eis: Weak<EisInner>,
    id: u32,
    name: RefCell<Option<String>>,
    is_sender: Cell<bool>,
    state: Cell<ClientState>,
    serial: Cell<u32>,
    last_client_serial: Cell<u32>,
    next_object_id: Cell<u64>,
    last_client_object_id: Cell<u64>,
    interface_versions: Cell<InterfaceVersions>,
    source: RefCell<Option<Source>>,
    setup: RefCell<Option<Rc<Handshake>>>,
    connection: RefCell<Option<Rc<Connection>>>,
    pub(crate) seats: RefCell<Vec<Seat>>,
    proto_objects: RefCell<HashMap<u64, ProtoEntry>>,
    unsent_queue: RefCell<VecDeque<Unsent>>,
    recv_buf: RefCell<Vec<u8>>,
    recv_fds: RefCell<VecDeque<OwnedFd>>,
    user_data: RefCell<Option<Rc<dyn Any>>>,
}

/// A client connected to the EIS context (`struct eis_client`).
#[derive(Clone)]
pub struct Client(pub(crate) Rc<ClientInner>);

impl PartialEq for Client {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Logger for Client {
    fn log_msg(&self, priority: LogPriority, args: fmt::Arguments<'_>) {
        if let Some(eis) = self.0.eis.upgrade() {
            eis.log_msg(priority, args);
        }
    }
}

impl Drop for ClientInner {
    fn drop(&mut self) {
        if let Some(source) = self.source.get_mut().take() {
            source.remove();
        }
    }
}

static CLIENT_ID: AtomicU32 = AtomicU32::new(0);

impl Client {
    /// `eis_client_new()`: wraps an accepted connection and starts the handshake.
    pub(crate) fn new(eis: &Rc<EisInner>, fd: OwnedFd) -> Option<Client> {
        let ready = eis.device_ready_flag();
        let versions = InterfaceVersions {
            ei_connection: 1,
            ei_handshake: 1,
            ei_callback: 1,
            ei_pingpong: 1,
            ei_seat: 2,
            ei_device: if ready { 3 } else { 2 },
            ei_pointer: 1,
            ei_pointer_absolute: 1,
            ei_scroll: 1,
            ei_button: 1,
            ei_keyboard: 1,
            ei_text: 1,
            ei_touchscreen: 2,
        };
        let inner = Rc::new(ClientInner {
            eis: Rc::downgrade(eis),
            id: CLIENT_ID.fetch_add(1, Ordering::Relaxed) + 1,
            name: RefCell::new(None),
            is_sender: Cell::new(true),
            state: Cell::new(ClientState::New),
            serial: Cell::new(0),
            last_client_serial: Cell::new(0),
            next_object_id: Cell::new(0),
            last_client_object_id: Cell::new(0),
            interface_versions: Cell::new(versions),
            source: RefCell::new(None),
            setup: RefCell::new(None),
            connection: RefCell::new(None),
            seats: RefCell::new(Vec::new()),
            proto_objects: RefCell::new(HashMap::new()),
            unsent_queue: RefCell::new(VecDeque::new()),
            recv_buf: RefCell::new(Vec::new()),
            recv_fds: RefCell::new(VecDeque::new()),
            user_data: RefCell::new(None),
        });
        let weak = Rc::downgrade(&inner);
        let source = eis
            .sink
            .add_source(fd, move || {
                if let Some(inner) = weak.upgrade() {
                    Client(inner).dispatch();
                }
            })
            .ok()?;
        *inner.source.borrow_mut() = Some(source);
        let client = Client(inner);
        eis.add_client(client.clone());

        let setup = Handshake::new(&client, &versions);
        *client.0.setup.borrow_mut() = Some(setup);
        Some(client)
    }

    /// `eis_client_get_context()`
    pub fn eis(&self) -> Option<Eis> {
        self.0.eis.upgrade().map(Eis::from_inner)
    }

    /// `eis_client_get_name()`: the name the client announced, if any.
    pub fn name(&self) -> Option<String> {
        self.0.name.borrow().clone()
    }

    /// `eis_client_is_sender()`
    pub fn is_sender(&self) -> bool {
        self.0.is_sender.get()
    }

    /// `eis_client_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_client_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    pub(crate) fn id(&self) -> u32 {
        self.0.id
    }

    pub(crate) fn state(&self) -> ClientState {
        self.0.state.get()
    }

    pub(crate) fn set_state(&self, state: ClientState) {
        self.0.state.set(state);
    }

    pub(crate) fn interface_versions(&self) -> InterfaceVersions {
        self.0.interface_versions.get()
    }

    pub(crate) fn connection(&self) -> Option<Rc<Connection>> {
        self.0.connection.borrow().clone()
    }

    pub(crate) fn set_connection(&self, connection: Option<Rc<Connection>>) {
        *self.0.connection.borrow_mut() = connection;
    }

    pub(crate) fn clear_setup(&self) {
        *self.0.setup.borrow_mut() = None;
    }

    /// `eis_client_get_next_serial()`
    pub(crate) fn get_next_serial(&self) -> u32 {
        let serial = self.0.serial.get().wrapping_add(1);
        self.0.serial.set(serial);
        serial
    }

    /// `eis_client_update_client_serial()`
    pub(crate) fn update_client_serial(&self, serial: u32) {
        self.0.last_client_serial.set(serial);
    }

    /// `eis_client_get_new_id()`: the next server-side object id.
    pub(crate) fn get_new_id(&self) -> u64 {
        const MASK: u64 = u64::MAX >> 8;
        const OFFSET: u64 = 0xff00_0000_0000_0000;
        let id = self.0.next_object_id.get();
        self.0.next_object_id.set(id + 1);
        OFFSET | (id & MASK)
    }

    /// `eis_client_update_client_object_id()`: client ids must increase monotonically.
    pub(crate) fn update_client_object_id(&self, id: u64) -> bool {
        if id <= self.0.last_client_object_id.get() {
            return false;
        }
        self.0.last_client_object_id.set(id);
        true
    }

    /// `eis_client_register_object()`
    pub(crate) fn register_object(
        &self,
        object: ProtoObject,
        interface: &'static Interface,
        target: Target,
    ) {
        log_debug!(
            self,
            "object {:#x} registering {} v{}",
            object.id,
            interface.name,
            object.version
        );
        self.0.proto_objects.borrow_mut().insert(
            object.id,
            ProtoEntry {
                object,
                interface,
                target,
            },
        );
    }

    /// `eis_client_unregister_object()`
    pub(crate) fn unregister_object(&self, id: u64) {
        let entry = self.0.proto_objects.borrow_mut().remove(&id);
        if let Some(entry) = entry {
            log_debug!(
                self,
                "object {:#x} deregistering {} v{}",
                id,
                entry.interface.name,
                entry.object.version
            );
        }
    }

    /// `eis_client_setup_done()`
    pub(crate) fn setup_done(
        &self,
        name: Option<String>,
        is_sender: bool,
        versions: InterfaceVersions,
    ) {
        *self.0.setup.borrow_mut() = None; // connection object cleans itself up
        *self.0.name.borrow_mut() = name;
        self.0.is_sender.set(is_sender);
        self.0.interface_versions.set(versions);
        self.0.state.set(ClientState::Connecting);
        // We don't queue the connect event yet because we send an extra ping/pong
        // out, just to make sure that part of the protocol works.
    }

    /// `eis_client_connect()`: accepts the client after [`crate::EventType::ClientConnect`].
    pub fn connect(&self) {
        match self.0.state.get() {
            ClientState::Disconnected => {}
            ClientState::Connecting => self.0.state.set(ClientState::Connected),
            _ => log_bug_client!(self, "connect: client already connected"),
        }
    }

    /// `eis_client_disconnect()`
    pub fn disconnect(&self) {
        self.disconnect_inner(ei_connection::DisconnectReason::DISCONNECTED.0, None);
    }

    /// `eis_client_disconnect_with_reason()`
    pub(crate) fn disconnect_with_reason(&self, reason: u32, explanation: Option<&str>) {
        self.disconnect_inner(reason, explanation);
    }

    /// `client_disconnect()`
    fn disconnect_inner(&self, reason: u32, explanation: Option<&str>) {
        let remove_source = |this: &Client| {
            let source = this.0.source.borrow().clone();
            if let Some(source) = source {
                source.remove();
            }
        };
        match self.0.state.get() {
            // Client already disconnected? don't bother sending an event
            ClientState::Disconnected => return,
            ClientState::RequestedDisconnect => {
                // Drop the seats again (see the disconnect request) because the server may
                // have added seats between the client requesting the disconnect and EIS
                // actually processing that event
                self.drop_seats();
                // DISCONNECTED event is already in the EIS queue.
                // Must not send disconnected to the client.
                self.drop_connection();
                self.0.state.set(ClientState::Disconnected);
                remove_source(self);
            }
            ClientState::Connecting | ClientState::Connected => {
                self.drop_seats();
                if let Some(connection) = self.connection() {
                    connection.remove_pending_callbacks();
                }
                queue_disconnect_event(self);
                if let Some(connection) = self.connection() {
                    let _ = ei_connection::event_disconnected(
                        self,
                        connection.proto,
                        self.0.last_client_serial.get(),
                        reason,
                        explanation,
                    );
                }
                self.drop_connection();
                self.0.state.set(ClientState::Disconnected);
                remove_source(self);
            }
            ClientState::New => {
                self.0.state.set(ClientState::Disconnected);
                remove_source(self);
            }
        }
        // eis_client_unref(client): the context no longer holds the client
        if let Some(eis) = self.0.eis.upgrade() {
            eis.clients.borrow_mut().retain(|c| c != self);
        }
        // Drop what is left of the object registry: handshake, callbacks, ...
        self.0.proto_objects.borrow_mut().clear();
        *self.0.setup.borrow_mut() = None;
    }

    fn drop_connection(&self) {
        let connection = self.0.connection.borrow_mut().take();
        if let Some(connection) = connection {
            self.unregister_object(connection.proto.id);
        }
    }

    /// `client_drop_seats()`
    pub(crate) fn drop_seats(&self) {
        let seats: Vec<Seat> = self.0.seats.borrow().clone();
        for s in seats {
            s.drop_seat();
        }
    }

    /// `eis_client_add_seat()`
    pub(crate) fn add_seat(&self, seat: &Seat) {
        self.0.seats.borrow_mut().push(seat.clone());
        // client_send_seat_added(): the client didn't announce ei_seat
        if self.0.interface_versions.get().ei_seat == 0 {
            return;
        }
        if let Some(connection) = self.connection() {
            let _ = ei_connection::event_seat(
                self,
                connection.proto,
                seat.proto().id,
                seat.proto().version,
            );
        }
    }

    /// `eis_client_send_message()`
    pub(crate) fn send_message(
        &self,
        obj: ProtoObject,
        interface: &'static Interface,
        opcode: u32,
        args: &[Arg<'_>],
    ) -> Result<(), Errno> {
        log_debug!(
            self,
            "object {:#x} sending ({}@v{}:{}({})) with {} args",
            obj.id,
            interface.name,
            interface.version,
            interface.events[opcode as usize].name,
            opcode,
            args.len()
        );

        let buf = match marshal_message(obj.id, opcode, args) {
            Ok(buf) => buf,
            Err(e) => {
                log_warn!(self, "failed to marshal message: {}", e.explanation);
                return Err(Errno::BADMSG);
            }
        };

        let source = self.0.source.borrow().clone();
        let mut rc = Err(Errno::PIPE);
        if let Some(source) = &source
            && source.raw_fd().is_some()
        {
            rc = self.unsent_flush();
            if rc.is_ok() {
                rc = self.send_buf(source, buf);
            } else {
                // The queue is not empty, keep the order
                self.queue_unsent(source, buf.data, buf.fds);
                rc = Err(Errno::AGAIN);
            }
            if rc == Err(Errno::AGAIN) {
                rc = Ok(());
            } else if let Err(e) = rc {
                if e == Errno::PIPE {
                    log_debug!(self, "failed to send message: {}", e);
                } else {
                    log_warn!(self, "failed to send message: {}", e);
                }
                source.remove();
            }
        }
        rc
    }

    /// Sends one message, queueing whatever the socket did not take.
    fn send_buf(&self, source: &Source, buf: Iobuf) -> Result<(), Errno> {
        let Iobuf { data, fds } = buf;
        let sent = source
            .with_fd(|fd| send_with_fds(fd, &data, &fds))
            .unwrap_or(Err(Errno::PIPE));
        match sent {
            Ok(n) if n == data.len() => Ok(()),
            // PORT: libeis drops the unsent tail of a partial write; the tail is queued here.
            Ok(n) => {
                self.queue_unsent(source, data[n..].to_vec(), Vec::new());
                Ok(())
            }
            Err(Errno::AGAIN) => {
                self.queue_unsent(source, data, fds);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// `eis_client_queue_unsent()`
    fn queue_unsent(&self, source: &Source, data: Vec<u8>, fds: Vec<OwnedFd>) {
        if self.0.unsent_queue.borrow().is_empty() {
            source.enable_write(true);
        }
        self.0
            .unsent_queue
            .borrow_mut()
            .push_back(Unsent { data, fds });
    }

    /// `eis_client_unsent_flush()`
    fn unsent_flush(&self) -> Result<(), Errno> {
        if self.0.unsent_queue.borrow().is_empty() {
            return Ok(());
        }
        let Some(source) = self.0.source.borrow().clone() else {
            return Err(Errno::PIPE);
        };
        loop {
            let front = self.0.unsent_queue.borrow_mut().pop_front();
            let Some(unsent) = front else { break };
            let sent = source
                .with_fd(|fd| send_with_fds(fd, &unsent.data, &unsent.fds))
                .unwrap_or(Err(Errno::PIPE));
            match sent {
                Ok(n) if n == unsent.data.len() => {}
                Ok(n) => {
                    self.0.unsent_queue.borrow_mut().push_front(Unsent {
                        data: unsent.data[n..].to_vec(),
                        fds: Vec::new(),
                    });
                    return Err(Errno::AGAIN);
                }
                Err(e) => {
                    self.0.unsent_queue.borrow_mut().push_front(unsent);
                    return Err(e);
                }
            }
        }
        source.enable_write(false);
        Ok(())
    }

    /// `eis_backend_socket_get_client_pid()`
    pub fn socket_pid(&self) -> Result<i32, Errno> {
        let source = self.0.source.borrow().clone().ok_or(Errno::PIPE)?;
        source
            .with_fd(|fd| {
                rustix::net::sockopt::socket_peercred(fd)
                    .map(|cred| cred.pid.as_raw_nonzero().get())
            })
            .unwrap_or(Err(Errno::PIPE))
    }

    /// `eis_client_new_seat()`: the seat is owned by the caller until [`Seat::add`] is called.
    pub fn new_seat(&self, name: &str) -> Seat {
        Seat::new(self, name)
    }

    /// `eis_client_get_interface()` + `lookup_object()`: finds the object a message is for.
    fn lookup_object(&self, id: u64) -> Option<ProtoEntry> {
        let entry = self.0.proto_objects.borrow().get(&id).cloned();
        if entry.is_none() {
            log_debug!(self, "Failed to find object {:#x}", id);
            if let Some(connection) = self.connection() {
                let _ = ei_connection::event_invalid_object(
                    self,
                    connection.proto,
                    self.0.last_client_serial.get(),
                    id,
                );
            }
        }
        entry
    }

    /// `client_dispatch()`: the dispatch function of the client's source.
    fn dispatch(&self) {
        let _keep = self.clone();
        let old_state = self.0.state.get();

        // Flush any pending writes, if we have them
        match self.unsent_flush() {
            Err(e) if e != Errno::AGAIN => {
                log_warn!(self, "Error flushing unsent queue: {}", e);
                self.disconnect();
            }
            _ => {
                if let Err(result) = self.brei_dispatch() {
                    if old_state != ClientState::RequestedDisconnect
                        || result.reason != ei_connection::DisconnectReason::TRANSPORT.0
                    {
                        log_warn!(self, "Client error: {}", result.explanation);
                    }
                    self.drain_fd();
                    self.disconnect_with_reason(result.reason, Some(&result.explanation));
                }
            }
        }

        let states = [
            "NEW",
            "CONNECTING",
            "CONNECTED",
            "REQUESTED_DISCONNECT",
            "DISCONNECTED",
        ];
        if old_state != self.0.state.get() {
            log_debug!(
                self,
                "Client dispatch: {} -> {}",
                states[old_state as usize],
                states[self.0.state.get() as usize]
            );
        }
    }

    /// `brei_drain_fd()`
    fn drain_fd(&self) {
        let Some(source) = self.0.source.borrow().clone() else {
            return;
        };
        let mut buf = [0u8; 1024];
        let mut fds = VecDeque::new();
        while let Some(Ok(n)) = source.with_fd(|fd| read_with_fds(fd, &mut buf, &mut fds)) {
            if n == 0 {
                break;
            }
        }
        self.0.recv_buf.borrow_mut().clear();
        self.0.recv_fds.borrow_mut().clear();
    }

    /// `brei_dispatch()`: reads from the socket and dispatches all complete messages.
    fn brei_dispatch(&self) -> Result<(), BreiResult> {
        let transport = ei_connection::DisconnectReason::TRANSPORT.0;
        let protocol = ei_connection::DisconnectReason::PROTOCOL.0;
        let Some(source) = self.0.source.borrow().clone() else {
            return Ok(());
        };

        // iobuf_recv_from_fd(): read until a short read
        let mut nread = 0usize;
        let mut last;
        loop {
            let mut chunk = [0u8; 1024];
            let rc = {
                let mut fds = self.0.recv_fds.borrow_mut();
                source
                    .with_fd(|fd| read_with_fds(fd, &mut chunk, &mut fds))
                    .unwrap_or(Err(Errno::PIPE))
            };
            last = rc;
            match rc {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    self.0.recv_buf.borrow_mut().extend_from_slice(&chunk[..n]);
                    nread += n;
                    if n != chunk.len() {
                        break;
                    }
                }
            }
        }
        if nread == 0 {
            match last {
                Err(Errno::AGAIN) => return Ok(()),
                Ok(0) => return Err(BreiResult::new(transport, "socket disconnected")),
                Err(e) => return Err(BreiResult::new(transport, format!("error: {e}"))),
                Ok(_) => {}
            }
        }

        loop {
            // Take one complete message out of the receive buffer.
            let (header, body) = {
                let mut buf = self.0.recv_buf.borrow_mut();
                if buf.len() < HEADER_SIZE {
                    break;
                }
                let sender_id = u64::from_ne_bytes(buf[0..8].try_into().unwrap());
                let msglen = u32::from_ne_bytes(buf[8..12].try_into().unwrap());
                let opcode = u32::from_ne_bytes(buf[12..16].try_into().unwrap());
                if (msglen as usize) < HEADER_SIZE || msglen > MAX_MSGLEN {
                    let err = BreiResult::new(protocol, format!("invalid message length {msglen}"));
                    log_error!(self, "{}", err.explanation);
                    return Err(err);
                }
                if buf.len() < msglen as usize {
                    break; // wait for the rest of the message
                }
                let body: Vec<u8> = buf[HEADER_SIZE..msglen as usize].to_vec();
                buf.drain(..msglen as usize);
                ((sender_id, opcode), body)
            };
            let (object_id, opcode) = header;

            // Find the object, it is stored in the eis client
            let Some(entry) = self.lookup_object(object_id) else {
                continue;
            };

            // We know the object's interface, now find the request we need to parse
            let interface = entry.interface;
            if opcode as usize >= interface.requests.len() {
                let err = BreiResult::new(
                    protocol,
                    format!(
                        "opcode {opcode} exceeds interface {} method count {}",
                        interface.name,
                        interface.requests.len()
                    ),
                );
                log_error!(self, "{}", err.explanation);
                return Err(err);
            }

            // Demarshal the protocol into a set of arguments
            let message = &interface.requests[opcode as usize];
            let mut args = {
                let mut fds = self.0.recv_fds.borrow_mut();
                demarshal(message.signature, &body, &mut fds)
            }
            .inspect_err(|e| log_error!(self, "{}", e.explanation))?;

            log_debug!(
                self,
                "object {:#x} dispatching {}.{}()",
                object_id,
                interface.name,
                message.name
            );

            // Success! Let's pass this on to the object to process
            let result = self.dispatch_request(&entry, opcode, &mut args);
            if let Err(e) = result {
                log_error!(self, "{}", e.explanation);
                return Err(e);
            }
        }
        Ok(())
    }

    /// The generated `*_dispatcher` functions: version check, then the typed handler.
    fn dispatch_request(
        &self,
        entry: &ProtoEntry,
        opcode: u32,
        args: &mut [crate::brei_shared::Value],
    ) -> HandlerResult {
        // A client in a state without handlers (see `Connection`) is ignored by the handlers.
        let message = &entry.interface.requests[opcode as usize];
        if entry.object.version < message.since {
            return Err(BreiResult::new(
                ei_connection::DisconnectReason::ERROR.0,
                format!("Opcode {opcode} not supported in this interface version"),
            ));
        }
        let Some(request) = ei_proto::decode_request(entry.interface.index, opcode, args) else {
            return Err(BreiResult::new(
                ei_connection::DisconnectReason::ERROR.0,
                format!("Opcode {opcode} not supported in this interface version"),
            ));
        };
        use ei_proto::Request as R;
        match (&entry.target, request) {
            (Target::Handshake(h), R::Handshake(r)) => {
                crate::libeis_handshake::handle_request(self, h, r)
            }
            (Target::Connection(c), R::Connection(r)) => {
                crate::libeis_connection::handle_request(self, c, r)
            }
            (Target::Pingpong(p), R::Pingpong(r)) => {
                crate::libeis_pingpong::handle_request(self, p, r)
            }
            (Target::Seat(s), R::Seat(r)) => crate::libeis_seat::handle_request(s, r),
            (Target::Device(d), R::Device(r)) => crate::libeis_device::handle_device_request(d, r),
            (Target::Pointer(d), R::Pointer(r)) => {
                crate::libeis_device::handle_pointer_request(d, r)
            }
            (Target::PointerAbsolute(d), R::PointerAbsolute(r)) => {
                crate::libeis_device::handle_pointer_absolute_request(d, r)
            }
            (Target::Scroll(d), R::Scroll(r)) => crate::libeis_device::handle_scroll_request(d, r),
            (Target::Button(d), R::Button(r)) => crate::libeis_device::handle_button_request(d, r),
            (Target::Keyboard(d), R::Keyboard(r)) => {
                crate::libeis_device::handle_keyboard_request(d, r)
            }
            (Target::Touchscreen(d), R::Touchscreen(r)) => {
                crate::libeis_device::handle_touchscreen_request(d, r)
            }
            (Target::Text(d), R::Text(r)) => crate::libeis_device::handle_text_request(d, r),
            // ei_callback has no requests.
            _ => Err(BreiResult::new(
                ei_connection::DisconnectReason::ERROR.0,
                format!("Opcode {opcode} not supported in this interface version"),
            )),
        }
    }
}
