// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test helper (nested-backend): an in-process Wayland host compositor
// for the nested Wayland backend, and a test allocator whose buffers are
// memfds.
//
// The host is HyperWM's server core (hyperwm-wayland-server) on its own
// thread, listening on a private socket under CARGO_TARGET_TMPDIR, with the
// interface tables of hypertk-protocols. It implements just what the backend
// uses (wl_compositor, wl_surface, wl_region, wl_shm, wl_shm_pool,
// wl_buffer, wl_seat, wl_keyboard, wl_pointer, xdg_wm_base, xdg_surface,
// xdg_toplevel, zwp_linux_dmabuf_v1 with its params and default feedback),
// records every request in a `Record` the test reads, and sends events on
// the test's commands. Request and event numbers are those of the protocol
// XMLs (wayland.xml, xdg-shell.xml, linux-dmabuf-v1.xml). Nothing reaches
// the session's compositor, `$XDG_RUNTIME_DIR` or `/tmp`.

// Every test target compiles this module and uses a different part of it.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hypertk_protocols::{linux_dmabuf_v1, wayland, xdg_shell};
use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::{Backend, WaylandConnectFn};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BUFFER_CAPABILITY_NONE, buffer_base_destructor,
};
use hyperwm_backend::buffer::{BufferBase, BufferType, DmabufAttrs, IBuffer, ShmAttrs};
use hyperwm_drm::{DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_wayland_server::{
    Args, Client, Display, Fixed, Global, Interface, RawArgument, Resource,
};

// ------------------------------------------------------------ configuration

/// What the host offers.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// Globals by interface name and version, announced in this order.
    pub globals: Vec<(&'static str, u32)>,
    /// The `main_device` array of the default feedback (`None`: not sent).
    pub main_device: Option<Vec<u8>>,
    /// The format table (fourcc, modifier); empty: no `format_table` event.
    pub format_table: Vec<(u32, u64)>,
    /// Tranches: target device array and table indices.
    pub tranches: Vec<(Vec<u8>, Vec<u16>)>,
    /// `wl_seat.capabilities` sent on bind.
    pub seat_capabilities: u32,
    /// The toplevel size of the configure sent after a toplevel's first
    /// commit (0x0: the client chooses).
    pub initial_size: (i32, i32),
}

impl HostConfig {
    /// The five globals at the backend's versions, a format table of two
    /// linear formats and one vendor modifier, one tranche on `main_device`.
    pub fn new(main_device: u64) -> HostConfig {
        let device = main_device.to_ne_bytes().to_vec();
        HostConfig {
            globals: vec![
                ("wl_compositor", 6),
                ("wl_shm", 1),
                ("wl_seat", 9),
                ("xdg_wm_base", 6),
                ("zwp_linux_dmabuf_v1", 4),
            ],
            main_device: Some(device.clone()),
            format_table: vec![
                (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
                (hyperwm_drm::DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR),
                (DRM_FORMAT_XRGB8888, VENDOR_MODIFIER),
            ],
            tranches: vec![(device, vec![0, 1])],
            seat_capabilities: 0,
            initial_size: (0, 0),
        }
    }

    /// Replaces the version of a global, or removes it with `None`.
    pub fn with_global(mut self, name: &str, version: Option<u32>) -> HostConfig {
        match version {
            Some(v) => {
                for g in &mut self.globals {
                    if g.0 == name {
                        g.1 = v;
                    }
                }
            }
            None => self.globals.retain(|g| g.0 != name),
        }
        self
    }
}

/// A modifier that is not LINEAR (an Intel Y-tiled code), for the table.
pub const VENDOR_MODIFIER: u64 = 0x0100_0000_0000_0002;

// ------------------------------------------------------------ record

/// One `wl_surface.commit` as the host saw it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommitRecord {
    /// The attached buffer (index into `Record::buffers`); `Some(None)` is
    /// an explicit null attach, `None` no attach in this commit.
    pub attached: Option<Option<usize>>,
    pub damage: Vec<(i32, i32, i32, i32)>,
    pub damage_buffer: Vec<(i32, i32, i32, i32)>,
    /// `wl_surface.frame` requests in this commit.
    pub frames: usize,
}

/// A `wl_surface`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfaceRecord {
    pub commits: Vec<CommitRecord>,
    pub input_region: Option<Vec<(i32, i32, i32, i32)>>,
    pub buffer_scale: Option<i32>,
    pub buffer_transform: Option<i32>,
    pub destroyed: bool,
}

/// An `xdg_toplevel`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToplevelRecord {
    /// Index into `Record::surfaces`.
    pub surface: usize,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub destroyed: bool,
    pub xdg_surface_destroyed: bool,
}

/// One plane of a `zwp_linux_buffer_params_v1`.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaneRecord {
    /// `(st_dev, st_ino)` of the received fd.
    pub file: (u64, u64),
    pub plane_idx: u32,
    pub offset: u32,
    pub stride: u32,
    pub modifier: u64,
}

