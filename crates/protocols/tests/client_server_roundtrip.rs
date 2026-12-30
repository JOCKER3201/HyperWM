// HyperWM integration test.
//
// Proves that the foundations work together: hyperwm-scanner generates both
// sides of every vendored XML (build.rs; the roundtrip uses wayland.xml and
// xdg-shell.xml), the server side runs on
// hyperwm-wayland-server with the hyperwm-utils pointer model, and the
// generated client side talks to it over a socketpair through the minimal
// runtime in tests/support/client_runtime.rs. The client gets the registry,
// binds wl_compositor, wl_shm and xdg_wm_base, creates a surface and an shm
// buffer in a memfd pool, attaches and commits, and every step ends with a
// wl_display.sync round trip. The server reads the committed pixels back
// through the SIGBUS-guarded shm pool.

// The generated client code names its runtime `::hyperwm_wayland_client`;
// until that crate exists, this test crate plays it.
extern crate self as hyperwm_wayland_client;

#[path = "support/client_runtime.rs"]
mod client_runtime;

pub use client_runtime::{Args, Fixed, Interface, Message, Proxy, RawArgument, proxy};

/// The generated client side (`<OUT_DIR>/client/*.rs`), one module per vendored
/// protocol.
pub mod client {
    include!(concat!(env!("OUT_DIR"), "/client_modules.rs"));
}

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};

use client_runtime::Connection;
use hyperwm_protocols::{wayland, xdg_shell};
use hyperwm_utils::memory::Sp;
use hyperwm_wayland_server::shm::{self, ShmPool};
use hyperwm_wayland_server::{Display, Global, Resource};

const WIDTH: i32 = 4;
const HEIGHT: i32 = 3;
const STRIDE: i32 = WIDTH * 4;
/// The buffer starts at a non-zero offset in the pool.
const OFFSET: i32 = 64;
const POOL_SIZE: i32 = OFFSET + STRIDE * HEIGHT;

fn pixel(x: i32, y: i32) -> u32 {
    0xff00_0000 | ((x as u32) << 16) | ((y as u32) << 8) | 0x42
}

/// What the server saw when a surface was committed.
#[derive(Debug, PartialEq)]
struct Commit {
    width: i32,
    height: i32,
    format: wayland::WlShmFormat,
    pixels: Vec<u32>,
}

/// The pool's mapping, shared by the pool wrapper and its buffers.
struct Pool(RefCell<ShmPool>);

/// `wl_buffer` contents (an shm buffer inside a pool).
struct ShmBuffer {
    pool: Rc<Pool>,
    offset: i32,
    width: i32,
    height: i32,
    stride: i32,
    format: wayland::WlShmFormat,
}

#[derive(Default)]
struct SurfaceState {
    pending: Option<Resource>,
}

/// The compositor side: owns every generated wrapper, and keeps them alive for
/// as long as the connection exists.
#[derive(Default)]
struct Server {
    globals: RefCell<Vec<Global>>,
    compositors: RefCell<Vec<Sp<wayland::WlCompositor>>>,
    surfaces: RefCell<Vec<Sp<wayland::WlSurface>>>,
    shms: RefCell<Vec<Sp<wayland::WlShm>>>,
    pools: RefCell<Vec<Sp<wayland::WlShmPool>>>,
    buffers: RefCell<Vec<Sp<wayland::WlBuffer>>>,
    wm_bases: RefCell<Vec<Sp<xdg_shell::XdgWmBase>>>,
    commits: RefCell<Vec<Commit>>,
    pongs: RefCell<Vec<u32>>,
}

/// Removes `object`'s wrapper from `list`; the wrapper drops after the borrow
/// ends (and, inside its own handler, after the dispatcher's pin).
fn erase<T: hyperwm_utils::memory::Object>(list: &RefCell<Vec<Sp<T>>>, object: &T) {
    let index = list.borrow().iter().position(|w| w.points_to(object));
    let removed = index.map(|i| list.borrow_mut().remove(i));
    drop(removed);
}

