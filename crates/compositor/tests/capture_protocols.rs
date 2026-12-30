// HyperWM's tests of the screencopy, toplevel export, image capture source
// and image copy capture protocols with the screen sharing
// manager behind them: in-process clients on hyperwm-test-client's generated bindings
// over socketpairs, shm buffers in memfds, and the capture fixture's lenient
// renderer (tests/capture_support), which runs the real render lifecycle and
// element dispatch without a GPU and records clears, textures, rectangles
// and read-backs. Expected values come from the protocol XMLs and
// docs/KIOSK.md; nothing touches the user's session.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.

mod capture_support;
mod window_support;

use std::cell::RefCell;
use std::io::Write as _;
use std::io::{ErrorKind, Read as _};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use capture_support::FrameEnv;
use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::ipc::s2::s2::{Socket2, sock};
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_compositor::managers::screenshare::screenshare_manager::{ScreenshareType, mgr};
use hyperwm_compositor::protocols::core::output::WlOutputProtocol;
use hyperwm_compositor::protocols::core::shm::{PROTO_SHM, WlShmProtocol};
use hyperwm_compositor::protocols::image_capture_source::{
    ImageCaptureSourceProtocol, PROTO_IMAGE_CAPTURE_SOURCE,
};
use hyperwm_compositor::protocols::image_copy_capture::{
    ImageCopyCaptureProtocol, PROTO_IMAGE_COPY_CAPTURE,
};
use hyperwm_compositor::protocols::screencopy::{PROTO_SCREENCOPY, ScreencopyProtocol};
use hyperwm_compositor::protocols::toplevel_export::{
    PROTO_TOPLEVEL_EXPORT, ToplevelExportProtocol,
};
use hyperwm_compositor::render::renderer::G_RENDERER;
use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_protocols as server;
use hyperwm_test_client::client::ext_image_capture_source_v1::{
    CcExtImageCaptureSourceV1, CcExtOutputImageCaptureSourceManagerV1,
    EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::ext_image_copy_capture_v1::{
    CcExtImageCopyCaptureFrameV1, CcExtImageCopyCaptureManagerV1, CcExtImageCopyCaptureSessionV1,
    EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE, ExtImageCopyCaptureFrameV1FailureReason,
    ExtImageCopyCaptureManagerV1Options,
};
use hyperwm_test_client::client::hyperwm_toplevel_export_v1::{
    CcHyperwmToplevelExportFrameV1, CcHyperwmToplevelExportManagerV1,
    HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{
    self as cw, CcWlBuffer, CcWlOutput, CcWlRegistry, CcWlShm, CcWlShmPool,
};
use hyperwm_test_client::client::wlr_screencopy_unstable_v1::{
    CcZwlrScreencopyFrameV1, CcZwlrScreencopyManagerV1, ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, make_shared_cyclic, make_unique, make_unique_cyclic};

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

/// What a frame's events told the client, in order.
#[derive(Clone, Debug, PartialEq)]
enum Ev {
    Buffer(u32, u32, u32, u32),
    LinuxDmabuf(u32, u32, u32),
    BufferDone,
    Flags(u32),
    Damage(i64, i64, i64, i64),
    Ready,
    Failed(u32),
    Transform(u32),
    PresentationTime,
    ShmFormat(u32),
    DmabufFormat(u32),
    DmabufDevice,
    BufferSize(u32, u32),
    Done,
    Stopped,
}

type Log = Rc<RefCell<Vec<Ev>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

/// The capture fixture (lenient renderer, the monitor in the monitor state)
/// with wl_shm, the monitor's wl_output and the four capture protocols, and
/// a client on the generated bindings.
struct ProtoEnv {
    client: TestClient,
    registry: Sp<CcWlRegistry>,
    globals: Vec<(u32, String, u32)>,
    /// The monitor's wl_output global (kept for the test).
    _output: Sp<WlOutputProtocol>,
    frame: FrameEnv,
}

impl std::ops::Deref for ProtoEnv {
    type Target = FrameEnv;
    fn deref(&self) -> &FrameEnv {
        &self.frame
    }
}

impl ProtoEnv {
    fn new() -> ProtoEnv {
        Self::with_options(&[])
    }

    fn with_options(extra: &[(&'static str, ConfigData)]) -> ProtoEnv {
        let frame = FrameEnv::lenient(extra);
        PROTO_SHM.set(make_unique_cyclic(|this| {
            WlShmProtocol::new(this, &server::wayland::WL_SHM_INTERFACE, 2, "WLSHM")
        }));
        let output = make_shared_cyclic(|this| {
            WlOutputProtocol::new(
                this,
                &server::wayland::WL_OUTPUT_INTERFACE,
                4,
                "wl_output",
                frame.monitor.clone(),
            )
        });
        output.self_.set(output.downgrade());
        PROTO_SCREENCOPY.set(make_unique_cyclic(|this| {
            ScreencopyProtocol::new(
                this,
                &server::wlr_screencopy_unstable_v1::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
                3,
                "Screencopy",
            )
        }));
        PROTO_TOPLEVEL_EXPORT.set(make_unique_cyclic(|this| {
            ToplevelExportProtocol::new(
                this,
                &server::hyperwm_toplevel_export_v1::HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE,
                2,
                "ToplevelExport",
            )
        }));
        PROTO_IMAGE_CAPTURE_SOURCE.set(make_unique(ImageCaptureSourceProtocol::new()));
        PROTO_IMAGE_COPY_CAPTURE.set(make_unique_cyclic(|this| {
            ImageCopyCaptureProtocol::new(
                this,
                &server::ext_image_copy_capture_v1::EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE,
                1,
                "ImageCopyCapture",
            )
        }));

        let client = TestClient::connect(&frame.display);
        let (registry, globals) = client.globals(&frame.display);
        ProtoEnv {
            client,
            registry,
            globals,
            _output: output,
            frame,
        }
    }

    fn roundtrip(&self) {
        self.client.roundtrip(&self.frame.display);
    }

    /// Pumps both ends a few times without a round trip.
    fn pump(&self) {
        for _ in 0..4 {
            dispatch_server(&self.frame.display);
            let _ = self.client.conn.read_events();
        }
    }

    /// Pumps until the client got a protocol error: (object id, code).
    fn expect_error(&self) -> (u32, u32) {
        for _ in 0..100 {
            dispatch_server(&self.frame.display);
            let _ = self.client.conn.read_events();
            if let Some((id, code, _)) = self.client.conn.protocol_error() {
                return (id, code);
            }
        }
        panic!("no protocol error");
    }

    fn bind(
        &self,
        interface: &'static hyperwm_test_client::Interface,
        version: u32,
    ) -> hyperwm_test_client::Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    fn output(&self) -> Sp<CcWlOutput> {
        let output = CcWlOutput::new(self.bind(&cw::WL_OUTPUT_INTERFACE, 4));
        self.roundtrip();
        output
    }

    fn shm(&self) -> Sp<CcWlShm> {
        let shm = CcWlShm::new(self.bind(&cw::WL_SHM_INTERFACE, 2));
        self.roundtrip();
        shm
    }

    /// A pool and a `width`x`height` buffer of `format` (wl_shm code) with
    /// `stride`.
    fn shm_buffer(
        &self,
        width: i32,
        height: i32,
        stride: i32,
        format: u32,
    ) -> (Sp<CcWlShmPool>, Sp<CcWlBuffer>) {
        let shm = self.shm();
        let size = (stride * height).max(4) as usize;
        let fd = memfd(size);
        let pool = CcWlShmPool::new(
            shm.send_create_pool(fd.as_fd(), size as i32)
                .expect("create_pool"),
        );
        let buffer = CcWlBuffer::new(
            pool.send_create_buffer(0, width, height, stride, cw::WlShmFormat(format))
                .expect("create_buffer"),
        );
        self.roundtrip();
        (pool, buffer)
    }

    /// The next composed commit of the monitor (the mirror framebuffer
    /// prepared).
    fn commit(&self) {
        mgr().pin().on_output_commit(&self.frame.monitor, true);
        self.roundtrip();
    }

    /// The monitor's mirror framebuffer, so monitor captures have a source
    /// texture (the normal render fills it).
    fn prepare_mirror(&self) {
        let resources = self.frame.monitor.resources();
        let _ = resources.pin().mirror_fb();
    }

    fn screencopy(&self) -> Sp<CcZwlrScreencopyManagerV1> {
        CcZwlrScreencopyManagerV1::new(self.bind(&ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE, 3))
    }

    fn screencopy_frame(
        &self,
        proxy: hyperwm_test_client::Proxy,
        events: &Log,
    ) -> Sp<CcZwlrScreencopyFrameV1> {
        let frame = CcZwlrScreencopyFrameV1::new(proxy);
        let e = events.clone();
        frame.set_buffer(move |_, f, w, h, s| e.borrow_mut().push(Ev::Buffer(f.0, w, h, s)));
        let e = events.clone();
        frame.set_linux_dmabuf(move |_, f, w, h| e.borrow_mut().push(Ev::LinuxDmabuf(f, w, h)));
        let e = events.clone();
        frame.set_buffer_done(move |_| e.borrow_mut().push(Ev::BufferDone));
        let e = events.clone();
        frame.set_flags(move |_, f| e.borrow_mut().push(Ev::Flags(f.0)));
        let e = events.clone();
        frame.set_damage(move |_, x, y, w, h| {
            e.borrow_mut()
                .push(Ev::Damage(x as i64, y as i64, w as i64, h as i64))
        });
        let e = events.clone();
        frame.set_ready(move |_, _, _, _| e.borrow_mut().push(Ev::Ready));
        let e = events.clone();
        frame.set_failed(move |_| e.borrow_mut().push(Ev::Failed(0)));
        frame
    }

    fn export_frame(
        &self,
        proxy: hyperwm_test_client::Proxy,
        events: &Log,
    ) -> Sp<CcHyperwmToplevelExportFrameV1> {
        let frame = CcHyperwmToplevelExportFrameV1::new(proxy);
        let e = events.clone();
        frame.set_buffer(move |_, f, w, h, s| e.borrow_mut().push(Ev::Buffer(f.0, w, h, s)));
        let e = events.clone();
        frame.set_linux_dmabuf(move |_, f, w, h| e.borrow_mut().push(Ev::LinuxDmabuf(f, w, h)));
        let e = events.clone();
        frame.set_buffer_done(move |_| e.borrow_mut().push(Ev::BufferDone));
        let e = events.clone();
        frame.set_flags(move |_, f| e.borrow_mut().push(Ev::Flags(f.0)));
        let e = events.clone();
        frame.set_damage(move |_, x, y, w, h| {
            e.borrow_mut()
                .push(Ev::Damage(x as i64, y as i64, w as i64, h as i64))
        });
        let e = events.clone();
        frame.set_ready(move |_, _, _, _| e.borrow_mut().push(Ev::Ready));
        let e = events.clone();
        frame.set_failed(move |_| e.borrow_mut().push(Ev::Failed(0)));
        frame
    }

    /// An ext-image-copy-capture session on an output source.
    fn output_session(
        &self,
        options: u32,
        events: &Log,
    ) -> (
        Sp<CcExtImageCaptureSourceV1>,
        Sp<CcExtImageCopyCaptureSessionV1>,
    ) {
        let output = self.output();
        let sources = CcExtOutputImageCaptureSourceManagerV1::new(
            self.bind(&EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE, 1),
        );
        let source = CcExtImageCaptureSourceV1::new(
            sources.send_create_source(&output).expect("create_source"),
        );
        let manager = CcExtImageCopyCaptureManagerV1::new(
            self.bind(&EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE, 1),
        );
        let session = CcExtImageCopyCaptureSessionV1::new(
            manager
                .send_create_session(&source, ExtImageCopyCaptureManagerV1Options(options))
                .expect("create_session"),
        );
        let e = events.clone();
        session.set_shm_format(move |_, f| e.borrow_mut().push(Ev::ShmFormat(f.0)));
        let e = events.clone();
        session.set_dmabuf_format(move |_, f, _| e.borrow_mut().push(Ev::DmabufFormat(f)));
        let e = events.clone();
        session.set_dmabuf_device(move |_, _| e.borrow_mut().push(Ev::DmabufDevice));
        let e = events.clone();
        session.set_buffer_size(move |_, w, h| e.borrow_mut().push(Ev::BufferSize(w, h)));
        let e = events.clone();
        session.set_done(move |_| e.borrow_mut().push(Ev::Done));
        let e = events.clone();
        session.set_stopped(move |_| e.borrow_mut().push(Ev::Stopped));
        self.roundtrip();
        std::mem::forget(manager);
        std::mem::forget(sources);
        (source, session)
    }

    fn icc_frame(
        &self,
        session: &CcExtImageCopyCaptureSessionV1,
        events: &Log,
    ) -> Sp<CcExtImageCopyCaptureFrameV1> {
        let frame =
            CcExtImageCopyCaptureFrameV1::new(session.send_create_frame().expect("create_frame"));
        let e = events.clone();
        frame.set_transform(move |_, t| e.borrow_mut().push(Ev::Transform(t.0)));
        let e = events.clone();
        frame.set_damage(move |_, x, y, w, h| {
            e.borrow_mut()
                .push(Ev::Damage(x as i64, y as i64, w as i64, h as i64))
        });
        let e = events.clone();
        frame.set_presentation_time(move |_, _, _, _| e.borrow_mut().push(Ev::PresentationTime));
        let e = events.clone();
        frame.set_ready(move |_| e.borrow_mut().push(Ev::Ready));
        let e = events.clone();
        frame.set_failed(move |_, r| e.borrow_mut().push(Ev::Failed(r.0)));
        frame
    }

    /// A mapped window of the fixture's workspace, 100x80 logical at
    /// (10, 20).
    fn window(&self) -> WindowSp {
        use hyperwm_compositor::desktop::state::focus_state::focus_state;
        let previous = self
            .frame
            .monitor
            .active_workspace
            .replace(self.frame.workspace.clone());
        focus_state().raw_monitor_focus(self.frame.monitor.clone());
        let surface = self.frame.surface(v(100.0, 80.0));
        let window = window_support::window_with(|b| *b.surface.borrow_mut() = surface);
        window_support::map(&window);
        self.frame.monitor.active_workspace.set(previous);
        window
            .geometric
            .real_position
            .pin()
            .set_value_and_warp(v(10.0, 20.0));
        window
            .geometric
            .real_size
            .pin()
            .set_value_and_warp(v(100.0, 80.0));
        assert!(window.mapped());
        window
    }
}

impl Drop for ProtoEnv {
    fn drop(&mut self) {
        self.frame.env.display.destroy_clients();
        PROTO_IMAGE_COPY_CAPTURE.reset();
        PROTO_IMAGE_CAPTURE_SOURCE.reset();
        PROTO_TOPLEVEL_EXPORT.reset();
        PROTO_SCREENCOPY.reset();
        PROTO_SHM.reset();
    }
}

fn memfd(size: usize) -> OwnedFd {
    let fd = rustix::fs::memfd_create("hyperwm-capture-test", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    let mut file = std::fs::File::from(fd);
    file.write_all(&vec![0x7f; size]).expect("fill memfd");
    OwnedFd::from(file)
}

/// The screen sharing state changes the event bus carried (active, type,
/// name).
type Shares = Rc<RefCell<Vec<(bool, u8, String)>>>;

fn share_events() -> (Shares, hyperwm_utils::signal::ListenerHandle) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    let listener = bus()
        .events
        .screenshare
        .state
        .listen(move |state: &(bool, u8, String)| e.borrow_mut().push(state.clone()));
    (events, listener)
}

// ---------------------------------------------------------------------------
// wlr-screencopy
// ---------------------------------------------------------------------------

const ARGB: u32 = 0; // wl_shm.format argb8888
const XRGB: u32 = 1; // wl_shm.format xrgb8888

#[test]
fn screencopy_announces_the_alpha_format_and_copies_into_shm_at_the_next_commit() {
    let p = ProtoEnv::new();
    p.prepare_mirror();
    let (shares, _listener) = share_events();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();

    // the output's XRGB8888 gives {ARGB8888, XRGB8888}; the first is offered,
    // as shm (code 0) and as the DRM fourcc, sized by the transformed output
    assert_eq!(
        *events.borrow(),
        vec![
            Ev::Buffer(ARGB, 1080, 1920, 1080 * 4),
            Ev::LinuxDmabuf(DRM_FORMAT_ARGB8888, 1080, 1920),
            Ev::BufferDone
        ]
    );
    events.borrow_mut().clear();

    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    // copies happen at an output commit only
    assert!(events.borrow().is_empty());
    assert!(p.stats().readbacks.borrow().is_empty());

    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::Flags(0), Ev::Ready]);
    assert_eq!(
        *p.stats().readbacks.borrow(),
        vec![CBox::new(0.0, 0.0, 1080.0, 1920.0)]
    );
    // the mirror texture is drawn over the cleared buffer
    let elements = p.elements();
    assert_eq!(elements.pin().clears.borrow().len(), 1);
    assert_eq!(elements.pin().textures.borrow().len(), 1);
    assert!(
        elements.pin().textures.borrow()[0].texture
            == p.monitor.resources().pin().get_mirror_texture().downgrade()
    );
    // sharing started: the monitor type (1) and the output's name
    assert_eq!(
        *shares.borrow(),
        vec![(
            true,
            ScreenshareType::Monitor as u8,
            "workspace-session-test".to_string()
        )]
    );
}

#[test]
fn screencopy_copy_with_damage_reports_the_full_buffer_and_copy_damages_the_monitor() {
    let p = ProtoEnv::new();
    p.prepare_mirror();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, XRGB);
    frame.send_copy_with_damage(&buffer);
    p.roundtrip();
    p.commit();
    assert_eq!(
        *events.borrow(),
        vec![Ev::Flags(0), Ev::Damage(0, 0, 1080, 1920), Ev::Ready]
    );
}

#[test]
fn screencopy_region_is_scaled_to_pixels_and_whole_output_selects_the_monitor() {
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let _frame = p.screencopy_frame(
        screencopy
            .send_capture_output_region(0, &output, 10, 20, 100, 51)
            .expect("capture_output_region"),
        &events,
    );
    p.roundtrip();
    // logical 100x51 at scale 2: 200x102 pixels
    assert_eq!(events.borrow()[0], Ev::Buffer(ARGB, 200, 102, 200 * 4));
    let sessions = mgr().pin().sessions.snapshot();
    assert!(sessions.iter().any(|s| {
        s.try_pin()
            .is_some_and(|s| s.type_() == ScreenshareType::Region)
    }));
}

#[test]
fn screencopy_second_copy_is_a_protocol_error() {
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    frame.send_copy(&buffer);
    let (id, code) = p.expect_error();
    assert_eq!(id, frame.proxy().expect("frame").id());
    assert_eq!(
        code,
        server::wlr_screencopy_unstable_v1::ZwlrScreencopyFrameV1Error::ALREADY_USED.0
    );
}

#[test]
fn screencopy_wrong_buffer_size_or_format_fails_the_frame() {
    for (width, format) in [(640, ARGB), (1080, DRM_FORMAT_ABGR8888_SHM)] {
        let p = ProtoEnv::new();
        let screencopy = p.screencopy();
        let output = p.output();
        let events = log();
        let frame = p.screencopy_frame(
            screencopy
                .send_capture_output(0, &output)
                .expect("capture_output"),
            &events,
        );
        p.roundtrip();
        events.borrow_mut().clear();
        let (_pool, buffer) = p.shm_buffer(width, 1920, width * 4, format);
        frame.send_copy(&buffer);
        p.roundtrip();
        assert_eq!(
            *events.borrow(),
            vec![Ev::Failed(0)],
            "width {width} format {format:#x}"
        );
    }
}

/// wl_shm uses DRM fourccs for every format but ARGB8888 and XRGB8888.
const DRM_FORMAT_ABGR8888_SHM: u32 = hyperwm_drm::DRM_FORMAT_ABGR8888;

#[test]
fn screencopy_on_an_output_without_a_monitor_is_a_protocol_error() {
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let resource = p
        .client
        .server_client
        .get_object(output.proxy().expect("output").id())
        .expect("server wl_output");
    hyperwm_compositor::protocols::core::output::WlOutputResource::from_resource(&resource)
        .monitor
        .set(hyperwm_utils::memory::Wp::null());
    let _frame = screencopy.send_capture_output(0, &output);
    let (id, code) = p.expect_error();
    assert_eq!(id, screencopy.proxy().expect("manager").id());
    assert_eq!(code, u32::MAX);
}

#[test]
fn a_kiosk_output_is_not_offered_for_capture() {
    // docs/KIOSK.md section 3: screen sharing and screencopy do not offer the output
    let p = ProtoEnv::new();
    p.monitor.active_monitor_rule.borrow_mut().kiosk = true;
    let screencopy = p.screencopy();
    let output = p.output();
    let _frame = screencopy.send_capture_output(0, &output);
    let (id, code) = p.expect_error();
    assert_eq!(id, screencopy.proxy().expect("manager").id());
    assert_eq!(code, u32::MAX);

    let p = ProtoEnv::new();
    p.monitor.active_monitor_rule.borrow_mut().kiosk = true;
    let output = p.output();
    let sources = CcExtOutputImageCaptureSourceManagerV1::new(
        p.bind(&EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE, 1),
    );
    let _source = sources.send_create_source(&output);
    let (id, code) = p.expect_error();
    assert_eq!(id, sources.proxy().expect("manager").id());
    assert_eq!(code, u32::MAX);

    // a frame of a session whose monitor became a kiosk output fails
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    p.monitor.active_monitor_rule.borrow_mut().kiosk = true;
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    assert_eq!(*events.borrow(), vec![Ev::Failed(0)]);
}

#[test]
fn a_frame_shared_before_its_output_became_a_kiosk_output_is_not_copied() {
    // docs/KIOSK.md section 3: the copy at the next commit fails instead of
    // reading the kiosk output back
    let p = ProtoEnv::new();
    p.prepare_mirror();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    assert!(events.borrow().is_empty());

    p.monitor.active_monitor_rule.borrow_mut().kiosk = true;
    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::Failed(0)]);
    assert!(p.stats().readbacks.borrow().is_empty());
    assert!(p.elements().pin().textures.borrow().is_empty());

    // the same for an image-copy-capture frame captured before the change
    let p = ProtoEnv::new();
    p.prepare_mirror();
    let events = log();
    let (_source, session) = p.output_session(0, &events);
    p.roundtrip();
    events.borrow_mut().clear();
    let frame = p.icc_frame(&session, &events);
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_attach_buffer(&buffer);
    frame.send_capture();
    p.roundtrip();
    assert!(events.borrow().is_empty());

    p.monitor.active_monitor_rule.borrow_mut().kiosk = true;
    p.commit();
    // failure_reason unknown (0), as for any frame the compositor could not copy
    assert_eq!(*events.borrow(), vec![Ev::Failed(0)]);
    assert!(p.stats().readbacks.borrow().is_empty());
}