/// A `wl_buffer`.
#[derive(Clone, Debug, PartialEq)]
pub enum BufferKind {
    Dmabuf {
        planes: Vec<PlaneRecord>,
        width: i32,
        height: i32,
        format: u32,
        flags: u32,
    },
    Shm {
        pool_size: i32,
        offset: i32,
        width: i32,
        height: i32,
        stride: i32,
        format: u32,
        /// The pool's bytes at creation time.
        pixels: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BufferRecord {
    pub kind: BufferKind,
    pub destroyed: bool,
}

/// A `wl_pointer.set_cursor`.
#[derive(Clone, Debug, PartialEq)]
pub struct SetCursorRecord {
    pub serial: u32,
    /// Index into `Record::surfaces`.
    pub surface: Option<usize>,
    pub hotspot: (i32, i32),
}

/// Everything the host saw, in order.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub clients: usize,
    pub binds: Vec<(String, u32)>,
    pub surfaces: Vec<SurfaceRecord>,
    pub toplevels: Vec<ToplevelRecord>,
    pub acked_configures: Vec<u32>,
    pub sent_configures: Vec<u32>,
    pub pongs: Vec<u32>,
    pub params_created: usize,
    pub params_destroyed: usize,
    pub buffers: Vec<BufferRecord>,
    pub set_cursor: Vec<SetCursorRecord>,
    pub keyboards: usize,
    pub pointers: usize,
    pub keyboards_released: usize,
    pub pointers_released: usize,
    pub feedbacks: usize,
    /// The serial of the last `wl_pointer.enter` the host sent.
    pub enter_serial: u32,
    /// Frame callbacks waiting for `Command::FrameDone`.
    pub pending_frames: usize,
}

// ------------------------------------------------------------ commands

/// Events the test asks the host to send.
pub enum Command {
    /// `xdg_toplevel.configure(width, height, [])` then
    /// `xdg_surface.configure(serial)`.
    Configure {
        toplevel: usize,
        width: i32,
        height: i32,
    },
    /// `xdg_toplevel.close`.
    Close {
        toplevel: usize,
    },
    /// `wl_callback.done` on every committed frame callback.
    FrameDone,
    /// `wl_buffer.release`.
    Release {
        buffer: usize,
    },
    /// `xdg_wm_base.ping(serial)`.
    Ping(u32),
    /// `wl_seat.capabilities`.
    Capabilities(u32),
    /// `wl_pointer.enter` on a surface (a fresh serial).
    PointerEnter {
        surface: usize,
        x: f64,
        y: f64,
    },
    /// `wl_pointer.leave`.
    PointerLeave {
        surface: usize,
    },
    Motion {
        time: u32,
        x: f64,
        y: f64,
    },
    Button {
        time: u32,
        button: u32,
        pressed: bool,
    },
    Axis {
        time: u32,
        axis: u32,
        value: f64,
    },
    PointerFrame,
    Key {
        time: u32,
        key: u32,
        pressed: bool,
    },
    Modifiers {
        depressed: u32,
        latched: u32,
        locked: u32,
        group: u32,
    },
    /// A protocol error on a surface.
    PostError {
        surface: usize,
        code: u32,
    },
    /// `wl_registry.global_remove` of the global with this interface.
    RemoveGlobal(&'static str),
    /// Closes the client's connection.
    DisconnectClient,
}

// ------------------------------------------------------------ the host

/// The host compositor on its thread.
pub struct Host {
    pub socket: PathBuf,
    record: Arc<Mutex<Record>>,
    commands: Sender<Command>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    /// The socket `start(name, ..)` listens on:
    /// `<CARGO_TARGET_TMPDIR>/wl-host/<name>-<pid>/host-0`.
    pub fn socket_path(name: &str) -> PathBuf {
        // short paths: the socket path must fit sockaddr_un's 108 bytes
        Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("wl-host")
            .join(format!("{name}-{}", std::process::id()))
            .join("host-0")
    }

