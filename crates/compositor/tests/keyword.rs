// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit keyword): the request `keyword` and the runtime layer of
// the configuration manager (src/config/runtime.rs, the section "Runtime
// layer" of src/config/manager.rs) on private Lua files (tests/lua_env).
// Requests go through `Socket1::invoke`. Expected values come from the
// classic value forms, HyperWM's option table and the list layout of
// hyperwm-config; the drop rules of the runtime layer are SPEC 3.3.

mod lua_env;

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::keybinds::manager::mgr as keybinds_mgr;
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_utils::memory::{Pinned, Up};
use lua_env::{LuaEnv, TIMEOUT, wait_until};

/// The reply of `request`.
fn ask(request: &str) -> String {
    Socket1::new().invoke(request)
}

/// Waits until the manager has reloaded `n` times (a file change seen by the
/// watcher, which this thread drives).
fn wait_for_reloads(m: &LuaConfigManager, n: u64) -> bool {
    wait_until(TIMEOUT, || {
        m.poll_watcher(std::time::Instant::now());
        m.reload_count() >= n
    })
}

/// The private Lua files with the user's main file, and the manager started
/// as the compositor starts it.
struct Setup {
    env: LuaEnv,
    manager: Option<Pinned<LuaConfigManager>>,
}

impl Setup {
    /// `main` is the user's `hyperwm.lua`; a file of its own keeps the
    /// skeleton rule out of the test.
    fn new(tag: &str, main: &str) -> Setup {
        let env = LuaEnv::new(tag);
        env.write_main(&format!(
            "hyperwm.config{{ general = {{ border_size = 1 }} }}\n{main}"
        ));
        let manager = Some(env.start());
        Setup { env, manager }
    }

    fn m(&self) -> &LuaConfigManager {
        self.manager.as_ref().expect("the manager")
    }

    /// Replaces the user's main file (the part after the fixed first line).
    fn rewrite(&self, main: &str) {
        self.env.write_main(&format!(
            "hyperwm.config{{ general = {{ border_size = 1 }} }}\n{main}"
        ));
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.manager = None;
        set_mgr(Up::null());
        hyperwm_compositor::lua::reset_engine();
    }
}

/// A dispatcher that records its arguments.
fn recording_dispatcher(name: &str) -> Rc<RefCell<Vec<String>>> {
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let sink = seen.clone();
    let _ = registry().unregister(name);
    registry()
        .register(
            name,
            Rc::new(move |arg: &str| {
                sink.borrow_mut().push(arg.to_string());
                DispatchResult {
                    success: true,
                    ..DispatchResult::default()
                }
            }),
            DispatcherOrigin::Builtin,
        )
        .expect("register");
    seen
}

/// Fires the binds whose key string is `keys` (the bind's own callback, as
/// the keybind manager runs it on a key press); returns how many fired.
fn fire(keys: &str) -> usize {
    let binds = keybinds_mgr().pin().registry().binds();
    let mut n = 0;
    for b in binds {
        if b.metadata().display_key == keys {
            b.invoke();
            n += 1;
        }
    }
    n
}

fn bind_count(keys: &str) -> usize {
    // no keybind manager: no bind was ever registered
    let Some(kb) = keybinds_mgr().try_pin() else {
        return 0;
    };
    kb.registry()
        .binds()
        .iter()
        .filter(|b| b.metadata().display_key == keys)
        .count()
}

#[test]
fn keyword_option_takes_effect_and_shows_in_getoption() {
    let t = Setup::new("kw-option", "");
    assert_eq!(ask("getoption decoration:rounding"), "int: 0\nset: false");
    assert_eq!(ask("keyword decoration:rounding 8"), "ok");
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 8);
    assert_eq!(ask("getoption decoration:rounding"), "int: 8\nset: true");
    // CSS-style gaps in the classic form
    assert_eq!(ask("keyword general:gaps_in 3 6"), "ok");
    let gaps = ask("getoption general:gaps_in");
    assert!(gaps.contains("3 6 3 6"), "{gaps}");
    // a colour
    assert_eq!(
        ask("keyword general:col.active_border rgba(33ccffee)"),
        "ok"
    );
    // the runtime layer never writes to the files
    assert!(
        !std::fs::read_to_string(t.env.main_file())
            .expect("the main file")
            .contains("rounding")
    );
    assert!(!t.env.module_dir().exists());
    assert_eq!(
        t.m().runtime_option("decoration:rounding").map(|o| o.text),
        Some("8".to_string())
    );
    // a device option is a runtime device entry
    assert_eq!(ask("keyword device:test-mouse:sensitivity 0.5"), "ok");
    assert!(t.m().device_config_exists("test-mouse"));
    assert!(
        (t.m()
            .get_device_float("test-mouse", "sensitivity", "input:sensitivity")
            - 0.5)
            .abs()
            < 1e-6
    );
}

