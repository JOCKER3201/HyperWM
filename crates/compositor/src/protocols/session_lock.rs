// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The protocol's manager vector holds `Sp`s: generated constructors return `Sp` (docs/API.md, section 8); nothing else owns them.
// - The protocol keeps the `Wp` its constructor gets (`self_`), which the manager-bind handlers capture; the lock and the lock surface are built with `make_shared_cyclic` because their handlers capture the object.
// - `destroy_resource_lock` and `destroy_resource_surface` remove one kind of resource each.
// - The focus state's `surface()` returns a copy, so resetting it changes nothing; the comparison is kept and the reset is a no-op.
// - The cursor image is set through `G_RENDERER.try_pin()` (no cursor without a renderer; none is installed in tests of other units).

use hyperwm_protocols::ext_session_lock_v1 as session_lock_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::log;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::fractional_scale::PROTO_FRACTIONAL;
use crate::protocols::lock_notify::PROTO_LOCK_NOTIFY;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The signals emitted by the session lock surface.
#[derive(Default)]
pub struct SessionLockSurfaceEvents {
    pub map: SignalT<()>,
    pub destroy: SignalT<()>,
    pub commit: SignalT<()>,
}

/// The signal listeners of the session lock surface.
#[derive(Default)]
pub struct SessionLockSurfaceListeners {
    pub monitor_mode: ListenerHandle,
    pub surface_commit: ListenerHandle,
    pub surface_destroy: ListenerHandle,
}

/// The session lock surface.
pub struct SessionLockSurface {
    /// The signals this object emits.
    pub events: SessionLockSurfaceEvents,
    /// The generated protocol resource.
    resource: Sp<session_lock_v1::ExtSessionLockSurfaceV1>,
    /// The session lock.
    session_lock: Mut<Wp<SessionLock>>,
    /// The surface.
    surface: Mut<Wp<WlSurfaceResource>>,
    /// The monitor.
    monitor: Mut<MonitorWp>,
    /// The ackd configure.
    ackd_configure: Mut<bool>,
    /// The committed.
    committed: Mut<bool>,
    /// The signal listeners of this object.
    listeners: Mut<SessionLockSurfaceListeners>,
}

impl Object for SessionLockSurface {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let surface = self.surface.lock();
        if surface.valid() && surface.mapped.get() {
            surface.unmap();
        }
        drop(surface);
        let old = std::mem::take(&mut self.listeners.borrow_mut().surface_commit);
        drop(old);
        let old = std::mem::take(&mut self.listeners.borrow_mut().surface_destroy);
        drop(old);
        self.events.destroy.emit(()); // just in case.
    }
}
hyperwm_utils::impl_castable!(SessionLockSurface);

impl SessionLockSurface {
    /// Creates the lock surface for `surface` on `monitor`; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<SessionLockSurface>,
        resource: Sp<session_lock_v1::ExtSessionLockSurfaceV1>,
        surface: Sp<WlSurfaceResource>,
        p_monitor: MonitorSp,
        owner: Wp<SessionLock>,
    ) -> SessionLockSurface {
        let s = SessionLockSurface {
            events: SessionLockSurfaceEvents::default(),
            resource,
            session_lock: Mut::new(owner),
            surface: Mut::new(surface.downgrade()),
            monitor: Mut::new(p_monitor.downgrade()),
            ackd_configure: Mut::new(false),
            committed: Mut::new(false),
            listeners: Mut::new(SessionLockSurfaceListeners::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_SESSION_LOCK.pin().destroy_resource_surface(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_SESSION_LOCK.pin().destroy_resource_surface(&this);
        });

        // Keep the resource destroyable if the output disappeared while the request was in flight.
        if !s.monitor.valid() {
            return s;
        }

        let t = this.clone();
        s.resource.set_ack_configure(move |_r, _serial| {
            let this = t.pin();
            this.ackd_configure.set(true);
            let surface = this.surface.lock();
            if surface.valid() {
                surface.pending.borrow_mut().updated.session_lock = true;
            }
        });

        let t = this.clone();
        s.listeners.borrow_mut().surface_commit = surface.events.commit.listen(move |_| {
            let this = t.pin();
            let surface = this.surface.pin();
            if surface.current.borrow().texture.is_null() {
                log!(Err, "SessionLock attached a null buffer");
                this.resource.error(
                    session_lock_v1::ExtSessionLockSurfaceV1Error::NULL_BUFFER,
                    "Null buffer attached",
                );
                return;
            }

            if !this.ackd_configure.get() {
                log!(Err, "SessionLock committed without an ack");
                this.resource.error(
                    session_lock_v1::ExtSessionLockSurfaceV1Error::COMMIT_BEFORE_FIRST_ACK,
                    "Committed surface before first ack",
                );
                return;
            }

            if this.committed.get() {
                this.events.commit.emit(());
            } else {
                surface.map();
                this.events.map.emit(());
            }
            this.committed.set(true);
        });

        let t = this.clone();
        s.listeners.borrow_mut().surface_destroy = surface.events.destroy.listen(move |_| {
            let this = t.pin();
            log!(
                Warn,
                "SessionLockSurface object remains but surface is being destroyed???"
            );
            this.surface.pin().unmap();
            let old = std::mem::take(&mut this.listeners.borrow_mut().surface_commit);
            drop(old);
            let old = std::mem::take(&mut this.listeners.borrow_mut().surface_destroy);
            drop(old);
            // The focus state's `surface()` returns a copy, so resetting it changes nothing; the comparison is kept and the reset is a no-op.

            this.surface.reset();
        });

        if s.monitor.valid() {
            let monitor = s.monitor.lock();
            PROTO_FRACTIONAL
                .pin()
                .send_scale(surface.clone(), monitor.scale.get());

            if s.surface.valid() {
                s.surface.pin().enter(monitor.clone());
            }

            let t = this.clone();
            s.listeners.borrow_mut().monitor_mode = monitor.events.mode_changed.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.send_configure();
                }
            });
        }

        s.send_configure();

        s
    }

    /// Sends the configure event.
    fn send_configure(&self) {
        let Some(monitor) = self.monitor.get().try_pin() else {
            log!(Err, "send_configure: monitor is gone");
            return;
        };

        let seat_manager = G_SEAT_MANAGER.pin();
        let serial = seat_manager.next_serial(
            seat_manager.seat_resource_for_client(&self.resource.client()),
            false,
        );
        let size = monitor.size.get();
        self.resource
            .send_configure(serial, size.x as u32, size.y as u32);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns whether inert.
    pub fn inert(&self) -> bool {
        self.session_lock.get().expired()
    }

    /// Returns the monitor.
    pub fn monitor(&self) -> MonitorSp {
        self.monitor.lock()
    }

    /// Returns the surface.
    pub fn surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.lock()
    }
}

