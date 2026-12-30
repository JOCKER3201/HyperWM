// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the xdg-shell implementation (src/protocols/xdg_shell.rs);
// the expected values come from the implementation's rules and the xdg-shell
// protocol text (wayland-protocols 1.49).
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
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::single_pixel::{PROTO_SINGLE_PIXEL, SinglePixelProtocol};
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::protocols::types::surface_role::SurfaceRole;
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::protocols::xdg_shell::{
    PROTO_XDG_SHELL, XdgPopupResource, XdgPositionerResource, XdgPositionerRules,
    XdgPositionerState, XdgShellProtocol, XdgSurfaceResource, XdgToplevelResource,
    XdgToplevelSizeLimits,
};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols::{
    single_pixel_buffer_v1 as server_single_pixel, wayland as server_wayland,
    xdg_shell as server_xdg,
};
use hyperwm_test_client::client::single_pixel_buffer_v1::{
    CcWpSinglePixelBufferManagerV1, WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{CcWlCompositor, CcWlSeat, CcWlSurface};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XdgPositionerAnchor,
    XdgPositionerConstraintAdjustment, XdgPositionerGravity, XdgToplevelResizeEdge,
};
use hyperwm_test_client::client::{wayland as client_wayland, xdg_shell as client_xdg};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_utils::math::{CBox, Edges, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

// ---------------------------------------------------------------------------
// Positioner rules (XdgPositionerRules::get_position), no client needed.
// ---------------------------------------------------------------------------

fn edges(top: bool, left: bool, bottom: bool, right: bool) -> Edges {
    let mut e = Edges::default();
    e.set_top(top);
    e.set_left(left);
    e.set_bottom(bottom);
    e.set_right(right);
    e
}

fn state(
    size: (f64, f64),
    anchor_rect: (f64, f64, f64, f64),
    anchor: server_xdg::XdgPositionerAnchor,
    gravity: server_xdg::XdgPositionerGravity,
    adjustment: u32,
) -> XdgPositionerState {
    let mut s = XdgPositionerState {
        requested_size: Vector2D::new(size.0, size.1),
        anchor_rect: CBox::new(anchor_rect.0, anchor_rect.1, anchor_rect.2, anchor_rect.3),
        constraint_adjustment: adjustment,
        ..XdgPositionerState::default()
    };
    s.set_anchor(anchor);
    s.set_gravity(gravity);
    s
}

fn place(s: XdgPositionerState, constraint: CBox, parent: Vector2D) -> CBox {
    XdgPositionerRules::from_state(s).get_position(constraint, &parent)
}

fn assert_box(b: CBox, expected: (f64, f64, f64, f64)) {
    assert_eq!((b.x, b.y, b.w, b.h), expected, "box {b:?}");
}

const BIG: CBox = CBox::new(0.0, 0.0, 1000.0, 1000.0);
// After get_position's padding of 4: x and y 4..196.
const SMALL: CBox = CBox::new(0.0, 0.0, 200.0, 200.0);

const SLIDE_X: u32 = 1;
const SLIDE_Y: u32 = 2;
const FLIP_X: u32 = 4;
const FLIP_Y: u32 = 8;
const RESIZE_X: u32 = 16;
const RESIZE_Y: u32 = 32;

#[test]
fn positioner_set_anchor_maps_every_value_to_edges() {
    use server_xdg::XdgPositionerAnchor as A;
    let cases = [
        (A::NONE, edges(false, false, false, false)),
        (A::TOP, edges(true, false, false, false)),
        (A::BOTTOM, edges(false, false, true, false)),
        (A::LEFT, edges(false, true, false, false)),
        (A::RIGHT, edges(false, false, false, true)),
        (A::TOP_LEFT, edges(true, true, false, false)),
        (A::BOTTOM_LEFT, edges(false, true, true, false)),
        (A::TOP_RIGHT, edges(true, false, false, true)),
        (A::BOTTOM_RIGHT, edges(false, false, true, true)),
        (A(9), edges(false, false, false, false)),
    ];
    for (value, expected) in cases {
        let mut s = XdgPositionerState::default();
        s.set_anchor(value);
        assert_eq!(s.anchor, expected, "anchor {value:?}");
    }
}

#[test]
fn positioner_set_gravity_maps_every_value_to_edges() {
    use server_xdg::XdgPositionerGravity as G;
    let cases = [
        (G::NONE, edges(false, false, false, false)),
        (G::TOP, edges(true, false, false, false)),
        (G::BOTTOM, edges(false, false, true, false)),
        (G::LEFT, edges(false, true, false, false)),
        (G::RIGHT, edges(false, false, false, true)),
        (G::TOP_LEFT, edges(true, true, false, false)),
        (G::BOTTOM_LEFT, edges(false, true, true, false)),
        (G::TOP_RIGHT, edges(true, false, false, true)),
        (G::BOTTOM_RIGHT, edges(false, false, true, true)),
        (G(42), edges(false, false, false, false)),
    ];
    for (value, expected) in cases {
        let mut s = XdgPositionerState::default();
        s.set_gravity(value);
        assert_eq!(s.gravity, expected, "gravity {value:?}");
    }
}

#[test]
fn positioner_anchor_and_gravity_place_the_popup() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // anchor rect 10,20 30x40: corners x 10/40, y 20/60, middle 25,40.
    let rect = (10.0, 20.0, 30.0, 40.0);
    let size = (100.0, 50.0);
    let cases = [
        (A::BOTTOM_RIGHT, G::BOTTOM_RIGHT, (40.0, 60.0)),
        (A::TOP_LEFT, G::TOP_LEFT, (10.0 - 100.0, 20.0 - 50.0)),
        (A::NONE, G::NONE, (25.0 - 50.0, 40.0 - 25.0)),
        (A::TOP, G::BOTTOM, (25.0 - 50.0, 20.0)),
        (A::LEFT, G::RIGHT, (10.0, 40.0 - 25.0)),
        (A::BOTTOM_LEFT, G::TOP_RIGHT, (10.0, 60.0 - 50.0)),
        (A::TOP_RIGHT, G::BOTTOM_LEFT, (40.0 - 100.0, 20.0)),
    ];
    for (anchor, gravity, (x, y)) in cases {
        let b = place(
            state(size, rect, anchor, gravity, 0),
            BIG,
            Vector2D::default(),
        );
        assert_box(b, (x, y, 100.0, 50.0));
    }
}

#[test]
fn positioner_result_is_relative_to_the_parent() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    let s = state(
        (100.0, 50.0),
        (10.0, 20.0, 30.0, 40.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        0,
    );
    let b = place(s, BIG, Vector2D::new(100.0, 200.0));
    assert_box(b, (40.0, 60.0, 100.0, 50.0));
}

#[test]
fn positioner_offset_is_added() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    let mut s = state(
        (100.0, 50.0),
        (10.0, 20.0, 30.0, 40.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        0,
    );
    s.offset = Vector2D::new(5.0, -3.0);
    assert_box(
        place(s, BIG, Vector2D::default()),
        (45.0, 57.0, 100.0, 50.0),
    );
}

#[test]
fn positioner_without_adjustment_ignores_the_constraint() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    let s = state(
        (100.0, 50.0),
        (150.0, 170.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        0,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (160.0, 180.0, 100.0, 50.0),
    );
}

