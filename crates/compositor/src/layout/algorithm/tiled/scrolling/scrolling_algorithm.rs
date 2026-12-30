// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.
//
// `add`, `add_after`, `add_data` and `add_data_after` add a target or its data to a column (optionally after an index); the target size accessors by data are `get_target_size_for`/`set_target_size_for`; `ScrollingData::add`/`add_after` add a column.
// The algorithm reference of the scrolling data is a `Wp`; the algorithm is made by `ScrollingAlgorithm::create()` (`make_unique_cyclic`), which hands the held algorithm to the `IModeAlgorithm` base and to the fullscreen handler once it is in its `Up`.
// The fullscreen handler is a `Mut<Up<..>>` so the algorithm's destructor can destroy it while the algorithm can still be reached.
// The config values are module-level thread-locals bound to the scrolling options.
// `next`/`prev` of a column on an empty column return null.

use hyperwm_utils::math::misc::clamp;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_unique, make_unique_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::string::{VarList, stof};
use hyperwm_utils::upcast;
use hyperwm_utils::utils::scope_guard::ScopeGuard;

use hyperwm_config::shared::complex::complex_data_types::CssGapData;

use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::{
    ConfigErrorCode, ConfigErrorLevel, ErrorResult, config_error,
};
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::state::focus_state::{
    FOCUS_REASON_CLICK_DOWN, FOCUS_REASON_CLICK_UP, FOCUS_REASON_DESKTOP_STATE_CHANGE,
    FOCUS_REASON_DISPATCH_FOCUSWINDOW, FOCUS_REASON_DISPATCH_MOVEWINDOWINTOGROUP,
    FOCUS_REASON_GROUP_CURRENT_WINDOW_CHANGE, FOCUS_REASON_SWITCH_TO_WINDOW_SOFT, focus_state,
    is_hard_input_focus_reason,
};
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::{INPUT_EXTENTS, RESERVED_EXTENTS, valid_mapped};
use crate::devices::i_pointer::PointerButtonEvent;
use crate::event::event_bus::{CallbackInfo, bus};
use crate::helpers::math::direction::Direction;
use crate::helpers::misc_functions::{get_plus_minus_keyword_result, vec_to_rect_distance_squared};
use crate::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use crate::layout::algorithm::tiled::scrolling::scroll_tape_controller::{
    ScrollDirection, ScrollTapeController,
};
use crate::layout::algorithm::tiled::scrolling::scrolling_fullscreen_handler::ScrollingFullscreenHandler;
use crate::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use crate::layout::layout_manager::{
    CORNER_BOTTOMRIGHT, CORNER_NONE, CORNER_TOPRIGHT, G_LAYOUT_MANAGER, RectCorner, edge_bottom,
    edge_left, edge_top,
};
use crate::layout::space::space::{RecalculateReason, is_hard_recalculate_reason};
use crate::layout::target::target::{ITarget, TARGET_UPDATE_NONE, TargetBox, TargetType};
use crate::log;
use crate::macros::MIN_WINDOW_SIZE;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenMutationContext};
use crate::managers::fullscreen::handler::fullscreen_handler::IFullscreenHandler;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::pointer::pointer_controller::pointer_controller;
use crate::pointer::pointer_manager;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_protocols::wayland;

const MIN_COLUMN_WIDTH: f32 = 0.05;
const MAX_COLUMN_WIDTH: f32 = 1.0;
const MIN_ROW_HEIGHT: f32 = 0.1;
const MAX_ROW_HEIGHT: f32 = 1.0;

thread_local! {
    static PFSONONE: ConfigValue<i64> = ConfigValue::new("scrolling:fullscreen_on_one_column");
    static PFITMETHOD: ConfigValue<i64> = ConfigValue::new("scrolling:focus_fit_method");
    static PCONFWIDTHS: ConfigValue<String> = ConfigValue::new("scrolling:explicit_column_widths");
    static PCONFDIRECTION: ConfigValue<String> = ConfigValue::new("scrolling:direction");
    static PFOLLOW_FOCUS: ConfigValue<i64> = ConfigValue::new("scrolling:follow_focus");
    static PFOLLOW_FOCUS_MIN_PERC: ConfigValue<f32> = ConfigValue::new("scrolling:follow_min_visible");
    static PMONITORFALLBACK: ConfigValue<i64> = ConfigValue::new("binds:window_direction_monitor_fallback");
    static PNOFALLBACK: ConfigValue<i64> = ConfigValue::new("general:no_focus_fallback");
    static PCONFWRAPFOCUS: ConfigValue<i64> = ConfigValue::new("scrolling:wrap_focus");
    static PCONFWRAPSWAPCOL: ConfigValue<i64> = ConfigValue::new("scrolling:wrap_swapcol");
    static PCOLWIDTH: ConfigValue<f32> = ConfigValue::new("scrolling:column_width");
    static PGAPSINDATA: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_in");
}

/// The `fullscreen_on_one` argument: the option `scrolling:fullscreen_on_one_column`.
fn fs_on_one() -> bool {
    PFSONONE.with(|v| v.get()) != 0
}

/// The focus fit method (`scrolling:focus_fit_method`).
fn fit_method() -> i64 {
    PFITMETHOD.with(|v| v.get())
}

/// The data of a scrolling target.
pub struct ScrollingTargetData {
    /// `target`.
    pub target: Mut<Wp<dyn ITarget>>,
    /// `column`.
    pub column: Mut<Wp<ColumnData>>,
    /// Whether the fullscreen checks are skipped for this target.
    pub ignore_fullscreen_checks: Mut<bool>,
    /// The box the layout gave the target.
    pub layout_box: Mut<CBox>,
}

impl Object for ScrollingTargetData {}
hyperwm_utils::impl_castable!(ScrollingTargetData);

impl ScrollingTargetData {
    /// Creates the data of a target in a column.
    pub fn new(t: Sp<dyn ITarget>, col: Sp<ColumnData>) -> ScrollingTargetData {
        ScrollingTargetData {
            target: Mut::new(t.downgrade()),
            column: Mut::new(col.downgrade()),
            ignore_fullscreen_checks: Mut::new(false),
            layout_box: Mut::new(CBox::default()),
        }
    }
}

/// The data of a column.
pub struct ColumnData {
    /// The column's targets, in order.
    pub target_datas: Mut<Vec<Sp<ScrollingTargetData>>>,
    /// The scrolling data the column belongs to.
    pub scrolling_data: Mut<Wp<ScrollingData>>,
    /// The column's target that was focused last.
    pub last_focused_target: Mut<Wp<ScrollingTargetData>>,
    /// `self`.
    pub self_: Mut<Wp<ColumnData>>,
}

impl Object for ColumnData {}
hyperwm_utils::impl_castable!(ColumnData);

impl ColumnData {
    /// Creates the data of a column.
    pub fn new(data: Sp<ScrollingData>) -> ColumnData {
        ColumnData {
            target_datas: Mut::new(Vec::new()),
            scrolling_data: Mut::new(data.downgrade()),
            last_focused_target: Mut::new(Wp::null()),
            self_: Mut::new(Wp::null()),
        }
    }

    /// The scrolling data and this column's index in it, when both exist
    /// (the guards every controller accessor starts with).
    fn strip_index(&self) -> Option<(Sp<ScrollingData>, usize)> {
        let sd = self.scrolling_data.get().lock();
        if !sd.valid() || !sd.controller.valid() {
            return None;
        }

        let idx = sd.idx(&self.self_.get().lock());
        if idx < 0 || idx as usize >= sd.controller.strip_count() {
            return None;
        }

        Some((sd, idx as usize))
    }

    /// The width of the column.
    pub fn get_column_width(&self) -> f32 {
        let Some((sd, idx)) = self.strip_index() else {
            return 1.0;
        };

        sd.controller.get_strip(idx).size
    }

    /// Sets the width of the column.
    pub fn set_column_width(&self, width: f32) {
        let Some((sd, idx)) = self.strip_index() else {
            return;
        };

        sd.controller.with_strip_mut(idx, |s| s.size = width);
    }

    /// The size of the target at an index.
    pub fn get_target_size(&self, idx: usize) -> f32 {
        let Some((sd, col_idx)) = self.strip_index() else {
            return 1.0;
        };

        let strip = sd.controller.get_strip(col_idx);
        if idx >= strip.target_sizes.len() {
            return 1.0;
        }

        strip.target_sizes[idx]
    }

    /// Sets the size of the target at an index.
    pub fn set_target_size(&self, idx: usize, size: f32) {
        let Some((sd, col_idx)) = self.strip_index() else {
            return;
        };

        sd.controller.with_strip_mut(col_idx, |strip| {
            if idx >= strip.target_sizes.len() {
                strip.target_sizes.resize(idx + 1, 1.0);
            }

            strip.target_sizes[idx] = size;
        });
    }

    /// The size of a target by its data.
    pub fn get_target_size_for(&self, target: &Sp<ScrollingTargetData>) -> f32 {
        let datas = self.target_datas.snapshot();
        for (i, d) in datas.iter().enumerate() {
            if d == target {
                return self.get_target_size(i);
            }
        }
        1.0
    }

    /// Sets the size of a target by its data.
    pub fn set_target_size_for(&self, target: &Sp<ScrollingTargetData>, size: f32) {
        let datas = self.target_datas.snapshot();
        for (i, d) in datas.iter().enumerate() {
            if d == target {
                self.set_target_size(i, size);
                return;
            }
        }
    }

    /// Scales every existing size by `n / (n + 1)` (the loop every `add`
    /// starts with).
    fn shrink_sizes_for_new(&self) -> f32 {
        let n = self.target_datas.len();
        let new_size = 1.0 / (n + 1) as f32;

        for i in 0..n {
            self.set_target_size(i, self.get_target_size(i) * n as f32 / (n + 1) as f32);
        }

        new_size
    }

    /// Inserts `size` into this column's strip at `at` (the size sync of the
    /// `add` variants that take an `after` index).
    fn insert_strip_size(&self, at: usize, size: f32) {
        // Sync sizes - need to insert at the right position
        let sd = self.scrolling_data.get().lock();
        if sd.valid() && sd.controller.valid() {
            let col_idx = sd.idx(&self.self_.get().lock());
            if col_idx >= 0 && (col_idx as usize) < sd.controller.strip_count() {
                sd.controller.with_strip_mut(col_idx as usize, |strip| {
                    strip.target_sizes.insert(at, size)
                });
            }
        }
    }

    /// Adds a target.
    pub fn add(&self, t: Sp<dyn ITarget>) {
        let new_size = self.shrink_sizes_for_new();

        self.target_datas.push(make_shared(ScrollingTargetData::new(
            t,
            self.self_.get().lock(),
        )));
        self.set_target_size(self.target_datas.len() - 1, new_size);
    }

    /// Adds a target after an index.
    pub fn add_after(&self, t: Sp<dyn ITarget>, after: i32) {
        let new_size = self.shrink_sizes_for_new();

        let at = (after + 1) as usize;
        let data = make_shared(ScrollingTargetData::new(t, self.self_.get().lock()));
        self.target_datas.with_mut(|v| v.insert(at, data));

        self.insert_strip_size(at, new_size);
    }

    /// Adds the data of a target.
    pub fn add_data(&self, w: Sp<ScrollingTargetData>) {
        let new_size = self.shrink_sizes_for_new();

        self.target_datas.push(w.clone());
        w.column.set(self.self_.get());
        self.set_target_size(self.target_datas.len() - 1, new_size);
    }

