// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::config::shared::monitor::monitor_rule::AutoDirs;
use hyperwm_compositor::output::i_monitor_addressable::IMonitorAddressable;
use hyperwm_compositor::output::i_monitor_arrangeable::IMonitorArrangeable;
use hyperwm_compositor::output::i_monitor_geometry::IMonitorGeometry;
use hyperwm_compositor::output::i_monitor_identifiable::IMonitorIdentifiable;
use hyperwm_compositor::output::i_monitor_mutable_geometry::IMonitorMutableGeometry;
use hyperwm_compositor::shared_defs::MonitorId;
use hyperwm_compositor::state::monitor_position_controller::MonitorPositionController;
use hyperwm_utils::math::{CBox, Transform, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

/// A test monitor for the position controller.
struct PositionTestMonitor {
    id: MonitorId,
    name: String,
    position: Mut<Vector2D>,
    size: Vector2D,
    transformed_size: Mut<Vector2D>,
    scale: Mut<f32>,
    explicit_position: Mut<Option<Vector2D>>,
    auto_direction: Mut<AutoDirs>,
    xwayland_position: Mut<Vector2D>,
    xwayland_scale: Mut<f32>,
}

impl Object for PositionTestMonitor {}
hyperwm_utils::impl_castable!(PositionTestMonitor: dyn IMonitorArrangeable);

impl IMonitorAddressable for PositionTestMonitor {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        String::new()
    }

    fn short_description(&self) -> String {
        String::new()
    }

    fn matches_static_selector(&self, selector: &str) -> bool {
        selector == self.name
    }
}

impl IMonitorIdentifiable for PositionTestMonitor {
    fn id(&self) -> MonitorId {
        self.id
    }
}

impl IMonitorGeometry for PositionTestMonitor {
    fn position(&self) -> Vector2D {
        self.position.get()
    }

    fn size(&self) -> Vector2D {
        self.size
    }

    fn pixel_size(&self) -> Vector2D {
        self.size
    }

    fn transformed_size(&self) -> Vector2D {
        self.transformed_size.get()
    }

    fn scale(&self) -> f32 {
        self.scale.get()
    }

    fn transform(&self) -> Transform {
        Transform::Normal
    }

    fn logical_box(&self) -> CBox {
        CBox::from_pos_size(self.position.get(), self.size)
    }

    fn logical_box_minus_reserved(&self) -> CBox {
        self.logical_box()
    }

    fn middle(&self) -> Vector2D {
        self.position.get() + self.size / 2.0
    }
}

impl IMonitorMutableGeometry for PositionTestMonitor {
    fn move_to(&self, pos: &Vector2D) {
        self.position.set(*pos);
    }
}

impl IMonitorArrangeable for PositionTestMonitor {
    fn explicit_position(&self) -> Option<Vector2D> {
        self.explicit_position.get()
    }

    fn auto_direction(&self) -> AutoDirs {
        self.auto_direction.get()
    }

    fn xwayland_position(&self) -> Vector2D {
        self.xwayland_position.get()
    }

    fn xwayland_scale(&self) -> f32 {
        self.xwayland_scale.get()
    }

    fn set_xwayland_position(&self, pos: &Vector2D) {
        self.xwayland_position.set(*pos);
    }

    fn set_xwayland_scale(&self, scale: f32) {
        self.xwayland_scale.set(scale);
    }
}

fn test_monitor(id: MonitorId, name: &str, size: Vector2D) -> Sp<PositionTestMonitor> {
    make_shared(PositionTestMonitor {
        id,
        name: name.to_string(),
        position: Mut::new(Vector2D::default()),
        size,
        transformed_size: Mut::new(size),
        scale: Mut::new(1.0),
        explicit_position: Mut::new(None),
        auto_direction: Mut::new(AutoDirs::Right),
        xwayland_position: Mut::new(Vector2D::default()),
        xwayland_scale: Mut::new(1.0),
    })
}

fn arrangeable(monitor: &Sp<PositionTestMonitor>) -> Sp<dyn IMonitorArrangeable> {
    hyperwm_utils::upcast!(monitor, dyn IMonitorArrangeable)
}

