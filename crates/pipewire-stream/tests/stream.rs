//! HyperWM: the video stream against a fake
//! PipeWire daemon over a socketpair (support module). Expected values come
//! from PipeWire 1.6.12's protocol and headers and from
//! the portal's params, as the comments say.

mod support;

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::Rc;

use hypertk_core::EventLoop;
use hypertk_pipewire::{Pod, Properties};
use hyperwm_pipewire_stream::{
    BufferLayout, BufferMemory, BufferPlane, DamageRect, FrameMeta, NegotiatedFormat, Remote,
    StreamBuffer, StreamEvents, StreamParams, StreamState, VideoFormat, VideoStream,
};
use support::*;

/// The node id the fake daemon gives the stream.
const NODE_ID: u32 = 42;
/// The consumer the stream is linked to.
const PEER_ID: u32 = 99;
/// Memory ids of the fake daemon.
const MEM_ACTIVATION: u32 = 1;
const MEM_IO: u32 = 2;
const MEM_META: u32 = 3;
const MEM_PEER: u32 = 4;
/// The offset of the buffers' metadata in MEM_META, per buffer.
const META_STRIDE: u32 = 256;

/// The owner's reaction to a format.
type FormatHook = Box<dyn Fn(&VideoStream, &NegotiatedFormat)>;

/// What the owner saw.
#[derive(Default)]
struct Owner {
    stream: RefCell<Option<VideoStream>>,
    states: RefCell<Vec<(StreamState, Option<String>)>>,
    formats: RefCell<Vec<NegotiatedFormat>>,
    added: RefCell<Vec<u32>>,
    memories: RefCell<Vec<BufferMemory>>,
    removed: RefCell<Vec<u32>>,
    /// Called from format_changed with the stream.
    on_format: RefCell<Option<FormatHook>>,
    /// Plane size of memfd buffers.
    plane: RefCell<(u32, u32)>,
}

impl Owner {
    fn events(self: &Rc<Owner>) -> StreamEvents {
        let states = self.clone();
        let formats = self.clone();
        let added = self.clone();
        let removed = self.clone();
        StreamEvents {
            state_changed: Some(Rc::new(move |state, error| {
                states
                    .states
                    .borrow_mut()
                    .push((state, error.map(str::to_string)));
            })),
            format_changed: Some(Rc::new(move |format| {
                formats.formats.borrow_mut().push(format.clone());
                let stream = formats.stream.borrow();
                if let (Some(stream), Some(hook)) =
                    (stream.as_ref(), formats.on_format.borrow().as_ref())
                {
                    hook(stream, format);
                }
            })),
            add_buffer: Some(Rc::new(move |buffer: &mut StreamBuffer| {
                added.added.borrow_mut().push(buffer.id);
                added.memories.borrow_mut().push(buffer.memory);
                let (stride, size) = *added.plane.borrow();
                let fd = Mem::new(u64::from(size.max(1))).fd;
                buffer.planes.push(BufferPlane {
                    fd,
                    offset: 0,
                    stride,
                    size,
                });
            })),
            remove_buffer: Some(Rc::new(move |buffer: &StreamBuffer| {
                removed.removed.borrow_mut().push(buffer.id);
            })),
        }
    }

    fn last_state(&self) -> Option<StreamState> {
        self.states.borrow().last().map(|(state, _)| *state)
    }

    fn with<R>(&self, f: impl FnOnce(&VideoStream) -> R) -> R {
        f(self.stream.borrow().as_ref().expect("stream"))
    }
}

/// A stream connected to the fake daemon.
struct Harness {
    event_loop: EventLoop,
    daemon: Daemon,
    owner: Rc<Owner>,
    remote: Remote,
    proxy: u32,
    /// The client node's `create_object` arguments.
    create_args: Vec<Pod>,
    /// The first `update` and `port_update`.
    first_update: Vec<Pod>,
    first_port_update: Vec<Pod>,
    activation: Mem,
    io: Mem,
    meta: Mem,
    peer: Mem,
    /// The node's eventfd (the daemon's copy).
    node_fd: OwnedFd,
    /// The consumer's eventfd.
    peer_fd: OwnedFd,
}

fn bgra_shm() -> VideoFormat {
    VideoFormat {
        drm_format: format::DRM_ARGB8888,
        spa_format: format::BGRA,
        modifiers: Vec::new(),
        dont_fixate: false,
    }
}

fn params() -> StreamParams {
    StreamParams {
        name: "hyperwm-portal-streaming-123456".to_string(),
        formats: vec![bgra_shm()],
        width: 64,
        height: 32,
        max_framerate: 60,
        buffers: (4, 2, 32),
    }
}

fn harness() -> Harness {
    let event_loop = EventLoop::new_without_signals().expect("event loop");
    let (mut daemon, fd) = Daemon::pair();
    let remote = Remote::from_fd(
        fd,
        Properties::from_pairs([("application.name", "stream-test")]),
    )
    .expect("remote");
    // pw_context_connect: core.hello(PW_VERSION_CORE = 4), then the
    // client's properties.
    let hello = daemon.expect(&event_loop, 0, core_method::HELLO);
    assert_eq!(hello.args(), vec![Pod::Int(4)]);
    let props = daemon.expect(&event_loop, 1, CLIENT_UPDATE_PROPERTIES);
    let props = parse_dict(&props.args()[0]);
    assert_eq!(props.get("application.name"), Some("stream-test"));
    assert!(props.get("application.process.id").is_some());

    let owner = Rc::new(Owner::default());
    *owner.plane.borrow_mut() = (64 * 4, 64 * 4 * 32);
    let stream = VideoStream::connect(&remote, params(), owner.events()).expect("connect");
    *owner.stream.borrow_mut() = Some(stream);
    assert_eq!(owner.last_state(), Some(StreamState::Connecting));

    let create = daemon.expect(&event_loop, 0, core_method::CREATE_OBJECT);
    let create_args = create.args();
    let proxy = create_args[4].as_i32().unwrap() as u32;
    let update = daemon.expect(&event_loop, proxy, node_method::UPDATE);
    let port_update = daemon.expect(&event_loop, proxy, node_method::PORT_UPDATE);
    Harness {
        event_loop,
        daemon,
        owner,
        remote,
        proxy,
        create_args,
        first_update: update.args(),
        first_port_update: port_update.args(),
        activation: Mem::new(4096),
        io: Mem::new(4096),
        meta: Mem::new(4096),
        peer: Mem::new(4096),
        node_fd: eventfd(),
        peer_fd: eventfd(),
    }
}

