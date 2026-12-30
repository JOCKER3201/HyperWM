// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit lua-api): the Lua API modules the compositor compiles
// with the feature `lua-api` (src/lua/bindings.rs; docs/SCRIPTING.md section 6):
// event handlers (`hyperwm.on`), the queries and objects against the `j/`
// IPC replies, notifications (`hyperwm.notification`), timers
// (`hyperwm.timer`) and layouts written in Lua (`hyperwm.layout`). They run
// on the input test fixture (a headless monitor TEST-1, real Wayland
// clients, the compositor's event loop) with the thread's engine.

// The tests that load files (a reload replaces the Lua state, SPEC 3.1 and
// 3.3) use private Lua files (tests/lua_env) and the engine's loader.

#![cfg(feature = "lua-api")]

mod input_support;
mod lua_env;

use lua_env::LuaEnv;

use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::layout::space::space::RecalculateReason;
use hyperwm_compositor::lua;
use hyperwm_compositor::lua::bindings::{events, layout, timer};
use hyperwm_compositor::notification::notification_overlay::overlay;
use hyperwm_config::config_value::ConfigData;
use hyperwm_utils::math::CBox;
use input_support::*;

/// The thread's engine, fresh; dropped before the fixture (declare it after
/// the fixture).
struct EngineGuard;

impl EngineGuard {
    fn new() -> EngineGuard {
        lua::reset_engine();
        let _ = lua::engine();
        EngineGuard
    }
}

impl Drop for EngineGuard {
    fn drop(&mut self) {
        lua::reset_engine();
    }
}

/// Runs code in the engine (`hyperctl eval`'s reply).
fn eval(code: &str) -> String {
    lua::engine().eval(code, false)
}

/// The reply of an IPC request.
fn ask(request: &str) -> String {
    Socket1::new().invoke(request)
}

fn notification_texts() -> Vec<String> {
    overlay()
        .pin()
        .get_notifications()
        .iter()
        .map(|n| n.text())
        .collect()
}

fn clear_notifications() {
    overlay().pin().dismiss_notifications(-1);
}

// ---------------------------------------------------------------------------
// events

#[test]
fn window_open_and_active_handlers_fire_with_the_window() {
    let f = Fixture::new("lua-api-events", &[]);
    let _e = EngineGuard::new();

    assert_eq!(
        eval(
            "opened = {}\nactive = {}\n\
             hyperwm.on('window.open', function(w) table.insert(opened, w.class) end)\n\
             hyperwm.on('window.active', function(w, reason) table.insert(active, (w and w.class or 'nil') .. ':' .. math.type(reason)) end)"
        ),
        "ok"
    );
    let (w, _s) = f.window("kitty", CBox::new(0.0, 0.0, 300.0, 200.0));
    assert_eq!(eval("return table.concat(opened, ',')"), "kitty");
    assert!(
        eval("return table.concat(active, ',')").contains("kitty:integer"),
        "{}",
        eval("return table.concat(active, ',')")
    );
    // the handler's object is the window the IPC replies name
    assert_eq!(
        eval("return hyperwm.get_active_window().address"),
        format!("0x{:x}", w.addr())
    );
}

#[test]
fn a_failing_handler_is_reported_once_and_the_others_still_run() {
    let f = Fixture::new("lua-api-events-error", &[]);
    let _e = EngineGuard::new();

    assert_eq!(
        eval(
            "after = 0\n\
             hyperwm.on('window.open', function(w) error('handler boom') end)\n\
             hyperwm.on('window.open', function(w) after = after + 1 end)"
        ),
        "ok"
    );
    let (_a, _sa) = f.window("one", CBox::new(0.0, 0.0, 100.0, 100.0));
    let (_b, _sb) = f.window("two", CBox::new(100.0, 0.0, 100.0, 100.0));
    // the second handler ran for both windows
    assert_eq!(eval("return after"), "2");
    // the error is reported as a configuration error, once for both windows
    let errors = events::reported_errors(&lua::engine().lua());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("hyperwm.on(\"window.open\") callback:")
            && errors[0].contains("handler boom"),
        "{errors:?}"
    );
}

