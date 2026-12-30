// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The transformer is an `Option<Rc<dyn Fn(T) -> T>>`; `get` returns the (transformed) value.

use std::fmt;
use std::rc::Rc;

use crate::config::config_value::{ConfigDataType, ConfigValue};

/// Reads the target option when the user set
/// it, else the (optionally transformed) fallback option.
pub struct RedirectableConfigValue<T> {
    target: ConfigValue<T>,
    fallback: ConfigValue<T>,
    transformer: Option<Rc<dyn Fn(T) -> T>>,
}

impl<T> Default for RedirectableConfigValue<T> {
    fn default() -> Self {
        Self {
            target: ConfigValue::default(),
            fallback: ConfigValue::default(),
            transformer: None,
        }
    }
}

impl<T> fmt::Debug for RedirectableConfigValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedirectableConfigValue")
            .field("target", &self.target)
            .field("fallback", &self.fallback)
            .field("transformer", &self.transformer.is_some())
            .finish()
    }
}

impl<T: ConfigDataType> RedirectableConfigValue<T> {
    /// Creates a new instance.
    pub fn new(val: &str, fallback: &str, transformer: Option<Rc<dyn Fn(T) -> T>>) -> Self {
        Self {
            target: ConfigValue::new(val),
            fallback: ConfigValue::new(fallback),
            transformer,
        }
    }

    /// `operator*`.
    #[track_caller]
    pub fn get(&self) -> T {
        if self.target.set_by_user() {
            return self.target.get();
        }

        match &self.transformer {
            Some(t) => t(self.fallback.get()),
            None => self.fallback.get(),
        }
    }

    pub fn good(&self) -> bool {
        self.target.good() && self.fallback.good()
    }
}