impl Server {
    fn install(display: &Display) -> Rc<Server> {
        let server = Rc::new(Server::default());
        let weak = Rc::downgrade(&server);
        let compositor = Global::create(
            display,
            &wayland::WL_COMPOSITOR_INTERFACE,
            wayland::WL_COMPOSITOR_INTERFACE.version,
            move |client, version, id| {
                let Some(server) = weak.upgrade() else { return };
                let resource = wayland::WlCompositor::new(client, version, id);
                let weak = weak.clone();
                resource.set_create_surface(move |r, id| {
                    if let Some(server) = weak.upgrade() {
                        Server::create_surface(&server, r, id);
                    }
                });
                server.compositors.borrow_mut().push(resource);
            },
        )
        .expect("wl_compositor global");

        let weak = Rc::downgrade(&server);
        let shm_global = Global::create(
            display,
            &wayland::WL_SHM_INTERFACE,
            wayland::WL_SHM_INTERFACE.version,
            move |client, version, id| {
                let Some(server) = weak.upgrade() else { return };
                let resource = wayland::WlShm::new(client, version, id);
                let weak = weak.clone();
                resource.set_create_pool(move |r, id, fd, size| {
                    if let Some(server) = weak.upgrade() {
                        Server::create_pool(&server, r, id, fd, size);
                    }
                });
                resource.send_format(wayland::WlShmFormat::ARGB8888);
                resource.send_format(wayland::WlShmFormat::XRGB8888);
                server.shms.borrow_mut().push(resource);
            },
        )
        .expect("wl_shm global");

        let weak = Rc::downgrade(&server);
        let wm_base = Global::create(
            display,
            &xdg_shell::XDG_WM_BASE_INTERFACE,
            xdg_shell::XDG_WM_BASE_INTERFACE.version,
            move |client, version, id| {
                let Some(server) = weak.upgrade() else { return };
                let resource = xdg_shell::XdgWmBase::new(client, version, id);
                let weak = weak.clone();
                resource.set_pong(move |_, serial| {
                    if let Some(server) = weak.upgrade() {
                        server.pongs.borrow_mut().push(serial);
                    }
                });
                server.wm_bases.borrow_mut().push(resource);
            },
        )
        .expect("xdg_wm_base global");

        server
            .globals
            .borrow_mut()
            .extend([compositor, shm_global, wm_base]);
        server
    }

    fn create_surface(server: &Rc<Server>, compositor: &wayland::WlCompositor, id: u32) {
        let surface = wayland::WlSurface::new(&compositor.client(), compositor.version(), id);
        surface.set_data(Rc::new(RefCell::new(SurfaceState::default())));
        surface.set_attach(|r, buffer, _x, _y| {
            let state = r
                .data::<Rc<RefCell<SurfaceState>>>()
                .expect("surface state");
            state.borrow_mut().pending = buffer.cloned();
        });
        let weak = Rc::downgrade(server);
        surface.set_commit(move |r| {
            if let Some(server) = weak.upgrade() {
                server.commit(r);
            }
        });
        let weak = Rc::downgrade(server);
        surface.set_destroy(move |r| {
            if let Some(server) = weak.upgrade() {
                erase(&server.surfaces, r);
            }
        });
        server.surfaces.borrow_mut().push(surface);
    }

    fn create_pool(server: &Rc<Server>, shm: &wayland::WlShm, id: u32, fd: OwnedFd, size: i32) {
        let pool = wayland::WlShmPool::new(&shm.client(), shm.version(), id);
        if size <= 0 {
            shm.error(wayland::WlShmError::INVALID_STRIDE, "invalid size");
            return;
        }
        let mapping = match ShmPool::map(fd, size as usize) {
            Ok(mapping) => Rc::new(Pool(RefCell::new(mapping))),
            Err(_) => {
                pool.error(wayland::WlShmError::INVALID_FD, "failed to mmap the pool");
                return;
            }
        };
        pool.set_data(mapping);
        let weak = Rc::downgrade(server);
        pool.set_create_buffer(move |p, id, offset, width, height, stride, format| {
            if let Some(server) = weak.upgrade() {
                server.create_buffer(p, id, offset, width, height, stride, format);
            }
        });
        let weak = Rc::downgrade(server);
        pool.set_destroy(move |p| {
            if let Some(server) = weak.upgrade() {
                erase(&server.pools, p);
            }
        });
        server.pools.borrow_mut().push(pool);
    }