#[test]
fn subscriptions_can_be_removed_and_unknown_events_are_errors() {
    let f = Fixture::new("lua-api-events-remove", &[]);
    let _e = EngineGuard::new();

    assert_eq!(
        eval(
            "count = 0\n\
             sub = hyperwm.on('window.open', function() count = count + 1 end)"
        ),
        "ok"
    );
    assert_eq!(eval("return sub:is_active()"), "true");
    assert_eq!(eval("sub:remove()\nreturn sub:is_active()"), "false");
    let (_w, _s) = f.window("kitty", CBox::new(0.0, 0.0, 100.0, 100.0));
    assert_eq!(eval("return count"), "0");

    let reply = eval("hyperwm.on('window.nope', function() end)");
    assert!(
        reply.starts_with("error:") && reply.contains("unknown event \"window.nope\""),
        "{reply}"
    );
    // objects are read only
    let reply = eval("hyperwm.get_active_monitor().name = 'x'");
    assert!(reply.contains("read-only"), "{reply}");
}

#[test]
fn handlers_are_registered_again_when_the_files_run_again() {
    let f = Fixture::new("lua-api-events-reload", &[]);
    let _e = EngineGuard::new();
    clear_notifications();

    let env = LuaEnv::new("api-events-reload");
    env.write_main(
        "hyperwm.on('window.open', function(w)\n\
           hyperwm.notification.create{ text = 'opened ' .. w.class, duration = 60000 }\n\
         end)\n",
    );
    // every load replaces the state (SPEC 3.3): loading the files again must
    // not double the handler
    let first = lua_env::load_engine(None).expect("the first generation");
    let second = lua_env::load_engine(Some(&first.generation)).expect("the second generation");
    assert!(
        second.generation.errors.is_empty(),
        "{:?}",
        second.generation
    );
    assert_eq!(events::handler_count(&lua::engine().lua()), 1);
    let (_w, _s) = f.window("kitty", CBox::new(0.0, 0.0, 100.0, 100.0));
    assert_eq!(notification_texts(), vec!["opened kitty".to_string()]);
    clear_notifications();
}

#[test]
fn a_generation_that_is_not_committed_registers_nothing_live() {
    let f = Fixture::new("lua-api-events-pending", &[]);
    let _e = EngineGuard::new();
    clear_notifications();

    let env = LuaEnv::new("api-events-pending");
    env.write_main(
        "hyperwm.on('window.open', function(w)\n\
           hyperwm.notification.create{ text = 'opened ' .. w.class, duration = 60000 }\n\
         end)\n",
    );
    let live = lua_env::load_engine(None).expect("the live generation");
    assert_eq!(events::handler_count(&lua::engine().lua()), 1);
    // a second generation is evaluated in a state of its own and dropped
    // without a commit (an aborted load): its handler never goes live, and
    // the live state keeps its own
    let pending = lua_env::evaluate_engine(Some(&live.generation)).expect("the pending generation");
    drop(pending);
    assert_eq!(events::handler_count(&lua::engine().lua()), 1);
    let (_w, _s) = f.window("kitty", CBox::new(0.0, 0.0, 100.0, 100.0));
    assert_eq!(notification_texts(), vec!["opened kitty".to_string()]);
    clear_notifications();
}