impl Harness {
    /// The daemon registers the node: its activation, bound_props and the
    /// transport; the client answers with set_active(true).
    fn bind(&mut self) {
        // The daemon's activation of the node: its clock id is the node id,
        // the server speaks activation version 1.
        self.activation.write_u32(act::SERVER_VERSION, 1);
        self.activation.write_u32(act::CLOCK_ID, NODE_ID);
        self.activation.write_u32(act::STATUS, act::INACTIVE);
        self.activation.write_i32(act::REQUIRED, 1);
        add_mem(&mut self.daemon, MEM_ACTIVATION, &self.activation);
        bound_props(
            &mut self.daemon,
            self.proxy,
            NODE_ID,
            &[("object.serial", "77"), ("node.name", "portal")],
        );
        let readfd = self.node_fd.try_clone().unwrap();
        transport(
            &mut self.daemon,
            self.proxy,
            readfd,
            eventfd(),
            MEM_ACTIVATION,
        );
        let active = self
            .daemon
            .expect(&self.event_loop, self.proxy, node_method::SET_ACTIVE);
        assert_eq!(active.args(), vec![Pod::Bool(true)]);
    }

    /// A link to the consumer: its mix and IO area (`spa_io_buffers`).
    fn link(&mut self) {
        self.link_with_io(8);
    }

    /// A link whose IO area is `size` bytes (16: `spa_io_async_buffers`).
    fn link_with_io(&mut self, size: u32) {
        port_set_mix_info(&mut self.daemon, self.proxy, 0, PEER_ID);
        add_mem(&mut self.daemon, MEM_IO, &self.io);
        port_set_io(&mut self.daemon, self.proxy, 0, MEM_IO, 0, size);
    }

    /// The daemon fixes `format`; returns the client's port_update.
    fn set_format(&mut self, format: &Pod) -> Vec<Pod> {
        port_set_param(&mut self.daemon, self.proxy, param::FORMAT, Some(format));
        self.daemon
            .expect(&self.event_loop, self.proxy, node_method::PORT_UPDATE)
            .args()
    }

    /// The daemon asks the client to allocate `n` buffers whose datas may
    /// be `mask`; returns the client's port_buffers.
    fn use_buffers(&mut self, n: u32, mask: u32) -> support::Msg {
        add_mem(&mut self.daemon, MEM_META, &self.meta);
        let buffers: Vec<BufferSpec> = (0..n)
            .map(|index| BufferSpec {
                mem_id: MEM_META,
                offset: index * META_STRIDE,
                size: 128,
                metas: vec![
                    (meta::HEADER, 32),
                    (meta::VIDEO_TRANSFORM, 4),
                    (meta::VIDEO_DAMAGE, 64),
                    (meta::BUSY, 8),
                ],
                datas: vec![(mask, ID_INVALID, 0, 0, 0)],
            })
            .collect();
        port_use_buffers(
            &mut self.daemon,
            self.proxy,
            ID_INVALID,
            BUFFERS_FLAG_ALLOC,
            &buffers,
        );
        self.daemon
            .expect(&self.event_loop, self.proxy, node_method::PORT_BUFFERS)
    }

    /// The targets: the node itself (it drives) and the consumer.
    fn targets(&mut self) {
        self.peer.write_u32(act::SERVER_VERSION, 1);
        self.peer.write_u32(act::ACTIVE_DRIVER_ID, NODE_ID);
        self.peer.write_u32(act::STATUS, act::FINISHED);
        self.peer.write_i32(act::REQUIRED, 1);
        add_mem(&mut self.daemon, MEM_PEER, &self.peer);
        let own = self.node_fd.try_clone().unwrap();
        set_activation(
            &mut self.daemon,
            self.proxy,
            NODE_ID,
            Some(own),
            MEM_ACTIVATION,
        );
        let peer = self.peer_fd.try_clone().unwrap();
        set_activation(&mut self.daemon, self.proxy, PEER_ID, Some(peer), MEM_PEER);
    }

    /// Start, until the stream streams.
    fn start(&mut self) {
        command(&mut self.daemon, self.proxy, COMMAND_START);
        let owner = self.owner.clone();
        run_until(&self.event_loop, || {
            owner.last_state() == Some(StreamState::Streaming)
        });
    }

    /// Everything up to a streaming stream with two memfd buffers.
    fn streaming(&mut self) {
        self.bind();
        self.link();
        self.set_format(&video_format(format::BGRX, None, 64, 32, 60));
        self.use_buffers(2, 1 << data::MEM_FD);
        self.targets();
        self.start();
        self.daemon.clear();
    }

    /// The consumer finishes its cycle: it triggers the driver (the
    /// stream), as trigger_target_v1 does.
    fn consumer_finishes(&mut self) {
        self.peer.write_u32(act::STATUS, act::FINISHED);
        let pending = self.activation.read_i32(act::PENDING) - 1;
        self.activation.write_i32(act::PENDING, pending);
        if pending == 0 && self.activation.read_u32(act::STATUS) == act::NOT_TRIGGERED {
            self.activation.write_u32(act::STATUS, act::TRIGGERED);
            eventfd_signal(&self.node_fd);
        }
    }
}

