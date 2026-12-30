// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `hyperwm.on(event, function)` subscribes a function to an event of the
// compositor's event bus and returns a subscription with `remove()` and
// `is_active()`. Every state listens to the bus while it lives; the handlers
// of an event run in the order they subscribed, each with the engine's
// protection and the budget of an event handler. An error in a handler is a
// configuration error (`hyperctl configerrors`; each message once per
// subscription) and never stops the compositor or the other handlers; a
// handler that is already running is not called again from inside itself.
// Handlers are dropped with their state: when a new generation of the
// configuration is committed (`reset`), or when a generation is discarded.
// A file being evaluated counts its handlers in its record.

//! Compositor events for Lua.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::desktop::desktop_types::WorkspaceWp;
use hyperwm_compositor::event::event_bus::{CustomEvent, ValidVariant, bus};
use hyperwm_lua::{Context, Reset};
use hyperwm_utils::signal::ListenerHandle;
use mlua::{
    Function, IntoLuaMulti, Lua, MetaMethod, MultiValue, RegistryKey, Result as LuaResult, Table,
    UserData, UserDataMethods, Value, WeakLua,
};

use super::objects::{
    TIMEOUT_EVENT, config_error, push_layer_surface, push_monitor, push_window, push_window_wp,
    push_workspace, push_workspace_wp,
};

/// The built-in events (docs/SCRIPTING.md section 6 lists their arguments).
pub const EVENTS: &[&str] = &[
    "window.open",
    "window.open_early",
    "window.close",
    "window.destroy",
    "window.kill",
    "window.active",
    "window.urgent",
    "window.title",
    "window.class",
    "window.pin",
    "window.fullscreen",
    "window.update_state",
    "window.update_rules",
    "window.move_to_workspace",
    "window.bell",
    "window.minimize",
    "layer.opened",
    "layer.closed",
    "monitor.added",
    "monitor.removed",
    "monitor.focused",
    "monitor.layout_changed",
    "workspace.active",
    "workspace.special_active",
    "workspace.created",
    "workspace.created_early",
    "workspace.removed",
    "workspace.move_to_monitor",
    "config.reloaded",
    "config.props_refreshed",
    "config.unload",
    "keybinds.submap",
    "screenshare.state",
    "hyperwm.start",
    "hyperwm.shutdown",
    "input.keyboard.key",
];

/// Calls a Lua function of the engine's state with the engine's protection
/// (nesting depth, watchdog budget).
pub fn protected_call<R: mlua::FromLuaMulti>(
    _lua: &Lua,
    function: &Function,
    args: impl IntoLuaMulti,
    budget: Duration,
) -> Result<R, String> {
    hyperwm_compositor::lua::engine().protected_call(function, args, budget)
}

/// Reports an error of a callback that runs after the load: a
/// configuration error and a log line.
pub fn report_runtime_error(lua: &Lua, message: &str) {
    if let Some(ctx) = Context::of(lua) {
        ctx.host().config_error(message);
    }
}

/// One subscription.
struct Subscription {
    event: String,
    function: RegistryKey,
}

/// The subscriptions and bus listeners of a state (its app data).
#[derive(Default)]
struct EventHub {
    subscriptions: RefCell<BTreeMap<u64, Subscription>>,
    next: Cell<u64>,
    /// The handles whose handlers run now (no recursion).
    running: RefCell<Vec<u64>>,
    /// The messages reported already, by handle.
    reported: RefCell<BTreeSet<(u64, String)>>,
    /// The listeners on the bus's built-in events.
    listeners: RefCell<Vec<ListenerHandle>>,
    /// The listeners on the bus's custom events, by name.
    custom_listeners: RefCell<BTreeMap<String, ListenerHandle>>,
}

fn hub_of(lua: &Lua) -> Option<Rc<EventHub>> {
    lua.app_data_ref::<Rc<EventHub>>().map(|h| h.clone())
}

/// Builds the arguments of an event; an error ends the dispatch.
type Args<'a> = &'a dyn Fn(&Lua) -> LuaResult<MultiValue>;