    /// Adds the data of a target after an index.
    pub fn add_data_after(&self, w: Sp<ScrollingTargetData>, after: i32) {
        let new_size = self.shrink_sizes_for_new();

        let at = (after + 1) as usize;
        let inserted = w.clone();
        self.target_datas.with_mut(|v| v.insert(at, inserted));
        w.column.set(self.self_.get());

        // Sync sizes
        self.insert_strip_size(at, new_size);
    }

    /// The idx.
    pub fn idx(&self, t: &Sp<dyn ITarget>) -> usize {
        let datas = self.target_datas.snapshot();
        for (i, d) in datas.iter().enumerate() {
            if d.target.get() == *t {
                return i;
            }
        }
        0
    }

    /// The index of the lowest target that is above `y`.
    pub fn idx_for_height(&self, y: f32) -> usize {
        let datas = self.target_datas.snapshot();
        if datas.is_empty() {
            return 0;
        }
        for (i, d) in datas.iter().enumerate() {
            if d.target.get().pin().position().y < f64::from(y) {
                continue;
            }
            return if i == 0 { 0 } else { i - 1 };
        }
        datas.len() - 1
    }

    /// Removes it.
    pub fn remove(&self, t: &Sp<dyn ITarget>) {
        let size_before = self.target_datas.len();
        let mut removed_idx = 0;
        let mut found = false;

        let datas = self.target_datas.snapshot();
        for (i, d) in datas.iter().enumerate() {
            if d.target.get() == *t {
                removed_idx = i;
                found = true;
                break;
            }
        }
        drop(datas);

        self.target_datas.erase_if(|e| e.target.get() == *t);

        if size_before == self.target_datas.len() && size_before > 0 {
            return;
        }

        if found {
            let sd = self.scrolling_data.get().lock();
            if sd.valid() && sd.controller.valid() {
                let col_idx = sd.idx(&self.self_.get().lock());
                if col_idx >= 0 && (col_idx as usize) < sd.controller.strip_count() {
                    sd.controller.with_strip_mut(col_idx as usize, |strip| {
                        if removed_idx < strip.target_sizes.len() {
                            strip.target_sizes.remove(removed_idx);
                        }
                    });
                }
            }
        }

        // Renormalize sizes
        let mut new_max_size = 0.0_f32;
        for i in 0..self.target_datas.len() {
            new_max_size += self.get_target_size(i);
        }

        if new_max_size > 0.0 {
            for i in 0..self.target_datas.len() {
                self.set_target_size(i, self.get_target_size(i) / new_max_size);
            }
        }

        if self.target_datas.is_empty() && self.scrolling_data.get().valid() {
            self.scrolling_data
                .get()
                .pin()
                .remove(&self.self_.get().lock());
        }
    }

    /// The up.
    pub fn up(&self, w: &Sp<ScrollingTargetData>) -> bool {
        self.target_datas.with_mut(|v| {
            for i in 1..v.len() {
                if v[i] != *w {
                    continue;
                }

                v.swap(i, i - 1);
                return true;
            }

            false
        })
    }

    /// The down.
    pub fn down(&self, w: &Sp<ScrollingTargetData>) -> bool {
        self.target_datas.with_mut(|v| {
            if v.is_empty() {
                return false;
            }

            for i in 0..v.len() - 1 {
                if v[i] != *w {
                    continue;
                }

                v.swap(i, i + 1);
                return true;
            }

            false
        })
    }

    /// The next.
    pub fn next(&self, w: &Sp<ScrollingTargetData>) -> Sp<ScrollingTargetData> {
        let v = self.target_datas.snapshot();
        for i in 0..v.len().saturating_sub(1) {
            if v[i] != *w {
                continue;
            }

            return v[i + 1].clone();
        }

        Sp::null()
    }

    /// The prev.
    pub fn prev(&self, w: &Sp<ScrollingTargetData>) -> Sp<ScrollingTargetData> {
        let v = self.target_datas.snapshot();
        for i in 1..v.len() {
            if v[i] != *w {
                continue;
            }

            return v[i - 1].clone();
        }

        Sp::null()
    }

    /// Whether has.
    pub fn has(&self, t: &Sp<dyn ITarget>) -> bool {
        self.target_datas.any(|e| e.target.get() == *t)
    }

    /// The first target data.
    fn front(&self) -> Sp<ScrollingTargetData> {
        self.target_datas.at(0)
    }

    /// The last target data.
    fn back(&self) -> Sp<ScrollingTargetData> {
        self.target_datas.at(self.target_datas.len() - 1)
    }
}

/// The data of the scrolling layout.
pub struct ScrollingData {
    /// `columns`.
    pub columns: Mut<Vec<Sp<ColumnData>>>,
    /// `controller`.
    pub controller: Up<ScrollTapeController>,
    /// `algorithm`.
    pub algorithm: Wp<ScrollingAlgorithm>,
    /// `self`.
    pub self_: Mut<Wp<ScrollingData>>,
    /// The camera offset kept while the camera is locked, if any.
    pub locked_camera_offset: Mut<Option<f64>>,
}

impl Object for ScrollingData {}
hyperwm_utils::impl_castable!(ScrollingData);

impl ScrollingData {
    /// Creates the data of the layout.
    pub fn new(algo: Wp<ScrollingAlgorithm>) -> ScrollingData {
        ScrollingData {
            columns: Mut::new(Vec::new()),
            controller: make_unique(ScrollTapeController::new(ScrollDirection::Right)),
            algorithm: algo,
            self_: Mut::new(Wp::null()),
            locked_camera_offset: Mut::new(None),
        }
    }

    /// Adds a column, optionally with a width.
    pub fn add(&self, width: Option<f32>) -> Sp<ColumnData> {
        let col = make_shared(ColumnData::new(self.self_.get().lock()));
        self.columns.push(col.clone());
        col.self_.set(col.downgrade());

        let strip_idx = self
            .controller
            .add_strip(width.unwrap_or_else(|| self.algorithm.pin().default_column_width()));
        let user_data = col.downgrade();
        self.controller
            .with_strip_mut(strip_idx, |s| s.user_data = user_data);

        col
    }

    /// Adds a column after an index, optionally with a width.
    pub fn add_after(&self, after: i32, width: Option<f32>) -> Sp<ColumnData> {
        let col = make_shared(ColumnData::new(self.self_.get().lock()));
        col.self_.set(col.downgrade());
        let inserted = col.clone();
        self.columns
            .with_mut(|v| v.insert((after + 1) as usize, inserted));

        self.controller.insert_strip(
            after as isize,
            width.unwrap_or_else(|| self.algorithm.pin().default_column_width()),
        );
        let user_data = col.downgrade();
        self.controller
            .with_strip_mut((after + 1) as usize, |s| s.user_data = user_data);

        col
    }

    /// The idx.
    pub fn idx(&self, c: &Sp<ColumnData>) -> i64 {
        self.columns.position(|e| e == c).map_or(-1, |i| i as i64)
    }

    /// Removes it.
    pub fn remove(&self, c: &Sp<ColumnData>) {
        // find index before removing
        let index = self.idx(c);

        self.columns.erase_if(|e| e == c);

        // sync with controller
        if index >= 0 {
            self.controller.remove_strip(index as usize);
        }
    }

    /// The next.
    pub fn next(&self, c: &Sp<ColumnData>) -> Sp<ColumnData> {
        let columns = self.columns.snapshot();
        for i in 0..columns.len() {
            if columns[i] != *c {
                continue;
            }

            if i == columns.len() - 1 {
                return Sp::null();
            }

            return columns[i + 1].clone();
        }

        Sp::null()
    }

    /// The prev.
    pub fn prev(&self, c: &Sp<ColumnData>) -> Sp<ColumnData> {
        let columns = self.columns.snapshot();
        for i in 0..columns.len() {
            if columns[i] != *c {
                continue;
            }

            if i == 0 {
                return Sp::null();
            }

            return columns[i - 1].clone();
        }

        Sp::null()
    }

    /// Centers a column.
    pub fn center_col(&self, c: &Sp<ColumnData>) {
        if !c.valid() {
            return;
        }

        let usable = self.algorithm.pin().usable_area();
        let col_idx = self.idx(c);

        if col_idx >= 0 {
            self.controller
                .center_strip(col_idx as usize, &usable, fs_on_one());
        }
    }

    /// Fits a column.
    pub fn fit_col(&self, c: &Sp<ColumnData>) {
        if !c.valid() {
            return;
        }

        let usable = self.algorithm.pin().usable_area();
        let col_idx = self.idx(c);

        if col_idx >= 0 {
            self.controller
                .fit_strip(col_idx as usize, &usable, fs_on_one());
        }
    }

    /// Centers or fits a column.
    pub fn center_or_fit_col(&self, c: &Sp<ColumnData>) {
        if !c.valid() {
            return;
        }

        if fit_method() == 1 {
            self.fit_col(c);
        } else {
            self.center_col(c);
        }
    }

    /// The column at the center.
    pub fn at_center(&self) -> Sp<ColumnData> {
        let usable = self.algorithm.pin().usable_area();

        let center_idx = self.controller.get_strip_at_center(&usable, fs_on_one());

        if center_idx < self.columns.len() {
            return self.columns.at(center_idx);
        }

        Sp::null()
    }

