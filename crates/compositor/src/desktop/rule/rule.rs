// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// `IRule`'s data members are `RuleBase`, embedded by every rule (`rule_base()`); the protected constructor is `RuleBase::new`.
// A rule property is a `u32` with the `RULE_PROP_*` constants (masks are combined with bit arithmetic).
// The match engines are a `BTreeMap`: its iteration order is never observable (every match must pass).
// `matches_prop_string` and `matches_prop_bool` are the protected variants of `matches` that match a property against a string or a bool.
// `MATCH_PROP_STRINGS` and `RULE_ENGINES` are tables written in their sorted order; a test checks the order.

use std::collections::BTreeMap;
use std::time::Duration;

use hyperwm_utils::memory::{Castable, Mut, Up, make_unique};
use hyperwm_utils::upcast;

use super::match_engine::bool_match_engine::BoolMatchEngine;
use super::match_engine::int_match_engine::IntMatchEngine;
use super::match_engine::match_engine::{IMatchEngine, RuleMatchEngine};
use super::match_engine::regex_match_engine::RegexMatchEngine;
use super::match_engine::tag_match_engine::TagMatchEngine;
use super::match_engine::workspace_match_engine::WorkspaceMatchEngine;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::log;

/// The rule property.
pub type RuleProperty = u32;

pub const RULE_PROP_NONE: RuleProperty = 0;
pub const RULE_PROP_CLASS: RuleProperty = 1 << 0;
pub const RULE_PROP_TITLE: RuleProperty = 1 << 1;
pub const RULE_PROP_INITIAL_CLASS: RuleProperty = 1 << 2;
pub const RULE_PROP_INITIAL_TITLE: RuleProperty = 1 << 3;
pub const RULE_PROP_FLOATING: RuleProperty = 1 << 4;
pub const RULE_PROP_TAG: RuleProperty = 1 << 5;
pub const RULE_PROP_XWAYLAND: RuleProperty = 1 << 6;
pub const RULE_PROP_FULLSCREEN: RuleProperty = 1 << 7;
pub const RULE_PROP_PINNED: RuleProperty = 1 << 8;
pub const RULE_PROP_FOCUS: RuleProperty = 1 << 9;
pub const RULE_PROP_GROUP: RuleProperty = 1 << 10;
pub const RULE_PROP_MODAL: RuleProperty = 1 << 11;
pub const RULE_PROP_FULLSCREENSTATE_INTERNAL: RuleProperty = 1 << 12;
pub const RULE_PROP_FULLSCREENSTATE_CLIENT: RuleProperty = 1 << 13;
pub const RULE_PROP_ON_WORKSPACE: RuleProperty = 1 << 14;
pub const RULE_PROP_CONTENT: RuleProperty = 1 << 15;
pub const RULE_PROP_XDG_TAG: RuleProperty = 1 << 16;
pub const RULE_PROP_NAMESPACE: RuleProperty = 1 << 17;
pub const RULE_PROP_EXEC_TOKEN: RuleProperty = 1 << 18;
pub const RULE_PROP_EXEC_PID: RuleProperty = 1 << 19;
pub const RULE_PROP_ALL: RuleProperty = u32::MAX;

/// The rule type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuleType {
    Window = 0,
    Layer,
}

/// The property names, sorted by name.
const MATCH_PROP_STRINGS: &[(RuleProperty, &str)] = &[
    (RULE_PROP_CLASS, "class"),
    (RULE_PROP_CONTENT, "content"),
    (RULE_PROP_FLOATING, "float"),
    (RULE_PROP_FOCUS, "focus"),
    (RULE_PROP_FULLSCREEN, "fullscreen"),
    (RULE_PROP_FULLSCREENSTATE_CLIENT, "fullscreen_state_client"),
    (
        RULE_PROP_FULLSCREENSTATE_INTERNAL,
        "fullscreen_state_internal",
    ),
    (RULE_PROP_GROUP, "group"),
    (RULE_PROP_INITIAL_CLASS, "initial_class"),
    (RULE_PROP_INITIAL_TITLE, "initial_title"),
    (RULE_PROP_MODAL, "modal"),
    (RULE_PROP_NAMESPACE, "namespace"),
    (RULE_PROP_PINNED, "pin"),
    (RULE_PROP_TAG, "tag"),
    (RULE_PROP_TITLE, "title"),
    (RULE_PROP_ON_WORKSPACE, "workspace"),
    (RULE_PROP_XDG_TAG, "xdg_tag"),
    (RULE_PROP_XWAYLAND, "xwayland"),
];

