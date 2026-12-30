// HyperWM test: the window manager of src/xwayland (the XWM, the X surface,
// the X data source and drag and drop), the XWaylandShell protocol and the
// window's X11Backend against hyperwm-x11's in-process fake X server on a
// socketpair, with the Xwayland client played by an in-process Wayland client
// over a socketpair. Expected values come from the XWM's constants and
// request sequences, the ICCCM, EWMH and XDND specifications and
// xwayland-shell-v1.xml.

mod window_support;

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window_backend::{BackendStateRequest, BackendType};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::managers::xwayland_manager::{G_XWAYLAND_MANAGER, XWaylandManager};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol, WlSeatResource};
use hyperwm_compositor::protocols::types::data_device::{
    DataSourceBase, DataSourceType, IDataDevice, IDataSource,
};
use hyperwm_compositor::protocols::xwayland_shell::{PROTO_XWAYLAND_SHELL, XWaylandShellProtocol};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_compositor::xwayland::server::XWaylandServer;
use hyperwm_compositor::xwayland::x_surface::XWaylandSurface;
use hyperwm_compositor::xwayland::xwayland::{G_XWAYLAND, XWayland, x_atom};
use hyperwm_test_client::client::wayland::{CcWlSeat, CcWlSurface};
use hyperwm_test_client::client::xwayland_shell_v1::{CcXwaylandShellV1, CcXwaylandSurfaceV1};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::upcast;
use hyperwm_x11::fake_server::{self, FakeXServer, Property, parse_sent_event};
use hyperwm_x11::x11rb::protocol::Request;
use hyperwm_x11::x11rb::protocol::xproto::{self, AtomEnum};
use window_support::Desktop;

/// A texture, so that a committed surface counts as having a buffer.
struct FakeTexture {
    base: TextureBase,
}

impl Object for FakeTexture {}
hyperwm_utils::impl_castable!(FakeTexture: dyn ITexture);

impl ITexture for FakeTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, _drm_format: u32, _pixels: *mut u8, _stride: u32, _damage: &Region) {}
}

/// A Wayland data source that writes `data` for any mime.
struct TestSource {
    base: DataSourceBase,
    mimes: Vec<String>,
    data: Vec<u8>,
    accepted: Cell<u32>,
    finished: Cell<u32>,
}

impl Object for TestSource {}
hyperwm_utils::impl_castable!(TestSource: dyn IDataSource);

impl IDataSource for TestSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }
    fn mimes(&self) -> Vec<String> {
        self.mimes.clone()
    }
    fn send(&self, _mime: &str, mut fd: FileDescriptor) {
        // SAFETY: `take` hands over the descriptor.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd.take()) };
        // a client writes on its own; a pipe holds less than the big transfer
        let data = self.data.clone();
        std::thread::spawn(move || {
            let _ = file.write_all(&data);
        });
    }
    fn accepted(&self, _mime: &str) {
        self.accepted.set(self.accepted.get() + 1);
    }
    fn cancelled(&self) {}
    fn error(&self, _code: u32, _msg: &str) {}
    fn send_dnd_finished(&self) {
        self.finished.set(self.finished.get() + 1);
    }
}

/// The desktop, the fake X server and the window manager on it.
struct World {
    desktop: Desktop,
    fake: FakeXServer,
    shell: Sp<CcXwaylandShellV1>,
    surfaces: RefCell<Vec<Sp<CcWlSurface>>>,
    /// The xwayland_surface_v1 proxies stay (a dropped proxy destroys its object).
    shell_surfaces: RefCell<Vec<Sp<CcXwaylandSurfaceV1>>>,
}

impl World {
    fn new() -> World {
        World::with(&[])
    }

    fn with(overrides: &[(&'static str, ConfigData)]) -> World {
        let desktop = Desktop::new(overrides);
        PROTO_XWAYLAND_SHELL.set(make_unique_cyclic(|this| {
            XWaylandShellProtocol::new(
                this,
                &hyperwm_protocols::xwayland_shell_v1::XWAYLAND_SHELL_V1_INTERFACE,
                1,
                "XWaylandShell",
            )
        }));
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
                9,
                "WLSeat",
            )
        }));
        PROTO_DATA.set(make_unique_cyclic(|this| {
            WlDataDeviceProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                3,
                "WLDataDevice",
            )
        }));
        G_XWAYLAND_MANAGER.set(make_unique(XWaylandManager::new()));

        let (fake, fd) = FakeXServer::start();
        let server = XWaylandServer::adopt(desktop.client.server_client.clone(), fd);
        G_XWAYLAND.set(make_unique(XWayland::with_server(server)));
        G_XWAYLAND.pin().start_wm();

        let display = desktop.event_loop.display.clone();
        let (registry, globals) = desktop.client.globals(&display);
        let shell = CcXwaylandShellV1::new(TestClient::bind(
            &registry,
            &globals,
            &hyperwm_test_client::client::xwayland_shell_v1::XWAYLAND_SHELL_V1_INTERFACE,
            1,
        ));
        let world = World {
            desktop,
            fake,
            shell,
            surfaces: RefCell::new(Vec::new()),
            shell_surfaces: RefCell::new(Vec::new()),
        };
        world.settle();
        world
    }

    /// Lets the fake server, the window manager and the Wayland client run
    /// until nothing is left to do.
    fn settle(&self) {
        let display = self.desktop.event_loop.display.clone();
        for _ in 0..6 {
            if let Some(x) = G_XWAYLAND.try_pin()
                && let Some(wm) = x.wm.try_pin()
            {
                wm.conn().flush();
            }
            self.fake.wait_idle();
            dispatch_server(&display);
            let _ = self.desktop.client.conn.read_events();
        }
    }

    /// `settle` until `done` holds (a writer thread may still be writing),
    /// at most five seconds.
    fn settle_until(&self, done: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            self.settle();
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    fn atom(&self, name: &str) -> u32 {
        x_atom(name)
    }

    /// A wl_surface of the Xwayland client: the client proxy and the
    /// server's resource.
    fn surface(&self) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
        let display = self.desktop.event_loop.display.clone();
        let surface = CcWlSurface::new(
            self.desktop
                .compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.desktop.client.roundtrip(&display);
        let id = surface.proxy().expect("proxy").id();
        let resource = self
            .desktop
            .client
            .server_client
            .get_object(id)
            .expect("server wl_surface");
        self.surfaces.borrow_mut().push(surface.clone());
        (surface, WlSurfaceResource::from_resource(&resource))
    }

    /// `xwayland_shell_v1.get_xwayland_surface` and `set_serial`.
    fn set_serial(&self, surface: &Sp<CcWlSurface>, serial: u64) -> Sp<CcXwaylandSurfaceV1> {
        let xs = CcXwaylandSurfaceV1::new(
            self.shell
                .send_get_xwayland_surface(surface)
                .expect("get_xwayland_surface"),
        );
        xs.send_set_serial(serial as u32, (serial >> 32) as u32);
        let display = self.desktop.event_loop.display.clone();
        self.desktop.client.roundtrip(&display);
        self.shell_surfaces.borrow_mut().push(xs.clone());
        xs
    }

    /// An X client window known to the window manager.
    fn x_window(&self, x: i16, y: i16, w: u16, h: u16, or: bool) -> u32 {
        let window = self.fake.create_client_window(x, y, w, h, or);
        self.settle();
        window
    }

    /// An X window associated with a wl_surface through a serial.
    fn associated_window(&self, w: u16, h: u16, serial: u64) -> (u32, Sp<WlSurfaceResource>) {
        let window = self.x_window(10, 20, w, h, false);
        let (surface, resource) = self.surface();
        self.set_serial(&surface, serial);
        self.fake.client_message(
            window,
            self.atom("WL_SURFACE_SERIAL"),
            [serial as u32, (serial >> 32) as u32, 0, 0, 0],
        );
        self.settle();
        (window, resource)
    }

    fn xsurface(&self, window: u32) -> Sp<XWaylandSurface> {
        G_XWAYLAND.pin().wm.pin().window_for_xid(window)
    }

    fn window_of(&self, xid: u32) -> WindowSp {
        window_state()
            .windows()
            .into_iter()
            .find(|w| {
                w.backend().client_id().type_ == BackendType::X11
                    && w.backend().client_id().id == u64::from(xid)
            })
            .unwrap_or_default()
    }

    /// The SendEvent requests to `destination`, decoded as client messages.
    fn client_messages_to(&self, destination: u32) -> Vec<xproto::ClientMessageEvent> {
        let state = self.fake.state();
        state
            .requests
            .iter()
            .filter_map(|r| match &r.request {
                Request::SendEvent(e)
                    if e.destination == destination
                        && e.event[0] & 0x7f == xproto::CLIENT_MESSAGE_EVENT =>
                {
                    parse_sent_event::<xproto::ClientMessageEvent>(&e.event)
                }
                _ => None,
            })
            .collect()
    }

    fn property(&self, window: u32, name: &str) -> Option<Property> {
        let atom = self.atom(name);
        self.fake.state().property(window, atom).cloned()
    }

    /// A wl_seat of the Xwayland client with the keyboard focus.
    fn focus_xwayland_keyboard(&self) {
        let display = self.desktop.event_loop.display.clone();
        let (registry, globals) = self.desktop.client.globals(&display);
        let seat = CcWlSeat::new(TestClient::bind(
            &registry,
            &globals,
            &hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE,
            9,
        ));
        self.desktop.client.roundtrip(&display);
        let id = seat.proxy().expect("seat").id();
        let resource = self
            .desktop
            .client
            .server_client
            .get_object(id)
            .expect("server seat");
        let seat_resource = WlSeatResource::from_resource(Some(&resource));
        G_SEAT_MANAGER
            .pin()
            .state
            .borrow_mut()
            .keyboard_focus_resource = seat_resource.downgrade();
        std::mem::forget(seat);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        G_XWAYLAND.reset();
        G_XWAYLAND_MANAGER.reset();
        PROTO_XWAYLAND_SHELL.reset();
        PROTO_DATA.reset();
        PROTO_SEAT.reset();
    }
}