    /// Recalculates the layout; `force_instant` skips the animation.
    pub fn recalculate(&self, force_instant: bool) {
        let algorithm = self.algorithm.pin();
        let parent = algorithm.mode.parent.get().lock();
        if !parent.valid()
            || !parent.space().valid()
            || !parent.space().workspace().valid()
            || !parent.space().workspace().monitor.get().valid()
        {
            return;
        }

        let workspace = parent.space().workspace();
        let monitor = workspace.monitor.get().lock();

        let usable = algorithm.usable_area();
        let workarea = parent.space().work_area(false);
        let monbox = monitor.logical_box();

        let workspacerule = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(&workspace);
        let gapsin = match &workspacerule {
            Some(rule) if rule.gaps_in.is_some() => rule.gaps_in.expect("checked"),
            _ => PGAPSINDATA.with(|v| v.get()),
        };

        // If there is a default covering fullscreen window (tiled or floating)
        let fullscreen_window =
            fullscreen_controller().get_fullscreen_window_workspace(&workspace, true);
        if fullscreen_window.valid()
            && !fullscreen_controller().layout_managed_fs(&fullscreen_window)
        {
            // This works the same way as the default fullscreen handler's `set_no_members_above_fullscreen` call
            algorithm
                .scrolling_fullscreen_handler
                .pin()
                .set_no_members_above_fullscreen(None);
            // This will sync the size of the FS window
            algorithm
                .mode
                .default_fullscreen_handler
                .pin()
                .sync_target_size_and_position();
            return;
        }

        self.controller
            .set_direction(algorithm.get_dynamic_direction());

        let columns = self.columns.snapshot();

        let target_box_with_gaps = |logical: &CBox,
                                    col_idx: usize,
                                    target_idx: usize,
                                    fullscreen_or_hidden: bool|
         -> TargetBox {
            if fullscreen_or_hidden {
                return TargetBox {
                    logical_box: *logical,
                    visual_box: *logical,
                };
            }

            let mut visual = *logical;
            let primary_horiz = self.controller.is_primary_horizontal();
            let count = columns[col_idx].target_datas.len();

            let target_not_top = if self.controller.is_reversed() {
                target_idx + 1 < count
            } else {
                target_idx > 0
            };
            let target_not_bottom = if self.controller.is_reversed() {
                target_idx > 0
            } else {
                target_idx + 1 < count
            };

            let gap_left = primary_horiz || target_not_top;
            let gap_right = primary_horiz || target_not_bottom;
            let gap_top = !primary_horiz || target_not_top;
            let gap_bottom = !primary_horiz || target_not_bottom;

            let gapoffsettopleft = Vector2D::new(
                if gap_left { gapsin.left as f64 } else { 0.0 },
                if gap_top { gapsin.top as f64 } else { 0.0 },
            );
            let gapoffsetbottomright = Vector2D::new(
                if gap_right { gapsin.right as f64 } else { 0.0 },
                if gap_bottom {
                    gapsin.bottom as f64
                } else {
                    0.0
                },
            );

            visual.x += gapoffsettopleft.x;
            visual.y += gapoffsettopleft.y;
            visual.w = 1.0_f64.max(visual.w - gapoffsettopleft.x - gapoffsetbottomright.x);
            visual.h = 1.0_f64.max(visual.h - gapoffsettopleft.y - gapoffsetbottomright.y);

            TargetBox {
                logical_box: *logical,
                visual_box: visual,
            }
        };

        let mut current_covering_fs_tdata: Sp<ScrollingTargetData> = Sp::null();
        let handler = algorithm.scrolling_fullscreen_handler.pin();

        for (i, col) in columns.iter().enumerate() {
            let target_datas = col.target_datas.snapshot();
            // Not necessarily covering
            let col_has_fs_target = target_datas.len() == 1
                && target_datas[0].target.get().valid()
                && handler.is_fullscreen(target_datas[0].target.get().lock(), None, None);

            for (j, tdata) in target_datas.iter().enumerate() {
                let target = tdata.target.get().lock();
                let _target_workspace = if target.valid() {
                    target.workspace()
                } else {
                    Sp::null()
                };
                let target_fs_mode = handler
                    .get_fullscreen_modes(tdata.target.get().lock())
                    .internal;
                let mut target_is_covering_fullscreen = false;

                if col_has_fs_target {
                    if target_fs_mode == FullscreenMode::Fullscreen {
                        // Target is Covering Fullscreen
                        if handler.is_fullscreen(
                            target.clone(),
                            Some(FullscreenMode::Fullscreen),
                            Some(true),
                        ) {
                            tdata.layout_box.set(monbox);
                            current_covering_fs_tdata = tdata.clone();
                            target_is_covering_fullscreen = true;
                        }
                        // Target is non-covering fullscreen
                        else {
                            let mut b = self.controller.calculate_strip_box(
                                i,
                                &usable,
                                &workarea.pos(),
                                fs_on_one(),
                            );
                            if self.controller.is_primary_horizontal() {
                                b.y = monbox.y;
                                b.h = monbox.h;
                            } else {
                                b.x = monbox.x;
                                b.w = monbox.w;
                            }
                            tdata.layout_box.set(b);
                        }
                    } else if target_fs_mode == FullscreenMode::Maximized {
                        // Target is Covering Maximised
                        if handler.is_fullscreen(
                            target.clone(),
                            Some(FullscreenMode::Maximized),
                            Some(true),
                        ) {
                            tdata.layout_box.set(workarea);
                            current_covering_fs_tdata = tdata.clone();
                            target_is_covering_fullscreen = true;
                        }
                        // Target is non-covering Maximied
                        else {
                            let mut b = self.controller.calculate_strip_box(
                                i,
                                &usable,
                                &workarea.pos(),
                                fs_on_one(),
                            );
                            if self.controller.is_primary_horizontal() {
                                b.y = workarea.y;
                                b.h = workarea.h;
                            } else {
                                b.x = workarea.x;
                                b.w = workarea.w;
                            }
                            tdata.layout_box.set(b);
                        }
                    }
                    // Target is FS but isn't Maximised or Fullscreen - This shouldn't be possible
                    else {
                        tdata.layout_box.set(CBox::from_pos_size(
                            workarea.pos() - Vector2D::new(100000.0, 100000.0),
                            Vector2D::new(1.0, 1.0),
                        ));
                    }
                } else {
                    tdata.layout_box.set(self.controller.calculate_target_box(
                        i,
                        j,
                        &usable,
                        &workarea.pos(),
                        fs_on_one(),
                    ));
                }

                if tdata.target.get().valid() {
                    if target_is_covering_fullscreen {
                        fullscreen_controller().window_pos_setting_queued.set(true);
                    }
                    // must set pos of the highest level target (i.e. if target a part of a group, must set that group's pos which will set the pos of all member targets)
                    let b = target_box_with_gaps(
                        &tdata.layout_box.get(),
                        i,
                        j,
                        col_has_fs_target && target_fs_mode == FullscreenMode::Fullscreen,
                    );
                    tdata
                        .target
                        .get()
                        .pin()
                        .set_position_global(&b, TARGET_UPDATE_NONE);
                    fullscreen_controller().window_pos_setting_queued.set(false);
                }

                if force_instant && tdata.target.get().valid() {
                    tdata.target.get().pin().warp_position_size();
                }
            }
        }

        // Handles covering FS's setting pos , warp pos and size, and more
        handler.s_scrolling_data_recalculate_helper(current_covering_fs_tdata, monitor);
    }

    /// The maximum width.
    pub fn max_width(&self) -> f64 {
        let usable = self.algorithm.pin().usable_area();

        self.controller.calculate_max_extent(&usable, fs_on_one())
    }

    /// Whether a column is visible (`full` requires it to be fully visible).
    pub fn visible(&self, c: &Sp<ColumnData>, full: bool) -> bool {
        let usable = self.algorithm.pin().usable_area();
        let col_idx = self.idx(c);

        if col_idx >= 0 {
            return self
                .controller
                .is_strip_visible(col_idx as usize, &usable, fs_on_one(), full);
        }

        false
    }
}

/// The input mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputMode {
    #[default]
    Soft = 0,
    Click,
    Hard,
}

/// The configuration of the algorithm.
#[derive(Clone, Debug, Default)]
struct ScrollingConfig {
    configured_widths: Vec<f32>,
}

/// Helper to parse explicit_column_widths string.
fn parse_column_widths(dir: &str) -> Vec<f32> {
    let mut width_vec = Vec::new();

    let widths = hyperwm_utils::string::ConstVarList::new(dir, 0, ',', false);
    for w in widths.iter() {
        match stof(w) {
            Ok(v) => width_vec.push(clamp(v, MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH)),
            Err(_) => log!(Err, "scrolling: Failed to parse width {} as float", w),
        }
    }
    if width_vec.is_empty() {
        width_vec = vec![0.333, 0.5, 0.667, 1.0]; // default
    }
    width_vec
}

/// Helper to parse direction string.
fn parse_direction(dir: &str) -> ScrollDirection {
    match dir {
        "left" => ScrollDirection::Left,
        "down" => ScrollDirection::Down,
        "up" => ScrollDirection::Up,
        _ => ScrollDirection::Right, // default
    }
}

/// The scrolling algorithm.
pub struct ScrollingAlgorithm {
    mode: ModeAlgorithmBase,
    /// The scrolling data.
    scrolling_data: Sp<ScrollingData>,
    /// The config listener.
    config_callback: Mut<ListenerHandle>,
    /// The focus listener.
    focus_callback: Mut<ListenerHandle>,
    /// The mouse button listener.
    mouse_button_callback: Mut<ListenerHandle>,
    /// The fullscreen handler.
    scrolling_fullscreen_handler: Mut<Up<ScrollingFullscreenHandler>>,
    /// The configuration.
    config: Mut<ScrollingConfig>,
}

impl Object for ScrollingAlgorithm {
    /// Tears the algorithm down.
    fn destructor(&self) {
        self.config_callback.reset();
        self.focus_callback.reset();

        // Member destruction order: the handler's destructor reaches the algorithm and its scrolling data.
        self.scrolling_fullscreen_handler.reset();
    }
}

hyperwm_utils::impl_castable!(ScrollingAlgorithm: dyn ITiledAlgorithm, dyn IModeAlgorithm);

impl ScrollingAlgorithm {
    /// Creates the algorithm.
    pub fn new(this: &Wp<ScrollingAlgorithm>) -> ScrollingAlgorithm {
        let scrolling_data = make_shared(ScrollingData::new(this.clone()));
        scrolling_data.self_.set(scrolling_data.downgrade());

        let s = ScrollingAlgorithm {
            mode: ModeAlgorithmBase::new(),
            scrolling_data,
            config_callback: Mut::new(Sp::null()),
            focus_callback: Mut::new(Sp::null()),
            mouse_button_callback: Mut::new(Sp::null()),
            scrolling_fullscreen_handler: Mut::new(make_unique(ScrollingFullscreenHandler::new(
                this.clone(),
            ))),
            config: Mut::new(ScrollingConfig::default()),
        };

        let t = this.clone();
        s.config_callback
            .set(bus().events.config.reloaded.listen(move |_| {
                let this = t.pin();

                let widths = parse_column_widths(&PCONFWIDTHS.with(|v| v.get()));
                this.config.borrow_mut().configured_widths.clear();
                this.config.borrow_mut().configured_widths = widths;

                // Update scroll direction
                this.scrolling_data
                    .controller
                    .set_direction(parse_direction(&PCONFDIRECTION.with(|v| v.get())));
            }));

        let t = this.clone();
        s.mouse_button_callback
            .set(bus().events.input.mouse.button.listen(
                move |(e, _info): &(PointerButtonEvent, CallbackInfo)| {
                    let this = t.pin();
                    let follow_focus = PFOLLOW_FOCUS.with(|v| v.get());

                    // click-down shouldn't cause viewport moves
                    if follow_focus != 0
                        && e.state == wayland::WlPointerButtonState::RELEASED
                        && focus_state().window().valid()
                    {
                        this.focus_on_input(
                            focus_state().window().layout_target(),
                            if follow_focus == 1 {
                                InputMode::Click
                            } else {
                                InputMode::Soft
                            },
                        );
                    }
                },
            ));

        let t = this.clone();
        s.focus_callback.set(
            bus()
                .events
                .window
                .active
                .listen(move |(p_window, reason)| {
                    let this = t.pin();
                    let reason = *reason;
                    if !p_window.valid() {
                        return;
                    }

                    let follow_focus = PFOLLOW_FOCUS.with(|v| v.get());

                    if follow_focus == 0 && !is_hard_input_focus_reason(reason) {
                        return;
                    }

                    if p_window.workspace.get() != this.mode.parent.get().pin().space().workspace()
                    {
                        return;
                    }

                    let target = p_window.layout_target();
                    if !target.valid() || target.floating() {
                        return;
                    }

                    // only FOCUS_REASON_CLICK_UP is allowed to move view in scrolling. Focus is still allowed to change on DOWN
                    if reason == FOCUS_REASON_CLICK_DOWN {
                        return;
                    }

                    // if follow_focus != 0, focuswindow always moves scrolling view
                    // if follow_focus != 0, change in a group's current window state always moves scrolling view
                    // if follow_focus != 0, moving a window into group via the corresponding dispatches `moveintogroup`, `movewindoworgroup` always moves scrolling view
                    // if follow_focus != 0, moving focus via dispatches that cause switching to a specific window via calling `switch_to_window`, such as movefocus, cyclenext, focuscurrentor(last/urgent); always moves scrolling view
                    if follow_focus != 0
                        && (reason == FOCUS_REASON_DISPATCH_FOCUSWINDOW
                            || reason == FOCUS_REASON_GROUP_CURRENT_WINDOW_CHANGE
                            || reason == FOCUS_REASON_DISPATCH_MOVEWINDOWINTOGROUP
                            || reason == FOCUS_REASON_SWITCH_TO_WINDOW_SOFT)
                    {
                        this.focus_on_input(target, InputMode::Hard);
                    } else {
                        this.focus_on_input(
                            target,
                            if reason == FOCUS_REASON_CLICK_UP {
                                InputMode::Click
                            } else if is_hard_input_focus_reason(reason) {
                                InputMode::Hard
                            } else {
                                InputMode::Soft
                            },
                        );
                    }
                }),
        );

        // Initialize default widths and direction
        s.config.borrow_mut().configured_widths =
            parse_column_widths(&PCONFWIDTHS.with(|v| v.get()));
        s.scrolling_data
            .controller
            .set_direction(parse_direction(&PCONFDIRECTION.with(|v| v.get())));

        s
    }

