// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The layered loader against malformed and hostile settings files: cyclic
// tables, bad arguments, writes through nested API tables, refused files,
// runaway code inside API calls and staged values of reused records.

mod common;

use std::rc::Rc;
use std::time::Duration;

use common::{Tree, errors, host, s, set_mode, status, value};
use hyperwm_lua::hypertk_luaconf::lua::Limits;
use hyperwm_lua::hypertk_luaconf::stage::FileStatus;
use hyperwm_lua::{DeferredAction, Engine, Value};

fn engine(host: &Rc<hyperwm_lua::RecordingHost>) -> Engine {
    Engine::new(host.clone())
}

#[test]
fn robustness_cyclic_config_tables_are_reported_not_fatal() {
    let tree = Tree::new("cyclic-config");
    // A table that contains itself under a name that is no option would
    // recurse without end.
    tree.write(
        &tree.module("10-cycle.lua"),
        "local t = {}\nt.loop = t\nhyperwm.config(t)\nhyperwm.config{ general = { gaps_in = 2 } }\n",
    );
    tree.write(
        &tree.main(),
        "local r = {}\nr.self = r\nhyperwm.window_rule(r)\nhyperwm.config{ general = { gaps_out = 3 } }\n",
    );
    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    assert!(matches!(
        status(&generation, &tree.module("10-cycle.lua")),
        FileStatus::Ok
    ));
    assert_eq!(value(&generation, "general.gaps_in"), Some(Value::Int(2)));
    assert_eq!(value(&generation, "general.gaps_out"), Some(Value::Int(3)));
    let errors = errors(&generation);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("10-cycle.lua:3:") && e.contains("nested too deeply")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("hyperwm.lua:3:") && e.contains("nested too deeply")),
        "{errors:?}"
    );
}

#[test]
fn robustness_bad_arguments_never_stop_the_generation() {
    let tree = Tree::new("bad-args");
    tree.write(
        &tree.main(),
        concat!(
            "hyperwm.config(nil)\n",
            "hyperwm.config{ [1] = 2, general = { gaps_in = 'x' } }\n",
            "hyperwm.bind()\n",
            "hyperwm.bind(1, 2, 3)\n",
            "hyperwm.bind('SUPER + Q', 'exec a', 5)\n",
            "hyperwm.remove()\n",
            "hyperwm.remove('nope', {})\n",
            "hyperwm.remove('binds', 'x')\n",
            "hyperwm.reset_list(false)\n",
            "hyperwm.reset_list('nope')\n",
            "hyperwm.unbind('')\n",
            "hyperwm.unbind({})\n",
            "hyperwm.add('nope', {})\n",
            "hyperwm.env()\n",
            "hyperwm.define_submap()\n",
            "hyperwm.define_submap('s', function() error('inside') end)\n",
            "hyperwm.dispatch()\n",
            "hyperwm.dispatch('exec', {})\n",
            "hyperwm.window_rule('x')\n",
            "hyperwm.window_rule({ 1, 2 })\n",
            "hyperwm.window_rule({ name = coroutine.create(function() end) })\n",
            "hyperwm.config{ general = { border_size = 4 } }\n",
        ),
    );
    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    assert!(
        matches!(status(&generation, &tree.main()), FileStatus::Ok),
        "{:?}",
        status(&generation, &tree.main())
    );
    assert_eq!(
        value(&generation, "general.border_size"),
        Some(Value::Int(4))
    );
    // Every bad call is reported with its own line.
    let errors = errors(&generation);
    for line in [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 19, 20, 21,
    ] {
        let tag = format!("hyperwm.lua:{line}:");
        assert!(errors.iter().any(|e| e.contains(&tag)), "{tag} {errors:?}");
    }
}

#[test]
fn robustness_nested_api_tables_do_not_carry_values_across_files() {
    let tree = Tree::new("nested-api");
    // hyperwm.dsp is part of the read-only API: a file cannot plant a
    // helper there for the files after it.
    tree.write(
        &tree.module("20-plant.lua"),
        "hyperwm.config{ general = { gaps_in = 1 } }\nhyperwm.dsp.raw = 1\n",
    );
    tree.write(
        &tree.main(),
        "hyperwm.config{ misc = { probe = type(hyperwm.dsp.raw) } }\n",
    );
    let h = host();
    let generation = engine(&h).load(&tree.plan(), None).unwrap().generation;
    assert_eq!(value(&generation, "misc.probe"), Some(s("function")));
    let FileStatus::Skipped { error } = status(&generation, &tree.module("20-plant.lua")) else {
        panic!("20-plant.lua should be skipped");
    };
    assert!(error.message.contains("read-only"), "{error}");
    assert_eq!(error.line, Some(2));
    assert_eq!(value(&generation, "general.gaps_in"), None);
    // The helpers still work through the read-only view.
    tree.write(
        &tree.module("20-plant.lua"),
        "hyperwm.bind('SUPER + Q', hyperwm.dsp.raw('killactive'))\nhyperwm.dispatch(hyperwm.dsp.raw('exec', 'a'))\n",
    );
    let loaded = engine(&h).load(&tree.plan(), None).unwrap();
    assert!(
        loaded.generation.errors.is_empty(),
        "{:?}",
        errors(&loaded.generation)
    );
    assert_eq!(
        loaded.deferred[0].action,
        DeferredAction::Dispatch {
            name: "exec".into(),
            arg: "a".into()
        }
    );
}

