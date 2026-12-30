// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The global unified workspace swipe is the thread-local slot behind `unified_workspace_swipe()`, filled on the first call (with `self_` for the listeners' captures).
// `acquire` returns the participant's index instead of a reference into the vector (the vector lives in a `Mut`).
// The members that the workspace swipe gesture and the input manager reach are `pub(crate)`.
// Damaging a monitor goes through `G_RENDERER.try_pin()`; without a renderer (tests of other units) nothing is damaged.

use std::cell::Cell;

use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Global, Mut, Object, Wp, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp, WorkspaceWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::layer_surface::LayerAlpha;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::render::renderer::G_RENDERER;
use crate::state::workspace::resolver::resolver;
use crate::state::workspace::state::state;
use crate::state::workspace::target::Target;
use crate::workspace::abstract_workspace::WorkspaceId;

fn same_workspace_identity(target: &Target, workspace: &WorkspaceSp) -> bool {
    workspace.valid()
        && target.id.is_some()
        && target.id == Some(workspace.id())
        && target.type_ == workspace.type_()
        && target.address == workspace.addressable_name()
}

/// The numbered id of a target.
fn numbered_target_id(target: &Target) -> Option<u32> {
    match target.id {
        Some(WorkspaceId::Numbered(n)) => Some(n.value),
        _ => None,
    }
}

fn damage_monitor(monitor: &MonitorSp) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.damage_monitor(monitor);
    }
}

/// The participant.
#[derive(Clone, Default)]
pub(crate) struct Participant {
    pub(crate) workspace: WorkspaceWp,
    pub(crate) offset: Vector2D,
    pub(crate) alpha: f32,
    pub(crate) forced: bool,
    pub(crate) preview_offset: Option<Vector2D>,
    pub(crate) preview_alpha: Option<f32>,
}

/// The listeners of the unified workspace swipe.
#[derive(Default)]
pub(crate) struct UnifiedWorkspaceSwipeListeners {
    pub(crate) monitor_disconnect: ListenerHandle,
    pub(crate) monitor_destroy: ListenerHandle,
    pub(crate) workspace_monitor_changed: ListenerHandle,
    pub(crate) workspace_active_changed: ListenerHandle,
}

/// The unified workspace swipe gesture.
pub struct UnifiedWorkspaceSwipeGesture {
    pub(crate) participants: Mut<Vec<Participant>>,
    pub(crate) workspace_begin: Mut<WorkspaceSp>,
    pub(crate) monitor: Mut<MonitorWp>,

    pub(crate) delta: Mut<f64>,
    pub(crate) initial_direction: Mut<i32>,
    pub(crate) avg_speed: Mut<f32>,
    pub(crate) speed_points: Mut<i32>,
    pub(crate) session_id: Mut<u64>,
    pub(crate) session_serial: Mut<u64>,

    pub(crate) listeners: Mut<UnifiedWorkspaceSwipeListeners>,

    /// The gesture itself, for the listeners' captures.
    self_: Mut<Wp<UnifiedWorkspaceSwipeGesture>>,
}

impl Object for UnifiedWorkspaceSwipeGesture {}
hyperwm_utils::impl_castable!(UnifiedWorkspaceSwipeGesture);

impl Default for UnifiedWorkspaceSwipeGesture {
    fn default() -> Self {
        UnifiedWorkspaceSwipeGesture::new()
    }
}

impl UnifiedWorkspaceSwipeGesture {
    /// The members with their initial values.
    pub fn new() -> UnifiedWorkspaceSwipeGesture {
        UnifiedWorkspaceSwipeGesture {
            participants: Mut::new(Vec::new()),
            workspace_begin: Mut::new(WorkspaceSp::null()),
            monitor: Mut::new(Wp::default()),
            delta: Mut::new(0.0),
            initial_direction: Mut::new(0),
            avg_speed: Mut::new(0.0),
            speed_points: Mut::new(0),
            session_id: Mut::new(0),
            session_serial: Mut::new(0),
            listeners: Mut::new(UnifiedWorkspaceSwipeListeners::default()),
            self_: Mut::new(Wp::default()),
        }
    }

    pub fn is_gesture_in_progress(&self) -> bool {
        self.workspace_begin.get().valid()
    }

    pub fn session_id(&self) -> u64 {
        self.session_id.get()
    }

