// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/desktop/view/window/wayland_backend and of the
// window's lifecycle through xdg-shell.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// Expected values are worked out from the backend, the window and the
// xdg-shell protocol text. The protocol runs in process: the compositor's
// display with the globals this file needs and a client of
// hyperwm-test-client over a socketpair.

mod window_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window::{WindowAlpha, WindowState};
use hyperwm_compositor::desktop::view::window::window_backend::{
    BackendResizeEdge, BackendState, BackendType,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::xdg_shell::{
    PROTO_XDG_SHELL, XdgShellProtocol, XdgSurfaceResource, XdgToplevelResizeRequest,
    XdgToplevelResource,
};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols::xdg_shell as server_xdg;
use hyperwm_test_client::client::wayland::CcWlSurface;
use hyperwm_test_client::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XDG_WM_BASE_INTERFACE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use window_support::Desktop;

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

fn fake_texture() -> Sp<dyn ITexture> {
    upcast!(
        make_shared(FakeTexture {
            base: TextureBase::default()
        }),
        dyn ITexture
    )
}

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect()
}

/// width, height and states of every `xdg_toplevel.configure`.
type ToplevelConfigures = Rc<RefCell<Vec<(i32, i32, Vec<u32>)>>>;

/// A desktop with xdg-shell and a bound xdg_wm_base.
struct Fixture {
    d: Desktop,
    wm_base: Sp<CcXdgWmBase>,
    pings: Rc<RefCell<Vec<u32>>>,
}

/// A toplevel and its server objects, with the configures its client got.
struct Toplevel {
    surface: Sp<CcWlSurface>,
    server_surface: Sp<WlSurfaceResource>,
    xdg: Sp<CcXdgSurface>,
    server: Sp<XdgSurfaceResource>,
    toplevel: Sp<CcXdgToplevel>,
    server_toplevel: Sp<XdgToplevelResource>,
    window: WindowSp,
    /// width, height and states of every `xdg_toplevel.configure`.
    configures: ToplevelConfigures,
    /// serials of every `xdg_surface.configure`.
    serials: Rc<RefCell<Vec<u32>>>,
    closes: Rc<Cell<u32>>,
    texture: Rc<Cell<Option<bool>>>,
    _texture_listener: ListenerHandle,
}

