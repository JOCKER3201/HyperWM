// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The layered loader (crate::loader) on a recording host: priority and
// provenance, per-file isolation, the require rules, per-file staging and
// last-good reuse, deferred actions, staged get_config, remove and
// reset_list, safe mode, counted callbacks, the time limits and the commit.

mod common;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use common::{Tree, errors, host, s, status, value};
use hyperwm_lua::hypertk_luaconf::lua::Limits;
use hyperwm_lua::hypertk_luaconf::plan::LayerKind;
use hyperwm_lua::hypertk_luaconf::stage::FileStatus;
use hyperwm_lua::mlua;
use hyperwm_lua::value::KeyPath;
use hyperwm_lua::{DeferredAction, Engine, Value};

fn engine(host: &Rc<hyperwm_lua::RecordingHost>) -> Engine {
    Engine::new(host.clone())
}

#[test]
fn loader_priority_follows_the_ranks() {
    let tree = Tree::new("priority");
    // Every file appends its tag to misc.order through the staged value and
    // sets border_size; the files run weakest first.
    let file = |tag: &str, size: i64| {
        format!(
            "hyperwm.config{{ misc = {{ order = hyperwm.get_config('misc.order') .. '{tag},' }} }}\nhyperwm.config{{ general = {{ border_size = {size} }} }}\n"
        )
    };
    tree.write(&tree.defaults_main(), &file("dmain", 1));
    tree.write(&tree.defaults_module("99-a.lua"), &file("d99", 2));
    tree.write(&tree.defaults_module("00-b.lua"), &file("d00", 3));
    tree.write(&tree.overlay_main(), &file("omain", 4));
    tree.write(&tree.overlay_module("50-o.lua"), &file("o50", 5));
    tree.write(&tree.main(), &file("main", 6));
    tree.write(&tree.module("99-z.lua"), &file("u99", 7));
    tree.write(&tree.module("10-y.lua"), &file("u10", 8));
    tree.write(&tree.module("00-x.lua"), &file("u00", 9));

    let h = host();
    let e = engine(&h);
    let generation = e
        .load(&tree.plan_with(Some("hyperde"), false), None)
        .unwrap()
        .generation;
    assert!(generation.errors.is_empty(), "{:?}", errors(&generation));
    assert_eq!(
        value(&generation, "misc.order"),
        Some(s("dmain,d99,d00,omain,o50,main,u99,u10,u00,"))
    );
    let resolved = generation
        .resolve(&KeyPath::parse_dotted("general.border_size"))
        .unwrap();
    assert_eq!(resolved.value, Value::Int(9));
    assert_eq!(&*resolved.origin.file, tree.module("00-x.lua").as_path());
    assert_eq!(resolved.origin.line, Some(2));
    assert_eq!(resolved.origin.kind, LayerKind::Module);
    let chain: Vec<Value> = resolved.chain.iter().map(|(v, _)| v.clone()).collect();
    assert_eq!(chain, (1..=8).rev().map(Value::Int).collect::<Vec<_>>());
    assert_eq!(resolved.chain[0].1.kind, LayerKind::Module);
    assert_eq!(resolved.chain[2].1.kind, LayerKind::Main);
    assert_eq!(resolved.chain[3].1.kind, LayerKind::ModeDefaults);
    assert_eq!(resolved.chain[5].1.kind, LayerKind::Defaults);

    // Without the 00- module, 10- wins, then 99-, then the main file.
    let load_size = || {
        value(
            &e.load(&tree.plan_with(Some("hyperde"), false), None)
                .unwrap()
                .generation,
            "general.border_size",
        )
    };
    std::fs::remove_file(tree.module("00-x.lua")).unwrap();
    assert_eq!(load_size(), Some(Value::Int(8)));
    std::fs::remove_file(tree.module("10-y.lua")).unwrap();
    assert_eq!(load_size(), Some(Value::Int(7)));
    std::fs::remove_file(tree.module("99-z.lua")).unwrap();
    assert_eq!(load_size(), Some(Value::Int(6)));
    // Without the user's files the overlay's modules win over its main file.
    std::fs::remove_file(tree.main()).unwrap();
    assert_eq!(load_size(), Some(Value::Int(5)));
    // Without the overlay (standalone) and the user's files the base
    // defaults' modules win over its main file.
    let generation = e
        .load(&tree.plan_with(None, true), None)
        .unwrap()
        .generation;
    assert_eq!(
        value(&generation, "general.border_size"),
        Some(Value::Int(3))
    );
    assert_eq!(value(&generation, "misc.order"), Some(s("dmain,d99,d00,")));
}