#[test]
fn screencopy_no_screen_share_windows_are_blacked_out_with_their_rounding() {
    let p = ProtoEnv::with_options(&[("decoration:rounding", ConfigData::Int(4))]);
    p.prepare_mirror();
    let window = p.window();
    // the window shows on the monitor
    p.monitor.active_workspace.set(p.workspace.clone());
    p.workspace.set_visible(true);
    window
        .rule_applicator
        .no_screen_share()
        .borrow_mut()
        .set(true, OverridePriority::SetProp);
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::Flags(0), Ev::Ready]);
    let rects = p.elements().pin().rects.borrow().clone();
    assert_eq!(rects.len(), 1);
    let (box_, color, round) = rects[0];
    // the window's logical box (10, 20, 100, 80) relative to the monitor at
    // its position, in pixels (scale 2)
    let monitor_pos = p.monitor.position.get();
    let mut expected = CBox::new(10.0, 20.0, 100.0, 80.0);
    expected
        .translate(&(Vector2D::default() - monitor_pos))
        .scale(2.0);
    assert_eq!(box_, expected);
    assert_eq!((color.r, color.g, color.b, color.a), (0.0, 0.0, 0.0, 1.0));
    assert_eq!(round, (window.presentation().rounding() * 2.0) as i32);
}

