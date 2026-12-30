// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of wl_drm (unit protocols-output; docs/DESKTOP.md;
// src/protocols/mesa_drm.rs). The dmabuf test of a rejected wl_drm client is in
// tests/dmabuf.rs; these check the node lookup, the events, every request and
// the buffers against wayland-drm.xml. The DRM device is hyperwm-drm-mock
// described in a fixture tree under the target dir (never a real node), the
// clients run in-process over socketpairs and the renderer's dmabuf import is a
// test importer installed into the renderer without a backend.

mod surface_support;

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::backend::session_environment::SessionEnvironment;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendType,
};
use hyperwm_backend::buffer::buffer::DmabufAttrs;
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::protocols::mesa_drm::{MesaDrmProtocol, PROTO_MESA_DRM};
use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
use hyperwm_compositor::render::renderer::{
    G_RENDERER, IDmabufImporter, Renderer, set_dmabuf_importer,
};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED, I915_FORMAT_MOD_Y_TILED,
};
use hyperwm_drm_mock::{MockBus, MockDrm, MockDrmConfig, MockFixture};
use hyperwm_protocols as server;
use hyperwm_test_client::client::wayland_drm as wl_drm;
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

use surface_support::TestTexture;

/// The renderer's dmabuf import: records the imports, hands out textures.
#[derive(Default)]
struct TestImporter {
    formats: RefCell<Vec<DrmFormat>>,
    imports: RefCell<Vec<DmabufAttrs>>,
    fail: Cell<bool>,
}

impl IDmabufImporter for TestImporter {
    fn create_texture(&self, attrs: &DmabufAttrs, _opaque: bool) -> Sp<dyn ITexture> {
        self.imports.borrow_mut().push(attrs.clone());
        if self.fail.get() {
            return Sp::default();
        }
        upcast!(
            make_shared(TestTexture::new(attrs.size, true)),
            dyn ITexture
        )
    }

    fn drm_formats(&self) -> Vec<DrmFormat> {
        self.formats.borrow().clone()
    }
}

fn formats() -> Vec<DrmFormat> {
    vec![
        DrmFormat {
            drm_format: DRM_FORMAT_XRGB8888,
            modifiers: vec![
                DRM_FORMAT_MOD_LINEAR,
                I915_FORMAT_MOD_X_TILED,
                I915_FORMAT_MOD_Y_TILED,
            ],
        },
        DrmFormat {
            drm_format: DRM_FORMAT_ARGB8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR],
        },
    ]
}

/// A mock DRM device in a fixture tree under the target dir, with a session
/// environment whose node opener maps the fixture's node paths to the mock.
struct MockGpu {
    drm: Arc<MockDrm>,
    fixture: MockFixture,
}

impl MockGpu {
    fn new(name: &str, render: bool) -> MockGpu {
        let mut config = MockDrmConfig::single_output();
        if !render {
            config.render_minor = None;
        }
        let drm = MockDrm::new(config);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("mesa-drm");
        std::fs::create_dir_all(&base).expect("fixture base");
        let fixture = MockFixture::new(&base, name);
        fixture.add_drm_device(
            &drm,
            MockBus::Pci {
                vendor: 0x1234,
                device: 0x5678,
                slot: "0000:01:00.0".into(),
            },
        );
        MockGpu { drm, fixture }
    }

    fn environment(&self) -> SessionEnvironment {
        let mut environment = SessionEnvironment::system();
        environment.udev = self.fixture.udev();
        environment.drm_roots = self.fixture.drm_roots();
        let drm = self.drm.clone();
        let render = self.fixture.render_node(&self.drm);
        let primary = self.fixture.primary_node(&self.drm);
        environment.open_node = Rc::new(move |path: &Path, _flags: i32| {
            if Some(path) == render.as_deref() {
                drm.open_render()
            } else if path == primary {
                drm.open_primary()
            } else {
                Err(std::io::Error::from_raw_os_error(
                    rustix::io::Errno::NOENT.raw_os_error(),
                ))
            }
        });
        environment
    }
}

