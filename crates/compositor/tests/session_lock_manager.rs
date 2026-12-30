// HyperWM tests of src/managers/session_lock_manager.rs and of the embedded
// shell's in-process lock (docs/DESKTOP.md section 4.9): ext-session-lock-v1
// clients over socketpairs on an in-process server, with the session lock, lock
// notify and fractional scale protocols. Expected values come from the session
// lock manager's rules, the session lock protocol and the protocol XML.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod common;
mod desktop_protocols_support;
mod desktop_state_support;
mod session_support;
mod surface_support;

use std::cell::RefCell;
use std::rc::Rc;

use common::{BoundClient, Fixture, Globals};
use desktop_protocols_support::{ProtocolGuard, Protocols};
use desktop_state_support::serve_options;
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::output::{WlOutputProtocol, proto_outputs};
use hyperwm_compositor::protocols::session_lock::PROTO_SESSION_LOCK;
use hyperwm_compositor::render::texture::ITexture;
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
use hyperwm_utils::memory::{Sp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use surface_support::TestTexture;

/// The lock fixture: the core globals, the desktop parts, the session lock,
/// lock notify and fractional scale protocols, and the session lock manager
/// created after them (as init_managers does after the protocol manager).
struct LockTest {
    events: Rc<RefCell<Vec<&'static str>>>,
    _listeners: Vec<ListenerHandle>,
    _options: std::collections::HashMap<String, ConfigSlotRef>,
    // Dropped before the fixture: the protocols reset before the display.
    _protocols: ProtocolGuard,
    fixture: Fixture,
}

impl LockTest {
    fn new(overrides: &[(&'static str, ConfigData)]) -> LockTest {
        let fixture = Fixture::new(Globals {
            compositor: true,
            presentation: true,
            seat: true,
            ..Globals::default()
        });
        let options = serve_options(overrides);
        session_support::install_desktop_parts();
        let protocols = Protocols {
            session_lock: true,
            lock_notify: true,
            fractional: true,
            ..Protocols::default()
        }
        .create();
        G_SESSION_LOCK_MANAGER.set(SessionLockManager::create());
        let events = Rc::new(RefCell::new(Vec::new()));
        let e = events.clone();
        let lock = G_SESSION_LOCK_MANAGER
            .pin()
            .events
            .lock
            .listen(move |_| e.borrow_mut().push("lock"));
        let e = events.clone();
        let unlock = G_SESSION_LOCK_MANAGER
            .pin()
            .events
            .unlock
            .listen(move |_| e.borrow_mut().push("unlock"));
        LockTest {
            events,
            _listeners: vec![lock, unlock],
            _options: options,
            _protocols: protocols,
            fixture,
        }
    }

    /// A monitor with an output and its wl_output global.
    fn monitor(&self, name: &str) -> MonitorSp {
        let m = session_support::add_monitor(
            name,
            Vector2D::new(0.0, 0.0),
            Vector2D::new(1280.0, 720.0),
        );
        let mm = m.clone();
        let protocol = make_shared_cyclic(|this| {
            WlOutputProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_OUTPUT_INTERFACE,
                4,
                &format!("WLOutput ({name})"),
                mm,
            )
        });
        protocol.self_.set(protocol.downgrade());
        proto_outputs(|o| o.insert(name.to_owned(), protocol));
        m
    }

    fn connect(&self) -> LockClient {
        let client = self.fixture.connect();
        let manager =
            CcExtSessionLockManagerV1::new(client.bind(&EXT_SESSION_LOCK_MANAGER_V1_INTERFACE, 1));
        let compositor = CcWlCompositor::new(client.bind(&WL_COMPOSITOR_INTERFACE, 6));
        let output = if client.global_version("wl_output").is_some() {
            Some(CcWlOutput::new(client.bind(&WL_OUTPUT_INTERFACE, 4)))
        } else {
            None
        };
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

    fn manager_events(&self) -> Vec<&'static str> {
        self.events.borrow().clone()
    }
}

impl Drop for LockTest {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        G_SESSION_LOCK_MANAGER.reset();
        session_support::remove_desktop_parts();
        set_populate_hook(None);
        flush_caches();
    }
}

struct LockClient {
    client: BoundClient,
    manager: Sp<CcExtSessionLockManagerV1>,
    compositor: Sp<CcWlCompositor>,
    output: Option<Sp<CcWlOutput>>,
}

/// The events a client lock got: "locked" / "finished".
fn lock_events(lock: &CcExtSessionLockV1) -> Rc<RefCell<Vec<&'static str>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    lock.set_locked(move |_| e.borrow_mut().push("locked"));
    let e = events.clone();
    lock.set_finished(move |_| e.borrow_mut().push("finished"));
    events
}