/// Calls the handlers of an event.
fn dispatch(weak: &WeakLua, event: &str, args: Args<'_>) {
    let Some(lua) = weak.try_upgrade() else {
        return;
    };
    let Some(hub) = hub_of(&lua) else {
        return;
    };
    let handles: Vec<u64> = hub
        .subscriptions
        .borrow()
        .iter()
        .filter(|(_, s)| s.event == event)
        .map(|(id, _)| *id)
        .collect();
    if handles.is_empty() {
        return;
    }

    for handle in handles {
        if hub.running.borrow().contains(&handle) {
            continue;
        }
        // a handler removed by an earlier one is skipped
        let function = {
            let subs = hub.subscriptions.borrow();
            let Some(sub) = subs.get(&handle) else {
                continue;
            };
            match lua.registry_value::<Function>(&sub.function) {
                Ok(f) => f,
                Err(_) => continue,
            }
        };

        hub.running.borrow_mut().push(handle);
        let result = match args(&lua) {
            Ok(values) => protected_call::<()>(&lua, &function, values, TIMEOUT_EVENT),
            Err(e) => Err(hyperwm_lua::engine::error_message(&e)),
        };
        hub.running.borrow_mut().retain(|h| *h != handle);

        if let Err(e) = result {
            let message = format!("hyperwm.on(\"{event}\") callback: {e}");
            if hub.reported.borrow_mut().insert((handle, message.clone())) {
                report_runtime_error(&lua, &message);
            }
        }
    }
}

/// Calls the handlers of an event with the given arguments; for the
/// compositor code and tests that emit events of their own.
pub fn emit(lua: &Lua, event: &str, args: impl Fn(&Lua) -> LuaResult<MultiValue>) {
    dispatch(&lua.weak(), event, &args);
}

fn one(v: Value) -> MultiValue {
    MultiValue::from_vec(vec![v])
}

/// Listens to one bus signal with arguments built by `args`.
macro_rules! listen {
    ($hub:expr, $weak:expr, $signal:expr, $event:literal, |$lua:ident, $arg:pat_param| $body:expr) => {{
        let weak = $weak.clone();
        $hub.listeners
            .borrow_mut()
            .push($signal.listen(move |$arg| {
                dispatch(&weak, $event, &|$lua: &Lua| $body);
            }));
    }};
}

/// Pushes the arguments of a custom event.
fn push_custom_args(lua: &Lua, args: &[ValidVariant]) -> LuaResult<MultiValue> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        out.push(match a {
            ValidVariant::Bool(b) => Value::Boolean(*b),
            ValidVariant::Int(i) => Value::Integer(i64::from(*i)),
            ValidVariant::Double(d) => Value::Number(*d),
            ValidVariant::String(s) => Value::String(lua.create_string(s)?),
            ValidVariant::Window(w) => push_window_wp(lua, w)?,
            ValidVariant::Workspace(w) => push_workspace_wp(lua, w)?,
            ValidVariant::LayerSurface(l) => push_layer_surface(lua, &l.lock())?,
            ValidVariant::Monitor(m) => push_monitor(lua, &m.lock())?,
        });
    }
    Ok(MultiValue::from_vec(out))
}

/// Listens to a custom event of the bus.
fn listen_custom(hub: &EventHub, weak: &WeakLua, event: &CustomEvent) {
    let name = event.name.clone();
    let weak = weak.clone();
    let listener_name = name.clone();
    let handle = event.event.listen(move |args: &Vec<ValidVariant>| {
        dispatch(&weak, &listener_name, &|lua: &Lua| {
            push_custom_args(lua, args)
        });
    });
    hub.custom_listeners.borrow_mut().insert(name, handle);
}