#[test]
fn connect_creates_a_client_node() {
    let h = harness();
    // pw_core_create_object("client-node", PW_TYPE_INTERFACE_ClientNode,
    // PW_VERSION_CLIENT_NODE = 6, props, new_id): the first free id is 2.
    assert_eq!(h.create_args[0], Pod::String("client-node".to_string()));
    assert_eq!(
        h.create_args[1],
        Pod::String("PipeWire:Interface:ClientNode".to_string())
    );
    assert_eq!(h.create_args[2], Pod::Int(6));
    assert_eq!(h.proxy, 2);
    let props = parse_dict(&h.create_args[3]);
    // the portal's media.class; stream_new's media.name, stream.is-live,
    // node.name (the core's application.name), node.want-driver;
    // pw_stream_connect's node.loop.class, node.async, node.driver and
    // port.group.
    assert_eq!(props.get("media.class"), Some("Video/Source"));
    assert_eq!(
        props.get("media.name"),
        Some("hyperwm-portal-streaming-123456")
    );
    assert_eq!(props.get("stream.is-live"), Some("true"));
    assert_eq!(props.get("node.name"), Some("stream-test"));
    assert_eq!(props.get("node.want-driver"), Some("true"));
    assert_eq!(props.get("node.loop.class"), Some("main"));
    assert_eq!(props.get("node.async"), Some("true"));
    assert_eq!(props.get("node.driver"), Some("true"));
    assert_eq!(props.get("port.group"), Some("stream.0"));

    // update(PARAMS | INFO, params, info): the EnumFormat param, info with
    // max_output_ports 1 and SPA_NODE_FLAG_RT | SPA_NODE_FLAG_ASYNC.
    assert_eq!(h.first_update[0], Pod::Int(3));
    let (params, info) = update_params(&h.first_update, 2);
    assert_eq!(with_id(&params, param::ENUM_FORMAT).len(), 1);
    let info = info.as_struct().unwrap().to_vec();
    assert_eq!(info[0], Pod::Int(0));
    assert_eq!(info[1], Pod::Int(1));
    assert_eq!(info[3], Pod::Long((1 << 0) | (1 << 6)));

    // port_update(OUTPUT, 0, PARAMS | INFO, params, info).
    assert_eq!(h.first_port_update[0], Pod::Int(1));
    assert_eq!(h.first_port_update[1], Pod::Int(0));
    assert_eq!(h.first_port_update[2], Pod::Int(3));
    let (params, info) = update_params(&h.first_port_update, 4);
    // The EnumFormat (build_format without modifiers: BGRA or BGRx), the
    // stream's Busy meta, the mixer's two IO params.
    let formats = with_id(&params, param::ENUM_FORMAT);
    assert_eq!(formats.len(), 1);
    match prop(&formats[0], format::VIDEO_FORMAT).unwrap().1 {
        Pod::Choice(choice) => assert_eq!(
            choice.items,
            vec![
                Pod::Id(format::BGRA),
                Pod::Id(format::BGRA),
                Pod::Id(format::BGRX)
            ]
        ),
        other => panic!("format {other:?}"),
    }
    assert_eq!(
        prop(&formats[0], format::VIDEO_SIZE).unwrap().1,
        Pod::Rectangle {
            width: 64,
            height: 32
        }
    );
    let metas = with_id(&params, param::META);
    assert_eq!(metas.len(), 1);
    assert_eq!(prop(&metas[0], 1).unwrap().1, Pod::Id(meta::BUSY));
    assert_eq!(with_id(&params, param::IO).len(), 2);
    let info = info.as_struct().unwrap().to_vec();
    // change mask FLAGS | RATE | PROPS | PARAMS, CAN_ALLOC_BUFFERS, rate 0/1.
    assert_eq!(info[0], Pod::Long(0xf));
    assert_eq!(info[1], Pod::Long(PORT_FLAG_CAN_ALLOC_BUFFERS));
    assert_eq!(info[2], Pod::Int(0));
    assert_eq!(info[3], Pod::Int(1));
    let n_props = info[4].as_i32().unwrap() as usize;
    let mut port_props = Properties::new();
    for index in 0..n_props {
        port_props.insert(
            info[5 + 2 * index].as_str().unwrap(),
            info[6 + 2 * index].as_str().unwrap(),
        );
    }
    // check_properties of a Video/Source output port: prefix "capture".
    assert_eq!(port_props.get("port.group"), Some("stream.0"));
    assert_eq!(port_props.get("port.direction"), Some("out"));
    assert_eq!(port_props.get("port.name"), Some("capture_1"));
    assert_eq!(port_props.get("object.path"), Some("stream-test:capture_0"));
    assert_eq!(port_props.get("port.alias"), Some("stream-test:capture_1"));
    // Nine param infos; EnumFormat readable.
    let infos_at = 5 + 2 * n_props;
    assert_eq!(info[infos_at], Pod::Int(9));
    assert_eq!(info[infos_at + 1], Pod::Id(param::ENUM_FORMAT));
    assert_ne!(
        info[infos_at + 2].as_i32().unwrap() as u32 & param::INFO_READ,
        0
    );
}

#[test]
fn bound_props_give_the_node_id_and_serial() {
    let mut h = harness();
    h.owner.with(|s| assert_eq!(s.node_id(), None));
    h.bind();
    h.owner.with(|s| {
        assert_eq!(s.node_id(), Some(NODE_ID));
        assert_eq!(s.serial(), 77);
        assert_eq!(s.state(), StreamState::Paused);
    });
    // The client writes its activation version (PW_VERSION_NODE_ACTIVATION
    // = 1) and the driver it runs with (its own clock).
    assert_eq!(h.activation.read_u32(act::CLIENT_VERSION), 1);
    assert_eq!(h.activation.read_u32(act::ACTIVE_DRIVER_ID), NODE_ID);
}

