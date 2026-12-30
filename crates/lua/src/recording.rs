// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! A [`Host`] that keeps everything in memory: offline evaluation of
//! `hyperwm.lua` files without a compositor (tools that check a settings
//! file, the packaged defaults' tests, the engine's own tests).
//!
//! Options are checked against a hypertk-luaconf [`Catalogue`] (unknown
//! names are not options; `Any` keys accept every value) and, optionally,
//! by a checker function (HyperWM's own parsers). Lists are assembled with
//! the injected [`ListSpec`]s. After [`RecordingHost::apply`] (done by
//! [`RecordingHost::evaluate`]) the host holds the generation's effective
//! options and assembled lists; runtime calls (eval, callbacks) land in its
//! runtime record; dispatches are recorded, never run.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use hypertk_luaconf::catalogue::Catalogue;
use hypertk_luaconf::plan::Plan;
use hypertk_luaconf::stage::{Assembled, Generation, Resolved};

use crate::engine::Engine;
use crate::host::{Host, Identity, ListSpec, Origin, is_runtime};
use crate::loader::{Deferred, LoadError};
use crate::value::{KeyPath, Value, option_key, option_name};

/// An extra check of an option's value: `Err(reason)` refuses it.
pub type OptionChecker = Box<dyn Fn(&str, &Value) -> Result<(), String>>;
/// An extra check of a list entry: `Err(reason)` refuses it.
pub type EntryChecker = Box<dyn Fn(&str, &[(String, Value)]) -> Result<(), String>>;
/// Makes a dispatch fail: `f(name, arg)` returns the error, if any.
pub type DispatchFailure = Box<dyn Fn(&str, &str) -> Option<String>>;

/// A change made through the host's runtime layer (eval, callbacks).
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeChange {
    Option {
        name: String,
        value: Value,
        origin: Origin,
    },
    Entry {
        list: String,
        fields: Vec<(String, Value)>,
        origin: Origin,
    },
    Remove {
        list: String,
        identity: Identity,
        origin: Origin,
    },
    Reset {
        list: String,
        origin: Origin,
    },
}

/// What the host recorded.
#[derive(Clone, Debug, Default)]
pub struct Recorded {
    /// The effective file-layer options of the last applied generation, by
    /// option name (only options a file set).
    pub options: BTreeMap<String, Resolved>,
    /// The assembled lists of the last applied generation, by list name.
    pub lists: BTreeMap<String, Vec<Assembled>>,
    /// The actions the last applied generation queued.
    pub deferred: Vec<Deferred>,
    /// Runtime changes, in order.
    pub runtime: Vec<RuntimeChange>,
    /// Dispatcher calls (`name`, `arg`), in order.
    pub dispatches: Vec<(String, String)>,
    /// Errors of code run after the load.
    pub errors: Vec<String>,
    /// Log lines.
    pub log: Vec<String>,
}

/// The in-memory host.
pub struct RecordingHost {
    catalogue: Arc<Catalogue>,
    lists: Vec<ListSpec>,
    option_checker: Option<OptionChecker>,
    entry_checker: Option<EntryChecker>,
    dispatch_error: Option<DispatchFailure>,
    recorded: RefCell<Recorded>,
}

impl RecordingHost {
    /// A host whose options are the catalogue's keys and whose lists are
    /// `lists`.
    pub fn new(catalogue: Arc<Catalogue>, lists: Vec<ListSpec>) -> RecordingHost {
        RecordingHost {
            catalogue,
            lists,
            option_checker: None,
            entry_checker: None,
            dispatch_error: None,
            recorded: RefCell::new(Recorded::default()),
        }
    }

    /// Adds a check of option values after the catalogue's.
    pub fn with_option_checker(mut self, checker: OptionChecker) -> RecordingHost {
        self.option_checker = Some(checker);
        self
    }

    /// Adds a check of list entries (the identity is checked by the list
    /// spec anyway).
    pub fn with_entry_checker(mut self, checker: EntryChecker) -> RecordingHost {
        self.entry_checker = Some(checker);
        self
    }

    /// Makes dispatches fail: `f(name, arg)` returns the error, if any.
    pub fn with_dispatch_error(mut self, f: DispatchFailure) -> RecordingHost {
        self.dispatch_error = Some(f);
        self
    }

    /// The catalogue.
    pub fn catalogue(&self) -> &Arc<Catalogue> {
        &self.catalogue
    }

    /// Takes over a generation's effective options and assembled lists.
    pub fn apply(&self, generation: &Generation) {
        let mut recorded = self.recorded.borrow_mut();
        recorded.options = generation
            .scalars()
            .into_iter()
            .map(|(key, resolved)| (option_name(&key), resolved))
            .collect();
        recorded.lists = self
            .lists
            .iter()
            .map(|spec| (spec.name.to_string(), generation.assemble(spec)))
            .collect();
    }

