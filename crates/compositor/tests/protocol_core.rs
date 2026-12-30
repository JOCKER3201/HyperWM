// HyperWM tests (unit protocol-core) of the core protocols
// (src/protocols/wayland_protocol.rs and src/protocols/core/) through clients
// on hyperwm-test-client's generated bindings over socketpairs, against an
// in-process display. Expected values come from wayland.xml (event and error
// codes, versions) and from the protocol rules (formats, names, version gates).

mod common;

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;

use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::BufferType;
use hyperwm_backend::output::output::{IOutput, OutputBase, SubpixelMode};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::devices::i_hid::HidCapabilityType;
use hyperwm_compositor::devices::i_keyboard::{IKeyboard, KeyboardBase};
use hyperwm_compositor::devices::i_pointer::PointerButtonEvent;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::cursor::cursor_shape_override_controller::override_controller;
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCallbackResource, WlRegionResource, WlSurfaceResource,
};
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataSourceResource};
use hyperwm_compositor::protocols::core::output::{
    WlOutputProtocol, WlOutputResource, proto_outputs,
};
use hyperwm_compositor::protocols::core::seat::{
    CursorSurfaceRole, PROTO_SEAT, SEAT_NAME, WlKeyboardResource, WlPointerResource, WlSeatResource,
};
use hyperwm_compositor::protocols::core::shm::{PROTO_SHM, WlShmBuffer};
use hyperwm_compositor::protocols::core::subcompositor::{PROTO_SUBCOMPOSITOR, SubsurfaceRole};
use hyperwm_compositor::protocols::types::data_device::IDataSource;
use hyperwm_compositor::protocols::types::surface_role::SurfaceRole;
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use hyperwm_protocols::wayland;
use hyperwm_test_client::Fixed;
use hyperwm_test_client::client::wayland as cw;
use hyperwm_test_client::client::wayland::{
    CcWlBuffer, CcWlCallback, CcWlCompositor, CcWlDataDevice, CcWlDataDeviceManager, CcWlDataOffer,
    CcWlDataSource, CcWlKeyboard, CcWlOutput, CcWlPointer, CcWlRegion, CcWlSeat, CcWlShm,
    CcWlShmPool, CcWlSubcompositor, CcWlSubsurface, CcWlSurface, CcWlTouch,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface};

use common::{BoundClient, Fixture, Globals};

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn events<T: 'static>() -> Rc<RefCell<Vec<T>>> {
    Rc::new(RefCell::new(Vec::new()))
}

fn compositor(f: &Fixture, c: &BoundClient, version: u32) -> Sp<CcWlCompositor> {
    let comp = CcWlCompositor::new(c.bind(&cw::WL_COMPOSITOR_INTERFACE, version));
    f.roundtrip(c);
    comp
}

/// Creates a surface and returns the client wrapper and the server's
/// resource.
fn surface(
    f: &Fixture,
    c: &BoundClient,
    comp: &CcWlCompositor,
) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
    let proxy = comp.send_create_surface().expect("create_surface");
    let id = proxy.id();
    let surf = CcWlSurface::new(proxy);
    f.roundtrip(c);
    let server = WlSurfaceResource::from_resource(&c.server_object(id).expect("server wl_surface"));
    assert!(server.valid());
    (surf, server)
}

fn subcompositor(f: &Fixture, c: &BoundClient) -> Sp<CcWlSubcompositor> {
    let sub = CcWlSubcompositor::new(c.bind(&cw::WL_SUBCOMPOSITOR_INTERFACE, 1));
    f.roundtrip(c);
    sub
}

/// A memfd of `size` bytes filled with `byte`.
fn memfd(size: usize, byte: u8) -> OwnedFd {
    let fd = rustix::fs::memfd_create("hyperwm-test-shm", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    let mut file = std::fs::File::from(fd);
    file.write_all(&vec![byte; size]).expect("fill memfd");
    OwnedFd::from(file)
}

fn shm(f: &Fixture, c: &BoundClient) -> (Sp<CcWlShm>, Rc<RefCell<Vec<u32>>>) {
    let shm = CcWlShm::new(c.bind(&cw::WL_SHM_INTERFACE, 2));
    let formats = events::<u32>();
    let fm = formats.clone();
    shm.set_format(move |_, fmt| fm.borrow_mut().push(fmt.0));
    f.roundtrip(c);
    (shm, formats)
}

/// An shm pool of `size` bytes and a buffer of `w`x`h` ARGB8888 in it.
fn shm_buffer(
    f: &Fixture,
    c: &BoundClient,
    shm: &CcWlShm,
    w: i32,
    h: i32,
) -> (Sp<CcWlShmPool>, Sp<CcWlBuffer>) {
    let size = (w * h * 4) as usize;
    let fd = memfd(size, 0x7f);
    let pool = CcWlShmPool::new(
        shm.send_create_pool(fd.as_fd(), size as i32)
            .expect("create_pool"),
    );
    let buffer = CcWlBuffer::new(
        pool.send_create_buffer(0, w, h, w * 4, cw::WlShmFormat::ARGB8888)
            .expect("create_buffer"),
    );
    f.roundtrip(c);
    (pool, buffer)
}

// ---------------------------------------------------------------------------
// IWaylandProtocol
// ---------------------------------------------------------------------------

/// A minimal protocol: counts binds and creates the wl_compositor wrapper.
struct CountingProtocol {
    base: WaylandProtocolBase,
    binds: Mut<Vec<(u32, u32)>>,
    resources: Mut<Vec<Sp<wayland::WlCompositor>>>,
}

impl Object for CountingProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(CountingProtocol: dyn IWaylandProtocol);

impl CountingProtocol {
    fn new(
        this: &Wp<CountingProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> CountingProtocol {
        CountingProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            binds: Mut::new(Vec::new()),
            resources: Mut::new(Vec::new()),
        }
    }
}

impl IWaylandProtocol for CountingProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        self.binds.push((ver, id));
        self.resources
            .push(wayland::WlCompositor::new(client, ver, id));
    }
}

#[test]
fn wayland_protocol_global_binds_and_removal() {
    let f = Fixture::new(Globals::default());
    let proto = make_unique_cyclic(|this| {
        CountingProtocol::new(this, &wayland::WL_COMPOSITOR_INTERFACE, 6, "counting")
    });
    assert!(proto.get_global().is_some());
    assert_eq!(proto.get_global().expect("global").get_version(), 6);

    let c = f.connect();
    let announced = c.global_version("wl_compositor");
    assert_eq!(announced, Some(6));
    let proxy = c.bind(&cw::WL_COMPOSITOR_INTERFACE, 4);
    f.roundtrip(&c);
    assert_eq!(proto.binds.get(), vec![(4, proxy.id())]);

    // remove_global: the registry hears global_remove, the global stays.
    let removed = events::<u32>();
    let r = removed.clone();
    c.registry
        .set_global_remove(move |_, name| r.borrow_mut().push(name));
    proto.remove_global();
    f.roundtrip(&c);
    assert_eq!(removed.borrow().len(), 1);
    assert!(proto.get_global().is_some());

    // on_display_destroy destroys the global and forgets it; a second call is harmless.
    proto.on_display_destroy();
    assert!(proto.get_global().is_none());
    proto.on_display_destroy();
    assert!(proto.get_global().is_none());
}

#[test]
fn wayland_protocol_destructor_withdraws_global() {
    let f = Fixture::new(Globals::default());
    let mut proto = make_unique_cyclic(|this| {
        CountingProtocol::new(this, &wayland::WL_COMPOSITOR_INTERFACE, 1, "counting")
    });
    let c = f.connect();
    assert_eq!(c.global_version("wl_compositor"), Some(1));
    let removed = events::<u32>();
    let r = removed.clone();
    c.registry
        .set_global_remove(move |_, name| r.borrow_mut().push(name));
    proto.reset();
    f.roundtrip(&c);
    assert_eq!(removed.borrow().len(), 1);
    let c2 = f.connect();
    assert_eq!(c2.global_version("wl_compositor"), None);
}

#[test]
fn wayland_protocol_failed_global_is_empty() {
    let f = Fixture::new(Globals::default());
    // A version above the interface's (wl_compositor 7 in wayland.xml) is refused by wl_global_create.
    let proto = make_unique_cyclic(|this| {
        CountingProtocol::new(this, &wayland::WL_COMPOSITOR_INTERFACE, 99, "too-new")
    });
    assert!(proto.get_global().is_none());
    let c = f.connect();
    assert_eq!(c.global_version("wl_compositor"), None);
}

#[test]
fn wayland_protocol_display_destroy_reaches_protocol() {
    let f = Fixture::new(Globals::default());
    let proto = make_unique_cyclic(|this| {
        CountingProtocol::new(this, &wayland::WL_COMPOSITOR_INTERFACE, 6, "counting")
    });
    assert!(proto.get_global().is_some());
    f.display.destroy();
    assert!(proto.get_global().is_none());
}

/// The fleet Desktop stubs (Fifo, CommitTiming, ColorManagement) build their
/// base instead of panicking, and their globals are announced with the
/// version asked for (each at or below the XML's interface version).
#[test]
fn wayland_protocol_desktop_stubs_build_their_base() {
    use hyperwm_compositor::protocols::color_management::ColorManagementProtocol;
    use hyperwm_compositor::protocols::commit_timing::CommitTimingProtocol;
    use hyperwm_compositor::protocols::fifo::FifoProtocol;
    use hyperwm_protocols::{color_management_v1, commit_timing_v1, fifo_v1};

    let f = Fixture::new(Globals::default());
    let fifo = make_unique_cyclic(|this| {
        FifoProtocol::new(this, &fifo_v1::WP_FIFO_MANAGER_V1_INTERFACE, 1, "Fifo")
    });
    let timing = make_unique_cyclic(|this| {
        CommitTimingProtocol::new(
            this,
            &commit_timing_v1::WP_COMMIT_TIMING_MANAGER_V1_INTERFACE,
            1,
            "CommitTiming",
        )
    });
    let color = make_unique_cyclic(|this| {
        ColorManagementProtocol::new(
            this,
            &color_management_v1::WP_COLOR_MANAGER_V1_INTERFACE,
            1,
            "ColorManagement",
        )
    });
    assert_eq!(fifo.get_global().expect("fifo global").get_version(), 1);
    assert_eq!(
        timing
            .get_global()
            .expect("commit timing global")
            .get_version(),
        1
    );
    assert_eq!(
        color
            .get_global()
            .expect("color management global")
            .get_version(),
        1
    );

    let c = f.connect();
    assert_eq!(c.global_version("wp_fifo_manager_v1"), Some(1));
    assert_eq!(c.global_version("wp_commit_timing_manager_v1"), Some(1));
    assert_eq!(c.global_version("wp_color_manager_v1"), Some(1));
}

// ---------------------------------------------------------------------------
// wl_compositor, wl_surface, wl_region, wl_callback
// ---------------------------------------------------------------------------

#[test]
fn compositor_creates_surfaces_and_emits_new_surface() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let created = events::<Sp<WlSurfaceResource>>();
    let cr = created.clone();
    let _l = PROTO_COMPOSITOR
        .pin()
        .events
        .new_surface
        .listen(move |s| cr.borrow_mut().push(s.clone()));

    let comp = compositor(&f, &c, 6);
    let (_surf, server) = surface(&f, &c, &comp);
    assert_eq!(created.borrow().len(), 1);
    assert!(created.borrow()[0] == server);
    assert!(server.good());
    assert!(server.client() == Some(c.tc.server_client.clone()));
    assert_eq!(server.role.pin().role(), SurfaceRole::Unassigned);
    assert_eq!(server.get_resource().version(), 6);
    assert!(server.self_.get() == server);

    let mut seen = 0;
    PROTO_COMPOSITOR.pin().for_each_surface(&mut |s| {
        assert!(s == server);
        seen += 1;
    });
    assert_eq!(seen, 1);
}