    #[allow(clippy::too_many_arguments)]
    fn create_buffer(
        self: Rc<Self>,
        pool: &wayland::WlShmPool,
        id: u32,
        offset: i32,
        width: i32,
        height: i32,
        stride: i32,
        format: wayland::WlShmFormat,
    ) {
        let Some(mapping) = pool.data::<Rc<Pool>>() else {
            return;
        };
        let buffer = wayland::WlBuffer::new(&pool.client(), pool.version(), id);
        let end = offset as i64 + stride as i64 * height as i64;
        if offset < 0
            || width <= 0
            || height <= 0
            || stride < width * 4
            || end > mapping.0.borrow().len() as i64
        {
            pool.error(
                wayland::WlShmError::INVALID_STRIDE,
                "invalid buffer geometry",
            );
            return;
        }
        buffer.set_data(Rc::new(ShmBuffer {
            pool: mapping,
            offset,
            width,
            height,
            stride,
            format,
        }));
        let weak: Weak<Server> = Rc::downgrade(&self);
        buffer.set_destroy(move |b| {
            if let Some(server) = weak.upgrade() {
                erase(&server.buffers, b);
            }
        });
        self.buffers.borrow_mut().push(buffer);
    }

    fn commit(&self, surface: &wayland::WlSurface) {
        let state = surface
            .data::<Rc<RefCell<SurfaceState>>>()
            .expect("surface state");
        let Some(resource) = state.borrow_mut().pending.take() else {
            return;
        };
        let buffer = wayland::WlBuffer::from_resource(&resource);
        let Some(info) = buffer.data::<Rc<ShmBuffer>>() else {
            return;
        };
        let pool = info.pool.0.borrow();
        let mut pixels = Vec::with_capacity((info.width * info.height) as usize);
        shm::begin_access(&pool);
        for y in 0..info.height {
            for x in 0..info.width {
                let at = (info.offset + y * info.stride + x * 4) as usize;
                // SAFETY: create_buffer checked that the buffer lies inside
                // the mapping, and begin_access guards against the client
                // truncating the file underneath us.
                let px = unsafe { std::ptr::read_unaligned(pool.data().add(at).cast::<u32>()) };
                pixels.push(px);
            }
        }
        let fell_back = shm::end_access(&pool);
        assert!(!fell_back, "the client truncated the pool");
        self.commits.borrow_mut().push(Commit {
            width: info.width,
            height: info.height,
            format: info.format,
            pixels,
        });
        buffer.send_release();
    }
}

fn dispatch_server(display: &Display) {
    display
        .get_event_loop()
        .dispatch(0)
        .expect("server dispatch");
    display.flush_clients();
}

/// `wl_display_roundtrip`: sends `wl_display.sync` and pumps both ends until
/// the callback's `done` arrives.
fn roundtrip(
    display: &Display,
    conn: &Connection,
    wl_display: &client::wayland::CcWlDisplay,
) -> u32 {
    let proxy = wl_display.send_sync().expect("wl_display.sync");
    let callback_id = proxy.id();
    let callback = client::wayland::CcWlCallback::new(proxy);
    let done = Rc::new(Cell::new(None));
    let d = done.clone();
    callback.set_done(move |_, serial| d.set(Some(serial)));
    for _ in 0..100 {
        dispatch_server(display);
        conn.read_events().expect("client read");
        if let Some(serial) = done.get() {
            assert!(
                !conn.knows_id(callback_id),
                "wl_callback id not released by delete_id"
            );
            return serial;
        }
    }
    panic!("no wl_callback.done after 100 dispatches");
}