#[test]
fn window_queries_match_the_clients_reply() {
    let f = Fixture::new("lua-api-query-windows", &[]);
    let _e = EngineGuard::new();

    let (a, _sa) = f.window("one", CBox::new(10.0, 20.0, 300.0, 200.0));
    let (b, _sb) = f.window("two", CBox::new(400.0, 30.0, 320.0, 240.0));

    let lua = eval(
        "local out = {}\n\
         for _, w in ipairs(hyperwm.get_windows()) do\n\
           out[#out + 1] = string.format('%s %s %s %d,%d %d,%d %s %d %s %s', w.address, w.class, w.title,\n\
             w.at.x, w.at.y, w.size.x, w.size.y, w.workspace.name, w.monitor.id, tostring(w.floating), tostring(w.mapped))\n\
         end\n\
         return table.concat(out, ';')",
    );
    let json = ask("j/clients");
    let mut expected = Vec::new();
    for (w, class) in [(&a, "one"), (&b, "two")] {
        let at = w.position(GeometricValueType::Goal);
        let size = w.size(GeometricValueType::Goal);
        // the reply carries the same values
        assert!(
            json.contains(&format!("\"address\": \"0x{:x}\"", w.addr())),
            "{json}"
        );
        assert!(
            json.contains(&format!("\"at\": [{}, {}]", at.x as i32, at.y as i32)),
            "{json}"
        );
        assert!(
            json.contains(&format!("\"size\": [{}, {}]", size.x as i32, size.y as i32)),
            "{json}"
        );
        assert!(json.contains(&format!("\"class\": \"{class}\"")), "{json}");
        expected.push(format!(
            "0x{:x} {class} {class} {},{} {},{} 1 0 {} true",
            w.addr(),
            at.x as i32,
            at.y as i32,
            size.x as i32,
            size.y as i32,
            json.contains("\"floating\": true")
        ));
    }
    // same windows, same order (the window state's)
    assert_eq!(lua, expected.join(";"));

    // the active window is the reply's activewindow
    let active = ask("j/activewindow");
    let addr = eval("return hyperwm.get_active_window().address");
    assert!(
        active.contains(&format!("\"address\": \"{addr}\"")),
        "{active}"
    );
    // a selector and an object find the same window
    assert_eq!(
        eval("return hyperwm.get_window('class:two') == hyperwm.get_windows({ class = 'two' })[1]"),
        "true"
    );
    assert_eq!(eval("return #hyperwm.get_windows({ workspace = 1 })"), "2");
    assert_eq!(eval("return #hyperwm.get_windows({ class = 'none' })"), "0");
    // the focus history id of the reply
    let fhid = eval("return hyperwm.get_window('class:one').focus_history_id");
    assert!(
        json.contains(&format!("\"focusHistoryID\": {fhid}")),
        "{json}"
    );
}

#[test]
fn workspace_and_monitor_queries_match_their_replies() {
    let f = Fixture::new("lua-api-query-ws", &[]);
    let _e = EngineGuard::new();
    let (_a, _sa) = f.window("one", CBox::new(0.0, 0.0, 300.0, 200.0));

    let json = ask("j/workspaces");
    let ws = eval(
        "local ws = hyperwm.get_workspaces()[1]\n\
         return string.format('%s %d %s %d %s %s', ws.name, ws.id, ws.monitor.name, ws.windows, ws.last_window.address, ws.tiled_layout)",
    );
    let parts: Vec<&str> = ws.split(' ').collect();
    assert_eq!(parts.len(), 6, "{ws}");
    assert!(
        json.contains(&format!("\"name\": \"{}\"", parts[0])),
        "{json}"
    );
    assert!(json.contains(&format!("\"id\": {}", parts[1])), "{json}");
    assert!(
        json.contains(&format!("\"monitor\": \"{}\"", parts[2])),
        "{json}"
    );
    assert!(
        json.contains(&format!("\"windows\": {}", parts[3])),
        "{json}"
    );
    assert!(
        json.contains(&format!("\"lastwindow\": \"{}\"", parts[4])),
        "{json}"
    );
    assert!(
        json.contains(&format!("\"tiledLayout\": \"{}\"", parts[5])),
        "{json}"
    );
    assert_eq!(
        eval("return hyperwm.get_workspaces()[1] == hyperwm.get_active_workspace()"),
        "true"
    );
    assert_eq!(eval("return #hyperwm.get_workspace(1):get_windows()"), "1");

    let json = ask("j/monitors");
    let mon = eval(
        "local m = hyperwm.get_monitors()[1]\n\
         return string.format('%d %s %d %d %d %d %.5f %s %s', m.id, m.name, m.width, m.height, m.x, m.y, m.refresh_rate, tostring(m.focused), m.active_workspace.name)",
    );
    let parts: Vec<&str> = mon.split(' ').collect();
    assert_eq!(parts.len(), 9, "{mon}");
    assert!(json.contains(&format!("\"id\": {}", parts[0])), "{json}");
    assert!(
        json.contains(&format!("\"name\": \"{}\"", parts[1])),
        "{json}"
    );
    assert!(json.contains(&format!("\"width\": {}", parts[2])), "{json}");
    assert!(
        json.contains(&format!("\"height\": {}", parts[3])),
        "{json}"
    );
    assert!(json.contains(&format!("\"x\": {}", parts[4])), "{json}");
    assert!(json.contains(&format!("\"y\": {}", parts[5])), "{json}");
    assert!(
        json.contains(&format!("\"refreshRate\": {}", parts[6])),
        "{json}"
    );
    assert!(
        json.contains(&format!("\"focused\": {}", parts[7])),
        "{json}"
    );
    assert_eq!(
        eval("return hyperwm.get_monitor('TEST-1') == hyperwm.get_active_monitor()"),
        "true"
    );
    assert_eq!(eval("return hyperwm.get_monitor_at(10, 10).name"), "TEST-1");
    assert_eq!(eval("return hyperwm.get_current_submap()"), "");
    assert_eq!(eval("return tostring(hyperwm.get_monitor('NOPE'))"), "nil");
}