#[test]
fn surface_version_follows_compositor() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 4);
    let (_surf, server) = surface(&f, &c, &comp);
    assert_eq!(server.get_resource().version(), 4);
}

#[test]
fn surface_attach_offset_is_an_error_since_version_5() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, _server) = surface(&f, &c, &comp);
    surf.send_attach(None, 1, 0);
    let (object, code, message) = f.expect_error(&c);
    assert_eq!(object, surf.proxy().expect("proxy").id());
    assert_eq!(code, wayland::WlSurfaceError::INVALID_OFFSET.0);
    assert_eq!(message, "attach x and y must be 0 since version 5");
}

#[test]
fn surface_attach_offset_is_allowed_before_version_5() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 4);
    let (surf, server) = surface(&f, &c, &comp);
    surf.send_attach(None, 3, -4);
    f.roundtrip(&c);
    let pending = server.pending.borrow();
    assert!(pending.updated.buffer);
    assert!(pending.updated.offset);
    assert_eq!(pending.offset, Vector2D::new(3.0, -4.0));
    assert!(!pending.buffer.valid());
}

#[test]
fn surface_damage_ignores_empty_and_clamps_overflow() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);

    surf.send_damage(0, 0, 0, 10);
    surf.send_damage_buffer(0, 0, 10, -1);
    f.roundtrip(&c);
    assert!(!server.pending.borrow().updated.damage);
    assert!(server.pending.borrow().damage.empty());
    assert!(server.pending.borrow().buffer_damage.empty());

    surf.send_damage(1, 2, 3, 4);
    f.roundtrip(&c);
    assert!(server.pending.borrow().updated.damage);
    assert_eq!(
        server.pending.borrow().damage.get_extents(),
        CBox::new(1.0, 2.0, 3.0, 4.0)
    );

    // x + w beyond INT32_MAX is clamped to INT32_MAX.
    surf.send_damage_buffer(i32::MAX - 5, 0, 100, 1);
    f.roundtrip(&c);
    let extents = server.pending.borrow().buffer_damage.get_extents();
    assert_eq!(extents, CBox::new((i32::MAX - 5) as f64, 0.0, 5.0, 1.0));
}

#[test]
fn surface_buffer_scale_rules() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);

    // the same scale as pending changes nothing
    surf.send_set_buffer_scale(1);
    f.roundtrip(&c);
    assert!(!server.pending.borrow().updated.scale);

    surf.send_set_buffer_scale(2);
    f.roundtrip(&c);
    assert_eq!(server.pending.borrow().scale, 2);
    assert!(server.pending.borrow().updated.scale);
    assert!(server.pending.borrow().updated.damage);

    surf.send_set_buffer_scale(0);
    let (object, code, message) = f.expect_error(&c);
    assert_eq!(object, surf.proxy().expect("proxy").id());
    assert_eq!(code, wayland::WlSurfaceError::INVALID_SCALE.0);
    assert_eq!(message, "buffer scale must be positive");
}

#[test]
fn surface_buffer_transform_rules() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);

    surf.send_set_buffer_transform(cw::WlOutputTransform::NORMAL);
    f.roundtrip(&c);
    assert!(!server.pending.borrow().updated.transform);

    surf.send_set_buffer_transform(cw::WlOutputTransform::FLIPPED_270);
    f.roundtrip(&c);
    assert_eq!(
        server.pending.borrow().transform,
        wayland::WlOutputTransform::FLIPPED_270
    );
    assert!(server.pending.borrow().updated.transform);

    surf.send_set_buffer_transform(cw::WlOutputTransform(8));
    let (object, code, message) = f.expect_error(&c);
    assert_eq!(object, surf.proxy().expect("proxy").id());
    assert_eq!(code, wayland::WlSurfaceError::INVALID_TRANSFORM.0);
    assert_eq!(message, "invalid buffer transform");
}

#[test]
fn surface_offset_request() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    surf.send_offset(-7, 9);
    f.roundtrip(&c);
    assert!(server.pending.borrow().updated.offset);
    assert_eq!(server.pending.borrow().offset, Vector2D::new(-7.0, 9.0));
}

#[test]
fn region_add_and_subtract() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let proxy = comp.send_create_region().expect("create_region");
    let id = proxy.id();
    let region = CcWlRegion::new(proxy);
    region.send_add(0, 0, 10, 10);
    region.send_add(20, 0, 5, 5);
    region.send_subtract(5, 5, 10, 10);
    f.roundtrip(&c);
    let server = WlRegionResource::from_resource(&c.server_object(id).expect("server region"));
    assert!(server.valid());
    assert!(server.good());
    let r = server.region.get();
    assert!(r.contains_point(&Vector2D::new(1.0, 1.0)));
    assert!(r.contains_point(&Vector2D::new(21.0, 1.0)));
    assert!(!r.contains_point(&Vector2D::new(6.0, 6.0)));
    assert!(r.contains_point(&Vector2D::new(1.0, 8.0)));
    assert_eq!(r.get_extents(), CBox::new(0.0, 0.0, 25.0, 10.0));

    let weak = server.downgrade();
    drop(server);
    region.send_destroy();
    f.roundtrip(&c);
    assert!(c.server_object(id).is_none());
    assert!(weak.expired());
}

#[test]
fn surface_input_and_opaque_regions() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let region = CcWlRegion::new(comp.send_create_region().expect("create_region"));
    region.send_add(0, 0, 4, 4);

    surf.send_set_input_region(Some(&region));
    surf.send_set_opaque_region(Some(&region));
    f.roundtrip(&c);
    {
        let pending = server.pending.borrow();
        assert!(pending.updated.input);
        assert!(pending.updated.opaque);
        assert!(!pending.input_is_infinite);
        assert_eq!(pending.input.get_extents(), CBox::new(0.0, 0.0, 4.0, 4.0));
        assert_eq!(pending.opaque.get_extents(), CBox::new(0.0, 0.0, 4.0, 4.0));
    }

    surf.send_set_input_region(None);
    surf.send_set_opaque_region(None);
    f.roundtrip(&c);
    let pending = server.pending.borrow();
    assert!(pending.input_is_infinite);
    assert!(pending.input.empty());
    assert!(pending.opaque.empty());
}

#[test]
fn surface_frame_callbacks_are_sent_once() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let done = events::<u32>();
    let d = done.clone();
    let callback = CcWlCallback::new(surf.send_frame().expect("frame"));
    callback.set_done(move |_, time| d.borrow_mut().push(time));
    f.roundtrip(&c);
    assert!(server.pending.borrow().updated.frame);
    assert_eq!(server.pending.borrow().callbacks.len(), 1);
    let cb = server.pending.borrow().callbacks[0].clone();
    assert!(cb.good());

    // wl_callback.done carries the time in milliseconds, truncated to 32 bits.
    cb.send(&std::time::Duration::from_millis(0x1_0000_0005));
    f.roundtrip(&c);
    assert_eq!(*done.borrow(), vec![5]);
    assert!(!cb.good());
    cb.send(&std::time::Duration::from_millis(9));
    f.roundtrip(&c);
    assert_eq!(done.borrow().len(), 1);
}

#[test]
fn callback_resource_without_client_resource_is_not_good() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let cb = WlCallbackResource::new(wayland::WlCallback::new(&c.tc.server_client, 1, 0));
    assert!(cb.good());
    let none = WlCallbackResource::new(Sp::null());
    assert!(!none.good());
    none.send(&std::time::Duration::from_millis(1));
}

#[test]
fn surface_commit_with_frame_callback_reaches_current_state() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let commits = Rc::new(Cell::new(0));
    let cm = commits.clone();
    let _l = server.events.commit.listen(move |_| cm.set(cm.get() + 1));
    let precommits = Rc::new(Cell::new(0));
    let pc = precommits.clone();
    let _p = server
        .events
        .precommit
        .listen(move |_| pc.set(pc.get() + 1));
    let queued = Rc::new(Cell::new(0));
    let q = queued.clone();
    let _s = server
        .events
        .state_commit
        .listen(move |_| q.set(q.get() + 1));

    let done = events::<u32>();
    let d = done.clone();
    let callback = CcWlCallback::new(surf.send_frame().expect("frame"));
    callback.set_done(move |_, time| d.borrow_mut().push(time));
    surf.send_commit();
    f.roundtrip(&c);
    assert_eq!(precommits.get(), 1);
    assert_eq!(queued.get(), 1);
    assert_eq!(commits.get(), 1);
    assert_eq!(server.current.borrow().callbacks.len(), 1);
    assert!(server.pending.borrow().callbacks.is_empty());

    server.frame(&std::time::Duration::from_millis(42));
    f.roundtrip(&c);
    assert_eq!(*done.borrow(), vec![42]);
    assert!(server.current.borrow().callbacks.is_empty());
}

#[test]
fn surface_null_buffer_commit_unmaps_unassigned_surface() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    server.map();
    assert!(server.mapped.get());
    surf.send_attach(None, 0, 0);
    surf.send_commit();
    f.roundtrip(&c);
    assert!(!server.mapped.get());
}

#[test]
fn surface_map_sends_pending_frame_callbacks() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let done = events::<u32>();
    let d = done.clone();
    let callback = CcWlCallback::new(surf.send_frame().expect("frame"));
    callback.set_done(move |_, time| d.borrow_mut().push(time));
    surf.send_commit();
    f.roundtrip(&c);
    server.map();
    server.map(); // a second map does nothing
    f.roundtrip(&c);
    assert_eq!(done.borrow().len(), 1);
    server.unmap();
    assert!(!server.mapped.get());
}

#[test]
fn surface_invalid_size_for_a_role() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (shm, _) = shm(&f, &c);
    let (parent, _) = surface(&f, &c, &comp);
    let (child, child_server) = surface(&f, &c, &comp);
    let sub = subcompositor(&f, &c);
    let _subsurface = CcWlSubsurface::new(
        sub.send_get_subsurface(&child, &parent)
            .expect("get_subsurface"),
    );
    f.roundtrip(&c);
    assert_eq!(child_server.role.pin().role(), SurfaceRole::Subsurface);

    let (_pool, buffer) = shm_buffer(&f, &c, &shm, 15, 15);
    child.send_set_buffer_scale(2);
    child.send_attach(Some(&buffer), 0, 0);
    child.send_commit();
    let (object, code, message) = f.expect_error(&c);
    assert_eq!(object, child.proxy().expect("proxy").id());
    assert_eq!(code, wayland::WlSurfaceError::INVALID_SIZE.0);
    assert_eq!(
        message,
        "buffer size is not an integer multiple of the buffer scale"
    );
}

#[test]
fn surface_attach_shm_buffer_sizes_and_damage() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (shm, _) = shm(&f, &c);
    let (surf, server) = surface(&f, &c, &comp);
    let (_pool, buffer) = shm_buffer(&f, &c, &shm, 8, 4);
    surf.send_attach(Some(&buffer), 0, 0);
    f.roundtrip(&c);
    {
        let pending = server.pending.borrow();
        assert!(pending.buffer.valid());
        assert_eq!(pending.buffer_size, Vector2D::new(8.0, 4.0));
        assert_eq!(pending.size, Vector2D::new(8.0, 4.0));
        // a new buffer size damages the whole buffer
        assert!(pending.updated.damage);
        assert_eq!(
            pending.buffer_damage.get_extents(),
            CBox::new(0.0, 0.0, 8.0, 4.0)
        );
    }

    surf.send_set_buffer_scale(2);
    surf.send_set_buffer_transform(cw::WlOutputTransform::_90);
    surf.send_damage(0, 0, 100, 100);
    surf.send_commit();
    f.roundtrip(&c);
    // transformed by 90 degrees and divided by the scale: 4x8 / 2
    assert_eq!(server.current.borrow().size, Vector2D::new(2.0, 4.0));
    assert_eq!(server.current.borrow().buffer_size, Vector2D::new(8.0, 4.0));
}