    /// Creates the algorithm, with the base and the fullscreen
    /// handler given the held algorithm.
    pub fn create() -> Up<ScrollingAlgorithm> {
        let algo = make_unique_cyclic(ScrollingAlgorithm::new);
        // The handlers' back references need the held algorithm.
        let this = upcast!(algo.downgrade(), dyn IModeAlgorithm);
        algo.mode.init(this.clone());
        algo.scrolling_fullscreen_handler
            .pin()
            .fullscreen_handler_base()
            .algorithm
            .set(this);
        algo
    }

    /// The factory the workspace algorithm matcher registers under
    /// "scrolling".
    pub fn create_tiled() -> Up<dyn ITiledAlgorithm> {
        upcast!(ScrollingAlgorithm::create(), dyn ITiledAlgorithm)
    }

    /// The scrolling data (read by the fullscreen handler).
    pub fn scrolling_data(&self) -> Sp<ScrollingData> {
        self.scrolling_data.clone()
    }

    /// The parent algorithm (read by the scrolling data and the fullscreen handler).
    pub fn parent(&self) -> Wp<crate::layout::algorithm::algorithm::Algorithm> {
        self.mode.parent.get()
    }

    /// The configured column widths.
    pub fn configured_widths(&self) -> Vec<f32> {
        self.config.borrow().configured_widths.clone()
    }

    /// Focuses a target for an input.
    fn focus_on_input(&self, target: Sp<dyn ITarget>, input: InputMode) {
        let parent = self.mode.parent.get().pin();
        if !target.valid() || target.space() != parent.space() {
            return;
        }

        let targetdata = self.data_for(&target, false);
        if !targetdata.valid() {
            return;
        }

        let follow_min_perc = PFOLLOW_FOCUS_MIN_PERC.with(|v| v.get());
        if follow_min_perc > 0.0 && input == InputMode::Soft {
            // check how much of the window is visible, unless hard input focus

            let is_horiz = self.scrolling_data.controller.is_primary_horizontal();

            let mon_box = parent.space().workspace().monitor.get().pin().logical_box();
            let target_pos = target.position();
            let visible_len = if is_horiz {
                ((mon_box.x + mon_box.w).min(target_pos.x + target_pos.w)
                    - mon_box.x.max(target_pos.x))
                .abs()
            } else {
                ((mon_box.y + mon_box.h).min(target_pos.y + target_pos.h)
                    - mon_box.y.max(target_pos.y))
                .abs()
            };

            // if the amount of visible X is below minimum, reject
            if visible_len
                < (if is_horiz { mon_box.w } else { mon_box.h })
                    * f64::from(clamp(follow_min_perc, 0.0, 1.0))
            {
                return;
            }
        }

        // if click, but target is not under cursor, ignore
        if (input as u8 & InputMode::Click as u8) != 0
            && !pointer_manager::mgr()
                .pin()
                .get_cursor_box_global()
                .overlaps(&target.position())
        {
            return;
        }

        // if we moved via non-kb, and it's fully visible, ignore
        if self
            .scrolling_data
            .visible(&targetdata.column.get().lock(), true)
            && input != InputMode::Hard
        {
            return;
        }

        if fit_method() == 1 {
            self.scrolling_data.fit_col(&targetdata.column.get().lock());
        } else {
            self.scrolling_data
                .center_col(&targetdata.column.get().lock());
        }
        self.scrolling_data.recalculate(false);
    }

    /// Expels a target from its column and inserts it at an index.
    pub(crate) fn expel_target(
        &self,
        tdata: &Sp<ScrollingTargetData>,
        src_col: &Sp<ColumnData>,
        insert_idx: Option<i64>,
    ) {
        let col = match insert_idx {
            None => self.scrolling_data.add(None),
            Some(idx) => self.scrolling_data.add_after(idx as i32, None),
        };
        src_col.remove(&tdata.target.get().lock());
        col.add_data(tdata.clone());
        self.scrolling_data.center_or_fit_col(&col);
    }

    /// The node closest to a position.
    fn closest_node(&self, pos_globglobgabgalab: &Vector2D) -> Sp<ScrollingTargetData> {
        let mut res: Sp<ScrollingTargetData> = Sp::null();
        let mut dist_closest = -1.0_f64;
        for c in self.scrolling_data.columns.snapshot() {
            for n in c.target_datas.snapshot() {
                if n.target.get().valid() && valid_mapped(&n.target.get().pin().window()) {
                    let layout_box = n.layout_box.get();
                    let dist_another = f64::from(vec_to_rect_distance_squared(
                        pos_globglobgabgalab,
                        &layout_box.pos(),
                        &(layout_box.pos() + layout_box.size()),
                    ));
                    if !res.valid() || dist_another < dist_closest {
                        res = n.clone();
                        dist_closest = dist_another;
                    }
                }
            }
        }
        res
    }

    /// Moves a target in a direction, optionally silently.
    fn move_target_to(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        let _ = silent;
        let data = self.data_for(&t, false);

        if !data.valid() {
            return;
        }

        let current_col = data.column.get().lock();
        let current_idx = self.scrolling_data.idx(&current_col);

        let rotate_dir = |dir: Direction| -> Direction {
            match self.scrolling_data.controller.get_direction() {
                ScrollDirection::Right => dir,
                ScrollDirection::Left => {
                    if dir == Direction::Left {
                        return Direction::Right;
                    }
                    if dir == Direction::Right {
                        return Direction::Left;
                    }
                    dir
                }
                ScrollDirection::Up => match dir {
                    Direction::Up => Direction::Right,
                    Direction::Down => Direction::Left,
                    Direction::Left => Direction::Up,
                    Direction::Right => Direction::Down,
                    _ => dir,
                },
                ScrollDirection::Down => match dir {
                    Direction::Up => Direction::Left,
                    Direction::Down => Direction::Right,
                    Direction::Left => Direction::Up,
                    Direction::Right => Direction::Down,
                    _ => dir,
                },
            }
        };

        let rotated_dir = rotate_dir(dir);

        let commence_dir = || -> bool {
            if rotated_dir == Direction::Left {
                let col = self.scrolling_data.prev(&data.column.get().lock());

                // ignore moves to the origin if we are alone
                if !col.valid()
                    && current_idx == 0
                    && data.column.get().pin().target_datas.len() == 1
                {
                    return false;
                }

                data.column.get().pin().remove(&t);

                if !col.valid() {
                    let newcol = self.scrolling_data.add_after(-1, None);
                    newcol.add_data(data.clone());
                    self.scrolling_data.center_or_fit_col(&newcol);
                } else {
                    if !col.target_datas.is_empty() {
                        let after = col.idx_for_height(
                            G_INPUT_MANAGER.pin().get_mouse_coords_internal().y as f32,
                        );
                        col.add_data_after(data.clone(), after as i32);
                    } else {
                        col.add_data(data.clone());
                    }
                    self.scrolling_data.center_or_fit_col(&col);
                }

                true
            } else if rotated_dir == Direction::Right {
                let col = self.scrolling_data.next(&data.column.get().lock());

                // ignore move to the right when there is no next column and we're alone
                if !col.valid()
                    && current_idx == self.scrolling_data.columns.len() as i64 - 1
                    && data.column.get().pin().target_datas.len() == 1
                {
                    return false;
                }

                data.column.get().pin().remove(&t);

                if !col.valid() {
                    // make a new one
                    let newcol = self.scrolling_data.add(None);
                    newcol.add_data(data.clone());
                    self.scrolling_data.center_or_fit_col(&newcol);
                } else {
                    if !col.target_datas.is_empty() {
                        let after = col.idx_for_height(
                            G_INPUT_MANAGER.pin().get_mouse_coords_internal().y as f32,
                        );
                        col.add_data_after(data.clone(), after as i32);
                    } else {
                        col.add_data(data.clone());
                    }
                    self.scrolling_data.center_or_fit_col(&col);
                }

                true
            } else if rotated_dir == Direction::Up {
                data.column.get().pin().up(&data)
            } else if rotated_dir == Direction::Down {
                data.column.get().pin().down(&data)
            } else {
                false
            }
        };

        if !commence_dir() {
            // dir wasn't commenced, move to a workspace if possible
            // with the original dir

            if PMONITORFALLBACK.with(|v| v.get()) == 0 {
                return; // noop
            }

            let parent = self.mode.parent.get().pin();
            let this_monitor = parent.space().workspace().monitor.get().lock();
            let monindir = monitor_state()
                .query()
                .relative_to(this_monitor.clone())
                .in_direction(dir)
                .run();
            if monindir.valid()
                && monindir != this_monitor
                && monindir.active_workspace.get().valid()
            {
                let space = monindir.active_workspace.get().space();
                let focal = self.focal_point_for_dir(t.clone(), dir);
                t.assign_to_space(&space, focal);

                self.scrolling_data.recalculate(false);

                return;
            }
        }

        self.scrolling_data.recalculate(false);
        self.focus_target_update(t);
    }

    /// The data of the focused window's target, the
    /// lookup every layout message starts with.
    fn focused_data(&self) -> Sp<ScrollingTargetData> {
        let window = focus_state().window();
        let target = if window.valid() {
            window.layout_target()
        } else {
            Sp::null()
        };
        self.data_for(&target, false)
    }

    /// Centers the column or fits it, as the fit method asks (for `layout_msg`).
    fn center_or_fit(&self, col: &Sp<ColumnData>) {
        if fit_method() == 1 {
            self.scrolling_data.fit_col(col);
        } else {
            self.scrolling_data.center_col(col);
        }
    }

    /// Warps the pointer to the middle of the target's window
    /// when the target has a window.
    fn warp_to_target(&self, td: &Sp<ScrollingTargetData>) {
        let window = td.target.get().pin().window();
        if window.valid() {
            pointer_controller().warp_to(window.middle(), false);
        }
    }

    /// Moves the tape by a delta.
    pub fn move_tape(&self, delta: f32) {
        if delta == 0.0 {
            return;
        }

        self.scrolling_data
            .controller
            .adjust_offset(-f64::from(delta));
        self.scrolling_data.recalculate(false);
    }

    /// Moves the tape by a normalized delta.
    pub fn move_tape_normalized(&self, delta: f64) {
        let primary = self.primary_viewport_size();
        if primary <= 0.0 || delta == 0.0 {
            return;
        }

        self.move_tape((delta * primary) as f32);
    }

    /// Snaps the tape to the grid.
    pub fn snap_to_grid(&self) {
        self.snap_to_projected_offset(self.normalized_tape_offset());
    }

