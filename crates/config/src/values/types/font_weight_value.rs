// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The default arguments of the constructor (`def = 400`, no options) are written at the call sites.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::shared::complex::complex_data_type::IComplexConfigValue;
use crate::shared::complex::complex_data_types::FontWeightConfigValueData;
use crate::shared::types::Integer;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a font weight option.
#[derive(Clone, Debug, Default)]
pub struct FontWeightValueOptions {
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A font weight option.
#[derive(Debug)]
pub struct FontWeightValue {
    base: ValueBase,
    val: Mut<ConfigValue<FontWeightConfigValueData>>,
    default: FontWeightConfigValueData,
}

impl FontWeightValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: Integer,
        options: FontWeightValueOptions,
    ) -> Self {
        Self {
            base: ValueBase::new(
                options.refresh,
                options.deprecation_notice,
                name,
                description,
            ),
            val: Mut::new(ConfigValue::default()),
            default: FontWeightConfigValueData::from_value(def),
        }
    }

    pub fn value(&self) -> FontWeightConfigValueData {
        if !self.val.borrow().good() {
            return self.default;
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> FontWeightConfigValueData {
        self.default
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<FontWeightConfigValueData>> {
        &self.val
    }
}

impl IValue for FontWeightValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<*const dyn IComplexConfigValue>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for FontWeightValue {}
impl_castable!(FontWeightValue: dyn IValue);
