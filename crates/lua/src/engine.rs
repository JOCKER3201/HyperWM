// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The engine: the live Lua state on the compositor's thread, `eval` and
//! `repl`, and the Lua functions the host calls back (binds, gestures,
//! handlers, timers).
//!
//! Every generation of `hyperwm.lua` is evaluated in a fresh state
//! (`crate::loader`); the commit makes that state the live one and drops
//! the previous one. Every state has:
//! - the `hyperwm` table, read-only to Lua code (adding a field is an
//!   error), with its extensions (the compositor's API modules);
//! - a read-only base: the standard libraries (mlua's safe set), `print`,
//!   `require` and `hyperwm`. Each file runs in its own environment over
//!   the base, so no global crosses files; `eval` and `repl` share one
//!   environment of their own;
//! - the Lua functions it handed to the host, by [`CallbackId`]. Ids are
//!   never reused, so an id of a replaced state finds nothing.
//!
//! Every call into Lua is protected: an error, a runaway loop (a watchdog
//! stops code that runs longer than its budget) or too deep a nesting of
//! callbacks becomes an error message, never a crash of the compositor.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hypertk_luaconf::lua::{self as luaconf_lua, BASE_READ_ONLY, EnvKind, Limits};
use hypertk_luaconf::plan::Rank;
use hypertk_luaconf::report::ConfigError;
use mlua::{Function, HookTriggers, Lua, RegistryKey, Table, VmState};

use crate::host::{Host, LayerKind, ListSpec, Origin};
use crate::loader::{Deferred, DeferredAction, Evaluation};
use crate::value::{CallbackId, KeyPath, Value};

/// The budget of `hyperctl eval` and `hyperctl repl`.
pub const TIMEOUT_EVAL: Duration = Duration::from_millis(250);
/// The budget of a bind's or a gesture's Lua function.
pub const TIMEOUT_CALLBACK: Duration = Duration::from_millis(100);
/// How many VM instructions run between two watchdog checks.
const WATCHDOG_INTERVAL: u32 = 10_000;
/// The deepest nesting of calls into Lua (a callback that dispatches a
/// callback ...).
pub const MAX_CALL_DEPTH: usize = 32;
/// The deepest nesting of tables converted for the host.
const MAX_VALUE_DEPTH: usize = 32;
/// Lua's status code of a syntax error (`LUA_ERRSYNTAX`), which the REPL
/// reply carries so that the client can ask for more input.
pub const LUA_ERRSYNTAX: i32 = 3;
/// The chunk name of `eval` and `repl` code.
const EVAL_CHUNK: &str = "=eval";

/// What a reset hook is told: the state it receives is being retired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reset {
    /// The state is replaced by a new generation's (or the engine is
    /// dropped): everything it registered goes.
    All,
}

/// A function that adds to the `hyperwm` table of a new state.
pub type Extension = Rc<dyn Fn(&Lua, &Table) -> mlua::Result<()>>;
/// A function called with a state that is being retired, before it is
/// dropped (it unregisters the state's handlers, timers and layouts).
pub type ResetHook = Rc<dyn Fn(&Lua, Reset)>;
/// A function called with a state that has just become live, after the
/// previous live state was retired (it registers what the state's files
/// staged while they were evaluated, such as layouts).
pub type LiveHook = Rc<dyn Fn(&Lua)>;

/// What `eval` collects while it runs.
#[derive(Default)]
struct Capture {
    prints: Vec<String>,
    errors: Vec<String>,
}

/// The engine-wide part.
pub(crate) struct Inner {
    pub(crate) host: Rc<dyn Host>,
    pub(crate) lists: Vec<ListSpec>,
    live: RefCell<Rc<State>>,
    next_callback: Cell<u64>,
    runtime_seq: Cell<u64>,
    depth: Cell<usize>,
    deadline: Cell<Option<(Instant, Duration)>>,
    capture: RefCell<Option<Capture>>,
    extensions: RefCell<Vec<Extension>>,
    reset_hooks: RefCell<Vec<ResetHook>>,
    live_hooks: RefCell<Vec<LiveHook>>,
    pub(crate) limits: Cell<Limits>,
    /// The engine itself (for the watchdog's hook).
    this: Weak<Inner>,
    /// The watchdog checks every instruction (its deadline passed).
    escalated: Cell<bool>,
}