/// A hyperwm-lock-notify-v1 notification of `c` and the events it got:
/// "locked" / "unlocked".
fn lock_notification(t: &LockTest, c: &LockClient) -> Rc<RefCell<Vec<&'static str>>> {
    let notifier =
        CcHyperwmLockNotifierV1::new(c.client.bind(&HYPERWM_LOCK_NOTIFIER_V1_INTERFACE, 1));
    let notification = CcHyperwmLockNotificationV1::new(
        notifier
            .send_get_lock_notification()
            .expect("get_lock_notification"),
    );
    let notes = Rc::new(RefCell::new(Vec::new()));
    let n = notes.clone();
    notification.set_locked(move |_| n.borrow_mut().push("locked"));
    let n = notes.clone();
    notification.set_unlocked(move |_| n.borrow_mut().push("unlocked"));
    t.roundtrip(c);
    // the client's objects stay alive for the rest of the test
    std::mem::forget(notifier);
    std::mem::forget(notification);
    notes
}

/// A client's lock and its events.
fn lock(t: &LockTest, c: &LockClient) -> (Sp<CcExtSessionLockV1>, Rc<RefCell<Vec<&'static str>>>) {
    let lock = CcExtSessionLockV1::new(c.manager.send_lock().expect("lock"));
    let events = lock_events(&lock);
    t.roundtrip(c);
    (lock, events)
}

#[test]
fn a_clients_lock_without_active_monitors_is_locked_at_once() {
    let t = LockTest::new(&[]);
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();
    assert!(!slm().is_session_locked());
    assert!(slm().shall_consider_lock_missing());

    let (lock, events) = lock(&t, &c);
    t.roundtrip(&c);
    // "Normally the locked event is sent after each output rendered a lock
    // screen frame. When there are no active outputs, send it right away."
    assert_eq!(*events.borrow(), vec!["locked"]);
    assert!(slm().is_session_locked());
    assert!(slm().client_locked());
    assert!(!slm().client_denied());
    assert!(!slm().is_shell_locked());
    assert_eq!(t.manager_events(), vec!["lock"]);
    assert!(!slm().any_session_lock_surfaces_present());
    // the lock is fresh: not missing yet with the default lockdead delay
    assert!(!slm().shall_consider_lock_missing());

    // unlock_and_destroy: unlocked, and the lock is gone
    lock.send_unlock_and_destroy();
    t.roundtrip(&c);
    assert!(!slm().is_session_locked());
    assert!(!slm().client_locked());
    assert_eq!(t.manager_events(), vec!["lock", "unlock"]);
    assert!(slm().shall_consider_lock_missing());
}

#[test]
fn with_an_active_monitor_locked_waits_for_a_lock_frame() {
    let t = LockTest::new(&[]);
    let monitor = t.monitor("LOCK-1");
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();

    let (_lock, events) = lock(&t, &c);
    assert!(events.borrow().is_empty());
    assert!(!slm().client_locked());
    // the 5 s fallback timer runs
    let timer = slm().send_locked_timer();
    assert!(timer.valid());

    // the lock screen rendered on the only active monitor: locked, and the
    // fallback timer is gone
    slm().on_lockscreen_rendered_on_monitor(monitor.id.get() as u64);
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
    assert!(slm().client_locked());
    assert!(!slm().send_locked_timer().valid());
    // once sent, a later frame sends nothing more
    slm().on_lockscreen_rendered_on_monitor(monitor.id.get() as u64);
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
}