#[test]
fn memfd_negotiation_sets_buffers_and_metas() {
    let mut h = harness();
    h.bind();
    h.link();
    let port_update = h.set_format(&video_format(format::BGRX, None, 64, 32, 30));
    // The owner sees the format: BGRx was offered as BGRA's format without
    // alpha, so the DRM format is ARGB8888's.
    let format = h.owner.formats.borrow()[0].clone();
    assert_eq!(
        format,
        NegotiatedFormat {
            drm_format: format::DRM_ARGB8888,
            modifier: None,
            width: 64,
            height: 32,
            max_framerate: (30, 1),
            dont_fixate: false,
            modifier_choices: Vec::new(),
        }
    );
    let (params, _) = update_params(&port_update, 4);
    // The Format is echoed, then the portal's Buffers and Metas.
    assert_eq!(with_id(&params, param::FORMAT).len(), 1);
    let buffers = with_id(&params, param::BUFFERS);
    assert_eq!(buffers.len(), 1);
    let buffers = &buffers[0];
    match prop(buffers, 1).unwrap().1 {
        Pod::Choice(choice) => {
            assert_eq!(choice.choice_type, format::CHOICE_RANGE);
            assert_eq!(choice.items, vec![Pod::Int(4), Pod::Int(2), Pod::Int(32)]);
        }
        other => panic!("buffers {other:?}"),
    }
    // blocks 1, size stride * height, stride width * 4, align 16, dataType
    // flags 1 << SPA_DATA_MemFd.
    assert_eq!(prop(buffers, 2).unwrap().1, Pod::Int(1));
    assert_eq!(prop(buffers, 3).unwrap().1, Pod::Int(64 * 4 * 32));
    assert_eq!(prop(buffers, 4).unwrap().1, Pod::Int(64 * 4));
    assert_eq!(prop(buffers, 5).unwrap().1, Pod::Int(16));
    match prop(buffers, 6).unwrap().1 {
        Pod::Choice(choice) => {
            assert_eq!(choice.choice_type, format::CHOICE_FLAGS);
            assert_eq!(choice.items, vec![Pod::Int(1 << data::MEM_FD)]);
        }
        other => panic!("data type {other:?}"),
    }
    let metas = with_id(&params, param::META);
    let types: Vec<Pod> = metas.iter().map(|m| prop(m, 1).unwrap().1).collect();
    assert_eq!(
        types,
        vec![
            Pod::Id(meta::BUSY),
            Pod::Id(meta::HEADER),
            Pod::Id(meta::VIDEO_TRANSFORM),
            Pod::Id(meta::VIDEO_DAMAGE)
        ]
    );

    // The buffers: the owner allocates them, the client sends their fds.
    let buffers = h.use_buffers(2, 1 << data::MEM_FD);
    assert_eq!(*h.owner.added.borrow(), vec![0, 1]);
    assert_eq!(
        *h.owner.memories.borrow(),
        vec![BufferMemory::MemFd, BufferMemory::MemFd]
    );
    let args = buffers.args();
    assert_eq!(args[0], Pod::Int(1));
    assert_eq!(args[1], Pod::Int(0));
    assert_eq!(args[2], Pod::Int(-1));
    assert_eq!(args[3], Pod::Int(2));
    // Each: one data of type MemFd, its fd, READABLE | MAPPABLE, mapoffset
    // 0, maxsize the plane's size.
    for buffer in 0..2 {
        let at = 4 + buffer * 6;
        assert_eq!(args[at], Pod::Int(1));
        assert_eq!(args[at + 1], Pod::Id(data::MEM_FD));
        assert_eq!(args[at + 2], Pod::Fd(buffer as i64));
        assert_eq!(args[at + 3], Pod::Int(1 | 8));
        assert_eq!(args[at + 4], Pod::Int(0));
        assert_eq!(args[at + 5], Pod::Int(64 * 4 * 32));
    }
    assert_eq!(buffers.fds.len(), 2);
    // The chunk after the metas (32 + 8 + 64 + 8 = 112): offset, size,
    // stride.
    assert_eq!(h.meta.read_u32(112), 0);
    assert_eq!(h.meta.read_u32(116), 64 * 4 * 32);
    assert_eq!(h.meta.read_i32(120), 64 * 4);
}

#[test]
fn driving_a_cycle() {
    let mut h = harness();
    h.streaming();
    let id = h.owner.with(|s| s.dequeue_buffer()).expect("a free buffer");
    assert_eq!(id, 0);
    // dequeue_buffer took the busy count (Busy meta at 104 + 4).
    assert_eq!(h.meta.read_u32(108), 1);
    let rect = DamageRect {
        x: 1,
        y: 2,
        width: 3,
        height: 4,
    };
    h.owner
        .with(|s| {
            s.queue_buffer(
                id,
                &FrameMeta {
                    pts: 1_000_000,
                    seq: 5,
                    corrupted: false,
                    transform: 1,
                    damage: vec![rect],
                },
            )
        })
        .expect("queue");
    // The metadata, as the portal's enqueue writes it.
    assert_eq!(h.meta.read_u32(0), 0);
    assert_eq!(h.meta.read_u64(8), 1_000_000);
    assert_eq!(h.meta.read_u64(24), 5);
    assert_eq!(h.meta.read_u32(32), 1);
    assert_eq!(h.meta.read_i32(40), 1);
    assert_eq!(h.meta.read_u32(52), 4);
    assert_eq!(h.meta.read_u32(64), 0);
    assert_eq!(h.meta.read_u32(108), 0);
    // The buffer went to the consumer's IO area (tee_process, cycle 0).
    assert_eq!(h.io.read_i32(0), STATUS_HAVE_DATA);
    assert_eq!(h.io.read_u32(4), id);
    // node_ready: the consumer was reset and woken, the driver counts both
    // targets (itself, the consumer) and already triggered itself.
    assert_eq!(h.peer.read_u32(act::DRIVER_ID), NODE_ID);
    assert_eq!(h.peer.read_u32(act::STATUS), act::TRIGGERED);
    assert_eq!(h.peer.read_i32(act::PENDING), 0);
    assert_ne!(h.peer.read_u64(act::SIGNAL_TIME), 0);
    assert_eq!(eventfd_take(&h.peer_fd), Some(1));
    assert_eq!(h.activation.read_i32(act::PENDING), 1);
    assert_eq!(h.activation.read_u32(act::STATUS), act::NOT_TRIGGERED);
    assert_eq!(h.activation.read_u32(act::CLOCK_CYCLE), 1);

    // The consumer finishes and wakes the driver: the cycle completes and
    // the buffer is free again (after the other one).
    h.consumer_finishes();
    let activation = &h.activation;
    run_until(&h.event_loop, || {
        activation.read_u32(act::STATUS) == act::FINISHED
    });
    assert_ne!(h.activation.read_u64(act::AWAKE_TIME), 0);
    assert_ne!(h.activation.read_u64(act::FINISH_TIME), 0);
    assert_eq!(h.owner.with(|s| s.dequeue_buffer()), Some(1));
    assert_eq!(h.owner.with(|s| s.dequeue_buffer()), Some(0));
    assert_eq!(h.owner.with(|s| s.dequeue_buffer()), None);
}

#[test]
fn queueing_twice_or_unknown_buffers_fails() {
    let mut h = harness();
    h.streaming();
    let id = h.owner.with(|s| s.dequeue_buffer()).unwrap();
    h.owner
        .with(|s| s.queue_buffer(id, &FrameMeta::default()))
        .unwrap();
    assert!(
        h.owner
            .with(|s| s.queue_buffer(id, &FrameMeta::default()))
            .is_err()
    );
    assert!(
        h.owner
            .with(|s| s.queue_buffer(17, &FrameMeta::default()))
            .is_err()
    );
}