#[test]
fn surface_destroy_request_and_disconnect() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _l = server.events.destroy.listen(move |_| d.set(d.get() + 1));
    let unmaps = Rc::new(Cell::new(0));
    let u = unmaps.clone();
    let _u = server.events.unmap.listen(move |_| u.set(u.get() + 1));
    server.map();
    let weak = server.downgrade();
    drop(server);

    surf.send_destroy();
    f.roundtrip(&c);
    assert_eq!(unmaps.get(), 1);
    // destroy() emits it, then the destructor once more (both are emitted)
    assert_eq!(destroys.get(), 2);
    assert!(weak.expired());
    assert_eq!(PROTO_COMPOSITOR.pin().surfaces_len(), 0);

    // a disconnecting client destroys its surfaces too
    let c2 = f.connect();
    let comp2 = compositor(&f, &c2, 6);
    let (_surf2, server2) = surface(&f, &c2, &comp2);
    let weak2 = server2.downgrade();
    drop(server2);
    assert_eq!(PROTO_COMPOSITOR.pin().surfaces_len(), 1);
    c2.tc.server_client.destroy();
    assert!(weak2.expired());
    assert_eq!(PROTO_COMPOSITOR.pin().surfaces_len(), 0);
}

#[test]
fn surface_preferred_scale_and_transform_events() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let scales = events::<i32>();
    let s = scales.clone();
    surf.set_preferred_buffer_scale(move |_, factor| s.borrow_mut().push(factor));
    let transforms = events::<u32>();
    let t = transforms.clone();
    surf.set_preferred_buffer_transform(move |_, tr| t.borrow_mut().push(tr.0));

    server.send_preferred_scale(2);
    server.send_preferred_scale(2);
    server.send_preferred_scale(3);
    server.send_preferred_transform(wayland::WlOutputTransform::_90);
    server.send_preferred_transform(wayland::WlOutputTransform::_90);
    f.roundtrip(&c);
    assert_eq!(*scales.borrow(), vec![2, 3]);
    assert_eq!(*transforms.borrow(), vec![1]);

    // unmapping forgets the last values
    server.map();
    server.unmap();
    server.send_preferred_scale(3);
    f.roundtrip(&c);
    assert_eq!(*scales.borrow(), vec![2, 3, 3]);

    // before version 6 the events do not exist
    let comp5 = compositor(&f, &c, 5);
    let (surf5, server5) = surface(&f, &c, &comp5);
    let scales5 = events::<i32>();
    let s5 = scales5.clone();
    surf5.set_preferred_buffer_scale(move |_, factor| s5.borrow_mut().push(factor));
    server5.send_preferred_scale(2);
    f.roundtrip(&c);
    assert!(scales5.borrow().is_empty());
}

#[test]
fn surface_error_helper_posts_protocol_error() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    server.error(7, "custom error");
    let (object, code, message) = f.expect_error(&c);
    assert_eq!(object, surf.proxy().expect("proxy").id());
    assert_eq!(code, 7);
    assert_eq!(message, "custom error");
}

// ---------------------------------------------------------------------------
// wl_subcompositor, wl_subsurface
// ---------------------------------------------------------------------------

#[test]
fn subsurface_creation_role_and_new_subsurface_event() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let sub = subcompositor(&f, &c);
    let (parent, parent_server) = surface(&f, &c, &comp);
    let (child, child_server) = surface(&f, &c, &comp);
    let created = Rc::new(Cell::new(0));
    let cr = created.clone();
    let _l = parent_server
        .events
        .new_subsurface
        .listen(move |_| cr.set(cr.get() + 1));

    let subsurface = CcWlSubsurface::new(
        sub.send_get_subsurface(&child, &parent)
            .expect("get_subsurface"),
    );
    f.roundtrip(&c);
    assert_eq!(created.get(), 1);
    assert_eq!(child_server.role.pin().role(), SurfaceRole::Subsurface);
    let role =
        hyperwm_utils::memory::dynamic_pointer_cast::<SubsurfaceRole, _>(&child_server.role.get());
    let server_sub = role.subsurface.lock();
    assert!(server_sub.valid());
    assert!(server_sub.good());
    assert!(server_sub.surface == child_server);
    assert!(server_sub.parent == parent_server);
    assert_eq!(server_sub.z_index.get(), 1);
    assert!(!server_sub.sync.get());
    assert_eq!(parent_server.subsurfaces.len(), 1);

    subsurface.send_set_sync();
    f.roundtrip(&c);
    assert!(server_sub.sync.get());
    subsurface.send_set_desync();
    f.roundtrip(&c);
    assert!(!server_sub.sync.get());

    subsurface.send_set_position(5, 6);
    f.roundtrip(&c);
    assert_eq!(server_sub.position.get(), Vector2D::new(5.0, 6.0));
    assert!(parent_server.pending.borrow().updated.subsurface_placement);
    assert_eq!(server_sub.pos_relative_to_parent(), Vector2D::new(5.0, 6.0));
    assert!(server_sub.t1_parent() == parent_server);

    // destroying the subsurface unlinks it and resets the child's role
    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _d = server_sub
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    let weak = server_sub.downgrade();
    drop(server_sub);
    drop(role);
    subsurface.send_destroy();
    f.roundtrip(&c);
    assert!(weak.expired());
    assert!(destroys.get() >= 1);
    assert_eq!(parent_server.subsurfaces.len(), 0);
    assert_eq!(child_server.role.pin().role(), SurfaceRole::Unassigned);
}

#[test]
fn subsurface_errors() {
    // surface == parent
    {
        let f = Fixture::new(Globals::surface());
        let c = f.connect();
        let comp = compositor(&f, &c, 6);
        let sub = subcompositor(&f, &c);
        let (a, _) = surface(&f, &c, &comp);
        let _s = sub.send_get_subsurface(&a, &a);
        let (object, code, message) = f.expect_error(&c);
        assert_eq!(object, sub.proxy().expect("proxy").id());
        assert_eq!(code, wayland::WlSubcompositorError::BAD_PARENT.0);
        assert_eq!(
            message,
            "Parent surface must be different from the child surface"
        );
    }
    // a surface with a role
    {
        let f = Fixture::new(Globals::surface());
        let c = f.connect();
        let comp = compositor(&f, &c, 6);
        let sub = subcompositor(&f, &c);
        let (a, _) = surface(&f, &c, &comp);
        let (b, _) = surface(&f, &c, &comp);
        let (d, _) = surface(&f, &c, &comp);
        let _s1 = sub.send_get_subsurface(&a, &b);
        let _s2 = sub.send_get_subsurface(&a, &d);
        let (object, code, message) = f.expect_error(&c);
        assert_eq!(object, sub.proxy().expect("proxy").id());
        assert_eq!(code, wayland::WlSubcompositorError::BAD_SURFACE.0);
        assert_eq!(message, "Surface already has a different role");
    }
    // the child is the parent's tier-1 parent
    {
        let f = Fixture::new(Globals::surface());
        let c = f.connect();
        let comp = compositor(&f, &c, 6);
        let sub = subcompositor(&f, &c);
        let (root, _) = surface(&f, &c, &comp);
        let (child, _) = surface(&f, &c, &comp);
        let _s1 = sub.send_get_subsurface(&child, &root);
        f.roundtrip(&c);
        let _s2 = sub.send_get_subsurface(&root, &child);
        let (object, code, message) = f.expect_error(&c);
        assert_eq!(object, sub.proxy().expect("proxy").id());
        assert_eq!(code, wayland::WlSubcompositorError::BAD_PARENT.0);
        assert_eq!(message, "Bad parent, t1 parent == surf");
    }
    // place_above with a surface that is neither the parent nor a sibling
    {
        let f = Fixture::new(Globals::surface());
        let c = f.connect();
        let comp = compositor(&f, &c, 6);
        let sub = subcompositor(&f, &c);
        let (parent, _) = surface(&f, &c, &comp);
        let (child, _) = surface(&f, &c, &comp);
        let (stranger, _) = surface(&f, &c, &comp);
        let s = CcWlSubsurface::new(
            sub.send_get_subsurface(&child, &parent)
                .expect("get_subsurface"),
        );
        f.roundtrip(&c);
        s.send_place_above(&stranger);
        let (object, code, message) = f.expect_error(&c);
        assert_eq!(object, s.proxy().expect("proxy").id());
        assert_eq!(code, wayland::WlSubsurfaceError::BAD_SURFACE.0);
        assert_eq!(message, "Invalid surface in placeAbove");
    }
    // place_below with itself
    {
        let f = Fixture::new(Globals::surface());
        let c = f.connect();
        let comp = compositor(&f, &c, 6);
        let sub = subcompositor(&f, &c);
        let (parent, _) = surface(&f, &c, &comp);
        let (child, _) = surface(&f, &c, &comp);
        let s = CcWlSubsurface::new(
            sub.send_get_subsurface(&child, &parent)
                .expect("get_subsurface"),
        );
        f.roundtrip(&c);
        s.send_place_below(&child);
        let (object, code, message) = f.expect_error(&c);
        assert_eq!(object, s.proxy().expect("proxy").id());
        assert_eq!(code, wayland::WlSubsurfaceError::BAD_SURFACE.0);
        assert_eq!(message, "Invalid surface in placeBelow");
    }
}

#[test]
fn subsurface_stacking_and_breadth_first_order() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let sub = subcompositor(&f, &c);
    let (parent, parent_server) = surface(&f, &c, &comp);
    let (a, a_server) = surface(&f, &c, &comp);
    let (b, b_server) = surface(&f, &c, &comp);
    let (below, below_server) = surface(&f, &c, &comp);
    let _sa = CcWlSubsurface::new(sub.send_get_subsurface(&a, &parent).expect("a"));
    let sb = CcWlSubsurface::new(sub.send_get_subsurface(&b, &parent).expect("b"));
    let sbelow = CcWlSubsurface::new(sub.send_get_subsurface(&below, &parent).expect("below"));
    f.roundtrip(&c);

    sbelow.send_place_below(&parent);
    f.roundtrip(&c);
    // b above a: placed directly above a
    sb.send_place_above(&a);
    f.roundtrip(&c);

    let mut order = Vec::new();
    parent_server.breadthfirst(&mut |s, _| order.push(s));
    assert_eq!(order.len(), 4);
    assert!(order[0] == below_server);
    assert!(order[1] == parent_server);
    assert!(order[2] == a_server);
    assert!(order[3] == b_server);

    // sort_subsurfaces keeps negative indices negative and renumbers -1, 0, 1
    let z: Vec<i32> = parent_server
        .subsurfaces
        .snapshot()
        .iter()
        .map(|s| s.pin().z_index.get())
        .collect();
    assert_eq!(z, vec![-1, 0, 1]);
}

#[test]
fn surface_at_extends_and_visible_subsurfaces() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let sub = subcompositor(&f, &c);
    let (parent, parent_server) = surface(&f, &c, &comp);
    let (child, child_server) = surface(&f, &c, &comp);
    let s = CcWlSubsurface::new(sub.send_get_subsurface(&child, &parent).expect("child"));
    s.send_set_position(50, 50);
    f.roundtrip(&c);

    parent_server.current.borrow_mut().size = Vector2D::new(100.0, 100.0);
    assert!(!parent_server.has_visible_subsurface());
    child_server.current.borrow_mut().size = Vector2D::new(100.0, 20.0);
    assert!(parent_server.has_visible_subsurface());

    assert_eq!(parent_server.extends(), CBox::new(0.0, 0.0, 150.0, 100.0));

    let (found, local) = parent_server.at(&Vector2D::new(60.0, 60.0), false);
    assert!(found == child_server);
    assert_eq!(local, Vector2D::new(10.0, 10.0));
    let (found, local) = parent_server.at(&Vector2D::new(10.0, 90.0), false);
    assert!(found == parent_server);
    assert_eq!(local, Vector2D::new(10.0, 90.0));
    let (found, _) = parent_server.at(&Vector2D::new(140.0, 90.0), false);
    assert!(found.is_null());

    let first = parent_server.find_first_preorder(&mut |s| s == child_server);
    assert!(first == child_server);
    let none = parent_server.find_first_preorder(&mut |_| false);
    assert!(none.is_null());
}