#[test]
fn positioner_slide_x_and_y_keep_the_popup_inside_the_padded_constraint() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // anchor 160,180; the padded constraint ends at 196.
    let s = state(
        (100.0, 50.0),
        (150.0, 170.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        SLIDE_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (96.0, 180.0, 100.0, 50.0),
    );
    let s = state(
        (100.0, 50.0),
        (150.0, 170.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        SLIDE_Y,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (160.0, 146.0, 100.0, 50.0),
    );
    let s = state(
        (100.0, 50.0),
        (150.0, 170.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        SLIDE_X | SLIDE_Y,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (96.0, 146.0, 100.0, 50.0),
    );
    // Sliding towards the start: anchor 10,10 with gravity top-left.
    let s = state(
        (100.0, 50.0),
        (10.0, 10.0, 10.0, 10.0),
        A::TOP_LEFT,
        G::TOP_LEFT,
        SLIDE_X | SLIDE_Y,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (4.0, 4.0, 100.0, 50.0),
    );
}

#[test]
fn positioner_slide_of_a_popup_larger_than_the_constraint_aligns_its_start() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // "Slide order is important": the end first, then the start wins.
    let s = state(
        (300.0, 50.0),
        (150.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        SLIDE_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (4.0, 20.0, 300.0, 50.0),
    );
}

#[test]
fn positioner_flip_x_flips_gravity_and_anchor_when_more_fits() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // At 160 only 36 of 100 fit; flipped (anchor x 150, gravity left) at 50
    // all 100 fit.
    let s = state(
        (100.0, 50.0),
        (150.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        FLIP_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (50.0, 20.0, 100.0, 50.0),
    );
}

#[test]
fn positioner_flip_x_keeps_the_side_when_the_flip_fits_less() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // At 20 176 of 190 fit; flipped at 10 - 190 only 6 would.
    let s = state(
        (190.0, 50.0),
        (10.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        FLIP_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (20.0, 20.0, 190.0, 50.0),
    );
}

#[test]
fn positioner_flip_y_flips_when_more_fits() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // anchor middle-bottom 55,160 gravity bottom: 36 of 50 fit; flipped to
    // anchor y 150 with gravity top: 100..150, all fit.
    let s = state(
        (100.0, 50.0),
        (50.0, 150.0, 10.0, 10.0),
        A::BOTTOM,
        G::BOTTOM,
        FLIP_Y,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (5.0, 100.0, 100.0, 50.0),
    );
}

#[test]
fn positioner_flip_with_a_centered_anchor_keeps_the_anchor() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // anchor none (middle 155), gravity right: 160 - 5 = 155 + 100 > 196;
    // flipped gravity left from the same anchor: 55..155 fits.
    let s = state(
        (100.0, 50.0),
        (150.0, 10.0, 10.0, 10.0),
        A::NONE,
        G::RIGHT,
        FLIP_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (55.0, -10.0, 100.0, 50.0),
    );
}

#[test]
fn positioner_offset_counts_for_the_flip_decision_but_is_not_flipped() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // Without offset: 160 + 40 > 196 and the flip (110) fits all 40.
    let s = state(
        (40.0, 10.0),
        (150.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        FLIP_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (110.0, 20.0, 40.0, 10.0),
    );
    // offset -10: 160 - 10 + 40 fits, no flip; the offset is applied.
    let mut s = state(
        (40.0, 10.0),
        (150.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        FLIP_X,
    );
    s.offset = Vector2D::new(-10.0, 0.0);
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (150.0, 20.0, 40.0, 10.0),
    );
    // offset +5: flipped to 110, then the unflipped offset is added.
    let mut s = state(
        (40.0, 10.0),
        (150.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        FLIP_X,
    );
    s.offset = Vector2D::new(5.0, 0.0);
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (115.0, 20.0, 40.0, 10.0),
    );
}

#[test]
fn positioner_resize_x_and_y_shrink_to_the_constraint() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    let s = state(
        (100.0, 50.0),
        (150.0, 170.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        RESIZE_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (160.0, 180.0, 36.0, 50.0),
    );
    let s = state(
        (100.0, 50.0),
        (150.0, 170.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        RESIZE_Y,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (160.0, 180.0, 100.0, 16.0),
    );
    // At the start: -90 is moved to 4 and the width loses 94.
    let s = state(
        (100.0, 50.0),
        (10.0, 100.0, 10.0, 10.0),
        A::TOP_LEFT,
        G::TOP_LEFT,
        RESIZE_X | RESIZE_Y,
    );
    assert_box(place(s, SMALL, Vector2D::default()), (4.0, 50.0, 6.0, 50.0));
}

#[test]
fn positioner_slide_runs_before_resize() {
    use server_xdg::XdgPositionerAnchor as A;
    use server_xdg::XdgPositionerGravity as G;
    // Too wide: slide puts it at 4, resize then cuts it to 192.
    let s = state(
        (300.0, 50.0),
        (150.0, 10.0, 10.0, 10.0),
        A::BOTTOM_RIGHT,
        G::BOTTOM_RIGHT,
        SLIDE_X | RESIZE_X,
    );
    assert_box(
        place(s, SMALL, Vector2D::default()),
        (4.0, 20.0, 192.0, 50.0),
    );
}

// ---------------------------------------------------------------------------
// The protocol over a socketpair.
// ---------------------------------------------------------------------------

/// The `-1` error code the compositor posts, as a protocol `uint32_t`.
const MINUS_ONE: u32 = u32::MAX;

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
    registry: Sp<client_wayland::CcWlRegistry>,
    globals: Vec<(u32, String, u32)>,
    compositor: Sp<CcWlCompositor>,
    wm_base: Sp<CcXdgWmBase>,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture::with_version(7)
    }

    fn with_version(version: u32) -> Fixture {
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
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(this, &server_wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(this, &server_xdg::XDG_WM_BASE_INTERFACE, 7, "XDGShell")
        }));
        PROTO_SINGLE_PIXEL.set(make_unique_cyclic(|this| {
            SinglePixelProtocol::new(
                this,
                &server_single_pixel::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
                1,
                "SinglePixel",
            )
        }));

        let client = TestClient::connect(&display);
        let (registry, globals) = client.globals(&display);
        let compositor = CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let wm_base = CcXdgWmBase::new(TestClient::bind(
            &registry,
            &globals,
            &client_xdg::XDG_WM_BASE_INTERFACE,
            version,
        ));
        let f = Fixture {
            display,
            client,
            registry,
            globals,
            compositor,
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

    fn seat(&self) -> Sp<CcWlSeat> {
        CcWlSeat::new(TestClient::bind(
            &self.registry,
            &self.globals,
            &client_wayland::WL_SEAT_INTERFACE,
            9,
        ))
    }

    fn surface(&self) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
        let surface = CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.roundtrip();
        let id = surface.proxy().expect("surface proxy").id();
        let resource = self
            .client
            .server_client
            .get_object(id)
            .expect("server wl_surface");
        let server = WlSurfaceResource::from_resource(&resource);
        assert!(server.valid());
        (surface, server)
    }

    fn xdg_surface(&self) -> XdgSurfaceSet {
        let (surface, server_surface) = self.surface();
        let xdg = CcXdgSurface::new(
            self.wm_base
                .send_get_xdg_surface(&surface)
                .expect("get_xdg_surface"),
        );
        self.roundtrip();
        let id = xdg.proxy().expect("xdg proxy").id();
        let server = XdgSurfaceResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server xdg_surface"),
        );
        assert!(server.valid());
        XdgSurfaceSet {
            surface,
            server_surface,
            xdg,
            server,
        }
    }

    fn toplevel(&self) -> ToplevelSet {
        let s = self.xdg_surface();
        let toplevel = CcXdgToplevel::new(s.xdg.send_get_toplevel().expect("get_toplevel"));
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        toplevel.set_configure(move |_, w, h, states| c.borrow_mut().push((w, h, u32s(states))));
        let surface_configures = Rc::new(RefCell::new(Vec::new()));
        let c = surface_configures.clone();
        s.xdg
            .set_configure(move |_, serial| c.borrow_mut().push(serial));
        self.roundtrip();
        let id = toplevel.proxy().expect("toplevel proxy").id();
        let server = XdgToplevelResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server toplevel"),
        );
        assert!(server.valid());
        ToplevelSet {
            s,
            toplevel,
            server,
            configures,
            surface_configures,
        }
    }

    fn positioner(&self) -> (Sp<CcXdgPositioner>, Sp<XdgPositionerResource>) {
        let positioner = CcXdgPositioner::new(
            self.wm_base
                .send_create_positioner()
                .expect("create_positioner"),
        );
        self.roundtrip();
        let id = positioner.proxy().expect("positioner proxy").id();
        let server = XdgPositionerResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server positioner"),
        );
        assert!(server.valid());
        (positioner, server)
    }

    /// A positioner with a valid size and anchor rect.
    fn ready_positioner(&self) -> (Sp<CcXdgPositioner>, Sp<XdgPositionerResource>) {
        let (positioner, server) = self.positioner();
        positioner.send_set_size(50, 20);
        positioner.send_set_anchor_rect(0, 0, 10, 10);
        self.roundtrip();
        (positioner, server)
    }

    fn popup(&self, parent: Option<&CcXdgSurface>) -> PopupSet {
        let (positioner, _) = self.ready_positioner();
        self.popup_with(parent, positioner)
    }

    fn popup_with(
        &self,
        parent: Option<&CcXdgSurface>,
        positioner: Sp<CcXdgPositioner>,
    ) -> PopupSet {
        let s = self.xdg_surface();
        let popup = CcXdgPopup::new(
            s.xdg
                .send_get_popup(parent, &positioner)
                .expect("get_popup"),
        );
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        popup.set_configure(move |_, x, y, w, h| c.borrow_mut().push((x, y, w, h)));
        let done = Rc::new(Cell::new(0));
        let d = done.clone();
        popup.set_popup_done(move |_| d.set(d.get() + 1));
        let repositioned = Rc::new(RefCell::new(Vec::new()));
        let r = repositioned.clone();
        popup.set_repositioned(move |_, token| r.borrow_mut().push(token));
        self.roundtrip();
        let id = popup.proxy().expect("popup proxy").id();
        let server = XdgPopupResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server popup"),
        );
        assert!(server.valid());
        PopupSet {
            s,
            popup,
            server,
            positioner,
            configures,
            done,
            repositioned,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.display.destroy_clients();
        PROTO_SINGLE_PIXEL.reset();
        PROTO_XDG_SHELL.reset();
        PROTO_SEAT.reset();
        PROTO_COMPOSITOR.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
    }
}