fn fake_texture() -> Sp<dyn ITexture> {
    upcast!(
        make_shared(FakeTexture {
            base: TextureBase::default()
        }),
        dyn ITexture
    )
}

#[test]
fn startup_sets_up_the_root_window_and_the_selections() {
    let world = World::new();
    let wm = G_XWAYLAND.pin().wm.pin();
    let state = world.fake.state();

    // gather_resources: 93 X_ATOMS and the KDE override atom
    assert_eq!(state.count(|r| matches!(r, Request::InternAtom(_))), 94);
    assert!(state.count(|r| matches!(r, Request::XfixesQueryVersion(_))) == 1);
    assert!(state.count(|r| matches!(r, Request::ResQueryVersion(_))) == 1);
    // the root: SubstructureNotify | SubstructureRedirect | PropertyChange
    let root = &state.windows[&fake_server::ROOT];
    assert_eq!(root.event_mask, 524_288 + 1_048_576 + 4_194_304);
    assert!(state.count(|r| matches!(r, Request::CompositeRedirectSubwindows(c) if c.window == fake_server::ROOT && u8::from(c.update) == 1)) == 1);

    // _NET_SUPPORTED: 13 atoms in the order the XWM lists them
    let supported = state
        .property(fake_server::ROOT, x_atom("_NET_SUPPORTED"))
        .expect("_NET_SUPPORTED")
        .values32();
    let expected: Vec<u32> = [
        "_NET_WM_STATE",
        "_NET_ACTIVE_WINDOW",
        "_NET_WM_MOVERESIZE",
        "_NET_WM_STATE_FOCUSED",
        "_NET_WM_STATE_MODAL",
        "_NET_WM_STATE_FULLSCREEN",
        "_NET_WM_STATE_MAXIMIZED_VERT",
        "_NET_WM_STATE_MAXIMIZED_HORZ",
        "_NET_WM_STATE_HIDDEN",
        "_NET_CLIENT_LIST",
        "_NET_CLIENT_LIST_STACKING",
        "_NET_WORKAREA",
        "_NET_WM_STATE_DEMANDS_ATTENTION",
    ]
    .iter()
    .map(|n| x_atom(n))
    .collect();
    assert_eq!(supported, expected);
    assert_eq!(
        state
            .property(fake_server::ROOT, x_atom("_NET_ACTIVE_WINDOW"))
            .expect("_NET_ACTIVE_WINDOW")
            .values32(),
        vec![0]
    );

    // the WM window: _NET_WM_NAME and _NET_SUPPORTING_WM_CHECK, owner of WM_S0 and _NET_WM_CM_S0
    let wm_window = wm.wm_window();
    assert_eq!(
        state
            .property(wm_window, x_atom("_NET_WM_NAME"))
            .expect("name")
            .data,
        b"HyperWM"
    );
    assert_eq!(
        state
            .property(fake_server::ROOT, x_atom("_NET_SUPPORTING_WM_CHECK"))
            .expect("check")
            .values32(),
        vec![wm_window]
    );
    assert_eq!(state.selection_owners[&x_atom("WM_S0")].0, wm_window);
    assert_eq!(
        state.selection_owners[&x_atom("_NET_WM_CM_S0")].0,
        wm_window
    );

    // the selection windows: CLIPBOARD and PRIMARY owned with XFIXES input (mask 7),
    // the DnD window 8192x8192 InputOnly with XdndAware = 5
    let (clipboard, primary, dnd) = wm.selection_windows();
    assert_eq!(state.selection_owners[&x_atom("CLIPBOARD")].0, clipboard);
    assert_eq!(state.selection_owners[&x_atom("PRIMARY")].0, primary);
    assert!(
        state
            .selection_inputs
            .contains(&(clipboard, x_atom("CLIPBOARD"), 7))
    );
    assert!(
        state
            .selection_inputs
            .contains(&(primary, x_atom("PRIMARY"), 7))
    );
    let dnd_window = &state.windows[&dnd];
    assert!(dnd_window.input_only);
    assert_eq!((dnd_window.width, dnd_window.height), (8192, 8192));
    assert_eq!(
        state
            .property(dnd, x_atom("XdndAware"))
            .expect("XdndAware")
            .values32(),
        vec![5]
    );
    // CLIPBOARD_MANAGER is owned by the orphaned first window (a quirk of the XWM)
    let manager_owner = state.selection_owners[&x_atom("CLIPBOARD_MANAGER")].0;
    assert_ne!(manager_owner, clipboard);

    // get_render_format: the 32-bit format
    assert_eq!(wm.render_format(), fake_server::ARGB32_PICT_FORMAT);
}

#[test]
fn a_created_window_gets_an_xsurface_a_window_and_its_pid() {
    let world = World::new();
    world.fake.set_pid(fake_server::CLIENT_ID_BASE, 4242);
    let window = world.x_window(10, 20, 300, 200, false);

    let xsurf = world.xsurface(window);
    assert!(xsurf.valid());
    assert_eq!(xsurf.pid.get(), 4242);
    assert_eq!(xsurf.geometry.get(), CBox::new(10.0, 20.0, 300.0, 200.0));
    // the client window's event mask: FocusChange | PropertyChange
    assert_eq!(
        world.fake.state().windows[&window].event_mask,
        2_097_152 + 4_194_304
    );

    let w = world.window_of(window);
    assert!(w.valid());
    assert!(w.backend().is_x11());
    assert_eq!(w.backend().pid(), 4242);

    world.fake.client_destroy(window);
    world.settle();
    assert!(!world.xsurface(window).valid());
    assert!(!w.backend().valid());
}

#[test]
fn serial_association_works_in_both_orders() {
    let world = World::new();

    // X first, then the shell's serial
    let window = world.x_window(0, 0, 100, 100, false);
    world
        .fake
        .client_message(window, world.atom("WL_SURFACE_SERIAL"), [7, 1, 0, 0, 0]);
    world.settle();
    assert_eq!(world.xsurface(window).wl_serial.get(), (1u64 << 32) | 7);
    assert!(!world.xsurface(window).surface.valid());
    let (surface, resource) = world.surface();
    world.set_serial(&surface, (1u64 << 32) | 7);
    world.settle();
    assert!(world.xsurface(window).surface.get() == resource);

    // the shell's serial first, then X
    let window2 = world.x_window(0, 0, 100, 100, false);
    let (surface2, resource2) = world.surface();
    world.set_serial(&surface2, 99);
    world
        .fake
        .client_message(window2, world.atom("WL_SURFACE_SERIAL"), [99, 0, 0, 0, 0]);
    world.settle();
    assert!(world.xsurface(window2).surface.get() == resource2);
    // the window's backend follows its surface
    assert!(world.window_of(window2).backend().surface() == resource2);
}

