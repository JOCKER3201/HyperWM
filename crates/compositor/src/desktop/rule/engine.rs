// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// `unregister_rule_name` unregisters by name and `unregister_rule` by rule.
// `rules()` returns a copy of the list, so callers iterate a snapshot.
// `rule_engine()` is a thread-local created on first use (docs/CONVENTIONS.md, section 5).

use std::cell::RefCell;

use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

use crate::desktop::rule::rule::{IRule, RULE_PROP_ALL};
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::layer_surface;
use crate::desktop::view::window::window::valid_mapped;

/// The rule engine.
#[derive(Default)]
pub struct RuleEngine {
    rules: Mut<Vec<Sp<dyn IRule>>>,
}

impl Object for RuleEngine {}
hyperwm_utils::impl_castable!(RuleEngine);

impl RuleEngine {
    /// Registers a rule.
    pub fn register_rule(&self, rule: Sp<dyn IRule>) {
        self.rules.push(rule);
    }

    /// Unregisters a rule by name.
    pub fn unregister_rule_name(&self, name: &str) {
        if name.is_empty() {
            return;
        }

        self.rules.erase_if(|el| el.name() == name);
    }

    /// Unregisters a rule.
    pub fn unregister_rule(&self, rule: &Sp<dyn IRule>) {
        self.rules.erase_if(|el| el == rule);
        self.clean_exec_rules();
    }

    /// The clean exec rules.
    pub fn clean_exec_rules(&self) {
        self.rules
            .erase_if(|e| e.is_exec_rule() && e.exec_expired());
    }

    /// Updates the all rules.
    pub fn update_all_rules(&self) {
        self.clean_exec_rules();
        for w in window_state().windows() {
            if !valid_mapped(&w) || w.is_hidden() {
                continue;
            }

            w.rule_applicator.properties_changed(RULE_PROP_ALL);
        }
        for ls in layer_state().layers() {
            if !layer_surface::valid_mapped(&ls) {
                continue;
            }

            ls.rule_applicator.pin().properties_changed(RULE_PROP_ALL);
        }
    }

    /// Drops every rule except the exec rules that have not expired.
    pub fn clear_all_rules(&self) {
        self.rules
            .erase_if(|e| !e.is_exec_rule() || e.exec_expired());
    }

    /// The rules.
    pub fn rules(&self) -> Vec<Sp<dyn IRule>> {
        self.rules.get()
    }
}

thread_local! {
    static RULE_ENGINE: RefCell<Sp<RuleEngine>> = const { RefCell::new(Sp::null()) };
}

/// The rule engine.
pub fn rule_engine() -> Sp<RuleEngine> {
    RULE_ENGINE.with(|e| {
        let existing = e.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let made = make_shared(RuleEngine::default());
        *e.borrow_mut() = made.clone();
        made
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::rule::layer_rule::layer_rule::LayerRule;
    use crate::desktop::rule::window_rule::window_rule::WindowRule;
    use hyperwm_utils::upcast;
    use std::time::Duration;

    fn named(name: &str) -> Sp<dyn IRule> {
        upcast!(make_shared(WindowRule::new(name)), dyn IRule)
    }

    #[test]
    fn rules_register_in_order_and_unregister_by_name() {
        let e = RuleEngine::default();
        e.register_rule(named("a"));
        e.register_rule(upcast!(make_shared(LayerRule::new("b")), dyn IRule));
        e.register_rule(named("a"));
        e.register_rule(named(""));
        let names: Vec<String> = e.rules().iter().map(|r| r.name()).collect();
        assert_eq!(names, ["a", "b", "a", ""]);

        // an empty name removes nothing
        e.unregister_rule_name("");
        assert_eq!(e.rules().len(), 4);
        e.unregister_rule_name("a");
        let names: Vec<String> = e.rules().iter().map(|r| r.name()).collect();
        assert_eq!(names, ["b", ""]);

        let first = e.rules()[0].clone();
        e.unregister_rule(&first);
        assert_eq!(e.rules().len(), 1);
        assert_eq!(e.rules()[0].name(), "");
    }

    #[test]
    fn exec_rules_survive_a_clear_until_they_expire() {
        let e = RuleEngine::default();
        let exec = named("__exec_rule");
        exec.mark_as_exec_rule("t", 1, false);
        let expired = named("__exec_rule");
        expired.mark_as_exec_rule("u", 2, false);
        set_expired(&expired);
        e.register_rule(named("plain"));
        e.register_rule(exec.clone());
        e.register_rule(expired.clone());

        e.clear_all_rules();
        assert_eq!(e.rules().len(), 1);
        assert!(e.rules()[0] == exec);

        // cleaning keeps a live exec rule and plain rules, drops an expired one
        e.register_rule(expired.clone());
        e.register_rule(named("other"));
        e.clean_exec_rules();
        let tokens: Vec<String> = e.rules().iter().map(|r| r.exec_token()).collect();
        assert_eq!(tokens, ["t", ""]);

        // unregistering a rule also cleans the expired exec rules
        e.register_rule(expired);
        let other = e.rules()[1].clone();
        e.unregister_rule(&other);
        assert_eq!(e.rules().len(), 1);
    }

    fn set_expired(rule: &Sp<dyn IRule>) {
        crate::desktop::rule::rule::tests_support::expire(rule, Duration::from_secs(61));
    }

    #[test]
    fn update_all_rules_without_views_only_cleans() {
        let e = RuleEngine::default();
        let exec = named("__exec_rule");
        exec.mark_as_exec_rule("t", 1, false);
        set_expired(&exec);
        e.register_rule(exec);
        e.update_all_rules();
        assert!(e.rules().is_empty());
    }

    #[test]
    fn the_engine_is_one_per_thread() {
        let a = rule_engine();
        let b = rule_engine();
        assert!(a == b);
    }
}
