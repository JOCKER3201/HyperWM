// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Special workspace swipe fixtures: a special workspace on the focused
// monitor and a special workspace gesture object driven through its own
// begin/update/end (never through the bindings), with probes for the
// gesture's behaviour when its workspace is replaced, moved to another
// output or loses its output, and for an end that starts a new swipe from a
// listener.
//
// The gesture's session bookkeeping is private to HyperWM. The probe derives
// it from what the gesture does in public:
// * a live session keeps one listener on its workspace's `active_changed`
//   signal (attached at begin, dropped with every other piece of session
//   state when the session ends), so `session` is "the listener count of
//   that signal is above the count before the gesture existed";
// * `released` is "the gesture object exists and holds no session";
// * `acquired` (the session took the workspace's rendering hold) is "a live
//   session on a workspace that had no rendering hold of its own" - the
//   fixture's `forced` argument is that hold;
// * `animating out` (the session began on a visible special workspace) is
//   the workspace's visibility right before the probe called begin.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::config::shared::animation::animation_tree::animation_tree;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp, WorkspaceWp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::devices::i_pointer::{PointerSwipeEndEvent, PointerSwipeUpdateEvent};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::ipc::s1::s1::sock;
use hyperwm_compositor::managers::input::trackpad::gesture_types::TrackpadGestureDirection;
use hyperwm_compositor::managers::input::trackpad::gestures::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBegin, TrackpadGestureEnd, TrackpadGestureUpdate,
};
use hyperwm_compositor::managers::input::trackpad::gestures::special_workspace_gesture::SpecialWorkspaceGesture;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_utils::animation::animated_variable::IBaseAnimatedVariable;
use hyperwm_utils::math::vector2d::Vector2D;
use hyperwm_utils::memory::Up;

use crate::devices::now_ms;
use crate::workspace_swipe::{config_int, tick};
use crate::{Args, Reply, ok};

/// The fixture's special workspace.
const NAME: &str = "acceptance-special-swipe";

/// The special workspace that replaces the fixture's in the probes.
const REPLACEMENT_NAME: &str = "acceptance-special-replacement";

/// The name suffix of the only output the probe may remove.
const REMOVABLE_OUTPUT_SUFFIX: &str = "-SPECIAL-A";

#[derive(Default)]
struct Fixture {
    gesture: Up<SpecialWorkspaceGesture>,
    workspace: WorkspaceSp,
    replacement: WorkspaceSp,
    workspace_ref: WorkspaceWp,
    monitor: MonitorWp,
    /// The rendering hold the fixture gave the workspace.
    forced: bool,
    /// The workspace's `active_changed` listeners before the gesture
    /// existed.
    listener_baseline: usize,
    /// The workspace was visible when the probe last called begin.
    animating_out: bool,
}

thread_local! {
    static FIXTURE: RefCell<Fixture> = RefCell::new(Fixture::default());
}

fn with<R>(f: impl FnOnce(&mut Fixture) -> R) -> R {
    FIXTURE.with(|fx| f(&mut fx.borrow_mut()))
}

/// Closes `workspace` when it is the active special of an enabled monitor
/// (settling the monitor's fade, dim and blur) and clears its hold and
/// preview.
fn release_workspace(workspace: &WorkspaceSp) {
    if !workspace.valid() {
        return;
    }
    let monitor = workspace.monitor.get().lock();
    if monitor.valid()
        && monitor.enabled.get()
        && monitor.active_special_workspace.get() == *workspace
    {
        monitor.set_special_workspace(WorkspaceSp::null(), true);
        monitor.special_fade.pin().warp(true, true);
        monitor.special_dim.pin().warp(true, true);
        monitor.special_blur.pin().warp(true, true);
    }
    workspace.force_rendering.set(false);
    workspace.alpha.pin().set_value_and_warp(0.0);
    workspace
        .render_offset
        .pin()
        .set_value_and_warp(Vector2D::default());
}

fn reset(f: &mut Fixture) {
    // The gesture's destructor cancels its session first.
    let gesture = std::mem::take(&mut f.gesture);
    drop(gesture);
    release_workspace(&f.workspace_ref.lock());
    release_workspace(&f.replacement);
    *f = Fixture::default();
}