#[test]
fn loader_isolates_the_files() {
    let tree = Tree::new("isolation");
    tree.write(&tree.module("10-x.lua"), "shared = 1\nlocal mine = 2\n");
    tree.write(
        &tree.module("20-y.lua"),
        "hyperwm.config{ misc = { probe = tostring(shared) .. ',' .. tostring(_G.shared) } }\n",
    );
    tree.write(
        &tree.module("30-base.lua"),
        "hyperwm.config{ general = { gaps_in = 1 } }\ngetmetatable(_G).__index.injected = 1\n",
    );
    tree.write(
        &tree.module("40-api.lua"),
        "hyperwm.config{ general = { gaps_out = 1 } }\nhyperwm.extra = 1\n",
    );
    tree.write(
        &tree.main(),
        "hyperwm.config{ misc = { order = tostring(shared) } }\n",
    );

    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    assert_eq!(value(&generation, "misc.probe"), Some(s("nil,nil")));
    assert_eq!(value(&generation, "misc.order"), Some(s("nil")));
    // Writing the shared base or the API table fails the file (and its
    // earlier writes are gone).
    let FileStatus::Skipped { error } = status(&generation, &tree.module("30-base.lua")) else {
        panic!("30-base.lua should be skipped");
    };
    assert!(
        error.message.contains("shared globals are read-only"),
        "{error}"
    );
    assert_eq!(error.line, Some(2));
    assert_eq!(value(&generation, "general.gaps_in"), None);
    let FileStatus::Skipped { error } = status(&generation, &tree.module("40-api.lua")) else {
        panic!("40-api.lua should be skipped");
    };
    assert!(
        error
            .message
            .contains("hyperwm is read-only (cannot set 'extra')"),
        "{error}"
    );
    assert_eq!(value(&generation, "general.gaps_out"), None);
}

#[test]
fn loader_require_rules() {
    let tree = Tree::new("require");
    // A module requiring another planned module is refused; that module
    // still runs at its own rank.
    tree.write(
        &tree.module("99-a.lua"),
        "require('./00-b')\nhyperwm.config{ misc = { launcher = 'from-99' } }\n",
    );
    tree.write(
        &tree.module("00-b.lua"),
        "hyperwm.config{ general = { border_size = 4 } }\n",
    );
    tree.write(
        &tree.module("10-x.lua"),
        "hyperwm.config{ general = { border_size = 3 } }\n",
    );
    tree.write(&tree.module("20-main.lua"), "require('../hyperwm.lua')\n");
    // lib helpers: once per requiring file, at its rank, with their own
    // provenance.
    tree.write(
        &tree.lib("count.lua"),
        "hyperwm.config{ misc = { count = hyperwm.get_config('misc.count') + 1 } }\nreturn 7\n",
    );
    tree.write(
        &tree.module("30-lib.lua"),
        "local a = require('count')\nlocal b = require('count')\nhyperwm.config{ general = { gaps_in = a + b } }\n",
    );
    tree.write(&tree.main(), "require('count')\n");

    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    let FileStatus::Skipped { error } = status(&generation, &tree.module("99-a.lua")) else {
        panic!("99-a.lua should be skipped");
    };
    assert!(
        error
            .message
            .contains("modules of hyperwm.lua.d load automatically"),
        "{error}"
    );
    assert_eq!(value(&generation, "misc.launcher"), None);
    assert_eq!(
        value(&generation, "general.border_size"),
        Some(Value::Int(4))
    );
    let FileStatus::Skipped { error } = status(&generation, &tree.module("20-main.lua")) else {
        panic!("20-main.lua should be skipped");
    };
    assert!(
        error
            .message
            .contains("is a settings file that loads automatically"),
        "{error}"
    );
    assert_eq!(value(&generation, "general.gaps_in"), Some(Value::Int(14)));
    // Once per requiring file: 30-lib.lua and the main file.
    let count = generation
        .resolve(&KeyPath::parse_dotted("misc.count"))
        .unwrap();
    assert_eq!(count.value, Value::Int(2));
    assert_eq!(&*count.origin.file, tree.lib("count.lua").as_path());
    assert_eq!(count.origin.line, Some(1));
    // The module runs after the main file, so its count is the last write.
    assert_eq!(count.origin.kind, LayerKind::Module);
    assert_eq!(count.chain[0].1.kind, LayerKind::Main);
    assert!(generation.required_paths().contains(&tree.lib("count.lua")));
}

