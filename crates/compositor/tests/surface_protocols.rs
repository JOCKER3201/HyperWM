// HyperWM tests (unit surface-buffers) of the protocols in src/protocols:
// viewporter, fractional scale, presentation time, single pixel buffer and
// content type, and of src/protocols/types/{wl_buffer,content_type}. Requests,
// events and errors are checked against the protocol XMLs (viewporter.xml,
// fractional-scale-v1.xml, presentation-time.xml, single-pixel-buffer-v1.xml,
// content-type-v1.xml), with in-process clients over socketpairs.

// States are built field by field, as the protocols fill them.
#![allow(clippy::field_reassign_with_default)]

mod surface_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::{BUFFER_CAPABILITY_DATAPTR, BufferType};
use hyperwm_backend::output::output::{
    IOutput, OUTPUT_PRESENT_HW_CLOCK, OUTPUT_PRESENT_HW_COMPLETION, OutputBase,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::content_type::PROTO_CONTENT_TYPE;
use hyperwm_compositor::protocols::fractional_scale::PROTO_FRACTIONAL;
use hyperwm_compositor::protocols::presentation_time::{
    PROTO_PRESENTATION, QueuedPresentationData,
};
use hyperwm_compositor::protocols::types::buffer::{CompositorBufferReference, ICompositorBuffer};
use hyperwm_compositor::protocols::types::content_type::{
    self as n_content_type, ContentType as NContentType,
};
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_drm::uapi::{
    DRM_MODE_CONTENT_TYPE_CINEMA, DRM_MODE_CONTENT_TYPE_GAME, DRM_MODE_CONTENT_TYPE_GRAPHICS,
    DRM_MODE_CONTENT_TYPE_PHOTO,
};
use hyperwm_protocols as server;
use hyperwm_test_client::Fixed;
use hyperwm_test_client::client::{
    content_type_v1 as ct, fractional_scale_v1 as fs, presentation_time as pt,
    single_pixel_buffer_v1 as sp, viewporter as vp, wayland,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Sp, make_shared, make_unique};
use hyperwm_utils::upcast;
use rustix::time::Timespec;

use surface_support::{Client, Env, count_releases, create_surface};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn viewporter(client: &Client) -> Sp<vp::CcWpViewporter> {
    vp::CcWpViewporter::new(client.bind(&vp::WP_VIEWPORTER_INTERFACE, 1))
}

fn fractional(client: &Client) -> Sp<fs::CcWpFractionalScaleManagerV1> {
    fs::CcWpFractionalScaleManagerV1::new(
        client.bind(&fs::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE, 1),
    )
}

fn single_pixel(client: &Client) -> Sp<sp::CcWpSinglePixelBufferManagerV1> {
    sp::CcWpSinglePixelBufferManagerV1::new(
        client.bind(&sp::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
    )
}

fn content_type_manager(client: &Client) -> Sp<ct::CcWpContentTypeManagerV1> {
    ct::CcWpContentTypeManagerV1::new(client.bind(&ct::WP_CONTENT_TYPE_MANAGER_V1_INTERFACE, 1))
}

/// The server's buffer of a client wl_buffer.
fn server_buffer(client: &Client, buffer: &wayland::CcWlBuffer) -> Sp<dyn ICompositorBuffer> {
    let id = buffer.proxy().expect("buffer proxy").id();
    let resource = WlBufferResource::from_resource(&client.server_object(id));
    assert!(resource.valid(), "server wl_buffer");
    resource.buffer.get().lock()
}

/// A presentation feedback the client asked for, with its events recorded.
struct Feedback {
    proxy: Sp<pt::CcWpPresentationFeedback>,
    presented: Rc<RefCell<Vec<[u32; 7]>>>,
    discarded: Rc<Cell<u32>>,
    sync_outputs: Rc<Cell<u32>>,
}

fn feedback(presentation: &pt::CcWpPresentation, surface: &wayland::CcWlSurface) -> Feedback {
    let proxy =
        pt::CcWpPresentationFeedback::new(presentation.send_feedback(surface).expect("feedback"));
    let presented = Rc::new(RefCell::new(Vec::new()));
    let discarded = Rc::new(Cell::new(0));
    let sync_outputs = Rc::new(Cell::new(0));
    let p = presented.clone();
    proxy.set_presented(
        move |_, sec_hi, sec_lo, nsec, refresh, seq_hi, seq_lo, flags| {
            p.borrow_mut()
                .push([sec_hi, sec_lo, nsec, refresh, seq_hi, seq_lo, flags.0]);
        },
    );
    let d = discarded.clone();
    proxy.set_discarded(move |_| d.set(d.get() + 1));
    let s = sync_outputs.clone();
    proxy.set_sync_output(move |_, _| s.set(s.get() + 1));
    Feedback {
        proxy,
        presented,
        discarded,
        sync_outputs,
    }
}

/// An output for the monitor stub: only `vrr_capable` is read.
struct TestOutput {
    base: OutputBase,
}
impl hyperwm_utils::memory::Object for TestOutput {}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);
impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        false
    }
    fn test(&self) -> bool {
        false
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        Sp::null()
    }
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn pending_page_flip(&self) -> bool {
        false
    }
    fn pending_idle_frame(&self) -> bool {
        false
    }
}