/// One Lua state: the live one, or a generation being evaluated.
pub(crate) struct State {
    engine: Weak<Inner>,
    pub(crate) lua: Lua,
    /// The `hyperwm` table itself (Lua code sees a read-only proxy).
    api: Table,
    /// The read-only base of the files' environments.
    pub(crate) base: Table,
    /// The environment of `eval` and `repl`.
    eval_env: Table,
    callbacks: RefCell<BTreeMap<u64, RegistryKey>>,
    /// The submap and its reset submap of `hyperwm.define_submap`'s
    /// function while it runs.
    pub(crate) submap: RefCell<(String, String)>,
    /// The generation being evaluated in this state, until it is settled.
    pub(crate) evaluation: RefCell<Option<Evaluation>>,
    /// The reset hooks have seen this state.
    retired: Cell<bool>,
}

impl State {
    /// Runs the engine's reset hooks on this state, once: when it stops
    /// being live, or when a generation evaluated in it is discarded.
    fn retire(&self) {
        if self.retired.replace(true) {
            return;
        }
        let Some(inner) = self.engine.upgrade() else {
            return;
        };
        let hooks: Vec<ResetHook> = inner.reset_hooks.borrow().clone();
        for hook in hooks {
            hook(&self.lua, Reset::All);
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.retire();
    }
}

/// The engine. Cloning it gives another handle to the same engine.
#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Rc<Inner>,
}

/// The engine as the API functions see it (from the state's app data).
#[derive(Clone)]
pub struct Context {
    inner: Rc<Inner>,
    state: Rc<State>,
}

impl Context {
    /// The engine of a state, `None` for a state the engine does not own.
    pub fn of(lua: &Lua) -> Option<Context> {
        let weak = lua.app_data_ref::<Weak<State>>()?;
        let state = weak.upgrade()?;
        let inner = state.engine.upgrade()?;
        Some(Context { inner, state })
    }

    /// The host.
    pub fn host(&self) -> Rc<dyn Host> {
        self.inner.host.clone()
    }

    /// The engine (for protected calls of the API modules' callbacks).
    pub fn engine(&self) -> Engine {
        Engine {
            inner: self.inner.clone(),
        }
    }

    /// Whether a planned file of a generation is being evaluated in this
    /// state now (what the API records goes to the generation, dispatches
    /// are queued).
    pub fn is_evaluating(&self) -> bool {
        self.state
            .evaluation
            .borrow()
            .as_ref()
            .is_some_and(Evaluation::in_file)
    }

    /// The calling Lua code's file and line: the planned path for the code
    /// of the file being evaluated, a helper's real path for helper code,
    /// Lua's short name for other chunks (`eval`).
    fn position(&self, lua: &Lua) -> (PathBuf, Option<u32>) {
        let caller = luaconf_lua::caller(lua);
        let evaluation = self.state.evaluation.borrow();
        let current = evaluation.as_ref().and_then(Evaluation::current_file);
        match (caller, current) {
            (Some((path, line)), Some(file)) if path == file.real_path => (file.path.clone(), line),
            (Some((path, line)), _) => (path, line),
            (None, Some(file)) => (file.path.clone(), None),
            (None, None) => (PathBuf::from("eval"), None),
        }
    }

    /// The origin of a change the calling Lua code makes now: the file
    /// being evaluated (its rank and layer, the caller's file and line), or
    /// the runtime layer.
    pub fn origin(&self, lua: &Lua) -> Origin {
        let (path, line) = self.position(lua);
        if let Some(evaluation) = self.state.evaluation.borrow_mut().as_mut()
            && evaluation.in_file()
        {
            return evaluation.recorder.origin(&path, line);
        }
        let seq = self.inner.runtime_seq.get() + 1;
        self.inner.runtime_seq.set(seq);
        Origin {
            file: Arc::from(path.as_path()),
            line,
            kind: LayerKind::Runtime,
            rank: Rank::RUNTIME,
            seq,
        }
    }

    /// Runs `f` on the generation being evaluated, `None` outside one.
    pub(crate) fn with_evaluation<R>(&self, f: impl FnOnce(&mut Evaluation) -> R) -> Option<R> {
        let mut evaluation = self.state.evaluation.borrow_mut();
        match evaluation.as_mut() {
            Some(e) if e.in_file() => Some(f(e)),
            _ => None,
        }
    }