/// Whether the gesture holds a live session (see the file header).
fn session_active(f: &Fixture) -> bool {
    let workspace = f.workspace_ref.lock();
    f.gesture.valid()
        && workspace.valid()
        && workspace.events.active_changed.listener_count() > f.listener_baseline
}

/// The gesture exists and holds no session.
fn session_released(f: &Fixture) -> bool {
    f.gesture.valid() && !session_active(f)
}

/// The live session took the workspace's rendering hold.
fn hold_acquired(f: &Fixture) -> bool {
    session_active(f) && !f.forced
}

fn prepare_fixture(f: &mut Fixture, opened: bool, forced: bool) -> Result<(), String> {
    reset(f);
    let monitor = focus_state().monitor();
    if !monitor.valid()
        || !monitor.enabled.get()
        || !monitor.active_workspace.get().valid()
        || monitor.active_special_workspace.get().valid()
    {
        return Err(
            "Special swipe fixture requires an enabled monitor without an active special workspace"
                .to_string(),
        );
    }
    f.monitor = monitor.downgrade();
    f.workspace = state().create_special(NAME.to_string(), monitor.clone(), true);
    f.workspace_ref = f.workspace.downgrade();
    if !f.workspace.valid() || f.workspace.monitor.get().lock() != monitor {
        return Err("Could not create the special swipe fixture".to_string());
    }
    monitor.special_fade.pin().warp(true, true);
    monitor.special_dim.pin().warp(true, true);
    monitor.special_blur.pin().warp(true, true);
    if opened {
        monitor.set_special_workspace(f.workspace.clone(), false);
    }
    f.workspace.force_rendering.set(forced);
    f.forced = forced;
    f.listener_baseline = f.workspace.events.active_changed.listener_count();
    f.gesture = SpecialWorkspaceGesture::create(NAME);
    Ok(())
}

fn gesture_begin(f: &mut Fixture) {
    let workspace = f.workspace_ref.lock();
    f.animating_out = workspace.valid() && workspace.visible();
    let gesture = f.gesture.pin();
    gesture.begin(&TrackpadGestureBegin {
        direction: TrackpadGestureDirection::Horizontal,
        ..Default::default()
    });
}

fn gesture_update(gesture: &SpecialWorkspaceGesture, delta: f64) {
    let event = PointerSwipeUpdateEvent {
        time_ms: now_ms(),
        fingers: 3,
        delta: Vector2D::new(delta, 0.0),
    };
    gesture.update(&TrackpadGestureUpdate {
        swipe: Some(&event),
        direction: TrackpadGestureDirection::Horizontal,
        ..Default::default()
    });
}

fn gesture_end(gesture: &SpecialWorkspaceGesture, cancelled: bool) {
    let event = PointerSwipeEndEvent {
        time_ms: now_ms(),
        cancelled,
    };
    gesture.end(&TrackpadGestureEnd {
        swipe: Some(&event),
        direction: TrackpadGestureDirection::Horizontal,
        ..Default::default()
    });
}

/// The animated state of a workspace and of a monitor's special overlay, for
/// before/after comparisons.
#[derive(Clone, Default, PartialEq)]
struct Snapshot {
    /// alpha, alpha goal, offset x/y, offset goal x/y, fade, fade goal, dim,
    /// dim goal, blur, blur goal.
    values: [f64; 12],
    active: usize,
    owner: usize,
    visible: bool,
    forced: bool,
    alpha_animating: bool,
    offset_animating: bool,
    alpha_config: usize,
    offset_config: usize,
}

fn snapshot_of(workspace: &WorkspaceSp, monitor: &MonitorSp) -> Snapshot {
    let mut s = Snapshot::default();
    if workspace.valid() {
        let alpha = workspace.alpha.pin();
        let offset = workspace.render_offset.pin();
        s.values[0] = f64::from(alpha.value());
        s.values[1] = f64::from(alpha.goal());
        s.values[2] = offset.value().x;
        s.values[3] = offset.value().y;
        s.values[4] = offset.goal().x;
        s.values[5] = offset.goal().y;
        s.owner = workspace.monitor.get().addr();
        s.visible = workspace.visible();
        s.forced = workspace.force_rendering.get();
        s.alpha_animating = alpha.is_being_animated();
        s.offset_animating = offset.is_being_animated();
        s.alpha_config = alpha.get_config().addr();
        s.offset_config = offset.get_config().addr();
    }
    if monitor.valid() {
        let fade = monitor.special_fade.pin();
        let dim = monitor.special_dim.pin();
        let blur = monitor.special_blur.pin();
        s.values[6] = f64::from(fade.value());
        s.values[7] = f64::from(fade.goal());
        s.values[8] = f64::from(dim.value());
        s.values[9] = f64::from(dim.goal());
        s.values[10] = f64::from(blur.value());
        s.values[11] = f64::from(blur.goal());
        s.active = monitor.active_special_workspace.get().addr();
    }
    s
}

