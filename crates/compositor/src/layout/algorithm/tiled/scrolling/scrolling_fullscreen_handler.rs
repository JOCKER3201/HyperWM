// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.
//
// The scrolling algorithm reference is a `Wp`; the base's algorithm (the same object) is set by `ScrollingAlgorithm::create()` once the algorithm is held. `space()` is computed through the scrolling algorithm.
// The fullscreen targets are a `HashMap`; the loops that erase while iterating walk a snapshot of the keys and skip keys that are gone (an erase only invalidates the erased element; the insertions are deferred to the end, "to prevent a rehash", or followed by a restart).
// In the destructor an unset compositor (teardown, tests without one) counts as shutting down.

use std::collections::{HashMap, HashSet};

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast};

use crate::animation::workspace_animation_controller::{
    AnimationType, set_fullscreen_fade_animation,
};
use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::config::supplementary::prop_refresher::prop_refresher::{
    REFRESH_MONITOR_STATES, REFRESH_WINDOW_STATES, refresher,
};
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::rule::rule::{
    RULE_PROP_FULLSCREEN, RULE_PROP_FULLSCREENSTATE_CLIENT, RULE_PROP_FULLSCREENSTATE_INTERNAL,
    RULE_PROP_ON_WORKSPACE,
};
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::layer_surface::LayerFlags;
use crate::desktop::view::window::window::WindowState;
use crate::layout::algorithm::algorithm::Algorithm;
use crate::layout::algorithm::tiled::scrolling::scrolling_algorithm::{
    ColumnData, ScrollingAlgorithm, ScrollingTargetData,
};
use crate::layout::space::space::Space;
use crate::layout::target::target::{ITarget, TargetType};
use crate::layout::target::window_group_target::WindowGroupTarget;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller;
use crate::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenModes, FullscreenMutationContext,
};
use crate::managers::fullscreen::handler::fullscreen_handler::{
    FULLSCREEN_HANDLER_SCROLLING, FullscreenHandlerBase, FullscreenHandlerKind, FullscreenRequest,
    FullscreenRequestResult, IFullscreenHandler,
};
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::render::renderer::G_RENDERER;

thread_local! {
    static PDIRECTSCANOUT: ConfigValue<i64> = ConfigValue::new("render:direct_scanout");
    static PFSONONE: ConfigValue<i64> = ConfigValue::new("scrolling:fullscreen_on_one_column");
}

/// The scroll state of a fullscreen target.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FullscreenScrollState {
    pub mode: FullscreenModes,
    pub restore_column_width: Option<f32>,
}

/// The state of the hiding of windows under a fullscreen window.
#[derive(Default)]
struct ScrollingFullscreenWindowHidingState {
    last_tiled_layout_managed_fs_window: WindowWp,
    last_tiled_layout_managed_fs_window_mode: FullscreenMode,
    hidden_floating_windows_under_fs_window: HashSet<WindowWp>,
}

/// Whether the window's content type asks for direct scanout under
/// `render:direct_scanout` 2 (the game content type).
fn direct_scanout_applies(window: &WindowSp) -> bool {
    let ds = PDIRECTSCANOUT.with(|v| v.get());
    ds == 1
        || (ds == 2
            && window.get_content_type()
                == crate::protocols::types::content_type::ContentType::Game)
}

/// The fullscreen handler of the scrolling layout.
pub struct ScrollingFullscreenHandler {
    base: FullscreenHandlerBase,
    /// The state of the hidden fullscreen windows.
    fullscreen_window_hiding_state: Mut<ScrollingFullscreenWindowHidingState>,
    /// The scrolling algorithm.
    scrolling_algorithm: Wp<ScrollingAlgorithm>,
    /// Tracks FSed Targets (internal OR client).
    fs_targets: Mut<HashMap<Wp<dyn ITarget>, FullscreenScrollState>>,
    /// Whether fullscreen targets are being synced.
    syncing_fullscreen_targets: Mut<bool>,
}

impl Object for ScrollingFullscreenHandler {
    /// Tears the handler down.
    fn destructor(&self) {
        // No need for extra cleanup of FS lists when compositor is shutting down anyway
        if G_COMPOSITOR
            .try_pin()
            .is_none_or(|c| c.is_shutting_down.get())
        {
            return;
        }

        // sift through any expired entries in case the following loop fucks us - read `remove_fs_target`
        let expired: Vec<Wp<dyn ITarget>> = self
            .fs_targets
            .with(|m| m.keys().filter(|k| !k.valid()).cloned().collect());
        self.fs_targets.with_mut(|m| {
            for k in &expired {
                m.remove(k);
            }
        });

        let keys: Vec<Wp<dyn ITarget>> = self.fs_targets.with(|m| m.keys().cloned().collect());
        for key in keys {
            if !self.fs_targets.with(|m| m.contains_key(&key)) {
                continue;
            }
            self.remove_fs_target(key.lock(), false);
        }
        self.update_fullscreen_fade(false);
    }
}

hyperwm_utils::impl_castable!(ScrollingFullscreenHandler: dyn IFullscreenHandler);

impl ScrollingFullscreenHandler {
    /// Creates the handler of an algorithm.
    pub fn new(algorithm: Wp<ScrollingAlgorithm>) -> ScrollingFullscreenHandler {
        // The handler is built inside `make_unique_cyclic`, where the weak pointer
        // to the algorithm under construction exists but is not yet valid, so
        // only a missing handle (a null `Wp`, address 0) counts as missing.
        if algorithm.addr() == 0 {
            log!(
                Crit,
                "ScrollingFullscreenHandler failed during construction: Owning layout algorithm does not exist!"
            );
        }

        ScrollingFullscreenHandler {
            base: FullscreenHandlerBase::new(Wp::null(), FULLSCREEN_HANDLER_SCROLLING),
            fullscreen_window_hiding_state: Mut::new(
                ScrollingFullscreenWindowHidingState::default(),
            ),
            scrolling_algorithm: algorithm,
            fs_targets: Mut::new(HashMap::new()),
            syncing_fullscreen_targets: Mut::new(false),
        }
    }

