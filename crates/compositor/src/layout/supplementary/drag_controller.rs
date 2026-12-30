// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The private members other than the target live in one `Mut<DragState>` (a plain value struct), each read or written in one statement.
// The function-local state of `mouse_move` (the timers and the total milliseconds) is held in thread-locals; time is measured with `std::time::Instant`.
// The renderer's most-Hz monitor is read through `G_RENDERER.try_pin()` (no renderer installed, as in tests: 60 Hz).
// `check_input_on_decorations` takes the dragged window as `Rc<dyn Any>`.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::SignalT;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::state::focus_state::{FOCUS_REASON_DESKTOP_STATE_CHANGE, focus_state};
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS, WindowUpdateSource, valid_mapped,
};
use crate::helpers::math::math::VECTOR2D_MAX;
use crate::layout::layout_manager::{
    CORNER_BOTTOMLEFT, CORNER_BOTTOMRIGHT, CORNER_NONE, CORNER_TOPLEFT, CORNER_TOPRIGHT,
    G_LAYOUT_MANAGER, RectCorner, edge_bottom, edge_left, edge_right, edge_top,
};
use crate::layout::target::target::{ITarget, TARGET_UPDATE_NONE};
use crate::macros::MIN_WINDOW_SIZE;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenMutationContext};
use crate::managers::input::input_manager::{G_INPUT_MANAGER, MouseBindMode};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::pointer::cursor::cursor_shape_override_controller::{
    CursorShapeOverrideGroup, override_controller,
};
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::InputType;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_config::shared::types::Integer;

/// The events of the drag controller.
#[derive(Default)]
pub struct DragStateControllerEvents {
    pub motion: SignalT<()>,
    pub ended: SignalT<()>,
}

/// The private members of the drag controller other than the target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragState {
    pub drag_mode: MouseBindMode,
    pub was_dragging_window: bool,
    pub drag_threshold_reached: bool,
    pub dragging_tiled: bool,
    pub exclusive_device_grab: bool,
    pub mouse_move_event_count: i32,
    pub drag_hotspot: Vector2D,
    pub begin_drag_xy: Vector2D,
    pub begin_drag_untransformed_xy: Vector2D,
    pub last_drag_xy: Vector2D,
    pub begin_drag_position_xy: Vector2D,
    pub begin_drag_size_xy: Vector2D,
    pub dragging_window_original_float_size: Vector2D,
    pub grabbed_corner: RectCorner,
    pub forced_grabbed_corner: Option<RectCorner>,
}

impl Default for DragState {
    fn default() -> Self {
        DragState {
            drag_mode: MouseBindMode::Invalid,
            was_dragging_window: false,
            drag_threshold_reached: false,
            dragging_tiled: false,
            exclusive_device_grab: false,
            mouse_move_event_count: 0,
            drag_hotspot: Vector2D::default(),
            begin_drag_xy: Vector2D::default(),
            begin_drag_untransformed_xy: Vector2D::default(),
            last_drag_xy: Vector2D::default(),
            begin_drag_position_xy: Vector2D::default(),
            begin_drag_size_xy: Vector2D::default(),
            dragging_window_original_float_size: Vector2D::default(),
            grabbed_corner: CORNER_NONE,
            forced_grabbed_corner: None,
        }
    }
}

/// The drag state controller: contains logic to begin
/// and end a drag, which shouldn't be part of the layout's job. It's stuff
/// like toggling float when dragging tiled, remembering sizes, checking
/// deltas, etc.
#[derive(Default)]
pub struct DragStateController {
    /// The events.
    pub events: DragStateControllerEvents,
    /// The dragged target.
    target: Mut<Wp<dyn ITarget>>,
    /// The other private members.
    state: Mut<DragState>,
}

impl Object for DragStateController {}
hyperwm_utils::impl_castable!(DragStateController);

/// Whether the mode is a resize mode.
fn is_resize_mode(mode: MouseBindMode) -> bool {
    mode == MouseBindMode::Resize
        || mode == MouseBindMode::ResizeForceRatio
        || mode == MouseBindMode::ResizeBlockRatio
}

