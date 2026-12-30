// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the scrolling layout algorithm and its fullscreen handler
// (src/layout/algorithm/tiled/scrolling) on mapped windows of a scrolling
// workspace: columns and their targets, the camera following new windows,
// removing, moving in every direction, swapping, resizing columns and rows,
// recalculating, the layout messages, the tape (move, snap, focus), the
// focus listeners, the config reload, the vertical direction, and the
// layout-handled fullscreen and maximize. Expected values are worked out from
// the algorithm's formulas.
//
// The monitor is 1920x1080 at the origin: the workspace's work area is
// (20, 20, 1880, 1040) (general:gaps_out 20), general:gaps_in is 5, a new
// column is 0.5 of the 1880 usable width (scrolling:column_width) and the
// tape fits a focused column into view (scrolling:focus_fit_method 1).
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.

mod desktop_state_support;
mod surface_support;

use std::cell::RefCell;

use desktop_state_support::*;
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::config_errors::{ConfigErrorCode, ConfigErrorLevel};
use hyperwm_compositor::debug::log::logger::{levels, logger};
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::state::focus_state::{
    FOCUS_REASON_DISPATCH_FOCUSWINDOW, FOCUS_REASON_FFM, focus_state,
};
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::types::geometric::IGeometric;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::layout::algorithm::mode_algorithm::IModeAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled::scrolling::scroll_tape_controller::ScrollDirection;
use hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::{
    ColumnData, ScrollingAlgorithm, ScrollingTargetData,
};
use hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_fullscreen_handler::ScrollingFullscreenHandler;
use hyperwm_compositor::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use hyperwm_compositor::layout::layout_manager::{CORNER_BOTTOMRIGHT, CORNER_NONE, CORNER_TOPLEFT};
use hyperwm_compositor::layout::space::space::{RecalculateReason, Space};
use hyperwm_compositor::layout::supplementary::workspace_algo_matcher::algo_matcher;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::managers::fullscreen::handler::fullscreen_handler::{
    FULLSCREEN_HANDLER_SCROLLING, FullscreenRequest, FullscreenRequestResult, IFullscreenHandler,
};
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Pinned, Sp, dynamic_pointer_cast};
use surface_support::{Env, create_surface};

const WORK: CBox = CBox::new(20.0, 20.0, 1880.0, 1040.0);

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

fn box_near(a: CBox, b: CBox) -> bool {
    near(a.x, b.x) && near(a.y, b.y) && near(a.w, b.w) && near(a.h, b.h)
}

macro_rules! assert_box {
    ($a:expr, $b:expr) => {{
        let (a, b) = ($a, $b);
        assert!(box_near(a, b), "{a:?} != {b:?}");
    }};
}

struct Desk {
    env: Env,
    client: surface_support::Client,
    compositor: Sp<hyperwm_test_client::client::wayland::CcWlCompositor>,
    _loop: LoopFixture,
    options: std::collections::HashMap<String, ConfigSlotRef>,
    monitor: MonitorSp,
    workspace: WorkspaceSp,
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
    desk_at(overrides, Vector2D::new(0.0, 0.0))
}

/// A desk whose monitor is at `pos` (the test pointer stays at the origin,
/// so the position puts the origin where a test needs the pointer).
fn desk_at(overrides: &[(&'static str, ConfigData)], pos: Vector2D) -> Desk {
    let env = Env::new();
    let mut all: Vec<(&'static str, ConfigData)> = vec![(
        "general:layout",
        ConfigData::String("scrolling".to_string()),
    )];
    all.extend_from_slice(overrides);
    let options = serve_options(&all);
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
    let monitor = test_monitor("A-1", pos, Vector2D::new(1920.0, 1080.0));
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
    let client = env.connect();
    let compositor = client.compositor();
    Desk {
        env,
        client,
        compositor,
        _loop: lp,
        options,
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

    fn algo(&self) -> Pinned<ScrollingAlgorithm> {
        let tiled = self.space().algorithm().tiled_algo();
        dynamic_pointer_cast::<ScrollingAlgorithm, _>(&tiled).pin()
    }

    fn handler(&self) -> Pinned<ScrollingFullscreenHandler> {
        self.algo().scrolling_fullscreen_handler().pin()
    }

    /// An unmapped window with a real surface of the test client.
    fn window(&self, app_id: &str) -> WindowSp {
        let (surface, server) = create_surface(&self.env, &self.client, &self.compositor);
        // the client's surface lives as long as the client
        std::mem::forget(surface);
        let w = test_window_on(app_id, app_id, None, server);
        self.windows.borrow_mut().push(w.clone());
        w
    }

    /// A mapped tiled window (mapping focuses it).
    fn mapped(&self, app_id: &str) -> WindowSp {
        let w = self.window(app_id);
        map(&w);
        w
    }

    fn offset(&self) -> f64 {
        self.algo().scrolling_data().controller.get_offset()
    }

    fn columns(&self) -> Vec<Sp<ColumnData>> {
        self.algo().scrolling_data().columns.snapshot()
    }

    fn data(&self, w: &WindowSp) -> Sp<ScrollingTargetData> {
        self.algo().data_for(&w.layout_target(), false)
    }

    fn layout_box(&self, w: &WindowSp) -> CBox {
        self.data(w).layout_box.get()
    }

    fn width(&self, w: &WindowSp) -> f32 {
        self.data(w).column.get().pin().get_column_width()
    }

    fn focus(&self, w: &WindowSp, reason: u32) {
        focus_state().full_window_focus(w.clone(), reason, Sp::null(), false);
    }

    fn set_option(&self, name: &str, data: ConfigData) {
        self.options
            .get(name)
            .expect("served option")
            .set_data(data);
    }
}

fn target(w: &WindowSp) -> Sp<dyn ITarget> {
    w.layout_target()
}

// registration and the single column

#[test]
fn the_matcher_registers_scrolling() {
    let d = desk();
    let tiled = d.space().algorithm().tiled_algo();
    assert!(dynamic_pointer_cast::<ScrollingAlgorithm, _>(&tiled).valid());
    assert_eq!(
        algo_matcher().get_name_for_tiled_algo(std::any::TypeId::of::<ScrollingAlgorithm>()),
        "scrolling"
    );
    let algo = d.algo();
    assert!(algo.mode_algorithm_base().parent.get().valid());
    let fs = algo.get_fs_handler();
    assert_eq!(
        fs.pin().get_fullscreen_handler_name(),
        FULLSCREEN_HANDLER_SCROLLING
    );
    assert!(fs.pin().fullscreen_handler_base().algorithm.get().valid());
    // the default handler still exists and refers back too
    assert!(
        algo.mode_algorithm_base()
            .default_fullscreen_handler
            .pin()
            .fullscreen_handler_base()
            .algorithm
            .get()
            .valid()
    );
    assert_eq!(algo.predict_size_for_new_target(), None);
    assert_eq!(algo.configured_widths(), vec![0.333, 0.5, 0.667, 1.0]);
    assert_eq!(algo.usable_area(), WORK);
    assert!(d.workspace.monitor.get() == d.monitor.downgrade());
    assert_eq!(algo.primary_viewport_size(), 1880.0);
}

#[test]
fn creating_a_scrolling_algorithm_logs_no_crit() {
    // The scrolling fullscreen handler only logs CRIT when the owning
    // algorithm it is handed is null, which `this` never is.
    let _d = desk();
    let l = logger();
    // the logger only logs with an output: a file under the target directory
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("scrolling_algorithm");
    std::fs::create_dir_all(&dir).unwrap();
    l.utils_logger()
        .set_output_file(
            dir.join("creating_a_scrolling_algorithm_logs_no_crit.log")
                .to_str()
                .unwrap(),
        )
        .unwrap();
    l.utils_logger().set_enable_rolling(true);
    l.utils_logger().set_enable_stdout(false);
    l.utils_logger().set_enable_color(false);
    l.utils_logger().set_time(false);
    const MARKER: &str = "creating_a_scrolling_algorithm_logs_no_crit: start";
    l.log(levels::Debug, MARKER);

    let algo = ScrollingAlgorithm::create();

    let rolling = l.rolling();
    let after = &rolling[rolling
        .rfind(MARKER)
        .expect("the marker is in the rolling log")
        + MARKER.len()..];
    assert!(
        !after.contains("CRIT"),
        "unexpected CRIT after creating the algorithm: {after}"
    );
    assert!(!after.contains("ScrollingFullscreenHandler failed during construction"));
    // the handler still refers back to the algorithm that owns it
    let handler = algo.scrolling_fullscreen_handler().pin();
    assert!(handler.fullscreen_handler_base().algorithm.get().valid());

    // a genuinely missing owning algorithm still logs the CRIT
    const MARKER_NULL: &str = "creating_a_scrolling_algorithm_logs_no_crit: null";
    l.log(levels::Debug, MARKER_NULL);
    let orphan = ScrollingFullscreenHandler::new(hyperwm_utils::memory::Wp::null());
    let rolling = l.rolling();
    let after = &rolling[rolling
        .rfind(MARKER_NULL)
        .expect("the marker is in the rolling log")
        + MARKER_NULL.len()..];
    assert!(after.contains(
        "CRIT ]: [hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_fullscreen_handler] \
         ScrollingFullscreenHandler failed during construction: Owning layout algorithm does not exist!"
    ));
    drop(orphan);
}

#[test]
fn one_window_fills_the_work_area() {
    let d = desk();
    let a = d.mapped("app.a");
    assert_eq!(d.columns().len(), 1);
    // scrolling:fullscreen_on_one_column: one column spans the usable width
    assert_box!(d.layout_box(&a), WORK);
    let tb = target(&a).target_base().box_.get();
    assert_box!(tb.logical_box, WORK);
    // gaps_in on the sides of the primary axis only (one target: no top or bottom gap)
    assert_box!(tb.visual_box, CBox::new(25.0, 20.0, 1870.0, 1040.0));
    assert_eq!(d.width(&a), 0.5);
    assert_eq!(d.offset(), 0.0);
}

#[test]
fn one_column_is_centered_without_fullscreen_on_one_column() {
    let d = desk_with(&[(
        "scrolling:fullscreen_on_one_column",
        ConfigData::Bool(false),
    )]);
    let a = d.mapped("app.a");
    // 940 wide, centered: offset round((940 - 1880) / 2)
    assert_eq!(d.offset(), -470.0);
    assert_box!(d.layout_box(&a), CBox::new(490.0, 20.0, 940.0, 1040.0));
}

#[test]
fn new_windows_open_right_of_the_focused_one() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    assert_eq!(d.columns().len(), 2);
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 940.0, 1040.0));
    assert_box!(d.layout_box(&b), CBox::new(960.0, 20.0, 940.0, 1040.0));
    assert_eq!(d.offset(), 0.0);

    // the third column does not fit: the camera fits it (lo = 1880 - 1880 + 940)
    let c = d.mapped("app.c");
    assert_eq!(d.offset(), 940.0);
    assert_box!(d.layout_box(&a), CBox::new(-920.0, 20.0, 940.0, 1040.0));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 20.0, 940.0, 1040.0));
    assert_box!(d.layout_box(&c), CBox::new(960.0, 20.0, 940.0, 1040.0));

    // a new window next to a focused middle column goes right of it
    d.focus(&a, FOCUS_REASON_FFM);
    let e = d.mapped("app.e");
    let cols = d.columns();
    assert_eq!(cols.len(), 4);
    assert!(cols[1].has(&target(&e)));
    assert!(cols[0].has(&target(&a)));
}