#[test]
fn loader_a_failing_file_keeps_its_last_good_record() {
    let tree = Tree::new("staging");
    let h = host();
    let e = engine(&h);
    tree.write(
        &tree.module("20-binds.lua"),
        "hyperwm.config{ general = { gaps_in = 11 } }\nhyperwm.bind('SUPER + A', 'exec a')\nhyperwm.bind('SUPER + F', function() end)\n",
    );
    // A module with a lower number runs later and sees the staged value.
    tree.write(
        &tree.module("10-derived.lua"),
        "hyperwm.config{ general = { gaps_out = hyperwm.get_config('general.gaps_in') * 2 } }\n",
    );
    let first = e.load(&tree.plan(), None).unwrap().generation;
    assert!(first.errors.is_empty(), "{:?}", errors(&first));
    assert_eq!(value(&first, "general.gaps_out"), Some(Value::Int(22)));

    // The module breaks after it set a value: none of its writes apply,
    // its last good plain values do, its Lua function bind is dropped.
    tree.write(
        &tree.module("20-binds.lua"),
        "hyperwm.config{ general = { gaps_in = 99 } }\nhyperwm.dispatch('should', 'not run')\nerror('broken')\n",
    );
    let loaded = e.load(&tree.plan(), Some(&first)).unwrap();
    let second = loaded.generation;
    let FileStatus::ReusedLastGood {
        error,
        dropped_callbacks,
    } = status(&second, &tree.module("20-binds.lua"))
    else {
        panic!("20-binds.lua should keep its last good record");
    };
    assert_eq!(error.line, Some(3));
    assert!(error.message.contains("broken"), "{error}");
    assert_eq!(*dropped_callbacks, 1);
    assert_eq!(value(&second, "general.gaps_in"), Some(Value::Int(11)));
    // The later module reads the value that will apply.
    assert_eq!(value(&second, "general.gaps_out"), Some(Value::Int(22)));
    h.apply(&second);
    let binds = h.list("binds");
    assert_eq!(binds.len(), 1);
    assert!(!binds[0].entry.has_callback());
    assert!(loaded.deferred.is_empty());
    assert!(
        errors(&second)
            .iter()
            .any(|e| e.contains("last good settings kept, 1 Lua callback inactive until fixed")),
        "{:?}",
        errors(&second)
    );

    // At startup the same file is skipped.
    let fresh = e.load(&tree.plan(), None).unwrap().generation;
    assert!(matches!(
        status(&fresh, &tree.module("20-binds.lua")),
        FileStatus::Skipped { .. }
    ));
    assert_eq!(value(&fresh, "general.gaps_in"), None);
    assert_eq!(value(&fresh, "general.gaps_out"), Some(Value::Int(10)));
}

#[test]
fn loader_syntax_errors_are_found_before_anything_runs() {
    let tree = Tree::new("syntax");
    tree.write(&tree.module("10-bad.lua"), "hyperwm.config{ general = {\n");
    tree.write(
        &tree.main(),
        "hyperwm.config{ general = { gaps_in = 1 } }\n",
    );
    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    let FileStatus::Skipped { error } = status(&generation, &tree.module("10-bad.lua")) else {
        panic!("10-bad.lua should be skipped");
    };
    assert_eq!(
        error.file.as_deref(),
        Some(tree.module("10-bad.lua").as_path())
    );
    assert!(error.line.is_some());
    assert_eq!(value(&generation, "general.gaps_in"), Some(Value::Int(1)));
}

