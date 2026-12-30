// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.
//
// The inhibitor argument of the new-inhibitor handler is the typed `Sp<IdleInhibitor>` it always carries.
// The entry's listeners capture a weak pointer to the entry, which is built with them (make_unique_cyclic) before it joins the list of idle inhibitors.
// The idle protocol is reached with try_pin (unset in tests of other units): without the protocol nothing is told.

use std::cell::Cell;

use hyperwm_utils::memory::{Sp, Up, Wp, dynamic_pointer_cast, make_unique_cyclic};

use crate::desktop::desktop_types::WindowSp;
use crate::desktop::rule::window_rule::window_rule_applicator::{
    IDLEINHIBIT_ALWAYS, IDLEINHIBIT_FOCUS, IDLEINHIBIT_FULLSCREEN,
};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::view::IView;
use crate::desktop::view::wl_surface::WlSurface;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::input::input_manager::{IdleInhibitorEntry, InputManager};
use crate::protocols::idle_inhibit::IdleInhibitor as IdleInhibitorResourceObject;
use crate::protocols::idle_notify::PROTO_IDLE;

/// Sets the inhibit.
fn set_inhibit(inhibit: bool) {
    if let Some(idle) = PROTO_IDLE.try_pin() {
        idle.set_inhibit(inhibit);
    }
}

/// Whether the view behind `surface` makes its inhibitor count: mapped,
/// accepting input and not fully transparent.
fn view_inhibits(surface: &Sp<WlSurface>) -> bool {
    let view = surface.view();
    // HyperWM: idle inhibition by a window hidden under the desktop or in the background still counts (docs/HOME.md section 2.2).
    let window = crate::desktop::view::window::window::Window::from_view(&view);
    if window.valid() && crate::home::hidden_state::hidden_reasons(&window).any() {
        return view.mapped();
    }
    let alphamodifier = dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view);
    view.mapped()
        && view.accepts_input()
        && (!alphamodifier.valid() || alphamodifier.alpha_non_zero())
}

impl InputManager {
    pub fn new_idle_inhibitor(&self, inhibitor: Sp<IdleInhibitorResourceObject>) {
        let this = self.self_.get();
        let wl_surface = WlSurface::from_resource(inhibitor.surface.get().lock());

        let pinhibit: Up<IdleInhibitorEntry> =
            make_unique_cyclic(|entry: &Wp<IdleInhibitorEntry>| {
                if !wl_surface.valid() {
                    return IdleInhibitorEntry {
                        inhibitor: inhibitor.clone(),
                        non_desktop: true,
                        surface_destroy_listener: Sp::null(),
                    };
                }

                let surface_destroy_listener = {
                    let this = this.clone();
                    let entry = entry.clone();
                    wl_surface.events.destroy.listen(move |_| {
                        if let Some(this) = this.try_pin() {
                            this.idle_inhibitors.erase_if(|other| *other == entry);
                        }
                    })
                };

                IdleInhibitorEntry {
                    inhibitor: inhibitor.clone(),
                    non_desktop: false,
                    surface_destroy_listener,
                }
            });

        crate::log!(
            Debug,
            "New idle inhibitor registered for surface {:x}",
            pinhibit.inhibitor.surface.get().addr()
        );

        let resource = pinhibit.inhibitor.resource.get().lock();
        if resource.valid() {
            let this = this.clone();
            let entry = pinhibit.downgrade();
            let listener = resource.events.destroy.listen(move |_| {
                let Some(this) = this.try_pin() else {
                    return;
                };
                this.idle_inhibitors.erase_if(|other| *other == entry);
                this.recheck_idle_inhibitor_status();
            });
            pinhibit.inhibitor.listeners.borrow_mut().destroy = listener;
        }

        let non_desktop = pinhibit.non_desktop;
        self.idle_inhibitors.push(pinhibit);

        if non_desktop {
            crate::log!(
                Debug,
                "Inhibitor has no desktop surface attached to it, likely meaning it's a non-desktop element. Assuming it's visible."
            );
            self.recheck_idle_inhibitor_status();
            return;
        }

        self.recheck_idle_inhibitor_status();
    }

    pub fn recheck_idle_inhibitor_status(&self) {
        self.recheck_client_inhibitors();

        // the embedded shell's idle state follows the clients' inhibitors (docs/DESKTOP.md, section 4.12).
        crate::embed::idle::recheck();
    }

    /// The body of the idle inhibitor status recheck.
    fn recheck_client_inhibitors(&self) {
        let inhibitors: Vec<(bool, Sp<IdleInhibitorResourceObject>)> = self
            .idle_inhibitors
            .borrow()
            .iter()
            .map(|ii| (ii.non_desktop, ii.inhibitor.clone()))
            .collect();

        for (non_desktop, inhibitor) in inhibitors {
            if non_desktop {
                set_inhibit(true);
                return;
            }

            let wl_surface = WlSurface::from_resource(inhibitor.surface.get().lock());

            if !wl_surface.valid() || !wl_surface.view().valid() {
                continue;
            }

            if view_inhibits(&wl_surface) {
                set_inhibit(true);
                return;
            }
        }

        // check manual user-set inhibitors
        for w in window_state().windows() {
            if self.is_window_inhibiting(&w, true) {
                set_inhibit(true);
                return;
            }
        }

        // an inhibitor the embedded shell holds counts as a client's (docs/DESKTOP.md, section 4.12).
        if crate::embed::idle::shell_inhibits_idle() {
            set_inhibit(true);
            return;
        }

        set_inhibit(false);
    }

    /// Whether a window is inhibiting idle: with `only_rules` set only the window
    /// rules count, not client inhibitors.
    pub fn is_window_inhibiting(&self, w: &WindowSp, only_rules: bool) -> bool {
        let mode = w
            .rule_applicator
            .idle_inhibit_mode()
            .borrow()
            .value_or_default();
        if mode == IDLEINHIBIT_ALWAYS as i32 {
            return true;
        }

        if mode == IDLEINHIBIT_FOCUS as i32 && focus_state().is_window_active(w) {
            return true;
        }

        if mode == IDLEINHIBIT_FULLSCREEN as i32
            && fullscreen().is_fullscreen(w)
            && w.workspace.get().valid()
            && w.workspace.get().visible()
        {
            return true;
        }

        if only_rules {
            return false;
        }

        let inhibitors: Vec<(bool, Sp<IdleInhibitorResourceObject>)> = self
            .idle_inhibitors
            .borrow()
            .iter()
            .map(|ii| (ii.non_desktop, ii.inhibitor.clone()))
            .collect();

        for (non_desktop, inhibitor) in inhibitors {
            if non_desktop || !inhibitor.valid() {
                continue;
            }

            let is_inhibiting = Cell::new(false);
            IView::wl_surface(&**w)
                .resource()
                .breadthfirst(&mut |surf, _pos| {
                    if inhibitor.surface.get() != surf {
                        return;
                    }

                    let wl_surface = WlSurface::from_resource(surf);

                    if !wl_surface.valid() || !wl_surface.view().valid() {
                        return;
                    }

                    if view_inhibits(&wl_surface) {
                        is_inhibiting.set(true);
                    }
                });

            if is_inhibiting.get() {
                return true;
            }
        }

        false
    }
}
