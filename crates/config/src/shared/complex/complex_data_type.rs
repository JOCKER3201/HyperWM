// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

/// The kind of a complex option value.
#[repr(i8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConfigValueDataTypes {
    Invalid = -1,
    Gradient = 0,
    CssValue = 1,
    FontWeight = 2,
}

/// A complex option value: a gradient, a CSS-style gap or a font weight.
pub trait IComplexConfigValue {
    fn get_data_type(&self) -> ConfigValueDataTypes;

    fn to_string(&self) -> String;
}