#[test]
fn loader_reports_bad_keys_and_values_with_positions() {
    let tree = Tree::new("errors");
    tree.write(
        &tree.main(),
        "hyperwm.config{\n  general = { border_size = 'x', gaps_in = 3, nope = 1 },\n}\nhyperwm.window_rule{ 1 }\nhyperwm.remove('binds', { color = 'red' })\nhyperwm.reset_list('nothing')\n",
    );
    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    let main = tree.main().display().to_string();
    let errs = errors(&generation);
    assert_eq!(value(&generation, "general.gaps_in"), Some(Value::Int(3)));
    assert_eq!(value(&generation, "general.border_size"), None);
    for expected in [
        format!("{main}:1: error setting 'general.border_size': "),
        format!("{main}:1: unknown config key 'general.nope'"),
        format!("{main}:4: hyperwm.window_rule: expected a table with named fields, got a list"),
        format!("{main}:5: hyperwm.remove: binds: unknown identity field 'color'"),
        format!("{main}:6: hyperwm.reset_list: unknown list 'nothing'"),
    ] {
        assert!(
            errs.iter().any(|e| e.starts_with(&expected)),
            "missing {expected:?} in {errs:?}"
        );
    }
    assert!(matches!(status(&generation, &tree.main()), FileStatus::Ok));
}

#[test]
fn loader_defers_dispatches_to_the_commit() {
    let tree = Tree::new("deferred");
    tree.write(
        &tree.module("10-ok.lua"),
        "local ok = hyperwm.dispatch('workspace', 3)\nhyperwm.exec_cmd('foot')\nhyperwm.dispatch(hyperwm.dsp.window.close())\nhyperwm.config{ misc = { probe = ok } }\n",
    );
    tree.write(
        &tree.module("20-fails.lua"),
        "hyperwm.dispatch('never', '')\nerror('late')\n",
    );
    let h = host();
    let e = engine(&h);
    let pending = e.evaluate(&tree.plan(), None).unwrap();
    assert!(h.recorded().dispatches.is_empty());
    assert_eq!(
        value(&pending.generation, "misc.probe"),
        Some(Value::Bool(true))
    );
    let actions: Vec<DeferredAction> = pending.deferred.iter().map(|d| d.action.clone()).collect();
    let dispatch = |name: &str, arg: &str| DeferredAction::Dispatch {
        name: name.into(),
        arg: arg.into(),
    };
    assert_eq!(
        actions,
        [
            dispatch("workspace", "3"),
            dispatch("exec", "foot"),
            dispatch("killactive", "")
        ]
    );
    assert_eq!(
        &*pending.deferred[1].origin.file,
        tree.module("10-ok.lua").as_path()
    );
    assert_eq!(pending.deferred[1].origin.line, Some(2));
    let loaded = e.commit(pending);
    assert!(e.run_deferred(&loaded.deferred).is_empty());
    assert_eq!(
        h.recorded().dispatches,
        [
            ("workspace".to_string(), "3".to_string()),
            ("exec".into(), "foot".into()),
            ("killactive".into(), String::new())
        ]
    );
    // After the load dispatches run at once.
    assert_eq!(e.eval("hyperwm.dispatch('later', 'x')", false), "true");
    assert_eq!(h.recorded().dispatches.len(), 4);
}

#[test]
fn loader_staged_get_config() {
    let tree = Tree::new("staged");
    tree.write(
        &tree.defaults_main(),
        "hyperwm.config{ general = { gaps_in = 5 } }\nhyperwm.config{ misc = { probe = hyperwm.get_config('general.gaps_out') } }\n",
    );
    tree.write(
        &tree.main(),
        "hyperwm.config{ general = { gaps_in = hyperwm.get_config('general.gaps_in') + 2 } }\nhyperwm.config{ general = { gaps_in = hyperwm.get_config('general:gaps_in') + 1 } }\nlocal v, m = hyperwm.get_config('no.such')\nhyperwm.config{ misc = { order = m } }\n",
    );
    let h = host();
    let e = engine(&h);
    let generation = e.load(&tree.plan(), None).unwrap().generation;
    assert_eq!(value(&generation, "general.gaps_in"), Some(Value::Int(8)));
    // Not set by any lower file: the built-in.
    assert_eq!(value(&generation, "misc.probe"), Some(Value::Int(20)));
    assert_eq!(
        value(&generation, "misc.order"),
        Some(s("unknown config key 'no.such'"))
    );
    // After the load get_config reads the host's live value.
    h.apply(&generation);
    assert_eq!(e.eval("hyperwm.get_config('general.gaps_in')", false), "8");
}

