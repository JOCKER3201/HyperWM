// HyperWM test (fleet Desktop, unit embed-desktop): the
// desktop model as the embedded shell sees it. Snapshots and events of
// windows, workspaces, monitors and layers, focus and its history, the
// host's outputs, display power and the shell's reserved areas, idle
// timeouts and inhibitors, the selections, the keyboard, the session lock
// through the session lock manager, and tablet mode.
//
// Expected values come from the embedding contract's documentation
// (crates/embed), docs/DESKTOP.md sections 4.9, 4.10 and 4.12, the
// sources of the idle-notify protocol (timeouts), the idle inhibitors, the
// seat manager (selections) and the workspaces,
// and the fixture's own values, never from running the code
// under test.

mod desktop_state_support;
mod embed_desktop_support;
mod embed_support;
mod surface_support;

use std::cell::RefCell;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::Duration;

use embed_desktop_support::Desk;
use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hyperwm_compositor::desktop::reserved::reserved_area::ReservedDynamicType;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::embed::host::{output_style, shell_overlay_open};
use hyperwm_compositor::embed::idle;
use hyperwm_compositor::embed::model::SYNTHETIC_WORKSPACE_ID_BASE;
use hyperwm_compositor::embed::registration::{restart_after_panic, start_shell, stop_shell};
use hyperwm_compositor::embed::snapshot::snapshot;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_embed::clipboard::{SelectionKind, SelectionOwner, SelectionSource};
use hyperwm_embed::geometry::{Edges, Point, Rect, Size};
use hyperwm_embed::idle::{IdleTimeoutOptions, IdleTimeoutState, InhibitorKind};
use hyperwm_embed::lock::{LockOwner, LockState};
use hyperwm_embed::overview::OutputStyle;
use hyperwm_embed::{Event, HostError, IdleTimeoutId, OutputId, WindowId, WorkspaceId};
use hyperwm_utils::math::{CBox, Vector2D};

/// Starts a test shell logging into a new log.
fn shell() -> SharedLog {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    log
}

/// The events the newest shell received since `from`.
fn events_since(log: &SharedLog, from: usize) -> Vec<Event> {
    log.borrow()
        .events
        .iter()
        .skip(from)
        .map(|(_, e)| e.clone())
        .collect()
}

/// The number of events the shells received so far.
fn event_count(log: &SharedLog) -> usize {
    log.borrow().events.len()
}

#[test]
fn the_snapshot_lists_the_desktop() {
    let desk = Desk::new();
    let left = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = desk.monitor("DP-2", Vector2D::new(1920.0, 0.0));
    let one = desk.workspace(1, &left);
    let two = desk.workspace(2, &right);
    desk.show(&right, &two);
    desk.show(&left, &one);
    let code = state().create_named("code".to_string(), left.clone(), String::new(), true);
    let term = state().create_special("term".to_string(), left.clone(), true);

    let a = desk.window("app.a", "Alpha", CBox::new(10.0, 20.0, 800.0, 600.0));
    let b = desk.window("app.b", "Beta", CBox::new(900.0, 20.0, 640.0, 480.0));
    // The layout placed both windows when b mapped; the geometry the shell
    // gets is the goal of the window's position and size (the `at`
    // and `size` of the window listing), here set by hand.
    a.geometric
        .position_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(10.0, 20.0));
    a.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(800.0, 600.0));

    let log = shell();
    let snap = log.borrow().snapshot_of(0);

    // Outputs, with their output's data.
    assert_eq!(snap.outputs.len(), 2);
    let (left_id, right_id) = (Desk::output_id(&left), Desk::output_id(&right));
    assert_ne!(left_id, right_id);
    let dp1 = snap
        .outputs
        .iter()
        .find(|o| o.name == "DP-1")
        .expect("DP-1");
    assert_eq!(dp1.id, left_id);
    assert_eq!(dp1.make, "Test Make");
    assert_eq!(dp1.model, "Test Model");
    assert_eq!(dp1.serial, "SERIAL-DP-1");
    assert_eq!(dp1.description, "Test Make Test Model SERIAL-DP-1");
    assert_eq!(dp1.physical_size_mm, (600, 340));
    assert!(dp1.enabled);
    assert!(dp1.power_on);
    let mode = dp1.mode.expect("an enabled output has a mode");
    assert_eq!(
        (mode.width, mode.height, mode.refresh_mhz),
        (1920, 1080, 60000)
    );
    assert_eq!(dp1.modes.len(), 1);
    assert!(dp1.modes[0].preferred);
    assert_eq!(dp1.position, Point { x: 0.0, y: 0.0 });
    assert_eq!(
        dp1.logical_size,
        Size {
            width: 1920.0,
            height: 1080.0
        }
    );
    assert_eq!(dp1.scale, 1.0);
    assert_eq!(dp1.active_workspace, Some(WorkspaceId(1)));
    assert_eq!(dp1.active_special_workspace, None);
    assert!(dp1.focused);
    let dp2 = snap
        .outputs
        .iter()
        .find(|o| o.name == "DP-2")
        .expect("DP-2");
    assert_eq!(dp2.position, Point { x: 1920.0, y: 0.0 });
    assert_eq!(dp2.active_workspace, Some(WorkspaceId(2)));
    assert!(!dp2.focused);

    // Workspaces: numbered ones by their number, named and special ones by
    // negative ids of their own (they have no numbered id).
    let ws = |name: &str| snap.workspaces.iter().find(|w| w.name == name).cloned();
    let ws1 = ws("1").expect("workspace 1");
    assert_eq!(ws1.id, WorkspaceId(1));
    assert_eq!(ws1.output, Some(left_id));
    assert!(ws1.visible);
    assert!(!ws1.special);
    assert_eq!(ws1.windows, 2);
    assert_eq!(ws("2").expect("workspace 2").output, Some(right_id));
    let named = ws("code").expect("the named workspace");
    let special = ws("special:term").expect("the special workspace");
    assert!(special.special);
    assert!(named.id.0 <= SYNTHETIC_WORKSPACE_ID_BASE);
    assert!(special.id.0 <= SYNTHETIC_WORKSPACE_ID_BASE);
    assert_ne!(named.id, special.id);
    // The same ids every time they are asked for.
    let host = log.borrow().host();
    let again = host.workspaces();
    assert_eq!(
        again.iter().find(|w| w.name == "code").unwrap().id,
        named.id
    );
    assert_eq!(
        again.iter().find(|w| w.name == "special:term").unwrap().id,
        special.id
    );

    // Windows in stacking order, with the focus history.
    assert_eq!(snap.windows.len(), 2);
    let wa = &snap.windows[0];
    let wb = &snap.windows[1];
    assert_eq!(wa.id, WindowId(a.addr() as u64));
    assert_eq!(wa.app_id, "app.a");
    assert_eq!(wa.title, "Alpha");
    assert_eq!(wa.initial_title, "Alpha");
    assert_eq!(wa.workspace, WorkspaceId(1));
    assert_eq!(wa.output, Some(left_id));
    assert!(wa.mapped);
    assert_eq!(
        wa.geometry,
        Rect {
            x: 10.0,
            y: 20.0,
            width: 800.0,
            height: 600.0
        }
    );
    assert_eq!(wb.id, WindowId(b.addr() as u64));
    // The last mapped window has the focus.
    assert_eq!(snap.focus.window, Some(WindowId(b.addr() as u64)));
    assert_eq!(snap.focus.output, Some(left_id));
    assert_eq!(snap.focus.workspace, Some(WorkspaceId(1)));
    assert_eq!(snap.focus.element, None);
    assert_eq!(
        snap.focus.history,
        vec![WindowId(b.addr() as u64), WindowId(a.addr() as u64)]
    );
    assert_eq!(wb.focus_history_index, Some(0));
    assert_eq!(wa.focus_history_index, Some(1));

    // The host answers the same.
    assert_eq!(host.windows(), snap.windows);
    assert_eq!(host.window(WindowId(a.addr() as u64)), Some(wa.clone()));
    assert_eq!(host.window(WindowId(1)), None);
    assert_eq!(host.outputs(), snap.outputs);
    assert_eq!(
        host.output(right_id).map(|o| o.name),
        Some("DP-2".to_string())
    );
    assert_eq!(host.output(OutputId(70)), None);
    drop((code, term));
    drop(desk);
}