struct XdgSurfaceSet {
    surface: Sp<CcWlSurface>,
    server_surface: Sp<WlSurfaceResource>,
    xdg: Sp<CcXdgSurface>,
    server: Sp<XdgSurfaceResource>,
}

/// The `xdg_toplevel.configure` events a client received: width, height and
/// states.
type ToplevelConfigures = Rc<RefCell<Vec<(i32, i32, Vec<u32>)>>>;

/// The `xdg_popup.configure` events a client received: x, y, width, height.
type PopupConfigures = Rc<RefCell<Vec<(i32, i32, i32, i32)>>>;

struct ToplevelSet {
    s: XdgSurfaceSet,
    toplevel: Sp<CcXdgToplevel>,
    server: Sp<XdgToplevelResource>,
    configures: ToplevelConfigures,
    surface_configures: Rc<RefCell<Vec<u32>>>,
}

struct PopupSet {
    s: XdgSurfaceSet,
    popup: Sp<CcXdgPopup>,
    server: Sp<XdgPopupResource>,
    positioner: Sp<CcXdgPositioner>,
    configures: PopupConfigures,
    done: Rc<Cell<u32>>,
    repositioned: Rc<RefCell<Vec<u32>>>,
}

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect()
}

/// Sets the surface's current texture on every commit, before the role's
/// commit handler runs (as the renderer would for a buffer): `Some(true)`
/// installs a texture, `Some(false)` removes it, `None` leaves it.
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

fn count(signal: &hyperwm_utils::signal::SignalT<()>) -> (Rc<Cell<u32>>, ListenerHandle) {
    let n = Rc::new(Cell::new(0));
    let c = n.clone();
    let l = signal.listen(move |_| c.set(c.get() + 1));
    (n, l)
}

/// Maps an xdg surface (with a texture control installed before the role):
/// initial commit, configure and ack, then a commit with a texture.
fn map_toplevel(f: &Fixture) -> (ToplevelSet, Rc<Cell<Option<bool>>>, ListenerHandle) {
    let (surface, server_surface) = f.surface();
    let (flag, listener) = texture_control(&server_surface);
    let xdg = CcXdgSurface::new(
        f.wm_base
            .send_get_xdg_surface(&surface)
            .expect("get_xdg_surface"),
    );
    let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().expect("get_toplevel"));
    let configures = Rc::new(RefCell::new(Vec::new()));
    let c = configures.clone();
    toplevel.set_configure(move |_, w, h, states| c.borrow_mut().push((w, h, u32s(states))));
    let surface_configures = Rc::new(RefCell::new(Vec::new()));
    let c = surface_configures.clone();
    xdg.set_configure(move |_, serial| c.borrow_mut().push(serial));
    f.roundtrip();
    let server = XdgSurfaceResource::from_resource(
        &f.client
            .server_client
            .get_object(xdg.proxy().unwrap().id())
            .unwrap(),
    );
    let server_toplevel = XdgToplevelResource::from_resource(
        &f.client
            .server_client
            .get_object(toplevel.proxy().unwrap().id())
            .unwrap(),
    );
    surface.send_commit();
    f.roundtrip();
    flag.set(Some(true));
    surface.send_damage(0, 0, 1, 1);
    surface.send_commit();
    f.roundtrip();
    assert!(server.mapped.get());
    (
        ToplevelSet {
            s: XdgSurfaceSet {
                surface,
                server_surface,
                xdg,
                server,
            },
            toplevel,
            server: server_toplevel,
            configures,
            surface_configures,
        },
        flag,
        listener,
    )
}

#[test]
fn wm_base_ping_and_pong() {
    let f = Fixture::new();
    let pings = Rc::new(RefCell::new(Vec::new()));
    let p = pings.clone();
    f.wm_base
        .set_ping(move |_, serial| p.borrow_mut().push(serial));
    let wm_bases = PROTO_XDG_SHELL.pin().wm_bases();
    assert_eq!(wm_bases.len(), 1);
    let server = wm_bases[0].clone();
    assert_eq!(server.client(), Some(f.client.server_client.clone()));
    let (pongs, _l) = count(&server.events.pong);

    server.ping();
    f.roundtrip();
    assert_eq!(*pings.borrow(), vec![1337]);

    f.wm_base.send_pong(1337);
    f.roundtrip();
    assert_eq!(pongs.get(), 1);
}

