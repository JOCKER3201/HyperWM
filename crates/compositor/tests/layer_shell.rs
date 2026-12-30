// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the wlr-layer-shell implementation (src/protocols/layer_shell.rs).
// The expected values come from wlr-layer-shell-unstable-v1.xml (version 5).
//
// The protocol runs in process: the compositor's display with the globals
// this file needs, and a client of hyperwm-test-client over a socketpair.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
use hyperwm_compositor::protocols::layer_shell::{
    LayerShellCommittedState, LayerShellMargin, LayerShellProtocol, LayerShellResource,
    LayerShellState, PROTO_LAYER_SHELL,
};
use hyperwm_compositor::protocols::types::surface_role::SurfaceRole;
use hyperwm_compositor::protocols::xdg_shell::{
    PROTO_XDG_SHELL, XdgPopupResource, XdgShellProtocol,
};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols::{
    wayland as server_wayland, wlr_layer_shell_unstable_v1 as server_layer, xdg_shell as server_xdg,
};
use hyperwm_test_client::client::wayland::{CcWlCompositor, CcWlSurface};
use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer, ZwlrLayerSurfaceV1Anchor,
    ZwlrLayerSurfaceV1KeyboardInteractivity,
};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgWmBase,
};
use hyperwm_test_client::client::{
    wayland as client_wayland, wlr_layer_shell_unstable_v1 as client_layer, xdg_shell as client_xdg,
};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

/// The `-1` error code the compositor posts, as a protocol `uint32_t`.
const MINUS_ONE: u32 = u32::MAX;

const TOP: u32 = 1;
const BOTTOM: u32 = 2;
const LEFT: u32 = 4;
const RIGHT: u32 = 8;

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

struct Fixture {
    display: Display,
    client: TestClient,
    compositor: Sp<CcWlCompositor>,
    layer_shell: Sp<CcZwlrLayerShellV1>,
    wm_base: Sp<CcXdgWmBase>,
}

impl Fixture {
    fn new() -> Fixture {
        let display = Display::create().expect("display");
        let compositor = Compositor::new(true);
        compositor.wl_display.set(Some(display.clone()));
        compositor.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(compositor));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server_wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
            LayerShellProtocol::new(
                this,
                &server_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
                5,
                "LayerShell",
            )
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(this, &server_xdg::XDG_WM_BASE_INTERFACE, 7, "XDGShell")
        }));

        let client = TestClient::connect(&display);
        let (registry, globals) = client.globals(&display);
        let compositor = CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let layer_shell = CcZwlrLayerShellV1::new(TestClient::bind(
            &registry,
            &globals,
            &client_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
            5,
        ));
        let wm_base = CcXdgWmBase::new(TestClient::bind(
            &registry,
            &globals,
            &client_xdg::XDG_WM_BASE_INTERFACE,
            7,
        ));
        let f = Fixture {
            display,
            client,
            compositor,
            layer_shell,
            wm_base,
        };
        f.roundtrip();
        f
    }

    fn roundtrip(&self) {
        self.client.roundtrip(&self.display);
    }

    /// Pumps both ends until the client receives a protocol error.
    fn expect_error(&self) -> (u32, u32, String) {
        for _ in 0..100 {
            dispatch_server(&self.display);
            let _ = self.client.conn.read_events();
            if let Some(error) = self.client.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }

    fn surface(&self) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
        let surface = CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.roundtrip();
        let id = surface.proxy().expect("surface proxy").id();
        let server = WlSurfaceResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server wl_surface"),
        );
        assert!(server.valid());
        (surface, server)
    }

    fn layer(&self, layer: u32, namespace: &str) -> LayerSet {
        let (surface, server_surface) = self.surface();
        self.layer_on(surface, server_surface, layer, namespace)
    }

    fn layer_on(
        &self,
        surface: Sp<CcWlSurface>,
        server_surface: Sp<WlSurfaceResource>,
        layer: u32,
        namespace: &str,
    ) -> LayerSet {
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            self.layer_shell
                .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(layer), namespace)
                .expect("get_layer_surface"),
        );
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        layer_surface.set_configure(move |_, serial, w, h| c.borrow_mut().push((serial, w, h)));
        let closed = Rc::new(Cell::new(0));
        let c = closed.clone();
        layer_surface.set_closed(move |_| c.set(c.get() + 1));
        self.roundtrip();
        let layers = PROTO_LAYER_SHELL.pin().layers();
        let server = layers.last().expect("server layer surface").clone();
        LayerSet {
            surface,
            server_surface,
            layer_surface,
            server,
            configures,
            closed,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.display.destroy_clients();
        PROTO_XDG_SHELL.reset();
        PROTO_LAYER_SHELL.reset();
        PROTO_COMPOSITOR.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
    }
}

