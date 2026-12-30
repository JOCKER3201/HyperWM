// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit compositor-on-lua): the configuration manager on the
// layered Lua files (docs/CONFIG.md) in private directories (tests/lua_env):
// the priority of the layers, staged get_config, failing files, the runtime
// layer's drop rules, the watcher and misc:disable_autoreload, deferred
// actions, safe mode, the explicit main file, remove in files, the
// emergency binds, the error reports, the skeleton rule, and the shapes of
// j/configsources and j/configfiles (contract C.1).

mod lua_env;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::config::config_manager::{ConfigManagerType, IConfigManager, mgr};
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::manager::{LuaConfigManager, SKELETON};
use hyperwm_compositor::config::runtime::RuntimeSource;
use hyperwm_compositor::config::sources;
use hyperwm_compositor::config::supplementary::jeremy::jeremy;
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_utils::memory::make_unique;
use lua_env::{LuaEnv, config_errors, stop_manager};

fn border_size() -> i64 {
    ConfigValue::<i64>::new("general:border_size").get()
}

fn rounding() -> i64 {
    ConfigValue::<i64>::new("decoration:rounding").get()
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

fn install_keybinds() {
    keybinds_mgr().set(make_unique(KeybindManager::new()));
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
                DispatchResult::default()
            }),
            DispatcherOrigin::Builtin,
        )
        .expect("the dispatcher");
    seen
}

#[test]
fn the_manager_reports_the_lua_provider() {
    let env = LuaEnv::new("provider");
    let m = env.start();
    assert_eq!(m.type_(), ConfigManagerType::Lua);
    assert_eq!(
        hyperwm_compositor::config::config_manager::type_to_string(ConfigManagerType::Lua),
        "lua"
    );
    assert_eq!(
        m.get_main_config_path(),
        env.main_file().to_string_lossy().into_owned()
    );
    assert_eq!(m.verify(), "config ok");
    drop(m);
    stop_manager();
}

#[test]
fn modules_beat_the_main_file_which_beats_the_defaults() {
    let env = LuaEnv::new("priority");
    env.write_defaults(
        "hyperwm.config{ general = { border_size = 1 }, decoration = { rounding = 1 } }\n",
    );
    env.write_module(
        "99-late.lua",
        "hyperwm.config{ general = { border_size = 2 } }\n",
    );
    env.write_module(
        "10-mid.lua",
        "hyperwm.config{ general = { border_size = 3 } }\n",
    );
    let early = env.write_module(
        "00-early.lua",
        "hyperwm.config{ general = { border_size = 4 } }\n",
    );
    let main = env.write_main(
        "-- main\nhyperwm.config{ general = { border_size = 5, gaps_workspaces = 9 } }\n",
    );
    let m = env.start();
    // the earliest name wins over every module and over the main file
    assert_eq!(border_size(), 4);
    // a key only the defaults set
    assert_eq!(rounding(), 1);
    // the provenance names the winning module's line
    assert_eq!(
        m.option_source("general:border_size"),
        Some(format!("{}:1", early.display()))
    );
    // a key only the main file sets keeps the main file as its source
    assert_eq!(
        m.option_source("general:gaps_workspaces"),
        Some(format!("{}:2", main.display()))
    );

    // without 00-, the next module wins
    std::fs::remove_file(&early).expect("the module");
    m.reload();
    assert_eq!(border_size(), 3);
    assert_eq!(
        m.option_source("general.border_size"),
        Some(format!("{}:1", env.module_file("10-mid.lua").display()))
    );

    // without any module, the main file beats the defaults
    std::fs::remove_file(env.module_file("10-mid.lua")).expect("the module");
    std::fs::remove_file(env.module_file("99-late.lua")).expect("the module");
    m.reload();
    assert_eq!(border_size(), 5);
    assert_eq!(
        m.option_source("general:border_size"),
        Some(format!("{}:2", main.display()))
    );
    drop(m);
    stop_manager();
}

#[test]
fn get_config_reads_the_lower_layers() {
    let env = LuaEnv::new("staged");
    env.write_defaults("hyperwm.config{ general = { border_size = 3 } }\n");
    env.write_main(
        "hyperwm.config{ general = { border_size = hyperwm.get_config(\"general.border_size\") + 2 } }\n",
    );
    let m = env.start();
    assert_eq!(border_size(), 5);
    assert_eq!(m.verify(), "config ok");
    drop(m);
    stop_manager();
}

