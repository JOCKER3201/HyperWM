// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test support for the unit blur's tests: every option served at its
// default from the option table, with the case's overrides on top.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section 7.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_utils::memory::dynamic_pointer_cast;

thread_local! {
    /// Options a case sets on top of the defaults.
    static OVERRIDES: RefCell<HashMap<String, ConfigData>> = RefCell::new(HashMap::new());
}

/// Sets an option for the rest of the case (`Options` clears the overrides):
/// `*ConfigValue(name).ptr() = value`.
pub fn set_option(name: &str, data: ConfigData) {
    OVERRIDES.with(|o| o.borrow_mut().insert(name.to_owned(), data));
    flush_caches();
}

/// The option's default from the option table, or the case's override.
fn option(name: &str) -> Option<ConfigData> {
    if let Some(data) = OVERRIDES.with(|o| o.borrow().get(name).cloned()) {
        return Some(data);
    }
    let values = config_values();
    let v = values.iter().find(|v| v.name() == name)?;
    Some(
        if let Some(b) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
            ConfigData::Bool(b.default_val())
        } else if let Some(i) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
            ConfigData::Int(i.default_val())
        } else if let Some(c) = dynamic_pointer_cast::<ColorValue, _>(v).try_deref() {
            ConfigData::Int(c.default_val())
        } else if let Some(f) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
            ConfigData::Float(f.default_val())
        } else {
            ConfigData::String(
                dynamic_pointer_cast::<StringValue, _>(v)
                    .try_deref()?
                    .default_val(),
            )
        },
    )
}

/// The options for one case: installed on creation, removed on drop.
pub struct Options;

impl Options {
    /// Serves the defaults with `overrides` on top.
    pub fn new(overrides: &[(&str, ConfigData)]) -> Options {
        OVERRIDES.with(|o| {
            let mut o = o.borrow_mut();
            o.clear();
            for (name, data) in overrides {
                o.insert((*name).to_owned(), data.clone());
            }
        });
        set_populate_hook(Some(Rc::new(|name: &str| {
            option(name).map(|data| ConfigSlot::shared(data, false))
        })));
        flush_caches();
        Options
    }
}

impl Drop for Options {
    fn drop(&mut self) {
        OVERRIDES.with(|o| o.borrow_mut().clear());
        set_populate_hook(None);
        flush_caches();
    }
}
