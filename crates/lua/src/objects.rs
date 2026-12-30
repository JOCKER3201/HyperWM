// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The compositor's objects as Lua values: windows, workspaces, monitors,
// layer surfaces and groups. Each value holds a weak pointer; a field read
// reads the live state, and a field of an object that is gone reads nil
// (the object itself compares and prints as expired). The fields are the
// data the `j/` IPC replies carry (clients, workspaces, monitors, layers),
// with snake_case names.
//
// Objects are read only: assigning a field raises an error. Methods are
// called with `:` (`ws:get_windows()`, `mon:set_workspace(3)`).

//! Windows, workspaces, monitors, layer surfaces and groups as Lua values.

use std::time::Duration;

use mlua::{
    AnyUserData, Lua, MetaMethod, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};

use hyperwm_compositor::desktop::desktop_types::{
    LayerSurfaceSp, LayerSurfaceWp, MonitorSp, MonitorWp, WindowSp, WindowWp, WorkspaceSp,
    WorkspaceWp,
};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::group::{Group, RemoveFromGroupReason};
use hyperwm_compositor::desktop::view::layer_surface::LayerFlags;
use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::desktop::view::view::IView;
use hyperwm_compositor::desktop::view::window::window::{WindowHints, WindowState};
use hyperwm_compositor::helpers::cm_type;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::helpers::string::string_utils::backend_str;
use hyperwm_compositor::layout::algorithm::tiled::master::master_algorithm::MasterAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingAlgorithm;
use hyperwm_compositor::layout::supplementary::workspace_algo_matcher::algo_matcher;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::output::i_monitor_queryable::IMonitorQueryable;
use hyperwm_compositor::protocols::types::content_type;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::placement_controller::placement_controller;
use hyperwm_compositor::state::workspace::resolver::resolver;
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceType;
use hyperwm_compositor::workspace::query::query::selector as workspace_selector;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_compositor::workspace::workspace_utils::special_workspace_address_from_name;
use hyperwm_utils::memory::{Sp, Wp, dynamic_pointer_cast};

/// How long one event handler, timer callback or layout callback may run.
pub const TIMEOUT_EVENT: Duration = Duration::from_millis(50);

/// Adds nothing to the `hyperwm` table: the object types need no
/// registration (mlua creates their metatables on first use).
pub fn register(_lua: &Lua, _api: &Table) -> LuaResult<()> {
    Ok(())
}

/// The error a binding raises for bad arguments: the message reaches the
/// script's caller, and the scripting engine reports it as a config error.
pub fn config_error(message: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(message.into())
}

/// The error for an assignment to a read-only object.
fn read_only_error() -> mlua::Error {
    config_error("attempt to modify read-only hyperwm object")
}

/// A `{ x = .., y = .. }` table.
pub(crate) fn xy_table(
    lua: &Lua,
    x: impl mlua::IntoLua,
    y: impl mlua::IntoLua,
) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.set("x", x)?;
    t.set("y", y)?;
    Ok(t)
}

/// A `{ width = .., height = .. }` table.
fn size_table(lua: &Lua, width: i32, height: i32) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.set("width", width)?;
    t.set("height", height)?;
    Ok(t)
}

/// An object's address as the IPC replies print it.
fn address_string(addr: usize) -> String {
    format!("0x{addr:x}")
}

/// Adds `__newindex` (read only) to an object's metatable.
fn add_read_only<T: 'static, M: UserDataMethods<T>>(methods: &mut M) {
    methods.add_meta_function(
        MetaMethod::NewIndex,
        |_, _: mlua::MultiValue| -> LuaResult<()> { Err(read_only_error()) },
    );
}

// ---------------------------------------------------------------------------
// Window

/// A window as a Lua value (`hyperwm.get_active_window()`, event arguments).
#[derive(Clone)]
pub struct LuaWindow(pub WindowWp);

impl LuaWindow {
    /// The window, or a null pointer when it is gone.
    pub fn get(&self) -> WindowSp {
        self.0.lock()
    }
}

/// Pushes a window: nil for a null pointer.
pub fn push_window(lua: &Lua, window: &WindowSp) -> LuaResult<Value> {
    if !window.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaWindow(window.downgrade()))
        .map(Value::UserData)
}

/// Pushes a window held weakly: nil when it is gone.
pub fn push_window_wp(lua: &Lua, window: &WindowWp) -> LuaResult<Value> {
    if !window.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaWindow(window.clone()))
        .map(Value::UserData)
}

