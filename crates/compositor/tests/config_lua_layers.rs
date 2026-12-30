// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit tests-on-lua, replacing tests/config_dconf.rs; SPEC 11
// "HyperWM"): the layers of the configuration manager on private Lua files
// (tests/lua_env). Together with tests/config_lua.rs (priority of the layers,
// failing files, runtime drop rules, safe mode, the j/configsources and
// j/configfiles shapes), tests/config_lua_commit.rs (locations, debounce, the
// autoreload gate, exec entries) and tests/config_lua_lists.rs (what each list
// becomes) this covers the SPEC's HyperWM test plan. New here, and not
// covered by those: the full priority table with the mode overlay, the merge
// table of every list across files (SPEC 2.5), remove and reset_list
// (SPEC 2.6) and the watcher's file filter at the manager level (SPEC 3.5).

mod lua_env;

use std::time::Duration;

use hyperwm_compositor::config::config_manager::IConfigManager;
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::registry;
use hyperwm_compositor::config::lists::ListEntry;
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};
use hyperwm_utils::memory::{Pinned, make_unique};
use lua_env::{LuaEnv, config_errors, stop_manager};

fn border_size() -> i64 {
    ConfigValue::<i64>::new("general:border_size").get()
}

/// Starts the manager with the built-in dispatchers and a keybind manager.
fn start(env: &LuaEnv) -> Pinned<LuaConfigManager> {
    if !registry().contains("exec") {
        register_builtins(&registry());
    }
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    env.start()
}

/// One entry as `field=value;...` with the fields sorted by name.
fn signature(entry: &ListEntry) -> String {
    let mut parts: Vec<String> = entry
        .fields
        .iter()
        .map(|(name, value)| {
            let text = match entry.get(name).unwrap_or(value) {
                hypertk_gvariant::Variant::String(s) => s.clone(),
                other => other.print(false),
            };
            format!("{name}={text}")
        })
        .collect();
    parts.sort();
    parts.join(";")
}

fn signatures(m: &LuaConfigManager, list: &str) -> Vec<String> {
    m.file_entries(list).iter().map(signature).collect()
}

// ---------------------------------------------------------------------------
// Priority (SPEC 2.1)
// ---------------------------------------------------------------------------

#[test]
fn the_priority_table_defaults_overlay_main_99_10_00() {
    // The same key in every layer gives the highest; deleting the top layer
    // gives the next (SPEC 2.1: 00- > 10- > 99- > main > HyperDE's defaults >
    // built-ins; HyperWM's standalone defaults come in only when HyperDE's
    // file is missing, see the next test).
    let env = LuaEnv::new("layers-priority");
    env.set_var("HYPERDE_MODE", "hyperde");
    let set = |n: i64| format!("hyperwm.config{{ general = {{ border_size = {n} }} }}\n");
    env.write_defaults(&set(1));
    let overlay = env.defaults_dir.join("hyperde/hyperwm.lua");
    lua_env::write_file(&overlay, &set(2));
    let main = env.write_main(&set(3));
    let m99 = env.write_module("99-a.lua", &set(4));
    let m10 = env.write_module("10-b.lua", &set(5));
    let m00 = env.write_module("00-c.lua", &set(6));
    let m = start(&env);
    assert_eq!(border_size(), 6, "{:?}", config_errors());
    assert_eq!(
        m.option_source("general:border_size"),
        Some(format!("{}:1", m00.display()))
    );

    let expected = [
        (m00, 5, m10.clone()),
        (m10, 4, m99.clone()),
        (m99, 3, main.clone()),
        (main, 2, overlay.clone()),
    ];
    for (remove, value, source) in expected {
        std::fs::remove_file(&remove).expect("the file");
        m.reload();
        assert_eq!(border_size(), value, "after {}", remove.display());
        assert_eq!(
            m.option_source("general:border_size"),
            Some(format!("{}:1", source.display()))
        );
    }
    // without the overlay the defaults apply
    std::fs::remove_file(&overlay).expect("the overlay");
    m.reload();
    assert_eq!(border_size(), 1);
    drop(m);
    stop_manager();
}