#[test]
fn keyword_bind_fires_and_unbind_removes_a_bind_until_reload() {
    let t = Setup::new(
        "kw-bind",
        "hyperwm.bind{ keys = \"SUPER + K\", dispatcher = \"kw-test\", arg = \"from-file\" }\n",
    );
    let seen = recording_dispatcher("kw-test");
    // the file's bind loaded before the dispatcher existed: load again
    t.m().reload();
    assert_eq!(bind_count("SUPER + K"), 1);

    // a runtime bind in the classic form fires
    assert_eq!(
        ask("keyword bind SUPER SHIFT, Return, kw-test, hello, world"),
        "ok"
    );
    assert_eq!(fire("SUPER + SHIFT + Return"), 1);
    assert_eq!(*seen.borrow(), ["hello, world"]);
    // with flags: repeating and locked
    assert_eq!(
        ask("keyword bindel , XF86AudioRaiseVolume, kw-test, up"),
        "ok"
    );
    let binds = keybinds_mgr().pin().registry().binds();
    let volume = binds
        .iter()
        .find(|b| b.metadata().display_key == "XF86AudioRaiseVolume")
        .expect("the flagged bind");
    use hyperwm_compositor::keybinds::bind::{BIND_FLAG_LOCKED, BIND_FLAG_REPEAT};
    assert!(volume.has_flag(BIND_FLAG_REPEAT) && volume.has_flag(BIND_FLAG_LOCKED));

    // unbind removes the file's bind
    assert_eq!(ask("keyword unbind SUPER, K"), "ok");
    assert_eq!(bind_count("SUPER + K"), 0);
    // the binds request shows the effective binds
    let binds = ask("binds");
    assert!(binds.contains("arg: hello, world"), "{binds}");
    assert!(!binds.contains("arg: from-file"), "{binds}");

    // an explicit reload drops every runtime value
    assert_eq!(ask("reload"), "ok");
    assert_eq!(bind_count("SUPER + K"), 1);
    assert_eq!(bind_count("SUPER + SHIFT + Return"), 0);
    assert!(t.m().runtime_values().is_empty());
    let _ = registry().unregister("kw-test");
}

#[test]
fn keyword_reset_drops_one_bind() {
    let _t = Setup::new("kw-bind-reset", "");
    let _seen = recording_dispatcher("kw-test-reset");
    assert_eq!(
        ask(
            "[[BATCH]]keyword bind , Return, kw-test-reset, ok ; keyword bind , Escape, kw-test-reset, cancel"
        ),
        "ok\n\n\nok"
    );
    assert_eq!(bind_count("Return"), 1);
    assert_eq!(bind_count("Escape"), 1);
    assert_eq!(ask("keyword reset bind , Return"), "ok");
    assert_eq!(bind_count("Return"), 0);
    assert_eq!(bind_count("Escape"), 1);
    // a revert that runs twice is no error
    assert_eq!(ask("keyword reset bind , Return"), "ok");
    assert_eq!(ask("keyword reset bind"), "ok");
    assert_eq!(bind_count("Escape"), 0);
    let _ = registry().unregister("kw-test-reset");
}

#[test]
fn keyword_monitor_rule_applies_and_is_dropped_alone() {
    let t = Setup::new(
        "kw-monitor",
        "hyperwm.monitor{ output = \"HEADLESS-1\", mode = \"1280x720@60\", position = \"0x0\", scale = \"1\" }\n",
    );
    let rule = |name: &str| {
        monitor_rule_mgr()
            .pin()
            .all()
            .into_iter()
            .find(|r| r.name == name)
    };
    let file_rule = rule("HEADLESS-1").expect("the file's rule");
    assert_eq!(
        (file_rule.resolution.x, file_rule.resolution.y),
        (1280.0, 720.0)
    );

    // a preview of another mode
    assert_eq!(
        ask("keyword monitor HEADLESS-1, 1920x1080@60, 0x0, 1.5"),
        "ok"
    );
    let preview = rule("HEADLESS-1").expect("the rule");
    assert_eq!(
        (preview.resolution.x, preview.resolution.y),
        (1920.0, 1080.0)
    );
    assert!((preview.scale - 1.5).abs() < 1e-6);
    // a rule of another output and an option stay when the preview is reverted
    assert_eq!(ask("keyword monitor HEADLESS-2, 800x600, 1920x0, 1"), "ok");
    assert_eq!(ask("keyword decoration:rounding 5"), "ok");

    assert_eq!(ask("keyword reset monitor HEADLESS-1"), "ok");
    let reverted = rule("HEADLESS-1").expect("the file's rule again");
    assert_eq!(
        (reverted.resolution.x, reverted.resolution.y),
        (1280.0, 720.0)
    );
    assert!(rule("HEADLESS-2").is_some());
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 5);

    // a disabled output
    assert_eq!(ask("keyword monitor HEADLESS-2, disable"), "ok");
    assert!(rule("HEADLESS-2").expect("the rule").disabled);
    drop(t);
}

