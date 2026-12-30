// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit review-protocols) written by the adversarial review of
// the protocol implementations. They pin the cross-protocol behaviour the
// review checked: object lifetimes when objects die in any order, the surface
// state queue's merging of waiting states, the order of configure events,
// explicit-sync ordering across queued states, and requests newer than the
// bound version. Expected values come from the protocol XMLs and the surface
// state rules (src/protocols: the compositor, surface state, surface state
// queue, xdg-shell and DRM syncobj implementations); every client runs in
// process over a socketpair, and the timelines live on the mock DRM device.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::protocols::content_type::{ContentTypeProtocol, PROTO_CONTENT_TYPE};
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::core::shm::{PROTO_SHM, WlShmProtocol};
use hyperwm_compositor::protocols::core::subcompositor::{
    PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol,
};
use hyperwm_compositor::protocols::fractional_scale::{FractionalScaleProtocol, PROTO_FRACTIONAL};
use hyperwm_compositor::protocols::layer_shell::{LayerShellProtocol, PROTO_LAYER_SHELL};
use hyperwm_compositor::protocols::presentation_time::{PROTO_PRESENTATION, PresentationProtocol};
use hyperwm_compositor::protocols::single_pixel::{PROTO_SINGLE_PIXEL, SinglePixelProtocol};
use hyperwm_compositor::protocols::types::surface_state::SurfaceStateRef;
use hyperwm_compositor::protocols::viewporter::{PROTO_VIEWPORT, ViewporterProtocol};
use hyperwm_compositor::protocols::xdg_shell::{PROTO_XDG_SHELL, XdgShellProtocol};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols as server;
use hyperwm_test_client::client::{
    content_type_v1 as ct, fractional_scale_v1 as fs, presentation_time as pt,
    single_pixel_buffer_v1 as sp, viewporter as vp, wayland as wl,
    wlr_layer_shell_unstable_v1 as ls, xdg_shell as xdg,
};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_test_client::{Interface, Proxy};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

// ---------------------------------------------------------------------------
// The in-process compositor with every protocol of the fleet that needs no
// DRM device.
// ---------------------------------------------------------------------------

struct Env {
    display: Display,
}

impl Env {
    fn new() -> Env {
        reset_bus();
        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));

        // the versions the protocol manager binds
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(this, &server::wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
        }));
        PROTO_DATA.set(make_unique_cyclic(|this| {
            WlDataDeviceProtocol::new(
                this,
                &server::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                3,
                "WLDataDevice",
            )
        }));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
            WlSubcompositorProtocol::new(
                this,
                &server::wayland::WL_SUBCOMPOSITOR_INTERFACE,
                1,
                "WLSubcompositor",
            )
        }));
        PROTO_SHM.set(make_unique_cyclic(|this| {
            WlShmProtocol::new(this, &server::wayland::WL_SHM_INTERFACE, 2, "WLSHM")
        }));
        PROTO_VIEWPORT.set(make_unique_cyclic(|this| {
            ViewporterProtocol::new(
                this,
                &server::viewporter::WP_VIEWPORTER_INTERFACE,
                1,
                "Viewporter",
            )
        }));
        PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
            FractionalScaleProtocol::new(
                this,
                &server::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                1,
                "FractionalScale",
            )
        }));
        PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
            LayerShellProtocol::new(
                this,
                &server::wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE,
                5,
                "LayerShell",
            )
        }));
        PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
            PresentationProtocol::new(
                this,
                &server::presentation_time::WP_PRESENTATION_INTERFACE,
                2,
                "Presentation",
            )
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(
                this,
                &server::xdg_shell::XDG_WM_BASE_INTERFACE,
                7,
                "XDGShell",
            )
        }));
        PROTO_SINGLE_PIXEL.set(make_unique_cyclic(|this| {
            SinglePixelProtocol::new(
                this,
                &server::single_pixel_buffer_v1::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
                1,
                "SinglePixel",
            )
        }));
        PROTO_CONTENT_TYPE.set(make_unique_cyclic(|this| {
            ContentTypeProtocol::new(
                this,
                &server::content_type_v1::WP_CONTENT_TYPE_MANAGER_V1_INTERFACE,
                1,
                "ContentType",
            )
        }));

        Env { display }
    }

    fn connect(&self) -> Client {
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        Client {
            tc,
            registry,
            globals,
        }
    }

    fn roundtrip(&self, client: &Client) {
        client.tc.roundtrip(&self.display);
    }

    fn expect_error(&self, client: &Client) -> (u32, u32, String) {
        for _ in 0..100 {
            dispatch_server(&self.display);
            let _ = client.tc.conn.read_events();
            if let Some(error) = client.tc.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }

    fn pump(&self, client: &Client) {
        dispatch_server(&self.display);
        let _ = client.tc.conn.read_events();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.display.destroy_clients();
        PROTO_CONTENT_TYPE.reset();
        PROTO_SINGLE_PIXEL.reset();
        PROTO_XDG_SHELL.reset();
        PROTO_PRESENTATION.reset();
        PROTO_LAYER_SHELL.reset();
        PROTO_FRACTIONAL.reset();
        PROTO_VIEWPORT.reset();
        PROTO_SHM.reset();
        PROTO_SUBCOMPOSITOR.reset();
        PROTO_COMPOSITOR.reset();
        PROTO_DATA.reset();
        PROTO_SEAT.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy();
        reset_bus();
    }
}

