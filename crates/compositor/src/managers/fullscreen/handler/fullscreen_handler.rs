// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The handler interface the layouts hold (the mode algorithm's default handler,
// the scrolling fullscreen handler of layout-scrolling-floating; docs/DESKTOP.md
// section 4.2).
//
// IFullscreenHandler is a concrete base: its data lives in `FullscreenHandlerBase`, its virtual methods are default methods delegating to `i_fullscreen_handler_<method>_base`, and `DefaultFullscreenHandler` is the base instantiated on its own.
// The algorithm is a `Wp` set once the algorithm is held; the handler type is a field set by the constructor of the handler that derives.
// The fullscreen targets are a `HashMap` keyed by the target's `Wp`; `sync_fullscreen_targets` walks a snapshot of its entries, which is equivalent because only the visited entry is erased while it runs.
// Setting the surface scanout mode goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests of other units: no scanout mode is set).

use std::collections::HashMap;

use hyperwm_utils::memory::{Castable, Mut, Object, Sp, Wp, dynamic_pointer_cast};
use hyperwm_utils::upcast;

use crate::animation::workspace_animation_controller::{
    AnimationType, set_fullscreen_fade_animation,
};
use crate::config::config_value::ConfigValue;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::desktop::rule::rule::{
    RULE_PROP_FULLSCREEN, RULE_PROP_FULLSCREENSTATE_CLIENT, RULE_PROP_FULLSCREENSTATE_INTERNAL,
    RULE_PROP_ON_WORKSPACE,
};
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::layer_surface::LayerFlags;
use crate::desktop::view::window::window::WindowState;
use crate::layout::algorithm::algorithm::Algorithm;
use crate::layout::algorithm::mode_algorithm::IModeAlgorithm;
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, RecalculateMonitorReason};
use crate::layout::space::space::{RecalculateReason, Space};
use crate::layout::target::target::{ITarget, TargetType};
use crate::layout::target::window_group_target::WindowGroupTarget;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenModes};
use crate::protocols::types::content_type::ContentType;
use crate::render::renderer::G_RENDERER;

/// The fullscreen handler kind.
pub type FullscreenHandlerKind = u8;
pub const FULLSCREEN_HANDLER_NONE: FullscreenHandlerKind = 0;
pub const FULLSCREEN_HANDLER_DEFAULT: FullscreenHandlerKind = 1 << 0;
pub const FULLSCREEN_HANDLER_LAYOUT: FullscreenHandlerKind = 1 << 1;
pub const FULLSCREEN_HANDLER_SCROLLING: FullscreenHandlerKind =
    (1 << 2) | FULLSCREEN_HANDLER_LAYOUT;

/// The fullscreen request result.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FullscreenRequestResult {
    #[default]
    Failed = 0,
    DefaultHandled,
    LayoutHandled,
}

/// The fullscreen request.
#[derive(Clone, Default)]
pub struct FullscreenRequest {
    pub target: Sp<dyn ITarget>,
    pub current_mode: FullscreenMode,
    pub mode: FullscreenMode,
}

/// The data members of `IFullscreenHandler`.
pub struct FullscreenHandlerBase {
    /// The algorithm: the handler never outlives its algorithm, because the
    /// algorithm owns its handler with an `Up`.
    pub algorithm: Mut<Wp<dyn IModeAlgorithm>>,
    pub fs_targets: Mut<HashMap<Wp<dyn ITarget>, FullscreenModes>>,
    /// The handler type: must be defined by each layout's handler.
    pub handler_type: FullscreenHandlerKind,
}

impl FullscreenHandlerBase {
    /// Creates the base data for an algorithm with the
    /// handler's type.
    pub fn new(
        algorithm: Wp<dyn IModeAlgorithm>,
        handler_type: FullscreenHandlerKind,
    ) -> FullscreenHandlerBase {
        // the algorithm is often handed in before it is held (a null `Wp` set later through `algorithm`), so the CRIT log is written only for a dead, formerly valid algorithm.
        if !algorithm.is_null() && !algorithm.valid() {
            log!(
                Crit,
                "IFullscreenHandler failed during construction: Owning layout algorithm does not exist!"
            );
        }

        FullscreenHandlerBase {
            algorithm: Mut::new(algorithm),
            fs_targets: Mut::new(HashMap::new()),
            handler_type,
        }
    }

