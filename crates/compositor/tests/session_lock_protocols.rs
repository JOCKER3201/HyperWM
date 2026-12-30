// HyperWM tests of src/protocols/session_lock.rs and src/protocols/lock_notify.rs
// (the lock surface case of the wl_output tests is in output.rs):
// ext-session-lock-v1 and hyperwm-lock-notify-v1 with in-process clients over
// socketpairs. Expected values come from the protocol implementations and the
// protocol XMLs.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.

mod common;
mod desktop_protocols_support;
mod surface_support;

use std::cell::Cell;
use std::rc::Rc;

use common::{BoundClient, Fixture, Globals};
use desktop_protocols_support::{Log, Protocols, log, monitor_with_output};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::output::proto_outputs;
use hyperwm_compositor::protocols::lock_notify::PROTO_LOCK_NOTIFY;
use hyperwm_compositor::protocols::session_lock::{
    PROTO_SESSION_LOCK, SessionLock, SessionLockSurface,
};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_protocols::ext_session_lock_v1::ExtSessionLockSurfaceV1Error;
use hyperwm_test_client::client::ext_session_lock_v1::{
    CcExtSessionLockManagerV1, CcExtSessionLockSurfaceV1, CcExtSessionLockV1,
    EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::hyperwm_lock_notify_v1::{
    CcHyperwmLockNotificationV1, CcHyperwmLockNotifierV1, HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlOutput, CcWlSurface, WL_COMPOSITOR_INTERFACE, WL_OUTPUT_INTERFACE,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use surface_support::TestTexture;

/// The lock fixture: the core globals, a 1280x720 monitor with its
/// wl_output, and the session lock, lock notify and fractional scale
/// protocols.
struct LockTest {
    _options:
        std::collections::HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
    monitor: MonitorSp,
    new_locks: Log<Sp<SessionLock>>,
    _new_lock: ListenerHandle,
    // Dropped before the fixture: the protocols reset before the display.
    _protocols: desktop_protocols_support::ProtocolGuard,
    fixture: Fixture,
}

impl LockTest {
    fn new() -> LockTest {
        let options = desktop_protocols_support::serve_options(&[]);
        let fixture = Fixture::new(Globals {
            compositor: true,
            presentation: true,
            seat: true,
            seat_manager: true,
            ..Globals::default()
        });
        let protocols = Protocols {
            session_lock: true,
            lock_notify: true,
            fractional: true,
            ..Protocols::default()
        }
        .create();
        let (monitor, _output) = monitor_with_output("LOCK-1", 1280.0, 720.0);
        let new_locks = log();
        let n = new_locks.clone();
        let new_lock = PROTO_SESSION_LOCK
            .pin()
            .events
            .new_lock
            .listen(move |lock| n.borrow_mut().push(lock.clone()));
        LockTest {
            _options: options,
            monitor,
            new_locks,
            _new_lock: new_lock,
            _protocols: protocols,
            fixture,
        }
    }

    fn connect(&self) -> LockClient {
        let client = self.fixture.connect();
        let manager =
            CcExtSessionLockManagerV1::new(client.bind(&EXT_SESSION_LOCK_MANAGER_V1_INTERFACE, 1));
        let compositor = CcWlCompositor::new(client.bind(&WL_COMPOSITOR_INTERFACE, 6));
        let output = CcWlOutput::new(client.bind(&WL_OUTPUT_INTERFACE, 4));
        self.fixture.roundtrip(&client);
        LockClient {
            client,
            manager,
            compositor,
            output,
        }
    }

    fn roundtrip(&self, c: &LockClient) {
        self.fixture.roundtrip(&c.client);
    }

    /// The last lock the protocol announced.
    fn last_lock(&self) -> Sp<SessionLock> {
        self.new_locks.borrow().last().cloned().expect("a new lock")
    }
}

impl Drop for LockTest {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        let outputs = proto_outputs(std::mem::take);
        drop(outputs);
    }
}

struct LockClient {
    client: BoundClient,
    manager: Sp<CcExtSessionLockManagerV1>,
    compositor: Sp<CcWlCompositor>,
    output: Sp<CcWlOutput>,
}

/// The events a client lock got: "locked" / "finished".
fn lock_events(lock: &CcExtSessionLockV1) -> Log<&'static str> {
    let events = log();
    let e = events.clone();
    lock.set_locked(move |_| e.borrow_mut().push("locked"));
    let e = events.clone();
    lock.set_finished(move |_| e.borrow_mut().push("finished"));
    events
}