/// Adds `hyperwm.on` to a new state and listens to the bus for it.
pub fn register(lua: &Lua, api: &Table) -> LuaResult<()> {
    let hub = Rc::new(EventHub::default());
    let weak = lua.weak();
    let events = &bus().events;

    listen!(
        hub,
        weak,
        events.window.open_late,
        "window.open",
        |lua, w| Ok(one(push_window(lua, w)?))
    );
    listen!(
        hub,
        weak,
        events.window.open_early,
        "window.open_early",
        |lua, w| Ok(one(push_window(lua, w)?))
    );
    listen!(hub, weak, events.window.close, "window.close", |lua, w| Ok(
        one(push_window(lua, w)?)
    ));
    listen!(
        hub,
        weak,
        events.window.destroy,
        "window.destroy",
        |lua, w| Ok(one(push_window_wp(lua, w)?))
    );
    listen!(hub, weak, events.window.kill, "window.kill", |lua, w| Ok(
        one(push_window(lua, w)?)
    ));
    listen!(hub, weak, events.window.active, "window.active", |lua,
                                                               (
        w,
        reason,
    )| {
        Ok(MultiValue::from_vec(vec![
            push_window(lua, w)?,
            Value::Integer(i64::from(*reason)),
        ]))
    });
    listen!(
        hub,
        weak,
        events.window.urgent,
        "window.urgent",
        |lua, w| Ok(one(push_window(lua, w)?))
    );
    listen!(hub, weak, events.window.title, "window.title", |lua, w| Ok(
        one(push_window(lua, w)?)
    ));
    listen!(
        hub,
        weak,
        events.window.class_,
        "window.class",
        |lua, w| Ok(one(push_window(lua, w)?))
    );
    listen!(hub, weak, events.window.pin, "window.pin", |lua, w| Ok(
        one(push_window(lua, w)?)
    ));
    listen!(
        hub,
        weak,
        events.window.fullscreen,
        "window.fullscreen",
        |lua, w| Ok(one(push_window(lua, w)?))
    );
    listen!(
        hub,
        weak,
        events.window.update_state,
        "window.update_state",
        |lua, (w, changes)| {
            let t = lua.create_table()?;
            if let Some(floating) = changes.floating {
                t.set("float", floating)?;
            }
            if let Some(pinned) = changes.pinned {
                t.set("pin", pinned)?;
            }
            Ok(MultiValue::from_vec(vec![
                push_window(lua, w)?,
                Value::Table(t),
            ]))
        }
    );
    listen!(
        hub,
        weak,
        events.window.update_rules,
        "window.update_rules",
        |lua, w| Ok(one(push_window(lua, w)?))
    );
    listen!(
        hub,
        weak,
        events.window.move_to_workspace,
        "window.move_to_workspace",
        |lua, (w, ws)| {
            Ok(MultiValue::from_vec(vec![
                push_window(lua, w)?,
                push_workspace(lua, ws)?,
            ]))
        }
    );
    listen!(hub, weak, events.window.bell, "window.bell", |lua,
                                                           (
        w,
        _info,
    )| Ok(
        one(push_window(lua, w)?)
    ));
    listen!(
        hub,
        weak,
        events.window.minimize,
        "window.minimize",
        |lua, (w, minimized)| {
            Ok(MultiValue::from_vec(vec![
                push_window(lua, w)?,
                Value::Boolean(*minimized),
            ]))
        }
    );

    listen!(
        hub,
        weak,
        events.layer.opened,
        "layer.opened",
        |lua, ls| Ok(one(push_layer_surface(lua, ls)?))
    );
    listen!(
        hub,
        weak,
        events.layer.closed,
        "layer.closed",
        |lua, ls| Ok(one(push_layer_surface(lua, ls)?))
    );

    listen!(
        hub,
        weak,
        events.monitor.added,
        "monitor.added",
        |lua, m| Ok(one(push_monitor(lua, m)?))
    );
    listen!(
        hub,
        weak,
        events.monitor.removed,
        "monitor.removed",
        |lua, m| Ok(one(push_monitor(lua, m)?))
    );
    listen!(
        hub,
        weak,
        events.monitor.focused,
        "monitor.focused",
        |lua, m| Ok(one(push_monitor(lua, m)?))
    );
    listen!(
        hub,
        weak,
        events.monitor.layout_changed,
        "monitor.layout_changed",
        |_lua, _| Ok(MultiValue::new())
    );

    listen!(
        hub,
        weak,
        events.workspace.active,
        "workspace.active",
        |lua, ws| Ok(one(push_workspace(lua, ws)?))
    );
    listen!(
        hub,
        weak,
        events.workspace.special_active,
        "workspace.special_active",
        |lua, (ws, m)| {
            Ok(MultiValue::from_vec(vec![
                push_workspace(lua, ws)?,
                push_monitor(lua, m)?,
            ]))
        }
    );
    listen!(
        hub,
        weak,
        events.workspace.created_late,
        "workspace.created",
        |lua, ws| { Ok(one(push_workspace_wp(lua, ws)?)) }
    );
    listen!(
        hub,
        weak,
        events.workspace.created_early,
        "workspace.created_early",
        |lua, ws| { Ok(one(push_workspace_wp(lua, ws)?)) }
    );
    listen!(
        hub,
        weak,
        events.workspace.removed,
        "workspace.removed",
        |lua, ws| {
            let ws: &WorkspaceWp = ws;
            Ok(one(push_workspace_wp(lua, ws)?))
        }
    );
    listen!(
        hub,
        weak,
        events.workspace.move_to_monitor,
        "workspace.move_to_monitor",
        |lua, (ws, m)| {
            Ok(MultiValue::from_vec(vec![
                push_workspace(lua, ws)?,
                push_monitor(lua, m)?,
            ]))
        }
    );

    listen!(
        hub,
        weak,
        events.config.reloaded,
        "config.reloaded",
        |_lua, _| Ok(MultiValue::new())
    );
    listen!(
        hub,
        weak,
        events.config.pre_reload,
        "config.unload",
        |_lua, _| Ok(MultiValue::new())
    );
    listen!(
        hub,
        weak,
        events.config.props_refreshed,
        "config.props_refreshed",
        |_lua, scheduled| { Ok(one(Value::Boolean(*scheduled))) }
    );

    listen!(
        hub,
        weak,
        events.keybinds.submap,
        "keybinds.submap",
        |lua, submap| { Ok(one(Value::String(lua.create_string(submap)?))) }
    );
    listen!(
        hub,
        weak,
        events.screenshare.state,
        "screenshare.state",
        |lua, (state, type_, name)| {
            Ok(MultiValue::from_vec(vec![
                Value::Boolean(*state),
                Value::Integer(i64::from(*type_)),
                Value::String(lua.create_string(name)?),
            ]))
        }
    );

    listen!(hub, weak, events.start, "hyperwm.start", |_lua, _| Ok(
        MultiValue::new()
    ));
    {
        let weak = weak.clone();
        hub.listeners
            .borrow_mut()
            .push(events.exit.listen(move |_| {
                dispatch(&weak, "config.unload", &|_| Ok(MultiValue::new()));
                dispatch(&weak, "hyperwm.shutdown", &|_| Ok(MultiValue::new()));
            }));
    }

    listen!(
        hub,
        weak,
        events.input.keyboard.key,
        "input.keyboard.key",
        |_lua, (key, _info)| {
            Ok(MultiValue::from_vec(vec![
                // xkb keycodes are the evdev codes plus 8
                Value::Integer(i64::from(key.keycode) + 8),
                Value::Integer(i64::from(key.time_ms)),
                Value::Integer(i64::from(key.state.0)),
            ]))
        }
    );

    // the custom events of the bus, and those added and removed later
    for event in events
        .plugin
        .with(|p| p.values().cloned().collect::<Vec<_>>())
    {
        listen_custom(&hub, &weak, &event);
    }
    {
        let weak = weak.clone();
        hub.listeners
            .borrow_mut()
            .push(events.plugin_event_added.listen(move |event| {
                let Some(lua) = weak.try_upgrade() else {
                    return;
                };
                if let Some(hub) = hub_of(&lua) {
                    listen_custom(&hub, &weak, event);
                }
            }));
    }
    {
        let weak = weak.clone();
        hub.listeners
            .borrow_mut()
            .push(events.plugin_event_removed.listen(move |name| {
                let Some(lua) = weak.try_upgrade() else {
                    return;
                };
                if let Some(hub) = hub_of(&lua) {
                    let old = hub.custom_listeners.borrow_mut().remove(name);
                    drop(old);
                }
            }));
    }

    lua.set_app_data(hub);
    api.set("on", lua.create_function(hyperwm_on)?)?;
    Ok(())
}