// Field order matters: the client destroys the layer surface before the
// wl_surface when a set is dropped (the compositor destroys the layer surface
// itself when its wl_surface goes first).
struct LayerSet {
    layer_surface: Sp<CcZwlrLayerSurfaceV1>,
    server: Sp<LayerShellResource>,
    surface: Sp<CcWlSurface>,
    server_surface: Sp<WlSurfaceResource>,
    configures: Rc<RefCell<Vec<(u32, u32, u32)>>>,
    closed: Rc<Cell<u32>>,
}

fn count(signal: &SignalT<()>) -> (Rc<Cell<u32>>, ListenerHandle) {
    let n = Rc::new(Cell::new(0));
    let c = n.clone();
    let l = signal.listen(move |_| c.set(c.get() + 1));
    (n, l)
}

/// Sets the surface's current texture on every commit, before the role's
/// commit handler runs (as the renderer would for a buffer).
fn texture_control(surface: &Sp<WlSurfaceResource>) -> (Rc<Cell<Option<bool>>>, ListenerHandle) {
    let flag = Rc::new(Cell::new(None));
    let f = flag.clone();
    let w = surface.downgrade();
    let listener = surface.events.commit.listen(move |_| {
        let surface = w.pin();
        match f.get() {
            Some(true) => surface.current.borrow_mut().texture = fake_texture(),
            Some(false) => surface.current.borrow_mut().texture = Sp::null(),
            None => {}
        }
    });
    (flag, listener)
}

#[test]
fn get_layer_surface_assigns_the_layer_role_and_initial_state() {
    let f = Fixture::new();
    let l = f.layer(2, "panel");
    assert_eq!(l.server_surface.role.pin().role(), SurfaceRole::LayerShell);
    assert_eq!(l.server.layer_namespace.get(), "panel");
    // Without an output the monitor name is empty.
    assert_eq!(l.server.monitor.get(), "");
    assert!(l.server.surface.lock() == l.server_surface);
    let current = l.server.current.get();
    assert_eq!(current.layer, server_layer::ZwlrLayerShellV1Layer::TOP);
    assert_eq!(current.anchor, 0);
    assert_eq!(current.exclusive, 0);
    assert_eq!(
        current.keyboard_interactivity,
        server_layer::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
    );
    assert_eq!(
        current.exclusive_edge,
        server_layer::ZwlrLayerSurfaceV1Anchor(0)
    );
    // The pending state starts from the defaults (layer bottom).
    assert_eq!(l.server.pending.get(), LayerShellState::default());
    assert!(!l.server.mapped.get());
    assert!(!l.server.configured.get());
}

#[test]
fn get_layer_surface_with_an_invalid_layer_is_an_error() {
    let f = Fixture::new();
    let (surface, _) = f.surface();
    let _l = f
        .layer_shell
        .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(4), "ns");
    let (object, code, message) = f.expect_error();
    assert_eq!(object, f.layer_shell.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_layer::ZwlrLayerShellV1Error::INVALID_LAYER)
    );
    assert_eq!(message, "Invalid layer");
}