#[test]
fn subcompositor_destroy_request_removes_manager() {
    let f = Fixture::new(Globals::surface());
    let c = f.connect();
    let sub = subcompositor(&f, &c);
    let id = sub.proxy().expect("proxy").id();
    assert!(c.server_object(id).is_some());
    sub.send_destroy();
    f.roundtrip(&c);
    assert!(c.server_object(id).is_none());
    assert_eq!(PROTO_SUBCOMPOSITOR.pin().managers_len(), 0);
}

// ---------------------------------------------------------------------------
// wl_shm
// ---------------------------------------------------------------------------

#[test]
fn shm_announces_formats() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::default()
    });
    let c = f.connect();
    let (_shm, formats) = shm(&f, &c);
    // ARGB8888 and XRGB8888, then the DRM fourccs XB24, AB24, XR30, AR30, XB30, AB30
    let fourcc = |s: &[u8; 4]| u32::from_le_bytes(*s);
    assert_eq!(
        *formats.borrow(),
        vec![
            0,
            1,
            fourcc(b"XB24"),
            fourcc(b"AB24"),
            fourcc(b"XR30"),
            fourcc(b"AR30"),
            fourcc(b"XB30"),
            fourcc(b"AB30")
        ]
    );
}

#[test]
fn shm_pool_and_buffer_creation() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::default()
    });
    let c = f.connect();
    let (shm, _) = shm(&f, &c);
    let (pool, buffer) = shm_buffer(&f, &c, &shm, 4, 2);
    let id = buffer.proxy().expect("proxy").id();
    let resource = WlBufferResource::from_resource(&c.server_object(id).expect("server wl_buffer"));
    assert!(resource.valid());
    let server_buffer = resource.buffer.get().lock();
    assert!(server_buffer.valid());
    assert!(server_buffer.good());
    assert_eq!(server_buffer.type_(), BufferType::Shm);
    assert!(server_buffer.is_synchronous());
    assert_eq!(
        server_buffer.buffer_base().size.get(),
        Vector2D::new(4.0, 2.0)
    );
    let attrs = server_buffer.shm();
    assert!(attrs.success);
    assert_eq!(attrs.stride, 16);
    assert_eq!(attrs.offset, 0);
    assert_eq!(attrs.size, Vector2D::new(4.0, 2.0));
    // ARGB8888 is AR24 in DRM terms
    assert_eq!(attrs.format, u32::from_le_bytes(*b"AR24"));
    assert!(!server_buffer.compositor_buffer_base().opaque.get());
    let (data, fmt, len) = server_buffer.begin_data_ptr(0);
    assert!(!data.is_null());
    assert_eq!(fmt, 0);
    assert_eq!(len, 32);
    // SAFETY: the pool maps 32 bytes the client filled with 0x7f.
    assert_eq!(unsafe { *data }, 0x7f);
    let shm_buffer = hyperwm_utils::memory::dynamic_pointer_cast::<WlShmBuffer, _>(&server_buffer);
    assert!(shm_buffer.valid());
    assert_eq!(PROTO_SHM.pin().buffers_len(), 1);

    // wl_buffer.destroy drops the shm buffer
    drop(shm_buffer);
    drop(server_buffer);
    buffer.send_destroy();
    f.roundtrip(&c);
    assert_eq!(PROTO_SHM.pin().buffers_len(), 0);

    pool.send_destroy();
    f.roundtrip(&c);
    assert_eq!(PROTO_SHM.pin().pools_len(), 0);
}

#[test]
fn shm_xrgb_buffer_is_opaque() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::default()
    });
    let c = f.connect();
    let (shm, _) = shm(&f, &c);
    let fd = memfd(64, 0);
    let pool = CcWlShmPool::new(shm.send_create_pool(fd.as_fd(), 64).expect("pool"));
    let buffer = CcWlBuffer::new(
        pool.send_create_buffer(0, 4, 4, 16, cw::WlShmFormat::XRGB8888)
            .expect("buffer"),
    );
    f.roundtrip(&c);
    let id = buffer.proxy().expect("proxy").id();
    let resource = WlBufferResource::from_resource(&c.server_object(id).expect("server wl_buffer"));
    assert!(
        resource
            .buffer
            .get()
            .lock()
            .compositor_buffer_base()
            .opaque
            .get()
    );
}

fn expect_shm_error(
    f: &Fixture,
    c: &BoundClient,
    object: u32,
    code: wayland::WlShmError,
    message: &str,
) {
    let (o, cd, m) = f.expect_error(c);
    assert_eq!(o, object);
    assert_eq!(cd, code.0);
    assert_eq!(m, message);
}

#[test]
fn shm_pool_errors() {
    // size 0
    {
        let f = Fixture::new(Globals {
            shm: true,
            ..Globals::default()
        });
        let c = f.connect();
        let (shm, _) = shm(&f, &c);
        let fd = memfd(16, 0);
        let _pool = shm.send_create_pool(fd.as_fd(), 0);
        let id = shm.proxy().expect("proxy").id();
        expect_shm_error(
            &f,
            &c,
            id,
            wayland::WlShmError::INVALID_STRIDE,
            "The pool size is invalid or the file is not big enough for it",
        );
        assert_eq!(PROTO_SHM.pin().pools_len(), 0);
    }
    // file smaller than the pool
    {
        let f = Fixture::new(Globals {
            shm: true,
            ..Globals::default()
        });
        let c = f.connect();
        let (shm, _) = shm(&f, &c);
        let fd = memfd(16, 0);
        let _pool = shm.send_create_pool(fd.as_fd(), 32);
        let id = shm.proxy().expect("proxy").id();
        expect_shm_error(
            &f,
            &c,
            id,
            wayland::WlShmError::INVALID_STRIDE,
            "The pool size is invalid or the file is not big enough for it",
        );
    }
    // shrinking
    {
        let f = Fixture::new(Globals {
            shm: true,
            ..Globals::default()
        });
        let c = f.connect();
        let (shm, _) = shm(&f, &c);
        let fd = memfd(64, 0);
        let pool = CcWlShmPool::new(shm.send_create_pool(fd.as_fd(), 64).expect("pool"));
        f.roundtrip(&c);
        pool.send_resize(32);
        let id = pool.proxy().expect("proxy").id();
        expect_shm_error(
            &f,
            &c,
            id,
            wayland::WlShmError::INVALID_FD,
            "Shrinking a shm pool is illegal",
        );
    }
    // growing beyond the file
    {
        let f = Fixture::new(Globals {
            shm: true,
            ..Globals::default()
        });
        let c = f.connect();
        let (shm, _) = shm(&f, &c);
        let fd = memfd(64, 0);
        let pool = CcWlShmPool::new(shm.send_create_pool(fd.as_fd(), 64).expect("pool"));
        f.roundtrip(&c);
        pool.send_resize(128);
        let id = pool.proxy().expect("proxy").id();
        expect_shm_error(
            &f,
            &c,
            id,
            wayland::WlShmError::INVALID_STRIDE,
            "The pool size is invalid or the file is not big enough for it",
        );
    }
}

#[test]
fn shm_pool_resize_grows_the_mapping() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::default()
    });
    let c = f.connect();
    let (shm, _) = shm(&f, &c);
    let fd = memfd(64, 0);
    let mut file = std::fs::File::from(fd.try_clone().expect("dup"));
    let pool = CcWlShmPool::new(shm.send_create_pool(fd.as_fd(), 32).expect("pool"));
    f.roundtrip(&c);
    pool.send_resize(64);
    // a buffer that needs the grown pool
    file.write_all(&[1u8; 64]).expect("write");
    let buffer = CcWlBuffer::new(
        pool.send_create_buffer(32, 2, 2, 8, cw::WlShmFormat::ARGB8888)
            .expect("buffer"),
    );
    f.roundtrip(&c);
    let id = buffer.proxy().expect("proxy").id();
    let resource = WlBufferResource::from_resource(&c.server_object(id).expect("server wl_buffer"));
    let server_buffer = resource.buffer.get().lock();
    assert!(server_buffer.good());
    assert_eq!(server_buffer.shm().offset, 32);
}

#[test]
fn shm_buffer_errors() {
    let cases: [(i32, i32, i32, i32, u32, wayland::WlShmError, &str); 4] = [
        (
            0,
            4,
            4,
            16,
            0x1234_5678,
            wayland::WlShmError::INVALID_FORMAT,
            "Format invalid",
        ),
        (
            -1,
            4,
            4,
            16,
            0,
            wayland::WlShmError::INVALID_STRIDE,
            "Invalid stride, w, h, or offset",
        ),
        (
            0,
            0,
            4,
            16,
            0,
            wayland::WlShmError::INVALID_STRIDE,
            "Invalid stride, w, h, or offset",
        ),
        (
            0,
            8,
            8,
            32,
            0,
            wayland::WlShmError::INVALID_STRIDE,
            "Buffer would exceed pool size or has an invalid stride",
        ),
    ];
    for (offset, w, h, stride, format, code, message) in cases {
        let f = Fixture::new(Globals {
            shm: true,
            ..Globals::default()
        });
        let c = f.connect();
        let (shm, _) = shm(&f, &c);
        let fd = memfd(64, 0);
        let pool = CcWlShmPool::new(shm.send_create_pool(fd.as_fd(), 64).expect("pool"));
        f.roundtrip(&c);
        let _buffer = pool.send_create_buffer(offset, w, h, stride, cw::WlShmFormat(format));
        let id = pool.proxy().expect("proxy").id();
        expect_shm_error(&f, &c, id, code, message);
        assert_eq!(PROTO_SHM.pin().buffers_len(), 0);
    }
}

#[test]
fn shm_release_removes_manager() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::default()
    });
    let c = f.connect();
    let (shm, _) = shm(&f, &c);
    assert_eq!(PROTO_SHM.pin().managers_len(), 1);
    shm.send_release();
    f.roundtrip(&c);
    assert_eq!(PROTO_SHM.pin().managers_len(), 0);
}