#[test]
fn window_events_reach_the_shell() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell();

    let w = desk.window("app.term", "Shell", CBox::new(0.0, 0.0, 100.0, 100.0));
    let id = WindowId(w.addr() as u64);
    let opened = events_since(&log, 0)
        .into_iter()
        .find_map(|e| match e {
            Event::WindowOpened(info) => Some(info),
            _ => None,
        })
        .expect("window.open is forwarded as WindowOpened");
    assert_eq!(opened.id, id);
    assert_eq!(opened.app_id, "app.term");
    assert_eq!(opened.workspace, WorkspaceId(1));

    let from = event_count(&log);
    w.metadata().update_title("Renamed");
    bus().events.window.title.emit(w.clone());
    bus().events.window.urgent.emit(w.clone());
    let changed: Vec<_> = events_since(&log, from)
        .into_iter()
        .filter_map(|e| match e {
            Event::WindowChanged(info) => Some(info),
            _ => None,
        })
        .collect();
    assert_eq!(changed.len(), 2);
    assert!(changed.iter().all(|i| i.id == id && i.title == "Renamed"));

    // A minimize request (wlr-foreign-toplevel's set_minimized) is the
    // window's minimized state until it is undone.
    let log_ref = log.clone();
    let minimized_of = |from: usize| -> Vec<bool> {
        events_since(&log_ref, from)
            .into_iter()
            .filter_map(|e| match e {
                Event::WindowChanged(info) if info.id == id => Some(info.minimized),
                _ => None,
            })
            .collect()
    };
    let from = event_count(&log);
    bus().events.window.minimize.emit((w.clone(), true));
    assert_eq!(minimized_of(from), vec![true]);
    assert!(
        log.borrow()
            .host()
            .window(id)
            .expect("the window")
            .minimized
    );
    let from = event_count(&log);
    bus().events.window.minimize.emit((w.clone(), false));
    assert_eq!(minimized_of(from), vec![false]);
    bus().events.window.minimize.emit((w.clone(), true));

    let from = event_count(&log);
    bus().events.window.close.emit(w.clone());
    assert!(events_since(&log, from).contains(&Event::WindowClosed(id)));
    // Closing forgets the request.
    assert!(
        !log.borrow()
            .host()
            .window(id)
            .expect("the window")
            .minimized
    );
    drop(desk);
}

// A window going to the background and back is a `WindowChanged` with the
// new `background` flag (contract 1.5), which the dock reads.
#[test]
fn a_window_going_to_the_background_and_back_reaches_the_shell() {
    use hyperwm_compositor::home::background;

    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell();
    let w = desk.window("app.term", "Shell", CBox::new(0.0, 0.0, 100.0, 100.0));
    let id = WindowId(w.addr() as u64);
    let background_of = |from: usize| -> Vec<bool> {
        events_since(&log, from)
            .into_iter()
            .filter_map(|e| match e {
                Event::WindowChanged(info) if info.id == id => Some(info.background),
                _ => None,
            })
            .collect()
    };

    background::set_background_enabled(true);
    let from = event_count(&log);
    assert!(background::send_to_background(&w));
    // At least one event says so (the suspended state can bring a second).
    let seen = background_of(from);
    assert!(!seen.is_empty() && seen.iter().all(|b| *b), "{seen:?}");
    assert!(
        log.borrow()
            .host()
            .window(id)
            .expect("the window")
            .background
    );

    let from = event_count(&log);
    background::leave_background(&w, false);
    let seen = background_of(from);
    assert!(!seen.is_empty() && seen.iter().all(|b| !*b), "{seen:?}");
    assert!(
        !log.borrow()
            .host()
            .window(id)
            .expect("the window")
            .background
    );

    background::reset();
    hyperwm_compositor::home::hidden_state::clear();
    drop(desk);
}

#[test]
fn workspace_events_reach_the_shell() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let one = desk.workspace(1, &m);
    desk.show(&m, &one);
    let log = shell();

    // created_late, once the workspace is ready.
    let three = desk.workspace(3, &m);
    three.ready();
    let created = events_since(&log, 0)
        .into_iter()
        .find_map(|e| match e {
            Event::WorkspaceCreated(info) if info.id == WorkspaceId(3) => Some(info),
            _ => None,
        })
        .expect("WorkspaceCreated");
    assert_eq!(created.name, "3");
    assert_eq!(created.output, Some(Desk::output_id(&m)));

    let from = event_count(&log);
    three.rename("work");
    let renamed = events_since(&log, from)
        .into_iter()
        .find_map(|e| match e {
            Event::WorkspaceChanged(info) => Some(info),
            _ => None,
        })
        .expect("WorkspaceChanged after a rename");
    assert_eq!(
        (renamed.id, renamed.name.as_str()),
        (WorkspaceId(3), "work")
    );

    let from = event_count(&log);
    m.active_workspace.set(three.clone());
    bus().events.workspace.active.emit(three.clone());
    let events = events_since(&log, from);
    assert_eq!(
        events[0],
        Event::WorkspaceActivated {
            output: Desk::output_id(&m),
            workspace: WorkspaceId(3)
        }
    );
    // The output's active workspace changed with it.
    assert!(
        matches!(&events[1], Event::OutputChanged(o) if o.active_workspace == Some(WorkspaceId(3)))
    );

    let special = state().create_special("scratch".to_string(), m.clone(), true);
    let special_id = log
        .borrow()
        .host()
        .workspaces()
        .iter()
        .find(|w| w.special)
        .unwrap()
        .id;
    let from = event_count(&log);
    bus()
        .events
        .workspace
        .special_active
        .emit((special.clone(), m.clone()));
    bus()
        .events
        .workspace
        .special_active
        .emit((Default::default(), m.clone()));
    let events = events_since(&log, from);
    assert!(events.contains(&Event::SpecialWorkspaceActivated {
        output: Desk::output_id(&m),
        workspace: Some(special_id)
    }));
    assert!(events.contains(&Event::SpecialWorkspaceActivated {
        output: Desk::output_id(&m),
        workspace: None
    }));

    // A removed special workspace is reported with the id it had.
    let from = event_count(&log);
    drop(special);
    state().clear();
    let removed: Vec<_> = events_since(&log, from)
        .into_iter()
        .filter_map(|e| match e {
            Event::WorkspaceRemoved(id) => Some(id),
            _ => None,
        })
        .collect();
    assert!(removed.contains(&special_id));
    drop((one, three));
    drop(desk);
}