/// A sequence of windows.
pub fn push_windows<'a>(
    lua: &Lua,
    windows: impl IntoIterator<Item = &'a WindowSp>,
) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for (i, w) in (1..).zip(windows) {
        t.raw_set(i, push_window(lua, w)?)?;
    }
    Ok(t)
}

/// The window's position in the focus history, as the clients reply counts it
/// (0 = most recent; -1 = not in the history).
fn focus_history_id(window: &WindowSp) -> i64 {
    let history = window_tracker().full_history();
    for (i, entry) in history.iter().enumerate() {
        if entry.lock().addr() == window.addr() {
            // reverse order for backwards compat
            return (history.len() - i - 1) as i64;
        }
    }
    -1
}

/// The `layout` field of a tiled window: the layout's name and, for the
/// master and scrolling layouts, the window's place in it.
fn window_layout(lua: &Lua, w: &WindowSp) -> LuaResult<Value> {
    let target = w.layout_target();
    let workspace = w.workspace.get();
    if !target.valid() || target.floating() || !workspace.valid() || !workspace.space().valid() {
        return Ok(Value::Nil);
    }

    let algorithm = workspace.space().algorithm();
    if !algorithm.valid() {
        return Ok(Value::Nil);
    }
    let Some(tiled) = algorithm.tiled_algo().try_pin() else {
        return Ok(Value::Nil);
    };

    let t = lua.create_table()?;
    t.set(
        "name",
        algo_matcher().get_name_for_tiled_algo_algo(Some(&*tiled)),
    )?;

    let any: &dyn std::any::Any = &*tiled;
    if let Some(master) = any.downcast_ref::<MasterAlgorithm>() {
        let node = master.get_node_from_target(target.clone());
        if node.valid() {
            t.set("is_master", node.is_master.get())?;
            t.set("perc_master", node.perc_master.get())?;
            t.set("perc_size", node.perc_size.get())?;
        }
    } else if let Some(scrolling) = any.downcast_ref::<ScrollingAlgorithm>() {
        let data = scrolling.data_for(&target, false);
        if data.valid() {
            let col = data.column.get().lock();
            if col.valid() {
                let column = lua.create_table()?;
                let scrolling_data = col.scrolling_data.get().lock();
                if scrolling_data.valid() {
                    column.set("index", scrolling_data.idx(&col))?;
                }
                column.set("width", col.get_column_width())?;
                let windows = lua.create_table()?;
                let mut i = 1;
                for td in col.target_datas.snapshot() {
                    let member = td.target.get().lock();
                    if !member.valid() {
                        continue;
                    }
                    let win = member.window();
                    if win.valid() {
                        windows.raw_set(i, push_window(lua, &win)?)?;
                        i += 1;
                    }
                }
                column.set("windows", windows)?;
                t.set("column", column)?;
                t.set("index_in_column", col.idx(&target))?;
            }
        }
    }

    Ok(Value::Table(t))
}

