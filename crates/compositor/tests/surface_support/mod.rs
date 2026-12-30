// HyperWM test support (unit surface-buffers): the in-process
// compositor of tests/surface_state.rs and tests/surface_protocols.rs. A
// display with the globals of wl_compositor and the protocols of
// surface-buffers, and clients over socketpairs (never the user's session).

// Each test target uses part of the support.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::rc::Rc;

use hyperwm_backend::buffer::buffer::{BufferBase, BufferType, IBuffer};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::protocols::content_type::{ContentTypeProtocol, PROTO_CONTENT_TYPE};
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
use hyperwm_compositor::protocols::fractional_scale::{FractionalScaleProtocol, PROTO_FRACTIONAL};
use hyperwm_compositor::protocols::presentation_time::{PROTO_PRESENTATION, PresentationProtocol};
use hyperwm_compositor::protocols::single_pixel::{PROTO_SINGLE_PIXEL, SinglePixelProtocol};
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, ICompositorBuffer, compositor_buffer_lock_base,
    compositor_buffer_locked_base, compositor_buffer_unlock_base,
};
use hyperwm_compositor::protocols::viewporter::{PROTO_VIEWPORT, ViewporterProtocol};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols as server;
use hyperwm_test_client::client::wayland::{CcWlBuffer, CcWlCompositor, CcWlRegistry, CcWlSurface};
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_test_client::{Interface, Proxy};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_unique, make_unique_cyclic};
use hyperwm_wayland_server::Display;

/// The in-process compositor: `G_COMPOSITOR` with a display and the
/// protocol globals; dropping it resets them in reverse order.
pub struct Env {
    pub display: Display,
}

impl Env {
    /// Creates the display, `G_COMPOSITOR` (configuration-only, so nothing
    /// touches the environment) and the globals: wl_compositor 6,
    /// wp_viewporter 1, wp_fractional_scale_manager_v1 1, wp_presentation 2,
    /// wp_single_pixel_buffer_manager_v1 1, wp_content_type_manager_v1 1
    /// (the versions the protocol manager binds).
    pub fn new() -> Env {
        reset_bus();
        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));

        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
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

    /// Connects a client and reads the globals.
    pub fn connect(&self) -> Client {
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        Client {
            tc,
            registry,
            globals,
        }
    }

    /// Pumps both ends of `client` until a round trip completes.
    pub fn roundtrip(&self, client: &Client) {
        client.tc.roundtrip(&self.display);
    }

    /// Pumps both ends until the client got a protocol error; returns
    /// (object id, code, message).
    pub fn expect_error(&self, client: &Client) -> (u32, u32, String) {
        for _ in 0..100 {
            dispatch_server(&self.display);
            let _ = client.tc.conn.read_events();
            if let Some(error) = client.tc.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }

    /// Dispatches pending server work and flushes, then reads on the client
    /// (no round trip, so nothing new is requested).
    pub fn pump(&self, client: &Client) {
        dispatch_server(&self.display);
        let _ = client.tc.conn.read_events();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        PROTO_CONTENT_TYPE.reset();
        PROTO_SINGLE_PIXEL.reset();
        PROTO_PRESENTATION.reset();
        PROTO_FRACTIONAL.reset();
        PROTO_VIEWPORT.reset();
        PROTO_COMPOSITOR.reset();
        G_COMPOSITOR.reset();
        self.display.destroy();
        reset_bus();
    }
}

/// A connected test client with its registry.
pub struct Client {
    pub tc: TestClient,
    pub registry: Sp<CcWlRegistry>,
    pub globals: Vec<(u32, String, u32)>,
}

impl Client {
    /// Binds the global `interface` at `version`.
    pub fn bind(&self, interface: &'static Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    /// The announced version of a global, by interface name.
    pub fn global_version(&self, name: &str) -> Option<u32> {
        self.globals
            .iter()
            .find(|(_, i, _)| i == name)
            .map(|(_, _, v)| *v)
    }

    /// Binds wl_compositor 6.
    pub fn compositor(&self) -> Sp<CcWlCompositor> {
        CcWlCompositor::new(self.bind(
            &hyperwm_test_client::client::wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ))
    }

    /// The server's object with a client-side id.
    pub fn server_object(&self, id: u32) -> hyperwm_wayland_server::Resource {
        self.tc.server_client.get_object(id).expect("server object")
    }
}

/// Creates a surface and returns the client wrapper and the server's
/// `WlSurfaceResource` (after a round trip).
pub fn create_surface(
    env: &Env,
    client: &Client,
    compositor: &CcWlCompositor,
) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
    let proxy = compositor.send_create_surface().expect("create_surface");
    let id = proxy.id();
    let surface = CcWlSurface::new(proxy);
    env.roundtrip(client);
    let server = WlSurfaceResource::from_resource(&client.server_object(id));
    assert!(server.valid(), "server surface");
    (surface, server)
}