#[test]
fn output_events_power_and_reserved_areas() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let log = shell();
    let host = log.borrow().host();

    let id = Desk::output_id(&m);
    let other = desk.monitor("HDMI-A-1", Vector2D::new(1920.0, 0.0));
    let other_id = Desk::output_id(&other);
    assert!(
        events_since(&log, 0).iter().any(
            |e| matches!(e, Event::OutputAdded(o) if o.id == other_id && o.name == "HDMI-A-1")
        )
    );

    // A mode change reports the new mode; nothing changed, nothing reported.
    let from = event_count(&log);
    m.refresh_rate.set(120.0);
    m.events.mode_changed.emit(());
    assert!(matches!(
        &events_since(&log, from)[..],
        [Event::OutputChanged(o)] if o.id == id && o.mode.is_some_and(|mode| mode.refresh_mhz == 120_000)
    ));
    let from = event_count(&log);
    m.events.mode_changed.emit(());
    assert!(events_since(&log, from).is_empty());

    // Display power: the dpms dispatcher's `set_dpms`.
    let from = event_count(&log);
    assert_eq!(host.set_output_power(id, false), Ok(()));
    assert!(!m.dpms_status.get());
    assert!(!host.output(id).unwrap().power_on);
    // No change, no event.
    assert_eq!(host.set_output_power(id, false), Ok(()));
    assert_eq!(events_since(&log, from).len(), 1);
    assert_eq!(
        host.set_output_power(OutputId(90), true),
        Err(HostError::NoSuchOutput(OutputId(90)))
    );

    // The shell's reserved area: the kind "shell", added to the layer
    // surfaces' exclusive zones.
    let edges = Edges {
        top: 40,
        right: 0,
        bottom: 64,
        left: 8,
    };
    let from = event_count(&log);
    assert_eq!(host.set_reserved_area(id, edges), Ok(()));
    assert_eq!(host.output(id).unwrap().shell_reserved, edges);
    assert_eq!(host.output(id).unwrap().layer_reserved, Edges::default());
    let (tl, br) = m
        .reserved_area
        .borrow()
        .dynamic_type(ReservedDynamicType::Shell);
    assert_eq!(
        (tl, br),
        (Vector2D::new(8.0, 40.0), Vector2D::new(0.0, 64.0))
    );
    assert_eq!(m.reserved_area.borrow().top(), 40.0);
    assert_eq!(m.reserved_area.borrow().bottom(), 64.0);
    assert!(
        events_since(&log, from)
            .iter()
            .any(|e| matches!(e, Event::OutputChanged(o) if o.shell_reserved == edges))
    );
    assert!(matches!(
        host.set_reserved_area(id, Edges { top: -1, ..edges }),
        Err(HostError::InvalidArgument(_))
    ));
    assert_eq!(
        host.set_reserved_area(OutputId(50), edges),
        Err(HostError::NoSuchOutput(OutputId(50)))
    );

    // Removing a monitor reports it.
    let from = event_count(&log);
    bus().events.monitor.removed.emit(other.clone());
    assert!(events_since(&log, from).contains(&Event::OutputRemoved(other_id)));

    // A restarted shell's reserved areas are gone (they go with the shell).
    restart_after_panic();
    assert_eq!(
        m.reserved_area
            .borrow()
            .dynamic_type(ReservedDynamicType::Shell),
        (Vector2D::default(), Vector2D::default())
    );
    assert_eq!(
        log.borrow().snapshot_of(1).outputs[0].shell_reserved,
        Edges::default()
    );
    drop(desk);
}

#[test]
fn the_overviews_style_and_the_shells_overlays_go_with_the_shell() {
    // Contract 1.3 (crates/embed, overview; docs/OVERVIEW.md).
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let log = shell();
    let host = log.borrow().host();
    let id = Desk::output_id(&m);

    // Without a style the overview uses HyperWM's own.
    assert_eq!(output_style(id), OutputStyle::default());
    assert!(!shell_overlay_open(id));
    let style = OutputStyle::new(1.5, 24.0, true);
    assert_eq!(host.set_output_style(id, Some(style)), Ok(()));
    assert_eq!(output_style(id), style);
    // Values that cannot be a density or a radius are refused and change
    // nothing.
    for bad in [
        OutputStyle::new(0.0, 0.0, false),
        OutputStyle::new(f64::NAN, 0.0, false),
        OutputStyle::new(1.0, -1.0, false),
        OutputStyle::new(1.0, f64::INFINITY, false),
    ] {
        assert!(matches!(
            host.set_output_style(id, Some(bad)),
            Err(HostError::InvalidArgument(_))
        ));
    }
    assert_eq!(output_style(id), style);
    assert_eq!(
        host.set_output_style(OutputId(77), Some(style)),
        Err(HostError::NoSuchOutput(OutputId(77)))
    );
    // None goes back to HyperWM's own.
    assert_eq!(host.set_output_style(id, None), Ok(()));
    assert_eq!(output_style(id), OutputStyle::default());

    // The overlay flag.
    assert_eq!(host.set_shell_overlay(id, true), Ok(()));
    assert!(shell_overlay_open(id));
    assert_eq!(host.set_shell_overlay(id, false), Ok(()));
    assert!(!shell_overlay_open(id));
    assert_eq!(
        host.set_shell_overlay(OutputId(77), true),
        Err(HostError::NoSuchOutput(OutputId(77)))
    );

    // Both were the shell's: a restarted shell starts without them.
    assert_eq!(host.set_output_style(id, Some(style)), Ok(()));
    assert_eq!(host.set_shell_overlay(id, true), Ok(()));
    restart_after_panic();
    assert_eq!(output_style(id), OutputStyle::default());
    assert!(!shell_overlay_open(id));
    drop(desk);
}

#[test]
fn idle_timeouts_follow_activity_and_forceidle() {
    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();

    let id = host
        .add_idle_timeout(IdleTimeoutOptions::new(Duration::from_secs(300)))
        .expect("registered");
    assert_eq!(id, IdleTimeoutId(1));
    // `forceidle 300`: set_timers(300000) fires the timeout.
    idle::set_timers(300_000);
    assert_eq!(
        events_since(&log, 0),
        vec![Event::IdleTimeout(IdleTimeoutState::new(id, true))]
    );
    // Fired once only.
    idle::set_timers(400_000);
    assert_eq!(event_count(&log), 1);
    // Activity resumes it.
    assert_eq!(host.notify_activity(), Ok(()));
    assert_eq!(
        events_since(&log, 1),
        vec![Event::IdleTimeout(IdleTimeoutState::new(id, false))]
    );
    // Less than the timeout elapsed: nothing.
    idle::set_timers(1000);
    assert_eq!(event_count(&log), 2);

    // An inhibitor of the shell holds timeouts that respect inhibitors
    // back on activity, and is reported.
    let inhibitor = host.inhibit_idle("video").expect("inhibited");
    let state = host.idle_state();
    assert!(state.inhibited);
    assert!(state.inhibitors.iter().any(|i| i.id == inhibitor
        && i.active
        && i.kind
            == InhibitorKind::Shell {
                reason: "video".into()
            }));
    assert!(
        events_since(&log, 2)
            .iter()
            .any(|e| matches!(e, Event::IdleChanged(s) if s.inhibited))
    );
    assert!(idle::shell_inhibits_idle());
    assert_eq!(host.uninhibit_idle(inhibitor), Ok(()));
    assert!(!host.idle_state().inhibited);
    assert!(matches!(
        host.uninhibit_idle(inhibitor),
        Err(HostError::InvalidArgument(_))
    ));

    assert_eq!(host.remove_idle_timeout(id), Ok(()));
    assert!(matches!(
        host.remove_idle_timeout(id),
        Err(HostError::InvalidArgument(_))
    ));
    assert!(matches!(
        host.add_idle_timeout(IdleTimeoutOptions::new(Duration::ZERO)),
        Err(HostError::InvalidArgument(_))
    ));
    drop(desk);
}

#[test]
fn a_simulated_pointer_motion_is_no_activity() {
    // The compositor emits `input.mouse.move` for its own refocuses too
    // (simulate_mouse_movement: a window mapped, a lock surface's commit, the
    // session locking); as for ext-idle-notify's clients, only device input
    // (the idle-notify protocol's `on_activity()`) and `Host::notify_activity` resume the
    // shell's timeouts.
    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();
    let id = host
        .add_idle_timeout(IdleTimeoutOptions::new(Duration::from_secs(300)))
        .expect("registered");
    idle::set_timers(300_000);
    assert_eq!(
        events_since(&log, 0),
        vec![Event::IdleTimeout(IdleTimeoutState::new(id, true))]
    );

    let mut motion = (
        Vector2D::new(10.0, 10.0),
        hyperwm_compositor::event::event_bus::CallbackInfo::default(),
    );
    bus().events.input.mouse.move_.emit_ref(&mut motion);
    assert_eq!(event_count(&log), 1);

    assert_eq!(host.notify_activity(), Ok(()));
    assert_eq!(
        events_since(&log, 1),
        vec![Event::IdleTimeout(IdleTimeoutState::new(id, false))]
    );
    stop_shell();
    drop(desk);
}