#[test]
fn a_failing_module_is_skipped_at_startup_and_keeps_its_last_good_values_on_reload() {
    install_keybinds();
    let env = LuaEnv::new("failing");
    let module = env.write_module(
        "20-binds.lua",
        "hyperwm.config{ decoration = { rounding = 7 } }\n\
         hyperwm.bind{ keys = \"SUPER + T\", dispatcher = \"exec\", arg = \"foot\" }\n",
    );
    env.write_main("hyperwm.config{ general = { border_size = 4 } }\n");
    let m = env.start();
    assert_eq!(rounding(), 7);
    assert_eq!(bind_keys(), ["SUPER + T"]);

    // a syntax error on reload: the module keeps its last good values and
    // binds, the other files apply
    env.write_module(
        "20-binds.lua",
        "hyperwm.config{ decoration = { rounding = 9 }\n",
    );
    env.write_main("hyperwm.config{ general = { border_size = 6 } }\n");
    m.reload_config();
    assert_eq!(border_size(), 6);
    assert_eq!(rounding(), 7);
    assert_eq!(bind_keys(), ["SUPER + T"]);
    let errors = config_errors();
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with(&module.display().to_string())
                && e.contains("last good settings kept")),
        "{errors:?}"
    );
    // one notice per failing file
    assert_eq!(m.failed_file_notices().len(), 1);
    drop(m);
    stop_manager();

    // at startup the broken module is skipped
    let m = env.start();
    assert_eq!(rounding(), 0);
    assert!(bind_keys().iter().all(|k| k != "SUPER + T"));
    let notices = m.failed_file_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("skipped"), "{notices:?}");
    drop(m);
    stop_manager();
}

#[test]
fn an_uncaught_error_drops_the_files_writes_and_queued_dispatches() {
    let seen = recording_dispatcher("cfglua-mark");
    let env = LuaEnv::new("deferred");
    env.write_module(
        "10-bad.lua",
        "hyperwm.config{ decoration = { rounding = 8 } }\n\
         hyperwm.dispatch(\"cfglua-mark\", \"bad\")\n\
         error(\"boom\")\n",
    );
    env.write_main("hyperwm.dispatch(\"cfglua-mark\", \"main\")\n");
    let m = env.start();
    // the failing file's writes before the error never apply
    assert_eq!(rounding(), 0);
    // only the queue of the file that settled runs, after the commit
    assert_eq!(*seen.borrow(), ["main"]);
    let errors = config_errors();
    assert!(errors.iter().any(|e| e.contains("boom")), "{errors:?}");
    drop(m);
    stop_manager();
    let _ = registry().unregister("cfglua-mark");
}

#[test]
fn unknown_keys_and_bad_values_are_reported_with_file_and_line() {
    let env = LuaEnv::new("errors");
    let main = env.write_main(
        "hyperwm.config{ general = { border_size = 2 } }\n\
         hyperwm.config{ general = { no_such_key = 1 } }\n\
         hyperwm.config{ decoration = { rounding = \"round\" } }\n",
    );
    let m = env.start();
    assert_eq!(border_size(), 2);
    let errors = config_errors();
    let at = |line: u32| format!("{}:{line}: ", main.display());
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with(&at(2)) && e.contains("general.no_such_key")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with(&at(3)) && e.contains("rounding")),
        "{errors:?}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn a_watcher_reload_keeps_keyword_values_unless_a_file_changed_the_key() {
    let env = LuaEnv::new("runtime-keep");
    env.write_main(
        "hyperwm.config{ general = { border_size = 2 }, decoration = { rounding = 3 } }\n",
    );
    let m = env.start();
    m.apply_keyword(RuntimeSource::Keyword, "general:border_size", "9")
        .expect("a keyword value");
    m.apply_keyword(RuntimeSource::Keyword, "decoration:rounding", "11")
        .expect("a keyword value");
    assert_eq!((border_size(), rounding()), (9, 11));

    // a reload that changes no file value keeps both
    m.reload_config();
    assert_eq!((border_size(), rounding()), (9, 11));

    // a file change of decoration.rounding drops its keyword value only
    env.write_main(
        "hyperwm.config{ general = { border_size = 2 }, decoration = { rounding = 4 } }\n",
    );
    m.reload_config();
    assert_eq!((border_size(), rounding()), (9, 4));

    // hyperctl reload drops every runtime value
    m.reload();
    assert_eq!((border_size(), rounding()), (2, 4));
    assert!(m.runtime_values().is_empty());
    drop(m);
    stop_manager();
}

