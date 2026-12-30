// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Workspace swipe fixtures: three empty workspaces on the focused monitor
// (held alive between requests), staged touchpad swipes through the input
// manager, direct sessions of the unified workspace swipe, synthetic touch
// devices for the edge swipe, and snapshots of a workspace's swipe state.
//
// Names: the fixture's named workspace is `acceptance-swipe-wrap` unless the
// fixture request names another; the only output the probe removes is the
// fixture output, whose name ends in `-SWIPE-A`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::animation::animation_manager;
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::devices::i_pointer::{
    PointerSwipeBeginEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use hyperwm_compositor::devices::i_touch::{
    ITouch, TouchCancelEvent, TouchDownEvent, TouchMotionEvent, TouchUpEvent,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::ipc::s1::s1::sock;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::input::trackpad::gesture_types::TrackpadGestureDirection;
use hyperwm_compositor::managers::input::trackpad::gestures::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBegin, TrackpadGestureEnd, TrackpadGestureUpdate,
};
use hyperwm_compositor::managers::input::trackpad::gestures::workspace_swipe_gesture::WorkspaceSwipeGesture;
use hyperwm_compositor::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::resolver::resolver;
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::vector2d::Vector2D;
use hyperwm_utils::memory::{Sp, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use crate::devices::{TestTouch, now_ms};
use crate::{Args, Reply, ok};

/// The default name of the fixture's named workspace.
const WRAP_WORKSPACE: &str = "acceptance-swipe-wrap";

/// The name suffix of the only output the probe may remove.
const ORIGIN_OUTPUT_SUFFIX: &str = "-SWIPE-A";

/// The state the fixture keeps between requests.
#[derive(Default)]
struct Fixture {
    workspaces: [WorkspaceSp; 3],
    previous: WorkspaceSp,
    monitor: MonitorWp,
    swiping: bool,
    fingers: u32,
    peer_previous: WorkspaceSp,
    peer_workspace: WorkspaceSp,
    touches: [Sp<dyn ITouch>; 2],
    contacts: [Vec<i32>; 2],
    touch_focus_listener: ListenerHandle,
    touch_focus_events: Rc<Cell<usize>>,
    /// The contact whose event started the unified swipe session that is
    /// running (device index, contact id, session id). The compositor keeps
    /// a touchscreen gesture's contact in its gesture router, so the input
    /// manager's own record of the swiping contact stays empty; the contact
    /// that took the session from idle to running is the owner observable
    /// from outside.
    touch_owner: Option<(usize, i32, u64)>,
}

thread_local! {
    static FIXTURE: RefCell<Fixture> = RefCell::new(Fixture::default());
}

/// An integer option of the configuration.
pub fn config_int(name: &str) -> i64 {
    ConfigValue::<Integer>::new(name).get()
}

/// Settles pending animations: with animations disabled a tick finishes
/// every transition synchronously.
pub fn tick() {
    animation_manager::mgr().pin().tick();
}

/// Activates `previous` again on its current monitor (output removal may
/// have moved it), never on a disabled monitor.
fn restore_previous(previous: &WorkspaceSp) {
    if !previous.valid() {
        return;
    }
    let monitor = previous.monitor.get().lock();
    if monitor.valid() && monitor.enabled.get() {
        monitor.change_workspace(previous.clone(), false, false, false);
    }
}

/// Lifts every remaining contact of the synthetic touch devices, removes
/// them and forgets the focus listener.
fn reset_touches(f: &mut Fixture) {
    for i in 0..f.touches.len() {
        let touch = f.touches[i].clone();
        if touch.is_null() {
            continue;
        }
        for id in f.contacts[i].clone() {
            touch.touch_base().touch_events.up.emit(TouchUpEvent {
                time_ms: now_ms(),
                touch_id: id,
            });
        }
        touch.hid_base().events.destroy.emit(());
        pointer_manager::mgr().pin().detach_touch(touch.clone());
        G_INPUT_MANAGER
            .pin()
            .touch_data
            .borrow_mut()
            .consumed_touches
            .retain(|c| c.device.lock() != touch);
    }
    f.contacts = Default::default();
    f.touch_owner = None;
    f.touches = Default::default();
    f.touch_focus_listener = ListenerHandle::default();
    f.touch_focus_events.set(0);
}

/// Ends everything the fixture started and restores the previous
/// workspaces; the fixture workspaces lose their holds and previews.
fn reset(f: &mut Fixture) {
    if f.previous.valid() {
        unified_workspace_swipe().pin().cancel();
        reset_touches(f);
        if f.swiping {
            G_INPUT_MANAGER.pin().on_swipe_end(PointerSwipeEndEvent {
                time_ms: now_ms(),
                cancelled: true,
            });
        }
        restore_previous(&f.peer_previous);
        restore_previous(&f.previous);
        for workspace in &f.workspaces {
            if !workspace.valid() {
                continue;
            }
            workspace.force_rendering.set(false);
            workspace.alpha.pin().set_value_and_warp(0.0);
            workspace
                .render_offset
                .pin()
                .set_value_and_warp(Vector2D::default());
        }
        tick();
    }
    let listener = std::mem::take(&mut f.touch_focus_listener);
    drop(listener);
    *f = Fixture {
        touch_focus_events: f.touch_focus_events.clone(),
        ..Fixture::default()
    };
}

/// Resets the fixture (used by the probe's other fixtures too).
pub fn reset_all() {
    FIXTURE.with(|f| reset(&mut f.borrow_mut()));
}

/// A numbered workspace on `monitor`.
fn create_numbered(id: u32, monitor: &MonitorSp) -> WorkspaceSp {
    state().create_numbered(
        WorkspaceNumberedId::new(id),
        monitor.clone(),
        String::new(),
        true,
    )
}

fn prepare_fixture(f: &mut Fixture, bounds: bool, forced: bool, wrap: &str) -> Result<(), String> {
    reset(f);
    let monitor = focus_state().monitor();
    if !monitor.valid()
        || !monitor.active_workspace.get().valid()
        || unified_workspace_swipe().pin().is_gesture_in_progress()
    {
        return Err("Workspace swipe fixture requires an idle active monitor".to_string());
    }
    if config_int("animations:enabled") != 0 {
        return Err("Disable animations before preparing the workspace swipe fixture".to_string());
    }

    f.monitor = monitor.downgrade();
    f.previous = monitor.active_workspace.get();

    // Numeric selectors are limited to i32, so the bounds fixture uses the
    // largest ids directly.
    f.workspaces[0] = create_numbered(if bounds { u32::MAX - 1 } else { 9901 }, &monitor);
    f.workspaces[1] = create_numbered(if bounds { u32::MAX } else { 9902 }, &monitor);
    f.workspaces[2] = if bounds {
        state().create_named(wrap.to_string(), monitor.clone(), String::new(), true)
    } else {
        create_numbered(9903, &monitor)
    };
    for workspace in &f.workspaces {
        if !workspace.valid() || workspace.monitor.get().lock() != monitor {
            return Err(
                "Could not create workspace swipe fixture on the active monitor".to_string(),
            );
        }
    }

    monitor.change_workspace(f.workspaces[1].clone(), false, false, false);
    tick();

    // Distinct baselines that are not neutral catch a cleanup that merely
    // zeroes the previews.
    f.workspaces[0].alpha.pin().set_value_and_warp(0.25);
    f.workspaces[0]
        .render_offset
        .pin()
        .set_value_and_warp(Vector2D::new(31.0, -17.0));
    f.workspaces[2].alpha.pin().set_value_and_warp(0.625);
    f.workspaces[2]
        .render_offset
        .pin()
        .set_value_and_warp(Vector2D::new(-29.0, 11.0));
    for workspace in &f.workspaces {
        workspace.force_rendering.set(forced);
    }

    if bounds {
        let left = resolver().get_workspace_target_from_string("m-1", None);
        let right = resolver().get_workspace_target_from_string("m+1", None);
        if state().find(&left) != f.workspaces[0]
            || state().find(&right) != f.workspaces[2]
            || resolver()
                .get_workspace_target_from_string("r+1", None)
                .valid()
        {
            return Err(
                "Bounds fixture did not establish valid m neighbors and an invalid r+1 target"
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// `workspace_swipe_fixture <bounds> <forced> [wrap name]`: workspaces 9901,
/// 9902 (active) and 9903 on the focused monitor (with `bounds`: the two
/// largest ids and a named workspace), with distinct alpha/offset baselines
/// and the given rendering hold. Animations must be disabled.
pub fn fixture(args: &Args) -> Reply {
    let bounds = args.bool(0)?;
    let forced = args.bool(1)?;
    let wrap = args.opt_str(2).unwrap_or(WRAP_WORKSPACE).to_string();
    FIXTURE.with(|f| {
        let mut f = f.borrow_mut();
        let result = prepare_fixture(&mut f, bounds, forced, &wrap);
        if result.is_err() {
            reset(&mut f);
        }
        result
    })?;
    ok()
}

/// `workspace_swipe_reset`: undoes the fixture.
pub fn reset_command(_args: &Args) -> Reply {
    reset_all();
    ok()
}

/// `swipe_begin <fingers>`: begins a touchpad swipe through the input
/// manager.
pub fn begin(args: &Args) -> Reply {
    let fingers: i64 = args.num(0)?;
    FIXTURE
        .with(|f| {
            let mut f = f.borrow_mut();
            if !f.previous.valid() || f.swiping || fingers <= 0 || fingers > u32::MAX as i64 {
                return Err(
                    "Prepare a fixture and end the previous swipe before beginning".to_string(),
                );
            }
            f.fingers = fingers as u32;
            f.swiping = true;
            Ok(f.fingers)
        })
        .map(|fingers| {
            G_INPUT_MANAGER
                .pin()
                .on_swipe_begin(PointerSwipeBeginEvent {
                    time_ms: now_ms(),
                    fingers,
                });
        })?;
    ok()
}

/// `swipe_update <dx>`: a horizontal swipe update (incremental, as the
/// backend delivers them).
pub fn update(args: &Args) -> Reply {
    let delta: f64 = args.num(0)?;
    let fingers = FIXTURE.with(|f| {
        let f = f.borrow();
        if !f.swiping || !delta.is_finite() {
            return Err("Expected an active staged swipe and a finite delta".to_string());
        }
        Ok(f.fingers)
    })?;
    G_INPUT_MANAGER
        .pin()
        .on_swipe_update(PointerSwipeUpdateEvent {
            time_ms: now_ms(),
            fingers,
            delta: Vector2D::new(delta, 0.0),
        });
    ok()
}

/// `swipe_end <cancelled>`: ends the staged swipe.
pub fn end(args: &Args) -> Reply {
    let cancelled = args.bool(0)?;
    FIXTURE.with(|f| {
        let mut f = f.borrow_mut();
        if !f.swiping {
            return Err("No staged swipe to end".to_string());
        }
        f.swiping = false;
        Ok(())
    })?;
    G_INPUT_MANAGER.pin().on_swipe_end(PointerSwipeEndEvent {
        time_ms: now_ms(),
        cancelled,
    });
    ok()
}

/// `workspace_swipe_cancel`: cancels the unified workspace swipe.
pub fn cancel(_args: &Args) -> Reply {
    unified_workspace_swipe().pin().cancel();
    ok()
}

/// `workspace_swipe_peer <monitor>`: workspace 9910 becomes active on
/// another enabled monitor (its previous workspace comes back at reset).
pub fn peer(args: &Args) -> Reply {
    let name = args.str(0)?.to_string();
    FIXTURE.with(|f| {
        let mut f = f.borrow_mut();
        let monitor = monitor_state().query().name(&name).run();
        if f.previous.valid()
            && !f.peer_previous.valid()
            && monitor.valid()
            && monitor.enabled.get()
            && monitor != f.monitor.lock()
            && monitor.active_workspace.get().valid()
        {
            f.peer_previous = monitor.active_workspace.get();
            f.peer_workspace = create_numbered(9910, &monitor);
            if f.peer_workspace.valid() && f.peer_workspace.monitor.get().lock() == monitor {
                monitor.change_workspace(f.peer_workspace.clone(), false, false, false);
                return Ok(());
            }
        }
        Err("Could not prepare the peer output workspace".to_string())
    })?;
    ok()
}

/// `workspace_swipe_remove_origin_output`: removes the fixture's monitor
/// through the `output remove` request; only an output whose name ends in
/// `-SWIPE-A` is removed.
pub fn remove_origin_output(_args: &Args) -> Reply {
    let monitor = FIXTURE.with(|f| f.borrow().monitor.lock());
    if monitor.valid() && monitor.name.get().ends_with(ORIGIN_OUTPUT_SUFFIX) {
        let reply = sock()
            .pin()
            .invoke(&format!("output remove {}", monitor.name.get()));
        if reply == "ok" {
            return ok();
        }
    }
    Err("Could not remove the fixture output".to_string())
}

/// `workspace_swipe_adapter_probe <stale>`: a touchpad workspace swipe
/// adapter that was refused (another owner holds the unified swipe) or whose
/// session went stale never updates, ends or cancels the other owner's
/// session, not even when it is destroyed.
pub fn adapter_probe(args: &Args) -> Reply {
    let stale = args.bool(0)?;
    let previous = FIXTURE.with(|f| f.borrow().previous.valid());
    let monitor = focus_state().monitor();
    let swipe = unified_workspace_swipe();
    if !previous || !monitor.valid() || swipe.pin().is_gesture_in_progress() {
        return Err("Adapter probe requires an idle fixture".to_string());
    }

    let result = (|| {
        let adapter = make_unique(WorkspaceSwipeGesture::new());
        let update = PointerSwipeUpdateEvent {
            time_ms: now_ms(),
            fingers: 9,
            delta: Vector2D::new(180.0, 0.0),
        };
        let begin = TrackpadGestureBegin {
            swipe: Some(&update),
            direction: TrackpadGestureDirection::Horizontal,
            ..Default::default()
        };
        if stale {
            adapter.begin(&begin);
            if swipe.pin().session_id() == 0 {
                return Err("Adapter did not start its original session".to_string());
            }
            swipe.pin().cancel();
        }
        if !swipe.pin().begin(monitor.clone()) {
            return Err("Could not start the independent session".to_string());
        }
        swipe.pin().update(-90.0);
        let session = swipe.pin().session_id();
        let offset = monitor.active_workspace.get().render_offset.pin().goal();
        if !stale {
            // Refused: another owner already has the unified swipe.
            adapter.begin(&begin);
        }
        adapter.update(&TrackpadGestureUpdate {
            swipe: Some(&update),
            direction: TrackpadGestureDirection::Horizontal,
            ..Default::default()
        });
        if swipe.pin().session_id() != session
            || monitor.active_workspace.get().render_offset.pin().goal() != offset
        {
            return Err("Rejected/stale adapter updated another owner's session".to_string());
        }
        adapter.end(&TrackpadGestureEnd::default());
        if swipe.pin().session_id() != session {
            return Err("Rejected/stale adapter ended another owner's session".to_string());
        }
        drop(adapter);
        if swipe.pin().session_id() != session {
            return Err(
                "Rejected/stale adapter destructor cancelled another owner's session".to_string(),
            );
        }
        ok()
    })();
    swipe.pin().cancel();
    result
}

/// `workspace_swipe_reentrant_end_probe <direction -1|1> <redirect>`: when
/// the swipe's end activates the neighbour and a workspace-active listener
/// cancels and starts a new session (optionally on another workspace), the
/// outer end neither replaces nor cancels that session, nor overwrites its
/// preview offsets, holds or alpha.
pub fn reentrant_end_probe(args: &Args) -> Reply {
    let direction: i64 = args.num(0)?;
    let redirect = args.bool(1)?;
    if direction != -1 && direction != 1 {
        return Err("Expected swipe direction -1 or 1".to_string());
    }
    let (previous, monitor, workspaces) = FIXTURE.with(|f| {
        let f = f.borrow();
        (f.previous.valid(), f.monitor.lock(), f.workspaces.clone())
    });
    let swipe = unified_workspace_swipe();
    if !previous
        || !monitor.valid()
        || monitor.active_workspace.get() != workspaces[1]
        || swipe.pin().is_gesture_in_progress()
    {
        return Err("Reentrant end probe requires an idle origin fixture".to_string());
    }
    if !swipe.pin().begin(monitor.clone()) {
        return Err("Could not start the original session".to_string());
    }

    let original_session = swipe.pin().session_id();
    let destination = workspaces[if direction < 0 { 0 } else { 2 }].clone();
    let replacement = if redirect {
        workspaces[1].clone()
    } else {
        destination.clone()
    };
    let neighbor = if redirect {
        destination.clone()
    } else {
        workspaces[1].clone()
    };

    #[derive(Default)]
    struct Seen {
        called: Cell<bool>,
        session: Cell<u64>,
        replacement_offset: Cell<Vector2D>,
        neighbor_offset: Cell<Vector2D>,
    }
    let seen = Rc::new(Seen::default());
    let listener = {
        let seen = seen.clone();
        let destination = destination.clone();
        let replacement = replacement.clone();
        let neighbor = neighbor.clone();
        let monitor = monitor.clone();
        bus()
            .events
            .workspace
            .active
            .listen(move |workspace: &WorkspaceSp| {
                if seen.called.get() || *workspace != destination {
                    return;
                }
                seen.called.set(true);
                let swipe = unified_workspace_swipe();
                swipe.pin().cancel();
                if redirect {
                    monitor.change_workspace(replacement.clone(), false, false, false);
                }
                if !swipe.pin().begin(monitor.clone()) {
                    return;
                }
                let step = if redirect { direction } else { -direction };
                swipe.pin().update((step * 90) as f64);
                seen.session.set(swipe.pin().session_id());
                seen.replacement_offset
                    .set(replacement.render_offset.pin().goal());
                seen.neighbor_offset
                    .set(neighbor.render_offset.pin().goal());
            })
    };

    let forever = config_int("gestures:workspace_swipe_forever") != 0;
    swipe
        .pin()
        .update((direction * if forever { 300 } else { 180 }) as f64);
    if !forever {
        swipe.pin().end();
    }
    drop(listener);

    if !seen.called.get() || seen.session.get() == 0 || seen.session.get() == original_session {
        return Err("Activation callback did not establish a replacement session".to_string());
    }
    if swipe.pin().session_id() != seen.session.get() {
        return Err("Outer end replaced or cancelled the reentrant session".to_string());
    }
    let r = replacement.render_offset.pin();
    let n = neighbor.render_offset.pin();
    if r.value() != seen.replacement_offset.get()
        || r.goal() != seen.replacement_offset.get()
        || n.value() != seen.neighbor_offset.get()
        || n.goal() != seen.neighbor_offset.get()
    {
        return Err("Outer end overwrote replacement preview offsets".to_string());
    }
    let na = neighbor.alpha.pin();
    if !replacement.force_rendering.get()
        || !neighbor.force_rendering.get()
        || na.value() != 1.0
        || na.goal() != 1.0
    {
        return Err("Outer end released replacement preview holds or alpha".to_string());
    }
    ok()
}

/// `workspace_swipe_touch_setup`: two synthetic touch devices bound to the
/// fixture monitor, and a counter of the seat's touch focus changes.
pub fn touch_setup(_args: &Args) -> Reply {
    FIXTURE.with(|f| {
        let mut f = f.borrow_mut();
        let monitor = f.monitor.lock();
        let input = G_INPUT_MANAGER.pin();
        let busy = {
            let data = input.touch_data.borrow();
            !data.consumed_touches.is_empty() || data.workspace_swipe.is_some()
        };
        if !f.previous.valid() || !monitor.valid() || f.touches[0].valid() || busy {
            return Err(
                "Touch setup requires an idle fixture and no outstanding gesture contacts"
                    .to_string(),
            );
        }
        f.touch_focus_events.set(0);
        let counter = f.touch_focus_events.clone();
        f.touch_focus_listener = G_SEAT_MANAGER
            .pin()
            .events
            .touch_focus_change
            .listen(move |_| counter.set(counter.get() + 1));
        for i in 0..f.touches.len() {
            let touch =
                TestTouch::create(&format!("acceptance-swipe-touch-{i}"), &monitor.name.get());
            pointer_manager::mgr().pin().attach_touch(touch.clone());
            f.touches[i] = touch;
        }
        Ok(())
    })?;
    ok()
}

/// `workspace_swipe_touch <down|motion|up|cancel> <device> <id> [x]`: a
/// synthetic touch event at (x, 0.5) in output-relative coordinates (x is
/// 0.5 by default).
pub fn touch(args: &Args) -> Reply {
    let action = args.str(0)?.to_string();
    let device: i64 = args.num(1)?;
    let id: i64 = args.num(2)?;
    let x: f64 = args.num_or(3, 0.5)?;
    let touch = FIXTURE.with(|f| {
        let f = f.borrow();
        if device < 0
            || device as usize >= f.touches.len()
            || f.touches[device as usize].is_null()
            || id < 0
            || id > i32::MAX as i64
            || !x.is_finite()
        {
            return Err("Invalid synthetic touch event".to_string());
        }
        Ok(f.touches[device as usize].clone())
    })?;
    let device = device as usize;
    let contact = id as i32;
    let events = &touch.touch_base().touch_events;
    let swipe = unified_workspace_swipe();
    let session_before = {
        let swipe = swipe.pin();
        swipe.is_gesture_in_progress().then(|| swipe.session_id())
    };
    match action.as_str() {
        "down" => {
            FIXTURE.with(|f| f.borrow_mut().contacts[device].push(contact));
            events.down.emit(TouchDownEvent {
                time_ms: now_ms(),
                touch_id: contact,
                pos: Vector2D::new(x, 0.5),
                device: touch.clone(),
            });
        }
        "motion" => events.motion.emit(TouchMotionEvent {
            time_ms: now_ms(),
            touch_id: contact,
            pos: Vector2D::new(x, 0.5),
        }),
        "up" => {
            events.up.emit(TouchUpEvent {
                time_ms: now_ms(),
                touch_id: contact,
            });
            FIXTURE.with(|f| f.borrow_mut().contacts[device].retain(|c| *c != contact));
        }
        "cancel" => {
            let consumed = G_INPUT_MANAGER
                .pin()
                .touch_data
                .borrow()
                .consumed_touches
                .iter()
                .any(|c| c.device.lock() == touch && c.id == contact);
            events.cancel.emit(TouchCancelEvent {
                time_ms: now_ms(),
                touch_id: contact,
            });
            // Only the gesture's contacts end with the cancel; a client's
            // contact stays in the teardown list until its up.
            if consumed {
                FIXTURE.with(|f| f.borrow_mut().contacts[device].retain(|c| *c != contact));
            }
        }
        _ => return Err("Unknown synthetic touch action".to_string()),
    }
    // A down or motion that started a session (none was running, or a
    // different one was) makes this contact the session's owner.
    if matches!(action.as_str(), "down" | "motion") {
        let swipe = swipe.pin();
        if swipe.is_gesture_in_progress() {
            let session = swipe.session_id();
            if session != 0 && session_before != Some(session) {
                FIXTURE.with(|f| f.borrow_mut().touch_owner = Some((device, contact, session)));
            }
        }
    }
    ok()
}

/// `workspace_swipe_invalid_end`: ends a live preview while
/// `gestures:workspace_swipe_use_r` is set and `r+1` is not a valid target.
pub fn invalid_end(_args: &Args) -> Reply {
    let swiping = FIXTURE.with(|f| f.borrow().swiping);
    let swipe = unified_workspace_swipe();
    if !swiping
        || !swipe.pin().is_gesture_in_progress()
        || config_int("gestures:workspace_swipe_use_r") == 0
        || resolver()
            .get_workspace_target_from_string("r+1", None)
            .valid()
    {
        return Err(
            "Invalid-end probe requires a live preview and an invalid real r+1 target".to_string(),
        );
    }
    swipe.pin().end();
    ok()
}

/// `workspace_swipe_touch_snapshot <device> <id>`: whether the contact is
/// consumed by a gesture, owns the touch workspace swipe, whether a client
/// has the touch focus and how often the touch focus changed. One
/// `key=value` per line.
pub fn touch_snapshot(args: &Args) -> Reply {
    let device: i64 = args.num(0)?;
    let id: i64 = args.num(1)?;
    let (touch, focus_events) = FIXTURE.with(|f| {
        let f = f.borrow();
        if device < 0 || device as usize >= f.touches.len() || f.touches[device as usize].is_null()
        {
            return Err("No such synthetic touch device".to_string());
        }
        Ok((
            f.touches[device as usize].clone(),
            f.touch_focus_events.get(),
        ))
    })?;
    let input = G_INPUT_MANAGER.pin();
    let data = input.touch_data.borrow();
    let consumed = data
        .consumed_touches
        .iter()
        .any(|c| c.device.lock() == touch && i64::from(c.id) == id);
    // The contact owns the swipe while the session it started still runs
    // (the input manager's own record covers a swipe it routed itself).
    let owner = data
        .workspace_swipe
        .as_ref()
        .is_some_and(|s| s.device.lock() == touch && i64::from(s.id) == id)
        || FIXTURE.with(|f| {
            let swipe = unified_workspace_swipe().pin();
            f.borrow().touch_owner.is_some_and(|(d, c, session)| {
                d as i64 == device
                    && i64::from(c) == id
                    && swipe.is_gesture_in_progress()
                    && swipe.session_id() == session
            })
        });
    let client_focus = !G_SEAT_MANAGER.pin().state.borrow().touch_focus.expired();
    Ok(format!(
        "consumed={consumed}\nowner={owner}\nclient_focus={client_focus}\nfocus_events={focus_events}"
    ))
}

/// `workspace_snapshot <selector>`: the swipe state of a workspace after a
/// tick: whether it exists, whether a swipe is in progress and its session
/// id, then alpha and offset (values and goals), the rendering hold, whether
/// it is visible and active, its monitor and its address. One `key=value`
/// per line.
pub fn snapshot(args: &Args) -> Reply {
    let selector = args.str(0)?;
    // With animations disabled a tick settles pending focus and end
    // transitions synchronously.
    tick();
    let workspace = state().find(&resolver().get_workspace_target_from_string(selector, None));
    let swipe = unified_workspace_swipe();
    let mut lines = vec![
        format!("exists={}", workspace.valid()),
        format!("swiping={}", swipe.pin().is_gesture_in_progress()),
        format!("session_id={}", swipe.pin().session_id()),
    ];
    if workspace.valid() {
        let alpha = workspace.alpha.pin();
        let offset = workspace.render_offset.pin();
        let monitor = workspace.monitor.get().lock();
        lines.push(format!("alpha={}", alpha.value()));
        lines.push(format!("alpha_goal={}", alpha.goal()));
        lines.push(format!("offset_x={}", offset.value().x));
        lines.push(format!("offset_y={}", offset.value().y));
        lines.push(format!("offset_goal_x={}", offset.goal().x));
        lines.push(format!("offset_goal_y={}", offset.goal().y));
        lines.push(format!("forced={}", workspace.force_rendering.get()));
        lines.push(format!("mapped={}", workspace.visible()));
        lines.push(format!(
            "active={}",
            monitor.valid() && monitor.active_workspace.get() == workspace
        ));
        lines.push(format!(
            "monitor={}",
            if monitor.valid() {
                monitor.name.get()
            } else {
                String::new()
            }
        ));
        lines.push(format!("address={}", workspace.addressable_name()));
    }
    Ok(lines.join("\n"))
}