/// The cursor for a resize edge.
fn cursor_for_resize_edge(edge: RectCorner) -> &'static str {
    let edge = i32::from(edge);
    if edge_top(edge) && edge_left(edge) {
        return "nw-resize";
    }
    if edge_top(edge) && edge_right(edge) {
        return "ne-resize";
    }
    if edge_bottom(edge) && edge_right(edge) {
        return "se-resize";
    }
    if edge_bottom(edge) && edge_left(edge) {
        return "sw-resize";
    }
    if edge_top(edge) {
        return "n-resize";
    }
    if edge_bottom(edge) {
        return "s-resize";
    }
    if edge_left(edge) {
        return "w-resize";
    }
    if edge_right(edge) {
        return "e-resize";
    }

    "se-resize"
}

/// Sets the client resizing state of a target.
fn set_client_resizing_state(target: &Sp<dyn ITarget>, resizing: bool) {
    if !target.valid() || !target.window().valid() {
        return;
    }

    target.window().backend().set_resizing(resizing);
}

/// The mouse coordinates of the input manager.
fn mouse_coords() -> Vector2D {
    G_INPUT_MANAGER.pin().get_mouse_coords_internal()
}

/// The untransformed position of the pointer.
fn untransformed_position() -> Vector2D {
    crate::pointer::pointer_manager::mgr()
        .pin()
        .untransformed_position()
}

impl DragStateController {
    /// The target.
    pub fn target(&self) -> Sp<dyn ITarget> {
        self.target.lock()
    }

    /// The mode.
    pub fn mode(&self) -> MouseBindMode {
        self.state.borrow().drag_mode
    }

    /// Whether a window was being dragged.
    pub fn was_dragging_window(&self) -> bool {
        self.state.borrow().was_dragging_window
    }

    /// Whether the drag threshold was reached.
    pub fn drag_threshold_reached(&self) -> bool {
        self.state.borrow().drag_threshold_reached
    }

    /// Resets the drag threshold.
    pub fn reset_drag_threshold_reached(&self) {
        self.state.borrow_mut().drag_threshold_reached = false;
    }

    /// Whether a tiled target is being dragged.
    pub fn dragging_tiled(&self) -> bool {
        self.state.borrow().dragging_tiled
    }

    /// Whether the device grab is exclusive.
    pub fn exclusive_device_grab(&self) -> bool {
        self.state.borrow().exclusive_device_grab && !self.target.expired()
    }

