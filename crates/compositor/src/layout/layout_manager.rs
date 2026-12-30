// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// `drag_controller()` returns a reference to the controller.
// The snap function is a `fn(&mut f64, &mut f64, f64)`.
// IPC events go through `socket2::sock().try_pin()`: the compositor creates the socket at startup, and code that runs without one (tests) posts nothing.

use hyperwm_utils::global;
use hyperwm_utils::math::{BoxExtents, CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, make_unique};

use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::{
    ConfigErrorCode, ConfigErrorLevel, ErrorResult, config_error,
};
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::{INPUT_EXTENTS, RESERVED_EXTENTS, valid_mapped};
use crate::event::event_bus::bus;
use crate::helpers::math::direction::{Direction, from_char};
use crate::ipc::s2::s2::{Event as S2Event, sock};
use crate::layout::space::space::{
    RecalculateReason, Space, recalc_monitor_reason_to_recalc_reason,
};
use crate::layout::supplementary::drag_controller::DragStateController;
use crate::layout::target::target::ITarget;
use crate::macros::MIN_WINDOW_SIZE;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenMutationContext};
use crate::managers::input::input_manager::MouseBindMode;
use crate::state::workspace::state::state as workspace_state;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_config::shared::types::Integer;

/// A corner of a rectangle.
pub type RectCorner = u8;
pub const CORNER_NONE: RectCorner = 0;
pub const CORNER_TOP: RectCorner = 1 << 0;
pub const CORNER_BOTTOM: RectCorner = 1 << 1;
pub const CORNER_LEFT: RectCorner = 1 << 2;
pub const CORNER_RIGHT: RectCorner = 1 << 3;
pub const CORNER_TOPLEFT: RectCorner = CORNER_TOP | CORNER_LEFT;
pub const CORNER_TOPRIGHT: RectCorner = CORNER_TOP | CORNER_RIGHT;
pub const CORNER_BOTTOMRIGHT: RectCorner = CORNER_BOTTOM | CORNER_RIGHT;
pub const CORNER_BOTTOMLEFT: RectCorner = CORNER_BOTTOM | CORNER_LEFT;

/// Whether the corner is on the top edge.
pub fn edge_top(corner: i32) -> bool {
    corner & i32::from(CORNER_TOP) != 0
}

/// Whether the corner is on the bottom edge.
pub fn edge_bottom(corner: i32) -> bool {
    corner & i32::from(CORNER_BOTTOM) != 0
}

/// Whether the corner is on the left edge.
pub fn edge_left(corner: i32) -> bool {
    corner & i32::from(CORNER_LEFT) != 0
}

/// Whether the corner is on the right edge.
pub fn edge_right(corner: i32) -> bool {
    corner & i32::from(CORNER_RIGHT) != 0
}

/// The corner of a box that a position is closest to.
pub fn corner_from_box(box_: &CBox, pos: Vector2D) -> RectCorner {
    let center = box_.middle();

    if pos.x < center.x {
        return if pos.y < center.y {
            CORNER_TOPLEFT
        } else {
            CORNER_BOTTOMLEFT
        };
    }
    if pos.y < center.y {
        CORNER_TOPRIGHT
    } else {
        CORNER_BOTTOMRIGHT
    }
}

/// An edge to snap to.
pub type SnapEdge = u8;
pub const SNAP_INVALID: SnapEdge = 0;
pub const SNAP_UP: SnapEdge = 1 << 0;
pub const SNAP_DOWN: SnapEdge = 1 << 1;
pub const SNAP_LEFT: SnapEdge = 1 << 2;
pub const SNAP_RIGHT: SnapEdge = 1 << 3;

/// The reason a monitor is recalculated.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecalculateMonitorReason {
    /// when the recalculate monitor reason is unknown or not important to preserve
    #[default]
    Unknown = 0,
    WorkspaceChange,
    ToggleSpecialWorkspace,
    ToggleFullscreen,
}

/// The layout manager.
pub struct LayoutManager {
    /// The drag state controller.
    drag_state_controller: Up<DragStateController>,
}