#[test]
fn loader_remove_and_reset_list() {
    let tree = Tree::new("remove");
    tree.write(
        &tree.defaults_main(),
        r#"hyperwm.bind("SUPER + Q", "killactive")
hyperwm.bind("SUPER + E", "exec files")
hyperwm.bind("SUPER + T", "exec term")
hyperwm.window_rule{ name = "float-dialogs", match = { class = "dialog" }, float = true }
hyperwm.window_rule{ match = { class = "x" }, tile = true }
hyperwm.exec{ name = "bar", command = "bar" }
hyperwm.permission{ binary = "a", type = "screencopy", mode = "deny" }
"#,
    );
    tree.write(
        &tree.module("50-x.lua"),
        r#"hyperwm.unbind("SUPER + Q")
hyperwm.remove("binds", { keys = "super + e" })
hyperwm.bind("SUPER + T", "exec other")
hyperwm.window_rule{ name = "float-dialogs", size = "800 600" }
hyperwm.permission{ binary = "a", type = "screencopy", mode = "allow" }
hyperwm.permission{ binary = "b", type = "screencopy", mode = "ask" }
"#,
    );
    tree.write(
        &tree.main(),
        r#"hyperwm.exec{ name = "mine", command = "mine" }
hyperwm.reset_list("exec")
hyperwm.exec{ name = "late", command = "late" }
hyperwm.bind("SUPER + K", "exec k")
hyperwm.remove("binds", { keys = "SUPER + K" })
"#,
    );
    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    assert!(generation.errors.is_empty(), "{:?}", errors(&generation));
    h.apply(&generation);
    let field = |a: &hyperwm_lua::hypertk_luaconf::stage::Assembled, k: &str| {
        a.entry
            .fields
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
    };
    let binds = h.list("binds");
    assert_eq!(binds.len(), 1);
    assert_eq!(field(&binds[0], "keys"), Some(s("SUPER + T")));
    assert_eq!(field(&binds[0], "arg"), Some(s("other")));
    let rules = h.list("window-rules");
    assert_eq!(rules.len(), 2);
    assert_eq!(field(&rules[0], "float"), Some(Value::Bool(true)));
    assert_eq!(field(&rules[0], "size"), Some(s("800 600")));
    assert_eq!(rules[0].merged_from.len(), 2);
    let exec = h.list("exec");
    assert_eq!(exec.len(), 1);
    assert_eq!(field(&exec[0], "name"), Some(s("late")));
    // First-match lists put the stronger file first.
    let permissions = h.list("permissions");
    let modes: Vec<Option<Value>> = permissions.iter().map(|p| field(p, "mode")).collect();
    assert_eq!(modes, [Some(s("allow")), Some(s("ask"))]);
}

#[test]
fn loader_safe_mode_reads_only_the_defaults() {
    let tree = Tree::new("safe");
    tree.write(
        &tree.defaults_main(),
        "hyperwm.config{ misc = { launcher = hyperwm.safe_mode and 'run' or 'launcher' } }\n",
    );
    tree.write(
        &tree.main(),
        "hyperwm.config{ general = { gaps_in = 1 } }\n",
    );
    let h = host();
    let e = engine(&h);
    let normal = e.load(&tree.plan(), None).unwrap().generation;
    assert_eq!(value(&normal, "misc.launcher"), Some(s("launcher")));
    assert_eq!(value(&normal, "general.gaps_in"), Some(Value::Int(1)));
    let safe = e
        .load(&tree.plan_with(None, true), None)
        .unwrap()
        .generation;
    assert_eq!(value(&safe, "misc.launcher"), Some(s("run")));
    assert_eq!(value(&safe, "general.gaps_in"), None);
    assert!(
        safe.files
            .iter()
            .all(|(f, _)| f.kind == LayerKind::Defaults)
    );
    assert_eq!(e.eval("hyperwm.safe_mode", false), "true");
    assert!(
        e.eval("hyperwm.safe_mode = false", false)
            .contains("hyperwm is read-only")
    );
}