#[test]
fn client_binds_globals_and_commits_an_shm_buffer() {
    let display = Display::create().expect("display");
    let server = Server::install(&display);

    let (client_end, server_end) = UnixStream::pair().expect("socketpair");
    let server_client = display
        .create_client(OwnedFd::from(server_end))
        .expect("create_client");
    let conn = Connection::connect_to_fd(OwnedFd::from(client_end));
    let wl_display = client::wayland::CcWlDisplay::new(conn.display());

    // Registry.
    let registry =
        client::wayland::CcWlRegistry::new(wl_display.send_get_registry().expect("get_registry"));
    let globals = Rc::new(RefCell::new(Vec::<(u32, String, u32)>::new()));
    let g = globals.clone();
    registry.set_global(move |_, name, interface, version| {
        g.borrow_mut().push((name, interface.to_owned(), version))
    });
    roundtrip(&display, &conn, &wl_display);
    let find = |interface: &str| {
        let globals = globals.borrow();
        let (name, _, version) = globals
            .iter()
            .find(|(_, i, _)| i == interface)
            .unwrap_or_else(|| panic!("no {interface} global"));
        (*name, *version)
    };
    let (compositor_name, compositor_version) = find("wl_compositor");
    let (shm_name, shm_version) = find("wl_shm");
    let (wm_base_name, wm_base_version) = find("xdg_wm_base");
    assert_eq!(compositor_version, wayland::WL_COMPOSITOR_INTERFACE.version);
    assert_eq!(globals.borrow().len(), 3);

    // Bind.
    let compositor = client::wayland::CcWlCompositor::new(
        registry
            .send_bind(
                compositor_name,
                &client::wayland::WL_COMPOSITOR_INTERFACE,
                compositor_version,
            )
            .expect("bind wl_compositor"),
    );
    let shm = client::wayland::CcWlShm::new(
        registry
            .send_bind(shm_name, &client::wayland::WL_SHM_INTERFACE, shm_version)
            .expect("bind wl_shm"),
    );
    let formats = Rc::new(RefCell::new(Vec::new()));
    let f = formats.clone();
    shm.set_format(move |_, format| f.borrow_mut().push(format));
    let wm_base = client::xdg_shell::CcXdgWmBase::new(
        registry
            .send_bind(
                wm_base_name,
                &client::xdg_shell::XDG_WM_BASE_INTERFACE,
                wm_base_version,
            )
            .expect("bind xdg_wm_base"),
    );
    wm_base.set_ping(|base, serial| base.send_pong(serial));
    roundtrip(&display, &conn, &wl_display);
    assert_eq!(
        *formats.borrow(),
        [
            client::wayland::WlShmFormat::ARGB8888,
            client::wayland::WlShmFormat::XRGB8888
        ]
    );
    assert_eq!(server.compositors.borrow().len(), 1);
    assert_eq!(server.shms.borrow().len(), 1);

    // xdg_wm_base ping/pong across the generated xdg-shell modules.
    let serial = display.next_serial();
    server.wm_bases.borrow()[0].send_ping(serial);
    roundtrip(&display, &conn, &wl_display);
    // The client answered the ping while handling the events of that round
    // trip, after its sync request, so one more round trip delivers the pong.
    roundtrip(&display, &conn, &wl_display);
    assert_eq!(*server.pongs.borrow(), [serial]);

    // Surface and shm buffer in a memfd pool.
    let surface = client::wayland::CcWlSurface::new(
        compositor.send_create_surface().expect("create_surface"),
    );
    let memfd = rustix::fs::memfd_create("hyperwm-test-pool", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd_create");
    let mut file = File::from(memfd);
    let mut contents = vec![0u8; OFFSET as usize];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            contents.extend_from_slice(&pixel(x, y).to_ne_bytes());
        }
    }
    assert_eq!(contents.len(), POOL_SIZE as usize);
    file.write_all(&contents).expect("fill the pool");
    let pool = client::wayland::CcWlShmPool::new(
        shm.send_create_pool(file.as_fd(), POOL_SIZE)
            .expect("create_pool"),
    );
    drop(file); // the server holds its own fd now
    let buffer = client::wayland::CcWlBuffer::new(
        pool.send_create_buffer(
            OFFSET,
            WIDTH,
            HEIGHT,
            STRIDE,
            client::wayland::WlShmFormat::XRGB8888,
        )
        .expect("create_buffer"),
    );
    let released = Rc::new(Cell::new(0));
    let r = released.clone();
    buffer.set_release(move |_| r.set(r.get() + 1));

    // Attach, damage, commit.
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_damage_buffer(0, 0, WIDTH, HEIGHT);
    surface.send_commit();
    roundtrip(&display, &conn, &wl_display);

    let expected: Vec<u32> = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| pixel(x, y)))
        .collect();
    assert_eq!(
        *server.commits.borrow(),
        [Commit {
            width: WIDTH,
            height: HEIGHT,
            format: wayland::WlShmFormat::XRGB8888,
            pixels: expected
        }]
    );
    assert_eq!(released.get(), 1, "wl_buffer.release");
    assert_eq!(server.surfaces.borrow().len(), 1);
    assert_eq!(server.buffers.borrow().len(), 1);

    // Destructor requests: the server-side handlers drop their wrappers and
    // the core answers with delete_id.
    let buffer_id = buffer.proxy().expect("buffer proxy").id();
    buffer.send_destroy();
    pool.send_destroy();
    surface.send_destroy();
    roundtrip(&display, &conn, &wl_display);
    assert!(server.buffers.borrow().is_empty());
    assert!(server.pools.borrow().is_empty());
    assert!(server.surfaces.borrow().is_empty());
    assert!(
        !conn.knows_id(buffer_id),
        "wl_buffer id not released by delete_id"
    );

    assert_eq!(conn.protocol_error(), None);
    assert_eq!(conn.write_error(), None);
    assert!(server_client.is_alive());
    display.destroy();
}