    /// The space of the scrolling algorithm.
    fn space(&self) -> Sp<Space> {
        let Some(algorithm) = self.scrolling_algorithm.try_pin() else {
            return Sp::null();
        };
        let parent: Sp<Algorithm> = algorithm.parent().lock();
        if !parent.valid() || !parent.space().valid() {
            return Sp::null();
        }
        parent.space()
    }

    /// The tracked state of `target`.
    fn fs_state(&self, target: &Sp<dyn ITarget>) -> Option<FullscreenScrollState> {
        let key = target.downgrade();
        self.fs_targets.with(|m| m.get(&key).copied())
    }

    /// Whether the fullscreen targets hold `target`'s key (a snapshot key, possibly
    /// expired).
    fn has_key(&self, key: &Wp<dyn ITarget>) -> bool {
        self.fs_targets.with(|m| m.contains_key(key))
    }

    /// A window group's FS state is considered to be owned by its current
    /// window: the current window's target, `None` for a group without one.
    fn resolve_group(target: Sp<dyn ITarget>) -> Option<Sp<dyn ITarget>> {
        let window_group_target = dynamic_pointer_cast::<WindowGroupTarget, _>(&target);
        if window_group_target.valid() && target.type_() == TargetType::Group {
            let group = window_group_target.get_group();
            if group.valid() && group.current().valid() && group.current().window_target().valid() {
                return Some(hyperwm_utils::upcast!(
                    group.current().window_target(),
                    dyn ITarget
                ));
            }
            return None;
        }
        Some(target)
    }

    /// Helper of the recalculation of the scrolling data: handles the fullscreen target that currently covers the monitor.
    pub fn s_scrolling_data_recalculate_helper(
        &self,
        current_covering_fs_tdata: Sp<ScrollingTargetData>,
        monitor: MonitorSp,
    ) {
        // TODO Decouple FS logic from `ScrollingData::recalculate` to avoid having to schedule a prop refresh: it has to be here and it's a mess because `recalculate` handled scrolling
        // onto/away from FS windows and this process doesn't call the controller's FS setters which are normally responsible for handling window rule checks.

        if current_covering_fs_tdata.valid()
            && !current_covering_fs_tdata.target.get().valid()
            && self.space().valid()
            && self.space().workspace().valid()
        {
            return;
        }

        // This would not have been updated to the new value it might have yet at this point
        let last_fs_layout_handled_tiled_window = self
            .fullscreen_window_hiding_state
            .borrow()
            .last_tiled_layout_managed_fs_window
            .lock();
        // If window group, grabs the current window
        let current_layout_handled_fs_window = if current_covering_fs_tdata.valid() {
            current_covering_fs_tdata.target.get().pin().window()
        } else {
            Sp::null()
        };
        let last_mode = self
            .fullscreen_window_hiding_state
            .borrow()
            .last_tiled_layout_managed_fs_window_mode;

        /* These checks must be kept synced with ScrollingFullscreenHandler::set_no_members_above_fullscreen()'s */

        // If there's a new covering FS window, the covering FS window has its mode changed (maximised -> fullscreen), or we scrolled onto a covering FS window
        let covering_fs_window_state_positive = current_covering_fs_tdata.valid()
            && (current_layout_handled_fs_window != last_fs_layout_handled_tiled_window
                || self
                    .get_fullscreen_modes(current_covering_fs_tdata.target.get().lock())
                    .internal
                    != last_mode);

        // check that LAST_FS_LAYOUTMANAGED_TILED_WINDOW was not unfullscreened
        let scrolling_away_from_covering_fs_window = last_fs_layout_handled_tiled_window.valid()
            && self
                .get_fullscreen_modes(last_fs_layout_handled_tiled_window.layout_target())
                .internal
                != FullscreenMode::None
            // Current widnow is not FS or it's not the same FS window we were on
            && (!current_covering_fs_tdata.valid() || last_fs_layout_handled_tiled_window != current_layout_handled_fs_window);

        // If scrolling away from or unFsing the covering FS window
        let covering_fs_window_state_negative = scrolling_away_from_covering_fs_window
            || (!current_covering_fs_tdata.valid()
                && last_fs_layout_handled_tiled_window.valid()
                && self
                    .get_fullscreen_modes(last_fs_layout_handled_tiled_window.layout_target())
                    .internal
                    == FullscreenMode::None);

        /*
            Refreshing window rules and decos
        */

        // Scrolling onto or have a new FS window
        if covering_fs_window_state_positive {
            // If window group, get the current window
            let last_fs_window_target = current_covering_fs_tdata
                .target
                .get()
                .pin()
                .window()
                .window_target();

            // Needn't set pos/size here as recalc correctly handles accounting for reserved areas, etc...
            // We need to update the application of window rules here
            self.update_target_rules_and_decos(hyperwm_utils::upcast!(
                last_fs_window_target,
                dyn ITarget
            ));
        }
        // Scrolling away from an FS window
        else if covering_fs_window_state_negative {
            self.update_target_rules_and_decos(hyperwm_utils::upcast!(
                last_fs_layout_handled_tiled_window.window_target(),
                dyn ITarget
            ));
        }

        /*
            Setting DS and VRR
        */

        // If a window is being un-FSed, set its DS and VRR in `request_fullscreen`
        // If we are scrolling away from an FS window that is not unFSed yet, we set its DS and VRR in `s_scrolling_data_recalculate_helper`
        // If a window is being FS-ed, or we are scrolling onto a FSed window, we set its DS and VRR in `s_scrolling_data_recalculate_helper`

        // If we are scrolling away from a layout managed tiled FS window, send it a regular tranche
        // we need only check its internal state as if the window was saved in lastTiledLayoutManagedFsWindow, it is guaranteed to be as its name suggests
        if scrolling_away_from_covering_fs_window {
            // send a regular tranche
            // ignore if DS is disabled.
            if direct_scanout_applies(&last_fs_layout_handled_tiled_window) {
                let surf = last_fs_layout_handled_tiled_window.get_solitary_resource();
                if surf.valid() {
                    if let Some(renderer) = G_RENDERER.try_pin() {
                        renderer.set_surface_scanout_mode(surf, Sp::null());
                    }
                }
            }
        }
        // If we are scrolling onto, or have newly FSed a window
        else if covering_fs_window_state_positive
            && direct_scanout_applies(&current_layout_handled_fs_window)
        {
            // send a scanout tranche
            // ignore if DS is disabled.
            let surf = current_layout_handled_fs_window.get_solitary_resource();
            if surf.valid() {
                if let Some(renderer) = G_RENDERER.try_pin() {
                    renderer.set_surface_scanout_mode(surf, monitor.self_.get().lock());
                }
            }
        }
        monitor_rule_mgr().pin().ensure_vrr(Some(&monitor));

        /*
            Updating window visibility states, animation, prev covering FS window info
        */

        // Keep logic in sync with `set_no_members_above_fullscreen`
        let detect_if_window_hiding_out_of_sync = || -> bool {
            for w in window_state().windows() {
                if !w.valid() || w.workspace.get() != self.space().workspace() {
                    continue;
                }

                if w != current_layout_handled_fs_window
                    && !(w.state.get() & WindowState::PINNED).any()
                {
                    // If it the window was hidden when the UNDERLYING_FS_WINDOW was FSed, or it is a tiled window; it remains hidden. else, it is allowed ontop of it
                    let hidden = self
                        .fullscreen_window_hiding_state
                        .borrow()
                        .hidden_floating_windows_under_fs_window
                        .contains(&w.downgrade());
                    if w.is_allowed_over_fullscreen() != (w.is_floating() && !hidden) {
                        return true;
                    }
                }
            }

            // Not checking layers here since notifications (-> layers) ontop of scrolling FS windows cause cursor flicks.

            // Let newly spawned layers detect if there is a covering FS present themselves

            // This is not a problem in the case of the default handled covering floating FS window being unFSed
            // as layers are not set as above fullscreen after a window is unFSed in any case, therefore we let the default FS handler handle leayers itself

            false
        };

        if covering_fs_window_state_positive
            || scrolling_away_from_covering_fs_window
            || covering_fs_window_state_negative
            // For when you unFS the (default handled) covering floating FS window ontop of a Layout handled tiled covering FS window.
            || (current_covering_fs_tdata.valid() && detect_if_window_hiding_out_of_sync())
        {
            /*
                DS and VRR setting must run before setNoMembersAboveFullscreen() because we need the last tiled layout managed fullscreen window before it is reset when no fullscreen

                It is IMPERATIVE that setNoMembersAboveFullscreen() is NOT called before this when FSing or unFSing a window. We need the information about the prev/current FS window to survive till here!

                If window group, gets the current window
            */
            self.set_no_members_above_fullscreen(Some(if current_covering_fs_tdata.valid() {
                current_covering_fs_tdata
                    .target
                    .get()
                    .pin()
                    .window()
                    .layout_target()
            } else {
                Sp::null()
            }));
            // Must run after `set_no_members_above_fullscreen` so it can properly set the windows' `allowed_over_fullscreen` attributes
            self.update_fullscreen_fade(current_covering_fs_tdata.valid());
        }
    }

