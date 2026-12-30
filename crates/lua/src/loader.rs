// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The layered loader of `hyperwm.lua` (docs/CONFIG.md): one generation is
//! one evaluation of every planned file in a fresh Lua state.
//!
//! The pipeline (spec 3.1):
//! 1. the caller builds the [`Plan`] (hypertk-luaconf through
//!    `hyperwm_config::luaconf::hyperwm_plan`: the packaged defaults of the
//!    mode, the user's modules from `99-` down to `00-`, the main file; safe
//!    mode leaves the user's files out);
//! 2. [`Engine::evaluate`] pre-checks the syntax of every file, then runs
//!    the files in ascending rank, each in its own environment over the
//!    read-only base, with the generation's `require` (helpers only from
//!    `lib/`, relative or absolute paths; never a planned file) and the time
//!    limits (1.5 s per file, 3 s per generation). What a file sets goes to
//!    its own record; `get_config` reads the staged values; `dispatch`,
//!    `exec_cmd` and deferred calls are queued with the file. A file that
//!    fails loses its record and its queue: it keeps the plain part of its
//!    last good record (`previous`) or is skipped. The result is a
//!    [`Pending`] generation; the live state is untouched;
//! 3. the caller applies the settled [`Generation`] to its managers
//!    (`Generation::scalars`, `Generation::assemble` with the host's list
//!    specs), then [`Engine::commit`] makes the new state live (the reset
//!    hooks retire the previous one) and returns the queued actions, which
//!    [`Engine::run_deferred`] runs.
//!
//! Only an internal failure (the state or the API cannot be made, a panic)
//! aborts the generation ([`LoadError`]); the previous one stays live.

use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::rc::{Rc, Weak};

use hypertk_luaconf::lua::{self as luaconf_lua, Budget, EnvKind};
use hypertk_luaconf::plan::{FileCheck, Plan, PlannedFile};
use hypertk_luaconf::report::ConfigError;
use hypertk_luaconf::stage::{Generation, Recorder};

use crate::engine::{Engine, State, error_message};
use crate::value::{CallbackId, Value};

/// At most this many non-fatal errors are listed per file and generation.
const MAX_ERRORS_PER_FILE: usize = 100;

/// An action a file queued while it was evaluated, run after the commit.
#[derive(Clone, Debug, PartialEq)]
pub enum DeferredAction {
    /// `hyperwm.dispatch(name, arg)`; `hyperwm.exec_cmd(command)` is the
    /// dispatcher `exec`.
    Dispatch { name: String, arg: String },
    /// A Lua function of the new state with arguments (an API module's
    /// side effect, such as a notification).
    Call {
        callback: CallbackId,
        args: Vec<Value>,
    },
}

/// A queued action and where it was queued.
#[derive(Clone, Debug, PartialEq)]
pub struct Deferred {
    pub action: DeferredAction,
    pub origin: hypertk_luaconf::stage::Origin,
}

/// Why a generation was aborted (the previous one stays live).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Lua code is running (a reload requested from Lua): evaluate once it
    /// returned.
    Busy,
    /// The state, the API or the base could not be made, or the
    /// evaluation panicked.
    Internal(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Busy => write!(
                f,
                "hyperwm.lua: the configuration cannot be loaded while Lua code runs"
            ),
            LoadError::Internal(m) => write!(f, "hyperwm.lua: generation aborted: {m}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// An evaluated generation whose state is not live yet. Not `Send`: it
/// holds the Lua state. Dropping it without [`Engine::commit`] discards the
/// state (the reset hooks retire it: its timers and layouts go).
pub struct Pending {
    /// The settled generation: file statuses, records, errors (plan errors,
    /// settle errors, then the non-fatal errors of the files).
    pub generation: Generation,
    /// The actions the files that settled `Ok` queued, in evaluation order.
    pub deferred: Vec<Deferred>,
    pub(crate) state: Rc<State>,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("generation", &self.generation)
            .field("deferred", &self.deferred)
            .finish_non_exhaustive()
    }
}

/// A committed generation: its state is live.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub generation: Generation,
    /// For [`Engine::run_deferred`].
    pub deferred: Vec<Deferred>,
}

/// The generation being evaluated in a state (the recorder of hypertk-luaconf
/// plus the queued actions and the non-fatal errors).
pub(crate) struct Evaluation {
    pub(crate) recorder: Recorder,
    current: Option<PlannedFile>,
    /// The current file's queue.
    queued: Vec<Deferred>,
    /// The queues of the files that ended well.
    deferred: Vec<Deferred>,
    errors: Vec<ConfigError>,
    listed: usize,
    unlisted: usize,
}

impl Evaluation {
    fn new(recorder: Recorder) -> Evaluation {
        Evaluation {
            recorder,
            current: None,
            queued: Vec::new(),
            deferred: Vec::new(),
            errors: Vec::new(),
            listed: 0,
            unlisted: 0,
        }
    }

    /// Whether a planned file is being evaluated.
    pub(crate) fn in_file(&self) -> bool {
        self.current.is_some()
    }

    pub(crate) fn current_file(&self) -> Option<&PlannedFile> {
        self.current.as_ref()
    }

    pub(crate) fn defer(&mut self, item: Deferred) {
        self.queued.push(item);
    }

    /// A non-fatal error of the current file (at most
    /// [`MAX_ERRORS_PER_FILE`] are listed; the rest are counted).
    pub(crate) fn report(&mut self, error: ConfigError) {
        if self.listed >= MAX_ERRORS_PER_FILE {
            self.unlisted += 1;
            return;
        }
        self.listed += 1;
        self.errors.push(error);
    }