#[test]
fn shm_buffer_release_on_drop() {
    let f = Fixture::new(Globals {
        shm: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (shm, _) = shm(&f, &c);
    let (surf, server) = surface(&f, &c, &comp);
    let (_pool, buffer) = shm_buffer(&f, &c, &shm, 4, 4);
    let releases = Rc::new(Cell::new(0));
    let r = releases.clone();
    buffer.set_release(move |_| r.set(r.get() + 1));
    surf.send_attach(Some(&buffer), 0, 0);
    surf.send_commit();
    f.roundtrip(&c);
    assert!(server.current.borrow().buffer.valid());
    // attaching null and committing drops the reference: the shm buffer is released
    surf.send_attach(None, 0, 0);
    surf.send_commit();
    f.roundtrip(&c);
    assert!(!server.current.borrow().buffer.valid());
    assert_eq!(releases.get(), 1);
}

// ---------------------------------------------------------------------------
// wl_seat, wl_pointer, wl_keyboard, wl_touch
// ---------------------------------------------------------------------------

/// A bound wl_seat with the names and capabilities it announced.
type SeatEvents = (
    Sp<CcWlSeat>,
    Rc<RefCell<Vec<String>>>,
    Rc<RefCell<Vec<u32>>>,
);

/// Binds wl_seat at `version` and records its name and capabilities.
fn seat(f: &Fixture, c: &BoundClient, version: u32) -> SeatEvents {
    let seat = CcWlSeat::new(c.bind(&cw::WL_SEAT_INTERFACE, version));
    let names = events::<String>();
    let n = names.clone();
    seat.set_name(move |_, name| n.borrow_mut().push(name.to_owned()));
    let caps = events::<u32>();
    let cp = caps.clone();
    seat.set_capabilities(move |_, c| cp.borrow_mut().push(c.0));
    f.roundtrip(c);
    (seat, names, caps)
}

fn all_caps() -> u32 {
    HidCapabilityType::Keyboard as u32
        | HidCapabilityType::Pointer as u32
        | HidCapabilityType::Touch as u32
}

#[test]
fn seat_name_and_capabilities() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let (_seat, names, caps) = seat(&f, &c, 9);
    assert_eq!(*names.borrow(), vec![SEAT_NAME.to_owned()]);
    assert_eq!(SEAT_NAME, "HyperWM");
    assert_eq!(*caps.borrow(), vec![0]);

    PROTO_SEAT.pin().update_capabilities(
        HidCapabilityType::Keyboard as u32 | HidCapabilityType::Pointer as u32,
    );
    f.roundtrip(&c);
    // wl_seat.capability: pointer 1, keyboard 2, touch 4
    assert_eq!(*caps.borrow(), vec![0, 3]);
    // the same capabilities again send nothing
    PROTO_SEAT.pin().update_capabilities(
        HidCapabilityType::Keyboard as u32 | HidCapabilityType::Pointer as u32,
    );
    f.roundtrip(&c);
    assert_eq!(caps.borrow().len(), 2);
    PROTO_SEAT
        .pin()
        .update_capabilities(HidCapabilityType::Touch as u32 | HidCapabilityType::Tablet as u32);
    f.roundtrip(&c);
    assert_eq!(*caps.borrow(), vec![0, 3, 4]);

    // version 1 has no name event; a new seat resource gets the current capabilities
    let c1 = f.connect();
    let (_seat1, names1, caps1) = seat(&f, &c1, 1);
    assert!(names1.borrow().is_empty());
    assert_eq!(*caps1.borrow(), vec![4]);
}

#[test]
fn seat_resources_and_release() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let new_seats = Rc::new(Cell::new(0));
    let ns = new_seats.clone();
    let _l = PROTO_SEAT
        .pin()
        .events
        .new_seat_resource
        .listen(move |_| ns.set(ns.get() + 1));
    let (seat, _, _) = seat(&f, &c, 9);
    assert_eq!(new_seats.get(), 1);
    let seat_id = seat.proxy().expect("proxy").id();
    let server_seat = WlSeatResource::from_resource(c.server_object(seat_id).as_ref());
    assert!(server_seat.valid());
    assert!(server_seat.good());
    assert!(server_seat.client() == Some(c.tc.server_client.clone()));
    assert!(WlSeatResource::from_resource(None).is_null());

    let pointer = CcWlPointer::new(seat.send_get_pointer().expect("pointer"));
    let keyboard = CcWlKeyboard::new(seat.send_get_keyboard().expect("keyboard"));
    let touch = CcWlTouch::new(seat.send_get_touch().expect("touch"));
    f.roundtrip(&c);
    assert_eq!(server_seat.pointers.len(), 1);
    assert_eq!(server_seat.keyboards.len(), 1);
    assert_eq!(server_seat.touches.len(), 1);
    assert_eq!(PROTO_SEAT.pin().resource_counts(), (1, 1, 1, 1));
    let pointer_server = WlPointerResource::from_resource(
        &c.server_object(pointer.proxy().expect("proxy").id())
            .expect("pointer"),
    );
    assert!(pointer_server.valid());
    assert_eq!(pointer_server.version(), 9);
    assert!(
        PROTO_SEAT
            .pin()
            .seat_resource_for_client(&c.tc.server_client)
            == server_seat
    );

    pointer.send_release();
    keyboard.send_release();
    touch.send_release();
    f.roundtrip(&c);
    assert_eq!(PROTO_SEAT.pin().resource_counts(), (1, 0, 0, 0));

    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _d = server_seat
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    drop(server_seat);
    drop(pointer_server);
    seat.send_release();
    f.roundtrip(&c);
    // release emits destroy, then the destructor once more (both are emitted)
    assert_eq!(destroys.get(), 2);
    assert_eq!(PROTO_SEAT.pin().resource_counts(), (0, 0, 0, 0));
}

/// A seat, a pointer, a keyboard and a touch for one client, with a
/// surface of that client.
struct SeatEnv {
    f: Fixture,
    c: BoundClient,
    seat: Sp<CcWlSeat>,
    surf: Sp<CcWlSurface>,
    surf_server: Sp<WlSurfaceResource>,
}

fn seat_env(seat_manager: bool) -> SeatEnv {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager,
        ..Globals::surface()
    });
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (seat, _, _) = seat(&f, &c, 9);
    let (surf, surf_server) = surface(&f, &c, &comp);
    SeatEnv {
        f,
        c,
        seat,
        surf,
        surf_server,
    }
}

#[test]
fn pointer_events_follow_capabilities_and_versions() {
    let e = seat_env(true);
    let pointer = CcWlPointer::new(e.seat.send_get_pointer().expect("pointer"));
    let log = events::<String>();
    let l = log.clone();
    pointer.set_enter(move |_, serial, _, x, y| {
        l.borrow_mut().push(format!(
            "enter {} {} {}",
            serial != 0,
            x.to_f64(),
            y.to_f64()
        ))
    });
    let l = log.clone();
    pointer.set_leave(move |_, _, _| l.borrow_mut().push("leave".to_owned()));
    let l = log.clone();
    pointer.set_motion(move |_, time, x, y| {
        l.borrow_mut()
            .push(format!("motion {time} {} {}", x.to_f64(), y.to_f64()))
    });
    let l = log.clone();
    pointer.set_button(move |_, _, time, button, state| {
        l.borrow_mut()
            .push(format!("button {time} {button} {}", state.0))
    });
    let l = log.clone();
    pointer.set_axis(move |_, time, axis, value| {
        l.borrow_mut()
            .push(format!("axis {time} {} {}", axis.0, value.to_f64()))
    });
    let l = log.clone();
    pointer.set_frame(move |_| l.borrow_mut().push("frame".to_owned()));
    let l = log.clone();
    pointer.set_axis_source(move |_, s| l.borrow_mut().push(format!("source {}", s.0)));
    let l = log.clone();
    pointer
        .set_axis_stop(move |_, time, axis| l.borrow_mut().push(format!("stop {time} {}", axis.0)));
    let l = log.clone();
    pointer.set_axis_discrete(move |_, axis, d| {
        l.borrow_mut().push(format!("discrete {} {d}", axis.0))
    });
    let l = log.clone();
    pointer.set_axis_value120(move |_, axis, v| {
        l.borrow_mut().push(format!("value120 {} {v}", axis.0))
    });
    let l = log.clone();
    pointer.set_axis_relative_direction(move |_, axis, d| {
        l.borrow_mut().push(format!("relative {} {}", axis.0, d.0))
    });
    e.f.roundtrip(&e.c);
    let server = WlPointerResource::from_resource(
        &e.c.server_object(pointer.proxy().expect("proxy").id())
            .expect("pointer"),
    );
    e.surf_server.current.borrow_mut().size = Vector2D::new(10.0, 10.0);

    // no pointer capability: nothing is sent
    server.send_enter(e.surf_server.clone(), &Vector2D::new(1.0, 1.0));
    e.f.roundtrip(&e.c);
    assert!(log.borrow().is_empty());

    PROTO_SEAT.pin().update_capabilities(all_caps());
    // at the far edge the position moves 2/256 inside the surface
    server.send_enter(e.surf_server.clone(), &Vector2D::new(10.0, 3.5));
    server.send_motion(7, &Vector2D::new(2.0, 2.0));
    server.send_button(8, 272, wayland::WlPointerButtonState::RELEASED); // not pressed: dropped
    server.send_button(9, 272, wayland::WlPointerButtonState::PRESSED);
    server.send_button(10, 272, wayland::WlPointerButtonState::PRESSED); // already pressed: dropped
    server.send_axis(11, wayland::WlPointerAxis::VERTICAL_SCROLL, 1.5);
    server.send_frame();
    server.send_axis_source(wayland::WlPointerAxisSource::WHEEL);
    server.send_axis_stop(12, wayland::WlPointerAxis::HORIZONTAL_SCROLL);
    server.send_axis_discrete(wayland::WlPointerAxis::VERTICAL_SCROLL, 1); // version 9 >= 8: not sent
    server.send_axis_value120(wayland::WlPointerAxis::VERTICAL_SCROLL, 120);
    server.send_axis_relative_direction(
        wayland::WlPointerAxis::VERTICAL_SCROLL,
        wayland::WlPointerAxisRelativeDirection::INVERTED,
    );
    server.send_leave();
    e.f.roundtrip(&e.c);
    let edge = 10.0 - 2.0 / 256.0;
    let got = log.borrow().clone();
    assert_eq!(
        got,
        vec![
            format!("enter true {} 3.5", Fixed::from_f64(edge).to_f64()),
            "motion 7 2 2".to_owned(),
            "button 9 272 1".to_owned(),
            "axis 11 0 1.5".to_owned(),
            "frame".to_owned(),
            "source 0".to_owned(),
            "stop 12 1".to_owned(),
            "value120 0 120".to_owned(),
            "relative 0 1".to_owned(),
            // leaving releases the pressed button first
            got[9].clone(),
            "leave".to_owned(),
        ]
    );
    assert!(got[9].starts_with("button ") && got[9].ends_with(" 272 0"));

    // without a current surface motion is dropped
    log.borrow_mut().clear();
    server.send_motion(13, &Vector2D::new(1.0, 1.0));
    e.f.roundtrip(&e.c);
    assert!(log.borrow().is_empty());

    // the surface's destruction sends leave
    server.send_enter(e.surf_server.clone(), &Vector2D::new(1.0, 1.0));
    let surf_server = e.surf_server.clone();
    drop(surf_server);
    e.surf.send_destroy();
    e.f.roundtrip(&e.c);
    let got = log.borrow().clone();
    assert_eq!(got.len(), 2);
    assert!(got[0].starts_with("enter true"));
    assert_eq!(got[1], "leave");
}

#[test]
fn pointer_axis_discrete_before_version_8() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (seat, _, _) = seat(&f, &c, 7);
    let (_surf, surf_server) = surface(&f, &c, &comp);
    let pointer = CcWlPointer::new(seat.send_get_pointer().expect("pointer"));
    let discrete = events::<i32>();
    let d = discrete.clone();
    pointer.set_axis_discrete(move |_, _, v| d.borrow_mut().push(v));
    let value120 = events::<i32>();
    let v = value120.clone();
    pointer.set_axis_value120(move |_, _, x| v.borrow_mut().push(x));
    f.roundtrip(&c);
    let server = WlPointerResource::from_resource(
        &c.server_object(pointer.proxy().expect("proxy").id())
            .expect("pointer"),
    );
    PROTO_SEAT.pin().update_capabilities(all_caps());
    server.send_enter(surf_server, &Vector2D::new(1.0, 1.0));
    server.send_axis_discrete(wayland::WlPointerAxis::VERTICAL_SCROLL, -1);
    server.send_axis_value120(wayland::WlPointerAxis::VERTICAL_SCROLL, 120);
    f.roundtrip(&c);
    assert_eq!(*discrete.borrow(), vec![-1]);
    assert!(value120.borrow().is_empty());
}

