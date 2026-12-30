// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// HyperWM addition (docs/DESKTOP.md section 4.9): the embedded shell's
// in-process lock (`shell_lock`, `shell_unlock`, `is_shell_locked`), which
// hyperwm-embed's `Host::lock`/`Host::unlock` call. `is_session_locked()` is
// true for a client's lock (ext-session-lock) and for the shell's. A client's
// lock fires the `lock` and `unlock` events, except that its unlock fires no
// `unlock` while the shell still holds its lock; the shell's fires `lock` when the session was not locked before and `unlock` when it is
// no longer locked afterwards.
//
// `SessionLockManager::create()` builds the manager with `make_unique_cyclic`, since its listener on the session lock protocol captures `this`, and installs it; `new()` builds the members only (contract stubs and tests of other units use it), so its manager never sees a client's lock.
// The session lock protocol is reached through `try_pin` where the constructor and `is_session_locked` use it: managers built in tests run without the protocol, which then counts as not locked.
// `SessionLockSurfaceEntry` captures `this` in its listeners: it is built with `make_shared_cyclic` (`SessionLockSurfaceEntry::new(this, surface)`); removing a lock surface takes `&SessionLockSurfaceEntry`.
// Resetting the surface of the focus state resets the copy `surface()` returns, which changes nothing; the comparison is kept and the reset is a no-op.
// The start-locked command of the compositor is read through `G_COMPOSITOR.try_pin()`: without a compositor (tests) there is no start-locked command.
// Damaging a monitor goes through `G_RENDERER.try_pin()`: without a renderer (tests of this manager) nothing is damaged.
// The timer callback reaches the manager through `G_SESSION_LOCK_MANAGER`.
// Locking (a client's lock and the shell's) also releases an input capture under way, cancels a client's touch sequence, takes the tablet tools from their surfaces and moves the pointer's focus off the client (`take_input_from_clients`): otherwise the capturing client would get the keys typed on the lock screen, a finger or pen down before the lock would keep drawing in its window, and a click without a motion would reach the window under the pointer until a lock surface mapped (never, for a locker that died).
// A client's unlock while the embedded shell still holds its lock emits no `unlock` event: the session stays locked.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_utils::global;
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::session_lock::SessionLock as SessionLockView;
use crate::helpers::time::timer::Timer;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::fractional_scale::PROTO_FRACTIONAL;
use crate::protocols::input_capture::PROTO_INPUT_CAPTURE;
use crate::protocols::lock_notify::PROTO_LOCK_NOTIFY;
use crate::protocols::session_lock::{PROTO_SESSION_LOCK, SessionLock, SessionLockSurface};
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::MonitorId;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// Damages the monitor while the renderer exists.
fn damage_monitor(monitor: &crate::desktop::desktop_types::MonitorSp) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_monitor(monitor);
    }
}

/// What clients lose when the session gets locked besides the
/// keyboard focus and the seat grab: an input capture under way
/// is released (its client would otherwise get every key typed on the lock
/// screen; no barrier activates one while locked, see the pointer manager's
/// `move_`), a client's touch sequence ends cancelled
/// (`InputManager::cancel_client_touches_for_lock`), tablet tools leave the
/// surfaces they are on (`InputManager::unfocus_tablet_tools`), and the
/// pointer leaves the client it is over, to a lock surface or to nothing, as
/// a lock surface's map moves it (until then, and with no lock
/// surface at all, a click without a motion reached that client). While
/// locked no input reaches clients but the lock surfaces.
fn take_input_from_clients() {
    if let Some(capture) = PROTO_INPUT_CAPTURE.try_pin()
        && capture.is_captured()
    {
        capture.force_release();
    }
    if let Some(input) = G_INPUT_MANAGER.try_pin() {
        input.cancel_client_touches_for_lock();
        input.unfocus_tablet_tools();
        input.simulate_mouse_movement();
    }
}

/// The listeners of the session lock surface.
#[derive(Default)]
pub struct SessionLockSurfaceListeners {
    pub map: ListenerHandle,
    pub destroy: ListenerHandle,
    pub commit: ListenerHandle,
}

/// The session lock surface entry.
pub struct SessionLockSurfaceEntry {
    pub surface: Mut<Wp<SessionLockSurface>>,
    pub p_wlr_surface: Mut<Wp<WlSurfaceResource>>,
    pub view: Mut<Sp<SessionLockView>>,
    pub i_monitor_id: Mut<u64>,
    pub mapped: Mut<bool>,
    pub listeners: Mut<SessionLockSurfaceListeners>,
}