fn monitor(name: &str, vrr_capable: bool) -> Sp<Monitor> {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
    });
    output.base.vrr_capable.set(vrr_capable);
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.name.set(name.to_string());
    monitor
}

/// Moves the surface's pending feedbacks into queued presentation data for
/// `monitor`, as `WlSurfaceResource::present_feedback` does after a frame.
fn queue_pending_feedbacks(
    surf: &hyperwm_compositor::protocols::core::compositor::WlSurfaceResource,
    monitor: &Sp<Monitor>,
) -> hyperwm_utils::memory::Wp<QueuedPresentationData> {
    let feedbacks = std::mem::take(&mut surf.pending.borrow_mut().presentation_feedbacks);
    let data = make_unique(QueuedPresentationData::new(surf.self_.lock(), feedbacks));
    data.attach_monitor(monitor.clone());
    data.presented();
    let weak = data.downgrade();
    PROTO_PRESENTATION.pin().queue_data(data);
    weak
}

fn timespec(sec: i64, nsec: i64) -> Timespec {
    Timespec {
        tv_sec: sec,
        tv_nsec: nsec,
    }
}

// ---------------------------------------------------------------------------
// wp_viewporter
// ---------------------------------------------------------------------------

#[test]
fn viewporter_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("wp_viewporter"), Some(1));
}

#[test]
fn viewporter_set_destination() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );

    viewport.send_set_destination(10, 20);
    env.roundtrip(&client);
    {
        let pending = surf.pending.borrow();
        assert!(pending.updated.viewport);
        assert!(pending.viewport.has_destination);
        assert_eq!(pending.viewport.destination, Vector2D::new(10.0, 20.0));
    }

    // -1, -1 unsets the destination
    viewport.send_set_destination(-1, -1);
    env.roundtrip(&client);
    assert!(!surf.pending.borrow().viewport.has_destination);
}

#[test]
fn viewporter_set_destination_bad_size() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    let id = viewport.proxy().unwrap().id();

    viewport.send_set_destination(0, 5);
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, server::viewporter::WpViewportError::BAD_SIZE.0);
    assert_eq!(message, "Size was <= 0");
}

#[test]
fn viewporter_set_destination_negative_is_bad_size() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );

    // only -1, -1 unsets; -1 with another value is an error
    viewport.send_set_destination(-1, 5);
    let (_, code, _) = env.expect_error(&client);
    assert_eq!(code, server::viewporter::WpViewportError::BAD_SIZE.0);
}

#[test]
fn viewporter_set_source() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );

    viewport.send_set_source(
        Fixed::from_f64(1.5),
        Fixed::from_f64(2.0),
        Fixed::from_f64(10.25),
        Fixed::from_f64(8.0),
    );
    env.roundtrip(&client);
    {
        let pending = surf.pending.borrow();
        assert!(pending.updated.viewport);
        assert!(pending.viewport.has_source);
        assert_eq!(pending.viewport.source, CBox::new(1.5, 2.0, 10.25, 8.0));
    }

    let m1 = Fixed::from_f64(-1.0);
    viewport.send_set_source(m1, m1, m1, m1);
    env.roundtrip(&client);
    assert!(!surf.pending.borrow().viewport.has_source);
}

#[test]
fn viewporter_set_source_negative_position() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    let id = viewport.proxy().unwrap().id();

    viewport.send_set_source(
        Fixed::from_f64(-2.0),
        Fixed::from_f64(0.0),
        Fixed::from_f64(1.0),
        Fixed::from_f64(1.0),
    );
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, server::viewporter::WpViewportError::BAD_SIZE.0);
    assert_eq!(message, "Pos was < 0");
}

#[test]
fn viewporter_destroy_resets_the_pending_viewport() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );

    viewport.send_set_destination(4, 4);
    viewport.send_set_source(
        Fixed::from_f64(0.0),
        Fixed::from_f64(0.0),
        Fixed::from_f64(1.0),
        Fixed::from_f64(1.0),
    );
    env.roundtrip(&client);
    assert!(surf.pending.borrow().viewport.has_destination);

    viewport.send_destroy();
    env.roundtrip(&client);
    let pending = surf.pending.borrow();
    assert!(!pending.viewport.has_destination);
    assert!(!pending.viewport.has_source);
}