    /// Saves the current fullscreen window and all hidden floating windows:
    /// the fullscreen window must be tiled, layout handled, and cover the whole
    /// monitor or work area.
    fn save_current_fs_and_all_hidden_floating_windows(&self, fullscreen_window: &WindowSp) {
        // We are using the same logic as `set_no_members_above_fullscreen` + a float check.
        // keep logic here in sync with `set_no_members_above_fullscreen`

        let mode = self
            .get_fullscreen_modes(hyperwm_utils::upcast!(
                fullscreen_window.window_target(),
                dyn ITarget
            ))
            .internal;
        {
            let mut state = self.fullscreen_window_hiding_state.borrow_mut(); // leaf
            state.last_tiled_layout_managed_fs_window = fullscreen_window.downgrade();
            state.last_tiled_layout_managed_fs_window_mode = mode;
        }

        let _workspace = fullscreen_window.workspace.get();

        for w in window_state().windows() {
            if !w.valid() || w.workspace.get() != self.space().workspace() {
                continue;
            }

            if w != *fullscreen_window
                && !(w.state.get() & WindowState::PINNED).any()
                && w.is_floating()
            {
                self.fullscreen_window_hiding_state
                    .borrow_mut()
                    .hidden_floating_windows_under_fs_window
                    .insert(w.downgrade());
            }
        }
    }

    /// The width of the fullscreen column.
    fn fullscreen_column_width(&self) -> f32 {
        let algorithm = self.scrolling_algorithm.pin();
        if !self.space().valid()
            || !self.space().workspace().valid()
            || !self.space().workspace().monitor.get().valid()
            || !algorithm.scrolling_data().valid()
            || !algorithm.scrolling_data().controller.valid()
        {
            return 1.0;
        }

        let usable = algorithm.usable_area();
        let monbox = self.space().workspace().monitor.get().pin().logical_box();
        let primary_horiz = algorithm
            .scrolling_data()
            .controller
            .is_primary_horizontal();
        let usable_primary = if primary_horiz { usable.w } else { usable.h };
        let monitor_primary = if primary_horiz { monbox.w } else { monbox.h };

        if usable_primary <= 0.0 {
            return 1.0;
        }

        1.0_f32.max((monitor_primary / usable_primary) as f32)
    }

