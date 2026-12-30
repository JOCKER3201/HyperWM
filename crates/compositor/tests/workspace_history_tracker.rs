// HyperWM tests of src/desktop/history/workspace_history_tracker.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// Workspaces are real regular workspaces on monitors without an output;
// expected values are worked out from the tracker's rules.

mod desktop_state_support;

use desktop_state_support::{default_options, serve_options};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_wayland_server::{Display, EventLoop};

fn monitor(name: &str) -> MonitorSp {
    let m = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_string());
    m
}

fn workspace(id: u32, monitor: &MonitorSp) -> WorkspaceSp {
    RegularWorkspace::create(
        WorkspaceNumberedId::new(id),
        monitor.clone(),
        String::new(),
        true,
    )
}

fn activate(ws: &WorkspaceSp) {
    bus().events.workspace.active.emit(ws.clone());
}

fn ids() -> Vec<String> {
    workspace_tracker()
        .history()
        .iter()
        .map(|e| e.target.address.clone())
        .collect()
}

#[test]
fn activations_build_a_most_recent_first_history() {
    let _o = serve_options(&default_options());
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    let ws2 = workspace(2, &a);
    let ws3 = workspace(3, &a);

    activate(&ws1);
    activate(&ws2);
    activate(&ws3);
    assert_eq!(ids(), vec!["3", "2", "1"]);

    // the target records the identity at the time
    let front = workspace_tracker().history()[0].clone();
    assert_eq!(
        front.target.id,
        Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(3)))
    );
    assert_eq!(front.target.display_name, "3");
    assert_eq!(front.target.type_, WorkspaceType::Normal);
    assert!(front.monitor == a);
    assert!(front.workspace == ws3);

    // an older workspace moves to the front
    activate(&ws1);
    assert_eq!(ids(), vec!["1", "3", "2"]);

    // the front again: nothing changes without binds:allow_workspace_cycles
    activate(&ws1);
    assert_eq!(ids(), vec!["1", "3", "2"]);
}

#[test]
fn previous_workspace_is_the_next_entry_down() {
    let _o = serve_options(&default_options());
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    let ws2 = workspace(2, &a);
    let ws3 = workspace(3, &a);

    activate(&ws1);
    activate(&ws2);
    assert!(workspace_tracker().previous_workspace(&ws2).workspace == ws1);
    // the oldest has no previous one
    assert!(
        workspace_tracker()
            .previous_workspace(&ws1)
            .workspace
            .is_null()
    );
    // an unknown workspace has none either
    assert!(
        workspace_tracker()
            .previous_workspace(&ws3)
            .workspace
            .is_null()
    );
    assert!(!workspace_tracker().previous_workspace(&ws3).target.valid());

    // with a null monitor restriction it is the plain previous workspace
    assert!(
        workspace_tracker()
            .previous_workspace_monitor(&ws2, &Sp::null())
            .workspace
            == ws1
    );
}

#[test]
fn previous_workspace_restricted_to_a_monitor() {
    let _o = serve_options(&default_options());
    workspace_tracker();
    let a = monitor("A-1");
    let b = monitor("B-1");
    let ws1 = workspace(1, &a);
    let ws2 = workspace(2, &b);
    let ws3 = workspace(3, &a);
    let ws4 = workspace(4, &b);

    activate(&ws1);
    activate(&ws2);
    activate(&ws3);
    // history: 3 (A), 2 (B), 1 (A)
    assert!(
        workspace_tracker()
            .previous_workspace_monitor(&ws3, &a)
            .workspace
            == ws1
    );
    assert!(
        workspace_tracker()
            .previous_workspace_monitor(&ws3, &b)
            .workspace
            == ws2
    );
    // not in the history: the scan starts at the front
    assert!(
        workspace_tracker()
            .previous_workspace_monitor(&ws4, &a)
            .workspace
            == ws3
    );
    assert!(
        workspace_tracker()
            .previous_workspace_monitor(&ws4, &b)
            .workspace
            == ws2
    );
    // nothing below on that monitor
    assert!(
        workspace_tracker()
            .previous_workspace_monitor(&ws2, &b)
            .workspace
            .is_null()
    );
}

#[test]
fn allow_workspace_cycles_records_the_front_again() {
    let mut options = default_options();
    options.retain(|(name, _)| *name != "binds:allow_workspace_cycles");
    options.push(("binds:allow_workspace_cycles", ConfigData::Int(1)));
    let _o = serve_options(&options);
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    let ws2 = workspace(2, &a);

    activate(&ws1);
    activate(&ws2);
    activate(&ws2);
    // erased and pushed to the front again: still one entry
    assert_eq!(ids(), vec!["2", "1"]);
}

#[test]
fn workspaces_without_a_monitor_are_not_tracked() {
    let _o = serve_options(&default_options());
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    drop(a);
    activate(&ws1);
    activate(&Sp::null());
    assert!(ids().is_empty());
}

#[test]
fn gc_drops_dead_workspaces_on_monitors_seen_before() {
    let _o = serve_options(&default_options());
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    let ws2 = workspace(2, &a);
    let ws3 = workspace(3, &a);
    activate(&ws1);
    activate(&ws2);
    activate(&ws3);
    // history: 3, 2, 1 on A; kill 2 and 1
    drop(ws2);
    drop(ws1);
    // the scan skips the first recorded monitor (`drop(1)`): the
    // first two entries of a monitor are kept even when dead, later dead
    // ones are dropped
    let previous = workspace_tracker().previous_workspace(&ws3);
    assert!(!previous.workspace.valid());
    assert_eq!(previous.target.address, "2");
    assert_eq!(ids(), vec!["3", "2"]);
}

#[test]
fn identity_changes_update_the_recorded_target() {
    let _o = serve_options(&default_options());
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    activate(&ws1);
    ws1.rename("work");
    workspace_tracker().workspace_identity_changed(&ws1);
    assert_eq!(workspace_tracker().history()[0].target.display_name, "work");
    // a null workspace is ignored
    workspace_tracker().workspace_identity_changed(&Sp::null());
}

struct LoopFixture {
    _display: Display,
    event_loop: EventLoop,
}

impl LoopFixture {
    fn new() -> LoopFixture {
        let display = Display::create().expect("wl_display_create");
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        LoopFixture {
            _display: display,
            event_loop,
        }
    }
}

impl Drop for LoopFixture {
    fn drop(&mut self) {
        G_EVENT_LOOP_MANAGER.reset();
    }
}

#[test]
fn a_focused_monitor_records_its_active_workspace_later() {
    let _o = serve_options(&default_options());
    let f = LoopFixture::new();
    workspace_tracker();
    let a = monitor("A-1");
    let ws1 = workspace(1, &a);
    a.active_workspace.set(ws1.clone());

    bus().events.monitor.focused.emit(a.clone());
    // deferred: nothing yet
    assert!(ids().is_empty());
    f.event_loop.dispatch(0).expect("dispatch");
    assert_eq!(ids(), vec!["1"]);

    // a monitor gone before the deferred call records nothing
    let b = monitor("B-1");
    let ws2 = workspace(2, &b);
    b.active_workspace.set(ws2.clone());
    bus().events.monitor.focused.emit(b.clone());
    drop(b);
    f.event_loop.dispatch(0).expect("dispatch");
    assert_eq!(ids(), vec!["1"]);
}
