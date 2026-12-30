// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (review of unit compositor-on-lua): the commit of a
// generation on the layered Lua files in private directories
// (tests/lua_env): a reload whose locations cannot be resolved keeps the
// live generation, an explicit reload lists the runtime entries with a Lua
// function it drops, the notice of a file that keeps its last good
// settings says so, the watcher's debounce and its gating by a
// runtime value of misc:disable_autoreload, the `exec` entries of
// `when = "reload"` run once per load, a start without any user file or
// directory, the JSON replies of `j/configsources` and `j/configfiles`
// without a manager, and no skeleton from `--verify-config`.

mod lua_env;

use std::time::{Duration, Instant};

use hyperwm_compositor::config::config_manager::IConfigManager;
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::runtime::RuntimeSource;
use hyperwm_compositor::config::supplementary::jeremy::jeremy;
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};
use hyperwm_utils::memory::make_unique;
use lua_env::{LuaEnv, config_errors, stop_manager, wait_until};

fn border_size() -> i64 {
    ConfigValue::<i64>::new("general:border_size").get()
}

fn bind_keys() -> Vec<String> {
    keybinds_mgr()
        .pin()
        .registry()
        .binds()
        .iter()
        .map(|b| b.metadata().display_key.clone())
        .collect()
}

#[test]
fn a_reload_whose_locations_fail_keeps_the_live_generation() {
    let env = LuaEnv::new("commit-locations");
    env.write_main("hyperwm.config{ general = { border_size = 4 } }\n");
    let m = env.start();
    assert_eq!(border_size(), 4);
    let generation = m.generation().expect("a generation").id;

    // a relative HYPERDE_CONFIG_DIR is an error (spec 1.1); the reload
    // replaces nothing: the values, the generation and its plan stay
    env.set_var(lua_env::CONFIG_DIR_ENV, "relative/config");
    m.reload_config();
    assert_eq!(border_size(), 4);
    assert_eq!(m.generation().expect("a generation").id, generation);
    assert!(m.plan().is_some());
    let errors = config_errors();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("HYPERDE_CONFIG_DIR must be an absolute path")),
        "{errors:?}"
    );
    assert!(!m.config_verif_passed());

    // once the locations resolve again, the next load applies
    env.set_var(lua_env::CONFIG_DIR_ENV, &env.config_dir);
    env.write_main("hyperwm.config{ general = { border_size = 6 } }\n");
    m.reload_config();
    assert_eq!(border_size(), 6);
    assert!(m.generation().expect("a generation").id > generation);
    assert!(config_errors().is_empty(), "{:?}", config_errors());
    drop(m);
    stop_manager();
}

#[test]
fn an_explicit_reload_lists_the_lua_function_entries_it_drops() {
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    let env = LuaEnv::new("commit-explicit-function");
    env.write_main("-- nothing\n");
    let m = env.start();
    let reply = hyperwm_compositor::lua::eval(
        "hyperwm.bind{ keys = \"SUPER + Y\", action = function() end }",
        false,
    );
    assert!(!reply.starts_with("error"), "{reply}");
    assert!(bind_keys().contains(&"SUPER + Y".to_string()));
    m.reload();
    assert!(!bind_keys().contains(&"SUPER + Y".to_string()));
    assert!(m.runtime_values().is_empty());
    let errors = config_errors();
    assert!(
        errors
            .iter()
            .any(|e| e == "dropped at reload: bind SUPER + Y used a Lua function from eval"),
        "{errors:?}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn the_notice_of_a_file_that_keeps_its_last_good_settings_says_so() {
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    let env = LuaEnv::new("commit-notice");
    env.write_module(
        "20-binds.lua",
        "hyperwm.config{ decoration = { rounding = 7 } }\n\
         hyperwm.bind{ keys = \"SUPER + T\", action = function() end }\n",
    );
    let m = env.start();
    env.write_module("20-binds.lua", "hyperwm.config{\n");
    m.reload_config();
    let notices = m.failed_file_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0].contains("last good settings kept, 1 Lua callback inactive until fixed"),
        "{notices:?}"
    );
    // the notice and the configerrors line say the same
    assert!(
        config_errors().iter().any(|e| e == &notices[0]),
        "{:?} {notices:?}",
        config_errors()
    );
    drop(m);
    stop_manager();
}

#[test]
fn the_watcher_reloads_after_the_quiet_time_and_at_the_latest_after_the_maximum() {
    let env = LuaEnv::new("commit-debounce");
    env.write_main("hyperwm.config{ general = { border_size = 1 } }\n");
    let m = env.start();

    // 150 ms of quiet after the last event
    env.write_main("hyperwm.config{ general = { border_size = 2 } }\n");
    let t0 = Instant::now();
    let before = m.reload_count();
    assert!(!m.poll_watcher(t0));
    assert!(!m.poll_watcher(t0 + Duration::from_millis(100)));
    assert_eq!(m.reload_count(), before);
    assert!(m.poll_watcher(t0 + Duration::from_millis(200)));
    assert_eq!(border_size(), 2);

    // a burst that never goes quiet reloads 1 s after its first event
    let t0 = Instant::now();
    let before = m.reload_count();
    for step in 0..10u64 {
        env.write_main(&format!(
            "hyperwm.config{{ general = {{ border_size = {} }} }}\n",
            5 + step
        ));
        assert!(!m.poll_watcher(t0 + Duration::from_millis(step * 100)));
    }
    env.write_main("hyperwm.config{ general = { border_size = 17 } }\n");
    assert!(m.poll_watcher(t0 + Duration::from_millis(1000)));
    assert_eq!(m.reload_count(), before + 1);
    assert_eq!(border_size(), 17, "{:?}", config_errors());
    drop(m);
    stop_manager();
}

