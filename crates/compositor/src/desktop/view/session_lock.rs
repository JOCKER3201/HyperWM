// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// The lock-screen view of an ext-session-lock surface.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::{MonitorSp, ViewSp};
use crate::desktop::view::focusable::focusable::{FocusableBase, IFocusable};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::{IView, ViewBase, ViewType};
use crate::desktop::view::wl_surface::WlSurface;
use crate::protocols::session_lock::SessionLockSurface;

/// The session lock.
pub struct SessionLock {
    view: ViewBase,
    focusable: FocusableBase,
    /// The self.
    pub self_: Mut<Wp<SessionLock>>,
    /// The surface.
    surface: Mut<Wp<SessionLockSurface>>,
}

impl Object for SessionLock {
    /// Cleans up when it is dropped, then the view's destruction follows.
    fn destructor(&self) {
        self.view.wl_surface.unassign();
        self.view.view_base_destructor();
    }
}

impl IFocusable for SessionLock {
    fn focusable_base(&self) -> &FocusableBase {
        &self.focusable
    }

    /// Focuses the available.
    fn focus_available(&self) -> bool {
        true
    }
}

impl IView for SessionLock {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }

    /// The type .
    fn type_(&self) -> ViewType {
        ViewType::LockScreen
    }

    /// The mapped.
    fn mapped(&self) -> bool {
        let wl_surface = &self.view.wl_surface;
        wl_surface.valid() && {
            let resource = wl_surface.resource();
            resource.valid() && resource.mapped.get()
        }
    }

    /// The desktop component.
    fn desktop_component(&self) -> bool {
        true
    }

    /// The logical box.
    fn logical_box(&self) -> Option<CBox> {
        self.surface_logical_box()
    }

    /// The surface logical box.
    fn surface_logical_box(&self) -> Option<CBox> {
        if !self.mapped() || !self.accepts_input() {
            return None;
        }

        let b = self.geometric_box(GeometricValueType::Current);

        if b.empty() {
            return None;
        }

        Some(b)
    }

    /// The cant lock cursor.
    fn cant_lock_cursor(&self) -> bool {
        false
    }
}

impl IGeometric for SessionLock {
    /// The position.
    fn position(&self, _t: GeometricValueType) -> Vector2D {
        self.geometric_box(GeometricValueType::Current).pos()
    }

    /// The size.
    fn size(&self, _t: GeometricValueType) -> Vector2D {
        self.geometric_box(GeometricValueType::Current).size()
    }

    /// The geometric box.
    fn geometric_box(&self, _t: GeometricValueType) -> CBox {
        let Some(surface) = self.surface.try_pin() else {
            return CBox::default();
        };

        let mon = surface.monitor();

        if !mon.valid() {
            return CBox::default();
        }

        mon.logical_box()
    }
}

hyperwm_utils::impl_castable!(SessionLock: dyn IView, dyn IFocusable, dyn IGeometric);

impl SessionLock {
    /// Creates the session lock.
    fn new() -> SessionLock {
        SessionLock {
            view: ViewBase::new(WlSurface::create()),
            focusable: FocusableBase::new(),
            self_: Mut::new(Wp::null()),
            surface: Mut::new(Wp::null()),
        }
    }

    /// Creates the session lock.
    pub fn create(resource: Sp<SessionLockSurface>) -> Sp<SessionLock> {
        let lock = make_shared(SessionLock::new());
        lock.surface.set(resource.downgrade());
        lock.self_.set(lock.downgrade());

        lock.init();
        lock.view
            .init_view(upcast!(lock.downgrade(), dyn IView), ViewType::LockScreen);

        lock
    }

    /// Initializes it.
    fn init(&self) {
        self.view.wl_surface.assign_with_owner(
            self.surface.pin().surface(),
            upcast!(self.self_.lock(), dyn IView),
        );
    }

    /// The from view.
    pub fn from_view(v: ViewSp) -> Sp<SessionLock> {
        if !v.valid() || v.type_() != ViewType::LockScreen {
            return Sp::null();
        }
        dynamic_pointer_cast::<SessionLock, _>(&v)
    }

    /// The monitor.
    pub fn monitor(&self) -> MonitorSp {
        if let Some(surface) = self.surface.try_pin() {
            return surface.monitor();
        }
        Sp::null()
    }
}
