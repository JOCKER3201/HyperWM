// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::helpers::color::ColorRgba;
use crate::shared::complex::complex_data_types::GradientValueData;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a gradient option.
#[derive(Clone, Debug, Default)]
pub struct GradientValueOptions {
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A gradient option.
#[derive(Debug)]
pub struct GradientValue {
    base: ValueBase,
    val: Mut<ConfigValue<GradientValueData>>,
    default: GradientValueData,
}

impl GradientValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: ColorRgba,
        options: GradientValueOptions,
    ) -> Self {
        Self {
            base: ValueBase::new(
                options.refresh,
                options.deprecation_notice,
                name,
                description,
            ),
            val: Mut::new(ConfigValue::default()),
            default: GradientValueData::from_color(def),
        }
    }

    pub fn value(&self) -> GradientValueData {
        if !self.val.borrow().good() {
            return self.default.clone();
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> GradientValueData {
        self.default.clone()
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<GradientValueData>> {
        &self.val
    }
}

impl IValue for GradientValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<GradientValueData>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for GradientValue {}
impl_castable!(GradientValue: dyn IValue);