#[test]
fn a_hyperde_session_leaves_out_the_standalone_defaults() {
    // The owner's rule for the packaged defaults (docs/CONFIG.md): in a
    // HyperDE session HyperDE's defaults replace HyperWM's standalone
    // defaults instead of ranking above them, so a key that only the
    // standalone file sets keeps its built-in value; without HyperDE's file
    // the standalone defaults apply again.
    let env = LuaEnv::new("layers-replace");
    env.set_var("HYPERDE_MODE", "hyperde");
    env.write_defaults("hyperwm.config{ general = { border_size = 3 } }\n");
    let hyperde = env.defaults_dir.join("hyperde/hyperwm.lua");
    lua_env::write_file(&hyperde, "hyperwm.config{ input = { repeat_rate = 31 } }\n");
    let m = start(&env);
    assert_eq!(
        border_size(),
        1,
        "the built-in, not the standalone 3: {:?}",
        config_errors()
    );
    std::fs::remove_file(&hyperde).expect("HyperDE's defaults");
    m.reload();
    assert_eq!(
        border_size(),
        3,
        "without HyperDE's file the standalone defaults apply"
    );
    drop(m);
    stop_manager();
}

#[test]
fn the_mode_overlay_applies_only_in_its_mode() {
    let env = LuaEnv::new("layers-mode");
    env.write_defaults("hyperwm.config{ general = { border_size = 1 } }\n");
    lua_env::write_file(
        &env.defaults_dir.join("hyperde/hyperwm.lua"),
        "hyperwm.config{ general = { border_size = 2 } }\n",
    );
    let m = start(&env);
    assert_eq!(border_size(), 1, "no mode: no overlay");
    drop(m);
    stop_manager();

    env.set_var("HYPERDE_MODE", "standalone");
    let m = start(&env);
    assert_eq!(border_size(), 1, "the overlay is for the hyperde mode only");
    drop(m);
    stop_manager();

    env.set_var("HYPERDE_MODE", "hyperde");
    let m = start(&env);
    assert_eq!(border_size(), 2);
    drop(m);
    stop_manager();
}

// ---------------------------------------------------------------------------
// The merge table (SPEC 2.5): a higher rank against a lower one
// ---------------------------------------------------------------------------

/// One row: the list's key, a lower file (the packaged defaults) and a higher
/// one (the user's main file), and the entries that result.
struct Row {
    list: &'static str,
    lower: &'static str,
    higher: &'static str,
    expected: &'static [&'static str],
}