    /// Tries to pick up the window for dragging:
    /// updates drag related variables and floats the window if the threshold is
    /// reached. Returns true to reject.
    pub fn update_drag_window(&self) -> bool {
        let draggingtarget = self.target.lock();
        let was_fullscreen = if draggingtarget.window().valid() {
            fullscreen_controller().is_fullscreen(&draggingtarget.window())
        } else {
            false
        };
        thread_local! {
            static PDRAGCENTER: ConfigValue<bool> = ConfigValue::new("binds:drag_center_window");
        }

        // geometry before we un-fullscreen / untile, needed to map the grab point onto the new window
        let pre_drag_box = draggingtarget.position();

        // places the window under the cursor after its geometry changed. Without drag_center_window, the
        // grab point keeps its relative position: grabbing 80% across the fullscreen surface leaves the
        // cursor 80% across the restored window
        let mapdraghotspot = |target: &Sp<dyn ITarget>, old_box: &CBox| {
            let mousecoords = mouse_coords();
            let newsize = target.position().size();
            let oldsize = old_box.size();

            let hotspot = if PDRAGCENTER.with(|v| v.get()) {
                newsize / 2.0
            } else {
                let rel = Vector2D::new(
                    if oldsize.x > 0.0 {
                        (mousecoords.x - old_box.pos().x) / oldsize.x
                    } else {
                        0.5
                    },
                    if oldsize.y > 0.0 {
                        (mousecoords.y - old_box.pos().y) / oldsize.y
                    } else {
                        0.5
                    },
                );

                rel.clamp(&Vector2D::new(0.0, 0.0), &Vector2D::new(1.0, 1.0)) * newsize
            };
            self.state.borrow_mut().drag_hotspot = hotspot;

            target.set_position_global_box(
                CBox::from_pos_size(mousecoords - hotspot, newsize),
                TARGET_UPDATE_NONE,
            );
        };

        if self.state.borrow().drag_threshold_reached {
            if was_fullscreen {
                crate::log!(Debug, "Dragging a fullscreen window");
                fullscreen_controller().set_fullscreen_mode_full(
                    &draggingtarget.window(),
                    Some(FullscreenMode::None),
                    None,
                    None,
                    FullscreenMutationContext::Normal,
                );
            }

            let pworkspace = draggingtarget.workspace();
            let draggingwindow = draggingtarget.window();

            if fullscreen_controller().has_fullscreen_workspace(&pworkspace, true)
                && (!draggingtarget.floating() || !draggingwindow.is_allowed_over_fullscreen())
            {
                crate::log!(
                    Debug,
                    "Rejecting drag on a fullscreen workspace. (window under fullscreen)"
                );
                self.drag_end();
                return true;
            }
        }

        self.state.borrow_mut().dragging_tiled = false;
        self.state.borrow_mut().dragging_window_original_float_size =
            draggingtarget.last_floating_size();

        let threshold_reached = self.state.borrow().drag_threshold_reached;
        if was_fullscreen && draggingtarget.floating() && threshold_reached {
            mapdraghotspot(&draggingtarget, &pre_drag_box);
        } else if !draggingtarget.floating() && self.state.borrow().drag_mode == MouseBindMode::Move
        {
            let minsize = draggingtarget
                .min_size()
                .unwrap_or(Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE));
            draggingtarget.remember_floating_size(
                (draggingtarget.position().size() * 0.8489)
                    .clamp(&minsize, &Vector2D::default())
                    .floor(),
            );

            if threshold_reached {
                G_LAYOUT_MANAGER
                    .pin()
                    .change_floating_mode(draggingtarget.clone());
                self.state.borrow_mut().dragging_tiled = true;

                mapdraghotspot(&draggingtarget, &pre_drag_box);
            }
        }

        let drag_original_box = draggingtarget.position();

        let begin_drag_xy = mouse_coords();
        let begin_drag_untransformed_xy = untransformed_position();
        let mut st = self.state.borrow_mut();
        st.begin_drag_xy = begin_drag_xy;
        st.begin_drag_untransformed_xy = begin_drag_untransformed_xy;
        st.begin_drag_position_xy = drag_original_box.pos();
        st.begin_drag_size_xy = drag_original_box.size();
        st.last_drag_xy = st.begin_drag_xy;
        st.drag_hotspot = st.begin_drag_xy - st.begin_drag_position_xy;
        drop(st);

