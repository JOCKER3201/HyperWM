// A minimal libei-style client over a socketpair, standing in for libei's `eierpecken.c` test
// harness (libei 1.6.0, MIT, see LICENSES/libei-MIT.txt). It speaks the `ei` wire protocol by
// hand: object ids, messages and descriptor passing, with no code shared with the server.
//
// Not every test uses every helper.
#![allow(dead_code)]

use hyperwm_eis::ei_proto::{
    self, INTERFACES, ei_connection, ei_device, ei_handshake, ei_pingpong, ei_seat,
};
use hyperwm_eis::{DeviceCapability, Eis, Event, EventType};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use std::collections::{HashMap, VecDeque};
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};

pub const ALL_CAPS: [DeviceCapability; 6] = [
    DeviceCapability::Pointer,
    DeviceCapability::PointerAbsolute,
    DeviceCapability::Keyboard,
    DeviceCapability::Touch,
    DeviceCapability::Button,
    DeviceCapability::Scroll,
];

/// Builds the arguments of a request.
#[derive(Default)]
pub struct Body {
    pub data: Vec<u8>,
    pub fds: Vec<OwnedFd>,
}

impl Body {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn u32(mut self, v: u32) -> Self {
        self.data.extend_from_slice(&v.to_ne_bytes());
        self
    }
    pub fn i32(mut self, v: i32) -> Self {
        self.data.extend_from_slice(&v.to_ne_bytes());
        self
    }
    pub fn u64(mut self, v: u64) -> Self {
        self.data.extend_from_slice(&v.to_ne_bytes());
        self
    }
    pub fn f32(mut self, v: f32) -> Self {
        self.data.extend_from_slice(&v.to_ne_bytes());
        self
    }
    pub fn str(mut self, s: &str) -> Self {
        let len = s.len() as u32 + 1;
        self.data.extend_from_slice(&len.to_ne_bytes());
        self.data.extend_from_slice(s.as_bytes());
        self.data.push(0);
        let pad = (4 - len % 4) % 4;
        self.data.extend(std::iter::repeat_n(0u8, pad as usize));
        self
    }
}

/// Reads the arguments of an event.
pub struct Reader<'a> {
    body: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    pub fn u32(&mut self) -> u32 {
        let v = u32::from_ne_bytes(self.body[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        v
    }
    pub fn u64(&mut self) -> u64 {
        let v = u64::from_ne_bytes(self.body[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        v
    }
    pub fn i32(&mut self) -> i32 {
        self.u32() as i32
    }
    pub fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }
    /// A string; `None` for the zero-length NULL string.
    pub fn str(&mut self) -> Option<String> {
        let len = self.u32() as usize;
        if len == 0 {
            return None;
        }
        let s = String::from_utf8(self.body[self.pos..self.pos + len - 1].to_vec()).unwrap();
        self.pos += len.div_ceil(4) * 4;
        Some(s)
    }
}

/// One event received from the server.
#[derive(Debug, Clone)]
pub struct Ev {
    pub object: u64,
    pub interface: &'static str,
    pub name: &'static str,
    pub body: Vec<u8>,
}

impl Ev {
    pub fn reader(&self) -> Reader<'_> {
        Reader {
            body: &self.body,
            pos: 0,
        }
    }
}

pub struct Ei {
    sock: Option<OwnedFd>,
    buf: Vec<u8>,
    fds: VecDeque<OwnedFd>,
    queue: VecDeque<Ev>,
    next_id: u64,
    /// Object id to interface name.
    objects: HashMap<u64, &'static str>,
    pub connection_id: u64,
    pub auto_pong: bool,
    /// Log of the events consumed by `auto_pong` handling, newest last.
    pub pings: Vec<u64>,
    pub closed: bool,
    /// The id of the latest object announced per interface name (devices and their capabilities).
    pub iface_ids: HashMap<&'static str, u64>,
}

fn interface_by_name(name: &str) -> Option<&'static hyperwm_eis::Interface> {
    INTERFACES.iter().copied().find(|i| i.name == name)
}

impl Ei {
    pub fn new(sock: OwnedFd) -> Ei {
        let mut objects = HashMap::new();
        objects.insert(0, "ei_handshake");
        Ei {
            sock: Some(sock),
            buf: Vec::new(),
            fds: VecDeque::new(),
            queue: VecDeque::new(),
            next_id: 1,
            objects,
            connection_id: 0,
            auto_pong: true,
            pings: Vec::new(),
            closed: false,
            iface_ids: HashMap::new(),
        }
    }

    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Sends one request.
    pub fn send(&self, object: u64, opcode: u32, body: Body) {
        let msglen = (16 + body.data.len()) as u32;
        let mut data = Vec::with_capacity(msglen as usize);
        data.extend_from_slice(&object.to_ne_bytes());
        data.extend_from_slice(&msglen.to_ne_bytes());
        data.extend_from_slice(&opcode.to_ne_bytes());
        data.extend_from_slice(&body.data);
        self.send_raw(&data, &body.fds);
    }