#[test]
fn wm_base_destroy_removes_the_resource() {
    let f = Fixture::new();
    assert_eq!(PROTO_XDG_SHELL.pin().wm_bases().len(), 1);
    f.wm_base.send_destroy();
    f.roundtrip();
    assert!(PROTO_XDG_SHELL.pin().wm_bases().is_empty());
}

#[test]
fn get_xdg_surface_assigns_the_xdg_role() {
    let f = Fixture::new();
    let s = f.xdg_surface();
    assert_eq!(s.server_surface.role.pin().role(), SurfaceRole::XdgShell);
    assert!(s.server.surface.lock() == s.server_surface);
    assert!(s.server.initial_commit.get());
    assert!(!s.server.mapped.get());
    let wm_base = PROTO_XDG_SHELL.pin().wm_bases()[0].clone();
    assert_eq!(wm_base.surfaces.len(), 1);
    assert!(s.server.owner.lock() == wm_base);
}

#[test]
fn get_xdg_surface_on_a_surface_with_a_role_is_an_error() {
    let f = Fixture::new();
    let s = f.xdg_surface();
    let _second = f
        .wm_base
        .send_get_xdg_surface(&s.surface)
        .expect("get_xdg_surface");
    let (object, code, message) = f.expect_error();
    assert_eq!(object, f.wm_base.proxy().unwrap().id());
    assert_eq!(code, MINUS_ONE);
    assert_eq!(message, "Surface already has a different role");
}

#[test]
fn positioner_invalid_size_is_an_error() {
    for (w, h) in [(0, 10), (10, 0), (-1, 10)] {
        let f = Fixture::new();
        let (positioner, _) = f.positioner();
        positioner.send_set_size(w, h);
        let (object, code, message) = f.expect_error();
        assert_eq!(object, positioner.proxy().unwrap().id());
        assert_eq!(
            code,
            u32::from(server_xdg::XdgPositionerError::INVALID_INPUT)
        );
        assert_eq!(message, "Invalid size");
    }
}

#[test]
fn positioner_invalid_anchor_rect_is_an_error() {
    for (w, h) in [(0, 10), (10, 0), (10, -5)] {
        let f = Fixture::new();
        let (positioner, _) = f.positioner();
        positioner.send_set_anchor_rect(0, 0, w, h);
        let (object, code, message) = f.expect_error();
        assert_eq!(object, positioner.proxy().unwrap().id());
        assert_eq!(
            code,
            u32::from(server_xdg::XdgPositionerError::INVALID_INPUT)
        );
        assert_eq!(message, "Invalid box");
    }
}

#[test]
fn positioner_requests_fill_the_state() {
    let f = Fixture::new();
    let (positioner, server) = f.positioner();
    positioner.send_set_size(120, 80);
    positioner.send_set_anchor_rect(5, 6, 7, 8);
    positioner.send_set_offset(-3, 4);
    positioner.send_set_anchor(XdgPositionerAnchor::TOP_RIGHT);
    positioner.send_set_gravity(XdgPositionerGravity::BOTTOM_LEFT);
    positioner.send_set_constraint_adjustment(
        XdgPositionerConstraintAdjustment::SLIDE_X | XdgPositionerConstraintAdjustment::RESIZE_Y,
    );
    // Accepted and ignored.
    positioner.send_set_reactive();
    positioner.send_set_parent_size(300, 200);
    positioner.send_set_parent_configure(7);
    f.roundtrip();
    let s = server.state.get();
    assert_eq!(s.requested_size, Vector2D::new(120.0, 80.0));
    assert_eq!(s.anchor_rect, CBox::new(5.0, 6.0, 7.0, 8.0));
    assert_eq!(s.offset, Vector2D::new(-3.0, 4.0));
    assert_eq!(s.anchor, edges(true, false, false, true));
    assert_eq!(s.gravity, edges(false, true, true, false));
    assert_eq!(s.constraint_adjustment, SLIDE_X | RESIZE_Y);
    assert!(!s.reactive);
    assert_eq!(s.parent_size, Vector2D::default());

    let wm_base = PROTO_XDG_SHELL.pin().wm_bases()[0].clone();
    assert_eq!(wm_base.positioners.len(), 1);
    assert_eq!(PROTO_XDG_SHELL.pin().positioners().len(), 1);
    positioner.send_destroy();
    f.roundtrip();
    assert!(PROTO_XDG_SHELL.pin().positioners().is_empty());
}

#[test]
fn toplevel_announces_wm_capabilities_and_tiled_states_by_version() {
    // (version, capabilities announced, tiled states pending)
    for (version, caps, tiled) in [
        (7, true, true),
        (5, true, true),
        (4, false, true),
        (2, false, true),
        (1, false, false),
    ] {
        let f = Fixture::with_version(version);
        let s = f.xdg_surface();
        // the windows the compositor creates for toplevels; the test holds them,
        // as the window state does in the compositor
        let created = Rc::new(RefCell::new(Vec::new()));
        let c = created.clone();
        let _created = hyperwm_compositor::event::event_bus::bus()
            .events
            .window
            .create
            .listen(
                move |w: &hyperwm_compositor::desktop::desktop_types::WindowSp| {
                    c.borrow_mut().push(w.clone())
                },
            );
        let toplevel = CcXdgToplevel::new(s.xdg.send_get_toplevel().expect("get_toplevel"));
        let announced = Rc::new(RefCell::new(None));
        let a = announced.clone();
        toplevel.set_wm_capabilities(move |_, c| *a.borrow_mut() = Some(u32s(c)));
        f.roundtrip();
        let expected_caps = if caps {
            Some(vec![
                u32::from(server_xdg::XdgToplevelWmCapabilities::FULLSCREEN),
                u32::from(server_xdg::XdgToplevelWmCapabilities::MAXIMIZE),
            ])
        } else {
            None
        };
        assert_eq!(*announced.borrow(), expected_caps, "version {version}");
        let server = PROTO_XDG_SHELL.pin().toplevels()[0].clone();
        let expected_states = if tiled {
            vec![
                server_xdg::XdgToplevelState::TILED_LEFT,
                server_xdg::XdgToplevelState::TILED_RIGHT,
                server_xdg::XdgToplevelState::TILED_TOP,
                server_xdg::XdgToplevelState::TILED_BOTTOM,
            ]
        } else {
            Vec::new()
        };
        assert_eq!(
            server.pending_apply.get().states,
            expected_states,
            "version {version}"
        );
        assert!(s.server.toplevel.lock() == server);
        assert!(server.owner.lock() == s.server);
        // get_toplevel made the toplevel's window and attached it
        assert_eq!(created.borrow().len(), 1);
        assert!(server.window.get() == created.borrow()[0].downgrade());
    }
}

#[test]
fn toplevel_title_and_app_id() {
    let f = Fixture::new();
    let t = f.toplevel();
    let (changes, _l) = count(&t.server.events.metadata_changed);
    t.toplevel.send_set_title("A title");
    t.toplevel.send_set_app_id("org.example.App");
    f.roundtrip();
    assert_eq!(t.server.state.get().title, "A title");
    assert_eq!(t.server.state.get().appid, "org.example.App");
    assert_eq!(changes.get(), 2);
}

