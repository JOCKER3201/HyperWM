// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the default floating layout algorithm
// (src/layout/algorithm/floating/default): placing new
// floating targets (desired geometry, the default size, the remembered
// floating size, the static size, position and center rules of a first
// map, new_float_force_onscreen), moving targets between monitors and out of
// tiling, removing, resizing, moving, swapping, moving in a direction,
// recentering and float_force_onscreen. The expected values are worked out
// from the algorithm's formulas on the workspace's floating work area.
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.

mod desktop_state_support;

use std::cell::{Cell, RefCell};

use desktop_state_support::*;
use hyperwm_compositor::config::config_value::{ConfigData, flush_caches, set_populate_hook};
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window::WindowState;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::helpers::math::expression::parse_expression_vec2;
use hyperwm_compositor::layout::algorithm::floating::default::default_floating_algorithm::DefaultFloatingAlgorithm;
use hyperwm_compositor::layout::algorithm::floating_algorithm::IFloatingAlgorithm;
use hyperwm_compositor::layout::algorithm::mode_algorithm::IModeAlgorithm;
use hyperwm_compositor::layout::layout_manager::CORNER_NONE;
use hyperwm_compositor::layout::space::space::{RecalculateReason, Space};
use hyperwm_compositor::layout::target::target::{
    GeometryFailure, GeometryRequested, ITarget, TARGET_UPDATE_NONE, TargetBase, TargetType,
};
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Pinned, Sp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::upcast;

/// A layout target with no window: its desired geometry is set by the test.
struct TestTarget {
    base: TargetBase,
    desired: Cell<Result<GeometryRequested, GeometryFailure>>,
    floating: Cell<bool>,
    warped: Cell<u32>,
}

impl Object for TestTarget {}
hyperwm_utils::impl_castable!(TestTarget: dyn ITarget);

impl ITarget for TestTarget {
    fn target_base(&self) -> &TargetBase {
        &self.base
    }
    // not a window target: an invalid desired geometry would otherwise hide its (absent) window
    fn type_(&self) -> TargetType {
        TargetType::Group
    }
    fn window(&self) -> WindowSp {
        Sp::null()
    }
    fn floating(&self) -> bool {
        self.floating.get()
    }
    fn set_floating(&self, x: bool) {
        self.floating.set(x);
    }
    fn desired_geometry(&self) -> Result<GeometryRequested, GeometryFailure> {
        self.desired.get()
    }
    fn min_size(&self) -> Option<Vector2D> {
        None
    }
    fn max_size(&self) -> Option<Vector2D> {
        None
    }
    fn damage_entire(&self) {}
    fn warp_position_size(&self) {
        self.warped.set(self.warped.get() + 1);
    }
    fn on_update_space(&self) {}
}

fn test_target(desired: Result<GeometryRequested, GeometryFailure>) -> Sp<dyn ITarget> {
    let t = make_shared(TestTarget {
        base: TargetBase::default(),
        desired: Cell::new(desired),
        floating: Cell::new(true),
        warped: Cell::new(0),
    });
    let t = upcast!(t, dyn ITarget);
    t.target_base().self_.set(t.downgrade());
    t
}

fn desired(size: Vector2D, pos: Option<Vector2D>) -> Result<GeometryRequested, GeometryFailure> {
    Ok(GeometryRequested { size, pos })
}