#[test]
fn keyword_workspace_rule_applies() {
    let _t = Setup::new("kw-workspace", "");
    assert_eq!(
        ask(
            "keyword workspace 3, monitor:HEADLESS-1, default:true, gapsout:4, gapsin:2, border:false"
        ),
        "ok"
    );
    let rules = workspace_rule_mgr().pin().get_all_workspace_rules();
    let r = rules
        .iter()
        .find(|r| r.borrow().workspace_string == "3")
        .expect("the runtime rule");
    let r = r.borrow();
    assert_eq!(r.monitor, "HEADLESS-1");
    assert_eq!(r.is_default, Some(true));
    assert_eq!(r.no_border, Some(true));
    assert!(r.gaps_out.is_some() && r.gaps_in.is_some());
    drop(r);
    let text = ask("workspacerules");
    assert!(text.contains("monitor: HEADLESS-1"), "{text}");
    assert_eq!(ask("keyword reset workspace 3"), "ok");
    assert!(
        workspace_rule_mgr()
            .pin()
            .get_all_workspace_rules()
            .iter()
            .all(|r| r.borrow().workspace_string != "3")
    );
}

#[test]
fn a_file_change_of_the_same_key_wins_and_of_another_key_keeps_runtime_values() {
    // SPEC 3.3: a watcher reload keeps a runtime value unless a file changed
    // that key (or, for a list, that list).
    let t = Setup::new("kw-newest", "");
    assert_eq!(ask("keyword decoration:rounding 8"), "ok");
    assert_eq!(ask("keyword general:border_size 4"), "ok");
    assert_eq!(ask("keyword monitor HEADLESS-1, 1920x1080, 0x0, 1"), "ok");

    // a file changes another key: the runtime values survive the reload
    let n = t.m().reload_count();
    t.rewrite("hyperwm.config{ general = { gaps_in = 9 } }\n");
    assert!(wait_for_reloads(t.m(), n + 1));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 8);
    assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 4);
    assert!(
        monitor_rule_mgr()
            .pin()
            .all()
            .iter()
            .any(|r| r.name == "HEADLESS-1")
    );

    // a file changes the same key: the file's value wins
    let n = t.m().reload_count();
    t.rewrite("hyperwm.config{ general = { gaps_in = 9 }, decoration = { rounding = 2 } }\n");
    assert!(wait_for_reloads(t.m(), n + 1));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 2);
    assert!(t.m().runtime_option("decoration:rounding").is_none());
    // the other runtime values stay
    assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 4);

    // a file change of a list drops the runtime entries of that list only
    assert_eq!(ask("keyword workspace 2, persistent:true"), "ok");
    let n = t.m().reload_count();
    t.rewrite(
        "hyperwm.config{ general = { gaps_in = 9 }, decoration = { rounding = 2 } }\nhyperwm.monitor{ output = \"HEADLESS-3\" }\n",
    );
    assert!(wait_for_reloads(t.m(), n + 1));
    let monitors = monitor_rule_mgr().pin().all();
    assert!(monitors.iter().any(|r| r.name == "HEADLESS-3"));
    assert!(!monitors.iter().any(|r| r.name == "HEADLESS-1"));
    assert!(
        workspace_rule_mgr()
            .pin()
            .get_all_workspace_rules()
            .iter()
            .any(|r| r.borrow().workspace_string == "2")
    );
}

