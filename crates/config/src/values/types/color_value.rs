// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::shared::types::Integer;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a colour option.
#[derive(Clone, Debug, Default)]
pub struct ColorValueOptions {
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A colour option: a colour as `0xAARRGGBB` in an integer.
#[derive(Debug)]
pub struct ColorValue {
    base: ValueBase,
    val: Mut<ConfigValue<Integer>>,
    default: Integer,
}

impl ColorValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: Integer,
        options: ColorValueOptions,
    ) -> Self {
        Self {
            base: ValueBase::new(
                options.refresh,
                options.deprecation_notice,
                name,
                description,
            ),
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

impl IValue for ColorValue {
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

impl Object for ColorValue {}
impl_castable!(ColorValue: dyn IValue);
