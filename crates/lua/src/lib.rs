// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Lua configuration and scripting for HyperWM (docs/CONFIG.md,
// docs/SCRIPTING.md): the layered `hyperwm.lua` files (the packaged
// defaults of the mode, the user's `hyperwm.lua.d/` modules and the main
// file), evaluated generation by generation in fresh Lua 5.5 states
// over hypertk-luaconf's plans and records (`loader`), and the code that
// hyperctl eval and repl send. The engine (`engine`) keeps the live state on
// the compositor's thread; the compositor implements `Host` (`host`), so this
// crate does not depend on it. The configuration side of the global table
// `hyperwm` is `api` with the dispatcher helpers of `dsp.lua`; `recording`
// is an in-memory host for offline evaluation.
//
// The files events.rs, query.rs, objects.rs, notify.rs, timer.rs and
// layout.rs in this directory (the rest of the API, docs/SCRIPTING.md section 6)
// are NOT modules of this crate: they use the compositor's state directly
// (`hyperwm_compositor::...`), and the compositor depends on this crate (it
// runs the engine: every generation of the configuration, hyperctl
// eval/repl, the `lua` dispatcher), so this crate cannot depend on the
// compositor. The compositor compiles them as siblings in
// `hyperwm_compositor::lua::bindings` (crates/compositor/src/lua/bindings.rs,
// `#[path]` modules, behind the compositor's default cargo feature
// `lua-api`), where `hyperwm_compositor::` paths resolve through
// `extern crate self as hyperwm_compositor`. Between them they refer to each
// other as `super::<module>`; they reach the engine as `hyperwm_lua::...`
// and add themselves to the `hyperwm` table through
// `hyperwm_lua::Engine::add_extension` (a `pub fn register(lua: &Lua, api:
// &Table) -> mlua::Result<()>` in each file is called by bindings.rs).

//! Lua configuration and scripting for HyperWM.

pub use hypertk_luaconf;
pub use mlua;

pub mod api;
pub mod engine;
pub mod host;
pub mod loader;
pub mod recording;
pub mod value;

pub use api::{LUA_DISPATCHER, lower_lua_action};
pub use engine::{Context, Engine, Extension, LiveHook, Reset, ResetHook};
pub use host::{Host, LIST_NAMES, Origin};
pub use loader::{Deferred, DeferredAction, LoadError, Loaded, Pending};
pub use recording::RecordingHost;
pub use value::{CallbackId, Value, ValueExt};