#[test]
fn the_fallback_timer_sends_locked() {
    let t = LockTest::new(&[]);
    let _monitor = t.monitor("LOCK-1");
    let c = t.connect();
    let (_lock, events) = lock(&t, &c);
    let timer = G_SESSION_LOCK_MANAGER.pin().send_locked_timer();
    // the timer fires (after 5 s; called here)
    timer.call(timer.clone());
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
    assert!(G_SESSION_LOCK_MANAGER.pin().client_locked());
}

#[test]
fn a_monitor_that_is_off_does_not_hold_up_locked() {
    let t = LockTest::new(&[]);
    let monitor = t.monitor("LOCK-1");
    monitor.dpms_status.set(false);
    let c = t.connect();
    let (_lock, events) = lock(&t, &c);
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
}

#[test]
fn relocking_is_denied_without_allow_session_lock_restore() {
    let t = LockTest::new(&[("misc:allow_session_lock_restore", ConfigData::Int(0))]);
    let c = t.connect();
    let (_first, first_events) = lock(&t, &c);
    t.roundtrip(&c);
    assert_eq!(*first_events.borrow(), vec!["locked"]);

    // the session is locked (`PROTO_SESSION_LOCK` is locked): a second lock
    // is denied
    let (_second, second_events) = lock(&t, &c);
    t.roundtrip(&c);
    assert_eq!(*second_events.borrow(), vec!["finished"]);
    assert_eq!(t.manager_events(), vec!["lock"]);
}

#[test]
fn a_lock_surface_is_tracked_and_focused_when_mapped() {
    let t = LockTest::new(&[]);
    let monitor = t.monitor("LOCK-1");
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();

    let surface_proxy = c.compositor.send_create_surface().expect("create_surface");
    let surface_id = surface_proxy.id();
    let surface = CcWlSurface::new(surface_proxy);
    let (lock, _events) = lock(&t, &c);
    let configures = Rc::new(RefCell::new(Vec::new()));
    let lock_surface = CcExtSessionLockSurfaceV1::new(
        lock.send_get_lock_surface(&surface, c.output.as_ref().expect("wl_output"))
            .expect("get_lock_surface"),
    );
    let cf = configures.clone();
    lock_surface.set_configure(move |_, serial, w, h| cf.borrow_mut().push((serial, w, h)));
    t.roundtrip(&c);
    let server_surface =
        WlSurfaceResource::from_resource(&c.client.server_object(surface_id).expect("surface"));

    // the surface is the session lock's, on the monitor; not mapped yet
    assert!(slm().is_surface_session_lock(server_surface.clone()));
    let id = monitor.id.get() as u64;
    assert!(slm().get_session_lock_surface_for_monitor(id).is_null());
    assert!(!slm().any_session_lock_surfaces_present());

    // ack, a buffer, commit: mapped
    let serial = configures.borrow()[0].0;
    lock_surface.send_ack_configure(serial);
    t.roundtrip(&c);
    let texture = make_shared(TestTexture::new(Vector2D::new(1280.0, 720.0), true));
    server_surface.current.borrow_mut().texture = upcast!(texture, dyn ITexture);
    server_surface.events.commit.emit(());
    assert!(slm().any_session_lock_surfaces_present());
    let entry = slm().get_session_lock_surface_for_monitor(id);
    assert!(entry.valid());
    assert_eq!(entry.pin().i_monitor_id.get(), id);
    assert!(entry.pin().view.valid());
    assert!(entry.pin().p_wlr_surface.get() == server_surface.downgrade());
    // another monitor has none
    assert!(slm().get_session_lock_surface_for_monitor(id + 1).is_null());

    // the lock surface goes: it leaves the list
    lock_surface.send_destroy();
    t.roundtrip(&c);
    assert!(!slm().any_session_lock_surfaces_present());
    assert!(slm().get_session_lock_surface_for_monitor(id).is_null());
}

#[test]
fn force_lock_and_force_unlock() {
    // restoring a lock is allowed (the locker of a session started locked)
    let t = LockTest::new(&[("misc:allow_session_lock_restore", ConfigData::Int(1))]);
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();

    slm().force_lock();
    assert!(slm().is_session_locked());
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(t.manager_events(), vec!["lock"]);

    // a client's lock while force-locked is taken (the start-locked command's locker)
    let (lock, events) = lock(&t, &c);
    t.roundtrip(&c);
    assert_eq!(*events.borrow(), vec!["locked"]);
    let _ = lock;

    slm().force_unlock();
    t.roundtrip(&c);
    assert!(!slm().is_session_locked());
    // force_unlock denies every lock (finished) and clears the manager's lock
    assert_eq!(*events.borrow(), vec!["locked", "finished"]);
    assert!(!slm().client_locked());
    assert_eq!(t.manager_events(), vec!["lock", "lock", "unlock"]);
}

