// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The constructor's listeners capture `this`: `create` builds the popup, sets `self_` and then installs them (the constructor body needs a shared this).
// Damaging a box or a surface goes through `G_RENDERER.try_pin()`; without a renderer (tests of other units) nothing is damaged.
// The fractional scale protocol is reached with try_pin (the desktop model's tests run without the protocol).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::view::wl_surface::WlSurface;
use crate::log;
use crate::macros::MONITOR_INVALID;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::fractional_scale::PROTO_FRACTIONAL;
use crate::protocols::input_method_v2::InputMethodPopupV2;
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::MonitorId;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The listeners of the input method popup.
#[derive(Default)]
struct InputMethodPopupListeners {
    map: ListenerHandle,
    unmap: ListenerHandle,
    destroy: ListenerHandle,
    commit: ListenerHandle,
}

/// The input method popup.
pub struct InputMethodPopup {
    popup: Wp<InputMethodPopupV2>,
    surface: Mut<Sp<WlSurface>>,
    last_box_local: Mut<CBox>,
    last_monitor: Mut<MonitorId>,
    listeners: Mut<InputMethodPopupListeners>,
    self_: Mut<Wp<InputMethodPopup>>,
}

impl Object for InputMethodPopup {}
hyperwm_utils::impl_castable!(InputMethodPopup);

impl InputMethodPopup {
    pub fn create(popup: Sp<InputMethodPopupV2>) -> Up<InputMethodPopup> {
        let s = make_unique(InputMethodPopup {
            popup: popup.downgrade(),
            surface: Mut::new(Sp::null()),
            last_box_local: Mut::new(CBox::default()),
            last_monitor: Mut::new(MONITOR_INVALID),
            listeners: Mut::new(InputMethodPopupListeners::default()),
            self_: Mut::new(Wp::default()),
        });
        s.self_.set(s.downgrade());

        // the constructor body needs a shared this.
        let this = s.self_.get();
        let commit = popup.events.commit.listen({
            let this = this.clone();
            move |_| this.pin().on_commit()
        });
        let map = popup.events.map.listen({
            let this = this.clone();
            move |_| this.pin().on_map()
        });
        let unmap = popup.events.unmap.listen({
            let this = this.clone();
            move |_| this.pin().on_unmap()
        });
        let destroy = popup.events.destroy.listen({
            let this = this.clone();
            move |_| this.pin().on_destroy()
        });
        {
            let mut l = s.listeners.borrow_mut();
            l.commit = commit;
            l.map = map;
            l.unmap = unmap;
            l.destroy = destroy;
        }
        let surface = WlSurface::create();
        s.surface.set(surface.clone());
        surface.assign(popup.surface());
        s
    }

    fn query_owner(&self) -> Sp<WlSurface> {
        let focused = G_INPUT_MANAGER.pin().relay.get_focused_text_input();

        let Some(focused) = focused.try_pin() else {
            return Sp::null();
        };

        WlSurface::from_resource(focused.focused_surface())
    }

    fn on_destroy(&self) {
        G_INPUT_MANAGER.pin().relay.remove_popup(self.self_.get());
    }

    fn on_map(&self) {
        log!(Debug, "Mapped an IME Popup");

        self.update_box();
        self.damage_entire();

        let pmonitor = monitor_state()
            .query()
            .vec(self.global_box().middle())
            .run();

        if !pmonitor.valid() {
            return;
        }

        if let Some(fractional) = PROTO_FRACTIONAL.try_pin() {
            fractional.send_scale(self.surface().resource(), pmonitor.scale.get());
        }
    }

    fn on_unmap(&self) {
        log!(Debug, "Unmapped an IME Popup");

        self.damage_entire();
    }

    pub fn on_commit(&self) {
        self.update_box();
    }

    pub fn damage_entire(&self) {
        let owner = self.query_owner();

        if !owner.valid() {
            log!(Err, "BUG THIS: No owner in imepopup::damageentire");
            return;
        }
        let box_ = self.global_box();
        if let Some(r) = G_RENDERER.try_pin() {
            r.damage_box(&box_);
        }
    }

    pub fn damage_surface(&self) {
        let owner = self.query_owner();

        if !owner.valid() {
            log!(Err, "BUG THIS: No owner in imepopup::damagesurface");
            return;
        }

        let pos = self.global_box().pos();
        if let Some(r) = G_RENDERER.try_pin() {
            r.damage_surface(self.surface().resource(), pos.x, pos.y, 1.0);
        }
    }