#[test]
fn an_idle_timeout_fires_from_the_event_loop() {
    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();

    let id = host
        .add_idle_timeout(IdleTimeoutOptions::new(Duration::from_millis(30)))
        .expect("registered");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while event_count(&log) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        // What the event loop's timerfd callback runs.
        hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER
            .pin()
            .on_timer_fire();
    }
    assert_eq!(
        events_since(&log, 0),
        vec![Event::IdleTimeout(IdleTimeoutState::new(id, true))]
    );
    drop(desk);
}

#[test]
fn idle_parts_go_with_the_shell() {
    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();
    host.add_idle_timeout(IdleTimeoutOptions::new(Duration::from_secs(10)))
        .expect("registered");
    host.inhibit_idle("presentation").expect("inhibited");
    assert!(idle::shell_inhibits_idle());

    restart_after_panic();
    assert!(!idle::shell_inhibits_idle());
    // The old timeout is gone: forceidle reaches no shell timeout.
    let from = event_count(&log);
    idle::set_timers(60_000);
    assert_eq!(event_count(&log), from);
    assert!(!log.borrow().snapshot_of(1).idle.inhibited);
    drop(desk);
}

#[test]
fn a_window_rule_inhibitor_is_listed() {
    use hyperwm_compositor::desktop::rule::window_rule::window_rule_applicator::IDLEINHIBIT_ALWAYS;
    use hyperwm_compositor::desktop::types::overridable_var::{OverridableVar, OverridePriority};

    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let w = desk.window("app.video", "Video", CBox::new(0.0, 0.0, 100.0, 100.0));
    w.rule_applicator
        .idle_inhibit_mode_override(OverridableVar::with_priority(
            i32::from(IDLEINHIBIT_ALWAYS),
            OverridePriority::WindowRule,
        ));
    let log = shell();

    let state = log.borrow().host().idle_state();
    let rule = state
        .inhibitors
        .iter()
        .find(|i| matches!(&i.kind, InhibitorKind::Rule { .. }))
        .expect("the idle_inhibit rule is listed");
    assert_eq!(
        rule.kind,
        InhibitorKind::Rule {
            window: WindowId(w.addr() as u64),
            mode: "always".into()
        }
    );
    // is_window_inhibiting: `always` inhibits.
    assert!(rule.active);
    assert!(state.inhibited);
    drop(desk);
}

/// A selection source of the test shell.
struct TextSource {
    text: String,
    cancelled: Rc<RefCell<u32>>,
}

impl SelectionSource for TextSource {
    fn mime_types(&self) -> Vec<String> {
        vec!["text/plain;charset=utf-8".into(), "text/plain".into()]
    }

    fn send(&self, _mime_type: &str, fd: OwnedFd) {
        use std::io::Write;
        let mut file = std::fs::File::from(fd);
        file.write_all(self.text.as_bytes()).expect("written");
    }

    fn cancelled(&self) {
        *self.cancelled.borrow_mut() += 1;
    }
}

/// A desktop with a display for protocol globals: the data device protocol
/// (the seat's clipboard needs it) and ext-session-lock-v1 (a client's
/// lock).
struct DataDesk {
    desk: Desk,
}

impl DataDesk {
    fn new() -> DataDesk {
        use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
        use hyperwm_compositor::protocols::lock_notify::{LockNotifyProtocol, PROTO_LOCK_NOTIFY};
        use hyperwm_compositor::protocols::session_lock::{
            PROTO_SESSION_LOCK, SessionLockProtocol,
        };
        use hyperwm_utils::memory::make_unique_cyclic;
        let desk = Desk::new();
        PROTO_DATA.set(make_unique_cyclic(|this| {
            WlDataDeviceProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                3,
                "WLDataDevice",
            )
        }));
        PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
            SessionLockProtocol::new(
                this,
                &hyperwm_protocols::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
                1,
                "ext_session_lock_manager_v1",
            )
        }));
        PROTO_LOCK_NOTIFY.set(make_unique_cyclic(|this| {
            LockNotifyProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
                1,
                "LockNotify",
            )
        }));
        DataDesk { desk }
    }
}

impl Drop for DataDesk {
    fn drop(&mut self) {
        stop_shell();
        hyperwm_compositor::protocols::lock_notify::PROTO_LOCK_NOTIFY.reset();
        hyperwm_compositor::protocols::session_lock::PROTO_SESSION_LOCK.reset();
        hyperwm_compositor::protocols::core::data_device::PROTO_DATA.reset();
        let _ = &self.desk;
    }
}

#[test]
fn the_shell_owns_and_reads_the_clipboard() {
    let _desk = DataDesk::new();
    let log = shell();
    let host = log.borrow().host();
    assert_eq!(host.selection(SelectionKind::Clipboard), None);

    let cancelled = Rc::new(RefCell::new(0));
    let source = Rc::new(TextSource {
        text: "copied by the shell".into(),
        cancelled: cancelled.clone(),
    });
    assert_eq!(
        host.set_selection(SelectionKind::Clipboard, Some(source)),
        Ok(())
    );
    let info = host
        .selection(SelectionKind::Clipboard)
        .expect("a clipboard");
    assert_eq!(info.owner, SelectionOwner::Shell);
    assert_eq!(
        info.mime_types,
        vec!["text/plain;charset=utf-8".to_string(), "text/plain".into()]
    );
    // set_current_selection emits the seat's set_selection.
    assert!(events_since(&log, 0).contains(&Event::SelectionChanged(SelectionKind::Clipboard)));

    // Reading asks the owner to write the content.
    let (read, write) = rustix::pipe::pipe().expect("pipe");
    assert_eq!(
        host.read_selection(SelectionKind::Clipboard, "text/plain", write),
        Ok(())
    );
    let mut text = String::new();
    std::fs::File::from(read)
        .read_to_string(&mut text)
        .expect("read");
    assert_eq!(text, "copied by the shell");
    let (_read, write) = rustix::pipe::pipe().expect("pipe");
    assert!(
        host.read_selection(SelectionKind::Clipboard, "image/png", write)
            .is_err()
    );

    // Another source replaces it: the old one is cancelled.
    let second = Rc::new(TextSource {
        text: "second".into(),
        cancelled: Rc::new(RefCell::new(0)),
    });
    assert_eq!(
        host.set_selection(SelectionKind::Clipboard, Some(second)),
        Ok(())
    );
    assert_eq!(*cancelled.borrow(), 1);

    // The shell's selection goes with the shell.
    stop_shell();
    let seat = hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER.pin();
    assert!(!seat.selection.borrow().current_selection.valid());
}

#[test]
fn the_keyboard_state_of_the_seat() {
    use hyperwm_compositor::devices::i_keyboard::KeyboardModifiersState;

    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();
    // Before a physical keyboard, the seat's keyboard is the shell's virtual one (round r6).
    assert!(host.keyboard().is_some());

    let dyn_kb = embed_desktop_support::seat_keyboard();
    let kb = dyn_kb.keyboard_base();
    kb.xkb_keymap_v1_string.set("xkb_keymap { test };".into());
    kb.repeat_rate.set(25);
    kb.repeat_delay.set(600);
    kb.modifiers_state.set(KeyboardModifiersState {
        depressed: 1,
        latched: 0,
        locked: 2,
        group: 1,
    });

    let state = host.keyboard().expect("the seat has a keyboard");
    assert_eq!(&*state.keymap.text, "xkb_keymap { test };");
    assert_eq!(state.repeat_rate, 25);
    assert_eq!(state.repeat_delay, 600);
    assert_eq!(
        (
            state.modifiers.depressed,
            state.modifiers.locked,
            state.modifiers.group
        ),
        (1, 2, 1)
    );

    // `keyboard.layout` reports the keyboard.
    bus()
        .events
        .input
        .keyboard
        .layout
        .emit((dyn_kb.clone(), "English (US)".to_string()));
    assert_eq!(events_since(&log, 0), vec![Event::KeyboardChanged(state)]);
    drop(desk);
}

