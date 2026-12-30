// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit lua-core, rebased by unit tests-on-lua): the Lua files
// of the configuration (docs/CONFIG.md, docs/SCRIPTING.md) as the
// configuration manager loads them, in private directories (tests/lua_env):
// the modules of `hyperwm.lua.d/` and the main file, run at every load and
// reload; `hyperctl eval` and `repl` through the request socket's handlers.
// Expected values come from docs/SCRIPTING.md and the SPEC (3.1 pipeline, 3.3
// runtime layer, 3.5 watching).
//
// Replaced by design: the `scripting/scripts` dconf key and the script
// runner are gone (SPEC 4.1: the planned files are the entry points), so
// "scripts in list order" is "modules in rank order", a missing script is no
// error (a missing file is simply not planned) and a script can no longer
// leave a global for the others (every file has an environment of its own,
// SPEC 2.2).

mod lua_env;

use std::time::Duration;

use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::desktop::rule::engine::rule_engine;
use hyperwm_compositor::desktop::rule::rule::{IRule, RULE_PROP_CLASS};
use hyperwm_compositor::desktop::rule::window_rule::window_rule::WindowRule;
use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::WINDOW_RULE_EFFECT_FLOAT;
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};
use hyperwm_compositor::lua;
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_utils::memory::{Pinned, Up, dynamic_pointer_cast, make_unique};
use lua_env::{LuaEnv, stop_manager, wait_until};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Starts the manager as the compositor does (`init_config_manager`, then
/// `init`) with the built-in dispatchers and a keybind manager.
fn start_manager(env: &LuaEnv) -> Pinned<LuaConfigManager> {
    if !registry().contains("exec") {
        register_builtins(&registry());
    }
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    env.start()
}

/// Waits until the manager has reloaded `n` times (the watcher is driven by
/// this thread).
fn wait_for_reloads(m: &LuaConfigManager, n: u64) -> bool {
    wait_until(TIMEOUT, || {
        m.poll_watcher(std::time::Instant::now());
        m.reload_count() >= n
    })
}

fn border_size() -> i64 {
    ConfigValue::<i64>::new("general:border_size").get()
}

fn bind_keys() -> Vec<String> {
    let mut keys: Vec<String> = keybinds_mgr()
        .pin()
        .registry()
        .binds()
        .iter()
        .map(|b| b.metadata().display_key.clone())
        .collect();
    keys.sort();
    keys
}

#[test]
fn modules_run_and_a_failing_one_is_a_config_error_with_file_and_line() {
    // (SPEC 3.1, 3.2) Replaces "scripts run in list order and a failing
    // script is a config error": a module that fails is skipped, the others
    // apply, and the error is `file:line: message`. The rank order itself is
    // tested in config_lua.rs.
    let env = LuaEnv::new("lua-order");
    env.write_module(
        "10-a.lua",
        "hyperwm.config{ general = { border_size = 5 } }\n",
    );
    let c = env.write_module("20-c.lua", "local x = 1\nerror('boom')\n");
    env.write_module(
        "30-d.lua",
        "hyperwm.config{ general = { gaps_workspaces = 7 } }\n",
    );
    let syntax = env.write_module("40-syntax.lua", "hyperwm.config{ general = \n");
    let m = start_manager(&env);
    let errors = m.get_errors();
    // the failing modules did not stop the others
    assert_eq!(border_size(), 5, "{errors}");
    assert_eq!(
        ConfigValue::<i64>::new("general:gaps_workspaces").get(),
        7,
        "{errors}"
    );
    assert!(
        errors.contains(&format!("{}:2: boom", c.display())),
        "{errors}"
    );
    assert!(
        errors.contains(&format!("{}:", syntax.display())),
        "{errors}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn file_options_survive_a_watcher_reload_and_eval_values_an_explicit_one_drops() {
    // (SPEC 3.3) The values of eval sit in the runtime layer: a watcher
    // reload keeps them unless a file changed the key; `hyperctl reload`
    // drops them.
    let env = LuaEnv::new("lua-reload");
    env.write_main("hyperwm.config{ general = { border_size = 7 } }\n");
    let m = start_manager(&env);
    assert_eq!(border_size(), 7, "{}", m.get_errors());

    // a change of another key reloads; the main file's value stays
    let before = m.reload_count();
    env.write_module(
        "00-gaps.lua",
        "hyperwm.config{ general = { gaps_workspaces = 3 } }\n",
    );
    assert!(wait_for_reloads(&m, before + 1));
    assert_eq!(ConfigValue::<i64>::new("general:gaps_workspaces").get(), 3);
    assert_eq!(border_size(), 7, "{}", m.get_errors());

    // a module's value is over the main file's value of the same option
    let before = m.reload_count();
    env.write_module(
        "00-gaps.lua",
        "hyperwm.config{ general = { gaps_workspaces = 3, border_size = 2 } }\n",
    );
    assert!(wait_for_reloads(&m, before + 1));
    assert_eq!(border_size(), 2);

    // eval's value stays across a reload of another key ...
    assert_eq!(
        lua::eval("hyperwm.config({ general = { border_size = 11 } })", false),
        "ok"
    );
    assert_eq!(border_size(), 11);
    assert_eq!(
        lua::eval("hyperwm.get_config('general.border_size')", false),
        "11"
    );
    let before = m.reload_count();
    env.write_module(
        "00-gaps.lua",
        "hyperwm.config{ general = { gaps_workspaces = 4, border_size = 2 } }\n",
    );
    assert!(wait_for_reloads(&m, before + 1));
    assert_eq!(border_size(), 11);
    // ... until an explicit reload; then the file's value is back (the
    // module's, which ranks over the main file's 7)
    m.reload();
    assert_eq!(border_size(), 2);
    drop(m);
    stop_manager();
}

/// A dispatcher that records its arguments.
fn recording_dispatcher(name: &str) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
    let seen: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
    let sink = seen.clone();
    let _ = registry().unregister(name);
    registry()
        .register(
            name,
            std::rc::Rc::new(move |arg: &str| {
                sink.borrow_mut().push(arg.to_string());
                DispatchResult::default()
            }),
            DispatcherOrigin::Builtin,
        )
        .expect("the dispatcher");
    seen
}

#[test]
fn a_lua_window_rule_and_lua_binds_apply() {
    let env = LuaEnv::new("lua-rules");
    // the Lua function counts through a dispatcher: its locals and globals
    // belong to the file's own environment
    let seen = recording_dispatcher("lua-count");
    env.write_module(
        "10-rules.lua",
        r#"
hyperwm.window_rule{ name = "lua-float", match = { class = "^(luatest)$" }, float = true }
hyperwm.bind("SUPER + J", function() hyperwm.dispatch("lua-count", "fired") end, { description = "count" })
hyperwm.bind("SUPER + K", hyperwm.dsp.no_op())
hyperwm.bind("SUPER + L", "noop")
hyperwm.bind{ keys = "SUPER + M", dispatcher = "noop" }
"#,
    );
    let m = start_manager(&env);
    let errors = m.get_errors();
    assert!(!errors.contains("lua"), "{errors}");

    // the rule
    let rules: Vec<_> = rule_engine()
        .rules()
        .iter()
        .filter_map(|r| {
            let r = dynamic_pointer_cast::<WindowRule, _>(r);
            r.valid().then_some(r)
        })
        .filter(|r| r.name() == "lua-float")
        .collect();
    assert_eq!(rules.len(), 1, "{errors}");
    let effects: Vec<_> = rules[0].effects().into_iter().map(|e| e.key).collect();
    assert_eq!(effects, [WINDOW_RULE_EFFECT_FLOAT]);
    assert!(rules[0].matches_prop_string(RULE_PROP_CLASS, "luatest"));

    // the binds; the Lua function fires
    let binds = keybinds_mgr().pin().registry().binds();
    assert_eq!(binds.len(), 4, "{errors}");
    let counting = binds
        .iter()
        .find(|b| b.metadata().display_key == "SUPER + J")
        .expect("the Lua function's bind");
    assert_eq!(counting.metadata().handler, "lua");
    assert_eq!(counting.metadata().description.as_deref(), Some("count"));
    assert!(counting.invoke().success);
    assert!(counting.invoke().success);
    assert_eq!(*seen.borrow(), ["fired", "fired"]);
    for keys in ["SUPER + K", "SUPER + L", "SUPER + M"] {
        let b = binds
            .iter()
            .find(|b| b.metadata().display_key == keys)
            .expect(keys);
        assert!(b.invoke().success, "{keys}");
    }

    // a Lua error in a bind's function fails the bind, not the compositor
    assert!(
        lua::eval(
            "hyperwm.bind('SUPER + E', function() error('nope') end)",
            false
        )
        .starts_with("true")
    );
    let failing = keybinds_mgr()
        .pin()
        .registry()
        .binds()
        .into_iter()
        .find(|b| b.metadata().display_key == "SUPER + E")
        .expect("the bind made by eval");
    let r = failing.invoke();
    assert!(!r.success);
    assert!(r.error.contains("nope"), "{}", r.error);
    drop(m);
    stop_manager();
    let _ = registry().unregister("lua-count");
}

#[test]
fn editing_a_planned_file_reloads_it_and_other_files_do_not() {
    // (SPEC 3.5) Replaces "editing a listed script reloads it": the watcher
    // follows the planned files; the other files of the directory, and the
    // other programs' files, do not reload.
    let env = LuaEnv::new("lua-watch");
    env.write_main("hyperwm.config{ general = { border_size = 3 } }\n");
    let m = start_manager(&env);
    assert_eq!(border_size(), 3, "{}", m.get_errors());
    let set = m.watch_set().expect("a watch set");
    assert!(
        format!("{set:?}").contains("hyperwm.lua"),
        "the main file is watched: {set:?}"
    );

    let before = m.reload_count();
    env.write_main("hyperwm.config{ general = { border_size = 9 } }\n");
    assert!(wait_for_reloads(&m, before + 1));
    assert_eq!(border_size(), 9, "{}", m.get_errors());

    // files that are not HyperWM's own do not reload
    let before = m.reload_count();
    env.write_config_file("hyper-shell.lua", "x = 1\n");
    env.write_config_file("other.lua", "x = 1\n");
    assert!(!env.watcher_reloads_within(&m, Duration::from_millis(500)));
    assert_eq!(m.reload_count(), before);
    drop(m);
    stop_manager();
}

#[test]
fn eval_and_repl_return_values_and_errors() {
    let env = LuaEnv::new("lua-eval");
    let m = start_manager(&env);
    let socket = Socket1::new();

    // through the request socket's handlers
    assert_eq!(socket.invoke("eval 1 + 1"), "2");
    assert_eq!(socket.invoke("eval return 1, 'x'"), "1\tx");
    assert_eq!(socket.invoke("eval x = 40"), "ok");
    assert_eq!(socket.invoke("eval x + 2"), "42");
    assert_eq!(socket.invoke("eval print('hi', 3)"), "hi\t3");
    let err = socket.invoke("eval error('bad thing')");
    assert!(err.starts_with("error: "), "{err}");
    assert!(err.contains("bad thing"), "{err}");
    assert_eq!(
        socket.invoke("eval hyperwm.version()"),
        env!("CARGO_PKG_VERSION")
    );

    // repl, one line at a time: an incomplete line asks for more
    assert_eq!(socket.invoke("repl 6 * 7"), "42");
    let incomplete = socket.invoke("repl for i = 1, 2 do");
    assert!(incomplete.starts_with("error: 3 "), "{incomplete}");
    assert!(incomplete.ends_with("<eof>"), "{incomplete}");
    assert_eq!(socket.invoke("repl for i = 1, 2 do\nprint(i)\nend"), "1\n2");

    // a configuration error made by eval is in its reply
    let unknown = socket.invoke("eval hyperwm.config({ general = { no_such_option = 1 } })");
    assert!(
        unknown.contains("unknown config key 'general.no_such_option'"),
        "{unknown}"
    );

    // a runaway loop is stopped
    let stopped = socket.invoke("eval while true do end");
    assert!(stopped.starts_with("error: "), "{stopped}");
    assert!(stopped.contains("ran longer than"), "{stopped}");
    assert_eq!(socket.invoke("eval 'still alive'"), "still alive");
    drop(m);
    stop_manager();
}

#[test]
fn unbind_removes_binds_made_before_it() {
    let env = LuaEnv::new("lua-unbind");
    env.write_main(
        r#"
hyperwm.bind("SUPER + J", "noop")
hyperwm.bind("SUPER + K", "noop")
hyperwm.bind("SUPER + L", "noop")
hyperwm.unbind("SUPER + J")
hyperwm.unbind("SUPER, K")
"#,
    );
    let m = start_manager(&env);
    let errors = m.get_errors();
    assert!(!errors.contains("lua"), "{errors}");
    assert_eq!(bind_keys(), ["SUPER + L"], "{errors}");

    // from eval: lasts until an explicit reload
    assert_eq!(lua::eval("hyperwm.unbind('SUPER + L')", false), "true");
    assert!(bind_keys().is_empty());
    m.reload();
    assert_eq!(bind_keys(), ["SUPER + L"], "{}", m.get_errors());

    // a bad argument is an error with the position, not a Lua error
    let bad = lua::eval("return hyperwm.unbind(5)", false);
    assert!(bad.contains("hyperwm.unbind: bad argument 1"), "{bad}");
    let all = lua::eval("return hyperwm.unbind('all')", false);
    assert!(all.contains("not supported"), "{all}");
    assert_eq!(bind_keys(), ["SUPER + L"]);
    drop(m);
    stop_manager();
}

#[test]
fn reloads_started_from_lua_wait_for_the_code_and_do_not_loop() {
    // (SPEC 3.1, 3.4) A file cannot reload the configuration it is part of
    // (config_lua.rs covers the refusal); a reload requested from Lua code
    // that runs after the load (eval, a callback) waits until that code
    // returned, then loads the files once.
    let env = LuaEnv::new("lua-nest");
    env.write_main(
        r#"
hyperwm.config{ general = { border_size = 6 } }
hyperwm.bind("SUPER + J", "noop")
hyperwm.window_rule{ name = "lua-nested", match = { class = "^(nested)$" }, float = true }
"#,
    );
    let m = start_manager(&env);
    if !registry().contains("test_sync_reload") {
        registry()
            .register(
                "test_sync_reload",
                std::rc::Rc::new(|_: &str| {
                    if let Some(m) = LuaConfigManager::current() {
                        m.reload_config();
                    }
                    DispatchResult::default()
                }),
                DispatcherOrigin::Builtin,
            )
            .unwrap();
    }
    let before = m.reload_count();
    assert_eq!(
        lua::eval("hyperwm.dispatch('test_sync_reload')", false),
        "true"
    );
    // the load waits for the code that asked for it
    assert_eq!(m.reload_count(), before);
    assert!(m.run_pending_load());
    assert_eq!(m.reload_count(), before + 1);
    assert!(!m.run_pending_load());
    assert_eq!(border_size(), 6, "{}", m.get_errors());
    assert_eq!(bind_keys(), ["SUPER + J"], "{}", m.get_errors());
    let rules = rule_engine()
        .rules()
        .iter()
        .filter_map(|r| {
            let r = dynamic_pointer_cast::<WindowRule, _>(r);
            r.valid().then_some(r)
        })
        .filter(|r| r.name() == "lua-nested")
        .count();
    assert_eq!(rules, 1, "{}", m.get_errors());
    drop(m);
    set_mgr(Up::null());
    stop_manager();
}
