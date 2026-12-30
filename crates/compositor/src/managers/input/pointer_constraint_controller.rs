// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.
//
// The listeners and the scope guard reach the controller through `G_INPUT_MANAGER.try_pin()`: the controller is a member of the input manager held by value (the same object; nothing is done once the input manager is gone).
// Every data member is a `Mut` (the controller is reached through the input manager's global).
// The data and relative pointer protocols are reached with try_pin, as in the input manager: without them there is no drag and drop and no relative motion to send.

use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Sp, Wp, reinterpret_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::utils::scope_guard::ScopeGuard;

use crate::desktop::desktop_types::WindowSp;
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::popup::Popup;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface;
use crate::event::event_bus::bus;
use crate::helpers::time::time;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::input::pointer_constraint_state::PointerConstraintState;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::pointer::pointer_controller::pointer_controller;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::core::subcompositor::SubsurfaceRole;
use crate::protocols::pointer_constraints::PointerConstraint;
use crate::protocols::relative_pointer::PROTO_RELATIVE_POINTER;
use crate::protocols::types::surface_role::SurfaceRole;

fn focus_owner(surface: Sp<WlSurfaceResource>) -> Sp<WlSurfaceResource> {
    let mut surface = surface;
    while surface.valid() && surface.role.get().role() == SurfaceRole::Subsurface {
        let sub = reinterpret_pointer_cast::<SubsurfaceRole, _>(&surface.role.get())
            .subsurface
            .lock();
        surface = if sub.valid() {
            sub.parent.lock()
        } else {
            Sp::null()
        };
    }

    let desktop_surface = WlSurface::from_resource(surface.clone());
    let popup = if desktop_surface.valid() {
        Popup::from_view(desktop_surface.view())
    } else {
        Sp::null()
    };
    if popup.valid() {
        let window = popup.window_owner();
        if window.valid() {
            return IView::wl_surface(&*window).resource();
        }
        let layer = popup.layer_owner();
        if layer.valid() {
            return layer.wl_surface().resource();
        }
    }

    surface
}

fn surface_visible(surface: &Sp<WlSurface>) -> bool {
    let view = if surface.valid() {
        surface.view()
    } else {
        Sp::null()
    };
    if !view.valid() || !view.mapped() || !view.accepts_input() {
        return false;
    }

    let root = WlSurface::from_resource(focus_owner(surface.resource()));
    let window = if root.valid() {
        Window::from_view(&root.view())
    } else {
        Sp::null()
    };
    !window.valid() || (window.workspace.get().valid() && window.workspace.get().visible())
}

fn eligible(surface: &Sp<WlSurface>) -> bool {
    if !surface_visible(surface) {
        return false;
    }

    let owner = focus_owner(surface.resource());
    let keyboard_focus = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.lock();
    owner.valid() && owner == focus_owner(keyboard_focus)
}

fn rule_window(surface: &Sp<WlSurface>) -> WindowSp {
    let root = if surface.valid() {
        WlSurface::from_resource(focus_owner(surface.resource()))
    } else {
        Sp::null()
    };
    if root.valid() {
        Window::from_view(&root.view())
    } else {
        Sp::null()
    }
}

/// The listeners of the pointer constraint controller.
#[derive(Default)]
struct PointerConstraintControllerListeners {
    pointer_focus: ListenerHandle,
    keyboard_focus: ListenerHandle,
    rules: ListenerHandle,
}

/// The pointer constraint controller.
#[derive(Default)]
pub struct PointerConstraintController {
    native: Mut<Wp<PointerConstraint>>,
    rule_surface: Mut<Wp<WlSurface>>,
    rule_state: Mut<PointerConstraintState>,
    released: Mut<bool>,
    suspensions: Mut<usize>,
    had_constraint: Mut<bool>,
    keyboard_before: Mut<Wp<WlSurfaceResource>>,
    position_before: Mut<Vector2D>,
    listeners: Mut<PointerConstraintControllerListeners>,
}

/// The controller of the input manager (the `this` of the listeners' closures).
fn with_controller(f: impl FnOnce(&PointerConstraintController)) {
    if let Some(im) = G_INPUT_MANAGER.try_pin() {
        f(im.pointer_constraints());
    }
}

