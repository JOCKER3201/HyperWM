// HyperWM tests of src/protocols/xdg_decoration.rs, server_decoration_kde.rs,
// xdg_activation.rs, xdg_dialog.rs, xdg_tag.rs, xdg_bell.rs and
// xdg_foreign_v2.rs, with in-process clients over socketpairs and xdg-shell
// toplevels that map real windows. Expected values come from the protocol
// implementations and the protocol XMLs (server-decoration-kde: HyperWM's own
// description of the protocol, the same values).
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.

mod desktop_protocols_support;
mod window_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use desktop_protocols_support::{Log, ProtocolGuard, Protocols, log};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::window::window::WindowHints;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol, WlSeatResource};
use hyperwm_compositor::protocols::xdg_shell::{
    PROTO_XDG_SHELL, XdgShellProtocol, XdgToplevelResource,
};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols::kde_server_decoration::OrgKdeKwinServerDecorationManagerMode;
use hyperwm_protocols::xdg_decoration_unstable_v1::ZxdgToplevelDecorationV1Error;
use hyperwm_protocols::xdg_foreign_unstable_v2::{ZxdgExporterV2Error, ZxdgImportedV2Error};
use hyperwm_test_client::client::kde_server_decoration::{
    CcOrgKdeKwinServerDecoration, CcOrgKdeKwinServerDecorationManager,
    ORG_KDE_KWIN_SERVER_DECORATION_MANAGER_INTERFACE,
};
use hyperwm_test_client::client::wayland::{
    CcWlRegistry, CcWlSeat, CcWlSurface, WL_SEAT_INTERFACE,
};
use hyperwm_test_client::client::xdg_activation_v1::{
    CcXdgActivationTokenV1, CcXdgActivationV1, XDG_ACTIVATION_V1_INTERFACE,
};
use hyperwm_test_client::client::xdg_decoration_unstable_v1::{
    CcZxdgDecorationManagerV1, CcZxdgToplevelDecorationV1, ZXDG_DECORATION_MANAGER_V1_INTERFACE,
    ZxdgToplevelDecorationV1Mode,
};
use hyperwm_test_client::client::xdg_dialog_v1::{
    CcXdgDialogV1, CcXdgWmDialogV1, XDG_WM_DIALOG_V1_INTERFACE,
};
use hyperwm_test_client::client::xdg_foreign_unstable_v2::{
    CcZxdgExportedV2, CcZxdgExporterV2, CcZxdgImportedV2, CcZxdgImporterV2,
    ZXDG_EXPORTER_V2_INTERFACE, ZXDG_IMPORTER_V2_INTERFACE,
};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XDG_WM_BASE_INTERFACE,
};
use hyperwm_test_client::client::xdg_system_bell_v1::{
    CcXdgSystemBellV1, XDG_SYSTEM_BELL_V1_INTERFACE,
};
use hyperwm_test_client::client::xdg_toplevel_tag_v1::{
    CcXdgToplevelTagManagerV1, XDG_TOPLEVEL_TAG_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_test_client::{Interface, Proxy};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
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

/// A desktop with xdg-shell, the seat and this unit's xdg protocols, and a
/// bound xdg_wm_base.
struct XdgTest {
    registry: Sp<CcWlRegistry>,
    globals: Vec<(u32, String, u32)>,
    wm_base: Sp<CcXdgWmBase>,
    // Dropped before the desktop: the protocols reset before the display.
    _protocols: ProtocolGuard,
    d: Desktop,
}

impl XdgTest {
    fn new() -> XdgTest {
        XdgTest::with_options(&[])
    }

    fn with_options(extra: &[(&'static str, ConfigData)]) -> XdgTest {
        // the clients are this test process: its environment must not hand a
        // window an initial workspace token
        let mut options = vec![("misc:initial_workspace_tracking", ConfigData::Int(0))];
        options.extend_from_slice(extra);
        let d = Desktop::new(&options);
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
                9,
                "WLSeat",
            )
        }));
        // the seat manager follows the seat's resources (serials) when it is
        // created after the seat protocol, as at startup
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(
                this,
                &hyperwm_protocols::xdg_shell::XDG_WM_BASE_INTERFACE,
                7,
                "XDGShell",
            )
        }));
        let protocols = Protocols {
            xdg_decoration: true,
            server_decoration_kde: true,
            activation: true,
            xdg_dialog: true,
            xdg_tag: true,
            xdg_bell: true,
            xdg_foreign: true,
            ..Protocols::default()
        }
        .create();
        let (registry, globals) = d.client.globals(&d.event_loop.display);
        let wm_base = CcXdgWmBase::new(TestClient::bind(
            &registry,
            &globals,
            &XDG_WM_BASE_INTERFACE,
            7,
        ));
        let w = wm_base.clone();
        wm_base.set_ping(move |_, serial| w.send_pong(serial));
        let t = XdgTest {
            registry,
            globals,
            wm_base,
            _protocols: protocols,
            d,
        };
        t.roundtrip();
        t
    }

    fn roundtrip(&self) {
        self.d.client.roundtrip(&self.d.event_loop.display);
    }

    fn bind(&self, interface: &'static Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    /// Pumps both ends until the client got a protocol error.
    fn expect_error(&self) -> (u32, u32, String) {
        for _ in 0..100 {
            hyperwm_test_client::harness::dispatch_server(&self.d.event_loop.display);
            let _ = self.d.client.conn.read_events();
            if let Some(error) = self.d.client.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }

    fn server_object<T>(
        &self,
        id: u32,
        from: impl Fn(&hyperwm_wayland_server::Resource) -> Sp<T>,
    ) -> Sp<T> {
        from(
            &self
                .d
                .client
                .server_client
                .get_object(id)
                .expect("server object"),
        )
    }

    /// A plain wl_surface with no role.
    fn surface(&self) -> Sp<CcWlSurface> {
        let surface = CcWlSurface::new(
            self.d
                .compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.roundtrip();
        surface
    }

    /// An xdg_toplevel (not mapped) and its window.
    fn toplevel(&self) -> Toplevel {
        let surface = self.surface();
        let server_surface = self.server_object(
            surface.proxy().unwrap().id(),
            WlSurfaceResource::from_resource,
        );
        let w = server_surface.downgrade();
        let with_texture = Rc::new(Cell::new(false));
        let wt = with_texture.clone();
        // a committed buffer's texture, as the renderer would make it
        let texture_listener = server_surface.events.commit.listen(move |_| {
            if wt.get() {
                w.pin().current.borrow_mut().texture = upcast!(
                    make_shared(FakeTexture {
                        base: TextureBase::default()
                    }),
                    dyn ITexture
                );
            }
        });
        let created: Log<WindowSp> = log();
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
        let serials: Log<u32> = log();
        let s = serials.clone();
        xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
        self.roundtrip();
        let server_toplevel = self.server_object(
            toplevel.proxy().unwrap().id(),
            XdgToplevelResource::from_resource,
        );
        let window = created.borrow().first().cloned().expect("a window");
        Toplevel {
            surface,
            xdg,
            toplevel,
            server_toplevel,
            window,
            serials,
            with_texture,
            _texture_listener: texture_listener,
        }
    }

    /// The initial commit, its ack and a commit with a buffer: the toplevel
    /// maps (and its window gets the focus).
    fn map(&self, t: &Toplevel) {
        t.surface.send_commit();
        self.roundtrip();
        let serial = *t.serials.borrow().last().expect("a configure");
        t.xdg.send_ack_configure(serial);
        t.with_texture.set(true);
        t.surface.send_damage(0, 0, 1, 1);
        t.surface.send_commit();
        self.roundtrip();
        assert!(t.window.mapped(), "the toplevel maps");
    }

    fn seat(&self) -> Sp<CcWlSeat> {
        let seat = CcWlSeat::new(self.bind(&WL_SEAT_INTERFACE, 9));
        self.roundtrip();
        seat
    }
}

impl Drop for XdgTest {
    fn drop(&mut self) {
        self.d.event_loop.display.destroy_clients();
        PROTO_XDG_SHELL.reset();
        PROTO_SEAT.reset();
    }
}

struct Toplevel {
    surface: Sp<CcWlSurface>,
    xdg: Sp<CcXdgSurface>,
    toplevel: Sp<CcXdgToplevel>,
    server_toplevel: Sp<XdgToplevelResource>,
    window: WindowSp,
    serials: Log<u32>,
    with_texture: Rc<Cell<bool>>,
    _texture_listener: ListenerHandle,
}

// xdg-decoration-unstable-v1

fn decoration_modes(deco: &CcZxdgToplevelDecorationV1) -> Log<u32> {
    let modes = log();
    let m = modes.clone();
    deco.set_configure(move |_, mode| m.borrow_mut().push(mode.0));
    modes
}

#[test]
fn xdg_decoration_always_answers_server_side() {
    let t = XdgTest::new();
    let manager = CcZxdgDecorationManagerV1::new(t.bind(&ZXDG_DECORATION_MANAGER_V1_INTERFACE, 2));
    let tl = t.toplevel();
    let deco = CcZxdgToplevelDecorationV1::new(
        manager
            .send_get_toplevel_decoration(&tl.toplevel)
            .expect("decoration"),
    );
    let modes = decoration_modes(&deco);
    t.roundtrip();
    let server = ZxdgToplevelDecorationV1Mode::SERVER_SIDE.0;
    assert_eq!(*modes.borrow(), vec![server]);

    deco.send_set_mode(ZxdgToplevelDecorationV1Mode::CLIENT_SIDE);
    t.roundtrip();
    deco.send_set_mode(ZxdgToplevelDecorationV1Mode::SERVER_SIDE);
    t.roundtrip();
    deco.send_unset_mode();
    t.roundtrip();
    assert_eq!(*modes.borrow(), vec![server, server, server, server]);
}

#[test]
fn xdg_decoration_second_object_for_a_toplevel_is_already_constructed() {
    let t = XdgTest::new();
    let manager = CcZxdgDecorationManagerV1::new(t.bind(&ZXDG_DECORATION_MANAGER_V1_INTERFACE, 2));
    let tl = t.toplevel();
    let _deco = manager
        .send_get_toplevel_decoration(&tl.toplevel)
        .expect("decoration");
    t.roundtrip();
    let _again = manager
        .send_get_toplevel_decoration(&tl.toplevel)
        .expect("decoration");
    let (object, code, _message) = t.expect_error();
    assert_eq!(object, manager.proxy().unwrap().id());
    assert_eq!(code, ZxdgToplevelDecorationV1Error::ALREADY_CONSTRUCTED.0);
}

#[test]
fn xdg_decoration_can_be_recreated_after_destroy() {
    let t = XdgTest::new();
    let manager = CcZxdgDecorationManagerV1::new(t.bind(&ZXDG_DECORATION_MANAGER_V1_INTERFACE, 2));
    let tl = t.toplevel();
    let deco = CcZxdgToplevelDecorationV1::new(
        manager
            .send_get_toplevel_decoration(&tl.toplevel)
            .expect("decoration"),
    );
    t.roundtrip();
    deco.send_destroy();
    t.roundtrip();
    let again = CcZxdgToplevelDecorationV1::new(
        manager
            .send_get_toplevel_decoration(&tl.toplevel)
            .expect("decoration"),
    );
    let modes = decoration_modes(&again);
    t.roundtrip();
    assert_eq!(
        *modes.borrow(),
        vec![ZxdgToplevelDecorationV1Mode::SERVER_SIDE.0]
    );
}

#[test]
fn xdg_decoration_manager_destroy_keeps_decorations() {
    let t = XdgTest::new();
    let manager = CcZxdgDecorationManagerV1::new(t.bind(&ZXDG_DECORATION_MANAGER_V1_INTERFACE, 2));
    let tl = t.toplevel();
    let deco = CcZxdgToplevelDecorationV1::new(
        manager
            .send_get_toplevel_decoration(&tl.toplevel)
            .expect("decoration"),
    );
    let modes = decoration_modes(&deco);
    t.roundtrip();
    manager.send_destroy();
    t.roundtrip();
    deco.send_unset_mode();
    t.roundtrip();
    assert_eq!(modes.borrow().len(), 2);
}

// org_kde_kwin_server_decoration

#[test]
fn kde_manager_announces_the_server_default_mode() {
    let t = XdgTest::new();
    let manager = CcOrgKdeKwinServerDecorationManager::new(
        t.bind(&ORG_KDE_KWIN_SERVER_DECORATION_MANAGER_INTERFACE, 1),
    );
    let defaults = log();
    let d = defaults.clone();
    manager.set_default_mode(move |_, mode| d.borrow_mut().push(mode));
    t.roundtrip();
    assert_eq!(
        *defaults.borrow(),
        vec![OrgKdeKwinServerDecorationManagerMode::SERVER.0]
    );
}

#[test]
fn kde_decoration_sends_server_and_stops_answering_after_four_requests() {
    let t = XdgTest::new();
    let manager = CcOrgKdeKwinServerDecorationManager::new(
        t.bind(&ORG_KDE_KWIN_SERVER_DECORATION_MANAGER_INTERFACE, 1),
    );
    let surface = t.surface();
    let deco =
        CcOrgKdeKwinServerDecoration::new(manager.send_create(&surface).expect("decoration"));
    let modes = log();
    let m = modes.clone();
    deco.set_mode(move |_, mode| m.borrow_mut().push(mode));
    t.roundtrip();
    let server = OrgKdeKwinServerDecorationManagerMode::SERVER.0;
    assert_eq!(*modes.borrow(), vec![server]);

    for _ in 0..6 {
        deco.send_request_mode(OrgKdeKwinServerDecorationManagerMode::CLIENT.0);
        t.roundtrip();
    }
    // the default plus four answers: "don't start a tug of war"
    assert_eq!(*modes.borrow(), vec![server; 5]);

    deco.send_release();
    t.roundtrip();
    let again =
        CcOrgKdeKwinServerDecoration::new(manager.send_create(&surface).expect("decoration"));
    let modes = log();
    let m = modes.clone();
    again.set_mode(move |_, mode| m.borrow_mut().push(mode));
    t.roundtrip();
    assert_eq!(*modes.borrow(), vec![server]);
}

// xdg-activation-v1

/// Commits a token (with `serial` on `seat` when given) and returns what
/// `done` carried.
fn commit_token(
    t: &XdgTest,
    activation: &CcXdgActivationV1,
    serial: Option<(u32, &CcWlSeat)>,
) -> (Sp<CcXdgActivationTokenV1>, String) {
    let token = CcXdgActivationTokenV1::new(activation.send_get_activation_token().expect("token"));
    let done: Log<String> = log();
    let d = done.clone();
    token.set_done(move |_, s| d.borrow_mut().push(s.to_owned()));
    token.send_set_app_id("org.example.app");
    if let Some((serial, seat)) = serial {
        token.send_set_serial(serial, seat);
    }
    token.send_commit();
    t.roundtrip();
    let s = done.borrow().last().cloned().expect("done");
    (token, s)
}

fn urgent_log(window: &WindowSp) -> (Rc<Cell<u32>>, ListenerHandle) {
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let w = window.clone();
    let l = bus().events.window.urgent.listen(move |u| {
        if *u == w {
            c.set(c.get() + 1);
        }
    });
    (count, l)
}

#[test]
fn activation_token_without_a_serial_only_marks_urgent() {
    let t = XdgTest::with_options(&[("misc:focus_on_activate", ConfigData::Int(1))]);
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let a = t.toplevel();
    t.map(&a);
    let b = t.toplevel();
    t.map(&b);
    assert!(focus_state().window() == b.window);
    let (urgent, _l) = urgent_log(&a.window);

    let (_token, token) = commit_token(&t, &activation, None);
    assert!(!token.is_empty());
    activation.send_activate(&token, &a.surface);
    t.roundtrip();

    assert_eq!(urgent.get(), 1);
    assert!((a.window.hints.get().0 & WindowHints::URGENT.0) != 0);
    assert!(focus_state().window() == b.window);
}

#[test]
fn activation_token_with_a_valid_serial_activates() {
    // no pointer manager here: activation would warp the cursor
    let t = XdgTest::with_options(&[
        ("misc:focus_on_activate", ConfigData::Int(1)),
        ("cursor:no_warps", ConfigData::Int(1)),
    ]);
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let seat = t.seat();
    let a = t.toplevel();
    t.map(&a);
    let b = t.toplevel();
    t.map(&b);
    assert!(focus_state().window() == b.window);

    // a serial the seat handed to this client (as an input event would)
    let seat_resource = WlSeatResource::from_resource(Some(
        &t.d.client
            .server_client
            .get_object(seat.proxy().unwrap().id())
            .expect("seat"),
    ));
    let serial = G_SEAT_MANAGER.pin().next_serial(seat_resource, false);
    assert_ne!(serial, 0);
    let (_token, token) = commit_token(&t, &activation, Some((serial, &seat)));
    activation.send_activate(&token, &a.surface);
    t.roundtrip();

    assert!(focus_state().window() == a.window);
}

#[test]
fn activation_token_with_an_unknown_serial_only_marks_urgent() {
    let t = XdgTest::with_options(&[("misc:focus_on_activate", ConfigData::Int(1))]);
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let seat = t.seat();
    let a = t.toplevel();
    t.map(&a);
    let b = t.toplevel();
    t.map(&b);
    let (urgent, _l) = urgent_log(&a.window);

    let (_token, token) = commit_token(&t, &activation, Some((0x7fff_0000, &seat)));
    activation.send_activate(&token, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 1);
    assert!(focus_state().window() == b.window);
}

#[test]
fn activation_token_is_spent_by_activate() {
    let t = XdgTest::new();
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let a = t.toplevel();
    t.map(&a);
    let b = t.toplevel();
    t.map(&b);
    let (urgent, _l) = urgent_log(&a.window);
    let (_token, token) = commit_token(&t, &activation, None);

    activation.send_activate(&token, &a.surface);
    t.roundtrip();
    a.window.hints.set(WindowHints::NONE);
    activation.send_activate(&token, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 1);
}

#[test]
fn activation_with_an_unknown_token_or_surface_is_ignored() {
    let t = XdgTest::new();
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let a = t.toplevel();
    t.map(&a);
    let b = t.toplevel();
    t.map(&b);
    let (urgent, _l) = urgent_log(&a.window);

    activation.send_activate("no-such-token", &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 0);

    // a surface that is no window spends the token and does nothing
    let (_token, token) = commit_token(&t, &activation, None);
    let plain = t.surface();
    activation.send_activate(&token, &plain);
    t.roundtrip();
    activation.send_activate(&token, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 0);
}

#[test]
fn activation_second_commit_is_rejected_with_an_empty_token() {
    let t = XdgTest::new();
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let token = CcXdgActivationTokenV1::new(activation.send_get_activation_token().expect("token"));
    let done: Log<String> = log();
    let d = done.clone();
    token.set_done(move |_, s| d.borrow_mut().push(s.to_owned()));
    token.send_commit();
    t.roundtrip();
    token.send_commit();
    t.roundtrip();
    let done = done.borrow();
    assert_eq!(done.len(), 2);
    assert!(!done[0].is_empty());
    assert_eq!(done[1], "");
}

#[test]
fn activation_keeps_at_most_sixteen_tokens_per_client() {
    let t = XdgTest::new();
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let a = t.toplevel();
    t.map(&a);
    let b = t.toplevel();
    t.map(&b);
    let (urgent, _l) = urgent_log(&a.window);
    let mut tokens = Vec::new();
    for _ in 0..17 {
        let (proxy, token) = commit_token(&t, &activation, None);
        tokens.push((proxy, token));
    }

    // the oldest token was dropped from the cache
    activation.send_activate(&tokens[0].1, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 0);
    // the newest is still there
    activation.send_activate(&tokens[16].1, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 1);
}

#[test]
fn activation_keeps_at_most_1024_tokens_in_its_cache() {
    let t = XdgTest::new();
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let a = t.toplevel();
    t.map(&a);
    // b takes the focus: mark_urgent reaches the unfocused a
    let b = t.toplevel();
    t.map(&b);
    let (urgent, _l) = urgent_log(&a.window);
    let (_oldest_proxy, oldest) = commit_token(&t, &activation, None);

    // 64 more clients with 16 tokens each (the per-client limit): 1025
    // tokens in all, so cleanup_tokens drops the oldest one
    let display = t.d.event_loop.display.clone();
    let mut clients = Vec::new();
    let mut first_of_others = String::new();
    for i in 0..64 {
        let client = TestClient::connect(&display);
        let (registry, globals) = client.globals(&display);
        let other = CcXdgActivationV1::new(TestClient::bind(
            &registry,
            &globals,
            &XDG_ACTIVATION_V1_INTERFACE,
            1,
        ));
        let done: Log<String> = log();
        let mut tokens = Vec::new();
        for _ in 0..16 {
            let token =
                CcXdgActivationTokenV1::new(other.send_get_activation_token().expect("token"));
            let d = done.clone();
            token.set_done(move |_, s| d.borrow_mut().push(s.to_owned()));
            token.send_commit();
            tokens.push(token);
        }
        client.roundtrip(&display);
        assert_eq!(done.borrow().len(), 16);
        if i == 0 {
            first_of_others = done.borrow()[0].clone();
        }
        clients.push((client, registry, other, tokens));
    }

    activation.send_activate(&oldest, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 0);
    // the next oldest, another client's, is still in the cache: a token is
    // not bound to the client that activates with it
    activation.send_activate(&first_of_others, &a.surface);
    t.roundtrip();
    assert_eq!(urgent.get(), 1);
}

#[test]
fn activation_tokens_are_registered_with_the_token_manager() {
    use hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER;
    let t = XdgTest::new();
    let activation = CcXdgActivationV1::new(t.bind(&XDG_ACTIVATION_V1_INTERFACE, 1));
    let (_proxy, token) = commit_token(&t, &activation, None);
    assert!(G_TOKEN_MANAGER.pin().get_token(&token).valid());

    let a = t.toplevel();
    activation.send_activate(&token, &a.surface);
    t.roundtrip();
    // spent: removed from the token manager too
    assert!(G_TOKEN_MANAGER.pin().get_token(&token).is_null());
}

// xdg-dialog-v1

#[test]
fn dialog_modal_reaches_the_window_backend() {
    let t = XdgTest::new();
    let manager = CcXdgWmDialogV1::new(t.bind(&XDG_WM_DIALOG_V1_INTERFACE, 1));
    let parent = t.toplevel();
    let child = t.toplevel();
    child.toplevel.send_set_parent(Some(&parent.toplevel));
    let dialog = CcXdgDialogV1::new(
        manager
            .send_get_xdg_dialog(&child.toplevel)
            .expect("dialog"),
    );
    t.roundtrip();
    assert!(child.server_toplevel.dialog.valid());
    assert!(!child.window.backend().traits().modal);

    dialog.send_set_modal();
    t.roundtrip();
    assert!(child.server_toplevel.dialog.pin().modal.get());
    assert!(child.window.backend().traits().modal);

    dialog.send_unset_modal();
    t.roundtrip();
    assert!(!child.server_toplevel.dialog.pin().modal.get());
    assert!(!child.window.backend().traits().modal);

    dialog.send_destroy();
    t.roundtrip();
    assert!(!child.server_toplevel.dialog.valid());
}

#[test]
fn dialog_without_a_parent_still_records_modal() {
    let t = XdgTest::new();
    let manager = CcXdgWmDialogV1::new(t.bind(&XDG_WM_DIALOG_V1_INTERFACE, 1));
    let tl = t.toplevel();
    let dialog = CcXdgDialogV1::new(manager.send_get_xdg_dialog(&tl.toplevel).expect("dialog"));
    dialog.send_set_modal();
    t.roundtrip();
    assert!(tl.server_toplevel.dialog.pin().modal.get());
    manager.send_destroy();
    t.roundtrip();
    assert!(tl.server_toplevel.dialog.pin().modal.get());
}

// xdg-toplevel-tag-v1

#[test]
fn toplevel_tag_and_description_are_stored_on_the_toplevel() {
    let t = XdgTest::new();
    let manager = CcXdgToplevelTagManagerV1::new(t.bind(&XDG_TOPLEVEL_TAG_MANAGER_V1_INTERFACE, 1));
    let tl = t.toplevel();
    manager.send_set_toplevel_tag(&tl.toplevel, "main-window");
    manager.send_set_toplevel_description(&tl.toplevel, "The main window");
    t.roundtrip();
    assert_eq!(
        tl.server_toplevel.toplevel_tag.get(),
        Some("main-window".to_owned())
    );
    assert_eq!(
        tl.server_toplevel.toplevel_description.get(),
        Some("The main window".to_owned())
    );
    assert_eq!(
        tl.window.backend().metadata().tag,
        Some("main-window".to_owned())
    );

    manager.send_set_toplevel_tag(&tl.toplevel, "other");
    t.roundtrip();
    assert_eq!(
        tl.server_toplevel.toplevel_tag.get(),
        Some("other".to_owned())
    );
    manager.send_destroy();
    t.roundtrip();
}

// xdg-system-bell-v1

type Rings = Log<(WindowSp, bool)>;

/// Records the bell events and cancels them when `cancel` is set.
fn bell_log(cancel: bool) -> (Rings, ListenerHandle) {
    let rings: Rings = log();
    let r = rings.clone();
    let l = bus().events.window.bell.listen_mut(move |(w, info)| {
        r.borrow_mut().push((w.clone(), info.cancelled));
        if cancel {
            info.cancelled = true;
        }
    });
    (rings, l)
}

#[test]
fn bell_ring_without_a_surface_has_no_window() {
    let t = XdgTest::new();
    let bell = CcXdgSystemBellV1::new(t.bind(&XDG_SYSTEM_BELL_V1_INTERFACE, 1));
    let (rings, _l) = bell_log(true);
    bell.send_ring(None);
    t.roundtrip();
    let rings = rings.borrow();
    assert_eq!(rings.len(), 1);
    assert!(rings[0].0.is_null());
}

#[test]
fn bell_ring_on_a_window_surface_names_the_window() {
    let t = XdgTest::new();
    let bell = CcXdgSystemBellV1::new(t.bind(&XDG_SYSTEM_BELL_V1_INTERFACE, 1));
    let tl = t.toplevel();
    let plain = t.surface();
    let (rings, _l) = bell_log(true);
    bell.send_ring(Some(&tl.surface));
    bell.send_ring(Some(&plain));
    t.roundtrip();
    let rings = rings.borrow();
    assert_eq!(rings.len(), 2);
    assert!(rings[0].0 == tl.window);
    assert!(rings[1].0.is_null());
}

#[test]
fn bell_ring_that_nobody_cancels_plays_the_bell() {
    let t = XdgTest::new();
    let bell = CcXdgSystemBellV1::new(t.bind(&XDG_SYSTEM_BELL_V1_INTERFACE, 1));
    let (rings, _l) = bell_log(false);
    bell.send_ring(None);
    t.roundtrip();
    assert_eq!(rings.borrow().len(), 1);
    bell.send_destroy();
    t.roundtrip();
}

// xdg-foreign-unstable-v2

/// Exports a toplevel and returns the exported object and its handle.
fn export(
    t: &XdgTest,
    exporter: &CcZxdgExporterV2,
    surface: &CcWlSurface,
) -> (Sp<CcZxdgExportedV2>, String) {
    let exported = CcZxdgExportedV2::new(exporter.send_export_toplevel(surface).expect("export"));
    let handle: Log<String> = log();
    let h = handle.clone();
    exported.set_handle(move |_, s| h.borrow_mut().push(s.to_owned()));
    t.roundtrip();
    let s = handle.borrow().last().cloned().expect("handle");
    (exported, s)
}

fn import(
    t: &XdgTest,
    importer: &CcZxdgImporterV2,
    handle: &str,
) -> (Sp<CcZxdgImportedV2>, Rc<Cell<u32>>) {
    let imported = CcZxdgImportedV2::new(importer.send_import_toplevel(handle).expect("import"));
    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    imported.set_destroyed(move |_| d.set(d.get() + 1));
    t.roundtrip();
    (imported, destroyed)
}

fn foreign(t: &XdgTest) -> (Sp<CcZxdgExporterV2>, Sp<CcZxdgImporterV2>) {
    let exporter = CcZxdgExporterV2::new(t.bind(&ZXDG_EXPORTER_V2_INTERFACE, 1));
    let importer = CcZxdgImporterV2::new(t.bind(&ZXDG_IMPORTER_V2_INTERFACE, 1));
    t.roundtrip();
    (exporter, importer)
}

#[test]
fn foreign_export_gives_a_uuid_handle() {
    let t = XdgTest::new();
    let (exporter, _importer) = foreign(&t);
    let tl = t.toplevel();
    let (_exported, handle) = export(&t, &exporter, &tl.surface);
    assert_eq!(handle.len(), 36);
    assert_eq!(handle.matches('-').count(), 4);

    // every export gets its own handle
    let (_again, other) = export(&t, &exporter, &tl.surface);
    assert_ne!(handle, other);
}

#[test]
fn foreign_export_of_a_surface_without_toplevel_is_invalid_surface() {
    let t = XdgTest::new();
    let (exporter, _importer) = foreign(&t);
    let plain = t.surface();
    let _exported = exporter.send_export_toplevel(&plain).expect("export");
    let (object, code, _message) = t.expect_error();
    assert_eq!(object, exporter.proxy().unwrap().id());
    assert_eq!(code, ZxdgExporterV2Error::INVALID_SURFACE.0);
}

#[test]
fn foreign_import_and_set_parent_of_reparents_the_child() {
    let t = XdgTest::new();
    let (exporter, importer) = foreign(&t);
    let parent = t.toplevel();
    let child = t.toplevel();
    let (_exported, handle) = export(&t, &exporter, &parent.surface);
    let (imported, destroyed) = import(&t, &importer, &handle);
    assert_eq!(destroyed.get(), 0);

    imported.send_set_parent_of(&child.surface);
    t.roundtrip();
    assert!(child.server_toplevel.parent.get() == parent.server_toplevel.downgrade());
}

#[test]
fn foreign_import_of_an_unknown_handle_is_destroyed_at_once() {
    let t = XdgTest::new();
    let (_exporter, importer) = foreign(&t);
    let child = t.toplevel();
    let (imported, destroyed) = import(&t, &importer, "00000000-0000-4000-8000-000000000000");
    assert_eq!(destroyed.get(), 1);

    // an invalid import ignores set_parent_of
    imported.send_set_parent_of(&child.surface);
    t.roundtrip();
    assert!(child.server_toplevel.parent.get().is_null());
}

#[test]
fn foreign_unexport_invalidates_imports_once() {
    let t = XdgTest::new();
    let (exporter, importer) = foreign(&t);
    let parent = t.toplevel();
    let child = t.toplevel();
    let (exported, handle) = export(&t, &exporter, &parent.surface);
    let (imported, destroyed) = import(&t, &importer, &handle);
    let (_second, second_destroyed) = import(&t, &importer, &handle);

    exported.send_destroy();
    t.roundtrip();
    assert_eq!(destroyed.get(), 1);
    assert_eq!(second_destroyed.get(), 1);

    // the handle is gone and set_parent_of does nothing
    imported.send_set_parent_of(&child.surface);
    t.roundtrip();
    assert!(child.server_toplevel.parent.get().is_null());
    let (_late, late_destroyed) = import(&t, &importer, &handle);
    assert_eq!(late_destroyed.get(), 1);
}

#[test]
fn foreign_destroying_the_exported_toplevel_invalidates_imports() {
    let t = XdgTest::new();
    let (exporter, importer) = foreign(&t);
    let parent = t.toplevel();
    let (_exported, handle) = export(&t, &exporter, &parent.surface);
    let (_imported, destroyed) = import(&t, &importer, &handle);

    parent.toplevel.send_destroy();
    t.roundtrip();
    assert_eq!(destroyed.get(), 1);
}

#[test]
fn foreign_set_parent_of_a_surface_without_toplevel_is_invalid_surface() {
    let t = XdgTest::new();
    let (exporter, importer) = foreign(&t);
    let parent = t.toplevel();
    let plain = t.surface();
    let (_exported, handle) = export(&t, &exporter, &parent.surface);
    let (imported, _destroyed) = import(&t, &importer, &handle);
    imported.send_set_parent_of(&plain);
    let (object, code, _message) = t.expect_error();
    assert_eq!(object, imported.proxy().unwrap().id());
    assert_eq!(code, ZxdgImportedV2Error::INVALID_SURFACE.0);
}

#[test]
fn foreign_exporter_and_importer_destroy_keep_their_objects() {
    let t = XdgTest::new();
    let (exporter, importer) = foreign(&t);
    let parent = t.toplevel();
    let child = t.toplevel();
    let (_exported, handle) = export(&t, &exporter, &parent.surface);
    let (imported, destroyed) = import(&t, &importer, &handle);
    exporter.send_destroy();
    importer.send_destroy();
    t.roundtrip();
    assert_eq!(destroyed.get(), 0);
    imported.send_set_parent_of(&child.surface);
    t.roundtrip();
    assert!(child.server_toplevel.parent.get() == parent.server_toplevel.downgrade());
    let _ = RefCell::new(());
}
