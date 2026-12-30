// HyperWM (unit dispatchers): the dispatcher
// registry: a map from dispatcher name to a function taking the argument
// string, for binds, gestures, `hyperctl dispatch` and hyperwm-embed, with the
// implementations of `crate::config::shared::actions::config_actions` behind it.
//
// Contract (architect of the fleet Skeleton): the registry type, its methods
// and `registry()`; owner: dispatchers, which writes the bodies and the
// built-in table (`crate::config::dispatchers::builtins`).

use std::collections::BTreeMap;
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

use crate::shared_defs::DispatchResult;

/// A dispatcher: called with its argument string.
pub type DispatcherFn = Rc<dyn Fn(&str) -> DispatchResult>;

/// Who registered a dispatcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DispatcherOrigin {
    /// A built-in dispatcher of the classic syntax.
    Builtin,
    /// The embedded shell (dropped when the shell goes away or restarts).
    Shell,
}

/// The registry.
pub struct DispatcherRegistry {
    pub(crate) dispatchers: Mut<BTreeMap<String, (DispatcherFn, DispatcherOrigin)>>,
}

impl Object for DispatcherRegistry {}
hyperwm_utils::impl_castable!(DispatcherRegistry);

impl Default for DispatcherRegistry {
    fn default() -> Self {
        DispatcherRegistry {
            dispatchers: Mut::new(BTreeMap::new()),
        }
    }
}

impl DispatcherRegistry {
    /// Registers `f` under `name`; fails when the name is taken.
    pub fn register(
        &self,
        name: &str,
        f: DispatcherFn,
        origin: DispatcherOrigin,
    ) -> Result<(), String> {
        if self.dispatchers.borrow().contains_key(name) {
            return Err(format!("dispatcher \"{name}\" is already registered"));
        }
        self.dispatchers
            .borrow_mut()
            .insert(name.to_string(), (f, origin));
        Ok(())
    }

    /// Removes a dispatcher.
    pub fn unregister(&self, name: &str) -> Result<(), String> {
        // The closure drops after the borrow ends: it may own objects whose
        // destructors call back into the registry.
        let removed = self.dispatchers.borrow_mut().remove(name);
        match removed {
            Some(entry) => {
                drop(entry);
                Ok(())
            }
            None => Err(format!("dispatcher \"{name}\" is not registered")),
        }
    }

    /// Removes every dispatcher of `origin`.
    pub fn unregister_origin(&self, origin: DispatcherOrigin) {
        let removed: Vec<(String, (DispatcherFn, DispatcherOrigin))> = {
            let mut map = self.dispatchers.borrow_mut(); // leaf
            let names: Vec<String> = map
                .iter()
                .filter(|(_, (_, o))| *o == origin)
                .map(|(n, _)| n.clone())
                .collect();
            names
                .into_iter()
                .filter_map(|n| map.remove_entry(&n))
                .collect()
        };
        drop(removed);
    }

    /// Whether a dispatcher of that name exists.
    pub fn contains(&self, name: &str) -> bool {
        self.dispatchers.borrow().contains_key(name)
    }

    /// The origin of a dispatcher, `None` when there is none of that name.
    pub fn origin(&self, name: &str) -> Option<DispatcherOrigin> {
        self.dispatchers.borrow().get(name).map(|(_, o)| *o)
    }

    /// The names, sorted.
    pub fn names(&self) -> Vec<String> {
        self.dispatchers.borrow().keys().cloned().collect()
    }

    /// Runs a dispatcher by name with its argument string; an unknown name
    /// is an unsuccessful result with an "Invalid dispatcher" error. The function is
    /// cloned out of the map before it runs (it may register or remove
    /// dispatchers).
    pub fn dispatch(&self, name: &str, arg: &str) -> DispatchResult {
        let f = self.dispatchers.borrow().get(name).map(|(f, _)| f.clone());
        match f {
            Some(f) => f(arg),
            None => DispatchResult {
                success: false,
                error: format!("Invalid dispatcher, requested \"{name}\" does not exist"),
                ..Default::default()
            },
        }
    }
}

thread_local! {
    static REGISTRY: Sp<DispatcherRegistry> = make_shared(DispatcherRegistry::default());
}

/// The registry of this thread (the compositor's). The built-ins are
/// registered by `crate::config::dispatchers::builtins::register_builtins`
/// at startup.
pub fn registry() -> Sp<DispatcherRegistry> {
    REGISTRY.with(|r| r.clone())
}