impl PointerConstraintController {
    pub fn init(&self) {
        let seat = G_SEAT_MANAGER.pin();
        let pointer_focus = seat
            .events
            .pointer_focus_change
            .listen(|_| with_controller(|c| c.refresh(true)));
        let keyboard_focus = seat
            .events
            .keyboard_focus_change
            .listen(|_| with_controller(|c| c.refresh(true)));
        let rules = bus()
            .events
            .window
            .update_rules
            .listen(|_| with_controller(|c| c.refresh(false)));

        let mut l = self.listeners.borrow_mut();
        l.pointer_focus = pointer_focus;
        l.keyboard_focus = keyboard_focus;
        l.rules = rules;
    }

    pub fn release(&self) {
        self.released.set(true);
        let native = self.native.lock();
        if native.valid() {
            native.deactivate();
        }
        self.rule_state.borrow_mut().deactivate();
    }

    /// Refreshes the active constraint (`rearm`).
    pub fn refresh(&self, rearm: bool) {
        // A rule/property refresh must not undo an explicit compositor release.
        if rearm {
            self.released.set(false);
        }
        if self.suspensions.get() != 0 {
            return;
        }

        let pointer_focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.lock();
        let surface = WlSurface::from_resource(pointer_focus);
        let is_eligible = eligible(&surface);
        let native = if is_eligible {
            surface.constraint()
        } else {
            Sp::null()
        };

        if self.native.get() != native {
            let old = self.native.lock();
            if old.valid() {
                old.deactivate();
            }
            self.native.set(native.downgrade());
        }

        if native.valid() && !self.released.get() {
            native.activate();
        }

        let window = if is_eligible {
            rule_window(&surface)
        } else {
            Sp::null()
        };
        let rule = window.valid()
            && window
                .rule_applicator
                .confine_pointer()
                .borrow()
                .value_or_default()
            && !(native.valid() && native.is_active());

        if self.rule_surface.get() != surface || !rule || self.released.get() {
            self.rule_state.borrow_mut().deactivate();
        }

        self.rule_surface.set(if rule {
            surface.downgrade()
        } else {
            Wp::null()
        });
        if rule && !self.released.get() {
            self.rule_state.borrow_mut().activate();
        }
    }

    /// A guard that resumes the constraints when dropped.
    #[must_use]
    pub fn suspend(&self) -> ScopeGuard {
        if self.suspensions.get() == 0 {
            self.had_constraint.set(self.active_surface().valid());
            self.keyboard_before
                .set(G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.clone());
            self.position_before
                .set(G_INPUT_MANAGER.pin().get_mouse_coords_internal());
        }
        self.suspensions.set(self.suspensions.get() + 1);
        ScopeGuard::new(|| with_controller(|c| c.resume()))
    }

    fn resume(&self) {
        // Hit-test before rearming, not after: the old constraint must not decide
        // which surface receives focus on the destination workspace/layer.
        if self.suspensions.get() == 1
            && self.keyboard_before.get() != G_SEAT_MANAGER.pin().state.borrow().keyboard_focus
        {
            let pointer_focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.lock();
            let pointer = WlSurface::from_resource(pointer_focus);
            // Preserve ordinary pointer/keyboard separation, and pointer focus that
            // the focus policy has already transferred to the destination.
            if !surface_visible(&pointer)
                || (self.had_constraint.get() && !eligible(&pointer))
                || self.position_before.get() != G_INPUT_MANAGER.pin().get_mouse_coords_internal()
            {
                G_INPUT_MANAGER.pin().refocus_pointer();
            }
        }

        self.suspensions.set(self.suspensions.get() - 1);
        if self.suspensions.get() != 0 {
            return;
        }

        self.refresh(true);
        self.enforce();
    }

    fn active_surface(&self) -> Sp<WlSurface> {
        if self.suspensions.get() != 0
            || self.released.get()
            || G_SEAT_MANAGER.pin().mouse.borrow().expired()
        {
            return Sp::null();
        }

        let native = self.native.lock();
        let native_active = native.valid() && native.is_active();
        let surface = if native_active {
            native.owner()
        } else if self.rule_state.borrow().active() {
            self.rule_surface.lock()
        } else {
            Sp::null()
        };
        let pointer_focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.clone();
        if !surface.valid()
            || surface.resource() != pointer_focus
            || !eligible(&surface)
            || surface.view().cant_lock_cursor()
        {
            return Sp::null();
        }

        if !native_active {
            let window = rule_window(&surface);
            if !window.valid()
                || !window
                    .rule_applicator
                    .confine_pointer()
                    .borrow()
                    .value_or_default()
            {
                return Sp::null();
            }
        }

        surface
    }