#[test]
fn screencopy_denied_permission_draws_the_placeholder_instead_of_the_output() {
    let p = ProtoEnv::with_options(&[("ecosystem:enforce_permissions", ConfigData::Int(1))]);
    G_DYNAMIC_PERMISSION_MANAGER
        .pin()
        .add_config_permission_rule(
            ".*",
            DynamicPermissionType::Screencopy,
            DynamicPermissionAllowMode::Deny,
        );
    p.prepare_mirror();
    // the placeholder is made with the renderer's assets (at its first real begin)
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    G_RENDERER.pin().init_assets();
    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::Flags(0), Ev::Ready]);
    let textures = p.elements().pin().textures.borrow().clone();
    assert_eq!(textures.len(), 1);
    let denied = G_RENDERER.pin().screencopy_denied_texture();
    assert!(textures[0].texture == denied.downgrade());
    // centred: (1080 - 300) / 2, (1920 - 30) / 2
    assert_eq!(textures[0].box_, CBox::new(390.0, 945.0, 300.0, 30.0));
}

#[test]
fn screencopy_pending_permission_freezes_frames_until_allowed() {
    let p = ProtoEnv::with_options(&[("ecosystem:enforce_permissions", ConfigData::Int(1))]);
    let permissions = G_DYNAMIC_PERMISSION_MANAGER.pin();
    permissions.add_config_permission_rule(
        ".*",
        DynamicPermissionType::Screencopy,
        DynamicPermissionAllowMode::Pending,
    );
    p.prepare_mirror();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    p.commit();
    // nothing copied while the prompt is open; a snapshot was taken for later
    assert!(events.borrow().is_empty());
    assert!(p.stats().readbacks.borrow().is_empty());
    let begins = p.stats().begins.get();
    assert_eq!(begins, 1);

    permissions.clear_config_permissions();
    permissions.add_config_permission_rule(
        ".*",
        DynamicPermissionType::Screencopy,
        DynamicPermissionAllowMode::Allow,
    );
    p.elements().pin().textures.borrow_mut().clear();
    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::Flags(0), Ev::Ready]);
    // the snapshot of the pending time is what the client gets
    assert_eq!(p.elements().pin().textures.borrow().len(), 1);
}