#[test]
fn runtime_list_operations_go_when_the_files_change_that_list() {
    install_keybinds();
    let env = LuaEnv::new("runtime-lists");
    env.write_main("hyperwm.bind{ keys = \"SUPER + A\", dispatcher = \"exec\", arg = \"a\" }\n");
    let m = env.start();
    m.apply_keyword(RuntimeSource::Keyword, "bind", "SUPER, B, exec, b")
        .expect("a runtime bind");
    assert_eq!(bind_keys(), ["SUPER + A", "SUPER + B"]);
    m.reload_config();
    assert_eq!(bind_keys(), ["SUPER + A", "SUPER + B"]);
    env.write_main("hyperwm.bind{ keys = \"SUPER + C\", dispatcher = \"exec\", arg = \"c\" }\n");
    m.reload_config();
    assert_eq!(bind_keys(), ["SUPER + C"]);
    drop(m);
    stop_manager();
}

#[test]
fn runtime_binds_with_a_lua_function_are_dropped_and_reported_at_reload() {
    install_keybinds();
    let env = LuaEnv::new("runtime-function");
    env.write_main("-- nothing\n");
    let m = env.start();
    let reply = hyperwm_compositor::lua::eval(
        "hyperwm.bind{ keys = \"SUPER + X\", action = function() end }",
        false,
    );
    assert!(!reply.starts_with("error"), "{reply}");
    assert!(bind_keys().contains(&"SUPER + X".to_string()));
    // eval's plain option survives the reload, the function bind does not
    let reply =
        hyperwm_compositor::lua::eval("hyperwm.config{ decoration = { rounding = 6 } }", false);
    assert!(!reply.starts_with("error"), "{reply}");
    m.reload_config();
    assert!(!bind_keys().contains(&"SUPER + X".to_string()));
    assert_eq!(rounding(), 6);
    let errors = config_errors();
    assert!(
        errors
            .iter()
            .any(|e| e == "dropped at reload: bind SUPER + X used a Lua function from eval"),
        "{errors:?}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn remove_in_a_file_drops_a_default_entry() {
    install_keybinds();
    let env = LuaEnv::new("remove");
    env.write_defaults(
        "hyperwm.bind{ keys = \"SUPER + Q\", dispatcher = \"exec\", arg = \"term\" }\n\
         hyperwm.bind{ keys = \"SUPER + W\", dispatcher = \"exec\", arg = \"web\" }\n",
    );
    env.write_main("hyperwm.remove(\"binds\", { keys = \"SUPER + Q\" })\n");
    let m = env.start();
    assert_eq!(bind_keys(), ["SUPER + W"]);
    drop(m);
    stop_manager();
}

#[test]
fn the_watcher_reloads_on_changes_unless_autoreload_is_disabled() {
    let env = LuaEnv::new("watcher");
    env.write_main("hyperwm.config{ decoration = { rounding = 1 } }\n");
    let m = env.start();
    assert!(m.watch_set().is_some());
    // a module directory created later
    env.write_module(
        "50-x.lua",
        "hyperwm.config{ general = { border_size = 3 } }\n",
    );
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(border_size(), 3);
    // another program's file in the same directory does not reload
    lua_env::write_file(&env.config_dir.join("hyper-shell.lua"), "-- shell\n");
    assert!(!env.watcher_reloads_within(&m, Duration::from_millis(500)));

    // misc:disable_autoreload stops the watcher; hyperctl reload still works
    env.write_main(
        "hyperwm.config{ decoration = { rounding = 1 }, misc = { disable_autoreload = true } }\n",
    );
    assert!(env.wait_for_watcher_reload(&m));
    env.write_module(
        "50-x.lua",
        "hyperwm.config{ general = { border_size = 5 } }\n",
    );
    assert!(!env.watcher_reloads_within(&m, Duration::from_millis(500)));
    assert_eq!(border_size(), 3);
    m.reload();
    assert_eq!(border_size(), 5);
    let files: serde_json::Value =
        serde_json::from_str(&sources::files_json(&m)).expect("the JSON");
    assert_eq!(files["autoreload"], false);
    drop(m);
    stop_manager();
}

#[test]
fn safe_mode_loads_only_the_defaults_and_tells_lua() {
    let env = LuaEnv::new("safe");
    env.write_defaults(
        "hyperwm.config{ general = { border_size = hyperwm.safe_mode and 4 or 1 } }\n",
    );
    env.write_main("hyperwm.config{ general = { border_size = 9 } }\n");
    env.set_var("HYPERDE_SAFE_MODE", "1");
    let m = env.start();
    assert_eq!(border_size(), 4);
    let files: serde_json::Value =
        serde_json::from_str(&sources::files_json(&m)).expect("the JSON");
    assert_eq!(files["safe_mode"], true);
    let planned: Vec<String> = files["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f["path"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        !planned.contains(&env.main_file().to_string_lossy().into_owned()),
        "{planned:?}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn the_packaged_defaults_pick_the_launcher_by_safe_mode() {
    install_keybinds();
    let env = LuaEnv::with_packaged_defaults("packaged");
    let m = env.start();
    assert_eq!(m.verify(), "config ok");
    let launcher = |m: &LuaConfigManager| {
        let _ = m;
        keybinds_mgr()
            .pin()
            .registry()
            .binds()
            .iter()
            .map(|b| b.metadata().argument.clone())
            .find(|a| a.starts_with("hyperwm-launcher") || a.starts_with("hyperwm-run"))
    };
    assert_eq!(launcher(&m).as_deref(), Some("hyperwm-launcher"));
    drop(m);
    stop_manager();
    env.set_var("HYPERDE_SAFE_MODE", "1");
    let m = env.start();
    assert_eq!(launcher(&m).as_deref(), Some("hyperwm-run"));
    drop(m);
    stop_manager();
}

#[test]
fn an_explicit_main_file_brings_its_own_module_directory() {
    let env = LuaEnv::new("explicit");
    env.write_main("hyperwm.config{ general = { border_size = 9 } }\n");
    let file = env.write_config_file(
        "alt/wm.lua",
        "hyperwm.config{ decoration = { rounding = 2 } }\n",
    );
    env.write_config_file(
        "alt/wm.lua.d/10-x.lua",
        "hyperwm.config{ general = { border_size = 3 } }\n",
    );
    env.set_var("HYPERWM_CONFIG", &file);
    let m = env.start();
    // the regular main file is not read
    assert_eq!(border_size(), 3);
    assert_eq!(rounding(), 2);
    assert_eq!(
        m.get_main_config_path(),
        file.to_string_lossy().into_owned()
    );
    let files: serde_json::Value =
        serde_json::from_str(&sources::files_json(&m)).expect("the JSON");
    assert_eq!(files["main_file"], file.to_string_lossy().as_ref());
    drop(m);
    stop_manager();
}

#[test]
fn errors_without_binds_trip_the_emergency_binds() {
    install_keybinds();
    let env = LuaEnv::new("emergency");
    env.write_main("hyperwm.config{ general = { border_size = \"wide\" } }\n");
    let m = env.start();
    assert_eq!(bind_keys(), ["SUPER + Q", "SUPER + R", "SUPER + M"]);
    // with a bind, no emergency
    env.write_main(
        "hyperwm.config{ general = { border_size = \"wide\" } }\n\
         hyperwm.bind{ keys = \"SUPER + T\", dispatcher = \"exec\", arg = \"foot\" }\n",
    );
    m.reload();
    assert_eq!(bind_keys(), ["SUPER + T"]);
    drop(m);
    stop_manager();
}

#[test]
fn missing_defaults_are_reported() {
    let env = LuaEnv::empty("no-defaults");
    let m = env.start();
    let errors = config_errors();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("the packaged defaults are missing")),
        "{errors:?}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn configsources_has_the_contract_shape() {
    install_keybinds();
    let env = LuaEnv::new("sources");
    let defaults = env.write_defaults(
        "hyperwm.config{ general = { border_size = 1 } }\n\
         hyperwm.bind{ keys = \"SUPER + Q\", dispatcher = \"exec\", arg = \"term\" }\n",
    );
    let main = env.write_main(
        "hyperwm.config{\n  general = { border_size = 3 },\n}\n\
         hyperwm.bind{ keys = \"SUPER + T\", dispatcher = \"exec\", arg = \"foot\" }\n",
    );
    let m = env.start();
    m.apply_keyword(RuntimeSource::Keyword, "decoration:rounding", "5")
        .expect("a keyword value");

    let json: serde_json::Value =
        serde_json::from_str(&sources::sources_json(&m)).expect("the JSON");
    assert_eq!(json["program"], "hyperwm");
    assert!(json["generation"].as_u64().is_some_and(|g| g >= 1));
    let option = json["options"]
        .as_array()
        .expect("options")
        .iter()
        .find(|o| o["key"] == "general.border_size")
        .expect("general.border_size")
        .clone();
    assert_eq!(option["value"], 3);
    assert_eq!(option["effective"], "3");
    assert_eq!(option["origin"]["layer"], "main");
    assert_eq!(option["origin"]["file"], main.to_string_lossy().as_ref());
    assert!(option["origin"]["line"].as_u64().is_some());
    assert!(option["origin"]["rank"].as_u64().is_some());
    assert!(option["origin"]["seq"].as_u64().is_some());
    let chain = option["chain"].as_array().expect("chain");
    assert_eq!(chain.len(), 1);
    assert_eq!(chain[0]["value"], 1);
    assert_eq!(chain[0]["origin"]["layer"], "defaults");
    assert_eq!(
        chain[0]["origin"]["file"],
        defaults.to_string_lossy().as_ref()
    );

    let binds: Vec<&serde_json::Value> = json["lists"]
        .as_array()
        .expect("lists")
        .iter()
        .filter(|e| e["list"] == "binds")
        .collect();
    assert_eq!(binds.len(), 2);
    assert_eq!(binds[0]["index"], 0);
    assert_eq!(binds[0]["origin"]["layer"], "defaults");
    assert_eq!(binds[1]["index"], 1);
    assert_eq!(binds[1]["fields"]["keys"], "SUPER + T");
    assert_eq!(binds[1]["has_callback"], false);
    assert!(binds[1]["identity"]["key"].is_string(), "{}", binds[1]);
    assert!(binds[1]["merged_from"].as_array().is_some());

    let runtime = json["runtime"].as_array().expect("runtime");
    assert!(
        runtime.iter().any(|r| r["key"] == "decoration.rounding"
            && r["kind"] == "keyword"
            && r["value"] == 5),
        "{runtime:?}"
    );
    // the plain form for hyperctl
    let text = sources::sources_text(&m);
    assert!(text.contains("general.border_size = 3"), "{text}");
    drop(m);
    stop_manager();
}

#[test]
fn configfiles_has_the_contract_shape() {
    let env = LuaEnv::new("files");
    env.write_main("hyperwm.config{ general = { border_size = 3 } }\n");
    let broken = env.write_module("20-broken.lua", "hyperwm.config{\n");
    let m = env.start();
    let json: serde_json::Value = serde_json::from_str(&sources::files_json(&m)).expect("the JSON");
    assert_eq!(json["program"], "hyperwm");
    assert_eq!(
        json["config_dir"],
        env.config_dir.to_string_lossy().as_ref()
    );
    assert_eq!(
        json["main_file"],
        env.main_file().to_string_lossy().as_ref()
    );
    assert_eq!(json["safe_mode"], false);
    assert_eq!(json["autoreload"], true);
    assert!(json["unmigrated"].is_null());
    let files = json["files"].as_array().expect("files");
    let status = |path: &Path| {
        files
            .iter()
            .find(|f| f["path"] == path.to_string_lossy().as_ref())
            .map(|f| f["status"].as_str().unwrap_or_default().to_string())
    };
    assert_eq!(status(&env.main_file()).as_deref(), Some("ok"));
    assert_eq!(status(&broken).as_deref(), Some("skipped"));
    let broken_report = files
        .iter()
        .find(|f| f["path"] == broken.to_string_lossy().as_ref())
        .expect("the broken module");
    assert_eq!(broken_report["layer"], "module");
    assert!(broken_report["error"]["message"].is_string());
    assert_eq!(
        broken_report["error"]["file"],
        broken.to_string_lossy().as_ref()
    );
    assert_eq!(broken_report["dropped_callbacks"], 0);
    let errors = json["errors"].as_array().expect("errors");
    assert!(
        errors
            .iter()
            .any(|e| e["file"] == broken.to_string_lossy().as_ref()),
        "{errors:?}"
    );
    let text = sources::files_text(&m);
    assert!(text.contains("main file: "), "{text}");
    drop(m);
    stop_manager();
}

#[test]
fn configerrors_lists_file_and_line_through_the_manager_interface() {
    let env = LuaEnv::new("configerrors");
    let main = env.write_main("hyperwm.config{ general = { nope = 1 } }\n");
    let m = env.start();
    let errors = mgr().expect("the manager").get_errors();
    assert!(
        errors.starts_with(&format!("{}:1: ", main.display())),
        "{errors}"
    );
    drop(m);
    stop_manager();
}

/// Locations of a private configuration without HYPERDE_CONFIG_DIR (the
/// skeleton and the detection are off with it).
fn private_locations(root: &Path, safe_mode: bool) -> hypertk_luaconf::paths::Locations {
    let root = root.to_path_buf();
    jeremy::locations_from(
        &move |name| match name {
            "XDG_CONFIG_HOME" => Some(root.join("config").into_os_string()),
            "XDG_STATE_HOME" => Some(root.join("state").into_os_string()),
            "HYPERDE_DEFAULTS_DIR" => Some(root.join("defaults").into_os_string()),
            "HOME" => Some(root.join("home").into_os_string()),
            _ => None,
        },
        safe_mode,
    )
    .expect("the locations")
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("config-lua-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

#[test]
fn the_skeleton_is_written_only_when_nothing_exists() {
    let root = scratch("skeleton");
    let loc = private_locations(&root, false);
    let main = loc.config_dir.join("hyperwm.lua");
    assert!(LuaConfigManager::write_skeleton(&loc, None));
    assert_eq!(
        std::fs::read_to_string(&main).expect("the skeleton"),
        SKELETON
    );
    // comments only
    assert!(
        SKELETON
            .lines()
            .all(|l| l.is_empty() || l.starts_with("--"))
    );
    // never twice
    assert!(!LuaConfigManager::write_skeleton(&loc, None));
    std::fs::remove_file(&main).expect("remove");
    // not with a module directory
    std::fs::create_dir_all(loc.config_dir.join("hyperwm.lua.d")).expect("the .d");
    assert!(!LuaConfigManager::write_skeleton(&loc, None));
    std::fs::remove_dir_all(loc.config_dir.join("hyperwm.lua.d")).expect("remove");
    // not in safe mode, not with an explicit file
    assert!(!LuaConfigManager::write_skeleton(
        &private_locations(&root, true),
        None
    ));
    assert!(!LuaConfigManager::write_skeleton(
        &loc,
        Some(Path::new("/nonexistent/wm.lua"))
    ));
    assert!(!main.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_skeleton_is_not_written_with_hyperde_config_dir() {
    let env = LuaEnv::new("skeleton-overridden");
    let m = env.start();
    assert!(!env.main_file().exists());
    drop(m);
    stop_manager();
}

#[test]
fn the_request_socket_serves_the_reports() {
    use hyperwm_compositor::ipc::s1::s1::Socket1;
    let env = LuaEnv::new("socket");
    let main = env.write_main("hyperwm.config{ general = { border_size = 3, nope = 1 } }\n");
    let m = env.start();
    let socket = Socket1::new();
    let sources: serde_json::Value =
        serde_json::from_str(&socket.invoke("j/configsources")).expect("j/configsources");
    assert_eq!(sources["program"], "hyperwm");
    let files: serde_json::Value =
        serde_json::from_str(&socket.invoke("j/configfiles")).expect("j/configfiles");
    assert_eq!(files["main_file"], main.to_string_lossy().as_ref());
    assert!(socket.invoke("configfiles").contains("main file: "));
    assert!(
        socket
            .invoke("configsources")
            .contains("general.border_size = 3")
    );
    let errors: serde_json::Value =
        serde_json::from_str(&socket.invoke("j/configerrors")).expect("j/configerrors");
    let first = errors[0].as_str().expect("an error line");
    assert!(
        first.starts_with(&format!("{}:1: ", main.display())),
        "{first}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn a_file_cannot_queue_a_reload() {
    let env = LuaEnv::new("queued-reload");
    let main = env.write_main("hyperwm.dispatch(\"reloadconfig\", \"\")\n");
    let m = env.start();
    assert_eq!(m.reload_count(), 1);
    let errors = config_errors();
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with(&format!("{}:1: ", main.display()))
                && e.contains("cannot reload the configuration while it loads")),
        "{errors:?}"
    );
    drop(m);
    stop_manager();
}
