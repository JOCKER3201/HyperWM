// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The queries of the `hyperwm` table: windows, workspaces, monitors, layer
// surfaces, input devices, the focused and the previous ones, the cursor and
// the submap. They return the objects of the objects module, nil when there
// is none. A selector is a dispatcher's window, workspace or monitor
// selector; an object works wherever a selector does. The lists hold what
// the `j/` IPC replies list (clients, workspaces, monitors, layers).

//! Queries of the compositor's state.

use hyperwm_compositor::config::shared::actions::config_actions::state as action_state;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::devices::i_hid::IHID;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use hyperwm_utils::math::Vector2D;
use mlua::{Lua, Result as LuaResult, Table, Value};

use super::objects::{
    config_error, monitor_from_value, push_layer_surface, push_monitor, push_window, push_windows,
    push_workspace, window_from_value, workspace_from_value, xy_table,
};

/// Adds the queries to a new state.
pub fn register(lua: &Lua, api: &Table) -> LuaResult<()> {
    api.set("get_windows", lua.create_function(get_windows)?)?;
    api.set("get_window", lua.create_function(get_window)?)?;
    api.set("get_active_window", lua.create_function(get_active_window)?)?;
    api.set("get_urgent_window", lua.create_function(get_urgent_window)?)?;
    api.set("get_last_window", lua.create_function(get_last_window)?)?;
    api.set("get_workspaces", lua.create_function(get_workspaces)?)?;
    api.set("get_workspace", lua.create_function(get_workspace)?)?;
    api.set(
        "get_active_workspace",
        lua.create_function(get_active_workspace)?,
    )?;
    api.set(
        "get_active_special_workspace",
        lua.create_function(get_active_special_workspace)?,
    )?;
    api.set(
        "get_last_workspace",
        lua.create_function(get_last_workspace)?,
    )?;
    api.set(
        "get_workspace_windows",
        lua.create_function(get_workspace_windows)?,
    )?;
    api.set("get_monitors", lua.create_function(get_monitors)?)?;
    api.set("get_monitor", lua.create_function(get_monitor)?)?;
    api.set(
        "get_active_monitor",
        lua.create_function(get_active_monitor)?,
    )?;
    api.set("get_monitor_at", lua.create_function(get_monitor_at)?)?;
    api.set(
        "get_monitor_at_cursor",
        lua.create_function(get_monitor_at_cursor)?,
    )?;
    api.set("get_layers", lua.create_function(get_layers)?)?;
    api.set("get_cursor_pos", lua.create_function(get_cursor_pos)?)?;
    api.set(
        "get_current_submap",
        lua.create_function(get_current_submap)?,
    )?;
    api.set("get_devices", lua.create_function(get_devices)?)?;
    Ok(())
}

/// The filters of `get_windows`.
#[derive(Default)]
struct WindowQuery {
    monitor: Option<MonitorSp>,
    workspace: Option<WorkspaceSp>,
    floating: Option<bool>,
    mapped: Option<bool>,
    class: Option<String>,
    title: Option<String>,
    tag: Option<String>,
}

impl WindowQuery {
    fn matches(&self, w: &WindowSp) -> bool {
        if let Some(monitor) = &self.monitor
            && w.monitor.get().lock() != *monitor
        {
            return false;
        }
        if let Some(workspace) = &self.workspace
            && w.workspace.get() != *workspace
        {
            return false;
        }
        if let Some(floating) = self.floating
            && w.is_floating() != floating
        {
            return false;
        }
        if let Some(mapped) = self.mapped
            && w.mapped() != mapped
        {
            return false;
        }
        if let Some(class) = &self.class
            && w.metadata().app_id() != *class
        {
            return false;
        }
        if let Some(title) = &self.title
            && w.metadata().title() != *title
        {
            return false;
        }
        if let Some(tag) = &self.tag
            && !w.rule_applicator.tag_keeper.borrow().is_tagged(tag, true)
        {
            return false;
        }
        true
    }
}

fn opt_bool(t: &Table, name: &str) -> LuaResult<Option<bool>> {
    Ok(match t.get::<Value>(name)? {
        Value::Nil => None,
        v => Some(v.as_boolean().unwrap_or(true)),
    })
}