#[test]
fn get_layer_surface_on_a_surface_with_a_role_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(0, "bg");
    let _second =
        f.layer_shell
            .send_get_layer_surface(&l.surface, None, ZwlrLayerShellV1Layer(1), "again");
    let (object, code, message) = f.expect_error();
    assert_eq!(object, f.layer_shell.proxy().unwrap().id());
    assert_eq!(code, MINUS_ONE);
    assert_eq!(message, "Surface already has a different role");
}

#[test]
fn every_layer_value_is_accepted() {
    let f = Fixture::new();
    let mut sets = Vec::new();
    for layer in 0..=3 {
        let l = f.layer(layer, "ns");
        assert_eq!(
            l.server.current.get().layer,
            server_layer::ZwlrLayerShellV1Layer(layer)
        );
        sets.push(l);
    }
    assert_eq!(PROTO_LAYER_SHELL.pin().layers().len(), 4);
}

#[test]
fn requests_mark_pending_state_and_commit_applies_it() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface.send_set_size(300, 40);
    l.layer_surface
        .send_set_anchor(ZwlrLayerSurfaceV1Anchor(TOP | LEFT | RIGHT));
    l.layer_surface.send_set_exclusive_zone(40);
    l.layer_surface.send_set_margin(1, 2, 3, 4);
    l.layer_surface
        .send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity::ON_DEMAND);
    l.layer_surface.send_set_layer(ZwlrLayerShellV1Layer(3));
    l.layer_surface
        .send_set_exclusive_edge(ZwlrLayerSurfaceV1Anchor(TOP));
    f.roundtrip();

    let pending = l.server.pending.get();
    assert_eq!(pending.desired_size, Vector2D::new(300.0, 40.0));
    assert_eq!(pending.anchor, TOP | LEFT | RIGHT);
    assert_eq!(pending.exclusive, 40);
    assert_eq!(
        pending.margin,
        LayerShellMargin {
            left: 4.0,
            right: 2.0,
            top: 1.0,
            bottom: 3.0
        }
    );
    assert_eq!(
        pending.keyboard_interactivity,
        server_layer::ZwlrLayerSurfaceV1KeyboardInteractivity::ON_DEMAND
    );
    assert_eq!(pending.layer, server_layer::ZwlrLayerShellV1Layer::OVERLAY);
    assert_eq!(
        pending.exclusive_edge,
        server_layer::ZwlrLayerSurfaceV1Anchor::TOP
    );
    let all = [
        LayerShellCommittedState::SIZE,
        LayerShellCommittedState::ANCHOR,
        LayerShellCommittedState::EXCLUSIVE,
        LayerShellCommittedState::MARGIN,
        LayerShellCommittedState::KEYBOARD_INTERACTIVITY,
        LayerShellCommittedState::LAYER,
        LayerShellCommittedState::EDGE,
    ]
    .iter()
    .fold(0u32, |acc, s| acc | u32::from(s.0));
    assert_eq!(pending.committed, all);
    assert_eq!(all, 0x7f);
    assert!(l.server_surface.pending.borrow().updated.layershell);
    assert_eq!(l.server.current.get().anchor, 0);

    let (commits, _c) = count(&l.server.events.commit);
    l.surface.send_commit();
    f.roundtrip();
    let current = l.server.current.get();
    assert_eq!(current.desired_size, Vector2D::new(300.0, 40.0));
    assert_eq!(current.anchor, TOP | LEFT | RIGHT);
    assert_eq!(current.layer, server_layer::ZwlrLayerShellV1Layer::OVERLAY);
    // The committed bits travel to current; pending starts over.
    assert_eq!(current.committed, all);
    assert_eq!(l.server.pending.get().committed, 0);
    assert_eq!(commits.get(), 1);
}