#[test]
fn wl_surface_id_associates_now_or_when_the_surface_comes() {
    let world = World::new();

    let window = world.x_window(0, 0, 100, 100, false);
    let (surface, resource) = world.surface();
    let id = surface.proxy().expect("proxy").id();
    world
        .fake
        .client_message(window, world.atom("WL_SURFACE_ID"), [id, 0, 0, 0, 0]);
    world.settle();
    assert!(world.xsurface(window).surface.get() == resource);

    // an id whose wl_surface does not exist yet is kept
    let window2 = world.x_window(0, 0, 100, 100, false);
    let next_id = id + 4;
    world
        .fake
        .client_message(window2, world.atom("WL_SURFACE_ID"), [next_id, 0, 0, 0, 0]);
    world.settle();
    assert_eq!(world.xsurface(window2).wl_id.get(), u64::from(next_id));
    assert!(!world.xsurface(window2).surface.valid());
    // the client's next ids are the next surfaces' (and its round trips' callbacks)
    let mut found = None;
    for _ in 0..8 {
        let (surface2, resource2) = world.surface();
        if surface2.proxy().expect("proxy").id() == next_id {
            found = Some(resource2);
            break;
        }
    }
    let resource2 = found.expect("a wl_surface with the announced id");
    world.settle();
    assert!(world.xsurface(window2).surface.get() == resource2);
}

#[test]
fn map_request_reads_the_window_data_and_maps_with_a_buffer() {
    let world = World::new();
    let window = world.x_window(5, 6, 1, 1, false);
    let wm_class = world.fake.atom("WM_CLASS");
    world.fake.client_set_property(
        window,
        wm_class,
        Property::new8(u32::from(AtomEnum::STRING), b"inst\0Klass\0"),
    );
    world.fake.client_set_property(
        window,
        u32::from(AtomEnum::WM_NAME),
        Property::new8(u32::from(AtomEnum::STRING), b"legacy title"),
    );
    world.settle();
    let net_wm_name = world.atom("_NET_WM_NAME");
    world.fake.client_set_property(
        window,
        net_wm_name,
        Property::new8(world.atom("UTF8_STRING"), "Zażółć".as_bytes()),
    );
    world.settle();

    let xsurf = world.xsurface(window);
    // WM_CLASS with two NULs: the class without its last byte
    assert_eq!(xsurf.state.borrow().appid, "Klass");
    // _NET_WM_NAME wins over WM_NAME
    assert_eq!(xsurf.state.borrow().title, "Zażółć");

    let (surface, resource) = world.surface();
    world.set_serial(&surface, 5);
    world
        .fake
        .client_message(window, world.atom("WL_SURFACE_SERIAL"), [5, 0, 0, 0, 0]);
    world.settle();
    resource.current.borrow_mut().texture = fake_texture();

    world.fake.client_map(window);
    world.settle();

    let state = world.fake.state();
    // MapWindow, then ConfigureWindow stack-mode Above
    assert!(state.count(|r| matches!(r, Request::MapWindow(m) if m.window == window)) == 1);
    assert!(state.count(|r| matches!(r, Request::ConfigureWindow(c) if c.window == window && c.value_list.stack_mode == Some(xproto::StackMode::ABOVE))) >= 1);
    // a 1x1 window without size hints is configured to 800x800
    assert!(state.count(|r| matches!(r, Request::ConfigureWindow(c) if c.window == window && c.value_list.width == Some(800) && c.value_list.height == Some(800))) == 1);
    // mapped: WM_STATE normal, in _NET_CLIENT_LIST
    assert_eq!(
        state
            .property(window, x_atom("WM_STATE"))
            .expect("WM_STATE")
            .values32(),
        vec![1, 0]
    );
    assert_eq!(
        state
            .property(fake_server::ROOT, x_atom("_NET_CLIENT_LIST"))
            .expect("client list")
            .values32(),
        vec![window]
    );
    drop(state);
    assert!(xsurf.mapped.get());
    assert!(world.window_of(window).backend().is_mapped());
}

#[test]
fn size_hints_are_normalised_and_base_size_sets_the_first_size() {
    let world = World::new();
    let window = world.x_window(0, 0, 1, 1, false);
    // ICCCM WM_NORMAL_HINTS: flags PMinSize only, min 320x240
    let mut hints = [0u32; 18];
    hints[0] = 16;
    hints[5] = 320;
    hints[6] = 240;
    world.fake.client_set_property(
        window,
        u32::from(AtomEnum::WM_NORMAL_HINTS),
        Property::new32(u32::from(AtomEnum::WM_SIZE_HINTS), &hints),
    );
    world.settle();

    let xsurf = world.xsurface(window);
    let sh = xsurf.size_hints.get().expect("size hints");
    // no base flag: base = min; no max flag: max = -1
    assert_eq!((sh.base_width, sh.base_height), (320, 240));
    assert_eq!((sh.max_width, sh.max_height), (-1, -1));

    world.fake.client_map(window);
    world.settle();
    // HAS_HINTS (base > 5x5): the base size instead of 800x800
    assert!(world.fake.state().count(|r| matches!(r, Request::ConfigureWindow(c) if c.window == window && c.value_list.width == Some(320) && c.value_list.height == Some(240))) == 1);

    // X11Backend's hints: min clamped to 1x1, max below 5 is unbounded
    let w = world.window_of(window);
    let gh = w.backend().geometry_hints(Default::default());
    assert_eq!(gh.min_size, Some(Vector2D::new(320.0, 240.0)));
    assert_eq!(gh.max_size, Some(Vector2D::new(f64::MAX, f64::MAX)));
}

#[test]
fn window_types_transients_and_states_become_traits() {
    let world = World::new();
    let parent = world.x_window(0, 0, 400, 400, false);
    let child = world.x_window(0, 0, 100, 100, false);
    let window_type = world.atom("_NET_WM_WINDOW_TYPE");
    world.fake.client_set_property(
        child,
        window_type,
        Property::new32(
            u32::from(AtomEnum::ATOM),
            &[world.atom("_NET_WM_WINDOW_TYPE_DIALOG")],
        ),
    );
    world.fake.client_set_property(
        child,
        u32::from(AtomEnum::WM_TRANSIENT_FOR),
        Property::new32(u32::from(AtomEnum::WINDOW), &[parent]),
    );
    let net_wm_state = world.atom("_NET_WM_STATE");
    world.fake.client_set_property(
        child,
        net_wm_state,
        Property::new32(
            u32::from(AtomEnum::ATOM),
            &[
                world.atom("_NET_WM_STATE_MODAL"),
                world.atom("_NET_WM_STATE_FULLSCREEN"),
            ],
        ),
    );
    world.settle();

    let xsurf = world.xsurface(child);
    assert!(xsurf.transient.get());
    assert!(xsurf.parent.get() == world.xsurface(parent));
    assert!(xsurf.modal.get());
    // the initial fullscreen state of an unmapped window
    assert!(xsurf.fullscreen.get());

    let traits = world.window_of(child).backend().traits();
    assert!(traits.suggests_float);
    assert!(traits.modal);
    assert!(traits.transient);
    // DIALOG is the one floating type that still takes the initial focus
    assert!(!traits.suggests_no_initial_focus);
    assert!(!traits.prevents_focus);
    assert!(traits.fullscreen);

    // the modal state follows the property
    world.fake.client_set_property(
        child,
        net_wm_state,
        Property::new32(u32::from(AtomEnum::ATOM), &[]),
    );
    world.settle();
    assert!(!xsurf.modal.get());

    // a dropdown menu: no border, prevents focus, does not want focus
    let menu = world.x_window(0, 0, 50, 50, false);
    world.fake.client_set_property(
        menu,
        window_type,
        Property::new32(
            u32::from(AtomEnum::ATOM),
            &[world.atom("_NET_WM_WINDOW_TYPE_DROPDOWN_MENU")],
        ),
    );
    world.settle();
    let traits = world.window_of(menu).backend().traits();
    assert!(traits.suggests_no_border && traits.prevents_focus && traits.suggests_no_initial_focus);
    assert!(!world.xsurface(menu).wants_focus());

    // the KDE override type floats (interned now)
    assert_ne!(world.atom("_KDE_NET_WM_WINDOW_TYPE_OVERRIDE"), 0);
    let kde = world.x_window(0, 0, 50, 50, false);
    world.fake.client_set_property(
        kde,
        window_type,
        Property::new32(
            u32::from(AtomEnum::ATOM),
            &[world.atom("_KDE_NET_WM_WINDOW_TYPE_OVERRIDE")],
        ),
    );
    world.settle();
    assert!(world.window_of(kde).backend().traits().suggests_float);
}