/// A field of a live window.
fn window_field(lua: &Lua, w: &WindowSp, key: &str) -> LuaResult<Value> {
    let v = match key {
        "address" => address_string(w.addr()).into_lua_value(lua)?,
        "mapped" => Value::Boolean(w.mapped()),
        "hidden" => Value::Boolean(w.is_hidden()),
        "visible" => Value::Boolean(w.mapped() && w.accepts_input() && w.alpha_non_zero()),
        "accepts_input" => Value::Boolean(w.accepts_input()),
        "at" => {
            let p = w.position(GeometricValueType::Goal);
            Value::Table(xy_table(lua, p.x as i32, p.y as i32)?)
        }
        "size" => {
            let s = w.size(GeometricValueType::Goal);
            Value::Table(xy_table(lua, s.x as i32, s.y as i32)?)
        }
        "workspace" => push_workspace(lua, &w.workspace.get())?,
        "floating" => Value::Boolean(w.is_floating()),
        "monitor" => push_monitor(lua, &w.monitor.get().lock())?,
        "class" => w.metadata().app_id().into_lua_value(lua)?,
        "title" => w.metadata().title().into_lua_value(lua)?,
        "initial_class" => w.metadata().initial_app_id().into_lua_value(lua)?,
        "initial_title" => w.metadata().initial_title().into_lua_value(lua)?,
        "pid" => Value::Integer(i64::from(w.backend().pid())),
        "xwayland" => Value::Boolean(w.backend().is_x11()),
        "pinned" => Value::Boolean(w.state.get().0 & WindowState::PINNED.0 != 0),
        "pin_fullscreened" => Value::Boolean(w.fullscreen_policy().pin_fullscreened()),
        "fullscreen" => Value::Integer(i64::from(
            fullscreen_controller().get_fullscreen_modes(w).internal as u8,
        )),
        "fullscreen_client" => Value::Integer(i64::from(
            fullscreen_controller().get_fullscreen_modes(w).client as u8,
        )),
        "allowed_over_fullscreen" => {
            Value::Boolean(w.fullscreen_policy().allowed_over_fullscreen())
        }
        "fullscreen_handler" => fullscreen_controller()
            .get_fullscreen_handler_name_as_string(w)
            .into_lua_value(lua)?,
        "group" => push_group(lua, &w.grouping().group())?,
        "tags" => {
            let tags: Vec<String> = w
                .rule_applicator
                .tag_keeper
                .borrow()
                .get_tags()
                .iter()
                .cloned()
                .collect();
            Value::Table(lua.create_sequence_from(tags)?)
        }
        "swallowing" => push_window(lua, &w.swallowing().swallowee())?,
        "focus_history_id" => Value::Integer(focus_history_id(w)),
        "inhibiting_idle" => Value::Boolean(
            G_INPUT_MANAGER.valid() && G_INPUT_MANAGER.pin().is_window_inhibiting(w, false),
        ),
        "xdg_tag" => match w.backend().metadata().tag {
            Some(tag) => tag.into_lua_value(lua)?,
            None => Value::Nil,
        },
        "xdg_description" => match w.backend().metadata().description {
            Some(description) => description.into_lua_value(lua)?,
            None => Value::Nil,
        },
        "content_type" => content_type::to_string(w.get_content_type()).into_lua_value(lua)?,
        "stable_id" => format!("{:x}", w.metadata().stable_id()).into_lua_value(lua)?,
        "layout" => window_layout(lua, w)?,
        "active" => Value::Boolean(focus_state().window().addr() == w.addr()),
        "tearing_hint" => Value::Boolean(w.hints.get().0 & WindowHints::TEAR.0 != 0),
        _ => Value::Nil,
    };
    Ok(v)
}

/// `into_lua` for owned strings without the trait import at each call.
trait IntoLuaValue {
    fn into_lua_value(self, lua: &Lua) -> LuaResult<Value>;
}

impl IntoLuaValue for String {
    fn into_lua_value(self, lua: &Lua) -> LuaResult<Value> {
        lua.create_string(self).map(Value::String)
    }
}

impl UserData for LuaWindow {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let w = this.get();
            if !w.valid() {
                return Ok(Value::Nil);
            }
            window_field(lua, &w, &key)
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(match (a.borrow::<LuaWindow>(), b.borrow::<LuaWindow>()) {
                (Ok(a), Ok(b)) => a.0 == b.0,
                _ => false,
            })
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let w = this.get();
            Ok(if w.valid() {
                format!("hyperwm.Window({})", address_string(w.addr()))
            } else {
                "hyperwm.Window(expired)".to_string()
            })
        });
        add_read_only(methods);
    }
}

// ---------------------------------------------------------------------------
// Workspace

/// A workspace as a Lua value.
#[derive(Clone)]
pub struct LuaWorkspace(pub WorkspaceWp);

impl LuaWorkspace {
    /// The workspace, or a null pointer when it is gone.
    pub fn get(&self) -> WorkspaceSp {
        self.0.lock()
    }
}

/// Pushes a workspace: nil for a null pointer.
pub fn push_workspace(lua: &Lua, workspace: &WorkspaceSp) -> LuaResult<Value> {
    if !workspace.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaWorkspace(workspace.downgrade()))
        .map(Value::UserData)
}

/// Pushes a workspace held weakly: nil when it is gone.
pub fn push_workspace_wp(lua: &Lua, workspace: &WorkspaceWp) -> LuaResult<Value> {
    if !workspace.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaWorkspace(workspace.clone()))
        .map(Value::UserData)
}

/// The groups that have a member on the workspace, each once.
fn workspace_groups(ws: &WorkspaceSp) -> Vec<Sp<Group>> {
    let mut groups: Vec<Sp<Group>> = Vec::new();
    for w in window_state().windows() {
        if w.workspace.get() != *ws {
            continue;
        }
        let group = w.grouping().group();
        if !group.valid() || groups.contains(&group) {
            continue;
        }
        groups.push(group);
    }
    groups
}