#[test]
fn screencopy_frames_of_one_client_and_output_share_one_managed_session() {
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let _a = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    let _b = p.screencopy_frame(
        screencopy
            .send_capture_output(1, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    assert_eq!(mgr().pin().managed_sessions.len(), 1);
    // the managed session stops with its client
    p.client.server_client.destroy();
    p.pump();
    assert_eq!(mgr().pin().managed_sessions.len(), 0);
}

#[test]
fn screencopy_region_frames_share_one_managed_session_at_scale_two() {
    // the fixture's monitor has scale 2: the session's pixel box (20, 40,
    // 200x102) differs from the logical box the client sends every frame,
    // and the frames of one region still share their managed session
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let _a = p.screencopy_frame(
        screencopy
            .send_capture_output_region(0, &output, 10, 20, 100, 51)
            .expect("capture_output_region"),
        &events,
    );
    let _b = p.screencopy_frame(
        screencopy
            .send_capture_output_region(0, &output, 10, 20, 100, 51)
            .expect("capture_output_region"),
        &events,
    );
    p.roundtrip();
    assert_eq!(mgr().pin().managed_sessions.len(), 1);
    let regions = || {
        mgr()
            .pin()
            .sessions
            .snapshot()
            .iter()
            .filter(|s| {
                s.try_pin()
                    .is_some_and(|s| s.type_() == ScreenshareType::Region)
            })
            .count()
    };
    assert_eq!(regions(), 1);
    assert_eq!(events.borrow()[0], Ev::Buffer(ARGB, 200, 102, 200 * 4));
    assert_eq!(events.borrow()[3], Ev::Buffer(ARGB, 200, 102, 200 * 4));

    // another region is another session
    let _c = p.screencopy_frame(
        screencopy
            .send_capture_output_region(0, &output, 0, 0, 50, 50)
            .expect("capture_output_region"),
        &events,
    );
    p.roundtrip();
    assert_eq!(mgr().pin().managed_sessions.len(), 2);
    assert_eq!(regions(), 2);
}

// ---------------------------------------------------------------------------
// hyperwm-toplevel-export
// ---------------------------------------------------------------------------

#[test]
fn toplevel_export_copies_the_window_at_its_size_times_the_scale() {
    let p = ProtoEnv::new();
    let window = p.window();
    let (shares, _listener) = share_events();
    let export = CcHyperwmToplevelExportManagerV1::new(
        p.bind(&HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE, 2),
    );
    let events = log();
    let handle = (window.addr() as u64 & 0xFFFF_FFFF) as u32;
    let frame = p.export_frame(
        export
            .send_capture_toplevel(0, handle)
            .expect("capture_toplevel"),
        &events,
    );
    p.roundtrip();
    assert_eq!(
        *events.borrow(),
        vec![
            Ev::Buffer(ARGB, 200, 160, 200 * 4),
            Ev::LinuxDmabuf(DRM_FORMAT_ARGB8888, 200, 160),
            Ev::BufferDone
        ]
    );
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(200, 160, 200 * 4, ARGB);
    frame.send_copy(&buffer, 0);
    p.roundtrip();
    p.commit();
    assert_eq!(
        *events.borrow(),
        vec![Ev::Flags(0), Ev::Damage(0, 0, 200, 160), Ev::Ready]
    );
    // the window's surface is drawn standalone
    let surface = window.backend().surface();
    assert!(
        p.elements()
            .pin()
            .textures
            .borrow()
            .iter()
            .any(|t| t.surface == surface.downgrade())
    );
    assert_eq!(
        shares.borrow().last().cloned(),
        Some((
            true,
            ScreenshareType::Window as u8,
            window.metadata().title()
        ))
    );
}

#[test]
fn toplevel_export_of_an_unknown_handle_fails_the_frame() {
    let p = ProtoEnv::new();
    let export = CcHyperwmToplevelExportManagerV1::new(
        p.bind(&HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE, 2),
    );
    let events = log();
    let _frame = p.export_frame(
        export
            .send_capture_toplevel(0, 0x1234)
            .expect("capture_toplevel"),
        &events,
    );
    p.roundtrip();
    assert_eq!(*events.borrow(), vec![Ev::Failed(0)]);
}

#[test]
fn toplevel_export_of_a_no_screen_share_window_draws_the_placeholder() {
    let p = ProtoEnv::new();
    let window = p.window();
    window
        .rule_applicator
        .no_screen_share()
        .borrow_mut()
        .set(true, OverridePriority::SetProp);
    G_RENDERER.pin().init_assets();
    let export = CcHyperwmToplevelExportManagerV1::new(
        p.bind(&HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE, 2),
    );
    let events = log();
    let handle = (window.addr() as u64 & 0xFFFF_FFFF) as u32;
    let frame = p.export_frame(
        export
            .send_capture_toplevel(0, handle)
            .expect("capture_toplevel"),
        &events,
    );
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(200, 160, 200 * 4, ARGB);
    frame.send_copy(&buffer, 1);
    p.roundtrip();
    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::Flags(0), Ev::Ready]);
    let textures = p.elements().pin().textures.borrow().clone();
    assert_eq!(textures.len(), 1);
    assert!(textures[0].texture == G_RENDERER.pin().screencopy_denied_texture().downgrade());
    // the window's own surface is never drawn
    let surface = window.backend().surface();
    assert!(textures.iter().all(|t| t.surface != surface.downgrade()));
}