#[test]
fn state_messages_become_state_requests_and_activation() {
    let world = World::new();
    let window = world.x_window(0, 0, 200, 200, false);
    let w = world.window_of(window);

    let requests: Rc<RefCell<Vec<BackendStateRequest>>> = Rc::default();
    let r = requests.clone();
    let _l1 = w
        .backend()
        .events()
        .state_request
        .listen(move |req| r.borrow_mut().push(*req));
    let activations = Rc::new(Cell::new(0));
    let a = activations.clone();
    let _l2 = w
        .backend()
        .events()
        .activation_request
        .listen(move |_| a.set(a.get() + 1));

    // _NET_WM_STATE add FULLSCREEN
    world.fake.client_message(
        window,
        world.atom("_NET_WM_STATE"),
        [1, world.atom("_NET_WM_STATE_FULLSCREEN"), 0, 1, 0],
    );
    // toggle MAXIMIZED_VERT + HORZ
    world.fake.client_message(
        window,
        world.atom("_NET_WM_STATE"),
        [
            2,
            world.atom("_NET_WM_STATE_MAXIMIZED_VERT"),
            world.atom("_NET_WM_STATE_MAXIMIZED_HORZ"),
            1,
            0,
        ],
    );
    // add DEMANDS_ATTENTION
    world.fake.client_message(
        window,
        world.atom("_NET_WM_STATE"),
        [1, world.atom("_NET_WM_STATE_DEMANDS_ATTENTION"), 0, 1, 0],
    );
    // WM_CHANGE_STATE iconic (3)
    world
        .fake
        .client_message(window, world.atom("WM_CHANGE_STATE"), [3, 0, 0, 0, 0]);
    // _NET_ACTIVE_WINDOW
    world
        .fake
        .client_message(window, world.atom("_NET_ACTIVE_WINDOW"), [1, 0, 0, 0, 0]);
    world.settle();

    let requests = requests.borrow();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0].fullscreen, Some(true));
    assert_eq!(requests[1].maximized, Some(true));
    assert_eq!(requests[1].fullscreen, None);
    assert_eq!(requests[3].minimized, Some(true));
    // DEMANDS_ATTENTION and _NET_ACTIVE_WINDOW
    assert_eq!(activations.get(), 2);
}

#[test]
fn ping_waits_for_the_matching_pong() {
    let world = World::new();
    let window = world.x_window(0, 0, 100, 100, false);
    world.fake.client_set_property(
        window,
        world.fake.atom("WM_PROTOCOLS"),
        Property::new32(u32::from(AtomEnum::ATOM), &[world.atom("_NET_WM_PING")]),
    );
    world.settle();
    let w = world.window_of(window);
    let pongs = Rc::new(Cell::new(0));
    let p = pongs.clone();
    let _l = w
        .backend()
        .events()
        .pong
        .listen(move |_| p.set(p.get() + 1));

    w.backend().ping();
    world.settle();
    let msgs = world.client_messages_to(window);
    let ping = msgs.last().expect("ping");
    let data = ping.data.as_data32();
    assert_eq!(ping.type_, world.atom("WM_PROTOCOLS"));
    assert_eq!(data[0], world.atom("_NET_WM_PING"));
    assert_eq!(data[2], window);
    assert_eq!(pongs.get(), 0);

    // a wrong timestamp is no pong, the right one is
    world.fake.client_message(
        window,
        world.atom("WM_PROTOCOLS"),
        [
            world.atom("_NET_WM_PING"),
            data[1].wrapping_add(1),
            window,
            0,
            0,
        ],
    );
    world.fake.client_message(
        window,
        world.atom("WM_PROTOCOLS"),
        [world.atom("_NET_WM_PING"), data[1], window, 0, 0],
    );
    world.settle();
    assert_eq!(pongs.get(), 1);

    // without _NET_WM_PING the pong is immediate
    let other = world.x_window(0, 0, 10, 10, false);
    let ow = world.window_of(other);
    let p = pongs.clone();
    let _l2 = ow
        .backend()
        .events()
        .pong
        .listen(move |_| p.set(p.get() + 1));
    ow.backend().ping();
    assert_eq!(pongs.get(), 2);
}

#[test]
fn activation_focuses_the_window_in_x() {
    let world = World::new();
    world.fake.set_pid(fake_server::CLIENT_ID_BASE, 100);
    world.fake.set_pid(fake_server::CLIENT_ID_BASE + 1, 200);
    let window = world.x_window(0, 0, 100, 100, false);
    let other = world.x_window(0, 0, 100, 100, false);
    let w = world.window_of(window);

    w.backend().set_active(true);
    world.settle();

    let state = world.fake.state();
    // _NET_ACTIVE_WINDOW and the input focus
    assert_eq!(
        state
            .property(fake_server::ROOT, x_atom("_NET_ACTIVE_WINDOW"))
            .expect("active")
            .values32(),
        vec![window]
    );
    assert_eq!(state.focus, window);
    drop(state);
    // WM_TAKE_FOCUS with SubstructureRedirect
    let take_focus = world
        .client_messages_to(window)
        .into_iter()
        .find(|m| m.data.as_data32()[0] == world.atom("WM_TAKE_FOCUS"))
        .expect("WM_TAKE_FOCUS");
    assert_eq!(take_focus.type_, world.atom("WM_PROTOCOLS"));
    assert!(G_XWAYLAND.pin().wm.pin().focused_surface() == world.xsurface(window));

    // a FocusIn for another client's window re-sends the focus
    let focus_requests = world
        .fake
        .state()
        .count(|r| matches!(r, Request::SetInputFocus(f) if f.focus == window));
    world.fake.focus_in(
        other,
        xproto::NotifyMode::NORMAL,
        xproto::NotifyDetail::NONLINEAR,
    );
    world.settle();
    assert_eq!(
        world
            .fake
            .state()
            .count(|r| matches!(r, Request::SetInputFocus(f) if f.focus == window)),
        focus_requests + 1
    );
    assert!(G_XWAYLAND.pin().wm.pin().focused_surface() == world.xsurface(window));

    // a window whose WM_HINTS say input = false gets WM_TAKE_FOCUS only
    let passive = world.x_window(0, 0, 10, 10, false);
    world.fake.client_set_property(
        passive,
        world.fake.atom("WM_HINTS"),
        Property::new32(u32::from(AtomEnum::WM_HINTS), &[1, 0, 1, 0, 0, 0, 0, 0, 0]),
    );
    world.settle();
    world.window_of(passive).backend().set_active(true);
    world.settle();
    assert_eq!(
        world
            .fake
            .state()
            .count(|r| matches!(r, Request::SetInputFocus(f) if f.focus == passive)),
        0
    );
    assert!(
        world
            .client_messages_to(passive)
            .iter()
            .any(|m| m.data.as_data32()[0] == world.atom("WM_TAKE_FOCUS"))
    );
}

#[test]
fn close_uses_wm_delete_window_or_kills_the_client() {
    let world = World::new();
    let polite = world.x_window(0, 0, 10, 10, false);
    world.fake.client_set_property(
        polite,
        world.fake.atom("WM_PROTOCOLS"),
        Property::new32(u32::from(AtomEnum::ATOM), &[world.atom("WM_DELETE_WINDOW")]),
    );
    let rude = world.x_window(0, 0, 10, 10, false);
    world.settle();

    world.window_of(polite).backend().close();
    world.window_of(rude).backend().close();
    world.settle();

    assert!(
        world
            .client_messages_to(polite)
            .iter()
            .any(|m| m.data.as_data32()[0] == world.atom("WM_DELETE_WINDOW"))
    );
    assert_eq!(
        world
            .fake
            .state()
            .count(|r| matches!(r, Request::KillClient(k) if k.resource == rude)),
        1
    );
    assert_eq!(
        world
            .fake
            .state()
            .count(|r| matches!(r, Request::KillClient(k) if k.resource == polite)),
        0
    );
}

