// HyperWM's own tests of the kiosk outputs (docs/KIOSK.md): the separation of a kiosk output from the desktop, the
// socket of the output and its clients, the global filter and the sandbox,
// the window policy (the kiosk window, dialogs and second windows without
// the focus), `kiosk_exec`, the IPC request and the `hyperwm kiosk`
// subcommands, the idle policy and the lock. Expected values are the
// sentences of docs/KIOSK.md and the protocol texts, never what the code
// under test printed.
//
// Owner (fleet Picture and tools): unit kiosk.
//
// The compositor runs in process on hyperwm-backend's headless backend with
// two outputs (a desktop output and a kiosk one, each connecting through
// `Monitor::on_connect`) and its protocol manager's globals; clients of
// hyperwm-test-client connect over socketpairs (the desktop's) and through
// the kiosk output's socket (a private runtime directory under
// CARGO_TARGET_TMPDIR). Nothing touches the session or /tmp.

mod kiosk_support;

use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::time::Duration;

use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::window::window::{WindowHints, WindowState};
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::kiosk::exec::KioskTiming;
use hyperwm_compositor::kiosk::kiosk_manager::{
    G_KIOSK_MANAGER, client_sees_output, is_kiosk_output, is_kiosk_secondary, is_kiosk_window,
    kiosk_monitors, kiosk_output_of_client, monitors_with_kiosk, output_capturable,
};
use hyperwm_compositor::kiosk::render::blanked;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::state::monitor_layout_controller::monitor_layout_controller;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use kiosk_support::*;

/// A world with the desktop output HEADLESS-1 and the kiosk output HEADLESS-2.
fn two_outputs(
    tag: &str,
) -> (
    World,
    hyperwm_compositor::desktop::desktop_types::MonitorSp,
    hyperwm_compositor::desktop::desktop_types::MonitorSp,
) {
    let w = World::new(tag);
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(kiosk_rule("HEADLESS-2"));
    let desktop = w.monitor("HEADLESS-1");
    let kiosk = w.monitor("HEADLESS-2");
    (w, desktop, kiosk)
}

// ---------------------------------------------------------------------------
// The separation (docs/KIOSK.md section 3)
// ---------------------------------------------------------------------------

#[test]
fn a_kiosk_output_is_cut_off_from_the_desktop() {
    let (_w, desktop, kiosk) = two_outputs("separation");

    assert!(!is_kiosk_output(&desktop));
    assert!(is_kiosk_output(&kiosk));
    assert!(kiosk.enabled.get());
    // the desktop's monitors leave it out; the list of every monitor and the renderer's keep it
    assert_eq!(monitor_state().monitors(), vec![desktop.clone()]);
    assert_eq!(monitor_state().all_monitors().len(), 2);
    assert_eq!(kiosk_monitors(), vec![kiosk.clone()]);
    assert_eq!(monitors_with_kiosk(), vec![desktop.clone(), kiosk.clone()]);
    // the output stands beside the desktop's layout, out of the pointer's reach
    assert_eq!(desktop.position.get(), v(0.0, 0.0));
    assert_eq!(kiosk.position.get(), v(1920.0, 0.0));
    assert_eq!(kiosk.size.get(), v(1920.0, 1080.0));
    let layout = monitor_layout_controller();
    assert!(layout.is_point_on_any_monitor(&v(100.0, 100.0)));
    assert!(!layout.is_point_on_any_monitor(&v(2000.0, 100.0)));
    // the focus is the desktop's
    assert!(focus_state().monitor() == desktop);
}

#[test]
fn x11_clients_see_the_kiosk_output_after_the_desktops_row() {
    // The Xwayland layout is a packed row of the desktop's outputs, whatever
    // their places in the Wayland layout are (MonitorPositionController): the
    // second output stands below the first in the Wayland layout and beside
    // it in Xwayland's. The kiosk output follows that row there (an X11
    // window of a kiosk program must not land on the second output) and the
    // desktop's right edge in the Wayland layout.
    let w = World::new("xwayland-row");
    w.add_rule(MonitorRule {
        offset: v(0.0, 0.0),
        ..rule("HEADLESS-1")
    });
    w.add_rule(MonitorRule {
        offset: v(0.0, 1080.0),
        ..rule("HEADLESS-3")
    });
    w.add_rule(kiosk_rule("HEADLESS-2"));
    let first = w.monitor("HEADLESS-1");
    let second = w.monitor("HEADLESS-3");
    let kiosk = w.monitor("HEADLESS-2");

    assert_eq!(second.position.get(), v(0.0, 1080.0));
    assert_eq!(first.xwayland_position.get(), v(0.0, 0.0));
    assert_eq!(second.xwayland_position.get(), v(1920.0, 0.0));
    assert_eq!(
        kiosk.position.get(),
        v(1920.0, 0.0),
        "the Wayland layout's right edge"
    );
    assert_eq!(
        kiosk.xwayland_position.get(),
        v(3840.0, 0.0),
        "after the second output in Xwayland's row"
    );
    assert_eq!(kiosk.xwayland_scale.get(), 1.0);
}

#[test]
fn the_kiosk_output_has_a_hidden_workspace_of_its_own() {
    let (_w, desktop, kiosk) = two_outputs("workspace");

    let hidden = kiosk.active_workspace.get();
    assert!(hidden.valid());
    assert!(hidden.is_kiosk());
    assert_eq!(hidden.addressable_name(), "kiosk:HEADLESS-2");
    assert!(hidden.visible());
    assert!(hidden.monitor.get() == kiosk.downgrade());
    // the desktop's workspace state does not hold it
    let desktop_ws = desktop.active_workspace.get();
    assert!(desktop_ws.valid() && !desktop_ws.is_kiosk());
    assert!(hidden != desktop_ws);
    assert!(
        workspace_state()
            .workspaces_copy()
            .iter()
            .all(|ws| !ws.is_kiosk())
    );
}

#[test]
fn desktop_queries_never_reach_the_kiosk_output() {
    let (_w, desktop, kiosk) = two_outputs("queries");

    let state = monitor_state();
    let q = || state.query();
    assert!(!q().name("HEADLESS-2").run().valid());
    assert!(!q().id(kiosk.id.get()).run().valid());
    // the closest monitor to a point on the kiosk output is the desktop's
    assert!(q().vec(v(2500.0, 100.0)).run() == desktop);
    // the neighbour on the right of the desktop is none, although the kiosk output stands there
    assert!(
        !q().in_direction(Direction::Right)
            .relative_to(desktop.clone())
            .run()
            .valid()
    );
    // a relative selector walks the desktop's monitors only
    assert!(q().config_string("+1").relative_to(desktop.clone()).run() == desktop);
    // every monitor, enabled or not, does not name it either as a selector of the desktop
    assert!(
        !q().include_disabled(false)
            .config_string("HEADLESS-2")
            .run()
            .valid()
    );
}

