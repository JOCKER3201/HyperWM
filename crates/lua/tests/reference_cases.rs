// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The upstream compositor's end-to-end Lua configuration cases (16 of them,
// inspected in the reference tree, not copied), ported where HyperWM's API
// and this crate's scope match. Each case is restated in HyperWM's terms:
//
// | # | Behaviour | Here |
// |---|---|---|
// | 1 | require of an absolute path, a relative path and library modules gives the same result after a reload | `reference_require_survives_reload` |
// | 2 | the special-workspace event passes nil for a deactivated workspace | compositor (unit tests-on-lua) |
// | 3 | toggling the default special workspace by name | compositor (unit tests-on-lua) |
// | 4 | a handler of the unload event runs at reload with the old state's globals | `reference_retired_state_runs_at_reload` (the hook side; the event itself is the compositor's) |
// | 5 | a global set by eval is gone after a reload | `reference_eval_globals_go_at_reload` |
// | 6 | device enumeration matches hyperctl | compositor (unit tests-on-lua) |
// | 7 | a retained keyboard object follows layout changes | compositor (unit tests-on-lua) |
// | 8 | a destroyed window's object reads as expired | compositor (unit tests-on-lua) |
// | 9 | a bind's function is released on unbind | `reference_runtime_unbind_and_reload_release_functions` |
// | 10 | an event subscription's function is released on remove | compositor (unit tests-on-lua) |
// | 11 | a function given for an unknown event is released | compositor (unit tests-on-lua) |
// | 12 | a gesture's functions are released when it is unset | compositor (unit tests-on-lua) |
// | 13 | a gesture with a bad callback table keeps no function | compositor (unit tests-on-lua) |
// | 14 | a one-shot timer's function is released after it fired | compositor (unit tests-on-lua) |
// | 15 | a repeating timer stays until a reload | `reference_runtime_callbacks_stay_until_reload` |
// | 16 | a layout registered by eval is dropped at reload while in use | `reference_runtime_option_is_runtime_layer` (the option side; layouts are the compositor's) |

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{Tree, host, s, value};
use hyperwm_lua::hypertk_luaconf::plan::LayerKind;
use hyperwm_lua::mlua;
use hyperwm_lua::recording::RuntimeChange;
use hyperwm_lua::{CallbackId, Engine, Value};

#[test]
fn reference_require_survives_reload() {
    let tree = Tree::new("ref-require");
    let absolute = tree.root.join("helpers/absolute.lua");
    tree.write(&absolute, "return 'absolute'\n");
    tree.write(&tree.root.join("cfg/relative.lua"), "return 'relative'\n");
    tree.write(&tree.lib("a.lua"), "return 'a'\n");
    tree.write(&tree.lib("b/init.lua"), "return 'b'\n");
    tree.write(
        &tree.main(),
        &format!(
            "local parts = {{ require('{}'), require('./relative'), require('a'), require('b') }}\nhyperwm.config{{ misc = {{ order = table.concat(parts, ':') }} }}\n",
            absolute.display()
        ),
    );
    let h = host();
    let e = Engine::new(h.clone());
    let first = e.load(&tree.plan(), None).unwrap().generation;
    assert!(first.errors.is_empty(), "{:?}", common::errors(&first));
    assert_eq!(
        value(&first, "misc.order"),
        Some(s("absolute:relative:a:b"))
    );
    let second = e.load(&tree.plan(), Some(&first)).unwrap().generation;
    assert_eq!(
        value(&second, "misc.order"),
        Some(s("absolute:relative:a:b"))
    );
    for path in [absolute, tree.lib("a.lua"), tree.lib("b/init.lua")] {
        assert!(
            second.required_paths().contains(&path),
            "{}",
            path.display()
        );
    }
}