#[test]
fn viewporter_surface_gone() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    let id = viewport.proxy().unwrap().id();

    drop(_surf);
    surface.send_destroy();
    env.roundtrip(&client);

    viewport.send_set_destination(5, 5);
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, server::viewporter::WpViewportError::NO_SURFACE.0);
    assert_eq!(message, "Surface is gone");
}

#[test]
fn viewporter_second_viewport_is_not_an_error() {
    // the compositor does not post viewport_exists
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let _a = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    let _b = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
}

/// Attaches a 1x1 single-pixel buffer to `surface`.
fn attach_single_pixel(client: &Client, surface: &wayland::CcWlSurface) -> Sp<wayland::CcWlBuffer> {
    let manager = single_pixel(client);
    let buffer = wayland::CcWlBuffer::new(
        manager
            .send_create_u32_rgba_buffer(u32::MAX, u32::MAX, u32::MAX, u32::MAX)
            .expect("create buffer"),
    );
    surface.send_attach(Some(&buffer), 0, 0);
    buffer
}

#[test]
fn viewporter_source_within_tolerance_is_clamped_at_commit() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    let _buffer = attach_single_pixel(&client, &surface);

    // the source ends half a pixel past the 1x1 buffer: within one wl_fixed
    // unit (256), so it is clamped to the buffer
    viewport.send_set_source(
        Fixed::from_f64(0.0),
        Fixed::from_f64(0.0),
        Fixed::from_f64(1.5),
        Fixed::from_f64(1.0),
    );
    surface.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    let current = surf.current.borrow();
    assert!(current.viewport.has_source);
    assert_eq!(current.viewport.source, CBox::new(0.0, 0.0, 1.0, 1.0));
}

#[test]
fn viewporter_source_outside_the_buffer_is_rejected() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let viewporter = viewporter(&client);
    let viewport = vp::CcWpViewport::new(
        viewporter
            .send_get_viewport(&surface)
            .expect("get_viewport"),
    );
    let id = viewport.proxy().unwrap().id();
    let _buffer = attach_single_pixel(&client, &surface);

    viewport.send_set_source(
        Fixed::from_f64(0.0),
        Fixed::from_f64(0.0),
        Fixed::from_f64(3.0),
        Fixed::from_f64(1.0),
    );
    surface.send_commit();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, server::viewporter::WpViewportError::BAD_VALUE.0);
    assert_eq!(message, "Box doesn't fit");
    // the rejected commit never reached the current state
    assert!(!surf.current.borrow().viewport.has_source);
}

// ---------------------------------------------------------------------------
// wp_fractional_scale_manager_v1
// ---------------------------------------------------------------------------

fn record_scales(addon: &fs::CcWpFractionalScaleV1) -> Rc<RefCell<Vec<u32>>> {
    let scales = Rc::new(RefCell::new(Vec::new()));
    let s = scales.clone();
    addon.set_preferred_scale(move |_, scale| s.borrow_mut().push(scale));
    scales
}

#[test]
fn fractional_scale_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("wp_fractional_scale_manager_v1"),
        Some(1)
    );
}

#[test]
fn fractional_scale_preferred_scale_events() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let manager = fractional(&client);
    let addon =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    let scales = record_scales(&addon);
    env.roundtrip(&client);
    // unmapped and no known scale: nothing is sent
    assert!(scales.borrow().is_empty());
    assert!(!PROTO_FRACTIONAL.pin().has_known_scale(surf.clone()));

    // the scale is sent in 120ths
    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 1.25);
    env.roundtrip(&client);
    assert_eq!(*scales.borrow(), vec![150]);
    assert!(PROTO_FRACTIONAL.pin().has_known_scale(surf.clone()));

    // the same scale again is not resent
    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 1.25);
    env.roundtrip(&client);
    assert_eq!(*scales.borrow(), vec![150]);

    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 2.0);
    PROTO_FRACTIONAL
        .pin()
        .send_scale(surf.clone(), 1.0 / 3.0 * 4.0);
    env.roundtrip(&client);
    // round(1.3333 * 120) = 160
    assert_eq!(*scales.borrow(), vec![150, 240, 160]);
}

#[test]
fn fractional_scale_known_scale_is_sent_on_creation() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 1.5);

    let manager = fractional(&client);
    let addon =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    let scales = record_scales(&addon);
    env.roundtrip(&client);
    assert_eq!(*scales.borrow(), vec![180]);
}