    /// The staged value of an option while a generation is evaluated: the
    /// latest write of the current file, else the strongest file so far;
    /// `None` when no file set it yet (the built-in applies) or outside a
    /// generation.
    pub fn staged(&self, key: &KeyPath) -> Option<Value> {
        self.with_evaluation(|e| e.recorder.staged(key).cloned())
            .flatten()
    }

    /// Counts an event handler or a timer that the current file registers
    /// (spec 3.1: a file that fails later keeps its last good record
    /// without them). Outside a generation it does nothing.
    pub fn callback_registered(&self) {
        self.with_evaluation(|e| e.recorder.callback_registered());
    }

    /// Queues an action of the current file for the commit; `false`
    /// outside a generation (the caller runs it at once).
    pub fn defer(&self, lua: &Lua, action: DeferredAction) -> bool {
        if !self.is_evaluating() {
            return false;
        }
        let origin = self.origin(lua);
        self.with_evaluation(|e| e.defer(Deferred { action, origin }))
            .is_some()
    }

    /// Queues a call of a Lua function with arguments for the commit (an
    /// API module's side effect made while a file is evaluated, such as a
    /// notification); `Ok(false)` outside a generation.
    pub fn defer_call(
        &self,
        lua: &Lua,
        function: Function,
        args: Vec<Value>,
    ) -> mlua::Result<bool> {
        if !self.is_evaluating() {
            return Ok(false);
        }
        let callback = self.register_callback(lua, function)?;
        Ok(self.defer(lua, DeferredAction::Call { callback, args }))
    }

    /// Reports an error of the configuration API with the position of the
    /// calling Lua code (`file:line: message`): into the generation's
    /// errors while a file is evaluated, into `eval`'s reply while it runs,
    /// else to the host.
    pub fn report_error(&self, lua: &Lua, message: &str) {
        let (path, line) = self.position(lua);
        let error = ConfigError {
            file: Some(path),
            line,
            message: message.to_string(),
        };
        if self.with_evaluation(|e| e.report(error.clone())).is_some() {
            return;
        }
        self.inner.report(&error.to_string());
    }

    /// Keeps a Lua function for the host and returns its id.
    pub fn register_callback(&self, lua: &Lua, f: Function) -> mlua::Result<CallbackId> {
        let key = lua.create_registry_value(f)?;
        let id = self.inner.next_callback.get() + 1;
        self.inner.next_callback.set(id);
        self.state.callbacks.borrow_mut().insert(id, key);
        Ok(CallbackId(id))
    }

    /// Converts a Lua value for the host; functions are kept as callbacks.
    pub fn to_host_value(&self, lua: &Lua, v: mlua::Value) -> Result<Value, String> {
        self.convert_value(lua, v, 0)
    }

    /// Writes a line printed by Lua: to the log, and into the reply while
    /// `eval` runs.
    pub fn print(&self, line: String) {
        self.inner.host.log(&format!("[lua] {line}"));
        if let Some(c) = self.inner.capture.borrow_mut().as_mut() {
            c.prints.push(line);
        }
    }

    /// The list spec of a list name or alias.
    pub fn list_spec(&self, name: &str) -> Option<&ListSpec> {
        self.inner.list_spec(name)
    }

    /// The submap that `hyperwm.define_submap`'s function binds into, and
    /// its reset submap (empty strings outside one).
    pub fn submap(&self) -> (String, String) {
        self.state.submap.borrow().clone()
    }

    /// Sets the submap of `hyperwm.define_submap` and returns the previous
    /// one.
    pub fn set_submap(&self, submap: (String, String)) -> (String, String) {
        self.state.submap.replace(submap)
    }