/// The configures (serial, width, height) a lock surface got.
fn configures(surface: &CcExtSessionLockSurfaceV1) -> Log<(u32, u32, u32)> {
    let events = log();
    let e = events.clone();
    surface.set_configure(move |_, serial, w, h| e.borrow_mut().push((serial, w, h)));
    events
}

/// A lock with a lock surface on the test output: (client lock, surface,
/// server surface, client lock surface, server lock surface).
struct LockedSurface {
    lock: Sp<CcExtSessionLockV1>,
    surface: Sp<CcWlSurface>,
    server_surface: Sp<WlSurfaceResource>,
    lock_surface: Sp<CcExtSessionLockSurfaceV1>,
    server_lock_surface: Sp<SessionLockSurface>,
    configures: Log<(u32, u32, u32)>,
}

fn lock_with_surface(t: &LockTest, c: &LockClient) -> LockedSurface {
    let surface_proxy = c.compositor.send_create_surface().expect("create_surface");
    let surface_id = surface_proxy.id();
    let surface = CcWlSurface::new(surface_proxy);
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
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
    let configures = configures(&lock_surface);
    t.roundtrip(c);
    let server_lock_surface = new_surfaces
        .borrow()
        .last()
        .cloned()
        .expect("new lock surface");
    let server_surface =
        WlSurfaceResource::from_resource(&c.client.server_object(surface_id).expect("surface"));
    LockedSurface {
        lock,
        surface,
        server_surface,
        lock_surface,
        server_lock_surface,
        configures,
    }
}

/// Gives the server surface a texture, as a committed buffer would.
fn give_texture(surface: &WlSurfaceResource) {
    let texture = make_shared(TestTexture::new(Vector2D::new(1280.0, 720.0), true));
    surface.current.borrow_mut().texture = upcast!(texture, dyn ITexture);
}

#[test]
fn lock_marks_the_session_locked_and_announces_the_lock() {
    let t = LockTest::new();
    let c = t.connect();
    assert!(!PROTO_SESSION_LOCK.pin().is_locked());

    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    let events = lock_events(&lock);
    t.roundtrip(&c);

    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(t.new_locks.borrow().len(), 1);
    assert!(t.last_lock().good());
    // the protocol does not answer by itself: the session lock manager sends
    // locked or finished
    assert!(events.borrow().is_empty());

    t.last_lock().send_locked();
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
}

#[test]
fn send_denied_sends_finished_and_makes_the_lock_inert() {
    let t = LockTest::new();
    let c = t.connect();
    let surface = CcWlSurface::new(c.compositor.send_create_surface().expect("surface"));
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    let events = lock_events(&lock);
    t.roundtrip(&c);
    let server_lock = t.last_lock();
    let new_surfaces = Rc::new(Cell::new(0));
    let n = new_surfaces.clone();
    let _l = server_lock
        .events
        .new_lock_surface
        .listen(move |_| n.set(n.get() + 1));

    server_lock.send_denied();
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["finished"]);

    // an inert lock ignores get_lock_surface: no lock surface object exists
    let proxy = lock
        .send_get_lock_surface(&surface, &c.output)
        .expect("get_lock_surface");
    let id = proxy.id();
    t.roundtrip(&c);
    assert_eq!(new_surfaces.get(), 0);
    assert!(c.client.server_object(id).is_none());
}