#[test]
fn the_static_scrolling_width_rule_sizes_the_new_column() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.window("app.b");
    b.rule_applicator.static_.borrow_mut().scrolling_width = Some(0.25);
    d.algo().new_target(target(&b));
    let cols = d.columns();
    assert_eq!(cols.len(), 2);
    assert!(cols[1].has(&target(&b)));
    assert_eq!(cols[1].get_column_width(), 0.25);
    assert_eq!(d.width(&a), 0.5);
}

#[test]
fn removing_the_last_column_moves_the_view_back() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");
    assert_eq!(d.offset(), 940.0);

    d.space().remove(target(&c));
    assert_eq!(d.columns().len(), 2);
    assert_eq!(d.offset(), 0.0);
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 940.0, 1040.0));
    assert_box!(d.layout_box(&b), CBox::new(960.0, 20.0, 940.0, 1040.0));
    assert!(!d.data(&c).valid());

    // removing an unknown target does nothing
    d.algo().remove_target(target(&c));
    assert_eq!(d.columns().len(), 2);
}

#[test]
fn removing_a_target_renormalizes_its_column() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    let col = d.data(&a).column.get().lock();
    assert_eq!(col.target_datas.len(), 2);
    assert_eq!(col.get_target_size(0), 0.5);
    d.space().remove(target(&b));
    assert_eq!(col.target_datas.len(), 1);
    assert_eq!(col.get_target_size(0), 1.0);
    assert_box!(d.layout_box(&a), WORK);
}

// moving, swapping, candidates

#[test]
fn move_in_direction_between_and_within_columns() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");

    // left: into A's column, below A (the mouse is at the origin, above every target)
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    assert_eq!(d.columns().len(), 1);
    let col = d.columns()[0].clone();
    assert!(col.target_datas.at(0).target.get() == target(&a));
    assert!(col.target_datas.at(1).target.get() == target(&b));
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 1880.0, 520.0));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 540.0, 1880.0, 520.0));
    assert_box!(
        target(&a).target_base().box_.get().visual_box,
        CBox::new(25.0, 20.0, 1870.0, 515.0)
    );
    assert_box!(
        target(&b).target_base().box_.get().visual_box,
        CBox::new(25.0, 545.0, 1870.0, 515.0)
    );
    assert!(focus_state().window() == b);

    // up: swapped within the column
    d.algo()
        .move_target_in_direction(target(&b), Direction::Up, false);
    assert!(col.target_datas.at(0).target.get() == target(&b));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 20.0, 1880.0, 520.0));
    // down: back
    d.algo()
        .move_target_in_direction(target(&b), Direction::Down, false);
    assert!(col.target_datas.at(1).target.get() == target(&b));

    // right with no next column: a new column at the end
    d.algo()
        .move_target_in_direction(target(&b), Direction::Right, false);
    assert_eq!(d.columns().len(), 2);
    assert!(d.columns()[1].has(&target(&b)));
    assert_box!(d.layout_box(&b), CBox::new(960.0, 20.0, 940.0, 1040.0));

    // right again, alone in the last column: no monitor there, nothing moves
    d.algo()
        .move_target_in_direction(target(&b), Direction::Right, false);
    assert_eq!(d.columns().len(), 2);
    assert!(d.columns()[1].has(&target(&b)));

    // left with A alone in the first column: B joins it; A moving left alone at the origin stays
    d.algo()
        .move_target_in_direction(target(&a), Direction::Left, false);
    assert_eq!(d.columns().len(), 2);
    assert!(d.columns()[0].has(&target(&a)));
}

#[test]
fn move_left_from_the_first_column_with_company_makes_a_new_first_column() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    assert_eq!(d.columns().len(), 1);
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    let cols = d.columns();
    assert_eq!(cols.len(), 2);
    assert!(cols[0].has(&target(&b)));
    assert!(cols[1].has(&target(&a)));
}

#[test]
fn move_target_to_the_monitor_in_the_direction() {
    let d = desk();
    let m2 = test_monitor(
        "B-1",
        Vector2D::new(1920.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
    );
    monitor_state().add(m2.clone());
    monitor_state().sync_active_monitors();
    let ws2 =
        RegularWorkspace::create(WorkspaceNumberedId::new(2), m2.clone(), String::new(), true);
    ws2.set_visible(true);
    m2.active_workspace.set(ws2.clone());

    let a = d.mapped("app.a");
    d.algo()
        .move_target_in_direction(target(&a), Direction::Right, false);
    assert!(target(&a).space() == ws2.space());
    assert!(a.workspace.get() == ws2);
    assert!(!d.data(&a).valid());
    assert_eq!(d.columns().len(), 0);
}

#[test]
fn monitor_fallback_off_keeps_the_target() {
    let d = desk_with(&[(
        "binds:window_direction_monitor_fallback",
        ConfigData::Bool(false),
    )]);
    let m2 = test_monitor(
        "B-1",
        Vector2D::new(1920.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
    );
    monitor_state().add(m2.clone());
    monitor_state().sync_active_monitors();
    let ws2 =
        RegularWorkspace::create(WorkspaceNumberedId::new(2), m2.clone(), String::new(), true);
    m2.active_workspace.set(ws2.clone());
    let a = d.mapped("app.a");
    d.algo()
        .move_target_in_direction(target(&a), Direction::Right, false);
    assert!(target(&a).space() == d.space());
}

#[test]
fn swap_targets_swaps_their_places() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    d.algo().swap_targets(target(&a), target(&b));
    assert!(d.columns()[0].has(&target(&b)));
    assert!(d.columns()[1].has(&target(&a)));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 20.0, 940.0, 1040.0));
    assert_box!(d.layout_box(&a), CBox::new(960.0, 20.0, 940.0, 1040.0));
}

#[test]
fn next_candidate_is_the_closest_mapped_target() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    assert!(d.algo().get_next_candidate(target(&b)) == target(&b));
    d.space().remove(target(&b));
    assert!(d.algo().get_next_candidate(target(&b)) == target(&a));
    d.space().remove(target(&a));
    assert!(d.algo().get_next_candidate(target(&a)).is_null());
}

// resizing