#[test]
fn the_shells_lock() {
    let t = LockTest::new(&[]);
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();

    // not locked: an unlock does nothing
    assert!(!slm().shell_unlock());
    assert!(t.manager_events().is_empty());

    slm().shell_lock();
    assert!(slm().is_shell_locked());
    assert!(slm().is_session_locked());
    assert!(
        !PROTO_SESSION_LOCK.pin().is_locked(),
        "no client holds the lock"
    );
    assert_eq!(t.manager_events(), vec!["lock"]);
    // locking again changes nothing
    slm().shell_lock();
    assert_eq!(t.manager_events(), vec!["lock"]);
    assert!(focus_state().surface().is_null());

    assert!(slm().shell_unlock());
    assert!(!slm().is_shell_locked());
    assert!(!slm().is_session_locked());
    assert_eq!(t.manager_events(), vec!["lock", "unlock"]);
    let _ = c;
}

#[test]
fn the_shells_lock_with_a_clients_lock() {
    let t = LockTest::new(&[]);
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();

    let notes = lock_notification(&t, &c);
    let (lock, events) = lock(&t, &c);
    t.roundtrip(&c);
    assert_eq!(t.manager_events(), vec!["lock"]);
    // no active monitor: locked at once, and the lock notifier says so
    assert_eq!(*events.borrow(), vec!["locked"]);
    assert_eq!(*notes.borrow(), vec!["locked"]);

    // the session is locked already: the shell's lock fires no lock event
    slm().shell_lock();
    assert_eq!(t.manager_events(), vec!["lock"]);

    // the client unlocks while the shell still holds the session: it stays
    // locked, so neither an unlock event (the watchdog would restart a
    // crashed session unlocked) nor an unlocked notification
    lock.send_unlock_and_destroy();
    t.roundtrip(&c);
    assert_eq!(t.manager_events(), vec!["lock"]);
    assert_eq!(*notes.borrow(), vec!["locked"]);
    assert!(slm().is_session_locked());

    // the shell's unlock ends it
    assert!(slm().shell_unlock());
    t.roundtrip(&c);
    assert!(!slm().is_session_locked());
    assert_eq!(t.manager_events(), vec!["lock", "unlock"]);
    assert_eq!(*notes.borrow(), vec!["locked", "unlocked"]);
}

#[test]
fn a_crashing_locker_keeps_the_shells_lock_locked() {
    let t = LockTest::new(&[]);
    let c = t.connect();
    let slm = || G_SESSION_LOCK_MANAGER.pin();

    slm().shell_lock();
    let (_lock, _events) = lock(&t, &c);
    t.roundtrip(&c);
    assert_eq!(t.manager_events(), vec!["lock", "lock"]);

    // the locking client dies without unlocking: still locked
    c.client.tc.server_client.destroy();
    t.fixture.dispatch();
    assert!(slm().is_session_locked());
    assert!(PROTO_SESSION_LOCK.pin().is_locked());
    assert_eq!(t.manager_events(), vec!["lock", "lock"]);

    // the shell's unlock leaves the dead client's lock in force
    assert!(slm().shell_unlock());
    assert!(slm().is_session_locked());
    assert_eq!(t.manager_events(), vec!["lock", "lock"]);
}

#[test]
fn a_manager_built_with_new_ignores_clients_locks() {
    // the contract stub's constructor (tests of other units): no listener
    let t = LockTest::new(&[]);
    G_SESSION_LOCK_MANAGER.set(hyperwm_utils::memory::make_unique(SessionLockManager::new()));
    let c = t.connect();
    let (_lock, events) = lock(&t, &c);
    t.roundtrip(&c);
    assert!(events.borrow().is_empty());
    assert!(!G_SESSION_LOCK_MANAGER.pin().client_locked());
    // the protocol still marks the session locked
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
}