fn arrange(monitors: &[&Sp<PositionTestMonitor>], xwayland_force_zero_scaling: bool) {
    let arrangeable_monitors: Vec<Sp<dyn IMonitorArrangeable>> =
        monitors.iter().map(|m| arrangeable(m)).collect();

    MonitorPositionController::default()
        .arrange(&arrangeable_monitors, xwayland_force_zero_scaling);
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

#[test]
fn monitor_position_controller_explicit_positions_are_applied_first() {
    let left = test_monitor(0, "left", v(100.0, 100.0));
    let right = test_monitor(1, "right", v(100.0, 100.0));
    let auto_m = test_monitor(2, "auto", v(50.0, 50.0));

    left.explicit_position.set(Some(v(-100.0, 0.0)));
    right.explicit_position.set(Some(v(100.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::Right);

    arrange(&[&left, &auto_m, &right], false);

    assert_eq!(left.position.get(), v(-100.0, 0.0));
    assert_eq!(right.position.get(), v(100.0, 0.0));
    assert_eq!(auto_m.position.get(), v(200.0, 0.0));
}

#[test]
fn monitor_position_controller_auto_right_places_after_rightmost_edge() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let auto_m = test_monitor(1, "auto", v(50.0, 50.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::Right);

    arrange(&[&explicit_m, &auto_m], false);

    assert_eq!(auto_m.position.get(), v(100.0, 0.0));
}

#[test]
fn monitor_position_controller_auto_left_places_before_leftmost_edge() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let auto_m = test_monitor(1, "auto", v(50.0, 50.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::Left);

    arrange(&[&explicit_m, &auto_m], false);

    assert_eq!(auto_m.position.get(), v(-50.0, 0.0));
}

#[test]
fn monitor_position_controller_auto_down_places_below_lowest_edge() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let auto_m = test_monitor(1, "auto", v(50.0, 50.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::Down);

    arrange(&[&explicit_m, &auto_m], false);

    assert_eq!(auto_m.position.get(), v(0.0, 100.0));
}

#[test]
fn monitor_position_controller_auto_up_places_above_highest_edge() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let auto_m = test_monitor(1, "auto", v(50.0, 50.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::Up);

    arrange(&[&explicit_m, &auto_m], false);

    assert_eq!(auto_m.position.get(), v(0.0, -50.0));
}

#[test]
fn monitor_position_controller_auto_center_right_centers_vertically() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let auto_m = test_monitor(1, "auto", v(50.0, 40.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::CenterRight);

    arrange(&[&explicit_m, &auto_m], false);

    assert_eq!(auto_m.position.get(), v(100.0, 30.0));
}

#[test]
fn monitor_position_controller_auto_center_down_centers_horizontally() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let auto_m = test_monitor(1, "auto", v(40.0, 50.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    auto_m.auto_direction.set(AutoDirs::CenterDown);

    arrange(&[&explicit_m, &auto_m], false);

    assert_eq!(auto_m.position.get(), v(30.0, 100.0));
}

#[test]
fn monitor_position_controller_xwayland_positions_use_logical_size_by_default() {
    let first = test_monitor(0, "first", v(100.0, 100.0));
    let second = test_monitor(1, "second", v(50.0, 50.0));

    first.explicit_position.set(Some(v(0.0, 0.0)));
    second.explicit_position.set(Some(v(100.0, 0.0)));
    first.transformed_size.set(v(200.0, 100.0));
    first.scale.set(2.0);

    arrange(&[&first, &second], false);

    assert_eq!(first.xwayland_position.get(), v(0.0, 0.0));
    assert_eq!(second.xwayland_position.get(), v(100.0, 0.0));
    assert_eq!(first.xwayland_scale.get(), 1.0);
    assert_eq!(second.xwayland_scale.get(), 1.0);
}

#[test]
fn monitor_position_controller_xwayland_positions_use_transformed_size_when_force_zero_scaling() {
    let first = test_monitor(0, "first", v(100.0, 100.0));
    let second = test_monitor(1, "second", v(50.0, 50.0));

    first.explicit_position.set(Some(v(0.0, 0.0)));
    second.explicit_position.set(Some(v(100.0, 0.0)));
    first.transformed_size.set(v(200.0, 100.0));
    first.scale.set(2.0);

    arrange(&[&first, &second], true);

    assert_eq!(first.xwayland_position.get(), v(0.0, 0.0));
    assert_eq!(second.xwayland_position.get(), v(200.0, 0.0));
    assert_eq!(first.xwayland_scale.get(), 2.0);
    assert_eq!(second.xwayland_scale.get(), 1.0);
}

// Further tests (expected values from the monitor position controller's rules).

#[test]
fn monitor_position_controller_auto_none_behaves_as_right_and_chains() {
    let a = test_monitor(0, "a", v(100.0, 100.0));
    let b = test_monitor(1, "b", v(50.0, 50.0));
    let c = test_monitor(2, "c", v(30.0, 30.0));

    a.auto_direction.set(AutoDirs::None);
    b.auto_direction.set(AutoDirs::None);
    c.auto_direction.set(AutoDirs::Down);

    arrange(&[&a, &b, &c], false);

    assert_eq!(a.position.get(), v(0.0, 0.0));
    assert_eq!(b.position.get(), v(100.0, 0.0));
    assert_eq!(c.position.get(), v(0.0, 100.0));
    // xwayland positions follow the input order
    assert_eq!(a.xwayland_position.get(), v(0.0, 0.0));
    assert_eq!(b.xwayland_position.get(), v(100.0, 0.0));
    assert_eq!(c.xwayland_position.get(), v(150.0, 0.0));
}

#[test]
fn monitor_position_controller_center_up_and_center_left() {
    let explicit_m = test_monitor(0, "explicit", v(100.0, 100.0));
    let up = test_monitor(1, "up", v(40.0, 20.0));
    let left = test_monitor(2, "left", v(20.0, 40.0));

    explicit_m.explicit_position.set(Some(v(0.0, 0.0)));
    up.auto_direction.set(AutoDirs::CenterUp);
    left.auto_direction.set(AutoDirs::CenterLeft);

    arrange(&[&explicit_m, &up, &left], false);

    assert_eq!(up.position.get(), v(30.0, -20.0));
    // the arranged monitors span y -20..100 (height 120): y = -20 + (120 - 40) / 2
    assert_eq!(left.position.get(), v(-20.0, 20.0));
}