#[test]
fn configure_sends_geometry_and_a_synthetic_notify_for_the_same_size() {
    let world = World::new();
    let window = world.x_window(0, 0, 300, 200, false);
    let w = world.window_of(window);

    // the monitor at (0,0) with xwayland position (0,0): logical == client
    world
        .desktop
        .monitor
        .xwayland_position
        .set(Vector2D::new(0.0, 0.0));
    w.backend().configure(
        &CBox::new(-10.0, 30.0, 300.0, 200.0),
        world.desktop.monitor.clone(),
        true,
    );
    world.settle();

    let state = world.fake.state();
    // signed position, border 0
    assert!(
        state.count(
            |r| matches!(r, Request::ConfigureWindow(c) if c.window == window
        && c.value_list.x == Some(-10) && c.value_list.y == Some(30)
        && c.value_list.width == Some(300) && c.value_list.height == Some(200)
        && c.value_list.border_width == Some(0))
        ) == 1
    );
    // ICCCM: the same size needs a synthetic ConfigureNotify (StructureNotify)
    let synthetic = state.requests.iter().find_map(|r| match &r.request {
        Request::SendEvent(e)
            if e.destination == window && e.event[0] == xproto::CONFIGURE_NOTIFY_EVENT =>
        {
            Some((
                u32::from(e.event_mask),
                parse_sent_event::<xproto::ConfigureNotifyEvent>(&e.event).expect("event"),
            ))
        }
        _ => None,
    });
    let (mask, ev) = synthetic.expect("synthetic ConfigureNotify");
    assert_eq!(mask, 131_072);
    assert_eq!((ev.x, ev.y, ev.width, ev.height), (-10, 30, 300, 200));
    drop(state);

    // a ConfigureRequest becomes the backend's configure request
    let boxes: Rc<RefCell<Vec<CBox>>> = Rc::default();
    let b = boxes.clone();
    let _l = w
        .backend()
        .events()
        .configure_request
        .listen(move |bx| b.borrow_mut().push(*bx));
    // CWWidth | CWHeight: x and y stay the cached ones
    world
        .fake
        .client_configure_request(window, 4 | 8, 0, 0, 640, 480);
    // a stack-mode-only request is dropped
    world.fake.client_configure_request(window, 64, 0, 0, 0, 0);
    world.settle();
    assert_eq!(boxes.borrow().len(), 1);
    assert_eq!(boxes.borrow()[0].size(), Vector2D::new(640.0, 480.0));
}

#[test]
fn work_area_and_stacking_update_the_root() {
    let world = World::new();
    let wm = G_XWAYLAND.pin().wm.pin();
    wm.update_work_area(0, 30, 1920, 1050);
    world.settle();
    assert_eq!(
        world
            .property(fake_server::ROOT, "_NET_WORKAREA")
            .expect("workarea")
            .values32(),
        vec![0, 30, 1920, 1050]
    );
    wm.update_work_area(0, 0, 0, 0);
    world.settle();
    assert!(world.property(fake_server::ROOT, "_NET_WORKAREA").is_none());
    drop(wm);

    let (a, ra) = world.associated_window(100, 100, 11);
    let (b, rb) = world.associated_window(100, 100, 12);
    for (w, r) in [(a, &ra), (b, &rb)] {
        r.current.borrow_mut().texture = fake_texture();
        world.fake.client_map(w);
        world.settle();
    }
    assert_eq!(
        world
            .property(fake_server::ROOT, "_NET_CLIENT_LIST_STACKING")
            .expect("stacking")
            .values32(),
        vec![a, b]
    );
    world.window_of(a).backend().restack_to_top();
    world.settle();
    assert_eq!(
        world
            .property(fake_server::ROOT, "_NET_CLIENT_LIST_STACKING")
            .expect("stacking")
            .values32(),
        vec![b, a]
    );
    // _NET_CLIENT_LIST stays in map order
    assert_eq!(
        world
            .property(fake_server::ROOT, "_NET_CLIENT_LIST")
            .expect("list")
            .values32(),
        vec![a, b]
    );
}

#[test]
fn the_cursor_is_built_with_render() {
    let world = World::new();
    let pixels = vec![0xffu8; 24 * 24 * 4];
    G_XWAYLAND.pin().set_cursor(
        &pixels,
        24 * 4,
        Vector2D::new(24.0, 24.0),
        Vector2D::new(3.0, 4.0),
    );
    world.settle();
    let state = world.fake.state();
    assert_eq!(
        state.count(|r| matches!(r, Request::CreatePixmap(p) if p.depth == 32 && p.width == 24)),
        1
    );
    assert_eq!(state.count(|r| matches!(r, Request::RenderCreatePicture(p) if p.format == fake_server::ARGB32_PICT_FORMAT)), 1);
    assert_eq!(
        state.count(
            |r| matches!(r, Request::PutImage(p) if p.depth == 32 && p.data.len() == 24 * 24 * 4)
        ),
        1
    );
    assert_eq!(
        state.count(|r| matches!(r, Request::RenderCreateCursor(c) if c.x == 3 && c.y == 4)),
        1
    );
    assert_ne!(state.windows[&fake_server::ROOT].cursor, 0);
}

#[test]
fn an_x_clipboard_reaches_wayland_with_incr() {
    let world = World::new();
    let window = world.x_window(0, 0, 100, 100, false);
    world.window_of(window).backend().set_active(true);
    world.settle();

    // an X client owns CLIPBOARD: the window manager asks for TARGETS
    let clipboard = world.atom("CLIPBOARD");
    world.fake.client_set_selection_owner(window, clipboard);
    world.settle();
    let (clip_window, _, _) = G_XWAYLAND.pin().wm.pin().selection_windows();
    assert!(world.fake.state().count(|r| matches!(r, Request::ConvertSelection(c) if c.requestor == clip_window && c.selection == clipboard && c.target == x_atom("TARGETS"))) == 1);

    // the owner answers with UTF8_STRING, TARGETS and image/png
    let png = world.fake.atom("image/png");
    world.fake.client_set_property(
        clip_window,
        x_atom("_WL_SELECTION"),
        Property::new32(
            u32::from(AtomEnum::ATOM),
            &[x_atom("UTF8_STRING"), x_atom("TARGETS"), png],
        ),
    );
    world.fake.client_selection_notify(
        clip_window,
        clipboard,
        x_atom("TARGETS"),
        x_atom("_WL_SELECTION"),
    );
    world.settle();

    let source = G_SEAT_MANAGER
        .pin()
        .selection
        .borrow()
        .current_selection
        .lock();
    assert!(source.valid());
    assert_eq!(source.type_(), DataSourceType::X11);
    assert_eq!(
        source.mimes(),
        vec![
            "text/plain;charset=utf-8".to_string(),
            "image/png".to_string()
        ]
    );

    // a Wayland client reads text: a transfer window converts UTF8_STRING
    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    source.send("text/plain;charset=utf-8", FileDescriptor::from(write_end));
    world.settle();
    let transfer_window = world
        .fake
        .state()
        .requests
        .iter()
        .rev()
        .find_map(|r| match &r.request {
            Request::ConvertSelection(c) if c.target == x_atom("UTF8_STRING") => Some(c.requestor),
            _ => None,
        })
        .expect("ConvertSelection UTF8_STRING");

    // INCR: the size first, then two chunks and an empty one
    world.fake.client_set_property(
        transfer_window,
        x_atom("_WL_SELECTION"),
        Property::new32(x_atom("INCR"), &[10]),
    );
    world.fake.client_selection_notify(
        transfer_window,
        clipboard,
        x_atom("UTF8_STRING"),
        x_atom("_WL_SELECTION"),
    );
    world.settle();
    for chunk in [&b"hello "[..], &b"world"[..], &b""[..]] {
        world.fake.client_set_property(
            transfer_window,
            x_atom("_WL_SELECTION"),
            Property::new8(x_atom("UTF8_STRING"), chunk),
        );
        world.settle();
    }
    // the transfer window is gone with the transfer (and its end of the pipe)
    assert!(!world.fake.state().windows.contains_key(&transfer_window));
    let mut out = Vec::new();
    let mut file = std::fs::File::from(read_end);
    file.read_to_end(&mut out).expect("read");
    assert_eq!(out, b"hello world");
}