    /// Whether the column covers the monitor.
    fn column_covers_monitor(&self, col: &Sp<ColumnData>) -> bool {
        let algorithm = self.scrolling_algorithm.pin();
        let scrollingdata = algorithm.scrolling_data();

        if !col.valid()
            || !scrollingdata.valid()
            || !scrollingdata.controller.valid()
            || !self.space().valid()
            || !self.space().workspace().valid()
            || !self.space().workspace().monitor.get().valid()
        {
            return false;
        }

        let col_idx = scrollingdata.idx(col);
        if col_idx < 0 {
            return false;
        }

        let fs_on_one = PFSONONE.with(|v| v.get()) != 0;

        let usable = algorithm.usable_area();
        let primary_horiz = scrollingdata.controller.is_primary_horizontal();
        let view_size = if primary_horiz { usable.w } else { usable.h };
        let view_start = scrollingdata.controller.get_offset();
        let view_end = view_start + view_size;
        let col_start =
            scrollingdata
                .controller
                .calculate_strip_start(col_idx as usize, &usable, fs_on_one);
        let col_end = col_start
            + scrollingdata
                .controller
                .calculate_strip_size(col_idx as usize, &usable, fs_on_one);

        col_start <= view_start + 1.0 && col_end >= view_end - 1.0
    }

    /// Whether the column covers the work area.
    fn column_covers_work_area(&self, col: &Sp<ColumnData>) -> bool {
        // Covers Monitor check also works for maximised windows in scrolling layout.
        self.column_covers_monitor(col)
    }

    /// Updates the fullscreen fade.
    fn update_fullscreen_fade(&self, covers_monitor: bool) {
        let keys: Vec<Wp<dyn ITarget>> = self.fs_targets.with(|m| m.keys().cloned().collect());
        if !covers_monitor {
            // prevent stuck focus
            G_INPUT_MANAGER.pin().unconstrain_mouse();
            for fs in keys {
                let Some(target) = fs.try_pin() else {
                    continue;
                };
                if target.window().valid() {
                    target.window().window_target().set_cant_lock_cursor(true);
                }
            }
        } else {
            for fs in keys {
                let Some(target) = fs.try_pin() else {
                    continue;
                };

                if target.window().valid() {
                    target.window().window_target().set_cant_lock_cursor(false);
                }
            }
        }

        if !self.space().valid() || !self.space().workspace().valid() {
            return;
        }

        set_fullscreen_fade_animation(
            &self.space().workspace(),
            if covers_monitor {
                AnimationType::In
            } else {
                AnimationType::Out
            },
        );
    }

    /// The column width of a target before it was made fullscreen or maximized.
    fn get_target_column_width_before_fullscreen_or_maximise(
        &self,
        target: &Sp<dyn ITarget>,
    ) -> f32 {
        // fallback to col width of 0.5F

        if !target.valid() || !self.is_fullscreen(target.clone(), None, None) {
            return 0.5;
        }

        let Some(state) = self.fs_state(target) else {
            return 0.5;
        };

        state.restore_column_width.unwrap_or(0.5)
    }

    /// The tracked fullscreen targets and their state.
    pub fn fs_targets(&self) -> Vec<(Wp<dyn ITarget>, FullscreenScrollState)> {
        self.fs_targets
            .with(|m| m.iter().map(|(k, v)| (k.clone(), *v)).collect())
    }

    /// The last tiled, layout-managed fullscreen window.
    pub fn last_tiled_layout_managed_fs_window(&self) -> WindowWp {
        self.fullscreen_window_hiding_state
            .borrow()
            .last_tiled_layout_managed_fs_window
            .clone()
    }

    /// Whether the hidden floating windows under the fullscreen window
    /// contains `w`.
    pub fn hides_floating_window(&self, w: &WindowSp) -> bool {
        self.fullscreen_window_hiding_state
            .borrow()
            .hidden_floating_windows_under_fs_window
            .contains(&w.downgrade())
    }
}

impl IFullscreenHandler for ScrollingFullscreenHandler {
    fn fullscreen_handler_base(&self) -> &FullscreenHandlerBase {
        &self.base
    }

    fn is_fullscreen(
        &self,
        target: Sp<dyn ITarget>,
        mode: Option<FullscreenMode>,
        covering: Option<bool>,
    ) -> bool {
        // Mode checking logic is the same as `get_fullscreen_modes` - keep it in sync

        if mode.unwrap_or(FullscreenMode::Fullscreen) == FullscreenMode::None {
            log!(
                Err,
                "Passed mode = FSMODE_NONE into is_fullscreen(). Negating the result instead"
            );
            let _ = !self.is_fullscreen(target.clone(), None, covering);
        }

        if !target.valid() {
            return false;
        }

        // A window group's FS state is considered to be owned by its current window
        let Some(target) = Self::resolve_group(target) else {
            return false;
        };

        let state = self.fs_state(&target);

        // Check that the target fits the scrolling definition of FS target

        let Some(state) = state else {
            return false;
        };
        if state.mode.internal == FullscreenMode::None {
            return false;
        }

        let algorithm = self.scrolling_algorithm.pin();
        let tdata = algorithm.data_for(&target, true);
        if !tdata.valid() || !tdata.column.get().valid() {
            return false;
        }

        if tdata.column.get().pin().target_datas.len() != 1 {
            log!(Debug, "column->targetDatas != 1 in a column with FS target");
            return false;
        }

        let Some(covering) = covering else {
            return match mode {
                Some(mode) => state.mode.internal == mode,
                None => true,
            };
        };

        let fsmode = state.mode.internal;
        if let Some(mode) = mode
            && mode != fsmode
        {
            return false;
        }

        let column = tdata.column.get().lock();
        if fsmode == FullscreenMode::Fullscreen {
            if covering {
                self.column_covers_monitor(&column)
            } else {
                !self.column_covers_monitor(&column)
            }
        } else if covering {
            self.column_covers_work_area(&column)
        } else {
            !self.column_covers_work_area(&column)
        }
    }

    fn has_fullscreen(&self, covering: Option<bool>) -> bool {
        let keys: Vec<Wp<dyn ITarget>> = self.fs_targets.with(|m| m.keys().cloned().collect());
        keys.into_iter()
            .any(|k| self.is_fullscreen(k.lock(), None, covering))
    }

    fn get_fullscreen(&self, covering: Option<bool>) -> Sp<dyn ITarget> {
        let keys: Vec<Wp<dyn ITarget>> = self.fs_targets.with(|m| m.keys().cloned().collect());
        for k in keys {
            let target = k.lock();
            if self.is_fullscreen(target.clone(), None, covering) {
                return target;
            }
        }
        Sp::null()
    }