    /// Snaps the tape to a projected normalized offset.
    pub fn snap_to_projected_offset(&self, projected_normalized_offset: f64) -> Sp<ColumnData> {
        let usable = self.usable_area();
        let controller = &self.scrolling_data.controller;
        let fs_on_one = fs_on_one();
        let fit_method = fit_method();

        if controller.strip_count() == 0 {
            return Sp::null();
        }

        let usable_primary = if controller.is_primary_horizontal() {
            usable.w
        } else {
            usable.h
        };
        if usable_primary <= 0.0 {
            return Sp::null();
        }

        let max_extent = controller.calculate_max_extent(&usable, fs_on_one);
        if max_extent <= 0.0 {
            return Sp::null();
        }

        let projected_offset = projected_normalized_offset * usable_primary;

        let mut best_offset = 0.0;
        let mut best_delta = 0.0;
        let mut best_center_delta = 0.0;
        let mut best_index = 0;
        let mut found_snap = false;

        let center_offset_for = |index: usize| {
            let start = controller.calculate_strip_start(index, &usable, fs_on_one);
            let size = controller.calculate_strip_size(index, &usable, fs_on_one);

            start - (usable_primary - size) / 2.0
        };

        let fit_offset_for = |index: usize| {
            let start = controller.calculate_strip_start(index, &usable, fs_on_one);
            let size = controller.calculate_strip_size(index, &usable, fs_on_one);
            let lo = start - usable_primary + size;
            let hi = start;

            if lo > hi {
                return center_offset_for(index);
            }

            let center = center_offset_for(index);
            let edge = if projected_offset < center { lo } else { hi };

            if (projected_offset - center).abs() <= (projected_offset - edge).abs() {
                center
            } else {
                edge
            }
        };

        for index in 0..controller.strip_count() {
            // consider the column at the index
            let offset = if fit_method == 1 {
                fit_offset_for(index)
            } else {
                center_offset_for(index)
            };
            let delta = (offset - projected_offset).abs();
            let start = controller.calculate_strip_start(index, &usable, fs_on_one);
            let size = controller.calculate_strip_size(index, &usable, fs_on_one);
            let center_delta =
                ((start + size / 2.0) - (projected_offset + usable_primary / 2.0)).abs();
            let better_fit = delta < best_delta;
            let better_tie_break = delta == best_delta && center_delta < best_center_delta;

            if !found_snap || better_fit || better_tie_break {
                best_offset = offset;
                best_delta = delta;
                best_center_delta = center_delta;
                best_index = index;
                found_snap = true;
            }
        }

        if !found_snap {
            return Sp::null();
        }

        controller.set_offset(best_offset);
        self.scrolling_data.recalculate(false);

        if best_index < self.scrolling_data.columns.len() {
            return self.scrolling_data.columns.at(best_index);
        }

        Sp::null()
    }

    /// Focuses a column.
    pub fn focus_column(&self, column: &Sp<ColumnData>) {
        if !column.valid() || column.target_datas.is_empty() {
            self.focus_target_update(Sp::null());
            return;
        }

        let mut target_data = column.last_focused_target.get().lock();

        if !target_data.valid()
            || target_data.column.get().lock() != *column
            || !target_data.target.get().valid()
            || !valid_mapped(&target_data.target.get().pin().window())
        {
            target_data = Sp::null();

            for candidate in column.target_datas.snapshot() {
                if candidate.target.get().valid()
                    && valid_mapped(&candidate.target.get().pin().window())
                {
                    target_data = candidate;
                    break;
                }
            }
        }

        self.focus_target_update(if target_data.valid() {
            target_data.target.get().lock()
        } else {
            Sp::null()
        });
    }

    /// The column at the center of the viewport.
    pub fn get_column_at_viewport_center(&self) -> Sp<ColumnData> {
        if self.scrolling_data.valid() {
            self.scrolling_data.at_center()
        } else {
            Sp::null()
        }
    }

    /// The current column.
    pub fn current_column(&self) -> Sp<ColumnData> {
        let focus = focus_state().window();

        if !focus.valid() {
            return Sp::null();
        }

        let data = self.data_for(&focus.layout_target(), false);

        if !data.valid() {
            return Sp::null();
        }

        data.column.get().lock()
    }

    /// The size of the viewport along the primary axis.
    pub fn primary_viewport_size(&self) -> f64 {
        let usable = self.usable_area();

        if self.scrolling_data.controller.is_primary_horizontal() {
            usable.w
        } else {
            usable.h
        }
    }

    /// The tape offset, normalized.
    pub fn normalized_tape_offset(&self) -> f64 {
        let primary = self.primary_viewport_size();
        if primary <= 0.0 {
            return 0.0;
        }

        self.scrolling_data.controller.get_offset() / primary
    }

    /// Updates the tape when the focus changes.
    fn focus_target_update(&self, target: Sp<dyn ITarget>) {
        if !target.valid() || !valid_mapped(&target.window()) {
            focus_state().full_window_focus(
                Sp::null(),
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );
            return;
        }
        focus_state().full_window_focus(
            target.window(),
            FOCUS_REASON_DESKTOP_STATE_CHANGE,
            Sp::null(),
            false,
        );
        let targetdata = self.data_for(&target, false);
        if targetdata.valid() {
            let col = targetdata.column.get().lock();
            if col.valid() {
                col.last_focused_target.set(targetdata.downgrade());
            }
        }
    }

    /// Finds the best neighbor of the current target in a column.
    fn find_best_neighbor(
        &self,
        p_current: &Sp<ScrollingTargetData>,
        p_target_col: &Sp<ColumnData>,
    ) -> Sp<ScrollingTargetData> {
        if !p_current.valid() || !p_target_col.valid() || p_target_col.target_datas.is_empty() {
            return Sp::null();
        }

        let current_box = p_current.layout_box.get();
        let current_top = current_box.y;
        let current_bottom = current_box.y + current_box.h;
        let mut overlapping_targets: Vec<Sp<ScrollingTargetData>> = Vec::new();
        for candidate in p_target_col.target_datas.snapshot() {
            let candidate_box = candidate.layout_box.get();
            let candidate_top = candidate_box.y;
            let candidate_bottom = candidate_box.y + candidate_box.h;
            let overlaps = (candidate_top < current_bottom) && (candidate_bottom > current_top);

            if overlaps {
                overlapping_targets.push(candidate);
            }
        }
        if !overlapping_targets.is_empty() {
            let last_focused = p_target_col.last_focused_target.get().lock();

            if last_focused.valid() && overlapping_targets.contains(&last_focused) {
                return last_focused;
            }

            let mut topmost = overlapping_targets[0].clone();
            for t in &overlapping_targets[1..] {
                if t.layout_box.get().y < topmost.layout_box.get().y {
                    topmost = t.clone();
                }
            }
            return topmost;
        }
        if !p_target_col.target_datas.is_empty() {
            return p_target_col.front();
        }
        Sp::null()
    }

    /// The data of a target, optionally stepping into groups (false by default).
    pub fn data_for(&self, t: &Sp<dyn ITarget>, step_into_groups: bool) -> Sp<ScrollingTargetData> {
        if !t.valid() {
            return Sp::null();
        }

        for col in self.scrolling_data.columns.snapshot() {
            for scrolling_data in col.target_datas.snapshot() {
                let target = scrolling_data.target.get().lock();

                if step_into_groups {
                    if !scrolling_data.target.get().valid() {
                        continue;
                    }

                    // if tracked target data is a group, search the contents of the group for the target
                    if target.type_() == TargetType::Group && target.window().valid() {
                        let window_group = target.window().grouping().group();
                        if window_group.valid() {
                            for window in window_group.windows() {
                                if window.pin().window_target() == *t {
                                    return scrolling_data;
                                }
                            }
                        }
                    } else if target == *t {
                        return scrolling_data;
                    }
                } else if target == *t {
                    return scrolling_data;
                }
            }
        }
        Sp::null()
    }

    /// The dynamic scroll direction.
    fn get_dynamic_direction(&self) -> ScrollDirection {
        let workspace = self.mode.parent.get().pin().space().workspace();
        let workspacerule = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(&workspace);
        let mut direction_string = String::new();
        if let Some(rule) = &workspacerule
            && let Some(direction) = rule.layoutopts.get("direction")
        {
            direction_string = direction.clone();
        }

        let mut config_direction = PCONFDIRECTION.with(|v| v.get());

        // Workspace rule overrides global config
        if !direction_string.is_empty() {
            config_direction = direction_string;
        }

        // Parse direction string
        parse_direction(&config_direction)
    }

    /// The usable area.
    pub fn usable_area(&self) -> CBox {
        let parent = self.mode.parent.get().lock();
        if !parent.valid() || !parent.space().valid() {
            return CBox::default();
        }

        let mut box_ = parent.space().work_area(false);

        // doesn't matter, this happens when this algo is about to be destroyed
        if !parent.space().workspace().valid() || !parent.space().workspace().monitor.get().valid()
        {
            return box_;
        }

        box_.translate(
            &-parent
                .space()
                .workspace()
                .monitor
                .get()
                .pin()
                .position
                .get(),
        );

        // ensure dimensions are never zero or negative, which can happen during
        // monitor transitions (e.g. reconnection after suspend with stale reserved areas)
        box_.w = box_.w.max(1.0);
        box_.h = box_.h.max(1.0);

        box_
    }

    /// Inhibits scrolling.
    pub fn inhibit_scroll(&self) {
        let offset = self.scrolling_data.controller.get_offset();
        self.scrolling_data
            .controller
            .get_scroll_inhibitor()
            .borrow_mut()
            .offset_when_inhibited = offset;
        self.scrolling_data
            .controller
            .get_scroll_inhibitor()
            .borrow_mut()
            .is_inhibited = true;

        log!(Info, "Scrolling inhibited");
    }

    /// Lifts the scrolling inhibition.
    pub fn uninhibit_scroll(&self) {
        self.scrolling_data
            .controller
            .get_scroll_inhibitor()
            .borrow_mut()
            .is_inhibited = false;

        log!(Info, "Scrolling uninhibited");
    }

    /// The default column width.
    pub(crate) fn default_column_width(&self) -> f32 {
        clamp(
            PCOLWIDTH.with(|v| v.get()),
            MIN_COLUMN_WIDTH,
            MAX_COLUMN_WIDTH,
        )
    }

    /// The fullscreen handler.
    pub fn scrolling_fullscreen_handler(&self) -> Wp<ScrollingFullscreenHandler> {
        self.scrolling_fullscreen_handler.downgrade()
    }