#[test]
fn reload_drops_every_runtime_value() {
    let t = Setup::new("kw-reload", "");
    assert_eq!(ask("keyword decoration:rounding 8"), "ok");
    assert_eq!(ask("keyword monitor HEADLESS-1, 1920x1080, 0x0, 1"), "ok");
    assert_eq!(ask("keyword workspace 2, persistent:true"), "ok");
    assert_eq!(ask("keyword bezier kwcurve, 0.1, 0.9, 0.2, 1.0"), "ok");
    assert_eq!(ask("keyword animation windows, 1, 4, kwcurve, slide"), "ok");
    assert_eq!(
        ask("keyword windowrule float on, match:class kw-class, name kwrule"),
        "ok"
    );
    assert_eq!(
        ask("keyword layerrule blur on, match:namespace kw-ns"),
        "ok"
    );
    assert_eq!(ask("keyword gesture 3, horizontal, workspace"), "ok");
    assert_eq!(t.m().runtime_values().len(), 8);

    assert_eq!(ask("reload"), "ok");
    assert!(t.m().runtime_values().is_empty());
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 0);
    assert!(
        monitor_rule_mgr()
            .pin()
            .all()
            .iter()
            .all(|r| r.name != "HEADLESS-1")
    );
    assert!(
        workspace_rule_mgr()
            .pin()
            .get_all_workspace_rules()
            .iter()
            .all(|r| r.borrow().workspace_string != "2")
    );
    assert_eq!(t.m().verify(), "config ok");
}

#[test]
fn an_invalid_value_is_an_error_and_a_configerror() {
    let t = Setup::new("kw-invalid", "");
    let reply = ask("keyword decoration:rounding abc");
    assert_ne!(reply, "ok");
    assert!(reply.contains("decoration:rounding"), "{reply}");
    assert!(
        ask("configerrors").contains(&reply),
        "{}",
        ask("configerrors")
    );
    // nothing was kept
    assert!(t.m().runtime_option("decoration:rounding").is_none());
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 0);

    // an entry the list loader rejects (an unknown dispatcher)
    let reply = ask("keyword bind SUPER, J, no-such-dispatcher-here");
    assert_ne!(reply, "ok");
    assert!(ask("configerrors").contains(&reply), "{reply}");
    assert_eq!(bind_count("SUPER + J"), 0);
    assert!(t.m().runtime_values().is_empty());

    // an unknown keyword
    let reply = ask("keyword no:such:option 1");
    assert!(reply.contains("unknown keyword or option"), "{reply}");
    assert!(ask("configerrors").contains(&reply));

    // the explicit reload clears the runtime errors
    assert_eq!(ask("reload"), "ok");
    assert_eq!(t.m().verify(), "config ok");
}

#[test]
fn file_values_sit_under_keyword_values_and_stay_across_watcher_reloads() {
    // Replaces the script-runner test: the files are evaluated as a
    // generation at every load (SPEC 3.1), the runtime layer sits on top.
    let t = Setup::new(
        "kw-file-values",
        "hyperwm.config{ decoration = { rounding = 6 } }\nhyperwm.workspace_rule{ workspace = \"7\", persistent = true }\n",
    );
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 6);
    // keyword wins over the file
    assert_eq!(ask("keyword decoration:rounding 9"), "ok");
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 9);
    // dropping the keyword value shows the file's value again
    assert_eq!(ask("keyword reset decoration:rounding"), "ok");
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 6);
    // the files are evaluated again at a watcher reload and keep their values
    let n = t.m().reload_count();
    t.rewrite(
        "hyperwm.config{ decoration = { rounding = 6 }, general = { gaps_in = 2 } }\nhyperwm.workspace_rule{ workspace = \"7\", persistent = true }\n",
    );
    assert!(wait_for_reloads(t.m(), n + 1));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 6);
    assert!(
        workspace_rule_mgr()
            .pin()
            .get_all_workspace_rules()
            .iter()
            .any(|r| r.borrow().workspace_string == "7")
    );
}

#[test]
fn a_runtime_bind_in_emergency_mode_keeps_the_emergency_binds() {
    // a load with an error and no binds trips the emergency mode
    let t = Setup::new("kw-emergency", "hyperwm.config{ no_such_key = 1 }\n");
    // the emergency mode needs the keybind manager (the compositor makes it
    // at startup)
    let _ = hyperwm_compositor::keybinds::manager::ensure_mgr();
    t.m().reload();
    assert_eq!(bind_count("SUPER + M"), 1, "the emergency binds are active");

    let seen = recording_dispatcher("kw-emergency");
    assert_eq!(ask("keyword bind SUPER, J, kw-emergency, now"), "ok");
    assert_eq!(fire("SUPER + J"), 1);
    assert_eq!(*seen.borrow(), ["now"]);
    // the bind list was re-applied: the emergency binds are still there
    assert_eq!(bind_count("SUPER + M"), 1);
    assert_eq!(bind_count("SUPER + Q"), 1);
    assert_eq!(bind_count("SUPER + R"), 1);
    // and again once the runtime bind is dropped
    assert_eq!(ask("keyword reset bind SUPER, J"), "ok");
    assert_eq!(bind_count("SUPER + J"), 0);
    assert_eq!(bind_count("SUPER + M"), 1);
    let _ = registry().unregister("kw-emergency");
}