impl Fixture {
    fn new() -> Fixture {
        // the clients are this test process: its environment must not hand a
        // window an initial workspace token
        let d = Desktop::new(&[(
            "misc:initial_workspace_tracking",
            hyperwm_compositor::config::config_value::ConfigData::Int(0),
        )]);
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
                9,
                "WLSeat",
            )
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(this, &server_xdg::XDG_WM_BASE_INTERFACE, 7, "XDGShell")
        }));
        let (registry, globals) = d.client.globals(&d.event_loop.display);
        let wm_base = CcXdgWmBase::new(TestClient::bind(
            &registry,
            &globals,
            &XDG_WM_BASE_INTERFACE,
            7,
        ));
        let pings = Rc::new(RefCell::new(Vec::new()));
        let p = pings.clone();
        wm_base.set_ping(move |_, serial| p.borrow_mut().push(serial));
        let f = Fixture { d, wm_base, pings };
        f.roundtrip();
        f
    }

    fn roundtrip(&self) {
        self.d.client.roundtrip(&self.d.event_loop.display);
    }

    fn toplevel(&self) -> Toplevel {
        let surface = CcWlSurface::new(
            self.d
                .compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.roundtrip();
        let server_surface = WlSurfaceResource::from_resource(
            &self
                .d
                .client
                .server_client
                .get_object(surface.proxy().unwrap().id())
                .unwrap(),
        );
        // sets the surface's current texture on every commit, before the
        // role's commit handler runs (as the renderer would for a buffer)
        let texture = Rc::new(Cell::new(None::<bool>));
        let t = texture.clone();
        let w = server_surface.downgrade();
        let texture_listener = server_surface.events.commit.listen(move |_| {
            let surface = w.pin();
            match t.get() {
                Some(true) => surface.current.borrow_mut().texture = fake_texture(),
                Some(false) => surface.current.borrow_mut().texture = Sp::null(),
                None => {}
            }
        });

        let created = Rc::new(RefCell::new(Vec::<WindowSp>::new()));
        let c = created.clone();
        let _l = bus()
            .events
            .window
            .create
            .listen(move |w: &WindowSp| c.borrow_mut().push(w.clone()));

        let xdg = CcXdgSurface::new(
            self.wm_base
                .send_get_xdg_surface(&surface)
                .expect("get_xdg_surface"),
        );
        let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().expect("get_toplevel"));
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        toplevel.set_configure(move |_, w, h, states| c.borrow_mut().push((w, h, u32s(states))));
        let closes = Rc::new(Cell::new(0));
        let cl = closes.clone();
        toplevel.set_close(move |_| cl.set(cl.get() + 1));
        let serials = Rc::new(RefCell::new(Vec::new()));
        let s = serials.clone();
        xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
        self.roundtrip();

        let server = XdgSurfaceResource::from_resource(
            &self
                .d
                .client
                .server_client
                .get_object(xdg.proxy().unwrap().id())
                .unwrap(),
        );
        let server_toplevel = XdgToplevelResource::from_resource(
            &self
                .d
                .client
                .server_client
                .get_object(toplevel.proxy().unwrap().id())
                .unwrap(),
        );
        assert_eq!(created.borrow().len(), 1, "getToplevel creates one window");
        let window = created.borrow()[0].clone();
        Toplevel {
            surface,
            server_surface,
            xdg,
            server,
            toplevel,
            server_toplevel,
            window,
            configures,
            serials,
            closes,
            texture,
            _texture_listener: texture_listener,
        }
    }

    /// The initial commit, the ack of its configure, then a commit with a
    /// texture: the toplevel maps.
    fn map(&self, t: &Toplevel) {
        t.surface.send_commit();
        self.roundtrip();
        let serial = *t
            .serials
            .borrow()
            .last()
            .expect("a configure after the initial commit");
        t.xdg.send_ack_configure(serial);
        t.texture.set(Some(true));
        t.surface.send_damage(0, 0, 1, 1);
        t.surface.send_commit();
        self.roundtrip();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.d.event_loop.display.destroy_clients();
        PROTO_XDG_SHELL.reset();
        PROTO_SEAT.reset();
    }
}

#[test]
fn wayland_backend_creates_and_attaches_the_window() {
    let f = Fixture::new();
    let t = f.toplevel();
    let w = &t.window;

    // the toplevel knows its window and the window state holds it
    assert!(t.server_toplevel.window.get() == w.downgrade());
    assert!(window_state().windows().contains(w));
    // the window's surface is the toplevel's
    assert!(w.wl_surface().resource() == t.server_surface);
    assert!(
        hyperwm_compositor::desktop::view::window::window::Window::from_view(
            &w.wl_surface().view()
        ) == *w
    );

    let b = w.backend();
    assert_eq!(b.type_(), BackendType::Wayland);
    assert!(!b.is_x11());
    assert!(b.valid());
    assert!(!b.is_mapped());
    assert!(b.initial_commit());
    assert_eq!(b.pid(), std::process::id() as i32);
    assert_eq!(b.client_id().type_, BackendType::Wayland);
    assert_ne!(b.client_id().id, 0);
    assert!(b.surface() == t.server_surface);
    assert!(!b.parent().valid());
    assert_eq!(b.surface_scale(), 1.0);
    let bx = CBox::new(1.0, 2.0, 3.0, 4.0);
    assert_eq!(b.client_to_logical(&bx, Sp::null()), bx);
    assert_eq!(b.logical_to_client(&bx, Sp::null()), bx);
    assert_eq!(
        b.surface_local_to_buffer(Vector2D::new(3.0, 4.0)),
        Vector2D::new(3.0, 4.0)
    );
    assert_eq!(
        b.buffer_to_surface_local(Vector2D::new(3.0, 4.0)),
        Vector2D::new(3.0, 4.0)
    );
}