    fn get_fullscreen_modes(&self, target: Sp<dyn ITarget>) -> FullscreenModes {
        if !target.valid() {
            return FullscreenModes::default();
        }

        // A window group's FS modes are considered to be owned by its current window
        let Some(target) = Self::resolve_group(target) else {
            return FullscreenModes::default();
        };

        match self.fs_state(&target) {
            None => FullscreenModes::default(),
            Some(state) => state.mode,
        }
    }

    fn request_fullscreen(&self, request: &FullscreenRequest) -> FullscreenRequestResult {
        /*
            Setting global position is done in SScrollingData::recalculate()
        */

        let algorithm = self.scrolling_algorithm.pin();

        if !request.target.valid()
            || !self.space().valid()
            || request.target.space() != self.space()
            || !algorithm.data_for(&request.target, true).valid()
            || !request.target.window().valid()
            || !request.target.window().workspace.get().valid()
            || !request
                .target
                .window()
                .workspace
                .get()
                .monitor
                .get()
                .valid()
        {
            return FullscreenRequestResult::Failed;
        }

        let target = request.target.clone();
        let tdata = algorithm.data_for(&request.target, true);

        let window = target.window();
        let workspace = window.workspace.get();
        let monitor = workspace.monitor.get().lock();

        let requested_mode = request.mode;

        let mut current_col = tdata.column.get().lock();
        if !current_col.valid() {
            return FullscreenRequestResult::Failed;
        }

        // lambda for expelling if there is more than one target in a column when FSing a target.
        let expel_if_more_than_one_target_in_col_during_fs = |current_col: &Sp<ColumnData>| {
            if current_col.valid() && current_col.target_datas.len() > 1 {
                let tdata = algorithm.data_for(&target, true);
                let current_idx = algorithm.scrolling_data().idx(current_col);

                // acts like 'promote' layout dispatch
                algorithm.expel_target(
                    &tdata,
                    current_col,
                    if current_idx == -1 {
                        None
                    } else {
                        Some(current_idx)
                    },
                );
            }
        };

        /* Setting DS and VRR */

        // If a window is being un-FSed, set its DS and VRR in `request_fullscreen`
        // If we are scrolling away from an FS window that is not unFSed yet, we set its DS and VRR in `s_scrolling_data_recalculate_helper`
        // If a window is being FS-ed, or we are scrolling onto a FSed window, we set its DS and VRR in `s_scrolling_data_recalculate_helper`

        if requested_mode == FullscreenMode::None {
            // send a regular tranche if we are exiting fullscreen.
            // ignore if DS is disabled.
            if direct_scanout_applies(&window) {
                let surf = window.get_solitary_resource();
                if surf.valid() {
                    if let Some(renderer) = G_RENDERER.try_pin() {
                        renderer.set_surface_scanout_mode(surf, Sp::null());
                    }
                }
            }
            monitor_rule_mgr().pin().ensure_vrr(Some(&monitor));
        }

        if requested_mode == FullscreenMode::Fullscreen {
            if !self.is_fullscreen(target.clone(), Some(FullscreenMode::Fullscreen), None) {
                let target_column_width =
                    if self.is_fullscreen(target.clone(), Some(FullscreenMode::Maximized), None) {
                        self.get_target_column_width_before_fullscreen_or_maximise(&target)
                    } else if current_col.valid() {
                        // 0.5f as the fallback - but it won't matter here since if current col doesn't exist here the restored column width will be null anyway
                        current_col.get_column_width()
                    } else {
                        0.5
                    };

                let restore = if current_col.valid() {
                    Some(target_column_width)
                } else {
                    None
                };
                let key = target.downgrade();
                self.fs_targets.with_mut(|m| {
                    if let Some(state) = m.get_mut(&key) {
                        state.restore_column_width = restore;
                    } else {
                        // setting the mode will be done later
                        m.insert(
                            key,
                            FullscreenScrollState {
                                restore_column_width: restore,
                                ..FullscreenScrollState::default()
                            },
                        );
                    }
                });
            }

            expel_if_more_than_one_target_in_col_during_fs(&current_col);

            // We might have expelled the target if it was in a col with more than one target
            current_col = tdata.column.get().lock();
            if !current_col.valid() || current_col.target_datas.len() > 1 {
                return FullscreenRequestResult::Failed;
            }

            current_col.set_column_width(self.fullscreen_column_width());

            algorithm.scrolling_data().center_or_fit_col(&current_col);

            self.set_target_fullscreen_mode_internal(target.clone(), FullscreenMode::Fullscreen);

            return FullscreenRequestResult::LayoutHandled;
        } else if requested_mode == FullscreenMode::Maximized {
            if !self.is_fullscreen(target.clone(), Some(FullscreenMode::Maximized), None) {
                let target_column_width =
                    if self.is_fullscreen(target.clone(), Some(FullscreenMode::Fullscreen), None) {
                        self.get_target_column_width_before_fullscreen_or_maximise(&target)
                    } else {
                        current_col.get_column_width()
                    };

                let restore = if current_col.valid() {
                    Some(target_column_width)
                } else {
                    None
                };
                let key = target.downgrade();
                self.fs_targets.with_mut(|m| {
                    if let Some(state) = m.get_mut(&key) {
                        state.restore_column_width = restore;
                    } else {
                        m.insert(
                            key,
                            FullscreenScrollState {
                                restore_column_width: restore,
                                ..FullscreenScrollState::default()
                            },
                        );
                    }
                });
            }

            expel_if_more_than_one_target_in_col_during_fs(&current_col);

            // We might have expelled the target if it was in a col with more than one target
            current_col = tdata.column.get().lock();
            if !current_col.valid() || current_col.target_datas.len() > 1 {
                return FullscreenRequestResult::Failed;
            }

            current_col.set_column_width(1.0);

            algorithm.scrolling_data().center_or_fit_col(&current_col);

            self.set_target_fullscreen_mode_internal(target.clone(), FullscreenMode::Maximized);

            return FullscreenRequestResult::LayoutHandled;
        }

        // Because we use MONBOX for a fullscreen window, we need to offset the fact that it's larger than a 1.F column and thus leave the viewport a few pixels to the right when unFullscreened
        if request.current_mode == FullscreenMode::Fullscreen {
            algorithm
                .scrolling_data()
                .controller
                .adjust_offset(monitor.logical_box().x - workspace.space().work_area(false).x);
        }

        // UnFS target
        self.set_target_fullscreen_mode_internal(target.clone(), FullscreenMode::None);
        algorithm.scrolling_data().center_or_fit_col(&current_col);
        if requested_mode == FullscreenMode::None && !self.is_fullscreen(target, None, None) {
            FullscreenRequestResult::LayoutHandled
        } else {
            FullscreenRequestResult::Failed
        }
    }