fn opt_string(t: &Table, name: &str, fn_name: &str) -> LuaResult<Option<String>> {
    Ok(match t.get::<Value>(name)? {
        Value::Nil => None,
        Value::String(s) => Some(s.to_string_lossy()),
        other => {
            return Err(config_error(format!(
                "{fn_name}: field '{name}' must be a string, got {}",
                other.type_name()
            )));
        }
    })
}

fn push_matching_windows(lua: &Lua, q: &WindowQuery) -> LuaResult<Table> {
    let windows: Vec<WindowSp> = window_state()
        .windows()
        .into_iter()
        .filter(|w| q.matches(w))
        .collect();
    push_windows(lua, &windows)
}

/// `hyperwm.get_windows([filters])`: the mapped windows, or those that pass
/// `{ monitor, workspace, floating, mapped, class, title, tag }`.
fn get_windows(lua: &Lua, filters: Value) -> LuaResult<Table> {
    const FN: &str = "hyperwm.get_windows";
    let mut q = WindowQuery {
        mapped: Some(true),
        ..WindowQuery::default()
    };
    match filters {
        Value::Nil => {}
        Value::Table(t) => {
            let monitor: Value = t.get("monitor")?;
            if !monitor.is_nil() {
                q.monitor = Some(monitor_from_value(&monitor, FN)?);
            }
            let workspace: Value = t.get("workspace")?;
            if !workspace.is_nil() {
                q.workspace = Some(workspace_from_value(&workspace, FN)?);
            }
            if let Some(f) = opt_bool(&t, "floating")? {
                q.floating = Some(f);
            }
            if let Some(m) = opt_bool(&t, "mapped")? {
                q.mapped = Some(m);
            }
            q.class = opt_string(&t, "class", FN)?;
            q.title = opt_string(&t, "title", FN)?;
            q.tag = opt_string(&t, "tag", FN)?;
        }
        _ => {
            return Err(config_error(format!(
                "{FN}: expected no args or a table of filters"
            )));
        }
    }
    push_matching_windows(lua, &q)
}

/// `hyperwm.get_window(selector)`.
fn get_window(lua: &Lua, selector: Value) -> LuaResult<Value> {
    push_window(lua, &window_from_value(&selector, "hyperwm.get_window")?)
}

/// `hyperwm.get_active_window()`.
fn get_active_window(lua: &Lua, (): ()) -> LuaResult<Value> {
    push_window(lua, &focus_state().window())
}

/// `hyperwm.get_urgent_window()`.
fn get_urgent_window(lua: &Lua, (): ()) -> LuaResult<Value> {
    push_window(lua, &view_state().query().urgent().run_window())
}

/// `hyperwm.get_last_window()`: the most recently focused mapped window
/// other than the focused one.
fn get_last_window(lua: &Lua, (): ()) -> LuaResult<Value> {
    let current = focus_state().window();
    for entry in window_tracker().full_history().iter().rev() {
        let candidate = entry.lock();
        if !candidate.valid() || !candidate.mapped() {
            continue;
        }
        if current.valid() && candidate == current {
            continue;
        }
        return push_window(lua, &candidate);
    }
    Ok(Value::Nil)
}

/// `hyperwm.get_workspaces()`.
fn get_workspaces(lua: &Lua, (): ()) -> LuaResult<Table> {
    let t = lua.create_table()?;
    let mut i = 1;
    for ws in workspace_state().workspaces() {
        let ws = ws.lock();
        if !ws.valid() {
            continue;
        }
        t.raw_set(i, push_workspace(lua, &ws)?)?;
        i += 1;
    }
    Ok(t)
}

/// `hyperwm.get_workspace(selector)`.
fn get_workspace(lua: &Lua, selector: Value) -> LuaResult<Value> {
    push_workspace(
        lua,
        &workspace_from_value(&selector, "hyperwm.get_workspace")?,
    )
}

/// The monitor of an optional argument: the focused one for nil.
fn monitor_or_focused(value: &Value, fn_name: &str) -> LuaResult<MonitorSp> {
    if value.is_nil() {
        return Ok(focus_state().monitor());
    }
    monitor_from_value(value, fn_name)
}

/// `hyperwm.get_active_workspace([monitor])`.
fn get_active_workspace(lua: &Lua, monitor: Value) -> LuaResult<Value> {
    let monitor = monitor_or_focused(&monitor, "hyperwm.get_active_workspace")?;
    if !monitor.valid() {
        return Ok(Value::Nil);
    }
    push_workspace(lua, &monitor.active_workspace.get())
}