struct Desk {
    _loop: LoopFixture,
    _options:
        std::collections::HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
    monitor: MonitorSp,
    workspace: WorkspaceSp,
    // windows created by a test live as long as the fixture
    windows: RefCell<Vec<WindowSp>>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.windows.borrow_mut().clear();
        window_state().clear();
        layer_state().clear();
        other_view_state().clear();
        hyperwm_compositor::state::workspace::state::state().clear();
        monitor_state().finish();
        hyperwm_compositor::state::monitor_state::reset_monitor_state();
        hyperwm_compositor::pointer::pointer_manager::mgr().reset();
        hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER.reset();
        hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER.reset();
        hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER.reset();
        hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER.reset();
        hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

fn desk_with(overrides: &[(&'static str, ConfigData)]) -> Desk {
    let options = serve_options(overrides);
    let lp = LoopFixture::new();
    install_managers();
    hyperwm_compositor::pointer::pointer_manager::mgr().set(
        hyperwm_utils::memory::make_unique_cyclic(
            hyperwm_compositor::pointer::pointer_manager::PointerManager::new,
        ),
    );
    window_state();
    layer_state();
    other_view_state();
    view_state();
    let monitor = test_monitor(
        "A-1",
        Vector2D::new(0.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
    );
    monitor_state().add(monitor.clone());
    monitor_state().sync_active_monitors();
    let workspace = RegularWorkspace::create(
        WorkspaceNumberedId::new(1),
        monitor.clone(),
        String::new(),
        true,
    );
    workspace.set_visible(true);
    monitor.active_workspace.set(workspace.clone());
    focus_state().raw_monitor_focus(monitor.clone());
    Desk {
        _loop: lp,
        _options: options,
        monitor,
        workspace,
        windows: RefCell::new(Vec::new()),
    }
}

fn desk() -> Desk {
    desk_with(&[])
}

impl Desk {
    fn space(&self) -> Sp<Space> {
        self.workspace.space()
    }

    fn algo(&self) -> Pinned<DefaultFloatingAlgorithm> {
        let floating = self.space().algorithm().floating_algo();
        dynamic_pointer_cast::<DefaultFloatingAlgorithm, _>(&floating).pin()
    }

    fn wa(&self) -> CBox {
        self.space().work_area(true)
    }

    /// A target placed in the floating algorithm at `b` through
    /// `set_target_geom`.
    fn placed(&self, b: CBox) -> Sp<dyn ITarget> {
        let t = test_target(Err(GeometryFailure::NoDesired));
        t.target_base().space.set(self.space());
        self.algo().set_target_geom(b, t.clone());
        t
    }
}

#[test]
fn the_workspace_matcher_gives_the_default_floating_algorithm() {
    let d = desk();
    let floating = d.space().algorithm().floating_algo();
    assert!(dynamic_pointer_cast::<DefaultFloatingAlgorithm, _>(&floating).valid());
    // the default fullscreen handler refers back to the algorithm
    let algo = d.algo();
    assert!(algo.mode_algorithm_base().parent.get().valid());
    assert!(
        algo.mode_algorithm_base()
            .default_fullscreen_handler
            .pin()
            .fullscreen_handler_base()
            .algorithm
            .get()
            .valid()
    );
    assert!(algo.get_fs_handler().valid());
}

#[test]
fn new_target_without_desired_geometry_is_centered_at_the_default_size() {
    let d = desk();
    let wa = d.wa();
    let t = test_target(Err(GeometryFailure::NoDesired));
    d.algo().new_target(t.clone());

    let expected = CBox::from_pos_size(
        wa.middle() - Vector2D::new(320.0, 200.0),
        Vector2D::new(640.0, 400.0),
    );
    assert_eq!(t.position(), *expected.clone().round());
    assert_eq!(d.algo().last_box_for(&t), Some(t.position()));
}

#[test]
fn new_target_with_an_invalid_desired_geometry_is_not_placed() {
    let d = desk();
    let t = test_target(Err(GeometryFailure::InvalidDesired));
    d.algo().new_target(t.clone());
    assert_eq!(t.position(), CBox::default());
    assert!(!d.algo().has_data_for(&t));
}

#[test]
fn new_target_with_a_desired_size_is_centered() {
    let d = desk();
    let wa = d.wa();
    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    d.algo().new_target(t.clone());
    let expected = CBox::from_pos_size(
        wa.middle() - Vector2D::new(150.0, 100.0),
        Vector2D::new(300.0, 200.0),
    );
    assert_eq!(t.position(), *expected.clone().round());
}

#[test]
fn new_target_with_a_desired_position_keeps_it_and_is_forced_on_screen() {
    let d = desk();
    let wa = d.wa();

    // inside: kept
    let t = test_target(desired(
        Vector2D::new(300.0, 200.0),
        Some(wa.pos() + Vector2D::new(100.0, 50.0)),
    ));
    d.algo().new_target(t.clone());
    assert_eq!(
        t.position(),
        CBox::from_pos_size(
            wa.pos() + Vector2D::new(100.0, 50.0),
            Vector2D::new(300.0, 200.0)
        )
    );

    // misc:new_float_force_onscreen 2 (default): fully inside the work area
    let t = test_target(desired(
        Vector2D::new(300.0, 200.0),
        Some(Vector2D::new(-500.0, 5000.0)),
    ));
    d.algo().new_target(t.clone());
    assert_eq!(
        t.position(),
        CBox::new(wa.x, wa.y + wa.h - 200.0, 300.0, 200.0)
    );
}

#[test]
fn new_float_force_onscreen_partial_and_off() {
    // 1: a box entirely off the work area puts its center on the nearest edge
    {
        let d = desk_with(&[("misc:new_float_force_onscreen", ConfigData::Int(1))]);
        let wa = d.wa();
        let t = test_target(desired(
            Vector2D::new(300.0, 200.0),
            Some(Vector2D::new(-5000.0, -5000.0)),
        ));
        d.algo().new_target(t.clone());
        assert_eq!(
            t.position(),
            CBox::new(wa.x - 150.0, wa.y - 100.0, 300.0, 200.0)
        );

        // past the far edges
        let t = test_target(desired(
            Vector2D::new(300.0, 200.0),
            Some(Vector2D::new(9000.0, 9000.0)),
        ));
        d.algo().new_target(t.clone());
        assert_eq!(
            t.position(),
            CBox::new(wa.x + wa.w - 150.0, wa.y + wa.h - 100.0, 300.0, 200.0)
        );

        // partially visible: unchanged
        let t = test_target(desired(
            Vector2D::new(300.0, 200.0),
            Some(wa.pos() - Vector2D::new(100.0, 100.0)),
        ));
        d.algo().new_target(t.clone());
        assert_eq!(
            t.position(),
            CBox::from_pos_size(
                wa.pos() - Vector2D::new(100.0, 100.0),
                Vector2D::new(300.0, 200.0)
            )
        );
    }

    // 0: anywhere
    let d = desk_with(&[("misc:new_float_force_onscreen", ConfigData::Int(0))]);
    let t = test_target(desired(
        Vector2D::new(300.0, 200.0),
        Some(Vector2D::new(-5000.0, -5000.0)),
    ));
    d.algo().new_target(t.clone());
    assert_eq!(t.position(), CBox::new(-5000.0, -5000.0, 300.0, 200.0));
}

#[test]
fn new_target_uses_the_remembered_floating_size() {
    let d = desk();
    let wa = d.wa();
    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    t.remember_floating_size(Vector2D::new(800.0, 600.0));
    d.algo().new_target(t.clone());
    let expected = CBox::from_pos_size(
        wa.middle() - Vector2D::new(400.0, 300.0),
        Vector2D::new(800.0, 600.0),
    );
    assert_eq!(t.position(), *expected.clone().round());

    // a remembered size of 5 or less is ignored
    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    t.remember_floating_size(Vector2D::new(5.0, 600.0));
    d.algo().new_target(t.clone());
    assert_eq!(t.position().size(), Vector2D::new(300.0, 200.0));
}

#[test]
fn first_map_static_rules_size_position_and_center() {
    let d = desk();
    let wa = d.wa();
    let mpos = d.monitor.logical_box().pos();

    let w = test_window("app.float", "Float", None);
    d.windows.borrow_mut().push(w.clone());
    w.state.set(w.state.get() | WindowState::FIRST_MAP);
    backend_of(&w)
        .geometry
        .set(CBox::new(0.0, 0.0, 300.0, 200.0));
    w.monitor.set(d.monitor.downgrade());
    w.window_target().set_floating_initial(true);
    w.window_target().target_base().space.set(d.space());
    w.rule_applicator.static_.borrow_mut().size = Some(parse_expression_vec2("500 300").unwrap());
    w.rule_applicator.static_.borrow_mut().position = Some(parse_expression_vec2("40 60").unwrap());

    let t = upcast!(w.window_target(), dyn ITarget);
    d.algo().new_target(t.clone());
    assert_eq!(
        t.position(),
        CBox::new(mpos.x + 40.0, mpos.y + 60.0, 500.0, 300.0)
    );
    // the size animation holds the computed size for expressions
    assert_eq!(
        w.geometric.size_animation().pin().value(),
        Vector2D::new(500.0, 300.0)
    );
    // a Wayland window is raised to the top of the window stack
    assert!(window_state().windows().last() == Some(&w));

    // center wins over position
    let w2 = test_window("app.center", "Center", None);
    d.windows.borrow_mut().push(w2.clone());
    w2.state.set(w2.state.get() | WindowState::FIRST_MAP);
    backend_of(&w2)
        .geometry
        .set(CBox::new(0.0, 0.0, 300.0, 200.0));
    w2.monitor.set(d.monitor.downgrade());
    w2.window_target().set_floating_initial(true);
    w2.window_target().target_base().space.set(d.space());
    w2.rule_applicator.static_.borrow_mut().size = Some(parse_expression_vec2("400 200").unwrap());
    w2.rule_applicator.static_.borrow_mut().position =
        Some(parse_expression_vec2("40 60").unwrap());
    w2.rule_applicator.static_.borrow_mut().center = Some(true);
    let t2 = upcast!(w2.window_target(), dyn ITarget);
    d.algo().new_target(t2.clone());
    let expected = CBox::from_pos_size(
        wa.middle() - Vector2D::new(200.0, 100.0),
        Vector2D::new(400.0, 200.0),
    );
    assert_eq!(t2.position(), *expected.clone().round());
}

#[test]
fn moved_target_out_of_tiling_is_put_around_its_center() {
    let d = desk();
    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    t.target_base().space.set(d.space());
    t.set_position_global_box(CBox::new(100.0, 100.0, 400.0, 300.0), TARGET_UPDATE_NONE);
    t.remember_floating_size(Vector2D::new(400.0, 300.0));
    t.set_was_tiling(true);

    d.algo().moved_target(t.clone(), None);
    // same size as before: grown by 10x10 so the toggle is visible, around the old center (300, 250)
    assert_eq!(t.position(), CBox::new(95.0, 95.0, 410.0, 310.0));
    assert!(d.algo().has_data_for(&t));

    // a different remembered size is used as is
    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    t.target_base().space.set(d.space());
    t.set_position_global_box(CBox::new(100.0, 100.0, 400.0, 300.0), TARGET_UPDATE_NONE);
    t.remember_floating_size(Vector2D::new(200.0, 100.0));
    t.set_was_tiling(true);
    d.algo().moved_target(t.clone(), None);
    assert_eq!(t.position(), CBox::new(200.0, 200.0, 200.0, 100.0));
}

#[test]
fn moved_target_without_a_floating_size_uses_the_desired_one() {
    let d = desk();
    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    t.target_base().space.set(d.space());
    t.set_position_global_box(CBox::new(100.0, 100.0, 50.0, 50.0), TARGET_UPDATE_NONE);
    d.algo().moved_target(t.clone(), None);
    // not from tiling, same monitor: the position stays
    assert_eq!(t.position(), CBox::new(100.0, 100.0, 300.0, 200.0));

    // no desired geometry either: the default size
    let t = test_target(Err(GeometryFailure::NoDesired));
    t.target_base().space.set(d.space());
    t.set_position_global_box(CBox::new(100.0, 100.0, 50.0, 50.0), TARGET_UPDATE_NONE);
    d.algo().moved_target(t.clone(), None);
    assert_eq!(t.position(), CBox::new(100.0, 100.0, 640.0, 400.0));
}

#[test]
fn moved_target_keeps_its_offset_from_the_old_monitor() {
    let _d = desk();
    let m2 = test_monitor(
        "B-1",
        Vector2D::new(1920.0, 0.0),
        Vector2D::new(1280.0, 720.0),
    );
    monitor_state().add(m2.clone());
    monitor_state().sync_active_monitors();
    let ws2 =
        RegularWorkspace::create(WorkspaceNumberedId::new(2), m2.clone(), String::new(), true);
    ws2.set_visible(true);
    m2.active_workspace.set(ws2.clone());

    let floating = ws2.space().algorithm().floating_algo();
    let algo2 = dynamic_pointer_cast::<DefaultFloatingAlgorithm, _>(&floating).pin();

    let t = test_target(desired(Vector2D::new(300.0, 200.0), None));
    t.target_base().space.set(ws2.space());
    t.set_position_global_box(CBox::new(100.0, 150.0, 300.0, 200.0), TARGET_UPDATE_NONE);
    t.remember_floating_size(Vector2D::new(300.0, 200.0));
    algo2.moved_target(t.clone(), None);
    // old position on A-1 (origin) moved by B-1's position
    assert_eq!(t.position(), CBox::new(2020.0, 150.0, 300.0, 200.0));
}

#[test]
fn pinned_window_intersecting_the_monitor_is_not_moved() {
    let d = desk();
    let w = test_window("app.pinned", "Pinned", None);
    d.windows.borrow_mut().push(w.clone());
    w.window_target().set_floating_initial(true);
    w.window_target().target_base().space.set(d.space());
    w.state.set(w.state.get() | WindowState::PINNED);
    let t = upcast!(w.window_target(), dyn ITarget);
    t.target_base().box_.borrow_mut().logical_box = CBox::new(100.0, 100.0, 300.0, 200.0);

    d.algo().moved_target(t.clone(), None);
    assert_eq!(t.position(), CBox::new(100.0, 100.0, 300.0, 200.0));
    assert_eq!(
        d.algo().last_box_for(&t),
        Some(CBox::new(100.0, 100.0, 300.0, 200.0))
    );
}

#[test]
fn remove_target_remembers_the_floating_size() {
    let d = desk();
    let t = d.placed(CBox::new(10.0, 20.0, 300.0, 200.0));
    assert!(d.algo().has_data_for(&t));
    d.algo().remove_target(t.clone());
    assert_eq!(t.last_floating_size(), Vector2D::new(300.0, 200.0));
    assert!(!d.algo().has_data_for(&t));
}

#[test]
fn resize_target_grows_around_the_center() {
    let d = desk();
    let t = d.placed(CBox::new(100.0, 100.0, 200.0, 200.0));
    d.algo()
        .resize_target(Vector2D::new(20.0, 10.0), t.clone(), CORNER_NONE);
    assert_eq!(t.position(), CBox::new(90.0, 95.0, 220.0, 210.0));
    assert_eq!(d.algo().last_box_for(&t), Some(t.position()));
}

#[test]
fn move_target_translates() {
    let d = desk();
    let t = d.placed(CBox::new(100.0, 100.0, 200.0, 200.0));
    IFloatingAlgorithm::move_target(&*d.algo(), Vector2D::new(-30.0, 45.0), t.clone());
    assert_eq!(t.position(), CBox::new(70.0, 145.0, 200.0, 200.0));
    assert_eq!(d.algo().last_box_for(&t), Some(t.position()));
}

#[test]
fn swap_targets_swaps_positions() {
    let d = desk();
    let a = d.placed(CBox::new(100.0, 100.0, 200.0, 200.0));
    let b = d.placed(CBox::new(500.0, 300.0, 300.0, 100.0));
    d.algo().swap_targets(a.clone(), b.clone());
    assert_eq!(a.position(), CBox::new(500.0, 300.0, 300.0, 100.0));
    assert_eq!(b.position(), CBox::new(100.0, 100.0, 200.0, 200.0));
}

#[test]
fn move_target_in_direction_snaps_to_the_work_area_edges() {
    let d = desk();
    let wa = d.wa();
    let t = d.placed(CBox::new(300.0, 300.0, 200.0, 100.0));

    d.algo()
        .move_target_in_direction(t.clone(), Direction::Left, false);
    assert_eq!(t.position(), CBox::new(wa.x, 300.0, 200.0, 100.0));
    d.algo()
        .move_target_in_direction(t.clone(), Direction::Down, false);
    assert_eq!(
        t.position(),
        CBox::new(wa.x, wa.y + wa.h - 100.0, 200.0, 100.0)
    );
    d.algo()
        .move_target_in_direction(t.clone(), Direction::Right, false);
    assert_eq!(
        t.position(),
        CBox::new(wa.x + wa.w - 200.0, wa.y + wa.h - 100.0, 200.0, 100.0)
    );
    d.algo()
        .move_target_in_direction(t.clone(), Direction::Up, false);
    assert_eq!(
        t.position(),
        CBox::new(wa.x + wa.w - 200.0, wa.y, 200.0, 100.0)
    );

    // an invalid direction logs and keeps the position
    d.algo()
        .move_target_in_direction(t.clone(), Direction::Default, false);
    assert_eq!(
        t.position(),
        CBox::new(wa.x + wa.w - 200.0, wa.y, 200.0, 100.0)
    );
}

#[test]
fn recenter_restores_the_last_box() {
    let d = desk();
    let t = d.placed(CBox::new(100.0, 100.0, 200.0, 200.0));
    t.set_position_global_box(CBox::new(900.0, 900.0, 50.0, 50.0), TARGET_UPDATE_NONE);
    d.algo().recenter(t.clone());
    assert_eq!(t.position(), CBox::new(100.0, 100.0, 200.0, 200.0));

    // unknown target: IFloatingAlgorithm::recenter centers the last floating size on the work area
    let wa = d.space().work_area(false);
    let u = test_target(Err(GeometryFailure::NoDesired));
    u.remember_floating_size(Vector2D::new(400.0, 200.0));
    d.algo().recenter(u.clone());
    let expected = CBox::from_pos_size(
        wa.middle() - Vector2D::new(200.0, 100.0),
        Vector2D::new(400.0, 200.0),
    );
    assert_eq!(u.position(), *expected.clone().round());

    // and does nothing without one
    let v = test_target(Err(GeometryFailure::NoDesired));
    d.algo().recenter(v.clone());
    assert_eq!(v.position(), CBox::default());
}

#[test]
fn float_force_onscreen_applies_to_moves() {
    {
        let d = desk_with(&[("misc:float_force_onscreen", ConfigData::Int(2))]);
        let wa = d.wa();
        let t = d.placed(CBox::new(-500.0, -500.0, 200.0, 100.0));
        assert_eq!(t.position(), CBox::new(wa.x, wa.y, 200.0, 100.0));
        IFloatingAlgorithm::move_target(&*d.algo(), Vector2D::new(9000.0, 0.0), t.clone());
        assert_eq!(
            t.position(),
            CBox::new(wa.x + wa.w - 200.0, wa.y, 200.0, 100.0)
        );
    }

    let d = desk_with(&[("misc:float_force_onscreen", ConfigData::Int(1))]);
    let wa = d.wa();
    let t = d.placed(CBox::new(-5000.0, 100.0, 200.0, 100.0));
    assert_eq!(t.position(), CBox::new(wa.x - 100.0, 100.0, 200.0, 100.0));
}

#[test]
fn recalculate_without_fullscreen_changes_nothing() {
    let d = desk();
    let t = d.placed(CBox::new(100.0, 100.0, 200.0, 200.0));
    d.algo().recalculate(RecalculateReason::Unknown);
    assert_eq!(t.position(), CBox::new(100.0, 100.0, 200.0, 200.0));
}