/// `special_swipe_fixture <opened> <forced>`: the special workspace
/// `acceptance-special-swipe` on the focused monitor (opened or not, with
/// or without a rendering hold) and a special workspace gesture for it.
pub fn fixture(args: &Args) -> Reply {
    let opened = args.bool(0)?;
    let forced = args.bool(1)?;
    with(|f| {
        let result = prepare_fixture(f, opened, forced);
        if result.is_err() {
            reset(f);
        }
        result
    })?;
    ok()
}

/// `special_swipe_reset`: destroys the gesture and closes the fixture's
/// special workspaces.
pub fn reset_command(_args: &Args) -> Reply {
    with(reset);
    ok()
}

/// `special_swipe_begin`: the gesture's begin.
pub fn begin(_args: &Args) -> Reply {
    with(|f| {
        if f.gesture.is_null() {
            return Err("Prepare a special swipe fixture before beginning".to_string());
        }
        gesture_begin(f);
        Ok(())
    })?;
    ok()
}

/// `special_swipe_update <dx>`: a horizontal 3-finger update of the gesture.
pub fn update(args: &Args) -> Reply {
    let delta: f64 = args.num(0)?;
    let gesture = with(|f| f.gesture.downgrade());
    if !gesture.valid() || !delta.is_finite() {
        return Err("Expected a gesture object and a finite delta".to_string());
    }
    gesture_update(&gesture.pin(), delta);
    ok()
}

/// `special_swipe_end <cancelled>`: the gesture's end.
pub fn end(args: &Args) -> Reply {
    let cancelled = args.bool(0)?;
    let gesture = with(|f| f.gesture.downgrade());
    if !gesture.valid() {
        return Err("No special swipe gesture object".to_string());
    }
    gesture_end(&gesture.pin(), cancelled);
    ok()
}

/// `special_swipe_destroy`: destroys the gesture object.
pub fn destroy(_args: &Args) -> Reply {
    let gesture = with(|f| std::mem::take(&mut f.gesture));
    drop(gesture);
    ok()
}

/// `special_swipe_drop_workspace`: the fixture lets go of its strong
/// reference to the special workspace.
pub fn drop_workspace(_args: &Args) -> Reply {
    let workspace = with(|f| std::mem::take(&mut f.workspace));
    drop(workspace);
    ok()
}

/// `special_swipe_settle`: settles every animation synchronously (needs
/// animations disabled).
pub fn settle(_args: &Args) -> Reply {
    if config_int("animations:enabled") != 0 {
        return Err("Synchronous settling requires disabled animations".to_string());
    }
    tick();
    ok()
}