    fn convert_value(&self, lua: &Lua, v: mlua::Value, depth: usize) -> Result<Value, String> {
        if depth > MAX_VALUE_DEPTH {
            return Err("table nested too deeply (or a table that contains itself)".into());
        }
        Ok(match v {
            mlua::Value::Nil => Value::Nil,
            mlua::Value::Boolean(b) => Value::Bool(b),
            mlua::Value::Integer(i) => Value::Int(i),
            mlua::Value::Number(n) => Value::Float(n),
            mlua::Value::String(s) => Value::Str(s.to_string_lossy()),
            mlua::Value::Function(f) => Value::from(
                self.register_callback(lua, f)
                    .map_err(|e| error_message(&e))?,
            ),
            mlua::Value::Table(t) => {
                let len = t.raw_len();
                let mut pairs: Vec<(mlua::Value, mlua::Value)> = Vec::new();
                for pair in t.pairs::<mlua::Value, mlua::Value>() {
                    pairs.push(pair.map_err(|e| error_message(&e))?);
                }
                if len > 0 && pairs.len() == len {
                    let mut items = Vec::with_capacity(len);
                    for i in 1..=len {
                        let v: mlua::Value = t.raw_get(i).map_err(|e| error_message(&e))?;
                        items.push(self.convert_value(lua, v, depth + 1)?);
                    }
                    Value::List(items)
                } else {
                    let mut out = BTreeMap::new();
                    for (k, v) in pairs {
                        let key = match k {
                            mlua::Value::String(s) => s.to_string_lossy(),
                            other => {
                                return Err(format!(
                                    "table keys must be strings (or the table a list), got a {} key",
                                    other.type_name()
                                ));
                            }
                        };
                        out.insert(key, self.convert_value(lua, v, depth + 1)?);
                    }
                    Value::Map(out)
                }
            }
            other => return Err(format!("unsupported value of type {}", other.type_name())),
        })
    }
}

/// The position (`file:line`) of the Lua code that called the current Rust
/// function.
pub fn caller_position(lua: &Lua) -> Option<String> {
    let (path, line) = luaconf_lua::caller(lua)?;
    Some(match line {
        Some(l) => format!("{}:{l}", path.display()),
        None => path.display().to_string(),
    })
}

/// A message without the stack traceback Lua appends.
fn without_traceback(m: &str) -> String {
    match m.find("\nstack traceback:") {
        Some(i) => m[..i].to_string(),
        None => m.to_string(),
    }
}

/// The message of a Lua error without mlua's wrapping (the traceback of a
/// callback error, "runtime error: " prefixes).
pub fn error_message(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => error_message(cause),
        mlua::Error::RuntimeError(m) => without_traceback(m),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(m) => format!("out of memory: {m}"),
        mlua::Error::WithContext { context, cause } => {
            format!("{context}: {}", error_message(cause))
        }
        mlua::Error::BadArgument {
            to,
            pos,
            name,
            cause,
            ..
        } => {
            let func = to.as_deref().unwrap_or("?");
            let name = name
                .as_deref()
                .map(|n| format!(" '{n}'"))
                .unwrap_or_default();
            format!(
                "bad argument #{pos}{name} to '{func}': {}",
                error_message(cause)
            )
        }
        other => other.to_string(),
    }
}

impl Inner {
    fn report(&self, message: &str) {
        if let Some(c) = self.capture.borrow_mut().as_mut() {
            c.errors.push(message.to_string());
            return;
        }
        self.host.config_error(message);
    }

    pub(crate) fn list_spec(&self, name: &str) -> Option<&ListSpec> {
        self.lists
            .iter()
            .find(|s| s.name == name || s.aliases.contains(&name))
    }

    fn live(&self) -> Rc<State> {
        self.live.borrow().clone()
    }
}

/// Converts a host value to Lua. A [`Value::Function`] gives the function
/// the state keeps under that id (`nil` when there is none).
pub fn to_lua(lua: &Lua, v: &Value) -> mlua::Result<mlua::Value> {
    Ok(match v {
        Value::Nil => mlua::Value::Nil,
        Value::Bool(b) => mlua::Value::Boolean(*b),
        Value::Int(i) => mlua::Value::Integer(*i),
        Value::Float(f) => mlua::Value::Number(*f),
        Value::Str(s) => mlua::Value::String(lua.create_string(s)?),
        Value::List(items) => {
            let t = lua.create_table()?;
            for (i, item) in items.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, item)?)?;
            }
            mlua::Value::Table(t)
        }
        Value::Map(pairs) => {
            let t = lua.create_table()?;
            for (k, item) in pairs {
                t.raw_set(k.as_str(), to_lua(lua, item)?)?;
            }
            mlua::Value::Table(t)
        }
        Value::Function(id) => match Context::of(lua) {
            Some(ctx) => ctx
                .state
                .callback_function(lua, CallbackId(*id))
                .map_or(mlua::Value::Nil, mlua::Value::Function),
            None => mlua::Value::Nil,
        },
    })
}

impl State {
    fn callback_function(&self, lua: &Lua, id: CallbackId) -> Option<Function> {
        let callbacks = self.callbacks.borrow();
        let key = callbacks.get(&id.0)?;
        lua.registry_value::<Function>(key).ok()
    }
}