impl Object for SessionLockSurfaceEntry {}
hyperwm_utils::impl_castable!(SessionLockSurfaceEntry);

impl SessionLockSurfaceEntry {
    /// Creates the entry of a session lock surface; `this` is the entry's own
    /// weak pointer, which its listeners capture.
    pub fn new(
        this: &Wp<SessionLockSurfaceEntry>,
        surface_: Sp<SessionLockSurface>,
    ) -> SessionLockSurfaceEntry {
        let s = SessionLockSurfaceEntry {
            surface: Mut::new(surface_.downgrade()),
            p_wlr_surface: Mut::new(Wp::null()),
            view: Mut::new(Sp::null()),
            i_monitor_id: Mut::new(u64::MAX),
            mapped: Mut::new(false),
            listeners: Mut::new(SessionLockSurfaceListeners::default()),
        };

        s.p_wlr_surface.set(s.surface.pin().surface().downgrade());

        let t = this.clone();
        s.listeners.borrow_mut().map = surface_.events.map.listen(move |_| {
            let this = t.pin();
            this.mapped.set(true);

            G_INPUT_MANAGER.pin().simulate_mouse_movement();

            let pmonitor = monitor_state()
                .query()
                .id(this.i_monitor_id.get() as MonitorId)
                .run();

            if pmonitor.valid() {
                damage_monitor(&pmonitor);
            }
        });

        let t = this.clone();
        s.listeners.borrow_mut().destroy = surface_.events.destroy.listen(move |_| {
            let this = t.pin();
            if this.p_wlr_surface.get() == focus_state().surface() {
                // resets the copy `surface()` returns (a no-op)
            }

            G_SESSION_LOCK_MANAGER
                .pin()
                .remove_session_lock_surface(&this);
        });

        let t = this.clone();
        s.listeners.borrow_mut().commit = surface_.events.commit.listen(move |_| {
            let this = t.pin();
            let pmonitor = monitor_state()
                .query()
                .id(this.i_monitor_id.get() as MonitorId)
                .run();

            if this.mapped.get() && !focus_state().surface().valid() {
                G_INPUT_MANAGER.pin().simulate_mouse_movement();
            }

            if pmonitor.valid() {
                damage_monitor(&pmonitor);
            }
        });

        s
    }
}

/// The listeners of the session lock entry.
#[derive(Default)]
pub struct SessionLockEntryListeners {
    pub new_surface: ListenerHandle,
    pub unlock: ListenerHandle,
    pub destroy: ListenerHandle,
}

/// The session lock entry.
pub struct SessionLockEntry {
    pub lock: Mut<Wp<SessionLock>>,
    pub lock_timer: Mut<Timer>,
    pub send_locked_timer: Mut<Sp<EventLoopTimer>>,
    pub v_session_lock_surfaces: Mut<Vec<Sp<SessionLockSurfaceEntry>>>,
    pub listeners: Mut<SessionLockEntryListeners>,
    pub has_sent_locked: Mut<bool>,
    pub has_sent_denied: Mut<bool>,
    pub locked_monitors: Mut<HashSet<u64>>,
}

impl Object for SessionLockEntry {}
hyperwm_utils::impl_castable!(SessionLockEntry);

impl Default for SessionLockEntry {
    fn default() -> Self {
        SessionLockEntry {
            lock: Mut::new(Wp::null()),
            lock_timer: Mut::new(Timer::default()),
            send_locked_timer: Mut::new(Sp::null()),
            v_session_lock_surfaces: Mut::new(Vec::new()),
            listeners: Mut::new(SessionLockEntryListeners::default()),
            has_sent_locked: Mut::new(false),
            has_sent_denied: Mut::new(false),
            locked_monitors: Mut::new(HashSet::new()),
        }
    }
}

/// The session lock manager events.
#[derive(Default)]
pub struct SessionLockManagerEvents {
    pub lock: SignalT<()>,
    pub unlock: SignalT<()>,
}

/// The listeners of the session lock manager.
#[derive(Default)]
pub struct SessionLockManagerListeners {
    pub new_lock: ListenerHandle,
}

/// The session lock manager.
pub struct SessionLockManager {
    pub events: SessionLockManagerEvents,
    session_lock: Mut<Up<SessionLockEntry>>,
    listeners: Mut<SessionLockManagerListeners>,
    /// The manager itself (the `this` of the listeners' closures); null for a manager
    /// built with `new()`.
    self_: Mut<Wp<SessionLockManager>>,
    /// HyperWM: the embedded shell holds the session lock in process
    /// (hyperwm-embed's `Host::lock`; docs/DESKTOP.md section 4.9).
    shell_locked: Mut<bool>,
}