#[test]
fn pointer_set_cursor_roles() {
    let e = seat_env(false);
    let pointer = CcWlPointer::new(e.seat.send_get_pointer().expect("pointer"));
    e.f.roundtrip(&e.c);
    pointer.send_set_cursor(0, Some(&e.surf), 1, 1);
    e.f.roundtrip(&e.c);
    assert_eq!(e.surf_server.role.pin().role(), SurfaceRole::Cursor);
    CursorSurfaceRole::cursor_pixel_data(&e.surf_server, |data| assert!(data.is_empty()));
    // a cursor surface may be set again
    pointer.send_set_cursor(0, Some(&e.surf), 2, 2);
    pointer.send_set_cursor(0, None, 0, 0);
    e.f.roundtrip(&e.c);

    // a surface with another role is a protocol error
    let comp = CcWlCompositor::new(e.c.bind(&cw::WL_COMPOSITOR_INTERFACE, 6));
    let (child, child_server) = surface(&e.f, &e.c, &comp);
    let (parent, _) = surface(&e.f, &e.c, &comp);
    let sub = subcompositor(&e.f, &e.c);
    let _s = sub.send_get_subsurface(&child, &parent);
    e.f.roundtrip(&e.c);
    assert_eq!(child_server.role.pin().role(), SurfaceRole::Subsurface);
    pointer.send_set_cursor(0, Some(&child), 0, 0);
    let (object, code, message) = e.f.expect_error(&e.c);
    assert_eq!(object, pointer.proxy().expect("proxy").id());
    assert_eq!(code, wayland::WlPointerError::ROLE.0);
    assert_eq!(message, "Cursor surface already has a different role");
}

#[test]
fn cursor_surface_keeps_shm_pixels() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        shm: true,
        ..Globals::surface()
    });
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (shm, _) = shm(&f, &c);
    let (seat, _, _) = seat(&f, &c, 9);
    let (surf, surf_server) = surface(&f, &c, &comp);
    let pointer = CcWlPointer::new(seat.send_get_pointer().expect("pointer"));
    pointer.send_set_cursor(0, Some(&surf), 0, 0);
    let (_pool, buffer) = shm_buffer(&f, &c, &shm, 2, 2);
    surf.send_attach(Some(&buffer), 0, 0);
    surf.send_damage_buffer(0, 0, 2, 2);
    surf.send_commit();
    f.roundtrip(&c);
    // the cursor role copies the shm contents (16 bytes of 0x7f)
    CursorSurfaceRole::cursor_pixel_data(&surf_server, |data| assert_eq!(*data, vec![0x7f; 16]));
}

/// A keyboard with a keymap in a memfd.
struct TestKeyboard {
    base: KeyboardBase,
    // The embedded IHID (fleet Desktop made IKeyboard derive from IHID).
    hid: hyperwm_compositor::devices::i_hid::HidBase,
}

impl Object for TestKeyboard {}
hyperwm_utils::impl_castable!(TestKeyboard: dyn IKeyboard);

impl hyperwm_compositor::devices::i_hid::IHID for TestKeyboard {
    fn hid_base(&self) -> &hyperwm_compositor::devices::i_hid::HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        hyperwm_compositor::devices::i_hid::HidCapabilityType::Keyboard as u32
    }
}

impl IKeyboard for TestKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.base
    }

    fn is_virtual(&self) -> bool {
        false
    }

    fn backend_device(
        &self,
    ) -> hyperwm_utils::memory::Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        hyperwm_utils::memory::Sp::default()
    }
}

#[test]
fn keyboard_keymap_repeat_info_and_events() {
    let e = seat_env(true);
    let keymap = "xkb_keymap { test };".to_owned();
    let keyboard = make_shared(TestKeyboard {
        base: KeyboardBase::default(),
        hid: Default::default(),
    });
    keyboard.base.xkb_keymap_v1_string.set(keymap.clone());
    keyboard
        .base
        .xkb_keymap_v1_fd
        .set(hyperwm_utils::os::file_descriptor::FileDescriptor::from(
            memfd(keymap.len() + 1, b'k'),
        ));
    keyboard.base.repeat_rate.set(25);
    keyboard.base.repeat_delay.set(600);
    G_SEAT_MANAGER
        .pin()
        .keyboard
        .set(upcast!(keyboard.downgrade(), dyn IKeyboard));
    G_SEAT_MANAGER.pin().state.borrow_mut().keyboard_focus = e.surf_server.downgrade();
    PROTO_SEAT.pin().update_capabilities(all_caps());

    let wl_keyboard = CcWlKeyboard::new(e.seat.send_get_keyboard().expect("keyboard"));
    let log = events::<String>();
    let l = log.clone();
    wl_keyboard.set_keymap(move |_, format, fd, size| {
        let mut file = std::fs::File::from(fd);
        let mut contents = Vec::new();
        // the fd shares its offset with the writer's: read from the start
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(0)).expect("seek keymap");
        file.read_to_end(&mut contents).expect("read keymap");
        l.borrow_mut()
            .push(format!("keymap {} {size} {}", format.0, contents.len()));
    });
    let l = log.clone();
    wl_keyboard.set_repeat_info(move |_, rate, delay| {
        l.borrow_mut().push(format!("repeat {rate} {delay}"))
    });
    let l = log.clone();
    wl_keyboard
        .set_enter(move |_, _, _, keys| l.borrow_mut().push(format!("enter {}", keys.len())));
    let l = log.clone();
    wl_keyboard.set_key(move |_, _, time, key, state| {
        l.borrow_mut().push(format!("key {time} {key} {}", state.0))
    });
    let l = log.clone();
    wl_keyboard.set_modifiers(move |_, _, d, la, lo, g| {
        l.borrow_mut().push(format!("mods {d} {la} {lo} {g}"))
    });
    let l = log.clone();
    wl_keyboard.set_leave(move |_, _, _| l.borrow_mut().push("leave".to_owned()));
    e.f.roundtrip(&e.c);
    // keymap (XKB_V1 = 1, size includes the terminator), repeat info (v4+), enter of the focused surface
    assert_eq!(
        *log.borrow(),
        vec![
            format!("keymap 1 {} {}", keymap.len() + 1, keymap.len() + 1),
            "repeat 25 600".to_owned(),
            "enter 0".to_owned()
        ]
    );

    let server = PROTO_SEAT.pin().keyboards_snapshot()[0].clone();
    log.borrow_mut().clear();
    server.send_key(5, 30, wayland::WlKeyboardKeyState::PRESSED);
    server.send_mods(1, 2, 3, 4);
    // the same keymap and repeat info are not sent again
    server.send_keymap(upcast!(keyboard.clone(), dyn IKeyboard));
    server.repeat_info(25, 600);
    server.repeat_info(30, 500);
    server.send_leave();
    server.send_key(6, 31, wayland::WlKeyboardKeyState::PRESSED); // no surface: dropped
    e.f.roundtrip(&e.c);
    assert_eq!(
        *log.borrow(),
        vec![
            "key 5 30 1".to_owned(),
            "mods 1 2 3 4".to_owned(),
            "repeat 30 500".to_owned(),
            "leave".to_owned()
        ]
    );
    let _ = WlKeyboardResource::good(&server);
}

#[test]
fn keyboard_without_seat_manager_sends_nothing() {
    let e = seat_env(false);
    PROTO_SEAT.pin().update_capabilities(all_caps());
    let wl_keyboard = CcWlKeyboard::new(e.seat.send_get_keyboard().expect("keyboard"));
    let keymaps = Rc::new(Cell::new(0));
    let k = keymaps.clone();
    wl_keyboard.set_keymap(move |_, _, _, _| k.set(k.get() + 1));
    e.f.roundtrip(&e.c);
    assert_eq!(keymaps.get(), 0);
}

#[test]
fn touch_events() {
    let e = seat_env(true);
    let touch = CcWlTouch::new(e.seat.send_get_touch().expect("touch"));
    let log = events::<String>();
    let l = log.clone();
    touch.set_down(move |_, _, time, _, id, x, y| {
        l.borrow_mut()
            .push(format!("down {time} {id} {} {}", x.to_f64(), y.to_f64()))
    });
    let l = log.clone();
    touch.set_up(move |_, _, time, id| l.borrow_mut().push(format!("up {time} {id}")));
    let l = log.clone();
    touch.set_motion(move |_, time, id, x, y| {
        l.borrow_mut()
            .push(format!("motion {time} {id} {} {}", x.to_f64(), y.to_f64()))
    });
    let l = log.clone();
    touch.set_frame(move |_| l.borrow_mut().push("frame".to_owned()));
    let l = log.clone();
    touch.set_cancel(move |_| l.borrow_mut().push("cancel".to_owned()));
    let l = log.clone();
    touch.set_shape(move |_, id, a, b| {
        l.borrow_mut()
            .push(format!("shape {id} {} {}", a.to_f64(), b.to_f64()))
    });
    let l = log.clone();
    touch.set_orientation(move |_, id, o| {
        l.borrow_mut()
            .push(format!("orientation {id} {}", o.to_f64()))
    });
    e.f.roundtrip(&e.c);
    let server = PROTO_SEAT.pin().touches_snapshot()[0].clone();

    // no touch capability: nothing
    server.send_down(e.surf_server.clone(), 1, 0, &Vector2D::new(1.0, 2.0));
    e.f.roundtrip(&e.c);
    assert!(log.borrow().is_empty());

    PROTO_SEAT.pin().update_capabilities(all_caps());
    server.send_down(e.surf_server.clone(), 1, 0, &Vector2D::new(1.0, 2.0));
    server.send_motion(2, 0, &Vector2D::new(3.0, 4.0));
    server.send_shape(0, &Vector2D::new(5.0, 6.0));
    server.send_orientation(0, 90.0);
    server.send_frame();
    server.send_cancel();
    server.send_up(3, 0);
    // without a current surface cancel, shape and orientation are dropped
    server.send_cancel();
    server.send_shape(0, &Vector2D::new(1.0, 1.0));
    e.f.roundtrip(&e.c);
    assert_eq!(
        *log.borrow(),
        vec![
            "down 1 0 1 2".to_owned(),
            "motion 2 0 3 4".to_owned(),
            "shape 0 5 6".to_owned(),
            "orientation 0 90".to_owned(),
            "frame".to_owned(),
            "cancel".to_owned(),
            "up 3 0".to_owned(),
        ]
    );

    // a destroyed surface lifts the finger 10 ms after the down's time
    log.borrow_mut().clear();
    server.send_down(e.surf_server.clone(), 100, 1, &Vector2D::new(0.0, 0.0));
    let surf_server = e.surf_server.clone();
    drop(surf_server);
    e.surf.send_destroy();
    e.f.roundtrip(&e.c);
    assert_eq!(
        *log.borrow(),
        vec!["down 100 1 0 0".to_owned(), "up 110 1".to_owned()]
    );
}

#[test]
fn seat_update_keymap_and_repeat_info_reach_keyboards() {
    let e = seat_env(true);
    let keyboard = make_shared(TestKeyboard {
        base: KeyboardBase::default(),
        hid: Default::default(),
    });
    keyboard.base.xkb_keymap_v1_string.set("a".to_owned());
    keyboard
        .base
        .xkb_keymap_v1_fd
        .set(hyperwm_utils::os::file_descriptor::FileDescriptor::from(
            memfd(2, b'a'),
        ));
    G_SEAT_MANAGER
        .pin()
        .keyboard
        .set(upcast!(keyboard.downgrade(), dyn IKeyboard));
    let wl_keyboard = CcWlKeyboard::new(e.seat.send_get_keyboard().expect("keyboard"));
    let log = events::<String>();
    let l = log.clone();
    wl_keyboard.set_keymap(move |_, _, _, size| l.borrow_mut().push(format!("keymap {size}")));
    let l = log.clone();
    wl_keyboard.set_repeat_info(move |_, rate, delay| {
        l.borrow_mut().push(format!("repeat {rate} {delay}"))
    });
    e.f.roundtrip(&e.c);
    // no keyboard capability yet: nothing
    PROTO_SEAT.pin().update_keymap();
    PROTO_SEAT.pin().update_repeat_info(10, 20);
    e.f.roundtrip(&e.c);
    assert!(log.borrow().is_empty());

    PROTO_SEAT.pin().update_capabilities(all_caps());
    PROTO_SEAT.pin().update_keymap();
    PROTO_SEAT.pin().update_repeat_info(10, 20);
    e.f.roundtrip(&e.c);
    assert_eq!(
        *log.borrow(),
        vec!["keymap 2".to_owned(), "repeat 10 20".to_owned()]
    );
}