/// Guards one call into Lua: the nesting depth and the watchdog's deadline
/// (set by the outermost call).
struct CallGuard<'a> {
    inner: &'a Inner,
    outermost: bool,
}

impl<'a> CallGuard<'a> {
    fn enter(inner: &'a Inner, budget: Option<Duration>) -> Result<CallGuard<'a>, String> {
        let depth = inner.depth.get();
        if depth >= MAX_CALL_DEPTH {
            return Err(format!(
                "calls into Lua nested more than {MAX_CALL_DEPTH} deep"
            ));
        }
        inner.depth.set(depth + 1);
        let outermost = depth == 0;
        if outermost && let Some(budget) = budget {
            inner.deadline.set(Some((Instant::now() + budget, budget)));
        }
        Ok(CallGuard { inner, outermost })
    }
}

impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        self.inner.depth.set(self.inner.depth.get() - 1);
        if self.outermost {
            self.inner.deadline.set(None);
            if self.inner.escalated.replace(false) {
                let lua = self.inner.live().lua.clone();
                if let Err(e) = set_watchdog(&lua, self.inner.this.clone(), WATCHDOG_INTERVAL) {
                    self.inner.host.log(&format!(
                        "[lua] could not restore the watchdog: {}",
                        error_message(&e)
                    ));
                }
            }
        }
    }
}

/// Marks the engine as running Lua code for the length of a generation's
/// evaluation (its own time limits apply: [`Engine::set_limits`]).
pub(crate) struct RunningGuard<'a> {
    _call: CallGuard<'a>,
}

impl Engine {
    /// Creates the engine with a fresh state in which no file was
    /// evaluated (`eval` works before the first generation). The list
    /// specs come from [`Host::list_specs`].
    pub fn new(host: Rc<dyn Host>) -> Engine {
        let lists = host.list_specs();
        let inner = Rc::new_cyclic(|weak: &Weak<Inner>| {
            let state = build_state(weak, &host, &[], false)
                .unwrap_or_else(|e| panic!("cannot create the Lua state: {}", error_message(&e)));
            Inner {
                host,
                lists,
                live: RefCell::new(state),
                next_callback: Cell::new(0),
                runtime_seq: Cell::new(0),
                depth: Cell::new(0),
                deadline: Cell::new(None),
                capture: RefCell::new(None),
                extensions: RefCell::new(Vec::new()),
                reset_hooks: RefCell::new(Vec::new()),
                live_hooks: RefCell::new(Vec::new()),
                limits: Cell::new(Limits::HYPERWM),
                this: weak.clone(),
                escalated: Cell::new(false),
            }
        });
        let engine = Engine { inner };
        engine.install_watchdog(&engine.inner.live());
        engine
    }

    /// The live state (a handle; the state lives while a handle does).
    pub fn lua(&self) -> Lua {
        self.inner.live().lua.clone()
    }

    /// The time limits of a generation's evaluation (default
    /// [`Limits::HYPERWM`]: 1.5 s per file, 3 s per generation).
    pub fn set_limits(&self, limits: Limits) {
        self.inner.limits.set(limits);
    }

    /// The list specs the engine records entries with.
    pub fn list_specs(&self) -> &[ListSpec] {
        &self.inner.lists
    }

    /// Adds an extension of the `hyperwm` table: it runs now on the live
    /// state and again on every new state.
    pub fn add_extension(&self, extension: Extension) {
        let live = self.inner.live();
        if let Err(e) = extension(&live.lua, &live.api) {
            self.inner.host.log(&format!(
                "[lua] an API extension failed: {}",
                error_message(&e)
            ));
        }
        self.inner.extensions.borrow_mut().push(extension);
    }

    /// Adds a hook called with a state that is being retired: at every
    /// commit with the previous live state, and with the state of a
    /// generation that is dropped without a commit.
    pub fn add_reset_hook(&self, hook: ResetHook) {
        self.inner.reset_hooks.borrow_mut().push(hook);
    }

    /// Adds a hook called with a generation's state when it becomes live at
    /// a commit, after the reset hooks retired the previous live state: what
    /// the files staged during their evaluation (names the previous state
    /// may still hold, such as a layout's) is registered here.
    pub fn add_live_hook(&self, hook: LiveHook) {
        self.inner.live_hooks.borrow_mut().push(hook);
    }