#[test]
fn reference_retired_state_runs_at_reload() {
    let tree = Tree::new("ref-unload");
    let h = host();
    let e = Engine::new(h.clone());
    let ran = Rc::new(Cell::new(false));
    let flag = ran.clone();
    e.add_reset_hook(Rc::new(move |lua: &mlua::Lua, _| {
        // The old state's code still runs: the hook calls a function that
        // eval defined in it.
        let f: Option<mlua::Function> = lua.globals().get("on_unload_probe").ok();
        if let Some(f) = f {
            flag.set(f.call::<String>(()).ok().as_deref() == Some("unloading"));
        }
    }));
    e.add_extension(Rc::new(|lua: &mlua::Lua, api: &mlua::Table| {
        api.set(
            "keep_for_unload",
            lua.create_function(|lua, f: mlua::Function| {
                lua.globals().raw_set("on_unload_probe", f)
            })?,
        )
    }));
    assert_eq!(
        e.eval(
            "hyperwm.keep_for_unload(function() return 'unloading' end)",
            false
        ),
        "ok"
    );
    e.load(&tree.plan(), None).unwrap();
    assert!(ran.get());
}

#[test]
fn reference_eval_globals_go_at_reload() {
    let tree = Tree::new("ref-eval-globals");
    let h = host();
    let e = Engine::new(h);
    assert_eq!(e.eval("normally_nonexistent_variable = true", false), "ok");
    assert_eq!(
        e.eval("return normally_nonexistent_variable", false),
        "true"
    );
    e.load(&tree.plan(), None).unwrap();
    assert_eq!(e.eval("return normally_nonexistent_variable", false), "nil");
}

#[test]
fn reference_runtime_unbind_and_reload_release_functions() {
    let tree = Tree::new("ref-unbind");
    let h = host();
    let e = Engine::new(h.clone());
    assert_eq!(
        e.eval("hyperwm.bind('SUPER + SHIFT + F12', function() end)", false),
        "true"
    );
    let runtime = h.recorded().runtime;
    let RuntimeChange::Entry { fields, .. } = &runtime[0] else {
        panic!("{runtime:?}");
    };
    let Some(Value::Function(id)) = fields
        .iter()
        .find(|(k, _)| k == "action")
        .map(|(_, v)| v.clone())
    else {
        panic!("{fields:?}");
    };
    assert_eq!(
        e.eval("hyperwm.unbind('SUPER + SHIFT + F12')", false),
        "true"
    );
    let RuntimeChange::Remove { list, identity, .. } = &h.recorded().runtime[1] else {
        panic!();
    };
    assert_eq!(list, "binds");
    assert_eq!(
        identity.0.get("mods").map(String::as_str),
        Some("SHIFT+SUPER")
    );
    assert_eq!(identity.0.get("key").map(String::as_str), Some("f12"));
    // The function lives until the state is replaced.
    assert!(e.call_callback(CallbackId(id)).is_ok());
    e.load(&tree.plan(), None).unwrap();
    assert!(e.call_callback(CallbackId(id)).is_err());
}

#[test]
fn reference_runtime_callbacks_stay_until_reload() {
    let tree = Tree::new("ref-timer");
    let h = host();
    let e = Engine::new(h);
    e.add_extension(Rc::new(|lua: &mlua::Lua, api: &mlua::Table| {
        api.set(
            "timer_probe",
            lua.create_function(|lua, f: mlua::Function| {
                let ctx = hyperwm_lua::Context::of(lua).unwrap();
                ctx.register_callback(lua, f)?;
                hyperwm_lua::engine::callback_registered(lua);
                Ok(())
            })?,
        )
    }));
    assert_eq!(e.eval("hyperwm.timer_probe(function() end)", false), "ok");
    assert_eq!(e.callback_count(), 1);
    e.load(&tree.plan(), None).unwrap();
    assert_eq!(e.callback_count(), 0);
}

#[test]
fn reference_runtime_option_is_runtime_layer() {
    let h = host();
    let e = Engine::new(h.clone());
    assert_eq!(
        e.eval(
            "hyperwm.config({ misc = { launcher = 'lua:probe' } })",
            false
        ),
        "ok"
    );
    let runtime = h.recorded().runtime;
    let RuntimeChange::Option {
        name,
        value,
        origin,
    } = &runtime[0]
    else {
        panic!("{runtime:?}");
    };
    assert_eq!(name, "misc.launcher");
    assert_eq!(value, &s("lua:probe"));
    assert_eq!(origin.kind, LayerKind::Runtime);
}
