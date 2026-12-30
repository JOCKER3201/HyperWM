// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// The properties are declared by the `define_props!` list: each is a `LayerRuleProp` (a pair of the var and its property mask), `name()` returns the var's `Mut` (`noanim().borrow().value_or_default()` reads its value) and `name_override(other)` merges the other var's set values (`assign`).
// `reset_props` resets one `reset_rule_prop` call per prop, in the list's order.
// The custom props hold their containers by value (never null), so `reset_props` needs no null check.
// `Default` is an applicator without a layer (HyperWM: for code that builds the layer's members before its pointer exists).

use std::collections::HashMap;

use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_utils::memory::{Mut, Object, Sp, reinterpret_pointer_cast};

use super::layer_rule::LayerRule;
use super::layer_rule_effect_container::*;
use crate::desktop::desktop_types::{LayerSurfaceSp, LayerSurfaceWp};
use crate::desktop::rule::effect::effect_container::EffectStorage;
use crate::desktop::rule::engine::rule_engine;
use crate::desktop::rule::rule::*;
use crate::desktop::types::overridable_var::{OverridableValue, OverridableVar, OverridePriority};
use crate::event::event_bus::bus;
use crate::log;

/// A container of a dynamically registered custom property.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomPropContainer {
    pub idx: EffectStorage,
    pub prop_mask: RuleProperty,
    pub effect: String,
}

/// The props that were dynamically registered.
/// Plugins may read this.
#[derive(Clone, Debug, Default)]
pub struct OtherProps {
    pub props: HashMap<EffectStorage, CustomPropContainer>,
}

/// A property: an overridable var and its property mask.
pub struct LayerRuleProp<T> {
    value: Mut<OverridableVar<T>>,
    mask: Mut<RuleProperty>,
}

impl<T> LayerRuleProp<T> {
    fn new(value: OverridableVar<T>) -> Self {
        LayerRuleProp {
            value: Mut::new(value),
            mask: Mut::new(RULE_PROP_NONE),
        }
    }
}

/// Resets the rule prop.
fn reset_rule_prop<T: OverridableValue>(
    prop: &LayerRuleProp<T>,
    props: RuleProperty,
    prio: OverridePriority,
) {
    if prop.mask.get() & props == 0 {
        return;
    }

    if prio == OverridePriority::WindowRule {
        prop.mask.set(prop.mask.get() & !props);
    }

    prop.value.borrow_mut().unset(prio);
}

