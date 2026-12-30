// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The typed configuration values of the configuration manager: they parse GVariant values (the file layer's and the runtime layer's values in the option's GVariant type) with the checks, errors and messages of the option types. No scripting language is involved.
// `IConfigValue` is the value interface and `Config*` are the value types; `parse` takes the GVariant value. The value kinds map onto GVariant as follows: boolean `b`; integer any integer type; number an integer type or `d`; string `s` (`o`, `g`); table an array, tuple or dictionary (`a{sv}` for named fields). Numbers are accepted as strings (written as the scripting conventions write them) and numeric strings as numbers. A `v` around a value is looked through.
// Besides the table forms, CSS gaps take the schema's `(xxxx)` (top, right, bottom, left) and gradients the schema's `(axd)` (colors as 0xAARRGGBB integers, angle in degrees).
// `to_variant` returns the value in the schema's GVariant form (an empty string for STRVAL_EMPTY).
// The data and the set-by-user flag live in a `ConfigSlot` shared with the `ConfigValue`s bound to the option.
// `underlying()` is the `TypeId` of the stored data (for the font weight: its data type).
// The `as_*` accessors of the base panic with assertion messages.
// An option map is a list in declaration order, so the "acceptable values" message lists the names in that order.

use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;

use hypertk_gvariant::Variant;
use hyperwm_config::config_value::{ConfigData, ConfigSlot, ConfigSlotRef};
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::macros::STRVAL_EMPTY;
use hyperwm_config::shared::complex::complex_data_type::IComplexConfigValue;
use hyperwm_config::shared::complex::complex_data_types::{
    CssGapData, FontWeightConfigValueData, GradientValueData, WEIGHTS,
};
use hyperwm_config::shared::types::{Float, Integer, Vec2};
use hyperwm_config::supplementary::prop_refresher::prop_refresher::PropRefreshBits;
use hyperwm_config::values::config_values::{
    BoolValue, ColorValue, CssGapValue, FloatValue, FontWeightValue, GradientValue, IValue,
    IntValue, OptionMap, StringValue, Validator, Vec2Value,
};
use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Castable, Object, Sp, Up, dynamic_pointer_cast, make_unique};
use hyperwm_utils::string::string::is_number;
use hyperwm_utils::upcast;

use crate::config::shared::parser_utils::parser_utils;
use crate::helpers::math::expression::{ExpressionVec2, parse_expression_vec2};

/// The kind of a value parse error.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ParseErrorCode {
    #[default]
    Ok = 0,
    OutOfRange,
    BadValue,
    BadType,
}

/// The result of parsing a value: success or an error with its code and message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParseError {
    pub error_code: ParseErrorCode,
    pub message: String,
}

impl ParseError {
    pub fn ok() -> Self {
        Self::default()
    }

    pub fn new(error_code: ParseErrorCode, message: impl Into<String>) -> Self {
        Self {
            error_code,
            message: message.into(),
        }
    }

    pub fn is_ok(&self) -> bool {
        self.error_code == ParseErrorCode::Ok
    }
}

// --- Value kinds of GVariant values --------------------------------------

/// The value inside any `v` wrappers.
pub fn unwrap_variant(v: &Variant) -> &Variant {
    let mut v = v;
    while let Variant::Variant(inner) = v {
        v = inner;
    }
    v
}

/// A configuration number: an integer or a float.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConfigNumber {
    Integer(i64),
    Float(f64),
}

impl ConfigNumber {
    pub fn as_f64(self) -> f64 {
        match self {
            ConfigNumber::Integer(i) => i as f64,
            ConfigNumber::Float(f) => f,
        }
    }
}

/// Parses a number from a string: decimal or hexadecimal integers and
/// decimal floats, surrounded by whitespace.
pub fn parse_config_number(s: &str) -> Option<ConfigNumber> {
    let t = s.trim_matches(|c: char| c.is_ascii_whitespace());
    if t.is_empty() {
        return None;
    }
    let (neg, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        if !hex.is_empty() && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            // hexadecimal integers wrap around
            let mut v: u64 = 0;
            for c in hex.bytes() {
                v = v
                    .wrapping_mul(16)
                    .wrapping_add((c as char).to_digit(16).unwrap_or(0) as u64);
            }
            let v = v as i64;
            return Some(ConfigNumber::Integer(if neg {
                v.wrapping_neg()
            } else {
                v
            }));
        }
        return None;
    }
    if !body
        .bytes()
        .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'))
        || !body.bytes().any(|c| c.is_ascii_digit())
    {
        return None;
    }
    if body.bytes().all(|c| c.is_ascii_digit()) {
        if let Ok(v) = t.parse::<i64>() {
            return Some(ConfigNumber::Integer(v));
        }
    }
    t.parse::<f64>().ok().map(ConfigNumber::Float)
}