#[test]
fn unlock_and_destroy_unlocks_and_destroys_the_lock() {
    let t = LockTest::new();
    let c = t.connect();
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    t.roundtrip(&c);
    let server_lock = t.last_lock();
    server_lock.send_locked();
    let unlocked = Rc::new(Cell::new(0));
    let destroyed = Rc::new(Cell::new(0));
    let u = unlocked.clone();
    let _u = server_lock
        .events
        .unlock_and_destroy
        .listen(move |_| u.set(u.get() + 1));
    let d = destroyed.clone();
    let _d = server_lock
        .events
        .destroyed
        .listen(move |_| d.set(d.get() + 1));
    let weak = server_lock.downgrade();
    t.new_locks.borrow_mut().clear();
    drop(server_lock);

    lock.send_unlock_and_destroy();
    t.roundtrip(&c);

    assert!(!PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(unlocked.get(), 1);
    assert_eq!(destroyed.get(), 1);
    assert!(weak.expired());
}

#[test]
fn unlock_and_destroy_on_an_inert_lock_only_destroys_it() {
    let t = LockTest::new();
    let c = t.connect();
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    t.roundtrip(&c);
    let server_lock = t.last_lock();
    server_lock.send_denied();
    let unlocked = Rc::new(Cell::new(0));
    let u = unlocked.clone();
    let _u = server_lock
        .events
        .unlock_and_destroy
        .listen(move |_| u.set(u.get() + 1));
    let weak = server_lock.downgrade();
    t.new_locks.borrow_mut().clear();
    drop(server_lock);

    lock.send_unlock_and_destroy();
    t.roundtrip(&c);

    // the protocol's locked state is the session lock manager's business here
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(unlocked.get(), 0);
    assert!(weak.expired());
}

#[test]
fn destroying_the_lock_without_unlocking_keeps_the_session_locked() {
    let t = LockTest::new();
    let c = t.connect();
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    t.roundtrip(&c);
    let server_lock = t.last_lock();
    server_lock.send_locked();
    let unlocked = Rc::new(Cell::new(0));
    let destroyed = Rc::new(Cell::new(0));
    let u = unlocked.clone();
    let _u = server_lock
        .events
        .unlock_and_destroy
        .listen(move |_| u.set(u.get() + 1));
    let d = destroyed.clone();
    let _d = server_lock
        .events
        .destroyed
        .listen(move |_| d.set(d.get() + 1));
    t.new_locks.borrow_mut().clear();
    drop(server_lock);

    // ext_session_lock_v1.destroy on a locked lock is a client error the
    // protocol does not police; the session stays locked
    lock.send_destroy();
    t.roundtrip(&c);

    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(unlocked.get(), 0);
    assert_eq!(destroyed.get(), 1);
}

#[test]
fn a_locking_client_that_dies_leaves_the_session_locked() {
    let t = LockTest::new();
    let c = t.connect();
    let _lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    t.roundtrip(&c);
    let server_lock = t.last_lock();
    server_lock.send_locked();
    let unlocked = Rc::new(Cell::new(0));
    let destroyed = Rc::new(Cell::new(0));
    let u = unlocked.clone();
    let _u = server_lock
        .events
        .unlock_and_destroy
        .listen(move |_| u.set(u.get() + 1));
    let d = destroyed.clone();
    let _d = server_lock
        .events
        .destroyed
        .listen(move |_| d.set(d.get() + 1));
    let weak = server_lock.downgrade();
    t.new_locks.borrow_mut().clear();
    drop(server_lock);

    // the client crashes
    c.client.tc.server_client.destroy();
    t.fixture.dispatch();

    assert!(weak.expired());
    assert_eq!(destroyed.get(), 1);
    assert_eq!(unlocked.get(), 0);
    assert!(PROTO_SESSION_LOCK.pin().is_locked());

    // a new client can take over the lock
    let c2 = t.connect();
    let lock2 = CcExtSessionLockV1::new(c2.manager.send_lock().expect("lock"));
    let events = lock_events(&lock2);
    t.roundtrip(&c2);
    assert_eq!(t.new_locks.borrow().len(), 1);
    t.last_lock().send_locked();
    t.roundtrip(&c2);
    assert_eq!(*events.borrow(), vec!["locked"]);
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
}

#[test]
fn a_dying_client_with_lock_surfaces_leaves_the_session_locked() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    t.last_lock().send_locked();
    let surface_destroyed = Rc::new(Cell::new(0));
    let s = surface_destroyed.clone();
    let _s = ls
        .server_lock_surface
        .events
        .destroy
        .listen(move |_| s.set(s.get() + 1));
    let weak_surface = ls.server_lock_surface.downgrade();
    drop(ls.server_lock_surface);
    t.new_locks.borrow_mut().clear();

    c.client.tc.server_client.destroy();
    t.fixture.dispatch();

    assert!(weak_surface.expired());
    assert!(surface_destroyed.get() >= 1);
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
}

