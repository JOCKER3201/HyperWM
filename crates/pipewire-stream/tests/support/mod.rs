//! HyperWM: a fake PipeWire daemon for the
//! stream's tests. It plays the daemon's end of a `socketpair` with
//! hypertk-pipewire's `Connection` (framing and fds) and writes the
//! messages PipeWire 1.6.12's protocol-native and module-client-node
//! marshal (`protocol-native.c`, `module-client-node/protocol-native.c`),
//! built here from those layouts, not with the crate under test. Shared
//! memory (activations, IO areas, buffer metadata) is memfds the test reads
//! and writes with `pread`/`pwrite`.

#![allow(dead_code, reason = "each test uses a part of the support")]

use std::collections::VecDeque;
use std::fs::File;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use hypertk_core::EventLoop;
use hypertk_pipewire::connection::{Connection, Message};
use hypertk_pipewire::{Pod, PodBuilder, Properties};

/// How long a test waits for anything.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// `SPA_ID_INVALID`.
pub const ID_INVALID: u32 = u32::MAX;

/// A message the client sent.
#[derive(Debug)]
pub struct Msg {
    pub id: u32,
    pub opcode: u8,
    pub body: Vec<u8>,
    pub fds: Vec<OwnedFd>,
}

impl Msg {
    /// The arguments' `Struct`.
    pub fn args(&self) -> Vec<Pod> {
        let (pod, _) = Pod::parse(&self.body).expect("a message body parses");
        match pod {
            Pod::Struct(fields) => fields,
            other => panic!("message body is not a struct: {other:?}"),
        }
    }
}

/// The daemon's end of the connection.
pub struct Daemon {
    conn: Connection,
    seq: u32,
    inbox: VecDeque<Msg>,
    closed: bool,
}

impl Daemon {
    /// A connected pair: the daemon and the client's socket.
    pub fn pair() -> (Daemon, OwnedFd) {
        let (ours, theirs) = rustix::net::socketpair(
            rustix::net::AddressFamily::UNIX,
            rustix::net::SocketType::STREAM,
            rustix::net::SocketFlags::CLOEXEC,
            None,
        )
        .expect("socketpair");
        (
            Daemon {
                conn: Connection::new(ours).expect("daemon connection"),
                seq: 0,
                inbox: VecDeque::new(),
                closed: false,
            },
            theirs,
        )
    }

    /// Sends an event of object `id`.
    pub fn send(&mut self, id: u32, opcode: u8, body: Vec<u8>, fds: Vec<OwnedFd>) {
        let seq = self.seq;
        self.seq += 1;
        self.conn
            .send(Message {
                id,
                opcode,
                seq,
                body,
                fds,
            })
            .expect("daemon send");
        while !self.conn.flush().expect("daemon flush") {}
    }

    /// Reads what arrived.
    pub fn poll(&mut self) {
        if self.closed {
            return;
        }
        match self.conn.receive() {
            Ok(messages) => {
                for m in messages {
                    self.inbox.push_back(Msg {
                        id: m.id,
                        opcode: m.opcode,
                        body: m.body,
                        fds: m.fds,
                    });
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => self.closed = true,
            Err(error) => panic!("daemon receive: {error}"),
        }
    }

    /// Runs the loop and reads until a message of `id` with `opcode`
    /// arrives; earlier other messages stay queued.
    pub fn expect(&mut self, event_loop: &EventLoop, id: u32, opcode: u8) -> Msg {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(index) = self
                .inbox
                .iter()
                .position(|m| m.id == id && m.opcode == opcode)
            {
                return self.inbox.remove(index).unwrap();
            }
            assert!(
                Instant::now() < deadline,
                "no message {id}:{opcode} (queued: {:?})",
                self.inbox
                    .iter()
                    .map(|m| (m.id, m.opcode))
                    .collect::<Vec<_>>()
            );
            event_loop
                .dispatch(Some(Duration::from_millis(5)))
                .expect("dispatch");
            self.poll();
        }
    }

    /// Runs the loop for a while and returns every message that arrived.
    pub fn settle(&mut self, event_loop: &EventLoop) -> Vec<Msg> {
        for _ in 0..10 {
            event_loop
                .dispatch(Some(Duration::from_millis(2)))
                .expect("dispatch");
            self.poll();
        }
        self.inbox.drain(..).collect()
    }

    /// Whether the client closed its end.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Drops queued messages.
    pub fn clear(&mut self) {
        self.inbox.clear();
    }

    /// Closes the daemon's end.
    pub fn close(self) {
        drop(self.conn);
    }
}

/// Runs the loop until `done` holds.
pub fn run_until(event_loop: &EventLoop, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        event_loop
            .dispatch(Some(Duration::from_millis(5)))
            .expect("dispatch");
    }
}

