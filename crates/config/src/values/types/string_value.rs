// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, Validator, ValueBase};
use crate::config_value::ConfigValue;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a string option.
#[derive(Clone, Debug, Default)]
pub struct StringValueOptions {
    pub validator: Option<Validator<str>>,
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A string option.
#[derive(Debug)]
pub struct StringValue {
    base: ValueBase,
    val: Mut<ConfigValue<String>>,
    validator: Option<Validator<str>>,
    default: String,
}

impl StringValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: &str,
        options: StringValueOptions,
    ) -> Self {
        Self {
            base: ValueBase::new(
                options.refresh,
                options.deprecation_notice,
                name,
                description,
            ),
            val: Mut::new(ConfigValue::default()),
            validator: options.validator,
            default: def.to_string(),
        }
    }

    pub fn value(&self) -> String {
        if !self.val.borrow().good() {
            return self.default.clone();
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> String {
        self.default.clone()
    }

    /// The validator, `None` when the option has none.
    pub fn validator(&self) -> Option<Validator<str>> {
        self.validator.clone()
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<String>> {
        &self.val
    }
}

impl IValue for StringValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<String>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for StringValue {}
impl_castable!(StringValue: dyn IValue);
