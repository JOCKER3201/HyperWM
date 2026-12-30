// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The listeners capture the gesture through `self_` (set by `create`); a gesture built with `new` has none and its listeners do nothing.
// Damaging a monitor goes through `G_RENDERER.try_pin()` (no renderer in tests of other units: no damage).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp};
use crate::desktop::state::focus_state::focus_state;
use crate::render::renderer::G_RENDERER;
use crate::state::workspace::resolver::resolver;
use crate::state::workspace::state::state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::workspace::workspace_utils::special_workspace_address_from_name;

const MAX_DISTANCE: f32 = 150.0;

//
fn lerp_val(from: Vector2D, to: Vector2D, t: f32) -> Vector2D {
    Vector2D::new(
        from.x + ((to.x - from.x) * t as f64),
        from.y + ((to.y - from.y) * t as f64),
    )
}

/// `lerp` for floats.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + t * (b - a)
}

fn damage_monitor(monitor: &MonitorSp) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.damage_monitor(monitor);
    }
}

fn is_active_special_on_monitor(workspace: &WorkspaceSp, monitor: &MonitorSp) -> bool {
    monitor.valid()
        && monitor.enabled.get()
        && workspace.valid()
        && workspace.monitor.get() == *monitor
        && monitor.active_special_workspace.get() == *workspace
        && workspace.visible()
}

/// The listeners of the special workspace gesture.
#[derive(Default)]
struct SpecialWorkspaceGestureListeners {
    monitor_disconnect: ListenerHandle,
    monitor_destroy: ListenerHandle,
    workspace_monitor_changed: ListenerHandle,
    workspace_active_changed: ListenerHandle,
}

/// The special workspace gesture.
pub struct SpecialWorkspaceGesture {
    base: TrackpadGestureBase,
    /// The name of the special workspace (the constructor's `workspace_name`).
    pub workspace_name: String,
    special_workspace: Mut<WorkspaceSp>,
    monitor: Mut<MonitorWp>,
    session_active: Mut<bool>,
    force_rendering_acquired: Mut<bool>,
    animating_out: Mut<bool>,
    last_delta: Mut<f32>,

    has_preview: Mut<bool>,
    last_preview_alpha: Mut<f32>,
    last_preview_offset: Mut<Vector2D>,

    listeners: Mut<SpecialWorkspaceGestureListeners>,

    // animated properties, kinda sucks
    monitor_fade_from: Mut<f32>,
    monitor_fade_to: Mut<f32>,
    monitor_dim_from: Mut<f32>,
    monitor_dim_to: Mut<f32>,
    monitor_blur_from: Mut<f32>,
    monitor_blur_to: Mut<f32>,
    workspace_alpha_from: Mut<f32>,
    workspace_alpha_to: Mut<f32>,
    workspace_offset_from: Mut<Vector2D>,
    workspace_offset_to: Mut<Vector2D>,

    /// The gesture itself, for the listeners.
    self_: Mut<Wp<SpecialWorkspaceGesture>>,
}

impl SpecialWorkspaceGesture {
    pub fn new(workspace_name: &str) -> Self {
        Self {
            base: TrackpadGestureBase::default(),
            workspace_name: workspace_name.to_string(),
            special_workspace: Mut::new(WorkspaceSp::null()),
            monitor: Mut::new(Wp::default()),
            session_active: Mut::new(false),
            force_rendering_acquired: Mut::new(false),
            animating_out: Mut::new(false),
            last_delta: Mut::new(0.0),
            has_preview: Mut::new(false),
            last_preview_alpha: Mut::new(0.0),
            last_preview_offset: Mut::new(Vector2D::default()),
            listeners: Mut::new(SpecialWorkspaceGestureListeners::default()),
            monitor_fade_from: Mut::new(0.0),
            monitor_fade_to: Mut::new(0.0),
            monitor_dim_from: Mut::new(0.0),
            monitor_dim_to: Mut::new(0.0),
            monitor_blur_from: Mut::new(0.0),
            monitor_blur_to: Mut::new(0.0),
            workspace_alpha_from: Mut::new(0.0),
            workspace_alpha_to: Mut::new(0.0),
            workspace_offset_from: Mut::new(Vector2D::default()),
            workspace_offset_to: Mut::new(Vector2D::default()),
            self_: Mut::new(Wp::default()),
        }
    }

    /// Creates the gesture with its `self_` set.
    pub fn create(workspace_name: &str) -> Up<SpecialWorkspaceGesture> {
        let g = make_unique(SpecialWorkspaceGesture::new(workspace_name));
        g.self_.set(g.downgrade());
        g
    }

    fn owns_active_special(&self) -> bool {
        is_active_special_on_monitor(&self.special_workspace.get(), &self.monitor.lock())
    }

