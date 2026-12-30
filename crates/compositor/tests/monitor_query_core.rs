// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::output::i_monitor_addressable::IMonitorAddressable;
use hyperwm_compositor::output::i_monitor_geometry::IMonitorGeometry;
use hyperwm_compositor::output::i_monitor_identifiable::IMonitorIdentifiable;
use hyperwm_compositor::output::i_monitor_queryable::IMonitorQueryable;
use hyperwm_compositor::shared_defs::MonitorId;
use hyperwm_compositor::state::monitor_query_core::MonitorQueryCore;
use hyperwm_utils::math::{CBox, Transform, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_utils::string::trim;

/// A test monitor for the query core.
struct QueryTestMonitor {
    id: MonitorId,
    name: String,
    description: Mut<String>,
    short_description: Mut<String>,
    position: Vector2D,
    size: Vector2D,
    enabled: bool,
    has_output: Mut<bool>,
    output: Sp<dyn IOutput>,
    selector_result: Mut<Option<bool>>,
}

impl Object for QueryTestMonitor {}
hyperwm_utils::impl_castable!(QueryTestMonitor: dyn IMonitorQueryable);

impl IMonitorAddressable for QueryTestMonitor {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.get()
    }

    fn short_description(&self) -> String {
        self.short_description.get()
    }

    fn matches_static_selector(&self, selector: &str) -> bool {
        if let Some(result) = self.selector_result.get() {
            return result;
        }

        if let Some(rest) = selector.strip_prefix("desc:") {
            let descriptionselector = trim(rest);
            return self.description.get().starts_with(descriptionselector)
                || self
                    .short_description
                    .get()
                    .starts_with(descriptionselector);
        }

        selector == self.name
    }
}

impl IMonitorIdentifiable for QueryTestMonitor {
    fn id(&self) -> MonitorId {
        self.id
    }
}

impl IMonitorGeometry for QueryTestMonitor {
    fn position(&self) -> Vector2D {
        self.position
    }

    fn size(&self) -> Vector2D {
        self.size
    }

    fn pixel_size(&self) -> Vector2D {
        self.size
    }

    fn transformed_size(&self) -> Vector2D {
        self.size
    }

    fn scale(&self) -> f32 {
        1.0
    }

    fn transform(&self) -> Transform {
        Transform::Normal
    }

    fn logical_box(&self) -> CBox {
        CBox::from_pos_size(self.position, self.size)
    }

    fn logical_box_minus_reserved(&self) -> CBox {
        self.logical_box()
    }

    fn middle(&self) -> Vector2D {
        self.position + self.size / 2.0
    }
}

impl IMonitorQueryable for QueryTestMonitor {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn has_output(&self) -> bool {
        self.has_output.get()
    }

    fn output(&self) -> Sp<dyn IOutput> {
        self.output.clone()
    }
}

fn test_monitor(id: MonitorId, name: &str, position: Vector2D) -> Sp<QueryTestMonitor> {
    test_monitor_sized(id, name, position, Vector2D::new(100.0, 100.0))
}

fn test_monitor_sized(
    id: MonitorId,
    name: &str,
    position: Vector2D,
    size: Vector2D,
) -> Sp<QueryTestMonitor> {
    make_shared(QueryTestMonitor {
        id,
        name: name.to_string(),
        description: Mut::new(String::new()),
        short_description: Mut::new(String::new()),
        position,
        size,
        enabled: true,
        has_output: Mut::new(true),
        output: Sp::null(),
        selector_result: Mut::new(None),
    })
}

fn queryable(monitor: &Sp<QueryTestMonitor>) -> Sp<dyn IMonitorQueryable> {
    hyperwm_utils::upcast!(monitor, dyn IMonitorQueryable)
}

fn queryables(monitors: &[&Sp<QueryTestMonitor>]) -> Vec<Sp<dyn IMonitorQueryable>> {
    monitors.iter().map(|m| queryable(m)).collect()
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

#[test]
fn monitor_query_core_query_by_id() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(MonitorQueryCore::new(&monitors).id(1).run() == queryable(&second));
}

#[test]
fn monitor_query_core_query_by_name() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "HDMI-A-1", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(MonitorQueryCore::new(&monitors).name("HDMI-A-1").run() == queryable(&second));
}

#[test]
fn monitor_query_core_query_by_description_prefix() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let monitors = queryables(&[&first]);

    first.description.set("Dell Inc. ABC".to_string());

    assert!(MonitorQueryCore::new(&monitors).description("Dell").run() == queryable(&first));
    assert!(
        !MonitorQueryCore::new(&monitors)
            .description("Nope")
            .run()
            .valid()
    );
}

#[test]
fn monitor_query_core_query_by_vector_inside_box() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(MonitorQueryCore::new(&monitors).vec(v(150.0, 50.0)).run() == queryable(&second));
}

#[test]
fn monitor_query_core_closest_monitor_for_vector_outside_all_boxes() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(300.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(MonitorQueryCore::new(&monitors).vec(v(250.0, 50.0)).run() == queryable(&second));
}

#[test]
fn monitor_query_core_direction_lookup_right() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&first))
            .in_direction(Direction::Right)
            .run()
            == queryable(&second)
    );
}

#[test]
fn monitor_query_core_direction_lookup_chooses_longest_intersection() {
    let reference = test_monitor_sized(0, "reference", v(0.0, 0.0), v(100.0, 100.0));
    let small = test_monitor_sized(1, "small", v(100.0, 80.0), v(100.0, 20.0));
    let large = test_monitor_sized(2, "large", v(100.0, 0.0), v(100.0, 60.0));
    let monitors = queryables(&[&reference, &small, &large]);

    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&reference))
            .in_direction(Direction::Right)
            .run()
            == queryable(&large)
    );
}