#[test]
fn the_merge_table_of_every_list_across_files() {
    let rows = [
        // binds: replace by identity (mods, key, flags), otherwise in order
        Row {
            list: "binds",
            lower: r#"hyperwm.bind{ keys = "SUPER + Q", dispatcher = "exec", arg = "low" }
hyperwm.bind{ keys = "SUPER + W", dispatcher = "exec", arg = "kept" }"#,
            higher: r#"hyperwm.bind{ keys = "SUPER + Q", dispatcher = "exec", arg = "high" }
hyperwm.bind{ keys = "SUPER + E", dispatcher = "exec", arg = "added" }"#,
            expected: &[
                "arg=kept;dispatcher=exec;keys=SUPER + W",
                "arg=high;dispatcher=exec;keys=SUPER + Q",
                "arg=added;dispatcher=exec;keys=SUPER + E",
            ],
        },
        // gestures: replace by fingers, direction and mods
        Row {
            list: "gestures",
            lower: r#"hyperwm.gesture{ fingers = 3, direction = "up", action = "close" }
hyperwm.gesture{ fingers = 4, direction = "up", action = "float" }"#,
            higher: r#"hyperwm.gesture{ fingers = 3, direction = "up", action = "float" }"#,
            expected: &[
                "action=float;direction=up;fingers=4",
                "action=float;direction=up;fingers=3",
            ],
        },
        // curves: replace by name
        Row {
            list: "curves",
            lower: r#"hyperwm.curve{ name = "c", type = "bezier", points = { { 0.1, 0.2 }, { 0.3, 0.4 } } }"#,
            higher: r#"hyperwm.curve{ name = "c", type = "spring", stiffness = 100.0, damping = 10.0 }"#,
            expected: &["damping=10.0;name=c;stiffness=100.0;type=spring"],
        },
        // animations: replace by leaf
        Row {
            list: "animations",
            lower: r#"hyperwm.animation{ leaf = "windows", speed = 3.0, bezier = "default" }"#,
            higher: r#"hyperwm.animation{ leaf = "windows", speed = 5.0, bezier = "default" }"#,
            expected: &["bezier=default;leaf=windows;speed=5.0"],
        },
        // monitors: per-field merge by output
        Row {
            list: "monitors",
            lower: r#"hyperwm.monitor{ output = "DP-1", mode = "1920x1080@60", scale = "1" }
hyperwm.monitor{ output = "DP-2", mode = "preferred" }"#,
            higher: r#"hyperwm.monitor{ output = "DP-1", scale = "2" }"#,
            // the merged entry keeps the place of the lower one
            expected: &[
                "mode=1920x1080@60;output=DP-1;scale=2",
                "mode=preferred;output=DP-2",
            ],
        },
        // devices: per-field merge by name
        Row {
            list: "devices",
            lower: r#"hyperwm.device{ name = "mouse", sensitivity = 0.5, kb_layout = "us" }"#,
            higher: r#"hyperwm.device{ name = "mouse", sensitivity = 0.25 }"#,
            expected: &["kb_layout=us;name=mouse;sensitivity=0.25"],
        },
        // workspace rules: per-field merge by workspace
        Row {
            list: "workspace-rules",
            lower: r#"hyperwm.workspace_rule{ workspace = "1", monitor = "DP-1", default = true }"#,
            higher: r#"hyperwm.workspace_rule{ workspace = "1", persistent = true }"#,
            expected: &["default=true;monitor=DP-1;persistent=true;workspace=1"],
        },
        // window rules: a named rule merges per field, an unnamed one adds
        Row {
            list: "window-rules",
            lower: r#"hyperwm.window_rule{ name = "r", match = { class = "a" }, float = true }
hyperwm.window_rule{ match = { class = "u1" }, pin = true }"#,
            higher: r#"hyperwm.window_rule{ name = "r", size = "1 2" }
hyperwm.window_rule{ match = { class = "u2" }, pin = true }"#,
            expected: &[
                "float=true;match={'class': <'a'>};name=r;size=1 2",
                "match={'class': <'u1'>};pin=true",
                "match={'class': <'u2'>};pin=true",
            ],
        },
        // env: replace by name
        Row {
            list: "env",
            lower: r#"hyperwm.env{ name = "A", value = "low" }
hyperwm.env{ name = "B", value = "kept" }"#,
            higher: r#"hyperwm.env{ name = "A", value = "high" }"#,
            expected: &["name=B;value=kept", "name=A;value=high"],
        },
        // exec: a named entry replaces, unnamed entries accumulate
        Row {
            list: "exec",
            lower: r#"hyperwm.exec{ name = "bar", command = "bar-low" }
hyperwm.exec{ command = "plain-low" }"#,
            higher: r#"hyperwm.exec{ name = "bar", command = "bar-high" }
hyperwm.exec{ command = "plain-high" }"#,
            expected: &[
                "command=plain-low",
                "command=bar-high;name=bar",
                "command=plain-high",
            ],
        },
        // permissions: replace by binary and type; the higher rank first
        Row {
            list: "permissions",
            lower: r#"hyperwm.permission{ binary = "/usr/bin/a", type = "screencopy", mode = "deny" }
hyperwm.permission{ binary = "/usr/bin/b", type = "screencopy", mode = "deny" }"#,
            higher: r#"hyperwm.permission{ binary = "/usr/bin/a", type = "screencopy", mode = "allow" }"#,
            expected: &[
                "binary=/usr/bin/a;mode=allow;type=screencopy",
                "binary=/usr/bin/b;mode=deny;type=screencopy",
            ],
        },
    ];
    for row in rows {
        let env = LuaEnv::new(&format!("layers-merge-{}", row.list));
        env.write_defaults(row.lower);
        env.write_main(row.higher);
        let m = start(&env);
        let errors = config_errors();
        let got = signatures(&m, row.list);
        assert_eq!(got, row.expected, "list {} (errors {errors:?})", row.list);
        drop(m);
        stop_manager();
    }
}

// ---------------------------------------------------------------------------
// remove and reset_list (SPEC 2.6)
// ---------------------------------------------------------------------------

