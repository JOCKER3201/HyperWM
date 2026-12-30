// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The option map is `OptionMap`, a list in declaration order (see config_values.rs).

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::shared::types::Integer;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;
use crate::values::config_values::OptionMap;

/// Options of a integer option.
#[derive(Clone, Debug, Default)]
pub struct IntValueOptions {
    pub min: Option<Integer>,
    pub max: Option<Integer>,
    pub map: Option<OptionMap>,
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A integer option.
#[derive(Debug)]
pub struct IntValue {
    base: ValueBase,
    pub min: Option<Integer>,
    pub max: Option<Integer>,
    pub map: Option<OptionMap>,
    val: Mut<ConfigValue<Integer>>,
    default: Integer,
}

impl IntValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: Integer,
        options: IntValueOptions,
    ) -> Self {
        Self {
            base: ValueBase::new(
                options.refresh,
                options.deprecation_notice,
                name,
                description,
            ),
            min: options.min,
            max: options.max,
            map: options.map,
            val: Mut::new(ConfigValue::default()),
            default: def,
        }
    }

    pub fn value(&self) -> Integer {
        if !self.val.borrow().good() {
            return self.default;
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> Integer {
        self.default
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<Integer>> {
        &self.val
    }
}

impl IValue for IntValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Integer>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for IntValue {}
impl_castable!(IntValue: dyn IValue);