#[test]
fn wayland_backend_metadata_follows_the_toplevel() {
    let f = Fixture::new();
    let t = f.toplevel();
    t.toplevel.send_set_title("Title");
    t.toplevel.send_set_app_id("org.example.App");
    f.roundtrip();

    let m = t.window.backend().metadata();
    assert_eq!(m.title, "Title");
    assert_eq!(m.app_id, "org.example.App");
    assert_eq!(m.tag, None);
    // the window took the changes
    assert_eq!(t.window.metadata().title(), "Title");
    assert_eq!(t.window.metadata().app_id(), "org.example.App");
}

#[test]
fn wayland_backend_traits_and_geometry_hints() {
    let f = Fixture::new();
    let parent = f.toplevel();
    let t = f.toplevel();

    let traits = t.window.backend().traits();
    assert!(!traits.transient);
    assert!(!traits.suggests_float);
    assert!(traits.wants_focus);

    // a fixed width suggests floating
    t.toplevel.send_set_min_size(300, 200);
    t.toplevel.send_set_max_size(300, 0);
    t.xdg.send_set_window_geometry(5, 6, 300, 200);
    t.surface.send_commit();
    f.roundtrip();
    assert!(t.window.backend().traits().suggests_float);
    let hints = t.window.backend().geometry_hints(BackendState::Current);
    // the minimum includes the geometry's offset; a max below 5 is unbounded
    assert_eq!(hints.min_size, Some(Vector2D::new(305.0, 206.0)));
    assert_eq!(hints.max_size, Some(Vector2D::new(305.0, f64::MAX)));
    assert!(t.window.suggests_float(false));
    assert_eq!(
        t.window.backend().geometry().box_,
        CBox::new(5.0, 6.0, 300.0, 200.0)
    );

    // a parent makes the toplevel transient and floating
    let other = f.toplevel();
    other.toplevel.send_set_parent(Some(&parent.toplevel));
    f.roundtrip();
    let traits = other.window.backend().traits();
    assert!(traits.transient);
    assert!(traits.suggests_float);
    // the parent window counts only once it is mapped
    assert!(!other.window.backend().parent().valid());
}

#[test]
fn wayland_backend_configure_sends_sizes_once_and_tracks_acks() {
    let f = Fixture::new();
    let t = f.toplevel();
    let b = t.window.backend();

    b.configure(&CBox::new(0.0, 0.0, 640.0, 480.0), Sp::null(), false);
    f.roundtrip();
    assert_eq!(
        t.configures.borrow().last().map(|c| (c.0, c.1)),
        Some((640, 480))
    );
    let sent = t.configures.borrow().len();

    // the same size again is not sent, unless forced
    b.configure(&CBox::new(10.0, 10.0, 640.0, 480.0), Sp::null(), false);
    f.roundtrip();
    assert_eq!(t.configures.borrow().len(), sent);
    b.configure(&CBox::new(10.0, 10.0, 640.0, 480.0), Sp::null(), true);
    f.roundtrip();
    assert_eq!(t.configures.borrow().len(), sent + 1);

    // the client's ack of that configure acknowledges its size
    let serial = *t.serials.borrow().last().unwrap();
    t.xdg.send_ack_configure(serial);
    f.roundtrip();
    let pending = t.server_surface.pending.borrow().clone();
    assert_eq!(pending.acked_size, Vector2D::new(640.0, 480.0));
    assert!(pending.updated.acked);
}

#[test]
fn wayland_backend_initial_commit_configures_the_predicted_size() {
    let f = Fixture::new();
    let t = f.toplevel();
    let before = t.configures.borrow().len();
    t.surface.send_commit();
    f.roundtrip();
    // the window answered the initial commit with the layout's prediction:
    // dwindle predicts the focused monitor's size when nothing is open
    // (changed by layout-core-tiled: the stub layout predicted 0x0)
    assert_eq!(t.configures.borrow().len(), before + 1);
    assert_eq!(
        t.configures.borrow().last().map(|c| (c.0, c.1)),
        Some((1920, 1080))
    );
    assert!(!t.window.backend().initial_commit());
}