/// The `%.14g` number format.
fn format_g14(v: f64) -> String {
    if v.is_nan() {
        return if v.is_sign_negative() {
            "-nan".into()
        } else {
            "nan".into()
        };
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let sci = format!("{:.13e}", v);
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if !(-4..14).contains(&exp) {
        let mut m = mantissa.to_string();
        if m.contains('.') {
            while m.ends_with('0') {
                m.pop();
            }
            if m.ends_with('.') {
                m.pop();
            }
        }
        return format!("{}e{}{:02}", m, if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let decimals = (13 - exp).max(0) as usize;
    let mut f = format!("{:.*}", decimals, v);
    if f.contains('.') {
        while f.ends_with('0') {
            f.pop();
        }
        if f.ends_with('.') {
            f.pop();
        }
    }
    f
}

/// The string form of a number (floats with an integral value keep a `.0`).
pub fn config_number_to_string(n: ConfigNumber) -> String {
    match n {
        ConfigNumber::Integer(i) => i.to_string(),
        ConfigNumber::Float(f) => {
            let s = format_g14(f);
            if s.bytes().all(|c| c.is_ascii_digit() || c == b'-') {
                format!("{s}.0")
            } else {
                s
            }
        }
    }
}

/// A boolean value.
pub fn variant_bool(v: &Variant) -> Option<bool> {
    unwrap_variant(v).as_bool()
}

/// An integer value (numbers of an integer type).
pub fn variant_integer(v: &Variant) -> Option<i64> {
    match unwrap_variant(v) {
        Variant::Handle(_) => None,
        other => other.as_i64(),
    }
}

/// The number a value holds, without string coercion.
fn variant_number_value(v: &Variant) -> Option<ConfigNumber> {
    let v = unwrap_variant(v);
    if let Some(i) = variant_integer(v) {
        return Some(ConfigNumber::Integer(i));
    }
    v.as_f64().map(ConfigNumber::Float)
}

/// A number value (numeric strings count).
pub fn variant_number(v: &Variant) -> Option<f64> {
    if let Some(n) = variant_number_value(v) {
        return Some(n.as_f64());
    }
    unwrap_variant(v)
        .as_str()
        .and_then(parse_config_number)
        .map(ConfigNumber::as_f64)
}

/// An integer, or a float or numeric string with an exact integer value;
/// 0 otherwise.
pub fn variant_to_integer(v: &Variant) -> i64 {
    if let Some(i) = variant_integer(v) {
        return i;
    }
    let n = match variant_number_value(v) {
        Some(n) => Some(n),
        None => unwrap_variant(v).as_str().and_then(parse_config_number),
    };
    match n {
        Some(ConfigNumber::Integer(i)) => i,
        Some(ConfigNumber::Float(f))
            if f.fract() == 0.0 && f >= i64::MIN as f64 && f < i64::MAX as f64 =>
        {
            f as i64
        }
        _ => 0,
    }
}

/// A string value (numbers count).
pub fn variant_string(v: &Variant) -> Option<String> {
    if let Some(n) = variant_number_value(v) {
        return Some(config_number_to_string(n));
    }
    unwrap_variant(v).as_str().map(str::to_string)
}

/// Whether a value is a string, without number coercion.
pub fn is_string_variant(v: &Variant) -> bool {
    unwrap_variant(v).as_str().is_some()
}

/// Whether a value is an array or a tuple.
pub fn is_table_variant(v: &Variant) -> bool {
    matches!(unwrap_variant(v), Variant::Array(..) | Variant::Tuple(_))
}

/// The positional elements of an array or a tuple; a dictionary has none.
pub fn table_elements(v: &Variant) -> Option<Vec<&Variant>> {
    match unwrap_variant(v) {
        Variant::Tuple(items) => Some(items.iter().collect()),
        Variant::Array(_, items) => {
            if items.iter().any(|i| matches!(i, Variant::DictEntry(..))) {
                Some(Vec::new())
            } else {
                Some(items.iter().collect())
            }
        }
        _ => None,
    }
}

/// The value of a string key of a dictionary (`a{s*}`), `None` otherwise.
pub fn table_field<'a>(v: &'a Variant, field: &str) -> Option<&'a Variant> {
    match unwrap_variant(v) {
        Variant::Array(_, items) => items.iter().find_map(|e| match e {
            Variant::DictEntry(k, val) if unwrap_variant(k).as_str() == Some(field) => {
                Some(unwrap_variant(val))
            }
            _ => None,
        }),
        _ => None,
    }
}

/// The (key, value) pairs of a dictionary with string keys, in order.
pub fn table_pairs(v: &Variant) -> Vec<(String, &Variant)> {
    match unwrap_variant(v) {
        Variant::Array(_, items) => items
            .iter()
            .filter_map(|e| match e {
                Variant::DictEntry(k, val) => unwrap_variant(k)
                    .as_str()
                    .map(|k| (k.to_string(), unwrap_variant(val))),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A GVariant string array.
fn string_array(items: &[String]) -> Variant {
    Variant::string_array(items)
}

// --- the base -------------------------------------------------------------

/// The data members shared by the typed config values.
#[derive(Debug)]
pub struct ConfigValueBase {
    slot: ConfigSlotRef,
    refresh_bits: Cell<PropRefreshBits>,
    deprecated: Cell<Option<&'static str>>,
}

impl ConfigValueBase {
    pub fn new(data: ConfigData) -> Self {
        Self {
            slot: ConfigSlot::shared(data, false),
            refresh_bits: Cell::new(0),
            deprecated: Cell::new(None),
        }
    }

    fn store(&self, data: ConfigData) {
        self.slot.set_data(data);
        self.slot.set_set_by_user(true);
    }
}

/// The typed config value interface.
pub trait IConfigValue: Castable {
    fn value_base(&self) -> &ConfigValueBase;

    fn parse(&self, v: &Variant) -> ParseError;
    fn underlying(&self) -> TypeId;
    /// `data()`: the stored data.
    fn data(&self) -> ConfigData {
        self.value_base().slot.data()
    }
    fn to_string(&self) -> String;
    /// `push`.
    fn to_variant(&self) -> Variant;
    fn reset(&self);

    fn as_int(&self) -> Integer {
        panic!("Config value cannot be read as int");
    }
    fn as_float(&self) -> Float {
        panic!("Config value cannot be read as float");
    }
    fn as_vec2(&self) -> Vec2 {
        panic!("Config value cannot be read as vec2");
    }
    fn as_string(&self) -> String {
        panic!("Config value cannot be read as string");
    }

    fn reset_set_by_user(&self) {
        self.value_base().slot.set_set_by_user(false);
    }
    fn set_by_user(&self) -> bool {
        self.value_base().slot.set_by_user()
    }
    fn set_refresh_bits(&self, bits: PropRefreshBits) {
        self.value_base().refresh_bits.set(bits);
    }
    fn refresh_bits(&self) -> PropRefreshBits {
        self.value_base().refresh_bits.get()
    }
    fn deprecation_notice(&self) -> Option<&'static str> {
        self.value_base().deprecated.get()
    }
    fn set_deprecated(&self, x: &'static str) {
        self.value_base().deprecated.set(Some(x));
    }

    /// The shared storage (data and set-by-user flag).
    fn slot(&self) -> ConfigSlotRef {
        self.value_base().slot.clone()
    }
}

// --- bool -------------------------------------------------------------------

/// A boolean option value.
#[derive(Debug)]
pub struct ConfigBool {
    base: ConfigValueBase,
    default: bool,
}

impl ConfigBool {
    pub fn new(def: bool) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::Bool(def)),
            default: def,
        }
    }

    pub fn parsed(&self) -> bool {
        self.base
            .slot
            .with_data(|d| matches!(d, ConfigData::Bool(true)))
    }
}

impl IConfigValue for ConfigBool {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        if let Some(number) = variant_number(v).filter(|_| variant_bool(v).is_none()) {
            if number != 0.0 && number != 1.0 {
                return ParseError::new(
                    ParseErrorCode::BadType,
                    "boolean type requires a bool, or 0/1.",
                );
            }

            self.base.store(ConfigData::Bool(number != 0.0));
            return ParseError::ok();
        }

        if let Some(b) = variant_bool(v) {
            self.base.store(ConfigData::Bool(b));
            return ParseError::ok();
        }

        ParseError::new(ParseErrorCode::BadType, "boolean type requires a bool")
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<bool>()
    }

    fn to_string(&self) -> String {
        if self.parsed() {
            "1".into()
        } else {
            "0".into()
        }
    }

    fn to_variant(&self) -> Variant {
        Variant::Boolean(self.parsed())
    }

    fn as_int(&self) -> Integer {
        if self.parsed() { 1 } else { 0 }
    }

    fn reset(&self) {
        self.base.slot.set_data(ConfigData::Bool(self.default));
    }
}