// ---------------------------------------------------------------------------
// ext-image-copy-capture with ext-image-capture-source
// ---------------------------------------------------------------------------

#[test]
fn image_copy_capture_session_sends_constraints_and_a_frame_completes_at_the_commit() {
    let p = ProtoEnv::new();
    p.prepare_mirror();
    let events = log();
    let (_source, session) = p.output_session(0, &events);
    // every allowed format as shm; no dmabuf constraints without linux-dmabuf
    assert_eq!(
        *events.borrow(),
        vec![
            Ev::ShmFormat(ARGB),
            Ev::ShmFormat(XRGB),
            Ev::BufferSize(1080, 1920),
            Ev::Done
        ]
    );
    events.borrow_mut().clear();

    let frame = p.icc_frame(&session, &events);
    p.roundtrip();
    // the frame announces the full buffer as damage and the normal transform
    assert_eq!(
        *events.borrow(),
        vec![Ev::Damage(0, 0, 1080, 1920), Ev::Transform(0)]
    );
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, XRGB);
    frame.send_attach_buffer(&buffer);
    frame.send_damage_buffer(0, 0, 10, 10);
    frame.send_capture();
    p.roundtrip();
    assert!(events.borrow().is_empty());
    p.commit();
    assert_eq!(*events.borrow(), vec![Ev::PresentationTime, Ev::Ready]);
    assert_eq!(p.stats().readbacks.borrow().len(), 1);
}