#[test]
fn toplevel_title_and_app_id_are_truncated_to_512_bytes_on_a_character_boundary() {
    let f = Fixture::new();
    let t = f.toplevel();
    // 511 ASCII bytes and a two-byte character straddling the limit: the
    // character is cut away entirely.
    let title = format!("{}é tail", "a".repeat(511));
    t.toplevel.send_set_title(&title);
    let app_id = "b".repeat(600);
    t.toplevel.send_set_app_id(&app_id);
    f.roundtrip();
    assert_eq!(t.server.state.get().title, "a".repeat(511));
    assert_eq!(t.server.state.get().appid, "b".repeat(512));
}

#[test]
fn toplevel_size_limits_apply_on_commit() {
    let f = Fixture::new();
    let t = f.toplevel();
    let (changes, _l) = count(&t.server.events.size_limits_changed);
    assert_eq!(t.server.current.get(), XdgToplevelSizeLimits::default());
    assert_eq!(t.server.current.get().min_size, Vector2D::new(1.0, 1.0));
    assert_eq!(
        t.server.current.get().max_size,
        Vector2D::new(1337420.0, 694200.0)
    );
    t.toplevel.send_set_min_size(100, 50);
    t.toplevel.send_set_max_size(800, 600);
    f.roundtrip();
    assert_eq!(changes.get(), 2);
    assert_eq!(t.server.pending.get().min_size, Vector2D::new(100.0, 50.0));
    assert_eq!(t.server.pending.get().max_size, Vector2D::new(800.0, 600.0));
    assert!(t.s.server_surface.pending.borrow().updated.xdgshell);
    assert_eq!(t.server.current.get(), XdgToplevelSizeLimits::default());

    t.s.surface.send_commit();
    f.roundtrip();
    assert_eq!(t.server.current.get().min_size, Vector2D::new(100.0, 50.0));
    assert_eq!(t.server.current.get().max_size, Vector2D::new(800.0, 600.0));
}

#[test]
fn toplevel_layout_sizes_add_the_geometry_offset() {
    let f = Fixture::new();
    let t = f.toplevel();
    // Defaults: min 1x1 is not more than 1, max is.
    assert_eq!(t.server.layout_min_size(), Vector2D::default());
    t.s.xdg.send_set_window_geometry(10, 20, 300, 200);
    t.toplevel.send_set_min_size(100, 1);
    t.toplevel.send_set_max_size(1, 600);
    t.s.surface.send_commit();
    f.roundtrip();
    assert_eq!(t.server.layout_min_size(), Vector2D::new(110.0, 0.0));
    assert_eq!(t.server.layout_max_size(), Vector2D::new(0.0, 620.0));
}

#[test]
fn window_geometry_applies_on_commit() {
    let f = Fixture::new();
    let s = f.xdg_surface();
    s.xdg.send_set_window_geometry(1, 2, 30, 40);
    f.roundtrip();
    assert_eq!(
        s.server.pending.get().geometry,
        CBox::new(1.0, 2.0, 30.0, 40.0)
    );
    assert!(s.server_surface.pending.borrow().updated.xdgshell);
    assert_eq!(s.server.current.get().geometry, CBox::default());
    s.surface.send_commit();
    f.roundtrip();
    assert_eq!(
        s.server.current.get().geometry,
        CBox::new(1.0, 2.0, 30.0, 40.0)
    );
}

#[test]
fn buffer_before_the_initial_commit_is_an_error() {
    // The wl_surface's pending state is reset before the commit
    // event, so wl_surface.attach alone never reaches this check; a commit
    // handler that runs before the role's puts a real client buffer into the
    // pending state to exercise it.
    let f = Fixture::new();
    let manager = CcWpSinglePixelBufferManagerV1::new(TestClient::bind(
        &f.registry,
        &f.globals,
        &WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
        1,
    ));
    let buffer = manager
        .send_create_u32_rgba_buffer(0, 0, 0, u32::MAX)
        .expect("create_u32_rgba_buffer");
    let (surface, server_surface) = f.surface();
    let server_buffer = WlBufferResource::from_resource(
        &f.client
            .server_client
            .get_object(buffer.id())
            .expect("server wl_buffer"),
    )
    .buffer
    .lock();
    assert!(server_buffer.valid());
    let w = server_surface.downgrade();
    let _pending_buffer = server_surface.events.commit.listen(move |_| {
        w.pin().pending.borrow_mut().buffer = CompositorBufferReference::new(server_buffer.clone());
    });
    let xdg = CcXdgSurface::new(
        f.wm_base
            .send_get_xdg_surface(&surface)
            .expect("get_xdg_surface"),
    );
    surface.send_commit();
    let (object, code, message) = f.expect_error();
    assert_eq!(object, xdg.proxy().unwrap().id());
    assert_eq!(code, MINUS_ONE);
    assert_eq!(message, "Buffer attached before initial commit");
}

#[test]
fn initial_commit_emits_commit_and_clears_initial_commit() {
    let f = Fixture::new();
    let s = f.xdg_surface();
    let (commits, _l) = count(&s.server.events.commit);
    s.surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 1);
    assert!(!s.server.initial_commit.get());
    assert!(!s.server.mapped.get());
}

#[test]
fn texture_maps_and_its_loss_unmaps() {
    let f = Fixture::new();
    let (surface, server_surface) = f.surface();
    let (flag, _texture) = texture_control(&server_surface);
    let xdg = CcXdgSurface::new(
        f.wm_base
            .send_get_xdg_surface(&surface)
            .expect("get_xdg_surface"),
    );
    let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().expect("get_toplevel"));
    let configures = Rc::new(RefCell::new(Vec::new()));
    let c = configures.clone();
    toplevel.set_configure(move |_, w, h, states| c.borrow_mut().push((w, h, u32s(states))));
    f.roundtrip();
    let server = XdgSurfaceResource::from_resource(
        &f.client
            .server_client
            .get_object(xdg.proxy().unwrap().id())
            .unwrap(),
    );
    let (maps, _m) = count(&server.events.map);
    let (unmaps, _u) = count(&server.events.unmap);
    let (commits, _c) = count(&server.events.commit);

    surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 1);

    flag.set(Some(true));
    surface.send_damage(0, 0, 1, 1);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(maps.get(), 1);
    assert_eq!(commits.get(), 1, "the mapping commit does not emit commit");
    assert!(server.mapped.get());
    assert!(server_surface.mapped.get());
    // Mapping a toplevel forces maximized ("this forces apps to not draw CSD").
    assert!(
        configures
            .borrow()
            .last()
            .expect("configure after map")
            .2
            .contains(&u32::from(server_xdg::XdgToplevelState::MAXIMIZED))
    );

    flag.set(Some(false));
    surface.send_attach(None, 0, 0);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(unmaps.get(), 1);
    assert!(!server.mapped.get());
    assert!(server.initial_commit.get());
}