#[test]
fn layer_queries_match_the_layers_reply() {
    let f = Fixture::new("lua-api-query-layers", &[]);
    let _e = EngineGuard::new();
    let _layer = f.layer(2, (400, 30), 0, 0);

    let json = ask("j/layers");
    let ls = eval(
        "local l = hyperwm.get_layers()[1]\n\
         return string.format('%s %d %d %d %d %s %d %s', l.address, l.x, l.y, l.w, l.h, l.namespace, l.layer, l.monitor.name)",
    );
    let parts: Vec<&str> = ls.split(' ').collect();
    assert_eq!(parts.len(), 8, "{ls}");
    assert!(
        json.contains(&format!("\"address\": \"{}\"", parts[0])),
        "{json}"
    );
    assert!(json.contains(&format!("\"x\": {}", parts[1])), "{json}");
    assert!(json.contains(&format!("\"y\": {}", parts[2])), "{json}");
    assert!(json.contains(&format!("\"w\": {}", parts[3])), "{json}");
    assert!(json.contains(&format!("\"h\": {}", parts[4])), "{json}");
    assert!(
        json.contains(&format!("\"namespace\": \"{}\"", parts[5])),
        "{json}"
    );
    // level 2 (top) in the reply's levels
    assert_eq!(parts[6], "2");
    assert_eq!(parts[7], "TEST-1");
    assert_eq!(
        eval("return #hyperwm.get_layers({ namespace = 'other' })"),
        "0"
    );
}

// ---------------------------------------------------------------------------
// notifications

#[test]
fn a_notification_appears_and_can_be_changed_and_dismissed() {
    let _f = Fixture::new("lua-api-notify", &[]);
    let _e = EngineGuard::new();
    clear_notifications();

    assert_eq!(
        eval(
            "n = hyperwm.notification.create{ text = 'hello', duration = 60000, icon = 'ok', color = 'rgba(ff0000ff)', font_size = 15 }"
        ),
        "ok"
    );
    let shown = overlay().pin().get_notifications();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].text(), "hello");
    assert_eq!(shown[0].icon() as u8, 5);
    assert!((shown[0].font_size() - 15.0).abs() < 1e-6);
    assert_eq!(eval("return #hyperwm.notification.get()"), "1");
    assert_eq!(eval("return n:get_text()"), "hello");
    assert_eq!(eval("return n:get_icon()"), "5");

    assert_eq!(eval("n:set_text('changed')"), "ok");
    assert_eq!(shown[0].text(), "changed");
    assert_eq!(eval("n:pause()\nreturn n:is_paused()"), "true");
    assert!(shown[0].is_locked());
    assert_eq!(eval("n:resume()\nreturn n:is_paused()"), "false");
    assert!(!shown[0].is_locked());

    let reply = eval("hyperwm.notification.create{ text = 'x' }");
    assert!(reply.contains("'duration'"), "{reply}");
    let reply = eval("hyperwm.notification.create{ text = 'x', duration = 1, icon = 'nope' }");
    assert!(reply.contains("invalid 'icon'"), "{reply}");

    // the overlay holds the notification; the test's own references go first
    drop(shown);
    assert_eq!(eval("n:dismiss()\nreturn n:is_alive()"), "false");
    assert!(overlay().pin().get_notifications().is_empty());
}