#[test]
fn wayland_backend_state_setters_reach_the_toplevel() {
    let f = Fixture::new();
    let t = f.toplevel();
    let b = t.window.backend();

    b.set_active(true);
    f.roundtrip();
    assert!(
        t.configures
            .borrow()
            .last()
            .unwrap()
            .2
            .contains(&u32::from(server_xdg::XdgToplevelState::ACTIVATED))
    );

    b.set_fullscreen(true);
    f.roundtrip();
    assert!(
        t.configures
            .borrow()
            .last()
            .unwrap()
            .2
            .contains(&u32::from(server_xdg::XdgToplevelState::FULLSCREEN))
    );

    b.set_resizing(true);
    f.roundtrip();
    assert!(
        t.configures
            .borrow()
            .last()
            .unwrap()
            .2
            .contains(&u32::from(server_xdg::XdgToplevelState::RESIZING))
    );

    // maximized states are never propagated by the backend
    let sent = t.configures.borrow().len();
    b.set_maximized(false);
    f.roundtrip();
    assert_eq!(t.configures.borrow().len(), sent);

    assert!(b.set_suspended(true));
    f.roundtrip();
    assert!(
        t.configures
            .borrow()
            .last()
            .unwrap()
            .2
            .contains(&u32::from(server_xdg::XdgToplevelState::SUSPENDED))
    );

    b.close();
    f.roundtrip();
    assert_eq!(t.closes.get(), 1);

    b.ping();
    f.roundtrip();
    assert_eq!(f.pings.borrow().len(), 1);

    // the client's pong reaches the backend's event
    let pongs = Rc::new(Cell::new(0));
    let p = pongs.clone();
    let _l = b.events().pong.listen(move |_| p.set(p.get() + 1));
    f.wm_base.send_pong(f.pings.borrow()[0]);
    f.roundtrip();
    assert_eq!(pongs.get(), 1);
}

#[test]
fn wayland_backend_client_state_requests_reach_the_window() {
    let f = Fixture::new();
    let t = f.toplevel();
    t.toplevel.send_set_fullscreen(None);
    f.roundtrip();
    // the window is not mapped: the request waits for the map
    assert_eq!(
        t.window.fullscreen_policy().pending_client_request().mode,
        Some(FullscreenMode::Fullscreen)
    );

    t.toplevel.send_unset_fullscreen();
    f.roundtrip();
    assert_eq!(
        t.window.fullscreen_policy().pending_client_request().mode,
        None
    );
}

#[test]
fn wayland_backend_maximize_requests_carry_the_inverse_state() {
    let f = Fixture::new();
    let t = f.toplevel();
    f.map(&t);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let r = requests.clone();
    let _l = t
        .window
        .backend()
        .events()
        .state_request
        .listen(move |request| r.borrow_mut().push(*request));

    // not maximized (the stub controller has no fullscreen state): the
    // request asks for maximized
    t.toplevel.send_set_maximized();
    f.roundtrip();
    let last = *requests.borrow().last().expect("a state request");
    assert_eq!(last.maximized, Some(true));
    assert_eq!(last.fullscreen, None);
    assert_eq!(last.minimized, None);

    // a mapped window takes no pending request
    assert_eq!(
        t.window.fullscreen_policy().pending_client_request().mode,
        None
    );
}

