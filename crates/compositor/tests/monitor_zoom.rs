// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Float comparisons are within 4 ULPs of `f32`.

use hyperwm_compositor::output::monitor_zoom_controller::MonitorZoomController;

fn float_eq(a: f32, b: f32) -> bool {
    // gtest's EXPECT_FLOAT_EQ: within 4 units in the last place
    if a == b {
        return true;
    }
    let (ia, ib) = (a.to_bits() as i32, b.to_bits() as i32);
    (ia - ib).abs() <= 4
}

#[test]
fn render_monitor_zoom_damages_active_and_transition_frames() {
    let zoom = MonitorZoomController::default();

    assert!(!zoom.should_damage_entire(1.0));
    assert!(zoom.should_damage_entire(2.0));
    assert!(zoom.should_damage_entire(2.0));
    assert!(zoom.should_damage_entire(1.0));
    assert!(!zoom.should_damage_entire(1.0));
}

#[test]
fn render_cursor_zoom_only_affects_pointers_monitor() {
    assert!(float_eq(
        MonitorZoomController::zoom_factor(2.0, 1.0, true),
        2.0
    ));
    assert!(float_eq(
        MonitorZoomController::zoom_factor(2.0, 1.0, false),
        1.0
    ));
    assert!(float_eq(
        MonitorZoomController::zoom_factor(0.5, 1.0, true),
        1.0
    ));
    assert!(float_eq(
        MonitorZoomController::zoom_factor(1.0, 1.0, true),
        1.0
    ));
}

#[test]
fn render_startup_zoom_overrides_cursor_zoom_on_either_monitor() {
    for pointer_on_monitor in [false, true] {
        assert!(float_eq(
            MonitorZoomController::zoom_factor(3.0, 0.0, pointer_on_monitor),
            2.0
        ));
        assert!(float_eq(
            MonitorZoomController::zoom_factor(3.0, 0.5, pointer_on_monitor),
            1.5
        ));
    }
}
