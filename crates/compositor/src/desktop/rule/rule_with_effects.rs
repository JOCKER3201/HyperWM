// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// `RuleWithEffects<E>` is the struct that a rule embeds beside its `RuleBase`; the rule implements `IRule::type_` with its rule type and wraps `add_effect`, `effects`, `effects_set` and `add_parsed_effect` as inherent methods. The `parse` argument of `add_effect` is the rule's own parser.
// `effects()` returns a copy of the list and `effects_set()` a copy of the set.

use std::collections::HashSet;

use hyperwm_utils::memory::Mut;

use super::effect::effect_container::EffectStorage;

/// What `RuleWithEffects` requires of an effect: its storage type, its value type and a key, a raw string and a value.
pub trait RuleEffect: Clone {
    /// The value type of the effect.
    type Value;

    /// `TEffect{.key = e, .raw = raw, .value = value}`.
    fn make(key: EffectStorage, raw: String, value: Self::Value) -> Self;
}

/// The data of a rule with effects.
pub struct RuleWithEffects<E: RuleEffect> {
    effects: Mut<Vec<E>>,
    effect_set: Mut<HashSet<EffectStorage>>,
}

impl<E: RuleEffect> Default for RuleWithEffects<E> {
    fn default() -> Self {
        Self {
            effects: Mut::new(Vec::new()),
            effect_set: Mut::new(HashSet::new()),
        }
    }
}

impl<E: RuleEffect> RuleWithEffects<E> {
    /// Creates the data (the name is the
    /// `RuleBase`'s).
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an effect with its result, parsed with the rule's
    /// parser.
    pub fn add_effect(
        &self,
        e: EffectStorage,
        result: &str,
        parse: impl FnOnce(EffectStorage, &str) -> Result<E::Value, String>,
    ) -> Result<(), String> {
        let parsed = parse(e, result)?;

        self.effects.push(E::make(e, result.to_string(), parsed));
        self.effect_set.with_mut(|s| s.insert(e));

        Ok(())
    }

    /// The effects.
    pub fn effects(&self) -> Vec<E> {
        self.effects.get()
    }

    /// The set of effects.
    pub fn effects_set(&self) -> HashSet<EffectStorage> {
        self.effect_set.get()
    }

    /// Adds an effect with an already parsed value and its raw string
    /// (protected).
    pub fn add_parsed_effect(
        &self,
        e: EffectStorage,
        value: E::Value,
        raw: String,
    ) -> Result<(), String> {
        self.effects.push(E::make(e, raw, value));
        self.effect_set.with_mut(|s| s.insert(e));

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct TestEffect {
        key: EffectStorage,
        raw: String,
        value: i64,
    }

    impl RuleEffect for TestEffect {
        type Value = i64;
        fn make(key: EffectStorage, raw: String, value: i64) -> Self {
            TestEffect { key, raw, value }
        }
    }

    fn parse(e: EffectStorage, s: &str) -> Result<i64, String> {
        s.parse::<i64>().map_err(|_| format!("effect {e}: bad {s}"))
    }

    #[test]
    fn effects_keep_their_order_and_the_set_their_keys() {
        let r: RuleWithEffects<TestEffect> = RuleWithEffects::new();
        assert!(r.effects().is_empty());
        r.add_effect(3, "1", parse).unwrap();
        r.add_effect(1, "2", parse).unwrap();
        r.add_effect(3, "4", parse).unwrap();
        assert_eq!(
            r.effects(),
            [
                TestEffect {
                    key: 3,
                    raw: "1".into(),
                    value: 1
                },
                TestEffect {
                    key: 1,
                    raw: "2".into(),
                    value: 2
                },
                TestEffect {
                    key: 3,
                    raw: "4".into(),
                    value: 4
                },
            ]
        );
        assert_eq!(r.effects_set(), HashSet::from([1, 3]));
    }

    #[test]
    fn a_parse_error_adds_nothing() {
        let r: RuleWithEffects<TestEffect> = RuleWithEffects::new();
        assert_eq!(
            r.add_effect(2, "x", parse),
            Err("effect 2: bad x".to_string())
        );
        assert!(r.effects().is_empty());
        assert!(r.effects_set().is_empty());
    }

    #[test]
    fn parsed_effects_skip_the_parser() {
        let r: RuleWithEffects<TestEffect> = RuleWithEffects::new();
        r.add_parsed_effect(5, 9, String::new()).unwrap();
        assert_eq!(r.effects()[0].value, 9);
        assert_eq!(r.effects()[0].raw, "");
        assert!(r.effects_set().contains(&5));
    }
}