#[test]
fn loader_counts_handlers_per_record_and_retires_the_old_state() {
    let tree = Tree::new("callbacks");
    let h = host();
    let e = engine(&h);
    // An API module's handler registration (like hyperwm.on).
    e.add_extension(Rc::new(|lua: &mlua::Lua, api: &mlua::Table| {
        api.set(
            "on_probe",
            lua.create_function(|lua, f: mlua::Function| {
                let ctx = hyperwm_lua::Context::of(lua).unwrap();
                ctx.register_callback(lua, f)?;
                hyperwm_lua::engine::callback_registered(lua);
                Ok(())
            })?,
        )
    }));
    let retired: Rc<RefCell<Vec<usize>>> = Rc::default();
    let seen = retired.clone();
    e.add_reset_hook(Rc::new(move |lua: &mlua::Lua, _| {
        // The retired state still works while its hooks run.
        let n: usize = lua.load("return 1").eval().unwrap_or(0);
        seen.borrow_mut().push(n);
    }));
    tree.write(
        &tree.module("10-h.lua"),
        "hyperwm.on_probe(function() end)\nhyperwm.on_probe(function() end)\nhyperwm.gesture{ fingers = 3, direction = 'up', action = function() end }\n",
    );
    let first = e.load(&tree.plan(), None).unwrap().generation;
    let record = first.record(&tree.module("10-h.lua")).unwrap();
    assert_eq!(record.callbacks, 2);
    assert!(record.entries[0].has_callback());
    assert_eq!(e.callback_count(), 3);
    assert_eq!(retired.borrow().len(), 1);

    // The new state replaces the old one: eval globals and the old
    // callbacks are gone (the reference's reload case).
    assert_eq!(e.eval("probe_global = true", false), "ok");
    assert_eq!(e.eval("probe_global", false), "true");
    let Some(Value::Function(id)) = record.entries[0]
        .fields
        .iter()
        .find(|(k, _)| k == "action")
        .map(|(_, v)| v.clone())
    else {
        panic!("the gesture keeps its function");
    };
    assert!(e.call_callback(hyperwm_lua::CallbackId(id)).is_ok());
    tree.write(&tree.module("10-h.lua"), "error('broken')\n");
    let second = e.load(&tree.plan(), Some(&first)).unwrap().generation;
    let FileStatus::ReusedLastGood {
        dropped_callbacks, ..
    } = status(&second, &tree.module("10-h.lua"))
    else {
        panic!("10-h.lua should keep its last good record");
    };
    assert_eq!(*dropped_callbacks, 3);
    assert_eq!(e.eval("probe_global", false), "nil");
    assert!(e.call_callback(hyperwm_lua::CallbackId(id)).is_err());
    assert_eq!(e.callback_count(), 0);
    assert_eq!(retired.borrow().len(), 2);
}

#[test]
fn loader_time_limits() {
    let tree = Tree::new("limits");
    tree.write(
        &tree.module("30-loop.lua"),
        "hyperwm.config{ general = { gaps_in = 1 } }\nwhile true do end\n",
    );
    tree.write(
        &tree.module("20-pcall.lua"),
        "pcall(function() while true do end end)\nhyperwm.config{ general = { gaps_out = 1 } }\n",
    );
    tree.write(
        &tree.module("10-late.lua"),
        "hyperwm.config{ general = { border_size = 2 } }\n",
    );
    let h = host();
    let e = engine(&h);
    e.set_limits(Limits {
        per_file: Duration::from_millis(150),
        per_generation: Duration::from_millis(250),
        memory: None,
    });
    let generation = e.load(&tree.plan(), None).unwrap().generation;
    // Modules run from 99 down to 00: 30-loop, 20-pcall, then 10-late.
    let message = |name: &str| match status(&generation, &tree.module(name)) {
        FileStatus::Skipped { error } => error.message.clone(),
        other => panic!("{name}: {other:?}"),
    };
    assert!(
        message("30-loop.lua").contains("ran longer than 150 ms"),
        "{}",
        message("30-loop.lua")
    );
    assert!(
        message("20-pcall.lua").contains("per generation was used up"),
        "{}",
        message("20-pcall.lua")
    );
    assert!(message("10-late.lua").contains("not evaluated"));
    assert_eq!(value(&generation, "general.gaps_in"), None);
    assert_eq!(value(&generation, "general.gaps_out"), None);
    // The live state's watchdog is the runtime one.
    assert!(
        e.eval("while true do end", false)
            .contains("ran longer than 250 ms")
    );
}