    /// Starts a host listening on `socket_path(name)`.
    pub fn start(name: &str, config: HostConfig) -> Host {
        let socket = Host::socket_path(name);
        let dir = socket.parent().expect("host directory").to_path_buf();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("host directory");

        let record = Arc::new(Mutex::new(Record::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let thread = {
            let record = record.clone();
            let stop = stop.clone();
            let dir = dir.clone();
            std::thread::spawn(move || run(config, &dir, record, rx, stop, ready_tx))
        };
        ready_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("host ready");

        Host {
            socket,
            record,
            commands,
            stop,
            thread: Some(thread),
        }
    }

    /// A connector for `BackendOptions::wayland_connect`.
    pub fn connector(&self) -> WaylandConnectFn {
        let socket = self.socket.clone();
        Rc::new(move || UnixStream::connect(&socket).map(OwnedFd::from))
    }

    pub fn record(&self) -> Record {
        self.record.lock().unwrap().clone()
    }

    pub fn send(&self, command: Command) {
        self.commands.send(command).expect("host alive");
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A rectangle as `x, y, width, height`.
type Rect = (i32, i32, i32, i32);

/// The host's objects (on its thread).
struct State {
    config: HostConfig,
    record: Arc<Mutex<Record>>,
    display: Display,
    globals: RefCell<Vec<(&'static str, Global)>>,
    surfaces: RefCell<Vec<Resource>>,
    pending: RefCell<Vec<CommitRecord>>,
    pending_callbacks: RefCell<Vec<Vec<Resource>>>,
    xdg_surfaces: RefCell<Vec<(Resource, usize)>>,
    toplevels: RefCell<Vec<(Resource, usize)>>,
    regions: RefCell<Vec<(Resource, Vec<Rect>)>>,
    buffers: RefCell<Vec<Resource>>,
    callbacks: RefCell<Vec<Resource>>,
    seats: RefCell<Vec<Resource>>,
    keyboards: RefCell<Vec<Resource>>,
    pointers: RefCell<Vec<Resource>>,
    wm_bases: RefCell<Vec<Resource>>,
    serial: Cell<u32>,
    format_table: Option<OwnedFd>,
}

impl State {
    fn rec(&self, f: impl FnOnce(&mut Record)) {
        f(&mut self.record.lock().unwrap());
    }

    fn next_serial(&self) -> u32 {
        self.serial.set(self.serial.get() + 1);
        self.serial.get()
    }

    fn surface_index(&self, resource: &Resource) -> Option<usize> {
        self.surfaces
            .borrow()
            .iter()
            .position(|s| s.id() == resource.id())
    }

    fn buffer_index(&self, resource: &Resource) -> Option<usize> {
        self.buffers
            .borrow()
            .iter()
            .position(|s| s.id() == resource.id() && s.is_alive())
    }
}

fn file_id(fd: &OwnedFd) -> (u64, u64) {
    let st = rustix::fs::fstat(fd).expect("fstat");
    (st.st_dev, st.st_ino)
}

fn run(
    config: HostConfig,
    dir: &Path,
    record: Arc<Mutex<Record>>,
    rx: Receiver<Command>,
    stop: Arc<AtomicBool>,
    ready: Sender<()>,
) {
    let display = Display::create().expect("host display");
    display.add_socket_in(dir, "host-0").expect("host socket");

    let format_table = (!config.format_table.is_empty()).then(|| {
        let fd = rustix::fs::memfd_create("format-table", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        let mut bytes = Vec::new();
        for (format, modifier) in &config.format_table {
            bytes.extend_from_slice(&format.to_ne_bytes());
            bytes.extend_from_slice(&[0; 4]);
            bytes.extend_from_slice(&modifier.to_ne_bytes());
        }
        rustix::io::pwrite(&fd, &bytes, 0).expect("format table");
        fd
    });

    let state = Rc::new(State {
        config: config.clone(),
        record,
        display: display.clone(),
        globals: RefCell::new(Vec::new()),
        surfaces: RefCell::new(Vec::new()),
        pending: RefCell::new(Vec::new()),
        pending_callbacks: RefCell::new(Vec::new()),
        xdg_surfaces: RefCell::new(Vec::new()),
        toplevels: RefCell::new(Vec::new()),
        regions: RefCell::new(Vec::new()),
        buffers: RefCell::new(Vec::new()),
        callbacks: RefCell::new(Vec::new()),
        seats: RefCell::new(Vec::new()),
        keyboards: RefCell::new(Vec::new()),
        pointers: RefCell::new(Vec::new()),
        wm_bases: RefCell::new(Vec::new()),
        serial: Cell::new(100),
        format_table,
    });

    for (name, version) in config.globals.clone() {
        let interface: &'static Interface = match name {
            "wl_compositor" => &wayland::WL_COMPOSITOR_INTERFACE,
            "wl_shm" => &wayland::WL_SHM_INTERFACE,
            "wl_seat" => &wayland::WL_SEAT_INTERFACE,
            "xdg_wm_base" => &xdg_shell::XDG_WM_BASE_INTERFACE,
            "zwp_linux_dmabuf_v1" => &linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
            other => panic!("the host has no {other}"),
        };
        let s = Rc::downgrade(&state);
        let global = Global::create(&display, interface, version, move |client, version, id| {
            let Some(s) = s.upgrade() else { return };
            bind(&s, client, interface, version, id);
        })
        .expect("global");
        state.globals.borrow_mut().push((name, global));
    }

    let _ = ready.send(());

    let event_loop = display.get_event_loop();
    while !stop.load(Ordering::SeqCst) {
        event_loop.dispatch(2).expect("host dispatch");
        state.rec(|r| r.clients = display.get_client_list().len());
        while let Ok(command) = rx.try_recv() {
            handle(&state, command);
        }
        display.flush_clients();
    }
    display.destroy_clients();
}

fn bind(s: &Rc<State>, client: &Client, interface: &'static Interface, version: u32, id: u32) {
    let resource = Resource::create(client, interface, version, id).expect("bind");
    s.rec(|r| r.binds.push((interface.name.to_string(), version)));
    let w = Rc::downgrade(s);
    match interface.name {
        "wl_compositor" => resource.set_dispatcher(move |res, opcode, args| {
            if let Some(s) = w.upgrade() {
                compositor_request(&s, res, opcode, args);
            }
        }),
        "wl_shm" => resource.set_dispatcher(move |res, opcode, args| {
            if let Some(s) = w.upgrade() {
                shm_request(&s, res, opcode, args);
            }
        }),
        "wl_seat" => {
            resource.set_dispatcher(move |res, opcode, args| {
                if let Some(s) = w.upgrade() {
                    seat_request(&s, res, opcode, args);
                }
            });
            // wl_seat.capabilities
            resource.post_event(0, vec![RawArgument::Uint(s.config.seat_capabilities)]);
            s.seats.borrow_mut().push(resource);
        }
        "xdg_wm_base" => {
            resource.set_dispatcher(move |res, opcode, args| {
                if let Some(s) = w.upgrade() {
                    wm_base_request(&s, res, opcode, args);
                }
            });
            s.wm_bases.borrow_mut().push(resource);
        }
        "zwp_linux_dmabuf_v1" => resource.set_dispatcher(move |res, opcode, args| {
            if let Some(s) = w.upgrade() {
                dmabuf_request(&s, res, opcode, args);
            }
        }),
        _ => unreachable!(),
    }
}

fn child(parent: &Resource, interface: &'static Interface, id: u32) -> Resource {
    let client = parent.client().expect("client");
    Resource::create(&client, interface, parent.version(), id).expect("child")
}

fn compositor_request(s: &Rc<State>, res: &Resource, opcode: u16, mut args: Args) {
    let w = Rc::downgrade(s);
    match opcode {
        // create_surface
        0 => {
            let surface = child(res, &wayland::WL_SURFACE_INTERFACE, args.new_id());
            surface.set_dispatcher(move |res, opcode, args| {
                if let Some(s) = w.upgrade() {
                    surface_request(&s, res, opcode, args);
                }
            });
            s.surfaces.borrow_mut().push(surface);
            s.pending.borrow_mut().push(CommitRecord::default());
            s.pending_callbacks.borrow_mut().push(Vec::new());
            s.rec(|r| r.surfaces.push(SurfaceRecord::default()));
        }
        // create_region
        1 => {
            let region = child(res, &wayland::WL_REGION_INTERFACE, args.new_id());
            region.set_dispatcher(move |res, opcode, mut args| {
                let Some(s) = w.upgrade() else { return };
                match opcode {
                    0 => res.destroy(),
                    // add
                    1 => {
                        let rect = (args.int(), args.int(), args.int(), args.int());
                        if let Some(entry) = s
                            .regions
                            .borrow_mut()
                            .iter_mut()
                            .find(|(r, _)| r.id() == res.id())
                        {
                            entry.1.push(rect);
                        }
                    }
                    _ => {}
                }
            });
            s.regions.borrow_mut().push((region, Vec::new()));
        }
        _ => {}
    }
}

fn surface_request(s: &Rc<State>, res: &Resource, opcode: u16, mut args: Args) {
    let Some(index) = s.surface_index(res) else {
        return;
    };
    match opcode {
        // destroy
        0 => {
            s.rec(|r| r.surfaces[index].destroyed = true);
            res.destroy();
        }
        // attach
        1 => {
            let buffer = args.object().and_then(|b| s.buffer_index(&b));
            s.pending.borrow_mut()[index].attached = Some(buffer);
        }
        // damage
        2 => {
            let rect = (args.int(), args.int(), args.int(), args.int());
            s.pending.borrow_mut()[index].damage.push(rect);
        }
        // frame
        3 => {
            let callback = child(res, &wayland::WL_CALLBACK_INTERFACE, args.new_id());
            s.pending_callbacks.borrow_mut()[index].push(callback);
            s.pending.borrow_mut()[index].frames += 1;
        }
        // set_input_region
        5 => {
            let region = args.object().and_then(|region| {
                s.regions
                    .borrow()
                    .iter()
                    .find(|(r, _)| r.id() == region.id())
                    .map(|(_, rects)| rects.clone())
            });
            s.rec(|r| r.surfaces[index].input_region = region);
        }
        // commit
        6 => {
            let commit = std::mem::take(&mut s.pending.borrow_mut()[index]);
            let callbacks = std::mem::take(&mut s.pending_callbacks.borrow_mut()[index]);
            s.callbacks.borrow_mut().extend(callbacks);
            let pending_frames = s.callbacks.borrow().len();
            let first = s.record.lock().unwrap().surfaces[index].commits.is_empty();
            s.rec(|r| {
                r.surfaces[index].commits.push(commit);
                r.pending_frames = pending_frames;
            });
            // the initial commit of a toplevel's surface gets the first configure
            if first {
                let toplevel = s
                    .toplevels
                    .borrow()
                    .iter()
                    .position(|(_, surface)| *surface == index);
                if let Some(toplevel) = toplevel {
                    let (w, h) = s.config.initial_size;
                    configure(s, toplevel, w, h);
                }
            }
        }
        // set_buffer_transform
        7 => {
            let t = args.int();
            s.rec(|r| r.surfaces[index].buffer_transform = Some(t));
        }
        // set_buffer_scale
        8 => {
            let scale = args.int();
            s.rec(|r| r.surfaces[index].buffer_scale = Some(scale));
        }
        // damage_buffer
        9 => {
            let rect = (args.int(), args.int(), args.int(), args.int());
            s.pending.borrow_mut()[index].damage_buffer.push(rect);
        }
        _ => {}
    }
}

fn configure(s: &State, toplevel: usize, width: i32, height: i32) {
    let (resource, xdg_surface) = {
        let toplevels = s.toplevels.borrow();
        let (resource, surface) = &toplevels[toplevel];
        let xdg = s
            .xdg_surfaces
            .borrow()
            .iter()
            .find(|(_, sfc)| sfc == surface)
            .map(|(r, _)| r.clone())
            .expect("xdg_surface");
        (resource.clone(), xdg)
    };
    // xdg_toplevel.configure(width, height, states)
    resource.post_event(
        0,
        vec![
            RawArgument::Int(width),
            RawArgument::Int(height),
            RawArgument::Array(Vec::new()),
        ],
    );
    let serial = s.next_serial();
    // xdg_surface.configure(serial)
    xdg_surface.post_event(0, vec![RawArgument::Uint(serial)]);
    s.rec(|r| r.sent_configures.push(serial));
}

fn shm_request(s: &Rc<State>, res: &Resource, opcode: u16, mut args: Args) {
    if opcode != 0 {
        return;
    }
    // create_pool(id, fd, size)
    let pool = child(res, &wayland::WL_SHM_POOL_INTERFACE, args.new_id());
    let fd = Rc::new(args.fd());
    let size = args.int();
    let w = Rc::downgrade(s);
    pool.set_dispatcher(move |res, opcode, mut args| {
        let Some(s) = w.upgrade() else { return };
        match opcode {
            // create_buffer(id, offset, width, height, stride, format)
            0 => {
                let buffer = child(res, &wayland::WL_BUFFER_INTERFACE, args.new_id());
                let (offset, width, height, stride, format) =
                    (args.int(), args.int(), args.int(), args.int(), args.uint());
                let mut pixels = vec![0u8; size.max(0) as usize];
                let _ = rustix::io::pread(&*fd, &mut pixels, 0);
                add_buffer(
                    &s,
                    buffer,
                    BufferKind::Shm {
                        pool_size: size,
                        offset,
                        width,
                        height,
                        stride,
                        format,
                        pixels,
                    },
                );
            }
            // destroy
            1 => res.destroy(),
            _ => {}
        }
    });
}

fn add_buffer(s: &Rc<State>, buffer: Resource, kind: BufferKind) {
    let w = Rc::downgrade(s);
    buffer.set_dispatcher(move |res, opcode, _args| {
        let Some(s) = w.upgrade() else { return };
        if opcode == 0 {
            if let Some(index) = s.buffer_index(res) {
                s.rec(|r| r.buffers[index].destroyed = true);
            }
            res.destroy();
        }
    });
    s.buffers.borrow_mut().push(buffer);
    s.rec(|r| {
        r.buffers.push(BufferRecord {
            kind,
            destroyed: false,
        })
    });
}

fn seat_request(s: &Rc<State>, res: &Resource, opcode: u16, mut args: Args) {
    let w = Rc::downgrade(s);
    match opcode {
        // get_pointer
        0 => {
            let pointer = child(res, &wayland::WL_POINTER_INTERFACE, args.new_id());
            pointer.set_dispatcher(move |res, opcode, mut args| {
                let Some(s) = w.upgrade() else { return };
                match opcode {
                    // set_cursor(serial, surface, hotspot_x, hotspot_y)
                    0 => {
                        let serial = args.uint();
                        let surface = args.object().and_then(|sfc| s.surface_index(&sfc));
                        let hotspot = (args.int(), args.int());
                        s.rec(|r| {
                            r.set_cursor.push(SetCursorRecord {
                                serial,
                                surface,
                                hotspot,
                            })
                        });
                    }
                    // release
                    1 => {
                        s.rec(|r| r.pointers_released += 1);
                        res.destroy();
                    }
                    _ => {}
                }
            });
            s.pointers.borrow_mut().push(pointer);
            s.rec(|r| r.pointers += 1);
        }
        // get_keyboard
        1 => {
            let keyboard = child(res, &wayland::WL_KEYBOARD_INTERFACE, args.new_id());
            keyboard.set_dispatcher(move |res, opcode, _args| {
                let Some(s) = w.upgrade() else { return };
                // release
                if opcode == 0 {
                    s.rec(|r| r.keyboards_released += 1);
                    res.destroy();
                }
            });
            s.keyboards.borrow_mut().push(keyboard);
            s.rec(|r| r.keyboards += 1);
        }
        _ => {}
    }
}

fn wm_base_request(s: &Rc<State>, res: &Resource, opcode: u16, mut args: Args) {
    let w = Rc::downgrade(s);
    match opcode {
        // get_xdg_surface(id, surface)
        2 => {
            let xdg_surface = child(res, &xdg_shell::XDG_SURFACE_INTERFACE, args.new_id());
            let surface = args
                .object()
                .and_then(|sfc| s.surface_index(&sfc))
                .expect("surface");
            xdg_surface.set_dispatcher(move |res, opcode, mut args| {
                let Some(s) = w.upgrade() else { return };
                xdg_surface_request(&s, res, opcode, &mut args, surface);
            });
            s.xdg_surfaces.borrow_mut().push((xdg_surface, surface));
        }
        // pong
        3 => {
            let serial = args.uint();
            s.rec(|r| r.pongs.push(serial));
        }
        _ => {}
    }
}

fn xdg_surface_request(
    s: &Rc<State>,
    res: &Resource,
    opcode: u16,
    args: &mut Args,
    surface: usize,
) {
    let w = Rc::downgrade(s);
    match opcode {
        // destroy
        0 => {
            for t in s.record.lock().unwrap().toplevels.iter_mut() {
                if t.surface == surface {
                    t.xdg_surface_destroyed = true;
                }
            }
            res.destroy();
        }
        // get_toplevel
        1 => {
            let toplevel = child(res, &xdg_shell::XDG_TOPLEVEL_INTERFACE, args.new_id());
            let index = s.toplevels.borrow().len();
            toplevel.set_dispatcher(move |res, opcode, mut args| {
                let Some(s) = w.upgrade() else { return };
                match opcode {
                    // destroy
                    0 => {
                        s.rec(|r| r.toplevels[index].destroyed = true);
                        res.destroy();
                    }
                    // set_title
                    2 => {
                        let title = args.string();
                        s.rec(|r| r.toplevels[index].title = title);
                    }
                    // set_app_id
                    3 => {
                        let app_id = args.string();
                        s.rec(|r| r.toplevels[index].app_id = app_id);
                    }
                    _ => {}
                }
            });
            s.toplevels.borrow_mut().push((toplevel, surface));
            s.rec(|r| {
                r.toplevels.push(ToplevelRecord {
                    surface,
                    ..ToplevelRecord::default()
                })
            });
        }
        // ack_configure
        4 => {
            let serial = args.uint();
            s.rec(|r| r.acked_configures.push(serial));
        }
        _ => {}
    }
}

fn dmabuf_request(s: &Rc<State>, res: &Resource, opcode: u16, mut args: Args) {
    let w = Rc::downgrade(s);
    match opcode {
        // create_params
        1 => {
            let params = child(
                res,
                &linux_dmabuf_v1::ZWP_LINUX_BUFFER_PARAMS_V1_INTERFACE,
                args.new_id(),
            );
            s.rec(|r| r.params_created += 1);
            let planes: Rc<RefCell<Vec<PlaneRecord>>> = Rc::default();
            params.set_dispatcher(move |res, opcode, mut args| {
                let Some(s) = w.upgrade() else { return };
                match opcode {
                    // destroy
                    0 => {
                        s.rec(|r| r.params_destroyed += 1);
                        res.destroy();
                    }
                    // add(fd, plane_idx, offset, stride, modifier_hi, modifier_lo)
                    1 => {
                        let fd = args.fd();
                        let (plane_idx, offset, stride, hi, lo) = (
                            args.uint(),
                            args.uint(),
                            args.uint(),
                            args.uint(),
                            args.uint(),
                        );
                        planes.borrow_mut().push(PlaneRecord {
                            file: file_id(&fd),
                            plane_idx,
                            offset,
                            stride,
                            modifier: ((hi as u64) << 32) | lo as u64,
                        });
                    }
                    // create_immed(buffer_id, width, height, format, flags)
                    3 => {
                        let buffer = child(res, &wayland::WL_BUFFER_INTERFACE, args.new_id());
                        let (width, height, format, flags) =
                            (args.int(), args.int(), args.uint(), args.uint());
                        let planes = planes.borrow().clone();
                        add_buffer(
                            &s,
                            buffer,
                            BufferKind::Dmabuf {
                                planes,
                                width,
                                height,
                                format,
                                flags,
                            },
                        );
                    }
                    _ => {}
                }
            });
        }
        // get_default_feedback
        2 => {
            let feedback = child(
                res,
                &linux_dmabuf_v1::ZWP_LINUX_DMABUF_FEEDBACK_V1_INTERFACE,
                args.new_id(),
            );
            feedback.set_dispatcher(|res, opcode, _args| {
                if opcode == 0 {
                    res.destroy();
                }
            });
            s.rec(|r| r.feedbacks += 1);
            if let Some(table) = &s.format_table {
                // format_table(fd, size)
                feedback.post_event(
                    1,
                    vec![
                        RawArgument::Fd(table.as_raw_fd()),
                        RawArgument::Uint((s.config.format_table.len() * 16) as u32),
                    ],
                );
            }
            if let Some(device) = &s.config.main_device {
                // main_device(array)
                feedback.post_event(2, vec![RawArgument::Array(device.clone())]);
            }
            for (device, indices) in &s.config.tranches {
                // tranche_target_device(array)
                feedback.post_event(4, vec![RawArgument::Array(device.clone())]);
                let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_ne_bytes()).collect();
                // tranche_formats(array)
                feedback.post_event(5, vec![RawArgument::Array(bytes)]);
                // tranche_flags(0)
                feedback.post_event(6, vec![RawArgument::Uint(0)]);
                // tranche_done
                feedback.post_event(3, Vec::new());
            }
            // done
            feedback.post_event(0, Vec::new());
        }
        _ => {}
    }
}

fn handle(s: &Rc<State>, command: Command) {
    match command {
        Command::Configure {
            toplevel,
            width,
            height,
        } => configure(s, toplevel, width, height),
        Command::Close { toplevel } => {
            let resource = s.toplevels.borrow()[toplevel].0.clone();
            // xdg_toplevel.close
            resource.post_event(1, Vec::new());
        }
        Command::FrameDone => {
            let callbacks = std::mem::take(&mut *s.callbacks.borrow_mut());
            for callback in callbacks {
                // wl_callback.done(time)
                callback.post_event(0, vec![RawArgument::Uint(16)]);
                callback.destroy();
            }
            s.rec(|r| r.pending_frames = 0);
        }
        Command::Release { buffer } => {
            let resource = s.buffers.borrow()[buffer].clone();
            if resource.is_alive() {
                // wl_buffer.release
                resource.post_event(0, Vec::new());
            }
        }
        Command::Ping(serial) => {
            for wm_base in s.wm_bases.borrow().iter() {
                // xdg_wm_base.ping
                wm_base.post_event(0, vec![RawArgument::Uint(serial)]);
            }
        }
        Command::Capabilities(caps) => {
            for seat in s.seats.borrow().iter() {
                seat.post_event(0, vec![RawArgument::Uint(caps)]);
            }
        }
        Command::PointerEnter { surface, x, y } => {
            let serial = s.next_serial();
            let surface = s.surfaces.borrow()[surface].id();
            for pointer in s.pointers.borrow().iter().filter(|p| p.is_alive()) {
                // wl_pointer.enter(serial, surface, x, y)
                pointer.post_event(
                    0,
                    vec![
                        RawArgument::Uint(serial),
                        RawArgument::Object(surface),
                        RawArgument::Fixed(Fixed::from_f64(x)),
                        RawArgument::Fixed(Fixed::from_f64(y)),
                    ],
                );
            }
            s.rec(|r| r.enter_serial = serial);
        }
        Command::PointerLeave { surface } => {
            let serial = s.next_serial();
            let surface = s.surfaces.borrow()[surface].id();
            for pointer in s.pointers.borrow().iter().filter(|p| p.is_alive()) {
                // wl_pointer.leave(serial, surface)
                pointer.post_event(
                    1,
                    vec![RawArgument::Uint(serial), RawArgument::Object(surface)],
                );
            }
        }
        Command::Motion { time, x, y } => {
            for pointer in s.pointers.borrow().iter().filter(|p| p.is_alive()) {
                // wl_pointer.motion(time, x, y)
                pointer.post_event(
                    2,
                    vec![
                        RawArgument::Uint(time),
                        RawArgument::Fixed(Fixed::from_f64(x)),
                        RawArgument::Fixed(Fixed::from_f64(y)),
                    ],
                );
            }
        }
        Command::Button {
            time,
            button,
            pressed,
        } => {
            let serial = s.next_serial();
            for pointer in s.pointers.borrow().iter().filter(|p| p.is_alive()) {
                // wl_pointer.button(serial, time, button, state)
                pointer.post_event(
                    3,
                    vec![
                        RawArgument::Uint(serial),
                        RawArgument::Uint(time),
                        RawArgument::Uint(button),
                        RawArgument::Uint(pressed as u32),
                    ],
                );
            }
        }
        Command::Axis { time, axis, value } => {
            for pointer in s.pointers.borrow().iter().filter(|p| p.is_alive()) {
                // wl_pointer.axis(time, axis, value)
                pointer.post_event(
                    4,
                    vec![
                        RawArgument::Uint(time),
                        RawArgument::Uint(axis),
                        RawArgument::Fixed(Fixed::from_f64(value)),
                    ],
                );
            }
        }
        Command::PointerFrame => {
            for pointer in s.pointers.borrow().iter().filter(|p| p.is_alive()) {
                // wl_pointer.frame
                pointer.post_event(5, Vec::new());
            }
        }
        Command::Key { time, key, pressed } => {
            let serial = s.next_serial();
            for keyboard in s.keyboards.borrow().iter().filter(|k| k.is_alive()) {
                // wl_keyboard.key(serial, time, key, state)
                keyboard.post_event(
                    3,
                    vec![
                        RawArgument::Uint(serial),
                        RawArgument::Uint(time),
                        RawArgument::Uint(key),
                        RawArgument::Uint(pressed as u32),
                    ],
                );
            }
        }
        Command::Modifiers {
            depressed,
            latched,
            locked,
            group,
        } => {
            let serial = s.next_serial();
            for keyboard in s.keyboards.borrow().iter().filter(|k| k.is_alive()) {
                // wl_keyboard.modifiers(serial, depressed, latched, locked, group)
                keyboard.post_event(
                    4,
                    vec![
                        RawArgument::Uint(serial),
                        RawArgument::Uint(depressed),
                        RawArgument::Uint(latched),
                        RawArgument::Uint(locked),
                        RawArgument::Uint(group),
                    ],
                );
            }
        }
        Command::PostError { surface, code } => {
            let resource = s.surfaces.borrow()[surface].clone();
            resource.post_error(code, "the test host refuses this surface");
        }
        Command::RemoveGlobal(name) => {
            let global = s
                .globals
                .borrow()
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, g)| g.clone());
            if let Some(global) = global {
                global.remove();
            }
        }
        Command::DisconnectClient => {
            for client in s.display.get_client_list() {
                client.destroy();
            }
        }
    }
}

// ------------------------------------------------------------ pumping the backend

/// Dispatches every readable poll fd of the backend once (the compositor's
/// event loop).
pub fn pump(backend: &Backend) {
    for pfd in backend.get_poll_fds() {
        if fd_readable(pfd.fd)
            && let Some(on_signal) = pfd.on_signal.clone()
        {
            on_signal();
        }
    }
}

/// Pumps the backend until `f` holds or five seconds pass.
pub fn pump_until(backend: &Backend, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        pump(backend);
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

/// Pumps the backend for `duration` (to show that nothing happens).
pub fn pump_for(backend: &Backend, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        pump(backend);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn fd_readable(fd: RawFd) -> bool {
    if fd < 0 {
        return false;
    }
    // SAFETY: the backend keeps its poll fds open while it lives.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    let mut fds = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let zero = rustix::time::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(rustix::event::poll(&mut fds, Some(&zero)), Ok(n) if n > 0)
}

// ------------------------------------------------------------ test allocator and buffers

/// A buffer backed by a memfd: a dmabuf of one linear plane, or an shm
/// buffer with a data pointer.
pub struct MemBuffer {
    base: BufferBase,
    pub fd: OwnedFd,
    pub dmabuf: Option<DmabufAttrs>,
    pub shm: Option<ShmAttrs>,
    pixels: Mut<Vec<u8>>,
}

impl MemBuffer {
    /// A linear XRGB-style dmabuf of `size` with `format`.
    pub fn dmabuf(size: Vector2D, format: u32, modifier: u64) -> MemBuffer {
        let stride = size.x as u32 * 4;
        let len = stride as u64 * size.y as u64;
        let fd = rustix::fs::memfd_create("test-dmabuf", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        rustix::fs::ftruncate(&fd, len).expect("ftruncate");
        let attrs = DmabufAttrs {
            success: true,
            size,
            format,
            modifier,
            planes: 1,
            offsets: [0; 4],
            strides: [stride, 0, 0, 0],
            fds: [fd.as_raw_fd(), -1, -1, -1],
        };
        let base = BufferBase::default();
        base.size.set(size);
        MemBuffer {
            base,
            fd,
            dmabuf: Some(attrs),
            shm: None,
            pixels: Mut::new(Vec::new()),
        }
    }

    /// An shm buffer of `size` whose pixels are `pixels`.
    pub fn shm(size: Vector2D, format: u32, pixels: Vec<u8>) -> MemBuffer {
        let fd =
            rustix::fs::memfd_create("test-shm", rustix::fs::MemfdFlags::CLOEXEC).expect("memfd");
        let base = BufferBase::default();
        base.size.set(size);
        MemBuffer {
            base,
            shm: Some(ShmAttrs {
                success: true,
                fd: fd.as_raw_fd(),
                format,
                size,
                stride: size.x as i32 * 4,
                offset: 0,
            }),
            fd,
            dmabuf: None,
            pixels: Mut::new(pixels),
        }
    }

    pub fn file_id(&self) -> (u64, u64) {
        file_id(&self.fd)
    }
}

impl Object for MemBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(MemBuffer: dyn IBuffer);

impl IBuffer for MemBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        if self.shm.is_some() {
            BUFFER_CAPABILITY_DATAPTR
        } else {
            BUFFER_CAPABILITY_NONE
        }
    }
    fn type_(&self) -> BufferType {
        if self.shm.is_some() {
            BufferType::Shm
        } else {
            BufferType::Dmabuf
        }
    }
    fn update(&self, _damage: &Region) {}
    fn is_synchronous(&self) -> bool {
        self.shm.is_some()
    }
    fn good(&self) -> bool {
        true
    }
    fn dmabuf(&self) -> DmabufAttrs {
        self.dmabuf.clone().unwrap_or_default()
    }
    fn shm(&self) -> ShmAttrs {
        self.shm.clone().unwrap_or_default()
    }
    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        let mut pixels = self.pixels.borrow_mut(); // leaf
        let format = self.shm.as_ref().map_or(DRM_FORMAT_INVALID, |s| s.format);
        (pixels.as_mut_ptr(), format, pixels.len())
    }
}

/// An allocator of `MemBuffer` dmabufs; it closes the DRM fd it is given.
pub struct MemAllocator {
    backend: Wp<Backend>,
    drm_fd: OwnedFd,
    pub acquired: Mut<Vec<Wp<dyn IBuffer>>>,
}

impl Object for MemAllocator {}
hyperwm_utils::impl_castable!(MemAllocator: dyn IAllocator);

impl IAllocator for MemAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_XRGB8888
        } else {
            params.format
        };
        let buffer = hyperwm_utils::upcast!(
            make_shared(MemBuffer::dmabuf(
                params.size,
                format,
                DRM_FORMAT_MOD_LINEAR
            )),
            dyn IBuffer
        );
        self.acquired.push(buffer.downgrade());
        buffer
    }
    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }
    fn drm_fd(&self) -> RawFd {
        self.drm_fd.as_raw_fd()
    }
    fn type_(&self) -> AllocatorType {
        AllocatorType::Vulkan
    }
}

/// A `primary_allocator_factory` creating a `MemAllocator`; the created
/// allocator is also stored in `slot`.
pub fn mem_allocator_factory(
    slot: Rc<RefCell<Sp<MemAllocator>>>,
) -> hyperwm_backend::backend::PrimaryAllocatorFactory {
    Rc::new(move |fd, backend| {
        // SAFETY: `Backend::start` hands the reopened node to the factory, which owns it.
        let drm_fd = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
        let allocator = make_shared(MemAllocator {
            backend,
            drm_fd,
            acquired: Mut::new(Vec::new()),
        });
        *slot.borrow_mut() = allocator.clone();
        hyperwm_utils::upcast!(allocator, dyn IAllocator)
    })
}

/// The fd of a borrowed `AsFd` as `(st_dev, st_ino)`.
pub fn file_id_of(fd: impl AsFd) -> (u64, u64) {
    let st = rustix::fs::fstat(fd).expect("fstat");
    (st.st_dev, st.st_ino)
}