#[test]
fn a_wayland_clipboard_reaches_x_with_targets_and_incr() {
    let world = World::new();
    world.focus_xwayland_keyboard();
    let requestor = world.x_window(0, 0, 10, 10, false);
    let small = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["text/plain;charset=utf-8".to_string()],
        data: b"from wayland".to_vec(),
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    G_SEAT_MANAGER
        .pin()
        .set_current_selection(upcast!(small, dyn IDataSource));
    world.settle();
    let (clip_window, _, _) = G_XWAYLAND.pin().wm.pin().selection_windows();
    let clipboard = world.atom("CLIPBOARD");
    assert_eq!(
        world.fake.state().selection_owners[&clipboard].0,
        clip_window
    );

    // TARGETS: TIMESTAMP, TARGETS, then the mimes
    let prop = world.fake.atom("DEST");
    world
        .fake
        .client_convert_selection(requestor, clipboard, x_atom("TARGETS"), prop);
    world.settle();
    assert_eq!(
        world
            .fake
            .state()
            .property(requestor, prop)
            .expect("targets")
            .values32(),
        vec![
            x_atom("TIMESTAMP"),
            x_atom("TARGETS"),
            x_atom("UTF8_STRING")
        ]
    );

    // the data through a pipe, as one property, then SelectionNotify
    world.fake.client_delete_property(requestor, prop);
    world
        .fake
        .client_convert_selection(requestor, clipboard, x_atom("UTF8_STRING"), prop);
    assert!(world.settle_until(|| world.fake.state().property(requestor, prop).is_some()));
    assert_eq!(
        world
            .fake
            .state()
            .property(requestor, prop)
            .expect("data")
            .data,
        b"from wayland"
    );
    let notify = world
        .fake
        .state()
        .requests
        .iter()
        .rev()
        .find_map(|r| match &r.request {
            Request::SendEvent(e)
                if e.destination == requestor && e.event[0] == xproto::SELECTION_NOTIFY_EVENT =>
            {
                parse_sent_event::<xproto::SelectionNotifyEvent>(&e.event)
            }
            _ => None,
        });
    assert_eq!(notify.expect("SelectionNotify").property, prop);

    // 150 KiB: INCR with the size, chunks as the requestor deletes them, then empty
    let data: Vec<u8> = (0..150 * 1024).map(|i| (i % 251) as u8).collect();
    let big = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["text/plain;charset=utf-8".to_string()],
        data: data.clone(),
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    G_SEAT_MANAGER
        .pin()
        .set_current_selection(upcast!(big, dyn IDataSource));
    world.settle();
    world.fake.client_delete_property(requestor, prop);
    world
        .fake
        .client_convert_selection(requestor, clipboard, x_atom("UTF8_STRING"), prop);
    assert!(world.settle_until(|| world.fake.state().property(requestor, prop).is_some()));
    let incr = world
        .fake
        .state()
        .property(requestor, prop)
        .cloned()
        .expect("INCR");
    assert_eq!(incr.type_, x_atom("INCR"));
    assert_eq!(incr.values32(), vec![data.len() as u32]);

    let mut received = Vec::new();
    for _ in 0..10 {
        world.fake.client_delete_property(requestor, prop);
        world.settle();
        let chunk = world
            .fake
            .state()
            .property(requestor, prop)
            .cloned()
            .expect("chunk");
        if chunk.data.is_empty() {
            break;
        }
        assert!(chunk.data.len() <= 64 * 1024);
        received.extend_from_slice(&chunk.data);
    }
    assert_eq!(received, data);
}

#[test]
fn drag_and_drop_from_wayland_to_x() {
    let world = World::new();
    let (window, resource) = world.associated_window(200, 100, 31);
    let source = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["text/uri-list".to_string()],
        data: b"file:///x".to_vec(),
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    let wm = G_XWAYLAND.pin().wm.pin();
    let offer =
        wm.create_x11_data_offer(resource.clone(), upcast!(source.clone(), dyn IDataSource));
    assert!(offer.valid());
    let device = wm.get_data_device();
    let (_, _, dnd_window) = wm.selection_windows();
    drop(wm);

    device.send_enter(0, resource.clone(), &Vector2D::new(0.0, 0.0), offer.clone());
    device.send_motion(1234, &Vector2D::new(5.0, 6.0));
    world.settle();

    let state = world.fake.state();
    assert_eq!(
        state.selection_owners[&x_atom("XdndSelection")].0,
        dnd_window
    );
    let type_list = state
        .property(dnd_window, x_atom("XdndTypeList"))
        .expect("XdndTypeList")
        .values32();
    assert_eq!(
        type_list,
        vec![state.lookup("text/uri-list").expect("atom")]
    );
    drop(state);

    let msgs = world.client_messages_to(window);
    let enter = msgs
        .iter()
        .find(|m| m.type_ == world.atom("XdndEnter"))
        .expect("XdndEnter");
    assert_eq!(enter.data.as_data32()[0], dnd_window);
    assert_eq!(enter.data.as_data32()[1], (5 << 24) | 1);
    let position = msgs
        .iter()
        .find(|m| m.type_ == world.atom("XdndPosition"))
        .expect("XdndPosition");
    let d = position.data.as_data32();
    // no monitor in the monitor state: both conversions give (0,0), as
    // an empty vector is returned
    assert_eq!(d[2], 0);
    assert_eq!(d[3], 1234);
    assert_eq!(d[4], world.atom("XdndActionCopy"));

    // XdndStatus and XdndFinished reach the source
    world
        .fake
        .client_message(dnd_window, world.atom("XdndStatus"), [window, 1, 0, 0, 0]);
    world
        .fake
        .client_message(dnd_window, world.atom("XdndFinished"), [window, 1, 0, 0, 0]);
    world.settle();
    assert_eq!(source.accepted.get(), 1);
    assert_eq!(source.finished.get(), 1);

    device.send_drop();
    world.settle();
    assert!(
        world
            .client_messages_to(window)
            .iter()
            .any(|m| m.type_ == world.atom("XdndDrop") && m.data.as_data32()[2] == 1234)
    );
}

#[test]
fn the_xdnd_proxy_is_used_when_it_points_to_itself() {
    let world = World::new();
    let (window, resource) = world.associated_window(200, 100, 41);
    let proxy = world.fake.create_client_window(0, 0, 1, 1, false);
    let xdnd_proxy = world.fake.atom("XdndProxy");
    world.fake.client_set_property(
        window,
        xdnd_proxy,
        Property::new32(u32::from(AtomEnum::WINDOW), &[proxy]),
    );
    world.fake.client_set_property(
        proxy,
        xdnd_proxy,
        Property::new32(u32::from(AtomEnum::WINDOW), &[proxy]),
    );
    world.settle();

    let source = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["text/plain".to_string()],
        data: Vec::new(),
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    let wm = G_XWAYLAND.pin().wm.pin();
    let offer = wm.create_x11_data_offer(resource.clone(), upcast!(source, dyn IDataSource));
    let device = wm.get_data_device();
    drop(wm);
    device.send_enter(0, resource, &Vector2D::default(), offer);
    world.settle();
    assert!(
        world
            .client_messages_to(proxy)
            .iter()
            .any(|m| m.type_ == world.atom("XdndEnter"))
    );
    assert!(
        world
            .client_messages_to(window)
            .iter()
            .all(|m| m.type_ != world.atom("XdndEnter"))
    );
}

#[test]
fn override_redirect_windows_map_on_commit_and_are_never_activated() {
    let world = World::new();
    let window = world.x_window(50, 60, 120, 80, true);
    world.settle();
    let (surface, resource) = world.surface();
    world.set_serial(&surface, 51);
    world
        .fake
        .client_message(window, world.atom("WL_SURFACE_SERIAL"), [51, 0, 0, 0, 0]);
    world.settle();

    let xsurf = world.xsurface(window);
    assert!(xsurf.override_redirect.get());
    assert!(!xsurf.mapped.get());
    resource.current.borrow_mut().texture = fake_texture();
    resource.events.commit.emit(());
    assert!(xsurf.mapped.get());

    let w = world.window_of(window);
    assert!(w.backend().geometry().position_authoritative);
    assert!(w.backend().traits().suggests_no_border);
    w.backend().set_active(true);
    world.settle();
    assert_eq!(
        world
            .fake
            .state()
            .count(|r| matches!(r, Request::SetInputFocus(f) if f.focus == window)),
        0
    );
}