#[test]
fn following_another_driver() {
    let mut h = harness();
    h.bind();
    // Async buffers: an output port writes buffers[direction] (output = 1,
    // bytes 8..16) in even cycles (impl-port.c port_set_io, tee_process).
    h.link_with_io(16);
    // Another node (7) drives: the daemon points the node's position at
    // that driver's activation.
    let driver = Mem::new(4096);
    driver.write_u32(act::CLOCK_ID, 7);
    add_mem(&mut h.daemon, 5, &driver);
    set_io(
        &mut h.daemon,
        h.proxy,
        IO_POSITION,
        5,
        act::POSITION as u32,
        1688,
    );
    h.set_format(&video_format(format::BGRX, None, 64, 32, 60));
    h.use_buffers(2, 1 << data::MEM_FD);
    // Only the consumer is a target of a follower.
    h.peer.write_u32(act::SERVER_VERSION, 1);
    h.peer.write_u32(act::STATUS, act::NOT_TRIGGERED);
    h.peer.write_i32(act::PENDING, 1);
    add_mem(&mut h.daemon, MEM_PEER, &h.peer);
    let peer = h.peer_fd.try_clone().unwrap();
    set_activation(&mut h.daemon, h.proxy, PEER_ID, Some(peer), MEM_PEER);
    // start_node: a follower gets Start at once.
    h.start();
    assert_eq!(h.activation.read_u32(act::ACTIVE_DRIVER_ID), 7);

    let id = h.owner.with(|s| s.dequeue_buffer()).unwrap();
    h.owner
        .with(|s| s.queue_buffer(id, &FrameMeta::default()))
        .unwrap();
    // Not driving: nothing moves until the driver wakes the node.
    assert_eq!(h.io.read_i32(8), 0);
    h.activation.write_u32(act::STATUS, act::TRIGGERED);
    eventfd_signal(&h.node_fd);
    let activation = &h.activation;
    run_until(&h.event_loop, || {
        activation.read_u32(act::STATUS) == act::FINISHED
    });
    // process_node: the queued buffer went out (cycle 0 of the driver's
    // clock) and the consumer was triggered.
    assert_eq!(h.io.read_i32(8), STATUS_HAVE_DATA);
    assert_eq!(h.io.read_u32(12), id);
    assert_eq!(h.io.read_i32(0), 0);
    assert_eq!(h.peer.read_u32(act::STATUS), act::TRIGGERED);
    assert_eq!(eventfd_take(&h.peer_fd), Some(1));
}

#[test]
fn dmabuf_negotiation_with_a_modifier_probe() {
    let mut h = harness();
    // The owner probes the candidates and keeps the second one (as
    // gbm_bo_create_with_modifiers2 might), then fixes it.
    *h.owner.on_format.borrow_mut() = Some(Box::new(|stream, format| {
        if format.dont_fixate {
            let fixed = VideoFormat {
                drm_format: format::DRM_ARGB8888,
                spa_format: format::BGRA,
                modifiers: vec![format.modifier_choices[1]],
                dont_fixate: false,
            };
            let all = VideoFormat {
                modifiers: format.modifier_choices.clone(),
                dont_fixate: true,
                ..fixed.clone()
            };
            stream.update_formats(&[fixed, all, bgra_shm()]).unwrap();
        } else {
            stream
                .set_buffer_layout(BufferLayout {
                    blocks: 2,
                    size: 0,
                    stride: 0,
                })
                .unwrap();
        }
    }));
    h.bind();
    h.link();
    let dmabuf = VideoFormat {
        drm_format: format::DRM_ARGB8888,
        spa_format: format::BGRA,
        modifiers: vec![0x0100_0000_0000_0002, 0],
        dont_fixate: true,
    };
    h.owner
        .with(|s| s.update_formats(&[dmabuf, bgra_shm()]))
        .unwrap();
    let update = h
        .daemon
        .expect(&h.event_loop, h.proxy, node_method::PORT_UPDATE)
        .args();
    let (params, _) = update_params(&update, 4);
    let formats = with_id(&params, param::ENUM_FORMAT);
    assert_eq!(formats.len(), 2);
    // build_format: the format alone, the modifiers as a MANDATORY |
    // DONT_FIXATE enum with the first as default.
    assert_eq!(
        prop(&formats[0], format::VIDEO_FORMAT).unwrap().1,
        Pod::Id(format::BGRA)
    );
    let (flags, value) = prop(&formats[0], format::VIDEO_MODIFIER).unwrap();
    assert_eq!(flags, format::MANDATORY | format::DONT_FIXATE);
    match value {
        Pod::Choice(choice) => {
            assert_eq!(choice.choice_type, format::CHOICE_ENUM);
            assert_eq!(
                choice.items,
                vec![
                    Pod::Long(0x0100_0000_0000_0002),
                    Pod::Long(0x0100_0000_0000_0002),
                    Pod::Long(0)
                ]
            );
        }
        other => panic!("modifier {other:?}"),
    }
    h.daemon.clear();

    // PipeWire leaves the modifier to the producer.
    let update = h.set_format(&dont_fixate_format(
        format::BGRA,
        &[0x0100_0000_0000_0002, 0],
        64,
        32,
    ));
    let format = h.owner.formats.borrow()[0].clone();
    assert!(format.dont_fixate);
    assert_eq!(format.modifier_choices, vec![0x0100_0000_0000_0002, 0]);
    let (params, _) = update_params(&update, 4);
    // No Buffers yet; the fixed format leads the EnumFormats.
    assert!(with_id(&params, param::BUFFERS).is_empty());
    let formats = with_id(&params, param::ENUM_FORMAT);
    assert_eq!(formats.len(), 3);
    let (flags, value) = prop(&formats[0], format::VIDEO_MODIFIER).unwrap();
    assert_eq!(flags, format::MANDATORY);
    assert_eq!(value, Pod::Long(0));
    h.daemon.clear();

    // The fixed dmabuf format: Buffers with the owner's two blocks, no size
    // or stride, dataType 1 << SPA_DATA_DmaBuf.
    let update = h.set_format(&video_format(format::BGRA, Some(0), 64, 32, 60));
    let format = h.owner.formats.borrow()[1].clone();
    assert_eq!(format.modifier, Some(0));
    assert!(!format.dont_fixate);
    let (params, _) = update_params(&update, 4);
    let buffers = with_id(&params, param::BUFFERS);
    assert_eq!(buffers.len(), 1);
    assert_eq!(prop(&buffers[0], 2).unwrap().1, Pod::Int(2));
    assert!(prop(&buffers[0], 3).is_none());
    assert!(prop(&buffers[0], 4).is_none());
    match prop(&buffers[0], 6).unwrap().1 {
        Pod::Choice(choice) => assert_eq!(choice.items, vec![Pod::Int(1 << data::DMA_BUF)]),
        other => panic!("data type {other:?}"),
    }

    // dmabuf buffers: the owner's plane, a chunk size of 9 for a plane
    // without size (the portal), the second data without memory.
    *h.owner.plane.borrow_mut() = (256, 0);
    add_mem(&mut h.daemon, MEM_META, &h.meta);
    port_use_buffers(
        &mut h.daemon,
        h.proxy,
        ID_INVALID,
        BUFFERS_FLAG_ALLOC,
        &[BufferSpec {
            mem_id: MEM_META,
            offset: 0,
            size: 128,
            metas: vec![(meta::HEADER, 32)],
            datas: vec![
                (1 << data::DMA_BUF, ID_INVALID, 0, 0, 0),
                (1 << data::DMA_BUF, ID_INVALID, 0, 0, 0),
            ],
        }],
    );
    let buffers = h
        .daemon
        .expect(&h.event_loop, h.proxy, node_method::PORT_BUFFERS);
    assert_eq!(*h.owner.memories.borrow(), vec![BufferMemory::DmaBuf]);
    let args = buffers.args();
    assert_eq!(args[4], Pod::Int(2));
    assert_eq!(args[5], Pod::Id(data::DMA_BUF));
    assert_eq!(args[6], Pod::Fd(0));
    assert_eq!(args[7], Pod::Int(1));
    assert_eq!(args[10], Pod::Id(data::DMA_BUF));
    assert_eq!(args[11], Pod::Fd(i64::from(ID_INVALID)));
    assert_eq!(args[14], Pod::Int(0));
    assert_eq!(buffers.fds.len(), 1);
    assert_eq!(h.meta.read_u32(32 + 4), 9);
}