#[test]
fn configure_serials_and_acks() {
    let f = Fixture::new();
    let t = f.toplevel();
    let (acks, _l) = {
        let acks = Rc::new(RefCell::new(Vec::new()));
        let a = acks.clone();
        let l =
            t.s.server
                .events
                .ack
                .listen(move |serial| a.borrow_mut().push(*serial));
        (acks, l)
    };

    let serial = t.server.set_size(&Vector2D::new(640.0, 480.0));
    // A second schedule before the configure is sent reuses the serial.
    assert_eq!(t.s.server.schedule_configure(), serial);
    assert_eq!(t.s.server.scheduled_serial(), serial);
    f.roundtrip();
    assert_eq!(*t.surface_configures.borrow(), vec![serial]);
    let (w, h, states) = t
        .configures
        .borrow()
        .last()
        .cloned()
        .expect("toplevel configure");
    assert_eq!((w, h), (640, 480));
    assert_eq!(
        states,
        vec![
            u32::from(server_xdg::XdgToplevelState::TILED_LEFT),
            u32::from(server_xdg::XdgToplevelState::TILED_RIGHT),
            u32::from(server_xdg::XdgToplevelState::TILED_TOP),
            u32::from(server_xdg::XdgToplevelState::TILED_BOTTOM),
        ]
    );

    t.s.xdg.send_ack_configure(serial);
    f.roundtrip();
    assert_eq!(*acks.borrow(), vec![serial]);
    assert_eq!(t.s.server.last_configure_serial(), serial);

    // A new configure gets a new serial; acking an older serial is ignored.
    let serial2 = t.server.set_size(&Vector2D::new(100.0, 100.0));
    assert!(serial2 > serial);
    f.roundtrip();
    t.s.xdg.send_ack_configure(serial.wrapping_sub(1));
    f.roundtrip();
    assert_eq!(*acks.borrow(), vec![serial]);
    // Acking the same serial again is accepted (only lower ones are dropped).
    t.s.xdg.send_ack_configure(serial);
    t.s.xdg.send_ack_configure(serial2);
    f.roundtrip();
    assert_eq!(*acks.borrow(), vec![serial, serial, serial2]);
}

#[test]
fn toplevel_state_setters() {
    let f = Fixture::new();
    let t = f.toplevel();
    let tiled = [
        u32::from(server_xdg::XdgToplevelState::TILED_LEFT),
        u32::from(server_xdg::XdgToplevelState::TILED_RIGHT),
        u32::from(server_xdg::XdgToplevelState::TILED_TOP),
        u32::from(server_xdg::XdgToplevelState::TILED_BOTTOM),
    ];
    let with = |extra: &[server_xdg::XdgToplevelState]| {
        let mut v = tiled.to_vec();
        v.extend(extra.iter().map(|s| u32::from(*s)));
        v
    };

    t.server.set_maximized(true);
    t.server.set_fullscreen(true);
    t.server.set_active(true);
    t.server.set_resizing(true);
    t.server.set_suspeneded(true);
    f.roundtrip();
    assert_eq!(
        t.surface_configures.borrow().len(),
        1,
        "one configure for the batch"
    );
    assert_eq!(
        t.configures.borrow().last().unwrap().2,
        with(&[
            server_xdg::XdgToplevelState::MAXIMIZED,
            server_xdg::XdgToplevelState::FULLSCREEN,
            server_xdg::XdgToplevelState::ACTIVATED,
            server_xdg::XdgToplevelState::RESIZING,
            server_xdg::XdgToplevelState::SUSPENDED,
        ])
    );

    // Setting a state that is already set schedules nothing and returns the
    // last scheduled serial.
    let last = t.s.server.scheduled_serial();
    assert_eq!(t.server.set_maximized(true), last);
    assert_eq!(t.server.set_fullscreen(true), last);
    assert_eq!(t.server.set_active(true), last);
    assert_eq!(t.server.set_resizing(true), last);
    assert_eq!(t.server.set_suspeneded(true), last);
    f.roundtrip();
    assert_eq!(t.surface_configures.borrow().len(), 1);

    t.server.set_fullscreen(false);
    t.server.set_resizing(false);
    f.roundtrip();
    assert_eq!(t.surface_configures.borrow().len(), 2);
    assert_eq!(
        t.configures.borrow().last().unwrap().2,
        with(&[
            server_xdg::XdgToplevelState::MAXIMIZED,
            server_xdg::XdgToplevelState::ACTIVATED,
            server_xdg::XdgToplevelState::SUSPENDED,
        ])
    );
}

#[test]
fn toplevel_suspended_needs_version_6() {
    let f = Fixture::with_version(5);
    let t = f.toplevel();
    // Below version 6 only an xdg_surface.configure is scheduled.
    let serial = t.server.set_suspeneded(true);
    f.roundtrip();
    assert_eq!(*t.surface_configures.borrow(), vec![serial]);
    assert!(t.configures.borrow().is_empty());
    assert!(
        !t.server
            .pending_apply
            .get()
            .states
            .contains(&server_xdg::XdgToplevelState::SUSPENDED)
    );
}

#[test]
fn toplevel_close() {
    let f = Fixture::new();
    let t = f.toplevel();
    let closed = Rc::new(Cell::new(false));
    let c = closed.clone();
    t.toplevel.set_close(move |_| c.set(true));
    t.server.close();
    f.roundtrip();
    assert!(closed.get());
}

#[test]
fn toplevel_maximize_requests_are_ignored_until_mapped() {
    let f = Fixture::new();
    let t = f.toplevel();
    let (changes, _l) = count(&t.server.events.state_changed);
    t.toplevel.send_set_maximized();
    t.toplevel.send_unset_maximized();
    f.roundtrip();
    assert_eq!(changes.get(), 0);
}

#[test]
fn toplevel_state_requests_are_volatile() {
    let f = Fixture::new();
    let (t, _flag, _texture) = map_toplevel(&f);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    let w = t.server.downgrade();
    let _l = t.server.events.state_changed.listen(move |_| {
        let state = w.pin().state.get();
        s.borrow_mut().push((
            state.requests_maximize,
            state.requests_fullscreen,
            state.requests_fullscreen_monitor,
            state.requests_minimize,
        ));
    });
    t.toplevel.send_set_maximized();
    t.toplevel.send_unset_maximized();
    t.toplevel.send_set_fullscreen(None);
    t.toplevel.send_unset_fullscreen();
    t.toplevel.send_set_minimized();
    f.roundtrip();
    assert_eq!(
        *seen.borrow(),
        vec![
            (Some(true), None, None, None),
            (Some(false), None, None, None),
            (None, Some(true), None, None),
            (None, Some(false), None, None),
            (None, None, None, Some(true)),
        ]
    );
    let state = t.server.state.get();
    assert_eq!(
        (
            state.requests_maximize,
            state.requests_fullscreen,
            state.requests_fullscreen_monitor,
            state.requests_minimize
        ),
        (None, None, None, None)
    );
}

#[test]
fn toplevel_parent_links_and_unlinks_children() {
    let f = Fixture::new();
    let parent = f.toplevel();
    let child = f.toplevel();
    child.toplevel.send_set_parent(Some(&parent.toplevel));
    f.roundtrip();
    assert!(child.server.parent.lock() == parent.server);
    assert_eq!(parent.server.children.len(), 1);
    assert!(parent.server.children.at(0) == child.server);
    assert!(!parent.server.any_child_modal());

    // Re-parenting to null unlinks.
    child.toplevel.send_set_parent(None);
    f.roundtrip();
    assert!(!child.server.parent.valid());
    assert!(parent.server.children.is_empty());

    // Destroying a child removes it from its parent's children.
    child.toplevel.send_set_parent(Some(&parent.toplevel));
    f.roundtrip();
    assert_eq!(parent.server.children.len(), 1);
    let ToplevelSet {
        toplevel, server, ..
    } = child;
    drop(server);
    toplevel.send_destroy();
    f.roundtrip();
    assert!(parent.server.children.is_empty());
}

#[test]
fn toplevel_parent_cannot_be_itself() {
    let f = Fixture::new();
    let t = f.toplevel();
    t.toplevel.send_set_parent(Some(&t.toplevel));
    let (object, code, message) = f.expect_error();
    assert_eq!(object, t.toplevel.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_xdg::XdgToplevelError::INVALID_PARENT)
    );
    assert_eq!(message, "Parent cannot be self");
}

