// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the layout targets (src/layout/target: the base target, the
// window target and the window group target) on real windows: the rounded
// boxes, recalculating, pseudo and floating sizes, ghost spaces, swapping
// targets of two spaces, the desired geometry of Wayland and X11 clients, the
// size limits from rules and hints, clamping a window's size, size
// expressions, floating state changes, the tiled placement (inner gaps,
// workspace rule gaps, the single window aspect ratio, size_limits_tiled),
// configures sent to the client and the group target forwarding to its
// windows.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Expected values are worked out from the targets' rules and dwindle on the
// 1920x1080 test monitor with the option defaults of the option table (gaps_out
// 20, gaps_in 5, single_window_aspect_ratio 0 0 with tolerance 0.1,
// size_limits_tiled off). These tests create no decoration positioner (the
// compositor's startup does), so the windows' decorations reserve nothing and
// their reserved area is empty.

mod layout_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::types::overridable_var::{OverridableVar, OverridePriority};
use hyperwm_compositor::desktop::view::group::Group;
use hyperwm_compositor::desktop::view::window::window::WindowState;
use hyperwm_compositor::desktop::view::window::window_backend::{BackendType, GeometryHints};
use hyperwm_compositor::helpers::math::expression::ExpressionVec2;
use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
use hyperwm_compositor::layout::target::target::{
    GeometryFailure, GeometryRequested, ITarget, TARGET_UPDATE_NO_CLIENT_CONFIGURE,
    TARGET_UPDATE_NONE, TargetBox, TargetType,
};
use hyperwm_compositor::layout::target::window_group_target::WindowGroupTarget;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenMutationContext,
};
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_config::shared::types::Vec2;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use layout_support::*;

fn dwindle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("dwindle", overrides)
}

/// force_split 2 puts every new window right of / below the one it opens on.
fn right_split() -> Vec<(&'static str, ConfigData)> {
    vec![("dwindle:force_split", ConfigData::Int(2))]
}

/// Floats `w` and places it at `b` with its animations finished.
fn float_at(w: &WindowSp, b: CBox) {
    let t = target(w);
    if !t.floating() {
        G_LAYOUT_MANAGER.pin().change_floating_mode(t.clone());
    }
    G_LAYOUT_MANAGER.pin().set_target_geom(b, t.clone());
    t.warp_position_size();
}

fn hints(
    min: Option<hyperwm_utils::math::Vector2D>,
    max: Option<hyperwm_utils::math::Vector2D>,
) -> GeometryHints {
    GeometryHints {
        min_size: min,
        max_size: max,
    }
}

#[test]
fn positions_are_rounded() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let t = target(&w);
    assert_eq!(t.type_(), TargetType::Window);

    t.set_position_global(
        &TargetBox {
            logical_box: bx(10.4, 10.6, 100.5, 50.2),
            visual_box: bx(1.5, 2.5, 10.4, 10.4),
        },
        TARGET_UPDATE_NONE,
    );
    // CBox::round keeps the far edges: x 10.4 -> 10, w 110.9 - 10 -> 101
    assert_box(t.position(), bx(10.0, 11.0, 101.0, 50.0));
    let stored = t.target_base().box_.get();
    assert_box(stored.logical_box, bx(10.0, 11.0, 101.0, 50.0));
    assert_box(stored.visual_box, bx(2.0, 3.0, 10.0, 10.0));
    // floating: the window takes the logical box
    assert_box(window_box(&w), bx(10.0, 11.0, 101.0, 50.0));

    // the CBox overload has no visual box
    t.set_position_global_box(bx(20.0, 30.0, 200.0, 100.0), TARGET_UPDATE_NONE);
    assert!(t.target_base().box_.get().visual_box.empty());
}

#[test]
fn recalc_reapplies_the_box() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    w.geometric.set_box(bx(0.0, 0.0, 50.0, 50.0));
    target(&w).recalc();
    assert_box(window_box(&w), bx(100.0, 100.0, 400.0, 300.0));
}