    /// `layout_msg`'s `colresize` branch after the target data is known.
    fn layout_msg_colresize(&self, args: &VarList, tdata: &Sp<ScrollingTargetData>) -> ErrorResult {
        if args.get(1) == "all" {
            let abs = match stof(&args.get(2)) {
                Ok(v) => v,
                Err(_) => return Ok(()),
            };

            for c in self.scrolling_data.columns.snapshot() {
                c.set_column_width(abs);
            }

            self.scrolling_data.recalculate(false);
            return Ok(());
        }

        let guard_data = tdata.clone();
        let scrolling_data = self.scrolling_data.clone();
        let _x = ScopeGuard::new(move || {
            let col = guard_data.column.get().lock();
            if col.valid() {
                col.set_column_width(clamp(
                    col.get_column_width(),
                    MIN_COLUMN_WIDTH,
                    MAX_COLUMN_WIDTH,
                ));
                scrolling_data.center_or_fit_col(&col);
            }
            scrolling_data.recalculate(false);
        });

        let arg1 = args.get(1);
        let first = arg1.chars().next().unwrap_or('\0');
        if first == '+' || first == '-' {
            if arg1 == "+conf" {
                let col = tdata.column.get().lock();
                if col.valid() {
                    let widths = self.configured_widths();
                    for i in 0..widths.len() {
                        if widths[i] > col.get_column_width() {
                            col.set_column_width(widths[i]);
                            break;
                        }

                        if i == widths.len() - 1 {
                            col.set_column_width(widths[0]);
                        }
                    }
                }

                return Ok(());
            } else if arg1 == "-conf" {
                let col = tdata.column.get().lock();
                if col.valid() {
                    let widths = self.configured_widths();
                    let mut i = widths.len() - 1;
                    loop {
                        if widths[i] < col.get_column_width() {
                            col.set_column_width(widths[i]);
                            break;
                        }

                        if i == 0 {
                            col.set_column_width(*widths.last().expect("never empty"));
                            break;
                        }
                        i -= 1;
                    }
                }

                return Ok(());
            }

            let Some(plusminus) = get_plus_minus_keyword_result(&arg1, 0.0) else {
                return Ok(());
            };

            let col = tdata.column.get().lock();
            if col.valid() {
                col.set_column_width(col.get_column_width() + plusminus);
            }
        } else {
            let abs = match stof(&arg1) {
                Ok(v) => v,
                Err(_) => return Ok(()),
            };

            let col = tdata.column.get().lock();
            if col.valid() {
                col.set_column_width(abs);
            }
        }

        Ok(())
    }

    /// `layout_msg`'s `fit` branch.
    fn layout_msg_fit(&self, args: &VarList) -> ErrorResult {
        let pwindow = focus_state().window();

        if !pwindow.valid() {
            return config_error(
                "no focused window",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::NoTarget,
            );
        }

        let wdata = self.data_for(&pwindow.layout_target(), false);

        if !wdata.valid() || self.scrolling_data.columns.is_empty() {
            return config_error(
                "can't fit: no window or columns",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            );
        }

        let columns = self.scrolling_data.columns.snapshot();
        let arg1 = args.get(1);

        if arg1 == "active" {
            // fit the current column to 1.F
            let usable = self.usable_area();

            wdata.column.get().pin().set_column_width(1.0);

            let mut off = 0.0_f64;
            for c in &columns {
                if c.has(&pwindow.layout_target()) {
                    break;
                }

                off += usable.w * f64::from(c.get_column_width());
            }

            self.scrolling_data.controller.set_offset(off);
            self.scrolling_data.recalculate(false);
        } else if arg1 == "expand" {
            // fit active column to take up as much space as it can without pushing others offscreen
            let mut w = 0.0_f64;
            let mut used_col: Sp<ColumnData> = Sp::null();
            for col in &columns {
                if *col != wdata.column.get() && self.scrolling_data.visible(col, false) {
                    w += f64::from(col.get_column_width());
                } else {
                    used_col = col.clone();
                }
            }

            let rem = clamp(1.0_f32 - w as f32, 0.0, 1.0);
            if rem != wdata.column.get().pin().get_column_width() {
                wdata.column.get().pin().set_column_width(rem);

                self.scrolling_data.controller.set_offset(0.0);
                self.center_or_fit(&used_col);
                self.scrolling_data.recalculate(false);
            }
        } else if arg1 == "all" {
            // fit all columns on screen
            let len = columns.len();
            for c in &columns {
                c.set_column_width(1.0 / len as f32);
            }

            self.scrolling_data.controller.set_offset(0.0);
            self.scrolling_data.recalculate(false);
        } else if arg1 == "toend" {
            // fit all columns on screen that start from the current and end on the last
            let mut begun = false;
            let mut found_at = 0;
            for (i, c) in columns.iter().enumerate() {
                if !begun && !c.has(&pwindow.layout_target()) {
                    continue;
                }

                if !begun {
                    begun = true;
                    found_at = i;
                }

                c.set_column_width(1.0 / (columns.len() - found_at) as f32);
            }

            if !begun {
                return config_error(
                    "couldn't find beginning",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::NotFound,
                );
            }

            let usable = self.usable_area();

            let mut off = 0.0;
            for c in columns.iter().take(found_at) {
                off += usable.w * f64::from(c.get_column_width());
            }

            self.scrolling_data.controller.set_offset(off);
            self.scrolling_data.recalculate(false);
        } else if arg1 == "tobeg" {
            // fit all columns on screen that start from the current and end on the last
            let mut begun = false;
            let mut found_at = 0;
            for i in (0..columns.len()).rev() {
                if !begun && !columns[i].has(&pwindow.layout_target()) {
                    continue;
                }

                if !begun {
                    begun = true;
                    found_at = i;
                }

                columns[i].set_column_width(1.0 / (found_at + 1) as f32);
            }

            if !begun {
                return Ok(());
            }

            self.scrolling_data.controller.set_offset(0.0);
            self.scrolling_data.recalculate(false);
        } else if arg1 == "visible" {
            // fit all columns on screen that start from the current and end on the last

            let mut begun = false;
            let mut found_at = 0;
            let mut visible: Vec<Sp<ColumnData>> = Vec::new();
            for (i, c) in columns.iter().enumerate() {
                if !begun && !self.scrolling_data.visible(c, false) {
                    continue;
                }

                if !begun {
                    begun = true;
                    found_at = i;
                }

                if !self.scrolling_data.visible(c, false) {
                    break;
                }

                visible.push(c.clone());
            }

            if !begun {
                return Ok(());
            }

            let mut off = 0.0;

            if found_at != 0 {
                let usable = self.usable_area();

                for c in columns.iter().take(found_at) {
                    off += usable.w * f64::from(c.get_column_width());
                }
            }

            for v in &visible {
                v.set_column_width(1.0 / visible.len() as f32);
            }

            self.scrolling_data.controller.set_offset(off);
            self.scrolling_data.recalculate(false);
        }

        Ok(())
    }

    /// `layout_msg`'s `focus` branch.
    fn layout_msg_focus(&self, args: &VarList) -> ErrorResult {
        let tdata = self.focused_data();
        let no_fallback = PNOFALLBACK.with(|v| v.get()) != 0;
        let wrap_focus = PCONFWRAPFOCUS.with(|v| v.get());

        let arg1 = args.get(1);
        if !tdata.valid() || arg1.is_empty() {
            return config_error(
                "no window to focus",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::NoTarget,
            );
        }

        // Determine if we're in vertical scroll mode (strips are horizontal)
        let is_vertical_scroll = self.get_dynamic_direction() == ScrollDirection::Down
            || self.get_dynamic_direction() == ScrollDirection::Up;

        // Map direction keys based on scroll mode:
        // Horizontal scroll (RIGHT/LEFT): u/d move within strip, l/r move between strips
        // Vertical scroll (DOWN/UP): l/r move within strip, u/d move between strips
        let dir_char = arg1.chars().next().unwrap_or('\0');

        // Convert to semantic directions
        let is_prev_in_strip = (!is_vertical_scroll && (dir_char == 'u' || dir_char == 't'))
            || (is_vertical_scroll && dir_char == 'l');
        let is_next_in_strip = (!is_vertical_scroll && (dir_char == 'b' || dir_char == 'd'))
            || (is_vertical_scroll && dir_char == 'r');
        let is_prev_strip = (!is_vertical_scroll && dir_char == 'l')
            || (is_vertical_scroll && (dir_char == 'u' || dir_char == 't'));
        let is_next_strip = (!is_vertical_scroll && dir_char == 'r')
            || (is_vertical_scroll && (dir_char == 'b' || dir_char == 'd'));

        let column = tdata.column.get().lock();

        if is_prev_in_strip {
            // Move to previous target within current strip
            let mut prev = column.prev(&tdata);
            if !prev.valid() {
                if !no_fallback {
                    prev = column.back();
                } else {
                    return config_error(
                        "fallback disabled (no target)",
                        ConfigErrorLevel::Warning,
                        ConfigErrorCode::NotFound,
                    );
                }
            }

            self.focus_target_update(prev.target.get().lock());
            self.warp_to_target(&prev);
        } else if is_next_in_strip {
            // Move to next target within current strip
            let mut next = column.next(&tdata);
            if !next.valid() {
                if !no_fallback {
                    next = column.front();
                } else {
                    return config_error(
                        "fallback disabled (no target)",
                        ConfigErrorLevel::Warning,
                        ConfigErrorCode::NotFound,
                    );
                }
            }

            self.focus_target_update(next.target.get().lock());
            self.warp_to_target(&next);
        } else if is_prev_strip {
            // Move to previous strip
            let mut prev = self.scrolling_data.prev(&column);
            if !prev.valid() {
                if no_fallback {
                    self.center_or_fit(&column);
                    self.scrolling_data.recalculate(false);
                    self.warp_to_target(&tdata);
                    return Ok(());
                } else {
                    let columns = self.scrolling_data.columns.snapshot();
                    prev = if wrap_focus == 1 {
                        columns[columns.len() - 1].clone()
                    } else {
                        columns[0].clone()
                    };
                }
            }

            let p_target_data = self.find_best_neighbor(&tdata, &prev);
            if p_target_data.valid() {
                self.focus_target_update(p_target_data.target.get().lock());
                self.center_or_fit(&prev);
                self.scrolling_data.recalculate(false);
                self.warp_to_target(&p_target_data);
            }
        } else if is_next_strip {
            // Move to next strip
            let mut next = self.scrolling_data.next(&column);
            if !next.valid() {
                if no_fallback {
                    self.center_or_fit(&column);
                    self.scrolling_data.recalculate(false);
                    self.warp_to_target(&tdata);
                    return Ok(());
                } else {
                    let columns = self.scrolling_data.columns.snapshot();
                    next = if wrap_focus == 1 {
                        columns[0].clone()
                    } else {
                        columns[columns.len() - 1].clone()
                    };
                }
            }

            let p_target_data = self.find_best_neighbor(&tdata, &next);
            if p_target_data.valid() {
                self.focus_target_update(p_target_data.target.get().lock());
                self.center_or_fit(&next);
                self.scrolling_data.recalculate(false);
                self.warp_to_target(&p_target_data);
            }
        }

        Ok(())
    }