#[test]
fn fractional_scale_mapped_surface_gets_scale_one() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    surf.mapped.set(true);

    let manager = fractional(&client);
    let addon =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    let scales = record_scales(&addon);
    env.roundtrip(&client);
    assert_eq!(*scales.borrow(), vec![120]);
}

#[test]
fn fractional_scale_exists_error() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let manager = fractional(&client);
    let manager_id = manager.proxy().unwrap().id();
    let _a =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    env.roundtrip(&client);
    let _b =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, manager_id);
    assert_eq!(
        code,
        server::fractional_scale_v1::WpFractionalScaleManagerV1Error::FRACTIONAL_SCALE_EXISTS.0
    );
    assert_eq!(message, "Fractional scale already exists");
}

#[test]
fn fractional_scale_unmap_forgets_the_sent_scale() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let manager = fractional(&client);
    let addon =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    let scales = record_scales(&addon);
    env.roundtrip(&client);

    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 1.5);
    env.roundtrip(&client);
    surf.events.unmap.emit(());
    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 1.5);
    env.roundtrip(&client);
    assert_eq!(*scales.borrow(), vec![180, 180]);
}

#[test]
fn fractional_scale_destroy_allows_a_new_addon() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let manager = fractional(&client);
    let addon =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    env.roundtrip(&client);
    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 2.0);
    addon.send_destroy();
    env.roundtrip(&client);

    let again =
        fs::CcWpFractionalScaleV1::new(manager.send_get_fractional_scale(&surface).expect("addon"));
    let scales = record_scales(&again);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    // the known scale outlived the first addon
    assert_eq!(*scales.borrow(), vec![240]);

    // a destroyed manager keeps its addons working
    manager.send_destroy();
    env.roundtrip(&client);
    PROTO_FRACTIONAL.pin().send_scale(surf.clone(), 1.0);
    env.roundtrip(&client);
    assert_eq!(*scales.borrow(), vec![240, 120]);
}

// ---------------------------------------------------------------------------
// wp_presentation
// ---------------------------------------------------------------------------

fn presentation(
    client: &Client,
    version: u32,
) -> (Sp<pt::CcWpPresentation>, Rc<Cell<Option<u32>>>) {
    let presentation =
        pt::CcWpPresentation::new(client.bind(&pt::WP_PRESENTATION_INTERFACE, version));
    let clock = Rc::new(Cell::new(None));
    let c = clock.clone();
    presentation.set_clock_id(move |_, id| c.set(Some(id)));
    (presentation, clock)
}

#[test]
fn presentation_announces_the_monotonic_clock() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("wp_presentation"), Some(2));
    let (_presentation, clock) = presentation(&client, 2);
    env.roundtrip(&client);
    assert_eq!(clock.get(), Some(libc::CLOCK_MONOTONIC as u32));
}

#[test]
fn presentation_feedback_is_tied_to_the_pending_state() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    {
        let pending = surf.pending.borrow();
        assert!(pending.updated.presentation);
        assert_eq!(pending.presentation_feedbacks.len(), 1);
    }
    assert!(PROTO_PRESENTATION.pin().has_pending_feedbacks());

    let mut feedbacks = std::mem::take(&mut surf.pending.borrow_mut().presentation_feedbacks);
    PROTO_PRESENTATION.pin().discard_feedbacks(&mut feedbacks);
    assert!(feedbacks.is_empty());
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
    assert!(fb.presented.borrow().is_empty());
    // discarded feedbacks are done and dropped
    assert!(!PROTO_PRESENTATION.pin().has_pending_feedbacks());
}

#[test]
fn presentation_presented_event() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    let data = queue_pending_feedbacks(&surf, &mon);
    data.pin().set_presentation_type(true);

    PROTO_PRESENTATION.pin().on_presented(
        mon.clone(),
        &timespec(0x1_0000_0005, 7),
        16_666_666,
        0x2_0000_0003,
        OUTPUT_PRESENT_HW_CLOCK | OUTPUT_PRESENT_HW_COMPLETION,
        0,
        true,
    );
    env.roundtrip(&client);
    // tv_sec split in high and low 32 bits, seq likewise; flags vsync | hw_clock | hw_completion | zero_copy
    assert_eq!(
        *fb.presented.borrow(),
        vec![[1, 5, 7, 16_666_666, 2, 3, 1 | 2 | 4 | 8]]
    );
    assert_eq!(fb.discarded.get(), 0);
    // no wl_output is bound for the monitor
    assert_eq!(fb.sync_outputs.get(), 0);
    // the presented data left the queue and the feedback is done
    assert!(!data.valid());
    assert!(!PROTO_PRESENTATION.pin().has_pending_feedbacks());
    drop(fb.proxy);
}