// ---------------------------------------------------------------------------
// timers

#[test]
fn timers_fire_on_the_event_loop_and_can_be_disabled() {
    let f = Fixture::new("lua-api-timer", &[]);
    let _e = EngineGuard::new();

    assert_eq!(
        eval(
            "once, rep = 0, 0\n\
             t1 = hyperwm.timer(function() once = once + 1 end, { timeout = 20, type = 'oneshot' })\n\
             t2 = hyperwm.timer(function() rep = rep + 1 end, { timeout = 20, type = 'repeat' })"
        ),
        "ok"
    );
    assert_eq!(eval("return once, rep"), "0\t0");
    f.run_for(200);
    assert_eq!(eval("return once"), "1");
    let rep: i64 = eval("return rep").parse().unwrap();
    assert!(rep >= 2, "{rep}");
    // a fired one-shot timer is gone; the repeating one is armed
    assert_eq!(eval("return tostring(t1:is_enabled())"), "nil");
    assert_eq!(eval("return t2:is_enabled()"), "true");
    assert_eq!(
        eval("t2:set_enabled(false)\nreturn t2:is_enabled()"),
        "false"
    );
    let before = eval("return rep");
    f.run_for(100);
    assert_eq!(eval("return rep"), before);

    let reply = eval("hyperwm.timer(function() end, { timeout = 0, type = 'oneshot' })");
    assert!(reply.contains("opts.timeout must be > 0"), "{reply}");
    let reply = eval("hyperwm.timer(function() end, { timeout = 5, type = 'often' })");
    assert!(reply.contains("opts.type"), "{reply}");
}

#[test]
fn a_failing_timer_callback_is_reported_and_keeps_repeating() {
    let f = Fixture::new("lua-api-timer-error", &[]);
    let _e = EngineGuard::new();
    assert_eq!(
        eval(
            "n = 0\nhyperwm.timer(function() n = n + 1; error('timer boom') end, { timeout = 15, type = 'repeat' })"
        ),
        "ok"
    );
    f.run_for(150);
    let n: i64 = eval("return n").parse().unwrap();
    assert!(n >= 2, "{n}");
    // reported once although it failed every time
    let errors = timer::reported_errors(&lua::engine().lua());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("hyperwm.timer callback:") && errors[0].contains("timer boom"),
        "{errors:?}"
    );
}

#[test]
fn a_reload_cancels_the_timers_of_the_files() {
    let f = Fixture::new("lua-api-timer-reload", &[]);
    let _e = EngineGuard::new();
    clear_notifications();

    let env = LuaEnv::new("api-timer-reload");
    let main = env.write_main(
        "hyperwm.timer(function()\n\
           hyperwm.notification.create{ text = 'tick', duration = 60000 }\n\
         end, { timeout = 60, type = 'oneshot' })\n",
    );
    let first = lua_env::load_engine(None).expect("the first generation");
    assert!(first.generation.errors.is_empty(), "{:?}", first.generation);
    // the reload comes before the timer fires: the timer is cancelled
    env.write_main("-- nothing\n");
    let second = lua_env::load_engine(Some(&first.generation)).expect("the second generation");
    assert!(
        second.generation.errors.is_empty(),
        "{:?}",
        second.generation
    );
    f.run_for(200);
    assert!(
        notification_texts().is_empty(),
        "{:?}",
        notification_texts()
    );

    // without a reload it fires
    std::fs::write(
        &main,
        "hyperwm.timer(function()\n\
           hyperwm.notification.create{ text = 'tick', duration = 60000 }\n\
         end, { timeout = 60, type = 'oneshot' })\n",
    )
    .expect("the main file");
    lua_env::load_engine(Some(&second.generation)).expect("the third generation");
    f.run_for(200);
    assert_eq!(notification_texts(), vec!["tick".to_string()]);
    clear_notifications();
}