/// The signals emitted by the session lock.
#[derive(Default)]
pub struct SessionLockEvents {
    pub new_lock_surface: SignalT<Sp<SessionLockSurface>>,
    pub unlock_and_destroy: SignalT<()>,
    /// fires regardless of whether there was a unlockAndDestroy or not.
    pub destroyed: SignalT<()>,
}

/// The session lock.
pub struct SessionLock {
    /// The signals this object emits.
    pub events: SessionLockEvents,
    /// The generated protocol resource.
    resource: Sp<session_lock_v1::ExtSessionLockV1>,
    /// The inert.
    inert: Mut<bool>,
}

impl Object for SessionLock {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroyed.emit(());
    }
}
hyperwm_utils::impl_castable!(SessionLock);

impl SessionLock {
    /// Creates the session lock; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<SessionLock>,
        resource: Sp<session_lock_v1::ExtSessionLockV1>,
    ) -> SessionLock {
        let s = SessionLock {
            events: SessionLockEvents::default(),
            resource,
            inert: Mut::new(false),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_SESSION_LOCK.pin().destroy_resource_lock(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_SESSION_LOCK.pin().destroy_resource_lock(&this);
            }
        });

        let t = this.clone();
        s.resource.set_get_lock_surface(move |r, id, surf, output| {
            let this = t.pin();
            if this.inert.get() {
                log!(
                    Err,
                    "Lock is trying to send getLockSurface after it's inert"
                );
                return;
            }

            PROTO_SESSION_LOCK
                .pin()
                .on_get_lock_surface(r, id, surf, output);
        });

        let t = this.clone();
        s.resource.set_unlock_and_destroy(move |_r| {
            let this = t.pin();
            if this.inert.get() {
                PROTO_SESSION_LOCK.pin().destroy_resource_lock(&this);
                return;
            }

            PROTO_SESSION_LOCK.pin().locked.set(false);

            // While the embedded shell still holds its lock (docs/DESKTOP.md, section 4.9) the session stays locked, and the lock notifier's clients are not told otherwise.
            let shell_locked = crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
                .try_pin()
                .is_some_and(|m| m.is_shell_locked());
            if !shell_locked {
                PROTO_LOCK_NOTIFY.pin().on_unlocked();
            }

            this.events.unlock_and_destroy.emit(());

            // if lock tools have hidden it and doesn't restore it, we won't receive a new cursor until the cursorshape protocol gives us one.
            // so set it to left_ptr so the "desktop/wallpaper" doesn't end up missing a cursor until hover over a window sending us a shape.
            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.set_cursor_from_name("left_ptr");
            }

            this.inert.set(true);
            PROTO_SESSION_LOCK.pin().destroy_resource_lock(&this);
        });

        s
    }

    /// Sends the locked event.
    pub fn send_locked(&self) {
        self.resource.send_locked();
        PROTO_LOCK_NOTIFY.pin().on_locked();
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the denied event.
    pub fn send_denied(&self) {
        self.inert.set(true);
        self.resource.send_finished();
    }
}