#[test]
fn presentation_sync_output_for_bound_outputs() {
    use hyperwm_compositor::protocols::core::output::{WlOutputProtocol, proto_outputs};
    use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
    use hyperwm_utils::memory::make_shared_cyclic;

    let env = Env::new();
    let mon = monitor("TEST-1", false);
    let output = make_shared_cyclic(|this| {
        WlOutputProtocol::new(
            this,
            &server::wayland::WL_OUTPUT_INTERFACE,
            4,
            "wl_output",
            mon.clone(),
        )
    });
    output.self_.set(output.downgrade());
    assert!(output.get_global().is_some());
    proto_outputs(|o| o.insert("TEST-1".to_string(), output.clone()));

    let client = env.connect();
    let _wl_output = client.bind(&wayland::WL_OUTPUT_INTERFACE, 4);
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    queue_pending_feedbacks(&surf, &mon);
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(1, 2), 3, 4, 0, 0, true);
    env.roundtrip(&client);
    // one sync_output per wl_output the client bound
    assert_eq!(fb.sync_outputs.get(), 1);
    assert_eq!(*fb.presented.borrow(), vec![[0, 1, 2, 3, 0, 4, 1]]);

    let removed = proto_outputs(std::mem::take);
    drop(removed);
    drop(output);
}

#[test]
fn presentation_tearing_has_no_vsync_flag() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    let data = queue_pending_feedbacks(&surf, &mon);
    data.pin().set_commit_info(3, true, false);
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(9, 1), 100, 4, 0, 3, true);
    env.roundtrip(&client);
    assert_eq!(*fb.presented.borrow(), vec![[0, 9, 1, 100, 0, 4, 0]]);
}

#[test]
fn presentation_not_presented_is_discarded() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    queue_pending_feedbacks(&surf, &mon);
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(1, 0), 0, 0, 0, 0, false);
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
    assert!(fb.presented.borrow().is_empty());
}

#[test]
fn presentation_vrr_refresh_on_version_one() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation_v1, _) = presentation(&client, 1);
    let (presentation_v2, _) = presentation(&client, 2);
    let fb1 = feedback(&presentation_v1, &surface);
    let fb2 = feedback(&presentation_v2, &surface);
    env.roundtrip(&client);

    // version 1 reports a zero refresh for a variable refresh rate on a VRR-capable output
    let mon = monitor("TEST-1", true);
    let data = queue_pending_feedbacks(&surf, &mon);
    data.pin().set_commit_info(1, false, true);
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(2, 3), 8_000_000, 5, 0, 1, true);
    env.roundtrip(&client);
    assert_eq!(*fb1.presented.borrow(), vec![[0, 2, 3, 0, 0, 5, 1]]);
    assert_eq!(*fb2.presented.borrow(), vec![[0, 2, 3, 8_000_000, 0, 5, 1]]);
}

#[test]
fn presentation_queue_is_matched_by_monitor_and_commit() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    let other = monitor("TEST-2", false);
    let data = queue_pending_feedbacks(&surf, &mon);
    data.pin().set_commit_info(5, false, false);

    // another monitor: untouched
    PROTO_PRESENTATION
        .pin()
        .on_presented(other.clone(), &timespec(1, 0), 0, 0, 0, 5, true);
    // another commit: untouched
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(1, 0), 0, 0, 0, 4, true);
    env.roundtrip(&client);
    assert!(fb.presented.borrow().is_empty());
    assert_eq!(fb.discarded.get(), 0);
    assert!(data.valid());

    // discard_queued for that commit
    PROTO_PRESENTATION.pin().discard_queued(mon.clone(), 5);
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
    assert!(!data.valid());
}

#[test]
fn presentation_tag_queued_and_discard_untagged() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb_untagged = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    let untagged = queue_pending_feedbacks(&surf, &mon);

    let fb_tagged = feedback(&presentation, &surface);
    env.roundtrip(&client);
    let tagged = queue_pending_feedbacks(&surf, &mon);
    tagged.pin().set_commit_info(1, false, false);

    // tag_queued retags data that already has a commit id only
    PROTO_PRESENTATION
        .pin()
        .tag_queued(mon.clone(), 7, true, false);

    PROTO_PRESENTATION.pin().discard_untagged(mon.clone());
    env.roundtrip(&client);
    assert_eq!(fb_untagged.discarded.get(), 1);
    assert_eq!(fb_tagged.discarded.get(), 0);
    assert!(!untagged.valid());
    assert!(tagged.valid());

    // the old commit id no longer matches
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(1, 0), 0, 0, 0, 1, true);
    env.roundtrip(&client);
    assert!(fb_tagged.presented.borrow().is_empty());
    assert!(tagged.valid());

    // the new one does, with the tearing flag from tag_queued (no vsync)
    PROTO_PRESENTATION
        .pin()
        .on_presented(mon.clone(), &timespec(1, 0), 0, 0, 0, 7, true);
    env.roundtrip(&client);
    assert_eq!(*fb_tagged.presented.borrow(), vec![[0, 1, 0, 0, 0, 0, 0]]);
    assert!(!tagged.valid());
}