    pub fn native_active(&self) -> bool {
        let native = self.native.lock();
        native.valid() && native.is_active() && self.active_surface().valid()
    }

    pub fn locked(&self) -> bool {
        let native = self.native.lock();
        self.native_active() && native.is_locked()
    }

    pub fn blocks_absolute_motion(&self) -> bool {
        let native = self.native.lock();
        let surface = if native.valid() {
            native.owner()
        } else {
            Sp::null()
        };
        // Suspension permits compositor hit-testing, not locked or unclamped
        // motion while the client's native constraint remains active.
        surface.valid()
            && surface.resource() == G_SEAT_MANAGER.pin().state.borrow().pointer_focus
            && native.is_active()
            && (native.is_locked() || self.suspensions.get() != 0)
    }

    pub fn preserves_pointer_focus(&self, target: Sp<WlSurfaceResource>) -> bool {
        if self.suspensions.get() == 0
            || !target.valid()
            || G_SEAT_MANAGER.pin().seat_grab.get().valid()
        {
            return false;
        }

        let native = self.native.lock();
        let surface = if native.valid() {
            native.owner()
        } else {
            Sp::null()
        };
        if !native.valid()
            || !native.is_active()
            || !eligible(&surface)
            || surface.view().cant_lock_cursor()
        {
            return false;
        }

        // A no-op focus/warp or a pinned workspace switch must not consume a
        // one-shot constraint just by rediscovering another child of its owner.
        surface.resource() == G_SEAT_MANAGER.pin().state.borrow().pointer_focus
            && focus_owner(target) == focus_owner(surface.resource())
    }

    pub fn enforce(&self) {
        self.apply(
            time::millis_steady(&time::steady_now()) as u32,
            &G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
        );
    }

    pub fn apply(&self, time: u32, position: &Vector2D) -> bool {
        let surface = self.active_surface();
        if !surface.valid() {
            return false;
        }

        let native = self.native.lock();
        let native_active = native.valid() && native.is_active();
        if native_active && native.is_locked() {
            pointer_controller().warp_to(native.logic_position_hint(), true);
            return true;
        }

        let Some(box_) = surface.get_surface_box_global() else {
            return false;
        };

        let rulewindow = if native_active {
            Sp::null()
        } else {
            rule_window(&surface)
        };
        let rulebox = if rulewindow.valid() {
            IView::wl_surface(&*rulewindow).get_surface_box_global()
        } else {
            None
        };
        if rulewindow.valid() && rulebox.is_none() {
            return false;
        }

        let region = match rulebox {
            Some(b) if rulewindow.valid() => Region::from_box(&b),
            _ => native.logic_constraint_region(),
        };
        let closest = region.closest_point(position);

        // A window rule confines to the window, not to whichever child currently
        // has pointer focus. Native constraints still take precedence on entry.
        let held_focus = G_INPUT_MANAGER.pin().has_held_buttons()
            && !PROTO_DATA.try_pin().is_some_and(|d| d.dnd_active())
            && !G_INPUT_MANAGER.pin().hard_input.get();
        if rulewindow.valid() && !rulewindow.backend().is_x11() && !held_focus {
            let mut local = Vector2D::default();
            let target =
                view_state()
                    .hit_test()
                    .window_surface_at(&closest, &rulewindow, &mut local);
            let grab = G_SEAT_MANAGER.pin().seat_grab.get();
            if target.valid()
                && target != surface.resource()
                && (!grab.valid() || grab.accepts(target.clone()))
            {
                pointer_controller().warp_to(closest, true);
                G_SEAT_MANAGER
                    .pin()
                    .set_pointer_focus(target.clone(), &local);
                if G_SEAT_MANAGER.pin().state.borrow().pointer_focus == target
                    && !self.apply(time, &closest)
                {
                    G_SEAT_MANAGER.pin().send_pointer_motion(time, local);
                }
                return true;
            }
        }

        let window = Window::from_view(&surface.view());
        let local = closest - box_.pos();
        let bufferlocal = if window.valid() {
            window.backend().surface_local_to_buffer(local)
        } else {
            local
        };

        pointer_controller().warp_to(closest, true);
        G_SEAT_MANAGER.pin().send_pointer_motion(time, bufferlocal);
        if let Some(relative_pointer) = PROTO_RELATIVE_POINTER.try_pin() {
            relative_pointer.send_relative_motion(
                time as u64 * 1000,
                Vector2D::default(),
                Vector2D::default(),
            );
        }
        true
    }
}