impl Object for ConfigBool {}
impl_castable!(ConfigBool: dyn IConfigValue);

// --- int --------------------------------------------------------------------

/// An integer option value.
#[derive(Debug)]
pub struct ConfigInt {
    base: ConfigValueBase,
    default: Integer,
    min: Option<Integer>,
    max: Option<Integer>,
    map: Option<OptionMap>,
}

impl ConfigInt {
    pub fn new(
        def: Integer,
        min: Option<Integer>,
        max: Option<Integer>,
        map: Option<OptionMap>,
    ) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::Int(def)),
            default: def,
            min,
            max,
            map,
        }
    }

    pub fn with_default(def: Integer) -> Self {
        Self::new(def, None, None, None)
    }

    pub fn ranged(def: Integer, min: Integer, max: Integer) -> Self {
        Self::new(def, Some(min), Some(max), None)
    }

    pub fn parsed(&self) -> Integer {
        self.base.slot.with_data(|d| match d {
            ConfigData::Int(i) => *i,
            _ => 0,
        })
    }
}

impl IConfigValue for ConfigInt {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        if let Some(b) = variant_bool(v) {
            let data: Integer = if b { 1 } else { 0 };

            if let Some(min) = self.min.filter(|min| data < *min) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!(
                        "value {} (automatically casted from boolean) is less than the minimum of {}",
                        if data != 0 { "true" } else { "false" },
                        min
                    ),
                );
            }

            if let Some(max) = self.max.filter(|max| data > *max) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!(
                        "value {} (automatically casted from boolean) is more than the maximum of {}",
                        if data != 0 { "true" } else { "false" },
                        max
                    ),
                );
            }

            self.base.store(ConfigData::Int(data));
            return ParseError::ok();
        }

        if let (Some(s), None) = (variant_string(v), variant_integer(v)) {
            let Some(map) = &self.map else {
                return ParseError::new(
                    ParseErrorCode::BadType,
                    "integer type requires a bool or an integer",
                );
            };

            let Some((_, value)) = map.iter().find(|(k, _)| *k == s) else {
                let keys = map
                    .iter()
                    .map(|(k, _)| format!("\"{k}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                return ParseError::new(
                    ParseErrorCode::BadValue,
                    format!("unknown string value \"{s}\", acceptable values are: {keys}"),
                );
            };

            self.base.store(ConfigData::Int(*value));
            return ParseError::ok();
        }

        if let Some(data) = variant_integer(v) {
            if let Some(min) = self.min.filter(|min| data < *min) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("value {data} is less than the minimum of {min}"),
                );
            }

            if let Some(max) = self.max.filter(|max| data > *max) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("value {data} is more than the maximum of {max}"),
                );
            }

            self.base.store(ConfigData::Int(data));
            return ParseError::ok();
        }

        ParseError::new(
            ParseErrorCode::BadType,
            "integer type requires a bool or an integer",
        )
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Integer>()
    }

    fn to_string(&self) -> String {
        self.parsed().to_string()
    }

    fn to_variant(&self) -> Variant {
        Variant::Int64(self.parsed())
    }

    fn as_int(&self) -> Integer {
        self.parsed()
    }

    fn reset(&self) {
        self.base.slot.set_data(ConfigData::Int(self.default));
    }
}

impl Object for ConfigInt {}
impl_castable!(ConfigInt: dyn IConfigValue);

// --- float ------------------------------------------------------------------