    /// The fullscreen entry of `target`, if any .
    fn find(&self, target: &Sp<dyn ITarget>) -> Option<FullscreenModes> {
        let key = target.downgrade();
        self.fs_targets.borrow().get(&key).copied()
    }
}

/// A window group's fullscreen state is owned by its current window: the
/// group target's current window target, `None` when the group has none, or
/// the target itself when it is no group.
fn group_owner_target(target: &Sp<dyn ITarget>) -> Option<Sp<dyn ITarget>> {
    let window_group_target = dynamic_pointer_cast::<WindowGroupTarget, _>(target);
    if window_group_target.valid() && target.type_() == TargetType::Group {
        let group = window_group_target.get_group();
        if group.valid() {
            let current = group.current();
            if current.valid() {
                let wt = current.window_target();
                if wt.valid() {
                    return Some(upcast!(wt, dyn ITarget));
                }
            }
        }
        return None;
    }
    Some(target.clone())
}

/// The base body of the handler's `is_fullscreen`.
pub fn i_fullscreen_handler_is_fullscreen_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
    mode: Option<FullscreenMode>,
    covering: Option<bool>,
) -> bool {
    // Mode checking logic is the same as getFullscreenModes() - keep it in sync

    if !target.valid() {
        return false;
    }

    if mode.unwrap_or(FullscreenMode::Fullscreen) == FullscreenMode::None {
        log!(
            Err,
            "Passed mode = FSMODE_NONE into is_fullscreen(). Negating the result instead"
        );
        // the negated result of this call is discarded as well.
        let _ = !this.is_fullscreen(target.clone(), None, covering);
    }

    // A window group's FS state is considered to be owned by its current window
    let Some(target) = group_owner_target(&target) else {
        return false;
    };

    let Some(itr) = this.fullscreen_handler_base().find(&target) else {
        return false;
    };

    match mode {
        Some(mode) => itr.internal == mode,
        None => itr.internal != FullscreenMode::None,
    }
}

/// The base body of the handler's `has_fullscreen`.
pub fn i_fullscreen_handler_has_fullscreen_base(
    this: &(impl IFullscreenHandler + ?Sized),
    covering: Option<bool>,
) -> bool {
    let _ = covering;
    this.fullscreen_handler_base()
        .fs_targets
        .borrow()
        .iter()
        .any(|(k, v)| k.valid() && v.internal != FullscreenMode::None)
}

/// The base body of the handler's `get_fullscreen`.
pub fn i_fullscreen_handler_get_fullscreen_base(
    this: &(impl IFullscreenHandler + ?Sized),
    covering: Option<bool>,
) -> Sp<dyn ITarget> {
    let _ = covering;
    let found = this
        .fullscreen_handler_base()
        .fs_targets
        .borrow()
        .iter()
        .find(|(k, v)| k.valid() && v.internal != FullscreenMode::None)
        .map(|(k, _)| k.clone());
    match found {
        Some(k) => k.lock(),
        None => Sp::null(),
    }
}

/// The base body of the handler's `get_fullscreen_modes`.
pub fn i_fullscreen_handler_get_fullscreen_modes_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
) -> FullscreenModes {
    if !target.valid() {
        return FullscreenModes::default();
    }

    // A window group's FS modes are considered to be owned by its current window
    let Some(target) = group_owner_target(&target) else {
        return FullscreenModes::default();
    };

    this.fullscreen_handler_base()
        .find(&target)
        .unwrap_or_default()
}

/// The base body of the handler's `request_fullscreen`.
pub fn i_fullscreen_handler_request_fullscreen_base(
    this: &(impl IFullscreenHandler + ?Sized),
    request: &FullscreenRequest,
) -> FullscreenRequestResult {
    if !request.target.valid()
        || !request.target.window().valid()
        || !request.target.workspace().valid()
        || !request.target.workspace().monitor.valid()
    {
        return FullscreenRequestResult::Failed;
    }

    let target = request.target.clone();
    let window = target.window();
    let workspace = target.workspace();
    let monitor = workspace.monitor.lock();

    this.set_target_fullscreen_mode_internal(target.clone(), request.mode);

    // Must run before setting pos/size so the values like gaps, border size, etc... are updated
    this.update_target_rules_and_decos(target.clone());

    this.set_target_size_and_position(target.clone());

    this.set_no_members_above_fullscreen(None);

    set_fullscreen_fade_animation(
        &workspace,
        if request.mode != FullscreenMode::None {
            AnimationType::In
        } else {
            AnimationType::Out
        },
    );

    /* Setting DS and VRR */

    // send a regular tranche if we are exiting fullscreen.
    // ignore if DS is disabled.
    let pdirectscanout = ConfigValue::<i64>::new("render:direct_scanout");

    if pdirectscanout.get() == 1
        || (pdirectscanout.get() == 2 && window.get_content_type() == ContentType::Game)
    {
        let surf = window.get_solitary_resource();
        if surf.valid() {
            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.set_surface_scanout_mode(
                    surf,
                    if request.mode != FullscreenMode::None {
                        monitor.clone()
                    } else {
                        Sp::null()
                    },
                );
            }
        }
    }
    monitor_rule_mgr().pin().ensure_vrr(Some(&monitor));

    FullscreenRequestResult::DefaultHandled
}

