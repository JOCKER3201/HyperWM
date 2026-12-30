// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// Written by config-manager (fleet Skeleton), because the rule lists resolve
// effect names through it; unit rules keeps it.
//
// One struct over `u16` (the storage type of both effect enums) serves both containers; `get` looks up by name and `get_name` by index.

use hyperwm_utils::memory::{Mut, Object};

/// The storage type of the effect enums.
pub type EffectStorage = u16;

/// The effect container.
pub struct EffectContainer {
    keys: Mut<Vec<String>>,
    original_size: usize,
}

impl Object for EffectContainer {}
hyperwm_utils::impl_castable!(EffectContainer);

/// `DEFAULT_MISSING_KEY`.
pub const DEFAULT_MISSING_KEY: &str = "";

impl EffectContainer {
    pub fn new(default_keys: Vec<String>) -> Self {
        let original_size = default_keys.len();
        Self {
            keys: Mut::new(default_keys),
            original_size,
        }
    }

    pub fn register_effect(&self, name: String) -> EffectStorage {
        if self.keys.len() >= EffectStorage::MAX as usize {
            return 0;
        }
        if let Some(i) = self.keys.position(|k| *k == name) {
            return i as EffectStorage;
        }
        self.keys.push(name);
        (self.keys.len() - 1) as EffectStorage
    }

    pub fn unregister_effect(&self, id: EffectStorage) {
        if id as usize >= self.keys.len() {
            return;
        }

        self.keys.borrow_mut()[id as usize] = DEFAULT_MISSING_KEY.to_string();
    }

    pub fn unregister_effect_name(&self, name: &str) {
        self.keys.with_mut(|keys| {
            if let Some(k) = keys.iter_mut().find(|k| *k == name) {
                *k = DEFAULT_MISSING_KEY.to_string();
            }
        });
    }

    /// The name.
    pub fn get_name(&self, idx: EffectStorage) -> String {
        self.keys
            .with(|k| k.get(idx as usize).cloned())
            .unwrap_or_else(|| DEFAULT_MISSING_KEY.to_string())
    }

    /// Looks an effect up by name.
    pub fn get(&self, s: &str) -> Option<EffectStorage> {
        self.keys.position(|k| k == s).map(|i| i as EffectStorage)
    }

    pub fn all_effect_strings(&self) -> Vec<String> {
        self.keys.get()
    }

    /// whether the effect has been added dynamically as opposed to at construction.
    pub fn is_effect_dynamic(&self, i: EffectStorage) -> bool {
        i as usize >= self.original_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container() -> EffectContainer {
        EffectContainer::new(vec!["__none".into(), "a".into(), "b".into()])
    }

    #[test]
    fn static_keys_resolve_both_ways() {
        let c = container();
        assert_eq!(c.get("a"), Some(1));
        assert_eq!(c.get("b"), Some(2));
        assert_eq!(c.get("c"), None);
        assert_eq!(c.get_name(1), "a");
        assert_eq!(c.get_name(7), DEFAULT_MISSING_KEY);
        assert!(!c.is_effect_dynamic(2));
        assert_eq!(c.all_effect_strings(), ["__none", "a", "b"]);
    }

    #[test]
    fn dynamic_registration_reuses_known_names() {
        let c = container();
        let id = c.register_effect("plugin".into());
        assert_eq!(id, 3);
        assert!(c.is_effect_dynamic(id));
        assert_eq!(c.register_effect("plugin".into()), 3);
        assert_eq!(c.register_effect("a".into()), 1);
        assert_eq!(c.get("plugin"), Some(3));
    }

    #[test]
    fn unregistering_blanks_the_key() {
        let c = container();
        let id = c.register_effect("plugin".into());
        c.unregister_effect(id);
        assert_eq!(c.get_name(id), DEFAULT_MISSING_KEY);
        assert_eq!(c.get("plugin"), None);
        // out of range ids are ignored
        c.unregister_effect(99);
        c.unregister_effect_name("b");
        assert_eq!(c.get("b"), None);
        assert_eq!(c.get_name(2), "");
        // the blank key is found by the empty name (a linear search)
        assert_eq!(c.get(""), Some(2));
        // only the first equal key is blanked
        c.unregister_effect_name("missing");
        assert_eq!(c.get("a"), Some(1));
    }
}