impl Object for SessionLockManager {}
hyperwm_utils::impl_castable!(SessionLockManager);

impl SessionLockManager {
    /// The members of the manager without its listener on
    /// the session lock protocol (see `create`).
    pub fn new() -> SessionLockManager {
        SessionLockManager {
            events: SessionLockManagerEvents::default(),
            session_lock: Mut::new(Up::null()),
            listeners: Mut::new(SessionLockManagerListeners::default()),
            self_: Mut::new(Wp::null()),
            shell_locked: Mut::new(false),
        }
    }

    /// The manager with its listener on
    /// the session lock protocol's new locks.
    pub fn create() -> Up<SessionLockManager> {
        make_unique_cyclic(|this: &Wp<SessionLockManager>| {
            let s = SessionLockManager {
                self_: Mut::new(this.clone()),
                ..SessionLockManager::new()
            };

            if let Some(proto) = PROTO_SESSION_LOCK.try_pin() {
                let t = this.clone();
                s.listeners.borrow_mut().new_lock = proto.events.new_lock.listen(move |lock| {
                    t.pin().on_new_session_lock(lock.clone());
                });
            }

            s
        })
    }

    fn on_new_session_lock(&self, p_lock: Sp<SessionLock>) {
        let pallowrelock = ConfigValue::<i64>::new("misc:allow_session_lock_restore");

        let start_locked_command_empty = G_COMPOSITOR
            .try_pin()
            .is_none_or(|c| c.start_locked_command.borrow().is_empty());

        if PROTO_SESSION_LOCK.pin().is_locked()
            && pallowrelock.get() == 0
            && start_locked_command_empty
        {
            log!(
                Debug,
                "Cannot re-lock, misc:allow_session_lock_restore is disabled"
            );
            p_lock.send_denied();
            return;
        }

        if self.session_lock.valid() && !self.client_denied() && !self.client_locked() {
            return; // Not allowing to relock in case the old lock is still in a limbo
        }

        log!(Debug, "Session got locked by {:x}", p_lock.addr());

        let entry = hyperwm_utils::memory::make_unique(SessionLockEntry::default());
        entry.lock.set(p_lock.downgrade());
        entry.lock_timer.borrow_mut().reset();
        let old = self.session_lock.replace(entry);
        drop(old);

        let this = self.self_.get();

        let t = this.clone();
        let new_surface =
            p_lock
                .events
                .new_lock_surface
                .listen(move |surface: &Sp<SessionLockSurface>| {
                    let this = t.pin();
                    let pmonitor = surface.monitor();

                    let surf = surface.clone();
                    let newsurface = make_shared_cyclic(|s| SessionLockSurfaceEntry::new(s, surf));
                    this.session_lock
                        .pin()
                        .v_session_lock_surfaces
                        .push(newsurface.clone());
                    newsurface.i_monitor_id.set(pmonitor.id.get() as u64);
                    PROTO_FRACTIONAL
                        .pin()
                        .send_scale(surface.surface(), pmonitor.scale.get());

                    newsurface
                        .view
                        .set(SessionLockView::create(surface.clone()));
                });
        self.session_lock.pin().listeners.borrow_mut().new_surface = new_surface;

        let t = this.clone();
        let unlock = p_lock.events.unlock_and_destroy.listen(move |_| {
            let this = t.pin();
            // while the embedded shell still holds its lock the session stays locked: no `unlock` (the watchdog would restart a crashed session unlocked).
            if !this.shell_locked.get() {
                this.events.unlock.emit(());
            }

            let old = this.session_lock.replace(Up::null());
            drop(old);
            G_INPUT_MANAGER.pin().refocus(None);

            // HyperWM: the kiosk outputs go blank or show again too (docs/KIOSK.md section 5)
            for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
                damage_monitor(&m);
            }
        });
        self.session_lock.pin().listeners.borrow_mut().unlock = unlock;