/// A floating-point option value.
#[derive(Debug)]
pub struct ConfigFloat {
    base: ConfigValueBase,
    default: Float,
    min: Option<Float>,
    max: Option<Float>,
}

impl ConfigFloat {
    pub fn new(def: Float, min: Option<Float>, max: Option<Float>) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::Float(def)),
            default: def,
            min,
            max,
        }
    }

    pub fn with_default(def: Float) -> Self {
        Self::new(def, None, None)
    }

    pub fn ranged(def: Float, min: Float, max: Float) -> Self {
        Self::new(def, Some(min), Some(max))
    }

    pub fn parsed(&self) -> Float {
        self.base.slot.with_data(|d| match d {
            ConfigData::Float(f) => *f,
            _ => 0.0,
        })
    }
}

impl IConfigValue for ConfigFloat {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        if let Some(b) = variant_bool(v) {
            let data: i32 = if b { 1 } else { 0 };

            if let Some(min) = self.min.filter(|min| (data as Float) < *min) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!(
                        "value {} (automatically casted from boolean) is less than the minimum of {}",
                        if data != 0 { "true" } else { "false" },
                        min
                    ),
                );
            }

            if let Some(max) = self.max.filter(|max| (data as Float) > *max) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!(
                        "value {} (automatically casted from boolean) is more than the maximum of {}",
                        if data != 0 { "true" } else { "false" },
                        max
                    ),
                );
            }

            self.base.store(ConfigData::Float(data as Float));
            return ParseError::ok();
        }

        if let Some(data) = variant_integer(v) {
            if let Some(min) = self.min.filter(|min| (data as Float) < *min) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("value {data} is less than the minimum of {min:.2}"),
                );
            }

            if let Some(max) = self.max.filter(|max| (data as Float) > *max) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("value {data} is more than the maximum of {max:.2}"),
                );
            }

            self.base.store(ConfigData::Float(data as Float));
            return ParseError::ok();
        }

        if let Some(data) = variant_number(v) {
            if let Some(min) = self.min.filter(|min| data < *min as f64) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("value {data:.2} is less than the minimum of {min:.2}"),
                );
            }

            if let Some(max) = self.max.filter(|max| data > *max as f64) {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("value {data:.2} is more than the maximum of {max:.2}"),
                );
            }

            self.base.store(ConfigData::Float(data as Float));
            return ParseError::ok();
        }

        ParseError::new(ParseErrorCode::BadType, "float type requires a number")
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Float>()
    }

    fn to_string(&self) -> String {
        // Fixed notation with six decimals.
        format!("{:.6}", self.parsed())
    }

    fn to_variant(&self) -> Variant {
        Variant::Double(self.parsed() as f64)
    }

    fn as_float(&self) -> Float {
        self.parsed()
    }

    fn reset(&self) {
        self.base.slot.set_data(ConfigData::Float(self.default));
    }
}

impl Object for ConfigFloat {}
impl_castable!(ConfigFloat: dyn IConfigValue);

// --- string -------------------------------------------------------------------

/// A string option value.
#[derive(Debug)]
pub struct ConfigString {
    base: ConfigValueBase,
    default: String,
    validator: Option<Validator<str>>,
}

impl ConfigString {
    pub fn new(def: &str, validator: Option<Validator<str>>) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::String(def.to_string())),
            default: def.to_string(),
            validator,
        }
    }

    pub fn with_default(def: &str) -> Self {
        Self::new(def, None)
    }

    pub fn parsed(&self) -> String {
        self.base.slot.with_data(|d| match d {
            ConfigData::String(s) => s.clone(),
            _ => String::new(),
        })
    }
}

impl IConfigValue for ConfigString {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        let Some(s) = variant_string(v) else {
            return ParseError::new(ParseErrorCode::BadType, "string type requires a string");
        };

        if let Some(validator) = &self.validator {
            if let Err(e) = validator.call(&s) {
                return ParseError::new(ParseErrorCode::BadValue, e);
            }
        }

        self.base.store(ConfigData::String(s));
        ParseError::ok()
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<String>()
    }

    fn to_string(&self) -> String {
        self.parsed()
    }

    fn to_variant(&self) -> Variant {
        let s = self.parsed();
        if s == STRVAL_EMPTY {
            Variant::String(String::new())
        } else {
            Variant::String(s)
        }
    }

    fn as_string(&self) -> String {
        self.parsed()
    }

    fn reset(&self) {
        self.base
            .slot
            .set_data(ConfigData::String(self.default.clone()));
    }
}

impl Object for ConfigString {}
impl_castable!(ConfigString: dyn IConfigValue);

// --- color -------------------------------------------------------------------

fn parse_color_string(s: &str) -> Result<ColorRgba, String> {
    match parser_utils::parse_color(s) {
        Ok(v) => Ok(ColorRgba::from_hex(v as u64)),
        Err(_) => Err(format!("invalid color \"{s}\"")),
    }
}

/// A colour option value.
#[derive(Debug)]
pub struct ConfigColor {
    base: ConfigValueBase,
    default: Integer,
}

impl ConfigColor {
    pub fn new(def: Integer) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::Int(def)),
            default: def,
        }
    }

    pub fn parsed(&self) -> Integer {
        self.base.slot.with_data(|d| match d {
            ConfigData::Int(i) => *i,
            _ => 0,
        })
    }
}

impl IConfigValue for ConfigColor {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        if let Some(data) = variant_string(v) {
            let col = match parse_color_string(&data) {
                Ok(c) => c,
                Err(e) => return ParseError::new(ParseErrorCode::BadValue, e),
            };

            self.base
                .store(ConfigData::Int(col.get_as_hex() as Integer));
            return ParseError::ok();
        }