#[test]
fn resize_columns_from_either_edge() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");

    // right edge of B is at the viewport's edge: clamped, no change
    d.algo()
        .resize_target(Vector2D::new(100.0, 0.0), target(&b), CORNER_BOTTOMRIGHT);
    assert_eq!(d.width(&b), 0.5);

    // right edge of A: grows by 100 / 1880
    d.algo()
        .resize_target(Vector2D::new(100.0, 0.0), target(&a), CORNER_BOTTOMRIGHT);
    assert!(near(
        f64::from(d.width(&a)),
        f64::from(0.5_f32 + (100.0_f64 / 1880.0) as f32)
    ));
    assert_eq!(d.offset(), 0.0);

    // left edge of B dragged left by 100: B grows and the offset keeps its right edge in place
    d.algo()
        .resize_target(Vector2D::new(-100.0, 0.0), target(&b), CORNER_TOPLEFT);
    assert!(near(
        f64::from(d.width(&b)),
        f64::from(0.5_f32 + (100.0_f64 / 1880.0) as f32)
    ));
    assert!(near(
        d.offset(),
        f64::from((100.0_f64 / 1880.0) as f32) * 1880.0
    ));

    // B's right edge now lies past the viewport (A grew): the clamp pulls it back in,
    // (1880 - (start - offset + size)) / 1880
    let wb = d.width(&b);
    let start = 1880.0 * f64::from(d.width(&a));
    let end_on_screen = start - d.offset() + 1880.0 * f64::from(wb);
    d.algo()
        .resize_target(Vector2D::new(10.0, 0.0), target(&b), CORNER_BOTTOMRIGHT);
    assert!(near(
        f64::from(d.width(&b)),
        f64::from(wb + ((1880.0 - end_on_screen) / 1880.0) as f32)
    ));
}

#[test]
fn resize_rows_within_a_column() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    let col = d.data(&a).column.get().lock();

    // no corner on the top target: its bottom edge, +104 / 1040
    d.algo()
        .resize_target(Vector2D::new(0.0, 104.0), target(&a), CORNER_NONE);
    assert!(near(f64::from(col.get_target_size(0)), 0.6));
    assert!(near(f64::from(col.get_target_size(1)), 0.4));
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 1880.0, 624.0));

    // no corner on the bottom target: its top edge with the delta inverted
    d.algo()
        .resize_target(Vector2D::new(0.0, 104.0), target(&b), CORNER_NONE);
    assert!(near(f64::from(col.get_target_size(0)), 0.5));
    assert!(near(f64::from(col.get_target_size(1)), 0.5));

    // never below the minimum row height of 0.1
    d.algo()
        .resize_target(Vector2D::new(0.0, 2000.0), target(&a), CORNER_NONE);
    assert!(near(f64::from(col.get_target_size(1)), 0.1));
    assert!(near(f64::from(col.get_target_size(0)), 0.9));
}

// recalculation and focus

#[test]
fn hard_recalculations_bring_the_focused_column_into_view() {
    let d = desk_with(&[("scrolling:follow_focus", ConfigData::Int(0))]);
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    assert_eq!(d.offset(), 940.0);

    // not a hard focus reason with follow_focus 0: the listener leaves the view alone
    d.focus(&a, FOCUS_REASON_FFM);
    assert!(focus_state().window() == a);
    assert_eq!(d.offset(), 940.0);

    d.algo().recalculate(RecalculateReason::WorkspaceChange);
    assert_eq!(d.offset(), 940.0);

    d.algo().recalculate(RecalculateReason::Unknown);
    assert_eq!(d.offset(), 0.0);
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 940.0, 1040.0));
}

#[test]
fn focusing_a_window_moves_the_tape() {
    let d = desk();
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    assert_eq!(d.offset(), 940.0);

    d.focus(&a, FOCUS_REASON_DISPATCH_FOCUSWINDOW);
    assert_eq!(d.offset(), 0.0);
}

#[test]
fn soft_focus_requires_a_visible_part() {
    let d = desk();
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    // A is entirely off the monitor: less than follow_min_visible of it shows
    d.focus(&a, FOCUS_REASON_FFM);
    assert_eq!(d.offset(), 940.0);
}

// the tape

#[test]
fn tape_moves_snaps_and_focuses_columns() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    assert_eq!(d.offset(), 940.0);

    d.algo().move_tape(100.0);
    assert_eq!(d.offset(), 840.0);
    d.algo().move_tape(0.0);
    assert_eq!(d.offset(), 840.0);
    d.algo().move_tape_normalized(0.1);
    assert!(near(d.offset(), 840.0 - 188.0));
    assert!(near(
        d.algo().normalized_tape_offset(),
        (840.0 - 188.0) / 1880.0
    ));

    // fit method: the middle column's center offset (470) is closest to 652
    d.algo().snap_to_grid();
    assert!(near(d.offset(), 470.0));
    let snapped = d.algo().snap_to_projected_offset(470.0 / 1880.0);
    assert!(snapped.has(&target(&b)));

    assert!(d.algo().get_column_at_viewport_center().has(&target(&b)));

    d.algo().focus_column(&d.columns()[0]);
    assert!(focus_state().window() == a);
    assert!(d.algo().current_column().has(&target(&a)));
    assert!(d.columns()[0].last_focused_target.get().lock() == d.data(&a));

    // an empty column (or none) clears the focus
    d.algo().focus_column(&Sp::null());
    assert!(focus_state().window().is_null());
    assert!(d.algo().current_column().is_null());
}

#[test]
fn inhibited_scrolling_keeps_the_viewport() {
    let d = desk();
    let _a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    d.algo().inhibit_scroll();
    d.algo().move_tape(300.0);
    assert_eq!(d.offset(), 940.0);
    d.algo().uninhibit_scroll();
    d.algo().move_tape(300.0);
    assert_eq!(d.offset(), 640.0);
}

#[test]
fn config_reload_reads_widths_and_direction() {
    let d = desk();
    d.set_option(
        "scrolling:explicit_column_widths",
        ConfigData::String("0.2, 0.4, bogus, 7".to_string()),
    );
    d.set_option(
        "scrolling:direction",
        ConfigData::String("down".to_string()),
    );
    bus().events.config.reloaded.emit(());
    // clamped to [0.05, 1]; unparsable entries are skipped
    assert_eq!(d.algo().configured_widths(), vec![0.2, 0.4, 1.0]);
    assert_eq!(
        d.algo().scrolling_data().controller.get_direction(),
        ScrollDirection::Down
    );

    d.set_option(
        "scrolling:explicit_column_widths",
        ConfigData::String("nothing".to_string()),
    );
    bus().events.config.reloaded.emit(());
    assert_eq!(d.algo().configured_widths(), vec![0.333, 0.5, 0.667, 1.0]);
}

#[test]
fn vertical_direction_stacks_columns_downwards() {
    let d = desk_with(&[(
        "scrolling:direction",
        ConfigData::String("down".to_string()),
    )]);
    let a = d.mapped("app.a");
    assert_box!(d.layout_box(&a), WORK);
    let b = d.mapped("app.b");
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 1880.0, 520.0));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 540.0, 1880.0, 520.0));
    // gaps on the primary (vertical) axis
    assert_box!(
        target(&a).target_base().box_.get().visual_box,
        CBox::new(20.0, 25.0, 1880.0, 510.0)
    );
    assert_eq!(d.algo().primary_viewport_size(), 1040.0);

    // left/right move within a strip when the tape scrolls down: B joins A's strip
    d.algo()
        .move_target_in_direction(target(&b), Direction::Up, false);
    assert_eq!(d.columns().len(), 1);
}

#[test]
fn up_direction_flips_the_tape() {
    let d = desk_with(&[("scrolling:direction", ConfigData::String("up".to_string()))]);
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    // flipped: the first strip is at the bottom
    assert_box!(d.layout_box(&a), CBox::new(20.0, 540.0, 1880.0, 520.0));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 20.0, 1880.0, 520.0));
}

// layout messages

fn msg(d: &Desk, s: &str) -> Result<(), (String, ConfigErrorLevel, ConfigErrorCode)> {
    d.algo()
        .layout_msg(s)
        .map_err(|e| (e.message.clone(), e.level, e.code))
}

