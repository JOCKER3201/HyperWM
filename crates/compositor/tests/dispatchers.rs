// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit dispatchers) of the
// dispatcher registry (crate::config::dispatchers::registry), the built-in
// dispatchers in the classic syntax (crate::config::dispatchers::builtins)
// and the actions of src/config/shared/actions that run
// before fleet Desktop (crate::config::shared::actions::config_actions).
// Expected values are the error texts, levels and codes,
// which paths succeed without a window, monitor or workspace, and the
// action state. Nothing here touches the session: options come from the
// option table's defaults through a test population hook, the compositor is
// a private wl_display, and the one spawned process writes a file under the
// target directory.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{ConfigData, ConfigSlot, set_populate_hook};
use hyperwm_compositor::config::dispatchers::builtins::{register_builtins, run_builtin};
use hyperwm_compositor::config::dispatchers::registry::{
    DispatcherFn, DispatcherOrigin, DispatcherRegistry, registry,
};
use hyperwm_compositor::config::shared::actions::config_actions::{
    self as ca, ActionErrorCode, ActionErrorLevel, TogglableAction,
};
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::keybinds::bind::{Bind, BindMetadata, BindResult, ExtraBindArgs};
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybind_mgr};
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_config::dispatchers::DISPATCHERS;
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_utils::memory::{dynamic_pointer_cast, make_unique};
use hyperwm_wayland_server::Display;

/// Installs a population hook that serves every option of the table with
/// its default (a stand-in for the configuration manager, which is
/// config-manager's and reads the Lua files).
fn install_default_options() {
    let values = config_values();
    set_populate_hook(Some(Rc::new(move |name: &str| {
        let v = values.iter().find(|v| v.name() == name)?;
        let data = if let Some(b) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
            ConfigData::Bool(b.default_val())
        } else if let Some(i) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
            ConfigData::Int(i.default_val())
        } else if let Some(c) = dynamic_pointer_cast::<ColorValue, _>(v).try_deref() {
            ConfigData::Int(c.default_val())
        } else if let Some(f) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
            ConfigData::Float(f.default_val())
        } else if let Some(s) = dynamic_pointer_cast::<StringValue, _>(v).try_deref() {
            ConfigData::String(s.default_val())
        } else {
            panic!("the dispatcher tests read no option of {name}'s type");
        };
        Some(ConfigSlot::shared(data, false))
    })));
}

/// A registry with the built-ins, options from the table's defaults and a
/// fresh action state.
fn builtins() -> DispatcherRegistry {
    install_default_options();
    ca::reset_state();
    let r = DispatcherRegistry::default();
    register_builtins(&r);
    r
}

fn ok() -> DispatchResult {
    DispatchResult::default()
}

fn failed(error: &str) -> DispatchResult {
    DispatchResult {
        success: false,
        error: error.to_string(),
        ..Default::default()
    }
}

fn released(mut r: DispatchResult) -> DispatchResult {
    r.request_release = true;
    r
}

fn echo(tag: &'static str, log: Rc<RefCell<Vec<String>>>) -> DispatcherFn {
    Rc::new(move |arg: &str| {
        log.borrow_mut().push(format!("{tag}:{arg}"));
        DispatchResult::default()
    })
}

// ---- the registry ----

#[test]
fn registry_register_and_dispatch() {
    let r = DispatcherRegistry::default();
    let log = Rc::new(RefCell::new(Vec::new()));
    assert_eq!(
        r.register("zeta", echo("z", log.clone()), DispatcherOrigin::Builtin),
        Ok(())
    );
    assert_eq!(
        r.register("alpha", echo("a", log.clone()), DispatcherOrigin::Shell),
        Ok(())
    );
    assert!(r.contains("zeta") && r.contains("alpha") && !r.contains("beta"));
    assert_eq!(r.names(), vec!["alpha".to_string(), "zeta".to_string()]);
    assert_eq!(r.origin("alpha"), Some(DispatcherOrigin::Shell));
    assert_eq!(r.origin("beta"), None);

    assert_eq!(r.dispatch("alpha", "x y"), ok());
    assert_eq!(r.dispatch("zeta", ""), ok());
    assert_eq!(*log.borrow(), vec!["a:x y".to_string(), "z:".to_string()]);
}