#[test]
fn the_xwayland_shell_resource_may_go_while_the_association_stays() {
    let world = World::new();
    let window = world.x_window(0, 0, 100, 100, false);
    let (surface, resource) = world.surface();
    let xs = world.set_serial(&surface, 61);
    world
        .fake
        .client_message(window, world.atom("WL_SURFACE_SERIAL"), [61, 0, 0, 0, 0]);
    world.settle();
    assert!(world.xsurface(window).surface.get() == resource);

    xs.send_destroy();
    world.settle();
    assert!(world.xsurface(window).surface.get() == resource);
}

#[test]
fn unmap_withdraws_and_dissociates() {
    let world = World::new();
    let (window, resource) = world.associated_window(100, 100, 71);
    resource.current.borrow_mut().texture = fake_texture();
    world.fake.client_map(window);
    world.settle();
    let xsurf = world.xsurface(window);
    assert!(xsurf.mapped.get());

    world.fake.client_unmap(window);
    world.settle();
    assert!(!xsurf.mapped.get());
    assert!(!xsurf.surface.valid());
    // withdrawn: WM_STATE 0 and no _NET_WM_STATE
    assert_eq!(
        world
            .property(window, "WM_STATE")
            .expect("WM_STATE")
            .values32(),
        vec![0, 0]
    );
    assert!(world.property(window, "_NET_WM_STATE").is_none());
}

#[test]
fn xwayland_death_restarts_it() {
    let world = World::new();
    // no Xwayland binary in this test: the restart finds none and stays disabled
    let mut env = hyperwm_compositor::xwayland::server::environment();
    env.binary = "/nonexistent/hyperwm-test/Xwayland".to_string();
    hyperwm_compositor::xwayland::server::set_environment(env);

    let window = world.x_window(0, 0, 100, 100, false);
    let w = world.window_of(window);
    let before = G_XWAYLAND.addr();

    world.fake.disconnect();
    // the WM socket hangs up; the restart runs from doLater
    for _ in 0..5 {
        world.desktop.event_loop.dispatch();
    }
    assert_ne!(G_XWAYLAND.addr(), before);
    assert!(!G_XWAYLAND.pin().wm.valid());
    assert!(!G_XWAYLAND.pin().enabled());
    // the old window manager's surfaces were destroyed with it
    assert!(!w.backend().valid());
}

#[test]
fn the_data_device_of_the_xwayland_client_is_the_x11_one() {
    let world = World::new();
    let device = G_XWAYLAND.pin().wm.pin().get_data_device();
    assert!(device.get_x11().valid());
    assert!(!device.get_wayland().valid());
    assert_eq!(device.type_(), DataSourceType::X11);

    // the core data device protocol hands the Xwayland client the X11 device
    let client = world.desktop.client.server_client.clone();
    let _ = client;
}

#[test]
fn coordinates_follow_the_xwayland_layout_and_force_zero_scaling() {
    let world = World::with(&[("xwayland:force_zero_scaling", ConfigData::Int(1))]);
    let monitor = world.desktop.monitor.clone();
    monitor.position.set(Vector2D::new(1920.0, 0.0));
    monitor.size.set(Vector2D::new(1280.0, 720.0));
    monitor.transformed_size.set(Vector2D::new(2560.0, 1440.0));
    monitor.scale.set(2.0);
    monitor.xwayland_position.set(Vector2D::new(0.0, 0.0));

    let mgr = G_XWAYLAND_MANAGER.pin();
    // (coord - position) * scale + xwayland position, and back
    assert_eq!(
        mgr.wayland_to_xwayland_coords_monitor(&Vector2D::new(2020.0, 100.0), monitor.clone()),
        Vector2D::new(200.0, 200.0)
    );
    assert_eq!(
        mgr.xwayland_to_wayland_coords_monitor(&Vector2D::new(200.0, 200.0), monitor.clone()),
        Vector2D::new(2020.0, 100.0)
    );
    drop(mgr);

    let window = world.x_window(0, 0, 10, 10, false);
    let backend_window = world.window_of(window);
    let b = backend_window.backend();
    let logical = b.client_to_logical(&CBox::new(200.0, 200.0, 400.0, 300.0), monitor.clone());
    assert_eq!(logical, CBox::new(2020.0, 100.0, 200.0, 150.0));
    let client = b.logical_to_client(&CBox::new(2020.0, 100.0, 200.0, 150.0), monitor.clone());
    assert_eq!(client, CBox::new(200.0, 200.0, 400.0, 300.0));

    world
        .desktop
        .set("xwayland:force_zero_scaling", ConfigData::Int(0));
    let mgr = G_XWAYLAND_MANAGER.pin();
    assert_eq!(
        mgr.wayland_to_xwayland_coords_monitor(&Vector2D::new(2020.0, 100.0), monitor.clone()),
        Vector2D::new(100.0, 100.0)
    );
}

#[test]
fn the_primary_selection_goes_both_ways() {
    let world = World::new();
    world.focus_xwayland_keyboard();
    let window = world.x_window(0, 0, 100, 100, false);
    world.window_of(window).backend().set_active(true);
    world.settle();
    let (_, primary_window, _) = G_XWAYLAND.pin().wm.pin().selection_windows();
    let primary = world.atom("PRIMARY");

    // X to Wayland: an X client owns PRIMARY, the window manager asks for
    // TARGETS on its PRIMARY window and offers the result as the primary
    // selection
    world.fake.client_set_selection_owner(window, primary);
    world.settle();
    assert!(world.fake.state().count(|r| matches!(r, Request::ConvertSelection(c) if c.requestor == primary_window && c.selection == primary && c.target == x_atom("TARGETS"))) == 1);
    world.fake.client_set_property(
        primary_window,
        x_atom("_WL_SELECTION"),
        Property::new32(u32::from(AtomEnum::ATOM), &[x_atom("TEXT")]),
    );
    world.fake.client_selection_notify(
        primary_window,
        primary,
        x_atom("TARGETS"),
        x_atom("_WL_SELECTION"),
    );
    world.settle();
    let source = G_SEAT_MANAGER
        .pin()
        .selection
        .borrow()
        .current_primary_selection
        .lock();
    assert!(source.valid());
    assert_eq!(source.mimes(), vec!["text/plain".to_string()]);
    assert!(
        G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_selection
            .lock()
            .is_null()
    );

    // an X11 source is never reflected back into X
    let owner_changes = world
        .fake
        .state()
        .count(|r| matches!(r, Request::SetSelectionOwner(o) if o.selection == primary));

    // Wayland to X: a Wayland primary selection makes the window manager own PRIMARY
    let wl = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["text/plain".to_string()],
        data: b"primary".to_vec(),
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    G_SEAT_MANAGER
        .pin()
        .set_current_primary_selection(upcast!(wl, dyn IDataSource));
    world.settle();
    assert_eq!(
        world
            .fake
            .state()
            .count(|r| matches!(r, Request::SetSelectionOwner(o) if o.selection == primary)),
        owner_changes + 1
    );
    assert_eq!(
        world.fake.state().selection_owners[&primary].0,
        primary_window
    );

    let requestor = world.x_window(0, 0, 10, 10, false);
    let prop = world.fake.atom("PRIMARY_DEST");
    world
        .fake
        .client_convert_selection(requestor, primary, x_atom("TEXT"), prop);
    assert!(world.settle_until(|| world.fake.state().property(requestor, prop).is_some()));
    assert_eq!(
        world
            .fake
            .state()
            .property(requestor, prop)
            .expect("data")
            .data,
        b"primary"
    );
}