/// The compositor with its DRM fds, the renderer's importer and wl_drm.
struct World {
    display: Display,
    importer: Rc<TestImporter>,
}

impl World {
    /// `drm_fd`/`render_fd`: the compositor's `drm.fd` and
    /// `drm_render_node.fd`; `environment`: the backend's session environment.
    fn new(environment: Option<SessionEnvironment>, drm_fd: i32, render_fd: i32) -> World {
        reset_bus();
        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        comp.drm.borrow_mut().fd = drm_fd;
        comp.drm_render_node.borrow_mut().fd = render_fd;
        comp.backend.set(Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                ..Default::default()
            }],
            &BackendOptions {
                session_environment: environment,
                ..Default::default()
            },
        ));
        G_COMPOSITOR.set(make_unique(comp));
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
            &display,
            &display.get_event_loop(),
        ));

        let importer = Rc::new(TestImporter {
            formats: RefCell::new(formats()),
            ..Default::default()
        });
        G_RENDERER.set(make_unique(Renderer::default()));
        set_dmabuf_importer(Some(importer.clone()));

        PROTO_MESA_DRM.set(make_unique_cyclic(|this| {
            MesaDrmProtocol::new(this, &server::wayland_drm::WL_DRM_INTERFACE, 2, "MesaDRM")
        }));

        World { display, importer }
    }

    fn connect(&self) -> (TestClient, Option<Sp<wl_drm::CcWlDrm>>) {
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        let drm = globals.iter().any(|(_, i, _)| i == "wl_drm").then(|| {
            wl_drm::CcWlDrm::new(TestClient::bind(
                &registry,
                &globals,
                &wl_drm::WL_DRM_INTERFACE,
                2,
            ))
        });
        (tc, drm)
    }

    fn roundtrip(&self, tc: &TestClient) {
        tc.roundtrip(&self.display);
    }

    fn expect_error(&self, tc: &TestClient) -> (u32, u32, String) {
        for _ in 0..100 {
            dispatch_server(&self.display);
            let _ = tc.conn.read_events();
            if let Some(error) = tc.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.display.destroy_clients();
        PROTO_MESA_DRM.reset();
        set_dmabuf_importer(None);
        G_RENDERER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy();
        reset_bus();
    }
}

/// What a wl_drm received.
#[derive(Default)]
struct DrmEvents {
    device: RefCell<Option<String>>,
    formats: RefCell<Vec<u32>>,
    capabilities: RefCell<Vec<u32>>,
    authenticated: Cell<u32>,
}

fn watch(drm: &wl_drm::CcWlDrm) -> Rc<DrmEvents> {
    let e = Rc::new(DrmEvents::default());
    let x = e.clone();
    drm.set_device(move |_, d| *x.device.borrow_mut() = Some(d.to_owned()));
    let x = e.clone();
    drm.set_format(move |_, f| x.formats.borrow_mut().push(f));
    let x = e.clone();
    drm.set_capabilities(move |_, c| x.capabilities.borrow_mut().push(c));
    let x = e.clone();
    drm.set_authenticated(move |_| x.authenticated.set(x.authenticated.get() + 1));
    e
}

fn pipe() -> (OwnedFd, OwnedFd) {
    rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).expect("pipe")
}

#[test]
fn mesa_drm_without_a_drm_device_removes_its_global() {
    let world = World::new(None, -1, -1);
    assert!(PROTO_MESA_DRM.pin().node_name().is_empty());
    let (_tc, drm) = world.connect();
    assert!(drm.is_none(), "no wl_drm global without a DRM device");
}