    /// Whether Lua code is running now (a generation cannot be evaluated
    /// inside it: a reload requested from Lua must wait until it returns).
    pub fn is_running(&self) -> bool {
        self.inner.depth.get() > 0
    }

    /// How many Lua functions the live state keeps for the host.
    pub fn callback_count(&self) -> usize {
        self.inner.live().callbacks.borrow().len()
    }

    /// A fresh state for a generation, with the extensions applied.
    pub(crate) fn new_state(&self, safe_mode: bool) -> mlua::Result<Rc<State>> {
        let extensions: Vec<Extension> = self.inner.extensions.borrow().clone();
        build_state(
            &Rc::downgrade(&self.inner),
            &self.inner.host,
            &extensions,
            safe_mode,
        )
    }

    pub(crate) fn running(&self) -> Result<RunningGuard<'_>, String> {
        CallGuard::enter(&self.inner, None).map(|call| RunningGuard { _call: call })
    }

    /// Makes `state` the live one: its watchdog is set, the reset hooks
    /// see the previous state, which is then dropped.
    pub(crate) fn make_live(&self, state: Rc<State>) {
        state.evaluation.borrow_mut().take();
        self.install_watchdog(&state);
        let old = self.inner.live.replace(state.clone());
        old.retire();
        drop(old);
        let hooks: Vec<LiveHook> = self.inner.live_hooks.borrow().clone();
        for hook in hooks {
            hook(&state.lua);
        }
    }

    /// Sets the runtime watchdog (`eval`, callbacks) as the state's global
    /// hook; it replaces the time-limit hook of the evaluation.
    fn install_watchdog(&self, state: &State) {
        if let Err(e) = set_watchdog(&state.lua, Rc::downgrade(&self.inner), WATCHDOG_INTERVAL) {
            self.inner.host.log(&format!(
                "[lua] could not set the watchdog: {}",
                error_message(&e)
            ));
        }
    }

    /// Runs code for `hyperctl eval` (`repl` false) and `hyperctl repl`
    /// (`repl` true) in the live state and returns the reply: the lines
    /// printed and the values returned (tab-separated), `ok` when there are
    /// none, `error: <message>` for an error. An expression is evaluated as
    /// `return <code>`. A syntax error is `error: 3 <message>`; a message
    /// that ends in `<eof>` tells the REPL client that the input is
    /// incomplete. Globals that `eval` code sets stay for later `eval`
    /// calls until the next generation is committed.
    pub fn eval(&self, code: &str, repl: bool) -> String {
        let _ = repl;
        let state = self.inner.live();
        let lua = state.lua.clone();
        let env = state.eval_env.clone();

        let as_expression = if code.trim_start().starts_with("return") {
            None
        } else {
            lua.load(format!("return {code};"))
                .set_name(EVAL_CHUNK)
                .set_environment(env.clone())
                .into_function()
                .ok()
        };
        let function = match as_expression {
            Some(f) => f,
            None => match lua
                .load(code)
                .set_name(EVAL_CHUNK)
                .set_environment(env)
                .into_function()
            {
                Ok(f) => f,
                Err(e) => return format!("error: {LUA_ERRSYNTAX} {}", error_message(&e)),
            },
        };

        let guard = match CallGuard::enter(&self.inner, Some(TIMEOUT_EVAL)) {
            Ok(g) => g,
            Err(e) => return format!("error: {e}"),
        };
        let previous = self.inner.capture.replace(Some(Capture::default()));
        let result = function.call::<mlua::MultiValue>(());
        let capture = self.inner.capture.replace(previous).unwrap_or_default();
        drop(guard);

        let values = match result {
            Ok(values) => values,
            Err(e) => return format!("error: {}", error_message(&e)),
        };

        let mut lines = capture.prints;
        if !values.is_empty() {
            let parts: Vec<String> = values
                .iter()
                .map(|v| match v.to_string() {
                    Ok(s) => s,
                    Err(_) => format!("<{}>", v.type_name()),
                })
                .collect();
            lines.push(parts.join("\t"));
        }
        for e in capture.errors {
            lines.push(format!("error: {e}"));
        }
        if lines.is_empty() {
            return "ok".to_string();
        }
        lines.join("\n")
    }

    /// Calls a Lua function the live state keeps (a bind's or a gesture's
    /// action) without arguments.
    pub fn call_callback(&self, id: CallbackId) -> Result<(), String> {
        self.call_function(id, &[], TIMEOUT_CALLBACK).map(|_| ())
    }

    /// Calls a Lua function the live state keeps with arguments and
    /// returns its results.
    pub fn call_function(
        &self,
        id: CallbackId,
        args: &[Value],
        budget: Duration,
    ) -> Result<Vec<Value>, String> {
        let state = self.inner.live();
        let lua = state.lua.clone();
        let function = state
            .callback_function(&lua, id)
            .ok_or_else(|| format!("Lua function {id} does not exist (any more)"))?;
        let mut lua_args = mlua::MultiValue::new();
        for a in args {
            lua_args.push_back(to_lua(&lua, a).map_err(|e| error_message(&e))?);
        }
        let _guard = CallGuard::enter(&self.inner, Some(budget))?;
        let results = function
            .call::<mlua::MultiValue>(lua_args)
            .map_err(|e| error_message(&e))?;
        let ctx = Context {
            inner: self.inner.clone(),
            state,
        };
        let mut out = Vec::with_capacity(results.len());
        for v in results {
            out.push(ctx.convert_value(&lua, v, 0)?);
        }
        Ok(out)
    }

    /// Calls a Lua function with the engine's protection (depth, watchdog);
    /// for the API modules' callbacks (events, timers).
    pub fn protected_call<R: mlua::FromLuaMulti>(
        &self,
        function: &Function,
        args: impl mlua::IntoLuaMulti,
        budget: Duration,
    ) -> Result<R, String> {
        let _guard = CallGuard::enter(&self.inner, Some(budget))?;
        function.call::<R>(args).map_err(|e| error_message(&e))
    }

    /// Runs the actions that the files of a committed generation queued
    /// (`dispatch`, `exec_cmd`, deferred calls), in order, and returns the
    /// errors (`file:line: message`).
    pub fn run_deferred(&self, deferred: &[Deferred]) -> Vec<String> {
        let mut errors = Vec::new();
        for item in deferred {
            let result = match &item.action {
                DeferredAction::Dispatch { name, arg } => self
                    .inner
                    .host
                    .dispatch(name, arg)
                    .map_err(|e| format!("hyperwm.dispatch: {e}")),
                DeferredAction::Call { callback, args } => self
                    .call_function(*callback, args, TIMEOUT_CALLBACK)
                    .map(|_| ()),
            };
            if let Err(e) = result {
                let error = ConfigError {
                    file: Some(item.origin.file.to_path_buf()),
                    line: item.origin.line,
                    message: e,
                };
                errors.push(error.to_string());
            }
        }
        errors
    }
}