    fn set_target_fullscreen_mode_internal(&self, target: Sp<dyn ITarget>, mode: FullscreenMode) {
        let key = target.downgrade();
        self.fs_targets.with_mut(|m| {
            if mode == FullscreenMode::None {
                if let Some(state) = m.get_mut(&key) {
                    state.mode.internal = FullscreenMode::None;
                }
            } else if let Some(state) = m.get_mut(&key) {
                state.mode.internal = mode;
            } else {
                m.insert(
                    key,
                    FullscreenScrollState {
                        mode: FullscreenModes {
                            internal: mode,
                            ..FullscreenModes::default()
                        },
                        ..FullscreenScrollState::default()
                    },
                );
            }
        });

        self.sync_fullscreen_targets();
    }

    fn set_target_fullscreen_mode_client(&self, target: Sp<dyn ITarget>, mode: FullscreenMode) {
        let key = target.downgrade();
        self.fs_targets.with_mut(|m| {
            if mode == FullscreenMode::None {
                if let Some(state) = m.get_mut(&key) {
                    state.mode.client = FullscreenMode::None;
                }
            } else if let Some(state) = m.get_mut(&key) {
                state.mode.client = mode;
            } else {
                m.insert(
                    key,
                    FullscreenScrollState {
                        mode: FullscreenModes {
                            client: mode,
                            ..FullscreenModes::default()
                        },
                        ..FullscreenScrollState::default()
                    },
                );
            }
        });

        self.sync_fullscreen_targets();
    }

    fn update_target_rules_and_decos(&self, target: Sp<dyn ITarget>) {
        if !target.valid()
            || !target.window().valid()
            || !target.workspace().valid()
            || !target.workspace().monitor.get().valid()
        {
            return;
        }

        let _monitor = target.workspace().monitor.get().lock();
        let window = target.window();

        let props = RULE_PROP_FULLSCREEN
            | RULE_PROP_FULLSCREENSTATE_CLIENT
            | RULE_PROP_FULLSCREENSTATE_INTERNAL
            | RULE_PROP_ON_WORKSPACE;

        // If window is in a group, we need to update these values for ALL members of the group.
        let group = window.grouping().group();
        if group.valid() {
            for gm in group.windows() {
                let gm = gm.pin();
                gm.rule_applicator.properties_changed(props);
                gm.presentation().update_decorations();
            }
        } else {
            window.rule_applicator.properties_changed(props);
            window.presentation().update_decorations();
        }

        // Normally, FS controller's FS state setter's method of handling window rules should be used; but calling the layout manager's `recalculate_monitor` and the space's `recalculate`
        // here would lead to an inf recursion
        // Concern: if the user executes a premature prop refresh, this might cause another prop refresh to be enqueued if the variables in the if cond aren't properly updated by `set_no_members_above_fullscreen`
        refresher()
            .pin()
            .schedule_refresh(REFRESH_WINDOW_STATES | REFRESH_MONITOR_STATES);
    }

    fn set_target_size_and_position(&self, target: Sp<dyn ITarget>) {
        // We don't need to do anything explicitly here because in scrolling, pos/size setting as well as managing window/workspace rules are done in scrolling's recalculate() and its FS helper
        let _ = target;
    }

    fn sync_target_size_and_position(&self) {
        // We don't need anything here as scrolling handled pos setting in its recalculate() anyway
    }

