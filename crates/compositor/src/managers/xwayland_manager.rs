// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The overloads for coordinates with and without a monitor are one method each, with the `_monitor` suffix for the second (docs/CONVENTIONS.md section 6).
// Setting the focus state's surface and window goes through FocusState's setters (its members are private).
// The unused OUTPUT_MANAGER_* defines do not exist.

use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp};

use crate::compositor::unset_env;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WindowSp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::window::window::{Window, WindowState};
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::misc_functions::vec_to_rect_distance_squared;
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_config::shared::types::Integer;

/// The x wayland manager.
#[derive(Default)]
pub struct XWaylandManager {}

impl Object for XWaylandManager {
    /// Releases the resources of the object.
    fn destructor(&self) {
        unset_env("DISPLAY");
    }
}
hyperwm_utils::impl_castable!(XWaylandManager);

impl XWaylandManager {
    pub fn new() -> XWaylandManager {
        XWaylandManager {}
    }

    pub fn activate_surface(&self, p_surface: Sp<WlSurfaceResource>, activate: bool) {
        if !p_surface.valid() {
            return;
        }

        let desktop_surface = WlSurface::from_resource(p_surface);
        if !desktop_surface.valid() {
            log!(
                Trace,
                "XWaylandManager::activate_surface on non-desktop surface, ignoring"
            );
            return;
        }

        let pwindow = Window::from_view(&desktop_surface.view());
        if !pwindow.valid() {
            log!(
                Trace,
                "XWaylandManager::activate_surface on non-window surface, ignoring"
            );
            return;
        }

        if activate {
            pwindow.backend().set_minimized(false);
            pwindow.backend().restack_to_top();
        }

        pwindow.backend().set_active(activate);
    }

    pub fn activate_window(&self, p_window: WindowSp, activate: bool) {
        if activate {
            if p_window.backend().is_x11() {
                p_window.send_window_size(true); // update xwayland output pos
            }

            p_window.backend().set_minimized(false);

            if !p_window.backend().traits().override_redirect {
                p_window.backend().restack_to_top();
            }
        }

        p_window.backend().set_active(activate);

        if activate {
            focus_state().set_surface(p_window.wl_surface().resource());
            focus_state().set_window(p_window.clone());
        }

        if !(p_window.state.get() & WindowState::PINNED).any() {
            p_window
                .workspace
                .pin()
                .remember_focused_window(p_window.clone());
        }
    }

    pub fn wayland_to_xwayland_coords(&self, coord: &Vector2D) -> Vector2D {
        self.wayland_to_xwayland_coords_monitor(coord, Sp::null())
    }

    pub fn wayland_to_xwayland_coords_monitor(
        &self,
        coord: &Vector2D,
        preferred_monitor: MonitorSp,
    ) -> Vector2D {
        let pxwlforcescalezero = ConfigValue::<Integer>::new("xwayland:force_zero_scaling");

        let mut p_monitor = preferred_monitor;
        if !p_monitor.valid() {
            let mut best_distance = f32::MAX;
            for m in monitor_state().monitors() {
                let siz = if pxwlforcescalezero.get() != 0 {
                    m.transformed_size.get()
                } else {
                    m.size.get()
                };

                let position = m.position.get();
                let distance = vec_to_rect_distance_squared(
                    coord,
                    &Vector2D::new(position.x, position.y),
                    &Vector2D::new(position.x + siz.x - 1.0, position.y + siz.y - 1.0),
                );

                if distance < best_distance {
                    best_distance = distance;
                    p_monitor = m;
                }
            }
        }

        if !p_monitor.valid() {
            return Vector2D::default();
        }

        // get local coords
        let mut result = *coord - p_monitor.position.get();
        // if scaled, scale
        if pxwlforcescalezero.get() != 0 {
            result *= f64::from(p_monitor.scale.get());
        }
        // add pos
        result += p_monitor.xwayland_position.get();

        result
    }

    pub fn xwayland_to_wayland_coords(&self, coord: &Vector2D) -> Vector2D {
        self.xwayland_to_wayland_coords_monitor(coord, Sp::null())
    }

    pub fn xwayland_to_wayland_coords_monitor(
        &self,
        coord: &Vector2D,
        preferred_monitor: MonitorSp,
    ) -> Vector2D {
        let pxwlforcescalezero = ConfigValue::<Integer>::new("xwayland:force_zero_scaling");

        let mut p_monitor = preferred_monitor;
        if !p_monitor.valid() {
            let mut best_distance = f32::MAX;
            for m in monitor_state().monitors() {
                let siz = if pxwlforcescalezero.get() != 0 {
                    m.transformed_size.get()
                } else {
                    m.size.get()
                };

                let xpos = m.xwayland_position.get();
                let distance = vec_to_rect_distance_squared(
                    coord,
                    &Vector2D::new(xpos.x, xpos.y),
                    &Vector2D::new(xpos.x + siz.x - 1.0, xpos.y + siz.y - 1.0),
                );

                if distance < best_distance {
                    best_distance = distance;
                    p_monitor = m;
                }
            }
        }

        if !p_monitor.valid() {
            return Vector2D::default();
        }

        // get local coords
        let mut result = *coord - p_monitor.xwayland_position.get();
        // if scaled, unscale
        if pxwlforcescalezero.get() != 0 {
            result /= f64::from(p_monitor.scale.get());
        }
        // add pos
        result += p_monitor.position.get();

        result
    }
}

global!(
    pub static G_XWAYLAND_MANAGER: XWaylandManager
);