/// Drops the subscriptions of a state that is retired (the reset hook of
/// the engine).
pub fn reset(lua: &Lua, _reset: Reset) {
    let Some(hub) = hub_of(lua) else {
        return;
    };
    let dropped: Vec<Subscription> = std::mem::take(&mut *hub.subscriptions.borrow_mut())
        .into_values()
        .collect();
    for sub in dropped {
        let _ = lua.remove_registry_value(sub.function);
    }
    hub.reported.borrow_mut().clear();
}

/// Every event name scripts can subscribe to: the built-in ones and the
/// bus's custom ones.
pub fn known_events() -> Vec<String> {
    let mut names: Vec<String> = EVENTS.iter().map(|s| s.to_string()).collect();
    for custom in bus()
        .events
        .plugin
        .with(|p| p.keys().cloned().collect::<Vec<_>>())
    {
        if !names.contains(&custom) {
            names.push(custom);
        }
    }
    names
}

/// The handler errors a state reported (each once), for tests and
/// diagnostics.
pub fn reported_errors(lua: &Lua) -> Vec<String> {
    hub_of(lua).map_or_else(Vec::new, |h| {
        h.reported.borrow().iter().map(|(_, m)| m.clone()).collect()
    })
}

/// How many handlers a state has (for tests and diagnostics).
pub fn handler_count(lua: &Lua) -> usize {
    hub_of(lua).map_or(0, |h| h.subscriptions.borrow().len())
}