/// The move probe: the live special workspace moves to `peer_name`'s
/// monitor, replacing that monitor's special workspace, while a listener of
/// the replaced workspace installs external state (`override_mode`). The
/// gesture's cleanup must neither touch either monitor's fade, dim and blur
/// nor overwrite the external state; untouched properties complete IN.
fn probe_move(monitor: &MonitorSp, peer_name: &str, override_mode: &str) -> Result<(), String> {
    let peer = monitor_state().query().name(peer_name).run();
    if !peer.valid()
        || !peer.enabled.get()
        || peer == *monitor
        || peer.active_special_workspace.get().valid()
    {
        return Err(
            "Move probe requires a different enabled output without a special workspace"
                .to_string(),
        );
    }
    if !matches!(
        override_mode,
        "none" | "alpha" | "offset" | "both" | "animated" | "animated-same" | "unupdated"
    ) {
        return Err("Unknown move override mode".to_string());
    }

    // Replacing a destination special emits its active_changed before the
    // incoming workspace's monitor_changed: the external state goes in
    // there, before the gesture's invalidation can run.
    let replacement = state().create_special(REPLACEMENT_NAME.to_string(), peer.clone(), true);
    if !replacement.valid() {
        return Err("Could not create the destination special workspace".to_string());
    }
    with(|f| f.replacement = replacement.clone());
    peer.set_special_workspace(replacement.clone(), true);

    let workspace = with(|f| f.workspace_ref.lock());
    #[derive(Default)]
    struct Seen {
        observed: Cell<bool>,
        before: RefCell<Snapshot>,
        source_before: RefCell<Snapshot>,
        destination_before: RefCell<Snapshot>,
    }
    let seen = Rc::new(Seen::default());
    let listener = {
        let seen = seen.clone();
        let workspace = workspace.clone();
        let peer = peer.clone();
        let monitor = monitor.clone();
        let mode = override_mode.to_string();
        replacement.events.active_changed.listen(move |_| {
            if peer.active_special_workspace.get() != workspace {
                return;
            }
            seen.observed.set(true);
            if mode == "alpha" || mode == "both" {
                workspace.alpha.pin().set_value_and_warp(0.625);
            }
            if mode == "offset" || mode == "both" {
                workspace
                    .render_offset
                    .pin()
                    .set_value_and_warp(Vector2D::new(17.0, -9.0));
            }
            if mode == "animated" || mode == "animated-same" {
                let config = animation_tree()
                    .pin()
                    .get_animation_property_config("specialWorkspaceOut");
                let alpha = workspace.alpha.pin();
                let offset = workspace.render_offset.pin();
                let alpha_value = alpha.value();
                let offset_value = offset.value();
                alpha.set_config(config.clone());
                offset.set_config(config);
                alpha.assign(0.875);
                offset.assign(Vector2D::new(-13.0, 19.0));
                if mode == "animated-same" {
                    // The preview's value and goal, but a new animation owns
                    // the property.
                    alpha.assign(alpha_value);
                    offset.assign(offset_value);
                }
            }
            *seen.before.borrow_mut() = snapshot_of(&workspace, &MonitorSp::null());
            *seen.source_before.borrow_mut() = snapshot_of(&WorkspaceSp::null(), &monitor);
            *seen.destination_before.borrow_mut() = snapshot_of(&WorkspaceSp::null(), &peer);
        })
    };
    peer.set_special_workspace(workspace.clone(), false);
    drop(listener);

    if !seen.observed.get()
        || workspace.monitor.get().lock() != peer
        || peer.active_special_workspace.get() != workspace
        || !workspace.visible()
    {
        return Err(
            "Special workspace did not visibly replace the destination special".to_string(),
        );
    }
    if snapshot_of(&WorkspaceSp::null(), monitor) != *seen.source_before.borrow()
        || snapshot_of(&WorkspaceSp::null(), &peer) != *seen.destination_before.borrow()
    {
        return Err("Move cleanup changed source or destination monitor fade/dim/blur".to_string());
    }

    let before = seen.before.borrow().clone();
    let after = snapshot_of(&workspace, &MonitorSp::null());
    if after.alpha_config != before.alpha_config || after.offset_config != before.offset_config {
        return Err("Move cleanup replaced external animation configuration".to_string());
    }
    let keeps_alpha = matches!(
        override_mode,
        "alpha" | "both" | "animated" | "animated-same" | "unupdated"
    );
    if keeps_alpha {
        if after.values[0] != before.values[0]
            || after.values[1] != before.values[1]
            || after.alpha_animating != before.alpha_animating
        {
            return Err("Move cleanup overwrote external alpha state".to_string());
        }
    } else if workspace.alpha.pin().goal() != 1.0 {
        return Err(
            "Moved active special was left at the gesture's partial alpha instead of completing IN"
                .to_string(),
        );
    }
    let keeps_offset = matches!(
        override_mode,
        "offset" | "both" | "animated" | "animated-same" | "unupdated"
    );
    if keeps_offset {
        if after.values[2..6] != before.values[2..6] {
            return Err("Move cleanup overwrote external offset state".to_string());
        }
        if after.offset_animating != before.offset_animating {
            return Err("Move cleanup stopped an external offset animation".to_string());
        }
    } else if workspace.render_offset.pin().goal() != Vector2D::default() {
        return Err(
            "Moved active special was left at the gesture's partial offset instead of completing IN"
                .to_string(),
        );
    }
    if (override_mode == "animated" || override_mode == "animated-same")
        && (!before.alpha_animating || !before.offset_animating)
    {
        return Err("External animation override was not established".to_string());
    }
    Ok(())
}