/// The signals emitted by the session lock protocol.
#[derive(Default)]
pub struct SessionLockProtocolEvents {
    pub new_lock: SignalT<Sp<SessionLock>>,
}

/// The session lock protocol: its global and bound objects.
pub struct SessionLockProtocol {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<SessionLockProtocol>,
    /// The signals this object emits.
    pub events: SessionLockProtocolEvents,
    /// The locked.
    locked: Mut<bool>,
    /// The managers.
    managers: Mut<Vec<Sp<session_lock_v1::ExtSessionLockManagerV1>>>,
    /// The locks.
    locks: Mut<Vec<Sp<SessionLock>>>,
    /// The lock surfaces.
    lock_surfaces: Mut<Vec<Sp<SessionLockSurface>>>,
}

impl Object for SessionLockProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(SessionLockProtocol: dyn IWaylandProtocol);

impl SessionLockProtocol {
    /// Creates the session lock protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<SessionLockProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> SessionLockProtocol {
        SessionLockProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            events: SessionLockProtocolEvents::default(),
            locked: Mut::new(false),
            managers: Mut::new(Vec::new()),
            locks: Mut::new(Vec::new()),
            lock_surfaces: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: Option<Resource>) {
        self.managers.erase_if(|other| other.resource() == res);
    }

    /// Destroys the resource lock.
    fn destroy_resource_lock(&self, lock: &SessionLock) {
        self.locks.erase_if(|other| other.points_to(lock));
    }

    /// Destroys the resource surface.
    fn destroy_resource_surface(&self, surf: &SessionLockSurface) {
        self.lock_surfaces.erase_if(|other| other.points_to(surf));
    }

    /// Handles lock.
    fn on_lock(&self, p_mgr: &session_lock_v1::ExtSessionLockManagerV1, id: u32) {
        log!(Debug, "New sessionLock with id {}", id);

        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            SessionLock::new(
                this,
                session_lock_v1::ExtSessionLockV1::new(&client, p_mgr.version(), id),
            )
        });
        self.locks.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            self.locks.pop();
            return;
        }

        self.events.new_lock.emit(resource);

        self.locked.set(true);
    }

    /// Handles get lock surface.
    fn on_get_lock_surface(
        &self,
        lock: &session_lock_v1::ExtSessionLockV1,
        id: u32,
        surface: &Resource,
        output: &Resource,
    ) {
        log!(Debug, "New sessionLockSurface with id {}", id);

        let psurface = WlSurfaceResource::from_resource(surface);
        let outputres = WlOutputResource::from_resource(output);
        if !outputres.valid() {
            log!(Err, "on_get_lock_surface: invalid output resource");
            return;
        }
        let pmonitor = outputres.monitor.get().lock();

        let mut session_lock = Sp::<SessionLock>::null();
        for l in self.locks.snapshot() {
            if l.resource.points_to(lock) {
                session_lock = l;
                break;
            }
        }

        let owner = session_lock.downgrade();
        let pm = pmonitor.clone();
        let resource = make_shared_cyclic(|this| {
            SessionLockSurface::new(
                this,
                session_lock_v1::ExtSessionLockSurfaceV1::new(&lock.client(), lock.version(), id),
                psurface,
                pm,
                owner,
            )
        });
        self.lock_surfaces.push(resource.clone());

        if !resource.good() {
            lock.no_memory();
            self.lock_surfaces.pop();
            return;
        }

        if !pmonitor.valid() {
            return;
        }

        session_lock.events.new_lock_surface.emit(resource);
    }

    /// Returns whether it is locked.
    pub fn is_locked(&self) -> bool {
        self.locked.get()
    }

    /// Handles force unlock.
    pub fn force_unlock(&self) {
        self.locked.set(false);

        for l in self.locks.snapshot() {
            l.send_denied();
        }

        PROTO_LOCK_NOTIFY.pin().on_unlocked();
    }

    /// Handles force lock.
    pub fn force_lock(&self) {
        self.locked.set(true);

        for l in self.locks.snapshot() {
            l.send_locked();
        }

        PROTO_LOCK_NOTIFY.pin().on_locked();
    }
}

impl IWaylandProtocol for SessionLockProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = session_lock_v1::ExtSessionLockManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        let t = self.self_.clone();
        resource.set_on_destroy(move |p| t.pin().on_manager_resource_destroy(p.resource()));

        let t = self.self_.clone();
        resource.set_destroy(move |p_mgr| t.pin().on_manager_resource_destroy(p_mgr.resource()));
        let t = self.self_.clone();
        resource.set_lock(move |p_mgr, id| t.pin().on_lock(p_mgr, id));
    }
}

global!(
    /// The process-wide `SessionLockProtocol` instance.
    pub static PROTO_SESSION_LOCK: SessionLockProtocol
);
