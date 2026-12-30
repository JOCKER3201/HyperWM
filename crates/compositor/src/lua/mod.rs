// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Lua in the compositor (docs/CONFIG.md, docs/SCRIPTING.md): the engine of
// hyperwm-lua on the compositor's thread, which the configuration manager
// drives generation by generation (crate::config::manager), `hyperctl eval`
// and `hyperctl repl`, and the `lua` dispatcher that runs the Lua functions
// of binds and gestures.

//! Lua: the engine's hook-up in the compositor.

pub mod host;

#[cfg(feature = "lua-api")]
pub mod bindings;

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_lua::{CallbackId, Engine, LUA_DISPATCHER};

use crate::config::dispatchers::registry::{DispatcherOrigin, registry as dispatcher_registry};
use crate::log;
use crate::shared_defs::DispatchResult;

use self::host::CompositorHost;

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

/// The engine of this thread, created on first use (with the `lua`
/// dispatcher and the API modules).
pub fn engine() -> Engine {
    if let Some(e) = ENGINE.with(|e| e.borrow().clone()) {
        return e;
    }
    let engine = Engine::new(Rc::new(CompositorHost));
    #[cfg(feature = "lua-api")]
    bindings::register(&engine);
    ENGINE.with(|e| *e.borrow_mut() = Some(engine.clone()));
    register_lua_dispatcher();
    engine
}

/// Drops the engine of this thread (tests).
pub fn reset_engine() {
    let old = ENGINE.with(|e| e.borrow_mut().take());
    drop(old);
}

/// Registers the dispatcher that runs a Lua function by its id (binds and
/// gestures whose action is a Lua function).
pub fn register_lua_dispatcher() {
    let registry = dispatcher_registry();
    if registry.contains(LUA_DISPATCHER) {
        return;
    }
    let f = Rc::new(|arg: &str| -> DispatchResult {
        let Some(id) = CallbackId::parse(arg) else {
            return DispatchResult {
                success: false,
                error: format!("lua: expected the id of a Lua function, got {arg:?}"),
                ..Default::default()
            };
        };
        match engine().call_callback(id) {
            Ok(()) => DispatchResult::default(),
            Err(e) => {
                log!(Err, "[lua] {}", e);
                DispatchResult {
                    success: false,
                    error: e,
                    ..Default::default()
                }
            }
        }
    });
    if let Err(e) = registry.register(LUA_DISPATCHER, f, DispatcherOrigin::Builtin) {
        log!(Err, "[lua] {}", e);
    }
}

/// `hyperctl eval <code>` (`repl` false) and `hyperctl repl <code>`: runs
/// the code in the engine's live state and returns the reply.
pub fn eval(code: &str, repl: bool) -> String {
    engine().eval(code, repl)
}