#[test]
fn mesa_drm_announces_the_render_node_prime_and_the_renderer_formats() {
    let gpu = MockGpu::new("render", true);
    let render = gpu.drm.open_render().expect("render node");
    let world = World::new(Some(gpu.environment()), -1, render.as_raw_fd());
    let expected = gpu
        .fixture
        .render_node(&gpu.drm)
        .expect("a render node")
        .to_string_lossy()
        .into_owned();
    assert_eq!(PROTO_MESA_DRM.pin().node_name(), expected);
    assert!(PROTO_MESA_DRM.pin().get_global().is_some());

    let (tc, drm) = world.connect();
    let drm = drm.expect("the wl_drm global");
    let events = watch(&drm);
    world.roundtrip(&tc);
    assert_eq!(events.device.borrow().as_deref(), Some(expected.as_str()));
    assert_eq!(
        *events.capabilities.borrow(),
        vec![wl_drm::WlDrmCapability::PRIME.0]
    );
    assert_eq!(
        *events.formats.borrow(),
        vec![DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888]
    );

    // authenticate is answered without checking (we don't need this)
    drm.send_authenticate(1234);
    world.roundtrip(&tc);
    assert_eq!(events.authenticated.get(), 1);
    drop(render);
}

#[test]
fn mesa_drm_falls_back_to_the_primary_node() {
    let gpu = MockGpu::new("primary", false);
    let primary = gpu.drm.open_primary().expect("primary node");
    let world = World::new(Some(gpu.environment()), primary.as_raw_fd(), -1);
    let expected = gpu
        .fixture
        .primary_node(&gpu.drm)
        .to_string_lossy()
        .into_owned();
    assert_eq!(PROTO_MESA_DRM.pin().node_name(), expected);
    let (tc, drm) = world.connect();
    let drm = drm.expect("the wl_drm global");
    let events = watch(&drm);
    world.roundtrip(&tc);
    assert_eq!(events.device.borrow().as_deref(), Some(expected.as_str()));
    drop(primary);
}

#[test]
fn mesa_drm_rejects_name_buffers_and_invalid_prime_buffers() {
    let gpu = MockGpu::new("errors", true);
    let render = gpu.drm.open_render().expect("render node");
    let world = World::new(Some(gpu.environment()), -1, render.as_raw_fd());

    // create_buffer and create_planar_buffer: invalid_name
    {
        let (tc, drm) = world.connect();
        let drm = drm.unwrap();
        let _ = drm.send_create_buffer(1, 64, 64, 256, DRM_FORMAT_XRGB8888);
        let (_, code, message) = world.expect_error(&tc);
        assert_eq!(code, wl_drm::WlDrmError::INVALID_NAME.0);
        assert_eq!(message, "Not supported, use prime instead");
    }
    {
        let (tc, drm) = world.connect();
        let drm = drm.unwrap();
        let _ = drm.send_create_planar_buffer(1, 64, 64, DRM_FORMAT_XRGB8888, 0, 256, 0, 0, 0, 0);
        let (_, code, message) = world.expect_error(&tc);
        assert_eq!(code, wl_drm::WlDrmError::INVALID_NAME.0);
        assert_eq!(message, "Not supported, use prime instead");
    }

    // create_prime_buffer without a size or with a negative offset: invalid_format
    for (w, h, offset) in [(0, 64, 0), (64, 0, 0), (64, 64, -1)] {
        let (tc, drm) = world.connect();
        let drm = drm.unwrap();
        let (reader, writer) = pipe();
        let _ = drm.send_create_prime_buffer(
            writer.as_fd(),
            w,
            h,
            DRM_FORMAT_XRGB8888,
            offset,
            256,
            0,
            0,
            0,
            0,
        );
        let (_, code, message) = world.expect_error(&tc);
        assert_eq!(code, wl_drm::WlDrmError::INVALID_FORMAT.0);
        assert_eq!(message, "Invalid w, h, or offset");
        drop(reader);
    }
    assert!(world.importer.imports.borrow().is_empty());
    assert!(PROTO_MESA_DRM.pin().buffers().is_empty());
    drop(render);
}