/// Builds a state: the safe standard libraries with `package.path` and
/// `cpath` emptied (hypertk-luaconf's trusted state), `print`, the
/// `hyperwm` table with `hyperwm.dsp` and the extensions, then the
/// read-only views.
fn build_state(
    engine: &Weak<Inner>,
    host: &Rc<dyn Host>,
    extensions: &[Extension],
    safe_mode: bool,
) -> mlua::Result<Rc<State>> {
    let lua = luaconf_lua::new_state(EnvKind::Trusted, &Limits::HYPERWM)?;
    let api = crate::api::create(&lua, safe_mode)?;
    let globals = lua.globals();
    globals.raw_set("hyperwm", api.clone())?;
    crate::api::run_prelude(&lua)?;
    for extension in extensions {
        if let Err(e) = extension(&lua, &api) {
            host.log(&format!(
                "[lua] an API extension failed: {}",
                error_message(&e)
            ));
        }
    }
    freeze_nested(&lua, &api, "hyperwm", 0)?;
    let proxy = luaconf_lua::read_only(&lua, api.clone(), "hyperwm")?;
    globals.raw_set("hyperwm", proxy)?;
    let base = luaconf_lua::read_only(&lua, globals, BASE_READ_ONLY)?;
    let eval_env = luaconf_lua::file_env(&lua, &base, EnvKind::Trusted)?;
    let state = Rc::new(State {
        engine: engine.clone(),
        lua,
        api,
        base,
        eval_env,
        callbacks: RefCell::new(BTreeMap::new()),
        submap: RefCell::new((String::new(), String::new())),
        evaluation: RefCell::new(None),
        retired: Cell::new(false),
    });
    state.lua.set_app_data(Rc::downgrade(&state));
    Ok(state)
}