/// The match engines of the properties, sorted by property.
const RULE_ENGINES: &[(RuleProperty, RuleMatchEngine)] = &[
    (RULE_PROP_CLASS, RuleMatchEngine::Regex),
    (RULE_PROP_TITLE, RuleMatchEngine::Regex),
    (RULE_PROP_INITIAL_CLASS, RuleMatchEngine::Regex),
    (RULE_PROP_INITIAL_TITLE, RuleMatchEngine::Regex),
    (RULE_PROP_FLOATING, RuleMatchEngine::Bool),
    (RULE_PROP_TAG, RuleMatchEngine::Tag),
    (RULE_PROP_XWAYLAND, RuleMatchEngine::Bool),
    (RULE_PROP_FULLSCREEN, RuleMatchEngine::Bool),
    (RULE_PROP_PINNED, RuleMatchEngine::Bool),
    (RULE_PROP_FOCUS, RuleMatchEngine::Bool),
    (RULE_PROP_GROUP, RuleMatchEngine::Bool),
    (RULE_PROP_MODAL, RuleMatchEngine::Bool),
    (RULE_PROP_FULLSCREENSTATE_INTERNAL, RuleMatchEngine::Int),
    (RULE_PROP_FULLSCREENSTATE_CLIENT, RuleMatchEngine::Int),
    (RULE_PROP_ON_WORKSPACE, RuleMatchEngine::Workspace),
    (RULE_PROP_CONTENT, RuleMatchEngine::Regex),
    (RULE_PROP_XDG_TAG, RuleMatchEngine::Regex),
    (RULE_PROP_NAMESPACE, RuleMatchEngine::Regex),
    (RULE_PROP_EXEC_TOKEN, RuleMatchEngine::Regex),
    (RULE_PROP_EXEC_PID, RuleMatchEngine::Int),
];

/// Every property name that can be matched.
pub fn all_match_prop_strings() -> Vec<&'static str> {
    MATCH_PROP_STRINGS.iter().map(|(_, s)| *s).collect()
}

/// The property of a property name.
pub fn match_prop_from_string(s: &str) -> Option<RuleProperty> {
    MATCH_PROP_STRINGS
        .binary_search_by(|(_, name)| (*name).cmp(s))
        .ok()
        .map(|i| MATCH_PROP_STRINGS[i].0)
}

/// The data of an exec rule.
#[derive(Clone, Debug, Default)]
pub struct ExecData {
    pub is_exec_rule: bool,
    pub is_exec_persistent: bool,
    pub token: String,
    pub pid: u64,
    pub expires_at: SteadyTp,
}

/// The data members of `IRule`.
pub struct RuleBase {
    /// The match engines.
    pub(crate) match_engines: Mut<BTreeMap<RuleProperty, Up<dyn IMatchEngine>>>,
    mask: Mut<RuleProperty>,
    name: String,
    enabled: Mut<bool>,
    exec_data: Mut<ExecData>,
}

impl RuleBase {
    /// Creates the rule with a name (empty by default).
    pub fn new(name: &str) -> Self {
        Self {
            match_engines: Mut::new(BTreeMap::new()),
            mask: Mut::new(0),
            name: name.to_string(),
            enabled: Mut::new(true),
            exec_data: Mut::new(ExecData::default()),
        }
    }
}

/// The rule.
pub trait IRule: Castable {
    fn rule_base(&self) -> &RuleBase;

    fn type_(&self) -> RuleType;

    fn get_properties_mask(&self) -> RuleProperty {
        self.rule_base().mask.get()
    }