#[test]
fn each_request_sets_its_committed_bit() {
    let f = Fixture::new();
    type Step = Box<dyn Fn(&CcZwlrLayerSurfaceV1)>;
    let steps: Vec<(Step, LayerShellCommittedState)> = vec![
        (
            Box::new(|l| l.send_set_size(1, 1)),
            LayerShellCommittedState::SIZE,
        ),
        (
            Box::new(|l| l.send_set_anchor(ZwlrLayerSurfaceV1Anchor(LEFT))),
            LayerShellCommittedState::ANCHOR,
        ),
        (
            Box::new(|l| l.send_set_exclusive_zone(-1)),
            LayerShellCommittedState::EXCLUSIVE,
        ),
        (
            Box::new(|l| l.send_set_margin(0, 0, 0, 0)),
            LayerShellCommittedState::MARGIN,
        ),
        (
            Box::new(|l| {
                l.send_set_keyboard_interactivity(
                    ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE,
                )
            }),
            LayerShellCommittedState::KEYBOARD_INTERACTIVITY,
        ),
        (
            Box::new(|l| l.send_set_layer(ZwlrLayerShellV1Layer(0))),
            LayerShellCommittedState::LAYER,
        ),
        (
            Box::new(|l| l.send_set_exclusive_edge(ZwlrLayerSurfaceV1Anchor(0))),
            LayerShellCommittedState::EDGE,
        ),
    ];
    for (step, bit) in steps {
        let l = f.layer(1, "ns");
        step(&l.layer_surface);
        f.roundtrip();
        assert_eq!(l.server.pending.get().committed, u32::from(bit.0));
    }
}

#[test]
fn invalid_anchor_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface
        .send_set_anchor(ZwlrLayerSurfaceV1Anchor(16));
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.layer_surface.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_layer::ZwlrLayerSurfaceV1Error::INVALID_ANCHOR)
    );
    assert_eq!(message, "Invalid anchor");
}

#[test]
fn every_anchor_combination_is_accepted() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    for anchor in 0..=15 {
        l.layer_surface
            .send_set_anchor(ZwlrLayerSurfaceV1Anchor(anchor));
        f.roundtrip();
        assert_eq!(l.server.pending.get().anchor, anchor);
    }
}

#[test]
fn invalid_keyboard_interactivity_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface
        .send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity(3));
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.layer_surface.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_layer::ZwlrLayerSurfaceV1Error::INVALID_KEYBOARD_INTERACTIVITY)
    );
    assert_eq!(message, "Invalid keyboard interactivity");
}

#[test]
fn invalid_layer_change_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface.send_set_layer(ZwlrLayerShellV1Layer(4));
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.layer_surface.proxy().unwrap().id());
    // The compositor posts the layer shell's invalid_layer code on the surface.
    assert_eq!(
        code,
        u32::from(server_layer::ZwlrLayerShellV1Error::INVALID_LAYER)
    );
    assert_eq!(message, "Invalid layer");
}

#[test]
fn invalid_exclusive_edge_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface
        .send_set_anchor(ZwlrLayerSurfaceV1Anchor(TOP | BOTTOM | LEFT | RIGHT));
    l.layer_surface
        .send_set_exclusive_edge(ZwlrLayerSurfaceV1Anchor(16));
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.layer_surface.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_layer::ZwlrLayerSurfaceV1Error::INVALID_EXCLUSIVE_EDGE)
    );
    assert_eq!(message, "Invalid exclusive edge");
}

#[test]
fn exclusive_edge_must_align_with_the_pending_anchor() {
    // No anchor at all, and an anchor that lacks the edge.
    for anchor in [None, Some(LEFT | RIGHT)] {
        let f = Fixture::new();
        let l = f.layer(1, "ns");
        if let Some(anchor) = anchor {
            l.layer_surface
                .send_set_anchor(ZwlrLayerSurfaceV1Anchor(anchor));
        }
        l.layer_surface
            .send_set_exclusive_edge(ZwlrLayerSurfaceV1Anchor(TOP));
        let (object, code, message) = f.expect_error();
        assert_eq!(object, l.layer_surface.proxy().unwrap().id());
        assert_eq!(
            code,
            u32::from(server_layer::ZwlrLayerSurfaceV1Error::INVALID_EXCLUSIVE_EDGE)
        );
        assert_eq!(message, "Exclusive edge doesn't align with anchor");
    }
}