        false
    }

    /// Begins a drag of a target in a mode, with an optional forced edge and
    /// whether the device grab is exclusive.
    pub fn drag_begin(
        &self,
        target: Sp<dyn ITarget>,
        mode: MouseBindMode,
        forced_edge: Option<RectCorner>,
        exclusive_device_grab: bool,
    ) {
        self.target.set(target.downgrade());
        {
            let mut st = self.state.borrow_mut();
            st.drag_mode = mode;
            st.dragging_tiled = false;
            st.forced_grabbed_corner = forced_edge;
            st.exclusive_device_grab = exclusive_device_grab;
            st.grabbed_corner = CORNER_NONE;
        }

        let draggingtarget = self.target.lock();
        thread_local! {
            static PDRAGTHRESHOLD: ConfigValue<Integer> = ConfigValue::new("binds:drag_threshold");
            static RESIZECORNER: ConfigValue<Integer> = ConfigValue::new("general:resize_corner");
        }

        {
            let mut st = self.state.borrow_mut();
            st.mouse_move_event_count = 1;
            st.begin_drag_size_xy = Vector2D::default();
        }

        // Window will be floating. Let's check if it's valid. It should be, but I don't like crashing.
        if !valid_mapped(&draggingtarget.window()) {
            crate::log!(Err, "Dragging attempted on an invalid window (not mapped)");
            self.drag_end();
            return;
        }

        if !draggingtarget.workspace().valid() {
            crate::log!(
                Err,
                "Dragging attempted on an invalid window (no workspace)"
            );
            self.drag_end();
            return;
        }

        // Try to pick up dragged window now if drag_threshold is disabled
        // or at least update dragging related variables for the cursors
        self.state.borrow_mut().drag_threshold_reached = PDRAGTHRESHOLD.with(|v| v.get()) <= 0;
        if self.update_drag_window() {
            return;
        }

        // get the grab corner
        let resizecorner = RESIZECORNER.with(|v| v.get());
        let st = *self.state.borrow();
        let set_override = |name: &str| {
            override_controller().set_override(name, CursorShapeOverrideGroup::SpecialAction);
        };
        let grabbed_corner;
        if let Some(forced) = st.forced_grabbed_corner.filter(|c| *c != CORNER_NONE) {
            grabbed_corner = forced;
            set_override(cursor_for_resize_edge(grabbed_corner));
        } else if resizecorner != 0 && resizecorner <= 4 && draggingtarget.floating() {
            match resizecorner {
                1 => {
                    grabbed_corner = CORNER_TOPLEFT;
                    set_override("nw-resize");
                }
                2 => {
                    grabbed_corner = CORNER_TOPRIGHT;
                    set_override("ne-resize");
                }
                3 => {
                    grabbed_corner = CORNER_BOTTOMRIGHT;
                    set_override("se-resize");
                }
                _ => {
                    grabbed_corner = CORNER_BOTTOMLEFT;
                    set_override("sw-resize");
                }
            }
        } else if st.begin_drag_xy.x < st.begin_drag_position_xy.x + st.begin_drag_size_xy.x / 2.0 {
            if st.begin_drag_xy.y < st.begin_drag_position_xy.y + st.begin_drag_size_xy.y / 2.0 {
                grabbed_corner = CORNER_TOPLEFT;
                set_override("nw-resize");
            } else {
                grabbed_corner = CORNER_BOTTOMLEFT;
                set_override("sw-resize");
            }
        } else if st.begin_drag_xy.y < st.begin_drag_position_xy.y + st.begin_drag_size_xy.y / 2.0 {
            grabbed_corner = CORNER_TOPRIGHT;
            set_override("ne-resize");
        } else {
            grabbed_corner = CORNER_BOTTOMRIGHT;
            set_override("se-resize");
        }
        self.state.borrow_mut().grabbed_corner = grabbed_corner;

        let drag_mode = self.state.borrow().drag_mode;
        if !is_resize_mode(drag_mode) {
            set_override("grabbing");
        }

        if self.state.borrow().exclusive_device_grab {
            G_SEAT_MANAGER
                .pin()
                .set_pointer_focus(Sp::null(), &Vector2D::default());
        }

        draggingtarget.damage_entire();

        crate::keybinds::manager::ensure_mgr()
            .pin()
            .shadow_binds(None, &Sp::null());

        if draggingtarget.window().valid() {
            focus_state()
                .raw_window_focus(draggingtarget.window(), FOCUS_REASON_DESKTOP_STATE_CHANGE);
            window_state().raise(&draggingtarget.window());
        }

        if is_resize_mode(drag_mode) {
            set_client_resizing_state(&draggingtarget, true);
        }
    }

    /// Ends the drag.
    pub fn drag_end(&self) -> bool {
        let dragging_target = self.target.lock();

        if !dragging_target.valid() {
            return false;
        }

        // The rest of the body is `drag_end_body`, and `ended` fires after it on every path.
        let ret = self.drag_end_body(dragging_target);
        self.events.ended.emit(());
        ret
    }

    /// The body of `drag_end` after the guard.
    fn drag_end_body(&self, mut dragging_target: Sp<dyn ITarget>) -> bool {
        self.state.borrow_mut().mouse_move_event_count = 1;

        if !valid_mapped(&dragging_target.window()) {
            if dragging_target.window().valid() {
                override_controller().unset_override(CursorShapeOverrideGroup::SpecialAction);
                self.target.reset();
            }
            let mut st = self.state.borrow_mut();
            st.drag_mode = MouseBindMode::Invalid;
            st.exclusive_device_grab = false;
            st.forced_grabbed_corner = None;
            return true;
        }

        override_controller().unset_override(CursorShapeOverrideGroup::SpecialAction);
        self.target.reset();
        self.state.borrow_mut().was_dragging_window = true;

        if self.state.borrow().drag_mode == MouseBindMode::Move && dragging_target.window().valid()
        {
            dragging_target.damage_entire();

            let dragging_window = dragging_target.window();

            let mousecoords = mouse_coords();
            let p_window = view_state().hit_test().window_at(
                mousecoords,
                RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                dragging_window.clone(),
            );

            if p_window.valid() {
                if p_window.presentation().check_input_on_decorations_data(
                    InputType::DragEnd,
                    mousecoords,
                    Some(Rc::new(dragging_window.clone()) as Rc<dyn Any>),
                ) {
                    let mut st = self.state.borrow_mut();
                    st.was_dragging_window = false;
                    st.drag_mode = MouseBindMode::Invalid;
                    st.exclusive_device_grab = false;
                    st.forced_grabbed_corner = None;
                    return true;
                }

                let floatedintotiled =
                    !p_window.is_floating() && !self.state.borrow().dragging_tiled;
                thread_local! {
                    static PDRAGINTOGROUP: ConfigValue<Integer> = ConfigValue::new("group:drag_into_group");
                }

                let group = p_window.grouping().group();
                if group.valid()
                    && dragging_window.grouping().can_be_grouped_into(&group)
                    && PDRAGINTOGROUP.with(|v| v.get()) == 1
                    && !floatedintotiled
                {
                    group.add(&dragging_window, None);
                    // fix the draggingTarget, now it's DRAGGING_WINDOW
                    dragging_target = upcast!(dragging_window.window_target(), dyn ITarget);
                }
            }
        }

        let w = dragging_target.window();
        if w.valid() {
            w.effects().reset_motion_blur();
            w.presentation().clear_floating_offset();
        }

        if self.state.borrow().dragging_tiled {
            // make sure to check if we are floating because drag into group could make us tiled already
            if dragging_target.floating() {
                G_LAYOUT_MANAGER
                    .pin()
                    .change_floating_mode(dragging_target.clone());
            }

            dragging_target
                .remember_floating_size(self.state.borrow().dragging_window_original_float_size);
        }

        dragging_target.damage_entire();

        G_LAYOUT_MANAGER
            .pin()
            .set_target_geom(dragging_target.position(), dragging_target.clone());

        focus_state().full_window_focus(
            dragging_target.window(),
            FOCUS_REASON_DESKTOP_STATE_CHANGE,
            Sp::null(),
            false,
        );

        self.state.borrow_mut().was_dragging_window = false;
        if is_resize_mode(self.state.borrow().drag_mode) {
            set_client_resizing_state(&dragging_target, false);
        }

        let mut st = self.state.borrow_mut();
        st.drag_mode = MouseBindMode::Invalid;
        st.exclusive_device_grab = false;
        st.dragging_tiled = false;
        st.forced_grabbed_corner = None;
        true
    }

    /// Handles the a mouse move during a drag.
    pub fn mouse_move(&self, mouse_pos: Vector2D) {
        if self.target.expired() {
            return;
        }

        let draggingtarget = self.target.lock();
        thread_local! {
            static PDRAGTHRESHOLD: ConfigValue<Integer> = ConfigValue::new("binds:drag_threshold");
            static SNAPENABLED: ConfigValue<Integer> = ConfigValue::new("general:snap:enabled");
            static TIMER: Cell<Instant> = Cell::new(Instant::now());
            static MSTIMER: Cell<Instant> = Cell::new(TIMER.with(Cell::get));
            static TOTAL_MS: Cell<i32> = const { Cell::new(0) };
        }

        // Window invalid or drag begin size 0,0 meaning we rejected it.
        if !valid_mapped(&draggingtarget.window())
            || self.state.borrow().begin_drag_size_xy == Vector2D::default()
        {
            self.drag_end();
            return;
        }

        // Yoink dragged window here instead if using drag_threshold and it has been reached
        let pdragthreshold = PDRAGTHRESHOLD.with(|v| v.get());
        if pdragthreshold > 0 && !self.state.borrow().drag_threshold_reached {
            let st = *self.state.borrow();
            if st
                .begin_drag_untransformed_xy
                .distance_sq(&untransformed_position())
                <= (pdragthreshold as f64).powi(2)
                && st.begin_drag_xy == st.last_drag_xy
            {
                return;
            }
            self.state.borrow_mut().drag_threshold_reached = true;
            if self.update_drag_window() {
                return;
            }
            self.events.motion.emit(());
        }

        let st = *self.state.borrow();
        let delta = Vector2D::new(
            mouse_pos.x - st.begin_drag_xy.x,
            mouse_pos.y - st.begin_drag_xy.y,
        );
        let tickdelta = Vector2D::new(
            mouse_pos.x - st.last_drag_xy.x,
            mouse_pos.y - st.last_drag_xy.y,
        );

        let snapenabled = SNAPENABLED.with(|v| v.get());

        let now = Instant::now();
        let timerdelta = now.duration_since(TIMER.with(Cell::get)).as_millis() as i64;
        let msdelta = now.duration_since(MSTIMER.with(Cell::get)).as_millis() as i64;
        let most_hz_monitor = G_RENDERER
            .try_pin()
            .map(|r| r.most_hz_monitor())
            .unwrap_or_default();
        let msmonitor = 1000.0
            / if most_hz_monitor.valid() {
                f64::from(most_hz_monitor.refresh_rate.get())
            } else {
                60.0
            };
        let mut can_skip_update = true;

        MSTIMER.with(|t| t.set(Instant::now()));

        if st.mouse_move_event_count == 1 {
            TOTAL_MS.with(|t| t.set(0));
        }

        if msmonitor > 16.0 {
            let total_ms = TOTAL_MS.with(Cell::get);
            let add = if (msdelta as f64) < msmonitor {
                msdelta as f64
            } else {
                (f64::from(total_ms) * 1.0 / f64::from(st.mouse_move_event_count)).round()
            };
            TOTAL_MS.with(|t| t.set((f64::from(total_ms) + add) as i32));
            self.state.borrow_mut().mouse_move_event_count += 1;

            // check if time-window is enough to skip update on 60hz monitor
            let total_ms = TOTAL_MS.with(Cell::get);
            can_skip_update =
                hyperwm_utils::math::clamp(msmonitor - timerdelta as f64, 0.0, msmonitor)
                    > f64::from(total_ms) * 1.0
                        / f64::from(self.state.borrow().mouse_move_event_count);
        }

        if (tickdelta.x.abs() < 1.0 && tickdelta.y.abs() < 1.0)
            || ((timerdelta as f64) < msmonitor
                && can_skip_update
                && st.drag_mode != MouseBindMode::Move)
        {
            return;
        }

        TIMER.with(|t| t.set(Instant::now()));

        self.state.borrow_mut().last_drag_xy = mouse_pos;

        draggingtarget.damage_entire();

        let motionwindow = draggingtarget.window();
        let trackmotion = valid_mapped(&motionwindow);
        let mut previous_full = CBox::default();

        if trackmotion {
            previous_full = motionwindow.get_full_window_bounding_box();
        }

        let st = *self.state.borrow();
        if st.drag_mode == MouseBindMode::Move {
            let mut new_pos = mouse_pos - st.drag_hotspot;
            let mut new_size = draggingtarget.position().size();

            if snapenabled != 0 && !st.dragging_tiled {
                G_LAYOUT_MANAGER.pin().perform_snap(
                    &mut new_pos,
                    &mut new_size,
                    draggingtarget.clone(),
                    MouseBindMode::Move,
                    -1,
                    st.begin_drag_size_xy,
                );
            }

            new_pos = new_pos.round();

            draggingtarget.set_position_global_box(
                CBox::from_pos_size(new_pos, new_size),
                TARGET_UPDATE_NONE,
            );
            draggingtarget.warp_position_size();
        } else if is_resize_mode(st.drag_mode) {
            if draggingtarget.floating() {
                let mut minsize = draggingtarget
                    .min_size()
                    .unwrap_or(Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE));
                let mut maxsize = draggingtarget.max_size().unwrap_or(VECTOR2D_MAX);

                let mut new_size = st.begin_drag_size_xy;
                let mut new_pos = st.begin_drag_position_xy;

                let corner = i32::from(st.grabbed_corner);
                if edge_right(corner) {
                    new_size.x += delta.x;
                } else if edge_left(corner) {
                    new_size.x -= delta.x;
                }

                if edge_bottom(corner) {
                    new_size.y += delta.y;
                } else if edge_top(corner) {
                    new_size.y -= delta.y;
                }

                let mut mode = st.drag_mode;
                let window = draggingtarget.window();
                if window.valid()
                    && window
                        .rule_applicator
                        .keep_aspect_ratio()
                        .borrow()
                        .value_or_default()
                    && mode != MouseBindMode::ResizeBlockRatio
                {
                    mode = MouseBindMode::ResizeForceRatio;
                }

                if st.begin_drag_size_xy.x >= 1.0
                    && st.begin_drag_size_xy.y >= 1.0
                    && mode == MouseBindMode::ResizeForceRatio
                {
                    let ratio = (st.begin_drag_size_xy.y / st.begin_drag_size_xy.x) as f32;
                    let ratio = f64::from(ratio);

                    if minsize.x * ratio > minsize.y {
                        minsize = Vector2D::new(minsize.x, minsize.x * ratio);
                    } else {
                        minsize = Vector2D::new(minsize.y / ratio, minsize.y);
                    }

                    if maxsize.x * ratio < maxsize.y {
                        maxsize = Vector2D::new(maxsize.x, maxsize.x * ratio);
                    } else {
                        maxsize = Vector2D::new(maxsize.y / ratio, maxsize.y);
                    }

                    if new_size.x * ratio > new_size.y {
                        new_size = Vector2D::new(new_size.x, new_size.x * ratio);
                    } else {
                        new_size = Vector2D::new(new_size.y / ratio, new_size.y);
                    }
                }

                new_size = new_size.clamp(&minsize, &maxsize);

                if edge_left(corner) {
                    new_pos.x += (st.begin_drag_size_xy - new_size).x;
                }
                if edge_top(corner) {
                    new_pos.y += (st.begin_drag_size_xy - new_size).y;
                }

                if snapenabled != 0 {
                    G_LAYOUT_MANAGER.pin().perform_snap(
                        &mut new_pos,
                        &mut new_size,
                        draggingtarget.clone(),
                        mode,
                        corner,
                        st.begin_drag_size_xy,
                    );
                    new_size = new_size.clamp(&minsize, &maxsize);
                }

                let mut wb = CBox::from_pos_size(new_pos, new_size);
                wb.round();

                draggingtarget.set_position_global_box(wb, TARGET_UPDATE_NONE);
                draggingtarget.warp_position_size();
            } else {
                G_LAYOUT_MANAGER.pin().resize_target(
                    tickdelta,
                    draggingtarget.clone(),
                    st.grabbed_corner,
                );
                draggingtarget.warp_position_size();
            }
        }

        if trackmotion {
            motionwindow.effects().on_position_update(
                &previous_full,
                &motionwindow.get_full_window_bounding_box(),
                WindowUpdateSource::Mouse,
            );
        }

        // get middle point
        let middle = draggingtarget.position().middle();

        // and check its monitor
        let pmonitor = monitor_state().query().vec(middle).run();

        // If we're resizing a tiled target, don't do this
        if pmonitor.valid() && pmonitor.active_workspace.valid() && draggingtarget.floating() {
            let ws = if pmonitor.active_special_workspace.valid() {
                pmonitor.active_special_workspace.get()
            } else {
                pmonitor.active_workspace.get()
            };
            draggingtarget.assign_to_space(&ws.space(), None);
        }

        draggingtarget.damage_entire();
        self.events.motion.emit(());
    }
}