#[test]
fn a_lua_layout_places_the_tiled_windows() {
    let f = Fixture::new(
        "lua-api-layout",
        &[(
            "general:layout",
            ConfigData::String("lua:columns".to_string()),
        )],
    );
    let _e = EngineGuard::new();

    assert_eq!(
        eval(
            "calls = 0\n\
             hyperwm.layout.register('columns', {\n\
               recalculate = function(ctx)\n\
                 calls = calls + 1\n\
                 for i, t in ipairs(ctx.targets) do t:place(ctx:column(i, #ctx.targets)) end\n\
               end,\n\
               layout_msg = function(ctx, msg) if msg == 'nope' then return false end end,\n\
             })"
        ),
        "ok"
    );
    assert!(
        ask("j/workspaces").contains("\"tiledLayout\": \"lua:columns\""),
        "{}",
        ask("j/workspaces")
    );

    let (a, _sa) = f.window("one", CBox::new(0.0, 0.0, 100.0, 100.0));
    let (b, _sb) = f.window("two", CBox::new(0.0, 0.0, 100.0, 100.0));
    // the fixture moves each window it maps to the box it was given: a
    // layout message lays the workspace out again (and a rejected one is an
    // error)
    let space = f.monitor.active_workspace.get().space();
    assert!(space.layout_msg("nope").is_err());
    assert!(space.layout_msg("again").is_ok());
    let calls: i64 = eval("return calls").parse().unwrap();
    assert!(calls >= 1, "{calls}");
    let pa = eval(
        "local w = hyperwm.get_window('class:one') return w.at.x .. ',' .. w.at.y .. ',' .. w.size.x",
    );
    let pb = eval(
        "local w = hyperwm.get_window('class:two') return w.at.x .. ',' .. w.at.y .. ',' .. w.size.x",
    );
    let ints = |s: &str| -> Vec<i64> { s.split(',').map(|x| x.parse().unwrap()).collect() };
    let (pa, pb) = (ints(&pa), ints(&pb));
    // side by side, left to right, the same top and width
    assert!(pa[0] < pb[0], "{pa:?} {pb:?}");
    assert_eq!(pa[1], pb[1], "{pa:?} {pb:?}");
    assert!((pa[2] - pb[2]).abs() <= 1, "{pa:?} {pb:?}");
    assert!(pa[2] > 100 && pa[2] < 1000, "{pa:?}");
    assert_eq!(
        eval("return hyperwm.get_window('class:one').layout.name"),
        "lua:columns"
    );
    drop((a, b));
}

#[test]
fn a_failing_lua_layout_falls_back_to_a_grid_and_a_reload_unregisters_it() {
    let f = Fixture::new(
        "lua-api-layout-error",
        &[(
            "general:layout",
            ConfigData::String("lua:broken".to_string()),
        )],
    );
    let _e = EngineGuard::new();

    let env = LuaEnv::new("api-layout-reload");
    env.write_main(
        "hyperwm.layout.register('broken', { recalculate = function(ctx) error('layout boom') end })\n",
    );
    let first = lua_env::load_engine(None).expect("the first generation");
    assert!(first.generation.errors.is_empty(), "{:?}", first.generation);
    assert!(ask("j/workspaces").contains("\"tiledLayout\": \"lua:broken\""));

    let (_a, _sa) = f.window("one", CBox::new(0.0, 0.0, 10.0, 10.0));
    let (_b, _sb) = f.window("two", CBox::new(0.0, 0.0, 10.0, 10.0));
    f.monitor
        .active_workspace
        .get()
        .space()
        .recalculate(RecalculateReason::Unknown);
    // the grid: two columns of one row
    let xa: i64 = eval("return hyperwm.get_window('class:one').at.x")
        .parse()
        .unwrap();
    let xb: i64 = eval("return hyperwm.get_window('class:two').at.x")
        .parse()
        .unwrap();
    assert!(xa < xb, "{xa} {xb}");
    let errors = layout::reported_errors(&lua::engine().lua());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("layout boom"), "{errors:?}");

    // the reload unregisters the layout: the workspace falls back to the default
    env.write_main("-- nothing\n");
    lua_env::load_engine(Some(&first.generation)).expect("the second generation");
    assert!(
        !ask("j/workspaces").contains("lua:broken"),
        "{}",
        ask("j/workspaces")
    );
}