#[test]
fn wayland_backend_resize_requests_are_normalized() {
    let f = Fixture::new();
    let t = f.toplevel();
    let edges = Rc::new(RefCell::new(Vec::new()));
    let e = edges.clone();
    let _l = t
        .window
        .backend()
        .events()
        .resize_request
        .listen(move |edge| e.borrow_mut().push(*edge));
    let moves = Rc::new(Cell::new(0));
    let m = moves.clone();
    let _m = t
        .window
        .backend()
        .events()
        .move_request
        .listen(move |_| m.set(m.get() + 1));

    for (xdg_edge, edge) in [
        (
            server_xdg::XdgToplevelResizeEdge::TOP,
            BackendResizeEdge::Top,
        ),
        (
            server_xdg::XdgToplevelResizeEdge::BOTTOM_RIGHT,
            BackendResizeEdge::BottomRight,
        ),
        (
            server_xdg::XdgToplevelResizeEdge::LEFT,
            BackendResizeEdge::Left,
        ),
        (
            server_xdg::XdgToplevelResizeEdge::NONE,
            BackendResizeEdge::None,
        ),
    ] {
        t.server_toplevel
            .events
            .request_resize
            .emit(XdgToplevelResizeRequest {
                seat: Sp::null(),
                serial: 0,
                edges: xdg_edge,
            });
        assert_eq!(edges.borrow().last(), Some(&edge));
    }
    t.server_toplevel.events.request_move.emit(
        hyperwm_compositor::protocols::xdg_shell::XdgToplevelMoveRequest {
            seat: Sp::null(),
            serial: 0,
        },
    );
    assert_eq!(moves.get(), 1);
}

#[test]
fn wayland_backend_announces_new_popups() {
    let f = Fixture::new();
    let t = f.toplevel();
    // popups are announced by a mapped parent
    f.map(&t);
    let popups = Rc::new(Cell::new(0));
    let p = popups.clone();
    let _l = t.window.backend().events().new_popup.listen(move |popup| {
        assert!(popup.valid());
        p.set(p.get() + 1);
    });

    let positioner = CcXdgPositioner::new(f.wm_base.send_create_positioner().expect("positioner"));
    positioner.send_set_size(50, 20);
    positioner.send_set_anchor_rect(0, 0, 10, 10);
    let surface = CcWlSurface::new(
        f.d.compositor
            .send_create_surface()
            .expect("create_surface"),
    );
    let xdg = CcXdgSurface::new(
        f.wm_base
            .send_get_xdg_surface(&surface)
            .expect("get_xdg_surface"),
    );
    let _popup = CcXdgPopup::new(
        xdg.send_get_popup(Some(&t.xdg), &positioner)
            .expect("get_popup"),
    );
    f.roundtrip();
    assert_eq!(popups.get(), 1);
}

#[test]
fn wayland_toplevel_maps_unmaps_and_destroys_its_window() {
    let f = Fixture::new();
    let t = f.toplevel();
    let w = t.window.clone();

    f.map(&t);
    assert!(t.server.mapped.get());
    assert!(w.mapped());
    assert!(w.backend().is_mapped());
    assert!(w.workspace.get() == f.d.workspace);
    assert!(!(w.state.get() & WindowState::FIRST_MAP).any());
    assert_eq!(w.presentation().alpha_goal(WindowAlpha::Fade), 1.0);

    // losing the texture unmaps
    t.texture.set(Some(false));
    t.surface.send_attach(None, 0, 0);
    t.surface.send_commit();
    f.roundtrip();
    assert!(!w.mapped());
    assert!(!w.backend().is_mapped());
    assert!(w.backend().initial_commit());

    // the client destroys its toplevel: the backend is gone and the window
    // leaves the window state
    t.toplevel.send_destroy();
    t.xdg.send_destroy();
    f.roundtrip();
    assert!(!w.backend().valid());
    assert!(!window_state().windows().contains(&w));
}

#[test]
fn wayland_backend_reported_size_is_the_acked_size() {
    let f = Fixture::new();
    let t = f.toplevel();
    f.map(&t);
    // the ack of the initial configure (the layout's prediction, the
    // monitor's size; changed by layout-core-tiled) was applied by the
    // mapping commit
    assert_eq!(
        t.window.backend().reported_size(),
        Vector2D::new(1920.0, 1080.0)
    );

    t.window
        .backend()
        .configure(&CBox::new(0.0, 0.0, 320.0, 240.0), Sp::null(), false);
    f.roundtrip();
    t.xdg
        .send_ack_configure(*t.serials.borrow().last().unwrap());
    t.surface.send_commit();
    f.roundtrip();
    assert_eq!(
        t.window.backend().reported_size(),
        Vector2D::new(320.0, 240.0)
    );
}