/// `hyperwm.get_active_special_workspace([monitor])`.
fn get_active_special_workspace(lua: &Lua, monitor: Value) -> LuaResult<Value> {
    let monitor = monitor_or_focused(&monitor, "hyperwm.get_active_special_workspace")?;
    if !monitor.valid() {
        return Ok(Value::Nil);
    }
    push_workspace(lua, &monitor.active_special_workspace.get())
}

/// `hyperwm.get_last_workspace([monitor])`: the workspace before the active
/// one (of that monitor).
fn get_last_workspace(lua: &Lua, monitor: Value) -> LuaResult<Value> {
    let had_monitor = !monitor.is_nil();
    let monitor = monitor_or_focused(&monitor, "hyperwm.get_last_workspace")?;
    if !monitor.valid() {
        return Ok(Value::Nil);
    }
    let current = monitor.active_workspace.get();
    if !current.valid() {
        return Ok(Value::Nil);
    }

    let previous = if had_monitor {
        workspace_tracker().previous_workspace_monitor(&current, &monitor)
    } else {
        workspace_tracker().previous_workspace(&current)
    };
    let mut ws = previous.workspace.lock();
    if !ws.valid() && previous.target.valid() {
        ws = workspace_state().find(&previous.target);
    }
    push_workspace(lua, &ws)
}

/// `hyperwm.get_workspace_windows(selector)`: the mapped windows of a
/// workspace.
fn get_workspace_windows(lua: &Lua, selector: Value) -> LuaResult<Table> {
    let ws = workspace_from_value(&selector, "hyperwm.get_workspace_windows")?;
    let q = WindowQuery {
        workspace: Some(ws),
        mapped: Some(true),
        ..WindowQuery::default()
    };
    push_matching_windows(lua, &q)
}

/// `hyperwm.get_monitors([{ all = true }])`.
fn get_monitors(lua: &Lua, opts: Value) -> LuaResult<Table> {
    let all = match opts {
        Value::Nil => false,
        Value::Table(t) => match t.get::<Value>("all")? {
            Value::Nil => false,
            Value::Boolean(b) => b,
            other => {
                return Err(config_error(format!(
                    "hyperwm.get_monitors: option 'all': expected a boolean, got {}",
                    other.type_name()
                )));
            }
        },
        _ => {
            return Err(config_error(
                "hyperwm.get_monitors: expected no args or a table of options",
            ));
        }
    };
    let monitors = if all {
        monitor_state().all_monitors()
    } else {
        monitor_state().monitors()
    };
    let t = lua.create_table()?;
    let mut i = 1;
    for m in &monitors {
        let v = push_monitor(lua, m)?;
        if v.is_nil() {
            continue;
        }
        t.raw_set(i, v)?;
        i += 1;
    }
    Ok(t)
}

/// `hyperwm.get_monitor(selector)`.
fn get_monitor(lua: &Lua, selector: Value) -> LuaResult<Value> {
    push_monitor(lua, &monitor_from_value(&selector, "hyperwm.get_monitor")?)
}