#[test]
fn a_new_generation_retires_everything_the_previous_state_registered() {
    // SPEC 3.3: every generation gets a fresh state, so the reset hooks drop
    // what the files registered and what `eval` registered in the state
    // that is replaced (the reference also loses eval state on reload).
    let f = Fixture::new(
        "lua-api-reset-hooks",
        &[("general:layout", ConfigData::String("lua:kept".to_string()))],
    );
    let _e = EngineGuard::new();
    // the engine's reset hooks are the ones src/lua/bindings.rs installs
    let engine = lua::engine();

    let env = LuaEnv::new("api-reset-hooks");
    env.write_main(
        "hyperwm.on('window.open', function() end)\n\
         hyperwm.timer(function() end, { timeout = 60000, type = 'oneshot' })\n",
    );
    let first = lua_env::load_engine(None).expect("the first generation");
    assert!(first.generation.errors.is_empty(), "{:?}", first.generation);
    // registered at run time (as `hyperctl eval` does)
    assert_eq!(
        eval(
            "hyperwm.on('window.close', function() end)\n\
             hyperwm.timer(function() end, { timeout = 60000, type = 'repeat' })\n\
             hyperwm.layout.register('kept', { recalculate = function() end })"
        ),
        "ok"
    );
    let state = engine.lua();
    assert_eq!(events::handler_count(&state), 2);
    assert_eq!(timer::timer_count(&state), 2);
    assert_eq!(layout::registered_layouts(&state), ["lua:kept"]);
    assert!(ask("j/workspaces").contains("\"tiledLayout\": \"lua:kept\""));

    // the files run again in a fresh state: only theirs are made again
    lua_env::load_engine(Some(&first.generation)).expect("the second generation");
    let state = engine.lua();
    assert_eq!(events::handler_count(&state), 1);
    assert_eq!(timer::timer_count(&state), 1);
    assert!(layout::registered_layouts(&state).is_empty());
    assert!(
        !ask("j/workspaces").contains("lua:kept"),
        "{}",
        ask("j/workspaces")
    );
    drop(f);
}

#[test]
fn a_layout_a_file_registers_is_made_again_by_the_next_generation() {
    // SPEC 3.1 and 3.3: the reload evaluates the files in a fresh state while
    // the old one stays live until the commit; the layout of the file must
    // be registered by the new state and unregistered with the old one.
    let f = Fixture::new(
        "lua-api-layout-again",
        &[(
            "general:layout",
            ConfigData::String("lua:scripted".to_string()),
        )],
    );
    let _e = EngineGuard::new();
    let env = LuaEnv::new("api-layout-again");
    env.write_main("hyperwm.layout.register('scripted', { recalculate = function() end })\n");
    let first = lua_env::load_engine(None).expect("the first generation");
    assert!(first.generation.errors.is_empty(), "{:?}", first.generation);
    assert_eq!(
        layout::registered_layouts(&lua::engine().lua()),
        ["lua:scripted"]
    );

    let second = lua_env::load_engine(Some(&first.generation)).expect("the second generation");
    assert!(
        second.generation.errors.is_empty(),
        "{:?}",
        second.generation
    );
    assert_eq!(
        layout::registered_layouts(&lua::engine().lua()),
        ["lua:scripted"]
    );
    assert!(ask("j/workspaces").contains("\"tiledLayout\": \"lua:scripted\""));
    drop(f);
}