#[test]
fn the_shells_lock_is_the_session_lock_managers_shell_lock() {
    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();

    assert_eq!(host.lock(), Ok(()));
    let locked = LockState::Locked {
        owner: LockOwner::Shell,
        owner_gone: false,
    };
    assert_eq!(host.lock_state(), locked);
    // docs/DESKTOP.md section 4.9: Host::lock calls the shell lock, and the
    // session counts as locked for everyone.
    let slm = G_SESSION_LOCK_MANAGER.pin();
    assert!(slm.is_shell_locked());
    assert!(slm.is_session_locked());
    drop(slm);
    assert_eq!(snapshot().lock, locked);

    assert_eq!(host.unlock(), Ok(()));
    let slm = G_SESSION_LOCK_MANAGER.pin();
    assert!(!slm.is_shell_locked());
    assert!(!slm.is_session_locked());
    drop(slm);
    // One event per change, though the lock manager fires its own events.
    assert_eq!(
        events_since(&log, 0),
        vec![
            Event::LockChanged(locked),
            Event::LockChanged(LockState::Unlocked)
        ]
    );
    let _ = focus_state();
    drop(desk);
}

#[test]
fn the_bell_sound_reaches_the_shell() {
    use hyperwm_compositor::bell::impl_::impl_::IBellImpl;
    use hyperwm_compositor::bell::impl_::shell::ShellImpl;
    use hyperwm_compositor::config::config_value::ConfigData;
    use hyperwm_embed::bell::BellSound;

    // `misc:bell_sound = default`: the sound theme's bell (Event::BellSound,
    // contract 1.2; docs/DESKTOP.md section 4.11).
    let desk = Desk::with_options(&[("misc:bell_sound", ConfigData::String("default".into()))]);
    let log = shell();
    ShellImpl::new().play();
    assert_eq!(
        events_since(&log, 0),
        vec![Event::BellSound(BellSound::Default)]
    );
    // A window's bell (`window.bell`) is forwarded as Event::Bell.
    bus()
        .events
        .window
        .bell
        .emit((Default::default(), Default::default()));
    assert_eq!(events_since(&log, 1), vec![Event::Bell(None)]);
    drop(desk);
}

#[test]
fn a_client_lock_is_reported_and_refuses_the_shells_lock() {
    let _desk = DataDesk::new();
    let log = shell();
    let host = log.borrow().host();

    // A lock held by the session lock protocol without the shell (here the
    // lock of a session started locked, `force_lock`, whose locker client has
    // not come yet): a client's lock whose lock screen is missing.
    G_SESSION_LOCK_MANAGER.pin().force_lock();
    let client_lock = LockState::Locked {
        owner: LockOwner::Client { pid: 0 },
        owner_gone: true,
    };
    assert_eq!(host.lock_state(), client_lock);
    assert_eq!(events_since(&log, 0), vec![Event::LockChanged(client_lock)]);
    // The shell cannot take a client's lock.
    assert!(matches!(host.lock(), Err(HostError::Failed(_))));
    assert!(matches!(host.unlock(), Err(HostError::Failed(_))));

    G_SESSION_LOCK_MANAGER.pin().force_unlock();
    assert_eq!(host.lock_state(), LockState::Unlocked);
    assert_eq!(
        events_since(&log, 1),
        vec![Event::LockChanged(LockState::Unlocked)]
    );
}

#[test]
fn tablet_mode_orientation_and_the_rotation_lock() {
    use hyperwm_compositor::managers::rotation_manager::{
        G_ROTATION_MANAGER, Orientation as SensorOrientation, RotationManager, SensorEvent,
    };
    use hyperwm_compositor::managers::tablet_mode_manager::{
        G_TABLET_MODE_MANAGER, TabletModeManager,
    };
    use hyperwm_embed::tablet::Orientation;
    use hyperwm_utils::memory::make_unique;

    let desk = Desk::new();
    // `desktop:tablet_mode` auto and `desktop:auto_rotate` off (the
    // defaults): no sensor is claimed.
    G_TABLET_MODE_MANAGER.set(make_unique(TabletModeManager::new()));
    G_ROTATION_MANAGER.set(make_unique(RotationManager::new()));
    let log = shell();
    let host = log.borrow().host();
    assert_eq!(host.tablet_mode(), Default::default());

    // docs/DESKTOP.md 4.10: tablet mode is active with "auto" and a tablet
    // mode switch that is on.
    G_TABLET_MODE_MANAGER.pin().set_has_switch(true);
    G_TABLET_MODE_MANAGER.pin().on_switch(true);
    let states: Vec<_> = events_since(&log, 0)
        .into_iter()
        .filter_map(|e| match e {
            Event::TabletModeChanged(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(states.len(), 2);
    assert!(states[0].tablet_mode_switch && !states[0].tablet_mode);
    assert!(states[1].tablet_mode_switch && states[1].tablet_mode);
    assert!(host.tablet_mode().tablet_mode);

    // The rotation lock the shell sets.
    let from = event_count(&log);
    assert_eq!(host.set_rotation_lock(true), Ok(()));
    assert!(host.tablet_mode().rotation_lock);
    assert!(G_ROTATION_MANAGER.pin().state().locked);
    let changes: Vec<_> = events_since(&log, from)
        .into_iter()
        .filter(|e| matches!(e, Event::TabletModeChanged(_)))
        .collect();
    assert_eq!(changes.len(), 1, "one event per change");

    // The accelerometer's orientation (iio-sensor-proxy's `left-up`).
    G_ROTATION_MANAGER
        .pin()
        .on_sensor_event(SensorEvent::Available(SensorOrientation::LeftUp));
    assert_eq!(host.tablet_mode().orientation, Orientation::LeftUp);

    stop_shell();
    G_ROTATION_MANAGER.reset();
    G_TABLET_MODE_MANAGER.reset();
    drop(desk);
}

#[test]
fn the_focused_text_field_and_the_shells_keyboard_writing_into_it() {
    use hyperwm_compositor::protocols::text_input_v3::{PROTO_TEXT_INPUT_V3, TextInputV3Protocol};
    use hyperwm_embed::text_input::{ContentHints, ContentPurpose, Preedit};
    use hyperwm_test_client::client::text_input_unstable_v3::{
        self as ti_v3, CcZwpTextInputManagerV3, CcZwpTextInputV3,
    };
    use hyperwm_test_client::client::wayland::CcWlSeat;
    use hyperwm_utils::memory::make_unique_cyclic;

    let desk = Desk::new();
    PROTO_TEXT_INPUT_V3.set(make_unique_cyclic(|this| {
        TextInputV3Protocol::new(
            this,
            &hyperwm_protocols::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
            1,
            "TextInputV3",
        )
    }));
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell();
    let host = log.borrow().host();

    // A client connected after the text input manager's global exists.
    let editor = desk.env.connect();
    let client = &editor;
    let editor_compositor = editor.compositor();
    let (_editor_surface, server) =
        surface_support::create_surface(&desk.env, &editor, &editor_compositor);
    let seat =
        CcWlSeat::new(client.bind(&hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE, 9));
    let manager =
        CcZwpTextInputManagerV3::new(client.bind(&ti_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE, 1));
    let ti = CcZwpTextInputV3::new(manager.send_get_text_input(&seat).expect("get_text_input"));
    let received: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let r = received.clone();
    ti.set_commit_string(move |_, text| {
        r.borrow_mut()
            .push(format!("commit {}", text.unwrap_or("")))
    });
    let r = received.clone();
    ti.set_preedit_string(move |_, text, begin, end| {
        r.borrow_mut()
            .push(format!("preedit {} {begin} {end}", text.unwrap_or("")))
    });
    let r = received.clone();
    ti.set_delete_surrounding_text(move |_, before, after| {
        r.borrow_mut().push(format!("delete {before} {after}"))
    });
    let r = received.clone();
    ti.set_done(move |_, _| r.borrow_mut().push("done".into()));

    // The editor's window has the keyboard focus (through the seat, which
    // has a keyboard).
    let _keyboard = embed_desktop_support::seat_keyboard();
    let w = desktop_state_support::test_window_on("app.editor", "Editor", None, server.clone());
    desktop_state_support::map(&w);
    w.geometric
        .position_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 200.0));
    w.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(400.0, 300.0));
    // Mapping it focused it.
    assert!(focus_state().surface() == server);
    assert_eq!(host.text_input(), None, "no text field is enabled yet");
    assert!(matches!(
        host.text_input_commit("x"),
        Err(HostError::Failed(_))
    ));

    ti.send_enable();
    ti.send_set_content_type(
        ti_v3::ZwpTextInputV3ContentHint(0x1 | 0x2),
        ti_v3::ZwpTextInputV3ContentPurpose(6),
    );
    ti.send_set_surrounding_text("hello", 5, 5);
    ti.send_commit();
    desk.env.roundtrip(&editor);

    let state = host
        .text_input()
        .expect("the enabled text field of the focused client");
    assert_eq!(state.window, Some(WindowId(w.addr() as u64)));
    assert_eq!(state.purpose, ContentPurpose::Email);
    assert!(state.hints.contains(ContentHints::COMPLETION));
    assert!(state.hints.contains(ContentHints::SPELLCHECK));
    let surrounding = state.surrounding.clone().expect("surrounding text");
    assert_eq!(
        (
            surrounding.text.as_str(),
            surrounding.cursor,
            surrounding.anchor
        ),
        ("hello", 5, 5)
    );
    assert_eq!(state.output, Some(Desk::output_id(&m)));
    assert!(events_since(&log, 0).iter().any(
        |e| matches!(e, Event::TextInputChanged(Some(s)) if s.purpose == ContentPurpose::Email)
    ));

    // The shell writes into the field as an input method would, each step
    // followed by `done`.
    assert_eq!(host.text_input_preedit(Some(Preedit::new("wor"))), Ok(()));
    assert_eq!(host.text_input_commit("world"), Ok(()));
    assert_eq!(host.text_input_delete_surrounding(1, 0), Ok(()));
    assert_eq!(host.text_input_preedit(None), Ok(()));
    desk.env.roundtrip(&editor);
    assert_eq!(
        *received.borrow(),
        vec![
            "preedit wor 3 3".to_string(),
            "done".into(),
            "commit world".into(),
            "done".into(),
            "delete 1 0".into(),
            "done".into(),
            "preedit  -1 -1".into(),
            "done".into(),
        ]
    );

    // The keyboard leaves the client: no text field has the focus.
    let from = event_count(&log);
    focus_state().raw_surface_focus(Default::default(), Default::default());
    assert_eq!(host.text_input(), None);
    assert!(events_since(&log, from).contains(&Event::TextInputChanged(None)));

    stop_shell();
    drop(ti);
    drop(w);
    PROTO_TEXT_INPUT_V3.reset();
    drop(editor);
    drop(desk);
}

