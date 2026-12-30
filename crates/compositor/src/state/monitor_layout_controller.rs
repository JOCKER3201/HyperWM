// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `monitor_layout_controller()` returns an `Sp` to the controller, created on first use (docs/CONVENTIONS.md section 5); the controller keeps a `self_` for the deferred recheck.
// The default (no) monitor of `is_point_on_reserved_area` is written at the call sites.

use std::cell::RefCell;

use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::i18n::i18n_engine::TranslationVarMap;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::event::event_bus::bus;
use crate::i18n::engine::{I18nKeys, i18n_engine};
use crate::log;
use crate::macros::{vec_in_rect, vec_not_in_rect};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::notification::notification_overlay::overlay;
use crate::output::i_monitor_arrangeable::IMonitorArrangeable;
use crate::protocols::xdg_output::PROTO_XDG_OUTPUT;
use crate::rassert;
use crate::render::renderer::arrange_layers_for_monitor;
use crate::shared_defs::Icons;
use crate::state::monitor_position_controller::monitor_position_controller;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The controller of the monitor layout.
#[derive(Default)]
pub struct MonitorLayoutController {
    self_: Mut<Wp<MonitorLayoutController>>,
    scheduled: Mut<bool>,
}

impl Object for MonitorLayoutController {}
hyperwm_utils::impl_castable!(MonitorLayoutController);

impl MonitorLayoutController {
    /// Schedules a recheck of the layout.
    pub fn schedule_recheck(&self) {
        if self.scheduled.get() {
            return;
        }

        self.scheduled.set(true);
        let this = self.self_.get();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let this = this.pin();
            this.arrange();
            this.check_overlaps_and_notify();

            this.scheduled.set(false);
        });
    }

    /// Checks the monitors for overlaps and notifies about them.
    pub fn check_overlaps_and_notify(&self) {
        let mut monitor_region = Region::new();

        for m in monitor_state().monitors() {
            if !monitor_region
                .copy()
                .intersect(&Region::from_box(&m.logical_box()))
                .empty()
            {
                log!(
                    Err,
                    "Monitor {}: detected overlap with layout",
                    m.name.get()
                );
                let vars: TranslationVarMap =
                    [("name".to_string(), m.name.get())].into_iter().collect();
                overlay().pin().add_notification(
                    &i18n_engine().localize(I18nKeys::NotifInvalidMonitorLayout, &vars),
                    &ColorRgba::default(),
                    15000.0,
                    Icons::Warning,
                    13.0,
                );

                break;
            }

            monitor_region.add_box(&m.logical_box());
        }
    }

    /// Arranges the monitors.
    pub fn arrange(&self) {
        let pxwlforcescalezero = ConfigValue::<Integer>::new("xwayland:force_zero_scaling");

        // make sure monitors that were just enabled (e.g. a monitor in the middle of onConnect) get a position now,
        // instead of only being picked up by the layoutChanged event after everything else was arranged.
        monitor_state().sync_active_monitors();

        let monitors = monitor_state().monitors();
        let mut arrangeable_monitors: Vec<Sp<dyn IMonitorArrangeable>> =
            Vec::with_capacity(monitors.len());
        for m in &monitors {
            let arrangeable = dynamic_pointer_cast::<dyn IMonitorArrangeable, _>(m);
            rassert!(
                arrangeable.valid(),
                "Monitor does not implement IMonitorArrangeable"
            );
            arrangeable_monitors.push(arrangeable);
        }

        log!(Debug, "arrange: {} to arrange", arrangeable_monitors.len());
        monitor_position_controller().arrange(&arrangeable_monitors, pxwlforcescalezero.get() != 0);

        // HyperWM: the kiosk outputs stand beside the desktop's layout, out of its reach (docs/KIOSK.md section 3)
        crate::kiosk::kiosk_manager::arrange_kiosk_outputs();

        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            // `arrange_layers_for_monitor` is the renderer's free function, which needs no renderer instance (it arranges before the renderer exists and in tests without one).
            arrange_layers_for_monitor(m.id.get());
        }

        PROTO_XDG_OUTPUT.pin().update_all_outputs();
        bus().events.monitor.layout_changed.emit(());

        let box_ = self.calculate_unified_x11_work_area();
        if let Some(xwayland) = crate::xwayland::xwayland::G_XWAYLAND.try_pin()
            && let Some(wm) = xwayland.wm.try_pin()
        {
            match box_ {
                Some(b) => wm.update_work_area(b.x as i32, b.y as i32, b.w as i32, b.h as i32),
                None => wm.update_work_area(0, 0, 0, 0),
            }
        }
    }

    /// Whether the point is on any monitor.
    pub fn is_point_on_any_monitor(&self, point: &Vector2D) -> bool {
        monitor_state().monitors().iter().any(|m| {
            let position = m.position.get();
            let size = m.size.get();
            vec_in_rect(
                *point,
                position.x,
                position.y,
                size.x + position.x,
                size.y + position.y,
            )
        })
    }

    /// Whether the point is on the reserved area of a monitor.
    pub fn is_point_on_reserved_area(&self, point: &Vector2D, p_monitor: MonitorSp) -> bool {
        let pmonitor = if p_monitor.valid() {
            p_monitor
        } else {
            monitor_state().query().vec(*point).run()
        };

        let mut box_ = pmonitor.logical_box();
        if vec_not_in_rect(
            *point,
            box_.x - 1.0,
            box_.y - 1.0,
            box_.x + box_.w + 1.0,
            box_.y + box_.h + 1.0,
        ) {
            return false;
        }

        pmonitor.reserved_area.borrow().applyip(&mut box_);

        vec_not_in_rect(*point, box_.x, box_.y, box_.x + box_.w, box_.y + box_.h)
    }

    /// The unified work area for X11 clients.
    pub fn calculate_unified_x11_work_area(&self) -> Option<CBox> {
        let pxwlforcescalezero = ConfigValue::<Integer>::new("xwayland:force_zero_scaling");
        // We more than likely won't be able to calculate one
        // and even if we could this is minor
        let monitors = monitor_state().monitors();
        if monitors.len() > 1 || monitors.is_empty() {
            return None;
        }

        let m = monitors[0].clone();

        // we ignore the monitor's position on purpose
        let mut box_ = m.logical_box_minus_reserved();
        box_.translate(&(-m.position.get()));
        if pxwlforcescalezero.get() != 0 {
            box_.scale(m.scale.get() as f64);
        }

        box_.translate(&m.xwayland_position.get());
        Some(box_)
    }

    /// Whether VRR is active on any monitor.
    pub fn is_vrr_active_on_any_monitor(&self) -> bool {
        monitor_state()
            .monitors()
            .iter()
            .any(|m| m.vrr_active.get())
    }
}

thread_local! {
    static CONTROLLER: RefCell<Sp<MonitorLayoutController>> = const { RefCell::new(Sp::null()) };
}

/// The monitor layout controller, created on first use.
pub fn monitor_layout_controller() -> Sp<MonitorLayoutController> {
    CONTROLLER.with(|c| {
        let existing = c.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let controller = make_shared(MonitorLayoutController::default());
        controller.self_.set(controller.downgrade());
        *c.borrow_mut() = controller.clone();
        controller
    })
}