#[test]
fn image_copy_capture_errors_follow_the_protocol() {
    // a second frame while one lives
    let p = ProtoEnv::new();
    let events = log();
    let (_source, session) = p.output_session(0, &events);
    let _frame = p.icc_frame(&session, &events);
    let _second = session.send_create_frame();
    let (id, code) = p.expect_error();
    assert_eq!(id, session.proxy().expect("session").id());
    assert_eq!(
        code,
        server::ext_image_copy_capture_v1::ExtImageCopyCaptureSessionV1Error::DUPLICATE_FRAME.0
    );

    // capture twice
    let p = ProtoEnv::new();
    let (_source, session) = p.output_session(0, &events);
    let frame = p.icc_frame(&session, &events);
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, XRGB);
    frame.send_attach_buffer(&buffer);
    frame.send_capture();
    frame.send_capture();
    let (id, code) = p.expect_error();
    assert_eq!(id, frame.proxy().expect("frame").id());
    assert_eq!(
        code,
        server::ext_image_copy_capture_v1::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED.0
    );

    // invalid damage
    let p = ProtoEnv::new();
    let (_source, session) = p.output_session(0, &events);
    let frame = p.icc_frame(&session, &events);
    frame.send_damage_buffer(0, 0, 0, 10);
    let (id, code) = p.expect_error();
    assert_eq!(id, frame.proxy().expect("frame").id());
    assert_eq!(
        code,
        server::ext_image_copy_capture_v1::ExtImageCopyCaptureFrameV1Error::INVALID_BUFFER_DAMAGE.0
    );

    // no buffer attached
    let p = ProtoEnv::new();
    let (_source, session) = p.output_session(0, &events);
    let frame = p.icc_frame(&session, &events);
    frame.send_capture();
    let (id, code) = p.expect_error();
    assert_eq!(id, frame.proxy().expect("frame").id());
    assert_eq!(
        code,
        server::ext_image_copy_capture_v1::ExtImageCopyCaptureFrameV1Error::NO_BUFFER.0
    );

    // options above paint_cursors
    let p = ProtoEnv::new();
    let output = p.output();
    let sources = CcExtOutputImageCaptureSourceManagerV1::new(
        p.bind(&EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE, 1),
    );
    let source =
        CcExtImageCaptureSourceV1::new(sources.send_create_source(&output).expect("create_source"));
    let manager = CcExtImageCopyCaptureManagerV1::new(
        p.bind(&EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE, 1),
    );
    let _session = manager.send_create_session(&source, ExtImageCopyCaptureManagerV1Options(2));
    let (id, code) = p.expect_error();
    assert_eq!(id, manager.proxy().expect("manager").id());
    assert_eq!(
        code,
        server::ext_image_copy_capture_v1::ExtImageCopyCaptureManagerV1Error::INVALID_OPTION.0
    );
}