    /// The accumulated delta (read by the workspace swipe gesture).
    pub fn current_delta(&self) -> f64 {
        self.delta.get()
    }

    /// The workspace the swipe started from (read by
    /// the input manager).
    pub fn workspace_begin(&self) -> WorkspaceSp {
        self.workspace_begin.get()
    }

    /// Sets the initial direction (the input manager's touch swipe locks it to
    /// the physical edge).
    pub fn set_initial_direction(&self, direction: i32) {
        self.initial_direction.set(direction);
    }

    fn valid_origin(&self) -> bool {
        let monitor = self.monitor.lock();
        let begin = self.workspace_begin.get();
        monitor.valid()
            && monitor.enabled.get()
            && begin.valid()
            && begin.monitor.get() == monitor
            && monitor.active_workspace.get() == begin
    }

    fn reset_listeners(&self) {
        let old = std::mem::take(&mut *self.listeners.borrow_mut());
        drop(old);
    }

    fn acquire(&self, workspace: &WorkspaceSp) -> usize {
        let it = self
            .participants
            .position(|participant| participant.workspace == *workspace);
        if let Some(it) = it {
            workspace.force_rendering.set(true);
            return it;
        }

        let participant = Participant {
            workspace: workspace.downgrade(),
            offset: workspace.render_offset.pin().goal(),
            alpha: workspace.alpha.pin().goal(),
            forced: workspace.force_rendering.get(),
            preview_offset: None,
            preview_alpha: None,
        };
        self.participants.push(participant);
        workspace.force_rendering.set(true);
        self.participants.len() - 1
    }

    fn set_preview_offset(&self, workspace: &WorkspaceSp, offset: Vector2D) {
        let i = self.acquire(workspace);
        self.participants.borrow_mut()[i].preview_offset = Some(offset);
        workspace.render_offset.pin().set_value_and_warp(offset);
    }

    fn set_preview_alpha(&self, workspace: &WorkspaceSp, alpha: f32) {
        let i = self.acquire(workspace);
        self.participants.borrow_mut()[i].preview_alpha = Some(alpha);
        workspace.alpha.pin().set_value_and_warp(alpha);
    }

    fn restore(&self, participant: &Participant) {
        let workspace = participant.workspace.lock();
        let monitor = if workspace.valid() {
            workspace.monitor.lock()
        } else {
            MonitorSp::null()
        };
        if !workspace.valid() || !monitor.valid() {
            return;
        }
        if workspace != self.workspace_begin.get()
            && (workspace.visible() || monitor.active_workspace.get() == workspace)
        {
            return; // An activated neighbor must not regain its hidden preview baseline.
        }

        // Placement may move an untouched preview or replace it with a new animation.
        // Restore only properties that still belong to this gesture, independently.
        let offset = participant.preview_offset.is_some_and(|preview| {
            let ro = workspace.render_offset.pin();
            !ro.is_being_animated() && ro.value() == preview && ro.goal() == preview
        });
        let alpha = participant.preview_alpha.is_some_and(|preview| {
            let a = workspace.alpha.pin();
            !a.is_being_animated() && a.value() == preview && a.goal() == preview
        });
        if !offset && !alpha {
            return;
        }

        let original = self.monitor.lock();
        if original.valid() && original != monitor {
            damage_monitor(&original);
        }
        damage_monitor(&monitor);
        if offset {
            workspace
                .render_offset
                .pin()
                .set_value_and_warp(participant.offset);
        }
        if alpha {
            workspace.alpha.pin().set_value_and_warp(participant.alpha);
        }
        workspace.update_window_decos();
    }

    fn release(&self, workspace: &WorkspaceSp) {
        if !workspace.valid() {
            return;
        }

        let Some(it) = self
            .participants
            .position(|participant| participant.workspace == *workspace)
        else {
            return;
        };

        let participant = self.participants.at(it);
        self.restore(&participant);
        workspace.force_rendering.set(participant.forced);
        if let Some(it) = self.participants.position(|p| p.workspace == *workspace) {
            let removed = self.participants.remove(it);
            drop(removed);
        }
    }

    fn finish_participants(&self, animated_neighbor: &WorkspaceSp) {
        for participant in self.participants.snapshot() {
            let workspace = participant.workspace.lock();
            if !workspace.valid() {
                continue;
            }
            if workspace != self.workspace_begin.get() && workspace != *animated_neighbor {
                self.restore(&participant);
            }
            workspace.force_rendering.set(participant.forced);
        }
        self.participants.clear();
    }