#[test]
fn the_fallback_output_stays_while_only_a_kiosk_output_is_connected() {
    // a kiosk output added while the desktop has no monitor is no monitor of the desktop
    let w = World::new("fallback");
    w.add_rule(kiosk_rule("HEADLESS-2"));
    let kiosk = w.monitor("HEADLESS-2");
    assert!(is_kiosk_output(&kiosk));
    assert!(monitor_state().monitors().is_empty());
    assert_eq!(kiosk_monitors(), vec![kiosk]);
}

#[test]
fn a_mirror_rule_is_dropped_for_a_kiosk_output() {
    let w = World::new("mirror");
    w.add_rule(MonitorRule {
        name: "HEADLESS-2".into(),
        kiosk: true,
        mirror_of: "HEADLESS-1".into(),
        ..MonitorRule::default()
    });
    let rules =
        hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
            .pin()
            .all();
    assert!(rules[0].kiosk);
    assert!(rules[0].mirror_of.is_empty());
}

#[test]
fn the_rule_for_every_output_cannot_make_them_kiosk_outputs() {
    let w = World::new("catch-all");
    w.add_rule(MonitorRule {
        name: String::new(),
        kiosk: true,
        kiosk_exec: "stats".into(),
        ..MonitorRule::default()
    });
    let m = w.monitor("HEADLESS-1");
    assert!(!is_kiosk_output(&m));
    assert_eq!(monitor_state().monitors(), vec![m]);
    assert!(kiosk_monitors().is_empty());
}

#[test]
fn the_kiosk_output_goes_and_comes_with_its_rule() {
    let w = World::new("toggle");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(rule("HEADLESS-2"));
    let desktop = w.monitor("HEADLESS-1");
    let other = w.monitor("HEADLESS-2");
    assert_eq!(monitor_state().monitors().len(), 2);
    assert!(!is_kiosk_output(&other));
    let socket = w.dir.join("kiosk-HEADLESS-2");
    assert!(!socket.exists());

    // the rule says kiosk now
    w.add_rule(kiosk_rule("HEADLESS-2"));
    hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
        .pin()
        .ensure_monitor_status();
    w.dispatch();
    assert!(is_kiosk_output(&other));
    assert_eq!(monitor_state().monitors(), vec![desktop.clone()]);
    assert!(other.active_workspace.get().is_kiosk());
    assert!(socket.exists());
    assert_eq!(other.position.get(), v(1920.0, 0.0));

    // and a desktop output again
    w.add_rule(rule("HEADLESS-2"));
    hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
        .pin()
        .ensure_monitor_status();
    w.dispatch();
    assert!(!is_kiosk_output(&other));
    assert_eq!(monitor_state().monitors().len(), 2);
    assert!(!other.active_workspace.get().is_kiosk());
    assert!(!socket.exists());
}

// ---------------------------------------------------------------------------
// The global filter and the sandbox (sections 3 and 4)
// ---------------------------------------------------------------------------

#[test]
fn the_wl_output_of_a_kiosk_output_is_for_its_own_clients() {
    let (w, desktop, kiosk) = two_outputs("filter");
    w.add_rule(kiosk_rule("HEADLESS-3"));
    let other = w.monitor("HEADLESS-3");

    // an ordinary client sees the desktop's output only
    let ordinary = w.desktop_client();
    assert_eq!(ordinary.outputs(), 1);
    // a kiosk client sees every output but the other kiosk output
    let own = w.kiosk_client("HEADLESS-2");
    assert_eq!(own.outputs(), 2);
    let other_client = w.kiosk_client("HEADLESS-3");
    assert_eq!(other_client.outputs(), 2);

    // the queries the filter asks
    let ordinary_server = &ordinary.tc.server_client;
    let own_server = &own.tc.server_client;
    assert!(kiosk_output_of_client(ordinary_server).is_none());
    assert!(kiosk_output_of_client(own_server).unwrap() == kiosk);
    assert!(client_sees_output(ordinary_server, &desktop));
    assert!(!client_sees_output(ordinary_server, &kiosk));
    assert!(client_sees_output(own_server, &kiosk));
    assert!(client_sees_output(own_server, &desktop));
    assert!(!client_sees_output(own_server, &other));
    // screen sharing and screencopy do not offer the output
    assert!(output_capturable(&desktop));
    assert!(!output_capturable(&kiosk));
}

#[test]
fn an_output_that_appears_later_is_not_announced_to_ordinary_clients() {
    let w = World::new("later");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(kiosk_rule("HEADLESS-2"));
    let _desktop = w.monitor("HEADLESS-1");
    let ordinary = w.desktop_client();
    assert_eq!(ordinary.outputs(), 1);
    let _kiosk = w.monitor("HEADLESS-2");
    ordinary.roundtrip(w.display());
    assert_eq!(
        ordinary.outputs(),
        1,
        "the kiosk output's wl_output was not announced"
    );
    // a client that connects through the socket afterwards sees it
    assert_eq!(w.kiosk_client("HEADLESS-2").outputs(), 2);
}

#[test]
fn the_clients_of_a_kiosk_output_are_sandboxed() {
    let (w, _desktop, _kiosk) = two_outputs("sandbox");
    let ordinary = w.desktop_client();
    let own = w.kiosk_client("HEADLESS-2");
    // the privileged globals the security-context filter hides
    for privileged in [
        "zwlr_foreign_toplevel_manager_v1",
        "zwlr_data_control_manager_v1",
        "ext_foreign_toplevel_list_v1",
        "zwlr_virtual_pointer_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
    ] {
        assert!(
            ordinary.has_global(privileged),
            "an ordinary client sees {privileged}"
        );
        assert!(
            !own.has_global(privileged),
            "a kiosk client does not see {privileged}"
        );
    }
    // what a program needs stays
    // (the layer shell is not one a sandbox gets, but a kiosk program has layer surfaces on its output)
    for needed in [
        "wl_compositor",
        "xdg_wm_base",
        "wl_seat",
        "zwlr_layer_shell_v1",
        "wl_shm",
    ] {
        assert!(own.has_global(needed), "a kiosk client sees {needed}");
    }
}

// ---------------------------------------------------------------------------
// The socket of each kiosk output (section 4)
// ---------------------------------------------------------------------------