#[test]
fn presentation_monitor_removed_discards_its_queue() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    let data = queue_pending_feedbacks(&surf, &mon);
    bus().events.monitor.removed.emit(mon.clone());
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
    assert!(!data.valid());
}

#[test]
fn presentation_discard_feedbacks_for_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (other_surface, _other) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    let fb_other = feedback(&presentation, &other_surface);
    env.roundtrip(&client);

    let mon = monitor("TEST-1", false);
    let data = queue_pending_feedbacks(&surf, &mon);
    PROTO_PRESENTATION
        .pin()
        .discard_feedbacks_for_surface(surf.downgrade());
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
    assert_eq!(fb_other.discarded.get(), 0);
    assert!(!data.valid());
    // the other surface's feedback is still pending
    assert!(PROTO_PRESENTATION.pin().has_pending_feedbacks());
}

#[test]
fn presentation_feedbacks_of_a_replaced_buffer_are_discarded() {
    // update_from discards the feedbacks of the state a new buffer replaces
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mut current = hyperwm_compositor::protocols::types::surface_state::SurfaceState::default();
    current.presentation_feedbacks =
        std::mem::take(&mut surf.pending.borrow_mut().presentation_feedbacks);
    let mut reference =
        hyperwm_compositor::protocols::types::surface_state::SurfaceState::default();
    reference.updated.buffer = true;
    current.update_from(&mut reference);
    assert!(current.presentation_feedbacks.is_empty());
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
}

#[test]
fn presentation_queue_clear_discards_feedbacks() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let (presentation, _) = presentation(&client, 2);
    let fb = feedback(&presentation, &surface);
    env.roundtrip(&client);

    let mut state = hyperwm_compositor::protocols::types::surface_state::SurfaceState::default();
    state.presentation_feedbacks =
        std::mem::take(&mut surf.pending.borrow_mut().presentation_feedbacks);
    let r = surf.state_queue.enqueue(make_unique(Mut::new(state)));
    surf.state_queue.lock(
        &r,
        hyperwm_compositor::protocols::types::surface_state::LockReason::FENCE,
    );
    surf.state_queue.clear();
    env.roundtrip(&client);
    assert_eq!(fb.discarded.get(), 1);
}

// ---------------------------------------------------------------------------
// wp_single_pixel_buffer_manager_v1 and wl_buffer
// ---------------------------------------------------------------------------

#[test]
fn single_pixel_buffer_contents() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("wp_single_pixel_buffer_manager_v1"),
        Some(1)
    );
    let manager = single_pixel(&client);
    let buffer = wayland::CcWlBuffer::new(
        manager
            .send_create_u32_rgba_buffer(u32::MAX, 0, u32::MAX / 2, u32::MAX)
            .expect("create buffer"),
    );
    env.roundtrip(&client);

    let server = server_buffer(&client, &buffer);
    assert!(server.good());
    assert!(server.is_synchronous());
    assert_eq!(server.type_(), BufferType::Shm);
    assert_eq!(server.caps(), BUFFER_CAPABILITY_DATAPTR);
    assert!(!server.dmabuf().success);
    assert_eq!(server.buffer_base().size.get(), Vector2D::new(1.0, 1.0));
    // alpha 1: opaque
    assert!(server.compositor_buffer_base().opaque.get());
    // no renderer: no texture
    assert!(!server.compositor_buffer_base().texture.valid());

    let (ptr, format, size) = server.begin_data_ptr(0);
    assert_eq!(format, DRM_FORMAT_ARGB8888);
    assert_eq!(size, 4);
    // get_as_hex: a, r, g, b bytes; blue is 0.5 * 255 truncated
    let pixel = unsafe { std::ptr::read_unaligned(ptr.cast::<u32>()) };
    assert_eq!(pixel, 0xFFFF_007F);
    server.end_data_ptr();
}