    fn release_other_participants(&self, workspace: &WorkspaceSp) {
        // the vector is taken out of its Mut while the predicate, which calls out, runs.
        let participants = self.participants.replace(Vec::new());
        let mut kept = Vec::new();
        for participant in participants {
            let ws = participant.workspace.lock();
            if !ws.valid() {
                continue;
            }
            if ws == self.workspace_begin.get() || ws == *workspace {
                kept.push(participant);
                continue;
            }

            self.restore(&participant);
            ws.force_rendering.set(participant.forced);
        }
        let added = self.participants.replace(kept);
        for p in added {
            self.participants.push(p);
        }
    }

    fn restore_layers(&self) {
        let monitor = self.monitor.lock();
        if !monitor.valid() || !monitor.active_workspace.get().valid() {
            return;
        }

        let workspace = monitor.active_workspace.get();
        let controller = fullscreen_controller::controller();
        let fswindow = controller.get_fullscreen_window_workspace(&workspace, false);
        let mode = if fswindow.valid() {
            controller.get_fullscreen_modes(&fswindow).internal
        } else {
            FullscreenMode::None
        };
        let space = workspace.space();
        let hide = mode == FullscreenMode::Fullscreen
            && (!fswindow.valid()
                || !controller.layout_managed_fs(&fswindow)
                || (space.valid()
                    && space.algorithm().valid()
                    && controller.has_fullscreen_workspace(&workspace, true)));

        for ls in monitor.layer_surface_layers[2].snapshot() {
            let Some(ls) = ls.try_pin() else { continue };
            IAlphaModifiable::alpha(&*ls)
                .get(LayerAlpha::Fade as u8)
                .pin()
                .assign(if hide { 0.0 } else { 1.0 });
        }
    }

    fn reset(&self) {
        self.reset_listeners();
        self.workspace_begin.reset();
        self.monitor.reset();
        self.delta.set(0.0);
        self.initial_direction.set(0);
        self.avg_speed.set(0.0);
        self.speed_points.set(0);
        self.session_id.set(0);
    }

    /// Forgets the swipe without restoring anything (the compositor's
    /// teardown: the global dies at exit with the process).
    pub fn abandon(&self) {
        self.reset_listeners();
        self.participants.clear();
        self.reset();
    }

    pub fn cancel(&self) {
        self.reset_listeners();
        for participant in self.participants.snapshot() {
            self.restore(&participant);
            let workspace = participant.workspace.lock();
            if workspace.valid() {
                workspace.force_rendering.set(participant.forced);
            }
        }
        self.participants.clear();
        self.restore_layers();
        self.reset();
    }

    pub fn begin_focused(&self) {
        self.begin(focus_state().monitor());
    }

    pub fn begin(&self, monitor: MonitorSp) -> bool {
        if self.is_gesture_in_progress() {
            return false;
        }

        let pmonitor = monitor;
        if !pmonitor.valid() || !pmonitor.enabled.get() || !pmonitor.active_workspace.get().valid()
        {
            return false;
        }

        let pworkspace = pmonitor.active_workspace.get();

        log!(
            Debug,
            "UnifiedWorkspaceSwipeGesture::begin: Starting a swipe from {}",
            pworkspace.display_name()
        );

        self.workspace_begin.set(pworkspace.clone());
        self.delta.set(0.0);
        self.monitor.set(pmonitor.downgrade());
        self.avg_speed.set(0.0);
        self.speed_points.set(0);
        self.initial_direction.set(0);
        self.session_serial.set(self.session_serial.get() + 1);
        self.session_id.set(self.session_serial.get());

        let this = self.self_.get();
        let validate = {
            let this = this.clone();
            move |_: &()| {
                let Some(this) = this.try_pin() else { return };
                if !this.valid_origin() {
                    this.cancel();
                }
            }
        };
        let cancel = {
            let this = this.clone();
            move |_: &()| {
                if let Some(this) = this.try_pin() {
                    this.cancel();
                }
            }
        };
        let monitor_disconnect = pmonitor.events.disconnect.listen(cancel.clone());
        let monitor_destroy = pmonitor.events.destroy.listen(cancel);
        let workspace_monitor_changed = pworkspace.events.monitor_changed.listen(validate.clone());
        let workspace_active_changed = pworkspace.events.active_changed.listen(validate);
        {
            let mut l = self.listeners.borrow_mut();
            l.monitor_disconnect = monitor_disconnect;
            l.monitor_destroy = monitor_destroy;
            l.workspace_monitor_changed = workspace_monitor_changed;
            l.workspace_active_changed = workspace_active_changed;
        }

        let controller = fullscreen_controller::controller();
        let fswindow = controller.get_fullscreen_window_workspace(&pworkspace, false);
        let internal_fs_mode = if fswindow.valid() {
            controller.get_fullscreen_modes(&fswindow).internal
        } else {
            FullscreenMode::None
        };

        if internal_fs_mode == FullscreenMode::Fullscreen {
            for ls in pmonitor.layer_surface_layers[2].snapshot() {
                let Some(ls) = ls.try_pin() else { continue };
                IAlphaModifiable::alpha(&*ls)
                    .get(LayerAlpha::Fade as u8)
                    .pin()
                    .assign(1.0);
            }
        }
        true
    }