    /// Never override.
    fn register_match(&self, p: RuleProperty, s: &str) {
        let Ok(idx) = RULE_ENGINES.binary_search_by(|(prop, _)| prop.cmp(&p)) else {
            log!(
                Err,
                "BUG THIS: IRule: RULE_ENGINES does not contain rule idx {}",
                p
            );
            return;
        };

        let engine: Up<dyn IMatchEngine> = match RULE_ENGINES[idx].1 {
            RuleMatchEngine::Regex => {
                upcast!(make_unique(RegexMatchEngine::new(s)), dyn IMatchEngine)
            }
            RuleMatchEngine::Bool => {
                upcast!(make_unique(BoolMatchEngine::new(s)), dyn IMatchEngine)
            }
            RuleMatchEngine::Int => upcast!(make_unique(IntMatchEngine::new(s)), dyn IMatchEngine),
            RuleMatchEngine::Workspace => {
                upcast!(make_unique(WorkspaceMatchEngine::new(s)), dyn IMatchEngine)
            }
            RuleMatchEngine::Tag => upcast!(make_unique(TagMatchEngine::new(s)), dyn IMatchEngine),
        };
        let base = self.rule_base();
        let old = base.match_engines.with_mut(|m| m.insert(p, engine));
        drop(old);

        base.mask.set(base.mask.get() | p);
    }

    /// Never override.
    fn set_enabled(&self, enable: bool) {
        self.rule_base().enabled.set(enable);
    }

    /// Never override.
    fn is_enabled(&self) -> bool {
        self.rule_base().enabled.get()
    }

    /// Marks the rule as an exec rule (`persistent` is false by default). Never override.
    fn mark_as_exec_rule(&self, token: &str, pid: u64, persistent: bool) {
        self.rule_base().exec_data.set(ExecData {
            is_exec_rule: true,
            is_exec_persistent: persistent,
            token: token.to_string(),
            pid,
            expires_at: steady_now() + Duration::from_secs(60),
        });
    }

    /// Never override.
    fn is_exec_rule(&self) -> bool {
        self.rule_base().exec_data.borrow().is_exec_rule
    }

    /// Never override.
    fn is_exec_persistent(&self) -> bool {
        self.rule_base().exec_data.borrow().is_exec_persistent
    }

    /// Never override.
    fn exec_expired(&self) -> bool {
        steady_now() > self.rule_base().exec_data.borrow().expires_at
    }

    /// Never override.
    fn exec_token(&self) -> String {
        self.rule_base().exec_data.borrow().token.clone()
    }

    /// Never override.
    fn name(&self) -> String {
        self.rule_base().name.clone()
    }

    /// Matches a property against a string (protected). Never override.
    fn matches_prop_string(&self, p: RuleProperty, s: &str) -> bool {
        if !self.has(p) {
            return false;
        }

        self.rule_base()
            .match_engines
            .with(|m| m[&p].match_string(s))
    }

    /// Matches a property against a bool (protected). Never override.
    fn matches_prop_bool(&self, p: RuleProperty, b: bool) -> bool {
        if !self.has(p) {
            return false;
        }

        self.rule_base().match_engines.with(|m| m[&p].match_bool(b))
    }

    /// `has` (protected). Never override.
    fn has(&self, p: RuleProperty) -> bool {
        self.rule_base().match_engines.with(|m| m.contains_key(&p))
    }

    /// Whether the rule can match: it has match engines and is enabled (protected). Never override.
    fn can_match(&self) -> bool {
        let base = self.rule_base();
        !base.match_engines.with(|m| m.is_empty()) && base.enabled.get()
    }
}