#[test]
fn every_kiosk_output_listens_on_its_own_socket() {
    let w = World::new("socket");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(kiosk_rule("HEADLESS-2"));
    // a stale socket file of a compositor that crashed
    let stale = w.dir.join("kiosk-HEADLESS-2");
    drop(UnixListener::bind(&stale).expect("a socket file"));
    assert!(stale.exists());

    let _desktop = w.monitor("HEADLESS-1");
    assert!(
        !w.dir.join("kiosk-HEADLESS-1").exists(),
        "a desktop output has no kiosk socket"
    );
    let kiosk = w.monitor("HEADLESS-2");

    let manager = G_KIOSK_MANAGER.pin();
    let out = manager
        .output_for_monitor(&kiosk)
        .expect("the kiosk output");
    assert_eq!(out.connector, "HEADLESS-2");
    assert_eq!(out.socket_name(), "kiosk-HEADLESS-2");
    assert_eq!(out.socket_path().unwrap(), w.dir.join("kiosk-HEADLESS-2"));
    assert!(w.dir.join("kiosk-HEADLESS-2.lock").exists());
    // a program connects and its client is recorded with the output
    let client = w.kiosk_client("HEADLESS-2");
    assert_eq!(out.client_count(), 1);
    assert!(
        out.client_count() == 1 && manager.output_of_client(&client.tc.server_client).is_some()
    );
    // another instance cannot take the socket over while the lock is held
    assert!(
        hyperwm_compositor::kiosk::socket::KioskSocket::open(
            &w.display().get_event_loop(),
            &w.dir,
            "kiosk-HEADLESS-2",
            |_| {}
        )
        .is_err()
    );
    drop(manager);

    // the output goes away: the socket and its clients with it
    kiosk.on_disconnect(false);
    assert!(!w.dir.join("kiosk-HEADLESS-2").exists());
    assert!(!w.dir.join("kiosk-HEADLESS-2.lock").exists());
    assert!(!client.tc.server_client.is_alive());
    assert!(G_KIOSK_MANAGER.pin().output_for_monitor(&kiosk).is_none());
    assert!(UnixListener::bind(w.dir.join("kiosk-HEADLESS-2")).is_ok());
}

#[test]
fn a_socket_name_takes_the_connector_not_the_description() {
    let w = World::new("socket-desc");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(kiosk_rule("desc:Case display"));
    let _desktop = w.monitor("HEADLESS-1");
    assert!(w.headless.create_output("HEADLESS-7"));
    let output = w.outputs.borrow().last().unwrap().clone();
    output
        .output_base()
        .description
        .set("Case display".to_string());
    output.output_base().physical_size.set(v(480.0, 270.0));
    monitor_state().add_output(output);
    w.dispatch();
    assert!(w.dir.join("kiosk-HEADLESS-7").exists());
    // `desc:` selects it in the request too
    let reply = Socket1::new().invoke("kiosk run desc:Case display");
    assert_eq!(reply, "kiosk-HEADLESS-7");
}

// ---------------------------------------------------------------------------
// The window policy (section 2)
// ---------------------------------------------------------------------------

#[test]
fn the_first_window_of_a_kiosk_program_is_the_kiosk_window() {
    let (w, desktop, kiosk) = two_outputs("kiosk-window");
    let client = w.kiosk_client("HEADLESS-2");
    let t = client.toplevel(w.display());
    client.map(w.display(), &t);

    let window = &t.window;
    assert!(window.mapped());
    assert!(is_kiosk_window(window));
    assert!(!is_kiosk_secondary(window));
    // on the output's hidden workspace
    assert!(window.monitor.get() == kiosk.downgrade());
    assert!(window.workspace.get() == kiosk.active_workspace.get());
    assert!(window.workspace.get().is_kiosk());
    // fullscreen at the output's size, and activated
    assert!(fullscreen().is_fullscreen(window));
    client.roundtrip(w.display());
    let (width, height, states) = t.configures.borrow().last().cloned().expect("a configure");
    assert_eq!((width, height), (1920, 1080));
    assert!(states.contains(&STATE_FULLSCREEN), "fullscreen: {states:?}");
    assert!(states.contains(&STATE_ACTIVATED), "activated: {states:?}");
    // no decorations
    let rules = &window.rule_applicator;
    assert!(!rules.decorate().borrow().value_or_default());
    assert!(rules.no_shadow().borrow().value_or_default());
    // no keyboard focus and no pointer: it is not focused and cannot be
    assert!((window.state.get() & WindowState::NO_INITIAL_FOCUS).any());
    assert!(rules.no_focus().borrow().value_or_default());
    assert!(focus_state().window() != *window);
    assert!(focus_state().monitor() == desktop);
    // asking for the focus changes nothing
    focus_state().full_window_focus(window.clone(), 0, hyperwm_utils::memory::Sp::null(), false);
    assert!(focus_state().window() != *window);
}

#[test]
fn the_kiosk_window_stays_fullscreen_on_its_output() {
    let (w, _desktop, kiosk) = two_outputs("stays");
    let client = w.kiosk_client("HEADLESS-2");
    let t = client.toplevel(w.display());
    client.map(w.display(), &t);
    assert!(fullscreen().is_fullscreen(&t.window));

    // requests to leave fullscreen or to move to another output are ignored
    t.toplevel.send_unset_fullscreen();
    t.toplevel.send_set_maximized();
    t.toplevel.send_set_fullscreen(None);
    client.roundtrip(w.display());
    assert!(fullscreen().is_fullscreen(&t.window));
    assert!(t.window.monitor.get() == kiosk.downgrade());
    // nor does a dispatcher's move take it away
    let desktop_ws = monitor_state().monitors()[0].active_workspace.get();
    hyperwm_compositor::desktop::state::global_window_controller::global_window_controller()
        .move_window_to_workspace(&t.window, &desktop_ws);
    assert!(t.window.workspace.get() == kiosk.active_workspace.get());
    // and a rule cannot give it decorations back
    t.window.rule_applicator.decorate_override(
        hyperwm_compositor::desktop::types::overridable_var::OverridableVar::with_priority(
            true,
            hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
        ),
    );
    assert!(
        !t.window
            .rule_applicator
            .decorate()
            .borrow()
            .value_or_default()
    );
}

#[test]
fn the_kiosk_window_is_not_listed() {
    let (w, _desktop, _kiosk) = two_outputs("not-listed");
    let client = w.kiosk_client("HEADLESS-2");
    let t = client.toplevel(w.display());
    client.map(w.display(), &t);
    assert!(is_kiosk_window(&t.window));
    let address = format!("{:x}", t.window.addr());

    // IPC's clients request (text and JSON)
    let socket = Socket1::new();
    assert!(!socket.invoke("clients").contains(&address));
    assert!(!socket.invoke("j/clients").contains(&address));
    // the embed host's windows
    assert!(
        !hyperwm_compositor::embed::model::mapped_windows().contains(&t.window),
        "the shell does not know the kiosk window"
    );
    assert!(
        !hyperwm_compositor::embed::model::find_window(hyperwm_embed::WindowId(
            t.window.addr() as u64
        ))
        .valid()
    );
    // a desktop window is listed
    let desktop_client = w.desktop_client();
    let d = desktop_client.toplevel(w.display());
    desktop_client.map(w.display(), &d);
    assert!(hyperwm_compositor::embed::model::mapped_windows().contains(&d.window));
    assert!(
        socket
            .invoke("j/clients")
            .contains(&format!("{:x}", d.window.addr()))
    );
}

