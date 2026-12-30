// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::any::TypeId;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Mut, Object};

use super::i_value::{IValue, ValueBase};
use crate::config_value::ConfigValue;
use crate::shared::complex::complex_data_types::CssGapData;
use crate::shared::types::Integer;
use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// Options of a CSS-style gap option.
#[derive(Clone, Debug, Default)]
pub struct CssGapValueOptions {
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub refresh: PropRefreshBits,
    pub deprecation_notice: Option<&'static str>,
}

/// A CSS-style gap option.
#[derive(Debug)]
pub struct CssGapValue {
    base: ValueBase,
    pub min: Option<i64>,
    pub max: Option<i64>,
    val: Mut<ConfigValue<CssGapData>>,
    default: CssGapData,
}

impl CssGapValue {
    pub fn new(
        name: &'static str,
        description: &'static str,
        def: Integer,
        options: CssGapValueOptions,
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
            default: CssGapData::from_global(def),
        }
    }

    pub fn value(&self) -> CssGapData {
        if !self.val.borrow().good() {
            return self.default;
        }

        self.val.borrow().get()
    }

    pub fn default_val(&self) -> CssGapData {
        self.default
    }

    /// The live value, for the config manager.
    pub fn config_value(&self) -> &Mut<ConfigValue<CssGapData>> {
        &self.val
    }
}

impl IValue for CssGapValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<CssGapData>()
    }

    fn commence(&self) {
        self.val.set(ConfigValue::new(self.base.name));
    }
}

impl Object for CssGapValue {}
impl_castable!(CssGapValue: dyn IValue);
