// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The constructor's focus listener captures the algorithm through a `Wp` (`make_unique_cyclic`).
// The target data lives in `Sp` with `Mut` fields; the list positions are indices.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::string::var_list2::VarList2;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::{
    ConfigErrorCode, ConfigErrorLevel, ErrorResult, config_error,
};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::state::focus_state::{FOCUS_REASON_DESKTOP_STATE_CHANGE, focus_state};
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::window::window::WindowAlpha;
use crate::event::event_bus::bus;
use crate::helpers::math::direction::Direction;
use crate::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use crate::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use crate::layout::layout_manager::RectCorner;
use crate::layout::space::space::RecalculateReason;
use crate::layout::target::target::{ITarget, TARGET_UPDATE_NONE};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_config::shared::types::Integer;

/// The data of a monocle target.
pub struct MonocleTargetData {
    /// `target`.
    pub target: Mut<Wp<dyn ITarget>>,
    /// The box the layout gave the target.
    pub layout_box: Mut<CBox>,
}

impl MonocleTargetData {
    /// Creates the data of a target.
    pub fn new(t: Sp<dyn ITarget>) -> MonocleTargetData {
        MonocleTargetData {
            target: Mut::new(t.downgrade()),
            layout_box: Mut::new(CBox::default()),
        }
    }
}

impl Object for MonocleTargetData {}
hyperwm_utils::impl_castable!(MonocleTargetData);

/// The monocle algorithm.
pub struct MonocleAlgorithm {
    mode: ModeAlgorithmBase,
    /// The data of the targets.
    target_datas: Mut<Vec<Sp<MonocleTargetData>>>,
    /// The focus listener.
    focus_callback: Mut<ListenerHandle>,
    /// The index of the visible target.
    current_visible_index: Mut<i32>,
}

impl Object for MonocleAlgorithm {
    /// Tears the algorithm down.
    fn destructor(&self) {
        // unhide all windows before destruction
        for data in self.target_datas.snapshot() {
            let target = data.target.lock();
            if !target.valid() {
                continue;
            }

            let window = target.window();
            if window.valid() {
                window.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE, false);
                window
                    .presentation()
                    .alpha(WindowAlpha::Layout)
                    .pin()
                    .assign(1.0);
            }
        }

        self.focus_callback.reset();
    }
}
hyperwm_utils::impl_castable!(MonocleAlgorithm: dyn ITiledAlgorithm, dyn IModeAlgorithm);

impl MonocleAlgorithm {
    /// Creates the algorithm.
    pub fn new(this: &Wp<MonocleAlgorithm>) -> MonocleAlgorithm {
        let s = MonocleAlgorithm {
            mode: ModeAlgorithmBase::new(),
            target_datas: Mut::new(Vec::new()),
            focus_callback: Mut::new(Sp::null()),
            current_visible_index: Mut::new(0),
        };

        // hook into focus changes to bring focused window to front
        let this = this.clone();
        s.focus_callback.set(
            bus()
                .events
                .window
                .active
                .listen(move |(p_window, _reason)| {
                    if !p_window.valid() {
                        return;
                    }

                    if !p_window.workspace.get().visible() {
                        return;
                    }

                    let target = p_window.layout_target();
                    if !target.valid() {
                        return;
                    }

                    this.pin().focus_target_update(target);
                }),
        );

        s
    }

    /// Creates the algorithm, with the base set up once the
    /// algorithm is held.
    pub fn create() -> Up<MonocleAlgorithm> {
        let algo = make_unique_cyclic(MonocleAlgorithm::new);
        algo.mode
            .init(upcast!(algo.downgrade(), dyn IModeAlgorithm));
        algo
    }

    /// The factory the workspace algorithm matcher registers under
    /// "monocle".
    pub fn create_tiled() -> Up<dyn ITiledAlgorithm> {
        upcast!(MonocleAlgorithm::create(), dyn ITiledAlgorithm)
    }

    /// The data of a target.
    fn data_for(&self, t: &Sp<dyn ITarget>) -> Sp<MonocleTargetData> {
        self.target_datas
            .find(|data| data.target.lock() == *t)
            .unwrap_or_default()
    }