#[test]
fn layout_messages_need_a_focused_window() {
    let d = desk();
    assert_eq!(
        msg(&d, "move +col"),
        Err((
            "no window".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(msg(&d, "colresize +0.1"), Ok(()));
    assert_eq!(
        msg(&d, "fit all"),
        Err((
            "no focused window".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(
        msg(&d, "focus l"),
        Err((
            "no window to focus".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(
        msg(&d, "promote"),
        Err((
            "no window focused".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(
        msg(&d, "swapcol l"),
        Err((
            "no window".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(
        msg(&d, "swapcol"),
        Err((
            "not enough args".to_string(),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument
        ))
    );
    assert_eq!(
        msg(&d, "center"),
        Err((
            "no window".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(
        msg(&d, "fit_into_view"),
        Err((
            "no focused window".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NoTarget
        ))
    );
    assert_eq!(
        msg(&d, "bogus"),
        Err((
            "no such layoutmsg for scrolling".to_string(),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument
        ))
    );
    assert_eq!(
        msg(&d, "move nonsense"),
        Err((
            "failed to parse offset".to_string(),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument
        ))
    );
    assert_eq!(
        msg(&d, "inhibit_scroll 1 2"),
        Err((
            "too many args".to_string(),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument
        ))
    );
}

#[test]
fn layout_message_move_columns_and_offsets() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");

    // -col: focus the previous column (back target) and fit it
    assert_eq!(msg(&d, "move -col"), Ok(()));
    assert!(focus_state().window() == b);
    assert_eq!(d.offset(), 940.0);
    assert_eq!(msg(&d, "move -col"), Ok(()));
    assert!(focus_state().window() == a);
    assert_eq!(d.offset(), 0.0);
    // nothing before the first column
    assert_eq!(msg(&d, "move -col"), Ok(()));
    assert!(focus_state().window() == a);

    // +col: the next column's first target
    assert_eq!(msg(&d, "move +col"), Ok(()));
    assert!(focus_state().window() == b);
    assert_eq!(msg(&d, "move col"), Ok(()));
    assert!(focus_state().window() == c);
    assert_eq!(d.offset(), 940.0);
    // past the last column: the offset goes to the tape's end and the focus is cleared
    assert_eq!(msg(&d, "move +col"), Ok(()));
    assert!(focus_state().window().is_null());

    // relative offsets move the tape and focus the column at the center
    let _ = msg(&d, "move -col");
    assert!(focus_state().window() == c);
    d.algo().scrolling_data().controller.set_offset(940.0);
    assert_eq!(msg(&d, "move 470"), Ok(()));
    assert!(near(d.offset(), 470.0));
    assert!(focus_state().window() == b);
}

#[test]
fn layout_message_colresize() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");

    assert_eq!(msg(&d, "colresize +0.1"), Ok(()));
    assert!(near(f64::from(d.width(&b)), 0.6));
    // fit: lo = 940 - 1880 + 1128
    assert!(near(d.offset(), 188.0));

    assert_eq!(msg(&d, "colresize 0.3"), Ok(()));
    assert!(near(f64::from(d.width(&b)), 0.3));
    // clamped to [0.05, 1]
    assert_eq!(msg(&d, "colresize 7"), Ok(()));
    assert_eq!(d.width(&b), 1.0);
    assert_eq!(msg(&d, "colresize -2"), Ok(()));
    assert_eq!(d.width(&b), 0.05);
    // unparsable: nothing
    assert_eq!(msg(&d, "colresize wide"), Ok(()));
    assert_eq!(d.width(&b), 0.05);

    // +conf / -conf walk explicit_column_widths, wrapping around
    assert_eq!(msg(&d, "colresize 0.5"), Ok(()));
    assert_eq!(msg(&d, "colresize +conf"), Ok(()));
    assert_eq!(d.width(&b), 0.667);
    assert_eq!(msg(&d, "colresize +conf"), Ok(()));
    assert_eq!(d.width(&b), 1.0);
    assert_eq!(msg(&d, "colresize +conf"), Ok(()));
    assert_eq!(d.width(&b), 0.333);
    assert_eq!(msg(&d, "colresize -conf"), Ok(()));
    assert_eq!(d.width(&b), 1.0);
    assert_eq!(msg(&d, "colresize -conf"), Ok(()));
    assert_eq!(d.width(&b), 0.667);

    // all columns at once (not clamped)
    assert_eq!(msg(&d, "colresize all 0.25"), Ok(()));
    assert_eq!(d.width(&a), 0.25);
    assert_eq!(d.width(&b), 0.25);
}

#[test]
fn layout_message_fit() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");

    assert_eq!(msg(&d, "fit all"), Ok(()));
    for w in [&a, &b, &c] {
        assert!(near(f64::from(d.width(w)), 1.0 / 3.0));
    }
    assert_eq!(d.offset(), 0.0);
    assert!(near(d.layout_box(&c).x, 20.0 + 2.0 * 1880.0 / 3.0));

    // active: the focused column (C) is 1.0 and the offset skips the columns before it
    assert_eq!(msg(&d, "fit active"), Ok(()));
    assert_eq!(d.width(&c), 1.0);
    assert!(near(d.offset(), 2.0 * 1880.0 * f64::from(1.0_f32 / 3.0)));

    // toend from B: B and C share the screen; the offset skips A
    d.focus(&b, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "fit toend"), Ok(()));
    assert_eq!(d.width(&b), 0.5);
    assert_eq!(d.width(&c), 0.5);
    assert!(near(d.offset(), 1880.0 * f64::from(d.width(&a))));

    // tobeg from B: A and B share the screen from the start
    assert_eq!(msg(&d, "fit tobeg"), Ok(()));
    assert_eq!(d.width(&a), 0.5);
    assert_eq!(d.width(&b), 0.5);
    assert_eq!(d.offset(), 0.0);

    // visible: the visible columns (A, B) share the screen
    assert_eq!(msg(&d, "fit visible"), Ok(()));
    assert_eq!(d.width(&a), 0.5);
    assert_eq!(d.width(&b), 0.5);
    assert_eq!(d.offset(), 0.0);

    // expand: B takes what A (visible) leaves
    assert_eq!(msg(&d, "colresize all 0.25"), Ok(()));
    assert_eq!(msg(&d, "fit expand"), Ok(()));
    assert_eq!(d.width(&b), 0.5);
}

#[test]
fn layout_message_focus() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");

    assert_eq!(msg(&d, "focus l"), Ok(()));
    assert!(focus_state().window() == b);
    assert_eq!(msg(&d, "focus l"), Ok(()));
    assert!(focus_state().window() == a);
    assert_eq!(d.offset(), 0.0);
    // wrap_focus: left of the first column is the last one
    assert_eq!(msg(&d, "focus l"), Ok(()));
    assert!(focus_state().window() == c);
    assert_eq!(msg(&d, "focus r"), Ok(()));
    assert!(focus_state().window() == a);

    // within a strip: up/down wrap to the other end of the column
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    d.focus(&a, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "focus d"), Ok(()));
    assert!(focus_state().window() == b);
    assert_eq!(msg(&d, "focus d"), Ok(()));
    assert!(focus_state().window() == a);
    assert_eq!(msg(&d, "focus u"), Ok(()));
    assert!(focus_state().window() == b);
    assert_eq!(msg(&d, "focus t"), Ok(()));
    assert!(focus_state().window() == a);

    // into a column: the overlapping target that was focused last there
    assert_eq!(msg(&d, "focus r"), Ok(()));
    assert!(focus_state().window() == c);
    assert_eq!(msg(&d, "focus l"), Ok(()));
    assert!(focus_state().window() == a);
}

#[test]
fn layout_message_focus_without_fallback() {
    let d = desk_with(&[("general:no_focus_fallback", ConfigData::Bool(true))]);
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    d.focus(&a, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "focus l"), Ok(()));
    assert!(focus_state().window() == a);
    assert_eq!(
        msg(&d, "focus u"),
        Err((
            "fallback disabled (no target)".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NotFound
        ))
    );
}

#[test]
fn layout_message_wrap_focus_off_goes_to_the_near_end() {
    let d = desk_with(&[("scrolling:wrap_focus", ConfigData::Bool(false))]);
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let c = d.mapped("app.c");
    assert_eq!(msg(&d, "focus r"), Ok(()));
    assert!(focus_state().window() == c);
    d.focus(&a, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "focus l"), Ok(()));
    assert!(focus_state().window() == a);
}

#[test]
fn layout_message_promote_consume_expel() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");

    // consume: C's column takes nothing (no next column)
    assert_eq!(
        msg(&d, "consume"),
        Err((
            "no next column".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NotFound
        ))
    );
    // from B, the next column's first target joins B's column
    d.focus(&b, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "consume"), Ok(()));
    assert_eq!(d.columns().len(), 2);
    assert!(d.data(&c).column.get() == d.data(&b).column.get());

    // expel: the last target of the column goes into a new column after it
    assert_eq!(msg(&d, "expel"), Ok(()));
    assert_eq!(d.columns().len(), 3);
    assert!(d.columns()[2].has(&target(&c)));
    assert_eq!(
        msg(&d, "expel"),
        Err((
            "column has only one window".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::InvalidState
        ))
    );

    // consume_or_expel: alone in a column, B joins the previous column
    assert_eq!(msg(&d, "consume_or_expel prev"), Ok(()));
    assert_eq!(d.columns().len(), 2);
    assert!(d.data(&b).column.get() == d.data(&a).column.get());
    // not alone: B is expelled into a column before its own
    assert_eq!(msg(&d, "consume_or_expel prev"), Ok(()));
    assert_eq!(d.columns().len(), 3);
    assert!(d.columns()[0].has(&target(&b)));
    assert_eq!(
        msg(&d, "consume_or_expel sideways"),
        Err((
            "invalid direction, expected prev or next".to_string(),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument
        ))
    );
    assert_eq!(
        msg(&d, "consume_or_expel prev"),
        Err((
            "no adjacent column".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::NotFound
        ))
    );

    // promote: into its own column right after the current one
    assert_eq!(msg(&d, "consume_or_expel next"), Ok(()));
    assert!(d.data(&b).column.get() == d.data(&a).column.get());
    assert_eq!(msg(&d, "promote"), Ok(()));
    assert!(d.data(&b).column.get() != d.data(&a).column.get());
    assert_eq!(d.data(&b).column.get().pin().target_datas.len(), 1);
}

#[test]
fn layout_message_swapcol() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    assert_eq!(msg(&d, "swapcol l"), Ok(()));
    assert!(d.columns()[0].has(&target(&b)));
    assert!(d.columns()[1].has(&target(&a)));
    // wrap_swapcol: left of the first column is the last
    assert_eq!(msg(&d, "swapcol l"), Ok(()));
    assert!(d.columns()[1].has(&target(&b)));
    assert_eq!(msg(&d, "swapcol r"), Ok(()));
    assert!(d.columns()[0].has(&target(&b)));
    assert_eq!(
        msg(&d, "swapcol x"),
        Err((
            "no target (invalid direction?)".to_string(),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument
        ))
    );
    // the strips follow the columns
    let sd = d.algo().scrolling_data();
    assert!(sd.controller.get_strip(0).user_data == d.columns()[0].downgrade());

    d.space().remove(target(&a));
    assert_eq!(
        msg(&d, "swapcol l"),
        Err((
            "not enough columns to swap".to_string(),
            ConfigErrorLevel::Warning,
            ConfigErrorCode::InvalidState
        ))
    );
}

#[test]
fn layout_message_center_inhibit_and_fit_into_view() {
    let d = desk();
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let _c = d.mapped("app.c");

    d.focus(&a, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "fit_into_view"), Ok(()));
    assert_eq!(d.offset(), 0.0);

    d.focus(&_b, FOCUS_REASON_FFM);
    assert_eq!(msg(&d, "center"), Ok(()));
    assert_eq!(d.offset(), 470.0);

    // toggle, explicit off, explicit on
    assert_eq!(msg(&d, "inhibit_scroll"), Ok(()));
    assert!(
        d.algo()
            .scrolling_data()
            .controller
            .get_scroll_inhibitor()
            .get()
            .is_inhibited
    );
    assert_eq!(msg(&d, "inhibit_scroll"), Ok(()));
    assert!(
        !d.algo()
            .scrolling_data()
            .controller
            .get_scroll_inhibitor()
            .get()
            .is_inhibited
    );
    assert_eq!(msg(&d, "inhibit_scroll true"), Ok(()));
    assert!(
        d.algo()
            .scrolling_data()
            .controller
            .get_scroll_inhibitor()
            .get()
            .is_inhibited
    );
    assert_eq!(msg(&d, "inhibit_scroll false"), Ok(()));
    assert!(
        !d.algo()
            .scrolling_data()
            .controller
            .get_scroll_inhibitor()
            .get()
            .is_inhibited
    );
    assert_eq!(msg(&d, "inhibit_scroll 1"), Ok(()));
    assert!(
        d.algo()
            .scrolling_data()
            .controller
            .get_scroll_inhibitor()
            .get()
            .is_inhibited
    );
    assert_eq!(msg(&d, "inhibit_scroll 0"), Ok(()));
    assert!(
        !d.algo()
            .scrolling_data()
            .controller
            .get_scroll_inhibitor()
            .get()
            .is_inhibited
    );
}

// the layout-handled fullscreen

fn request(
    d: &Desk,
    w: &WindowSp,
    current: FullscreenMode,
    mode: FullscreenMode,
) -> FullscreenRequestResult {
    d.handler().request_fullscreen(&FullscreenRequest {
        target: target(w),
        current_mode: current,
        mode,
    })
}

#[test]
fn fullscreen_widens_the_column_to_the_monitor() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");

    assert_eq!(
        request(&d, &b, FullscreenMode::None, FullscreenMode::Fullscreen),
        FullscreenRequestResult::LayoutHandled
    );
    let h = d.handler();
    assert_eq!(
        h.get_fullscreen_modes(target(&b)).internal,
        FullscreenMode::Fullscreen
    );
    // 1920 / 1880
    assert!(near(
        f64::from(d.width(&b)),
        f64::from((1920.0_f64 / 1880.0) as f32)
    ));
    // wider than the viewport: centered, 940 - (1880 - 1920) / 2
    assert!(near(d.offset(), 960.0));
    assert!(h.is_fullscreen(target(&b), Some(FullscreenMode::Fullscreen), Some(true)));
    assert!(!h.is_fullscreen(target(&b), Some(FullscreenMode::Fullscreen), Some(false)));
    assert!(h.is_fullscreen(target(&b), None, None));
    assert!(!h.is_fullscreen(target(&b), Some(FullscreenMode::Maximized), None));
    assert!(!h.is_fullscreen(target(&a), None, None));
    assert!(h.has_fullscreen(Some(true)));
    assert!(h.get_fullscreen(Some(true)) == target(&b));
    let state = h.fs_targets();
    assert_eq!(state.len(), 1);
    assert_eq!(state[0].1.restore_column_width, Some(0.5));

    // the covering fullscreen target gets the monitor's box
    d.algo()
        .recalculate(RecalculateReason::ToggleLayoutHandledFullscreen);
    assert_box!(d.layout_box(&b), CBox::new(0.0, 0.0, 1920.0, 1080.0));
    assert_box!(
        target(&b).target_base().box_.get().visual_box,
        CBox::new(0.0, 0.0, 1920.0, 1080.0)
    );

    // scrolled away it no longer covers the monitor
    d.algo().scrolling_data().controller.set_offset(0.0);
    assert!(!h.is_fullscreen(target(&b), None, Some(true)));
    assert!(h.is_fullscreen(target(&b), None, Some(false)));
    d.algo().recalculate(RecalculateReason::WorkspaceChange);
    let lb = d.layout_box(&b);
    // the strip's box with the monitor's height
    assert!(near(lb.y, 0.0) && near(lb.h, 1080.0));
}

#[test]
fn unfullscreen_restores_the_column() {
    let d = desk();
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    request(&d, &b, FullscreenMode::None, FullscreenMode::Fullscreen);
    assert!(near(d.offset(), 960.0));

    assert_eq!(
        request(&d, &b, FullscreenMode::Fullscreen, FullscreenMode::None),
        FullscreenRequestResult::LayoutHandled
    );
    let h = d.handler();
    assert_eq!(h.get_fullscreen_modes(target(&b)), Default::default());
    assert!(h.fs_targets().is_empty());
    assert_eq!(d.width(&b), 0.5);
    // the offset moved by the monitor's x minus the work area's, then the column was fitted
    assert!(near(d.offset(), 940.0));
    assert!(!h.has_fullscreen(Some(true)));
    assert!(h.get_fullscreen(Some(true)).is_null());
}

#[test]
fn maximize_takes_one_full_column() {
    let d = desk();
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    assert_eq!(
        request(&d, &b, FullscreenMode::None, FullscreenMode::Maximized),
        FullscreenRequestResult::LayoutHandled
    );
    let h = d.handler();
    assert_eq!(d.width(&b), 1.0);
    assert_eq!(d.offset(), 940.0);
    assert!(h.is_fullscreen(target(&b), Some(FullscreenMode::Maximized), Some(true)));
    d.algo().recalculate(RecalculateReason::WorkspaceChange);
    assert_box!(d.layout_box(&b), WORK);

    // maximized to fullscreen keeps the width from before the maximize
    assert_eq!(
        request(
            &d,
            &b,
            FullscreenMode::Maximized,
            FullscreenMode::Fullscreen
        ),
        FullscreenRequestResult::LayoutHandled
    );
    assert_eq!(h.fs_targets()[0].1.restore_column_width, Some(0.5));
    assert_eq!(
        request(&d, &b, FullscreenMode::Fullscreen, FullscreenMode::None),
        FullscreenRequestResult::LayoutHandled
    );
    assert_eq!(d.width(&b), 0.5);
}

#[test]
fn fullscreen_expels_a_target_sharing_its_column() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    assert_eq!(d.columns().len(), 1);

    assert_eq!(
        request(&d, &b, FullscreenMode::None, FullscreenMode::Fullscreen),
        FullscreenRequestResult::LayoutHandled
    );
    assert_eq!(d.columns().len(), 2);
    assert!(d.data(&b).column.get() != d.data(&a).column.get());
    assert_eq!(d.data(&b).column.get().pin().target_datas.len(), 1);
}

#[test]
fn fullscreen_requests_for_unknown_targets_fail() {
    let d = desk();
    let _a = d.mapped("app.a");
    let x = d.window("app.x");
    assert_eq!(
        request(&d, &x, FullscreenMode::None, FullscreenMode::Fullscreen),
        FullscreenRequestResult::Failed
    );
    assert_eq!(
        d.handler()
            .request_fullscreen(&FullscreenRequest::default()),
        FullscreenRequestResult::Failed
    );
}

#[test]
fn client_fullscreen_is_tracked_without_the_internal_mode() {
    let d = desk();
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let h = d.handler();
    h.set_target_fullscreen_mode_client(target(&b), FullscreenMode::Fullscreen);
    assert_eq!(
        h.get_fullscreen_modes(target(&b)).client,
        FullscreenMode::Fullscreen
    );
    assert_eq!(
        h.get_fullscreen_modes(target(&b)).internal,
        FullscreenMode::None
    );
    assert!(!h.is_fullscreen(target(&b), None, None));

    h.set_target_fullscreen_mode_client(target(&b), FullscreenMode::None);
    assert!(h.fs_targets().is_empty());
}

#[test]
fn remove_fs_target_restores_the_width() {
    let d = desk();
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    request(&d, &b, FullscreenMode::None, FullscreenMode::Maximized);
    assert_eq!(d.width(&b), 1.0);
    d.handler().remove_fs_target(target(&b), false);
    assert_eq!(d.width(&b), 0.5);
    assert!(d.handler().fs_targets().is_empty());
    assert!(!b.window_target().cant_lock_cursor());

    // a target that is not tracked: nothing
    d.handler().remove_fs_target(target(&b), false);
}

#[test]
fn handler_size_and_position_setters_are_no_ops() {
    let d = desk();
    let a = d.mapped("app.a");
    let before = target(&a).position();
    d.handler().set_target_size_and_position(target(&a));
    d.handler().sync_target_size_and_position();
    assert_eq!(target(&a).position(), before);
}

// floating windows on a scrolling workspace

#[test]
fn a_mapped_floating_window_goes_to_the_default_floating_algorithm() {
    use hyperwm_compositor::layout::algorithm::floating::default::default_floating_algorithm::DefaultFloatingAlgorithm;
    let d = desk();
    let a = d.mapped("app.a");
    let f = d.window("app.float");
    f.window_target().set_floating_initial(true);
    // the client asks for 600x400 (the desired geometry)
    backend_of(&f)
        .geometry
        .set(CBox::new(0.0, 0.0, 600.0, 400.0));
    map(&f);
    let t = target(&f);
    assert!(t.floating());
    assert!(!d.data(&f).valid());
    let floating = d.space().algorithm().floating_algo();
    let fa = dynamic_pointer_cast::<DefaultFloatingAlgorithm, _>(&floating).pin();
    assert!(fa.has_data_for(&t));
    assert_eq!(t.position().size(), Vector2D::new(600.0, 400.0));
    // the tiled column is untouched
    assert_box!(d.layout_box(&a), WORK);

    // a resize of a target the scrolling layout does not hold resizes the window
    let before =
        f.size(hyperwm_compositor::desktop::view::types::geometric::GeometricValueType::Goal);
    d.algo()
        .resize_target(Vector2D::new(50.0, 20.0), t.clone(), CORNER_NONE);
    let after =
        f.size(hyperwm_compositor::desktop::view::types::geometric::GeometricValueType::Goal);
    assert_eq!(after, before + Vector2D::new(50.0, 20.0));
}

// the fullscreen controller with the scrolling handler

fn controller_fs(w: &WindowSp, mode: FullscreenMode) {
    use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller;
    use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMutationContext;
    controller().set_fullscreen_mode_full(
        w,
        Some(mode),
        None,
        Some(true),
        FullscreenMutationContext::Normal,
    );
}

#[test]
fn controller_fullscreen_hides_the_other_windows_until_scrolled_away() {
    use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller;
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let f = d.window("app.float");
    f.window_target().set_floating_initial(true);
    backend_of(&f)
        .geometry
        .set(CBox::new(0.0, 0.0, 300.0, 200.0));
    map(&f);

    controller_fs(&b, FullscreenMode::Fullscreen);
    assert!(controller().layout_managed_fs(&b));
    assert!(controller().get_fullscreen_window_workspace(&d.workspace, true) == b);
    d.algo()
        .recalculate(RecalculateReason::ToggleLayoutHandledFullscreen);
    assert_box!(d.layout_box(&b), CBox::new(0.0, 0.0, 1920.0, 1080.0));

    let h = d.handler();
    // the helper remembered the covering window and the floating windows under it
    assert!(h.last_tiled_layout_managed_fs_window().lock() == b);
    assert!(h.hides_floating_window(&f));
    assert!(!h.hides_floating_window(&a));
    assert!(!f.is_allowed_over_fullscreen());
    assert!(!a.is_allowed_over_fullscreen());
    assert!(!b.window_target().cant_lock_cursor());

    // scrolled away: no covering window, everything is allowed again and B cannot lock the cursor
    d.algo().scrolling_data().controller.set_offset(0.0);
    d.algo().recalculate(RecalculateReason::WorkspaceChange);
    assert!(h.last_tiled_layout_managed_fs_window().lock().is_null());
    assert!(!h.hides_floating_window(&f));
    assert!(a.is_allowed_over_fullscreen());
    assert!(b.window_target().cant_lock_cursor());
    let lb = d.layout_box(&b);
    assert!(near(lb.y, 0.0) && near(lb.h, 1080.0));

    // unfullscreened through the controller
    controller_fs(&b, FullscreenMode::None);
    assert_eq!(
        h.get_fullscreen_modes(target(&b)).internal,
        FullscreenMode::None
    );
    assert!(h.fs_targets().is_empty());
    assert!(!b.window_target().cant_lock_cursor());
    assert_eq!(d.width(&b), 0.5);
}

#[test]
fn a_second_target_in_a_fullscreen_column_ends_the_fullscreen() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    controller_fs(&b, FullscreenMode::Fullscreen);
    assert_eq!(
        d.handler().get_fullscreen_modes(target(&b)).internal,
        FullscreenMode::Fullscreen
    );

    d.algo()
        .move_target_in_direction(target(&a), Direction::Right, false);
    assert!(d.data(&a).column.get() == d.data(&b).column.get());
    // not alone in its column: not fullscreen by the scrolling definition
    assert!(!d.handler().is_fullscreen(target(&b), None, None));
    d.handler().sync_fullscreen_targets();
    assert_eq!(
        d.handler().get_fullscreen_modes(target(&b)).internal,
        FullscreenMode::None
    );
}

#[test]
fn removing_a_fullscreen_target_ends_its_fullscreen() {
    let d = desk();
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    controller_fs(&b, FullscreenMode::Maximized);
    assert_eq!(
        d.handler().get_fullscreen_modes(target(&b)).internal,
        FullscreenMode::Maximized
    );
    d.space().remove(target(&b));
    assert!(d.handler().fs_targets().is_empty());
}

// dragging

#[test]
fn dropping_a_dragged_tiled_window_in_the_middle_of_a_column_joins_it() {
    use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
    use hyperwm_compositor::managers::input::input_manager::MouseBindMode;
    // the pointer (at the origin) is past the left 30% and before the right 30% of the
    // work area (-930, -280, 1880, 1040), above its middle
    let d = desk_at(&[], Vector2D::new(-950.0, -300.0));
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");

    G_LAYOUT_MANAGER.pin().drag_controller().drag_begin(
        target(&b),
        MouseBindMode::Move,
        None,
        false,
    );
    // picked up: B floats and A's column fills the work area
    assert!(target(&b).floating());
    assert_eq!(d.columns().len(), 1);
    assert_box!(d.layout_box(&a), CBox::new(-930.0, -280.0, 1880.0, 1040.0));

    // A's window at its place in the layout (its animation finished)
    target(&a).warp_position_size();
    G_LAYOUT_MANAGER.pin().drag_controller().drag_end();
    assert!(!target(&b).floating());
    assert_eq!(d.columns().len(), 1);
    let col = d.columns()[0].clone();
    assert!(col.target_datas.at(0).target.get() == target(&b));
    assert!(col.target_datas.at(1).target.get() == target(&a));
}

#[test]
fn dropping_a_dragged_tiled_window_at_a_column_edge_makes_a_new_column() {
    use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
    use hyperwm_compositor::managers::input::input_manager::MouseBindMode;
    // the pointer (at the origin) is within the left 30% of the work area (-80, -280, 1880, 1040)
    let d = desk_at(&[], Vector2D::new(-100.0, -300.0));
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");

    G_LAYOUT_MANAGER.pin().drag_controller().drag_begin(
        target(&b),
        MouseBindMode::Move,
        None,
        false,
    );
    target(&a).warp_position_size();
    G_LAYOUT_MANAGER.pin().drag_controller().drag_end();
    let cols = d.columns();
    assert_eq!(cols.len(), 2);
    assert!(cols[0].has(&target(&b)));
    assert!(cols[1].has(&target(&a)));
}

#[test]
fn the_camera_holds_still_while_a_strip_target_is_dragged() {
    use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
    use hyperwm_compositor::managers::input::input_manager::MouseBindMode;
    let d = desk_with(&[(
        "scrolling:fullscreen_on_one_column",
        ConfigData::Bool(false),
    )]);
    let a = d.mapped("app.a");
    assert_eq!(d.offset(), -470.0);

    // a resize drag keeps the target tiled
    G_LAYOUT_MANAGER.pin().drag_controller().drag_begin(
        target(&a),
        MouseBindMode::Resize,
        None,
        false,
    );
    assert!(!target(&a).floating());
    d.algo().scrolling_data().controller.set_offset(0.0);
    d.algo().recalculate(RecalculateReason::WorkspaceChange);
    assert_eq!(d.offset(), 0.0);
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 940.0, 1040.0));

    G_LAYOUT_MANAGER.pin().drag_controller().drag_end();
    d.algo().recalculate(RecalculateReason::WorkspaceChange);
    assert_eq!(d.offset(), -470.0);
}

#[test]
fn a_workspace_rule_direction_overrides_the_option() {
    use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
    use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
    let d = desk();
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "1".to_string();
    rule.layoutopts
        .insert("direction".to_string(), "down".to_string());
    workspace_rule_mgr().pin().add(rule);

    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    assert_eq!(
        d.algo().scrolling_data().controller.get_direction(),
        ScrollDirection::Down
    );
    assert_box!(d.layout_box(&a), CBox::new(20.0, 20.0, 1880.0, 520.0));
    assert_box!(d.layout_box(&b), CBox::new(20.0, 540.0, 1880.0, 520.0));
    workspace_rule_mgr().pin().clear();
}

#[test]
fn a_group_target_is_fullscreen_through_its_current_window() {
    use hyperwm_compositor::desktop::view::group::Group;
    let d = desk();
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");
    let g = Group::create(vec![b.downgrade()]);
    g.add(&c, None);
    let group_target = b.layout_target();
    assert!(group_target == c.layout_target());
    // the group is one target of the layout
    assert!(d.algo().data_for(&group_target, false).valid());
    assert!(!d.algo().data_for(&target_of_window(&c), false).valid());
    assert!(
        d.algo().data_for(&target_of_window(&c), true) == d.algo().data_for(&group_target, false)
    );

    let h = d.handler();
    let current = g.current();
    h.set_target_fullscreen_mode_internal(target_of_window(&current), FullscreenMode::Maximized);
    assert_eq!(
        h.get_fullscreen_modes(group_target.clone()).internal,
        FullscreenMode::Maximized
    );
    assert!(h.is_fullscreen(group_target.clone(), Some(FullscreenMode::Maximized), None));
    drop(h);
    g.destroy();
}

fn target_of_window(w: &WindowSp) -> Sp<dyn ITarget> {
    hyperwm_utils::upcast!(w.window_target(), dyn ITarget)
}

// the column and tape data on their own

/// A scrolling data of the desk's algorithm that the layout does not use,
/// for the data structure's operations (the scrolling data and the column data).
fn loose_data(
    d: &Desk,
) -> Sp<hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingData>
{
    use hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingData;
    let tiled = d.space().algorithm().tiled_algo();
    let algo = dynamic_pointer_cast::<ScrollingAlgorithm, _>(&tiled);
    let sd = hyperwm_utils::memory::make_shared(ScrollingData::new(algo));
    sd.self_.set(sd.downgrade());
    sd
}

fn sizes(c: &Sp<ColumnData>, n: usize) -> Vec<f32> {
    (0..n).map(|i| c.get_target_size(i)).collect()
}

fn sizes_near(a: Vec<f32>, b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
}

#[test]
fn scrolling_data_columns_and_strips_stay_in_sync() {
    let d = desk();
    let sd = loose_data(&d);

    let c0 = sd.add(Some(0.5));
    let c1 = sd.add(Some(0.25));
    // inserted after the first column, at scrolling:column_width
    let mid = sd.add_after(0, None);
    assert_eq!(sd.idx(&c0), 0);
    assert_eq!(sd.idx(&mid), 1);
    assert_eq!(sd.idx(&c1), 2);
    assert_eq!(sd.idx(&Sp::null()), -1);
    assert_eq!(sd.controller.strip_count(), 3);
    for (i, c) in [&c0, &mid, &c1].into_iter().enumerate() {
        assert!(sd.controller.get_strip(i).user_data.lock() == *c);
    }
    assert_eq!(mid.get_column_width(), 0.5);
    assert_eq!(c1.get_column_width(), 0.25);

    assert!(sd.next(&c0) == mid);
    assert!(sd.next(&c1).is_null());
    assert!(sd.prev(&mid) == c0);
    assert!(sd.prev(&c0).is_null());

    // the tape is 1.25 usable widths long
    assert_eq!(sd.max_width(), 1880.0 * 1.25);

    // inserting before the first column
    let first = sd.add_after(-1, Some(0.1));
    assert_eq!(sd.idx(&first), 0);
    assert!(sd.controller.get_strip(0).user_data.lock() == first);
    assert!((first.get_column_width() - 0.1).abs() < 1e-6);

    first.set_column_width(0.3);
    assert!((sd.controller.get_strip(0).size - 0.3).abs() < 1e-6);

    sd.remove(&mid);
    assert_eq!(sd.columns.len(), 3);
    assert_eq!(sd.controller.strip_count(), 3);
    assert!(sd.controller.get_strip(2).user_data.lock() == c1);
    // a column that is not in the data has no strip to read
    assert_eq!(mid.get_column_width(), 1.0);
    assert_eq!(mid.get_target_size(0), 1.0);
    mid.set_column_width(0.7);
    assert_eq!(sd.controller.strip_count(), 3);
}

#[test]
fn scrolling_data_visibility_follows_the_offset() {
    let d = desk();
    let sd = loose_data(&d);
    let c0 = sd.add(Some(0.5));
    let c1 = sd.add(Some(0.5));
    let c2 = sd.add(Some(0.5));

    sd.controller.set_offset(0.0);
    assert!(sd.visible(&c0, true));
    assert!(sd.visible(&c1, true));
    assert!(!sd.visible(&c2, false));
    assert!(sd.at_center() == c0);

    // centering the last column: 1880 - (1880 - 940) / 2
    sd.center_col(&c2);
    assert_eq!(sd.controller.get_offset(), 1410.0);
    assert!(sd.visible(&c1, false));
    assert!(!sd.visible(&c1, true));
    assert!(sd.visible(&c2, true));
    assert!(sd.at_center() == c2);

    // fitting the first column clamps the offset to its start
    sd.fit_col(&c0);
    assert_eq!(sd.controller.get_offset(), 0.0);
    // focus_fit_method 1 fits
    sd.controller.set_offset(1410.0);
    sd.center_or_fit_col(&c1);
    assert_eq!(sd.controller.get_offset(), 940.0);

    // null columns change nothing
    sd.center_col(&Sp::null());
    sd.fit_col(&Sp::null());
    sd.center_or_fit_col(&Sp::null());
    assert_eq!(sd.controller.get_offset(), 940.0);
    assert!(!sd.visible(&Sp::null(), false));
}

#[test]
fn center_or_fit_centers_with_focus_fit_method_0() {
    let d = desk_with(&[("scrolling:focus_fit_method", ConfigData::Int(0))]);
    let sd = loose_data(&d);
    let c0 = sd.add(Some(0.5));
    let _c1 = sd.add(Some(0.5));
    sd.center_or_fit_col(&c0);
    // the first column centered: 0 - (1880 - 940) / 2
    assert_eq!(sd.controller.get_offset(), -470.0);
}

#[test]
fn column_targets_add_remove_and_reorder() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let c = d.mapped("app.c");
    let sd = loose_data(&d);
    let col = sd.add(Some(0.5));

    col.add(target(&a));
    assert!(sizes_near(sizes(&col, 1), &[1.0]));
    col.add(target(&b));
    assert!(sizes_near(sizes(&col, 2), &[0.5, 0.5]));
    // after index 0: the existing sizes shrink by 2/3 and the new one takes 1/3
    col.add_after(target(&c), 0);
    assert!(sizes_near(
        sizes(&col, 3),
        &[1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]
    ));
    let order: Vec<_> = col.target_datas.snapshot();
    assert!(order[0].target.get() == target(&a));
    assert!(order[1].target.get() == target(&c));
    assert!(order[2].target.get() == target(&b));
    assert_eq!(col.idx(&target(&c)), 1);
    assert_eq!(col.idx(&target(&b)), 2);
    assert!(col.has(&target(&b)));
    // every target data points back at the column
    assert!(order.iter().all(|t| t.column.get().lock() == col));

    let (da, dc, db) = (order[0].clone(), order[1].clone(), order[2].clone());
    assert!(col.next(&da) == dc);
    assert!(col.next(&db).is_null());
    assert!(col.prev(&dc) == da);
    assert!(col.prev(&da).is_null());

    // up and down swap with the neighbour; the ends refuse
    assert!(!col.up(&da));
    assert!(col.up(&dc));
    assert!(col.target_datas.at(0) == dc);
    assert!(!col.down(&db));
    assert!(col.down(&dc));
    assert!(col.target_datas.at(1) == dc);

    // the per-target sizes by data
    col.set_target_size_for(&da, 0.2);
    col.set_target_size_for(&dc, 0.3);
    col.set_target_size_for(&db, 0.5);
    assert!((col.get_target_size_for(&dc) - 0.3).abs() < 1e-6);

    // removing renormalizes the rest: [0.2, 0.5] / 0.7
    col.remove(&target(&c));
    assert_eq!(col.target_datas.len(), 2);
    assert!(sizes_near(sizes(&col, 2), &[0.2 / 0.7, 0.5 / 0.7]));
    // a target the column does not hold changes nothing
    col.remove(&target(&c));
    assert!(sizes_near(sizes(&col, 2), &[0.2 / 0.7, 0.5 / 0.7]));

    // an existing data inserted after index 0, and appended
    let other = sd.add(Some(0.5));
    other.add_data(dc.clone());
    assert!(dc.column.get().lock() == other);
    col.add_data_after(dc.clone(), 0);
    assert!(dc.column.get().lock() == col);
    assert!(col.target_datas.at(1) == dc);
    assert!(sizes_near(
        sizes(&col, 3),
        &[0.2 / 0.7 * 2.0 / 3.0, 1.0 / 3.0, 0.5 / 0.7 * 2.0 / 3.0]
    ));

    // sizes past the end read 1 and writing one grows the strip's list
    assert_eq!(col.get_target_size(7), 1.0);
    col.set_target_size(4, 0.25);
    assert_eq!(
        sd.controller
            .get_strip(sd.idx(&col) as usize)
            .target_sizes
            .len(),
        5
    );
    assert_eq!(col.get_target_size(3), 1.0);
    assert_eq!(col.get_target_size(4), 0.25);

    // the last target leaving removes the column and its strip
    other.remove(&target(&c));
    assert_eq!(sd.idx(&other), -1);
    assert_eq!(sd.columns.len(), 1);
    assert_eq!(sd.controller.strip_count(), 1);
}