// ---------------------------------------------------------------------------
// wl_data_device_manager, wl_data_source, wl_data_device, wl_data_offer
// ---------------------------------------------------------------------------

/// The offers a data device received, each with its mime types.
type Offers = Rc<RefCell<Vec<(Sp<CcWlDataOffer>, Rc<RefCell<Vec<String>>>)>>>;

struct DataClient {
    c: BoundClient,
    seat: Sp<CcWlSeat>,
    manager: Sp<CcWlDataDeviceManager>,
    device: Sp<CcWlDataDevice>,
    surf: Sp<CcWlSurface>,
    surf_server: Sp<WlSurfaceResource>,
    offers: Offers,
    selections: Rc<RefCell<Vec<Option<u32>>>>,
    log: Rc<RefCell<Vec<String>>>,
}

fn data_client(f: &Fixture) -> DataClient {
    let c = f.connect();
    let comp = compositor(f, &c, 6);
    let (seat, _, _) = seat(f, &c, 9);
    let manager = CcWlDataDeviceManager::new(c.bind(&cw::WL_DATA_DEVICE_MANAGER_INTERFACE, 3));
    let device = CcWlDataDevice::new(manager.send_get_data_device(&seat).expect("data device"));
    let offers: Offers = Rc::new(RefCell::new(Vec::new()));
    let o = offers.clone();
    device.set_data_offer(move |_, proxy| {
        let offer = CcWlDataOffer::new(proxy.clone());
        let mimes = Rc::new(RefCell::new(Vec::new()));
        let m = mimes.clone();
        offer.set_offer(move |_, mime| m.borrow_mut().push(mime.to_owned()));
        o.borrow_mut().push((offer, mimes));
    });
    let selections = Rc::new(RefCell::new(Vec::new()));
    let s = selections.clone();
    device.set_selection(move |_, offer| s.borrow_mut().push(offer.map(|p| p.id())));
    let log = events::<String>();
    let l = log.clone();
    device.set_enter(move |_, _, _, x, y, offer| {
        l.borrow_mut().push(format!(
            "enter {} {} {}",
            x.to_f64(),
            y.to_f64(),
            offer.is_some()
        ))
    });
    let l = log.clone();
    device.set_leave(move |_| l.borrow_mut().push("leave".to_owned()));
    let l = log.clone();
    device.set_drop(move |_| l.borrow_mut().push("drop".to_owned()));
    let l = log.clone();
    device.set_motion(move |_, _, x, y| {
        l.borrow_mut()
            .push(format!("motion {} {}", x.to_f64(), y.to_f64()))
    });
    let (surf, surf_server) = surface(f, &c, &comp);
    f.roundtrip(&c);
    DataClient {
        c,
        seat,
        manager,
        device,
        surf,
        surf_server,
        offers,
        selections,
        log,
    }
}

fn data_source(
    f: &Fixture,
    dc: &DataClient,
    mimes: &[&str],
) -> (Sp<CcWlDataSource>, Rc<RefCell<Vec<String>>>) {
    let source = CcWlDataSource::new(dc.manager.send_create_data_source().expect("data source"));
    for m in mimes {
        source.send_offer(m);
    }
    let log = events::<String>();
    let l = log.clone();
    source.set_target(move |_, mime| {
        l.borrow_mut()
            .push(format!("target {}", mime.unwrap_or("null")))
    });
    let l = log.clone();
    source.set_send(move |_, mime, fd| {
        let mut file = std::fs::File::from(fd);
        file.write_all(b"payload").expect("write payload");
        l.borrow_mut().push(format!("send {mime}"));
    });
    let l = log.clone();
    source.set_cancelled(move |_| l.borrow_mut().push("cancelled".to_owned()));
    let l = log.clone();
    source.set_dnd_drop_performed(move |_| l.borrow_mut().push("dnd_drop_performed".to_owned()));
    let l = log.clone();
    source.set_dnd_finished(move |_| l.borrow_mut().push("dnd_finished".to_owned()));
    f.roundtrip(&dc.c);
    (source, log)
}

fn seat_resource_of(dc: &DataClient) -> Sp<WlSeatResource> {
    WlSeatResource::from_resource(
        dc.c.server_object(dc.seat.proxy().expect("proxy").id())
            .as_ref(),
    )
}

#[test]
fn data_source_mimes_and_actions() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let dc = data_client(&f);
    let (source, _) = data_source(&f, &dc, &["text/plain", "text/html"]);
    source.send_set_actions(cw::WlDataDeviceManagerDndAction(3));
    f.roundtrip(&dc.c);
    let server = WlDataSourceResource::from_resource(
        &dc.c
            .server_object(source.proxy().expect("proxy").id())
            .expect("source"),
    );
    assert!(server.valid());
    assert!(server.good());
    assert_eq!(
        server.mimes(),
        vec!["text/plain".to_owned(), "text/html".to_owned()]
    );
    assert_eq!(server.actions(), 3);
    assert!(!server.has_dnd());
    assert!(!server.dnd_done());
    assert!(!server.used());
    // the device was created before the source
    assert!(!server.device.get().valid());
}

#[test]
fn selection_is_offered_to_the_keyboard_focus() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let owner = data_client(&f);
    let focused = data_client(&f);
    G_SEAT_MANAGER
        .pin()
        .state
        .borrow_mut()
        .keyboard_focus_resource = seat_resource_of(&focused).downgrade();

    let (source, source_log) = data_source(&f, &owner, &["text/plain"]);
    owner.device.send_set_selection(Some(&source), 0);
    f.roundtrip(&owner.c);
    f.roundtrip(&focused.c);
    assert_eq!(focused.offers.borrow().len(), 1);
    let (offer, mimes) = focused.offers.borrow()[0].clone();
    assert_eq!(*mimes.borrow(), vec!["text/plain".to_owned()]);
    let offer_id = offer.proxy().expect("proxy").id();
    assert_eq!(*focused.selections.borrow(), vec![Some(offer_id)]);
    // the owner has no keyboard focus: nothing for it
    assert!(owner.offers.borrow().is_empty());

    // accept and receive reach the source
    offer.send_accept(0, Some("text/plain"));
    let (mut read_end, write_end) = std::os::unix::net::UnixStream::pair().expect("pipe");
    offer.send_receive("text/plain", write_end.as_fd());
    drop(write_end);
    f.roundtrip(&focused.c);
    f.roundtrip(&owner.c);
    assert_eq!(
        *source_log.borrow(),
        vec!["target text/plain".to_owned(), "send text/plain".to_owned()]
    );
    let mut payload = Vec::new();
    read_end.read_to_end(&mut payload).expect("read payload");
    assert_eq!(payload, b"payload");

    // an unknown mime is not forwarded
    offer.send_accept(0, Some("image/png"));
    f.roundtrip(&focused.c);
    f.roundtrip(&owner.c);
    assert_eq!(source_log.borrow().len(), 2);

    // a new selection cancels the old source
    let (source2, _) = data_source(&f, &owner, &["text/uri-list"]);
    owner.device.send_set_selection(Some(&source2), 0);
    f.roundtrip(&owner.c);
    f.roundtrip(&focused.c);
    assert_eq!(*source_log.borrow().last().expect("event"), "cancelled");
    assert_eq!(focused.selections.borrow().len(), 2);

    // destroying the selection's source clears the selection
    source2.send_destroy();
    f.roundtrip(&owner.c);
    f.roundtrip(&focused.c);
    assert_eq!(
        *focused.selections.borrow().last().expect("selection"),
        None
    );
    assert!(
        G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_selection
            .lock()
            .is_null()
    );
}

impl Fixture {
    fn roundtrip_dc(&self, dc: &DataClient) {
        self.roundtrip(&dc.c);
    }
}

#[test]
fn reset_selection_sends_null_selection() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let owner = data_client(&f);
    G_SEAT_MANAGER
        .pin()
        .state
        .borrow_mut()
        .keyboard_focus_resource = seat_resource_of(&owner).downgrade();
    let (source, source_log) = data_source(&f, &owner, &["text/plain"]);
    owner.device.send_set_selection(Some(&source), 0);
    f.roundtrip_dc(&owner);
    assert_eq!(owner.selections.borrow().len(), 1);
    owner.device.send_set_selection(None, 0);
    f.roundtrip_dc(&owner);
    assert_eq!(*owner.selections.borrow().last().expect("selection"), None);
    assert_eq!(*source_log.borrow(), vec!["cancelled".to_owned()]);
}

#[test]
fn drag_without_focus_and_abort_on_source_destroy() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let dc = data_client(&f);
    let (source, _log) = data_source(&f, &dc, &["text/plain"]);
    dc.device.send_start_drag(Some(&source), &dc.surf, None, 0);
    f.roundtrip_dc(&dc);
    assert!(PROTO_DATA.pin().dnd_active());
    assert_eq!(override_controller().override_shape(), "grabbing");
    let server = WlDataSourceResource::from_resource(
        &dc.c
            .server_object(source.proxy().expect("proxy").id())
            .expect("source"),
    );
    assert!(server.has_dnd());
    assert!(server.used.get());
    drop(server);

    source.send_destroy();
    f.roundtrip_dc(&dc);
    assert!(!PROTO_DATA.pin().dnd_active());
    assert_eq!(override_controller().override_shape(), "");
}

#[test]
fn drag_offers_the_dnd_focus_and_drops_on_button_release() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let dc = data_client(&f);
    dc.surf_server.current.borrow_mut().size = Vector2D::new(20.0, 10.0);
    G_SEAT_MANAGER.pin().state.borrow_mut().dnd_pointer_focus = dc.surf_server.downgrade();
    let (source, source_log) = data_source(&f, &dc, &["text/plain"]);
    source.send_set_actions(cw::WlDataDeviceManagerDndAction(1 | 2));
    let (icon, icon_server) = {
        let comp = CcWlCompositor::new(dc.c.bind(&cw::WL_COMPOSITOR_INTERFACE, 6));
        f.roundtrip_dc(&dc);
        surface(&f, &dc.c, &comp)
    };
    dc.device
        .send_start_drag(Some(&source), &dc.surf, Some(&icon), 0);
    f.roundtrip_dc(&dc);
    assert!(icon_server.pending.borrow().updated.dnd_icon);
    // the focus gets an offer (move preferred) and enters at the middle of the surface
    assert_eq!(dc.offers.borrow().len(), 1);
    assert_eq!(*dc.log.borrow(), vec!["enter 10 5 true".to_owned()]);
    let (offer, mimes) = dc.offers.borrow()[0].clone();
    assert_eq!(*mimes.borrow(), vec!["text/plain".to_owned()]);

    // the drop needs an accepted offer
    offer.send_accept(0, Some("text/plain"));
    f.roundtrip_dc(&dc);
    let mut ev = (
        PointerButtonEvent {
            time_ms: 0,
            button: 272,
            state: wayland::WlPointerButtonState::RELEASED,
            mouse: true,
        },
        hyperwm_compositor::event::event_bus::CallbackInfo::default(),
    );
    bus().events.input.mouse.button.emit_ref(&mut ev);
    f.roundtrip_dc(&dc);
    assert_eq!(
        *dc.log.borrow(),
        vec![
            "enter 10 5 true".to_owned(),
            "drop".to_owned(),
            "leave".to_owned()
        ]
    );
    assert_eq!(override_controller().override_shape(), "");
    assert!(PROTO_DATA.pin().dnd_active());

    // finishing after a receive completes the drag on the source
    let (_r, w) = std::os::unix::net::UnixStream::pair().expect("pipe");
    offer.send_receive("text/plain", w.as_fd());
    offer.send_finish();
    f.roundtrip_dc(&dc);
    assert!(!PROTO_DATA.pin().dnd_active());
    let log = source_log.borrow().clone();
    assert!(log.contains(&"dnd_drop_performed".to_owned()));
    assert!(log.contains(&"dnd_finished".to_owned()));
    assert!(!log.contains(&"cancelled".to_owned()));
}