    pub fn update(&self, delta: f64) {
        if !self.is_gesture_in_progress() {
            return;
        }
        if !self.valid_origin() {
            self.cancel();
            return;
        }

        thread_local! {
            static PSWIPEDIST: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_distance");
            static PSWIPENEW: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_create_new");
            static PSWIPEDIRLOCK: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_direction_lock");
            static PSWIPEDIRLOCKTHRESHOLD: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_direction_lock_threshold");
            static PSWIPEFOREVER: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_forever");
            static PSWIPEUSER: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_use_r");
            static PWORKSPACEGAP: ConfigValue<i64> = ConfigValue::new("general:gaps_workspaces");
        }
        let pswipedist = PSWIPEDIST.with(|v| v.get());
        let pswipenew = PSWIPENEW.with(|v| v.get());
        let pswipedirlock = PSWIPEDIRLOCK.with(|v| v.get());
        let pswipedirlockthreshold = PSWIPEDIRLOCKTHRESHOLD.with(|v| v.get());
        let pswipeforever = PSWIPEFOREVER.with(|v| v.get());
        let pswipeuser = PSWIPEUSER.with(|v| v.get());
        let pworkspacegap = PWORKSPACEGAP.with(|v| v.get());

        let monitor = self.monitor.lock();
        let begin = self.workspace_begin.get();

        let swipedistance = pswipedist.clamp(1, u32::MAX as i64);
        let xdistance = monitor.size.get().x + pworkspacegap as f64;
        let ydistance = monitor.size.get().y + pworkspacegap as f64;
        let animstyle = begin.render_offset.pin().get_style();
        let vertanims = animstyle == "slidevert" || animstyle.starts_with("slidefadevert");
        let d = self.delta.get() - delta;
        self.delta.set(delta);

        self.avg_speed.set(
            (self.avg_speed.get() * self.speed_points.get() as f32 + d.abs() as f32)
                / (self.speed_points.get() + 1) as f32,
        );
        self.speed_points.set(self.speed_points.get() + 1);

        let workspace_left = resolver().get_workspace_target_from_string(
            if pswipeuser != 0 { "r-1" } else { "m-1" },
            Some(monitor.clone()),
        );
        let workspace_right = resolver().get_workspace_target_from_string(
            if pswipeuser != 0 { "r+1" } else { "m+1" },
            Some(monitor.clone()),
        );

        if !workspace_left.valid()
            || !workspace_right.valid()
            || (same_workspace_identity(&workspace_left, &begin) && pswipenew == 0)
        {
            self.cancel();
            return;
        }

        self.acquire(&begin);

        self.delta.set(
            self.delta
                .get()
                .clamp(-(swipedistance as f64), swipedistance as f64),
        );
        let m_delta = self.delta.get();

        let begin_id = begin.numbered_id();
        let left_id = numbered_target_id(&workspace_left);
        let right_id = numbered_target_id(&workspace_right);
        if (same_workspace_identity(&workspace_left, &begin) && pswipenew != 0 && m_delta < 0.0)
            || (m_delta > 0.0
                && begin.get_window_count(None, None, None) == 0
                && begin_id.is_some()
                && right_id.is_some()
                && right_id.unwrap() <= begin_id.unwrap())
            || (m_delta < 0.0
                && begin_id.is_some()
                && left_id.is_some()
                && begin_id.unwrap() <= left_id.unwrap())
        {
            self.delta.set(0.0);
            self.release_other_participants(&WorkspaceSp::null());
            damage_monitor(&monitor);
            self.set_preview_offset(&begin, Vector2D::new(0.0, 0.0));
            return;
        }

        if pswipedirlock != 0 {
            let m_delta = self.delta.get();
            if self.initial_direction.get() != 0
                && self.initial_direction.get() != (if m_delta < 0.0 { -1 } else { 1 })
            {
                self.delta.set(0.0);
            } else if self.initial_direction.get() == 0
                && m_delta.abs() > pswipedirlockthreshold as f64
            {
                self.initial_direction
                    .set(if m_delta < 0.0 { -1 } else { 1 });
            }
        }

        let m_delta = self.delta.get();
        self.release_other_participants(&state().find(if m_delta < 0.0 {
            &workspace_left
        } else {
            &workspace_right
        }));

        let fraction = (-self.delta.get()) / swipedistance as f64;
        if self.delta.get() < 0.0 {
            let pworkspace = state().find(&workspace_left);

            if (begin_id.is_some() && left_id.is_some() && left_id.unwrap() > begin_id.unwrap())
                || !pworkspace.valid()
            {
                if pswipenew != 0 {
                    damage_monitor(&monitor);

                    if vertanims {
                        self.set_preview_offset(&begin, Vector2D::new(0.0, fraction * ydistance));
                    } else {
                        self.set_preview_offset(&begin, Vector2D::new(fraction * xdistance, 0.0));
                    }

                    begin.update_window_decos();
                    return;
                }
                self.delta.set(0.0);
                return;
            }

            self.set_preview_alpha(&pworkspace, 1.0);

            if vertanims {
                self.set_preview_offset(
                    &pworkspace,
                    Vector2D::new(0.0, fraction * ydistance - ydistance),
                );
                self.set_preview_offset(&begin, Vector2D::new(0.0, fraction * ydistance));
            } else {
                self.set_preview_offset(
                    &pworkspace,
                    Vector2D::new(fraction * xdistance - xdistance, 0.0),
                );
                self.set_preview_offset(&begin, Vector2D::new(fraction * xdistance, 0.0));
            }

            pworkspace.update_window_decos();
        } else {
            let pworkspace = state().find(&workspace_right);

            if (begin_id.is_some() && right_id.is_some() && right_id.unwrap() < begin_id.unwrap())
                || !pworkspace.valid()
            {
                if pswipenew != 0 {
                    damage_monitor(&monitor);

                    if vertanims {
                        self.set_preview_offset(&begin, Vector2D::new(0.0, fraction * ydistance));
                    } else {
                        self.set_preview_offset(&begin, Vector2D::new(fraction * xdistance, 0.0));
                    }

                    begin.update_window_decos();
                    return;
                }
                self.delta.set(0.0);
                return;
            }

            self.set_preview_alpha(&pworkspace, 1.0);

            if vertanims {
                self.set_preview_offset(
                    &pworkspace,
                    Vector2D::new(0.0, fraction * ydistance + ydistance),
                );
                self.set_preview_offset(&begin, Vector2D::new(0.0, fraction * ydistance));
            } else {
                self.set_preview_offset(
                    &pworkspace,
                    Vector2D::new(fraction * xdistance + xdistance, 0.0),
                );
                self.set_preview_offset(&begin, Vector2D::new(fraction * xdistance, 0.0));
            }

            pworkspace.update_window_decos();
        }

        damage_monitor(&monitor);

        begin.update_window_decos();

        if pswipeforever != 0 && self.delta.get().abs() >= swipedistance as f64 {
            let monitor = self.monitor.lock();
            let session = self.session_id.get();
            let serial = self.session_serial.get();
            // Refocus callbacks may start (and even finish) a replacement after our reset.
            if self.end_segment()
                && !self.is_gesture_in_progress()
                && self.session_serial.get() == serial
                && self.begin(monitor)
            {
                self.session_id.set(session);
            }
        }
    }

