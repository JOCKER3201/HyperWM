// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The Lua API modules that use the compositor's state (docs/SCRIPTING.md section 6):
// their files live beside the engine in crates/lua/src, but the engine's crate
// cannot depend on the compositor (the compositor depends on it), so the
// compositor compiles them here as sibling modules, behind the feature
// `lua-api`. Inside them `hyperwm_compositor::...` resolves to this crate
// (`extern crate self` in lib.rs), siblings are `super::<module>`, the engine
// is `hyperwm_lua::...`. Each module exports `register(lua, api)`, which adds
// its part to the `hyperwm` table of every new state.

//! The compositor-side Lua API modules.

#[path = "../../../lua/src/events.rs"]
pub mod events;
#[path = "../../../lua/src/layout.rs"]
pub mod layout;
#[path = "../../../lua/src/notify.rs"]
pub mod notify;
#[path = "../../../lua/src/objects.rs"]
pub mod objects;
#[path = "../../../lua/src/query.rs"]
pub mod query;
#[path = "../../../lua/src/timer.rs"]
pub mod timer;

use std::rc::Rc;

use hyperwm_lua::Engine;

/// Adds the modules to the engine's `hyperwm` table, and their reset hooks:
/// when a generation's state replaces the live one (or a generation that is
/// not committed is dropped), the event handlers, timers and layouts of the
/// retiring state are unregistered; the layouts the new state's files
/// registered go into the workspace algorithm matcher once it is live.
pub fn register(engine: &Engine) {
    engine.add_extension(Rc::new(objects::register));
    engine.add_extension(Rc::new(query::register));
    engine.add_extension(Rc::new(events::register));
    engine.add_extension(Rc::new(notify::register));
    engine.add_extension(Rc::new(timer::register));
    engine.add_extension(Rc::new(layout::register));
    engine.add_reset_hook(Rc::new(events::reset));
    engine.add_reset_hook(Rc::new(timer::reset));
    engine.add_reset_hook(Rc::new(layout::reset));
    engine.add_live_hook(Rc::new(layout::go_live));
}