    fn set_no_members_above_fullscreen(&self, covering_fs_target: Option<Sp<dyn ITarget>>) {
        let algorithm = self.scrolling_algorithm.pin();
        if !algorithm.parent().valid()
            || !self.space().valid()
            || !self.space().workspace().valid()
            || !self.space().workspace().monitor.get().valid()
        {
            return;
        }

        let workspace = self.space().workspace();
        let monitor = workspace.monitor.get();

        // This should be in sync with default FS handling of setting all members below FS (`IFullscreenHandler::set_no_members_above_fullscreen`)
        // For simply setting or unsetting no members above the FS window without scrolling specific logic
        let set_no_members_above_fs_layout_unaware = |set: bool| {
            if !self.space().valid()
                || !self.space().workspace().valid()
                || !self.space().workspace().monitor.get().valid()
            {
                return;
            }

            let space = self.space();
            let workspace = space.workspace();
            let monitor = workspace.monitor.get();

            for w in window_state().windows() {
                if w.valid()
                    && w.workspace.get() == self.space().workspace()
                    && !self.is_fullscreen(
                        hyperwm_utils::upcast!(w.window_target(), dyn ITarget),
                        None,
                        Some(true),
                    )
                    && !(w.state.get() & WindowState::PINNED).any()
                {
                    w.fullscreen_policy().set_allowed_over_fullscreen(!set);
                    w.update_fullscreen_input_state();
                }
            }

            // Hide the top layer window when fullscreening a window
            for ls in layer_state().layers() {
                if ls.monitor.get() != monitor {
                    continue;
                }

                ls.flags.set(ls.flags.get() & !LayerFlags::ABOVE_FULLSCREEN);
            }
        };

        let clear_hidden_floating_windows_under_fs_window = || {
            self.fullscreen_window_hiding_state
                .borrow_mut()
                .hidden_floating_windows_under_fs_window
                .clear();
            if !self
                .fullscreen_window_hiding_state
                .borrow()
                .hidden_floating_windows_under_fs_window
                .is_empty()
            {
                log!(
                    Warn,
                    "hiddenFloatingWindowsUnderFSWindow.clear() failed. Will likely cause the mishandling of floating window hiding upon fullscreening on scrolling layout. This is an error but is not critical."
                );
            }
        };

        /*
        In scrolling layout, a fully in view tiled FS window may exist underneath a fullscreen floating window. We must keep the floating windows that were opened ontop of the tiled FS window, as well as those
        ontop of the floating FS windows that were layered ontop of the tiled FS window.
        */

        // Need not be layout handled/tiled
        let covering_fs_window = controller().get_fullscreen_window_workspace(&workspace, true);

        // scrolling layout handled
        let layout_tiled_covering_fs_window_target =
            covering_fs_target.unwrap_or_else(|| self.get_fullscreen(Some(true)));
        let layout_tiled_covering_fs_window = if layout_tiled_covering_fs_window_target.valid() {
            layout_tiled_covering_fs_window_target.window()
        } else {
            Sp::null()
        };

        let last_scroll_handled_tiled_fs_window = self
            .fullscreen_window_hiding_state
            .borrow()
            .last_tiled_layout_managed_fs_window
            .lock();
        let last_scroll_handled_tiled_fs_window_fs_mode = self
            .fullscreen_window_hiding_state
            .borrow()
            .last_tiled_layout_managed_fs_window_mode;

        if !covering_fs_window.valid() && layout_tiled_covering_fs_window.valid() {
            // This means that controller doesn't recognise tiled layout handled FS window as fullscreen.
            log!(
                Warn,
                "Workspace doesn't recognise a tiled layout handled fullscreen/maximised window as such! This is a an error! We will attempt to recover by ignoring the request to setNoMembersAboveFullscreen"
            );
            return;
        }

        // There is no FS window; tiled or floating
        if !covering_fs_window.valid() {
            self.fullscreen_window_hiding_state
                .borrow_mut()
                .last_tiled_layout_managed_fs_window = Wp::null();
            clear_hidden_floating_windows_under_fs_window();
            set_no_members_above_fs_layout_unaware(false);
            return;
        }

        // Have a defult handled Tiled covering FS window
        if covering_fs_window.valid()
            && !layout_tiled_covering_fs_window.valid()
            && !covering_fs_window.is_floating()
        {
            return;
        }

        // There's only a floating FS window - which is always default handled
        if covering_fs_window.valid()
            && !layout_tiled_covering_fs_window.valid()
            && covering_fs_window.is_floating()
        {
            log!(
                Warn,
                "non-scroll-handled FS window called ScrollingFullscreenHandler::set_no_members_above_fullscreen(). This is a bug, but is not fatal. Recovering..."
            );

            clear_hidden_floating_windows_under_fs_window();
            set_no_members_above_fs_layout_unaware(true);
            return;
        }

        // layout handled tiled FS window is the only covering FS window
        if covering_fs_window == layout_tiled_covering_fs_window {
            /* These checks must be kept synced with CScrollingFullscreenHandler::sScrollingDataRecalculateHelper()'s */
            // If there's a new covering FS window, the covering FS window has its mode changed (maximised -> fullscreen), or we scrolled onto a covering FS window
            if (layout_tiled_covering_fs_window.valid()
                && last_scroll_handled_tiled_fs_window != layout_tiled_covering_fs_window)
                || self
                    .get_fullscreen_modes(layout_tiled_covering_fs_window_target.clone())
                    .internal
                    != last_scroll_handled_tiled_fs_window_fs_mode
            {
                clear_hidden_floating_windows_under_fs_window();
                self.save_current_fs_and_all_hidden_floating_windows(
                    &layout_tiled_covering_fs_window,
                );
                set_no_members_above_fs_layout_unaware(true);
                return;
            }
            // If we once more only have a layout handled tiled FS window, possibly after having another covering FS window layered ontop
            else {
                for w in window_state().windows() {
                    if !w.valid() || w.workspace.get() != self.space().workspace() {
                        continue;
                    }

                    if w != covering_fs_window && !(w.state.get() & WindowState::PINNED).any() {
                        // If it the window was hidden when the UNDERLYING_FS_WINDOW was FSed, or it is a tiled window; it remains hidden. else, it is allowed ontop of it
                        let hidden = self.hides_floating_window(&w);
                        w.fullscreen_policy()
                            .set_allowed_over_fullscreen(w.is_floating() && !hidden);
                        w.update_fullscreen_input_state();
                    }
                }

                // Hide the top layer window when fullscreening a window
                for ls in layer_state().layers() {
                    if ls.monitor.get() == monitor {
                        ls.flags.set(ls.flags.get() & !LayerFlags::ABOVE_FULLSCREEN);
                    }
                }

                return;
            }
        }

        log!(
            Err,
            "set_no_members_above_fullscreen() failed to correctly execute. Current FS window: {:x} Current Tiled layout handled FS window: {:x} Current last focused tiled layout handled FS window: {:x}",
            covering_fs_window.addr(),
            layout_tiled_covering_fs_window.addr(),
            last_scroll_handled_tiled_fs_window.addr()
        );
    }