        ParseError::new(
            ParseErrorCode::BadType,
            "color type requires a color string",
        )
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Integer>()
    }

    fn to_string(&self) -> String {
        format!("0x{:08X}", self.parsed() as u32)
    }

    /// The schema stores colors as integers (0xAARRGGBB).
    fn to_variant(&self) -> Variant {
        Variant::Int64(self.parsed())
    }

    fn reset(&self) {
        self.base.slot.set_data(ConfigData::Int(self.default));
    }
}

impl Object for ConfigColor {}
impl_castable!(ConfigColor: dyn IConfigValue);

// --- vec2 -------------------------------------------------------------------

/// Reads exactly two numbers, with nothing left: two numbers
/// separated by whitespace.
fn two_numbers(input: &str) -> Option<(f64, f64)> {
    let mut parts = input.split_ascii_whitespace();
    let x = parts.next()?;
    let y = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let num = |s: &str| -> Option<f64> {
        match parse_config_number(s)? {
            ConfigNumber::Integer(i) if !s.contains("0x") && !s.contains("0X") => Some(i as f64),
            ConfigNumber::Float(f) => Some(f),
            ConfigNumber::Integer(_) => None,
        }
    };
    Some((num(x)?, num(y)?))
}

/// A two-component vector option value.
#[derive(Debug)]
pub struct ConfigVec2 {
    base: ConfigValueBase,
    default: Vec2,
    validator: Option<Validator<Vec2>>,
}

impl ConfigVec2 {
    pub fn new(def: Vec2, validator: Option<Validator<Vec2>>) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::Vec2(def)),
            default: def,
            validator,
        }
    }

    pub fn parsed(&self) -> Vec2 {
        self.base.slot.with_data(|d| match d {
            ConfigData::Vec2(v) => *v,
            _ => Vec2::default(),
        })
    }
}

impl IConfigValue for ConfigVec2 {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        let vec;

        if let Some(input) = variant_string(v) {
            let input = input.replace(',', " ");

            let Some((x, y)) = two_numbers(&input) else {
                return ParseError::new(
                    ParseErrorCode::BadValue,
                    "vec2 string requires exactly 2 numbers (e.g. \"1 1\")",
                );
            };

            vec = Vec2 {
                x: x as f32,
                y: y as f32,
            };
        } else {
            let Some(elements) = table_elements(v) else {
                return ParseError::new(
                    ParseErrorCode::BadType,
                    "vec2 type requires an array or string",
                );
            };

            if elements.len() != 2 {
                return ParseError::new(
                    ParseErrorCode::BadValue,
                    "vec2 type requires exactly 2 elements",
                );
            }

            let Some(x) = variant_number(elements[0]) else {
                return ParseError::new(ParseErrorCode::BadType, "vec2 elements must be numbers");
            };

            let Some(y) = variant_number(elements[1]) else {
                return ParseError::new(ParseErrorCode::BadType, "vec2 elements must be numbers");
            };

            vec = Vec2 {
                x: x as f32,
                y: y as f32,
            };
        }

        if let Some(validator) = &self.validator {
            if let Err(e) = validator.call(&vec) {
                return ParseError::new(ParseErrorCode::BadValue, e);
            }
        }

        self.base.store(ConfigData::Vec2(vec));
        ParseError::ok()
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<Vec2>()
    }

    fn to_string(&self) -> String {
        let d = self.parsed();
        format!("{} {}", d.x as i32, d.y as i32)
    }

    fn to_variant(&self) -> Variant {
        let d = self.parsed();
        Variant::Tuple(vec![
            Variant::Double(d.x as f64),
            Variant::Double(d.y as f64),
        ])
    }

    fn as_vec2(&self) -> Vec2 {
        self.parsed()
    }

    fn reset(&self) {
        self.base.slot.set_data(ConfigData::Vec2(self.default));
    }
}

impl Object for ConfigVec2 {}
impl_castable!(ConfigVec2: dyn IConfigValue);

// --- expression vec2 ----------------------------------------------------------

fn expression_vec2_element_to_string(v: &Variant) -> Result<String, String> {
    if let Some(i) = variant_integer(v) {
        return Ok(i.to_string());
    }

    if let Some(n) = variant_number(v).filter(|_| !is_string_variant(v)) {
        // Shortest round-trip notation.
        return Ok(format!("{n}"));
    }

    if let Some(s) = variant_string(v) {
        return Ok(s);
    }

    Err("expression vec2 elements must be strings or numbers".into())
}

/// A two-component option value that may be given as expressions.
#[derive(Debug)]
pub struct ConfigExpressionVec2 {
    base: ConfigValueBase,
    default: ExpressionVec2,
    data: RefCell<ExpressionVec2>,
}

impl ConfigExpressionVec2 {
    pub fn new(def: ExpressionVec2) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::String(def.to_string())),
            data: RefCell::new(def.clone()),
            default: def,
        }
    }

    pub fn parsed(&self) -> ExpressionVec2 {
        self.data.borrow().clone()
    }

    fn set(&self, vec: ExpressionVec2) {
        self.base.store(ConfigData::String(vec.to_string()));
        let old = self.data.replace(vec);
        drop(old);
    }
}

impl Default for ConfigExpressionVec2 {
    fn default() -> Self {
        Self::new(ExpressionVec2::default())
    }
}

impl IConfigValue for ConfigExpressionVec2 {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        let vec;