#[test]
fn idx_for_height_finds_the_target_above_a_height() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    // B joins A's column: A on top (y 20), B below (y 540)
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    let col = d.data(&a).column.get().lock();
    assert_eq!(col.target_datas.len(), 2);
    let top_is_a = col.target_datas.at(0).target.get() == target(&a);
    let (top, bottom) = if top_is_a {
        (a.clone(), b.clone())
    } else {
        (b.clone(), a.clone())
    };
    for t in [&top, &bottom] {
        target(t).warp_position_size();
    }
    assert!(target(&top).position().y < target(&bottom).position().y);

    assert_eq!(col.idx_for_height(0.0), 0);
    assert_eq!(col.idx_for_height(300.0), 0);
    assert_eq!(col.idx_for_height(1000.0), 1);
    assert_eq!(loose_data(&d).add(None).idx_for_height(100.0), 0);
}

// moves on reversed and vertical tapes

#[test]
fn moves_are_rotated_on_a_left_tape() {
    let d = desk_with(&[(
        "scrolling:direction",
        ConfigData::String("left".to_string()),
    )]);
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    assert_eq!(d.columns().len(), 2);
    // right on a left tape goes to the previous column: B joins A
    d.algo()
        .move_target_in_direction(target(&b), Direction::Right, false);
    assert_eq!(d.columns().len(), 1);
    assert!(d.columns()[0].has(&target(&a)));
    assert!(d.columns()[0].has(&target(&b)));
    // left on a left tape goes to the next column: none, so a new one
    d.algo()
        .move_target_in_direction(target(&b), Direction::Left, false);
    assert_eq!(d.columns().len(), 2);
    assert!(d.columns()[1].has(&target(&b)));
}