fn probe_invalidation(action: &str, peer_name: &str, override_mode: &str) -> Result<(), String> {
    let (monitor, workspace, live) = with(|f| {
        (
            f.monitor.lock(),
            f.workspace_ref.lock(),
            session_active(f) && f.workspace.valid(),
        )
    });
    if !live || !monitor.valid() {
        return Err("Invalidation probe requires a live special swipe".to_string());
    }
    // The workspace's hold after the session ends: the fixture's own.
    let forced = with(|f| !hold_acquired(f));

    match action {
        "replace" => {
            let replacement =
                state().create_special(REPLACEMENT_NAME.to_string(), monitor.clone(), true);
            if !replacement.valid() {
                return Err("Could not create replacement special workspace".to_string());
            }
            with(|f| f.replacement = replacement.clone());
            monitor.set_special_workspace(replacement.clone(), false);
            // Distinct external values expose a late cleanup that writes
            // cached goals or neutral values.
            replacement.alpha.pin().set_value_and_warp(0.625);
            replacement
                .render_offset
                .pin()
                .set_value_and_warp(Vector2D::new(17.0, -9.0));
            replacement.force_rendering.set(true);
            monitor.special_fade.pin().set_value_and_warp(0.375);
            monitor.special_dim.pin().set_value_and_warp(0.25);
            monitor.special_blur.pin().set_value_and_warp(0.125);
        }
        "move" => probe_move(&monitor, peer_name, override_mode)?,
        "remove" => {
            if !monitor.name.get().ends_with(REMOVABLE_OUTPUT_SUFFIX) {
                return Err("Only the dedicated special swipe output may be removed".to_string());
            }
            let mut before = snapshot_of(&workspace, &monitor);
            before.forced = forced;
            #[derive(Default)]
            struct Seen {
                observed: Cell<bool>,
                untouched: Cell<bool>,
                released: Cell<bool>,
            }
            let seen = Rc::new(Seen::default());
            // Registered after the gesture's listener: the gesture's cleanup
            // has run, the monitor's migration has not.
            let listener = {
                let seen = seen.clone();
                let workspace = workspace.clone();
                let watched = monitor.clone();
                monitor.events.disconnect.listen(move |_| {
                    seen.observed.set(true);
                    seen.untouched
                        .set(snapshot_of(&workspace, &watched) == before);
                    seen.released.set(with(|f| session_released(f)));
                })
            };
            let reply = sock()
                .pin()
                .invoke(&format!("output remove {}", monitor.name.get()));
            drop(listener);
            if reply != "ok" {
                return Err("Could not remove the special swipe output".to_string());
            }
            if !seen.observed.get() || !seen.released.get() || !seen.untouched.get() {
                return Err(
                    "Disconnect cleanup did not release the session without mutating mid-teardown state"
                        .to_string(),
                );
            }
        }
        _ => return Err("Unknown special swipe invalidation action".to_string()),
    }

    // Checked before any late event: an end or update cannot hide a missing
    // listener.
    let released = with(|f| session_released(f));
    if !released || workspace.force_rendering.get() != forced {
        return Err(
            "Invalidation did not immediately release the session and its owned rendering hold"
                .to_string(),
        );
    }
    let owner = workspace.monitor.get().lock();
    let replacement = with(|f| f.replacement.clone());
    let workspace_before = snapshot_of(&workspace, &owner);
    let replacement_before = snapshot_of(&replacement, &monitor);
    let gesture = with(|f| f.gesture.downgrade());
    if gesture.valid() {
        let g = gesture.pin();
        gesture_update(&g, 150.0);
        gesture_end(&g, false);
        gesture_end(&g, true);
    }
    let dropped = with(|f| std::mem::take(&mut f.gesture));
    drop(dropped);
    if snapshot_of(&workspace, &owner) != workspace_before
        || snapshot_of(&replacement, &monitor) != replacement_before
    {
        return Err(
            "Late update/end/destructor changed external special workspace state".to_string(),
        );
    }
    Ok(())
}