    pub fn send_raw(&self, data: &[u8], fds: &[OwnedFd]) {
        self.try_send_raw(data, fds).expect("client send");
    }

    pub fn try_send_raw(&self, data: &[u8], fds: &[OwnedFd]) -> Result<(), rustix::io::Errno> {
        let borrowed: Vec<_> = fds.iter().map(|f| f.as_fd()).collect();
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !borrowed.is_empty() {
            control.push(SendAncillaryMessage::ScmRights(&borrowed));
        }
        let sock = self.sock.as_ref().ok_or(rustix::io::Errno::BADF)?;
        let n = sendmsg(
            sock,
            &[IoSlice::new(data)],
            &mut control,
            SendFlags::NOSIGNAL,
        )?;
        assert_eq!(n, data.len());
        Ok(())
    }

    /// Reads everything available from the socket and parses it into events.
    /// Returns whether anything arrived.
    pub fn read_all(&mut self) -> bool {
        let mut progress = false;
        let Some(sock) = self.sock.as_ref() else {
            return false;
        };
        let mut received: Vec<(Vec<u8>, Vec<OwnedFd>)> = Vec::new();
        let mut eof = false;
        loop {
            let mut chunk = [0u8; 4096];
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(8))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            match recvmsg(
                sock,
                &mut [IoSliceMut::new(&mut chunk)],
                &mut control,
                RecvFlags::DONTWAIT,
            ) {
                Ok(r) if r.bytes == 0 => {
                    eof = true;
                    break;
                }
                Ok(r) => {
                    let mut fds = Vec::new();
                    for msg in control.drain() {
                        if let RecvAncillaryMessage::ScmRights(f) = msg {
                            fds.extend(f);
                        }
                    }
                    received.push((chunk[..r.bytes].to_vec(), fds));
                    progress = true;
                }
                Err(rustix::io::Errno::AGAIN) => break,
                Err(e) => panic!("client recv: {e}"),
            }
        }
        self.closed |= eof;
        for (data, fds) in received {
            self.buf.extend_from_slice(&data);
            self.fds.extend(fds);
        }
        while self.buf.len() >= 16 {
            let msglen = u32::from_ne_bytes(self.buf[8..12].try_into().unwrap()) as usize;
            if self.buf.len() < msglen {
                break;
            }
            let object = u64::from_ne_bytes(self.buf[0..8].try_into().unwrap());
            let opcode = u32::from_ne_bytes(self.buf[12..16].try_into().unwrap());
            let body = self.buf[16..msglen].to_vec();
            self.buf.drain(..msglen);
            self.handle_message(object, opcode, body);
        }
        progress
    }

    fn handle_message(&mut self, object: u64, opcode: u32, body: Vec<u8>) {
        let iface_name = *self
            .objects
            .get(&object)
            .unwrap_or_else(|| panic!("event for unknown object {object:#x}"));
        let iface = interface_by_name(iface_name).unwrap();
        let ev = Ev {
            object,
            interface: iface.name,
            name: iface.events[opcode as usize].name,
            body,
        };
        let mut r = ev.reader();
        match (ev.interface, ev.name) {
            ("ei_handshake", "connection") => {
                let _serial = r.u32();
                self.connection_id = r.u64();
                self.objects.insert(self.connection_id, "ei_connection");
            }
            ("ei_connection", "seat") => {
                self.objects.insert(r.u64(), "ei_seat");
            }
            ("ei_seat", "device") => {
                let id = r.u64();
                self.objects.insert(id, "ei_device");
                self.iface_ids.insert("ei_device", id);
            }
            ("ei_device", "interface") => {
                let id = r.u64();
                let name = r.str().unwrap();
                let iface =
                    interface_by_name(&name).unwrap_or_else(|| panic!("unknown interface {name}"));
                self.objects.insert(id, iface.name);
                self.iface_ids.insert(iface.name, id);
            }
            ("ei_connection", "ping") if self.auto_pong => {
                let id = r.u64();
                self.pings.push(id);
                self.objects.insert(id, "ei_pingpong");
                let mut msg = Vec::new();
                msg.extend_from_slice(&id.to_ne_bytes());
                msg.extend_from_slice(&24u32.to_ne_bytes());
                msg.extend_from_slice(&ei_pingpong::request::DONE.to_ne_bytes());
                msg.extend_from_slice(&0u64.to_ne_bytes());
                // The server may be gone already (disconnect tests), that is fine.
                let _ = self.try_send_raw(&msg, &[]);
                self.objects.remove(&id);
                return;
            }
            ("ei_connection", "ping") => {
                self.objects.insert(r.u64(), "ei_pingpong");
            }
            _ => {}
        }
        self.queue.push_back(ev);
    }

    pub fn next_event(&mut self, interface: &str, name: &str) -> Ev {
        self.read_all();
        let ev = self
            .queue
            .pop_front()
            .unwrap_or_else(|| panic!("expected {interface}.{name}, got no event"));
        assert_eq!(
            (ev.interface, ev.name),
            (
                interface_by_name(interface).unwrap().name,
                name_static(name)
            ),
            "unexpected event"
        );
        ev
    }

    pub fn peek_event(&mut self) -> Option<Ev> {
        self.read_all();
        self.queue.front().cloned()
    }

    pub fn assert_no_events(&mut self) {
        self.read_all();
        if let Some(ev) = self.queue.front() {
            panic!("unexpected event {}.{}", ev.interface, ev.name);
        }
    }

    /// Drops events until the next one matching, which is returned.
    pub fn skip_to(&mut self, interface: &str, name: &str) -> Ev {
        self.read_all();
        while let Some(ev) = self.queue.pop_front() {
            if ev.interface == interface && ev.name == name {
                return ev;
            }
        }
        panic!("no {interface}.{name} event");
    }

    pub fn drain_events(&mut self) -> Vec<Ev> {
        self.read_all();
        self.queue.drain(..).collect()
    }

    /// Closes the client end of the socket.
    pub fn close_socket(&mut self) {
        self.sock = None;
    }

    pub fn take_fd(&mut self) -> OwnedFd {
        self.read_all();
        self.fds.pop_front().expect("no fd received")
    }

    /// Runs the client side of the handshake until the server sent `connection`.
    pub fn handshake(
        &mut self,
        eis: &Eis,
        sender: bool,
        name: Option<&str>,
        versions: &[(&str, u32)],
    ) {
        self.read_all();
        let ev = self.next_event("ei_handshake", "handshake_version");
        let server_version = ev.reader().u32();
        self.send(
            0,
            ei_handshake::request::HANDSHAKE_VERSION,
            Body::new().u32(server_version),
        );
        self.send(
            0,
            ei_handshake::request::CONTEXT_TYPE,
            Body::new().u32(if sender {
                ei_handshake::ContextType::SENDER.0
            } else {
                ei_handshake::ContextType::RECEIVER.0
            }),
        );
        if let Some(name) = name {
            self.send(0, ei_handshake::request::NAME, Body::new().str(name));
        }
        for (iface, version) in versions {
            self.send(
                0,
                ei_handshake::request::INTERFACE_VERSION,
                Body::new().str(iface).u32(*version),
            );
        }
        self.send(0, ei_handshake::request::FINISH, Body::new());
        eis.dispatch();
        self.read_all();
        // The handshake events (interface versions, connection) are not interesting to the tests.
        self.queue.retain(|e| e.interface != "ei_handshake");
    }

    pub fn seat_bind(&self, seat: u64, caps: &[DeviceCapability]) {
        let mut mask = 0u64;
        for c in caps {
            mask |= 1u64 << cap_index(*c);
        }
        self.send(seat, ei_seat::request::BIND, Body::new().u64(mask));
    }

    pub fn sync(&mut self) -> u64 {
        let id = self.new_id();
        self.objects.insert(id, "ei_callback");
        self.send(
            self.connection_id,
            ei_connection::request::SYNC,
            Body::new().u64(id).u32(1),
        );
        id
    }

    pub fn start_emulating(&self, device: u64, last_serial: u32, sequence: u32) {
        self.send(
            device,
            ei_device::request::START_EMULATING,
            Body::new().u32(last_serial).u32(sequence),
        );
    }

    pub fn stop_emulating(&self, device: u64, last_serial: u32) {
        self.send(
            device,
            ei_device::request::STOP_EMULATING,
            Body::new().u32(last_serial),
        );
    }

    pub fn frame(&self, device: u64, last_serial: u32, time: u64) {
        self.send(
            device,
            ei_device::request::FRAME,
            Body::new().u32(last_serial).u64(time),
        );
    }

    pub fn disconnect(&self) {
        self.send(
            self.connection_id,
            ei_connection::request::DISCONNECT,
            Body::new(),
        );
    }
}