#[test]
fn force_lock_and_force_unlock_reach_every_lock_and_lock_notify() {
    let t = LockTest::new();
    let c = t.connect();
    let notifier =
        CcHyperwmLockNotifierV1::new(c.client.bind(&HYPERWM_LOCK_NOTIFIER_V1_INTERFACE, 1));
    let notification = CcHyperwmLockNotificationV1::new(
        notifier.send_get_lock_notification().expect("notification"),
    );
    let notes = log();
    let n = notes.clone();
    notification.set_locked(move |_| n.borrow_mut().push("locked"));
    let n = notes.clone();
    notification.set_unlocked(move |_| n.borrow_mut().push("unlocked"));
    let a = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock a"));
    let b = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock b"));
    let events_a = lock_events(&a);
    let events_b = lock_events(&b);
    t.roundtrip(&c);

    PROTO_SESSION_LOCK.pin().force_lock();
    t.roundtrip(&c);
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(*events_a.borrow(), vec!["locked"]);
    assert_eq!(*events_b.borrow(), vec!["locked"]);
    // sending `locked` calls the on-locked handler per lock, then forces the lock once
    // more: the notification is sent once
    assert_eq!(*notes.borrow(), vec!["locked"]);

    PROTO_SESSION_LOCK.pin().force_unlock();
    t.roundtrip(&c);
    assert!(!PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(*events_a.borrow(), vec!["locked", "finished"]);
    assert_eq!(*events_b.borrow(), vec!["locked", "finished"]);
    assert_eq!(*notes.borrow(), vec!["locked", "unlocked"]);
}

#[test]
fn get_lock_surface_configures_with_the_monitor_size() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);

    assert!(ls.server_lock_surface.good());
    assert!(!ls.server_lock_surface.inert());
    assert!(ls.server_lock_surface.monitor() == t.monitor);
    assert!(ls.server_lock_surface.surface() == ls.server_surface);
    let configures = ls.configures.borrow().clone();
    assert_eq!(configures.len(), 1);
    assert_eq!((configures[0].1, configures[0].2), (1280, 720));

    // a mode change configures again with the new size
    t.monitor.size.set(Vector2D::new(1920.0, 1080.0));
    t.monitor.events.mode_changed.emit(());
    t.roundtrip(&c);
    let configures = ls.configures.borrow().clone();
    assert_eq!(configures.len(), 2);
    assert_eq!((configures[1].1, configures[1].2), (1920, 1080));
    let _ = (&ls.lock, &ls.surface, &ls.lock_surface);
}

#[test]
fn commit_without_a_buffer_is_a_null_buffer_error() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    let id = ls.lock_surface.proxy().expect("proxy").id();

    ls.surface.send_commit();
    let (object, code, _message) = t.fixture.expect_error(&c.client);
    assert_eq!(object, id);
    assert_eq!(code, ExtSessionLockSurfaceV1Error::NULL_BUFFER.0);
}

#[test]
fn commit_before_the_first_ack_is_an_error() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    let id = ls.lock_surface.proxy().expect("proxy").id();

    give_texture(&ls.server_surface);
    ls.server_surface.events.commit.emit(());
    let (object, code, _message) = t.fixture.expect_error(&c.client);
    assert_eq!(object, id);
    assert_eq!(
        code,
        ExtSessionLockSurfaceV1Error::COMMIT_BEFORE_FIRST_ACK.0
    );
}

#[test]
fn ack_then_commit_maps_and_later_commits_are_commit_events() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    let maps = Rc::new(Cell::new(0));
    let commits = Rc::new(Cell::new(0));
    let m = maps.clone();
    let _m = ls
        .server_lock_surface
        .events
        .map
        .listen(move |_| m.set(m.get() + 1));
    let k = commits.clone();
    let _k = ls
        .server_lock_surface
        .events
        .commit
        .listen(move |_| k.set(k.get() + 1));

    let serial = ls.configures.borrow()[0].0;
    ls.lock_surface.send_ack_configure(serial);
    t.roundtrip(&c);
    assert!(ls.server_surface.pending.borrow().updated.session_lock);

    give_texture(&ls.server_surface);
    ls.server_surface.events.commit.emit(());
    assert_eq!(maps.get(), 1);
    assert_eq!(commits.get(), 0);
    assert!(ls.server_surface.mapped.get());

    ls.server_surface.events.commit.emit(());
    assert_eq!(maps.get(), 1);
    assert_eq!(commits.get(), 1);
}