#[test]
fn remove_drops_entries_of_lower_ranks_and_earlier_ones_of_the_same_file() {
    let env = LuaEnv::new("layers-remove");
    env.write_defaults(
        r#"hyperwm.bind{ keys = "SUPER + A", dispatcher = "exec", arg = "a" }
hyperwm.bind{ keys = "SUPER + B", dispatcher = "exec", arg = "b" }
hyperwm.env{ name = "ONE", value = "1" }"#,
    );
    // The main file ranks below the modules: its remove reaches the defaults
    // and its own earlier entries, but runs before any module is evaluated.
    env.write_main(
        r#"hyperwm.bind{ keys = "SUPER + D", dispatcher = "exec", arg = "d" }
hyperwm.bind{ keys = "SUPER + E", dispatcher = "exec", arg = "e" }
hyperwm.remove("binds", { keys = "SUPER + B" })
hyperwm.remove("binds", { keys = "SUPER + D" })
hyperwm.bind{ keys = "SUPER + B", dispatcher = "exec", arg = "again" }"#,
    );
    // A module's remove reaches the main file's entries, the defaults and
    // its own earlier entries.
    env.write_module(
        "50-mid.lua",
        r#"hyperwm.bind{ keys = "SUPER + C", dispatcher = "exec", arg = "c" }
hyperwm.bind{ keys = "SUPER + F", dispatcher = "exec", arg = "f" }
hyperwm.remove("binds", { keys = "SUPER + E" })
hyperwm.remove("binds", { keys = "SUPER + F" })
hyperwm.bind{ keys = "SUPER + D", dispatcher = "exec", arg = "module-d" }
hyperwm.remove("env", { name = "ONE" })"#,
    );
    let m = start(&env);
    assert_eq!(config_errors(), Vec::<String>::new());
    // B of the defaults and the main file's own earlier D are gone (main's
    // remove), E of the main file and the module's own F are gone (the
    // module's remove); the entries that follow a remove stay, and the main
    // file's remove of D does not reach the module's later D
    assert_eq!(
        signatures(&m, "binds"),
        [
            "arg=a;dispatcher=exec;keys=SUPER + A",
            "arg=again;dispatcher=exec;keys=SUPER + B",
            "arg=c;dispatcher=exec;keys=SUPER + C",
            "arg=module-d;dispatcher=exec;keys=SUPER + D",
        ]
    );
    assert!(signatures(&m, "env").is_empty());
    drop(m);
    stop_manager();
}