#[test]
fn an_update_state_handler_can_change_the_window_without_recursion() {
    let f = Fixture::new("lua-api-update-state", &[]);
    let _e = EngineGuard::new();
    let dispatchers = hyperwm_compositor::config::dispatchers::registry::registry();
    if !dispatchers.contains("setfloating") {
        hyperwm_compositor::config::dispatchers::builtins::register_builtins(&dispatchers);
    }

    let (w, _s) = f.window("window_state", CBox::new(0.0, 0.0, 300.0, 200.0));
    f.run_for(50);
    let selector = format!("address:0x{:x}", w.addr());
    assert_eq!(
        eval(&format!(
            "sel = '{selector}'\n\
             updates, order, mutated = {{}}, {{}}, false\n\
             local w = hyperwm.get_window(sel)\n\
             assert(not w.floating and not w.pinned)\n\
             hyperwm.on('window.update_state', function(win, delta)\n\
               table.insert(updates, tostring(delta.float) .. ':' .. tostring(delta.pin))\n\
             end)\n\
             hyperwm.on('window.update_state', function(win, delta)\n\
               if 'address:' .. win.address ~= sel then return end\n\
               table.insert(order, 'enter:' .. tostring(delta.float))\n\
               if delta.float == true and not mutated then\n\
                 mutated = true\n\
                 change_result = hyperwm.dispatch(hyperwm.dsp.window.float{{ action = 'disable', window = sel }})\n\
               end\n\
               table.insert(order, 'leave:' .. tostring(delta.float))\n\
             end)"
        )),
        "ok"
    );
    f.run_for(50);
    assert_eq!(eval("return table.concat(updates, ',')"), "");

    assert_eq!(
        eval(
            "return hyperwm.dispatch(hyperwm.dsp.window.float{ action = 'enable', window = sel })"
        ),
        "true"
    );
    f.run_for(200);
    // the reversion is compared with the `true` the first update delivered
    assert_eq!(
        eval("return table.concat(updates, ',')"),
        "true:nil,false:nil"
    );
    assert_eq!(eval("return change_result"), "true");
    // the handler was not entered again while it ran
    assert_eq!(
        eval("return table.concat(order, ',')"),
        "enter:true,leave:true,enter:false,leave:false"
    );
    assert_eq!(eval("return hyperwm.get_window(sel).floating"), "false");
    assert!(
        ask("j/clients").contains("\"floating\": false"),
        "{}",
        ask("j/clients")
    );
}

/// A handler error while the configuration loads is a configuration error
/// (`hyperctl configerrors`, also as JSON); one at run time pops a runtime
/// error notification and stays out of the configuration's errors, as the
/// configuration manager does with every error after the load.
#[test]
fn handler_errors_reach_configerrors_while_loading_and_a_notification_later() {
    use hyperwm_compositor::config::config_manager::set_mgr;
    use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
    use hyperwm_compositor::config::dispatchers::registry::registry;
    use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};

    let env = LuaEnv::new("api-lua-err");
    // the handler counts its calls in an upvalue of the file (every file has
    // an environment of its own, so a global would not be seen from outside)
    env.write_main(
        "local n = 0\n\
         hyperwm.on('config.reloaded', function()\n\
           n = n + 1\n\
           error('handler boom ' .. n)\n\
         end)\n",
    );
    lua::reset_engine();
    if !registry().contains("exec") {
        register_builtins(&registry());
    }
    keybinds_mgr().set(hyperwm_utils::memory::make_unique(KeybindManager::new()));
    let _m = env.start();
    // the load ran the file, then announced the reload: the handler failed
    let reply = ask("configerrors");
    // Lua shortens a long chunk name from the left ("...path/hyperwm.lua")
    let line = reply
        .lines()
        .find(|l| l.contains("handler boom 1"))
        .unwrap_or_default();
    assert!(
        line.starts_with("hyperwm.on(\"config.reloaded\") callback: ")
            && line.ends_with("hyperwm.lua:4: handler boom 1"),
        "{reply}"
    );
    let json = ask("j/configerrors");
    assert!(json.contains("handler boom 1"), "{json}");

    // at run time the error is a notification, and configerrors is unchanged
    clear_notifications();
    hyperwm_compositor::event::event_bus::bus()
        .events
        .config
        .reloaded
        .emit(());
    let texts = notification_texts();
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("Runtime error in config:") && t.contains("handler boom 2")),
        "{texts:?}"
    );
    let reply = ask("configerrors");
    assert!(!reply.contains("handler boom 2"), "{reply}");
    assert!(reply.contains("handler boom 1"), "{reply}");
    clear_notifications();
    set_mgr(hyperwm_utils::memory::Up::null());
    lua::reset_engine();
}