/// The base body of the handler's `set_target_fullscreen_mode_internal`.
pub fn i_fullscreen_handler_set_target_fullscreen_mode_internal_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
    mode: FullscreenMode,
) {
    if !target.valid() {
        return;
    }

    let base = this.fullscreen_handler_base();
    let key = target.downgrade();
    let itr = base.find(&target);

    if target.window().valid()
        && target.window().is_floating()
        && mode != FullscreenMode::None
        && !this.is_fullscreen(target.clone(), None, Some(true))
    {
        target.remember_floating_size(target.position().size());
    }

    if mode == FullscreenMode::None {
        if itr.is_some() {
            if let Some(e) = base.fs_targets.borrow_mut().get_mut(&key) {
                e.internal = FullscreenMode::None;
            }
        }
    } else if itr.is_none() {
        base.fs_targets.borrow_mut().insert(
            key,
            FullscreenModes {
                internal: mode,
                ..FullscreenModes::default()
            },
        );
    } else if let Some(e) = base.fs_targets.borrow_mut().get_mut(&key) {
        e.internal = mode;
    }

    this.sync_fullscreen_targets();
}

/// The base body of the handler's `set_target_fullscreen_mode_client`.
pub fn i_fullscreen_handler_set_target_fullscreen_mode_client_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
    mode: FullscreenMode,
) {
    let base = this.fullscreen_handler_base();
    let key = target.downgrade();
    let itr = base.find(&target);

    if mode == FullscreenMode::None {
        if itr.is_some() {
            if let Some(e) = base.fs_targets.borrow_mut().get_mut(&key) {
                e.client = FullscreenMode::None;
            }
        }
    } else if itr.is_none() {
        base.fs_targets.borrow_mut().insert(
            key,
            FullscreenModes {
                client: mode,
                ..FullscreenModes::default()
            },
        );
    } else if let Some(e) = base.fs_targets.borrow_mut().get_mut(&key) {
        e.client = mode;
    }

    this.sync_fullscreen_targets();
}

/// The rule properties a fullscreen change touches.
const FULLSCREEN_RULE_PROPS: crate::desktop::rule::rule::RuleProperty = RULE_PROP_FULLSCREEN
    | RULE_PROP_FULLSCREENSTATE_CLIENT
    | RULE_PROP_FULLSCREENSTATE_INTERNAL
    | RULE_PROP_ON_WORKSPACE;

/// The base body of the handler's `update_target_rules_and_decos`.
pub fn i_fullscreen_handler_update_target_rules_and_decos_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
) {
    if !target.valid()
        || !target.window().valid()
        || !target.workspace().valid()
        || !target.workspace().monitor.valid()
    {
        return;
    }

    let monitor = target.workspace().monitor.lock();
    let window = target.window();

    // Target must be a fullscreen window as considered by window/workspace rule matchers by now.
    // update all the values necessary for FS windows to get correct window dimensions and pos

    // If window is in a group, we need to update these values for ALL members of the group.
    let group = window.grouping().group();
    if group.valid() {
        for gm in group.windows() {
            let gm = gm.pin();
            gm.rule_applicator.properties_changed(FULLSCREEN_RULE_PROPS);
            gm.presentation().update_decorations();
        }
    } else {
        window
            .rule_applicator
            .properties_changed(FULLSCREEN_RULE_PROPS);
        window.presentation().update_decorations();
    }
    G_LAYOUT_MANAGER
        .pin()
        .recalculate_monitor(monitor, RecalculateMonitorReason::ToggleFullscreen);
    this.get_space()
        .recalculate(RecalculateReason::ToggleDefaultHandledFullscreen);
}