#[test]
fn loader_runtime_changes_go_to_the_host() {
    let h = host();
    let e = engine(&h);
    assert_eq!(
        e.eval("hyperwm.config{ general = { gaps_in = 3 } }", false),
        "ok"
    );
    assert_eq!(
        e.eval("hyperwm.bind('SUPER + R', function() end)", false),
        "true"
    );
    assert_eq!(e.eval("hyperwm.unbind('SUPER + R')", false), "true");
    assert_eq!(e.eval("hyperwm.reset_list('window-rules')", false), "true");
    let runtime = h.recorded().runtime;
    assert_eq!(runtime.len(), 4);
    let hyperwm_lua::recording::RuntimeChange::Option {
        name,
        value,
        origin,
    } = &runtime[0]
    else {
        panic!("{:?}", runtime[0]);
    };
    assert_eq!((name.as_str(), value), ("general.gaps_in", &Value::Int(3)));
    assert_eq!(origin.kind, LayerKind::Runtime);
    assert_eq!(&*origin.file, std::path::Path::new("eval"));
    let hyperwm_lua::recording::RuntimeChange::Remove { list, identity, .. } = &runtime[2] else {
        panic!("{:?}", runtime[2]);
    };
    assert_eq!(list, "binds");
    assert_eq!(identity.0.get("key").map(String::as_str), Some("r"));
    let hyperwm_lua::recording::RuntimeChange::Reset { list, .. } = &runtime[3] else {
        panic!("{:?}", runtime[3]);
    };
    assert_eq!(list, "window_rules");
    assert_eq!(h.option("general.gaps_in"), Some(Value::Int(3)));
    assert_eq!(
        e.eval("hyperwm.remove('binds', { color = 'x' })", false),
        "false\thyperwm.remove: binds: unknown identity field 'color'\nerror: eval:1: hyperwm.remove: binds: unknown identity field 'color'"
    );
}

#[test]
fn loader_refuses_while_lua_runs() {
    let tree = Tree::new("busy");
    let h = host();
    let e = engine(&h);
    let inner = e.clone();
    let plan = tree.plan();
    let result: Rc<RefCell<Option<String>>> = Rc::default();
    let out = result.clone();
    e.add_extension(Rc::new(move |lua: &mlua::Lua, api: &mlua::Table| {
        let inner = inner.clone();
        let plan = plan.clone();
        let out = out.clone();
        api.set(
            "reload_now",
            lua.create_function(move |_, ()| {
                *out.borrow_mut() = inner.evaluate(&plan, None).err().map(|e| e.to_string());
                Ok(())
            })?,
        )
    }));
    assert_eq!(e.eval("hyperwm.reload_now()", false), "ok");
    assert_eq!(
        result.borrow().as_deref(),
        Some("hyperwm.lua: the configuration cannot be loaded while Lua code runs")
    );
}

#[test]
fn loader_defers_api_side_effects_and_discards_unused_states() {
    let tree = Tree::new("defer-call");
    let h = host();
    let e = engine(&h);
    // An API module's side effect (like a notification): queued while a
    // file is evaluated, run in the new state after the commit.
    e.add_extension(Rc::new(|lua: &mlua::Lua, api: &mlua::Table| {
        api.set(
            "notify_probe",
            lua.create_function(|lua, text: String| {
                let ctx = hyperwm_lua::Context::of(lua).unwrap();
                if ctx.is_evaluating() {
                    let show = lua.create_function(|lua, text: String| {
                        let host = hyperwm_lua::Context::of(lua).unwrap().host();
                        host.dispatch("shown", &text).map_err(mlua::Error::runtime)
                    })?;
                    ctx.defer_call(lua, show, vec![Value::Str(text)])?;
                    return Ok(false);
                }
                Ok(true)
            })?,
        )
    }));
    let retired: Rc<RefCell<usize>> = Rc::default();
    let count = retired.clone();
    e.add_reset_hook(Rc::new(move |_: &mlua::Lua, _| *count.borrow_mut() += 1));
    tree.write(
        &tree.main(),
        "hyperwm.config{ misc = { probe = hyperwm.notify_probe('hello') } }\n",
    );

    let pending = e.evaluate(&tree.plan(), None).unwrap();
    assert_eq!(
        value(&pending.generation, "misc.probe"),
        Some(Value::Bool(false))
    );
    assert!(matches!(
        pending.deferred[0].action,
        DeferredAction::Call { .. }
    ));
    // Dropped without a commit: its state is retired, the live one stays.
    drop(pending);
    assert_eq!(*retired.borrow(), 1);
    assert!(h.recorded().dispatches.is_empty());

    let loaded = e.load(&tree.plan(), None).unwrap();
    assert_eq!(*retired.borrow(), 2);
    assert!(e.run_deferred(&loaded.deferred).is_empty());
    assert_eq!(
        h.recorded().dispatches,
        [("shown".to_string(), "hello".to_string())]
    );
    assert_eq!(e.eval("hyperwm.notify_probe('now')", false), "true");
}