#[test]
fn pseudo_floating_size_and_tiling_memory() {
    let d = dwindle(&[]);
    let w = d.open("one");
    let t = target(&w);
    assert!(!t.is_pseudo());
    // Mapping a window sets the pseudo size to the goal size minus 10
    assert_eq!(t.pseudo_size(), v(1870.0, 1030.0));
    // the target's own default
    let fresh = d.window("org.example.Layout", "fresh");
    assert_eq!(target(&fresh).pseudo_size(), v(1280.0, 720.0));
    t.set_pseudo(true);
    assert!(t.is_pseudo());
    t.set_pseudo_size(v(640.0, 480.0));
    assert_eq!(t.pseudo_size(), v(640.0, 480.0));
    // centered in the tile
    assert_box(window_box(&w), bx(640.0, 300.0, 640.0, 480.0));

    assert!(!t.was_tiling());
    t.set_was_tiling(true);
    assert!(t.was_tiling());
    t.remember_floating_size(v(300.0, 200.0));
    assert_eq!(t.last_floating_size(), v(300.0, 200.0));
}

#[test]
fn a_ghost_space_holds_the_target_outside_the_layout() {
    let d = dwindle(&[]);
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w = d.open("one");
    let t = target(&w);

    t.set_space_ghost(&ws2.space());
    assert!(t.space() == ws2.space());
    assert!(t.workspace() == ws2);
    assert_eq!(d.algorithm().tiled_targets(), 0);
    assert_eq!(ws2.space().algorithm().tiled_targets(), 0);

    // assigning the ghost space for real hands it to the layout
    t.assign_to_space(&ws2.space(), None);
    assert_eq!(ws2.space().algorithm().tiled_targets(), 1);
    assert!(w.workspace.get() == ws2);
    assert!(w.monitor.lock() == ws2.monitor.get());
    assert_box(target_box(&w), bx(1940.0, 20.0, 1880.0, 1040.0));
}

#[test]
fn swapping_targets_of_two_spaces_swaps_their_spaces() {
    let d = dwindle(&[]);
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");
    let w2 = d.open("two");
    target(&w2).assign_to_space(&ws2.space(), None);
    assert_box(target_box(&w1), WORK_AREA);

    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), true);
    assert!(target(&w1).space() == ws2.space());
    assert!(target(&w2).space() == d.space());
    assert!(w1.workspace.get() == ws2);
    assert!(w2.workspace.get() == d.workspace);
    assert_box(target_box(&w1), bx(1940.0, 20.0, 1880.0, 1040.0));
    assert_box(target_box(&w2), WORK_AREA);
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(ws2.space().algorithm().tiled_targets(), 1);
}

#[test]
fn desired_geometry_of_wayland_clients() {
    let d = dwindle(&[]);
    let w0 = d.open("parent");
    let w = d.open("child");
    let wt = w.window_target();
    let b = backend_of(&w);

    // nothing asked for and no buffer: no desired geometry
    assert_eq!(wt.desired_geometry(), Err(GeometryFailure::NoDesired));

    // a size without a parent: no position (centered by the caller)
    b.geometry.set(bx(0.0, 0.0, 300.0, 200.0));
    assert_eq!(
        wt.desired_geometry(),
        Ok(GeometryRequested {
            size: v(300.0, 200.0),
            pos: None
        })
    );

    // with a parent: centered on the parent's goal box
    *b.parent.borrow_mut() = w0.downgrade();
    let parent = window_box(&w0);
    let expected = parent.pos() + parent.size() / 2.0 - v(150.0, 100.0);
    assert_eq!(wt.desired_geometry().unwrap().pos, Some(expected));
    *b.parent.borrow_mut() = Default::default();

    // the size respects the client's limits
    b.hints.set(hints(Some(v(400.0, 300.0)), None));
    assert_eq!(wt.desired_geometry().unwrap().size, v(400.0, 300.0));
    b.hints.set(hints(None, Some(v(250.0, 150.0))));
    assert_eq!(wt.desired_geometry().unwrap().size, v(250.0, 150.0));
    b.hints.set(hints(None, None));

    // without a monitor there is nothing to place it on
    let monitor = w.monitor.get();
    w.monitor.set(Default::default());
    assert_eq!(wt.desired_geometry(), Err(GeometryFailure::NoDesired));
    w.monitor.set(monitor);
}