    /// Evaluates one generation offline with a new engine on this host,
    /// commits it, applies it and keeps its queued actions (they are not
    /// run). Returns the generation.
    pub fn evaluate(
        self: &Rc<Self>,
        plan: &Plan,
        previous: Option<&Generation>,
    ) -> Result<Generation, LoadError> {
        let engine = Engine::new(self.clone());
        let loaded = engine.load(plan, previous)?;
        self.apply(&loaded.generation);
        self.recorded.borrow_mut().deferred = loaded.deferred;
        Ok(loaded.generation)
    }

    /// The effective value of an option: the last runtime value, else the
    /// applied generation's, else the built-in.
    pub fn option(&self, name: &str) -> Option<Value> {
        let key = option_key(name);
        let canonical = option_name(&key);
        let recorded = self.recorded.borrow();
        let runtime = recorded
            .runtime
            .iter()
            .rev()
            .find_map(|change| match change {
                RuntimeChange::Option { name, value, .. }
                    if option_name(&option_key(name)) == canonical =>
                {
                    Some(value.clone())
                }
                _ => None,
            });
        runtime
            .or_else(|| recorded.options.get(&canonical).map(|r| r.value.clone()))
            .or_else(|| self.catalogue.get(&key).map(|d| d.default.clone()))
    }

    /// The applied generation's assembled list (empty when unknown).
    pub fn list(&self, name: &str) -> Vec<Assembled> {
        let canonical = self
            .lists
            .iter()
            .find(|s| s.name == name || s.aliases.contains(&name))
            .map_or(name, |s| s.name);
        self.recorded
            .borrow()
            .lists
            .get(canonical)
            .cloned()
            .unwrap_or_default()
    }

    /// A copy of everything recorded.
    pub fn recorded(&self) -> Recorded {
        self.recorded.borrow().clone()
    }

    fn known(&self, name: &str) -> Option<KeyPath> {
        let key = option_key(name);
        self.catalogue.get(&key).map(|_| key)
    }
}

impl Host for RecordingHost {
    fn has_option(&self, name: &str) -> bool {
        self.known(name).is_some()
    }

    fn set_option(&self, name: &str, value: &Value, origin: &Origin) -> Result<(), String> {
        let key = self
            .known(name)
            .ok_or_else(|| format!("unknown option {name:?}"))?;
        if let Err(message) = self.catalogue.check(&key, value) {
            let prefix = format!("error setting '{key}': ");
            return Err(message
                .strip_prefix(&prefix)
                .map_or(message.clone(), str::to_string));
        }
        if let Some(checker) = &self.option_checker {
            checker(name, value)?;
        }
        if is_runtime(origin) {
            self.recorded
                .borrow_mut()
                .runtime
                .push(RuntimeChange::Option {
                    name: name.to_string(),
                    value: value.clone(),
                    origin: origin.clone(),
                });
        }
        Ok(())
    }

    fn get_option(&self, name: &str) -> Option<Value> {
        self.known(name)?;
        self.option(name)
    }

    fn option_default(&self, name: &str) -> Option<Value> {
        let key = self.known(name)?;
        self.catalogue.get(&key).map(|d| d.default.clone())
    }

    fn list_specs(&self) -> Vec<ListSpec> {
        self.lists.clone()
    }

    fn add_list_entry(
        &self,
        list: &str,
        fields: &[(String, Value)],
        origin: &Origin,
    ) -> Result<(), String> {
        if let Some(checker) = &self.entry_checker {
            checker(list, fields)?;
        }
        if is_runtime(origin) {
            self.recorded
                .borrow_mut()
                .runtime
                .push(RuntimeChange::Entry {
                    list: list.to_string(),
                    fields: fields.to_vec(),
                    origin: origin.clone(),
                });
        }
        Ok(())
    }

    fn remove_entries(
        &self,
        list: &str,
        identity: &Identity,
        origin: &Origin,
    ) -> Result<(), String> {
        self.recorded
            .borrow_mut()
            .runtime
            .push(RuntimeChange::Remove {
                list: list.to_string(),
                identity: identity.clone(),
                origin: origin.clone(),
            });
        Ok(())
    }

    fn reset_list(&self, list: &str, origin: &Origin) -> Result<(), String> {
        self.recorded
            .borrow_mut()
            .runtime
            .push(RuntimeChange::Reset {
                list: list.to_string(),
                origin: origin.clone(),
            });
        Ok(())
    }

    fn dispatch(&self, name: &str, arg: &str) -> Result<(), String> {
        self.recorded
            .borrow_mut()
            .dispatches
            .push((name.to_string(), arg.to_string()));
        match self.dispatch_error.as_ref().and_then(|f| f(name, arg)) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn config_error(&self, message: &str) {
        self.recorded.borrow_mut().errors.push(message.to_string());
    }

    fn log(&self, message: &str) {
        self.recorded.borrow_mut().log.push(message.to_string());
    }
}
