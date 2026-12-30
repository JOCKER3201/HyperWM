// HyperWM: the wheel for the overview (docs/OVERVIEW.md section 1 item 6 and section 13.2
// items 4 and 6), written for HyperWM: on each of its two axes, one step per 120 units of libinput's high-resolution wheel, summed while the
// direction stays and restarted when it changes, with a 150 ms guard after a step. The vertical axis moves between
// desks (wheel up to the desk above), the horizontal axis between the selected desk's windows. It is not ported from
// hyper-shell's `wheel_step` (whose comment describes GNOME's behaviour; GNOME is GPL); the shell's wheel switched
// desks, HyperWM's selects rows and covers. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and
// NOTICE.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

//! The wheel: moving between desks and between windows while the overview is open.

use crate::input::WheelUnits;
use crate::overview::{Cx, Overview, Phase, WHEEL_NOTCH_V120, WheelState};
use crate::time::{Time, Timer};

/// One axis's units of one event, summed into `state` unless `guard` still rests at `now`: the direction of the step
/// they make (1 positive, -1 negative), or 0 for none. The sum starts over when the direction changes and after every
/// step; one event makes one step at most, whatever it carries beyond 120 units being dropped with the sum.
fn axis_step(state: &mut WheelState, guard: &Timer, units: f64, now: Time) -> i8 {
    if !units.is_finite() || units == 0.0 {
        return 0;
    }
    // The guard drops the units until it ends (its handler stops it; an event at or after its deadline that comes
    // before the handler ran counts again).
    if guard.deadline().is_some_and(|deadline| deadline > now) {
        return 0;
    }
    let direction: i8 = if units > 0.0 { 1 } else { -1 };
    if direction != state.direction {
        state.sum = 0.0;
        state.direction = direction;
    }
    state.sum += units.abs();
    if state.sum >= WHEEL_NOTCH_V120 {
        state.sum = 0.0;
        direction
    } else {
        0
    }
}

impl Overview {
    /// A scroll event's units on the two axes (`WheelInput::axes`), only while Open: each axis sums on its own
    /// (`wheel_rows`, `wheel_covers`) and steps once per full 120 units, then rests for its guard
    /// (`timers.wheel_guard`, `timers.cover_wheel_guard`); a step on the vertical axis selects the row above (positive)
    /// or below (negative), on the horizontal axis the cover to the left (positive) or right (negative). A step past
    /// either end does nothing and starts no guard. A step that changes the selection closes the window menu (it
    /// belongs to the selected window).
    pub fn wheel(&mut self, cx: &mut Cx, units: WheelUnits) {
        if self.phase != Phase::Open {
            return;
        }
        let now = cx.now;
        let rows = axis_step(
            &mut self.wheel_rows,
            &self.timers.wheel_guard,
            units.rows,
            now,
        );
        if rows != 0 {
            // Up (positive) goes to the desk above: the next higher index (docs/OVERVIEW.md section 14.4.1); down to
            // the add-desk row at the bottom.
            let target = self.selected_row() + i64::from(rows);
            if (self.first_row()..=self.last_row()).contains(&target) {
                self.select_row(target);
                self.timers.wheel_guard.restart(now);
                self.close_menu();
            }
        }
        let covers = axis_step(
            &mut self.wheel_covers,
            &self.timers.cover_wheel_guard,
            units.covers,
            now,
        );
        if covers != 0 {
            let row = self.selected_row();
            let len = self.row(row).map_or(0, |row| row.covers.len() as i64);
            // Left (positive) goes to the cover on the left: the next lower index.
            if let Some(current) = self.selected_cover(row) {
                let target = current as i64 - i64::from(covers);
                if (0..len).contains(&target) {
                    self.select_cover(row, target as usize);
                    self.timers.cover_wheel_guard.restart(now);
                    self.close_menu();
                }
            }
        }
    }
}