struct Client {
    tc: TestClient,
    registry: Sp<wl::CcWlRegistry>,
    globals: Vec<(u32, String, u32)>,
}

impl Client {
    fn bind(&self, interface: &'static Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    fn compositor(&self) -> Sp<wl::CcWlCompositor> {
        wl::CcWlCompositor::new(self.bind(&wl::WL_COMPOSITOR_INTERFACE, 6))
    }

    fn server_surface(&self, surface: &wl::CcWlSurface) -> Sp<WlSurfaceResource> {
        let id = surface.proxy().expect("surface proxy").id();
        WlSurfaceResource::from_resource(
            &self
                .tc
                .server_client
                .get_object(id)
                .expect("server wl_surface"),
        )
    }
}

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

/// Installs a texture on the surface's current state on every commit before
/// the role's handler runs (as the renderer does for a buffer), so roles map.
fn give_textures(surface: &Sp<WlSurfaceResource>) -> ListenerHandle {
    let w = surface.downgrade();
    surface.events.commit.listen(move |_| {
        if let Some(surface) = w.try_pin() {
            surface.current.borrow_mut().texture = fake_texture();
        }
    })
}

// ---------------------------------------------------------------------------
// Lifetimes, the state queue and configure order
// ---------------------------------------------------------------------------

#[test]
fn client_disconnect_with_every_object_alive_tears_down_cleanly() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let subcompositor = wl::CcWlSubcompositor::new(client.bind(&wl::WL_SUBCOMPOSITOR_INTERFACE, 1));
    let wm = xdg::CcXdgWmBase::new(client.bind(&xdg::XDG_WM_BASE_INTERFACE, 7));
    let layers = ls::CcZwlrLayerShellV1::new(client.bind(&ls::ZWLR_LAYER_SHELL_V1_INTERFACE, 5));
    let viewporter = vp::CcWpViewporter::new(client.bind(&vp::WP_VIEWPORTER_INTERFACE, 1));
    let fractional = fs::CcWpFractionalScaleManagerV1::new(
        client.bind(&fs::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE, 1),
    );
    let content = ct::CcWpContentTypeManagerV1::new(
        client.bind(&ct::WP_CONTENT_TYPE_MANAGER_V1_INTERFACE, 1),
    );
    let presentation = pt::CcWpPresentation::new(client.bind(&pt::WP_PRESENTATION_INTERFACE, 2));
    let pixels = sp::CcWpSinglePixelBufferManagerV1::new(
        client.bind(&sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
    );
    let seat = wl::CcWlSeat::new(client.bind(&wl::WL_SEAT_INTERFACE, 9));
    let ddm = wl::CcWlDataDeviceManager::new(client.bind(&wl::WL_DATA_DEVICE_MANAGER_INTERFACE, 3));
    env.roundtrip(&client);

    let s1 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let x1 = xdg::CcXdgSurface::new(wm.send_get_xdg_surface(&s1).unwrap());
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    x1.set_configure(move |_, serial| s.borrow_mut().push(serial));
    let t1 = xdg::CcXdgToplevel::new(x1.send_get_toplevel().unwrap());
    let v1 = vp::CcWpViewport::new(viewporter.send_get_viewport(&s1).unwrap());
    v1.send_set_destination(10, 10);
    let f1 = fs::CcWpFractionalScaleV1::new(fractional.send_get_fractional_scale(&s1).unwrap());
    let c1 = ct::CcWpContentTypeV1::new(content.send_get_surface_content_type(&s1).unwrap());
    s1.send_commit();
    env.roundtrip(&client);
    let server1 = client.server_surface(&s1);
    let _tex1 = give_textures(&server1);
    if let Some(serial) = serials.borrow().last() {
        x1.send_ack_configure(*serial);
    }
    let b1 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    let _fb = pt::CcWpPresentationFeedback::new(presentation.send_feedback(&s1).unwrap());
    let _cb = wl::CcWlCallback::new(s1.send_frame().unwrap());
    s1.send_attach(Some(&b1), 0, 0);
    s1.send_damage(0, 0, 1, 1);
    s1.send_commit();
    env.roundtrip(&client);

    let s2 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let sub = wl::CcWlSubsurface::new(subcompositor.send_get_subsurface(&s2, &s1).unwrap());
    sub.send_set_position(3, 4);
    let b2 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    s2.send_attach(Some(&b2), 0, 0);
    s2.send_commit();
    s1.send_commit();
    env.roundtrip(&client);

    let pos = xdg::CcXdgPositioner::new(wm.send_create_positioner().unwrap());
    pos.send_set_size(10, 10);
    pos.send_set_anchor_rect(0, 0, 5, 5);
    let s3 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let x3 = xdg::CcXdgSurface::new(wm.send_get_xdg_surface(&s3).unwrap());
    let p3 = xdg::CcXdgPopup::new(x3.send_get_popup(Some(&x1), &pos).unwrap());
    p3.send_grab(&seat, 0);
    s3.send_commit();

    let s4 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let l4 = ls::CcZwlrLayerSurfaceV1::new(
        layers
            .send_get_layer_surface(&s4, None, ls::ZwlrLayerShellV1Layer::TOP, "review")
            .unwrap(),
    );
    l4.send_set_size(10, 10);
    s4.send_commit();

    let region = wl::CcWlRegion::new(compositor.send_create_region().unwrap());
    region.send_add(0, 0, 5, 5);
    s1.send_set_input_region(Some(&region));
    let _pointer = seat.send_get_pointer();
    let _keyboard = seat.send_get_keyboard();
    let _device = wl::CcWlDataDevice::new(ddm.send_get_data_device(&seat).unwrap());
    let source = wl::CcWlDataSource::new(ddm.send_create_data_source().unwrap());
    source.send_offer("text/plain");
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // The client goes away with every object alive.
    client.tc.server_client.destroy();
    dispatch_server(&env.display);

    assert_eq!(PROTO_COMPOSITOR.pin().surfaces_len(), 0);
    assert!(PROTO_XDG_SHELL.pin().surfaces().is_empty());
    assert!(PROTO_XDG_SHELL.pin().toplevels().is_empty());
    assert!(PROTO_XDG_SHELL.pin().popups().is_empty());
    assert!(PROTO_LAYER_SHELL.pin().layers().is_empty());
    assert!(PROTO_XDG_SHELL.pin().grabbed().is_empty());
    assert!(!PROTO_PRESENTATION.pin().has_pending_feedbacks());
    assert_eq!(PROTO_SEAT.pin().resource_counts(), (0, 0, 0, 0));
    assert_eq!(PROTO_DATA.pin().resource_counts(), (0, 0, 0, 0));
    assert_eq!(PROTO_SHM.pin().managers_len(), 0);
    drop((t1, v1, f1, c1, sub, p3, l4));
}