#[test]
fn renegotiation_removes_buffers() {
    let mut h = harness();
    h.streaming();
    assert!(h.owner.removed.borrow().is_empty());
    // A new size: the owner offers new formats, the daemon fixes a new
    // format, the old buffers go.
    h.owner
        .with(|s| s.update_video(128, 64, 30, &[bgra_shm()]))
        .unwrap();
    let update = h
        .daemon
        .expect(&h.event_loop, h.proxy, node_method::PORT_UPDATE)
        .args();
    let (params, _) = update_params(&update, 4);
    let formats = with_id(&params, param::ENUM_FORMAT);
    assert_eq!(
        prop(&formats[0], format::VIDEO_SIZE).unwrap().1,
        Pod::Rectangle {
            width: 128,
            height: 64
        }
    );
    h.daemon.clear();
    h.set_format(&video_format(format::BGRX, None, 128, 64, 30));
    assert_eq!(*h.owner.removed.borrow(), vec![0, 1]);
    assert_eq!(h.owner.with(|s| s.dequeue_buffer()), None);
    let format = h.owner.formats.borrow().last().cloned().unwrap();
    assert_eq!((format.width, format.height), (128, 64));
}

#[test]
fn pause_and_suspend() {
    let mut h = harness();
    h.streaming();
    command(&mut h.daemon, h.proxy, COMMAND_PAUSE);
    let owner = h.owner.clone();
    run_until(&h.event_loop, || {
        owner.last_state() == Some(StreamState::Paused)
    });
    // node_deactivate: the node is no longer scheduled.
    assert_eq!(h.activation.read_u32(act::STATUS), act::INACTIVE);
    h.start();
    command(&mut h.daemon, h.proxy, COMMAND_SUSPEND);
    // Suspend unsets the format (pw_impl_port_suspend): the buffers go.
    let owner = h.owner.clone();
    run_until(&h.event_loop, || owner.removed.borrow().len() == 2);
    assert_eq!(h.owner.last_state(), Some(StreamState::Paused));
}

#[test]
fn disconnect_destroys_the_node() {
    let mut h = harness();
    h.streaming();
    h.owner.with(|s| s.disconnect());
    assert_eq!(h.owner.last_state(), Some(StreamState::Unconnected));
    assert_eq!(*h.owner.removed.borrow(), vec![0, 1]);
    // set_active(false), then core.destroy(proxy).
    let active = h
        .daemon
        .expect(&h.event_loop, h.proxy, node_method::SET_ACTIVE);
    assert_eq!(active.args(), vec![Pod::Bool(false)]);
    let destroy = h.daemon.expect(&h.event_loop, 0, core_method::DESTROY);
    assert_eq!(destroy.args(), vec![Pod::Int(h.proxy as i32)]);
    h.owner.with(|s| {
        assert_eq!(s.node_id(), None);
        assert!(s.update_formats(&[bgra_shm()]).is_err());
    });
    // A second disconnect and the drop change nothing.
    h.owner.with(|s| s.disconnect());
    let states = h.owner.states.borrow().len();
    drop(h.owner.stream.borrow_mut().take());
    assert_eq!(h.owner.states.borrow().len(), states);
    assert!(h.remote.is_connected());
}

#[test]
fn errors_from_the_daemon() {
    let mut h = harness();
    h.bind();
    // An error about the node: the owner is told, the state stays.
    let b = body(|b| {
        b.int(h.proxy as i32);
        b.int(0);
        b.int(-22);
        b.string(Some("bad param"));
    });
    h.daemon.send(0, core_event::ERROR, b, Vec::new());
    let owner = h.owner.clone();
    run_until(&h.event_loop, || {
        owner.last_state() == Some(StreamState::Error)
    });
    assert_eq!(
        h.owner.states.borrow().last().unwrap().1.as_deref(),
        Some("bad param")
    );
    h.owner.with(|s| assert_eq!(s.state(), StreamState::Paused));
    // The core's broken pipe: unconnected.
    let b = body(|b| {
        b.int(0);
        b.int(0);
        b.int(-32);
        b.string(Some("connection error"));
    });
    h.daemon.send(0, core_event::ERROR, b, Vec::new());
    let owner = h.owner.clone();
    run_until(&h.event_loop, || {
        owner.last_state() == Some(StreamState::Unconnected)
    });
}

