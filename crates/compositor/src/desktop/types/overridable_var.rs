// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// The `Extended` flag (a bool, an integer or a float var) is the trait `OverridableValue`: `CLAMPED` (values are clamped to the optional bounds, except for bool) and `read_config` (the config-backed default of the integer and float vars).
// The constructors are `with_priority(value, prio)`, `with_default(value)`, `with_range(value, min, max)`, `from_config(name)` and `from_config_range(name, min, max)`; `Default` is the empty var.
// `assign` merges the other var's set values (clamped); `Clone` copies everything. `to_optional` gives the value as an `Option`.
// The config value is an `Option<Rc<ConfigValue<T>>>`, shared between copies.
// `value()`, `value_or_default()` and `get_priority()` panic when there is no value, or no config value where one is required.
// A missing bound of the clamp is the minimum or maximum of `T`; for `f32` the lower one is the smallest positive normal value (`f32::MIN_POSITIVE`).

use std::rc::Rc;

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::{Float, Integer};

/// The alpha value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlphaValue {
    pub alpha: f32,
    pub overridden: bool,
}

impl Default for AlphaValue {
    fn default() -> Self {
        AlphaValue {
            alpha: 1.0,
            overridden: false,
        }
    }
}

impl AlphaValue {
    /// Applies the alpha.
    pub fn apply_alpha(&self, a: f32) -> f32 {
        if self.overridden {
            self.alpha
        } else {
            self.alpha * a
        }
    }
}

/// The override priority.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OverridePriority {
    Layout = 0,
    WorkspaceRule,
    WindowRule,
    SetProp,

    End,
}

/// The number of priorities.
pub const PRIORITY_END: usize = OverridePriority::End as usize;

impl OverridePriority {
    /// The from index.
    pub fn from_index(i: usize) -> OverridePriority {
        match i {
            0 => OverridePriority::Layout,
            1 => OverridePriority::WorkspaceRule,
            2 => OverridePriority::WindowRule,
            3 => OverridePriority::SetProp,
            _ => OverridePriority::End,
        }
    }
}

/// `clamp(value, lo, hi)` as the C `<algorithm>` header defines it: `value` unless it is out of the range.
fn std_clamp<T: PartialOrd + Clone>(value: &T, lo: &T, hi: &T) -> T {
    if value < lo {
        lo.clone()
    } else if hi < value {
        hi.clone()
    } else {
        value.clone()
    }
}

/// What an overridable var needs of its value type.
pub trait OverridableValue: Clone {
    /// Whether values are clamped (not for bool) and a
    /// config value may back the default.
    const CLAMPED: bool = false;

    /// Whether the type is bool: `increment` toggles.
    const IS_BOOL: bool = false;

    /// Clamps the value to the optional bounds (only called where `CLAMPED`).
    fn clamp_optional(value: &Self, min: &Option<Self>, max: &Option<Self>) -> Self {
        let _ = (min, max);
        value.clone()
    }

    /// The value of the config option; `None` for a
    /// type that cannot be config-backed.
    fn read_config(config: &ConfigValue<Self>) -> Option<Self> {
        let _ = config;
        None
    }
}

impl OverridableValue for bool {
    const IS_BOOL: bool = true;
}

impl OverridableValue for Integer {
    const CLAMPED: bool = true;

    fn clamp_optional(value: &Self, min: &Option<Self>, max: &Option<Self>) -> Self {
        std_clamp(
            value,
            &min.unwrap_or(Integer::MIN),
            &max.unwrap_or(Integer::MAX),
        )
    }

    fn read_config(config: &ConfigValue<Self>) -> Option<Self> {
        Some(config.get())
    }
}

impl OverridableValue for Float {
    const CLAMPED: bool = true;

    fn clamp_optional(value: &Self, min: &Option<Self>, max: &Option<Self>) -> Self {
        std_clamp(
            value,
            &min.unwrap_or(Float::MIN_POSITIVE),
            &max.unwrap_or(Float::MAX),
        )
    }

    fn read_config(config: &ConfigValue<Self>) -> Option<Self> {
        Some(config.get())
    }
}

impl OverridableValue for i32 {}
impl OverridableValue for String {}
impl OverridableValue for AlphaValue {}
impl OverridableValue for hyperwm_utils::math::Vector2D {}
impl OverridableValue for hyperwm_config::shared::complex::complex_data_types::GradientValueData {}