#[test]
fn objects_outliving_their_surface_parent_or_manager_stay_inert() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let subcompositor = wl::CcWlSubcompositor::new(client.bind(&wl::WL_SUBCOMPOSITOR_INTERFACE, 1));
    let wm = xdg::CcXdgWmBase::new(client.bind(&xdg::XDG_WM_BASE_INTERFACE, 7));
    let viewporter = vp::CcWpViewporter::new(client.bind(&vp::WP_VIEWPORTER_INTERFACE, 1));
    let fractional = fs::CcWpFractionalScaleManagerV1::new(
        client.bind(&fs::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE, 1),
    );
    let content = ct::CcWpContentTypeManagerV1::new(
        client.bind(&ct::WP_CONTENT_TYPE_MANAGER_V1_INTERFACE, 1),
    );
    let presentation = pt::CcWpPresentation::new(client.bind(&pt::WP_PRESENTATION_INTERFACE, 2));
    let pixels = sp::CcWpSinglePixelBufferManagerV1::new(
        client.bind(&sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
    );
    env.roundtrip(&client);

    // wl_surface first, its role objects and addons after it.
    let s1 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let x1 = xdg::CcXdgSurface::new(wm.send_get_xdg_surface(&s1).unwrap());
    let t1 = xdg::CcXdgToplevel::new(x1.send_get_toplevel().unwrap());
    let v1 = vp::CcWpViewport::new(viewporter.send_get_viewport(&s1).unwrap());
    let f1 = fs::CcWpFractionalScaleV1::new(fractional.send_get_fractional_scale(&s1).unwrap());
    let c1 = ct::CcWpContentTypeV1::new(content.send_get_surface_content_type(&s1).unwrap());
    let _fb = pt::CcWpPresentationFeedback::new(presentation.send_feedback(&s1).unwrap());
    let _cb = wl::CcWlCallback::new(s1.send_frame().unwrap());
    s1.send_commit();
    env.roundtrip(&client);
    s1.send_destroy();
    env.roundtrip(&client);
    f1.send_destroy();
    c1.send_destroy();
    v1.send_destroy();
    t1.send_destroy();
    x1.send_destroy();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // A parent surface before its subsurface; the child keeps committing.
    let parent = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let child = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let sub = wl::CcWlSubsurface::new(subcompositor.send_get_subsurface(&child, &parent).unwrap());
    let b = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    child.send_attach(Some(&b), 0, 0);
    child.send_commit();
    parent.send_commit();
    env.roundtrip(&client);
    parent.send_destroy();
    env.roundtrip(&client);
    child.send_commit();
    sub.send_set_desync();
    child.send_commit();
    sub.send_set_position(1, 1);
    child.send_commit();
    env.roundtrip(&client);
    sub.send_destroy();
    child.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // A buffer destroyed while current, then replaced.
    let s2 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let b1 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    s2.send_attach(Some(&b1), 0, 0);
    s2.send_commit();
    env.roundtrip(&client);
    b1.send_destroy();
    env.roundtrip(&client);
    let b2 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    s2.send_attach(Some(&b2), 0, 0);
    s2.send_commit();
    env.roundtrip(&client);
    // ... and one destroyed while pending.
    let b3 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    s2.send_attach(Some(&b3), 0, 0);
    b3.send_destroy();
    s2.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // xdg_wm_base before its surfaces.
    let s3 = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let x3 = xdg::CcXdgSurface::new(wm.send_get_xdg_surface(&s3).unwrap());
    let pos = xdg::CcXdgPositioner::new(wm.send_create_positioner().unwrap());
    pos.send_set_size(10, 10);
    pos.send_set_anchor_rect(0, 0, 5, 5);
    env.roundtrip(&client);
    wm.send_destroy();
    env.roundtrip(&client);
    let t3 = xdg::CcXdgToplevel::new(x3.send_get_toplevel().unwrap());
    t3.send_set_title("x");
    s3.send_commit();
    env.roundtrip(&client);
    x3.send_set_window_geometry(0, 0, 1, 1);
    s3.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    drop(pos);
}