#[test]
fn mesa_drm_prime_buffers_take_the_first_non_linear_modifier() {
    let gpu = MockGpu::new("prime", true);
    let render = gpu.drm.open_render().expect("render node");
    let world = World::new(Some(gpu.environment()), -1, render.as_raw_fd());
    let (tc, drm) = world.connect();
    let drm = drm.unwrap();

    // XRGB8888: the renderer's first modifier that is not linear
    let (_r1, w1) = pipe();
    let buffer = drm
        .send_create_prime_buffer(w1.as_fd(), 64, 32, DRM_FORMAT_XRGB8888, 16, 256, 0, 0, 0, 0)
        .expect("create_prime_buffer");
    world.roundtrip(&tc);
    assert!(tc.conn.protocol_error().is_none());
    {
        let imports = world.importer.imports.borrow();
        assert_eq!(imports.len(), 1);
        let attrs = &imports[0];
        assert_eq!(attrs.size, Vector2D::new(64.0, 32.0));
        assert_eq!(attrs.format, DRM_FORMAT_XRGB8888);
        assert_eq!(attrs.modifier, I915_FORMAT_MOD_X_TILED);
        assert_eq!(attrs.planes, 1);
        assert_eq!(attrs.offsets[0], 16);
        assert_eq!(attrs.strides[0], 256);
    }
    assert_eq!(PROTO_MESA_DRM.pin().buffers().len(), 1);
    assert!(PROTO_MESA_DRM.pin().buffers()[0].good());
    assert!(tc.server_client.get_object(buffer.id()).is_some());

    // ARGB8888 has only the linear modifier, which is skipped: invalid
    // (implicit); a format the renderer does not list is invalid as well
    let (_r2, w2) = pipe();
    let _ = drm.send_create_prime_buffer(w2.as_fd(), 8, 8, DRM_FORMAT_ARGB8888, 0, 32, 0, 0, 0, 0);
    let (_r3, w3) = pipe();
    let _ = drm.send_create_prime_buffer(w3.as_fd(), 8, 8, DRM_FORMAT_ABGR8888, 0, 32, 0, 0, 0, 0);
    world.roundtrip(&tc);
    {
        let imports = world.importer.imports.borrow();
        assert_eq!(imports.len(), 3);
        assert_eq!(imports[1].modifier, DRM_FORMAT_MOD_INVALID);
        assert_eq!(imports[2].modifier, DRM_FORMAT_MOD_INVALID);
    }
    assert_eq!(PROTO_MESA_DRM.pin().buffers().len(), 3);

    // the client destroys its wl_buffer: the buffer resource goes
    let wl_buffer = hyperwm_test_client::client::wayland::CcWlBuffer::new(buffer);
    wl_buffer.send_destroy();
    world.roundtrip(&tc);
    assert_eq!(PROTO_MESA_DRM.pin().buffers().len(), 2);

    // the client goes: the rest go with it
    drop(tc);
    world.display.destroy_clients();
    assert!(PROTO_MESA_DRM.pin().buffers().is_empty());
    drop(render);
}

#[test]
fn mesa_drm_failed_import_creates_no_buffer() {
    let gpu = MockGpu::new("failed-import", true);
    let render = gpu.drm.open_render().expect("render node");
    let world = World::new(Some(gpu.environment()), -1, render.as_raw_fd());
    world.importer.fail.set(true);
    let (tc, drm) = world.connect();
    let drm = drm.unwrap();
    let (_r, w) = pipe();
    let _ =
        drm.send_create_prime_buffer(w.as_fd(), 64, 32, DRM_FORMAT_XRGB8888, 0, 256, 0, 0, 0, 0);
    // a buffer that failed to import is not good: popped, and the client
    // gets wl_display's no_memory
    let (object, code, _) = world.expect_error(&tc);
    assert_eq!(object, 1);
    assert_eq!(code, 2);
    // CDMABuffer retries the import with an implicit modifier
    assert_eq!(world.importer.imports.borrow().len(), 2);
    assert!(PROTO_MESA_DRM.pin().buffers().is_empty());
    drop(render);
}