#[test]
fn a_dialog_goes_to_the_focused_monitors_current_workspace_without_the_focus() {
    let (w, desktop, _kiosk) = two_outputs("dialog");
    let client = w.kiosk_client("HEADLESS-2");
    let main = client.toplevel(w.display());
    client.map(w.display(), &main);
    assert!(is_kiosk_window(&main.window));

    // a toplevel with a parent
    let dialog = client.toplevel_with_parent(w.display(), Some(&main));
    client.map(w.display(), &dialog);
    let window = &dialog.window;
    assert!(window.mapped());
    assert!(!is_kiosk_window(window));
    assert!(is_kiosk_secondary(window));
    // floating on the desktop's current workspace, centred, not focused
    assert!(window.monitor.get() == desktop.downgrade());
    assert!(window.workspace.get() == desktop.active_workspace.get());
    assert!(window.is_floating());
    assert_eq!(window.rule_applicator.static_.borrow().center, Some(true));
    assert!((window.state.get() & WindowState::NO_INITIAL_FOCUS).any());
    assert!(focus_state().window() != *window);
    // the program's kiosk window stays where it is
    assert!(is_kiosk_window(&main.window));
}

#[test]
fn a_toplevel_marked_as_a_dialog_is_not_the_kiosk_window() {
    let (w, _desktop, _kiosk) = two_outputs("marked-dialog");
    let client = w.kiosk_client("HEADLESS-2");
    // marked by xdg-dialog-v1 before it maps: a dialog although it has no parent
    let first = client.toplevel(w.display());
    mark_dialog(&client, w.display(), &first);
    client.map(w.display(), &first);
    assert!(!is_kiosk_window(&first.window));
    assert!(is_kiosk_secondary(&first.window));
    // the first ordinary toplevel after it is the kiosk window
    let ordinary = client.toplevel(w.display());
    client.map(w.display(), &ordinary);
    assert!(is_kiosk_window(&ordinary.window));
}

#[test]
fn a_second_ordinary_window_is_treated_as_a_dialog() {
    let (w, desktop, _kiosk) = two_outputs("second");
    let client = w.kiosk_client("HEADLESS-2");
    let first = client.toplevel(w.display());
    client.map(w.display(), &first);
    let second = client.toplevel(w.display());
    client.map(w.display(), &second);
    assert!(is_kiosk_window(&first.window));
    assert!(!is_kiosk_window(&second.window));
    assert!(is_kiosk_secondary(&second.window));
    assert!(second.window.monitor.get() == desktop.downgrade());
    assert!(second.window.is_floating());
    assert!(focus_state().window() != second.window);

    // when the kiosk window closes, the output stays black and the second window stays on the desktop
    first.toplevel.send_destroy();
    first.xdg.send_destroy();
    client.roundtrip(w.display());
    assert!(!first.window.mapped());
    assert!(second.window.monitor.get() == desktop.downgrade());
    // the next ordinary window of the program is the kiosk window again
    let next = client.toplevel(w.display());
    client.map(w.display(), &next);
    assert!(is_kiosk_window(&next.window));
}

#[test]
fn activation_requests_of_dialogs_and_second_windows_are_ignored() {
    let (w, _desktop, _kiosk) = two_outputs("activation");
    let client = w.kiosk_client("HEADLESS-2");
    let main = client.toplevel(w.display());
    client.map(w.display(), &main);
    let second = client.toplevel(w.display());
    client.map(w.display(), &second);
    let desktop_client = w.desktop_client();
    let d = desktop_client.toplevel(w.display());
    desktop_client.map(w.display(), &d);
    // the desktop's own window has the focus
    assert!(focus_state().window() == d.window);

    second.window.activate(false);
    assert!(
        focus_state().window() == d.window,
        "the activation request took no focus"
    );
    assert!(
        !(second.window.hints.get() & WindowHints::URGENT).any(),
        "and the dialog is not marked urgent"
    );
    // the user's choice (a forced activation) still works
    second.window.activate(true);
    assert!(focus_state().window() == second.window);
}

#[test]
fn a_dialog_is_left_out_of_the_focus_fallback_when_a_window_closes() {
    let (w, _desktop, _kiosk) = two_outputs("fallback-focus");
    let client = w.kiosk_client("HEADLESS-2");
    let main = client.toplevel(w.display());
    client.map(w.display(), &main);
    let second = client.toplevel(w.display());
    client.map(w.display(), &second);
    assert!(is_kiosk_secondary(&second.window));

    let desktop_client = w.desktop_client();
    let d = desktop_client.toplevel(w.display());
    desktop_client.map(w.display(), &d);
    assert!(focus_state().window() == d.window);

    // the window with the focus closes: the focus does not fall back on the dialog
    d.toplevel.send_destroy();
    d.xdg.send_destroy();
    desktop_client.roundtrip(w.display());
    assert!(!d.window.mapped());
    assert!(
        focus_state().window() != second.window,
        "the second window did not take the focus"
    );
}

#[test]
fn the_layer_surfaces_of_a_kiosk_program_go_to_the_kiosk_output() {
    let (w, desktop, kiosk) = two_outputs("layers");
    let client = w.kiosk_client("HEADLESS-2");
    let _layer = client.layer(w.display(), 3);
    let layers = hyperwm_compositor::desktop::state::layer_state::layer_state().layers();
    assert_eq!(layers.len(), 1);
    assert!(layers[0].monitor.get().lock() == kiosk);
    assert!(
        !hyperwm_compositor::embed::model::layers()
            .iter()
            .any(|l| l.monitor.get().lock() == kiosk)
    );

    // an ordinary client's goes to the focused monitor
    let ordinary = w.desktop_client();
    let _desktop_layer = ordinary.layer(w.display(), 3);
    let layers = hyperwm_compositor::desktop::state::layer_state::layer_state().layers();
    assert_eq!(layers.len(), 2);
    assert!(layers[1].monitor.get().lock() == desktop);
}

/// A layer surface of `client` on the top layer with `interactivity`, mapped
/// (a texture on its commits, as the toplevels of the support get one), and
/// the server's layer resource.
fn mapped_layer(
    w: &World,
    client: &Client,
    interactivity: u32,
) -> (
    Vec<Box<dyn std::any::Any>>,
    hyperwm_utils::memory::Sp<hyperwm_compositor::protocols::layer_shell::LayerShellResource>,
) {
    use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
    use hyperwm_test_client::client::wayland::CcWlSurface;
    use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
        CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZWLR_LAYER_SHELL_V1_INTERFACE,
        ZwlrLayerShellV1Layer, ZwlrLayerSurfaceV1KeyboardInteractivity,
    };
    let shell = CcZwlrLayerShellV1::new(client.bind(&ZWLR_LAYER_SHELL_V1_INTERFACE, 5));
    let surface = CcWlSurface::new(client.compositor.send_create_surface().expect("surface"));
    client.roundtrip(w.display());
    let server_surface = WlSurfaceResource::from_resource(
        &client
            .tc
            .server_client
            .get_object(surface.proxy().unwrap().id())
            .unwrap(),
    );
    let textured = std::rc::Rc::new(std::cell::Cell::new(false));
    let t = textured.clone();
    let s = server_surface.downgrade();
    let listener = server_surface.events.commit.listen(move |_| {
        if t.get() {
            let surface = s.pin();
            let mut current = surface.current.borrow_mut();
            current.texture = fake_texture();
            current.size = v(100.0, 50.0);
        }
    });
    let layer = CcZwlrLayerSurfaceV1::new(
        shell
            .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(2), "review")
            .expect("get_layer_surface"),
    );
    let serials = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sr = serials.clone();
    layer.set_configure(move |_, serial, _, _| sr.borrow_mut().push(serial));
    layer.send_set_size(100, 50);
    layer.send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity(interactivity));
    surface.send_commit();
    client.roundtrip(w.display());
    let server = hyperwm_compositor::protocols::layer_shell::PROTO_LAYER_SHELL
        .pin()
        .layers()
        .last()
        .expect("server layer")
        .clone();
    let serial = *serials.borrow().last().expect("a configure");
    layer.send_ack_configure(serial);
    textured.set(true);
    surface.send_damage(0, 0, 100, 50);
    surface.send_commit();
    client.roundtrip(w.display());
    w.dispatch();
    (
        vec![
            Box::new(shell),
            Box::new(surface),
            Box::new(layer),
            Box::new(listener),
        ],
        server,
    )
}