/// Without an input-method-v2 client the embedded shell is the text input's
/// input method: a client's text input gets `enter` when the client's window
/// takes the keyboard focus (clients enable a text input only after its
/// `enter`), and once the field is enabled the shell hears of it.
// The shell's virtual keyboard (contract 1.9) is a keyboard device of the
// compositor's own whose keymap holds the typed characters. Its keys skip the
// hotkeys and key bindings as an input method's keyboard does, and a named
// key comes with its modifiers around it. (Delivery from a keyboard device to
// the focused client is the seat's, the same for every keyboard.)
#[test]
fn the_shells_virtual_keyboard_types_through_a_keyboard_device_of_its_own() {
    use hyperwm_compositor::devices::shell_keyboard::SHELL_KEYBOARD_NAME;
    use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
    use hyperwm_embed::keyboard::HeldModifiers;
    use hyperwm_xkb::keymap::xkb_keymap_key_get_syms_by_level;

    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();

    // The first use makes the device and announces it to the input manager.
    assert_eq!(
        host.virtual_keyboard_key("space", HeldModifiers::NONE),
        Ok(())
    );
    let device = G_INPUT_MANAGER
        .pin()
        .keyboards
        .snapshot()
        .into_iter()
        .find(|k| k.hid_base().device_name.get() == SHELL_KEYBOARD_NAME)
        .expect("the shell keyboard is one of the input manager's keyboards");
    assert!(device.is_virtual());
    assert!(device.get_client().is_none());
    assert!(
        G_INPUT_MANAGER
            .pin()
            .should_ignore_virtual_keyboard(device.clone()),
        "its keys skip the hotkeys and key bindings"
    );
    assert!(!device.share_states(), "its modifiers are its own");

    let keys: Rc<RefCell<Vec<(u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
    let k = keys.clone();
    let _keys = device
        .keyboard_base()
        .keyboard_events
        .key
        .listen(move |e| k.borrow_mut().push((e.keycode, e.state.0)));
    let mods: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
    let m = mods.clone();
    let _mods = device
        .keyboard_base()
        .keyboard_events
        .modifiers
        .listen(move |e| m.borrow_mut().push(e.depressed));

    // Characters with a key on the US layout are typed on that PC key (evdev
    // codes; clients such as Chromium take the physical key from them), a
    // shifted one with Shift around it, and a character without a US key on a
    // spare key (F13 on, never evdev 0).
    assert_eq!(host.virtual_keyboard_type("aA!\n\u{17c}"), Ok(()));
    let keymap = device
        .keyboard_base()
        .xkb_keymap
        .get()
        .expect("the device has a keymap");
    let keysym_of = |code: u32, level: u32| -> Vec<u32> {
        xkb_keymap_key_get_syms_by_level(&keymap, code + 8, 0, level).to_vec()
    };
    let typed = keys.borrow().clone();
    assert_eq!(
        typed,
        vec![
            (30, 1),
            (30, 0), // a: KEY_A
            (30, 1),
            (30, 0), // A: KEY_A with Shift
            (2, 1),
            (2, 0), // !: KEY_1 with Shift
            (28, 1),
            (28, 0), // a line break: KEY_ENTER
            (183, 1),
            (183, 0), // zabovedot: the first spare key, F13
        ],
        "{typed:?}"
    );
    assert_eq!(keysym_of(30, 0), vec![0x61], "a");
    assert_eq!(keysym_of(30, 1), vec![0x41], "A");
    assert_eq!(keysym_of(2, 1), vec![0x21], "exclam");
    assert_eq!(keysym_of(28, 0), vec![0xff0d], "Return");
    assert_eq!(keysym_of(183, 0), vec![0x1bf], "zabovedot");
    assert_eq!(
        *mods.borrow(),
        vec![1, 0, 1, 0],
        "Shift around A and around !"
    );
    // Clients get the keymap as its text (`wl_keyboard.keymap`).
    let text = device.keyboard_base().xkb_keymap_v1_string.get();
    assert!(text.contains("xkb_symbols"), "{text}");

    // A named key with Control held: the modifiers come around the key, on
    // the key's PC code (Ctrl+A on KEY_A).
    keys.borrow_mut().clear();
    mods.borrow_mut().clear();
    assert_eq!(
        host.virtual_keyboard_key("a", HeldModifiers::CONTROL),
        Ok(())
    );
    assert_eq!(*keys.borrow(), vec![(30, 1), (30, 0)]);
    assert_eq!(*mods.borrow(), vec![4, 0], "Control, then none");
    keys.borrow_mut().clear();
    assert_eq!(
        host.virtual_keyboard_key("BackSpace", HeldModifiers::NONE),
        Ok(())
    );
    assert_eq!(*keys.borrow(), vec![(14, 1), (14, 0)], "KEY_BACKSPACE");

    // A name that is no keysym is refused, and nothing is typed.
    keys.borrow_mut().clear();
    assert!(matches!(
        host.virtual_keyboard_key("NoSuchKeysym", HeldModifiers::NONE),
        Err(HostError::InvalidArgument(_))
    ));
    assert!(keys.borrow().is_empty());

    hyperwm_compositor::embed::virtual_keyboard::reset();
    drop(desk);
}

// The shell's virtual keyboard is on the seat from the shell's start, so
// that clients hold a keyboard before its first key, also on a machine
// without a physical keyboard; the seat's active keyboard stays as it was.
#[test]
fn the_shells_virtual_keyboard_is_on_the_seat_from_the_start() {
    use hyperwm_compositor::devices::shell_keyboard::SHELL_KEYBOARD_NAME;
    use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;

    let desk = Desk::new();
    let log = shell();
    let host = log.borrow().host();
    assert!(
        G_INPUT_MANAGER
            .pin()
            .keyboards
            .snapshot()
            .iter()
            .any(|k| k.hid_base().device_name.get() == SHELL_KEYBOARD_NAME),
        "made when the shell registered"
    );
    // A client connecting now learns that the seat has a keyboard.
    let client = desk.env.connect();
    let seat = hyperwm_test_client::client::wayland::CcWlSeat::new(
        client.bind(&hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE, 9),
    );
    let caps: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
    let c = caps.clone();
    seat.set_capabilities(move |_, value| c.borrow_mut().push(value.0));
    desk.env.roundtrip(&client);
    let last = caps
        .borrow()
        .last()
        .copied()
        .expect("the seat's capabilities");
    // wl_seat.capability.keyboard.
    assert_ne!(last & 2, 0, "the seat says it has a keyboard: {last}");
    // Without a physical keyboard it is the seat's keyboard (a physical one stays active, and one that comes later
    // takes over).
    assert!(host.keyboard().is_some(), "the seat has a keyboard");
    assert!(
        !events_since(&log, 0)
            .iter()
            .any(|e| matches!(e, Event::KeyboardChanged(_))),
        "the device has no layout to report"
    );

    hyperwm_compositor::embed::virtual_keyboard::reset();
    drop(desk);
}

#[test]
fn a_text_input_gets_enter_with_the_shell_and_no_input_method() {
    use hyperwm_compositor::protocols::text_input_v3::{PROTO_TEXT_INPUT_V3, TextInputV3Protocol};
    use hyperwm_test_client::client::text_input_unstable_v3::{
        self as ti_v3, CcZwpTextInputManagerV3, CcZwpTextInputV3,
    };
    use hyperwm_test_client::client::wayland::CcWlSeat;
    use hyperwm_utils::memory::make_unique_cyclic;

    let desk = Desk::new();
    PROTO_TEXT_INPUT_V3.set(make_unique_cyclic(|this| {
        TextInputV3Protocol::new(
            this,
            &hyperwm_protocols::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
            1,
            "TextInputV3",
        )
    }));
    // In HyperWM the protocols exist before the input manager; here the
    // relay is older than the protocol, so it starts following it now.
    hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER
        .pin()
        .relay
        .init_protocol_listeners();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell();

    let editor = desk.env.connect();
    let editor_compositor = editor.compositor();
    let (_editor_surface, server) =
        surface_support::create_surface(&desk.env, &editor, &editor_compositor);
    let seat =
        CcWlSeat::new(editor.bind(&hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE, 9));
    let manager =
        CcZwpTextInputManagerV3::new(editor.bind(&ti_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE, 1));
    let ti = CcZwpTextInputV3::new(manager.send_get_text_input(&seat).expect("get_text_input"));
    let entered = Rc::new(RefCell::new(0usize));
    let e = entered.clone();
    ti.set_enter(move |_, _| *e.borrow_mut() += 1);
    desk.env.roundtrip(&editor);
    assert_eq!(
        *entered.borrow(),
        0,
        "no enter before the client has the keyboard focus"
    );

    // The editor's window takes the keyboard focus; no input method is bound.
    // Its surface has content (a real client commits a buffer before it is
    // focused); a text input enters only a mapped surface.
    server.mapped.set(true);
    let _keyboard = embed_desktop_support::seat_keyboard();
    let w = desktop_state_support::test_window_on("app.editor", "Editor", None, server.clone());
    desktop_state_support::map(&w);
    assert!(focus_state().surface() == server);
    desk.env.roundtrip(&editor);
    assert_eq!(
        *entered.borrow(),
        1,
        "the text input entered the focused surface"
    );

    let from = event_count(&log);
    ti.send_enable();
    ti.send_commit();
    desk.env.roundtrip(&editor);
    assert!(
        events_since(&log, from)
            .iter()
            .any(|e| matches!(e, Event::TextInputChanged(Some(_)))),
        "the shell hears of the enabled field"
    );

    stop_shell();
    drop(ti);
    drop(w);
    PROTO_TEXT_INPUT_V3.reset();
    drop(editor);
    drop(desk);
}

#[test]
fn a_fired_bind_reaches_the_shell() {
    use hyperwm_compositor::keybinds::bind::BindMetadata;

    // The keybind manager emits `keybinds.triggered` when a press fires a
    // bind (docs/DESKTOP.md section 4.7); the shell gets Event::BindTriggered
    // with the bind's key string, dispatcher and argument.
    let desk = Desk::new();
    let log = shell();
    let meta = BindMetadata {
        display_key: "SUPER + Return".into(),
        handler: "exec".into(),
        argument: "kitty".into(),
        ..Default::default()
    };
    bus().events.keybinds.triggered.emit(meta);
    assert_eq!(
        events_since(&log, 0),
        vec![Event::BindTriggered {
            keys: "SUPER + Return".into(),
            dispatcher: "exec".into(),
            argument: "kitty".into(),
        }]
    );
    drop(desk);
}

#[test]
fn a_text_input_v1_field_and_the_shells_keyboard_writing_into_it() {
    use hyperwm_compositor::protocols::text_input_v1::{PROTO_TEXT_INPUT_V1, TextInputV1Protocol};
    use hyperwm_embed::text_input::{ContentHints, ContentPurpose, Preedit};
    use hyperwm_test_client::client::text_input_unstable_v1::{
        self as ti_v1, CcZwpTextInputManagerV1, CcZwpTextInputV1,
    };
    use hyperwm_test_client::client::wayland::CcWlSeat;
    use hyperwm_utils::memory::make_unique_cyclic;

    let desk = Desk::new();
    PROTO_TEXT_INPUT_V1.set(make_unique_cyclic(|this| {
        TextInputV1Protocol::new(
            this,
            &hyperwm_protocols::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
            1,
            "TextInputV1",
        )
    }));
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell();
    let host = log.borrow().host();

    // A client connected after the text input manager's global exists.
    let editor = desk.env.connect();
    let editor_compositor = editor.compositor();
    let (surface, server) = surface_support::create_surface(&desk.env, &editor, &editor_compositor);
    let seat =
        CcWlSeat::new(editor.bind(&hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE, 9));
    let manager =
        CcZwpTextInputManagerV1::new(editor.bind(&ti_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE, 1));
    let ti = CcZwpTextInputV1::new(manager.send_create_text_input().expect("create_text_input"));
    let received: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let r = received.clone();
    ti.set_commit_string(move |_, serial, text| {
        r.borrow_mut().push(format!("commit {serial} {text}"))
    });
    let r = received.clone();
    ti.set_preedit_string(move |_, serial, text, commit| {
        r.borrow_mut()
            .push(format!("preedit {serial} {text} {commit}"))
    });
    let r = received.clone();
    ti.set_preedit_cursor(move |_, index| r.borrow_mut().push(format!("cursor {index}")));
    let r = received.clone();
    ti.set_preedit_styling(move |_, index, length, style| {
        r.borrow_mut()
            .push(format!("styling {index} {length} {}", style.0))
    });
    let r = received.clone();
    ti.set_delete_surrounding_text(move |_, index, length| {
        r.borrow_mut().push(format!("delete {index} {length}"))
    });

    // The editor's window has the keyboard focus.
    let _keyboard = embed_desktop_support::seat_keyboard();
    let w = desktop_state_support::test_window_on("app.editor", "Editor", None, server.clone());
    desktop_state_support::map(&w);
    w.geometric
        .position_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 200.0));
    w.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(400.0, 300.0));
    assert!(focus_state().surface() == server);
    assert_eq!(host.text_input(), None, "no text field is active yet");

    // Activated on the focused surface, with its state and a commit (serial 7).
    ti.send_activate(&seat, &surface);
    ti.send_set_content_type(
        ti_v1::ZwpTextInputV1ContentHint(0x1 | 0x2),
        ti_v1::ZwpTextInputV1ContentPurpose(5),
    );
    ti.send_set_surrounding_text("hello", 5, 5);
    ti.send_set_cursor_rectangle(10, 20, 2, 16);
    ti.send_commit_state(7);
    desk.env.roundtrip(&editor);

    let state = host
        .text_input()
        .expect("the active v1 text field of the focused surface");
    assert_eq!(state.window, Some(WindowId(w.addr() as u64)));
    assert!(state.hints.contains(ContentHints::COMPLETION));
    assert!(state.hints.contains(ContentHints::SPELLCHECK));
    // The text-input-v1 content type derives the purpose from the hint (3,
    // `number` in text-input-v3's numbering).
    assert_eq!(state.purpose, ContentPurpose::Number);
    let surrounding = state.surrounding.clone().expect("surrounding text");
    assert_eq!(
        (
            surrounding.text.as_str(),
            surrounding.cursor,
            surrounding.anchor
        ),
        ("hello", 5, 5)
    );
    // The cursor rectangle moved into global coordinates by the surface.
    let cursor = state.cursor_rect.expect("v1 always has a cursor rectangle");
    assert_eq!((cursor.width, cursor.height), (2.0, 16.0));
    assert_eq!(state.output, Some(Desk::output_id(&m)));
    assert!(events_since(&log, 0)
        .iter()
        .any(|e| matches!(e, Event::TextInputChanged(Some(s)) if s.window == Some(WindowId(w.addr() as u64)))));

    // The shell writes into the field as updateIMEState writes for a v1
    // text input, with the serial of its last commit_state.
    assert_eq!(host.text_input_preedit(Some(Preedit::new("wor"))), Ok(()));
    assert_eq!(host.text_input_commit("world"), Ok(()));
    assert_eq!(host.text_input_delete_surrounding(1, 0), Ok(()));
    assert_eq!(host.text_input_preedit(None), Ok(()));
    desk.env.roundtrip(&editor);
    assert_eq!(
        *received.borrow(),
        vec![
            "cursor 3".to_string(),
            "styling 0 3 4".into(),
            "preedit 7 wor ".into(),
            "commit 7 world".into(),
            "delete -1 1".into(),
            // v1 deletes with the next commit_string: an empty one deletes now
            "commit 7 ".into(),
            "cursor 0".into(),
            "styling 0 0 4".into(),
            "preedit 7  ".into(),
        ]
    );

    // Deactivated: no text field has the focus.
    let from = event_count(&log);
    ti.send_deactivate(&seat);
    desk.env.roundtrip(&editor);
    assert_eq!(host.text_input(), None);
    assert!(events_since(&log, from).contains(&Event::TextInputChanged(None)));

    stop_shell();
    drop(ti);
    drop(w);
    PROTO_TEXT_INPUT_V1.reset();
    drop(editor);
    drop(desk);
}