/// `hyperwm.get_active_monitor()`.
fn get_active_monitor(lua: &Lua, (): ()) -> LuaResult<Value> {
    push_monitor(lua, &focus_state().monitor())
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(i) => Some(*i as f64),
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

/// `hyperwm.get_monitor_at(x, y)` or `hyperwm.get_monitor_at{ x, y }`.
fn get_monitor_at(lua: &Lua, (a, b): (Value, Value)) -> LuaResult<Value> {
    let (x, y) = if let Value::Table(t) = &a {
        match (number(&t.get("x")?), number(&t.get("y")?)) {
            (Some(x), Some(y)) => (x, y),
            _ => {
                return Err(config_error(
                    "hyperwm.get_monitor_at: expected a table { x, y }",
                ));
            }
        }
    } else {
        let x = number(&a).ok_or_else(|| {
            config_error("hyperwm.get_monitor_at: bad argument 1: expected a number")
        })?;
        let y = number(&b).ok_or_else(|| {
            config_error("hyperwm.get_monitor_at: bad argument 2: expected a number")
        })?;
        (x, y)
    };
    push_monitor(lua, &monitor_state().query().vec(Vector2D::new(x, y)).run())
}

/// The cursor's position, when the input manager runs.
fn cursor_position() -> Option<Vector2D> {
    let mgr = pointer_manager::mgr();
    if !mgr.valid() || !G_INPUT_MANAGER.valid() {
        return None;
    }
    Some(mgr.pin().untransformed_position())
}

/// `hyperwm.get_monitor_at_cursor()`.
fn get_monitor_at_cursor(lua: &Lua, (): ()) -> LuaResult<Value> {
    let Some(pos) = cursor_position() else {
        return Ok(Value::Nil);
    };
    push_monitor(lua, &monitor_state().query().vec(pos).run())
}

/// `hyperwm.get_layers([{ monitor, namespace }])`: the layer surfaces of
/// every monitor, by monitor and level.
fn get_layers(lua: &Lua, filters: Value) -> LuaResult<Table> {
    const FN: &str = "hyperwm.get_layers";
    let mut monitor: Option<MonitorSp> = None;
    let mut namespace: Option<String> = None;
    match filters {
        Value::Nil => {}
        Value::Table(t) => {
            let m: Value = t.get("monitor")?;
            if !m.is_nil() {
                monitor = Some(monitor_from_value(&m, FN)?);
            }
            namespace = opt_string(&t, "namespace", FN)?;
        }
        _ => {
            return Err(config_error(format!(
                "{FN}: expected no args or a table of filters"
            )));
        }
    }

    let t = lua.create_table()?;
    let mut i = 1;
    for mon in monitor_state().monitors() {
        if let Some(m) = &monitor
            && mon != *m
        {
            continue;
        }
        for level in mon.layer_surface_layers.iter() {
            for ls in level.snapshot() {
                let ls = ls.lock();
                if !ls.valid() {
                    continue;
                }
                if let Some(ns) = &namespace
                    && ls.namespace.get() != *ns
                {
                    continue;
                }
                t.raw_set(i, push_layer_surface(lua, &ls)?)?;
                i += 1;
            }
        }
    }
    Ok(t)
}

/// `hyperwm.get_cursor_pos()`: `{ x, y }`, or nil without a pointer.
fn get_cursor_pos(lua: &Lua, (): ()) -> LuaResult<Value> {
    match cursor_position() {
        Some(pos) => Ok(Value::Table(xy_table(lua, pos.x, pos.y)?)),
        None => Ok(Value::Nil),
    }
}

/// `hyperwm.get_current_submap()`: empty for the default submap.
fn get_current_submap(_lua: &Lua, (): ()) -> LuaResult<String> {
    Ok(action_state().current_submap.get())
}

/// One device as a table: `address`, `type`, `name`.
fn device_table(lua: &Lua, address: usize, type_: &str, name: String) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.set("address", format!("0x{address:x}"))?;
    t.set("type", type_)?;
    t.set("name", name)?;
    Ok(t)
}

/// `hyperwm.get_devices()`: the input devices as tables (`address`, `type`,
/// `name`; keyboards also `main` and `active_keymap`, pointers
/// `scroll_factor`), in the devices reply's order.
fn get_devices(lua: &Lua, (): ()) -> LuaResult<Table> {
    let t = lua.create_table()?;
    if !G_INPUT_MANAGER.valid() {
        return Ok(t);
    }
    let (pointers, keyboards, tablets, touches) = {
        let input = G_INPUT_MANAGER.pin();
        (
            input.pointers.snapshot(),
            input.keyboards.snapshot(),
            input.tablets.snapshot(),
            input.touches.snapshot(),
        )
    };
    let mut list: Vec<Table> = Vec::new();
    for m in pointers {
        let d = device_table(lua, m.addr(), "pointer", m.hid_base().config_name.get())?;
        if let Some(f) = m.pointer_base().scroll_factor.get() {
            d.set("scroll_factor", f)?;
        }
        list.push(d);
    }
    for k in keyboards {
        let d = device_table(lua, k.addr(), "keyboard", k.hid_base().config_name.get())?;
        d.set("main", k.keyboard_base().active.get())?;
        d.set("active_keymap", k.get_active_layout())?;
        list.push(d);
    }
    for d in tablets {
        list.push(device_table(
            lua,
            d.addr(),
            "tablet",
            d.hid_base().config_name.get(),
        )?);
    }
    for d in touches {
        list.push(device_table(
            lua,
            d.addr(),
            "touch",
            d.hid_base().config_name.get(),
        )?);
    }
    for (i, d) in list.into_iter().enumerate() {
        t.raw_set(i + 1, d)?;
    }
    Ok(t)
}