#[test]
fn protocol_error_from_a_generated_handler_reaches_the_client() {
    let display = Display::create().expect("display");
    let server = Server::install(&display);
    let (client_end, server_end) = UnixStream::pair().expect("socketpair");
    let server_client = display
        .create_client(OwnedFd::from(server_end))
        .expect("create_client");
    let conn = Connection::connect_to_fd(OwnedFd::from(client_end));
    let wl_display = client::wayland::CcWlDisplay::new(conn.display());
    let registry =
        client::wayland::CcWlRegistry::new(wl_display.send_get_registry().expect("get_registry"));
    let shm_name = Rc::new(Cell::new(None));
    let s = shm_name.clone();
    registry.set_global(move |_, name, interface, _| {
        if interface == "wl_shm" {
            s.set(Some(name));
        }
    });
    roundtrip(&display, &conn, &wl_display);
    let shm = client::wayland::CcWlShm::new(
        registry
            .send_bind(
                shm_name.get().expect("wl_shm global"),
                &client::wayland::WL_SHM_INTERFACE,
                1,
            )
            .expect("bind wl_shm"),
    );

    // A pool of size 0 is rejected by the server handler with wl_shm.error.
    let memfd = rustix::fs::memfd_create("hyperwm-test-pool", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd_create");
    shm.send_create_pool(memfd.as_fd(), 0).expect("create_pool");
    for _ in 0..10 {
        dispatch_server(&display);
        if conn.read_events().is_err() || conn.protocol_error().is_some() {
            break;
        }
    }
    let (object, code, message) = conn.protocol_error().expect("wl_display.error");
    assert_eq!(object, shm.proxy().expect("wl_shm proxy").id());
    assert_eq!(code, u32::from(wayland::WlShmError::INVALID_STRIDE));
    assert_eq!(message, "invalid size");
    assert!(server.pools.borrow().is_empty());
    assert!(!server_client.is_alive(), "an errored client is destroyed");
    display.destroy();
}
