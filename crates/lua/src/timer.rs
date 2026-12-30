// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `hyperwm.timer(function, { timeout = ms, type = "oneshot" | "repeat" })`:
// a timer of the compositor's event loop that calls the function on the
// compositor's thread, with the engine's protection (the budget of an event
// handler). It returns a timer object with `set_enabled`, `is_enabled`,
// `set_timeout` and `cancel`. A one-shot timer is dropped after it fired.
// Timers are cancelled when their state is retired (a new generation of the
// configuration is committed) or dropped; a file being evaluated counts its
// timers in its record. An error in the callback is reported once per
// message and never stops a repeating timer.

//! Timers on the compositor's event loop.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use hyperwm_compositor::managers::event_loop::event_loop_timer::EventLoopTimer;
use hyperwm_lua::Reset;
use hyperwm_utils::memory::{Sp, make_shared};
use mlua::{
    Function, Lua, MetaMethod, RegistryKey, Result as LuaResult, Table, UserData, UserDataMethods,
    Value,
};

use super::events::{protected_call, report_runtime_error};
use super::objects::{TIMEOUT_EVENT, config_error};

/// One timer of a state.
struct Entry {
    timer: Sp<EventLoopTimer>,
    function: RegistryKey,
    repeat: bool,
    timeout_ms: u64,
}

/// The timers of a state (its app data).
#[derive(Default)]
struct TimerStore {
    entries: RefCell<BTreeMap<u64, Entry>>,
    next: RefCell<u64>,
    reported: RefCell<BTreeSet<(u64, String)>>,
}

impl Drop for TimerStore {
    /// The state is gone: its timers never fire again.
    fn drop(&mut self) {
        let entries = std::mem::take(self.entries.get_mut());
        for entry in entries.into_values() {
            stop(&entry.timer);
        }
    }
}

fn store(lua: &Lua) -> Option<Rc<TimerStore>> {
    lua.app_data_ref::<Rc<TimerStore>>().map(|s| s.clone())
}

/// Adds `hyperwm.timer` to a new state.
pub fn register(lua: &Lua, api: &Table) -> LuaResult<()> {
    lua.set_app_data(Rc::new(TimerStore::default()));
    api.set("timer", lua.create_function(hyperwm_timer)?)?;
    Ok(())
}

/// Removes a timer from the event loop.
fn stop(timer: &Sp<EventLoopTimer>) {
    timer.cancel();
    if G_EVENT_LOOP_MANAGER.valid() {
        G_EVENT_LOOP_MANAGER.pin().remove_timer(timer.clone());
    }
}

/// Cancels the timers of a state that is retired (the reset hook of the
/// engine).
pub fn reset(lua: &Lua, _reset: Reset) {
    let Some(store) = store(lua) else {
        return;
    };
    let dropped: Vec<Entry> = std::mem::take(&mut *store.entries.borrow_mut())
        .into_values()
        .collect();
    for entry in dropped {
        stop(&entry.timer);
        let _ = lua.remove_registry_value(entry.function);
    }
    store.reported.borrow_mut().clear();
}

/// The callback errors a state reported (each once), for tests and
/// diagnostics.
pub fn reported_errors(lua: &Lua) -> Vec<String> {
    store(lua).map_or_else(Vec::new, |s| {
        s.reported.borrow().iter().map(|(_, m)| m.clone()).collect()
    })
}

/// How many timers a state keeps (for tests and diagnostics).
pub fn timer_count(lua: &Lua) -> usize {
    store(lua).map_or(0, |s| s.entries.borrow().len())
}

/// Fires a timer: calls its function, then drops a one-shot timer.
fn fire(lua: &Lua, id: u64) {
    let Some(store) = store(lua) else {
        return;
    };
    let (function, timer, repeat, timeout_ms) = {
        let entries = store.entries.borrow();
        let Some(entry) = entries.get(&id) else {
            return;
        };
        let Ok(function) = lua.registry_value::<Function>(&entry.function) else {
            return;
        };
        (
            function,
            entry.timer.clone(),
            entry.repeat,
            entry.timeout_ms,
        )
    };

    // re-arm first, so that `set_timeout` in the callback is not overwritten
    if repeat {
        timer.update_timeout(Some(Duration::from_millis(timeout_ms)));
    }

    if let Err(e) = protected_call::<()>(lua, &function, (), TIMEOUT_EVENT) {
        let message = format!("hyperwm.timer callback: {e}");
        if store.reported.borrow_mut().insert((id, message.clone())) {
            report_runtime_error(lua, &message);
        }
    }

    if !repeat {
        let entry = store.entries.borrow_mut().remove(&id);
        if let Some(entry) = entry {
            stop(&entry.timer);
            let _ = lua.remove_registry_value(entry.function);
        }
    }
}

/// A number argument in milliseconds.
fn millis(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(i) => Some(*i),
        Value::Number(n) => Some(*n as i64),
        _ => None,
    }
}