#[test]
fn single_pixel_buffer_with_alpha_is_not_opaque() {
    let env = Env::new();
    let client = env.connect();
    let manager = single_pixel(&client);
    let buffer = wayland::CcWlBuffer::new(
        manager
            .send_create_u32_rgba_buffer(0, 0, 0, 0)
            .expect("create buffer"),
    );
    env.roundtrip(&client);
    let server = server_buffer(&client, &buffer);
    assert!(!server.compositor_buffer_base().opaque.get());
    let (ptr, _, _) = server.begin_data_ptr(0);
    let pixel = unsafe { std::ptr::read_unaligned(ptr.cast::<u32>()) };
    assert_eq!(pixel, 0);
}

#[test]
fn wl_buffer_release_on_last_unlock() {
    let env = Env::new();
    let client = env.connect();
    let manager = single_pixel(&client);
    let buffer = wayland::CcWlBuffer::new(
        manager
            .send_create_u32_rgba_buffer(1, 2, 3, 4)
            .expect("create buffer"),
    );
    let releases = count_releases(&buffer);
    env.roundtrip(&client);

    let server = server_buffer(&client, &buffer);
    let a = CompositorBufferReference::new(server.clone());
    let b = a.clone();
    drop(a);
    env.roundtrip(&client);
    assert_eq!(releases.get(), 0);

    drop(b);
    env.roundtrip(&client);
    assert_eq!(releases.get(), 1);

    // drop() does not release
    let mut c = CompositorBufferReference::new(server.clone());
    c.drop_();
    env.roundtrip(&client);
    assert_eq!(releases.get(), 1);
}

#[test]
fn wl_buffer_destroy_destroys_the_buffer() {
    let env = Env::new();
    let client = env.connect();
    let manager = single_pixel(&client);
    let buffer = wayland::CcWlBuffer::new(
        manager
            .send_create_u32_rgba_buffer(1, 2, 3, 4)
            .expect("create buffer"),
    );
    let id = buffer.proxy().unwrap().id();
    env.roundtrip(&client);
    let server = server_buffer(&client, &buffer).downgrade();
    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _listener = server
        .pin()
        .buffer_base()
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));

    buffer.send_destroy();
    env.roundtrip(&client);
    // wl_buffer.destroy emits the buffer's destroy event, and the protocol drops it
    assert_eq!(destroyed.get(), 1);
    assert!(!server.valid());
    assert!(client.tc.server_client.get_object(id).is_none());
}

#[test]
fn wl_buffer_attached_and_committed() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let buffer = attach_single_pixel(&client, &surface);
    surface.send_commit();
    env.roundtrip(&client);

    let server = server_buffer(&client, &buffer);
    let current = surf.current.borrow();
    assert!(current.buffer.is(&server));
    assert_eq!(current.buffer_size, Vector2D::new(1.0, 1.0));
}

#[test]
fn wl_buffer_from_resource_of_a_foreign_object_is_null() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let id = surface.proxy().unwrap().id();
    assert!(!WlBufferResource::from_resource(&client.server_object(id)).valid());
}

// ---------------------------------------------------------------------------
// wp_content_type_manager_v1 and NContentType
// ---------------------------------------------------------------------------

#[test]
fn content_type_set_values() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("wp_content_type_manager_v1"), Some(1));
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let manager = content_type_manager(&client);
    let content_type = ct::CcWpContentTypeV1::new(
        manager
            .send_get_surface_content_type(&surface)
            .expect("content type"),
    );
    env.roundtrip(&client);

    let server = surf.content_type.lock();
    assert!(server.valid());
    assert!(server.good());
    assert_eq!(server.client(), Some(client.tc.server_client.clone()));
    assert_eq!(server.value.get(), NContentType::None);

    for (wire, expected) in [
        (ct::WpContentTypeV1Type::GAME, NContentType::Game),
        (ct::WpContentTypeV1Type::VIDEO, NContentType::Video),
        (ct::WpContentTypeV1Type::PHOTO, NContentType::Photo),
        (ct::WpContentTypeV1Type::NONE, NContentType::None),
        (ct::WpContentTypeV1Type(9), NContentType::None),
    ] {
        content_type.send_set_content_type(wire);
        env.roundtrip(&client);
        assert_eq!(server.value.get(), expected);
    }
}

#[test]
fn content_type_already_constructed() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, _surf) = create_surface(&env, &client, &compositor);
    let manager = content_type_manager(&client);
    let manager_id = manager.proxy().unwrap().id();
    let _a = ct::CcWpContentTypeV1::new(
        manager
            .send_get_surface_content_type(&surface)
            .expect("content type"),
    );
    env.roundtrip(&client);
    let _b = ct::CcWpContentTypeV1::new(
        manager
            .send_get_surface_content_type(&surface)
            .expect("content type"),
    );
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, manager_id);
    assert_eq!(
        code,
        server::content_type_v1::WpContentTypeManagerV1Error::ALREADY_CONSTRUCTED.0
    );
    assert_eq!(message, "CT manager already exists");
}