#[test]
fn image_copy_capture_wrong_buffer_fails_with_buffer_constraints() {
    let p = ProtoEnv::new();
    let events = log();
    let (_source, session) = p.output_session(0, &events);
    let frame = p.icc_frame(&session, &events);
    p.roundtrip();
    events.borrow_mut().clear();
    let (_pool, buffer) = p.shm_buffer(100, 100, 400, XRGB);
    frame.send_attach_buffer(&buffer);
    frame.send_capture();
    p.roundtrip();
    assert_eq!(
        *events.borrow(),
        vec![Ev::Failed(
            ExtImageCopyCaptureFrameV1FailureReason::BUFFER_CONSTRAINTS.0
        )]
    );
}

#[test]
fn image_copy_capture_monitor_disconnect_stops_the_session_and_fails_the_captured_frame() {
    let p = ProtoEnv::new();
    let events = log();
    let (_source, session) = p.output_session(0, &events);
    let frame = p.icc_frame(&session, &events);
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, XRGB);
    frame.send_attach_buffer(&buffer);
    frame.send_capture();
    p.roundtrip();
    events.borrow_mut().clear();
    p.monitor.events.disconnect.emit(());
    p.roundtrip();
    assert_eq!(
        *events.borrow(),
        vec![
            Ev::Failed(ExtImageCopyCaptureFrameV1FailureReason::STOPPED.0),
            Ev::Stopped
        ]
    );
}