/// A message body: a `Struct` of what `build` writes.
pub fn body(build: impl FnOnce(&mut PodBuilder)) -> Vec<u8> {
    let mut b = PodBuilder::new();
    let frame = b.push_struct();
    build(&mut b);
    b.pop(frame);
    b.finish()
}

/// `push_dict`.
pub fn dict(b: &mut PodBuilder, pairs: &[(&str, &str)]) {
    let frame = b.push_struct();
    b.int(pairs.len() as i32);
    for (key, value) in pairs {
        b.string(Some(key));
        b.string(Some(value));
    }
    b.pop(frame);
}

/// Parses `parse_dict` fields out of a `Struct` POD.
pub fn parse_dict(pod: &Pod) -> Properties {
    let fields = pod.as_struct().expect("dict struct");
    let count = fields[0].as_i32().unwrap() as usize;
    let mut props = Properties::new();
    for index in 0..count {
        props.insert(
            fields[1 + 2 * index].as_str().unwrap(),
            fields[2 + 2 * index].as_str().unwrap(),
        );
    }
    props
}

/// A memfd shared with the client.
pub struct Mem {
    pub fd: OwnedFd,
    file: File,
}

impl Mem {
    /// A zeroed memfd of `size` bytes.
    pub fn new(size: u64) -> Mem {
        let fd = rustix::fs::memfd_create("fake-daemon", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        rustix::fs::ftruncate(&fd, size).expect("ftruncate");
        let file = File::from(fd.try_clone().unwrap());
        Mem { fd, file }
    }

    /// A duplicate to send.
    pub fn dup(&self) -> OwnedFd {
        self.fd.try_clone().unwrap()
    }

    pub fn read_u32(&self, offset: u64) -> u32 {
        let mut bytes = [0u8; 4];
        self.file.read_exact_at(&mut bytes, offset).unwrap();
        u32::from_ne_bytes(bytes)
    }

    pub fn read_i32(&self, offset: u64) -> i32 {
        self.read_u32(offset) as i32
    }

    pub fn read_u64(&self, offset: u64) -> u64 {
        let mut bytes = [0u8; 8];
        self.file.read_exact_at(&mut bytes, offset).unwrap();
        u64::from_ne_bytes(bytes)
    }

    pub fn write_u32(&self, offset: u64, value: u32) {
        self.file
            .write_all_at(&value.to_ne_bytes(), offset)
            .unwrap();
    }

    pub fn write_i32(&self, offset: u64, value: i32) {
        self.write_u32(offset, value as u32);
    }

    pub fn write_u64(&self, offset: u64, value: u64) {
        self.file
            .write_all_at(&value.to_ne_bytes(), offset)
            .unwrap();
    }
}

/// A non-blocking eventfd.
pub fn eventfd() -> OwnedFd {
    rustix::event::eventfd(
        0,
        rustix::event::EventfdFlags::CLOEXEC | rustix::event::EventfdFlags::NONBLOCK,
    )
    .expect("eventfd")
}

/// Reads an eventfd's counter (`None` when it is zero).
pub fn eventfd_take(fd: &impl AsFd) -> Option<u64> {
    let mut bytes = [0u8; 8];
    match rustix::io::read(fd, &mut bytes) {
        Ok(8) => Some(u64::from_ne_bytes(bytes)),
        Ok(_) => None,
        Err(rustix::io::Errno::AGAIN) => None,
        Err(error) => panic!("eventfd read: {error}"),
    }
}

/// Adds to an eventfd's counter.
pub fn eventfd_signal(fd: &impl AsFd) {
    rustix::io::write(fd, &1u64.to_ne_bytes()).expect("eventfd write");
}

// --- PipeWire 1.6.12 numbers, from the headers ---

/// `PW_CORE_METHOD_*` (core.h).
pub mod core_method {
    pub const HELLO: u8 = 1;
    pub const PONG: u8 = 3;
    pub const ERROR: u8 = 4;
    pub const CREATE_OBJECT: u8 = 6;
    pub const DESTROY: u8 = 7;
}

/// `PW_CORE_EVENT_*` (core.h).
pub mod core_event {
    pub const PING: u8 = 2;
    pub const ERROR: u8 = 3;
    pub const REMOVE_ID: u8 = 4;
    pub const ADD_MEM: u8 = 6;
    pub const BOUND_PROPS: u8 = 8;
}

/// `PW_CLIENT_METHOD_UPDATE_PROPERTIES` (client.h).
pub const CLIENT_UPDATE_PROPERTIES: u8 = 2;

/// `PW_CLIENT_NODE_METHOD_*` (extensions/client-node.h).
pub mod node_method {
    pub const UPDATE: u8 = 2;
    pub const PORT_UPDATE: u8 = 3;
    pub const SET_ACTIVE: u8 = 4;
    pub const PORT_BUFFERS: u8 = 6;
}

/// `PW_CLIENT_NODE_EVENT_*` (extensions/client-node.h).
pub mod node_event {
    pub const TRANSPORT: u8 = 0;
    pub const SET_PARAM: u8 = 1;
    pub const SET_IO: u8 = 2;
    pub const COMMAND: u8 = 4;
    pub const ADD_PORT: u8 = 5;
    pub const PORT_SET_PARAM: u8 = 7;
    pub const PORT_USE_BUFFERS: u8 = 8;
    pub const PORT_SET_IO: u8 = 9;
    pub const SET_ACTIVATION: u8 = 10;
    pub const PORT_SET_MIX_INFO: u8 = 11;
}

/// `enum spa_param_type` (param/param.h).
pub mod param {
    pub const PROPS: u32 = 2;
    pub const ENUM_FORMAT: u32 = 3;
    pub const FORMAT: u32 = 4;
    pub const BUFFERS: u32 = 5;
    pub const META: u32 = 6;
    pub const IO: u32 = 7;
    pub const INFO_READ: u32 = 1 << 1;
}

/// Object types (utils/type.h).
pub mod types {
    pub const COMMAND_NODE: u32 = 0x30002;
    pub const OBJECT_FORMAT: u32 = 0x40003;
    pub const OBJECT_PARAM_BUFFERS: u32 = 0x40004;
    pub const OBJECT_PARAM_META: u32 = 0x40005;
}

/// Format keys (param/format.h) and values.
pub mod format {
    pub const MEDIA_TYPE: u32 = 1;
    pub const MEDIA_SUBTYPE: u32 = 2;
    pub const VIDEO_FORMAT: u32 = 0x20001;
    pub const VIDEO_MODIFIER: u32 = 0x20002;
    pub const VIDEO_SIZE: u32 = 0x20003;
    pub const VIDEO_FRAMERATE: u32 = 0x20004;
    pub const VIDEO_MAX_FRAMERATE: u32 = 0x20005;
    pub const MEDIA_TYPE_VIDEO: u32 = 2;
    pub const MEDIA_SUBTYPE_RAW: u32 = 1;
    /// `SPA_VIDEO_FORMAT_BGRx` (8) and `SPA_VIDEO_FORMAT_BGRA` (12):
    /// `UNKNOWN = 0`, `ENCODED = 1`, then I420, YV12, YUY2, UYVY, AYUV,
    /// RGBx, BGRx, xRGB, xBGR, RGBA, BGRA in order (param/video/raw.h).
    pub const BGRX: u32 = 8;
    pub const BGRA: u32 = 12;
    /// `SPA_POD_PROP_FLAG_MANDATORY`, `SPA_POD_PROP_FLAG_DONT_FIXATE`.
    pub const MANDATORY: u32 = 1 << 3;
    pub const DONT_FIXATE: u32 = 1 << 4;
    /// `SPA_CHOICE_Enum`, `SPA_CHOICE_Range`, `SPA_CHOICE_Flags`.
    pub const CHOICE_RANGE: u32 = 1;
    pub const CHOICE_ENUM: u32 = 3;
    pub const CHOICE_FLAGS: u32 = 4;
    /// `DRM_FORMAT_ARGB8888`: fourcc_code('A', 'R', '2', '4').
    pub const DRM_ARGB8888: u32 = 0x3432_5241;
}

/// `enum spa_meta_type` (buffer/meta.h).
pub mod meta {
    pub const HEADER: u32 = 1;
    pub const VIDEO_DAMAGE: u32 = 3;
    pub const BUSY: u32 = 7;
    pub const VIDEO_TRANSFORM: u32 = 8;
}

/// `enum spa_data_type` (buffer/buffer.h).
pub mod data {
    pub const MEM_FD: u32 = 2;
    pub const DMA_BUF: u32 = 3;
}

/// `SPA_IO_Buffers` (node/io.h).
pub const IO_BUFFERS: u32 = 1;
/// `SPA_IO_Position` (node/io.h).
pub const IO_POSITION: u32 = 7;
/// `SPA_NODE_BUFFERS_FLAG_ALLOC` (node/node.h).
pub const BUFFERS_FLAG_ALLOC: u32 = 1;
/// `SPA_PORT_FLAG_CAN_ALLOC_BUFFERS` (node/node.h).
pub const PORT_FLAG_CAN_ALLOC_BUFFERS: i64 = 1 << 2;
/// `SPA_STATUS_HAVE_DATA`, `SPA_STATUS_NEED_DATA` (node/io.h).
pub const STATUS_NEED_DATA: i32 = 1;
pub const STATUS_HAVE_DATA: i32 = 2;
/// `SPA_NODE_COMMAND_*` (node/command.h).
pub const COMMAND_SUSPEND: u32 = 0;
pub const COMMAND_PAUSE: u32 = 1;
pub const COMMAND_START: u32 = 2;

/// `struct pw_node_activation` offsets (pipewire/private.h with
/// spa/node/io.h, every member naturally aligned; the derivation is in the
/// comments of the crate's `activation` module and was checked against the
/// C headers): status 0, state[0] at 8 (status, required, pending),
/// signal_time 32, awake_time 40, finish_time 48, server_version 544,
/// active_driver_id 548, driver_id 552, flags 556, position 560 (clock id at
/// position + 4, clock.duration at position + 96, clock.cycle at position +
/// 148, state at position + 208), sync_timeout 2248; 2312 bytes.
pub mod act {
    pub const STATUS: u64 = 0;
    pub const REQUIRED: u64 = 12;
    pub const PENDING: u64 = 16;
    pub const SIGNAL_TIME: u64 = 32;
    pub const AWAKE_TIME: u64 = 40;
    pub const FINISH_TIME: u64 = 48;
    pub const CLIENT_VERSION: u64 = 540;
    pub const SERVER_VERSION: u64 = 544;
    pub const ACTIVE_DRIVER_ID: u64 = 548;
    pub const DRIVER_ID: u64 = 552;
    pub const FLAGS: u64 = 556;
    pub const POSITION: u64 = 560;
    pub const CLOCK_ID: u64 = POSITION + 4;
    pub const CLOCK_CYCLE: u64 = POSITION + 148;
    pub const SIZE: u32 = 2312;
    /// Status values.
    pub const NOT_TRIGGERED: u32 = 0;
    pub const TRIGGERED: u32 = 1;
    pub const AWAKE: u32 = 2;
    pub const FINISHED: u32 = 3;
    pub const INACTIVE: u32 = 4;
}

// --- event builders (daemon to client) ---

/// `core_event_marshal_add_mem`.
pub fn add_mem(daemon: &mut Daemon, mem_id: u32, mem: &Mem) {
    let b = body(|b| {
        b.int(mem_id as i32);
        b.id(data::MEM_FD);
        b.fd(0);
        b.int(3);
    });
    daemon.send(0, core_event::ADD_MEM, b, vec![mem.dup()]);
}

/// `core_event_marshal_bound_props`.
pub fn bound_props(daemon: &mut Daemon, proxy: u32, global: u32, props: &[(&str, &str)]) {
    let b = body(|b| {
        b.int(proxy as i32);
        b.int(global as i32);
        dict(b, props);
    });
    daemon.send(0, core_event::BOUND_PROPS, b, Vec::new());
}

/// `client_node_marshal_transport`.
pub fn transport(daemon: &mut Daemon, proxy: u32, readfd: OwnedFd, writefd: OwnedFd, mem_id: u32) {
    let b = body(|b| {
        b.fd(0);
        b.fd(1);
        b.int(mem_id as i32);
        b.int(0);
        b.int(act::SIZE as i32);
    });
    daemon.send(proxy, node_event::TRANSPORT, b, vec![readfd, writefd]);
}

/// `client_node_marshal_set_activation`.
pub fn set_activation(
    daemon: &mut Daemon,
    proxy: u32,
    node: u32,
    fd: Option<OwnedFd>,
    mem_id: u32,
) {
    let has_fd = fd.is_some();
    let b = body(|b| {
        b.int(node as i32);
        b.fd(if has_fd { 0 } else { i64::from(ID_INVALID) });
        b.int(mem_id as i32);
        b.int(0);
        b.int(if mem_id == ID_INVALID {
            0
        } else {
            act::SIZE as i32
        });
    });
    daemon.send(
        proxy,
        node_event::SET_ACTIVATION,
        b,
        fd.into_iter().collect(),
    );
}

/// `client_node_marshal_port_set_mix_info`.
pub fn port_set_mix_info(daemon: &mut Daemon, proxy: u32, mix: u32, peer: u32) {
    let b = body(|b| {
        b.int(1);
        b.int(0);
        b.int(mix as i32);
        b.int(peer as i32);
        dict(b, &[]);
    });
    daemon.send(proxy, node_event::PORT_SET_MIX_INFO, b, Vec::new());
}

/// `client_node_marshal_port_set_io`.
pub fn port_set_io(daemon: &mut Daemon, proxy: u32, mix: u32, mem_id: u32, offset: u32, size: u32) {
    let b = body(|b| {
        b.int(1);
        b.int(0);
        b.int(mix as i32);
        b.id(IO_BUFFERS);
        b.int(mem_id as i32);
        b.int(offset as i32);
        b.int(size as i32);
    });
    daemon.send(proxy, node_event::PORT_SET_IO, b, Vec::new());
}

/// `client_node_marshal_set_io`.
pub fn set_io(daemon: &mut Daemon, proxy: u32, io: u32, mem_id: u32, offset: u32, size: u32) {
    let b = body(|b| {
        b.id(io);
        b.int(mem_id as i32);
        b.int(offset as i32);
        b.int(size as i32);
    });
    daemon.send(proxy, node_event::SET_IO, b, Vec::new());
}

/// `client_node_marshal_port_set_param`.
pub fn port_set_param(daemon: &mut Daemon, proxy: u32, id: u32, param: Option<&Pod>) {
    let b = body(|b| {
        b.int(1);
        b.int(0);
        b.id(id);
        b.int(0);
        match param {
            Some(pod) => b.pod(pod),
            None => b.none(),
        }
    });
    daemon.send(proxy, node_event::PORT_SET_PARAM, b, Vec::new());
}

/// `client_node_marshal_command` with a node command.
pub fn command(daemon: &mut Daemon, proxy: u32, command: u32) {
    let b = body(|b| {
        let object = b.push_object(types::COMMAND_NODE, command);
        b.pop(object);
    });
    daemon.send(proxy, node_event::COMMAND, b, Vec::new());
}

/// One buffer of `port_use_buffers`.
pub struct BufferSpec {
    pub mem_id: u32,
    pub offset: u32,
    pub size: u32,
    pub metas: Vec<(u32, u32)>,
    /// `(type, data, flags, mapoffset, maxsize)`.
    pub datas: Vec<(u32, u32, u32, u32, u32)>,
}

/// `client_node_marshal_port_use_buffers`.
pub fn port_use_buffers(
    daemon: &mut Daemon,
    proxy: u32,
    mix: u32,
    flags: u32,
    buffers: &[BufferSpec],
) {
    let b = body(|b| {
        b.int(1);
        b.int(0);
        b.int(mix as i32);
        b.int(flags as i32);
        b.int(buffers.len() as i32);
        for buffer in buffers {
            b.int(buffer.mem_id as i32);
            b.int(buffer.offset as i32);
            b.int(buffer.size as i32);
            b.int(buffer.metas.len() as i32);
            for (meta_type, size) in &buffer.metas {
                b.id(*meta_type);
                b.int(*size as i32);
            }
            b.int(buffer.datas.len() as i32);
            for (data_type, data, data_flags, mapoffset, maxsize) in &buffer.datas {
                b.id(*data_type);
                b.int(*data as i32);
                b.int(*data_flags as i32);
                b.int(*mapoffset as i32);
                b.int(*maxsize as i32);
            }
        }
    });
    daemon.send(proxy, node_event::PORT_USE_BUFFERS, b, Vec::new());
}

/// A fixed raw video `Format` (what the daemon sets after negotiation).
pub fn video_format(
    spa_format: u32,
    modifier: Option<u64>,
    width: u32,
    height: u32,
    fps: u32,
) -> Pod {
    let mut b = PodBuilder::new();
    let object = b.push_object(types::OBJECT_FORMAT, param::FORMAT);
    b.prop(format::MEDIA_TYPE, 0);
    b.id(format::MEDIA_TYPE_VIDEO);
    b.prop(format::MEDIA_SUBTYPE, 0);
    b.id(format::MEDIA_SUBTYPE_RAW);
    b.prop(format::VIDEO_FORMAT, 0);
    b.id(spa_format);
    if let Some(modifier) = modifier {
        b.prop(format::VIDEO_MODIFIER, format::MANDATORY);
        b.long(modifier as i64);
    }
    b.prop(format::VIDEO_SIZE, 0);
    b.rectangle(width, height);
    b.prop(format::VIDEO_FRAMERATE, 0);
    b.fraction(0, 1);
    b.prop(format::VIDEO_MAX_FRAMERATE, 0);
    b.fraction(fps, 1);
    b.pop(object);
    Pod::parse(&b.finish()).unwrap().0
}

/// A `Format` whose modifier is left to the producer (an enum choice with
/// `DONT_FIXATE`, the default first).
pub fn dont_fixate_format(spa_format: u32, modifiers: &[u64], width: u32, height: u32) -> Pod {
    let mut b = PodBuilder::new();
    let object = b.push_object(types::OBJECT_FORMAT, param::FORMAT);
    b.prop(format::MEDIA_TYPE, 0);
    b.id(format::MEDIA_TYPE_VIDEO);
    b.prop(format::MEDIA_SUBTYPE, 0);
    b.id(format::MEDIA_SUBTYPE_RAW);
    b.prop(format::VIDEO_FORMAT, 0);
    b.id(spa_format);
    b.prop(
        format::VIDEO_MODIFIER,
        format::MANDATORY | format::DONT_FIXATE,
    );
    let choice = b.push_choice(format::CHOICE_ENUM, 0);
    b.long(modifiers[0] as i64);
    for modifier in modifiers {
        b.long(*modifier as i64);
    }
    b.pop(choice);
    b.prop(format::VIDEO_SIZE, 0);
    b.rectangle(width, height);
    b.prop(format::VIDEO_MAX_FRAMERATE, 0);
    b.fraction(60, 1);
    b.pop(object);
    Pod::parse(&b.finish()).unwrap().0
}

/// The params of a `port_update` or `update` message (fields 4.. for
/// port_update, 2.. for update) and its info struct.
pub fn update_params(args: &[Pod], first: usize) -> (Vec<Pod>, Pod) {
    let count = args[first - 1].as_i32().unwrap() as usize;
    let params = args[first..first + count].to_vec();
    let info = args[first + count].clone();
    (params, info)
}

/// The objects of `params` with this object id.
pub fn with_id(params: &[Pod], id: u32) -> Vec<Pod> {
    params
        .iter()
        .filter(|p| p.as_object().map(|o| o.object_id) == Some(id))
        .cloned()
        .collect()
}

/// A property of an object POD.
pub fn prop(pod: &Pod, key: u32) -> Option<(u32, Pod)> {
    pod.as_object()?
        .properties
        .iter()
        .find(|p| p.key == key)
        .map(|p| (p.flags, p.value.clone()))
}