    fn update_box(&self) {
        let Some(popup) = self.popup.try_pin() else {
            // an expired popup is a bug here
            panic!("InputMethodPopup::update_box: the popup is gone");
        };
        if !popup.mapped.get() {
            return;
        }

        let owner = self.query_owner();
        let pfocusedti = G_INPUT_MANAGER.pin().relay.get_focused_text_input();

        let Some(pfocusedti) = pfocusedti.try_pin() else {
            return;
        };

        let cursor_rect = pfocusedti.has_cursor_rectangle();
        let mut cursor_box_parent = pfocusedti.cursor_box();

        let mut parent_box = if !owner.valid() {
            CBox::new(0.0, 0.0, 500.0, 500.0)
        } else {
            owner
                .get_surface_box_global()
                .unwrap_or(CBox::new(0.0, 0.0, 500.0, 500.0))
        };

        if !cursor_rect {
            let coords = if owner.valid() {
                owner
                    .get_surface_box_global()
                    .unwrap_or(CBox::new(0.0, 0.0, 500.0, 500.0))
                    .pos()
            } else {
                Vector2D::new(0.0, 0.0)
            };
            parent_box = CBox::from_pos_size(coords, Vector2D::new(500.0, 500.0));
            cursor_box_parent = CBox::new(
                0.0,
                0.0,
                parent_box.w as i32 as f64,
                parent_box.h as i32 as f64,
            );
        }

        let current_popup_size = self.surface().get_viewporter_corrected_size()
            / self.surface().resource().current.borrow().scale as f64;

        let pmonitor = monitor_state().query().vec(parent_box.middle()).run();

        let mut popup_offset = Vector2D::new(0.0, 0.0);

        if parent_box.y + cursor_box_parent.y + cursor_box_parent.h + current_popup_size.y
            > pmonitor.position.get().y + pmonitor.size.get().y
        {
            popup_offset.y -= current_popup_size.y;
        } else {
            popup_offset.y = cursor_box_parent.h;
        }

        let popup_overflow = parent_box.x + cursor_box_parent.x + current_popup_size.x
            - (pmonitor.position.get().x + pmonitor.size.get().x);
        if popup_overflow > 0.0 {
            popup_offset.x -= popup_overflow;
        }

        let cursor_box_local = CBox::from_pos_size(
            Vector2D::new(-popup_offset.x, -popup_offset.y),
            cursor_box_parent.size(),
        );
        popup.send_input_rectangle(cursor_box_local);

        let popup_box_parent =
            CBox::from_pos_size(cursor_box_parent.pos() + popup_offset, current_popup_size);
        let box_changed = popup_box_parent != self.last_box_local.get();
        if box_changed {
            self.damage_entire(); // damage the old location before updating
        }

        self.last_box_local.set(popup_box_parent);

        // Since a redraw request is not always sent when only the position is updated,
        // a manual redraw may be required in some cases.
        if box_changed {
            self.damage_entire();
        }

        self.damage_surface();

        let pm = monitor_state()
            .query()
            .vec(G_INPUT_MANAGER.pin().get_mouse_coords_internal())
            .run();
        if pm.valid() && pm.id.get() != self.last_monitor.get() {
            let pml = monitor_state().query().id(self.last_monitor.get()).run();

            if pml.valid() {
                self.surface().resource().leave(pml.self_.get().lock());
            }

            self.surface().resource().enter(pm.self_.get().lock());

            self.last_monitor.set(pm.id.get());
        }
    }

    pub fn global_box(&self) -> CBox {
        let owner = self.query_owner();

        if !owner.valid() {
            log!(Err, "BUG THIS: No owner in imepopup::globalbox");
            return CBox::default();
        }
        let parent_box = owner
            .get_surface_box_global()
            .unwrap_or(CBox::new(0.0, 0.0, 500.0, 500.0));

        let mut b = self.last_box_local.get().copy();
        *b.translate(&parent_box.pos())
    }

    pub fn is_vec_in_popup(&self, point: Vector2D) -> bool {
        self.popup.pin().mapped.get() && self.global_box().contains_point(&point)
    }

    pub fn get_surface(&self) -> Sp<WlSurfaceResource> {
        self.surface().resource()
    }

    /// If a popup's base surface (ti -> owner) is not focused, don't show the
    /// popup.
    pub fn should_be_rendered(&self) -> bool {
        let owner = self.query_owner();

        if !owner.valid() {
            return false;
        }

        let kb_focus = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.lock();
        kb_focus.valid() && kb_focus == owner.resource()
    }

    pub fn surface(&self) -> Sp<WlSurface> {
        self.surface.get()
    }
}