        if let Some(s) = variant_string(v) {
            match parse_expression_vec2(&s) {
                Ok(parsed) => vec = parsed,
                Err(e) => return ParseError::new(ParseErrorCode::BadValue, e),
            }
        } else {
            let Some(elements) = table_elements(v) else {
                return ParseError::new(
                    ParseErrorCode::BadType,
                    "expression vec2 type requires an array or string",
                );
            };

            if elements.len() != 2 {
                return ParseError::new(
                    ParseErrorCode::BadValue,
                    "expression vec2 type requires exactly 2 elements",
                );
            }

            let x = match expression_vec2_element_to_string(elements[0]) {
                Ok(x) => x,
                Err(e) => return ParseError::new(ParseErrorCode::BadType, e),
            };

            let y = match expression_vec2_element_to_string(elements[1]) {
                Ok(y) => y,
                Err(e) => return ParseError::new(ParseErrorCode::BadType, e),
            };

            if x.is_empty() || y.is_empty() {
                return ParseError::new(
                    ParseErrorCode::BadValue,
                    "expression vec2 elements must not be empty",
                );
            }

            vec = ExpressionVec2 { x, y };
        }

        self.set(vec);
        ParseError::ok()
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<ExpressionVec2>()
    }

    fn to_string(&self) -> String {
        self.data.borrow().to_string()
    }

    fn to_variant(&self) -> Variant {
        let d = self.parsed();
        Variant::Tuple(vec![Variant::String(d.x), Variant::String(d.y)])
    }

    fn reset(&self) {
        let def = self.default.clone();
        self.base.slot.set_data(ConfigData::String(def.to_string()));
        let old = self.data.replace(def);
        drop(old);
    }
}

impl Object for ConfigExpressionVec2 {}
impl_castable!(ConfigExpressionVec2: dyn IConfigValue);

// --- css gap -------------------------------------------------------------------

fn check_range(v: i64, field: &str, min: Option<i64>, max: Option<i64>) -> String {
    if let Some(min) = min.filter(|min| v < *min) {
        return format!("gap \"{field}\" value {v} is less than the minimum of {min}");
    }
    if let Some(max) = max.filter(|max| v > *max) {
        return format!("gap \"{field}\" value {v} is more than the maximum of {max}");
    }
    String::new()
}

/// A CSS-style gap option value (one to four sides).
#[derive(Debug)]
pub struct ConfigCssGap {
    base: ConfigValueBase,
    default: Integer,
    min: Option<i64>,
    max: Option<i64>,
}

impl ConfigCssGap {
    pub fn new(def: Integer, min: Option<i64>, max: Option<i64>) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::CssGap(CssGapData::from_global(def))),
            default: def,
            min,
            max,
        }
    }

    pub fn with_default(def: Integer) -> Self {
        Self::new(def, None, None)
    }

    pub fn parsed(&self) -> CssGapData {
        self.base.slot.with_data(|d| match d {
            ConfigData::CssGap(g) => *g,
            _ => CssGapData::default(),
        })
    }
}

impl IConfigValue for ConfigCssGap {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        // accept a plain integer
        if let Some(n) = variant_number(v).filter(|_| variant_bool(v).is_none()) {
            let v = n as i64;
            let e = check_range(v, "global", self.min, self.max);
            if !e.is_empty() {
                return ParseError::new(ParseErrorCode::OutOfRange, e);
            }
            let mut data = CssGapData::default();
            data.reset(v);
            self.base.store(ConfigData::CssGap(data));
            return ParseError::ok();
        }

        // The schema's (top, right, bottom, left) tuple.
        if let Variant::Tuple(items) = unwrap_variant(v) {
            if items.len() == 4 {
                let mut sides = [0i64; 4];
                for (i, (item, name)) in items
                    .iter()
                    .zip(["top", "right", "bottom", "left"])
                    .enumerate()
                {
                    let Some(n) = variant_integer(item)
                        .or_else(|| variant_number_value(item).map(|n| n.as_f64() as i64))
                    else {
                        return ParseError::new(
                            ParseErrorCode::BadType,
                            format!("css_gap \"{name}\" must be an integer"),
                        );
                    };
                    let e = check_range(n, name, self.min, self.max);
                    if !e.is_empty() {
                        return ParseError::new(ParseErrorCode::OutOfRange, e);
                    }
                    sides[i] = n;
                }
                self.base.store(ConfigData::CssGap(CssGapData::from_sides(
                    sides[0], sides[1], sides[2], sides[3],
                )));
                return ParseError::ok();
            }
        }

        if !is_table_variant(v) {
            return ParseError::new(
                ParseErrorCode::BadType,
                "css_gap type requires an integer or a table with optional \"top\", \"right\", \"bottom\", \"left\" fields",
            );
        }

        let read_field = |name: &str, fallback: i64| -> Result<i64, ParseError> {
            let mut val = fallback;
            if let Some(f) = table_field(v, name) {
                let Some(n) = variant_number(f) else {
                    return Err(ParseError::new(
                        ParseErrorCode::BadType,
                        format!("css_gap \"{name}\" must be an integer"),
                    ));
                };
                let _ = n;
                val = variant_to_integer(f);
                let e = check_range(val, name, self.min, self.max);
                if !e.is_empty() {
                    return Err(ParseError::new(ParseErrorCode::OutOfRange, e));
                }
            }
            Ok(val)
        };

        let top = match read_field("top", 0) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let right = match read_field("right", 0) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let bottom = match read_field("bottom", 0) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let left = match read_field("left", 0) {
            Ok(v) => v,
            Err(e) => return e,
        };

        self.base.store(ConfigData::CssGap(CssGapData::from_sides(
            top, right, bottom, left,
        )));
        ParseError::ok()
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<CssGapData>()
    }

    fn to_string(&self) -> String {
        IComplexConfigValue::to_string(&self.parsed())
    }

    fn to_variant(&self) -> Variant {
        let d = self.parsed();
        Variant::Tuple(vec![
            Variant::Int64(d.top),
            Variant::Int64(d.right),
            Variant::Int64(d.bottom),
            Variant::Int64(d.left),
        ])
    }

    fn reset(&self) {
        self.base
            .slot
            .set_data(ConfigData::CssGap(CssGapData::from_global(self.default)));
    }
}

