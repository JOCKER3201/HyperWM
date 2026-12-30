// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// hyperwm-lua's engine on a recording host: the configuration API's
// conversions, binds and submaps, the dispatcher helpers, eval, callbacks
// and the watchdog. Expected values come from docs/SCRIPTING.md.

mod common;

use common::{Tree, errors, host, s};
use hyperwm_lua::hypertk_luaconf::stage::Assembled;
use hyperwm_lua::{CallbackId, Engine, LUA_DISPATCHER, Value, lower_lua_action};

fn field(entry: &Assembled, name: &str) -> Option<Value> {
    entry
        .entry
        .fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

#[test]
fn config_tables_name_options() {
    let tree = Tree::new("engine-config");
    tree.write(
        &tree.main(),
        "hyperwm.config({\n  general = { border_size = 3, col = { active_border = { colors = { 'rgba(ffffffff)' }, angle = 45 } } },\n  ['decoration:blur:passes'] = 2,\n})\n",
    );
    let h = host();
    let generation = h.evaluate(&tree.plan(), None).unwrap();
    assert!(generation.errors.is_empty(), "{:?}", errors(&generation));
    assert_eq!(h.option("general.border_size"), Some(Value::Int(3)));
    assert_eq!(h.option("decoration.blur.passes"), Some(Value::Int(2)));
    assert_eq!(
        h.option("general.col.active_border"),
        Some(Value::Map(
            [
                ("angle".to_string(), Value::Int(45)),
                ("colors".to_string(), Value::List(vec![s("rgba(ffffffff)")])),
            ]
            .into()
        ))
    );
    let recorded = h.recorded();
    let resolved = &recorded.options["general.border_size"];
    assert_eq!(resolved.origin.line, Some(1));
}

#[test]
fn binds_take_functions_strings_and_tables_and_submaps() {
    let tree = Tree::new("engine-binds");
    tree.write(
        &tree.main(),
        r#"hyperwm.bind("SUPER + Q", "exec kitty --single", { description = "terminal", repeating = true })
hyperwm.bind("SUPER + F", function() end)
hyperwm.define_submap("resize", "reset", function()
  hyperwm.bind("escape", hyperwm.dsp.submap("reset"))
end)
hyperwm.gesture({ fingers = 3, direction = "up", action = function() end })
hyperwm.window_rule({ name = "r", match = { class = "x" }, float = true })
hyperwm.bind{ keys = "SUPER + D", action = "exec menu", desc = "menu" }
"#,
    );
    let h = host();
    let e = Engine::new(h.clone());
    let loaded = e.load(&tree.plan(), None).unwrap();
    assert!(
        loaded.generation.errors.is_empty(),
        "{:?}",
        errors(&loaded.generation)
    );
    h.apply(&loaded.generation);
    let binds = h.list("binds");
    assert_eq!(binds.len(), 4);
    assert_eq!(field(&binds[0], "keys"), Some(s("SUPER + Q")));
    assert_eq!(field(&binds[0], "dispatcher"), Some(s("exec")));
    assert_eq!(field(&binds[0], "arg"), Some(s("kitty --single")));
    assert_eq!(field(&binds[0], "repeating"), Some(Value::Bool(true)));
    assert_eq!(field(&binds[0], "description"), Some(s("terminal")));
    assert_eq!(&*binds[0].entry.origin.file, tree.main().as_path());
    assert_eq!(binds[0].entry.origin.line, Some(1));
    assert!(matches!(
        field(&binds[1], "action"),
        Some(Value::Function(_))
    ));
    assert!(binds[1].entry.has_callback());
    assert_eq!(field(&binds[2], "submap"), Some(s("resize")));
    assert_eq!(field(&binds[2], "submap_reset"), Some(s("reset")));
    assert_eq!(field(&binds[3], "description"), Some(s("menu")));
    assert_eq!(field(&binds[3], "dispatcher"), Some(s("exec")));

    let gestures = h.list("gestures");
    let mut fields = gestures[0].entry.fields.clone();
    lower_lua_action("gestures", &mut fields);
    let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("action"), Some(s("dispatcher")));
    assert_eq!(get("dispatcher"), Some(s(LUA_DISPATCHER)));
    let rules = h.list("window_rules");
    assert_eq!(
        field(&rules[0], "match"),
        Some(Value::Map([("class".to_string(), s("x"))].into()))
    );

    // The bind's function runs through its id; the submap helper dispatches.
    let mut fields = binds[2].entry.fields.clone();
    lower_lua_action("binds", &mut fields);
    let arg = fields
        .iter()
        .find(|(k, _)| k == "arg")
        .map(|(_, v)| v.clone());
    let Some(Value::Str(id)) = arg else {
        panic!("{fields:?}")
    };
    e.call_callback(CallbackId::parse(&id).unwrap()).unwrap();
    assert_eq!(
        h.recorded().dispatches.last().unwrap(),
        &("submap".to_string(), "reset".to_string())
    );
}