fn name_static(name: &str) -> &'static str {
    for i in INTERFACES {
        for m in i.events {
            if m.name == name {
                return m.name;
            }
        }
    }
    panic!("no event named {name}")
}

pub fn cap_index(cap: DeviceCapability) -> usize {
    match cap {
        DeviceCapability::Pointer => ei_proto::ei_pointer::INDEX,
        DeviceCapability::PointerAbsolute => ei_proto::ei_pointer_absolute::INDEX,
        DeviceCapability::Keyboard => ei_proto::ei_keyboard::INDEX,
        DeviceCapability::Touch => ei_proto::ei_touchscreen::INDEX,
        DeviceCapability::Button => ei_proto::ei_button::INDEX,
        DeviceCapability::Scroll => ei_proto::ei_scroll::INDEX,
        DeviceCapability::Text => ei_proto::ei_text::INDEX,
    }
}

/// The server and one client connected over a socketpair (`struct peck`).
pub struct Peck {
    pub eis: Eis,
    pub ei: Ei,
}

pub const FULL_VERSIONS: [(&str, u32); 12] = [
    ("ei_connection", 1),
    ("ei_callback", 1),
    ("ei_pingpong", 1),
    ("ei_seat", 2),
    ("ei_device", 3),
    ("ei_pointer", 1),
    ("ei_pointer_absolute", 1),
    ("ei_scroll", 1),
    ("ei_button", 1),
    ("ei_keyboard", 1),
    ("ei_touchscreen", 2),
    ("ei_text", 1),
];