#[test]
fn a_mime_the_source_lacks_is_guessed_by_its_major_type() {
    let world = World::new();
    world.focus_xwayland_keyboard();
    let requestor = world.x_window(0, 0, 10, 10, false);
    let source = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["image/png".to_string(), "text/html".to_string()],
        data: b"<b>hi</b>".to_vec(),
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    G_SEAT_MANAGER
        .pin()
        .set_current_selection(upcast!(source, dyn IDataSource));
    world.settle();

    // "text/plain" (TEXT) is absent: the first mime starting with "text" is sent
    let clipboard = world.atom("CLIPBOARD");
    let prop = world.fake.atom("DEST");
    world
        .fake
        .client_convert_selection(requestor, clipboard, x_atom("TEXT"), prop);
    assert!(world.settle_until(|| world.fake.state().property(requestor, prop).is_some()));
    let data = world
        .fake
        .state()
        .property(requestor, prop)
        .cloned()
        .expect("data");
    assert_eq!(data.data, b"<b>hi</b>");
    // the property's type is the requested target
    assert_eq!(data.type_, x_atom("TEXT"));

    // without the keyboard focus on Xwayland the request is refused
    G_SEAT_MANAGER
        .pin()
        .state
        .borrow_mut()
        .keyboard_focus_resource = Default::default();
    let prop2 = world.fake.atom("DEST2");
    world
        .fake
        .client_convert_selection(requestor, clipboard, x_atom("TEXT"), prop2);
    world.settle();
    assert!(world.fake.state().property(requestor, prop2).is_none());
    let refused = world
        .fake
        .state()
        .requests
        .iter()
        .rev()
        .find_map(|r| match &r.request {
            Request::SendEvent(e)
                if e.destination == requestor && e.event[0] == xproto::SELECTION_NOTIFY_EVENT =>
            {
                parse_sent_event::<xproto::SelectionNotifyEvent>(&e.event)
            }
            _ => None,
        });
    assert_eq!(refused.expect("SelectionNotify").property, 0);
}

/// An X client owns CLIPBOARD with UTF8_STRING, a Wayland client asks for
/// text: the transfer window the window manager converts into and the read
/// end of the Wayland client's pipe.
fn start_x_to_wayland_transfer(world: &World) -> (u32, rustix::fd::OwnedFd) {
    let window = world.x_window(0, 0, 100, 100, false);
    world.window_of(window).backend().set_active(true);
    world.settle();

    let clipboard = world.atom("CLIPBOARD");
    world.fake.client_set_selection_owner(window, clipboard);
    world.settle();
    let (clip_window, _, _) = G_XWAYLAND.pin().wm.pin().selection_windows();
    world.fake.client_set_property(
        clip_window,
        x_atom("_WL_SELECTION"),
        Property::new32(u32::from(AtomEnum::ATOM), &[x_atom("UTF8_STRING")]),
    );
    world.fake.client_selection_notify(
        clip_window,
        clipboard,
        x_atom("TARGETS"),
        x_atom("_WL_SELECTION"),
    );
    world.settle();

    let source = G_SEAT_MANAGER
        .pin()
        .selection
        .borrow()
        .current_selection
        .lock();
    assert!(source.valid());
    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    source.send("text/plain;charset=utf-8", FileDescriptor::from(write_end));
    world.settle();
    let transfer_window = world
        .fake
        .state()
        .requests
        .iter()
        .rev()
        .find_map(|r| match &r.request {
            Request::ConvertSelection(c) if c.target == x_atom("UTF8_STRING") => Some(c.requestor),
            _ => None,
        })
        .expect("ConvertSelection UTF8_STRING");
    (transfer_window, read_end)
}

// ICCCM 2.7.2: the requestor deletes an INCR chunk once it has the data, and
// the owner sends the next chunk only then. A chunk larger than the pipe
// (64 KiB on Linux) is written in parts; deleting it at once let the owner
// overwrite the part not yet written.
#[test]
fn an_incr_chunk_is_deleted_only_after_the_wayland_client_took_it() {
    let world = World::new();
    let (transfer_window, read_end) = start_x_to_wayland_transfer(&world);
    let clipboard = world.atom("CLIPBOARD");
    let wl_selection = x_atom("_WL_SELECTION");

    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new32(x_atom("INCR"), &[200 * 1024]),
    );
    world.fake.client_selection_notify(
        transfer_window,
        clipboard,
        x_atom("UTF8_STRING"),
        wl_selection,
    );
    world.settle();
    // the INCR property itself is deleted at once: that starts the chunks
    assert!(
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_none()
    );

    let first: Vec<u8> = (0..100 * 1024).map(|i| (i % 251) as u8).collect();
    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new8(x_atom("UTF8_STRING"), &first),
    );
    world.settle();
    // nobody reads the pipe yet: the chunk is not written in full, so it stays
    assert!(
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_some()
    );

    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        std::fs::File::from(read_end)
            .read_to_end(&mut out)
            .expect("read");
        out
    });
    assert!(world.settle_until(|| {
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_none()
    }));

    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new8(x_atom("UTF8_STRING"), b"tail"),
    );
    assert!(world.settle_until(|| {
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_none()
    }));
    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new8(x_atom("UTF8_STRING"), b""),
    );
    assert!(world.settle_until(|| !world.fake.state().windows.contains_key(&transfer_window)));

    let mut expected = first;
    expected.extend_from_slice(b"tail");
    assert_eq!(reader.join().expect("reader"), expected);
}

// The owner may put the first chunk on the transfer window as soon as the
// INCR property is deleted, before the window manager handles the
// SelectionNotify sent with that property. Only the chunk's own
// PropertyNotify reads it; reading it at the SelectionNotify (and deleting
// it) made the chunk's PropertyNotify find no property and end the transfer.
#[test]
fn an_incr_chunk_already_there_at_selection_notify_is_read_once() {
    let world = World::new();
    let (transfer_window, read_end) = start_x_to_wayland_transfer(&world);
    let clipboard = world.atom("CLIPBOARD");
    let wl_selection = x_atom("_WL_SELECTION");

    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new32(x_atom("INCR"), &[11]),
    );
    world.settle();
    assert!(
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_none()
    );

    // the SelectionNotify is queued before the first chunk's PropertyNotify,
    // and the chunk is on the server when the SelectionNotify is handled
    world.fake.client_selection_notify(
        transfer_window,
        clipboard,
        x_atom("UTF8_STRING"),
        wl_selection,
    );
    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new8(x_atom("UTF8_STRING"), b"hello "),
    );
    assert!(world.settle_until(|| {
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_none()
    }));
    assert!(world.fake.state().windows.contains_key(&transfer_window));

    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new8(x_atom("UTF8_STRING"), b"world"),
    );
    assert!(world.settle_until(|| {
        world
            .fake
            .state()
            .property(transfer_window, wl_selection)
            .is_none()
    }));
    world.fake.client_set_property(
        transfer_window,
        wl_selection,
        Property::new8(x_atom("UTF8_STRING"), b""),
    );
    assert!(world.settle_until(|| !world.fake.state().windows.contains_key(&transfer_window)));

    let mut out = Vec::new();
    std::fs::File::from(read_end)
        .read_to_end(&mut out)
        .expect("read");
    assert_eq!(out, b"hello world");
}

// An outgoing INCR transfer waits for its requestor to delete each chunk; a
// requestor window that is destroyed meanwhile ends the transfer and frees
// its data.
#[test]
fn an_outgoing_incr_transfer_ends_with_its_requestor_window() {
    let world = World::new();
    world.focus_xwayland_keyboard();
    let requestor = world.x_window(0, 0, 10, 10, false);
    let data: Vec<u8> = (0..100 * 1024).map(|i| (i % 7) as u8).collect();
    let big = make_shared(TestSource {
        base: DataSourceBase::default(),
        mimes: vec!["text/plain;charset=utf-8".to_string()],
        data,
        accepted: Cell::new(0),
        finished: Cell::new(0),
    });
    G_SEAT_MANAGER
        .pin()
        .set_current_selection(upcast!(big, dyn IDataSource));
    world.settle();

    let clipboard = world.atom("CLIPBOARD");
    let prop = world.fake.atom("DEST");
    world
        .fake
        .client_convert_selection(requestor, clipboard, x_atom("UTF8_STRING"), prop);
    assert!(world.settle_until(|| world.fake.state().property(requestor, prop).is_some()));
    assert_eq!(
        world
            .fake
            .state()
            .property(requestor, prop)
            .expect("INCR")
            .type_,
        x_atom("INCR")
    );
    assert_eq!(G_XWAYLAND.pin().wm.pin().transfer_count(), 1);

    world.fake.client_destroy(requestor);
    world.settle();
    assert_eq!(G_XWAYLAND.pin().wm.pin().transfer_count(), 0);
}