impl Object for LayoutManager {}
hyperwm_utils::impl_castable!(LayoutManager);

impl Default for LayoutManager {
    fn default() -> Self {
        LayoutManager::new()
    }
}

/// Posts an event on the event socket: the socket exists from the
/// startup's Priority stage; none (tests) posts nothing.
fn post_event(event: &str, data: String) {
    if let Some(s) = sock().try_pin() {
        s.post_event(S2Event {
            event: event.to_string(),
            data,
        });
    }
}

/// Whether the sides can snap within the gap.
#[inline]
fn can_snap(sidea: f64, sideb: f64, gap: f64) -> bool {
    (sidea - sideb).abs() < gap
}

/// Snaps a move.
fn snap_move(start: &mut f64, end: &mut f64, p: f64) {
    *end = p + (*end - *start);
    *start = p;
}

/// Snaps a resize.
fn snap_resize(start: &mut f64, _end: &mut f64, p: f64) {
    *start = p;
}

/// The snap fn.
type SnapFn = fn(&mut f64, &mut f64, f64);

/// A span on one axis, used by `perform_snap`.
#[derive(Clone, Copy, Debug, Default)]
struct Range {
    start: f64,
    end: f64,
}

impl LayoutManager {
    /// Creates the layout manager.
    pub fn new() -> LayoutManager {
        LayoutManager {
            drag_state_controller: make_unique(DragStateController::default()),
        }
    }

    /// Adds a new target to a space.
    pub fn new_target(&self, target: Sp<dyn ITarget>, space: Sp<Space>) {
        // on a new target: remember desired pos for float, if available
        if let Ok(desired_geom) = target.desired_geometry() {
            target.remember_floating_size(desired_geom.size);
        }

        target.assign_to_space(&space, None);
    }

    /// Removes a target.
    pub fn remove_target(&self, target: Sp<dyn ITarget>) {
        target.assign_to_space(&Sp::null(), None);
    }

    /// Changes the floating mode of a target.
    pub fn change_floating_mode(&self, target: Sp<dyn ITarget>) {
        if !target.space().valid() {
            return;
        }

        let mut past_fs_mode = FullscreenMode::None;
        // If changing floating state of grouped window, unFS then re-FS to properly apply floating related properties
        if fullscreen_controller().is_fullscreen(&target.window()) {
            past_fs_mode = fullscreen_controller()
                .get_fullscreen_modes(&target.window())
                .internal;
            fullscreen_controller().set_fullscreen_mode_full(
                &target.window(),
                Some(FullscreenMode::None),
                None,
                None,
                FullscreenMutationContext::Normal,
            );
        }

        target.space().toggle_target_floating(target.clone());

        if past_fs_mode != FullscreenMode::None {
            fullscreen_controller().set_fullscreen_mode_full(
                &target.window(),
                Some(past_fs_mode),
                None,
                None,
                FullscreenMutationContext::Normal,
            );
        }

        post_event(
            "changefloatingmode",
            format!(
                "{:x},{}",
                target.window().addr(),
                i32::from(target.floating())
            ),
        );
        bus().events.window.floating.emit(target.window());
    }

    /// Begins dragging a target in a mode, with an optional forced edge
    /// and whether the device grab is exclusive.
    pub fn begin_drag_target(
        &self,
        target: Sp<dyn ITarget>,
        mode: MouseBindMode,
        forced_edge: Option<RectCorner>,
        exclusive_device_grab: bool,
    ) {
        self.drag_state_controller
            .drag_begin(target, mode, forced_edge, exclusive_device_grab);
    }

    /// Moves the mouse during a drag.
    pub fn move_mouse(&self, mouse_pos: Vector2D) {
        self.drag_state_controller.mouse_move(mouse_pos);
    }