#[test]
fn surface_destroyed_with_a_locked_queued_state_discards_its_feedback() {
    use hyperwm_compositor::protocols::types::surface_state::LockReason;

    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let pixels = sp::CcWpSinglePixelBufferManagerV1::new(
        client.bind(&sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
    );
    let presentation = pt::CcWpPresentation::new(client.bind(&pt::WP_PRESENTATION_INTERFACE, 2));
    env.roundtrip(&client);

    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    env.roundtrip(&client);
    let server = client.server_surface(&s);
    let w = server.downgrade();
    let _lock = server.events.state_commit.listen(move |state| {
        w.pin().state_queue.lock(state, LockReason::TIMER);
    });
    let discarded = Rc::new(Cell::new(0));
    let fb = pt::CcWpPresentationFeedback::new(presentation.send_feedback(&s).unwrap());
    let d = discarded.clone();
    fb.set_discarded(move |_| d.set(d.get() + 1));
    let b = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    let released = Rc::new(Cell::new(0));
    let r = released.clone();
    b.set_release(move |_| r.set(r.get() + 1));
    s.send_attach(Some(&b), 0, 0);
    s.send_commit();
    env.roundtrip(&client);
    assert!(!server.current.borrow().buffer.valid());
    drop(server);

    // The queued state dies with the surface: its feedback is discarded and
    // its buffer, never shown, is released.
    s.send_destroy();
    env.roundtrip(&client);
    env.pump(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    assert_eq!(discarded.get(), 1);
    assert_eq!(released.get(), 1);
}

/// Locks every queued state of `surface` with `reason` (as fifo or commit
/// timing would) while the returned listener lives.
fn lock_states(
    surface: &Sp<WlSurfaceResource>,
    reason: hyperwm_compositor::protocols::types::surface_state::LockReason,
    only_first: bool,
) -> (Rc<RefCell<Vec<SurfaceStateRef>>>, ListenerHandle) {
    let w = surface.downgrade();
    let states = Rc::new(RefCell::new(Vec::new()));
    let st = states.clone();
    let listener = surface
        .events
        .state_commit
        .listen(move |state: &SurfaceStateRef| {
            let first = st.borrow().is_empty();
            st.borrow_mut().push(state.clone());
            if only_first && !first {
                return;
            }
            w.pin().state_queue.lock(state, reason);
        });
    (states, listener)
}

/// The number of states still queued (their weak references are alive).
fn queued(states: &Rc<RefCell<Vec<SurfaceStateRef>>>) -> usize {
    states.borrow().iter().filter(|s| s.valid()).count()
}

#[test]
fn queue_merges_a_waiting_state_into_the_unlocked_front() {
    use hyperwm_compositor::protocols::types::surface_state::LockReason;
    use hyperwm_test_client::Fixed;
    use hyperwm_utils::math::{CBox, Vector2D};

    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let pixels = sp::CcWpSinglePixelBufferManagerV1::new(
        client.bind(&sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
    );
    let viewporter = vp::CcWpViewporter::new(client.bind(&vp::WP_VIEWPORTER_INTERFACE, 1));
    env.roundtrip(&client);

    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let viewport = vp::CcWpViewport::new(viewporter.send_get_viewport(&s).unwrap());
    env.roundtrip(&client);
    let server = client.server_surface(&s);
    let (states, _lock) = lock_states(&server, LockReason::TIMER, true);
    let commits = Rc::new(Cell::new(0));
    let c = commits.clone();
    let _commits = server.events.commit.listen(move |_| c.set(c.get() + 1));
    let done = Rc::new(RefCell::new(Vec::new()));

    // State 1: a buffer, scale 2, damage, a frame callback; locked.
    let b = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    s.send_attach(Some(&b), 0, 0);
    s.send_set_buffer_scale(2);
    s.send_damage_buffer(0, 0, 1, 1);
    let cb1 = wl::CcWlCallback::new(s.send_frame().unwrap());
    let d = done.clone();
    cb1.set_done(move |_, _| d.borrow_mut().push(1));
    s.send_commit();
    // State 2: no buffer; transform, viewport, damage, a frame callback.
    s.send_set_buffer_transform(wl::WlOutputTransform::_90);
    viewport.send_set_source(
        Fixed::from_f64(0.0),
        Fixed::from_f64(0.0),
        Fixed::from_f64(0.5),
        Fixed::from_f64(0.5),
    );
    viewport.send_set_destination(10, 10);
    s.send_damage(1, 1, 2, 2);
    let cb2 = wl::CcWlCallback::new(s.send_frame().unwrap());
    let d = done.clone();
    cb2.set_done(move |_, _| d.borrow_mut().push(2));
    s.send_commit();
    env.roundtrip(&client);

    assert_eq!(queued(&states), 2);
    assert_eq!(commits.get(), 0);
    assert!(!server.current.borrow().buffer.valid());

    // Unlocking the front merges the waiting state into it: one commit.
    server.state_queue.unlock_first(LockReason::TIMER);
    assert_eq!(queued(&states), 0);
    assert_eq!(commits.get(), 1);
    {
        let current = server.current.borrow();
        assert!(current.buffer.valid());
        assert_eq!(current.scale, 2);
        assert_eq!(current.transform, server::wayland::WlOutputTransform::_90);
        assert!(current.viewport.has_destination && current.viewport.has_source);
        assert_eq!(current.viewport.destination, Vector2D::new(10.0, 10.0));
        // update_from copies the merged size of state 1 (its viewport size was
        // computed when it was committed, without a viewport).
        assert_eq!(current.size, Vector2D::new(0.5, 0.5));
        assert_eq!(current.callbacks.len(), 2);
        // State 2 had no buffer, so its surface damage was cleared at commit
        // (pending.size = {}); the buffer damage of both states is merged.
        assert!(current.damage.empty());
        assert_eq!(
            current.buffer_damage.get_extents(),
            CBox::new(0.0, 0.0, 1.0, 1.0)
        );
    }
    server.frame(&hyperwm_compositor::helpers::time::time::steady_now());
    env.roundtrip(&client);
    assert_eq!(*done.borrow(), vec![1, 2]);
}

#[test]
fn null_attach_while_a_state_waits_clears_the_queue() {
    use hyperwm_compositor::protocols::types::surface_state::LockReason;

    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let pixels = sp::CcWpSinglePixelBufferManagerV1::new(
        client.bind(&sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
    );
    let presentation = pt::CcWpPresentation::new(client.bind(&pt::WP_PRESENTATION_INTERFACE, 2));
    env.roundtrip(&client);

    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    env.roundtrip(&client);
    let server = client.server_surface(&s);
    let (states, _lock) = lock_states(&server, LockReason::TIMER, true);
    let discarded = Rc::new(Cell::new(0));
    let fb = pt::CcWpPresentationFeedback::new(presentation.send_feedback(&s).unwrap());
    let d = discarded.clone();
    fb.set_discarded(move |_| d.set(d.get() + 1));
    let b = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 2, 3, 4).unwrap());
    let released = Rc::new(Cell::new(0));
    let r = released.clone();
    b.set_release(move |_| r.set(r.get() + 1));
    s.send_attach(Some(&b), 0, 0);
    s.send_commit();
    env.roundtrip(&client);
    assert_eq!(queued(&states), 1);

    s.send_attach(None, 0, 0);
    s.send_commit();
    env.roundtrip(&client);
    env.pump(&client);
    assert_eq!(queued(&states), 0);
    assert!(!server.current.borrow().buffer.valid());
    assert_eq!(discarded.get(), 1);
    assert_eq!(released.get(), 1);
}

#[test]
fn toplevel_configure_precedes_the_xdg_surface_configure() {
    use hyperwm_compositor::protocols::xdg_shell::XdgToplevelResource;
    use hyperwm_utils::math::Vector2D;

    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let wm = xdg::CcXdgWmBase::new(client.bind(&xdg::XDG_WM_BASE_INTERFACE, 7));
    env.roundtrip(&client);
    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let x = xdg::CcXdgSurface::new(wm.send_get_xdg_surface(&s).unwrap());
    let t = xdg::CcXdgToplevel::new(x.send_get_toplevel().unwrap());
    let order = Rc::new(RefCell::new(Vec::new()));
    let o = order.clone();
    t.set_configure(move |_, w, _, _| o.borrow_mut().push(format!("toplevel {w}")));
    let o = order.clone();
    x.set_configure(move |_, _| o.borrow_mut().push("surface".to_owned()));
    env.roundtrip(&client);
    let id = t.proxy().unwrap().id();
    let server =
        XdgToplevelResource::from_resource(&client.tc.server_client.get_object(id).unwrap());
    server.set_size(&Vector2D::new(300.0, 200.0));
    server.set_active(true);
    env.roundtrip(&client);
    assert_eq!(
        *order.borrow(),
        vec!["toplevel 300".to_owned(), "surface".to_owned()]
    );
}

// ---------------------------------------------------------------------------
// Explicit sync on the mock DRM device.
// ---------------------------------------------------------------------------

mod syncobj {
    use std::cell::Cell;
    use std::os::fd::{AsFd, AsRawFd, OwnedFd};
    use std::rc::Rc;
    use std::sync::Arc;

    use hyperwm_compositor::compositor::{Compositor, DrmInfo, G_COMPOSITOR};
    use hyperwm_compositor::event::event_bus::reset_bus;
    use hyperwm_compositor::managers::event_loop::event_loop_manager::{
        EventLoopManager, G_EVENT_LOOP_MANAGER,
    };
    use hyperwm_compositor::protocols::core::compositor::{
        PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
    };
    use hyperwm_compositor::protocols::drm_syncobj::{DrmSyncobjProtocol, PROTO_SYNC};
    use hyperwm_compositor::protocols::presentation_time::{
        PROTO_PRESENTATION, PresentationProtocol,
    };
    use hyperwm_compositor::protocols::single_pixel::{PROTO_SINGLE_PIXEL, SinglePixelProtocol};
    use hyperwm_drm::syncobj::{
        drm_syncobj_create, drm_syncobj_handle_to_fd, drm_syncobj_query,
        drm_syncobj_timeline_signal,
    };
    use hyperwm_drm_mock::{MockDrm, MockDrmConfig};
    use hyperwm_protocols as server;
    use hyperwm_test_client::client::{
        linux_drm_syncobj_v1 as so, single_pixel_buffer_v1 as sp, wayland as wl,
    };
    use hyperwm_test_client::harness::{TestClient, dispatch_server};
    use hyperwm_utils::memory::{Sp, make_unique, make_unique_cyclic};
    use hyperwm_wayland_server::Display;

    pub struct SyncEnv {
        pub display: Display,
        pub drm: Arc<MockDrm>,
        pub render: OwnedFd,
    }

    impl SyncEnv {
        pub fn new() -> SyncEnv {
            reset_bus();
            let drm = MockDrm::new(MockDrmConfig::single_output());
            let render = drm.open_render().expect("mock render node");
            let display = Display::create().expect("display");
            let comp = Compositor::new(true);
            comp.wl_display.set(Some(display.clone()));
            comp.wl_event_loop.set(Some(display.get_event_loop()));
            comp.drm_render_node.set(DrmInfo {
                fd: render.as_raw_fd(),
                syncobj_support: true,
            });
            comp.drm.set(DrmInfo {
                fd: -1,
                syncobj_support: false,
            });
            G_COMPOSITOR.set(make_unique(comp));
            G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
                &display,
                &display.get_event_loop(),
            ));
            PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
                WlCompositorProtocol::new(
                    this,
                    &server::wayland::WL_COMPOSITOR_INTERFACE,
                    6,
                    "WLCompositor",
                )
            }));
            PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
                PresentationProtocol::new(
                    this,
                    &server::presentation_time::WP_PRESENTATION_INTERFACE,
                    2,
                    "Presentation",
                )
            }));
            PROTO_SINGLE_PIXEL.set(make_unique_cyclic(|this| {
                SinglePixelProtocol::new(
                    this,
                    &server::single_pixel_buffer_v1::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
                    1,
                    "SinglePixel",
                )
            }));
            PROTO_SYNC.set(make_unique_cyclic(|this| {
                DrmSyncobjProtocol::new(
                    this,
                    &server::linux_drm_syncobj_v1::WP_LINUX_DRM_SYNCOBJ_MANAGER_V1_INTERFACE,
                    1,
                    "DRMSyncobj",
                )
            }));
            SyncEnv {
                display,
                drm,
                render,
            }
        }

        pub fn timeline(&self) -> (u32, OwnedFd) {
            let handle = drm_syncobj_create(self.render.as_fd(), 0).expect("syncobj create");
            let fd = drm_syncobj_handle_to_fd(self.render.as_fd(), handle).expect("syncobj export");
            (handle, fd)
        }

        pub fn signal(&self, handle: u32, point: u64) {
            drm_syncobj_timeline_signal(self.render.as_fd(), &[handle], &[point])
                .expect("timeline signal");
        }

        pub fn point_of(&self, handle: u32) -> u64 {
            drm_syncobj_query(self.render.as_fd(), &[handle]).expect("syncobj query")[0]
        }

        /// Dispatches the event loop until `done` or 50 rounds.
        pub fn settle(&self, tc: &TestClient, done: impl Fn() -> bool) {
            for _ in 0..50 {
                dispatch_server(&self.display);
                let _ = tc.conn.read_events();
                if done() {
                    return;
                }
            }
        }
    }

    impl Drop for SyncEnv {
        fn drop(&mut self) {
            self.display.destroy_clients();
            PROTO_SYNC.reset();
            PROTO_SINGLE_PIXEL.reset();
            PROTO_PRESENTATION.reset();
            PROTO_COMPOSITOR.reset();
            G_EVENT_LOOP_MANAGER.reset();
            G_COMPOSITOR.reset();
            self.display.destroy();
            reset_bus();
            let _ = &self.drm;
        }
    }

    #[test]
    fn a_ready_state_waits_for_the_acquire_point_of_the_state_before_it() {
        let env = SyncEnv::new();
        let tc = TestClient::connect(&env.display);
        let (registry, globals) = tc.globals(&env.display);
        let compositor = wl::CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &wl::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let manager = so::CcWpLinuxDrmSyncobjManagerV1::new(TestClient::bind(
            &registry,
            &globals,
            &so::WP_LINUX_DRM_SYNCOBJ_MANAGER_V1_INTERFACE,
            1,
        ));
        let pixels = sp::CcWpSinglePixelBufferManagerV1::new(TestClient::bind(
            &registry,
            &globals,
            &sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
            1,
        ));
        let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
        let syncobj = so::CcWpLinuxDrmSyncobjSurfaceV1::new(manager.send_get_surface(&s).unwrap());
        let (handle_a, fd_a) = env.timeline();
        let (handle_b, fd_b) = env.timeline();
        let timeline_a = so::CcWpLinuxDrmSyncobjTimelineV1::new(
            manager.send_import_timeline(fd_a.as_fd()).unwrap(),
        );
        let timeline_b = so::CcWpLinuxDrmSyncobjTimelineV1::new(
            manager.send_import_timeline(fd_b.as_fd()).unwrap(),
        );
        tc.roundtrip(&env.display);
        let id = s.proxy().unwrap().id();
        let server_surface =
            WlSurfaceResource::from_resource(&tc.server_client.get_object(id).unwrap());
        let commits = Rc::new(Cell::new(0));
        let c = commits.clone();
        let _l = server_surface
            .events
            .commit
            .listen(move |_| c.set(c.get() + 1));

        let b1 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(1, 0, 0, 1).unwrap());
        let b2 = wl::CcWlBuffer::new(pixels.send_create_u32_rgba_buffer(0, 1, 0, 1).unwrap());
        let released = Rc::new(Cell::new(0));
        let r = released.clone();
        b1.set_release(move |_| r.set(r.get() + 1));

        // State 1 waits for point 1 of A; state 2's point 1 of B is signaled.
        syncobj.send_set_acquire_point(&timeline_a, 0, 1);
        syncobj.send_set_release_point(&timeline_a, 0, 2);
        s.send_attach(Some(&b1), 0, 0);
        s.send_commit();
        tc.roundtrip(&env.display);
        env.signal(handle_b, 1);
        syncobj.send_set_acquire_point(&timeline_b, 0, 1);
        syncobj.send_set_release_point(&timeline_b, 0, 2);
        s.send_attach(Some(&b2), 0, 0);
        s.send_commit();
        tc.roundtrip(&env.display);
        env.settle(&tc, || false);
        assert!(tc.conn.protocol_error().is_none());
        // State 2 is ready but waits behind state 1.
        assert_eq!(commits.get(), 0);
        assert!(!server_surface.current.borrow().buffer.valid());

        // Point 1 of A: both states apply in one commit, ending on buffer 2.
        env.signal(handle_a, 1);
        env.settle(&tc, || commits.get() > 0);
        assert_eq!(commits.get(), 1);
        assert!(server_surface.current.borrow().buffer.valid());
        assert_eq!(server_surface.current.borrow().acquire.point(), 1);
        assert!(server_surface.current.borrow().acquire.valid());
        // Buffer 1 was replaced before use: released, with its release point.
        env.settle(&tc, || released.get() > 0);
        assert_eq!(released.get(), 1);
        assert_eq!(env.point_of(handle_a), 2);
        assert_eq!(env.point_of(handle_b), 1);
        let _ = Sp::<WlSurfaceResource>::null();
        drop((syncobj, timeline_a, timeline_b, b1, b2));
    }
}