impl Object for ConfigCssGap {}
impl_castable!(ConfigCssGap: dyn IConfigValue);

// --- font weight ---------------------------------------------------------------

/// A font weight option value.
#[derive(Debug)]
pub struct ConfigFontWeight {
    base: ConfigValueBase,
    default: Integer,
}

impl ConfigFontWeight {
    pub fn new(def: Integer) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::FontWeight(
                FontWeightConfigValueData::from_value(def),
            )),
            default: def,
        }
    }

    pub fn parsed(&self) -> FontWeightConfigValueData {
        self.base.slot.with_data(|d| match d {
            ConfigData::FontWeight(w) => *w,
            _ => FontWeightConfigValueData::default(),
        })
    }
}

impl IConfigValue for ConfigFontWeight {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        if let Some(n) = variant_number(v).filter(|_| variant_bool(v).is_none()) {
            let v = n as i64;
            if v < 0 {
                return ParseError::new(
                    ParseErrorCode::OutOfRange,
                    format!("font weight {v} must not be negative"),
                );
            }
            self.base.store(ConfigData::FontWeight(
                FontWeightConfigValueData::from_value(v),
            ));
            return ParseError::ok();
        }

        if let Some(s) = variant_string(v) {
            let lc = s.to_ascii_lowercase();

            if let Some(w) = WEIGHTS.get(lc.as_str()) {
                self.base.store(ConfigData::FontWeight(
                    FontWeightConfigValueData::from_value(*w as i64),
                ));
                return ParseError::ok();
            }

            if is_number(&s, false) {
                return ParseError::new(
                    ParseErrorCode::BadValue,
                    format!(
                        "font weight \"{s}\" was not found. Did you mean to put in an integer (without quotes?)"
                    ),
                );
            }

            return ParseError::new(
                ParseErrorCode::BadValue,
                format!("font weight \"{s}\" was not found"),
            );
        }

        ParseError::new(
            ParseErrorCode::BadType,
            "font weight type requires a number or a weight name string",
        )
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<FontWeightConfigValueData>()
    }

    fn to_string(&self) -> String {
        IComplexConfigValue::to_string(&self.parsed())
    }

    fn to_variant(&self) -> Variant {
        Variant::Int64(self.parsed().value)
    }

    fn reset(&self) {
        self.base.slot.set_data(ConfigData::FontWeight(
            FontWeightConfigValueData::from_value(self.default),
        ));
    }
}

impl Object for ConfigFontWeight {}
impl_castable!(ConfigFontWeight: dyn IConfigValue);

// --- gradient ---------------------------------------------------------------------

/// A gradient option value (colours and an angle).
#[derive(Debug)]
pub struct ConfigGradient {
    base: ConfigValueBase,
    default: ColorRgba,
}

impl ConfigGradient {
    pub fn new(def: ColorRgba) -> Self {
        Self {
            base: ConfigValueBase::new(ConfigData::Gradient(GradientValueData::from_color(def))),
            default: def,
        }
    }

    pub fn parsed(&self) -> GradientValueData {
        self.base.slot.with_data(|d| match d {
            ConfigData::Gradient(g) => g.clone(),
            _ => GradientValueData::default(),
        })
    }
}

impl IConfigValue for ConfigGradient {
    fn value_base(&self) -> &ConfigValueBase {
        &self.base
    }

    fn parse(&self, v: &Variant) -> ParseError {
        // accept a single color string
        if let Some(s) = variant_string(v) {
            let col = match parse_color_string(&s) {
                Ok(c) => c,
                Err(e) => return ParseError::new(ParseErrorCode::BadValue, e),
            };
            let mut data = self.parsed();
            data.reset(col);
            self.base.store(ConfigData::Gradient(data));
            return ParseError::ok();
        }

        // The schema's (colors as integers, angle in degrees) tuple.
        if let Variant::Tuple(items) = unwrap_variant(v) {
            if items.len() == 2 {
                if let (Some(colors), Some(angle)) =
                    (table_elements(&items[0]), variant_number(&items[1]))
                {
                    if colors.is_empty() {
                        return ParseError::new(
                            ParseErrorCode::BadValue,
                            "gradient \"colors\" must not be empty",
                        );
                    }
                    let mut cols = Vec::new();
                    for (i, c) in colors.iter().enumerate() {
                        let Some(s) = variant_string(c) else {
                            return ParseError::new(
                                ParseErrorCode::BadType,
                                format!("gradient color at index {} must be a string", i + 1),
                            );
                        };
                        match parse_color_string(&s) {
                            Ok(c) => cols.push(c),
                            Err(e) => return ParseError::new(ParseErrorCode::BadValue, e),
                        }
                    }
                    let mut data = self.parsed();
                    data.colors = cols;
                    data.angle = (angle * PI / 180.0) as f32;
                    data.update_colors_ok();
                    self.base.store(ConfigData::Gradient(data));
                    return ParseError::ok();
                }
            }
        }

        if !is_table_variant(v) {
            return ParseError::new(
                ParseErrorCode::BadType,
                r#"gradient type requires a color string or a table with "colors" and optional "angle""#,
            );
        }

        // read colors array
        let Some(colors) = table_field(v, "colors").filter(|c| is_table_variant(c)) else {
            return ParseError::new(
                ParseErrorCode::BadValue,
                "gradient table must have a \"colors\" array",
            );
        };

        let elements = table_elements(colors).unwrap_or_default();
        if elements.is_empty() {
            return ParseError::new(
                ParseErrorCode::BadValue,
                "gradient \"colors\" must not be empty",
            );
        }

        let mut cols = Vec::new();
        for (i, c) in elements.iter().enumerate() {
            let Some(s) = variant_string(c) else {
                return ParseError::new(
                    ParseErrorCode::BadType,
                    format!("gradient color at index {} must be a string", i + 1),
                );
            };

            match parse_color_string(&s) {
                Ok(c) => cols.push(c),
                Err(e) => return ParseError::new(ParseErrorCode::BadValue, e),
            }
        }

        // read optional angle (degrees)
        let mut angle: f32 = 0.0;
        if let Some(a) = table_field(v, "angle") {
            let Some(n) = variant_number(a) else {
                return ParseError::new(
                    ParseErrorCode::BadType,
                    "gradient \"angle\" must be a number (degrees)",
                );
            };
            angle = (n * PI / 180.0) as f32;
        }

        let mut data = self.parsed();
        data.colors = cols;
        data.angle = angle;
        data.update_colors_ok();
        self.base.store(ConfigData::Gradient(data));

        ParseError::ok()
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<GradientValueData>()
    }

