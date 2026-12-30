// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit review-protocols of fleet Desktop):
// tests written by the adversarial review of the desktop protocols.
// They pin object lifetimes when the
// objects of the selection protocols and the session lock die in orders the
// per-protocol tests do not take: a client that goes away while it owns the
// selection, the primary selection and a lock with a lock surface, a client
// that keeps offers of a source that went away, and lock surfaces that
// outlive their lock or their wl_surface. Expected values come from
// the data-control, primary-selection and session-lock protocols
// (src/protocols), the seat manager and the protocol XMLs. Every client runs in
// process over a socketpair.

mod common;
mod desktop_protocols_support;
mod surface_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;

use common::{BoundClient, Fixture, Globals};
use desktop_protocols_support::{Log, Protocols, log, monitor_with_output};
use hyperwm_compositor::config::config_value::ConfigSlotRef;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::output::proto_outputs;
use hyperwm_compositor::protocols::core::seat::WlSeatResource;
use hyperwm_compositor::protocols::session_lock::{
    PROTO_SESSION_LOCK, SessionLock, SessionLockSurface,
};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::ext_data_control_v1::{
    CcExtDataControlDeviceV1, CcExtDataControlManagerV1, CcExtDataControlOfferV1,
    EXT_DATA_CONTROL_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::ext_session_lock_v1::{
    CcExtSessionLockManagerV1, CcExtSessionLockSurfaceV1, CcExtSessionLockV1,
    EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::primary_selection_unstable_v1::{
    CcZwpPrimarySelectionDeviceManagerV1, CcZwpPrimarySelectionDeviceV1,
    CcZwpPrimarySelectionSourceV1, ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlOutput, CcWlSeat, CcWlSurface, WL_COMPOSITOR_INTERFACE,
    WL_OUTPUT_INTERFACE, WL_SEAT_INTERFACE,
};
use hyperwm_test_client::client::wlr_data_control_unstable_v1::{
    CcZwlrDataControlDeviceV1, CcZwlrDataControlManagerV1, CcZwlrDataControlOfferV1,
    CcZwlrDataControlSourceV1, ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use surface_support::TestTexture;

/// The core globals, the seat manager, a 1280x720 monitor with its
/// wl_output, the selection protocols and the session lock.
struct ReviewTest {
    _options: HashMap<String, ConfigSlotRef>,
    monitor: RefCell<MonitorSp>,
    new_locks: Log<Sp<SessionLock>>,
    _new_lock: ListenerHandle,
    // Dropped before the fixture: the protocols reset before the display.
    _protocols: desktop_protocols_support::ProtocolGuard,
    fixture: Fixture,
}

impl ReviewTest {
    fn new() -> ReviewTest {
        let options = desktop_protocols_support::serve_options(&[]);
        let fixture = Fixture::new(Globals {
            compositor: true,
            presentation: true,
            seat: true,
            data: true,
            seat_manager: true,
            ..Globals::default()
        });
        let protocols = Protocols {
            session_lock: true,
            lock_notify: true,
            fractional: true,
            primary_selection: true,
            data_wlr: true,
            ext_data_device: true,
            ..Protocols::default()
        }
        .create();
        let (monitor, _output) = monitor_with_output("REVIEW-1", 1280.0, 720.0);
        let new_locks = log();
        let n = new_locks.clone();
        let new_lock = PROTO_SESSION_LOCK
            .pin()
            .events
            .new_lock
            .listen(move |lock| n.borrow_mut().push(lock.clone()));
        ReviewTest {
            _options: options,
            monitor: RefCell::new(monitor),
            new_locks,
            _new_lock: new_lock,
            _protocols: protocols,
            fixture,
        }
    }

    fn connect(&self) -> ReviewClient {
        let client = self.fixture.connect();
        let seat = CcWlSeat::new(client.bind(&WL_SEAT_INTERFACE, 9));
        let compositor = CcWlCompositor::new(client.bind(&WL_COMPOSITOR_INTERFACE, 6));
        let output = CcWlOutput::new(client.bind(&WL_OUTPUT_INTERFACE, 4));
        self.fixture.roundtrip(&client);
        ReviewClient {
            client,
            seat,
            compositor,
            output,
        }
    }

    fn roundtrip(&self, c: &ReviewClient) {
        self.fixture.roundtrip(&c.client);
    }

    fn last_lock(&self) -> Sp<SessionLock> {
        self.new_locks.borrow().last().cloned().expect("a new lock")
    }
}

impl Drop for ReviewTest {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        let outputs = proto_outputs(std::mem::take);
        drop(outputs);
    }
}

struct ReviewClient {
    client: BoundClient,
    seat: Sp<CcWlSeat>,
    compositor: Sp<CcWlCompositor>,
    output: Sp<CcWlOutput>,
}

/// The offers (by id) and selections a data-control device got.
#[derive(Default)]
struct ControlLog {
    offers: RefCell<Vec<u32>>,
    selections: RefCell<Vec<Option<u32>>>,
    primary: RefCell<Vec<Option<u32>>>,
}

#[allow(clippy::type_complexity)]
fn wlr_device(
    t: &ReviewTest,
    c: &ReviewClient,
) -> (
    Sp<CcZwlrDataControlManagerV1>,
    Sp<CcZwlrDataControlDeviceV1>,
    Rc<ControlLog>,
    Rc<RefCell<Vec<Sp<CcZwlrDataControlOfferV1>>>>,
) {
    let manager =
        CcZwlrDataControlManagerV1::new(c.client.bind(&ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE, 2));
    let device =
        CcZwlrDataControlDeviceV1::new(manager.send_get_data_device(&c.seat).expect("device"));
    let l = Rc::new(ControlLog::default());
    let offers: Rc<RefCell<Vec<Sp<CcZwlrDataControlOfferV1>>>> = Rc::default();
    let (x, o) = (l.clone(), offers.clone());
    device.set_data_offer(move |_, proxy: &Proxy| {
        x.offers.borrow_mut().push(proxy.id());
        o.borrow_mut()
            .push(CcZwlrDataControlOfferV1::new(proxy.clone()));
    });
    let x = l.clone();
    device.set_selection(move |_, offer| x.selections.borrow_mut().push(offer.map(|p| p.id())));
    let x = l.clone();
    device
        .set_primary_selection(move |_, offer| x.primary.borrow_mut().push(offer.map(|p| p.id())));
    t.roundtrip(c);
    (manager, device, l, offers)
}

fn ext_device(
    t: &ReviewTest,
    c: &ReviewClient,
) -> (
    Sp<CcExtDataControlManagerV1>,
    Sp<CcExtDataControlDeviceV1>,
    Rc<ControlLog>,
) {
    let manager =
        CcExtDataControlManagerV1::new(c.client.bind(&EXT_DATA_CONTROL_MANAGER_V1_INTERFACE, 1));
    let device =
        CcExtDataControlDeviceV1::new(manager.send_get_data_device(&c.seat).expect("device"));
    let l = Rc::new(ControlLog::default());
    let x = l.clone();
    device.set_data_offer(move |_, proxy: &Proxy| {
        // keep the offer's proxy alive with the device's log
        let _ = CcExtDataControlOfferV1::new(proxy.clone());
        x.offers.borrow_mut().push(proxy.id());
    });
    let x = l.clone();
    device.set_selection(move |_, offer| x.selections.borrow_mut().push(offer.map(|p| p.id())));
    let x = l.clone();
    device
        .set_primary_selection(move |_, offer| x.primary.borrow_mut().push(offer.map(|p| p.id())));
    t.roundtrip(c);
    (manager, device, l)
}

fn wlr_source(
    t: &ReviewTest,
    c: &ReviewClient,
    manager: &CcZwlrDataControlManagerV1,
    sends: &Rc<RefCell<Vec<(String, OwnedFd)>>>,
) -> Sp<CcZwlrDataControlSourceV1> {
    let source = CcZwlrDataControlSourceV1::new(manager.send_create_data_source().expect("source"));
    source.send_offer("text/plain");
    let s = sends.clone();
    source.set_send(move |_, mime, fd| s.borrow_mut().push((mime.to_owned(), fd)));
    t.roundtrip(c);
    source
}

fn primary(
    t: &ReviewTest,
    c: &ReviewClient,
) -> (
    Sp<CcZwpPrimarySelectionDeviceManagerV1>,
    Sp<CcZwpPrimarySelectionDeviceV1>,
    Sp<CcZwpPrimarySelectionSourceV1>,
) {
    let manager = CcZwpPrimarySelectionDeviceManagerV1::new(
        c.client
            .bind(&ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE, 1),
    );
    let device =
        CcZwpPrimarySelectionDeviceV1::new(manager.send_get_device(&c.seat).expect("device"));
    let source = CcZwpPrimarySelectionSourceV1::new(manager.send_create_source().expect("source"));
    source.send_offer("text/plain");
    t.roundtrip(c);
    (manager, device, source)
}

/// Gives the pointer focus to `c`'s wl_seat resource (the primary selection
/// goes to the pointer focus).
fn focus_pointer(c: &ReviewClient) {
    let id = c.seat.proxy().expect("seat proxy").id();
    let resource = WlSeatResource::from_resource(Some(&c.client.server_object(id).expect("seat")));
    assert!(resource.valid());
    G_SEAT_MANAGER
        .pin()
        .state
        .borrow_mut()
        .pointer_focus_resource = resource.downgrade();
}

/// A lock of `c` with a lock surface on the test output; returns the client
/// objects and the server's lock surface.
#[allow(clippy::type_complexity)]
fn lock_with_surface(
    t: &ReviewTest,
    c: &ReviewClient,
) -> (
    Sp<CcExtSessionLockManagerV1>,
    Sp<CcExtSessionLockV1>,
    Sp<CcWlSurface>,
    Sp<CcExtSessionLockSurfaceV1>,
    Sp<SessionLockSurface>,
    Log<(u32, u32, u32)>,
) {
    let manager =
        CcExtSessionLockManagerV1::new(c.client.bind(&EXT_SESSION_LOCK_MANAGER_V1_INTERFACE, 1));
    let surface = CcWlSurface::new(c.compositor.send_create_surface().expect("surface"));
    let lock = CcExtSessionLockV1::new(manager.send_lock().expect("lock"));
    t.roundtrip(c);
    let server_lock = t.last_lock();
    let new_surfaces: Log<Sp<SessionLockSurface>> = log();
    let n = new_surfaces.clone();
    let _l = server_lock
        .events
        .new_lock_surface
        .listen(move |s| n.borrow_mut().push(s.clone()));
    let lock_surface = CcExtSessionLockSurfaceV1::new(
        lock.send_get_lock_surface(&surface, &c.output)
            .expect("get_lock_surface"),
    );
    let configures = log();
    let e = configures.clone();
    lock_surface.set_configure(move |_, serial, w, h| e.borrow_mut().push((serial, w, h)));
    t.roundtrip(c);
    let server_lock_surface = new_surfaces
        .borrow()
        .last()
        .cloned()
        .expect("new lock surface");
    (
        manager,
        lock,
        surface,
        lock_surface,
        server_lock_surface,
        configures,
    )
}

fn give_texture(surface: &WlSurfaceResource) {
    let texture = make_shared(TestTexture::new(Vector2D::new(1280.0, 720.0), true));
    surface.current.borrow_mut().texture = upcast!(texture, dyn ITexture);
}

fn seat_selections() -> (bool, bool) {
    let seat = G_SEAT_MANAGER.pin();
    let selection = seat.selection.borrow();
    (
        selection.current_selection.valid(),
        selection.current_primary_selection.valid(),
    )
}

// ---------------------------------------------------------------------------
// Selections
// ---------------------------------------------------------------------------

/// A client that owns the selection and the primary selection (through
/// wlr-data-control and primary-selection) and has an ext-data-control device
/// goes away: the seat drops both selections (the seat manager's destroy
/// listeners), and the other client's data-control devices get a null
/// selection and a null primary selection.
#[test]
fn owner_of_both_selections_disconnecting_clears_them_for_every_device() {
    let t = ReviewTest::new();
    let a = t.connect();
    let b = t.connect();
    focus_pointer(&a);

    let (wa, da, _la, _oa) = wlr_device(&t, &a);
    let (_ea, _eda, _lea) = ext_device(&t, &a);
    let (_pm, pd, psource) = primary(&t, &a);
    let (_wb, _db, lb, _ob) = wlr_device(&t, &b);
    let (_eb, _edb, leb) = ext_device(&t, &b);

    let sends = Rc::default();
    let source = wlr_source(&t, &a, &wa, &sends);
    da.send_set_selection(Some(&source));
    pd.send_set_selection(Some(&psource), 0);
    t.roundtrip(&a);
    t.roundtrip(&b);
    assert_eq!(seat_selections(), (true, true));
    assert!(matches!(lb.selections.borrow().last(), Some(Some(_))));
    assert!(matches!(lb.primary.borrow().last(), Some(Some(_))));
    assert!(matches!(leb.selections.borrow().last(), Some(Some(_))));

    a.client.tc.server_client.destroy();
    t.fixture.dispatch();
    t.roundtrip(&b);

    assert_eq!(seat_selections(), (false, false));
    assert_eq!(lb.selections.borrow().last(), Some(&None));
    assert_eq!(lb.primary.borrow().last(), Some(&None));
    assert_eq!(leb.selections.borrow().last(), Some(&None));
    assert_eq!(leb.primary.borrow().last(), Some(&None));
    std::mem::forget(a);
}

/// An offer a device got for a source that is gone stays harmless: a receive
/// on it reaches nobody (CWLRDataOffer's receive checks its source), and a
/// new source set afterwards reaches the device with a new offer.
#[test]
fn receive_on_an_offer_whose_source_client_went_away_sends_nothing() {
    let t = ReviewTest::new();
    let a = t.connect();
    let b = t.connect();
    let (wa, da, _la, _oa) = wlr_device(&t, &a);
    let (wb, db, lb, ob) = wlr_device(&t, &b);
    let sends: Rc<RefCell<Vec<(String, OwnedFd)>>> = Rc::default();
    let source = wlr_source(&t, &a, &wa, &sends);
    da.send_set_selection(Some(&source));
    t.roundtrip(&a);
    t.roundtrip(&b);
    let offer = ob.borrow().last().cloned().expect("offer");

    a.client.tc.server_client.destroy();
    t.fixture.dispatch();
    t.roundtrip(&b);

    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    offer.send_receive("text/plain", write_end.as_fd());
    drop(write_end);
    t.roundtrip(&b);
    assert!(sends.borrow().is_empty());
    drop(read_end);

    // b's own selection works afterwards
    let b_sends: Rc<RefCell<Vec<(String, OwnedFd)>>> = Rc::default();
    let b_source = wlr_source(&t, &b, &wb, &b_sends);
    db.send_set_selection(Some(&b_source));
    t.roundtrip(&b);
    assert!(matches!(lb.selections.borrow().last(), Some(Some(_))));
    assert!(seat_selections().0);
    std::mem::forget(a);
}

/// A data-control source set as the selection and then destroyed by its
/// client right away (in the same batch of requests) leaves no selection
/// behind and no stale offer for the other device.
#[test]
fn source_destroyed_in_the_batch_that_set_it_clears_the_selection() {
    let t = ReviewTest::new();
    let a = t.connect();
    let b = t.connect();
    let (wa, da, _la, _oa) = wlr_device(&t, &a);
    let (_wb, _db, lb, _ob) = wlr_device(&t, &b);
    let sends = Rc::default();
    let source = wlr_source(&t, &a, &wa, &sends);

    da.send_set_selection(Some(&source));
    source.send_destroy();
    t.roundtrip(&a);
    t.roundtrip(&b);

    assert!(!seat_selections().0);
    assert_eq!(lb.selections.borrow().last(), Some(&None));
}

// ---------------------------------------------------------------------------
// Session lock
// ---------------------------------------------------------------------------

/// A locking client with a mapped lock surface goes away: the session stays
/// locked (the session lock only unlocks on unlock_and_destroy), every lock
/// object is freed and nothing panics while the surface, the lock surface
/// and the lock die in the client's order.
#[test]
fn locking_client_with_a_mapped_lock_surface_disconnecting_stays_locked() {
    let t = ReviewTest::new();
    let a = t.connect();
    let (_m, _lock, surface, lock_surface, server_lock_surface, configures) =
        lock_with_surface(&t, &a);
    let serial = configures.borrow().last().expect("configure").0;
    lock_surface.send_ack_configure(serial);
    give_texture(&server_lock_surface.surface());
    surface.send_commit();
    t.roundtrip(&a);
    assert!(server_lock_surface.surface().mapped.get());

    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _l = server_lock_surface
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    let weak_surface = server_lock_surface.downgrade();
    drop(server_lock_surface);

    a.client.tc.server_client.destroy();
    t.fixture.dispatch();

    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert!(destroyed.get() >= 1);
    assert!(!weak_surface.valid());
    std::mem::forget(a);
}

/// The lock goes first (destroy without unlock), then the wl_surface, then
/// the lock surface: the lock surface turns inert, survives its surface and
/// is freed by its own destroy request.
#[test]
fn lock_surface_outliving_its_lock_and_its_surface_is_freed_by_destroy() {
    let t = ReviewTest::new();
    let a = t.connect();
    let (_m, lock, surface, lock_surface, server_lock_surface, configures) =
        lock_with_surface(&t, &a);
    assert_eq!(
        configures.borrow().last().map(|c| (c.1, c.2)),
        Some((1280, 720))
    );
    // the test's log holds the last strong reference besides the protocol's
    t.new_locks.borrow_mut().clear();

    lock.send_destroy();
    t.roundtrip(&a);
    assert!(server_lock_surface.inert());

    surface.send_destroy();
    t.roundtrip(&a);
    assert!(!server_lock_surface.surface().valid());

    // an ack on the surface-less lock surface is harmless
    lock_surface.send_ack_configure(configures.borrow().last().unwrap().0);
    t.roundtrip(&a);

    let weak = server_lock_surface.downgrade();
    drop(server_lock_surface);
    lock_surface.send_destroy();
    t.roundtrip(&a);
    assert!(!weak.valid());
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
}

/// A monitor mode change after the lock surface's wl_surface is gone sends a
/// configure with the monitor's new size and nothing else.
#[test]
fn monitor_mode_change_reconfigures_a_lock_surface_without_a_surface() {
    let t = ReviewTest::new();
    let a = t.connect();
    let (_m, _lock, surface, _lock_surface, server_lock_surface, configures) =
        lock_with_surface(&t, &a);
    surface.send_destroy();
    t.roundtrip(&a);
    let before = configures.borrow().len();

    let monitor = t.monitor.borrow().clone();
    monitor.size.set(Vector2D::new(1920.0, 1080.0));
    monitor.events.mode_changed.emit(());
    t.roundtrip(&a);

    assert_eq!(configures.borrow().len(), before + 1);
    assert_eq!(
        configures.borrow().last().map(|c| (c.1, c.2)),
        Some((1920, 1080))
    );
    drop(server_lock_surface);
}

/// get_lock_surface on a wl_output whose monitor is gone: the session lock
/// makes the lock surface without a monitor, keeps it destroyable ("Keep the
/// resource destroyable if the output disappeared while the request was in
/// flight"), sends no configure and announces no lock surface.
#[test]
fn lock_surface_on_the_output_of_a_gone_monitor_is_destroyable_and_silent() {
    let t = ReviewTest::new();
    let a = t.connect();
    let manager =
        CcExtSessionLockManagerV1::new(a.client.bind(&EXT_SESSION_LOCK_MANAGER_V1_INTERFACE, 1));
    let surface = CcWlSurface::new(a.compositor.send_create_surface().expect("surface"));
    let lock = CcExtSessionLockV1::new(manager.send_lock().expect("lock"));
    t.roundtrip(&a);
    let server_lock = t.last_lock();
    let announced = Rc::new(Cell::new(0));
    let n = announced.clone();
    let _l = server_lock
        .events
        .new_lock_surface
        .listen(move |_| n.set(n.get() + 1));

    let monitor = std::mem::take(&mut *t.monitor.borrow_mut());
    let weak_monitor = monitor.downgrade();
    drop(monitor);
    assert!(!weak_monitor.valid());

    let lock_surface = CcExtSessionLockSurfaceV1::new(
        lock.send_get_lock_surface(&surface, &a.output)
            .expect("get_lock_surface"),
    );
    let configures: Log<(u32, u32, u32)> = log();
    let e = configures.clone();
    lock_surface.set_configure(move |_, serial, w, h| e.borrow_mut().push((serial, w, h)));
    t.roundtrip(&a);
    assert_eq!(announced.get(), 0);
    assert!(configures.borrow().is_empty());

    // a commit and an ack reach no handler, and the destroy request works
    surface.send_commit();
    lock_surface.send_ack_configure(1);
    lock_surface.send_destroy();
    t.roundtrip(&a);
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
}