macro_rules! define_props {
    ($($(#[$doc:meta])* $name:ident, $ovr:ident: $t:ty = $def:expr;)*) => {
        /// The applicator of the layer rules.
        pub struct LayerRuleApplicator {
            /// The dynamically registered props.
            pub other_props: Mut<OtherProps>,
            $($name: LayerRuleProp<$t>,)*
            ls: LayerSurfaceWp,
        }

        impl LayerRuleApplicator {
            /// Creates the applicator of a layer surface.
            pub fn new(ls: LayerSurfaceSp) -> Self {
                LayerRuleApplicator {
                    other_props: Mut::new(OtherProps::default()),
                    $($name: LayerRuleProp::new(OverridableVar::with_default($def)),)*
                    ls: ls.downgrade(),
                }
            }

            $(
                $(#[$doc])*
                pub fn $name(&self) -> &Mut<OverridableVar<$t>> {
                    &self.$name.value
                }

                $(#[$doc])*
                pub fn $ovr(&self, other: OverridableVar<$t>) {
                    self.$name.value.borrow_mut().assign(&other);
                }
            )*
        }
    };
}

define_props! {
    // dynamic props
    /// `noanim`.
    noanim, noanim_override: bool = false;
    /// `blur`.
    blur, blur_override: bool = false;
    /// The `blur_popups` property.
    blur_popups, blur_popups_override: bool = false;
    /// The `dim_around` property.
    dim_around, dim_around_override: bool = false;
    /// `xray`.
    xray, xray_override: bool = false;
    /// The `no_screen_share` property.
    no_screen_share, no_screen_share_override: bool = false;

    /// `order`.
    order, order_override: Integer = 0;
    /// The `above_lock` property.
    above_lock, above_lock_override: Integer = 0;

    /// The `ignore_alpha` property.
    ignore_alpha, ignore_alpha_override: Float = 0.0;

    /// The `animation_style` property.
    animation_style, animation_style_override: String = String::new();
}

impl Default for LayerRuleApplicator {
    fn default() -> Self {
        LayerRuleApplicator::new(Sp::null())
    }
}

impl Object for LayerRuleApplicator {}
hyperwm_utils::impl_castable!(LayerRuleApplicator);

impl LayerRuleApplicator {
    /// Resets props with a priority.
    pub fn reset_props(&self, props: RuleProperty, prio: OverridePriority) {
        reset_rule_prop(&self.noanim, props, prio);
        reset_rule_prop(&self.blur, props, prio);
        reset_rule_prop(&self.blur_popups, props, prio);
        reset_rule_prop(&self.dim_around, props, prio);
        reset_rule_prop(&self.xray, props, prio);
        reset_rule_prop(&self.no_screen_share, props, prio);
        reset_rule_prop(&self.order, props, prio);
        reset_rule_prop(&self.above_lock, props, prio);
        reset_rule_prop(&self.ignore_alpha, props, prio);
        reset_rule_prop(&self.animation_style, props, prio);

        if prio == OverridePriority::WindowRule {
            self.other_props
                .borrow_mut()
                .props
                .retain(|_, el| el.prop_mask & props == 0);
        }
    }

    /// Sets a prop with the window rule priority and adds its mask.
    fn set_prop<T: OverridableValue>(prop: &LayerRuleProp<T>, value: T, mask: RuleProperty) {
        prop.value
            .borrow_mut()
            .set(value, OverridePriority::WindowRule);
        prop.mask.set(prop.mask.get() | mask);
    }

    /// Applies the dynamic rule.
    fn apply_dynamic_rule(&self, rule: &Sp<LayerRule>) {
        for effect_data in rule.effects() {
            let key = effect_data.key;
            let effect = &effect_data.raw;
            let value = &effect_data.value;
            let mask = rule.get_properties_mask();

            match key {
                LAYER_RULE_EFFECT_NONE => {
                    log!(
                        Err,
                        "LayerRuleApplicator::apply_dynamic_rule: BUG THIS: LAYER_RULE_EFFECT_NONE??"
                    );
                }
                LAYER_RULE_EFFECT_NO_ANIM => Self::set_prop(&self.noanim, value.as_bool(), mask),
                LAYER_RULE_EFFECT_BLUR => Self::set_prop(&self.blur, value.as_bool(), mask),
                LAYER_RULE_EFFECT_BLUR_POPUPS => {
                    Self::set_prop(&self.blur_popups, value.as_bool(), mask)
                }
                LAYER_RULE_EFFECT_DIM_AROUND => {
                    Self::set_prop(&self.dim_around, value.as_bool(), mask)
                }
                LAYER_RULE_EFFECT_XRAY => Self::set_prop(&self.xray, value.as_bool(), mask),
                LAYER_RULE_EFFECT_NO_SCREEN_SHARE => {
                    Self::set_prop(&self.no_screen_share, value.as_bool(), mask)
                }
                LAYER_RULE_EFFECT_ORDER => Self::set_prop(&self.order, value.as_int(), mask),
                LAYER_RULE_EFFECT_ABOVE_LOCK => {
                    Self::set_prop(&self.above_lock, value.as_int(), mask)
                }
                LAYER_RULE_EFFECT_IGNORE_ALPHA => {
                    Self::set_prop(&self.ignore_alpha, value.as_float(), mask)
                }
                LAYER_RULE_EFFECT_ANIMATION => {
                    Self::set_prop(&self.animation_style, value.as_string().to_string(), mask)
                }
                _ => {
                    if key <= LAYER_RULE_EFFECT_LAST_STATIC {
                        log!(
                            Trace,
                            "LayerRuleApplicator::apply_dynamic_rule: Skipping effect {}, not dynamic",
                            key
                        );
                        continue;
                    }

                    // custom type, add to our vec
                    let mut other = self.other_props.borrow_mut(); // leaf
                    match other.props.get_mut(&key) {
                        None => {
                            other.props.insert(
                                key,
                                CustomPropContainer {
                                    idx: key,
                                    prop_mask: mask,
                                    effect: effect.clone(),
                                },
                            );
                        }
                        Some(e) => {
                            e.prop_mask |= mask;
                            e.effect = effect.clone();
                        }
                    }
                }
            }
        }
    }

    /// The properties changed.
    pub fn properties_changed(&self, props: RuleProperty) {
        if !self.ls.valid() {
            return;
        }

        self.reset_props(props, OverridePriority::WindowRule);

        // FIXME: this will not update properties correctly if we implement dynamic rules for
        // layers, due to effects overlapping on 0 prop intersection.
        // See the window rule applicator and its `properties_changed`.

        for r in rule_engine().rules() {
            if r.type_() != RuleType::Layer {
                continue;
            }

            if r.get_properties_mask() & props == 0 {
                continue;
            }

            let wr = reinterpret_pointer_cast::<LayerRule, _>(&r);

            if !wr.matches(&self.ls.lock()) {
                continue;
            }

            self.apply_dynamic_rule(&wr);
        }

        // for plugins
        bus().events.layer.update_rules.emit(self.ls.lock());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_utils::memory::make_shared;

    fn rule(effects: &[(EffectStorage, &str)], matches: &[(RuleProperty, &str)]) -> Sp<LayerRule> {
        let r = make_shared(LayerRule::new(""));
        for (p, s) in matches {
            r.register_match(*p, s);
        }
        for (e, raw) in effects {
            r.add_effect(*e, raw).unwrap();
        }
        r
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let a = LayerRuleApplicator::default();
        assert!(!a.noanim().borrow().value_or_default());
        assert!(!a.blur().borrow().value_or_default());
        assert_eq!(a.order().borrow().value_or_default(), 0);
        assert_eq!(a.above_lock().borrow().value_or_default(), 0);
        assert_eq!(a.ignore_alpha().borrow().value_or_default(), 0.0);
        assert_eq!(a.animation_style().borrow().value_or_default(), "");
        // no layer: nothing is re-evaluated
        a.properties_changed(RULE_PROP_ALL);
        assert!(!a.noanim().borrow().has_value());
    }

    #[test]
    fn dynamic_rules_set_and_reset_their_props() {
        let a = LayerRuleApplicator::default();
        let r = rule(
            &[
                (LAYER_RULE_EFFECT_NO_ANIM, "1"),
                (LAYER_RULE_EFFECT_BLUR, "1"),
                (LAYER_RULE_EFFECT_BLUR_POPUPS, "1"),
                (LAYER_RULE_EFFECT_DIM_AROUND, "1"),
                (LAYER_RULE_EFFECT_XRAY, "1"),
                (LAYER_RULE_EFFECT_NO_SCREEN_SHARE, "1"),
                (LAYER_RULE_EFFECT_ORDER, "-2"),
                (LAYER_RULE_EFFECT_ABOVE_LOCK, "2"),
                (LAYER_RULE_EFFECT_IGNORE_ALPHA, "0.3"),
                (LAYER_RULE_EFFECT_ANIMATION, "fade"),
            ],
            &[(RULE_PROP_NAMESPACE, "waybar")],
        );
        a.apply_dynamic_rule(&r);
        assert!(a.noanim().borrow().value());
        assert!(a.blur().borrow().value());
        assert!(a.blur_popups().borrow().value());
        assert!(a.dim_around().borrow().value());
        assert!(a.xray().borrow().value());
        assert!(a.no_screen_share().borrow().value());
        assert_eq!(a.order().borrow().value(), -2);
        assert_eq!(a.above_lock().borrow().value(), 2);
        assert_eq!(a.ignore_alpha().borrow().value(), 0.3);
        assert_eq!(a.animation_style().borrow().value(), "fade");
        assert_eq!(a.blur.mask.get(), RULE_PROP_NAMESPACE);

        // another priority keeps the rule's values and masks
        a.blur().borrow_mut().set(false, OverridePriority::SetProp);
        a.reset_props(RULE_PROP_NAMESPACE, OverridePriority::SetProp);
        assert!(a.blur().borrow().value());
        assert_eq!(a.blur.mask.get(), RULE_PROP_NAMESPACE);

        a.reset_props(RULE_PROP_NAMESPACE, OverridePriority::WindowRule);
        assert!(!a.noanim().borrow().has_value());
        assert!(!a.animation_style().borrow().has_value());
        assert_eq!(a.blur.mask.get(), RULE_PROP_NONE);
    }

    #[test]
    fn overrides_merge() {
        let a = LayerRuleApplicator::default();
        a.noanim()
            .borrow_mut()
            .set(true, OverridePriority::WindowRule);
        a.noanim_override(OverridableVar::with_priority(
            false,
            OverridePriority::SetProp,
        ));
        assert!(!a.noanim().borrow().value());
        a.noanim().borrow_mut().unset(OverridePriority::SetProp);
        assert!(a.noanim().borrow().value());

        // an integer var takes every slot of the other one, set or not
        a.order().borrow_mut().set(1, OverridePriority::WindowRule);
        a.order_override(OverridableVar::with_priority(5, OverridePriority::SetProp));
        assert_eq!(a.order().borrow().value(), 5);
        a.order().borrow_mut().unset(OverridePriority::SetProp);
        assert!(!a.order().borrow().has_value());
        assert_eq!(a.order().borrow().value_or_default(), 0);
    }

    #[test]
    fn custom_effects_are_kept_for_plugins() {
        let a = LayerRuleApplicator::default();
        let id = layer_effects().register_effect("plugin:shine".into());
        a.apply_dynamic_rule(&rule(&[(id, "a")], &[(RULE_PROP_NAMESPACE, "x")]));
        a.apply_dynamic_rule(&rule(&[(id, "b")], &[(RULE_PROP_NAMESPACE, "y")]));
        assert_eq!(
            a.other_props.borrow().props[&id],
            CustomPropContainer {
                idx: id,
                prop_mask: RULE_PROP_NAMESPACE,
                effect: "b".into()
            }
        );
        a.reset_props(RULE_PROP_NAMESPACE, OverridePriority::WindowRule);
        assert!(a.other_props.borrow().props.is_empty());
    }
}