/// `hyperwm.on(event, function)`.
fn hyperwm_on(lua: &Lua, (event, function): (Value, Value)) -> LuaResult<Value> {
    let event = match event {
        Value::String(s) => s.to_string_lossy(),
        other => {
            return Err(config_error(format!(
                "hyperwm.on: bad argument 1: expected a string, got {}",
                other.type_name()
            )));
        }
    };
    let Value::Function(function) = function else {
        return Err(config_error(format!(
            "hyperwm.on: bad argument 2: expected a function, got {}",
            function.type_name()
        )));
    };

    let known = known_events();
    if !known.contains(&event) {
        return Err(config_error(format!(
            "hyperwm.on: unknown event \"{event}\". Known events: {}",
            known.join(", ")
        )));
    }

    let hub =
        hub_of(lua).ok_or_else(|| config_error("hyperwm.on: events are not available here"))?;
    let handle = hub.next.get() + 1;
    hub.next.set(handle);
    hub.subscriptions.borrow_mut().insert(
        handle,
        Subscription {
            event,
            function: lua.create_registry_value(function)?,
        },
    );
    hyperwm_lua::engine::callback_registered(lua);
    Ok(Value::UserData(
        lua.create_userdata(LuaEventSubscription { handle })?,
    ))
}

/// A subscription (`hyperwm.on`'s result).
#[derive(Clone, Copy, Debug)]
pub struct LuaEventSubscription {
    handle: u64,
}

impl LuaEventSubscription {
    fn active(&self, lua: &Lua) -> bool {
        hub_of(lua).is_some_and(|h| h.subscriptions.borrow().contains_key(&self.handle))
    }
}

impl UserData for LuaEventSubscription {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("remove", |lua, this, ()| {
            if let Some(hub) = hub_of(lua) {
                let removed = hub.subscriptions.borrow_mut().remove(&this.handle);
                if let Some(sub) = removed {
                    let _ = lua.remove_registry_value(sub.function);
                }
            }
            Ok(())
        });
        methods.add_method("is_active", |lua, this, ()| Ok(this.active(lua)));
        methods.add_meta_function(
            MetaMethod::Eq,
            |_, (a, b): (mlua::AnyUserData, mlua::AnyUserData)| {
                Ok(
                    match (
                        a.borrow::<LuaEventSubscription>(),
                        b.borrow::<LuaEventSubscription>(),
                    ) {
                        (Ok(a), Ok(b)) => a.handle == b.handle,
                        _ => false,
                    },
                )
            },
        );
        methods.add_meta_method(MetaMethod::ToString, |lua, this, ()| {
            Ok(format!(
                "hyperwm.EventSubscription({},{})",
                this.handle,
                if this.active(lua) {
                    "active"
                } else {
                    "inactive"
                }
            ))
        });
        methods.add_meta_function(
            MetaMethod::NewIndex,
            |_, _: mlua::MultiValue| -> LuaResult<()> {
                Err(config_error("attempt to modify read-only hyperwm object"))
            },
        );
    }
}
