// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a boolean option.
#[derive(Clone, Debug, Default)]
pub struct BoolValueOptions {
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A boolean option.
#[derive(Debug)]
pub struct BoolValue {
    base: ValueBase,
    val: Mut<ConfigValue<bool>>,
    default: bool,
}

impl BoolValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: bool,
        options: BoolValueOptions,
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

    pub fn value(&self) -> bool {
        if !self.val.borrow().good() {
            return false;
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> bool {
        self.default
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<bool>> {
        &self.val
    }
}

impl IValue for BoolValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<bool>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for BoolValue {}
impl_castable!(BoolValue: dyn IValue);