/// `hyperwm.timer(function, { timeout = ms, type = "oneshot" | "repeat" })`.
fn hyperwm_timer(lua: &Lua, (function, opts): (Value, Value)) -> LuaResult<Value> {
    let Value::Function(function) = function else {
        return Err(config_error(
            "hyperwm.timer: bad argument 1: expected a function",
        ));
    };
    let Value::Table(opts) = opts else {
        return Err(config_error(
            "hyperwm.timer: bad argument 2: expected a table { timeout, type }",
        ));
    };

    let Some(timeout_ms) = millis(&opts.get::<Value>("timeout")?) else {
        return Err(config_error(
            "hyperwm.timer: opts.timeout must be a number (ms)",
        ));
    };
    if timeout_ms <= 0 {
        return Err(config_error("hyperwm.timer: opts.timeout must be > 0"));
    }

    let repeat = match opts.get::<Value>("type")? {
        Value::String(s) if s.as_bytes() == b"repeat" => true,
        Value::String(s) if s.as_bytes() == b"oneshot" => false,
        _ => {
            return Err(config_error(
                "hyperwm.timer: opts.type must be \"repeat\" or \"oneshot\"",
            ));
        }
    };

    let store =
        store(lua).ok_or_else(|| config_error("hyperwm.timer: timers are not available here"))?;
    if !G_EVENT_LOOP_MANAGER.valid() {
        return Err(config_error("hyperwm.timer: the event loop is not running"));
    }

    let id = {
        let mut next = store.next.borrow_mut();
        *next += 1;
        *next
    };
    let weak = lua.weak();
    let timer = make_shared(EventLoopTimer::new(
        Some(Duration::from_millis(timeout_ms as u64)),
        Rc::new(move |_timer: Sp<EventLoopTimer>| {
            if let Some(lua) = weak.try_upgrade() {
                fire(&lua, id);
            }
        }),
    ));

    store.entries.borrow_mut().insert(
        id,
        Entry {
            timer: timer.clone(),
            function: lua.create_registry_value(function)?,
            repeat,
            timeout_ms: timeout_ms as u64,
        },
    );
    hyperwm_lua::engine::callback_registered(lua);
    G_EVENT_LOOP_MANAGER.pin().add_timer(timer);

    Ok(Value::UserData(lua.create_userdata(LuaTimer { id })?))
}

/// A timer object.
#[derive(Clone, Copy, Debug)]
pub struct LuaTimer {
    id: u64,
}

impl LuaTimer {
    /// The timer, while the state keeps it.
    fn timer(&self, lua: &Lua) -> Option<Sp<EventLoopTimer>> {
        store(lua).and_then(|s| s.entries.borrow().get(&self.id).map(|e| e.timer.clone()))
    }
}

impl UserData for LuaTimer {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("set_enabled", |lua, this, enabled: Value| {
            let Value::Boolean(enabled) = enabled else {
                return Err(config_error("Timer:set_enabled: expected a boolean"));
            };
            let Some(timer) = this.timer(lua) else {
                return Ok(());
            };
            if enabled {
                let timeout_ms = store(lua)
                    .and_then(|s| s.entries.borrow().get(&this.id).map(|e| e.timeout_ms))
                    .unwrap_or(1);
                timer.update_timeout(Some(Duration::from_millis(timeout_ms.max(1))));
            } else {
                timer.update_timeout(None);
            }
            Ok(())
        });
        methods.add_method("is_enabled", |lua, this, ()| {
            Ok(this.timer(lua).map(|t| t.armed()))
        });
        methods.add_method("set_timeout", |lua, this, timeout: Value| {
            let Some(timeout_ms) = millis(&timeout) else {
                return Err(config_error("Timer:set_timeout: expected a number (ms)"));
            };
            if timeout_ms < 1 {
                return Err(config_error(
                    "Timer:set_timeout: timeout must be greater or equal to 1ms",
                ));
            }
            let Some(timer) = this.timer(lua) else {
                return Ok(());
            };
            if let Some(s) = store(lua)
                && let Some(e) = s.entries.borrow_mut().get_mut(&this.id)
            {
                e.timeout_ms = timeout_ms as u64;
            }
            timer.update_timeout(Some(Duration::from_millis(timeout_ms as u64)));
            Ok(())
        });
        methods.add_method("cancel", |lua, this, ()| {
            let Some(s) = store(lua) else {
                return Ok(());
            };
            let entry = s.entries.borrow_mut().remove(&this.id);
            if let Some(entry) = entry {
                stop(&entry.timer);
                let _ = lua.remove_registry_value(entry.function);
            }
            Ok(())
        });
        methods.add_meta_function(
            MetaMethod::Eq,
            |_, (a, b): (mlua::AnyUserData, mlua::AnyUserData)| {
                Ok(match (a.borrow::<LuaTimer>(), b.borrow::<LuaTimer>()) {
                    (Ok(a), Ok(b)) => a.id == b.id,
                    _ => false,
                })
            },
        );
        methods.add_meta_method(MetaMethod::ToString, |lua, this, ()| {
            Ok(match this.timer(lua) {
                Some(t) => format!("hyperwm.Timer(0x{:x})", t.addr()),
                None => "hyperwm.Timer(expired)".to_string(),
            })
        });
        methods.add_meta_function(
            MetaMethod::NewIndex,
            |_, _: mlua::MultiValue| -> LuaResult<()> {
                Err(config_error("attempt to modify read-only hyperwm object"))
            },
        );
    }
}