/// A field of a live workspace.
fn workspace_field(lua: &Lua, ws: &WorkspaceSp, key: &str) -> LuaResult<Value> {
    let v = match key {
        "name" => ws.display_name().into_lua_value(lua)?,
        "addressable_name" => ws.addressable_name().into_lua_value(lua)?,
        // a numbered id, or nil for a workspace without one
        "id" => match ws.numbered_id() {
            Some(id) => Value::Integer(i64::from(id)),
            None => Value::Nil,
        },
        "monitor" => push_monitor(lua, &ws.monitor.get().lock())?,
        "windows" => Value::Integer(ws.get_window_count(None, None, None) as i64),
        "visible" => Value::Boolean(ws.visible()),
        "special" => Value::Boolean(ws.type_() == WorkspaceType::Special),
        "active" => {
            let mon = ws.monitor.get().lock();
            Value::Boolean(
                mon.valid()
                    && (mon.active_workspace.get() == *ws
                        || mon.active_special_workspace.get() == *ws),
            )
        }
        "has_urgent" => Value::Boolean(ws.has_urgent_window()),
        "fullscreen_mode" => Value::Integer(i64::from(
            fullscreen_controller()
                .get_fullscreen_modes_workspace(ws, true)
                .internal as u8,
        )),
        "has_fullscreen" => {
            Value::Boolean(fullscreen_controller().has_fullscreen_workspace(ws, true))
        }
        "is_persistent" => {
            let regular = dynamic_pointer_cast::<RegularWorkspace, _>(ws);
            Value::Boolean(regular.valid() && regular.is_persistent())
        }
        "is_empty" => Value::Boolean(ws.get_window_count(None, None, None) == 0),
        "tiled_layout" => {
            let mut name = "unknown".to_string();
            let space = ws.space();
            if space.valid() {
                let algorithm = space.algorithm();
                if algorithm.valid()
                    && let Some(tiled) = algorithm.tiled_algo().try_pin()
                {
                    name = algo_matcher().get_name_for_tiled_algo_algo(Some(&*tiled));
                }
            }
            name.into_lua_value(lua)?
        }
        "last_window" => push_window(lua, &ws.get_last_focused_window())?,
        "fullscreen_window" => push_window(
            lua,
            &fullscreen_controller().get_fullscreen_window_workspace(ws, true),
        )?,
        "groups" => Value::Integer(ws.get_groups(None, None, None) as i64),
        _ => Value::Nil,
    };
    Ok(v)
}

impl UserData for LuaWorkspace {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("get_windows", |lua, this, ()| {
            let ws = this.get();
            if !ws.valid() {
                return lua.create_table();
            }
            let windows: Vec<WindowSp> = window_state()
                .windows()
                .into_iter()
                .filter(|w| w.workspace.get() == ws)
                .collect();
            push_windows(lua, &windows)
        });
        methods.add_method("get_groups", |lua, this, ()| {
            let t = lua.create_table()?;
            let ws = this.get();
            if !ws.valid() {
                return Ok(t);
            }
            for (i, group) in workspace_groups(&ws).iter().enumerate() {
                t.raw_set(i + 1, push_group(lua, group)?)?;
            }
            Ok(t)
        });
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let ws = this.get();
            if !ws.valid() {
                return Ok(Value::Nil);
            }
            workspace_field(lua, &ws, &key)
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(
                match (a.borrow::<LuaWorkspace>(), b.borrow::<LuaWorkspace>()) {
                    (Ok(a), Ok(b)) => a.0.lock() == b.0.lock(),
                    _ => false,
                },
            )
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let ws = this.get();
            Ok(if ws.valid() {
                format!(
                    "hyperwm.Workspace({}:{})",
                    ws.addressable_name(),
                    ws.display_name()
                )
            } else {
                "hyperwm.Workspace(expired)".to_string()
            })
        });
        add_read_only(methods);
    }
}

// ---------------------------------------------------------------------------
// Monitor

/// A monitor as a Lua value.
#[derive(Clone)]
pub struct LuaMonitor(pub MonitorWp);

impl LuaMonitor {
    /// The monitor, or a null pointer when it is gone.
    pub fn get(&self) -> MonitorSp {
        self.0.lock()
    }
}

/// Pushes a monitor: nil for a null pointer.
pub fn push_monitor(lua: &Lua, monitor: &MonitorSp) -> LuaResult<Value> {
    if !monitor.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaMonitor(monitor.downgrade()))
        .map(Value::UserData)
}