/// The `+` (or, for `bool`, the `^`) of `increment`.
pub trait Incrementable: Clone {
    fn incremented(&self, by: &Self) -> Self;
}

impl Incrementable for bool {
    fn incremented(&self, by: &bool) -> bool {
        *self ^ *by
    }
}

impl Incrementable for i64 {
    fn incremented(&self, by: &i64) -> i64 {
        self.wrapping_add(*by)
    }
}

impl Incrementable for i32 {
    fn incremented(&self, by: &i32) -> i32 {
        self.wrapping_add(*by)
    }
}

impl Incrementable for f32 {
    fn incremented(&self, by: &f32) -> f32 {
        self + by
    }
}

/// The overridable var.
#[derive(Clone, Debug)]
pub struct OverridableVar<T> {
    values: [Option<T>; PRIORITY_END],
    // used for toggling, so required for bool
    default_value: Option<T>,
    min_value: Option<T>,
    max_value: Option<T>,
    // only there for select variables
    config_value: Option<Rc<ConfigValue<T>>>,
}

impl<T> Default for OverridableVar<T> {
    /// Creates an empty var.
    fn default() -> Self {
        OverridableVar {
            values: [None, None, None, None],
            default_value: None,
            min_value: None,
            max_value: None,
            config_value: None,
        }
    }
}

impl<T: OverridableValue> OverridableVar<T> {
    /// Creates a var with a value and a priority.
    pub fn with_priority(value: T, priority: OverridePriority) -> Self {
        let mut s = Self::default();
        s.values[priority as usize] = Some(value);
        s
    }

    /// Creates a var with a value.
    pub fn with_default(value: T) -> Self {
        OverridableVar {
            default_value: Some(value),
            ..Self::default()
        }
    }

    /// Creates a var with a value and optional bounds.
    pub fn with_range(value: T, min: Option<T>, max: Option<T>) -> Self {
        OverridableVar {
            default_value: Some(value),
            min_value: min,
            max_value: max,
            ..Self::default()
        }
    }

    /// Takes the other var's set
    /// values (clamped to this var's bounds where `CLAMPED`); this var's
    /// default, bounds and config value stay. (A `&mut` never aliases, so there
    /// is no self-assignment check.)
    pub fn assign(&mut self, other: &OverridableVar<T>) {
        for i in 0..PRIORITY_END {
            if T::CLAMPED {
                self.values[i] = other.values[i]
                    .as_ref()
                    .map(|v| T::clamp_optional(v, &self.min_value, &self.max_value));
            } else if other.values[i].is_some() {
                self.values[i] = other.values[i].clone();
            }
        }
    }

    /// Sets the .
    pub fn set(&mut self, value: T, priority: OverridePriority) {
        self.values[priority as usize] = Some(value);
    }

    /// The unset.
    pub fn unset(&mut self, priority: OverridePriority) {
        self.values[priority as usize] = None;
    }

    /// Whether it has value.
    pub fn has_value(&self) -> bool {
        self.values.iter().any(|e| e.is_some())
    }

    /// The value of the highest set priority.
    #[track_caller]
    pub fn value(&self) -> T {
        match self.values.iter().rev().flatten().next() {
            Some(v) => v.clone(),
            None => panic!("bad optional access"),
        }
    }

    /// The value or.
    pub fn value_or(&self, other: T) -> T {
        if self.has_value() {
            self.value()
        } else {
            other
        }
    }

    /// The value or default.
    #[track_caller]
    pub fn value_or_default(&self) -> T {
        if self.has_value() {
            return self.value();
        }

        if let Some(default) = &self.default_value {
            return default.clone();
        }

        if T::CLAMPED {
            let Some(config) = &self.config_value else {
                panic!("bad any cast");
            };
            return T::read_config(config).expect("bad any cast");
        }

        panic!("bad optional access");
    }

    /// The priority.
    #[track_caller]
    pub fn get_priority(&self) -> OverridePriority {
        for i in (0..PRIORITY_END).rev() {
            if self.values[i].is_some() {
                return OverridePriority::from_index(i);
            }
        }

        panic!("bad optional access");
    }

    /// The match optional.
    pub fn match_optional(&mut self, opt_value: Option<T>, priority: OverridePriority) {
        match opt_value {
            Some(v) => self.values[priority as usize] = Some(v),
            None => self.unset(priority),
        }
    }