// The review of the session's security: a kiosk program's layer surface that
// asks for the keyboard exclusively would take it, and keep the desktop from
// having it, although nobody works on a kiosk output and no client gets the
// keyboard focus there (docs/KIOSK.md sections 1 and 3).
#[test]
fn a_kiosk_programs_layer_surfaces_never_take_the_keyboard() {
    use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
    use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerSurfaceV1KeyboardInteractivity as Kbi;
    let (w, _desktop, kiosk) = two_outputs("layer-keyboard");
    let ordinary = w.desktop_client();
    let t = ordinary.toplevel(w.display());
    ordinary.map(w.display(), &t);
    assert!(
        focus_state().window() == t.window,
        "the desktop's window has the focus"
    );

    let own = w.kiosk_client("HEADLESS-2");
    let (_objects, server) = mapped_layer(&w, &own, 1);
    let layer = hyperwm_compositor::desktop::state::layer_state::layer_state()
        .layers()
        .last()
        .expect("the layer")
        .clone();
    {
        use hyperwm_compositor::desktop::view::view::IView as _;
        assert!(layer.mapped(), "the layer surface mapped");
    }
    assert!(layer.monitor.get().lock() == kiosk);
    assert_eq!(server.current.borrow().keyboard_interactivity, Kbi::NONE);
    assert!(G_INPUT_MANAGER.pin().exclusive_keyboard_lses.is_empty());
    // (the world has no keyboard device: the desktop-wide focus is what a keyboard would follow)
    assert!(
        focus_state().surface() == t.server_surface,
        "the desktop's window keeps the focus"
    );
    assert!(focus_state().window() == t.window);

    // An ordinary client's request is kept as it is.
    let other = w.desktop_client();
    let (_more, ordinary_server) = mapped_layer(&w, &other, 1);
    assert_eq!(
        ordinary_server.current.borrow().keyboard_interactivity,
        Kbi::EXCLUSIVE
    );
}

/// A popup of `parent` (a toplevel of `client`) that asks for a grab; whether
/// it was dismissed (`popup_done`).
fn grabbing_popup(
    w: &World,
    client: &Client,
    parent: &Toplevel,
) -> (
    Vec<Box<dyn std::any::Any>>,
    std::rc::Rc<std::cell::Cell<bool>>,
) {
    use hyperwm_test_client::client::wayland::{CcWlSeat, CcWlSurface, WL_SEAT_INTERFACE};
    use hyperwm_test_client::client::xdg_shell::{CcXdgPopup, CcXdgPositioner, CcXdgSurface};
    let seat = CcWlSeat::new(client.bind(&WL_SEAT_INTERFACE, 9));
    let positioner =
        CcXdgPositioner::new(client.wm_base.send_create_positioner().expect("positioner"));
    positioner.send_set_size(10, 10);
    positioner.send_set_anchor_rect(0, 0, 1, 1);
    let surface = CcWlSurface::new(client.compositor.send_create_surface().expect("surface"));
    let xdg = CcXdgSurface::new(
        client
            .wm_base
            .send_get_xdg_surface(&surface)
            .expect("xdg_surface"),
    );
    let popup = CcXdgPopup::new(
        xdg.send_get_popup(Some(&parent.xdg), &positioner)
            .expect("get_popup"),
    );
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let d = done.clone();
    popup.set_popup_done(move |_| d.set(true));
    client.roundtrip(w.display());
    popup.send_grab(&seat, 0);
    surface.send_commit();
    client.roundtrip(w.display());
    w.dispatch();
    client.roundtrip(w.display());
    (
        vec![
            Box::new(seat),
            Box::new(positioner),
            Box::new(surface),
            Box::new(xdg),
            Box::new(popup),
        ],
        done,
    )
}

// The review of the session's security: an xdg_popup grab hands the popup the
// keyboard and the pointer. A kiosk program gets neither (docs/KIOSK.md
// sections 2 and 3): its grab is denied and the popup dismissed, as xdg-shell
// says of a denied grab; an ordinary program's grab is taken.
#[test]
fn a_kiosk_programs_popup_grab_is_denied() {
    use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
    let (w, _desktop, _kiosk) = two_outputs("popup-grab");
    let ordinary = w.desktop_client();
    let t = ordinary.toplevel(w.display());
    ordinary.map(w.display(), &t);
    let own = w.kiosk_client("HEADLESS-2");
    let kt = own.toplevel(w.display());
    own.map(w.display(), &kt);
    assert!(is_kiosk_window(&kt.window));

    let (_objects, done) = grabbing_popup(&w, &own, &kt);
    assert!(done.get(), "the kiosk program's popup was dismissed");
    assert!(G_SEAT_MANAGER.pin().seat_grab.get().is_null(), "no grab");
    assert!(
        focus_state().window() == t.window,
        "the desktop's window keeps the focus"
    );

    let (_more, done) = grabbing_popup(&w, &ordinary, &t);
    assert!(!done.get());
    assert!(
        G_SEAT_MANAGER.pin().seat_grab.get().valid(),
        "an ordinary popup grabs"
    );
}

// The review of the session's security: a window hidden by home or in the
// background takes no input (docs/HOME.md section 2.2). A popup grab of it
// would hand its new popup the keyboard (an app in the background could read
// what the user types): the grab is denied and the popup dismissed; once the
// window is back, a grab is taken.
#[test]
fn a_hidden_windows_popup_grab_is_denied() {
    use hyperwm_compositor::home::hidden_state::{self, HiddenReason};
    use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
    let (w, _desktop, _kiosk) = two_outputs("hidden-popup-grab");
    let client = w.desktop_client();
    let t = client.toplevel(w.display());
    client.map(w.display(), &t);
    hidden_state::set_reason(&t.window, HiddenReason::Background, true, false);
    assert!(hidden_state::window_out_of_reach(&t.window));

    let (_objects, done) = grabbing_popup(&w, &client, &t);
    assert!(done.get(), "the hidden window's popup was dismissed");
    assert!(G_SEAT_MANAGER.pin().seat_grab.get().is_null(), "no grab");

    hidden_state::set_reason(&t.window, HiddenReason::Background, false, false);
    let (_more, done) = grabbing_popup(&w, &client, &t);
    assert!(!done.get());
    assert!(G_SEAT_MANAGER.pin().seat_grab.get().valid());
    hidden_state::clear();
}