#[test]
fn desired_geometry_of_x11_clients() {
    let d = dwindle(&[]);
    let (_m2, _ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w = d.open("x11");
    let wt = w.window_target();
    let b = backend_of(&w);
    b.kind.set(BackendType::X11);

    // a position the client asked for is kept
    b.geometry.set(bx(100.0, 100.0, 300.0, 200.0));
    assert_eq!(
        wt.desired_geometry(),
        Ok(GeometryRequested {
            size: v(300.0, 200.0),
            pos: Some(v(100.0, 100.0))
        })
    );

    // 0,0 is a request to be placed by the compositor
    b.geometry.set(bx(0.0, 0.0, 300.0, 200.0));
    assert_eq!(wt.desired_geometry().unwrap().pos, None);

    // a position on another monitor is moved onto the window's monitor
    b.geometry.set(bx(2000.0, 100.0, 300.0, 200.0));
    assert_eq!(wt.desired_geometry().unwrap().pos, Some(v(80.0, 100.0)));

    // a clamped size: the position first keeps the client's center, then the
    // branch for windows placing themselves takes the client's position as is
    b.hints.set(hints(None, Some(v(200.0, 100.0))));
    b.geometry.set(bx(100.0, 100.0, 300.0, 200.0));
    assert_eq!(
        wt.desired_geometry(),
        Ok(GeometryRequested {
            size: v(200.0, 100.0),
            pos: Some(v(100.0, 100.0))
        })
    );
    b.hints.set(hints(None, None));

    // override-redirect windows with a tiny box keep their position
    b.traits.borrow_mut().override_redirect = true;
    b.geometry.set(bx(50.0, 60.0, 1.0, 1.0));
    assert_eq!(
        wt.desired_geometry(),
        Ok(GeometryRequested {
            size: v(1.0, 1.0),
            pos: Some(v(50.0, 60.0))
        })
    );
    // at x 0 that box is invalid
    b.geometry.set(bx(0.0, 60.0, 1.0, 1.0));
    assert_eq!(wt.desired_geometry(), Err(GeometryFailure::InvalidDesired));
    b.traits.borrow_mut().override_redirect = false;
    // and a plain X11 window with it has no desired geometry
    assert_eq!(wt.desired_geometry(), Err(GeometryFailure::NoDesired));
}

#[test]
fn size_limits_prefer_rules_over_hints() {
    let d = dwindle(&[]);
    let w = d.open_with(|b| {
        b.hints
            .set(hints(Some(v(100.0, 80.0)), Some(v(900.0, 700.0))))
    });
    let t = target(&w);
    assert_eq!(t.min_size(), Some(v(100.0, 80.0)));
    assert_eq!(t.max_size(), Some(v(900.0, 700.0)));

    w.rule_applicator
        .min_size_override(OverridableVar::with_priority(
            v(200.0, 150.0),
            OverridePriority::WindowRule,
        ));
    w.rule_applicator
        .max_size_override(OverridableVar::with_priority(
            v(800.0, 600.0),
            OverridePriority::WindowRule,
        ));
    assert_eq!(t.min_size(), Some(v(200.0, 150.0)));
    assert_eq!(t.max_size(), Some(v(800.0, 600.0)));

    // nomaxsize drops the client's maximum, but not a rule's
    w.rule_applicator
        .no_max_size_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert_eq!(t.max_size(), Some(v(800.0, 600.0)));
    let w2 = d.open_with(|b| b.hints.set(hints(None, Some(v(900.0, 700.0)))));
    w2.rule_applicator
        .no_max_size_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert_eq!(target(&w2).max_size(), None);
}

#[test]
fn clamping_the_window_size_keeps_its_middle() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let wt = w.window_target();

    assert!(wt.clamp_window_size(Some(v(500.0, 400.0)), None));
    assert_box(target_box(&w), bx(50.0, 50.0, 500.0, 400.0));
    // already within the limits
    assert!(!wt.clamp_window_size(Some(v(500.0, 400.0)), None));

    assert!(wt.clamp_window_size(None, Some(v(300.0, 200.0))));
    assert_box(target_box(&w), bx(150.0, 150.0, 300.0, 200.0));

    // a fullscreen window ignores the maximum
    fullscreen_controller().set_fullscreen_mode_full(
        &w,
        Some(FullscreenMode::Fullscreen),
        None,
        None,
        FullscreenMutationContext::Normal,
    );
    assert!(fullscreen_controller().is_fullscreen(&w));
    assert!(!wt.clamp_window_size(None, Some(v(10.0, 10.0))));
}