#[test]
fn destroying_the_lock_surface_emits_destroy_and_unmaps() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    let serial = ls.configures.borrow()[0].0;
    ls.lock_surface.send_ack_configure(serial);
    t.roundtrip(&c);
    give_texture(&ls.server_surface);
    ls.server_surface.events.commit.emit(());
    assert!(ls.server_surface.mapped.get());

    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _d = ls
        .server_lock_surface
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    let weak = ls.server_lock_surface.downgrade();
    drop(ls.server_lock_surface);

    ls.lock_surface.send_destroy();
    t.roundtrip(&c);

    assert!(weak.expired());
    // the destroy request emits it, and the destructor once more ("just in case")
    assert_eq!(destroyed.get(), 2);
    assert!(!ls.server_surface.mapped.get());
}

#[test]
fn destroying_the_wl_surface_first_leaves_an_empty_lock_surface() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    let serial = ls.configures.borrow()[0].0;
    ls.lock_surface.send_ack_configure(serial);
    t.roundtrip(&c);
    give_texture(&ls.server_surface);
    ls.server_surface.events.commit.emit(());
    assert!(ls.server_surface.mapped.get());
    let server_surface = ls.server_surface.downgrade();
    drop(ls.server_surface);

    ls.surface.send_destroy();
    t.roundtrip(&c);

    assert!(server_surface.expired());
    assert!(ls.server_lock_surface.surface().is_null());
    assert!(ls.server_lock_surface.good());
}

#[test]
fn lock_surface_turns_inert_when_its_lock_goes_away() {
    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);
    t.new_locks.borrow_mut().clear();
    assert!(!ls.server_lock_surface.inert());

    ls.lock.send_destroy();
    t.roundtrip(&c);

    assert!(ls.server_lock_surface.inert());
    assert!(ls.server_lock_surface.good());
}

#[test]
fn manager_destroy_keeps_existing_locks() {
    let t = LockTest::new();
    let c = t.connect();
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    let events = lock_events(&lock);
    t.roundtrip(&c);
    c.manager.send_destroy();
    t.roundtrip(&c);

    t.last_lock().send_locked();
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
}

// hyperwm-lock-notify-v1

/// A lock notification and the events it got.
fn notification(
    t: &LockTest,
    c: &LockClient,
) -> (Sp<CcHyperwmLockNotificationV1>, Log<&'static str>) {
    let notifier =
        CcHyperwmLockNotifierV1::new(c.client.bind(&HYPERWM_LOCK_NOTIFIER_V1_INTERFACE, 1));
    let notification = CcHyperwmLockNotificationV1::new(
        notifier.send_get_lock_notification().expect("notification"),
    );
    let notes = log();
    let n = notes.clone();
    notification.set_locked(move |_| n.borrow_mut().push("locked"));
    let n = notes.clone();
    notification.set_unlocked(move |_| n.borrow_mut().push("unlocked"));
    t.roundtrip(c);
    std::mem::forget(notifier);
    (notification, notes)
}

#[test]
fn lock_notify_follows_locked_and_unlocked() {
    let t = LockTest::new();
    let c = t.connect();
    let (_notification, notes) = notification(&t, &c);

    PROTO_LOCK_NOTIFY.pin().on_locked();
    t.roundtrip(&c);
    assert_eq!(*notes.borrow(), vec!["locked"]);

    // a second on_locked is refused (already locked): no event
    PROTO_LOCK_NOTIFY.pin().on_locked();
    t.roundtrip(&c);
    assert_eq!(*notes.borrow(), vec!["locked"]);

    PROTO_LOCK_NOTIFY.pin().on_unlocked();
    t.roundtrip(&c);
    assert_eq!(*notes.borrow(), vec!["locked", "unlocked"]);

    // on_unlocked while unlocked is refused
    PROTO_LOCK_NOTIFY.pin().on_unlocked();
    t.roundtrip(&c);
    assert_eq!(*notes.borrow(), vec!["locked", "unlocked"]);
}