/// Sets the runtime watchdog as the state's global hook, checking every
/// `interval` instructions. Once the outermost call's deadline has passed
/// it stops the code and from then on checks every instruction until that
/// call returns (`CallGuard` restores the interval): otherwise `pcall` in a
/// loop would catch each stop and the code would run on for ever.
fn set_watchdog(lua: &Lua, weak: Weak<Inner>, interval: u32) -> mlua::Result<()> {
    lua.set_global_hook(
        HookTriggers::new().every_nth_instruction(interval),
        move |lua, debug| {
            let Some(inner) = weak.upgrade() else {
                return Ok(VmState::Continue);
            };
            let Some((deadline, budget)) = inner.deadline.get() else {
                return Ok(VmState::Continue);
            };
            if Instant::now() <= deadline {
                return Ok(VmState::Continue);
            }
            if !inner.escalated.replace(true) {
                set_watchdog(lua, weak.clone(), 1)?;
            }
            let src = debug.source();
            let name = match src.source.as_deref() {
                Some(s) if s.starts_with('@') => Some(s[1..].to_string()),
                _ => src.short_src.as_deref().map(str::to_string),
            };
            let pos = match (name, debug.current_line()) {
                (Some(s), Some(l)) => format!("{s}:{l}: "),
                (Some(s), None) => format!("{s}: "),
                _ => String::new(),
            };
            Err(mlua::Error::RuntimeError(format!(
                "{pos}stopped: the code ran longer than {} ms",
                budget.as_millis()
            )))
        },
    )
}

/// Replaces every table inside the `hyperwm` table (`hyperwm.dsp`,
/// `hyperwm.notification`, ...) with a read-only view, depth first, so that
/// no file can leave a value in the API for the files after it (spec 2.2).
/// Rust code keeps the tables themselves; their metatables still apply
/// behind the views.
fn freeze_nested(lua: &Lua, table: &Table, path: &str, depth: usize) -> mlua::Result<()> {
    if depth >= MAX_VALUE_DEPTH {
        return Ok(());
    }
    let mut nested: Vec<(mlua::Value, Table)> = Vec::new();
    for pair in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair?;
        if let mlua::Value::Table(inner) = value
            && !inner.metatable().is_some_and(|meta| {
                meta.raw_get::<mlua::Value>("__metatable")
                    .is_ok_and(|v| !v.is_nil())
            })
        {
            nested.push((key, inner));
        }
    }
    for (key, inner) in nested {
        let name = match &key {
            mlua::Value::String(s) => format!("{path}.{}", s.to_string_lossy()),
            _ => format!("{path}[...]"),
        };
        freeze_nested(lua, &inner, &name, depth + 1)?;
        let callable = inner
            .metatable()
            .is_some_and(|meta| meta.raw_get::<Function>("__call").is_ok());
        let proxy = luaconf_lua::read_only(lua, inner.clone(), &name)?;
        if callable && let Some(meta) = proxy.metatable() {
            // A callable table (`hyperwm.dsp.workspace(5)`) stays callable.
            let forward: Function = lua
                .load(CALL_FORWARD)
                .set_name("=hyperwm.api")
                .call(inner)?;
            meta.raw_set("__call", forward)?;
        }
        table.raw_set(key, proxy)?;
    }
    Ok(())
}

/// Forwards a call of a read-only view to the callable table behind it.
const CALL_FORWARD: &str = "local inner = ...\nreturn function(_, ...) return inner(...) end\n";

/// The submap that `hyperwm.define_submap`'s function binds into, and its
/// reset submap (empty strings outside one).
pub fn current_submap(lua: &Lua) -> (String, String) {
    Context::of(lua).map_or_else(Default::default, |c| c.submap())
}

/// Sets the submap of `hyperwm.define_submap` and returns the previous one.
pub fn set_submap(lua: &Lua, submap: (String, String)) -> (String, String) {
    match Context::of(lua) {
        Some(c) => c.set_submap(submap),
        None => Default::default(),
    }
}

/// Counts an event handler or a timer that the file being evaluated
/// registers (for the API modules; nothing outside a generation).
pub fn callback_registered(lua: &Lua) {
    if let Some(ctx) = Context::of(lua) {
        ctx.callback_registered();
    }
}

/// Whether the state is evaluating a planned file now (for the API
/// modules: their side effects must be deferred, [`Context::defer_call`]).
pub fn is_evaluating(lua: &Lua) -> bool {
    Context::of(lua).is_some_and(|c| c.is_evaluating())
}
