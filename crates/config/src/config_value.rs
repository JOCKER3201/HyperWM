// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A `ConfigValue` binds by option name to the storage of the active config
// manager. The manager keeps one shared `ConfigSlot` per option (the data and
// its set-by-user flag) and a bound value holds an `Rc` of it, so reads see
// the manager's current data without a lookup. The manager installs the
// lookup with `set_populate_hook` (the compositor's config manager does;
// crates/compositor/src/config/config_value.rs).
// Without a hook (no manager) a bound value stays empty (`good()` is false).
// A name the manager does not know panics.
// The registry of bound values holds weak references to the bindings, so
// values that are moved or dropped leave it without a manual erase.
// `ptr()` returns the value (a clone of the slot's data) instead of a raw
// pointer into the manager's storage, which cannot be lent out of a shared
// slot.
// Complex values are `ConfigValue<T>` of the concrete complex type.
// `populate` fills a value with data of its own (a private slot); option
// values and tests use it where no manager exists.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::marker::PhantomData;
use std::rc::{Rc, Weak};

use crate::shared::complex::complex_data_types::{
    CssGapData, FontWeightConfigValueData, GradientValueData,
};
use crate::shared::types::{Float, Integer, Vec2};

/// The data of one option as the config manager stores it, one variant per
/// value type of the option table.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigData {
    /// A boolean.
    Bool(bool),
    /// An integer (ints and colors).
    Int(Integer),
    /// A float.
    Float(Float),
    /// A string.
    String(String),
    /// A two-component vector.
    Vec2(Vec2),
    /// A CSS-style gap.
    CssGap(CssGapData),
    /// A gradient.
    Gradient(GradientValueData),
    /// A font weight.
    FontWeight(FontWeightConfigValueData),
}

/// The manager's storage of one option: its current data and whether the
/// user set it.
#[derive(Debug)]
pub struct ConfigSlot {
    data: RefCell<ConfigData>,
    set_by_user: Cell<bool>,
}

/// A shared slot.
pub type ConfigSlotRef = Rc<ConfigSlot>;

impl ConfigSlot {
    pub fn new(data: ConfigData, set_by_user: bool) -> Self {
        Self {
            data: RefCell::new(data),
            set_by_user: Cell::new(set_by_user),
        }
    }

    /// A shared slot.
    pub fn shared(data: ConfigData, set_by_user: bool) -> ConfigSlotRef {
        Rc::new(Self::new(data, set_by_user))
    }

    /// The current data.
    pub fn data(&self) -> ConfigData {
        self.data.borrow().clone()
    }

    /// Replaces the data.
    pub fn set_data(&self, data: ConfigData) {
        let old = self.data.replace(data);
        drop(old);
    }

    /// Reads the data without cloning it.
    pub fn with_data<R>(&self, f: impl FnOnce(&ConfigData) -> R) -> R {
        f(&self.data.borrow())
    }

    /// Whether the user set the option.
    pub fn set_by_user(&self) -> bool {
        self.set_by_user.get()
    }

    /// Sets whether the user set the option.
    pub fn set_set_by_user(&self, v: bool) {
        self.set_by_user.set(v);
    }
}

/// The Rust types a `ConfigValue` reads from a slot.
pub trait ConfigDataType: Clone + 'static {
    /// The value of `data`, `None` when the stored type does not fit.
    fn from_config_data(data: &ConfigData) -> Option<Self>;

    /// The stored form of a value.
    fn into_config_data(self) -> ConfigData;
}

impl ConfigDataType for bool {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::Bool(self)
    }
}

impl ConfigDataType for Integer {
    /// Reads integer and bool storage.
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::Bool(b) => Some(*b as Integer),
            ConfigData::Int(i) => Some(*i),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::Int(self)
    }
}

impl ConfigDataType for Float {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::Float(f) => Some(*f),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::Float(self)
    }
}

impl ConfigDataType for String {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::String(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::String(self)
    }
}