#[test]
fn toplevel_parent_cannot_be_a_descendant() {
    let f = Fixture::new();
    let a = f.toplevel();
    let b = f.toplevel();
    let c = f.toplevel();
    b.toplevel.send_set_parent(Some(&a.toplevel));
    c.toplevel.send_set_parent(Some(&b.toplevel));
    f.roundtrip();
    // a -> b -> c; making c a's parent closes a loop.
    a.toplevel.send_set_parent(Some(&c.toplevel));
    let (object, code, message) = f.expect_error();
    assert_eq!(object, a.toplevel.proxy().unwrap().id());
    assert_eq!(
        code,
        u32::from(server_xdg::XdgToplevelError::INVALID_PARENT)
    );
    assert_eq!(message, "Parent cannot be a descendant of itself");
}

#[test]
fn toplevel_resize_with_an_invalid_edge_is_an_error() {
    for edge in [3, 7, 11, 16] {
        let f = Fixture::new();
        let seat = f.seat();
        let t = f.toplevel();
        t.toplevel
            .send_resize(&seat, 0, XdgToplevelResizeEdge(edge));
        let (object, code, message) = f.expect_error();
        assert_eq!(object, t.toplevel.proxy().unwrap().id());
        assert_eq!(
            code,
            u32::from(server_xdg::XdgToplevelError::INVALID_RESIZE_EDGE)
        );
        assert_eq!(message, "Invalid resize edge");
    }
}

#[test]
fn toplevel_move_and_resize_without_a_seat_manager_are_ignored() {
    let f = Fixture::new();
    let seat = f.seat();
    let t = f.toplevel();
    let moves = Rc::new(Cell::new(0));
    let m = moves.clone();
    let _lm = t
        .server
        .events
        .request_move
        .listen(move |_| m.set(m.get() + 1));
    let resizes = Rc::new(Cell::new(0));
    let r = resizes.clone();
    let _lr = t
        .server
        .events
        .request_resize
        .listen(move |_| r.set(r.get() + 1));
    t.toplevel.send_move(&seat, 1);
    for edge in [0, 1, 2, 4, 5, 6, 8, 9, 10] {
        t.toplevel
            .send_resize(&seat, 1, XdgToplevelResizeEdge(edge));
    }
    t.toplevel.send_show_window_menu(&seat, 1, 0, 0);
    f.roundtrip();
    assert_eq!(moves.get(), 0);
    assert_eq!(resizes.get(), 0);
}

#[test]
fn toplevel_destroy_removes_it() {
    let f = Fixture::new();
    let t = f.toplevel();
    let (destroys, _l) = count(&t.server.events.destroy);
    assert_eq!(PROTO_XDG_SHELL.pin().toplevels().len(), 1);
    let ToplevelSet {
        toplevel, server, ..
    } = t;
    drop(server);
    toplevel.send_destroy();
    f.roundtrip();
    assert!(PROTO_XDG_SHELL.pin().toplevels().is_empty());
    // Once from the destroy request, once from the destructor.
    assert_eq!(destroys.get(), 2);
}

#[test]
fn xdg_surface_destroy_unmaps_and_resets_the_role() {
    let f = Fixture::new();
    let (t, _flag, _texture) = map_toplevel(&f);
    let (unmaps, _u) = count(&t.s.server.events.unmap);
    let (destroys, _d) = count(&t.s.server.events.destroy);
    let surface = t.s.server_surface.clone();
    let ToplevelSet {
        s,
        toplevel,
        server,
        ..
    } = t;
    drop(server);
    toplevel.send_destroy();
    let XdgSurfaceSet {
        xdg,
        server,
        surface: client_surface,
        ..
    } = s;
    drop(server);
    xdg.send_destroy();
    f.roundtrip();
    assert_eq!(unmaps.get(), 1);
    assert_eq!(destroys.get(), 2);
    assert!(PROTO_XDG_SHELL.pin().surfaces().is_empty());
    assert_eq!(surface.role.pin().role(), SurfaceRole::Unassigned);
    drop(client_surface);
}

#[test]
fn wl_surface_destroyed_before_its_xdg_surface() {
    let f = Fixture::new();
    let s = f.xdg_surface();
    let (destroys, _d) = count(&s.server.events.destroy);
    s.surface.send_destroy();
    f.roundtrip();
    assert_eq!(destroys.get(), 1);
    assert!(!s.server.surface.valid());
    assert!(!s.server.mapped.get());
    // Commits of the dead surface no longer reach the xdg surface.
    assert_eq!(PROTO_XDG_SHELL.pin().surfaces().len(), 1);
}

#[test]
fn popup_with_a_parent_is_taken_and_listed() {
    let f = Fixture::new();
    let parent = f.toplevel();
    let p = f.popup(Some(&parent.s.xdg));
    assert!(p.server.taken.get());
    assert!(p.server.parent.lock() == parent.s.server);
    assert!(p.server.surface.lock() == p.s.server);
    assert!(p.s.server.popup.lock() == p.server);
    let popups = parent.s.server.popups();
    assert_eq!(popups.len(), 1);
    assert!(popups[0] == p.server);
}

#[test]
fn popup_without_a_parent_is_not_taken() {
    let f = Fixture::new();
    let p = f.popup(None);
    assert!(!p.server.taken.get());
    assert!(!p.server.parent.valid());
}

#[test]
fn new_popup_is_announced_by_a_mapped_parent() {
    let f = Fixture::new();
    let (parent, _flag, _texture) = map_toplevel(&f);
    let announced = Rc::new(RefCell::new(Vec::new()));
    let a = announced.clone();
    let _l = parent
        .s
        .server
        .events
        .new_popup
        .listen(move |p| a.borrow_mut().push(p.clone()));
    let p = f.popup(Some(&parent.s.xdg));
    assert_eq!(announced.borrow().len(), 1);
    assert!(announced.borrow()[0] == p.server);
}

#[test]
fn get_toplevel_announces_popups_created_before() {
    let f = Fixture::new();
    let s = f.xdg_surface();
    let p = f.popup(Some(&s.xdg));
    let announced = Rc::new(RefCell::new(Vec::new()));
    let a = announced.clone();
    let _l = s
        .server
        .events
        .new_popup
        .listen(move |p| a.borrow_mut().push(p.clone()));
    let _toplevel = CcXdgToplevel::new(s.xdg.send_get_toplevel().expect("get_toplevel"));
    f.roundtrip();
    assert_eq!(announced.borrow().len(), 1);
    assert!(announced.borrow()[0] == p.server);
}