// ---------------------------------------------------------------------------
// Requests newer than the bound version (the core checks each message's
// `since` against the resource, as libwayland does; the protocols rely on it).
// ---------------------------------------------------------------------------

/// `wl_display.error` with `invalid_method` on the display object.
fn expect_invalid_method(env: &Env, client: &Client) {
    let (object, code, message) = env.expect_error(client);
    assert_eq!(object, 1, "{message}");
    assert_eq!(
        code,
        u32::from(server::wayland::WlDisplayError::INVALID_METHOD),
        "{message}"
    );
}

#[test]
fn requests_newer_than_the_bound_version_are_rejected() {
    let env = Env::new();

    // xdg_popup.reposition is since 3.
    let client = env.connect();
    let compositor = client.compositor();
    let wm = xdg::CcXdgWmBase::new(client.bind(&xdg::XDG_WM_BASE_INTERFACE, 2));
    let pos = xdg::CcXdgPositioner::new(wm.send_create_positioner().unwrap());
    pos.send_set_size(10, 10);
    pos.send_set_anchor_rect(0, 0, 5, 5);
    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    let x = xdg::CcXdgSurface::new(wm.send_get_xdg_surface(&s).unwrap());
    let popup = xdg::CcXdgPopup::new(x.send_get_popup(None, &pos).unwrap());
    env.roundtrip(&client);
    popup.send_reposition(&pos, 7);
    expect_invalid_method(&env, &client);
    assert!(
        PROTO_XDG_SHELL
            .pin()
            .popups()
            .iter()
            .all(|p| p.last_reposition_token() == 0)
    );

    // zwlr_layer_surface_v1.set_layer is since 2, set_exclusive_edge since 5.
    for (version, request) in [(1u32, 0u8), (4, 1)] {
        let client = env.connect();
        let compositor = client.compositor();
        let layers =
            ls::CcZwlrLayerShellV1::new(client.bind(&ls::ZWLR_LAYER_SHELL_V1_INTERFACE, version));
        let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
        let layer = ls::CcZwlrLayerSurfaceV1::new(
            layers
                .send_get_layer_surface(&s, None, ls::ZwlrLayerShellV1Layer::TOP, "version")
                .unwrap(),
        );
        layer.send_set_anchor(ls::ZwlrLayerSurfaceV1Anchor::TOP);
        env.roundtrip(&client);
        if request == 0 {
            layer.send_set_layer(ls::ZwlrLayerShellV1Layer::OVERLAY);
        } else {
            layer.send_set_exclusive_edge(ls::ZwlrLayerSurfaceV1Anchor::TOP);
        }
        expect_invalid_method(&env, &client);
    }

    // wl_surface.offset is since 5 (wl_compositor 4 makes version 4 surfaces).
    let client = env.connect();
    let compositor = wl::CcWlCompositor::new(client.bind(&wl::WL_COMPOSITOR_INTERFACE, 4));
    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    env.roundtrip(&client);
    s.send_offset(1, 1);
    expect_invalid_method(&env, &client);
}