impl ConfigDataType for Vec2 {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::Vec2(v) => Some(*v),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::Vec2(self)
    }
}

impl ConfigDataType for CssGapData {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::CssGap(v) => Some(*v),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::CssGap(self)
    }
}

impl ConfigDataType for GradientValueData {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::Gradient(v) => Some(v.clone()),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::Gradient(self)
    }
}

impl ConfigDataType for FontWeightConfigValueData {
    fn from_config_data(data: &ConfigData) -> Option<Self> {
        match data {
            ConfigData::FontWeight(v) => Some(*v),
            _ => None,
        }
    }

    fn into_config_data(self) -> ConfigData {
        ConfigData::FontWeight(self)
    }
}

/// The manager's lookup: the slot of an option by name, `None` when the
/// manager has no such option.
pub type PopulateHook = Rc<dyn Fn(&str) -> Option<ConfigSlotRef>>;

/// The name and slot of one bound value.
#[derive(Default)]
struct Binding {
    value_name: RefCell<String>,
    slot: RefCell<Option<ConfigSlotRef>>,
}

impl Binding {
    /// Creates a binding and registers it.
    fn create() -> Rc<Binding> {
        let b = Rc::new(Binding::default());
        REGISTRY.with(|r| {
            let mut r = r.borrow_mut();
            // erase the bindings of dropped values while here
            r.retain(|w| w.strong_count() > 0);
            r.push(Rc::downgrade(&b));
        });
        b
    }

    /// Looks the bound name up in the manager's storage.
    fn populate_from_name(&self) {
        let old = self.slot.replace(None);
        drop(old);
        let name = self.value_name.borrow().clone();
        if name.is_empty() {
            return;
        }
        let Some(hook) = HOOK.with(|h| h.borrow().clone()) else {
            // No manager, no storage (see the file header).
            return;
        };
        let slot = hook(&name);
        assert!(
            slot.is_some(),
            "Something went really fucking wrong with config values (no option \"{name}\")"
        );
        let _ = self.slot.replace(slot);
    }

    /// Binds to the option `val` and looks its storage up.
    fn bind_internal(&self, val: &str) {
        *self.value_name.borrow_mut() = val.to_string();
        self.populate_from_name();
    }
}

thread_local! {
    /// The live bindings, for `flush_caches`.
    static REGISTRY: RefCell<Vec<Weak<Binding>>> = const { RefCell::new(Vec::new()) };
    static HOOK: RefCell<Option<PopulateHook>> = const { RefCell::new(None) };
}

/// Installs (or, with `None`, removes) the manager's lookup.
pub fn set_populate_hook(hook: Option<PopulateHook>) {
    let old = HOOK.with(|h| h.replace(hook));
    drop(old);
}

/// Whether a lookup is installed.
pub fn has_populate_hook() -> bool {
    HOOK.with(|h| h.borrow().is_some())
}

/// Binds every live value again (after the
/// manager or its storage was replaced).
pub fn flush_caches() {
    let bindings: Vec<Rc<Binding>> =
        REGISTRY.with(|r| r.borrow().iter().filter_map(Weak::upgrade).collect());
    for b in bindings {
        let name = b.value_name.borrow().clone();
        b.bind_internal(&name);
    }
}

/// A handle to the current value of one option.
pub struct ConfigValue<T> {
    binding: Rc<Binding>,
    _type: PhantomData<T>,
}

impl<T> Default for ConfigValue<T> {
    /// Creates an empty value. Dereferencing it panics.
    fn default() -> Self {
        Self {
            binding: Binding::create(),
            _type: PhantomData,
        }
    }
}

impl<T> Clone for ConfigValue<T> {
    /// A second value bound to the same name and storage.
    fn clone(&self) -> Self {
        let binding = Binding::create();
        *binding.value_name.borrow_mut() = self.binding.value_name.borrow().clone();
        let _ = binding.slot.replace(self.binding.slot.borrow().clone());
        Self {
            binding,
            _type: PhantomData,
        }
    }
}