#[test]
fn drag_without_accept_is_aborted_on_release() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let dc = data_client(&f);
    G_SEAT_MANAGER.pin().state.borrow_mut().dnd_pointer_focus = dc.surf_server.downgrade();
    let (source, source_log) = data_source(&f, &dc, &["text/plain"]);
    dc.device.send_start_drag(Some(&source), &dc.surf, None, 0);
    f.roundtrip_dc(&dc);
    let mut ev = (
        PointerButtonEvent {
            time_ms: 0,
            button: 272,
            state: wayland::WlPointerButtonState::RELEASED,
            mouse: true,
        },
        hyperwm_compositor::event::event_bus::CallbackInfo::default(),
    );
    bus().events.input.mouse.button.emit_ref(&mut ev);
    f.roundtrip_dc(&dc);
    assert!(!PROTO_DATA.pin().dnd_active());
    assert_eq!(*dc.log.borrow().last().expect("event"), "leave");
    assert_eq!(*source_log.borrow(), vec!["cancelled".to_owned()]);

    // escape with no drag does nothing
    PROTO_DATA.pin().abort_dnd_if_present();
}

#[test]
fn data_device_release_and_manager_destroy() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let dc = data_client(&f);
    assert_eq!(PROTO_DATA.pin().resource_counts(), (1, 1, 0, 0));
    let (source, _) = data_source(&f, &dc, &["a"]);
    assert_eq!(PROTO_DATA.pin().resource_counts(), (1, 1, 1, 0));
    source.send_destroy();
    dc.device.send_release();
    f.roundtrip_dc(&dc);
    assert_eq!(PROTO_DATA.pin().resource_counts(), (1, 0, 0, 0));
    dc.c.tc.server_client.destroy();
    assert_eq!(PROTO_DATA.pin().resource_counts(), (0, 0, 0, 0));
}

// ---------------------------------------------------------------------------
// wl_output
// ---------------------------------------------------------------------------

struct TestOutput {
    base: OutputBase,
}

impl Object for TestOutput {}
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

fn monitor(name: &str) -> MonitorSp {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
    });
    output.base.name.set(name.to_owned());
    output.base.make.set("Make".to_owned());
    output.base.model.set("Model".to_owned());
    output.base.physical_size.set(Vector2D::new(600.0, 340.0));
    output.base.subpixel.set(SubpixelMode::HorizontalRgb);
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.description.set("A monitor".to_owned());
    monitor.position.set(Vector2D::new(-10.0, 20.0));
    monitor.size.set(Vector2D::new(1280.0, 720.0));
    monitor.pixel_size.set(Vector2D::new(2560.0, 1440.0));
    monitor.refresh_rate.set(59.951);
    monitor.scale.set(1.5);
    monitor.transform.set(wayland::WlOutputTransform::_90);
    monitor
}

fn output_global(m: &MonitorSp) -> Sp<WlOutputProtocol> {
    let protocol = make_shared_cyclic(|this| {
        WlOutputProtocol::new(
            this,
            &wayland::WL_OUTPUT_INTERFACE,
            4,
            "wl_output",
            m.clone(),
        )
    });
    protocol.self_.set(protocol.downgrade());
    let p = protocol.clone();
    proto_outputs(|o| o.insert(m.name.get(), p));
    protocol
}

#[test]
fn output_announces_state() {
    let f = Fixture::new(Globals::surface());
    let m = monitor("DP-1");
    let protocol = output_global(&m);
    let bound = Rc::new(Cell::new(0));
    let b = bound.clone();
    let _l = protocol
        .events
        .output_bound
        .listen(move |_| b.set(b.get() + 1));
    let c = f.connect();
    let output = CcWlOutput::new(c.bind(&cw::WL_OUTPUT_INTERFACE, 4));
    let log = events::<String>();
    let l = log.clone();
    output.set_name(move |_, n| l.borrow_mut().push(format!("name {n}")));
    let l = log.clone();
    output.set_description(move |_, d| l.borrow_mut().push(format!("description {d}")));
    let l = log.clone();
    output.set_scale(move |_, s| l.borrow_mut().push(format!("scale {s}")));
    let l = log.clone();
    output.set_mode(move |_, flags, w, h, r| {
        l.borrow_mut().push(format!("mode {} {w} {h} {r}", flags.0))
    });
    let l = log.clone();
    output.set_geometry(move |_, x, y, pw, ph, sub, make, model, t| {
        l.borrow_mut().push(format!(
            "geometry {x} {y} {pw} {ph} {} {make} {model} {}",
            sub.0, t.0
        ))
    });
    let l = log.clone();
    output.set_done(move |_| l.borrow_mut().push("done".to_owned()));
    f.roundtrip(&c);
    assert_eq!(bound.get(), 1);
    assert_eq!(
        *log.borrow(),
        vec![
            "name DP-1".to_owned(),
            "description A monitor".to_owned(),
            // ceil(1.5)
            "scale 2".to_owned(),
            // current mode; refresh in mHz, truncated
            "mode 1 2560 1440 59951".to_owned(),
            // subpixel horizontal_rgb = 2, transform 90 = 1
            "geometry -10 20 600 340 2 Make Model 1".to_owned(),
            "done".to_owned(),
        ]
    );

    let server = WlOutputResource::from_resource(
        &c.server_object(output.proxy().expect("proxy").id())
            .expect("wl_output"),
    );
    assert!(server.valid());
    assert!(server.monitor.get() == m);
    assert_eq!(protocol.output_resources_from(&c.tc.server_client).len(), 1);
    log.borrow_mut().clear();
    protocol.send_done();
    f.roundtrip(&c);
    assert_eq!(*log.borrow(), vec!["done".to_owned()]);
    protocol.remove();
    protocol.send_done();
    f.roundtrip(&c);
    assert_eq!(log.borrow().len(), 1);
}

#[test]
fn surface_enter_and_leave_outputs() {
    let f = Fixture::new(Globals::surface());
    let m = monitor("HDMI-A-1");
    let _protocol = output_global(&m);
    let c = f.connect();
    let comp = compositor(&f, &c, 6);
    let (surf, server) = surface(&f, &c, &comp);
    let log = events::<String>();
    let l = log.clone();
    surf.set_enter(move |_, o| {
        l.borrow_mut()
            .push(format!("enter {}", o.map(|p| p.id()).unwrap_or(0)))
    });
    let l = log.clone();
    surf.set_leave(move |_, o| {
        l.borrow_mut()
            .push(format!("leave {}", o.map(|p| p.id()).unwrap_or(0)))
    });
    let entered = Rc::new(Cell::new(0));
    let en = entered.clone();
    let _e = server.events.enter.listen(move |_| en.set(en.get() + 1));

    // not bound by the client yet: no enter
    server.enter(m.clone());
    f.roundtrip(&c);
    assert!(log.borrow().is_empty());
    assert_eq!(entered.get(), 0);

    let output = CcWlOutput::new(c.bind(&cw::WL_OUTPUT_INTERFACE, 4));
    f.roundtrip(&c);
    let id = output.proxy().expect("proxy").id();
    server.enter(m.clone());
    server.enter(m.clone()); // already entered
    f.roundtrip(&c);
    assert_eq!(*log.borrow(), vec![format!("enter {id}")]);
    assert_eq!(entered.get(), 1);
    assert_eq!(server.entered_outputs.len(), 1);

    server.leave(m.clone());
    server.leave(m.clone()); // not entered any more
    f.roundtrip(&c);
    assert_eq!(
        *log.borrow(),
        vec![format!("enter {id}"), format!("leave {id}")]
    );
    assert!(server.entered_outputs.is_empty());

    // an unknown monitor has no global
    server.enter(monitor("UNKNOWN-1"));
    f.roundtrip(&c);
    assert_eq!(log.borrow().len(), 2);
}

#[test]
fn output_mode_change_updates_every_resource() {
    let f = Fixture::new(Globals::surface());
    let m = monitor("DP-2");
    let _protocol = output_global(&m);
    let c = f.connect();
    let output = CcWlOutput::new(c.bind(&cw::WL_OUTPUT_INTERFACE, 1));
    let modes = events::<(i32, i32)>();
    let md = modes.clone();
    output.set_mode(move |_, _, w, h, _| md.borrow_mut().push((w, h)));
    let dones = Rc::new(Cell::new(0));
    let d = dones.clone();
    output.set_done(move |_| d.set(d.get() + 1));
    f.roundtrip(&c);
    // version 1: mode and geometry only
    assert_eq!(*modes.borrow(), vec![(2560, 1440)]);
    assert_eq!(dones.get(), 0);
    m.pixel_size.set(Vector2D::new(1920.0, 1080.0));
    m.events.mode_changed.emit(());
    f.roundtrip(&c);
    assert_eq!(*modes.borrow(), vec![(2560, 1440), (1920, 1080)]);
}

#[test]
fn data_offer_destroyed_during_a_drag_finishes_the_source() {
    let f = Fixture::new(Globals {
        seat: true,
        data: true,
        seat_manager: true,
        ..Globals::surface()
    });
    let dc = data_client(&f);
    G_SEAT_MANAGER.pin().state.borrow_mut().dnd_pointer_focus = dc.surf_server.downgrade();
    let (source, source_log) = data_source(&f, &dc, &["text/plain"]);
    dc.device.send_start_drag(Some(&source), &dc.surf, None, 0);
    f.roundtrip_dc(&dc);
    assert_eq!(dc.offers.borrow().len(), 1);
    assert_eq!(PROTO_DATA.pin().resource_counts().3, 1);
    // dropping the WlDataOfferResource of a live dnd offer sends dnd_finished to the source
    let (offer, _) = dc.offers.borrow_mut().remove(0);
    offer.send_destroy();
    f.roundtrip_dc(&dc);
    assert_eq!(PROTO_DATA.pin().resource_counts().3, 0);
    assert_eq!(*source_log.borrow(), vec!["dnd_finished".to_owned()]);
}

#[test]
fn cursor_shape_override_priorities() {
    let controller = override_controller();
    let changes = events::<String>();
    let ch = changes.clone();
    let _l = controller
        .events
        .override_changed
        .listen(move |s| ch.borrow_mut().push(s.clone()));
    use hyperwm_compositor::pointer::cursor::cursor_shape_override_controller::CursorShapeOverrideGroup as G;
    controller.set_override("ew-resize", G::WindowEdge);
    controller.set_override("ew-resize", G::WindowEdge); // unchanged: nothing
    controller.set_override("grabbing", G::Dnd); // higher group wins
    controller.set_override("nw-resize", G::WindowEdge); // lower group: shape stays
    controller.unset_override(G::Dnd); // back to the edge
    controller.unset_override(G::WindowEdge); // cleared
    controller.unset_override(G::WindowEdge); // already clear: nothing
    assert_eq!(
        *changes.borrow(),
        vec![
            "ew-resize".to_owned(),
            "grabbing".to_owned(),
            "nw-resize".to_owned(),
            String::new()
        ]
    );
    assert_eq!(controller.override_shape(), "");
}