#[test]
fn size_expressions_see_the_window_monitor_and_cursor() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let wt = w.window_target();
    let e = |x: &str, y: &str| ExpressionVec2 {
        x: x.to_string(),
        y: y.to_string(),
    };
    assert_eq!(
        wt.calculate_expression(&e("window_w*0.5", "monitor_h-window_y")),
        Some(v(200.0, 980.0))
    );
    assert_eq!(
        wt.calculate_expression(&e("monitor_w", "window_h+window_x")),
        Some(v(1920.0, 400.0))
    );
    // the cursor is at the origin of the monitor
    assert_eq!(
        wt.calculate_expression(&e("cursor_x+1", "cursor_y")),
        Some(v(1.0, 0.0))
    );
    // either half failing fails the pair
    assert_eq!(wt.calculate_expression(&e("nonsense(", "1")), None);
    assert_eq!(wt.calculate_expression(&e("1", "unknown_variable")), None);
}

#[test]
fn changing_the_floating_state_unpins_but_the_initial_state_does_not() {
    let d = dwindle(&[]);
    let w = d.open("one");
    let wt = w.window_target();

    wt.set_cant_lock_cursor(true);
    w.state.set(w.state.get() | WindowState::PINNED);
    wt.set_floating(true);
    assert!(wt.floating());
    assert!(!(w.state.get() & WindowState::PINNED).any());
    assert!(!wt.cant_lock_cursor());

    // no change: nothing happens
    w.state.set(w.state.get() | WindowState::PINNED);
    wt.set_floating(true);
    assert!((w.state.get() & WindowState::PINNED).any());

    wt.set_floating_initial(false);
    assert!(!wt.floating());
    assert!((w.state.get() & WindowState::PINNED).any());
    w.state.set(w.state.get() & !WindowState::PINNED);
}

#[test]
fn tiled_windows_get_inner_gaps_away_from_the_work_area_edges() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(window_box(&w1), bx(20.0, 20.0, 935.0, 1040.0));
    assert_box(window_box(&w2), bx(965.0, 20.0, 935.0, 1040.0));

    // a workspace rule's gaps_in wins over the option
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "1".to_string();
    rule.gaps_in = Some(CssGapData {
        top: 10,
        right: 10,
        bottom: 10,
        left: 10,
    });
    workspace_rule_mgr().pin().add(rule);
    d.space()
        .recalculate(hyperwm_compositor::layout::space::space::RecalculateReason::Unknown);
    assert_box(window_box(&w1), bx(20.0, 20.0, 930.0, 1040.0));
    assert_box(window_box(&w2), bx(970.0, 20.0, 930.0, 1040.0));
    workspace_rule_mgr().pin().clear();
}

#[test]
fn a_single_window_is_coerced_into_the_aspect_ratio() {
    let d = dwindle(&[(
        "layout:single_window_aspect_ratio",
        ConfigData::Vec2(Vec2 { x: 1.0, y: 1.0 }),
    )]);
    let w1 = d.open("one");
    // A 1:1 aspect ratio in the 1880x1040 work area: 840 px of padding, split on both sides
    assert_box(target_box(&w1), WORK_AREA);
    assert_box(window_box(&w1), bx(440.0, 20.0, 1040.0, 1040.0));

    // 16:9 is within the tolerance of the work area's ratio: no padding
    d.set(
        "layout:single_window_aspect_ratio",
        ConfigData::Vec2(Vec2 { x: 16.0, y: 9.0 }),
    );
    target(&w1).recalc();
    assert_box(window_box(&w1), WORK_AREA);

    // a second window ends it
    d.set(
        "layout:single_window_aspect_ratio",
        ConfigData::Vec2(Vec2 { x: 1.0, y: 1.0 }),
    );
    d.set("dwindle:force_split", ConfigData::Int(2));
    let w2 = d.open("two");
    assert_box(window_box(&w1), bx(20.0, 20.0, 935.0, 1040.0));
    assert_box(window_box(&w2), bx(965.0, 20.0, 935.0, 1040.0));
}

