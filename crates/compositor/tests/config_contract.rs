// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (fleet-4 integration; contract C of the settings files): what
// the settings app relies on when it edits hyperwm.lua. Every identity that
// `j/configsources` reports, written back as `hyperwm.remove("<list>", {
// <identity fields> })` exactly as reported, removes that entry, for every
// list; and every `configerrors` line of a failing file starts with
// `<planned path>:<line>:` (contract C.1 and C.2, SPEC 2.5, 2.6 and 3.2).

mod lua_env;

use std::collections::BTreeMap;

use hyperwm_compositor::config::config_manager::IConfigManager;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::registry;
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::sources::sources_json;
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};
use hyperwm_utils::memory::{Pinned, make_unique};
use lua_env::{LuaEnv, config_errors, stop_manager};

/// Every list of contract C.1.
const LISTS: [&str; 12] = [
    "monitors",
    "devices",
    "binds",
    "curves",
    "animations",
    "gestures",
    "window_rules",
    "layer_rules",
    "workspace_rules",
    "env",
    "exec",
    "permissions",
];

/// One entry of every list, with the identities that are easy to get wrong:
/// binds with a trigger flag and a submap, a mouse bind with modifiers out
/// of their canonical order, a bind without modifiers, a gesture with
/// modifiers, a device name with spaces, a permission whose binary is a
/// regular expression with spaces.
const ENTRIES: &str = r#"
hyperwm.monitor{ output = "TEST-9", mode = "1920x1080@60", position = "0x0", scale = "1" }
hyperwm.device{ name = "test keyboard two", repeat_rate = 30 }
hyperwm.bind{ keys = "SHIFT + SUPER + ALT + mouse:274", dispatcher = "mouse", arg = "movewindow", mouse = true }
hyperwm.bind{ keys = "CTRL + ALT + Delete", dispatcher = "exec", arg = "true", release = true, submap = "resize" }
hyperwm.bind{ keys = "SUPER + F5", dispatcher = "exec", arg = "true", repeating = true }
hyperwm.bind{ keys = "XF86AudioPlay", dispatcher = "exec", arg = "true", locked = true }
hyperwm.curve{ name = "testCurve", type = "bezier", points = { { 0.1, 0.2 }, { 0.3, 1.0 } } }
hyperwm.animation{ leaf = "layers", enabled = true, speed = 3.0, bezier = "testCurve" }
hyperwm.gesture{ fingers = 4, direction = "Up", action = "dispatcher", dispatcher = "exec", arg = "true", mods = "super shift" }
hyperwm.window_rule{ name = "test-rule", float = true, match = { class = "^test$" } }
hyperwm.layer_rule{ name = "test-layer-rule", blur = true, match = { namespace = "test-bar" } }
hyperwm.workspace_rule{ workspace = "5", persistent = true }
hyperwm.env{ name = "TEST_VARIABLE", value = "1" }
hyperwm.exec{ name = "test-exec", command = "true", when = "reload" }
hyperwm.permission{ binary = "^/usr/bin/test program( --flag)?$", type = "screencopy", mode = "allow" }
"#;

fn start(env: &LuaEnv) -> Pinned<LuaConfigManager> {
    if !registry().contains("exec") {
        register_builtins(&registry());
    }
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    env.start()
}

/// The identities of the committed generation's entries, per list, as
/// `j/configsources` reports them.
fn reported_identities(m: &LuaConfigManager) -> BTreeMap<String, Vec<BTreeMap<String, String>>> {
    let report: serde_json::Value =
        serde_json::from_str(&sources_json(m)).expect("j/configsources is JSON");
    let mut out: BTreeMap<String, Vec<BTreeMap<String, String>>> = BTreeMap::new();
    for entry in report["lists"].as_array().expect("the lists") {
        let list = entry["list"].as_str().expect("a list name").to_string();
        let Some(identity) = entry["identity"].as_object() else {
            continue;
        };
        let identity = identity
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().expect("a text field").to_string()))
            .collect();
        out.entry(list).or_default().push(identity);
    }
    out
}

/// A Lua string literal.
fn lua_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `hyperwm.remove(list, identity)` with the identity's fields as reported.
fn remove_statement(list: &str, identity: &BTreeMap<String, String>) -> String {
    let fields: Vec<String> = identity
        .iter()
        .map(|(k, v)| format!("[{}] = {}", lua_string(k), lua_string(v)))
        .collect();
    format!(
        "hyperwm.remove({}, {{ {} }})\n",
        lua_string(list),
        fields.join(", ")
    )
}

#[test]
fn every_reported_identity_removes_its_entry_in_every_list() {
    // The packaged defaults and a main file with one entry of every list:
    // every reported identity, appended to the main file as the settings app
    // writes it (contract C.2 step 7), removes the entry wherever it comes
    // from, and no remove() is an error. (The HyperDE mode overlay's binds
    // call the embedded shell's dispatcher, which this test has not.)
    let env = LuaEnv::with_packaged_defaults("contract-identities");
    env.write_main(ENTRIES);
    let m = start(&env);
    assert_eq!(config_errors(), Vec::<String>::new());

    let before = reported_identities(&m);
    for list in LISTS {
        assert!(
            before.get(list).is_some_and(|v| !v.is_empty()),
            "no identity reported for {list}: {before:?}"
        );
    }
    let mut code = String::from(ENTRIES);
    for (list, identities) in &before {
        for identity in identities {
            code.push_str(&remove_statement(list, identity));
        }
    }
    env.write_main(&code);
    m.reload();
    assert_eq!(config_errors(), Vec::<String>::new(), "{code}");
    let after = reported_identities(&m);
    assert!(
        after.values().all(Vec::is_empty),
        "entries left after removing every reported identity: {after:?}"
    );
    drop(m);
    stop_manager();
}

#[test]
fn configerrors_lines_start_with_the_planned_path_and_the_line() {
    // A failing module, a refused value in the main file and a bad remove()
    // in another module: each configerrors line starts with the planned
    // path of its file and the line of the call (contract C.1).
    let env = LuaEnv::new("contract-errors");
    let main = env.write_main("hyperwm.config{ general = { gaps_in = 1 } }\n\nhyperwm.config{ general = { border_size = \"wide\" } }\n");
    let failing = env.write_module("10-fails.lua", "local x = 1\nerror(\"the module fails\")\n");
    let remove = env.write_module(
        "20-remove.lua",
        "-- a comment\nhyperwm.remove(\"binds\", { colour = \"red\" })\n",
    );
    let m = start(&env);
    let errors = config_errors();
    for (path, line) in [(&main, 3), (&failing, 2), (&remove, 2)] {
        let prefix = format!("{}:{line}:", path.display());
        assert!(
            errors.iter().any(|e| e.starts_with(&prefix)),
            "no configerrors line starts with {prefix}: {errors:?}"
        );
    }
    for e in &errors {
        assert!(
            [&main, &failing, &remove]
                .iter()
                .any(|p| e.starts_with(&format!("{}:", p.display()))),
            "a configerrors line without its file: {e}"
        );
    }
    drop(m);
    stop_manager();
}