#[test]
fn registry_collisions_and_removal() {
    let r = DispatcherRegistry::default();
    let log = Rc::new(RefCell::new(Vec::new()));
    r.register("one", echo("1", log.clone()), DispatcherOrigin::Builtin)
        .unwrap();
    assert_eq!(
        r.register("one", echo("2", log.clone()), DispatcherOrigin::Shell),
        Err("dispatcher \"one\" is already registered".to_string())
    );
    // The first one stays.
    r.dispatch("one", "a");
    assert_eq!(*log.borrow(), vec!["1:a".to_string()]);

    assert_eq!(r.unregister("one"), Ok(()));
    assert!(!r.contains("one"));
    assert_eq!(
        r.unregister("one"),
        Err("dispatcher \"one\" is not registered".to_string())
    );
}

#[test]
fn registry_unknown_name_error_text() {
    let r = DispatcherRegistry::default();
    // KeybindManager's text for an unknown dispatcher.
    assert_eq!(
        r.dispatch("frobnicate", "x"),
        failed("Invalid dispatcher, requested \"frobnicate\" does not exist")
    );
}

#[test]
fn registry_shell_origin_dropped() {
    let r = builtins();
    let log = Rc::new(RefCell::new(Vec::new()));
    r.register(
        "shell.one",
        echo("s1", log.clone()),
        DispatcherOrigin::Shell,
    )
    .unwrap();
    r.register(
        "shell.two",
        echo("s2", log.clone()),
        DispatcherOrigin::Shell,
    )
    .unwrap();
    let before = r.names().len();
    r.unregister_origin(DispatcherOrigin::Shell);
    assert_eq!(r.names().len(), before - 2);
    assert!(!r.contains("shell.one") && !r.contains("shell.two"));
    for d in DISPATCHERS {
        assert!(
            r.contains(d.name),
            "{} was dropped with the shell's dispatchers",
            d.name
        );
    }
}

#[test]
fn registry_reentrant_registration_during_dispatch() {
    let r = Rc::new(DispatcherRegistry::default());
    let log = Rc::new(RefCell::new(Vec::new()));

    // A dispatcher that registers another one and removes itself while it
    // runs (the function is cloned out of the map before it runs).
    let weak = Rc::downgrade(&r);
    let inner_log = log.clone();
    let f: DispatcherFn = Rc::new(move |arg: &str| {
        let r = weak.upgrade().unwrap();
        r.register(
            "spawned",
            echo("spawned", inner_log.clone()),
            DispatcherOrigin::Shell,
        )
        .unwrap();
        r.unregister("bootstrap").unwrap();
        inner_log.borrow_mut().push(format!("bootstrap:{arg}"));
        assert!(!r.contains("bootstrap"));
        r.dispatch("spawned", "inner")
    });
    r.register("bootstrap", f, DispatcherOrigin::Shell).unwrap();

    assert_eq!(r.dispatch("bootstrap", "go"), ok());
    assert_eq!(
        *log.borrow(),
        vec!["bootstrap:go".to_string(), "spawned:inner".to_string()]
    );
    assert!(r.contains("spawned"));
    assert!(!r.contains("bootstrap"));
    assert!(!r.dispatch("bootstrap", "").success);
}

#[test]
fn registry_is_per_thread_singleton() {
    let a = registry();
    let b = registry();
    assert!(a == b);
    let log = Rc::new(RefCell::new(Vec::new()));
    a.register("t", echo("t", log), DispatcherOrigin::Shell)
        .unwrap();
    assert!(b.contains("t"));
    std::thread::spawn(|| assert!(!registry().contains("t")))
        .join()
        .unwrap();
}

// ---- the built-in table ----

#[test]
fn builtins_register_the_whole_table() {
    let r = builtins();
    let names: Vec<&str> = DISPATCHERS.iter().map(|d| d.name).collect();
    assert_eq!(r.names().len(), names.len());
    for name in names {
        assert_eq!(r.origin(name), Some(DispatcherOrigin::Builtin), "{name}");
    }
    // Registering twice keeps the first set (and does not panic).
    register_builtins(&r);
    assert_eq!(r.names().len(), DISPATCHERS.len());
}