#[test]
fn popup_positioning_configures_relative_to_the_parent() {
    let f = Fixture::new();
    let parent = f.toplevel();
    let s = f.xdg_surface();
    let (positioner, _) = f.positioner();
    positioner.send_set_size(50, 20);
    positioner.send_set_anchor_rect(10, 10, 10, 10);
    positioner.send_set_anchor(XdgPositionerAnchor::BOTTOM_RIGHT);
    positioner.send_set_gravity(XdgPositionerGravity::BOTTOM_RIGHT);
    let popup = CcXdgPopup::new(
        s.xdg
            .send_get_popup(Some(&parent.s.xdg), &positioner)
            .expect("get_popup"),
    );
    let configures = Rc::new(RefCell::new(Vec::new()));
    let c = configures.clone();
    popup.set_configure(move |_, x, y, w, h| c.borrow_mut().push((x, y, w, h)));
    let surface_configures = Rc::new(RefCell::new(Vec::new()));
    let c = surface_configures.clone();
    s.xdg
        .set_configure(move |_, serial| c.borrow_mut().push(serial));
    f.roundtrip();
    let server = XdgPopupResource::from_resource(
        &f.client
            .server_client
            .get_object(popup.proxy().unwrap().id())
            .unwrap(),
    );

    // The parent's geometry offset counts towards the parent coordinate.
    parent.s.xdg.send_set_window_geometry(5, 7, 300, 300);
    parent.s.surface.send_commit();
    f.roundtrip();

    // Monitor box 0,0 1000x1000, the parent toplevel at 100,100.
    server.apply_positioning(
        &CBox::new(0.0, 0.0, 1000.0, 1000.0),
        &Vector2D::new(100.0, 100.0),
    );
    // parent coord 105,107; anchor 125,127 -> relative 20,20.
    assert_eq!(server.geometry.get(), CBox::new(20.0, 20.0, 50.0, 20.0));
    f.roundtrip();
    assert_eq!(*configures.borrow(), vec![(20, 20, 50, 20)]);
    assert_eq!(surface_configures.borrow().len(), 1);
}

#[test]
fn popup_offsets_accumulate_through_nested_popups() {
    let f = Fixture::new();
    let parent = f.toplevel();
    parent.s.xdg.send_set_window_geometry(5, 5, 300, 300);
    parent.s.surface.send_commit();
    f.roundtrip();
    let first = f.popup(Some(&parent.s.xdg));
    first.s.xdg.send_set_window_geometry(2, 3, 50, 20);
    first.s.surface.send_commit();
    f.roundtrip();
    first
        .server
        .apply_positioning(&CBox::new(0.0, 0.0, 1000.0, 1000.0), &Vector2D::default());
    // ready_positioner: 50x20 at the middle of 0,0 10x10 with centered
    // gravity: 5 - 25, 5 - 10 relative to the parent coordinate.
    assert_eq!(
        first.server.geometry.get(),
        CBox::new(-20.0, -5.0, 50.0, 20.0)
    );

    // The second popup slides into the constraint, which makes its absolute
    // position visible.
    let (positioner, _) = f.ready_positioner();
    positioner.send_set_constraint_adjustment(
        XdgPositionerConstraintAdjustment::SLIDE_X | XdgPositionerConstraintAdjustment::SLIDE_Y,
    );
    f.roundtrip();
    let second = f.popup_with(Some(&first.s.xdg), positioner);
    second
        .server
        .apply_positioning(&CBox::new(0.0, 0.0, 1000.0, 1000.0), &Vector2D::default());
    // Parent offset: first's geometry 2,3 + its position -20,-5 + the
    // toplevel's geometry 5,5 = -13,3. Unconstrained the popup would sit at
    // -33,-2; it slides to the padded corner 4,4, which is 17,1 relative to
    // the parent offset.
    assert_eq!(
        second.server.geometry.get(),
        CBox::new(17.0, 1.0, 50.0, 20.0)
    );
}

#[test]
fn popup_reposition_updates_the_rules_and_answers_with_the_token() {
    let f = Fixture::new();
    let parent = f.toplevel();
    let p = f.popup(Some(&parent.s.xdg));
    let (repositions, _l) = count(&p.server.events.reposition);
    let (positioner, _) = f.positioner();
    positioner.send_set_size(70, 30);
    positioner.send_set_anchor_rect(0, 0, 4, 4);
    p.popup.send_reposition(&positioner, 42);
    f.roundtrip();
    assert_eq!(repositions.get(), 1);
    assert_eq!(p.server.last_reposition_token(), 42);
    assert!(p.s.server_surface.pending.borrow().updated.xdg_popup);
    assert_eq!(
        p.server
            .positioner_rules()
            .get_position(CBox::new(0.0, 0.0, 1000.0, 1000.0), &Vector2D::default())
            .size(),
        Vector2D::new(70.0, 30.0)
    );

    p.server
        .apply_positioning(&CBox::new(0.0, 0.0, 1000.0, 1000.0), &Vector2D::default());
    f.roundtrip();
    assert_eq!(*p.repositioned.borrow(), vec![42]);
    assert_eq!(p.server.last_reposition_token(), 0);
    // A later positioning sends no token.
    p.server
        .apply_positioning(&CBox::new(0.0, 0.0, 1000.0, 1000.0), &Vector2D::default());
    f.roundtrip();
    assert_eq!(*p.repositioned.borrow(), vec![42]);
    assert_eq!(p.configures.borrow().len(), 2);
    let _ = &p.positioner;
}

#[test]
fn popup_done_dismisses() {
    let f = Fixture::new();
    let p = f.popup(None);
    let (dismissed, _l) = count(&p.server.events.dismissed);
    p.server.done();
    f.roundtrip();
    assert_eq!(dismissed.get(), 1);
    assert_eq!(p.done.get(), 1);
}

#[test]
fn popup_grabs_collect_popups_and_end_with_the_owner() {
    let f = Fixture::new();
    let seat = f.seat();
    let parent = f.toplevel();
    let first = f.popup(Some(&parent.s.xdg));
    first.popup.send_grab(&seat, 1);
    f.roundtrip();
    let proto = PROTO_XDG_SHELL.pin();
    assert!(proto.grab_owner() == first.server);
    assert_eq!(proto.grabbed().len(), 1);
    let grab = proto.grab();
    assert!(grab.keyboard.get());
    assert!(grab.pointer.get());
    assert!(grab.accepts(first.s.server_surface.clone()));
    assert!(grab.accepts(parent.s.server_surface.clone()));
    drop(proto);

    let second = f.popup(Some(&first.s.xdg));
    second.popup.send_grab(&seat, 2);
    f.roundtrip();
    assert_eq!(PROTO_XDG_SHELL.pin().grabbed().len(), 2);
    assert!(grab.accepts(second.s.server_surface.clone()));

    // Destroying a grabbed popup that is not the owner removes it.
    let PopupSet {
        popup,
        server,
        done: second_done,
        ..
    } = second;
    drop(server);
    popup.send_destroy();
    f.roundtrip();
    assert_eq!(PROTO_XDG_SHELL.pin().grabbed().len(), 1);
    assert_eq!(second_done.get(), 0);

    // A third grab joins, then the owner goes: every grabbed popup is done.
    let third = f.popup(Some(&first.s.xdg));
    third.popup.send_grab(&seat, 3);
    f.roundtrip();
    assert_eq!(PROTO_XDG_SHELL.pin().grabbed().len(), 2);
    let PopupSet { popup, server, .. } = first;
    let (first_destroys, _d) = count(&server.events.destroy);
    drop(server);
    popup.send_destroy();
    f.roundtrip();
    assert_eq!(third.done.get(), 1);
    assert!(PROTO_XDG_SHELL.pin().grabbed().is_empty());
    assert_eq!(first_destroys.get(), 2);
}

#[test]
fn popup_destroy_removes_it() {
    let f = Fixture::new();
    let p = f.popup(None);
    assert_eq!(PROTO_XDG_SHELL.pin().popups().len(), 1);
    let PopupSet { popup, server, .. } = p;
    drop(server);
    popup.send_destroy();
    f.roundtrip();
    assert!(PROTO_XDG_SHELL.pin().popups().is_empty());
}