/// The base body of the handler's `set_target_size_and_position`.
pub fn i_fullscreen_handler_set_target_size_and_position_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
) {
    if !target.valid()
        || !target.window().valid()
        || !target.workspace().valid()
        || !target.workspace().monitor.valid()
    {
        return;
    }

    let target_internal_mode = this.get_fullscreen_modes(target.clone()).internal;

    // If not FS, let the layout's recalculate() handle window pos/size
    if target_internal_mode == FullscreenMode::None {
        return;
    }

    let workspace = target.workspace();
    let monitor = workspace.monitor.lock();

    // must set pos of the highest level target (i.e. if target a part of a group, must set that group's pos which will set the pos of all member targets)
    let layout_target = target.window().layout_target();

    if target_internal_mode == FullscreenMode::Fullscreen {
        let monbox = monitor.logical_box();
        controller().window_pos_setting_queued.set(true);
        layout_target.set_position_global_box(monbox, 0);
    } else if target_internal_mode == FullscreenMode::Maximized {
        let workarea = workspace.space().work_area(target.floating());
        controller().window_pos_setting_queued.set(true);
        layout_target.set_position_global_box(workarea, 0);
    }
    controller().window_pos_setting_queued.set(false);
}

/// The base body of the handler's `sync_target_size_and_position`.
pub fn i_fullscreen_handler_sync_target_size_and_position_base(
    this: &(impl IFullscreenHandler + ?Sized),
) {
    use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};

    // Expected Dimensions logic must be the same as update_pos(), and setting dimensions code must be the same as in set_target_size_and_position(). Keep in sync

    let fs_target = this.get_fullscreen(Some(true));
    let target_internal_mode = this.get_fullscreen_modes(fs_target.clone()).internal;

    // If not FS, let the layout's recalculate() handle window pos/size
    if !fs_target.valid()
        || !fs_target.window().valid()
        || !fs_target.workspace().valid()
        || !fs_target.workspace().monitor.valid()
        || target_internal_mode == FullscreenMode::None
    {
        return;
    }

    let workspace = fs_target.workspace();
    let monitor = workspace.monitor.lock();
    let window = fs_target.window();

    // must set pos of the highest level target (i.e. if target a part of a group, must set that group's pos which will set the pos of all member targets)
    let layout_target = fs_target.window().layout_target();

    if target_internal_mode == FullscreenMode::Fullscreen {
        let monbox = monitor.logical_box();
        let mut rounded_monbox = monitor.logical_box();
        rounded_monbox.round();

        let current_real_pos_goal = window.position(GeometricValueType::Goal);
        let current_real_size_goal = window.size(GeometricValueType::Goal);

        let expected_real_pos = rounded_monbox.pos();
        let expected_real_size = rounded_monbox.size();

        // No need to compare with current value also since it'll get overwritten by goal anyway
        if current_real_pos_goal != expected_real_pos
            || current_real_size_goal != expected_real_size
        {
            controller().window_pos_setting_queued.set(true);
            layout_target.set_position_global_box(monbox, 0);
        }
    } else if target_internal_mode == FullscreenMode::Maximized {
        let work_area = workspace.space().work_area(fs_target.floating());
        let mut rounded_work_area = work_area;
        rounded_work_area.round();

        // Reserved area must be updated before this is called
        let reserved = window.get_full_window_reserved_area();

        let current_real_pos_goal = window.position(GeometricValueType::Goal);
        let current_real_size_goal = window.size(GeometricValueType::Goal);

        let expected_real_pos = rounded_work_area.pos() + reserved.top_left;
        let expected_real_size =
            rounded_work_area.size() - (reserved.top_left + reserved.bottom_right);

        if current_real_pos_goal != expected_real_pos
            || current_real_size_goal != expected_real_size
        {
            controller().window_pos_setting_queued.set(true);
            layout_target
                .set_position_global_box(workspace.space().work_area(fs_target.floating()), 0);
        }
    }
    controller().window_pos_setting_queued.set(false);
}