#[test]
fn the_shells_gamma_ramps_and_ctms() {
    use hyperwm_compositor::config::config_value::ConfigData;
    use hyperwm_compositor::protocols::ctm_control::{CtmControlProtocol, PROTO_CTM};
    use hyperwm_compositor::protocols::gamma_control::{GammaControlProtocol, PROTO_GAMMA};
    use hyperwm_embed::color::{Ctm, GammaRamp};
    use hyperwm_utils::math::Mat3x3;
    use hyperwm_utils::memory::make_unique_cyclic;

    // Without the CTM animation a CTM is set at once (CTMControl's setCTM).
    let desk = Desk::with_options(&[("render:ctm_animation", ConfigData::Int(0))]);
    let (m, output) = desk.monitor_with_output("DP-1", Vector2D::new(0.0, 0.0));
    let id = Desk::output_id(&m);
    let log = shell();
    let host = log.borrow().host();
    let ramp = GammaRamp::new(vec![0, 1, 2, 3], vec![10, 11, 12, 13], vec![20, 21, 22, 23]);

    // Without the protocols' paths nothing can be set.
    assert_eq!(
        host.set_gamma(id, Some(ramp.clone())),
        Err(HostError::NotSupported("set_gamma"))
    );
    assert_eq!(
        host.set_ctm(id, Some(Ctm::IDENTITY)),
        Err(HostError::NotSupported("set_ctm"))
    );
    assert_eq!(host.output(id).unwrap().gamma_size, 0);
    assert!(!host.output(id).unwrap().ctm_supported);

    PROTO_GAMMA.set(make_unique_cyclic(|this| {
        GammaControlProtocol::new(
            this,
            &hyperwm_protocols::wlr_gamma_control_unstable_v1::ZWLR_GAMMA_CONTROL_MANAGER_V1_INTERFACE,
            1,
            "GammaControl",
        )
    }));
    PROTO_CTM.set(make_unique_cyclic(|this| {
        CtmControlProtocol::new(
            this,
            &hyperwm_protocols::hyperwm_ctm_control_v1::HYPERWM_CTM_CONTROL_MANAGER_V1_INTERFACE,
            2,
            "CTMControl",
        )
    }));

    // An output without a gamma ramp.
    assert_eq!(
        host.set_gamma(id, Some(ramp.clone())),
        Err(HostError::NotSupported("set_gamma"))
    );
    assert_eq!(
        host.set_gamma(OutputId(77), None),
        Err(HostError::NoSuchOutput(OutputId(77)))
    );

    // A ramp of 4 entries per channel; the output accepts it. (The
    // monitor's state is bound to its monitor, as connecting it does.)
    let _ = m.bound_state();
    output.gamma_size.set(4);
    output.test_ok.set(true);
    assert_eq!(host.output(id).unwrap().gamma_size, 4);
    assert!(host.output(id).unwrap().ctm_supported);
    let short = GammaRamp::new(vec![0; 3], vec![0; 3], vec![0; 3]);
    assert!(matches!(
        host.set_gamma(id, Some(short)),
        Err(HostError::InvalidArgument(_))
    ));
    assert_eq!(host.set_gamma(id, Some(ramp.clone())), Ok(()));
    // The table the output state gets is interleaved per entry (r, g, b).
    assert_eq!(
        output.base.state.state().gamma_lut,
        vec![0, 10, 20, 1, 11, 21, 2, 12, 22, 3, 13, 23]
    );
    // A rejected table leaves none behind.
    output.test_ok.set(false);
    assert!(matches!(
        host.set_gamma(id, Some(ramp.clone())),
        Err(HostError::Failed(_))
    ));
    assert!(output.base.state.state().gamma_lut.is_empty());
    output.test_ok.set(true);
    assert_eq!(host.set_gamma(id, Some(ramp.clone())), Ok(()));
    assert_eq!(host.set_gamma(id, None), Ok(()));
    assert!(output.base.state.state().gamma_lut.is_empty());

    // CTMs: every component finite and not negative (set_ctm_for_output).
    let warm = Ctm([1.0, 0.0, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 0.6]);
    assert_eq!(host.set_ctm(id, Some(warm)), Ok(()));
    assert_eq!(
        *m.ctm.borrow(),
        Mat3x3::from_array([1.0, 0.0, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 0.6])
    );
    assert!(matches!(
        host.set_ctm(
            id,
            Some(Ctm([-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]))
        ),
        Err(HostError::InvalidArgument(_))
    ));
    assert!(matches!(
        host.set_ctm(
            id,
            Some(Ctm([f64::NAN, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]))
        ),
        Err(HostError::InvalidArgument(_))
    ));
    assert_eq!(
        host.set_ctm(OutputId(77), None),
        Err(HostError::NoSuchOutput(OutputId(77)))
    );

    // What the shell set goes with it: the gamma ramp and the CTM are
    // restored when it is restarted.
    assert_eq!(host.set_gamma(id, Some(ramp)), Ok(()));
    restart_after_panic();
    assert!(output.base.state.state().gamma_lut.is_empty());
    assert_eq!(*m.ctm.borrow(), Mat3x3::identity());

    stop_shell();
    PROTO_CTM.reset();
    PROTO_GAMMA.reset();
    drop(desk);
}