// ---------------------------------------------------------------------------
// The event socket's screencast lines
// ---------------------------------------------------------------------------

#[test]
fn sharing_posts_screencast_lines_by_type_name_and_stops_after_half_a_second() {
    let p = ProtoEnv::new();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("capture-socket2");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("instance directory");
    G_COMPOSITOR
        .pin()
        .instance_path
        .set(dir.to_str().expect("utf-8 path").to_string());
    sock().set(Socket2::create());
    let mut stream = UnixStream::connect(dir.join(".socket2.sock")).expect("connect");
    stream.set_nonblocking(true).expect("nonblocking");
    for _ in 0..3 {
        p.display.get_event_loop().dispatch(2).expect("dispatch");
    }

    p.prepare_mirror();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    p.roundtrip();
    let (_pool, buffer) = p.shm_buffer(1080, 1920, 1080 * 4, ARGB);
    frame.send_copy(&buffer);
    p.roundtrip();
    p.commit();

    // the stop timer (500 ms after the last copy)
    std::thread::sleep(std::time::Duration::from_millis(550));
    hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER
        .pin()
        .on_timer_fire();
    for _ in 0..3 {
        p.display.get_event_loop().dispatch(2).expect("dispatch");
    }

    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => panic!("read: {e}"),
        }
    }
    let text = String::from_utf8(data).expect("utf-8");
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("screencast"))
        .collect();
    assert_eq!(
        lines,
        vec![
            "screencast>>1,monitor",
            "screencastv2>>1,monitor,workspace-session-test",
            "screencast>>0,monitor",
            "screencastv2>>0,monitor,workspace-session-test",
        ]
    );
    sock().reset();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_disconnected_client_leaves_no_capture_objects_behind() {
    let p = ProtoEnv::new();
    let screencopy = p.screencopy();
    let output = p.output();
    let events = log();
    let _frame = p.screencopy_frame(
        screencopy
            .send_capture_output(0, &output)
            .expect("capture_output"),
        &events,
    );
    let (_source, _session) = p.output_session(0, &events);
    p.roundtrip();
    assert_eq!(PROTO_SCREENCOPY.pin().frame_count(), 1);
    assert_eq!(PROTO_SCREENCOPY.pin().client_count(), 1);
    assert_eq!(PROTO_IMAGE_CAPTURE_SOURCE.pin().source_count(), 1);
    assert_eq!(PROTO_IMAGE_COPY_CAPTURE.pin().sessions().len(), 1);
    p.client.server_client.destroy();
    p.pump();
    assert_eq!(PROTO_SCREENCOPY.pin().frame_count(), 0);
    assert_eq!(PROTO_SCREENCOPY.pin().client_count(), 0);
    assert_eq!(PROTO_IMAGE_CAPTURE_SOURCE.pin().source_count(), 0);
    assert!(PROTO_IMAGE_COPY_CAPTURE.pin().sessions().is_empty());
    assert!(
        mgr()
            .pin()
            .sessions
            .snapshot()
            .iter()
            .all(|s| s.try_pin().is_none_or(|s| !s.is_active()))
    );
}