#[test]
fn exclusive_edge_zero_is_always_accepted() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface
        .send_set_exclusive_edge(ZwlrLayerSurfaceV1Anchor(0));
    l.layer_surface
        .send_set_anchor(ZwlrLayerSurfaceV1Anchor(BOTTOM | LEFT));
    l.layer_surface
        .send_set_exclusive_edge(ZwlrLayerSurfaceV1Anchor(LEFT));
    f.roundtrip();
    assert_eq!(
        l.server.pending.get().exclusive_edge,
        server_layer::ZwlrLayerSurfaceV1Anchor::LEFT
    );
}

#[test]
fn zero_width_needs_left_and_right_anchors() {
    for anchor in [0, LEFT, RIGHT, TOP | BOTTOM] {
        let f = Fixture::new();
        let l = f.layer(1, "ns");
        l.layer_surface.send_set_size(0, 30);
        l.layer_surface
            .send_set_anchor(ZwlrLayerSurfaceV1Anchor(anchor));
        l.surface.send_commit();
        let (object, code, message) = f.expect_error();
        assert_eq!(
            object,
            l.surface.proxy().unwrap().id(),
            "the error is posted on the wl_surface"
        );
        assert_eq!(code, MINUS_ONE);
        assert_eq!(message, "x == 0 but anchor doesn't have left and right");
    }
}

#[test]
fn zero_height_needs_top_and_bottom_anchors() {
    for anchor in [0, TOP, BOTTOM, LEFT | RIGHT] {
        let f = Fixture::new();
        let l = f.layer(1, "ns");
        l.layer_surface.send_set_size(30, 0);
        l.layer_surface
            .send_set_anchor(ZwlrLayerSurfaceV1Anchor(anchor));
        l.surface.send_commit();
        let (object, code, message) = f.expect_error();
        assert_eq!(
            object,
            l.surface.proxy().unwrap().id(),
            "the error is posted on the wl_surface"
        );
        assert_eq!(code, MINUS_ONE);
        assert_eq!(message, "y == 0 but anchor doesn't have top and bottom");
    }
}

#[test]
fn zero_sizes_with_opposite_anchors_are_accepted() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.layer_surface.send_set_size(0, 0);
    l.layer_surface
        .send_set_anchor(ZwlrLayerSurfaceV1Anchor(TOP | BOTTOM | LEFT | RIGHT));
    let (commits, _c) = count(&l.server.events.commit);
    l.surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 1);
}

#[test]
fn configure_and_ack_track_serials_and_sizes() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.server.configure(&Vector2D::new(1920.0, 32.0));
    l.server.configure(&Vector2D::new(800.0, 30.0));
    f.roundtrip();
    let configures = l.configures.borrow().clone();
    assert_eq!(configures.len(), 2);
    assert_eq!((configures[0].1, configures[0].2), (1920, 32));
    assert_eq!((configures[1].1, configures[1].2), (800, 30));
    assert_eq!(
        l.server.serials(),
        vec![
            (configures[0].0, Vector2D::new(1920.0, 32.0)),
            (configures[1].0, Vector2D::new(800.0, 30.0)),
        ]
    );
    assert_eq!(l.server.size.get(), Vector2D::new(800.0, 30.0));

    // Acking the first configure applies its size and drops only its serial.
    l.layer_surface.send_ack_configure(configures[0].0);
    f.roundtrip();
    assert!(l.server.configured.get());
    assert_eq!(l.server.size.get(), Vector2D::new(1920.0, 32.0));
    assert_eq!(
        l.server.serials(),
        vec![(configures[1].0, Vector2D::new(800.0, 30.0))]
    );
}