// ---------------------------------------------------------------------------
// Fixes.
// ---------------------------------------------------------------------------

/// The destroy listener of the touch resource's `send_down` lifts the
/// finger with `time_ms + 10`, `uint32_t` arithmetic that wraps (input times
/// in milliseconds wrap after 49.7 days); the `u32`s are added with
/// overflow checks, so a down near the wrap and a destroyed surface panicked.
#[test]
fn touch_up_of_a_destroyed_surface_wraps_the_time_as_uint32() {
    use hyperwm_compositor::devices::i_hid::HidCapabilityType;
    use hyperwm_utils::math::Vector2D;

    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = wl::CcWlSeat::new(client.bind(&wl::WL_SEAT_INTERFACE, 9));
    let touch = wl::CcWlTouch::new(seat.send_get_touch().unwrap());
    let ups = Rc::new(RefCell::new(Vec::new()));
    let u = ups.clone();
    touch.set_up(move |_, _, time, id| u.borrow_mut().push((time, id)));
    let s = wl::CcWlSurface::new(compositor.send_create_surface().unwrap());
    env.roundtrip(&client);
    PROTO_SEAT
        .pin()
        .update_capabilities(HidCapabilityType::Touch as u32);
    let server_touch = PROTO_SEAT.pin().touches_snapshot()[0].clone();

    server_touch.send_down(
        client.server_surface(&s),
        u32::MAX - 4,
        3,
        &Vector2D::new(1.0, 1.0),
    );
    s.send_destroy();
    env.roundtrip(&client);
    assert_eq!(*ups.borrow(), vec![(5, 3)]);
}