/// A field of a live monitor.
fn monitor_field(lua: &Lua, mon: &MonitorSp, key: &str) -> LuaResult<Value> {
    let output = mon.output.get();
    let has_output = output.valid();
    let v = match key {
        "id" => Value::Integer(mon.id.get()),
        "name" => mon.name.get().into_lua_value(lua)?,
        "description" => mon.short_description.get().into_lua_value(lua)?,
        "make" if has_output => output.output_base().make.get().into_lua_value(lua)?,
        "model" if has_output => output.output_base().model.get().into_lua_value(lua)?,
        "serial" if has_output => output.output_base().serial.get().into_lua_value(lua)?,
        "width" => Value::Integer(mon.pixel_size.get().x as i64),
        "height" => Value::Integer(mon.pixel_size.get().y as i64),
        "physical_width" if has_output => {
            Value::Integer(output.output_base().physical_size.get().x as i64)
        }
        "physical_height" if has_output => {
            Value::Integer(output.output_base().physical_size.get().y as i64)
        }
        "refresh_rate" => Value::Number(f64::from(mon.refresh_rate.get())),
        "x" => Value::Integer(mon.position.get().x as i64),
        "y" => Value::Integer(mon.position.get().y as i64),
        "active_workspace" => push_workspace(lua, &mon.active_workspace.get())?,
        "active_special_workspace" => push_workspace(lua, &mon.active_special_workspace.get())?,
        "position" => {
            let p = mon.position.get();
            Value::Table(xy_table(lua, p.x as i32, p.y as i32)?)
        }
        "size" => {
            let s = mon.pixel_size.get();
            Value::Table(size_table(lua, s.x as i32, s.y as i32)?)
        }
        "mode" => {
            let s = mon.size.get();
            let t = size_table(lua, s.x as i32, s.y as i32)?;
            t.set("refresh_rate", f64::from(mon.refresh_rate.get()))?;
            Value::Table(t)
        }
        "scale" => Value::Number(f64::from(mon.scale.get())),
        "transform" => Value::Integer(i64::from(mon.transform.get().0)),
        "dpms_status" => Value::Boolean(mon.dpms_status.get()),
        "enabled" => Value::Boolean(mon.enabled()),
        "vrr_active" => Value::Boolean(mon.vrr_active.get()),
        "is_mirror" => Value::Boolean(mon.is_mirror()),
        "mirrors" => {
            let t = lua.create_table()?;
            let mut i = 1;
            for mirror in mon.mirrors.get() {
                let mirror = mirror.lock();
                if !mirror.valid() {
                    continue;
                }
                t.raw_set(i, push_monitor(lua, &mirror)?)?;
                i += 1;
            }
            Value::Table(t)
        }
        "available_modes" if has_output => {
            let t = lua.create_table()?;
            let mut i = 1;
            for mode in output.output_base().modes.get() {
                if !mode.valid() {
                    continue;
                }
                let m = size_table(lua, mode.pixel_size.x as i32, mode.pixel_size.y as i32)?;
                m.set("refresh_rate", f64::from(mode.refresh_rate) / 1000.0)?;
                m.set("preferred", mode.preferred)?;
                t.raw_set(i, m)?;
                i += 1;
            }
            Value::Table(t)
        }
        "focused" => Value::Boolean(focus_state().monitor().addr() == mon.addr()),
        "cm" => cm_type::to_string(mon.cm_type.get()).into_lua_value(lua)?,
        "reserved" => {
            let r = mon.reserved_area.get();
            let t = lua.create_table()?;
            t.set("top", r.top())?;
            t.set("right", r.right())?;
            t.set("bottom", r.bottom())?;
            t.set("left", r.left())?;
            Value::Table(t)
        }
        "hardware_details" if has_output => {
            let base = output.output_base();
            let t = lua.create_table()?;
            t.set("backend", backend_str(output.get_backend().type_()))?;
            {
                let edid = base.parsed_edid.borrow();
                t.set("hdr", edid.hdr_metadata.is_some())?;
                t.set("chroma", edid.chromaticity_coords.is_some())?;
                t.set("bt2020", edid.supports_bt2020)?;
            }
            t.set("vrr_capable", base.vrr_capable.get())?;
            Value::Table(t)
        }
        _ => Value::Nil,
    };
    Ok(v)
}

/// `monitor:set_workspace(selector)`: shows a regular workspace on the
/// monitor, creating it when needed.
fn monitor_set_workspace(mon: &MonitorSp, selector: Option<String>) {
    let Some(selector) = selector else {
        return;
    };
    let target = resolver().get_workspace_target_from_string(&selector, Some(mon.clone()));
    if !target.valid() || target.type_ == WorkspaceType::Special {
        return;
    }

    let mut ws = workspace_state().find(&target);
    if !ws.valid() {
        ws = workspace_state().create(&target, mon.clone(), true);
    }
    if !ws.valid() {
        return;
    }

    placement_controller().move_workspace_to_monitor(&ws, mon, true, false, true);
    let focused = focus_state().monitor();
    mon.change_workspace(ws.clone(), false, true, focused.addr() != mon.addr());
    ws.ready();
}

