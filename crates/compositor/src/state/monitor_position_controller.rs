// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `monitor_position_controller()` returns an `Sp` to the controller, created on first use (docs/CONVENTIONS.md section 5).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared};

use crate::config::shared::monitor::monitor_rule::AutoDirs;
use crate::log;
use crate::output::i_monitor_arrangeable::IMonitorArrangeable;

/// The controller of the monitor positions.
#[derive(Default)]
pub struct MonitorPositionController {}

impl Object for MonitorPositionController {}
hyperwm_utils::impl_castable!(MonitorPositionController);

impl MonitorPositionController {
    /// Arranges the monitors; `xwayland_force_zero_scaling` makes XWayland see the unscaled (transformed) size and the real scale of each monitor.
    pub fn arrange(
        &self,
        monitors: &[Sp<dyn IMonitorArrangeable>],
        xwayland_force_zero_scaling: bool,
    ) {
        let mut to_arrange: Vec<Sp<dyn IMonitorArrangeable>> = monitors.to_vec();
        let mut arranged: Vec<Sp<dyn IMonitorArrangeable>> = Vec::with_capacity(to_arrange.len());

        let mut it = 0;
        while it < to_arrange.len() {
            let m = to_arrange[it].clone();

            if let Some(pos) = m.explicit_position() {
                log!(Debug, "arrange: {} explicit {}", m.name(), pos);

                m.move_to(&pos);
                arranged.push(m);
                to_arrange.remove(it);

                continue;
            }

            it += 1;
        }

        // Variables to store the max and min values of monitors on each axis.
        let recalc_max_offsets = |arranged: &[Sp<dyn IMonitorArrangeable>]| {
            let mut max_x_offset_right: i32 = 0;
            let mut max_x_offset_left: i32 = 0;
            let mut max_y_offset_up: i32 = 0;
            let mut max_y_offset_down: i32 = 0;

            for m in arranged {
                max_x_offset_right =
                    (m.position().x + m.size().x).max(max_x_offset_right as f64) as i32;
                max_x_offset_left = m.position().x.min(max_x_offset_left as f64) as i32;
                max_y_offset_down =
                    (m.position().y + m.size().y).max(max_y_offset_down as f64) as i32;
                max_y_offset_up = m.position().y.min(max_y_offset_up as f64) as i32;
            }

            (
                max_x_offset_right,
                max_x_offset_left,
                max_y_offset_up,
                max_y_offset_down,
            )
        };

        // Iterates through all non-explicitly placed monitors.
        for m in &to_arrange {
            let (max_x_offset_right, max_x_offset_left, max_y_offset_up, max_y_offset_down) =
                recalc_max_offsets(&arranged);

            let mut new_position = Vector2D::new(0.0, 0.0);
            match m.auto_direction() {
                AutoDirs::Up => new_position.y = max_y_offset_up as f64 - m.size().y,
                AutoDirs::Down => new_position.y = max_y_offset_down as f64,
                AutoDirs::Left => new_position.x = max_x_offset_left as f64 - m.size().x,
                AutoDirs::Right | AutoDirs::None => new_position.x = max_x_offset_right as f64,
                AutoDirs::CenterUp => {
                    let width = max_x_offset_right - max_x_offset_left;
                    new_position.y = max_y_offset_up as f64 - m.size().y;
                    new_position.x = max_x_offset_left as f64 + (width as f64 - m.size().x) / 2.0;
                }
                AutoDirs::CenterDown => {
                    let width = max_x_offset_right - max_x_offset_left;
                    new_position.y = max_y_offset_down as f64;
                    new_position.x = max_x_offset_left as f64 + (width as f64 - m.size().x) / 2.0;
                }
                AutoDirs::CenterLeft => {
                    let height = max_y_offset_down - max_y_offset_up;
                    new_position.x = max_x_offset_left as f64 - m.size().x;
                    new_position.y = max_y_offset_up as f64 + (height as f64 - m.size().y) / 2.0;
                }
                AutoDirs::CenterRight => {
                    let height = max_y_offset_down - max_y_offset_up;
                    new_position.x = max_x_offset_right as f64;
                    new_position.y = max_y_offset_up as f64 + (height as f64 - m.size().y) / 2.0;
                }
            }

            m.move_to(&new_position);
            log!(Debug, "arrange: {} auto {}", m.name(), m.position());
            arranged.push(m.clone());
        }

        let mut max_x_offset_right: i32 = 0;
        for m in monitors {
            log!(
                Debug,
                "arrange: {} xwayland [{}, {}]",
                m.name(),
                max_x_offset_right,
                0
            );
            m.set_xwayland_position(&Vector2D::new(max_x_offset_right as f64, 0.0));
            max_x_offset_right = (max_x_offset_right as f64
                + if xwayland_force_zero_scaling {
                    m.transformed_size().x
                } else {
                    m.size().x
                }) as i32;
            m.set_xwayland_scale(if xwayland_force_zero_scaling {
                m.scale()
            } else {
                1.0
            });
        }
    }
}

thread_local! {
    static CONTROLLER: Sp<MonitorPositionController> = make_shared(MonitorPositionController::default());
}

/// The monitor position controller, created on first use.
pub fn monitor_position_controller() -> Sp<MonitorPositionController> {
    CONTROLLER.with(|c| c.clone())
}