#[test]
fn robustness_refused_modules_reuse_their_last_good_record() {
    let tree = Tree::new("refused");
    let module = tree.module("10-shared.lua");
    tree.write(&module, "hyperwm.config{ general = { gaps_in = 7 } }\n");
    // A module with a lower number runs later and reads the staged value.
    tree.write(
        &tree.module("05-reader.lua"),
        "hyperwm.config{ general = { gaps_out = hyperwm.get_config('general.gaps_in') + 1 } }\n",
    );
    let h = host();
    let e = engine(&h);
    let first = e.load(&tree.plan(), None).unwrap().generation;
    assert_eq!(value(&first, "general.gaps_out"), Some(Value::Int(8)));

    // Others may write the module now: it is refused and never runs, its
    // last good values apply, and the main file reads them staged.
    tree.write(
        &module,
        "hyperwm.config{ general = { gaps_in = 99 } }\nhyperwm.dispatch('exec', 'never')\n",
    );
    set_mode(&module, 0o666);
    let loaded = e.load(&tree.plan(), Some(&first)).unwrap();
    let second = loaded.generation;
    assert!(
        matches!(
            status(&second, &module),
            FileStatus::ReusedLastGood { error, .. } if error.message.contains("refused")
        ),
        "{:?}",
        status(&second, &module)
    );
    assert_eq!(value(&second, "general.gaps_in"), Some(Value::Int(7)));
    assert_eq!(value(&second, "general.gaps_out"), Some(Value::Int(8)));
    assert!(loaded.deferred.is_empty());

    // At startup the refused module is left out.
    let fresh = e.load(&tree.plan(), None).unwrap().generation;
    assert!(matches!(
        status(&fresh, &module),
        FileStatus::Refused { .. }
    ));
    assert_eq!(value(&fresh, "general.gaps_in"), None);
    assert_eq!(value(&fresh, "general.gaps_out"), Some(Value::Int(6)));
}

#[test]
fn robustness_api_calls_cannot_swallow_the_time_limit() {
    let tree = Tree::new("swallow");
    // define_submap and dispatch(function) catch the errors of the
    // function they call; the time limit still fails the file.
    tree.write(
        &tree.module("20-submap.lua"),
        "hyperwm.config{ general = { gaps_in = 1 } }\nhyperwm.define_submap('s', function() while true do end end)\nhyperwm.config{ general = { gaps_out = 1 } }\n",
    );
    tree.write(
        &tree.module("10-dispatch.lua"),
        "hyperwm.dispatch(function() while true do end end)\nhyperwm.config{ general = { border_size = 9 } }\n",
    );
    tree.write(
        &tree.main(),
        "hyperwm.config{ misc = { launcher = 'main' } }\n",
    );
    let h = host();
    let e = engine(&h);
    e.set_limits(Limits {
        per_file: Duration::from_millis(100),
        per_generation: Duration::from_millis(1000),
        memory: None,
    });
    let generation = e.load(&tree.plan(), None).unwrap().generation;
    for name in ["20-submap.lua", "10-dispatch.lua"] {
        let FileStatus::Skipped { error } = status(&generation, &tree.module(name)) else {
            panic!(
                "{name} should be skipped: {:?}",
                status(&generation, &tree.module(name))
            );
        };
        assert!(error.message.contains("ran longer than 100 ms"), "{error}");
    }
    assert_eq!(value(&generation, "general.gaps_in"), None);
    assert_eq!(value(&generation, "general.gaps_out"), None);
    assert_eq!(value(&generation, "general.border_size"), None);
    assert_eq!(value(&generation, "misc.launcher"), Some(s("main")));
}

#[test]
fn robustness_get_config_sees_the_staged_reused_values_of_a_failed_file() {
    let tree = Tree::new("staged-reuse");
    let module = tree.module("10-a.lua");
    tree.write(&module, "hyperwm.config{ general = { border_size = 5 } }\n");
    // The probe has a lower number, so it runs after 10-a.lua.
    tree.write(
        &tree.module("05-probe.lua"),
        "hyperwm.config{ misc = { probe = hyperwm.get_config('general.border_size') } }\n",
    );
    let h = host();
    let e = engine(&h);
    let first = e.load(&tree.plan(), None).unwrap().generation;
    assert_eq!(value(&first, "misc.probe"), Some(Value::Int(5)));
    tree.write(
        &module,
        "hyperwm.config{ general = { border_size = 50 } }\nerror('x')\n",
    );
    let second = e.load(&tree.plan(), Some(&first)).unwrap().generation;
    assert_eq!(value(&second, "misc.probe"), Some(Value::Int(5)));
    // Unset everywhere: the built-in value.
    std::fs::remove_file(&module).unwrap();
    let third = e.load(&tree.plan(), Some(&second)).unwrap().generation;
    assert_eq!(value(&third, "misc.probe"), Some(Value::Int(1)));
}

#[test]
fn robustness_the_runtime_watchdog_cannot_be_caught_in_a_loop() {
    let h = host();
    let e = engine(&h);
    // pcall in a loop would catch every stop of the watchdog and run on.
    let reply = e.eval(
        "while true do pcall(function() while true do end end) end",
        false,
    );
    assert!(reply.contains("ran longer than 250 ms"), "{reply}");
    // The state works normally afterwards.
    assert_eq!(e.eval("1 + 1", false), "2");
    assert_eq!(e.eval("pcall(error, 'x')", false), "false\tx");
}