/// `monitor:set_special_workspace(selector)`: shows a special workspace on
/// the monitor, or hides the shown one when the selector is nil.
fn monitor_set_special_workspace(mon: &MonitorSp, selector: Option<String>) {
    let Some(selector) = selector else {
        mon.set_special_workspace(Sp::null(), true);
        return;
    };
    let target = resolver().get_workspace_target_from_string(&selector, Some(mon.clone()));
    if !target.valid() || target.type_ != WorkspaceType::Special {
        return;
    }

    let mut ws = workspace_state().find(&target);
    if !ws.valid() {
        ws = workspace_state().create(&target, mon.clone(), true);
    }
    if !ws.valid() {
        return;
    }

    mon.set_special_workspace(ws.clone(), true);
    ws.ready();
}

impl UserData for LuaMonitor {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("set_workspace", |_, this, selector: Value| {
            let mon = this.get();
            if !mon.valid() {
                return Ok(());
            }
            let selector = workspace_selector_from_value(&selector, "Monitor:set_workspace")?;
            monitor_set_workspace(&mon, selector);
            Ok(())
        });
        methods.add_method("set_special_workspace", |_, this, selector: Value| {
            let mon = this.get();
            if !mon.valid() {
                return Ok(());
            }
            let selector = match &selector {
                Value::String(_) | Value::Integer(_) | Value::Number(_) => Some(
                    special_workspace_address_from_name(&value_to_selector_string(&selector)),
                ),
                _ => workspace_selector_from_value(&selector, "Monitor:set_special_workspace")?,
            };
            monitor_set_special_workspace(&mon, selector);
            Ok(())
        });
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let mon = this.get();
            if !mon.valid() {
                return Ok(Value::Nil);
            }
            monitor_field(lua, &mon, &key)
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(match (a.borrow::<LuaMonitor>(), b.borrow::<LuaMonitor>()) {
                (Ok(a), Ok(b)) => a.0.lock() == b.0.lock(),
                _ => false,
            })
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let mon = this.get();
            Ok(if mon.valid() {
                format!("hyperwm.Monitor({}:{})", mon.id.get(), mon.name.get())
            } else {
                "hyperwm.Monitor(expired)".to_string()
            })
        });
        add_read_only(methods);
    }
}

// ---------------------------------------------------------------------------
// Layer surface

/// A layer surface as a Lua value.
#[derive(Clone)]
pub struct LuaLayerSurface(pub LayerSurfaceWp);

impl LuaLayerSurface {
    /// The layer surface, or a null pointer when it is gone.
    pub fn get(&self) -> LayerSurfaceSp {
        self.0.lock()
    }
}

/// Pushes a layer surface: nil for a null pointer.
pub fn push_layer_surface(lua: &Lua, layer: &LayerSurfaceSp) -> LuaResult<Value> {
    if !layer.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaLayerSurface(layer.downgrade()))
        .map(Value::UserData)
}

/// A field of a live layer surface.
fn layer_field(lua: &Lua, ls: &LayerSurfaceSp, key: &str) -> LuaResult<Value> {
    let geometry = ls.geometry.get();
    let v = match key {
        "address" => address_string(ls.addr()).into_lua_value(lua)?,
        "x" => Value::Integer(geometry.x as i64),
        "y" => Value::Integer(geometry.y as i64),
        "w" => Value::Integer(geometry.w as i64),
        "h" => Value::Integer(geometry.h as i64),
        "namespace" => ls.namespace.get().into_lua_value(lua)?,
        "pid" => Value::Integer(i64::from(ls.get_pid())),
        "monitor" => push_monitor(lua, &ls.monitor.get().lock())?,
        "mapped" => Value::Boolean(ls.mapped()),
        "layer" => Value::Integer(i64::from(ls.layer.get())),
        "keyboard_interactivity" => Value::Integer(i64::from(ls.keyboard_interactivity.get())),
        "above_fullscreen" => {
            Value::Boolean(ls.flags.get().0 & LayerFlags::ABOVE_FULLSCREEN.0 != 0)
        }
        "alpha" => Value::Number((f64::from(ls.alpha().goal())).clamp(0.0, 1.0)),
        _ => Value::Nil,
    };
    Ok(v)
}