#[test]
fn reset_list_drops_every_lower_entry_and_the_files_earlier_ones() {
    // In the main file: the defaults and the file's own earlier entries go,
    // the modules (a higher rank) keep theirs.
    let env = LuaEnv::new("layers-reset");
    env.write_defaults(
        r#"hyperwm.env{ name = "A", value = "1" }
hyperwm.env{ name = "B", value = "2" }"#,
    );
    env.write_module("50-mid.lua", r#"hyperwm.env{ name = "C", value = "3" }"#);
    env.write_main(
        r#"hyperwm.env{ name = "D", value = "4" }
hyperwm.reset_list("env")
hyperwm.env{ name = "E", value = "5" }"#,
    );
    let m = start(&env);
    assert_eq!(config_errors(), Vec::<String>::new());
    assert_eq!(signatures(&m, "env"), ["name=E;value=5", "name=C;value=3"]);
    drop(m);
    stop_manager();
}

#[test]
fn reset_list_in_a_module_drops_the_main_files_and_the_defaults_entries() {
    // In a module: the defaults', the main file's and the higher-numbered
    // modules' entries go together with the module's own earlier ones; a
    // module that runs later keeps its own.
    let env = LuaEnv::new("layers-reset-module");
    env.write_defaults(r#"hyperwm.env{ name = "A", value = "1" }"#);
    env.write_main(r#"hyperwm.env{ name = "B", value = "2" }"#);
    env.write_module("99-first.lua", r#"hyperwm.env{ name = "C", value = "3" }"#);
    env.write_module(
        "50-reset.lua",
        r#"hyperwm.env{ name = "D", value = "4" }
hyperwm.reset_list("env")
hyperwm.env{ name = "E", value = "5" }"#,
    );
    env.write_module("10-last.lua", r#"hyperwm.env{ name = "F", value = "6" }"#);
    let m = start(&env);
    assert_eq!(config_errors(), Vec::<String>::new());
    assert_eq!(signatures(&m, "env"), ["name=E;value=5", "name=F;value=6"]);
    drop(m);
    stop_manager();
}

#[test]
fn an_unknown_list_or_identity_field_is_an_error_with_file_and_line_and_removes_nothing() {
    let env = LuaEnv::new("layers-remove-errors");
    env.write_defaults(r#"hyperwm.env{ name = "A", value = "1" }"#);
    let main = env.write_main(
        r#"hyperwm.remove("nope", { name = "A" })
hyperwm.remove("env", { colour = "A" })
hyperwm.reset_list("nope")"#,
    );
    let m = start(&env);
    let errors = config_errors();
    for line in 1..=3 {
        assert!(
            errors
                .iter()
                .any(|e| e.starts_with(&format!("{}:{line}: ", main.display()))),
            "line {line}: {errors:?}"
        );
    }
    assert_eq!(signatures(&m, "env"), ["name=A;value=1"]);
    drop(m);
    stop_manager();
}

// ---------------------------------------------------------------------------
// The watcher's file filter at the manager level (SPEC 3.5)
// ---------------------------------------------------------------------------

#[test]
fn a_module_directory_created_after_the_start_is_watched() {
    let env = LuaEnv::new("layers-watch-created");
    env.write_main("hyperwm.config{ general = { border_size = 2 } }\n");
    let m = start(&env);
    assert!(!env.module_dir().exists());
    env.write_module(
        "10-late.lua",
        "hyperwm.config{ general = { border_size = 3 } }\n",
    );
    env.write_module(
        "20-late.lua",
        "hyperwm.config{ decoration = { rounding = 7 } }\n",
    );
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 7);
    assert_eq!(border_size(), 3, "the module wins over the main file");
    drop(m);
    stop_manager();
}

#[test]
fn deleting_and_renaming_over_a_module_reload() {
    let env = LuaEnv::new("layers-watch-rename");
    let module = env.write_module(
        "10-x.lua",
        "hyperwm.config{ decoration = { rounding = 4 } }\n",
    );
    let m = start(&env);
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 4);

    // an editor's save: a temporary file renamed over the module
    let temp = env.module_dir().join(".10-x.lua.tmp");
    std::fs::write(&temp, "hyperwm.config{ decoration = { rounding = 6 } }\n").expect("temp");
    std::fs::rename(&temp, &module).expect("rename over");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 6);

    std::fs::remove_file(&module).expect("delete");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 0);
    drop(m);
    stop_manager();
}

#[test]
fn editor_temporary_names_and_the_other_programs_files_do_not_reload() {
    let env = LuaEnv::new("layers-watch-filter");
    env.write_module(
        "10-x.lua",
        "hyperwm.config{ decoration = { rounding = 4 } }\n",
    );
    let m = start(&env);
    let dir = env.module_dir();
    for name in [
        ".#10-x.lua",
        "10-x.lua~",
        ".10-x.lua.swp",
        "4913",
        "notes.txt",
    ] {
        std::fs::write(dir.join(name), "x\n").expect("a temporary name");
    }
    // the other programs' files share $CFG and must not reload HyperWM
    env.write_config_file("hyper-shell.lua", "x = 1\n");
    env.write_config_file("hyper-shell.lua.d/10-y.lua", "x = 1\n");
    env.write_config_file("hyperde.lua", "x = 1\n");
    assert!(!env.watcher_reloads_within(&m, Duration::from_millis(600)));
    drop(m);
    stop_manager();
}

#[test]
fn a_required_helper_and_a_symlink_target_are_watched() {
    let env = LuaEnv::new("layers-watch-helper");
    let helper = env.write_config_file("hyperwm.lua.d/lib/shared.lua", "return { rounding = 4 }\n");
    // the main file is a link to a file elsewhere
    let real = env.root.join("elsewhere/real-main.lua");
    lua_env::write_file(
        &real,
        "local s = require('shared')\nhyperwm.config{ decoration = { rounding = s.rounding } }\n",
    );
    std::os::unix::fs::symlink(&real, env.main_file()).expect("the link");
    let m = start(&env);
    assert_eq!(config_errors(), Vec::<String>::new());
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 4);

    // the helper changes
    std::fs::write(&helper, "return { rounding = 5 }\n").expect("helper");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 5);

    // the link's target changes
    std::fs::write(
        &real,
        "local s = require('shared')\nhyperwm.config{ decoration = { rounding = s.rounding + 1 } }\n",
    )
    .expect("target");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(ConfigValue::<i64>::new("decoration:rounding").get(), 6);
    drop(m);
    stop_manager();
}