#[test]
fn lock_notification_created_while_locked_gets_locked_at_once() {
    let t = LockTest::new();
    let c = t.connect();
    PROTO_LOCK_NOTIFY.pin().on_locked();
    let (_notification, notes) = notification(&t, &c);
    assert_eq!(*notes.borrow(), vec!["locked"]);
}

#[test]
fn session_lock_drives_lock_notify() {
    let t = LockTest::new();
    let c = t.connect();
    let (_notification, notes) = notification(&t, &c);
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    t.roundtrip(&c);

    t.last_lock().send_locked();
    t.roundtrip(&c);
    assert_eq!(*notes.borrow(), vec!["locked"]);

    t.new_locks.borrow_mut().clear();
    lock.send_unlock_and_destroy();
    t.roundtrip(&c);
    assert_eq!(*notes.borrow(), vec!["locked", "unlocked"]);
}

#[test]
fn destroyed_notification_gets_no_more_events() {
    let t = LockTest::new();
    let c = t.connect();
    let (notification, notes) = notification(&t, &c);
    notification.send_destroy();
    t.roundtrip(&c);

    PROTO_LOCK_NOTIFY.pin().on_locked();
    t.roundtrip(&c);
    assert!(notes.borrow().is_empty());
}

#[test]
fn the_lock_screen_view_follows_its_lock_surface() {
    use hyperwm_compositor::desktop::view::session_lock::SessionLock as LockView;
    use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
    use hyperwm_compositor::desktop::view::view::{IView, ViewType};
    use hyperwm_compositor::desktop::view::wl_surface::WlSurface;
    use hyperwm_utils::math::CBox;

    let t = LockTest::new();
    let c = t.connect();
    let ls = lock_with_surface(&t, &c);

    // the session lock view's `create`, as the session lock manager makes
    // it for a new lock surface
    let view = LockView::create(ls.server_lock_surface.clone());
    assert_eq!(view.type_(), ViewType::LockScreen);
    assert!(view.desktop_component());
    assert!(!view.cant_lock_cursor());
    assert!(view.monitor() == t.monitor);
    let as_view = upcast!(view.clone(), dyn IView);
    assert!(LockView::from_view(as_view.clone()) == view);
    assert!(LockView::from_view(Sp::null()).is_null());
    // the client surface now belongs to the lock-screen view
    assert!(WlSurface::from_resource(ls.server_surface.clone()).view() == as_view);

    // the geometry is the monitor's logical box; nothing is mapped yet
    let monitor_box = t.monitor.logical_box();
    assert_eq!(monitor_box, CBox::new(0.0, 0.0, 1280.0, 720.0));
    assert_eq!(view.geometric_box(GeometricValueType::Current), monitor_box);
    assert_eq!(
        view.position(GeometricValueType::Goal),
        Vector2D::new(0.0, 0.0)
    );
    assert_eq!(
        view.size(GeometricValueType::Goal),
        Vector2D::new(1280.0, 720.0)
    );
    assert!(!view.mapped());
    assert_eq!(view.surface_logical_box(), None);
    assert_eq!(view.logical_box(), None);

    // ack + a commit with a buffer maps the surface, and with it the view
    let serial = ls.configures.borrow()[0].0;
    ls.lock_surface.send_ack_configure(serial);
    t.roundtrip(&c);
    give_texture(&ls.server_surface);
    ls.server_surface.events.commit.emit(());
    assert!(view.mapped());
    assert_eq!(view.surface_logical_box(), Some(monitor_box));
    assert_eq!(view.logical_box(), Some(monitor_box));

    // the lock surface goes: the view keeps no geometry and no monitor
    let lock_surface = ls.server_lock_surface.clone();
    drop(ls.server_lock_surface);
    ls.lock_surface.send_destroy();
    t.roundtrip(&c);
    drop(lock_surface);
    assert!(view.monitor().is_null());
    assert_eq!(
        view.geometric_box(GeometricValueType::Current),
        CBox::default()
    );
    assert_eq!(view.surface_logical_box(), None);
}