impl UserData for LuaLayerSurface {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let ls = this.get();
            if !ls.valid() {
                return Ok(Value::Nil);
            }
            layer_field(lua, &ls, &key)
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(
                match (a.borrow::<LuaLayerSurface>(), b.borrow::<LuaLayerSurface>()) {
                    (Ok(a), Ok(b)) => a.0.lock() == b.0.lock(),
                    _ => false,
                },
            )
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let ls = this.get();
            Ok(if ls.valid() {
                format!("hyperwm.LayerSurface({})", address_string(ls.addr()))
            } else {
                "hyperwm.LayerSurface(expired)".to_string()
            })
        });
        add_read_only(methods);
    }
}

// ---------------------------------------------------------------------------
// Group

/// A window group as a Lua value.
#[derive(Clone)]
pub struct LuaGroup(pub Wp<Group>);

/// Pushes a group: nil for a null pointer.
pub fn push_group(lua: &Lua, group: &Sp<Group>) -> LuaResult<Value> {
    if !group.valid() {
        return Ok(Value::Nil);
    }
    lua.create_userdata(LuaGroup(group.downgrade()))
        .map(Value::UserData)
}

/// A 1-based index argument, checked against `max`; nil gives `None`.
fn index_arg(value: &Value, max: usize, fn_name: &str) -> LuaResult<Option<usize>> {
    match value {
        Value::Nil => Ok(None),
        Value::Integer(i) => {
            if *i < 1 || *i as usize > max {
                return Err(config_error(format!("{fn_name}: index out of range")));
            }
            Ok(Some(*i as usize - 1))
        }
        _ => Err(config_error(format!("{fn_name}: index must be an integer"))),
    }
}

/// A live window from a window object argument.
fn window_arg(value: &Value, fn_name: &str) -> LuaResult<WindowSp> {
    let window = match value {
        Value::UserData(ud) => ud.borrow::<LuaWindow>().ok().map(|w| w.get()),
        _ => None,
    };
    let Some(window) = window else {
        return Err(config_error(format!("{fn_name}: expected a window object")));
    };
    if !window.valid() {
        return Err(config_error(format!("{fn_name}: window object is expired")));
    }
    Ok(window)
}

impl UserData for LuaGroup {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("add", |_, this, (window, index): (Value, Value)| {
            const FN: &str = "Group:add";
            let group = this.0.lock();
            if !group.valid() {
                return Err(config_error(format!("{FN}: group object is expired")));
            }
            let window = window_arg(&window, FN)?;
            let index = index_arg(&index, group.size() + 1, FN)?;

            if window.grouping().group() == group {
                return Ok(());
            }
            if group.denied() {
                return Err(config_error(format!("{FN}: target group is denied")));
            }
            if !window.grouping().can_be_grouped_into(&group) {
                return Err(config_error(format!(
                    "{FN}: window cannot be added to group"
                )));
            }
            group.add(&window, index);
            Ok(())
        });
        methods.add_method("remove", |_, this, member: Value| {
            const FN: &str = "Group:remove";
            let group = this.0.lock();
            if !group.valid() {
                return Err(config_error(format!("{FN}: group object is expired")));
            }
            let window = if let Value::Integer(_) = member {
                let Some(index) = index_arg(&member, group.size(), FN)? else {
                    return Ok(());
                };
                group.from_index(index)
            } else {
                window_arg(&member, FN)?
            };
            if !window.valid() {
                return Ok(());
            }
            if !group.has(&window) {
                return Err(config_error(format!("{FN}: window is not a group member")));
            }
            group.remove(&window, Direction::Default, RemoveFromGroupReason::Unknown);
            Ok(())
        });
        methods.add_meta_method(MetaMethod::Index, |lua, this, key: String| {
            let group = this.0.lock();
            if !group.valid() {
                return Ok(Value::Nil);
            }
            let v = match key.as_str() {
                "locked" => Value::Boolean(group.locked()),
                "denied" => Value::Boolean(group.denied()),
                "size" => Value::Integer(group.size() as i64),
                "current_index" => Value::Integer(group.get_current_idx() as i64 + 1),
                "current" => push_window(lua, &group.current())?,
                "members" => {
                    let t = lua.create_table()?;
                    let mut i = 1;
                    for member in group.windows() {
                        let member = member.lock();
                        if !member.valid() {
                            continue;
                        }
                        t.raw_set(i, push_window(lua, &member)?)?;
                        i += 1;
                    }
                    Value::Table(t)
                }
                _ => Value::Nil,
            };
            Ok(v)
        });
        methods.add_meta_function(MetaMethod::Eq, |_, (a, b): (AnyUserData, AnyUserData)| {
            Ok(match (a.borrow::<LuaGroup>(), b.borrow::<LuaGroup>()) {
                (Ok(a), Ok(b)) => a.0.lock() == b.0.lock(),
                _ => false,
            })
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let group = this.0.lock();
            Ok(if group.valid() {
                format!("hyperwm.Group({})", address_string(group.addr()))
            } else {
                "hyperwm.Group(expired)".to_string()
            })
        });
        add_read_only(methods);
    }
}