    fn close_errors(&mut self) {
        let unlisted = std::mem::take(&mut self.unlisted);
        self.listed = 0;
        if unlisted > 0 {
            self.errors.push(ConfigError {
                file: self.current.as_ref().map(|f| f.path.clone()),
                line: None,
                message: format!(
                    "{unlisted} more error{} of this file not listed",
                    if unlisted == 1 { "" } else { "s" }
                ),
            });
        }
    }

    fn begin(&mut self, file: &PlannedFile) {
        self.current = Some(file.clone());
        self.queued.clear();
        self.recorder.begin_file(file);
    }

    fn end_ok(&mut self) {
        self.close_errors();
        self.current = None;
        self.deferred.append(&mut self.queued);
        self.recorder.end_file_ok();
    }

    fn end_failed(&mut self, error: ConfigError) {
        self.close_errors();
        self.current = None;
        self.queued.clear();
        self.recorder.end_file_failed(error);
    }
}

impl Engine {
    /// Evaluates one generation of `plan` in a fresh state (module
    /// documentation). `previous` is the generation the result replaces
    /// (`None` at startup): a file that fails reuses the plain part of its
    /// record there. The live state is untouched until [`Engine::commit`].
    pub fn evaluate(
        &self,
        plan: &Plan,
        previous: Option<&Generation>,
    ) -> Result<Pending, LoadError> {
        if self.is_running() {
            return Err(LoadError::Busy);
        }
        let outcome =
            std::panic::catch_unwind(AssertUnwindSafe(|| self.run_generation(plan, previous)));
        let result = match outcome {
            Ok(result) => result,
            Err(_) => Err(LoadError::Internal(
                "internal error: the evaluation panicked".into(),
            )),
        };
        if let Err(e) = &result {
            self.inner.host.log(&format!("[lua] {e}"));
        }
        result
    }

    /// Makes a pending generation's state live: the reset hooks retire the
    /// previous state (its handlers, timers and layouts), which is dropped.
    /// Returns the generation and the queued actions for
    /// [`Engine::run_deferred`].
    pub fn commit(&self, pending: Pending) -> Loaded {
        let Pending {
            generation,
            deferred,
            state,
        } = pending;
        self.make_live(state);
        Loaded {
            generation,
            deferred,
        }
    }

    /// [`Engine::evaluate`] and [`Engine::commit`] in one step (offline
    /// evaluation, tests).
    pub fn load(&self, plan: &Plan, previous: Option<&Generation>) -> Result<Loaded, LoadError> {
        let pending = self.evaluate(plan, previous)?;
        Ok(self.commit(pending))
    }

    fn run_generation(
        &self,
        plan: &Plan,
        previous: Option<&Generation>,
    ) -> Result<Pending, LoadError> {
        let internal =
            |e: mlua::Error| LoadError::Internal(format!("internal error: {}", error_message(&e)));
        let state = self.new_state(plan.locations.safe_mode).map_err(|e| {
            LoadError::Internal(format!(
                "cannot create the Lua state: {}",
                error_message(&e)
            ))
        })?;
        let lua = state.lua.clone();

        let weak: Weak<State> = Rc::downgrade(&state);
        let on_resolved: Rc<dyn Fn(&Path)> = Rc::new(move |path: &Path| {
            if let Some(state) = weak.upgrade()
                && let Some(evaluation) = state.evaluation.borrow_mut().as_mut()
            {
                evaluation.recorder.required(path.to_path_buf());
            }
        });
        let require = luaconf_lua::install_require(
            &lua,
            Rc::new(plan.clone()),
            EnvKind::Trusted,
            on_resolved,
        )
        .map_err(internal)?;
        *state.evaluation.borrow_mut() = Some(Evaluation::new(Recorder::new(
            plan,
            &self.inner.lists,
            previous,
        )));

        // Syntax pre-check of every file that may be evaluated.
        let prechecked: Vec<Option<Result<Vec<u8>, ConfigError>>> = plan
            .files
            .iter()
            .map(|file| match file.check {
                FileCheck::Refused(_) => None,
                _ => Some(luaconf_lua::precheck(&lua, file)),
            })
            .collect();

        let running = self.running().map_err(LoadError::Internal)?;
        let mut budget = Budget::new(&self.inner.limits.get());
        for (file, checked) in plan.files.iter().zip(prechecked) {
            let Some(checked) = checked else {
                continue;
            };
            with(&state, |e| e.begin(file));
            let result = match checked {
                Err(error) => Err(error),
                Ok(bytes) => {
                    let env = luaconf_lua::file_env(&lua, &state.base, EnvKind::Trusted)
                        .map_err(internal)?;
                    require.enter_file(file, &env);
                    let result = luaconf_lua::run_file(&lua, file, &bytes, env, Some(&mut budget));
                    // A submap left open by an error does not leak into
                    // the next file.
                    state.submap.replace((String::new(), String::new()));
                    result
                }
            };
            match result {
                Ok(()) => {
                    with(&state, Evaluation::end_ok);
                }
                Err(error) => {
                    self.inner.host.log(&format!("[lua] {error}"));
                    with(&state, |e| e.end_failed(error));
                }
            }
            // The file's garbage goes before the next file runs.
            lua.gc_collect().map_err(internal)?;
        }
        drop(running);
        drop(require);

        let evaluation =
            state.evaluation.borrow_mut().take().ok_or_else(|| {
                LoadError::Internal("internal error: the recorder is gone".into())
            })?;
        let Evaluation {
            recorder,
            deferred,
            errors,
            ..
        } = evaluation;
        let mut generation = recorder.finish();
        generation.errors.extend(errors);
        Ok(Pending {
            generation,
            deferred,
            state,
        })
    }
}

fn with<R>(state: &State, f: impl FnOnce(&mut Evaluation) -> R) -> Option<R> {
    state.evaluation.borrow_mut().as_mut().map(f)
}