    fn to_string(&self) -> String {
        let data = self.parsed();
        let mut result = String::new();

        for (i, c) in data.colors.iter().enumerate() {
            if i > 0 {
                result.push(' ');
            }
            result += &format!("0x{:08X}", c.get_as_hex());
        }

        if !result.is_empty() {
            result.push(' ');
        }

        result += &format!("{}deg", (data.angle * 180.0 / std::f32::consts::PI) as i32);

        result
    }

    /// The schema's `(axd)`.
    fn to_variant(&self) -> Variant {
        let data = self.parsed();
        Variant::Tuple(vec![
            Variant::Array(
                hypertk_gvariant::VariantType::new("x").expect("valid type"),
                data.colors
                    .iter()
                    .map(|c| Variant::Int64(c.get_as_hex() as i64))
                    .collect(),
            ),
            Variant::Double(data.angle as f64 * 180.0 / PI),
        ])
    }

    fn reset(&self) {
        self.base
            .slot
            .set_data(ConfigData::Gradient(GradientValueData::from_color(
                self.default,
            )));
    }
}

impl Object for ConfigGradient {}
impl_castable!(ConfigGradient: dyn IConfigValue);

/// The colors of a gradient as text, for messages and tests.
pub fn gradient_colors_as_strings(data: &GradientValueData) -> Vec<String> {
    data.colors
        .iter()
        .map(|c| format!("0x{:08X}", c.get_as_hex()))
        .collect()
}

/// A string list value (`as`), for callers building table values.
pub fn strings_to_variant(items: &[String]) -> Variant {
    string_array(items)
}

/// `dynamic_cast<T*>` on a value: the concrete type behind a value.
pub fn downcast_value<U: IConfigValue + 'static>(v: &dyn IConfigValue) -> Option<&U> {
    let any: &dyn std::any::Any = v;
    any.downcast_ref::<U>()
}

// --- Generic value conversion -------------------------------------------------------

/// The typed value of an option of the table, null
/// for an unsupported type.
pub fn from_generic_value(v: &Sp<dyn IValue>) -> Up<dyn IConfigValue> {
    let refresh_bits = v.refresh_bits();
    let deprecated = v.deprecation_notice();
    let populate = |val: Up<dyn IConfigValue>| -> Up<dyn IConfigValue> {
        val.set_refresh_bits(refresh_bits);
        if let Some(d) = deprecated {
            val.set_deprecated(d);
        }
        val
    };

    if let Some(p) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigInt::new(p.default_val(), p.min, p.max, p.map.clone())),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigFloat::new(p.default_val(), p.min, p.max)),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigBool::new(p.default_val())),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<StringValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigString::new(&p.default_val(), p.validator())),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<ColorValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigColor::new(p.default_val())),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<Vec2Value, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigVec2::new(p.default_val(), p.validator())),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<CssGapValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigCssGap::new(p.default_val().top, p.min, p.max)),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<FontWeightValue, _>(v).try_deref() {
        return populate(upcast!(
            make_unique(ConfigFontWeight::new(p.default_val().value)),
            dyn IConfigValue
        ));
    }
    if let Some(p) = dynamic_pointer_cast::<GradientValue, _>(v).try_deref() {
        let def = p.default_val();
        return populate(upcast!(
            make_unique(ConfigGradient::new(
                def.colors.first().copied().unwrap_or_default()
            )),
            dyn IConfigValue
        ));
    }

    Up::null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_number_formats() {
        assert_eq!(config_number_to_string(ConfigNumber::Integer(5)), "5");
        assert_eq!(config_number_to_string(ConfigNumber::Float(0.5)), "0.5");
        assert_eq!(config_number_to_string(ConfigNumber::Float(2.0)), "2.0");
        assert_eq!(config_number_to_string(ConfigNumber::Float(1e20)), "1e+20");
        assert_eq!(config_number_to_string(ConfigNumber::Float(0.1)), "0.1");
        assert_eq!(parse_config_number(" 12 "), Some(ConfigNumber::Integer(12)));
        assert_eq!(parse_config_number("0x10"), Some(ConfigNumber::Integer(16)));
        assert_eq!(parse_config_number("1.5"), Some(ConfigNumber::Float(1.5)));
        assert_eq!(parse_config_number("inf"), None);
        assert_eq!(parse_config_number("abc"), None);
    }

    #[test]
    fn coercions() {
        assert_eq!(variant_string(&Variant::Int32(3)), Some("3".into()));
        assert_eq!(variant_number(&Variant::String("2.5".into())), Some(2.5));
        assert_eq!(variant_integer(&Variant::String("2".into())), None);
        assert_eq!(
            variant_bool(&Variant::Variant(Box::new(Variant::Boolean(true)))),
            Some(true)
        );
    }
}