    /// Resizes a target by a delta from a corner.
    pub fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        if target.is_pseudo() {
            let mut fixed_delta = delta;
            if edge_left(i32::from(corner)) {
                fixed_delta.x = -fixed_delta.x;
            }
            if edge_top(i32::from(corner)) {
                fixed_delta.y = -fixed_delta.y;
            }

            let mut new_pseudo_size = target.pseudo_size() + fixed_delta;
            let target_tile_size = target.position().size();
            new_pseudo_size.x =
                hyperwm_utils::math::clamp(new_pseudo_size.x, MIN_WINDOW_SIZE, target_tile_size.x);
            new_pseudo_size.y =
                hyperwm_utils::math::clamp(new_pseudo_size.y, MIN_WINDOW_SIZE, target_tile_size.y);

            target.set_pseudo_size(new_pseudo_size);

            return;
        }

        target.space().resize_target(delta, target.clone(), corner);
    }

    /// Sets the geometry of a target: floats only.
    pub fn set_target_geom(&self, box_: CBox, target: Sp<dyn ITarget>) {
        if !target.floating() {
            return;
        }

        target.space().set_target_geom(box_, target.clone());
    }

    /// Handles the a layout message.
    pub fn layout_msg(&self, sv: &str) -> ErrorResult {
        let monitor = focus_state().monitor();
        // forward to the active workspace
        if !monitor.valid() {
            return config_error(
                "No monitor, can't find ws to target",
                ConfigErrorLevel::Error,
                ConfigErrorCode::NoTarget,
            );
        }

        let ws = if monitor.active_special_workspace.valid() {
            monitor.active_special_workspace.get()
        } else {
            monitor.active_workspace.get()
        };

        if !ws.valid() {
            return config_error(
                "No workspace, can't target",
                ConfigErrorLevel::Error,
                ConfigErrorCode::NoTarget,
            );
        }

        ws.space().layout_msg(sv)
    }

    /// Moves a target by a delta.
    pub fn move_target(&self, delta: Vector2D, target: Sp<dyn ITarget>) {
        if !target.floating() {
            return;
        }

        target.space().move_target(delta, target.clone());
    }

    /// Ends the drag of a target.
    pub fn end_drag_target(&self) -> bool {
        self.drag_state_controller.drag_end()
    }

    /// Switches two targets, optionally preserving the focus (true by default).
    pub fn switch_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>, preserve_focus: bool) {
        if preserve_focus {
            a.swap(b);
            return;
        }

        let is_a_active = focus_state().window() == a.window();
        let is_b_active = focus_state().window() == b.window();

        a.swap(b.clone());

        if is_a_active && b.window().valid() {
            focus_state().full_window_focus(b.window(), FOCUS_REASON_KEYBIND, Sp::null(), false);
        }

        if is_b_active && a.window().valid() {
            focus_state().full_window_focus(a.window(), FOCUS_REASON_KEYBIND, Sp::null(), false);
        }
    }

    /// Moves a target in a direction (the first character of the string), optionally silently.
    pub fn move_in_direction(&self, target: Sp<dyn ITarget>, direction: &str, silent: bool) {
        // An empty direction string panics.
        let dir = from_char(direction.chars().next().expect("basic_string::at"));
        if dir == Direction::Default {
            crate::log!(Err, "invalid direction for moveInDirection: {}", direction);
            return;
        }

        if !target.space().valid() {
            return;
        }

        target
            .space()
            .move_target_in_direction(target.clone(), dir, silent);
    }

    /// The next target to focus in a space.
    pub fn get_next_candidate(&self, space: Sp<Space>, from: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        space.get_next_candidate(from)
    }

    /// Whether the target is reachable.
    pub fn is_reachable(&self, target: Sp<dyn ITarget>) -> bool {
        let _ = target;
        true
    }

    /// Brings a target to the top.
    pub fn bring_target_to_top(&self, target: Sp<dyn ITarget>) {
        if !target.valid() {
            return;
        }

        let group = target.window().grouping().group();
        if group.valid() {
            // grouped, change the current to this window
            group.set_current_window(&target.window());
        }
    }

    /// Predicts the size of a new tiled target.
    pub fn predict_size_for_new_tiled_target(&self) -> Option<Vector2D> {
        let focused_mon = focus_state().monitor();

        if !focused_mon.valid() || !focused_mon.active_workspace.valid() {
            return None;
        }

        if focused_mon.active_special_workspace.valid() {
            return focused_mon
                .active_special_workspace
                .get()
                .space()
                .predict_size_for_new_tiled_target();
        }

        focused_mon
            .active_workspace
            .get()
            .space()
            .predict_size_for_new_tiled_target()
    }

    /// The drag controller.
    pub fn drag_controller(&self) -> &DragStateController {
        &self.drag_state_controller
    }

    /// Performs the snapping of a drag.
    pub fn perform_snap(
        &self,
        source_pos: &mut Vector2D,
        source_size: &mut Vector2D,
        draggingtarget: Sp<dyn ITarget>,
        mode: MouseBindMode,
        corner: i32,
        beginsize: Vector2D,
    ) {
        let draggingwindow = draggingtarget.window();

        if !valid_mapped(&draggingwindow) {
            return;
        }

        thread_local! {
            static SNAPWINDOWGAP: ConfigValue<Integer> = ConfigValue::new("general:snap:window_gap");
            static SNAPMONITORGAP: ConfigValue<Integer> = ConfigValue::new("general:snap:monitor_gap");
            static SNAPBORDEROVERLAP: ConfigValue<Integer> = ConfigValue::new("general:snap:border_overlap");
            static SNAPRESPECTGAPS: ConfigValue<Integer> = ConfigValue::new("general:snap:respect_gaps");
            static PGAPSIN: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_in");
            static PGAPSOUT: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_out");
        }
        let gapsnone = CssGapData {
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
        };

        let snapwindowgap = SNAPWINDOWGAP.with(|v| v.get());
        let snapmonitorgap = SNAPMONITORGAP.with(|v| v.get());
        let snapborderoverlap = SNAPBORDEROVERLAP.with(|v| v.get());
        let snaprespectgaps = SNAPRESPECTGAPS.with(|v| v.get());

        let snap: SnapFn = if mode == MouseBindMode::Move {
            snap_move
        } else {
            snap_resize
        };
        let mut snaps: i32 = 0;

        let extents =
            draggingwindow.get_window_extents_unified(u64::from(RESERVED_EXTENTS | INPUT_EXTENTS));
        let mut source_x = Range {
            start: source_pos.x - extents.top_left.x,
            end: source_pos.x + source_size.x + extents.bottom_right.x,
        };
        let mut source_y = Range {
            start: source_pos.y - extents.top_left.y,
            end: source_pos.y + source_size.y + extents.bottom_right.y,
        };

        if snapwindowgap != 0 {
            let gapsize = snapwindowgap as f64;
            let workspace = draggingwindow.workspace.get();
            let hasfullscreen = workspace.valid()
                && fullscreen_controller().has_fullscreen_workspace(&workspace, true);

            let gapsin = if snaprespectgaps != 0 {
                PGAPSIN.with(|v| v.get())
            } else {
                gapsnone
            };
            let gapsx = (gapsin.left + gapsin.right) as f64;
            let gapsy = (gapsin.top + gapsin.bottom) as f64;

            for other in window_state().windows() {
                if (hasfullscreen && !other.is_allowed_over_fullscreen())
                    || other == draggingwindow
                    || other.workspace.get() != workspace
                    || !other.mapped()
                    || other.backend().traits().override_redirect
                {
                    continue;
                }

                let surf = other.get_window_box_unified(u64::from(RESERVED_EXTENTS));
                let surfbx = Range {
                    start: surf.x - gapsx,
                    end: surf.x + surf.w + gapsx,
                };
                let surfby = Range {
                    start: surf.y - gapsy,
                    end: surf.y + surf.h + gapsy,
                };

                // only snap windows if their ranges overlap in the opposite axis
                if source_y.start <= surfby.end && surfby.start <= source_y.end {
                    if edge_left(corner) && can_snap(source_x.start, surfbx.end, gapsize) {
                        snap(&mut source_x.start, &mut source_x.end, surfbx.end);
                        snaps |= i32::from(SNAP_LEFT);
                    } else if edge_right(corner) && can_snap(source_x.end, surfbx.start, gapsize) {
                        snap(&mut source_x.end, &mut source_x.start, surfbx.start);
                        snaps |= i32::from(SNAP_RIGHT);
                    }
                }
                if source_x.start <= surfbx.end && surfbx.start <= source_x.end {
                    if edge_top(corner) && can_snap(source_y.start, surfby.end, gapsize) {
                        snap(&mut source_y.start, &mut source_y.end, surfby.end);
                        snaps |= i32::from(SNAP_UP);
                    } else if edge_bottom(corner) && can_snap(source_y.end, surfby.start, gapsize) {
                        snap(&mut source_y.end, &mut source_y.start, surfby.start);
                        snaps |= i32::from(SNAP_DOWN);
                    }
                }

                // corner snapping
                if source_x.start == surfbx.end || surfbx.start == source_x.end {
                    let surfy = Range {
                        start: surfby.start + gapsy,
                        end: surfby.end - gapsy,
                    };
                    if edge_top(corner)
                        && (snaps & i32::from(SNAP_UP)) == 0
                        && can_snap(source_y.start, surfy.start, gapsize)
                    {
                        snap(&mut source_y.start, &mut source_y.end, surfy.start);
                        snaps |= i32::from(SNAP_UP);
                    } else if edge_bottom(corner)
                        && (snaps & i32::from(SNAP_DOWN)) == 0
                        && can_snap(source_y.end, surfy.end, gapsize)
                    {
                        snap(&mut source_y.end, &mut source_y.start, surfy.end);
                        snaps |= i32::from(SNAP_DOWN);
                    }
                }
                if source_y.start == surfby.end || surfby.start == source_y.end {
                    let surfx = Range {
                        start: surfbx.start + gapsx,
                        end: surfbx.end - gapsx,
                    };
                    if edge_left(corner)
                        && (snaps & i32::from(SNAP_LEFT)) == 0
                        && can_snap(source_x.start, surfx.start, gapsize)
                    {
                        snap(&mut source_x.start, &mut source_x.end, surfx.start);
                        snaps |= i32::from(SNAP_LEFT);
                    } else if edge_right(corner)
                        && (snaps & i32::from(SNAP_RIGHT)) == 0
                        && can_snap(source_x.end, surfx.end, gapsize)
                    {
                        snap(&mut source_x.end, &mut source_x.start, surfx.end);
                        snaps |= i32::from(SNAP_RIGHT);
                    }
                }
            }
        }

        if snapmonitorgap != 0 {
            let gapsize = snapmonitorgap as f64;
            let extentnone = BoxExtents::default();
            let extentdiff = if snapborderoverlap != 0 {
                extents
            } else {
                extentnone
            };
            let mon = draggingwindow.monitor.lock();

            let gapsout = if snaprespectgaps != 0 {
                PGAPSOUT.with(|v| v.get())
            } else {
                gapsnone
            };
            let work_area = ReservedArea::from_sides(
                gapsout.top as f64,
                gapsout.right as f64,
                gapsout.bottom as f64,
                gapsout.left as f64,
            )
            .apply(&mon.logical_box_minus_reserved());

            let mut mon_x = Range {
                start: work_area.x,
                end: work_area.x + work_area.w,
            };
            let mut mon_y = Range {
                start: work_area.y,
                end: work_area.y + work_area.h,
            };

            let reserved = *mon.reserved_area.borrow();
            let has_left = reserved.left() > 0.0;
            let has_top = reserved.top() > 0.0;
            let has_bottom = reserved.bottom() > 0.0;
            let has_right = reserved.right() > 0.0;

            if edge_left(corner)
                && ((has_left && can_snap(source_x.start, mon_x.start, gapsize)) || {
                    mon_x.start -= reserved.left() + extentdiff.top_left.x;
                    can_snap(source_x.start, mon_x.start, gapsize)
                })
            {
                snap(&mut source_x.start, &mut source_x.end, mon_x.start);
                snaps |= i32::from(SNAP_LEFT);
            }
            if edge_right(corner)
                && ((has_right && can_snap(source_x.end, mon_x.end, gapsize)) || {
                    mon_x.end += reserved.right() + extentdiff.bottom_right.x;
                    can_snap(source_x.end, mon_x.end, gapsize)
                })
            {
                snap(&mut source_x.end, &mut source_x.start, mon_x.end);
                snaps |= i32::from(SNAP_RIGHT);
            }
            if edge_top(corner)
                && ((has_top && can_snap(source_y.start, mon_y.start, gapsize)) || {
                    mon_y.start -= reserved.top() + extentdiff.top_left.y;
                    can_snap(source_y.start, mon_y.start, gapsize)
                })
            {
                snap(&mut source_y.start, &mut source_y.end, mon_y.start);
                snaps |= i32::from(SNAP_UP);
            }
            if edge_bottom(corner)
                && ((has_bottom && can_snap(source_y.end, mon_y.end, gapsize)) || {
                    mon_y.end += reserved.bottom() + extentdiff.bottom_right.y;
                    can_snap(source_y.end, mon_y.end, gapsize)
                })
            {
                snap(&mut source_y.end, &mut source_y.start, mon_y.end);
                snaps |= i32::from(SNAP_DOWN);
            }
        }

        // remove extents from main surface
        source_x = Range {
            start: source_x.start + extents.top_left.x,
            end: source_x.end - extents.bottom_right.x,
        };
        source_y = Range {
            start: source_y.start + extents.top_left.y,
            end: source_y.end - extents.bottom_right.y,
        };

        if mode == MouseBindMode::ResizeForceRatio {
            if (edge_left(corner) && (snaps & i32::from(SNAP_LEFT)) != 0)
                || (edge_right(corner) && (snaps & i32::from(SNAP_RIGHT)) != 0)
            {
                let sizey = (source_x.end - source_x.start) * (beginsize.y / beginsize.x);
                if edge_top(corner) {
                    source_y.start = source_y.end - sizey;
                } else {
                    source_y.end = source_y.start + sizey;
                }
            } else if (edge_top(corner) && (snaps & i32::from(SNAP_UP)) != 0)
                || (edge_bottom(corner) && (snaps & i32::from(SNAP_DOWN)) != 0)
            {
                let sizex = (source_y.end - source_y.start) * (beginsize.x / beginsize.y);
                if edge_left(corner) {
                    source_x.start = source_x.end - sizex;
                } else {
                    source_x.end = source_x.start + sizex;
                }
            }
        }

        *source_pos = Vector2D::new(source_x.start, source_y.start);
        *source_size = Vector2D::new(source_x.end - source_x.start, source_y.end - source_y.start);
    }

    /// Recalculates a monitor for a reason.
    pub fn recalculate_monitor(&self, m: MonitorSp, reason: RecalculateMonitorReason) {
        if m.active_special_workspace.valid() {
            m.active_special_workspace
                .get()
                .space()
                .recalculate(recalc_monitor_reason_to_recalc_reason(reason));
        }

        if m.active_workspace.valid() {
            m.active_workspace
                .get()
                .space()
                .recalculate(recalc_monitor_reason_to_recalc_reason(reason));
        }
    }

    /// Invalidates the geometries of a monitor.
    pub fn invalidate_monitor_geometries(&self, m: MonitorSp) {
        for ws in workspace_state().workspaces() {
            let ws = ws.lock();
            if ws.valid() && ws.monitor.get() == m {
                let space = ws.space();
                space.recheck_work_area();
                space.recalculate(RecalculateReason::InvalidateMonitorGeometries);
            }
        }
    }
}

global!(
    /// The layout manager.
    pub static G_LAYOUT_MANAGER: LayoutManager
);