#[test]
fn monitor_query_core_config_current_returns_relative_monitor() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&second))
            .config_string("current")
            .run()
            == queryable(&second)
    );
}

#[test]
fn monitor_query_core_config_direction_uses_relative_monitor() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&first))
            .config_string("r")
            .run()
            == queryable(&second)
    );
}

#[test]
fn monitor_query_core_config_relative_positive_wraps() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let third = test_monitor(2, "DP-3", v(200.0, 0.0));
    let monitors = queryables(&[&first, &second, &third]);

    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&second))
            .config_string("+1")
            .run()
            == queryable(&third)
    );
    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&third))
            .config_string("+1")
            .run()
            == queryable(&first)
    );
}

#[test]
fn monitor_query_core_config_relative_negative_wraps() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let third = test_monitor(2, "DP-3", v(200.0, 0.0));
    let monitors = queryables(&[&first, &second, &third]);

    assert!(
        MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&first))
            .config_string("-1")
            .run()
            == queryable(&third)
    );
}

#[test]
fn monitor_query_core_config_numeric_id() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(MonitorQueryCore::new(&monitors).config_string("1").run() == queryable(&second));
}

#[test]
fn monitor_query_core_config_selector_skips_no_output() {
    let without_output = test_monitor(0, "DP-1", v(0.0, 0.0));
    let with_output = test_monitor(1, "DP-1", v(100.0, 0.0));
    let monitors = queryables(&[&without_output, &with_output]);

    without_output.has_output.set(false);

    assert!(
        MonitorQueryCore::new(&monitors).config_string("DP-1").run() == queryable(&with_output)
    );
}

#[test]
fn monitor_query_core_selector_query_uses_interface_matcher() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    first.selector_result.set(Some(false));
    second.selector_result.set(Some(true));

    assert!(MonitorQueryCore::new(&monitors).selector("anything").run() == queryable(&second));
}

// Further tests (expected values from the monitor query core's rules).

#[test]
fn monitor_query_core_direction_lookup_every_side() {
    let center = test_monitor(0, "center", v(100.0, 100.0));
    let left = test_monitor(1, "left", v(0.0, 100.0));
    let right = test_monitor(2, "right", v(200.0, 100.0));
    let up = test_monitor(3, "up", v(100.0, 0.0));
    let down = test_monitor(4, "down", v(100.0, 200.0));
    let monitors = queryables(&[&center, &left, &right, &up, &down]);

    for (dir, expected, config) in [
        (Direction::Left, &left, "l"),
        (Direction::Right, &right, "r"),
        (Direction::Up, &up, "u"),
        (Direction::Down, &down, "d"),
    ] {
        assert!(
            MonitorQueryCore::new(&monitors)
                .relative_to(queryable(&center))
                .in_direction(dir)
                .run()
                == queryable(expected)
        );
        assert!(
            MonitorQueryCore::new(&monitors)
                .relative_to(queryable(&center))
                .config_string(config)
                .run()
                == queryable(expected)
        );
    }

    // nothing touches the left monitor's left edge; no reference, no result
    assert!(
        !MonitorQueryCore::new(&monitors)
            .relative_to(queryable(&left))
            .in_direction(Direction::Left)
            .run()
            .valid()
    );
    assert!(
        !MonitorQueryCore::new(&monitors)
            .in_direction(Direction::Right)
            .run()
            .valid()
    );
}

#[test]
fn monitor_query_core_config_string_edge_cases() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    assert!(
        !MonitorQueryCore::new(&monitors)
            .config_string("")
            .run()
            .valid()
    );
    // ids out of range
    assert!(
        !MonitorQueryCore::new(&monitors)
            .config_string("2")
            .run()
            .valid()
    );
    assert!(
        !MonitorQueryCore::new(&monitors)
            .config_string("-5x")
            .run()
            .valid()
    );
    // a relative offset with no reference starts at the first monitor
    assert!(MonitorQueryCore::new(&monitors).config_string("+1").run() == queryable(&second));
    // a single monitor answers every relative offset
    let single = queryables(&[&first]);
    assert!(MonitorQueryCore::new(&single).config_string("+7").run() == queryable(&first));
    // descriptions go through the selector
    second.description.set("Acme Display".to_string());
    assert!(
        MonitorQueryCore::new(&monitors)
            .config_string("desc:Acme")
            .run()
            == queryable(&second)
    );
}

#[test]
fn monitor_query_core_criteria_are_combined() {
    let first = test_monitor(0, "DP-1", v(0.0, 0.0));
    let second = test_monitor(1, "DP-2", v(100.0, 0.0));
    let monitors = queryables(&[&first, &second]);

    // a vector with another criterion filters instead of picking the closest
    assert!(
        MonitorQueryCore::new(&monitors)
            .name("DP-2")
            .vec(v(150.0, 50.0))
            .run()
            == queryable(&second)
    );
    assert!(
        !MonitorQueryCore::new(&monitors)
            .name("DP-2")
            .vec(v(50.0, 50.0))
            .run()
            .valid()
    );
    assert!(
        !MonitorQueryCore::new(&monitors)
            .name("DP-1")
            .id(1)
            .run()
            .valid()
    );
    assert!(MonitorQueryCore::new(&monitors).run() == queryable(&first));
    assert!(!MonitorQueryCore::new(&[]).vec(v(0.0, 0.0)).run().valid());
}