    fn sync_fullscreen_targets(&self) {
        if self.syncing_fullscreen_targets.get() {
            return;
        }

        self.syncing_fullscreen_targets.set(true);
        struct Guard<'a>(&'a Mut<bool>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _guard = Guard(&self.syncing_fullscreen_targets);

        let algorithm = self.scrolling_algorithm.pin();

        // to prevent a rehash
        let mut to_insert: Vec<(Wp<dyn ITarget>, FullscreenModes)> = Vec::new();

        let mut keys: Vec<Wp<dyn ITarget>> = self.fs_targets.with(|m| m.keys().cloned().collect());
        let mut i = 0;

        while i < keys.len() {
            let key = keys[i].clone();
            if !self.has_key(&key) {
                i += 1;
                continue;
            }

            let target = key.lock();

            // expired/invalid entries. We need not perform any post-removal operations on these
            if !target.valid()
                || !target.window().valid()
                || target.space() != self.space()
                || !algorithm.data_for(&target, true).valid()
            {
                self.fs_targets.with_mut(|m| m.remove(&key));
                i += 1;
                continue;
            }

            let target_fs_modes = self.get_fullscreen_modes(target.clone());
            let tdata = algorithm.data_for(&target, true);

            if !self.is_fullscreen(target.clone(), None, None) {
                if target_fs_modes.client == FullscreenMode::None {
                    self.remove_fs_target(target.clone(), true);
                    i += 1;
                    continue;
                }
                // If target is no longer intenal FS but still client FS, restore its column width
                let restore = self
                    .fs_targets
                    .with(|m| m.get(&key).and_then(|s| s.restore_column_width));
                if let Some(width) = restore {
                    tdata.column.get().pin().set_column_width(width);
                    self.fs_targets.with_mut(|m| {
                        if let Some(state) = m.get_mut(&key) {
                            state.restore_column_width = None;
                        }
                    });
                    continue;
                }
            }

            // This might happen if the target was moved to another col, so we need to unFS it properly
            let target_window = target.window();
            if target_window.valid() && tdata.column.get().valid() {
                let col_data = algorithm.data_for(&target, true).column.get().lock();
                // use TARGET_FS_MODES.internal != FSMODE_NONE here because `is_fullscreen` would catch that target isn't alone in col and return false
                if col_data.valid()
                    && target_fs_modes.internal != FullscreenMode::None
                    && col_data.target_datas.len() != 1
                {
                    // Empty the list now so the unFS operation has an updated tracked FS target list it can check
                    for (k, mode) in to_insert.drain(..) {
                        self.fs_targets.with_mut(|m| {
                            m.entry(k).or_insert(FullscreenScrollState {
                                mode,
                                ..FullscreenScrollState::default()
                            });
                        });
                    }
                    controller().set_fullscreen_mode_full(
                        &target_window,
                        Some(FullscreenMode::None),
                        None,
                        Some(true),
                        FullscreenMutationContext::Normal,
                    );
                    if self.get_fullscreen_modes(target.clone()).internal != FullscreenMode::None {
                        self.remove_fs_target(target.clone(), true);
                    }
                    keys = self.fs_targets.with(|m| m.keys().cloned().collect());
                    i = 0;
                    continue;
                }
            }

            // If the target is a WindowGroupTarget; only store the current window, NOT the whole group
            if target.type_() == TargetType::Group {
                log!(
                    Warn,
                    "Handler tracked a window group. This should have never happened. Recovering..."
                );
                let state_mode = self
                    .fs_targets
                    .with(|m| m.get(&key).map(|s| s.mode))
                    .unwrap_or_default();
                let mode = FullscreenModes {
                    internal: state_mode.internal,
                    client: state_mode.client,
                };
                // gets the current window's target in the window group
                let windowtarget = target.window().window_target();

                if !windowtarget.valid() {
                    self.fs_targets.with_mut(|m| m.remove(&key));
                    i += 1;
                    continue;
                }

                let windowtarget = hyperwm_utils::upcast!(windowtarget, dyn ITarget);
                if !self.is_fullscreen(windowtarget.clone(), None, Some(true))
                    && mode.client == FullscreenMode::None
                {
                    self.remove_fs_target(target.clone(), true);
                    i += 1;
                    continue;
                }
                // do post-remove-ops on the window group target as that's what algorithms store as a target, then save only the current window of the group
                self.remove_fs_target(target.clone(), true);
                i += 1;
                to_insert.push((windowtarget.downgrade(), mode));
                continue;
            }

            if self.is_fullscreen(target.clone(), None, None) {
                algorithm
                    .data_for(&target, true)
                    .column
                    .get()
                    .pin()
                    .set_column_width(if target_fs_modes.internal == FullscreenMode::Fullscreen {
                        self.fullscreen_column_width()
                    } else {
                        1.0
                    });
                i += 1;
                continue;
            }
            i += 1;
        }

        for (k, mode) in to_insert {
            self.fs_targets.with_mut(|m| {
                m.entry(k).or_insert(FullscreenScrollState {
                    mode,
                    ..FullscreenScrollState::default()
                });
            });
        }
    }

    fn remove_fs_target(&self, target: Sp<dyn ITarget>, recursion_guard: bool) {
        // This should not be done because if there are 2 expired elements in the list, this will remove one of them with little guarantee as to which and the caller is preumsably looking forward and getting the next
        // iterator in the list; which would corrupt the map if that next iter is also null. We let this go through on the offchance that there is Ǝ! expired entries or the erase hits the right expired target but it is
        // non-deterministic
        if !target.valid() {
            log!(
                Crit,
                "ScrollingFullscreenHandler::remove_fs_target() called with target = null. This is possibly non-deterministic and should NOT happen. This is a bug and should be reported!"
            );
        }

        let key = target.downgrade();
        let state = self.fs_targets.with(|m| m.get(&key).copied());

        // order of checks is deliberate. checks for expired window in the fullscreen targets too
        let Some(state) = state else {
            return;
        };

        if !target.valid() {
            self.fs_targets.with_mut(|m| m.remove(&key));
            return;
        }

        if let Some(width) = state.restore_column_width {
            let tdata = self.scrolling_algorithm.pin().data_for(&target, true);
            if tdata.valid() && tdata.column.get().valid() {
                tdata.column.get().pin().set_column_width(width);
            }
        }
        if target.window().valid() {
            target.window().window_target().set_cant_lock_cursor(false);
        }
        self.fs_targets.with_mut(|m| m.remove(&key));

        if !recursion_guard {
            self.sync_fullscreen_targets();
        }
    }

    fn get_fullscreen_handler_name(&self) -> FullscreenHandlerKind {
        FULLSCREEN_HANDLER_SCROLLING
    }
}