#[test]
fn ack_of_an_unknown_serial_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    l.server.configure(&Vector2D::new(10.0, 10.0));
    f.roundtrip();
    let serial = l.configures.borrow()[0].0;
    l.layer_surface.send_ack_configure(serial);
    f.roundtrip();
    // The same serial a second time is no longer known.
    l.layer_surface.send_ack_configure(serial);
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.layer_surface.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_layer::ZwlrLayerSurfaceV1Error::INVALID_SURFACE_STATE)
    );
    assert_eq!(message, "Serial invalid in ack_configure");
}

#[test]
fn a_buffer_before_configure_is_an_error() {
    let f = Fixture::new();
    let (surface, server_surface) = f.surface();
    let (flag, _t) = texture_control(&server_surface);
    let l = f.layer_on(surface, server_surface, 1, "ns");
    l.layer_surface.send_set_size(10, 10);
    flag.set(Some(true));
    l.surface.send_commit();
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.surface.proxy().unwrap().id());
    assert_eq!(code, MINUS_ONE);
    assert_eq!(
        message,
        "layerSurface was not configured, but a buffer was attached"
    );
}

#[test]
fn map_after_configure_and_unmap_on_buffer_loss() {
    let f = Fixture::new();
    let (surface, server_surface) = f.surface();
    let (flag, _t) = texture_control(&server_surface);
    let l = f.layer_on(surface, server_surface, 1, "ns");
    let (maps, _m) = count(&l.server.events.map);
    let (unmaps, _u) = count(&l.server.events.unmap);
    let (commits, _c) = count(&l.server.events.commit);
    l.layer_surface.send_set_size(10, 10);
    l.surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 1);

    l.server.configure(&Vector2D::new(10.0, 10.0));
    f.roundtrip();
    let serial = l.configures.borrow()[0].0;
    l.layer_surface.send_ack_configure(serial);
    flag.set(Some(true));
    l.surface.send_damage(0, 0, 1, 1);
    l.surface.send_commit();
    f.roundtrip();
    assert_eq!(maps.get(), 1);
    assert!(l.server.mapped.get());
    assert!(l.server_surface.mapped.get());
    assert_eq!(commits.get(), 1, "the mapping commit does not emit commit");

    flag.set(Some(false));
    l.surface.send_attach(None, 0, 0);
    l.surface.send_commit();
    f.roundtrip();
    // WlSurfaceResource::unmap emits no unmap event, so only the layer's own.
    assert_eq!(unmaps.get(), 1);
    assert!(!l.server.mapped.get());
    assert!(!l.server.configured.get());
}

#[test]
fn send_closed_is_sent_once() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    assert!(!l.server.closed());
    l.server.send_closed();
    l.server.send_closed();
    f.roundtrip();
    assert!(l.server.closed());
    assert_eq!(l.closed.get(), 1);
}

fn xdg_popup(f: &Fixture) -> (Sp<CcXdgPopup>, Sp<XdgPopupResource>) {
    let (surface, _) = f.surface();
    let xdg = CcXdgSurface::new(
        f.wm_base
            .send_get_xdg_surface(&surface)
            .expect("get_xdg_surface"),
    );
    let positioner = CcXdgPositioner::new(
        f.wm_base
            .send_create_positioner()
            .expect("create_positioner"),
    );
    positioner.send_set_size(10, 10);
    positioner.send_set_anchor_rect(0, 0, 1, 1);
    let popup = CcXdgPopup::new(xdg.send_get_popup(None, &positioner).expect("get_popup"));
    f.roundtrip();
    let server = XdgPopupResource::from_resource(
        &f.client
            .server_client
            .get_object(popup.proxy().unwrap().id())
            .unwrap(),
    );
    assert!(server.valid());
    // Keep the client objects alive with the popup.
    popup.set_data((surface, xdg, positioner));
    (popup, server)
}