#[test]
fn the_daemon_going_away_unconnects() {
    let h = harness();
    let Harness {
        event_loop,
        daemon,
        owner,
        remote,
        ..
    } = h;
    daemon.close();
    run_until(&event_loop, || {
        owner.last_state() == Some(StreamState::Unconnected)
    });
    assert!(!remote.is_connected());
}

#[test]
fn removal_by_the_daemon_unconnects() {
    let mut h = harness();
    h.streaming();
    let b = body(|b| b.int(h.proxy as i32));
    h.daemon.send(0, core_event::REMOVE_ID, b, Vec::new());
    let owner = h.owner.clone();
    run_until(&h.event_loop, || {
        owner.last_state() == Some(StreamState::Unconnected)
    });
    assert_eq!(*h.owner.removed.borrow(), vec![0, 1]);
    // The node is gone on the daemon's side: nothing more is sent for it.
    let sent = h.daemon.settle(&h.event_loop);
    assert!(sent.iter().all(|m| m.id != h.proxy), "{sent:?}");
}

#[test]
fn ping_is_answered() {
    let mut h = harness();
    let b = body(|b| {
        b.int(0);
        b.int(5);
    });
    h.daemon.send(0, core_event::PING, b, Vec::new());
    let pong = h.daemon.expect(&h.event_loop, 0, core_method::PONG);
    assert_eq!(pong.args(), vec![Pod::Int(0), Pod::Int(5)]);
}

#[test]
fn unsupported_requests_are_errors() {
    let mut h = harness();
    // add_port: pw_proxy_error(-ENOTSUP, "add port not supported").
    let b = body(|b| {
        b.int(1);
        b.int(1);
        dict(b, &[]);
    });
    h.daemon.send(h.proxy, node_event::ADD_PORT, b, Vec::new());
    let error = h.daemon.expect(&h.event_loop, 0, core_method::ERROR);
    let args = error.args();
    assert_eq!(args[0], Pod::Int(h.proxy as i32));
    assert_eq!(args[2], Pod::Int(-95));
    assert_eq!(args[3], Pod::String("add port not supported".to_string()));
    // set_param of anything but Props/ProcessLatency.
    let b = body(|b| {
        b.id(param::BUFFERS);
        b.int(0);
        let object = b.push_object(types::OBJECT_PARAM_BUFFERS, param::BUFFERS);
        b.prop(1, 0);
        b.int(1);
        b.pop(object);
    });
    h.daemon.send(h.proxy, node_event::SET_PARAM, b, Vec::new());
    let error = h.daemon.expect(&h.event_loop, 0, core_method::ERROR);
    assert_eq!(
        error.args()[3],
        Pod::String(
            "node_set_param(Spa:Enum:ParamId:Buffers) failed: Operation not supported".to_string()
        )
    );
    // port_use_buffers on an unknown mix.
    port_use_buffers(&mut h.daemon, h.proxy, 5, 0, &[]);
    let error = h.daemon.expect(&h.event_loop, 0, core_method::ERROR);
    assert_eq!(
        error.args()[3],
        Pod::String("port_use_buffers(1:0:5) error: No such file or directory".to_string())
    );
}

#[test]
fn buffers_before_a_format_are_refused() {
    let mut h = harness();
    h.bind();
    add_mem(&mut h.daemon, MEM_META, &h.meta);
    port_use_buffers(
        &mut h.daemon,
        h.proxy,
        ID_INVALID,
        BUFFERS_FLAG_ALLOC,
        &[BufferSpec {
            mem_id: MEM_META,
            offset: 0,
            size: 64,
            metas: vec![],
            datas: vec![(1 << data::MEM_FD, ID_INVALID, 0, 0, 0)],
        }],
    );
    // pw_impl_port_use_buffers: -EIO while the port has no format.
    let error = h.daemon.expect(&h.event_loop, 0, core_method::ERROR);
    assert_eq!(error.args()[2], Pod::Int(-5));
    assert!(h.owner.added.borrow().is_empty());
}

#[test]
fn hypertk_core_cannot_host_the_stream() {
    let _event_loop = EventLoop::new_without_signals().expect("event loop");
    let (_daemon, fd) = Daemon::pair();
    let core = hypertk_pipewire::Core::from_fd(fd, Properties::new()).expect("core");
    let result = VideoStream::connect(&core, params(), StreamEvents::default());
    assert!(matches!(
        result,
        Err(hyperwm_pipewire_stream::Error::PipeWire(_))
    ));
}

#[test]
fn layout_after_negotiation_sets_buffers_again() {
    let mut h = harness();
    h.bind();
    h.link();
    h.set_format(&video_format(format::BGRX, None, 64, 32, 60));
    h.daemon.clear();
    h.owner
        .with(|s| {
            s.set_buffer_layout(BufferLayout {
                blocks: 1,
                size: 4096,
                stride: 128,
            })
        })
        .unwrap();
    let update = h
        .daemon
        .expect(&h.event_loop, h.proxy, node_method::PORT_UPDATE)
        .args();
    let (params, _) = update_params(&update, 4);
    let buffers = with_id(&params, param::BUFFERS);
    assert_eq!(buffers.len(), 1);
    assert_eq!(prop(&buffers[0], 3).unwrap().1, Pod::Int(4096));
    assert_eq!(prop(&buffers[0], 4).unwrap().1, Pod::Int(128));
}