/// The base body of the handler's `set_no_members_above_fullscreen`.
pub fn i_fullscreen_handler_set_no_members_above_fullscreen_base(
    this: &(impl IFullscreenHandler + ?Sized),
    covering_fs_target: Option<Sp<dyn ITarget>>,
) {
    let _ = covering_fs_target;
    if !this.get_space().valid()
        || !this.get_space().workspace().valid()
        || !this.get_space().workspace().monitor.valid()
    {
        return;
    }

    let space = this.get_space();
    let workspace = space.workspace();
    let monitor = workspace.monitor.get();

    let set = this.has_fullscreen(Some(true));

    for w in window_state().windows() {
        if w.valid()
            && w.workspace.get() == this.get_space().workspace()
            && !this.is_fullscreen(upcast!(w.window_target(), dyn ITarget), None, Some(true))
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

        let flags = ls.flags.get();
        ls.flags.set(flags & !LayerFlags::ABOVE_FULLSCREEN);
    }
}

/// The base body of the handler's `sync_fullscreen_targets`.
pub fn i_fullscreen_handler_sync_fullscreen_targets_base(
    this: &(impl IFullscreenHandler + ?Sized),
) {
    // Mode checking logic is the same as getFullscreenModes() - keep it in sync

    let base = this.fullscreen_handler_base();

    // to prevent a rehash
    let mut to_insert: Vec<(Wp<dyn ITarget>, FullscreenModes)> = Vec::new();

    let entries: Vec<(Wp<dyn ITarget>, FullscreenModes)> = base
        .fs_targets
        .borrow()
        .iter()
        .map(|(k, v)| (k.clone(), *v))
        .collect();

    for (key, modes) in entries {
        let target = key.lock();

        // expired/invalid entries. We need not perform any post-removal operations on these
        if !target.valid() || !target.window().valid() {
            base.fs_targets.borrow_mut().remove(&key);
            continue;
        }

        if !this.is_fullscreen(target.clone(), None, Some(true))
            && modes.client == FullscreenMode::None
        {
            this.remove_fs_target(target, true);
            continue;
        }

        // If the target is a window group target; only store the current window, NOT the whole group
        if target.type_() == TargetType::Group {
            let mode = FullscreenModes {
                internal: modes.internal,
                client: modes.client,
            };
            // gets the current window's target in the window group
            let windowtarget = target.window().window_target();

            if !windowtarget.valid() {
                base.fs_targets.borrow_mut().remove(&key);
                continue;
            }

            let windowtarget = upcast!(windowtarget, dyn ITarget);
            if !this.is_fullscreen(windowtarget.clone(), None, Some(true))
                && mode.client == FullscreenMode::None
            {
                this.remove_fs_target(target, true);
                continue;
            }
            // do post-remove-ops on the window group target as that's what algorithms store as a target, then save only the current window of the group
            this.remove_fs_target(target, true);
            to_insert.push((windowtarget.downgrade(), mode));
            continue;
        }
    }

    for (k, v) in to_insert {
        // an existing entry is kept, as `entry().or_insert` does.
        base.fs_targets.borrow_mut().entry(k).or_insert(v);
    }
}

/// The base body of the handler's `remove_fs_target`.
pub fn i_fullscreen_handler_remove_fs_target_base(
    this: &(impl IFullscreenHandler + ?Sized),
    target: Sp<dyn ITarget>,
    recursion_guard: bool,
) {
    // This should not be done because if there are 2 expired elements in the list, this will remove one of them with little guarantee as to which and the caller is preumsably looking forward and getting the next
    // iterator in the list; which would corrupt the map if that next iter is also null. We let this go through on the offchance that there is Ǝ! expired entries or the erase hits the right expired target but it is
    // non-deterministic
    if !target.valid() {
        log!(
            Crit,
            "IFullscreenHandler::remove_fs_target() called with target = null. This is possibly non-deterministic and should NOT happen. This is a bug and should be reported!"
        );
    }

    let key = target.downgrade();
    this.fullscreen_handler_base()
        .fs_targets
        .borrow_mut()
        .remove(&key);

    if !recursion_guard {
        this.sync_fullscreen_targets();
    }
}

/// The fullscreen handler interface.
pub trait IFullscreenHandler: Castable {
    /// The embedded data members.
    fn fullscreen_handler_base(&self) -> &FullscreenHandlerBase;

    /// Whether the target is fullscreen in `mode` (`covering` defaults to
    /// true).
    fn is_fullscreen(
        &self,
        target: Sp<dyn ITarget>,
        mode: Option<FullscreenMode>,
        covering: Option<bool>,
    ) -> bool {
        i_fullscreen_handler_is_fullscreen_base(self, target, mode, covering)
    }

    /// Whether it has fullscreen.
    fn has_fullscreen(&self, covering: Option<bool>) -> bool {
        i_fullscreen_handler_has_fullscreen_base(self, covering)
    }

