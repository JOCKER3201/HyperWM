// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// `LayerRule` embeds `RuleBase` and `RuleWithEffects<LayerRuleEffect>` (docs: rule_with_effects.rs).
// `LayerRuleEffectValue` is an enum; reading another alternative than the one it holds is an error: the `as_*` accessors panic with that message.

use std::collections::HashSet;

use hyperwm_utils::memory::Object;
use hyperwm_utils::string::numeric::{NumericParseResult, str_to_number};

use super::layer_rule_effect_container::*;
use crate::desktop::desktop_types::LayerSurfaceSp;
use crate::desktop::rule::effect::effect_container::EffectStorage;
use crate::desktop::rule::rule::*;
use crate::desktop::rule::rule_with_effects::{RuleEffect, RuleWithEffects};
use crate::helpers::misc_functions::truthy;
use crate::log;

/// The layer rule effect value.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum LayerRuleEffectValue {
    /// No value.
    #[default]
    None,
    Bool(bool),
    Int(i64),
    Float(f32),
    String(String),
}

impl LayerRuleEffectValue {
    /// The value as a bool.
    #[track_caller]
    pub fn as_bool(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as an integer.
    #[track_caller]
    pub fn as_int(&self) -> i64 {
        match self {
            Self::Int(i) => *i,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as a float.
    #[track_caller]
    pub fn as_float(&self) -> f32 {
        match self {
            Self::Float(f) => *f,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as a string.
    #[track_caller]
    pub fn as_string(&self) -> &str {
        match self {
            Self::String(s) => s,
            _ => panic!("bad variant access"),
        }
    }
}

/// An effect of a layer rule.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerRuleEffect {
    pub key: EffectStorage,
    pub raw: String,
    pub value: LayerRuleEffectValue,
}

impl RuleEffect for LayerRuleEffect {
    type Value = LayerRuleEffectValue;

    fn make(key: EffectStorage, raw: String, value: LayerRuleEffectValue) -> Self {
        LayerRuleEffect { key, raw, value }
    }
}

/// The numeric parse error.
fn numeric_parse_error(r: NumericParseResult) -> &'static str {
    match r {
        NumericParseResult::Bad => "bad input",
        NumericParseResult::Garbage => "garbage input",
        NumericParseResult::OutOfRange => "out of range",
        NumericParseResult::Ok => "ok",
    }
}

/// The parse int.
fn parse_int(effect_name: &str, raw: &str) -> Result<i64, String> {
    str_to_number::<i64>(raw).map_err(|e| {
        format!(
            "{} rule \"{}\" failed with: {}",
            effect_name,
            raw,
            numeric_parse_error(e)
        )
    })
}

/// The parse float.
fn parse_float(effect_name: &str, raw: &str) -> Result<f32, String> {
    str_to_number::<f32>(raw).map_err(|e| {
        format!(
            "{} rule \"{}\" failed with: {}",
            effect_name,
            raw,
            numeric_parse_error(e)
        )
    })
}

/// The parse above lock.
fn parse_above_lock(raw: &str) -> Result<i64, String> {
    let parsed = str_to_number::<i64>(raw).map_err(|e| {
        format!(
            "above_lock rule \"{}\" failed with: {}",
            raw,
            numeric_parse_error(e)
        )
    })?;

    Ok(parsed.clamp(0, 2))
}

/// The parse layer rule effect.
fn parse_layer_rule_effect(e: EffectStorage, raw: &str) -> Result<LayerRuleEffectValue, String> {
    if layer_effects().is_effect_dynamic(e) {
        return Ok(LayerRuleEffectValue::String(raw.to_string()));
    }

    let effect_name = layer_effects().get_name(e);

    match e {
        LAYER_RULE_EFFECT_NONE => Ok(LayerRuleEffectValue::None),

        LAYER_RULE_EFFECT_NO_ANIM
        | LAYER_RULE_EFFECT_BLUR
        | LAYER_RULE_EFFECT_BLUR_POPUPS
        | LAYER_RULE_EFFECT_DIM_AROUND
        | LAYER_RULE_EFFECT_XRAY
        | LAYER_RULE_EFFECT_NO_SCREEN_SHARE => Ok(LayerRuleEffectValue::Bool(truthy(raw))),

        LAYER_RULE_EFFECT_ORDER => {
            let parsed = parse_int(&effect_name, raw)?;
            Ok(LayerRuleEffectValue::Int(parsed))
        }
        LAYER_RULE_EFFECT_ABOVE_LOCK => {
            let parsed = parse_above_lock(raw)?;
            Ok(LayerRuleEffectValue::Int(parsed))
        }
        LAYER_RULE_EFFECT_IGNORE_ALPHA => {
            let parsed = parse_float(&effect_name, raw)?;
            Ok(LayerRuleEffectValue::Float(parsed.clamp(0.0, 1.0)))
        }
        LAYER_RULE_EFFECT_ANIMATION => Ok(LayerRuleEffectValue::String(raw.to_string())),

        _ => Err(format!("unknown layer rule effect {e}")),
    }
}

/// A layer rule.
pub struct LayerRule {
    base: RuleBase,
    effects_base: RuleWithEffects<LayerRuleEffect>,
}

impl Object for LayerRule {}
hyperwm_utils::impl_castable!(LayerRule: dyn IRule);

impl IRule for LayerRule {
    fn rule_base(&self) -> &RuleBase {
        &self.base
    }

    fn type_(&self) -> RuleType {
        RuleType::Layer
    }
}

impl LayerRule {
    /// Creates the rule with a name (empty by default).
    pub fn new(name: &str) -> Self {
        Self {
            base: RuleBase::new(name),
            effects_base: RuleWithEffects::new(),
        }
    }

    /// Adds an effect with its result.
    pub fn add_effect(&self, e: EffectStorage, result: &str) -> Result<(), String> {
        self.effects_base
            .add_effect(e, result, |e, r| self.parse_effect(e, r))
    }

    /// The effects.
    pub fn effects(&self) -> Vec<LayerRuleEffect> {
        self.effects_base.effects()
    }

    /// The set of effects.
    pub fn effects_set(&self) -> HashSet<EffectStorage> {
        self.effects_base.effects_set()
    }

    /// The parse effect.
    fn parse_effect(&self, e: EffectStorage, result: &str) -> Result<LayerRuleEffectValue, String> {
        parse_layer_rule_effect(e, result)
    }

    /// Whether the rule matches the layer surface.
    pub fn matches(&self, ls: &LayerSurfaceSp) -> bool {
        if !self.can_match() {
            return false;
        }

        let props: Vec<RuleProperty> = self
            .base
            .match_engines
            .with(|m| m.keys().copied().collect());

        for prop in props {
            match prop {
                RULE_PROP_NAMESPACE => {
                    let namespace = ls.namespace.get();
                    if !self
                        .base
                        .match_engines
                        .with(|m| m[&prop].match_string(&namespace))
                    {
                        return false;
                    }
                }
                _ => {
                    log!(Trace, "LayerRule::matches: skipping prop entry {}", prop);
                }
            }
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(e: EffectStorage, raw: &str) -> Result<LayerRuleEffectValue, String> {
        parse_layer_rule_effect(e, raw)
    }

    #[test]
    fn bool_effects_are_truthy() {
        for e in [
            LAYER_RULE_EFFECT_NO_ANIM,
            LAYER_RULE_EFFECT_BLUR,
            LAYER_RULE_EFFECT_BLUR_POPUPS,
            LAYER_RULE_EFFECT_DIM_AROUND,
            LAYER_RULE_EFFECT_XRAY,
            LAYER_RULE_EFFECT_NO_SCREEN_SHARE,
        ] {
            assert_eq!(parse(e, "1"), Ok(LayerRuleEffectValue::Bool(true)));
            assert_eq!(parse(e, "true"), Ok(LayerRuleEffectValue::Bool(true)));
            assert_eq!(parse(e, "off"), Ok(LayerRuleEffectValue::Bool(false)));
        }
        assert_eq!(
            parse(LAYER_RULE_EFFECT_NONE, "x"),
            Ok(LayerRuleEffectValue::None)
        );
    }

    #[test]
    fn numbers_and_strings() {
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ORDER, "-3"),
            Ok(LayerRuleEffectValue::Int(-3))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ORDER, "x"),
            Err("order rule \"x\" failed with: bad input".to_string())
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ABOVE_LOCK, "1"),
            Ok(LayerRuleEffectValue::Int(1))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ABOVE_LOCK, "7"),
            Ok(LayerRuleEffectValue::Int(2))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ABOVE_LOCK, "-7"),
            Ok(LayerRuleEffectValue::Int(0))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ABOVE_LOCK, "1x"),
            Err("above_lock rule \"1x\" failed with: garbage input".to_string())
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_IGNORE_ALPHA, "0.500000"),
            Ok(LayerRuleEffectValue::Float(0.5))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_IGNORE_ALPHA, "2"),
            Ok(LayerRuleEffectValue::Float(1.0))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_IGNORE_ALPHA, "-1"),
            Ok(LayerRuleEffectValue::Float(0.0))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_IGNORE_ALPHA, ""),
            Err("ignore_alpha rule \"\" failed with: bad input".to_string())
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_ANIMATION, "slide top"),
            Ok(LayerRuleEffectValue::String("slide top".into()))
        );
        assert_eq!(
            parse(LAYER_RULE_EFFECT_LAST_STATIC, "1"),
            Err(format!(
                "unknown layer rule effect {LAYER_RULE_EFFECT_LAST_STATIC}"
            ))
        );
        let id = layer_effects().register_effect("plugin:layer_effect".into());
        assert_eq!(parse(id, "v"), Ok(LayerRuleEffectValue::String("v".into())));
    }

    #[test]
    fn add_effect_records_parsed_values() {
        let r = LayerRule::new("bar");
        assert_eq!(r.name(), "bar");
        assert_eq!(r.type_(), RuleType::Layer);
        r.add_effect(LAYER_RULE_EFFECT_BLUR, "1").unwrap();
        assert!(r.add_effect(LAYER_RULE_EFFECT_ORDER, "x").is_err());
        r.add_effect(LAYER_RULE_EFFECT_ORDER, "4").unwrap();
        assert_eq!(
            r.effects(),
            [
                LayerRuleEffect {
                    key: LAYER_RULE_EFFECT_BLUR,
                    raw: "1".into(),
                    value: LayerRuleEffectValue::Bool(true)
                },
                LayerRuleEffect {
                    key: LAYER_RULE_EFFECT_ORDER,
                    raw: "4".into(),
                    value: LayerRuleEffectValue::Int(4)
                },
            ]
        );
        assert_eq!(
            r.effects_set(),
            HashSet::from([LAYER_RULE_EFFECT_BLUR, LAYER_RULE_EFFECT_ORDER])
        );
    }

    #[test]
    fn a_rule_without_matches_matches_nothing() {
        let r = LayerRule::new("");
        assert!(!r.matches(&LayerSurfaceSp::null()));
        r.register_match(RULE_PROP_NAMESPACE, "waybar");
        r.set_enabled(false);
        assert!(!r.matches(&LayerSurfaceSp::null()));
    }

    #[test]
    #[should_panic(expected = "bad variant access")]
    fn the_wrong_alternative_panics() {
        let _ = LayerRuleEffectValue::Float(1.0).as_string();
    }
}