#[test]
fn one_modifier_left_to_the_producer_is_probed() {
    let mut h = harness();
    h.bind();
    h.link();
    // the portal's build_format with one modifier: a DONT_FIXATE enum of the
    // default and the one value, not a fixed modifier, so that the portal
    // probes an allocation before fixing it.
    let dmabuf = VideoFormat {
        drm_format: format::DRM_ARGB8888,
        spa_format: format::BGRA,
        modifiers: vec![0x0100_0000_0000_0002],
        dont_fixate: true,
    };
    h.owner
        .with(|s| s.update_formats(&[dmabuf, bgra_shm()]))
        .unwrap();
    let update = h
        .daemon
        .expect(&h.event_loop, h.proxy, node_method::PORT_UPDATE)
        .args();
    let (params, _) = update_params(&update, 4);
    let formats = with_id(&params, param::ENUM_FORMAT);
    assert_eq!(formats.len(), 2);
    let (flags, value) = prop(&formats[0], format::VIDEO_MODIFIER).unwrap();
    assert_eq!(flags, format::MANDATORY | format::DONT_FIXATE);
    match value {
        Pod::Choice(choice) => {
            assert_eq!(choice.choice_type, format::CHOICE_ENUM);
            assert_eq!(
                choice.items,
                vec![
                    Pod::Long(0x0100_0000_0000_0002),
                    Pod::Long(0x0100_0000_0000_0002)
                ]
            );
        }
        other => panic!("modifier {other:?}"),
    }
    h.daemon.clear();

    // PipeWire hands the one candidate back to the producer: a valid choice
    // (default and one value, the portal's n_choice 2), no Buffers until the owner
    // fixed it.
    let update = h.set_format(&dont_fixate_format(
        format::BGRA,
        &[0x0100_0000_0000_0002],
        64,
        32,
    ));
    let format = h.owner.formats.borrow()[0].clone();
    assert!(format.dont_fixate);
    assert_eq!(format.modifier, Some(0x0100_0000_0000_0002));
    assert_eq!(format.modifier_choices, vec![0x0100_0000_0000_0002]);
    let (params, _) = update_params(&update, 4);
    assert!(with_id(&params, param::BUFFERS).is_empty());
}

#[test]
fn an_invalid_dont_fixate_choice_has_no_candidates() {
    let mut h = harness();
    h.bind();
    h.link();
    // A DONT_FIXATE choice with only its default (the portal: "invalid,
    // required at least default + fallback").
    let mut b = hypertk_pipewire::PodBuilder::new();
    let object = b.push_object(types::OBJECT_FORMAT, param::FORMAT);
    b.prop(format::VIDEO_FORMAT, 0);
    b.id(format::BGRA);
    b.prop(
        format::VIDEO_MODIFIER,
        format::MANDATORY | format::DONT_FIXATE,
    );
    let choice = b.push_choice(format::CHOICE_ENUM, 0);
    b.long(0);
    b.pop(choice);
    b.prop(format::VIDEO_SIZE, 0);
    b.rectangle(64, 32);
    b.pop(object);
    let pod = Pod::parse(&b.finish()).unwrap().0;
    h.set_format(&pod);
    let format = h.owner.formats.borrow()[0].clone();
    assert!(format.dont_fixate);
    assert!(format.modifier_choices.is_empty());
}

#[test]
fn flush_returns_queued_buffers() {
    let mut h = harness();
    h.bind();
    h.link();
    // A follower: queued buffers wait for the driver.
    let driver = Mem::new(4096);
    driver.write_u32(act::CLOCK_ID, 7);
    add_mem(&mut h.daemon, 5, &driver);
    set_io(
        &mut h.daemon,
        h.proxy,
        IO_POSITION,
        5,
        act::POSITION as u32,
        1688,
    );
    h.set_format(&video_format(format::BGRX, None, 64, 32, 60));
    h.use_buffers(1, 1 << data::MEM_FD);
    let id = h.owner.with(|s| s.dequeue_buffer()).unwrap();
    h.owner
        .with(|s| s.queue_buffer(id, &FrameMeta::default()))
        .unwrap();
    assert_eq!(h.owner.with(|s| s.dequeue_buffer()), None);
    h.owner.with(|s| s.flush());
    assert_eq!(h.owner.with(|s| s.dequeue_buffer()), Some(id));
}

#[test]
fn remote_disconnect_unconnects_streams() {
    let mut h = harness();
    h.bind();
    h.remote.disconnect();
    assert!(!h.remote.is_connected());
    assert_eq!(h.owner.last_state(), Some(StreamState::Unconnected));
    // The daemon sees the socket close.
    let deadline = std::time::Instant::now() + TIMEOUT;
    while !h.daemon.closed() {
        assert!(std::time::Instant::now() < deadline, "socket stays open");
        h.event_loop
            .dispatch(Some(std::time::Duration::from_millis(5)))
            .unwrap();
        h.daemon.poll();
    }
}

#[test]
fn the_generation_footer_is_echoed() {
    let mut h = harness();
    // A ping with the core's generation footer (protocol-footer.c:
    // Struct { Id FOOTER_CORE_OPCODE_GENERATION = 0, Struct { Long } }).
    let mut b = body(|b| {
        b.int(0);
        b.int(9);
    });
    let mut footer = hypertk_pipewire::PodBuilder::new();
    let outer = footer.push_struct();
    footer.id(0);
    let inner = footer.push_struct();
    footer.long(5);
    footer.pop(inner);
    footer.pop(outer);
    b.extend_from_slice(&footer.finish());
    h.daemon.send(0, core_event::PING, b, Vec::new());
    let pong = h.daemon.expect(&h.event_loop, 0, core_method::PONG);
    // The client's next message carries the generation it received.
    let (_, used) = Pod::parse(&pong.body).unwrap();
    let (footer, _) = Pod::parse(&pong.body[used..]).unwrap();
    assert_eq!(
        footer,
        Pod::Struct(vec![Pod::Id(0), Pod::Struct(vec![Pod::Long(5)])])
    );
}

#[test]
fn targets_can_be_removed() {
    let mut h = harness();
    h.streaming();
    // set_activation with SPA_ID_INVALID memory removes the consumer.
    set_activation(&mut h.daemon, h.proxy, PEER_ID, None, ID_INVALID);
    h.daemon.settle(&h.event_loop);
    let id = h.owner.with(|s| s.dequeue_buffer()).unwrap();
    h.owner
        .with(|s| s.queue_buffer(id, &FrameMeta::default()))
        .unwrap();
    // Only the driver itself is counted and triggered: it wakes itself.
    assert_eq!(eventfd_take(&h.peer_fd), None);
    let activation = &h.activation;
    run_until(&h.event_loop, || {
        activation.read_u32(act::STATUS) == act::FINISHED
    });
    // Removing an unknown target is an error (-ENOENT).
    set_activation(&mut h.daemon, h.proxy, 1234, None, ID_INVALID);
    let error = h.daemon.expect(&h.event_loop, 0, core_method::ERROR);
    assert_eq!(error.args()[2], Pod::Int(-2));
    assert_eq!(
        error.args()[3],
        Pod::String("set_activation: No such file or directory".to_string())
    );
}