#[test]
fn get_popup_takes_a_parentless_popup() {
    let f = Fixture::new();
    let l = f.layer(2, "ns");
    let (popup, server) = xdg_popup(&f);
    assert!(!server.taken.get());
    let announced = Rc::new(RefCell::new(Vec::new()));
    let a = announced.clone();
    let _l = l
        .server
        .events
        .new_popup
        .listen(move |p| a.borrow_mut().push(p.clone()));
    l.layer_surface.send_get_popup(&popup);
    f.roundtrip();
    assert!(server.taken.get());
    assert_eq!(announced.borrow().len(), 1);
    assert!(announced.borrow()[0] == server);
}

#[test]
fn get_popup_of_a_taken_popup_is_an_error() {
    let f = Fixture::new();
    let l = f.layer(2, "ns");
    let (popup, _server) = xdg_popup(&f);
    l.layer_surface.send_get_popup(&popup);
    f.roundtrip();
    l.layer_surface.send_get_popup(&popup);
    let (object, code, message) = f.expect_error();
    assert_eq!(object, l.layer_surface.proxy().unwrap().id());
    assert_eq!(code, MINUS_ONE);
    assert_eq!(message, "Parent already exists!");
}

#[test]
fn layer_surface_destroy_removes_it_and_resets_the_role() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    let (destroys, _d) = count(&l.server.events.destroy);
    let LayerSet {
        layer_surface,
        server,
        server_surface,
        surface,
        ..
    } = l;
    drop(server);
    layer_surface.send_destroy();
    f.roundtrip();
    assert!(PROTO_LAYER_SHELL.pin().layers().is_empty());
    // Once from the destroy request, once from the destructor.
    assert_eq!(destroys.get(), 2);
    assert_eq!(server_surface.role.pin().role(), SurfaceRole::Unassigned);
    // The surface can take a new role.
    let again = f.layer_on(surface, server_surface, 0, "again");
    assert_eq!(again.server.layer_namespace.get(), "again");
}

#[test]
fn wl_surface_destroy_destroys_the_layer_surface() {
    let f = Fixture::new();
    let l = f.layer(1, "ns");
    let (destroys, _d) = count(&l.server.events.destroy);
    let LayerSet {
        surface,
        server,
        layer_surface,
        ..
    } = l;
    drop(server);
    surface.send_destroy();
    f.roundtrip();
    assert!(PROTO_LAYER_SHELL.pin().layers().is_empty());
    // From the wl_surface destroy listener and from the destructor.
    assert_eq!(destroys.get(), 2);
    drop(layer_surface);
}

#[test]
fn manager_destroy_removes_the_manager() {
    let f = Fixture::new();
    assert_eq!(PROTO_LAYER_SHELL.pin().manager_count(), 1);
    f.layer_shell.send_destroy();
    f.roundtrip();
    assert_eq!(PROTO_LAYER_SHELL.pin().manager_count(), 0);
}

#[test]
fn state_reset_restores_the_defaults_but_keeps_committed() {
    let mut s = LayerShellState {
        anchor: 15,
        exclusive: 3,
        desired_size: Vector2D::new(1.0, 2.0),
        keyboard_interactivity: server_layer::ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE,
        layer: server_layer::ZwlrLayerShellV1Layer::OVERLAY,
        exclusive_edge: server_layer::ZwlrLayerSurfaceV1Anchor::TOP,
        committed: 0x7f,
        margin: LayerShellMargin {
            left: 1.0,
            right: 2.0,
            top: 3.0,
            bottom: 4.0,
        },
    };
    s.reset();
    assert_eq!(
        s,
        LayerShellState {
            committed: 0x7f,
            ..LayerShellState::default()
        }
    );
}