pub fn new_eis() -> Eis {
    let eis = Eis::new().unwrap();
    // Keep the test output readable.
    eis.log_set_handler(Some(std::rc::Rc::new(|_, _| {})));
    eis
}

impl Peck {
    pub fn new(sender: bool) -> Peck {
        Self::with_flags(sender, false)
    }

    pub fn with_flags(sender: bool, device_ready: bool) -> Peck {
        let eis = new_eis();
        if device_ready {
            eis.set_flag(hyperwm_eis::EisFlag::DeviceReady).unwrap();
        }
        eis.setup_backend_fd().unwrap();
        let fd = eis.backend_fd_add_client().unwrap();
        let mut ei = Ei::new(fd);
        ei.handshake(
            &eis,
            sender,
            Some("eierpecken test context"),
            &FULL_VERSIONS,
        );
        let mut peck = Peck { eis, ei };
        peck.settle();
        peck
    }

    /// `peck_dispatch_until_stable()`
    pub fn settle(&mut self) {
        for _ in 0..50 {
            self.eis.dispatch();
            let progress = self.ei.read_all();
            if !progress {
                // one more round to catch what the client reaction triggers
                self.eis.dispatch();
                if !self.ei.read_all() {
                    return;
                }
            }
        }
        panic!("peck did not settle");
    }

    /// `peck_eis_next_event()`
    pub fn next_eis_event(&self, type_: EventType) -> Event {
        let e = self
            .eis
            .get_event()
            .unwrap_or_else(|| panic!("expected {type_:?}, got no event"));
        assert_eq!(e.event_type(), type_, "unexpected eis event");
        e
    }

    pub fn assert_no_eis_events(&self) {
        if let Some(e) = self.eis.peek_event() {
            panic!("unexpected eis event {:?}", e.event_type());
        }
    }

    /// Accepts the client and creates the default seat with all capabilities.
    pub fn accept_with_default_seat(&mut self) -> hyperwm_eis::Seat {
        let e = self.next_eis_event(EventType::ClientConnect);
        let client = e.client();
        client.connect();
        let seat = client.new_seat("default");
        for c in ALL_CAPS {
            seat.configure_capability(c);
        }
        seat.add();
        self.settle();
        seat
    }

    /// Binds all capabilities on the seat announced to the client; returns the seat's object id.
    pub fn client_bind_all(&mut self) -> u64 {
        let ev = self.ei.next_event("ei_connection", "seat");
        let seat = ev.reader().u64();
        self.ei.seat_bind(seat, &ALL_CAPS);
        self.settle();
        seat
    }
}

/// A pointer device (pointer, button, scroll) as libeis users typically add it.
pub fn add_pointer(seat: &hyperwm_eis::Seat) -> hyperwm_eis::Device {
    let d = seat.new_device();
    d.configure_name("default pointer");
    d.configure_capability(DeviceCapability::Pointer);
    d.configure_capability(DeviceCapability::Button);
    d.configure_capability(DeviceCapability::Scroll);
    d.add();
    d
}

pub fn add_keyboard(seat: &hyperwm_eis::Seat) -> hyperwm_eis::Device {
    let d = seat.new_device();
    d.configure_name("default keyboard");
    d.configure_capability(DeviceCapability::Keyboard);
    d.add();
    d
}
