// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Types are identified by `std::any::TypeId`; names and descriptions are `&'static str` (every option is a literal).
// Validators are `Validator<T>`, defined here, which also record what a vec2 range or a string choice checks (`ValidatorInfo`) so the option descriptions and the catalogue can state it.

use std::any::TypeId;
use std::fmt;
use std::rc::Rc;

use hyperwm_utils::memory::Castable;

use crate::supplementary::prop_refresher::prop_refresher::PropRefreshBits;

/// The data every option value carries.
#[derive(Clone, Debug)]
pub struct ValueBase {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) deprecation_notice: Option<&'static str>,

    pub(crate) refresh_props: PropRefreshBits,
}

impl ValueBase {
    /// Creates the data of an option: its refresh flags, deprecation notice,
    /// name and description.
    pub fn new(
        refresh_props: PropRefreshBits,
        deprecation_notice: Option<&'static str>,
        name: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            name,
            description,
            deprecation_notice,
            refresh_props,
        }
    }
}

/// An option of the option table.
pub trait IValue: Castable {
    fn value_base(&self) -> &ValueBase;

    fn underlying(&self) -> TypeId;

    fn name(&self) -> &'static str {
        i_value_name_base(self)
    }

    fn description(&self) -> &'static str {
        i_value_description_base(self)
    }

    fn refresh_bits(&self) -> PropRefreshBits {
        i_value_refresh_bits_base(self)
    }

    fn commence(&self);

    fn deprecation_notice(&self) -> Option<&'static str> {
        i_value_deprecation_notice_base(self)
    }
}

pub fn i_value_name_base(this: &(impl IValue + ?Sized)) -> &'static str {
    this.value_base().name
}

pub fn i_value_description_base(this: &(impl IValue + ?Sized)) -> &'static str {
    this.value_base().description
}

pub fn i_value_refresh_bits_base(this: &(impl IValue + ?Sized)) -> PropRefreshBits {
    this.value_base().refresh_props
}

pub fn i_value_deprecation_notice_base(this: &(impl IValue + ?Sized)) -> Option<&'static str> {
    this.value_base().deprecation_notice
}

/// What a validator checks, kept as data next to the function.
#[derive(Clone, PartialEq, Debug)]
pub enum ValidatorInfo {
    /// A vec2 range: the minimum and maximum of x and y.
    Vec2Range {
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
    },
    /// A string choice: an entry ending in `*` is a prefix.
    StrChoice(Vec<String>),
    /// Any other function.
    Custom,
}

/// The function of a `Validator`.
pub type ValidatorFn<T> = dyn Fn(&T) -> Result<(), String>;

/// A validator: a function that accepts a value or returns the reason it is
/// invalid, together with a description of what it checks.
pub struct Validator<T: ?Sized + 'static> {
    func: Rc<ValidatorFn<T>>,
    info: ValidatorInfo,
}

impl<T: ?Sized + 'static> Validator<T> {
    pub fn new(info: ValidatorInfo, func: impl Fn(&T) -> Result<(), String> + 'static) -> Self {
        Self {
            func: Rc::new(func),
            info,
        }
    }

    pub fn call(&self, v: &T) -> Result<(), String> {
        (self.func)(v)
    }

    pub fn info(&self) -> &ValidatorInfo {
        &self.info
    }
}

impl<T: ?Sized + 'static> Clone for Validator<T> {
    fn clone(&self) -> Self {
        Self {
            func: self.func.clone(),
            info: self.info.clone(),
        }
    }
}

impl<T: ?Sized + 'static> fmt::Debug for Validator<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Validator")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}