#[test]
fn size_limits_tiled_clamps_and_centers_in_the_tile() {
    let d = dwindle(&[("misc:size_limits_tiled", ConfigData::Bool(true))]);
    let w1 = d.open("one");
    w1.rule_applicator
        .max_size_override(OverridableVar::with_priority(
            v(800.0, 600.0),
            OverridePriority::WindowRule,
        ));
    target(&w1).recalc();
    assert_box(window_box(&w1), bx(560.0, 240.0, 800.0, 600.0));

    // a minimum larger than the tile is kept inside the work area
    w1.rule_applicator
        .max_size_override(OverridableVar::with_priority(
            v(3000.0, 3000.0),
            OverridePriority::WindowRule,
        ));
    w1.rule_applicator
        .min_size_override(OverridableVar::with_priority(
            v(2000.0, 500.0),
            OverridePriority::WindowRule,
        ));
    target(&w1).recalc();
    assert_box(window_box(&w1), bx(20.0, 20.0, 2000.0, 1040.0));
}

#[test]
fn floating_positions_configure_the_client_unless_told_not_to() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let b = backend_of(&w);
    let t = target(&w);
    assert_eq!(
        b.configures.borrow().last().copied(),
        Some((bx(100.0, 100.0, 400.0, 300.0), false))
    );

    let before = b.configures.borrow().len();
    t.set_position_global_box(
        bx(200.0, 200.0, 400.0, 300.0),
        TARGET_UPDATE_NO_CLIENT_CONFIGURE,
    );
    assert_eq!(b.configures.borrow().len(), before);
    assert_box(window_box(&w), bx(200.0, 200.0, 400.0, 300.0));

    w.window_target().send_window_size(true);
    assert_eq!(
        b.configures.borrow().last().copied(),
        Some((bx(200.0, 200.0, 400.0, 300.0), true))
    );
}

#[test]
fn an_unmapped_window_leaves_the_layout_when_positioned() {
    let d = dwindle(&[]);
    let w = d.window("org.example.Layout", "unmapped");
    // on the workspace already (move_to_workspace dereferences the old one)
    w.workspace.set(d.workspace.clone());
    // handed to the layout although it never mapped: the first position dwindle
    // gives it reaches the window target's position update, which removes the target again
    G_LAYOUT_MANAGER.pin().new_target(target(&w), d.space());
    assert!(!target(&w).space().valid());
    assert_eq!(d.algorithm().tiled_targets(), 0);
    assert!(d.space().targets().is_empty());
}

#[test]
fn a_group_target_forwards_to_its_windows() {
    let d = dwindle(&right_split());
    let a = d.open("a");
    let b = d.open("b");
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);

    let gt = a.layout_target();
    assert!(gt == b.layout_target());
    assert_eq!(gt.type_(), TargetType::Group);
    assert!(gt.window() == g.current());
    let group_target = dynamic_pointer_cast::<WindowGroupTarget, _>(&gt);
    assert!(group_target.get_group() == g);

    // its box is every window's box
    gt.set_position_global_box(bx(100.0, 100.0, 600.0, 400.0), TARGET_UPDATE_NONE);
    assert_box(a.window_target().position(), bx(100.0, 100.0, 600.0, 400.0));
    assert_box(b.window_target().position(), bx(100.0, 100.0, 600.0, 400.0));

    // floating the group floats every window
    G_LAYOUT_MANAGER.pin().change_floating_mode(gt.clone());
    assert!(gt.floating());
    assert!(a.window_target().floating() && b.window_target().floating());
    G_LAYOUT_MANAGER.pin().change_floating_mode(gt.clone());
    assert!(!gt.floating());
    assert!(!a.window_target().floating() && !b.window_target().floating());

    // the desired geometry and the limits are the current window's
    backend_of(&g.current())
        .geometry
        .set(bx(0.0, 0.0, 300.0, 200.0));
    assert_eq!(gt.desired_geometry().unwrap().size, v(300.0, 200.0));
    backend_of(&g.current())
        .hints
        .set(hints(Some(v(50.0, 40.0)), None));
    assert_eq!(gt.min_size(), Some(v(50.0, 40.0)));
    gt.damage_entire();
    gt.warp_position_size();
    g.destroy();
    let _ = Sp::<WindowGroupTarget>::null();
}