    fn get_fullscreen(&self, covering: Option<bool>) -> Sp<dyn ITarget> {
        i_fullscreen_handler_get_fullscreen_base(self, covering)
    }

    fn get_fullscreen_modes(&self, target: Sp<dyn ITarget>) -> FullscreenModes {
        i_fullscreen_handler_get_fullscreen_modes_base(self, target)
    }

    fn request_fullscreen(&self, request: &FullscreenRequest) -> FullscreenRequestResult {
        i_fullscreen_handler_request_fullscreen_base(self, request)
    }

    /// Sets the target fullscreen mode internal.
    fn set_target_fullscreen_mode_internal(&self, target: Sp<dyn ITarget>, mode: FullscreenMode) {
        i_fullscreen_handler_set_target_fullscreen_mode_internal_base(self, target, mode)
    }

    /// Sets the target fullscreen mode client.
    fn set_target_fullscreen_mode_client(&self, target: Sp<dyn ITarget>, mode: FullscreenMode) {
        i_fullscreen_handler_set_target_fullscreen_mode_client_base(self, target, mode)
    }

    /// Updates window/workspace rules,
    /// decorations for the window. The target must return true from the FS
    /// query functions before this is dispatched.
    fn update_target_rules_and_decos(&self, target: Sp<dyn ITarget>) {
        i_fullscreen_handler_update_target_rules_and_decos_base(self, target)
    }

    /// Pass the window target even if the
    /// target is a part of a group; the function detects it and dispatches
    /// the request to the group target.
    fn set_target_size_and_position(&self, target: Sp<dyn ITarget>) {
        i_fullscreen_handler_set_target_size_and_position_base(self, target)
    }

    fn sync_target_size_and_position(&self) {
        i_fullscreen_handler_sync_target_size_and_position_base(self)
    }

    /// Sets the members above the fullscreen target (`covering_fs_target` is
    /// none by default).
    fn set_no_members_above_fullscreen(&self, covering_fs_target: Option<Sp<dyn ITarget>>) {
        i_fullscreen_handler_set_no_members_above_fullscreen_base(self, covering_fs_target)
    }

    fn sync_fullscreen_targets(&self) {
        i_fullscreen_handler_sync_fullscreen_targets_base(self)
    }

    fn remove_fs_target(&self, target: Sp<dyn ITarget>, recursion_guard: bool) {
        i_fullscreen_handler_remove_fs_target_base(self, target, recursion_guard)
    }

    /// The fullscreen handler name.
    fn get_fullscreen_handler_name(&self) -> FullscreenHandlerKind {
        self.fullscreen_handler_base().handler_type
    }

    /// The space.
    fn get_space(&self) -> Sp<Space> {
        let algorithm = self.fullscreen_handler_base().algorithm.get();
        let Some(algorithm) = algorithm.try_pin() else {
            return Sp::null();
        };
        let parent = algorithm.mode_algorithm_base().parent.get();
        let Some(parent) = parent.try_pin() else {
            return Sp::null();
        };
        if !parent.space().valid() {
            return Sp::null();
        }
        parent.space()
    }

    /// The parent.
    fn get_parent(&self) -> Sp<Algorithm> {
        let algorithm = self.fullscreen_handler_base().algorithm.get();
        let Some(algorithm) = algorithm.try_pin() else {
            return Sp::null();
        };
        let parent = algorithm.mode_algorithm_base().parent.get();
        if !parent.valid() {
            return Sp::null();
        }
        parent.lock()
    }
}

/// The base handler instantiated on its own (the default handler every
/// mode algorithm creates).
pub struct DefaultFullscreenHandler {
    base: FullscreenHandlerBase,
}

impl DefaultFullscreenHandler {
    pub fn new(algorithm: Wp<dyn IModeAlgorithm>) -> DefaultFullscreenHandler {
        DefaultFullscreenHandler {
            base: FullscreenHandlerBase::new(algorithm, FULLSCREEN_HANDLER_DEFAULT),
        }
    }
}

impl Object for DefaultFullscreenHandler {}

impl IFullscreenHandler for DefaultFullscreenHandler {
    fn fullscreen_handler_base(&self) -> &FullscreenHandlerBase {
        &self.base
    }
}

hyperwm_utils::impl_castable!(DefaultFullscreenHandler: dyn IFullscreenHandler);