    /// The value as an `Option`.
    pub fn to_optional(&self) -> Option<T> {
        if self.has_value() {
            Some(self.value())
        } else {
            None
        }
    }
}

impl<T: OverridableValue + hyperwm_config::config_value::ConfigDataType> OverridableVar<T> {
    /// Creates an integer or float var whose
    /// default is the config option `value`.
    pub fn from_config(value: &str) -> Self {
        OverridableVar {
            config_value: Some(Rc::new(ConfigValue::new(value))),
            ..Self::default()
        }
    }

    /// Creates an integer or float var whose default is the config option `value`, with optional bounds.
    pub fn from_config_range(value: &str, min: Option<T>, max: Option<T>) -> Self {
        OverridableVar {
            min_value: min,
            max_value: max,
            config_value: Some(Rc::new(ConfigValue::new(value))),
            ..Self::default()
        }
    }
}

impl<T: OverridableValue + Incrementable + Default> OverridableVar<T> {
    /// The increment.
    #[track_caller]
    pub fn increment(&mut self, other: T, priority: OverridePriority) {
        if T::IS_BOOL {
            let current = if self.has_value() {
                self.value()
            } else {
                T::default()
            };
            self.values[priority as usize] = Some(current.incremented(&other));
        } else {
            let sum = self.value_or_default().incremented(&other);
            self.values[priority as usize] = Some(if T::CLAMPED {
                T::clamp_optional(&sum, &self.min_value, &self.max_value)
            } else {
                sum
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_config::config_value::{
        ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
    };
    use std::collections::HashMap;

    #[test]
    fn alpha_value_applies_or_overrides() {
        let a = AlphaValue::default();
        assert_eq!(a.alpha, 1.0);
        assert!(!a.overridden);
        let a = AlphaValue {
            alpha: 0.5,
            overridden: false,
        };
        assert_eq!(a.apply_alpha(0.5), 0.25);
        let a = AlphaValue {
            alpha: 0.5,
            overridden: true,
        };
        assert_eq!(a.apply_alpha(0.1), 0.5);
    }

    #[test]
    fn the_highest_set_priority_wins() {
        let mut v = OverridableVar::with_default(false);
        assert!(!v.has_value());
        assert!(!v.value_or_default());
        assert!(v.value_or(true));
        assert_eq!(v.to_optional(), None);

        v.set(true, OverridePriority::Layout);
        assert!(v.value());
        assert_eq!(v.get_priority(), OverridePriority::Layout);
        v.set(false, OverridePriority::WindowRule);
        assert!(!v.value());
        assert_eq!(v.get_priority(), OverridePriority::WindowRule);
        v.set(true, OverridePriority::WorkspaceRule);
        assert!(!v.value());
        assert_eq!(v.to_optional(), Some(false));

        v.unset(OverridePriority::WindowRule);
        assert!(v.value());
        assert_eq!(v.get_priority(), OverridePriority::WorkspaceRule);
        v.unset(OverridePriority::WorkspaceRule);
        v.unset(OverridePriority::Layout);
        assert!(!v.has_value());
    }

    #[test]
    #[should_panic(expected = "bad optional access")]
    fn value_without_a_value_panics() {
        let v: OverridableVar<i32> = OverridableVar::with_default(3);
        let _ = v.value();
    }

    #[test]
    #[should_panic(expected = "bad optional access")]
    fn priority_without_a_value_panics() {
        let v: OverridableVar<bool> = OverridableVar::with_default(true);
        let _ = v.get_priority();
    }

    #[test]
    #[should_panic(expected = "bad optional access")]
    fn value_or_default_without_a_default_panics() {
        let v: OverridableVar<String> = OverridableVar::default();
        let _ = v.value_or_default();
    }

    #[test]
    fn assign_merges_the_set_values() {
        let mut v = OverridableVar::with_default(String::from("def"));
        v.set("rule".into(), OverridePriority::WindowRule);
        v.assign(&OverridableVar::with_priority(
            "prop".into(),
            OverridePriority::SetProp,
        ));
        // the window rule's value stays, the set prop wins, the default stays
        assert_eq!(v.value(), "prop");
        v.unset(OverridePriority::SetProp);
        assert_eq!(v.value(), "rule");
        v.unset(OverridePriority::WindowRule);
        assert_eq!(v.value_or_default(), "def");
    }

    #[test]
    fn assign_of_clamped_vars_replaces_every_priority_and_clamps() {
        let mut v: OverridableVar<Integer> = OverridableVar::with_range(5, Some(0), Some(10));
        v.set(7, OverridePriority::WindowRule);
        v.assign(&OverridableVar::with_priority(
            -3,
            OverridePriority::SetProp,
        ));
        // the unset slots of an extended var are copied too
        assert_eq!(v.to_optional(), Some(0));
        v.unset(OverridePriority::SetProp);
        assert!(!v.has_value());
        assert_eq!(v.value_or_default(), 5);
        v.assign(&OverridableVar::with_priority(42, OverridePriority::Layout));
        assert_eq!(v.value(), 10);
    }

    #[test]
    fn increment_toggles_bools_and_adds_numbers() {
        let mut b = OverridableVar::with_default(true);
        // without a value a toggle starts from false, not from the default
        b.increment(true, OverridePriority::SetProp);
        assert!(b.value());
        b.increment(true, OverridePriority::SetProp);
        assert!(!b.value());

        let mut i: OverridableVar<Integer> = OverridableVar::with_range(2, Some(0), Some(5));
        i.increment(2, OverridePriority::SetProp);
        assert_eq!(i.value(), 4);
        i.increment(4, OverridePriority::SetProp);
        assert_eq!(i.value(), 5);
        i.increment(-20, OverridePriority::SetProp);
        assert_eq!(i.value(), 0);

        let mut n: OverridableVar<i32> = OverridableVar::with_default(0);
        n.increment(-7, OverridePriority::WindowRule);
        assert_eq!(n.value(), -7);

        // a float without a lower bound is clamped to the smallest positive
        // normal float (numeric_limits<float>::min())
        let mut f: OverridableVar<Float> = OverridableVar::with_default(1.0);
        f.increment(0.5, OverridePriority::SetProp);
        assert_eq!(f.value(), 1.5);
        f.increment(-3.0, OverridePriority::SetProp);
        assert_eq!(f.value(), Float::MIN_POSITIVE);
    }

    #[test]
    fn match_optional_sets_or_unsets() {
        let mut v = OverridableVar::with_default(0i64);
        v.match_optional(Some(3), OverridePriority::WorkspaceRule);
        assert_eq!(v.value(), 3);
        v.match_optional(None, OverridePriority::WorkspaceRule);
        assert!(!v.has_value());
    }

    fn serve(options: &[(&'static str, ConfigData)]) -> HashMap<&'static str, ConfigSlotRef> {
        let slots: HashMap<&'static str, ConfigSlotRef> = options
            .iter()
            .map(|(k, v)| (*k, ConfigSlot::shared(v.clone(), false)))
            .collect();
        let served = slots.clone();
        set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
        flush_caches();
        slots
    }

    #[test]
    fn config_backed_defaults_follow_the_option() {
        let _slots = serve(&[
            ("general:border_size", ConfigData::Int(3)),
            ("decoration:rounding_power", ConfigData::Float(2.5)),
        ]);
        let mut border: OverridableVar<Integer> =
            OverridableVar::from_config_range("general:border_size", Some(0), None);
        assert_eq!(border.value_or_default(), 3);
        border.increment(-10, OverridePriority::SetProp);
        assert_eq!(border.value(), 0);
        border.unset(OverridePriority::SetProp);
        assert_eq!(border.value_or_default(), 3);

        let power: OverridableVar<Float> = OverridableVar::from_config("decoration:rounding_power");
        assert_eq!(power.value_or_default(), 2.5);
        // a copy shares the config value
        let copy = power.clone();
        assert_eq!(copy.value_or_default(), 2.5);

        set_populate_hook(None);
        flush_caches();
    }

    #[test]
    #[should_panic(expected = "bad any cast")]
    fn an_extended_var_without_default_or_config_panics() {
        let v: OverridableVar<Integer> = OverridableVar::default();
        let _ = v.value_or_default();
    }

    #[test]
    fn priorities_keep_their_values() {
        assert_eq!(OverridePriority::Layout as u8, 0);
        assert_eq!(OverridePriority::WorkspaceRule as u8, 1);
        assert_eq!(OverridePriority::WindowRule as u8, 2);
        assert_eq!(OverridePriority::SetProp as u8, 3);
        assert_eq!(PRIORITY_END, 4);
        for i in 0..PRIORITY_END {
            assert_eq!(OverridePriority::from_index(i) as usize, i);
        }
    }
}