    pub fn end(&self) {
        self.end_segment();
    }

    fn end_segment(&self) -> bool {
        if !self.is_gesture_in_progress() {
            return false;
        }
        if !self.valid_origin() {
            self.cancel();
            return false;
        }

        let session = self.session_id.get();
        let origin = self.workspace_begin.get();
        let pmonitor = self.monitor.lock();
        let owns_session = || {
            self.session_id.get() == session
                && self.workspace_begin.get() == origin
                && self.monitor.get() == pmonitor
        };

        thread_local! {
            static PSWIPEPERC: ConfigValue<f32> = ConfigValue::new("gestures:workspace_swipe_cancel_ratio");
            static PSWIPEDIST: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_distance");
            static PSWIPEFORC: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_min_speed_to_force");
            static PSWIPENEW: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_create_new");
            static PSWIPEUSER: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_use_r");
            static PWORKSPACEGAP: ConfigValue<i64> = ConfigValue::new("general:gaps_workspaces");
        }
        let pswipeperc = PSWIPEPERC.with(|v| v.get());
        let pswipedist = PSWIPEDIST.with(|v| v.get());
        let pswipeforc = PSWIPEFORC.with(|v| v.get());
        let pswipenew = PSWIPENEW.with(|v| v.get());
        let pswipeuser = PSWIPEUSER.with(|v| v.get());
        let pworkspacegap = PWORKSPACEGAP.with(|v| v.get());
        let animstyle = origin.render_offset.pin().get_style();
        let vertanims = animstyle == "slidevert" || animstyle.starts_with("slidefadevert");

        // commit
        let workspace_left = resolver().get_workspace_target_from_string(
            if pswipeuser != 0 { "r-1" } else { "m-1" },
            Some(pmonitor.clone()),
        );
        let mut workspace_right = resolver().get_workspace_target_from_string(
            if pswipeuser != 0 { "r+1" } else { "m+1" },
            Some(pmonitor.clone()),
        );
        let swipedistance = pswipedist.clamp(1, u32::MAX as i64);

        // If we've been swiping off the right end with PSWIPENEW enabled, there is
        // no workspace there yet, and we need to choose an ID for a new one now.
        let begin_id = origin.numbered_id();
        let right_id = numbered_target_id(&workspace_right);
        if begin_id.is_some()
            && right_id.is_some()
            && right_id.unwrap() <= begin_id.unwrap()
            && pswipenew != 0
        {
            workspace_right =
                resolver().get_workspace_target_from_string("r+1", Some(pmonitor.clone()));
        }

        if !workspace_left.valid() || !workspace_right.valid() {
            self.cancel();
            return false;
        }

        // Our own activation emits the same signals that invalidate an externally replaced session.
        self.reset_listeners();

        let mut pworkspace_r = state().find(&workspace_right); // not guaranteed if PSWIPENEW || PSWIPENUMBER
        let mut pworkspace_l = state().find(&workspace_left); // not guaranteed if PSWIPENUMBER

        let renderoffsetmiddle = origin.render_offset.pin().value();
        let xdistance = pmonitor.size.get().x + pworkspacegap as f64;
        let ydistance = pmonitor.size.get().y + pworkspacegap as f64;
        let m_delta = self.delta.get();

        if (m_delta.abs() < swipedistance as f64 * pswipeperc as f64
            && (pswipeforc == 0 || (pswipeforc != 0 && self.avg_speed.get() < pswipeforc as f32)))
            || m_delta.abs() < 2.0
        {
            // revert
            if m_delta.abs() < 2.0 {
                if pworkspace_l != origin {
                    self.release(&pworkspace_l);
                }
                if pworkspace_r != origin {
                    self.release(&pworkspace_r);
                }
                origin
                    .render_offset
                    .pin()
                    .set_value_and_warp(Vector2D::new(0.0, 0.0));
            } else {
                if m_delta < 0.0 {
                    // to left
                    if pworkspace_l.valid() {
                        if vertanims {
                            pworkspace_l
                                .render_offset
                                .pin()
                                .assign(Vector2D::new(0.0, -ydistance));
                        } else {
                            pworkspace_l
                                .render_offset
                                .pin()
                                .assign(Vector2D::new(-xdistance, 0.0));
                        }
                    }
                } else if pworkspace_r.valid() {
                    // to right
                    if vertanims {
                        pworkspace_r
                            .render_offset
                            .pin()
                            .assign(Vector2D::new(0.0, ydistance));
                    } else {
                        pworkspace_r
                            .render_offset
                            .pin()
                            .assign(Vector2D::new(xdistance, 0.0));
                    }
                }

                origin.render_offset.pin().assign(Vector2D::default());
            }
        } else if m_delta < 0.0 {
            // switch to left
            let renderoffset = if pworkspace_l.valid() {
                pworkspace_l.render_offset.pin().value()
            } else {
                Vector2D::default()
            };

            if !pworkspace_l.valid() {
                pworkspace_l = state().create(&workspace_left, pmonitor.clone(), false);
                if !owns_session() {
                    return false;
                }
                if !pworkspace_l.valid() || !self.valid_origin() {
                    self.cancel();
                    return false;
                }
            }
            pmonitor.change_workspace(pworkspace_l.clone(), false, false, false);
            pworkspace_l.ready();
            if !owns_session() {
                return false;
            }

            if !pmonitor.enabled.get()
                || origin.monitor.get() != pmonitor
                || pmonitor.active_workspace.get() != pworkspace_l
            {
                self.cancel();
                return false;
            }

            if pworkspace_l.valid() {
                pworkspace_l.render_offset.pin().set_value(renderoffset);
                pworkspace_l.alpha.pin().set_value_and_warp(1.0);
            }

            origin.render_offset.pin().set_value(renderoffsetmiddle);
            if vertanims {
                origin
                    .render_offset
                    .pin()
                    .assign(Vector2D::new(0.0, ydistance));
            } else {
                origin
                    .render_offset
                    .pin()
                    .assign(Vector2D::new(xdistance, 0.0));
            }
            origin.alpha.pin().set_value_and_warp(1.0);

            G_INPUT_MANAGER.pin().unconstrain_mouse();

            log!(Debug, "Ended swipe to the left");
        } else {
            // switch to right
            let renderoffset = if pworkspace_r.valid() {
                pworkspace_r.render_offset.pin().value()
            } else {
                Vector2D::default()
            };

            if !pworkspace_r.valid() {
                pworkspace_r = state().create(&workspace_right, pmonitor.clone(), false);
                if !owns_session() {
                    return false;
                }
                if !pworkspace_r.valid() || !self.valid_origin() {
                    self.cancel();
                    return false;
                }
            }
            pmonitor.change_workspace(pworkspace_r.clone(), false, false, false);
            pworkspace_r.ready();
            if !owns_session() {
                return false;
            }

            if !pmonitor.enabled.get()
                || origin.monitor.get() != pmonitor
                || pmonitor.active_workspace.get() != pworkspace_r
            {
                self.cancel();
                return false;
            }

            if pworkspace_r.valid() {
                pworkspace_r.render_offset.pin().set_value(renderoffset);
                pworkspace_r.alpha.pin().set_value_and_warp(1.0);
            }

            origin.render_offset.pin().set_value(renderoffsetmiddle);
            if vertanims {
                origin
                    .render_offset
                    .pin()
                    .assign(Vector2D::new(0.0, -ydistance));
            } else {
                origin
                    .render_offset
                    .pin()
                    .assign(Vector2D::new(-xdistance, 0.0));
            }
            origin.alpha.pin().set_value_and_warp(1.0);

            G_INPUT_MANAGER.pin().unconstrain_mouse();

            log!(Debug, "Ended swipe to the right");
        }

        damage_monitor(&pmonitor);

        self.finish_participants(if self.delta.get() < 0.0 {
            &pworkspace_l
        } else {
            &pworkspace_r
        });
        self.restore_layers();
        self.reset();
        G_INPUT_MANAGER.pin().refocus(None);
        true
    }
}

global!(static UNIFIED_WORKSPACE_SWIPE: UnifiedWorkspaceSwipeGesture);

thread_local! {
    static UNIFIED_WORKSPACE_SWIPE_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn unified_workspace_swipe() -> &'static Global<UnifiedWorkspaceSwipeGesture> {
    if !UNIFIED_WORKSPACE_SWIPE_MADE.with(|m| m.replace(true)) {
        let swipe = make_unique(UnifiedWorkspaceSwipeGesture::new());
        swipe.self_.set(swipe.downgrade());
        UNIFIED_WORKSPACE_SWIPE.set(swipe);
    }
    &UNIFIED_WORKSPACE_SWIPE
}
