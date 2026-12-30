// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit dmabuf-syncobj) of
// src/protocols/drm_syncobj.rs, wp_linux_drm_syncobj_v1 on
// hyperwm-drm-mock. Expected values come from the protocol implementation and the
// protocol's XML (linux-drm-syncobj-v1.xml); the timelines live on the mock
// DRM device, never on real hardware, and clients connect over socketpairs.

use std::cell::Cell;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;

use hyperwm_compositor::compositor::{Compositor, DrmInfo, G_COMPOSITOR};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::helpers::sync::sync_timeline::SyncTimeline;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
use hyperwm_compositor::protocols::drm_syncobj::{
    DrmSyncPointState, DrmSyncobjProtocol, PROTO_SYNC,
};
use hyperwm_compositor::protocols::presentation_time::{PROTO_PRESENTATION, PresentationProtocol};
use hyperwm_compositor::protocols::single_pixel::{PROTO_SINGLE_PIXEL, SinglePixelProtocol};
use hyperwm_drm::syncobj::{
    DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT, drm_syncobj_create, drm_syncobj_handle_to_fd,
    drm_syncobj_query, drm_syncobj_timeline_signal,
};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig};
use hyperwm_protocols as server;
use hyperwm_test_client::client::linux_drm_syncobj_v1::{
    CcWpLinuxDrmSyncobjManagerV1, CcWpLinuxDrmSyncobjSurfaceV1, CcWpLinuxDrmSyncobjTimelineV1,
    WP_LINUX_DRM_SYNCOBJ_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::single_pixel_buffer_v1::{
    CcWpSinglePixelBufferManagerV1, WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{
    CcWlBuffer, CcWlCompositor, CcWlRegistry, CcWlSurface, WL_COMPOSITOR_INTERFACE,
};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_test_client::{Interface, Proxy};
use hyperwm_utils::memory::{Sp, make_unique, make_unique_cyclic};
use hyperwm_wayland_server::Display;

/// `wp_linux_drm_syncobj_manager_v1.error`.
const SURFACE_EXISTS: u32 = 0;
const INVALID_TIMELINE: u32 = 1;
/// `wp_linux_drm_syncobj_surface_v1.error`.
const NO_SURFACE: u32 = 1;
const NO_BUFFER: u32 = 3;
const NO_ACQUIRE_POINT: u32 = 4;
const NO_RELEASE_POINT: u32 = 5;
const CONFLICTING_POINTS: u32 = 6;

/// The in-process compositor on a mock DRM render node with syncobj support.
struct Env {
    display: Display,
    drm: Arc<MockDrm>,
    render: OwnedFd,
}

impl Env {
    fn new() -> Env {
        Env::with_nodes(true, false)
    }

    /// `render_syncobj`/`primary_syncobj`: the `sync_obj_support` flags of
    /// the compositor's render node and primary node.
    fn with_nodes(render_syncobj: bool, primary_syncobj: bool) -> Env {
        reset_bus();
        let drm = MockDrm::new(MockDrmConfig::single_output());
        let render = drm.open_render().expect("mock render node");
        let display = Display::create().expect("display");

        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        comp.drm_render_node.set(DrmInfo {
            fd: render.as_raw_fd(),
            syncobj_support: render_syncobj,
        });
        comp.drm.set(DrmInfo {
            fd: if primary_syncobj {
                render.as_raw_fd()
            } else {
                -1
            },
            syncobj_support: primary_syncobj,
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

        Env {
            display,
            drm,
            render,
        }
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

    /// Pumps both ends until the client got a protocol error: (object id,
    /// code, message).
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

    /// Pumps both ends once without a round trip.
    fn pump(&self, client: &Client) {
        dispatch_server(&self.display);
        let _ = client.tc.conn.read_events();
    }

    /// A timeline syncobj on the mock device: (the test's handle, an fd to
    /// import).
    fn new_timeline(&self) -> (u32, OwnedFd) {
        let handle = drm_syncobj_create(self.render.as_fd(), 0).expect("syncobj create");
        let fd = drm_syncobj_handle_to_fd(self.render.as_fd(), handle).expect("syncobj export");
        (handle, fd)
    }

    /// The last signaled point of a timeline.
    fn point_of(&self, handle: u32) -> u64 {
        drm_syncobj_query(self.render.as_fd(), &[handle]).expect("syncobj query")[0]
    }

    fn signal(&self, handle: u32, point: u64) {
        drm_syncobj_timeline_signal(self.render.as_fd(), &[handle], &[point])
            .expect("timeline signal");
    }
}

impl Drop for Env {
    fn drop(&mut self) {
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

struct Client {
    tc: TestClient,
    registry: Sp<CcWlRegistry>,
    globals: Vec<(u32, String, u32)>,
}

impl Client {
    fn bind(&self, interface: &'static Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    fn compositor(&self) -> Sp<CcWlCompositor> {
        CcWlCompositor::new(self.bind(&WL_COMPOSITOR_INTERFACE, 6))
    }

    fn syncobj_manager(&self) -> Sp<CcWpLinuxDrmSyncobjManagerV1> {
        CcWpLinuxDrmSyncobjManagerV1::new(self.bind(&WP_LINUX_DRM_SYNCOBJ_MANAGER_V1_INTERFACE, 1))
    }

    fn single_pixel(&self) -> Sp<CcWpSinglePixelBufferManagerV1> {
        CcWpSinglePixelBufferManagerV1::new(
            self.bind(&WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE, 1),
        )
    }
}

/// A surface with its server-side resource.
fn create_surface(
    env: &Env,
    client: &Client,
    compositor: &CcWlCompositor,
) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
    let proxy = compositor.send_create_surface().expect("create_surface");
    let id = proxy.id();
    let surface = CcWlSurface::new(proxy);
    env.roundtrip(client);
    let resource = client
        .tc
        .server_client
        .get_object(id)
        .expect("server surface");
    let server = WlSurfaceResource::from_resource(&resource);
    assert!(server.valid());
    (surface, server)
}

fn get_syncobj_surface(
    manager: &CcWpLinuxDrmSyncobjManagerV1,
    surface: &CcWlSurface,
) -> Sp<CcWpLinuxDrmSyncobjSurfaceV1> {
    CcWpLinuxDrmSyncobjSurfaceV1::new(manager.send_get_surface(surface).expect("get_surface"))
}

fn import_timeline(
    manager: &CcWpLinuxDrmSyncobjManagerV1,
    fd: &OwnedFd,
) -> Sp<CcWpLinuxDrmSyncobjTimelineV1> {
    CcWpLinuxDrmSyncobjTimelineV1::new(
        manager
            .send_import_timeline(fd.as_fd())
            .expect("import_timeline"),
    )
}

fn pixel_buffer(manager: &CcWpSinglePixelBufferManagerV1) -> Sp<CcWlBuffer> {
    CcWlBuffer::new(
        manager
            .send_create_u32_rgba_buffer(u32::MAX, 0, 0, u32::MAX)
            .expect("create_u32_rgba_buffer"),
    )
}

/// (hi, lo) of a 64-bit point.
fn split(point: u64) -> (u32, u32) {
    ((point >> 32) as u32, point as u32)
}

#[test]
fn protocol_uses_the_render_node_when_it_supports_syncobjs() {
    let env = Env::with_nodes(true, true);
    assert_eq!(PROTO_SYNC.pin().drm_fd(), env.render.as_raw_fd());
}

#[test]
fn protocol_falls_back_to_the_primary_node() {
    let env = Env::with_nodes(false, true);
    assert_eq!(PROTO_SYNC.pin().drm_fd(), env.render.as_raw_fd());
    assert_eq!(G_COMPOSITOR.pin().drm.get().fd, env.render.as_raw_fd());
}

#[test]
fn protocol_without_syncobj_support_has_no_drm_fd() {
    let env = Env::with_nodes(false, false);
    assert_eq!(PROTO_SYNC.pin().drm_fd(), -1);
    // The global still exists.
    let client = env.connect();
    assert!(
        client
            .globals
            .iter()
            .any(|(_, i, v)| i == "wp_linux_drm_syncobj_manager_v1" && *v == 1)
    );
}

#[test]
fn get_surface_twice_is_surface_exists() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let (surface, server) = create_surface(&env, &client, &compositor);

    let _first = get_syncobj_surface(&manager, &surface);
    env.roundtrip(&client);
    assert!(server.syncobj.valid());

    let _second = get_syncobj_surface(&manager, &surface);
    let manager_id = manager.proxy().expect("manager proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, manager_id);
    assert_eq!(code, SURFACE_EXISTS);
    assert_eq!(message, "Surface already has a syncobj attached");
}

#[test]
fn destroying_the_syncobj_surface_frees_the_slot() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let (surface, server) = create_surface(&env, &client, &compositor);

    let first = get_syncobj_surface(&manager, &surface);
    env.roundtrip(&client);
    assert!(server.syncobj.valid());
    first.send_destroy();
    env.roundtrip(&client);
    assert!(!server.syncobj.valid());

    let _second = get_syncobj_surface(&manager, &surface);
    env.roundtrip(&client);
    assert!(server.syncobj.valid());
    assert!(client.tc.conn.protocol_error().is_none());
}

#[test]
fn import_of_a_non_syncobj_fd_is_invalid_timeline() {
    let env = Env::new();
    let client = env.connect();
    let manager = client.syncobj_manager();
    let (reader, _writer) = rustix::pipe::pipe().expect("pipe");

    let timeline = import_timeline(&manager, &reader);
    let timeline_id = timeline.proxy().expect("timeline proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, timeline_id);
    assert_eq!(code, INVALID_TIMELINE);
    assert_eq!(message, "Timeline failed importing");
}

#[test]
fn import_of_a_timeline_succeeds() {
    let env = Env::new();
    let client = env.connect();
    let manager = client.syncobj_manager();
    let (_handle, fd) = env.new_timeline();
    let _timeline = import_timeline(&manager, &fd);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
}

#[test]
fn acquire_point_without_buffer_is_no_buffer() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let (surface, _server) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (_handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);

    syncobj.send_set_acquire_point(&timeline, 0, 1);
    surface.send_commit();
    let syncobj_id = syncobj.proxy().expect("proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, syncobj_id);
    assert_eq!(code, NO_BUFFER);
    assert_eq!(message, "Missing buffer");
}

#[test]
fn commit_without_points_and_without_buffer_is_fine() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let (surface, _server) = create_surface(&env, &client, &compositor);
    let _syncobj = get_syncobj_surface(&manager, &surface);
    surface.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
}

#[test]
fn buffer_without_acquire_point_is_no_acquire_point() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let pixels = client.single_pixel();
    let (surface, _server) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (_handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    let buffer = pixel_buffer(&pixels);

    syncobj.send_set_release_point(&timeline, 0, 2);
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_commit();
    let syncobj_id = syncobj.proxy().expect("proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, syncobj_id);
    assert_eq!(code, NO_ACQUIRE_POINT);
    assert_eq!(message, "Missing acquire timeline");
}

#[test]
fn buffer_without_release_point_is_no_release_point() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let pixels = client.single_pixel();
    let (surface, _server) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (_handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    let buffer = pixel_buffer(&pixels);

    syncobj.send_set_acquire_point(&timeline, 0, 1);
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_commit();
    let syncobj_id = syncobj.proxy().expect("proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, syncobj_id);
    assert_eq!(code, NO_RELEASE_POINT);
    assert_eq!(message, "Missing release timeline");
}

fn expect_conflict(acquire: u64, release: u64) {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let pixels = client.single_pixel();
    let (surface, _server) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (_handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    let buffer = pixel_buffer(&pixels);

    let (ahi, alo) = split(acquire);
    let (rhi, rlo) = split(release);
    syncobj.send_set_acquire_point(&timeline, ahi, alo);
    syncobj.send_set_release_point(&timeline, rhi, rlo);
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_commit();
    let syncobj_id = syncobj.proxy().expect("proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, syncobj_id);
    assert_eq!(code, CONFLICTING_POINTS);
    assert_eq!(
        message,
        "Acquire and release points are on the same timeline, and acquire >= release"
    );
}

#[test]
fn equal_points_on_one_timeline_conflict() {
    expect_conflict(5, 5);
}

#[test]
fn acquire_after_release_on_one_timeline_conflicts() {
    expect_conflict(7, 3);
}

#[test]
fn points_compare_as_64_bit_values() {
    // hi words decide: acquire (1 << 32) is after release 0xFFFFFFFF.
    expect_conflict(1 << 32, 0xFFFF_FFFF);
}

#[test]
fn set_point_after_the_surface_is_gone_is_no_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    // No server reference may keep the surface alive.
    let (surface, _) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (_handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    env.roundtrip(&client);

    surface.send_destroy();
    env.roundtrip(&client);
    syncobj.send_set_acquire_point(&timeline, 0, 1);
    let syncobj_id = syncobj.proxy().expect("proxy").id();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, syncobj_id);
    assert_eq!(code, NO_SURFACE);
    assert_eq!(message, "Surface is gone");
}

#[test]
fn set_release_point_after_the_surface_is_gone_is_no_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    // No server reference may keep the surface alive.
    let (surface, _) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (_handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    env.roundtrip(&client);

    surface.send_destroy();
    env.roundtrip(&client);
    syncobj.send_set_release_point(&timeline, 0, 2);
    let (_, code, _) = env.expect_error(&client);
    assert_eq!(code, NO_SURFACE);
}

#[test]
fn commit_waits_for_the_acquire_point_and_release_point_signals_on_release() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let pixels = client.single_pixel();
    let (surface, server) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    let buffer = pixel_buffer(&pixels);
    let releases = Rc::new(Cell::new(0u32));
    let r = releases.clone();
    buffer.set_release(move |_| r.set(r.get() + 1));

    syncobj.send_set_acquire_point(&timeline, 0, 1);
    syncobj.send_set_release_point(&timeline, 0, 2);
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_damage(0, 0, 1, 1);
    surface.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // The state waits in the queue behind the fence of point 1.
    assert!(!server.current.borrow().buffer.valid());
    assert_eq!(env.point_of(handle), 0);

    env.signal(handle, 1);
    env.roundtrip(&client);
    assert!(server.current.borrow().buffer.valid());
    assert!(server.current.borrow().updated.acquire);
    assert_eq!(server.current.borrow().acquire.point(), 1);
    // The release point is not signaled while the buffer is in use.
    assert_eq!(env.point_of(handle), 1);

    // Replacing the buffer releases it, which signals the release point.
    surface.send_attach(None, 0, 0);
    surface.send_commit();
    env.roundtrip(&client);
    env.pump(&client);
    assert!(!server.current.borrow().buffer.valid());
    assert_eq!(env.point_of(handle), 2);
    assert_eq!(releases.get(), 1);
}

#[test]
fn points_are_consumed_by_one_commit() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let manager = client.syncobj_manager();
    let pixels = client.single_pixel();
    let (surface, server) = create_surface(&env, &client, &compositor);
    let syncobj = get_syncobj_surface(&manager, &surface);
    let (handle, fd) = env.new_timeline();
    let timeline = import_timeline(&manager, &fd);
    let buffer = pixel_buffer(&pixels);

    env.signal(handle, 1);
    syncobj.send_set_acquire_point(&timeline, 0, 1);
    syncobj.send_set_release_point(&timeline, 0, 2);
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_commit();
    env.roundtrip(&client);
    // Point 1 was signaled before: the state applies at once.
    assert!(server.current.borrow().buffer.valid());

    // A commit without a new buffer and without points needs nothing.
    surface.send_commit();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // A new buffer without new points is an error: the points were consumed.
    let second = pixel_buffer(&pixels);
    surface.send_attach(Some(&second), 0, 0);
    surface.send_commit();
    let (_, code, _) = env.expect_error(&client);
    assert_eq!(code, NO_ACQUIRE_POINT);
}

#[test]
fn sync_point_state_default_is_invalid() {
    let state = DrmSyncPointState::default();
    assert!(!state.valid());
    assert_eq!(state.point(), 0);
    assert!(!state.timeline().valid());
    assert!(!state.committed());
}

#[test]
fn sync_point_state_on_a_mock_timeline() {
    let env = Env::new();
    let timeline = SyncTimeline::create(env.render.as_raw_fd());
    assert!(timeline.valid());

    let mut state = DrmSyncPointState::new(timeline.clone(), 3);
    assert!(state.valid());
    assert_eq!(state.point(), 3);
    assert!(state.timeline() == timeline.downgrade());
    assert!(!state.committed());

    // The waiter of an unsignaled point runs once the point is signaled.
    let fired = Rc::new(Cell::new(0u32));
    let f = fired.clone();
    let _waiter = state.add_waiter(Box::new(move || f.set(f.get() + 1)));
    assert!(state.committed());
    assert_eq!(fired.get(), 0);
    // Unsubmitted: the kernel's wait with WAIT_FOR_SUBMIT and no timeout times out.
    assert_eq!(
        timeline.check(3, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT),
        Some(false)
    );

    state.signal();
    assert_eq!(timeline.check(3, 0), Some(true));
    for _ in 0..10 {
        env.display.get_event_loop().dispatch(0).expect("dispatch");
        if fired.get() > 0 {
            break;
        }
    }
    assert_eq!(fired.get(), 1);

    // A signaled point exports as a sync_file.
    let fd = state.export_as_fd();
    assert!(fd.is_valid());

    // A releaser signals its point when dropped.
    let mut release = DrmSyncPointState::new(timeline.clone(), 5);
    let releaser = release.create_sync_release();
    assert_eq!(
        timeline.check(5, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT),
        Some(false)
    );
    drop(releaser);
    assert_eq!(timeline.check(5, 0), Some(true));

    // A second releaser is still created (the duplicate is only logged).
    let second = release.create_sync_release();
    assert!(second.valid());
}

#[test]
fn add_waiter_on_a_signaled_point_runs_at_once() {
    let env = Env::new();
    let timeline = SyncTimeline::create(env.render.as_raw_fd());
    assert!(timeline.valid());
    timeline.signal(4);

    let mut state = DrmSyncPointState::new(timeline, 4);
    let fired = Rc::new(Cell::new(false));
    let f = fired.clone();
    let waiter = state.add_waiter(Box::new(move || f.set(true)));
    assert!(fired.get());
    assert!(!waiter.valid());
    assert!(state.committed());
}