        let t = this.clone();
        let destroy = p_lock.events.destroyed.listen(move |_| {
            let this = t.pin();
            let old = this.session_lock.replace(Up::null());
            drop(old);
            focus_state().raw_surface_focus(Sp::null(), Sp::null());

            // HyperWM: the kiosk outputs go blank or show again too (docs/KIOSK.md section 5)
            for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
                damage_monitor(&m);
            }
        });
        self.session_lock.pin().listeners.borrow_mut().destroy = destroy;

        self.events.lock.emit(());

        focus_state().raw_surface_focus(Sp::null(), Sp::null());
        G_SEAT_MANAGER.pin().set_grab(Sp::null());
        // an input capture and a client's touch sequence under way end too (`take_input_from_clients`).
        take_input_from_clients();

        let noactivemons = monitor_state()
            .monitors()
            .iter()
            .all(|m| !m.enabled.get() || !m.dpms_status.get());

        if noactivemons {
            // Normally the locked event is sent after each output rendered a lock screen frame.
            // When there are no active outputs, send it right away.
            self.session_lock.pin().lock.pin().send_locked();
            self.session_lock.pin().has_sent_locked.set(true);
            return;
        }

        let timer = make_shared(EventLoopTimer::new(
            // Clients get sent the "locked" event after they submitted a lock frame for each output.
            // If they fail to do this, we send the "locked" event after a fixed amount of time here.
            // Previously we sent denied after this timeout, but that forcefully makes the client exit and the protocol doesn't require that anyways.
            Some(Duration::from_secs(5)),
            Rc::new(|_| {
                let Some(mgr) = G_SESSION_LOCK_MANAGER.try_pin() else {
                    return;
                };
                if mgr.client_locked() || mgr.client_denied() {
                    return;
                }

                let Some(lock) = mgr.session_lock.try_pin() else {
                    return;
                };
                if !lock.lock.valid() {
                    return;
                }

                log!(
                    Warn,
                    "Sending locked after a 5 second timeout. This happens when we failed to render a lock frame from the client for every output. Lockdead frames may be shown."
                );
                lock.lock.pin().send_locked();
                lock.has_sent_locked.set(true);
            }),
        ));
        self.session_lock.pin().send_locked_timer.set(timer.clone());

        G_EVENT_LOOP_MANAGER.pin().add_timer(timer);
    }

    fn remove_send_locked_timer(&self) {
        let Some(lock) = self.session_lock.try_pin() else {
            return;
        };
        if !lock.send_locked_timer.valid() {
            return;
        }

        G_EVENT_LOOP_MANAGER
            .pin()
            .remove_timer(lock.send_locked_timer.get());
        lock.send_locked_timer.reset();
    }

    /// Whether the session is locked: a client's lock or the embedded shell's.
    pub fn is_session_locked(&self) -> bool {
        PROTO_SESSION_LOCK.try_pin().is_some_and(|p| p.is_locked()) || self.shell_locked.get()
    }

    pub fn get_session_lock_surface_for_monitor(&self, id: u64) -> Wp<SessionLockSurfaceEntry> {
        let Some(lock) = self.session_lock.try_pin() else {
            return Wp::null();
        };

        for sls in lock.v_session_lock_surfaces.snapshot() {
            if sls.i_monitor_id.get() == id {
                if sls.mapped.get() {
                    return sls.downgrade();
                } else {
                    return Wp::null();
                }
            }
        }

        Wp::null()
    }

    pub fn on_lockscreen_rendered_on_monitor(&self, id: u64) {
        let Some(lock) = self.session_lock.try_pin() else {
            return;
        };
        if lock.has_sent_locked.get() || lock.has_sent_denied.get() {
            return;
        }

        lock.locked_monitors.borrow_mut().insert(id);
        let locked = monitor_state().monitors().iter().all(|m| {
            !m.enabled.get()
                || !m.dpms_status.get()
                || lock.locked_monitors.borrow().contains(&(m.id.get() as u64))
        });

        if locked && lock.lock.pin().good() {
            drop(lock);
            self.remove_send_locked_timer();
            let lock = self.session_lock.pin();
            lock.lock.pin().send_locked();
            lock.has_sent_locked.set(true);
        }
    }

    /// Whether surface session lock.
    pub fn is_surface_session_lock(&self, p_surface: Sp<WlSurfaceResource>) -> bool {
        // TODO: this has some edge cases when it's wrong (e.g. destroyed lock but not yet surfaces)
        // but can be easily fixed when I rewrite wlr_surface

        let Some(lock) = self.session_lock.try_pin() else {
            return false;
        };

        for sls in lock.v_session_lock_surfaces.snapshot() {
            if sls.surface.pin().surface() == p_surface {
                return true;
            }
        }

        false
    }

    pub fn any_session_lock_surfaces_present(&self) -> bool {
        self.session_lock
            .try_pin()
            .is_some_and(|lock| lock.v_session_lock_surfaces.any(|surf| surf.mapped.get()))
    }

    pub fn remove_session_lock_surface(&self, p_sls: &SessionLockSurfaceEntry) {
        let Some(lock) = self.session_lock.try_pin() else {
            return;
        };

        lock.v_session_lock_surfaces
            .erase_if(|other| other.points_to(p_sls));

        if focus_state().surface().valid() {
            return;
        }

        for sls in lock.v_session_lock_surfaces.snapshot() {
            if !sls.mapped.get() {
                continue;
            }

            focus_state().raw_surface_focus(sls.surface.pin().surface(), Sp::null());
            break;
        }
    }

    pub fn client_locked(&self) -> bool {
        self.session_lock
            .try_pin()
            .is_some_and(|lock| lock.has_sent_locked.get())
    }

    pub fn client_denied(&self) -> bool {
        self.session_lock
            .try_pin()
            .is_some_and(|lock| lock.has_sent_denied.get())
    }

    fn clear_session_lock(&self) {
        self.events.unlock.emit(());
        let old = self.session_lock.replace(Up::null());
        drop(old);
    }

    pub fn force_unlock(&self) {
        PROTO_SESSION_LOCK.pin().force_unlock();
        self.clear_session_lock();

        focus_state().raw_surface_focus(Sp::null(), Sp::null());
        // HyperWM: the kiosk outputs go blank or show again too (docs/KIOSK.md section 5)
        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            damage_monitor(&m);
        }

        G_INPUT_MANAGER.pin().refocus(None);
    }

    pub fn force_lock(&self) {
        PROTO_SESSION_LOCK.pin().force_lock();
        self.events.lock.emit(());
    }

    pub fn shall_consider_lock_missing(&self) -> bool {
        let Some(lock) = self.session_lock.try_pin() else {
            return true;
        };

        let lockdead_screen_delay = ConfigValue::<i64>::new("misc:lockdead_screen_delay");

        lock.lock_timer.borrow().get_millis() > lockdead_screen_delay.get() as f32
    }

    /// HyperWM: the embedded shell locks the session in process
    /// (`Host::lock`). As a client's lock does, it takes the keyboard focus
    /// and any seat grab away; the `lock` event fires when the session was not
    /// locked before, and the lock notifier tells its clients.
    pub fn shell_lock(&self) {
        if self.shell_locked.get() {
            return;
        }

        let was_locked = self.is_session_locked();
        self.shell_locked.set(true);

        log!(Debug, "Session got locked by the embedded shell");

        if !was_locked {
            self.events.lock.emit(());
            if let Some(notify) = PROTO_LOCK_NOTIFY.try_pin() {
                notify.on_locked();
            }
        }

        focus_state().raw_surface_focus(Sp::null(), Sp::null());
        if let Some(seat) = G_SEAT_MANAGER.try_pin() {
            seat.set_grab(Sp::null());
        }
        take_input_from_clients();

        // HyperWM: the kiosk outputs go blank or show again too (docs/KIOSK.md section 5)
        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            damage_monitor(&m);
        }
    }

    /// HyperWM: the embedded shell unlocks (`Host::unlock`); false when the
    /// shell held no lock. The `unlock` event fires when the session is no
    /// longer locked, and the input is focused again as after a client's
    /// unlock.
    pub fn shell_unlock(&self) -> bool {
        if !self.shell_locked.get() {
            return false;
        }

        self.shell_locked.set(false);

        log!(Debug, "Session got unlocked by the embedded shell");

        if !self.is_session_locked() {
            self.events.unlock.emit(());
            if let Some(notify) = PROTO_LOCK_NOTIFY.try_pin() {
                notify.on_unlocked();
            }

            if let Some(input) = G_INPUT_MANAGER.try_pin() {
                input.refocus(None);
            }
        }

        // HyperWM: the kiosk outputs go blank or show again too (docs/KIOSK.md section 5)
        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            damage_monitor(&m);
        }

        true
    }

    /// HyperWM: whether the embedded shell holds the lock.
    pub fn is_shell_locked(&self) -> bool {
        self.shell_locked.get()
    }

    /// HyperWM: the timer that sends "locked" after 5 s
    /// (the protocol's locked timer; null without a client's lock or
    /// once it is removed), for tests and introspection.
    pub fn send_locked_timer(&self) -> Sp<EventLoopTimer> {
        self.session_lock
            .try_pin()
            .map(|lock| lock.send_locked_timer.get())
            .unwrap_or_else(Sp::null)
    }
}

impl Default for SessionLockManager {
    fn default() -> Self {
        SessionLockManager::new()
    }
}

global!(
    pub static G_SESSION_LOCK_MANAGER: SessionLockManager
);