// The review of the session's security: docs/BACKGROUND.md section 3.1 ("Kiosk outputs"): programs on a kiosk output
// are never sent to the background, napped or frozen, and neither is a process with a kiosk window that also has a
// window on the desktop. The overview's close button then closes such a window as before (no background state for
// it, so HyperDE never naps or freezes the program behind the kiosk output).
#[test]
fn a_kiosk_programs_windows_never_go_to_the_background() {
    use hyperwm_compositor::home::{background, hidden_state};
    let (w, _desktop, _kiosk) = two_outputs("kiosk-background");
    background::set_background_enabled(true);
    // Before any kiosk window: an ordinary window goes to the background and comes back.
    let ordinary = w.desktop_client();
    let t = ordinary.toplevel(w.display());
    ordinary.map(w.display(), &t);
    assert!(background::send_to_background(&t.window));
    assert!(hidden_state::window_in_background(&t.window));
    background::leave_background(&t.window, false);
    assert!(!hidden_state::window_in_background(&t.window));

    let own = w.kiosk_client("HEADLESS-2");
    let main = own.toplevel(w.display());
    own.map(w.display(), &main);
    let dialog = own.toplevel_with_parent(w.display(), Some(&main));
    own.map(w.display(), &dialog);
    assert!(is_kiosk_window(&main.window) && is_kiosk_secondary(&dialog.window));
    for window in [&main.window, &dialog.window] {
        assert!(!background::send_to_background(window));
        assert!(!hidden_state::window_in_background(window));
    }
    // Every client of this test is this process: the ordinary window is now a window of a process with a kiosk
    // window, and stays out of the background as well.
    assert!(!background::send_to_background(&t.window));
    assert!(!hidden_state::window_in_background(&t.window));
    background::reset();
    hidden_state::clear();
}

#[test]
fn the_window_rule_effect_kiosk_sends_a_window_to_the_output() {
    use hyperwm_compositor::desktop::rule::engine::rule_engine;
    use hyperwm_compositor::desktop::rule::rule::{IRule, RULE_PROP_CLASS};
    use hyperwm_compositor::desktop::rule::window_rule::window_rule::WindowRule;
    use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::WINDOW_RULE_EFFECT_KIOSK;
    use hyperwm_utils::memory::make_shared;
    use hyperwm_utils::upcast;

    let (w, desktop, kiosk) = two_outputs("rule");
    let r = make_shared(WindowRule::new("kiosk-x11"));
    r.register_match(RULE_PROP_CLASS, "stats-app");
    r.add_effect(WINDOW_RULE_EFFECT_KIOSK, "HEADLESS-2")
        .expect("the effect");
    rule_engine().register_rule(upcast!(r.clone(), dyn IRule));

    // an ordinary client's window whose class the rule names
    let client = w.desktop_client();
    let named = client.toplevel(w.display());
    named.toplevel.send_set_app_id("stats-app");
    client.roundtrip(w.display());
    client.map(w.display(), &named);
    assert!(is_kiosk_window(&named.window));
    assert!(named.window.monitor.get() == kiosk.downgrade());
    assert!(fullscreen().is_fullscreen(&named.window));

    // a window of another class stays on the desktop
    let other = client.toplevel(w.display());
    other.toplevel.send_set_app_id("splash");
    client.roundtrip(w.display());
    client.map(w.display(), &other);
    assert!(!is_kiosk_window(&other.window));
    assert!(!is_kiosk_secondary(&other.window));
    assert!(other.window.monitor.get() == desktop.downgrade());
    rule_engine().unregister_rule(&upcast!(r, dyn IRule));
}

#[test]
fn the_window_rule_effect_kiosk_none_keeps_a_splash_screen_off_the_output() {
    use hyperwm_compositor::desktop::rule::engine::rule_engine;
    use hyperwm_compositor::desktop::rule::rule::{IRule, RULE_PROP_CLASS};
    use hyperwm_compositor::desktop::rule::window_rule::window_rule::WindowRule;
    use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::WINDOW_RULE_EFFECT_KIOSK;
    use hyperwm_utils::memory::make_shared;
    use hyperwm_utils::upcast;

    let (w, desktop, _kiosk) = two_outputs("splash");
    let r = make_shared(WindowRule::new("kiosk-splash"));
    r.register_match(RULE_PROP_CLASS, "splash");
    r.add_effect(WINDOW_RULE_EFFECT_KIOSK, "none")
        .expect("the effect");
    rule_engine().register_rule(upcast!(r.clone(), dyn IRule));

    // docs/KIOSK.md section 4: the program's first window is a splash screen; a window rule
    // (class) keeps it off the kiosk, so it is shown on the desktop without the focus
    let client = w.kiosk_client("HEADLESS-2");
    let splash = client.toplevel(w.display());
    splash.toplevel.send_set_app_id("splash");
    client.roundtrip(w.display());
    client.map(w.display(), &splash);
    assert!(!is_kiosk_window(&splash.window));
    assert!(is_kiosk_secondary(&splash.window));
    assert!(splash.window.monitor.get() == desktop.downgrade());
    assert!(splash.window.is_floating());
    assert!(!fullscreen().is_fullscreen(&splash.window));
    assert!(focus_state().window() != splash.window);

    // the program's next window is the kiosk window
    let main = client.toplevel(w.display());
    main.toplevel.send_set_app_id("stats-app");
    client.roundtrip(w.display());
    client.map(w.display(), &main);
    assert!(is_kiosk_window(&main.window));
    assert!(fullscreen().is_fullscreen(&main.window));

    // a window of an ordinary desktop client with the same class is unaffected by the rule
    let ordinary = w.desktop_client();
    let plain = ordinary.toplevel(w.display());
    plain.toplevel.send_set_app_id("splash");
    ordinary.roundtrip(w.display());
    ordinary.map(w.display(), &plain);
    assert!(!is_kiosk_window(&plain.window));
    assert!(!is_kiosk_secondary(&plain.window));
    rule_engine().unregister_rule(&upcast!(r, dyn IRule));
}

// ---------------------------------------------------------------------------
// kiosk_exec (section 4)
// ---------------------------------------------------------------------------

fn fast_timing(w: &World) {
    G_KIOSK_MANAGER.pin().set_timing(KioskTiming {
        first_delay: Duration::from_millis(20),
        max_delay: Duration::from_millis(80),
        stable_after: Duration::from_secs(60),
        stop_grace: Duration::from_secs(2),
    });
    let _ = w;
}