    /// Cycles to the next target.
    fn cycle_next(&self) {
        if self.target_datas.is_empty() {
            return;
        }

        self.current_visible_index
            .set((self.current_visible_index.get() + 1) % self.target_datas.len() as i32);
        self.update_visible();
    }

    /// Cycles to the previous target.
    fn cycle_prev(&self) {
        if self.target_datas.is_empty() {
            return;
        }

        self.current_visible_index
            .set(self.current_visible_index.get() - 1);
        if self.current_visible_index.get() < 0 {
            self.current_visible_index
                .set(self.target_datas.len() as i32 - 1);
        }
        self.update_visible();
    }

    /// Updates the visible target when the focus changes.
    fn focus_target_update(&self, target: Sp<dyn ITarget>) {
        let Some(new_index) = self
            .target_datas
            .position(|data| data.target.lock() == target)
        else {
            return;
        };

        if self.current_visible_index.get() != new_index as i32 {
            self.current_visible_index.set(new_index as i32);
            self.update_visible();
        }
    }

    /// Updates which target is visible.
    fn update_visible(&self) {
        self.recalculate(RecalculateReason::Unknown);

        let visible_target = self.get_visible_target();
        if !visible_target.valid() {
            return;
        }

        let window = visible_target.window();
        if !window.valid() {
            return;
        }

        focus_state().full_window_focus(
            window,
            FOCUS_REASON_DESKTOP_STATE_CHANGE,
            Sp::null(),
            false,
        );
    }

    /// The visible target.
    fn get_visible_target(&self) -> Sp<dyn ITarget> {
        let index = self.current_visible_index.get();
        if index < 0 || index >= self.target_datas.len() as i32 {
            return Sp::null();
        }

        self.target_datas.at(index as usize).target.lock()
    }
}