/// Test support: ages an exec rule (its expiry is private to this file).
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    /// Moves the rule's expiry `by` into the past.
    pub(crate) fn expire(rule: &hyperwm_utils::memory::Sp<dyn IRule>, by: Duration) {
        rule.rule_base().exec_data.borrow_mut().expires_at =
            steady_now() + Duration::from_secs(60) - by;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_utils::memory::Object;

    struct TestRule {
        base: RuleBase,
    }
    impl Object for TestRule {}
    hyperwm_utils::impl_castable!(TestRule: dyn IRule);
    impl IRule for TestRule {
        fn rule_base(&self) -> &RuleBase {
            &self.base
        }
        fn type_(&self) -> RuleType {
            RuleType::Window
        }
    }

    fn rule(name: &str) -> TestRule {
        TestRule {
            base: RuleBase::new(name),
        }
    }

    #[test]
    fn match_props_by_name() {
        assert_eq!(match_prop_from_string("class"), Some(RULE_PROP_CLASS));
        assert_eq!(
            match_prop_from_string("workspace"),
            Some(RULE_PROP_ON_WORKSPACE)
        );
        assert_eq!(
            match_prop_from_string("namespace"),
            Some(RULE_PROP_NAMESPACE)
        );
        assert_eq!(match_prop_from_string("float"), Some(RULE_PROP_FLOATING));
        assert_eq!(match_prop_from_string("pin"), Some(RULE_PROP_PINNED));
        assert_eq!(match_prop_from_string("exec_token"), None);
        assert_eq!(match_prop_from_string(""), None);
        assert_eq!(match_prop_from_string("zzz"), None);
        assert_eq!(all_match_prop_strings().len(), 18);
        let mut sorted = all_match_prop_strings();
        sorted.sort();
        assert_eq!(sorted, all_match_prop_strings());
    }

    #[test]
    fn rule_engines_are_sorted_and_cover_every_property() {
        let props: Vec<RuleProperty> = RULE_ENGINES.iter().map(|(p, _)| *p).collect();
        let mut sorted = props.clone();
        sorted.sort();
        assert_eq!(props, sorted);
        assert_eq!(props.len(), 20);
        for (p, _) in MATCH_PROP_STRINGS {
            assert!(props.contains(p));
        }
        assert!(props.contains(&RULE_PROP_EXEC_TOKEN));
        assert!(props.contains(&RULE_PROP_EXEC_PID));
    }

    #[test]
    fn register_match_builds_the_engine_of_the_property() {
        let r = rule("r");
        assert!(!r.can_match());
        r.register_match(RULE_PROP_CLASS, "^(kitty)$");
        r.register_match(RULE_PROP_FLOATING, "yes");
        r.register_match(RULE_PROP_FULLSCREENSTATE_CLIENT, "2");
        assert_eq!(
            r.get_properties_mask(),
            RULE_PROP_CLASS | RULE_PROP_FLOATING | RULE_PROP_FULLSCREENSTATE_CLIENT
        );
        assert!(r.can_match());
        assert!(r.has(RULE_PROP_CLASS));
        assert!(!r.has(RULE_PROP_TITLE));
        assert!(r.matches_prop_string(RULE_PROP_CLASS, "kitty"));
        assert!(!r.matches_prop_string(RULE_PROP_CLASS, "foot"));
        // the regex engine has no bool overload, the bool engine no string one
        assert!(!r.matches_prop_bool(RULE_PROP_CLASS, true));
        assert!(r.matches_prop_bool(RULE_PROP_FLOATING, true));
        assert!(!r.matches_prop_bool(RULE_PROP_FLOATING, false));
        assert!(!r.matches_prop_string(RULE_PROP_FLOATING, "yes"));
        // an absent property never matches
        assert!(!r.matches_prop_string(RULE_PROP_TITLE, ""));
        assert!(
            r.rule_base()
                .match_engines
                .with(|m| m[&RULE_PROP_FULLSCREENSTATE_CLIENT].match_int(2))
        );

        // a second registration replaces the engine
        r.register_match(RULE_PROP_CLASS, "foot");
        assert!(r.matches_prop_string(RULE_PROP_CLASS, "foot"));
        assert!(!r.matches_prop_string(RULE_PROP_CLASS, "kitty"));

        // a disabled rule cannot match
        r.set_enabled(false);
        assert!(!r.is_enabled());
        assert!(!r.can_match());
    }

    #[test]
    fn an_unknown_property_registers_nothing() {
        let r = rule("r");
        r.register_match(1 << 30, "x");
        assert_eq!(r.get_properties_mask(), RULE_PROP_NONE);
        assert!(!r.can_match());
    }

    #[test]
    fn exec_rules_expire_after_a_minute() {
        let r = rule("__exec_rule");
        assert_eq!(r.name(), "__exec_rule");
        assert!(!r.is_exec_rule());
        assert_eq!(r.exec_token(), "");
        r.mark_as_exec_rule("token", 42, false);
        assert!(r.is_exec_rule());
        assert!(!r.is_exec_persistent());
        assert_eq!(r.exec_token(), "token");
        assert!(!r.exec_expired());
        r.rule_base().exec_data.borrow_mut().expires_at = steady_now() - Duration::from_secs(1);
        assert!(r.exec_expired());
        r.mark_as_exec_rule("other", 1, true);
        assert!(r.is_exec_persistent());
        assert!(!r.exec_expired());
    }
}