/// Counts wl_buffer.release events on a client buffer.
pub fn count_releases(buffer: &CcWlBuffer) -> Rc<Cell<u32>> {
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    buffer.set_release(move |_| c.set(c.get() + 1));
    count
}

/// A buffer for tests of the reference counting and the surface state: an
/// `ICompositorBuffer` whose `send_release` is counted instead of reaching a client
/// (its wl_buffer resource stays null), synchronous or not.
pub struct TestBuffer {
    pub buffer_base: BufferBase,
    pub compositor_base: CompositorBufferBase,
    pub synchronous: bool,
    pub releases: Cell<u32>,
    pub lock_calls: Cell<u32>,
    pub unlock_calls: Cell<u32>,
    pub pixels: RefCell<Vec<u8>>,
    pub format: u32,
}

impl Object for TestBuffer {}
hyperwm_utils::impl_castable!(TestBuffer: dyn ICompositorBuffer, dyn IBuffer);

impl TestBuffer {
    pub fn new(synchronous: bool) -> TestBuffer {
        TestBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            synchronous,
            releases: Cell::new(0),
            lock_calls: Cell::new(0),
            unlock_calls: Cell::new(0),
            pixels: RefCell::new(Vec::new()),
            format: 0,
        }
    }
}

impl IBuffer for TestBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }

    fn caps(&self) -> u32 {
        0
    }

    fn type_(&self) -> BufferType {
        if self.synchronous {
            BufferType::Shm
        } else {
            BufferType::Dmabuf
        }
    }

    fn update(&self, _damage: &Region) {}

    fn is_synchronous(&self) -> bool {
        self.synchronous
    }

    fn good(&self) -> bool {
        true
    }

    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        let mut pixels = self.pixels.borrow_mut();
        let len = pixels.len();
        if len == 0 {
            return (std::ptr::null_mut(), 0, 0);
        }
        (pixels.as_mut_ptr(), self.format, len)
    }

    fn send_release(&self) {
        self.releases.set(self.releases.get() + 1);
    }

    fn lock(&self) {
        self.lock_calls.set(self.lock_calls.get() + 1);
        compositor_buffer_lock_base(self)
    }

    fn unlock(&self) {
        self.unlock_calls.set(self.unlock_calls.get() + 1);
        compositor_buffer_unlock_base(self)
    }

    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for TestBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// A texture for the surface state's texture paths (no renderer exists):
/// records `update` calls.
pub struct TestTexture {
    pub base: TextureBase,
    pub updates: RefCell<Vec<(u32, u32, Region)>>,
}

impl Object for TestTexture {}
hyperwm_utils::impl_castable!(TestTexture: dyn ITexture);

impl TestTexture {
    pub fn new(size: Vector2D, synchronous: bool) -> TestTexture {
        let base = TextureBase::default();
        base.size.set(size);
        base.is_synchronous.set(synchronous);
        TestTexture {
            base,
            updates: RefCell::new(Vec::new()),
        }
    }
}

impl ITexture for TestTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, drm_format: u32, _pixels: *mut u8, stride: u32, damage: &Region) {
        self.updates
            .borrow_mut()
            .push((drm_format, stride, damage.clone()));
    }

    fn ok(&self) -> bool {
        true
    }
}

/// A pipe for fence tests: (read end, write end).
pub fn pipe() -> (OwnedFd, OwnedFd) {
    rustix::pipe::pipe().expect("pipe")
}

/// The rectangles of a region as (x, y, w, h).
pub fn rects(region: &Region) -> Vec<(i32, i32, i32, i32)> {
    let mut out = Vec::new();
    region.for_each_rect(|b| out.push((b.x1, b.y1, b.x2 - b.x1, b.y2 - b.y1)));
    out.sort();
    out
}

/// A `Mut` value shared with closures.
pub fn shared<T>(value: T) -> Rc<Mut<T>> {
    Rc::new(Mut::new(value))
}