    /// `layout_msg`'s `promote`, `consume`, `expel` and `consume_or_expel`
    /// branch.
    fn layout_msg_promote_consume_expel(&self, args: &VarList) -> ErrorResult {
        let tdata = self.focused_data();
        if !tdata.valid() {
            return config_error(
                "no window focused",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::NoTarget,
            );
        }

        let current_col = tdata.column.get().lock();
        if !current_col.valid() {
            return config_error(
                "no current col",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            );
        }

        // consume the first target from adjCol into dstCol
        let consume_target = |dst_col: &Sp<ColumnData>, adj_col: &Sp<ColumnData>| {
            let target = adj_col.front();
            adj_col.remove(&target.target.get().lock());
            dst_col.add_data(target);
            self.scrolling_data.center_or_fit_col(dst_col);
        };

        let arg0 = args.get(0);
        if arg0 == "promote" {
            let idx = self.scrolling_data.idx(&current_col);
            self.expel_target(
                &tdata,
                &current_col,
                if idx == -1 { None } else { Some(idx) },
            );
        } else if arg0 == "expel" {
            if current_col.target_datas.len() < 2 {
                return config_error(
                    "column has only one window",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::InvalidState,
                );
            }

            let last_target = current_col.back();
            let current_idx = self.scrolling_data.idx(&current_col);
            let next_col = self.scrolling_data.next(&current_col);
            let insert_idx = if !next_col.valid() {
                None
            } else {
                Some(current_idx)
            };

            self.expel_target(&last_target, &current_col, insert_idx);
        } else if arg0 == "consume" {
            let next_col = self.scrolling_data.next(&current_col);
            if !next_col.valid() {
                return config_error(
                    "no next column",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::NotFound,
                );
            }

            consume_target(&current_col, &next_col);
        } else if arg0 == "consume_or_expel" {
            if args.size() < 2 {
                return config_error(
                    "not enough args",
                    ConfigErrorLevel::Error,
                    ConfigErrorCode::InvalidArgument,
                );
            }

            let direction = args.get(1);
            let prev = direction == "prev";
            let next = direction == "next";

            if !prev && !next {
                return config_error(
                    "invalid direction, expected prev or next",
                    ConfigErrorLevel::Error,
                    ConfigErrorCode::InvalidArgument,
                );
            }

            if current_col.target_datas.len() > 1 {
                let current_idx = self.scrolling_data.idx(&current_col);
                self.expel_target(
                    &tdata,
                    &current_col,
                    Some(if prev { current_idx - 1 } else { current_idx }),
                );
            } else {
                let adj_col = if prev {
                    self.scrolling_data.prev(&current_col)
                } else {
                    self.scrolling_data.next(&current_col)
                };
                if !adj_col.valid() {
                    return config_error(
                        "no adjacent column",
                        ConfigErrorLevel::Warning,
                        ConfigErrorCode::NotFound,
                    );
                }

                current_col.remove(&tdata.target.get().lock());
                adj_col.add_data(tdata.clone());
                self.scrolling_data.center_or_fit_col(&adj_col);
            }
        }

        self.scrolling_data.recalculate(false);
        Ok(())
    }

    /// `layout_msg`'s `swapcol` branch.
    fn layout_msg_swapcol(&self, args: &VarList) -> ErrorResult {
        let wrap_swapcol = PCONFWRAPSWAPCOL.with(|v| v.get());

        if args.size() < 2 {
            return config_error(
                "not enough args",
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            );
        }

        let tdata = self.focused_data();
        if !tdata.valid() {
            return config_error(
                "no window",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::NoTarget,
            );
        }

        let current_col = tdata.column.get().lock();
        if !current_col.valid() {
            return config_error(
                "no current col",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            );
        }

        if self.scrolling_data.columns.len() < 2 {
            return config_error(
                "not enough columns to swap",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            );
        }

        let current_idx = self.scrolling_data.idx(&current_col);
        let col_count = self.scrolling_data.columns.len() as i64;

        if current_idx == -1 {
            return config_error(
                "no current column",
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            );
        }

        let direction = args.get(1);

        // wrap around swaps
        let target_idx = if direction == "l" {
            if wrap_swapcol == 1 {
                if current_idx == 0 {
                    col_count - 1
                } else {
                    current_idx - 1
                }
            } else if current_idx == 0 {
                0
            } else {
                current_idx - 1
            }
        } else if direction == "r" {
            if wrap_swapcol == 1 {
                if current_idx == col_count - 1 {
                    0
                } else {
                    current_idx + 1
                }
            } else if current_idx == col_count - 1 {
                col_count - 1
            } else {
                current_idx + 1
            }
        } else {
            return config_error(
                "no target (invalid direction?)",
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            );
        };

        self.scrolling_data
            .columns
            .with_mut(|v| v.swap(current_idx as usize, target_idx as usize));

        self.scrolling_data
            .controller
            .swap_strips(current_idx as usize, target_idx as usize);

        self.scrolling_data.center_or_fit_col(&current_col);
        self.scrolling_data.recalculate(false);
        Ok(())
    }
}