#[test]
fn moves_are_rotated_on_vertical_tapes() {
    for (direction, between, within) in [
        ("up", Direction::Down, Direction::Left),
        ("down", Direction::Up, Direction::Left),
    ] {
        let d = desk_with(&[(
            "scrolling:direction",
            ConfigData::String(direction.to_string()),
        )]);
        let a = d.mapped("app.a");
        let b = d.mapped("app.b");
        assert_eq!(d.columns().len(), 2);
        // on an up tape, down is the previous strip; on a down tape, up is
        d.algo()
            .move_target_in_direction(target(&b), between, false);
        assert_eq!(d.columns().len(), 1, "{direction}");
        let col = d.columns()[0].clone();
        let b_idx = col.idx(&target(&b));
        // left is up within the strip on both vertical tapes
        d.algo().move_target_in_direction(target(&b), within, false);
        let col = d.columns()[0].clone();
        assert_eq!(col.idx(&target(&b)), b_idx.saturating_sub(1), "{direction}");
        assert!(col.has(&target(&a)));
    }
}

// the mouse button listener

#[test]
fn a_click_release_brings_a_partly_visible_column_into_view() {
    use hyperwm_compositor::devices::i_pointer::PointerButtonEvent;
    use hyperwm_protocols::wayland;
    // the pointer stays at the origin; with the monitor at (-520, -300) the work area is
    // (-500, -280, 1880, 1040)
    let d = desk_at(
        &[
            ("scrolling:follow_focus", ConfigData::Int(1)),
            ("scrolling:follow_min_visible", ConfigData::Float(1.0)),
        ],
        Vector2D::new(-520.0, -300.0),
    );
    let _a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    assert_eq!(d.offset(), 940.0);
    // B spans tape 940..1880; at offset 1140 it is on screen at -700..240, under the pointer
    d.algo().move_tape(-200.0);
    assert_eq!(d.offset(), 1140.0);
    assert_box!(d.layout_box(&b), CBox::new(-700.0, -280.0, 940.0, 1040.0));

    // a soft focus needs the whole monitor's width visible here: the view stays
    d.focus(&b, FOCUS_REASON_FFM);
    assert!(focus_state().window() == b);
    assert_eq!(d.offset(), 1140.0);

    // pressing does not move the view
    let mut ev = (
        PointerButtonEvent {
            time_ms: 0,
            button: 272,
            state: wayland::WlPointerButtonState::PRESSED,
            mouse: true,
        },
        hyperwm_compositor::event::event_bus::CallbackInfo::default(),
    );
    bus().events.input.mouse.button.emit_ref(&mut ev);
    assert_eq!(d.offset(), 1140.0);

    // releasing over the partly visible column fits it (focus_fit_method 1)
    ev.0.state = wayland::WlPointerButtonState::RELEASED;
    bus().events.input.mouse.button.emit_ref(&mut ev);
    assert_eq!(d.offset(), 940.0);
}