#[test]
fn a_runtime_value_of_disable_autoreload_gates_the_watcher() {
    let env = LuaEnv::new("commit-gate");
    env.write_main("hyperwm.config{ general = { border_size = 1 } }\n");
    let m = env.start();
    m.apply_keyword(RuntimeSource::Keyword, "misc:disable_autoreload", "1")
        .expect("a keyword value");
    // what the refresh of the option runs
    m.update_autoreload();
    assert!(!m.autoreload());
    env.write_main("hyperwm.config{ general = { border_size = 2 } }\n");
    assert!(!env.watcher_reloads_within(&m, Duration::from_millis(400)));
    assert_eq!(border_size(), 1);

    m.drop_runtime_option(None, "misc:disable_autoreload");
    m.update_autoreload();
    assert!(m.autoreload());
    env.write_main("hyperwm.config{ general = { border_size = 3 } }\n");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(border_size(), 3);
    drop(m);
    stop_manager();
}

#[test]
fn exec_entries_of_when_reload_run_once_per_load() {
    let env = LuaEnv::new("commit-exec");
    let marks = env.root.join("marks");
    env.write_main(&format!(
        "hyperwm.exec{{ name = \"mark\", command = \"printf x >> '{}'\", when = \"reload\" }}\n",
        marks.display()
    ));
    let m = env.start();
    let count = || {
        std::fs::read_to_string(&marks)
            .map(|s| s.len())
            .unwrap_or(0)
    };
    assert!(wait_until(lua_env::TIMEOUT, || count() == 1), "{}", count());
    m.reload_config();
    assert!(wait_until(lua_env::TIMEOUT, || count() == 2), "{}", count());
    // nothing else spawns it
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(count(), 2);
    drop(m);
    stop_manager();
}

#[test]
fn a_start_without_any_user_file_or_directory_applies_the_defaults_and_watches() {
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    let env = LuaEnv::new("commit-no-user-files");
    env.write_defaults(
        "hyperwm.config{ general = { border_size = 2 } }\n\
         hyperwm.bind{ keys = \"SUPER + Q\", dispatcher = \"exec\", arg = \"term\" }\n",
    );
    // not even the configuration directory exists
    std::fs::remove_dir_all(&env.config_dir).expect("remove the configuration directory");
    let m = env.start();
    assert_eq!(m.verify(), "config ok");
    assert_eq!(border_size(), 2);
    assert_eq!(bind_keys(), ["SUPER + Q"]);
    // nothing is written into a HYPERDE_CONFIG_DIR
    assert!(!env.config_dir.exists());

    // the directory and the main file made later are picked up
    env.write_main("hyperwm.config{ general = { border_size = 5 } }\n");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(border_size(), 5);
    drop(m);
    stop_manager();
}

#[test]
fn the_json_reports_without_a_manager_are_json() {
    use hyperwm_compositor::ipc::s1::s1::Socket1;
    // no manager on this test's thread
    stop_manager();
    let socket = Socket1::new();
    for request in ["j/configsources", "j/configfiles"] {
        let reply: serde_json::Value =
            serde_json::from_str(&socket.invoke(request)).expect("a JSON reply");
        assert_eq!(reply["error"], "no configuration manager", "{request}");
    }
    assert_eq!(socket.invoke("configfiles"), "no configuration manager");
}

#[test]
fn config_verification_writes_no_skeleton() {
    use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
    use hyperwm_compositor::config::config_manager::init_config_manager;
    use hyperwm_utils::memory::Up;

    let env = LuaEnv::new("commit-verify");
    // the skeleton rule needs the regular locations (no HYPERDE_CONFIG_DIR)
    // and no settings waiting in dconf
    let xdg_config = env.root.join("xdg-config");
    env.remove_var(lua_env::CONFIG_DIR_ENV);
    env.set_var("XDG_CONFIG_HOME", &xdg_config);
    env.set_var("DCONF_PROFILE", env.root.join("no-dconf-profile"));
    let main = xdg_config.join("HyperDE/hyperwm.lua");

    // `--verify-config`: the configuration is read, nothing is written
    G_COMPOSITOR.set(make_unique(Compositor::new(true)));
    jeremy::flush_cached_cfg_path();
    assert!(init_config_manager());
    assert!(!main.exists());
    stop_manager();
    G_COMPOSITOR.set(Up::null());

    // a normal start writes it
    jeremy::flush_cached_cfg_path();
    assert!(init_config_manager());
    assert!(main.exists());
    stop_manager();
}