fn lines(path: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn kiosk_exec_restarts_the_program_with_a_growing_delay() {
    let w = World::new("exec-restart");
    fast_timing(&w);
    let log = w.dir.join("runs");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(MonitorRule {
        name: "HEADLESS-2".into(),
        kiosk: true,
        // the program prints the display it was given and exits
        kiosk_exec: format!("printf '%s\\n' \"$WAYLAND_DISPLAY\" >> '{}'", log.display()),
        ..MonitorRule::default()
    });
    let _desktop = w.monitor("HEADLESS-1");
    let kiosk = w.monitor("HEADLESS-2");
    let out = G_KIOSK_MANAGER
        .pin()
        .output_for_monitor(&kiosk)
        .expect("output");

    assert!(
        w.run_until(5000, || lines(&log).len() >= 5),
        "the program was started again and again"
    );
    for line in lines(&log) {
        assert_eq!(
            line, "kiosk-HEADLESS-2",
            "the program runs on the output's socket"
        );
    }
    // 20, 40, 80, 80 ms: the delay doubled up to its maximum
    assert_eq!(out.exec.last_delay(), Some(Duration::from_millis(80)));
    assert!(out.exec.starts() >= 5);
    assert_eq!(
        out.exec.command(),
        format!("printf '%s\\n' \"$WAYLAND_DISPLAY\" >> '{}'", log.display())
    );
}

#[test]
fn kiosk_exec_stops_the_program_when_the_output_goes_away() {
    let w = World::new("exec-stop");
    fast_timing(&w);
    let marker = w.dir.join("stopped");
    let started = w.dir.join("started");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(MonitorRule {
        name: "HEADLESS-2".into(),
        kiosk: true,
        kiosk_exec: format!(
            "trap 'echo stopped > \"{m}\"; exit 0' TERM; echo up > \"{s}\"; while :; do sleep 0.05; done",
            m = marker.display(),
            s = started.display()
        ),
        ..MonitorRule::default()
    });
    let _desktop = w.monitor("HEADLESS-1");
    let kiosk = w.monitor("HEADLESS-2");
    let out = G_KIOSK_MANAGER
        .pin()
        .output_for_monitor(&kiosk)
        .expect("output");
    assert!(w.run_until(5000, || started.exists()), "the program runs");
    assert!(out.exec.pid().is_some());
    let starts = out.exec.starts();

    kiosk.on_disconnect(false);
    assert!(out.exec.pid().is_none());
    assert!(
        w.run_until(5000, || marker.exists()),
        "the program got SIGTERM"
    );
    // and nothing restarts it
    w.run_for(300);
    assert_eq!(out.exec.starts(), starts);
    assert!(out.exec.pid().is_none());
}

#[test]
fn kiosk_exec_follows_a_changed_rule() {
    let w = World::new("exec-change");
    fast_timing(&w);
    let first = w.dir.join("first");
    let second = w.dir.join("second");
    w.add_rule(rule("HEADLESS-1"));
    let rule_with = |command: String| MonitorRule {
        name: "HEADLESS-2".into(),
        kiosk: true,
        kiosk_exec: command,
        ..MonitorRule::default()
    };
    w.add_rule(rule_with(format!(
        "echo run >> '{}'; sleep 30",
        first.display()
    )));
    let _desktop = w.monitor("HEADLESS-1");
    let kiosk = w.monitor("HEADLESS-2");
    assert!(w.run_until(5000, || first.exists()));
    let out = G_KIOSK_MANAGER
        .pin()
        .output_for_monitor(&kiosk)
        .expect("output");
    let old_pid = out.exec.pid().expect("running");

    // another program in the rule: the old one stops, the new one starts
    w.add_rule(rule_with(format!(
        "echo run >> '{}'; sleep 30",
        second.display()
    )));
    hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
        .pin()
        .ensure_monitor_status();
    assert!(w.run_until(5000, || second.exists()));
    assert_ne!(out.exec.pid(), Some(old_pid));
    // an empty command stops it for good
    w.add_rule(rule_with(String::new()));
    hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
        .pin()
        .ensure_monitor_status();
    assert!(out.exec.pid().is_none());
    assert!(out.exec.command().is_empty());
}

// ---------------------------------------------------------------------------
// The IPC request and the subcommands (section 4)
// ---------------------------------------------------------------------------

#[test]
fn ipc_lists_the_kiosk_output_with_kiosk_true() {
    let (_w, _desktop, _kiosk) = two_outputs("ipc-monitors");
    let socket = Socket1::new();
    let text = socket.invoke("monitors");
    assert!(text.contains("HEADLESS-1"));
    assert!(text.contains("HEADLESS-2"));
    assert_eq!(text.matches("kiosk: true").count(), 1);
    let json = socket.invoke("j/monitors");
    assert_eq!(json.matches("\"kiosk\": true").count(), 1);
    // with `all` as well
    assert_eq!(
        socket
            .invoke("j/monitors all")
            .matches("\"kiosk\": true")
            .count(),
        1
    );
    // the desktop's workspaces do not list the hidden one
    assert!(!socket.invoke("workspaces").contains("kiosk:"));
    assert!(!socket.invoke("j/workspaces").contains("kiosk:"));
}

#[test]
fn ipc_kiosk_run_stop_and_list() {
    let (w, _desktop, _kiosk) = two_outputs("ipc-kiosk");
    let socket = Socket1::new();

    // list: nothing runs yet
    let list = socket.invoke("kiosk list");
    assert!(list.contains("Kiosk output HEADLESS-2:"));
    assert!(list.contains("socket: kiosk-HEADLESS-2"));
    assert!(list.contains("window: none"));
    assert!(!list.contains("HEADLESS-1"));
    let json = socket.invoke("j/kiosk list");
    assert!(json.contains("\"output\": \"HEADLESS-2\""));
    assert!(json.contains("\"socket\": \"kiosk-HEADLESS-2\""));
    assert!(json.contains("\"window\": null"));

    // run: the socket's name; errors are lines of text
    assert_eq!(socket.invoke("kiosk run HEADLESS-2"), "kiosk-HEADLESS-2");
    assert_eq!(
        socket.invoke("j/kiosk run HEADLESS-2"),
        "{\"output\": \"HEADLESS-2\", \"socket\": \"kiosk-HEADLESS-2\"}"
    );
    assert_eq!(
        socket.invoke("kiosk run HEADLESS-1"),
        "no such kiosk output: HEADLESS-1"
    );
    assert_eq!(socket.invoke("kiosk run"), "kiosk run: an output is needed");
    assert_eq!(
        socket.invoke("kiosk bogus"),
        "kiosk: unknown subcommand bogus"
    );

    // stop: nothing to close, then the window is asked to close
    assert_eq!(
        socket.invoke("kiosk stop HEADLESS-2"),
        "nothing runs on HEADLESS-2"
    );
    let client = w.kiosk_client("HEADLESS-2");
    let t = client.toplevel(w.display());
    client.map(w.display(), &t);
    let list = socket.invoke("kiosk list");
    assert!(list.contains(&format!("window: 0x{:x}", t.window.addr())));
    assert!(list.contains("clients: 1"));
    assert_eq!(socket.invoke("kiosk stop HEADLESS-2"), "ok");
    client.roundtrip(w.display());
    assert_eq!(
        t.closes.get(),
        1,
        "the program's toplevel got xdg_toplevel.close"
    );
    // the client's reply to the list
    assert!(socket.invoke("j/kiosk list").contains("\"class\""));
}

/// The `hyperwm kiosk` subcommands against a real socket1 in a private
/// instance directory.
#[test]
fn the_hyperwm_kiosk_subcommands_talk_to_socket1() {
    use hyperwm_compositor::compositor::G_COMPOSITOR;
    use hyperwm_compositor::ipc::s1::s1::sock;
    use std::process::{Command, Stdio};

    let (w, _desktop, _kiosk) = two_outputs("subcommand");
    // short names: the socket's path must fit a sockaddr_un (108 bytes) below
    // a target directory of any usual length
    let runtime = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ksc");
    let _ = std::fs::remove_dir_all(&runtime);
    let instance = runtime.join("hyperwm").join("sig");
    std::fs::create_dir_all(&instance).expect("instance directory");
    G_COMPOSITOR
        .pin()
        .instance_path
        .set(instance.to_str().expect("utf-8 path").to_string());
    sock().set(Socket1::create());

    let hyperwm = env!("CARGO_BIN_EXE_hyperwm");
    // runs the subcommand while the server pumps; its output and status
    let run = |args: &[&str]| -> (i32, String, String) {
        let mut child = Command::new(hyperwm)
            .args(args)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("HYPERWM_INSTANCE_SIGNATURE", "sig")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the hyperwm binary");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let status = loop {
            w.display().get_event_loop().dispatch(5).expect("dispatch");
            w.display().flush_clients();
            if let Some(status) = child.try_wait().expect("wait") {
                break status;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the subcommand finished"
            );
        };
        let out = child.wait_with_output().expect("output");
        (
            status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // list
    let (code, stdout, _) = run(&["kiosk", "list"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("Kiosk output HEADLESS-2:"), "{stdout}");
    let (code, stdout, _) = run(&["kiosk", "list", "--json"]);
    assert_eq!(code, 0);
    assert!(
        stdout.contains("\"socket\": \"kiosk-HEADLESS-2\""),
        "{stdout}"
    );

    // run: the program starts with the output's socket as its display, the caller's environment kept
    let out_file = w.dir.join("run-output");
    let script = format!(
        "printf '%s %s' \"$WAYLAND_DISPLAY\" \"$KIOSK_TEST_VALUE\" > '{}'",
        out_file.display()
    );
    let mut child = Command::new(hyperwm)
        .args(["kiosk", "run", "HEADLESS-2", "--", "/bin/sh", "-c", &script])
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("HYPERWM_INSTANCE_SIGNATURE", "sig")
        .env("KIOSK_TEST_VALUE", "kept")
        .spawn()
        .expect("the hyperwm binary");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        w.display().get_event_loop().dispatch(5).expect("dispatch");
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        assert!(std::time::Instant::now() < deadline, "the program ran");
    };
    assert!(status.success());
    assert_eq!(
        std::fs::read_to_string(&out_file).unwrap(),
        "kiosk-HEADLESS-2 kept"
    );

    // errors: an unknown output, a missing program, a missing subcommand
    let (code, _, stderr) = run(&["kiosk", "run", "HEADLESS-1", "--", "/bin/true"]);
    assert_eq!(code, 1);
    assert!(
        stderr.contains("no such kiosk output: HEADLESS-1"),
        "{stderr}"
    );
    let (code, _, stderr) = run(&["kiosk", "run", "HEADLESS-2"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("usage: hyperwm kiosk run"), "{stderr}");
    let (code, _, stderr) = run(&["kiosk", "run", "HEADLESS-2", "--", "/nonexistent/program"]);
    assert_eq!(code, 127);
    assert!(stderr.contains("cannot run"), "{stderr}");
    let (code, _, stderr) = run(&["kiosk", "stop", "HEADLESS-2"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("nothing runs on HEADLESS-2"), "{stderr}");
    let (code, _, _) = run(&["kiosk"]);
    assert_eq!(code, 2);

    // stop with a window: the toplevel is asked to close
    let client = w.kiosk_client("HEADLESS-2");
    let t = client.toplevel(w.display());
    client.map(w.display(), &t);
    let (code, _, _) = run(&["kiosk", "stop", "HEADLESS-2"]);
    assert_eq!(code, 0);
    client.roundtrip(w.display());
    assert_eq!(t.closes.get(), 1);
    sock().reset();
}

// ---------------------------------------------------------------------------
// The idle policy (section 5)
// ---------------------------------------------------------------------------

#[test]
fn the_kiosk_output_turns_off_and_on_with_the_desktop() {
    let (_w, desktop, kiosk) = two_outputs("idle");
    assert!(kiosk.dpms_status.get());
    desktop.set_dpms(false);
    assert!(
        !kiosk.dpms_status.get(),
        "the kiosk output follows the desktop off"
    );
    desktop.set_dpms(true);
    assert!(kiosk.dpms_status.get(), "and on");
}

#[test]
fn a_kiosk_output_that_appears_while_the_desktop_is_off_starts_off() {
    let w = World::new("idle-late");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(kiosk_rule("HEADLESS-2"));
    let desktop = w.monitor("HEADLESS-1");
    desktop.set_dpms(false);
    let kiosk = w.monitor("HEADLESS-2");
    assert!(!kiosk.dpms_status.get());
}

// ---------------------------------------------------------------------------
// The lock (section 5)
// ---------------------------------------------------------------------------

#[test]
fn the_kiosk_output_is_black_while_the_session_is_locked() {
    let (_w, desktop, kiosk) = two_outputs("lock");
    assert!(!blanked(&kiosk));
    // the desktop's output is never blanked by the kiosk code
    assert!(!blanked(&desktop));

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    assert!(blanked(&kiosk), "locked: the kiosk output shows black only");
    assert!(!blanked(&desktop));

    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    assert!(!blanked(&kiosk), "unlocked: it shows its program again");
}

#[test]
fn the_kiosk_output_may_stay_on_through_the_lock_by_rule() {
    let w = World::new("lock-exception");
    w.add_rule(rule("HEADLESS-1"));
    w.add_rule(MonitorRule {
        name: "HEADLESS-2".into(),
        kiosk: true,
        kiosk_over_lock: true,
        ..MonitorRule::default()
    });
    let _desktop = w.monitor("HEADLESS-1");
    let kiosk = w.monitor("HEADLESS-2");
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(
        !blanked(&kiosk),
        "the exception is the rule's option, off by default"
    );
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn the_lock_does_not_wait_for_the_kiosk_output() {
    // the shell's lock covers the desktop's outputs; the kiosk output is no output the lock protocol waits for
    let (_w, _desktop, _kiosk) = two_outputs("lock-wait");
    assert_eq!(monitor_state().monitors().len(), 1);
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}