// ---------------------------------------------------------------------------
// Selectors

/// A string or number argument as the selector text.
pub fn value_to_selector_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => {
            if n.fract() == 0.0 && n.is_finite() {
                format!("{}", *n as i64)
            } else {
                n.to_string()
            }
        }
        _ => String::new(),
    }
}

/// A window from a window object or a window selector (`class:...`,
/// `address:0x...`, ...); nil gives a null pointer.
pub fn window_from_value(value: &Value, fn_name: &str) -> LuaResult<WindowSp> {
    match value {
        Value::Nil => Ok(Sp::null()),
        Value::UserData(ud) => match ud.borrow::<LuaWindow>() {
            Ok(w) => Ok(w.get()),
            Err(_) => Err(config_error(format!(
                "{fn_name}: expected a window object or selector"
            ))),
        },
        Value::String(_) | Value::Integer(_) | Value::Number(_) => Ok(view_state()
            .query()
            .selector(&value_to_selector_string(value))
            .run_window()),
        _ => Err(config_error(format!(
            "{fn_name}: expected a window object or selector"
        ))),
    }
}

/// A workspace from a workspace object or a workspace selector; nil, an
/// unknown selector or a workspace that does not exist give a null pointer.
pub fn workspace_from_value(value: &Value, fn_name: &str) -> LuaResult<WorkspaceSp> {
    match value {
        Value::Nil => Ok(Sp::null()),
        Value::UserData(ud) => match ud.borrow::<LuaWorkspace>() {
            Ok(ws) => Ok(ws.get()),
            Err(_) => Err(config_error(format!(
                "{fn_name}: expected a workspace object or selector"
            ))),
        },
        Value::String(_) | Value::Integer(_) | Value::Number(_) => {
            let target =
                resolver().get_workspace_target_from_string(&value_to_selector_string(value), None);
            if !target.valid() {
                return Ok(Sp::null());
            }
            Ok(workspace_state().find(&target))
        }
        _ => Err(config_error(format!(
            "{fn_name}: expected a workspace object or selector"
        ))),
    }
}

/// A monitor from a monitor object or a monitor selector (name, id,
/// direction, ...); nil gives a null pointer.
pub fn monitor_from_value(value: &Value, fn_name: &str) -> LuaResult<MonitorSp> {
    match value {
        Value::Nil => Ok(Sp::null()),
        Value::UserData(ud) => match ud.borrow::<LuaMonitor>() {
            Ok(m) => Ok(m.get()),
            Err(_) => Err(config_error(format!(
                "{fn_name}: expected a monitor object or selector"
            ))),
        },
        Value::String(_) | Value::Integer(_) | Value::Number(_) => Ok(monitor_state()
            .query()
            .relative_to(focus_state().monitor())
            .config_string(&value_to_selector_string(value))
            .run()),
        _ => Err(config_error(format!(
            "{fn_name}: expected a monitor object or selector"
        ))),
    }
}

/// The selector text of a workspace object or a selector; nil gives `None`.
pub fn workspace_selector_from_value(value: &Value, fn_name: &str) -> LuaResult<Option<String>> {
    match value {
        Value::Nil => Ok(None),
        Value::UserData(ud) => match ud.borrow::<LuaWorkspace>() {
            Ok(ws) => {
                let ws = ws.get();
                if !ws.valid() {
                    return Err(config_error(format!(
                        "{fn_name}: workspace object is expired"
                    )));
                }
                Ok(Some(workspace_selector(&*ws)))
            }
            Err(_) => Err(config_error(format!(
                "{fn_name}: expected a workspace object or selector"
            ))),
        },
        Value::String(_) | Value::Integer(_) | Value::Number(_) => {
            Ok(Some(value_to_selector_string(value)))
        }
        _ => Err(config_error(format!(
            "{fn_name}: expected a workspace object or selector"
        ))),
    }
}