impl IModeAlgorithm for MonocleAlgorithm {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }

    fn new_target(&self, target: Sp<dyn ITarget>) {
        let data = make_shared(MonocleTargetData::new(target));
        self.target_datas.push(data);

        self.current_visible_index
            .set(self.target_datas.len() as i32 - 1);

        self.recalculate(RecalculateReason::Unknown);
    }

    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        let _ = focal_point;
        self.new_target(target);
    }

    fn remove_target(&self, target: Sp<dyn ITarget>) {
        let Some(index) = self
            .target_datas
            .position(|data| data.target.lock() == target)
        else {
            return;
        };

        // unhide window when removing from monocle layout
        let window = target.window();
        if window.valid() {
            window.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE, false);
            window
                .presentation()
                .alpha(WindowAlpha::Layout)
                .pin()
                .assign(1.0);
        }

        let removed = self.target_datas.remove(index);
        drop(removed);

        if self.target_datas.is_empty() {
            self.current_visible_index.set(0);
            return;
        }

        // try to use the last window in history if we can
        let history =
            window_tracker().history_for_workspace(&self.mode.parent.pin().space().workspace());
        for history_window in history.iter().rev() {
            let history_target = history_window.pin().layout_target();
            let Some(found) = self
                .target_datas
                .position(|d| d.target.get() == history_target)
            else {
                continue;
            };

            // we found a historical target, use that first
            self.current_visible_index.set(found as i32);

            self.recalculate(RecalculateReason::Unknown);

            return;
        }

        // if we didn't find history, fall back to last

        let index = index as i32;
        if self.current_visible_index.get() >= self.target_datas.len() as i32 {
            self.current_visible_index
                .set(self.target_datas.len() as i32 - 1);
        } else if index <= self.current_visible_index.get() && self.current_visible_index.get() > 0
        {
            self.current_visible_index
                .set(self.current_visible_index.get() - 1);
        }

        self.recalculate(RecalculateReason::Unknown);
    }

    fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        // monocle layout doesn't support manual resizing, all windows are fullscreen
        let _ = (delta, target, corner);
    }

    fn recalculate(&self, reason: RecalculateReason) {
        let _ = reason;
        let parent = self.mode.parent.lock();
        if self.target_datas.is_empty() || !parent.valid() || !parent.space().valid() {
            return;
        }

        // Avoid further pos recalc if in fullscreen
        if fullscreen_controller().has_fullscreen_workspace(&parent.space().workspace(), true) {
            self.mode
                .default_fullscreen_handler
                .pin()
                .sync_target_size_and_position();
            return;
        }

        for i in 0..self.target_datas.len() {
            let data = self.target_datas.at(i);
            let target = data.target.lock();
            if !target.valid() || !target.window().valid() {
                continue;
            }

            let window = target.window();
            let space = parent.space();

            // Adjust visibility before setting pos so workspace rules like w[tv1] get the correct number of visible windows
            let should_be_visible = i as i32 == self.current_visible_index.get();
            window.set_input_blocked(
                FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE,
                !should_be_visible,
            );
            window
                .presentation()
                .alpha(WindowAlpha::Layout)
                .pin()
                .assign(if should_be_visible { 1.0 } else { 0.0 });

            // Need to update work area for the above change to take affect on work area dimensions
            space.recheck_work_area();
            let work_area = parent.space().work_area(false);
            data.layout_box.set(work_area);
            target.set_position_global_box(work_area, TARGET_UPDATE_NONE);
        }
    }

    fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        let node_a = self.data_for(&a);
        let node_b = self.data_for(&b);

        if node_a.valid() {
            node_a.target.set(b.downgrade());
        }
        if node_b.valid() {
            node_b.target.set(a.downgrade());
        }

        self.recalculate(RecalculateReason::Unknown);
    }

    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        let _ = silent;
        thread_local! {
            static PMONITORFALLBACK: ConfigValue<Integer> = ConfigValue::new("binds:window_direction_monitor_fallback");
        }

        if PMONITORFALLBACK.with(|v| v.get()) == 0 {
            return; // noop
        }

        // try to find a monitor in the specified direction, thats the logical thing
        if !t.valid() || !t.space().valid() || !t.space().workspace().valid() {
            return;
        }

        let pmonitor = t.space().workspace().monitor.lock();
        let pmonindir = monitor_state()
            .query()
            .relative_to(pmonitor.clone())
            .in_direction(dir)
            .run();

        // if we found a monitor, move the window there
        if pmonindir.valid() && pmonindir != pmonitor {
            let targetws = pmonindir.active_workspace.get();

            if t.window().valid() {
                t.window().presentation().set_animations_to_move();
            }

            t.assign_to_space(&targetws.space(), self.focal_point_for_dir(t.clone(), dir));
        }
    }

    fn layout_msg(&self, sv: &str) -> ErrorResult {
        let vars = VarList2::new_str(sv, 0, 's', false, true);

        if vars.size() < 1 {
            return config_error(
                "layoutmsg requires at least 1 argument",
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            );
        }

        let command = vars.get(0);

        if command == "cyclenext" {
            self.cycle_next();
            return Ok(());
        } else if command == "cycleprev" {
            self.cycle_prev();
            return Ok(());
        }

        config_error(
            format!("Unknown monocle layoutmsg: {}", command),
            ConfigErrorLevel::Error,
            ConfigErrorCode::InvalidArgument,
        )
    }

    fn predict_size_for_new_target(&self) -> Option<Vector2D> {
        let work_area = self.mode.parent.pin().space().work_area(false);
        Some(work_area.size())
    }
}

impl ITiledAlgorithm for MonocleAlgorithm {
    fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        if self.target_datas.is_empty() {
            return Sp::null();
        }

        let Some(it) = self.target_datas.position(|data| data.target.lock() == old) else {
            let index = self.current_visible_index.get();
            if index >= 0 && index < self.target_datas.len() as i32 {
                return self.target_datas.at(index as usize).target.lock();
            }
            return Sp::null();
        };

        let mut next = it + 1;
        if next == self.target_datas.len() {
            next = 0;
        }

        self.target_datas.at(next).target.lock()
    }

    /// HyperWM (docs/OVERVIEW.md section 13.2 item 3): monocle's cycle order, the order
    /// `cyclenext` walks (the order of the target data).
    fn window_order(&self) -> Option<Vec<Sp<dyn ITarget>>> {
        Some(
            self.target_datas
                .snapshot()
                .iter()
                .map(|data| data.target.lock())
                .filter(|target| target.valid())
                .collect(),
        )
    }
}