impl<T> fmt::Debug for ConfigValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigValue")
            .field("value_name", &*self.binding.value_name.borrow())
            .field("slot", &*self.binding.slot.borrow())
            .finish()
    }
}

impl<T: ConfigDataType> ConfigValue<T> {
    /// Creates a value bound to the option `val`.
    pub fn new(val: &str) -> Self {
        let s = Self::default();
        s.bind(val);
        s
    }

    pub fn bind(&self, val: &str) {
        self.binding.bind_internal(val);
    }

    /// The option name this value is bound to.
    pub fn value_name(&self) -> String {
        self.binding.value_name.borrow().clone()
    }

    /// The storage this value reads (none while unbound).
    pub fn slot(&self) -> Option<ConfigSlotRef> {
        self.binding.slot.borrow().clone()
    }

    /// The current value; panics on an empty value.
    #[track_caller]
    pub fn ptr(&self) -> T {
        let slot = self
            .binding
            .slot
            .borrow()
            .clone()
            .expect("ConfigValue: dereferencing an unbound config value");
        slot.with_data(|d| T::from_config_data(d))
            .expect("ConfigValue: the stored value has an incompatible type")
    }

    /// The current value (same as `ptr`).
    #[track_caller]
    pub fn get(&self) -> T {
        self.ptr()
    }

    /// Whether the value is bound to a storage slot.
    pub fn good(&self) -> bool {
        self.binding.slot.borrow().is_some()
    }

    /// Whether the user set the option; false for an empty value.
    pub fn set_by_user(&self) -> bool {
        self.binding
            .slot
            .borrow()
            .as_ref()
            .is_some_and(|s| s.set_by_user())
    }

    /// Fills the value with data of its own (see the file header).
    pub fn populate(&self, value: T, set_by_user: bool) {
        let old = self.binding.slot.replace(Some(ConfigSlot::shared(
            value.into_config_data(),
            set_by_user,
        )));
        drop(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_and_populate() {
        let v = ConfigValue::<i64>::new("general:border_size");
        assert_eq!(v.value_name(), "general:border_size");
        assert!(!v.good());
        v.populate(3, true);
        assert!(v.good());
        assert_eq!(v.get(), 3);
        assert!(v.set_by_user());
        v.bind("general:border_size");
        assert!(!v.good());
    }

    #[test]
    #[should_panic(expected = "unbound config value")]
    fn deref_empty_panics() {
        let v = ConfigValue::<bool>::default();
        let _ = v.get();
    }

    #[test]
    fn hook_binds_live_storage_and_flush_rebinds() {
        let slot = ConfigSlot::shared(ConfigData::Int(5), false);
        let s = slot.clone();
        set_populate_hook(Some(Rc::new(move |name: &str| {
            (name == "a:b").then(|| s.clone())
        })));
        let v = ConfigValue::<i64>::new("a:b");
        let copy = v.clone();
        assert_eq!(v.get(), 5);
        slot.set_data(ConfigData::Int(7));
        slot.set_set_by_user(true);
        assert_eq!(v.get(), 7);
        assert_eq!(copy.get(), 7);
        assert!(copy.set_by_user());

        let other = ConfigSlot::shared(ConfigData::Bool(true), false);
        let o = other.clone();
        set_populate_hook(Some(Rc::new(move |_: &str| Some(o.clone()))));
        flush_caches();
        // an integer reads bool storage
        assert_eq!(v.get(), 1);
        assert!(!v.set_by_user());
        set_populate_hook(None);
        flush_caches();
        assert!(!v.good());
    }

    #[test]
    #[should_panic(expected = "went really fucking wrong")]
    fn unknown_name_with_a_manager_panics() {
        set_populate_hook(Some(Rc::new(|_: &str| None)));
        let _ = ConfigValue::<i64>::new("nope");
    }
}