#[test]
fn content_type_destroy_frees_the_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);
    let manager = content_type_manager(&client);
    let content_type = ct::CcWpContentTypeV1::new(
        manager
            .send_get_surface_content_type(&surface)
            .expect("content type"),
    );
    env.roundtrip(&client);
    assert!(surf.content_type.valid());

    content_type.send_destroy();
    env.roundtrip(&client);
    assert!(!surf.content_type.valid());

    let _again = ct::CcWpContentTypeV1::new(
        manager
            .send_get_surface_content_type(&surface)
            .expect("content type"),
    );
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    assert!(surf.content_type.valid());
}

#[test]
fn content_type_get_content_type() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (surface, surf) = create_surface(&env, &client, &compositor);

    // without a client object: an internal one, not attached to the surface
    let internal = PROTO_CONTENT_TYPE.pin().get_content_type(surf.downgrade());
    assert!(internal.valid());
    assert!(!internal.good());
    assert_eq!(internal.client(), None);
    assert_eq!(internal.value.get(), NContentType::None);
    assert!(!surf.content_type.valid());

    // it lives until the surface is destroyed
    let weak_internal = internal.downgrade();
    drop(internal);
    assert!(weak_internal.valid());

    // with a client object: that one
    let manager = content_type_manager(&client);
    let _content_type = ct::CcWpContentTypeV1::new(
        manager
            .send_get_surface_content_type(&surface)
            .expect("content type"),
    );
    env.roundtrip(&client);
    let attached = PROTO_CONTENT_TYPE.pin().get_content_type(surf.downgrade());
    assert!(attached == surf.content_type.lock());

    drop(attached);
    drop(surf);
    surface.send_destroy();
    env.roundtrip(&client);
    assert!(!weak_internal.valid());
}

#[test]
fn content_type_from_string() {
    assert_eq!(n_content_type::from_string("none"), NContentType::None);
    assert_eq!(n_content_type::from_string("photo"), NContentType::Photo);
    assert_eq!(n_content_type::from_string("video"), NContentType::Video);
    assert_eq!(n_content_type::from_string("game"), NContentType::Game);
    assert_eq!(n_content_type::from_string("0"), NContentType::None);
    assert_eq!(n_content_type::from_string("1"), NContentType::Photo);
    assert_eq!(n_content_type::from_string("2"), NContentType::Video);
    assert_eq!(n_content_type::from_string("3"), NContentType::Game);
    // out of range numbers and unknown names fall back to none
    assert_eq!(n_content_type::from_string("4"), NContentType::None);
    assert_eq!(n_content_type::from_string("-1"), NContentType::None);
    assert_eq!(
        n_content_type::from_string("99999999999"),
        NContentType::None
    );
    assert_eq!(n_content_type::from_string("Game"), NContentType::None);
    assert_eq!(n_content_type::from_string(""), NContentType::None);
}

#[test]
fn content_type_to_string_from_wp_and_to_drm() {
    assert_eq!(n_content_type::to_string(NContentType::None), "none");
    assert_eq!(n_content_type::to_string(NContentType::Photo), "photo");
    assert_eq!(n_content_type::to_string(NContentType::Video), "video");
    assert_eq!(n_content_type::to_string(NContentType::Game), "game");

    use server::content_type_v1::WpContentTypeV1Type as Wp;
    assert_eq!(n_content_type::from_wp(Wp::NONE), NContentType::None);
    assert_eq!(n_content_type::from_wp(Wp::PHOTO), NContentType::Photo);
    assert_eq!(n_content_type::from_wp(Wp::VIDEO), NContentType::Video);
    assert_eq!(n_content_type::from_wp(Wp::GAME), NContentType::Game);
    assert_eq!(n_content_type::from_wp(Wp(4)), NContentType::None);

    assert_eq!(
        u32::from(n_content_type::to_drm(NContentType::None)),
        DRM_MODE_CONTENT_TYPE_GRAPHICS
    );
    assert_eq!(
        u32::from(n_content_type::to_drm(NContentType::Photo)),
        DRM_MODE_CONTENT_TYPE_PHOTO
    );
    assert_eq!(
        u32::from(n_content_type::to_drm(NContentType::Video)),
        DRM_MODE_CONTENT_TYPE_CINEMA
    );
    assert_eq!(
        u32::from(n_content_type::to_drm(NContentType::Game)),
        DRM_MODE_CONTENT_TYPE_GAME
    );
    assert_eq!(NContentType::default(), NContentType::None);
}