impl IModeAlgorithm for ScrollingAlgorithm {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }

    fn new_target(&self, target: Sp<dyn ITarget>) {
        let mut dropping_on = focus_state().window();

        if dropping_on.valid() && dropping_on.layout_target() == target {
            dropping_on = view_state().hit_test().window_at(
                G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
                RESERVED_EXTENTS | INPUT_EXTENTS,
                Sp::null(),
            );
        }

        let dropping_data = if dropping_on.valid() {
            self.data_for(&dropping_on.layout_target(), false)
        } else {
            Sp::null()
        };
        let mut dropping_column = if dropping_data.valid() {
            dropping_data.column.get().lock()
        } else {
            Sp::null()
        };
        let width = target
            .window()
            .rule_applicator
            .static_
            .borrow()
            .scrolling_width;

        if !dropping_column.valid() {
            let col = self.scrolling_data.add(width);
            col.add(target.clone());
            self.scrolling_data.fit_col(&col);
        } else {
            let drag = G_LAYOUT_MANAGER.pin();
            if drag.drag_controller().was_dragging_window()
                && drag.drag_controller().dragging_tiled()
            {
                drop(drag);
                // we are dropping a DnD on a different target.
                // for scrolling, if we are close to the edge (30%, because I said so)
                // make a new column, otherwise add.

                let mouse_pos = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
                let dropping_box = dropping_on
                    .logical_box()
                    .expect("a window always has a logical box");

                let mouse_cmp_axis = if self.scrolling_data.controller.is_primary_horizontal() {
                    mouse_pos.x
                } else {
                    mouse_pos.y
                };
                let dropping_range = if self.scrolling_data.controller.is_primary_horizontal() {
                    Vector2D::new(dropping_box.x, dropping_box.w)
                } else {
                    Vector2D::new(dropping_box.y, dropping_box.h)
                };

                let range_threshold: f32 = 0.3;
                let within_range_left = mouse_cmp_axis
                    <= dropping_range.x + (dropping_range.y * f64::from(range_threshold));
                let within_range = within_range_left
                    || mouse_cmp_axis
                        >= dropping_range.x + (dropping_range.y * f64::from(1.0 - range_threshold));

                if !within_range {
                    // we are not within edge range, so we drop into the column

                    if dropping_on.valid() {
                        let idx = dropping_column.idx(&dropping_on.layout_target());
                        let top = dropping_on
                            .get_window_ideal_bounding_box_ignore_reserved()
                            .middle()
                            .y
                            > G_INPUT_MANAGER.pin().get_mouse_coords_internal().y;
                        dropping_column.add_after(
                            target.clone(),
                            if top {
                                if idx == 0 { -1 } else { idx as i32 - 1 }
                            } else {
                                idx as i32
                            },
                        );
                    } else {
                        dropping_column.add(target.clone());
                    }
                } else {
                    // we are within the edge drop, make a new column

                    if within_range_left {
                        dropping_column = self.scrolling_data.add_after(
                            (self.scrolling_data.idx(&dropping_column) - 1) as i32,
                            None,
                        );
                    } else {
                        dropping_column = self
                            .scrolling_data
                            .add_after(self.scrolling_data.idx(&dropping_column) as i32, None);
                    }

                    dropping_column.add(target.clone());
                }

                self.scrolling_data.fit_col(&dropping_column);
            } else {
                drop(drag);
                let idx = self.scrolling_data.idx(&dropping_column);
                let col = if idx == -1 {
                    self.scrolling_data.add(width)
                } else {
                    self.scrolling_data.add_after(idx as i32, width)
                };
                col.add(target.clone());
                self.scrolling_data.fit_col(&col);
            }
        }

        self.scrolling_data.recalculate(false);
    }

    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        let _ = focal_point;
        self.new_target(target);
    }

    fn remove_target(&self, target: Sp<dyn ITarget>) {
        let data = self.data_for(&target, false);

        if !data.valid() {
            return;
        }

        // remove the FS state of a tiled window when it is being removed/floated -- This exception needs to exist for the float case as it's default handled
        if self
            .scrolling_fullscreen_handler
            .pin()
            .is_fullscreen(target.clone(), None, None)
        {
            fullscreen_controller().set_fullscreen_mode_full(
                &target.window(),
                Some(FullscreenMode::None),
                None,
                None,
                FullscreenMutationContext::Normal,
            );
        }

        if !self.scrolling_data.next(&data.column.get().lock()).valid()
            && data.column.get().pin().target_datas.len() <= 1
        {
            // move the view if this is the last column
            let usable = self.usable_area();
            let is_primary_horiz = self.scrolling_data.controller.is_primary_horizontal();
            let usable_primary = if is_primary_horiz { usable.w } else { usable.h };
            self.scrolling_data.controller.adjust_offset(
                -(usable_primary * f64::from(data.column.get().pin().get_column_width())),
            );
        }

        data.column.get().pin().remove(&target);

        if !data.column.get().valid() {
            // column got removed, let's ensure we don't leave any cringe extra space
            let usable = self.usable_area();
            let is_primary_horiz = self.scrolling_data.controller.is_primary_horizontal();
            let usable_primary = if is_primary_horiz { usable.w } else { usable.h };
            let new_offset = clamp(
                self.scrolling_data.controller.get_offset(),
                0.0,
                (self.scrolling_data.max_width() - usable_primary).max(1.0),
            );
            self.scrolling_data.controller.set_offset(new_offset);
        }

        self.scrolling_data.recalculate(false);
    }

    fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        let mut corner = corner;
        if !valid_mapped(&target.window()) {
            return;
        }

        let data = self.data_for(&target, false);

        if !data.valid() {
            let pwindow = target.window();
            pwindow.resize(
                (pwindow.size(GeometricValueType::Goal) + delta).clamp(
                    &pwindow
                        .rule_applicator
                        .min_size()
                        .borrow()
                        .value_or(Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE)),
                    &pwindow
                        .rule_applicator
                        .max_size()
                        .borrow()
                        .value_or(Vector2D::new(f64::INFINITY, f64::INFINITY)),
                ),
            );
            pwindow.presentation().update_decorations();
            return;
        }

        if !data.column.get().valid() || !data.column.get().pin().scrolling_data.get().valid() {
            return;
        }

        let adjusted_delta = if self.scrolling_data.controller.is_primary_horizontal() {
            delta
        } else {
            Vector2D::new(delta.y, delta.x)
        };
        let usable = self.usable_area();
        let delta_as_perc = adjusted_delta / usable.size();
        let mut mod_delta = adjusted_delta;

        let curr_column = data.column.get().lock();
        let col_idx = self.scrolling_data.idx(&curr_column);

        if col_idx < 0 {
            return;
        }

        let controller = &self.scrolling_data.controller;
        let current_start =
            controller.calculate_strip_start(col_idx as usize, &usable, fs_on_one());
        let current_size = controller.calculate_strip_size(col_idx as usize, &usable, fs_on_one());
        let current_end = current_start + current_size;

        let camera_offset = controller.get_offset();
        let is_primary_horiz = controller.is_primary_horizontal();
        let usable_primary = if is_primary_horiz { usable.w } else { usable.h };

        let on_screen_start = current_start - camera_offset;
        let on_screen_end = current_end - camera_offset;

        // set the offset because we'll prevent centering during a drag
        controller.set_offset(camera_offset);

        let resizing_left = if is_primary_horiz {
            edge_left(i32::from(corner))
        } else {
            edge_top(i32::from(corner))
        };

        if resizing_left {
            // resize from left edge (inner edge) - grow/shrink column width and adjust offset to keep RIGHT edge stationary
            let old_width = curr_column.get_column_width();
            let requested_delta = -(delta_as_perc.x as f32); // negative delta means grow when dragging left
            let mut actual_delta = requested_delta;

            // clamp delta so we don't shrink below MIN or grow above MAX
            let new_width_unclamped = old_width + actual_delta;
            let new_width_clamped = clamp(new_width_unclamped, MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH);
            actual_delta = new_width_clamped - old_width;

            if f64::from(actual_delta) * usable_primary > on_screen_start {
                actual_delta = (on_screen_start / usable_primary) as f32;
            }

            if actual_delta != 0.0 {
                curr_column.set_column_width(old_width + actual_delta);
                // adjust camera offset so the RIGHT edge stays stationary on screen
                // when column grows (actualDelta > 0), we need to increase offset by the same amount
                controller.adjust_offset(f64::from(actual_delta) * usable_primary);
            }
        } else {
            // resize from right edge (outer edge) - adjust column width only, keep left edge fixed
            let old_width = curr_column.get_column_width();
            let requested_delta = delta_as_perc.x as f32;
            let mut actual_delta = requested_delta;

            // clamp delta so we don't shrink below MIN or grow above MAX
            let new_width_unclamped = old_width + actual_delta;
            let new_width_clamped = clamp(new_width_unclamped, MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH);
            actual_delta = new_width_clamped - old_width;

            // also clamp so right edge doesn't go past right viewport boundary
            if on_screen_end + (f64::from(actual_delta) * usable_primary) > usable_primary {
                actual_delta = ((usable_primary - on_screen_end) / usable_primary) as f32;
            }

            if actual_delta != 0.0 {
                curr_column.set_column_width(old_width + actual_delta);
            }
        }

        if data.column.get().pin().target_datas.len() > 1 {
            let curr_td = data.clone();
            let next_td = data.column.get().pin().next(&data);
            let prev_td = data.column.get().pin().prev(&data);
            if corner == CORNER_NONE {
                if !prev_td.valid() {
                    corner = CORNER_BOTTOMRIGHT;
                } else {
                    corner = CORNER_TOPRIGHT;
                    mod_delta.y *= -1.0;
                }
            }

            if edge_bottom(i32::from(corner)) && next_td.valid() {
                let next_size = curr_column.get_target_size_for(&next_td);
                let curr_size = curr_column.get_target_size_for(&curr_td);

                if !(next_size <= MIN_ROW_HEIGHT && mod_delta.y >= 0.0) {
                    let adjust = clamp(
                        (mod_delta.y / usable.h) as f32,
                        -curr_size + MIN_ROW_HEIGHT,
                        next_size - MIN_ROW_HEIGHT,
                    );

                    curr_column.set_target_size_for(
                        &next_td,
                        clamp(next_size - adjust, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT),
                    );
                    curr_column.set_target_size_for(
                        &curr_td,
                        clamp(curr_size + adjust, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT),
                    );
                }
            } else if edge_top(i32::from(corner)) && prev_td.valid() {
                let prev_size = curr_column.get_target_size_for(&prev_td);
                let curr_size = curr_column.get_target_size_for(&curr_td);

                if !((prev_size <= MIN_ROW_HEIGHT && mod_delta.y <= 0.0)
                    || (curr_size <= MIN_ROW_HEIGHT && delta.y >= 0.0))
                {
                    let adjust = clamp(
                        (mod_delta.y / usable.h) as f32,
                        -(prev_size - MIN_ROW_HEIGHT),
                        curr_size - MIN_ROW_HEIGHT,
                    );

                    curr_column.set_target_size_for(
                        &prev_td,
                        clamp(prev_size + adjust, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT),
                    );
                    curr_column.set_target_size_for(
                        &curr_td,
                        clamp(curr_size - adjust, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT),
                    );
                }
            }
        }

        self.scrolling_data.recalculate(true);
    }

    fn recalculate(&self, reason: RecalculateReason) {
        // guard against recalculation during transitional monitor states
        // (e.g. monitor reconnecting after suspend where workspace/monitor may not be ready)
        let parent = self.mode.parent.get().lock();
        if !parent.valid()
            || !parent.space().valid()
            || !parent.space().workspace().valid()
            || !parent.space().workspace().monitor.get().valid()
        {
            return;
        }

        if focus_state().window().valid() {
            let target = focus_state().window().layout_target();

            let targetdata = self.data_for(&target, false);

            if targetdata.valid()
                && !self
                    .scrolling_data
                    .visible(&targetdata.column.get().lock(), true)
            {
                /* guard against unwanted scrolling viewport moves - If recalculate() was called, it is assumed that either the INPUT_MODE will be HARD (i.e. it is meant to move the scrolling viewport) or
                it is not meant to move the scrolling viewport.
                (e.g. changing workspace to a scrolling layout workspace fits the focused window in that workspace into view) */
                if is_hard_recalculate_reason(reason) {
                    self.focus_on_input(focus_state().window().layout_target(), InputMode::Hard);
                }
            }
        }

        self.scrolling_data.recalculate(false);
    }

    fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        let node_a = self.data_for(&a, false);
        let node_b = self.data_for(&b, false);

        if node_a.valid() {
            node_a.target.set(b.downgrade());
        }
        if node_b.valid() {
            node_b.target.set(a.downgrade());
        }

        self.scrolling_data.recalculate(false);
    }

    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        self.move_target_to(t, dir, silent);
    }

    fn layout_msg(&self, sv: &str) -> ErrorResult {
        let invalid_arg = |msg: &str| -> ErrorResult {
            config_error(
                msg,
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            )
        };
        let no_target = |msg: &str| -> ErrorResult {
            config_error(msg, ConfigErrorLevel::Warning, ConfigErrorCode::NoTarget)
        };
        let state_err = |msg: &str| -> ErrorResult {
            config_error(
                msg,
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            )
        };

        let args = VarList::new(sv, 0, ' ', false);
        let arg0 = args.get(0);
        if arg0 == "move" {
            let arg1 = args.get(1);
            if arg1 == "+col" || arg1 == "col" {
                let tdata = self.focused_data();
                if !tdata.valid() {
                    return no_target("no window");
                }

                let col = self.scrolling_data.next(&tdata.column.get().lock());
                if !col.valid() {
                    // move to max
                    let max_offset = self.scrolling_data.max_width();
                    self.scrolling_data.controller.set_offset(max_offset);
                    self.scrolling_data.recalculate(false);
                    self.focus_target_update(Sp::null());
                    return Ok(());
                }

                self.center_or_fit(&col);
                self.scrolling_data.recalculate(false);

                self.focus_target_update(col.front().target.get().lock());
                self.warp_to_target(&col.front());

                return Ok(());
            } else if arg1 == "-col" {
                let tdata = self.focused_data();
                if !tdata.valid() {
                    if !self.scrolling_data.columns.is_empty() {
                        let columns = self.scrolling_data.columns.snapshot();
                        let back = columns[columns.len() - 1].clone();
                        self.scrolling_data.center_col(&back);
                        self.scrolling_data.recalculate(false);
                        self.focus_target_update(back.back().target.get().lock());
                        self.warp_to_target(&back.back());
                    }

                    return Ok(());
                }

                let col = self.scrolling_data.prev(&tdata.column.get().lock());
                if !col.valid() {
                    return Ok(());
                }

                self.center_or_fit(&col);
                self.scrolling_data.recalculate(false);

                self.focus_target_update(col.back().target.get().lock());
                self.warp_to_target(&col.front());

                return Ok(());
            }

            let Some(plusminus) = get_plus_minus_keyword_result(&arg1, 0.0) else {
                return invalid_arg("failed to parse offset");
            };

            self.scrolling_data
                .controller
                .adjust_offset(-f64::from(plusminus));
            self.scrolling_data.recalculate(false);

            let atcenter = self.scrolling_data.at_center();

            self.focus_target_update(if atcenter.valid() {
                atcenter.front().target.get().lock()
            } else {
                Sp::null()
            });
        } else if arg0 == "colresize" {
            let tdata = self.focused_data();

            if !tdata.valid() {
                return Ok(());
            }

            return self.layout_msg_colresize(&args, &tdata);
        } else if arg0 == "fit" {
            return self.layout_msg_fit(&args);
        } else if arg0 == "focus" {
            return self.layout_msg_focus(&args);
        } else if arg0 == "promote"
            || arg0 == "consume"
            || arg0 == "expel"
            || arg0 == "consume_or_expel"
        {
            return self.layout_msg_promote_consume_expel(&args);
        } else if arg0 == "swapcol" {
            return self.layout_msg_swapcol(&args);
        } else if arg0 == "center" {
            let tdata = self.focused_data();
            if !tdata.valid() {
                return no_target("no window");
            }

            let current_col = tdata.column.get().lock();
            if !current_col.valid() {
                return state_err("no current col");
            }

            self.scrolling_data.center_col(&current_col);
            self.scrolling_data.recalculate(false);
        } else if arg0 == "inhibit_scroll" {
            // Inhibits/Uninhibits scrolling: The tape does not move for the currently active workspace while this option is active

            if args.size() > 2 {
                return invalid_arg("too many args");
            }

            // Toggle
            if args.size() == 1 {
                if self
                    .scrolling_data
                    .controller
                    .get_scroll_inhibitor()
                    .borrow()
                    .is_inhibited
                {
                    self.uninhibit_scroll();
                } else {
                    self.inhibit_scroll();
                }
            }
            // Explicit Disable
            else if args.get(1) == "0" || args.get(1) == "false" {
                self.uninhibit_scroll();
            }
            // Explicit Enable
            else {
                self.inhibit_scroll();
            }
        } else if arg0 == "fit_into_view" {
            // makes the currently active column complately visible

            let pwindow = focus_state().window();

            if !pwindow.valid() {
                return no_target("no focused window");
            }

            let wdata = self.data_for(&pwindow.layout_target(), false);

            if !wdata.valid() || self.scrolling_data.columns.is_empty() {
                return state_err("can't fit: no window or columns");
            }

            self.scrolling_data
                .center_or_fit_col(&wdata.column.get().lock());
            self.scrolling_data.recalculate(false);
        } else {
            return invalid_arg("no such layoutmsg for scrolling");
        }

        Ok(())
    }

    fn predict_size_for_new_target(&self) -> Option<Vector2D> {
        None
    }

    fn get_fs_handler(&self) -> Wp<dyn IFullscreenHandler> {
        upcast!(
            self.scrolling_fullscreen_handler.downgrade(),
            dyn IFullscreenHandler
        )
    }
}

impl ITiledAlgorithm for ScrollingAlgorithm {
    fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        let center = old.position().middle();

        let node = self.closest_node(&center);

        if !node.valid() {
            return Sp::null();
        }

        node.target.get().lock()
    }

    /// HyperWM (docs/OVERVIEW.md section 13.2 item 3): the tape's order as it is laid out
    /// on screen, the columns left to right and the windows within a column top to bottom. The strips stand in the
    /// tape's order along the primary axis, flipped for the reversed directions (`left`, `up`:
    /// `ScrollTapeController::calculate_strip_box`), and a strip's targets in their order along the secondary axis,
    /// never flipped (`calculate_target_box`); with a vertical direction the strips are rows, top to bottom, and their
    /// windows left to right.
    fn window_order(&self) -> Option<Vec<Sp<dyn ITarget>>> {
        let mut columns = self.scrolling_data.columns.snapshot();
        if self.scrolling_data.controller.is_reversed() {
            columns.reverse();
        }
        Some(
            columns
                .iter()
                .flat_map(|column| column.target_datas.snapshot())
                .map(|data| data.target.get().lock())
                .filter(|target| target.valid())
                .collect(),
        )
    }
}