    fn reset_session(&self) {
        self.session_active.set(false);
        let old = std::mem::take(&mut *self.listeners.borrow_mut());
        drop(old);

        // A preexisting rendering hold belongs to its original caller.
        if self.force_rendering_acquired.get() && self.special_workspace.get().valid() {
            self.special_workspace.get().force_rendering.set(false);
        }

        self.force_rendering_acquired.set(false);
        self.special_workspace.reset();
        self.monitor.reset();
        self.animating_out.set(false);
        self.last_delta.set(0.0);
        self.has_preview.set(false);
    }

    fn cancel(&self) {
        // Internal cancellation rolls back the operation regardless of its progress.
        self.finish(!self.animating_out.get());
    }

    fn finish(&self, close: bool) {
        let owns_special = self.session_active.get() && self.owns_active_special();
        let workspace = self.special_workspace.get();
        let monitor = self.monitor.lock();
        let fade_to = self.monitor_fade_to.get();
        let dim_to = self.monitor_dim_to.get();
        let blur_to = self.monitor_blur_to.get();
        let offset_to = self.workspace_offset_to.get();
        let alpha_to = self.workspace_alpha_to.get();
        let owner = if workspace.valid() {
            workspace.monitor.lock()
        } else {
            MonitorSp::null()
        };
        let moved_preview = self.session_active.get()
            && self.has_preview.get()
            && owner != monitor
            && is_active_special_on_monitor(&workspace, &owner);
        let preview_alpha = self.last_preview_alpha.get();
        let preview_offset = self.last_preview_offset.get();

        // Detach before changing active state: cleanup must not recursively cancel itself.
        self.reset_session();

        if !owns_special {
            if !moved_preview {
                return;
            }

            // Stealing an active special skips its IN animation. Resume only our untouched, warped preview;
            // the new owner has already established monitor fade/dim/blur and may have replaced either property.
            let mut resumed = false;
            if is_active_special_on_monitor(&workspace, &owner) {
                let a = workspace.alpha.pin();
                if !a.is_being_animated() && a.value() == preview_alpha && a.goal() == preview_alpha
                {
                    a.assign(alpha_to);
                    resumed = true;
                }
            }
            if is_active_special_on_monitor(&workspace, &owner) {
                let ro = workspace.render_offset.pin();
                if !ro.is_being_animated()
                    && ro.value() == preview_offset
                    && ro.goal() == preview_offset
                {
                    ro.assign(offset_to);
                    resumed = true;
                }
            }
            if resumed && is_active_special_on_monitor(&workspace, &owner) {
                damage_monitor(&owner);
            }
            return;
        }

        if close {
            let curr_ws_alpha = workspace.alpha.pin().value();
            let curr_ws_offset = workspace.render_offset.pin().value();
            let curr_mon_fade = monitor.special_fade.pin().value();
            let curr_mon_dim = monitor.special_dim.pin().value();
            let curr_mon_blur = monitor.special_blur.pin().value();

            monitor.set_special_workspace(WorkspaceSp::null(), false);

            // A synchronous listener may have installed new external state while we closed ours.
            if !monitor.enabled.get()
                || monitor.active_special_workspace.get().valid()
                || workspace.monitor.get() != monitor
                || workspace.visible()
            {
                return;
            }

            let goal_ws_alpha = workspace.alpha.pin().goal();
            let goal_ws_offset = workspace.render_offset.pin().goal();

            monitor.special_fade.pin().set_value_and_warp(curr_mon_fade);
            monitor.special_dim.pin().set_value_and_warp(curr_mon_dim);
            monitor.special_blur.pin().set_value_and_warp(curr_mon_blur);
            workspace.alpha.pin().set_value_and_warp(curr_ws_alpha);
            workspace
                .render_offset
                .pin()
                .set_value_and_warp(curr_ws_offset);

            monitor.special_fade.pin().assign(0.0);
            monitor.special_dim.pin().assign(0.0);
            monitor.special_blur.pin().assign(0.0);
            workspace.alpha.pin().assign(goal_ws_alpha);
            workspace.render_offset.pin().assign(goal_ws_offset);
        } else {
            monitor.special_fade.pin().assign(fade_to);
            monitor.special_dim.pin().assign(dim_to);
            monitor.special_blur.pin().assign(blur_to);
            workspace.render_offset.pin().assign(offset_to);
            workspace.alpha.pin().assign(alpha_to);
        }
    }
}

impl Object for SpecialWorkspaceGesture {
    /// Releases the resources of the object.
    fn destructor(&self) {
        self.cancel();
    }
}

