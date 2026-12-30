// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, Validator, ValueBase};
use crate::config_value::ConfigValue;
use crate::shared::types::Vec2;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a two-component vector option.
#[derive(Clone, Debug, Default)]
pub struct Vec2ValueOptions {
    pub validator: Option<Validator<Vec2>>,
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A two-component vector option.
#[derive(Debug)]
pub struct Vec2Value {
    base: ValueBase,
    val: Mut<ConfigValue<Vec2>>,
    validator: Option<Validator<Vec2>>,
    default: Vec2,
}

impl Vec2Value {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: Vec2,
        options: Vec2ValueOptions,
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
            default: def,
        }
    }

    pub fn value(&self) -> Vec2 {
        if !self.val.borrow().good() {
            return self.default;
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> Vec2 {
        self.default
    }

    /// The validator, `None` when the option has none.
    pub fn validator(&self) -> Option<Validator<Vec2>> {
        self.validator.clone()
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<Vec2>> {
        &self.val
    }
}

impl IValue for Vec2Value {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Vec2>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for Vec2Value {}
impl_castable!(Vec2Value: dyn IValue);