#[test]
fn dispatch_helpers_build_classic_calls() {
    let h = std::rc::Rc::new(
        hyperwm_lua::RecordingHost::new(common::catalogue(), common::lists()).with_dispatch_error(
            Box::new(|name, _| (name == "fail").then(|| "it failed".to_string())),
        ),
    );
    let e = Engine::new(h.clone());
    for code in [
        "hyperwm.dispatch(hyperwm.dsp.window.close())",
        "hyperwm.dispatch(hyperwm.dsp.window.move({ workspace = 3, follow = false }))",
        "hyperwm.dispatch(hyperwm.dsp.focus({ direction = 'left' }))",
        "hyperwm.dispatch(hyperwm.dsp.window.fullscreen({ mode = 1, action = 'set', window = 'class:kitty' }))",
        "hyperwm.dispatch(hyperwm.dsp.exec_cmd('foot', { 'float', 'size 800 600' }))",
        "hyperwm.dispatch(hyperwm.dsp.workspace(5))",
        "hyperwm.dispatch(hyperwm.dsp.layoutmsg('togglesplit'))",
        "hyperwm.dispatch('home', 'toggle')",
    ] {
        assert_eq!(e.eval(code, false), "true", "{code}");
    }
    assert_eq!(
        h.recorded().dispatches,
        [
            ("killactive".to_string(), String::new()),
            ("movetoworkspacesilent".into(), "3".into()),
            ("movefocus".into(), "left".into()),
            ("fullscreen".into(), "1 set,class:kitty".into()),
            ("exec".into(), "[float; size 800 600] foot".into()),
            ("workspace".into(), "5".into()),
            ("layoutmsg".into(), "togglesplit".into()),
            ("home".into(), "toggle".into()),
        ]
    );
    assert_eq!(
        e.eval("hyperwm.dispatch('fail')", false),
        "false\thyperwm.dispatch: it failed"
    );
}

#[test]
fn eval_values_errors_and_origins() {
    let h = host();
    let e = Engine::new(h.clone());
    assert_eq!(e.eval("1 + 2", false), "3");
    assert_eq!(e.eval("return nil", false), "nil");
    assert_eq!(e.eval("local x = 1", false), "ok");
    assert!(e.eval("error('x')", false).starts_with("error: "));
    let syntax = e.eval("if true then", true);
    assert!(
        syntax.starts_with("error: 3 ") && syntax.ends_with("<eof>"),
        "{syntax}"
    );
    assert_eq!(
        e.eval("hyperwm.config({ general = { border_size = 9 } })", false),
        "ok"
    );
    assert_eq!(
        e.eval("hyperwm.get_config('general:border_size')", false),
        "9"
    );
    let unknown = e.eval("hyperwm.get_config('x.y')", false);
    assert_eq!(unknown, "nil\tunknown config key 'x.y'");
    // Errors made by eval are in the reply, not reported to the host.
    let r = e.eval("hyperwm.config({ nope = 1 })", false);
    assert_eq!(r, "error: eval:1: unknown config key 'nope'");
    assert!(h.recorded().errors.is_empty());
    // print goes into the reply.
    assert_eq!(e.eval("print('a', 1)", false), "a\t1");
    assert_eq!(
        e.eval("hyperwm.version()", false),
        env!("CARGO_PKG_VERSION")
    );
}

#[test]
fn the_watchdog_and_the_depth_limit_stop_code() {
    let h = host();
    let e = Engine::new(h);
    let r = e.eval("while true do end", false);
    assert!(r.contains("ran longer than 250 ms"), "{r}");
    let r = e.eval("local function f() return f() + 1 end return f()", false);
    assert!(r.starts_with("error: "), "{r}");
    assert_eq!(e.eval("'ok again'", false), "ok again");
}

#[test]
fn callbacks_take_arguments_and_return_values() {
    let tree = Tree::new("engine-callbacks");
    tree.write(
        &tree.main(),
        "hyperwm.bind('SUPER + A', function(a, b) return (a or 0) + (b or 0), { x = 'y' } end)\n",
    );
    let h = host();
    let e = Engine::new(h.clone());
    let generation = e.load(&tree.plan(), None).unwrap().generation;
    h.apply(&generation);
    let binds = h.list("binds");
    let Some(Value::Function(id)) = field(&binds[0], "action") else {
        panic!("{binds:?}");
    };
    let out = e
        .call_function(
            CallbackId(id),
            &[Value::Int(2), Value::Int(3)],
            std::time::Duration::from_millis(100),
        )
        .unwrap();
    assert_eq!(
        out,
        [
            Value::Int(5),
            Value::Map([("x".to_string(), s("y"))].into())
        ]
    );
    assert!(e.call_callback(CallbackId(id + 1000)).is_err());
}