#[test]
fn builtins_parse_errors() {
    let r = builtins();
    assert_eq!(
        r.dispatch("movefocus", "north"),
        failed("movefocus: invalid direction \"north\" (expected left/right/up/down)")
    );
    assert_eq!(
        r.dispatch("killactive", "now"),
        failed("killactive: expected no argument, got \"now\"")
    );
    assert_eq!(
        r.dispatch("signal", "kill"),
        failed("signal: 'signal': expected number, got \"kill\"")
    );
    assert_eq!(
        r.dispatch("sendkeystate", "SUPER,Q,held"),
        failed("sendkeystate: 'state' must be \"down\", \"up\", or \"repeat\"")
    );
    assert_eq!(
        run_builtin("nope", ""),
        failed("Invalid dispatcher, requested \"nope\" does not exist")
    );
}

// ---- built-ins that work without the desktop ----

fn marker_path(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("dispatchers");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn wait_for(p: &std::path::Path) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if p.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn builtin_exec_and_execr() {
    let r = builtins();

    let m1 = marker_path("exec");
    assert_eq!(
        r.dispatch("exec", &format!("touch '{}'", m1.display())),
        ok()
    );
    assert!(wait_for(&m1), "exec did not run its command");

    let m2 = marker_path("execr");
    assert_eq!(
        r.dispatch("execr", &format!("touch '{}'", m2.display())),
        ok()
    );
    assert!(wait_for(&m2), "execr did not run its command");

    // dsp_execCmd: an empty process string.
    assert_eq!(r.dispatch("exec", ""), failed("Invalid process string"));
    // Executor::spawn_with_rules: an unterminated rule list is a parse error.
    assert_eq!(
        r.dispatch("exec", "[float kitty"),
        failed("exec: unterminated rule list, expected ']'")
    );
    let _ = std::fs::remove_file(m1);
    let _ = std::fs::remove_file(m2);
}

#[test]
fn builtin_submap() {
    let r = builtins();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    let _l = bus()
        .events
        .keybinds
        .submap
        .listen(move |m: &String| s.borrow_mut().push(m.clone()));

    // No keybind manager before fleet Desktop: no submap is registered.
    assert_eq!(
        r.dispatch("submap", "resize"),
        failed("Cannot set submap resize, submap doesn't exist (wasn't registered!)")
    );
    assert!(seen.borrow().is_empty());

    keybind_mgr().set(make_unique(KeybindManager::new()));
    let bind = Bind::make(
        vec!["SUPER".into(), "R".into()],
        0,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".into(),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    keybind_mgr().pin().add_bind(bind);

    assert_eq!(r.dispatch("submap", "resize"), ok());
    assert_eq!(ca::state().current_submap.get(), "resize");
    assert_eq!(
        r.dispatch("submap", "other"),
        failed("Cannot set submap other, submap doesn't exist (wasn't registered!)")
    );
    assert_eq!(ca::state().current_submap.get(), "resize");

    assert_eq!(r.dispatch("submap", "reset"), ok());
    assert_eq!(ca::state().current_submap.get(), "");
    assert_eq!(r.dispatch("submap", "resize"), ok());
    assert_eq!(r.dispatch("submap", ""), ok());
    assert_eq!(
        *seen.borrow(),
        vec![
            "resize".to_string(),
            String::new(),
            "resize".to_string(),
            String::new()
        ]
    );
    keybind_mgr().reset();
}

/// A compositor that is not started, with a private wl_display.
fn test_compositor() -> Display {
    let display = Display::create().expect("wl_display_create");
    let c = Compositor::new(true);
    c.wl_display.set(Some(display.clone()));
    G_COMPOSITOR.set(make_unique(c));
    display
}

#[test]
fn builtin_exit() {
    let r = builtins();
    let _display = test_compositor();
    let exits = Rc::new(Cell::new(0));
    let e = exits.clone();
    let _l = bus().events.exit.listen(move |_| e.set(e.get() + 1));

    // Final requests pending: the event goes out, the stop waits.
    G_COMPOSITOR.pin().final_requests.set(true);
    assert_eq!(r.dispatch("exit", ""), ok());
    assert_eq!(exits.get(), 1);
    assert!(!G_COMPOSITOR.pin().is_shutting_down.get());

    G_COMPOSITOR.pin().final_requests.set(false);
    assert_eq!(r.dispatch("exit", ""), ok());
    assert_eq!(exits.get(), 2);
    assert!(G_COMPOSITOR.pin().is_shutting_down.get());

    G_COMPOSITOR.reset();
}

#[test]
fn builtin_reloadconfig_without_manager() {
    let r = builtins();
    assert_eq!(
        r.dispatch("reloadconfig", ""),
        failed("Cannot trigger a reload while the config is already loading!")
    );
}

#[test]
fn builtin_noop_event_global_and_friends() {
    let r = builtins();
    assert_eq!(r.dispatch("noop", ""), ok());
    assert_eq!(r.dispatch("event", "hello world"), ok());
    assert_eq!(r.dispatch("forcerendererreload", ""), ok());
    assert_eq!(r.dispatch("forceidle", "5"), ok());
    assert_eq!(r.dispatch("releaseinputcapture", ""), ok());
    assert_eq!(r.dispatch("movecursor", "10 20"), ok());
    assert_eq!(r.dispatch("toggleswallow", ""), ok());
    // dsp_global answers through request_bind_release.
    assert_eq!(r.dispatch("global", "app:shortcut"), released(ok()));
    assert_eq!(r.dispatch("global", "no-colon"), released(ok()));
}

#[test]
fn builtin_dpms_through_fleet() {
    let r = builtins();
    // No monitor exists before fleet Desktop: every form succeeds and
    // changes nothing; an unknown monitor means all monitors (dsp_dpms).
    for arg in ["", "on", "off", "toggle", "off DP-1"] {
        assert_eq!(r.dispatch("dpms", arg), ok(), "dpms {arg}");
    }
    assert!(ca::dpms(TogglableAction::Toggle, None).is_ok());
}

#[test]
fn builtin_layoutmsg_without_monitor() {
    let r = builtins();
    // the layout manager's layout_msg without a focused monitor.
    assert_eq!(
        r.dispatch("layoutmsg", "togglesplit"),
        failed("No monitor, can't find ws to target")
    );
}

#[test]
fn builtins_without_a_window() {
    let r = builtins();
    // the extraction finds no window: a silent success.
    for (name, arg) in [
        ("killactive", ""),
        ("forcekillactive", ""),
        ("closewindow", "class:kitty"),
        ("killwindow", "class:kitty"),
        ("signal", "9"),
        ("signalwindow", "class:kitty,0"),
        ("togglefloating", ""),
        ("setfloating", "class:kitty"),
        ("settiled", ""),
        ("pseudo", "enable"),
        ("pin", ""),
        ("fullscreen", ""),
        ("fullscreen", "1"),
        ("fullscreenstate", "2 2 set"),
        ("movetoworkspace", "3"),
        ("movetoworkspacesilent", "3,class:kitty"),
        ("movewindow", "l"),
        ("swapwindow", "r"),
        ("togglegroup", ""),
        ("changegroupactive", "f"),
        ("changegroupactive", "2"),
        ("movecursortocorner", "7"),
        ("resizeactive", "10 10"),
        ("moveactive", "exact 0 0"),
        ("resizewindowpixel", "exact 0 0,class:x"),
        ("movewindowpixel", "1 1,class:x"),
        ("cyclenext", "prev tiled"),
        ("tagwindow", "+work"),
        ("cleartags", ""),
        ("swapnext", "prev"),
        ("alterzorder", "sideways"),
        ("bringactivetotop", ""),
        ("setprop", "active opacity 0.5"),
        ("moveintogroup", "l"),
        ("moveoutofgroup", ""),
        ("movewindoworgroup", "d"),
        ("moveintoorcreategroup", "u"),
        ("denywindowfromgroup", "on"),
        ("movefocus", "l"),
    ] {
        assert_eq!(r.dispatch(name, arg), ok(), "{name} {arg}");
    }
}

#[test]
fn builtins_without_a_window_report_errors() {
    let r = builtins();
    assert_eq!(
        r.dispatch("centerwindow", ""),
        failed("No floating window found")
    );
    assert_eq!(
        r.dispatch("lockactivegroup", "lock"),
        failed("No window found")
    );
    assert_eq!(
        r.dispatch("movegroupwindow", "b"),
        failed("No window found")
    );
    assert_eq!(
        r.dispatch("focusurgentorlast", ""),
        failed("Window not found")
    );
    assert_eq!(
        r.dispatch("focuscurrentorlast", ""),
        failed("History too short")
    );
    // dsp_fullscreenWindowWithAction: no target for set and unset.
    assert_eq!(
        r.dispatch("fullscreen", "1 set"),
        failed("fullscreen: no target")
    );
    assert_eq!(
        r.dispatch("fullscreen", "unset"),
        failed("fullscreen: no target")
    );
    // Selectors that find no window.
    assert_eq!(
        r.dispatch("focuswindow", "class:kitty"),
        failed("focuswindow: window not found")
    );
    assert_eq!(
        r.dispatch("pass", "class:obs"),
        failed("pass: window not found")
    );
    assert_eq!(
        r.dispatch("swapwindow", "class:firefox"),
        failed("swapwindow: target window not found")
    );
}

#[test]
fn builtins_without_monitors_or_workspaces() {
    let r = builtins();
    // resolve_workspace_for_change finds no focused monitor: change_workspace(None).
    assert_eq!(r.dispatch("workspace", "1"), failed("Invalid workspace"));
    assert_eq!(
        r.dispatch("focusworkspaceoncurrentmonitor", "1"),
        failed("Bad workspace")
    );
    assert_eq!(
        r.dispatch("focusmonitor", "DP-1"),
        failed("focusmonitor: monitor not found")
    );
    assert_eq!(
        r.dispatch("movewindow", "mon:DP-1"),
        failed("Invalid monitor / monitor doesn't exist")
    );
    // "special:term" resolves; with no focused monitor nothing creates it
    // (updated by workspaces: the resolver no longer refuses every input).
    assert_eq!(
        r.dispatch("togglespecialworkspace", "term"),
        failed("Could not resolve special workspace")
    );
    assert_eq!(
        r.dispatch("renameworkspace", "3 web"),
        failed("renameworkspace: no such workspace")
    );
    assert_eq!(
        r.dispatch("changeworkspaceid", "3 4"),
        failed("changeworkspaceid: no such workspace")
    );
    // "3" resolves to a valid target that no workspace has (updated by workspaces).
    assert_eq!(
        r.dispatch("moveworkspacetomonitor", "3 DP-1"),
        failed("Workspace not found")
    );
    assert_eq!(
        r.dispatch("movecurrentworkspacetomonitor", "DP-1"),
        failed("Monitor not found")
    );
    assert_eq!(
        r.dispatch("swapactiveworkspaces", "DP-1 DP-2"),
        failed("Monitor not found")
    );
}

#[test]
fn builtins_keys_without_a_keyboard() {
    let r = builtins();
    // Keybinds::Resolver: a keysym needs a keyboard.
    assert_eq!(
        r.dispatch("sendshortcut", "SUPER,Q"),
        failed("sendshortcut: no keyboard")
    );
    assert_eq!(
        r.dispatch("sendshortcut", ",mouse:100"),
        failed("sendshortcut: invalid mouse button")
    );
    // A keycode resolves; passing it needs a keyboard (dsp_sendShortcut
    // requests the release whatever the action answers).
    assert_eq!(
        r.dispatch("sendshortcut", "SUPER,code:24"),
        released(failed("No keyboard connected"))
    );
    assert_eq!(
        r.dispatch("sendshortcut", "SUPER,24"),
        released(failed("No keyboard connected"))
    );
    // A mouse button needs no keyboard (and no seat before fleet Desktop).
    assert_eq!(r.dispatch("sendshortcut", ",mouse:272"), released(ok()));

    ca::state().pass_pressed.set(-1);
    assert_eq!(
        r.dispatch("sendkeystate", "SUPER,code:24,down"),
        failed("No keyboard connected")
    );
    assert_eq!(r.dispatch("sendkeystate", ",mouse:273,repeat"), ok());
    // send_key_state restores the pass state.
    assert_eq!(ca::state().pass_pressed.get(), -1);
}

#[test]
fn builtin_mouse_binds() {
    let r = builtins();
    // Released (or dynamic): ends a drag, if any.
    ca::state().pass_pressed.set(0);
    assert_eq!(r.dispatch("mouse", "movewindow"), released(ok()));
    // Pressed with nothing under the cursor: the event passes on.
    ca::state().pass_pressed.set(1);
    let mut passed = released(ok());
    passed.pass_event = true;
    assert_eq!(r.dispatch("mouse", "movewindow"), passed);
    assert_eq!(r.dispatch("mouse", "resizewindow 1"), passed);
}

#[test]
fn request_bind_release_inside_a_bind() {
    let r = builtins();
    let state = ca::state();
    state.bind_invocation_depth.set(1);
    state.pass_pressed.set(1);
    assert!(!state.request_bind_release.get());
    assert!(r.dispatch("global", "app:sc").request_release);
    assert!(state.request_bind_release.get());

    // Outside a bind the flag stays as it was.
    ca::reset_state();
    assert!(r.dispatch("global", "app:sc").request_release);
    assert!(!ca::state().request_bind_release.get());
}

#[test]
fn builtin_group_locks() {
    let r = builtins();
    assert!(!window_state().groups_locked());
    assert_eq!(r.dispatch("lockgroups", "lock"), ok());
    assert!(window_state().groups_locked());
    // binds:ignore_group_lock is off: move_out_of_group refuses.
    assert_eq!(r.dispatch("moveoutofgroup", ""), failed("Groups locked"));
    assert_eq!(r.dispatch("moveintogroup", "l"), ok());
    assert_eq!(r.dispatch("lockgroups", "toggle"), ok());
    assert!(!window_state().groups_locked());
    assert_eq!(r.dispatch("lockgroups", ""), ok());
    assert!(window_state().groups_locked());
    assert_eq!(r.dispatch("lockgroups", "unlock"), ok());
    assert!(!window_state().groups_locked());
}

// ---- the actions directly ----

#[test]
fn actions_error_levels_and_codes() {
    install_default_options();
    ca::reset_state();

    let e = ca::lock_group(TogglableAction::Toggle, None).unwrap_err();
    assert_eq!(
        (e.level, e.code),
        (ActionErrorLevel::Info, ActionErrorCode::NoTarget)
    );

    let e = ca::change_workspace(Default::default()).unwrap_err();
    assert_eq!(e.message, "Invalid workspace");
    assert_eq!(
        (e.level, e.code),
        (ActionErrorLevel::Warning, ActionErrorCode::NoTarget)
    );

    let e = ca::focus_monitor(Default::default()).unwrap_err();
    assert_eq!(
        (e.message.as_str(), e.level, e.code),
        (
            "Bad monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget
        )
    );

    let e = ca::toggle_special(Default::default()).unwrap_err();
    assert_eq!(e.message, "Bad special workspace");

    let e = ca::rename_workspace(Default::default(), "x").unwrap_err();
    assert_eq!(e.message, "Bad workspace");

    let e = ca::move_to_monitor(Default::default(), Default::default()).unwrap_err();
    assert_eq!(e.message, "Bad workspace");

    let e = ca::layout_message("x").unwrap_err();
    assert_eq!(
        (e.level, e.code),
        (ActionErrorLevel::Error, ActionErrorCode::NoTarget)
    );

    // An error result with a message: error level, unknown code.
    let e = ca::set_submap("nope").unwrap_err();
    assert_eq!(
        (e.level, e.code),
        (ActionErrorLevel::Error, ActionErrorCode::Unknown)
    );

    let e = ca::move_into_or_create_group(Direction::Default, None).unwrap_err();
    assert_eq!(
        e.message,
        "Cannot move into or create group in direction , unsupported direction. Supported: l,r,u/t,d/b"
    );

    let e = ca::focus_current_or_last().unwrap_err();
    assert_eq!(
        (e.level, e.code),
        (ActionErrorLevel::Info, ActionErrorCode::NotFound)
    );

    // The window comes first: without one, range checks are not reached.
    assert!(ca::signal_window(99, None).is_ok());
    assert!(ca::move_cursor_to_corner(9, None).is_ok());
    assert!(ca::resize(Default::default(), false, None).is_ok());
    assert!(ca::alter_z_order("sideways", None).is_ok());
    assert!(ca::set_prop("bogus", "1", None).is_ok());

    // Swapping two monitors that are the same one (both absent) is "Bad monitor".
    assert_eq!(
        ca::swap_active_workspaces(Default::default(), Default::default())
            .unwrap_err()
            .message,
        "Bad monitor"
    );
}

#[test]
fn actions_state_defaults() {
    ca::reset_state();
    let s = ca::state();
    assert_eq!(s.pass_pressed.get(), -1);
    assert_eq!(s.bind_invocation_depth.get(), 0);
    assert!(!s.request_bind_release.get());
    assert_eq!(s.last_code.get(), 0);
    assert_eq!(s.last_mouse_code.get(), 0);
    assert_eq!(s.time_last_ms.get(), 0);
    assert_eq!(s.current_submap.get(), "");
}