hyperwm_utils::impl_castable!(SpecialWorkspaceGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for SpecialWorkspaceGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        self.cancel();
        i_trackpad_gesture_begin_base(self, e);

        let special_workspace_address = special_workspace_address_from_name(&self.workspace_name);
        let mut workspace = state().query().address(&special_workspace_address).run();
        let animating_out = workspace.valid() && workspace.visible();
        let monitor = if animating_out {
            workspace.monitor.lock()
        } else {
            focus_state().monitor()
        };

        if !monitor.valid() || !monitor.enabled.get() {
            return;
        }

        if !workspace.valid() {
            let target =
                resolver().get_workspace_target_from_string(&special_workspace_address, None);
            workspace = state().create(&target, monitor.clone(), false);
        }

        if !workspace.valid() {
            return;
        }

        // Publish the session and attach listeners only after our activation has emitted its signals.
        if !animating_out {
            monitor.set_special_workspace(workspace.clone(), false);
        }

        workspace.ready();

        if !monitor.enabled.get()
            || workspace.monitor.get() != monitor
            || monitor.active_special_workspace.get() != workspace
            || !workspace.visible()
        {
            return;
        }

        self.special_workspace.set(workspace.clone());
        self.monitor.set(monitor.downgrade());
        self.animating_out.set(animating_out);

        self.monitor_fade_from
            .set(monitor.special_fade.pin().begun());
        self.monitor_fade_to.set(monitor.special_fade.pin().goal());
        self.monitor_dim_from.set(monitor.special_dim.pin().begun());
        self.monitor_dim_to.set(monitor.special_dim.pin().goal());
        self.monitor_blur_from
            .set(monitor.special_blur.pin().begun());
        self.monitor_blur_to.set(monitor.special_blur.pin().goal());
        self.workspace_alpha_from.set(workspace.alpha.pin().begun());
        self.workspace_alpha_to.set(workspace.alpha.pin().goal());
        self.workspace_offset_from
            .set(workspace.render_offset.pin().begun());
        self.workspace_offset_to
            .set(workspace.render_offset.pin().goal());

        self.force_rendering_acquired
            .set(!workspace.force_rendering.get());
        workspace.force_rendering.set(true);
        self.session_active.set(true);

        let this = self.self_.get();
        let validate = {
            let this = this.clone();
            move |_: &()| {
                let Some(this) = this.try_pin() else { return };
                if !this.owns_active_special() {
                    this.cancel();
                }
            }
        };
        let reset = {
            let this = this.clone();
            move |_: &()| {
                if let Some(this) = this.try_pin() {
                    this.reset_session();
                }
            }
        };
        // Disconnect is emitted mid-teardown, before the gesture is disabled. Leave activation to monitor migration.
        let monitor_disconnect = monitor.events.disconnect.listen(reset.clone());
        let monitor_destroy = monitor.events.destroy.listen(reset);
        let workspace_monitor_changed = workspace.events.monitor_changed.listen(validate.clone());
        let workspace_active_changed = workspace.events.active_changed.listen(validate);
        let mut l = self.listeners.borrow_mut();
        l.monitor_disconnect = monitor_disconnect;
        l.monitor_destroy = monitor_destroy;
        l.workspace_monitor_changed = workspace_monitor_changed;
        l.workspace_active_changed = workspace_active_changed;
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        if !self.session_active.get() {
            return;
        }
        if !self.owns_active_special() {
            self.cancel();
            return;
        }

        let monitor = self.monitor.lock();
        damage_monitor(&monitor);

        self.last_delta
            .set(self.last_delta.get() + self.distance_update(e));

        let fadepercent = if self.animating_out.get() {
            1.0 - (self.last_delta.get() / MAX_DISTANCE).clamp(0.0, 1.0)
        } else {
            (self.last_delta.get() / MAX_DISTANCE).clamp(0.0, 1.0)
        };

        let workspace = self.special_workspace.get();
        monitor.special_fade.pin().set_value_and_warp(lerp(
            self.monitor_fade_from.get(),
            self.monitor_fade_to.get(),
            fadepercent,
        ));
        monitor.special_dim.pin().set_value_and_warp(lerp(
            self.monitor_dim_from.get(),
            self.monitor_dim_to.get(),
            fadepercent,
        ));
        monitor.special_blur.pin().set_value_and_warp(lerp(
            self.monitor_blur_from.get(),
            self.monitor_blur_to.get(),
            fadepercent,
        ));
        self.last_preview_alpha.set(lerp(
            self.workspace_alpha_from.get(),
            self.workspace_alpha_to.get(),
            fadepercent,
        ));
        self.last_preview_offset.set(lerp_val(
            self.workspace_offset_from.get(),
            self.workspace_offset_to.get(),
            fadepercent,
        ));
        workspace
            .alpha
            .pin()
            .set_value_and_warp(self.last_preview_alpha.get());
        workspace
            .render_offset
            .pin()
            .set_value_and_warp(self.last_preview_offset.get());
        self.has_preview.set(true);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        if !self.session_active.get() {
            return;
        }

        let completion = (self.last_delta.get() / MAX_DISTANCE).clamp(0.0, 1.0);

        // Backend cancellation intentionally uses the same completion decision as a normal end.
        self.finish(if completion < 0.3 {
            !self.animating_out.get()
        } else {
            self.animating_out.get()
        });
    }
}