/// `special_swipe_invalidate <replace|move|remove> [peer monitor] [override
/// mode]`: during a live swipe, the special workspace is replaced on its
/// monitor, moved to the peer monitor (with an external override: none,
/// alpha, offset, both, animated, animated-same, unupdated) or loses its
/// output (only an output whose name ends in `-SPECIAL-A`); the session must
/// be released at once with its own rendering hold, and late updates, ends
/// and the destructor must not touch external state.
pub fn invalidate(args: &Args) -> Reply {
    let action = args.str(0)?.to_string();
    let peer = args.opt_str(1).unwrap_or("").to_string();
    let override_mode = args.opt_str(2).unwrap_or("none").to_string();
    probe_invalidation(&action, &peer, &override_mode)?;
    ok()
}

/// `special_swipe_reentrant_end`: an end below the commit threshold closes
/// the opening special workspace; when a listener of that close begins and
/// updates a new swipe, the outer end neither overwrites nor releases it.
pub fn reentrant_end(_args: &Args) -> Reply {
    let (monitor, live, animating_out, gesture) = with(|f| {
        (
            f.monitor.lock(),
            session_active(f),
            f.animating_out,
            f.gesture.downgrade(),
        )
    });
    if !gesture.valid() || !live || animating_out || !monitor.valid() {
        return Err(
            "Reentrant probe requires an opening special swipe below the commit threshold"
                .to_string(),
        );
    }
    let called = Rc::new(Cell::new(false));
    let replacement: Rc<RefCell<Snapshot>> = Rc::default();
    let listener = {
        let called = called.clone();
        let replacement = replacement.clone();
        let monitor = monitor.clone();
        let gesture = gesture.clone();
        bus().events.workspace.special_active.listen(
            move |(workspace, m): &(WorkspaceSp, MonitorSp)| {
                if called.get() || workspace.valid() || *m != monitor {
                    return;
                }
                called.set(true);
                with(gesture_begin);
                gesture_update(&gesture.pin(), 75.0);
                let ws = with(|f| f.workspace_ref.lock());
                *replacement.borrow_mut() = snapshot_of(&ws, &monitor);
            },
        )
    };
    gesture_end(&gesture.pin(), false);
    drop(listener);

    let workspace = with(|f| f.workspace_ref.lock());
    let live = with(|f| session_active(f));
    if !called.get()
        || !live
        || !workspace.force_rendering.get()
        || snapshot_of(&workspace, &monitor) != *replacement.borrow()
    {
        return Err("Outer end overwrote or released the reentrant special swipe".to_string());
    }
    ok()
}

/// `special_swipe_snapshot`: the gesture's state and the special
/// workspace's animated state on its current monitor. One `key=value` per
/// line: exists, gesture_alive, session, released, acquired, forced,
/// visible, active, alpha, alpha_goal, offset_x, offset_y, offset_goal_x,
/// offset_goal_y, fade, fade_goal, dim, dim_goal, blur, blur_goal.
pub fn snapshot(_args: &Args) -> Reply {
    with(|f| {
        let workspace = f.workspace_ref.lock();
        let monitor = if workspace.valid() {
            workspace.monitor.get().lock()
        } else {
            f.monitor.lock()
        };
        let s = snapshot_of(&workspace, &monitor);
        let mut lines = vec![
            format!("exists={}", workspace.valid()),
            format!("gesture_alive={}", f.gesture.valid()),
            format!("session={}", session_active(f)),
            format!("released={}", session_released(f)),
            format!("acquired={}", hold_acquired(f)),
            format!("forced={}", s.forced),
            format!("visible={}", s.visible),
            format!(
                "active={}",
                workspace.valid() && s.active == workspace.addr()
            ),
        ];
        const NAMES: [&str; 12] = [
            "alpha",
            "alpha_goal",
            "offset_x",
            "offset_y",
            "offset_goal_x",
            "offset_goal_y",
            "fade",
            "fade_goal",
            "dim",
            "dim_goal",
            "blur",
            "blur_goal",
        ];
        for (name, value) in NAMES.iter().zip(s.values) {
            lines.push(format!("{name}={value}"));
        }
        Ok(lines.join("\n"))
    })
}