#[test]
fn a_click_release_away_from_the_focused_window_keeps_the_view() {
    use hyperwm_compositor::devices::i_pointer::PointerButtonEvent;
    use hyperwm_protocols::wayland;
    // the pointer at the origin is far right of the monitor at (-3000, 0), away from A
    let d = desk_at(
        &[
            ("scrolling:follow_focus", ConfigData::Int(1)),
            ("scrolling:follow_min_visible", ConfigData::Float(1.0)),
        ],
        Vector2D::new(-3000.0, 0.0),
    );
    let a = d.mapped("app.a");
    let _b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    d.focus(&a, FOCUS_REASON_FFM);
    assert_eq!(d.offset(), 940.0);
    let mut ev = (
        PointerButtonEvent {
            time_ms: 0,
            button: 272,
            state: wayland::WlPointerButtonState::RELEASED,
            mouse: true,
        },
        hyperwm_compositor::event::event_bus::CallbackInfo::default(),
    );
    bus().events.input.mouse.button.emit_ref(&mut ev);
    assert_eq!(d.offset(), 940.0);
}

// snapping

#[test]
fn snapping_centers_with_focus_fit_method_0() {
    let d = desk_with(&[("scrolling:focus_fit_method", ConfigData::Int(0))]);
    // no columns: nothing to snap to
    assert!(d.algo().snap_to_projected_offset(0.3).is_null());

    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    let _c = d.mapped("app.c");
    // center offsets of the columns: -470, 470, 1410; 0.3 * 1880 = 564 is nearest 470
    let col = d.algo().snap_to_projected_offset(0.3);
    assert!(col.has(&target(&b)));
    assert_eq!(d.offset(), 470.0);
    // a projection before the tape snaps to the first column's center
    let col = d.algo().snap_to_projected_offset(-1.0);
    assert!(col.has(&target(&a)));
    // the camera keeps a negative center offset with focus_fit_method 0
    assert_eq!(d.offset(), -470.0);
}

// the handler's member hiding

#[test]
fn no_fullscreen_lets_every_window_over_fullscreen() {
    let d = desk();
    let a = d.mapped("app.a");
    let b = d.mapped("app.b");
    a.fullscreen_policy().set_allowed_over_fullscreen(false);
    b.fullscreen_policy().set_allowed_over_fullscreen(false);
    let h = d.handler();
    h.set_no_members_above_fullscreen(None);
    assert!(a.fullscreen_policy().allowed_over_fullscreen());
    assert!(b.fullscreen_policy().allowed_over_fullscreen());
    assert!(h.last_tiled_layout_managed_fs_window().is_null());
    assert!(!h.has_fullscreen(Some(true)));
    assert!(h.get_fullscreen(None).is_null());
}
