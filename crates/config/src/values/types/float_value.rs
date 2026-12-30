// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::shared::types::Float;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a float option.
#[derive(Clone, Debug, Default)]
pub struct FloatValueOptions {
    pub min: Option<Float>,
    pub max: Option<Float>,
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A float option.
#[derive(Debug)]
pub struct FloatValue {
    base: ValueBase,
    pub min: Option<Float>,
    pub max: Option<Float>,
    val: Mut<ConfigValue<Float>>,
    default: Float,
}

impl FloatValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: Float,
        options: FloatValueOptions,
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
            val: Mut::new(ConfigValue::default()),
            default: def,
        }
    }

    pub fn value(&self) -> Float {
        if !self.val.borrow().good() {
            // An unbound value reads as zero, not as the default.
            return 0.0;
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> Float {
        self.default
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<Float>> {
        &self.val
    }
}

impl IValue for FloatValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Float>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for FloatValue {}
impl_castable!(FloatValue: dyn IValue);
