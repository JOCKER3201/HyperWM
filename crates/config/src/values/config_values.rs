// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The option table is `config_values()`, backed by a thread-local table built
// on first use (`Sp` is not `Send`).
// `OptionMap` is a list in declaration order; the JSON dump writes the map in
// that order.
// Options are built through the `SValueOptions` trait and `make_config_value`;
// default arguments are written at the call sites.
// `vec2_range` and `str_choice` return a `Validator`, which also records
// their parameters (`ValidatorInfo`) for the option descriptions and the
// catalogue (crate::schema, crate::luaconf).
// `format_float` and `format_hex` write floats and hex numbers in the form the
// JSON dump uses.

use std::cell::RefCell;

use hyperwm_utils::memory::{Object, Sp, dynamic_pointer_cast, make_shared};

pub use super::types::bool_value::{BoolValue, BoolValueOptions};
pub use super::types::color_value::{ColorValue, ColorValueOptions};
pub use super::types::css_gap_value::{CssGapValue, CssGapValueOptions};
pub use super::types::float_value::{FloatValue, FloatValueOptions};
pub use super::types::font_weight_value::{FontWeightValue, FontWeightValueOptions};
pub use super::types::gradient_value::{GradientValue, GradientValueOptions};
pub use super::types::i_value::{IValue, Validator, ValidatorInfo};
pub use super::types::int_value::{IntValue, IntValueOptions};
pub use super::types::string_value::{StringValue, StringValueOptions};
pub use super::types::vec2_value::{Vec2Value, Vec2ValueOptions};

use crate::helpers::color::ColorRgba;
use crate::log::{LogLevel, log};
use crate::macros::STRVAL_EMPTY;
use crate::shared::complex::complex_data_type::IComplexConfigValue;
use crate::shared::types::{Integer, Vec2 as Vec2Data};
use crate::supplementary::prop_refresher::prop_refresher as supplementary;

pub fn vec2_range(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Validator<Vec2Data> {
    Validator::new(
        ValidatorInfo::Vec2Range {
            min_x,
            min_y,
            max_x,
            max_y,
        },
        move |v: &Vec2Data| {
            if v.x < min_x || v.x > max_x || v.y < min_y || v.y > max_y {
                return Err(format!(
                    "value out of range [{}, {}] - [{}, {}]",
                    format_float(min_x),
                    format_float(min_y),
                    format_float(max_x),
                    format_float(max_y)
                ));
            }
            Ok(())
        },
    )
}

// Takes a list of string choices for values.
// putting * at the end makes it a prefix.
pub fn str_choice(raw_vec: &[&str]) -> Validator<str> {
    let vec: Vec<std::string::String> = raw_vec.iter().map(|e| e.to_string()).collect();
    Validator::new(ValidatorInfo::StrChoice(vec.clone()), move |v: &str| {
        for e in &vec {
            if e.is_empty() {
                continue;
            }

            if let Some(prefix) = e.strip_suffix('*') {
                if v.starts_with(prefix) {
                    return Ok(()); // pass
                }
                continue;
            }

            if e == v {
                return Ok(()); // pass
            }
        }

        // bad input
        let mut allowed = std::string::String::new();
        for e in &vec {
            allowed += &format!("\"{e}\", ");
        }

        // An empty choice list has nothing to strip and panics.
        let new_len = allowed
            .len()
            .checked_sub(2)
            .expect("str_choice: empty choice list");
        allowed.truncate(new_len);

        Err(format!("bad value \"{v}\", allowed values are: {allowed}"))
    })
}

pub type Bool = BoolValue;
pub type Color = ColorValue;
pub type CssGap = CssGapValue;
pub type Float = FloatValue;
pub type FontWeight = FontWeightValue;
pub type Gradient = GradientValue;
pub type Int = IntValue;
pub type String = StringValue;
pub type Vec2 = Vec2Value;

/// The options struct and default type of each value class.
pub trait SValueOptions: IValue + Object + Sized {
    /// The options struct of the value class.
    type Type: Default;
    /// The type of the constructor's default argument.
    type Def;

    fn construct(
        name: &'static str,
        description: &'static str,
        def: Self::Def,
        options: Self::Type,
    ) -> Self;
}

macro_rules! value_options {
    ($($value:ty => $options:ty, $def:ty;)*) => { $(
        impl SValueOptions for $value {
            type Type = $options;
            type Def = $def;

            fn construct(name: &'static str, description: &'static str, def: $def, options: $options) -> Self {
                <$value>::new(name, description, def, options)
            }
        }
    )* };
}

value_options! {
    BoolValue => BoolValueOptions, bool;
    ColorValue => ColorValueOptions, Integer;
    CssGapValue => CssGapValueOptions, Integer;
    FloatValue => FloatValueOptions, f32;
    FontWeightValue => FontWeightValueOptions, Integer;
    GradientValue => GradientValueOptions, ColorRgba;
    IntValue => IntValueOptions, Integer;
    StringValue => StringValueOptions, &'static str;
    Vec2Value => Vec2ValueOptions, Vec2Data;
}

pub fn make_config_value<T: SValueOptions>(
    name: &'static str,
    description: &'static str,
    def: T::Def,
    options: T::Type,
) -> Sp<T> {
    make_shared(T::construct(name, description, def, options))
}

/// Converts a shared option value to a shared `IValue`.
pub fn upcast_value<T: IValue + Sized>(value: Sp<T>) -> Sp<dyn IValue> {
    value.map_ref(|object| object as &dyn IValue)
}

/// Option names and their integer values, in declaration order.
pub type OptionMap = Vec<(std::string::String, Integer)>;

/// Builds an `OptionMap` from its entries.
pub fn option_map(entries: &[(&str, Integer)]) -> OptionMap {
    entries.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

// Device config values follow the parents. They have the same name,
// and restrictions, except without the category.
pub const CONFIG_DEVICE_VALUE_NAMES: &[&str] = &[
    "input:sensitivity",
    "input:accel_profile",
    "input:rotation",
    "input:kb_file",
    "input:kb_layout",
    "input:kb_variant",
    "input:kb_options",
    "input:kb_rules",
    "input:kb_model",
    "input:repeat_rate",
    "input:repeat_delay",
    "input:natural_scroll",
    "input:touchpad:natural_scroll",
    "input:touchpad:tap_button_map",
    "input:numlock_by_default",
    "input:resolve_binds_by_sym",
    "input:touchpad:disable_while_typing",
    "input:touchpad:clickfinger_behavior",
    "input:touchpad:middle_button_emulation",
    "input:touchpad:tap-to-click",
    "input:touchpad:tap-and-drag",
    "input:touchpad:drag_lock",
    "input:left_handed",
    "input:tablet:left_handed",
    "input:scroll_method",
    "input:scroll_button",
    "input:scroll_button_lock",
    "input:scroll_points",
    "input:scroll_factor",
    "input:touchpad:scroll_factor",
    "input:touchdevice:transform",
    "input:tablet:transform",
    "input:touchdevice:output",
    "input:tablet:output",
    "input:touchdevice:enabled",
    "input:tablet:enabled",
    "input:tablet:region_position",
    "input:tablet:absolute_region_position",
    "input:tablet:region_size",
    "input:tablet:relative_input",
    "input:tablet:active_area_position",
    "input:tablet:active_area_size",
    "input:tablettool:eraser_button_mode",
    "input:tablettool:eraser_button_override",
    "input:tablettool:pressure_range_min",
    "input:tablettool:pressure_range_max",
    "input:touchpad:flip_x",
    "input:touchpad:flip_y",
    "input:touchpad:drag_3fg",
    "input:virtualkeyboard:share_states",
    "input:virtualkeyboard:release_pressed_on_close",
];

thread_local! {
    static CONFIG_VALUES: RefCell<Option<Vec<Sp<dyn IValue>>>> = const { RefCell::new(None) };
}

/// The option table of this thread, built by `get_config_values` on first use.
pub fn config_values() -> Vec<Sp<dyn IValue>> {
    if let Some(values) = CONFIG_VALUES.with(|v| v.borrow().clone()) {
        return values;
    }
    let values = get_config_values();
    CONFIG_VALUES.with(|v| *v.borrow_mut() = Some(values.clone()));
    values
}

/// Formats a float: the shortest representation that round-trips, in fixed
/// or scientific notation, whichever is shorter (fixed on a tie), with C's
/// exponent form (`1e-04`).
pub fn format_float(x: f32) -> std::string::String {
    if x.is_nan() {
        return if x.is_sign_negative() {
            "-nan".into()
        } else {
            "nan".into()
        };
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf".into() } else { "inf".into() };
    }

    // Rust's `{:e}` gives the shortest round-trip digits: `-1.25e-3`.
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` always has an exponent");
    let exp: i32 = exp.parse().expect("`{:e}` exponent is an integer");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: std::string::String = mantissa.chars().filter(|c| *c != '.').collect();

    let fixed = if digits == "0" {
        "0".to_string()
    } else if exp >= 0 {
        let int_len = exp as usize + 1;
        if digits.len() <= int_len {
            format!("{digits}{}", "0".repeat(int_len - digits.len()))
        } else {
            format!("{}.{}", &digits[..int_len], &digits[int_len..])
        }
    } else {
        format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
    };

    let mut scientific = digits[..1].to_string();
    if digits.len() > 1 {
        scientific += ".";
        scientific += &digits[1..];
    }
    scientific += &format!(
        "e{}{:02}",
        if exp < 0 { '-' } else { '+' },
        exp.unsigned_abs()
    );

    if scientific.len() < fixed.len() {
        format!("{sign}{scientific}")
    } else {
        format!("{sign}{fixed}")
    }
}

/// Formats an integer as lowercase hex of the magnitude, with a `-` sign.
pub fn format_hex(x: i64) -> std::string::String {
    if x < 0 {
        format!("-{:x}", x.unsigned_abs())
    } else {
        format!("{x:x}")
    }
}

trait OptJson {
    fn to_json(&self) -> std::string::String;
}

impl OptJson for i64 {
    fn to_json(&self) -> std::string::String {
        format!("{self}")
    }
}

impl OptJson for f32 {
    fn to_json(&self) -> std::string::String {
        format_float(*self)
    }
}

impl OptJson for OptionMap {
    fn to_json(&self) -> std::string::String {
        let mut json = std::string::String::from("[");
        for (k, v) in self {
            json += &format!("{{ \"{k}\": {v} }},");
        }
        if !json.is_empty() {
            json.pop();
        }
        json += "]";
        json
    }
}

fn opt<T: OptJson>(x: &Option<T>) -> std::string::String {
    if let Some(x) = x {
        return x.to_json();
    }
    "null".to_string()
}

fn jsonify(v: &Sp<dyn IValue>) -> std::string::String {
    let x = dynamic_pointer_cast::<BoolValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": {},\n        \"current\": {}\n    }},",
            x.name(),
            x.description(),
            x.default_val(),
            x.value()
        );
    }

    let x = dynamic_pointer_cast::<IntValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": {},\n        \"current\": {},\n        \"min\": {},\n        \"max\": {},\n        \"map\": {}\n    }},",
            x.name(),
            x.description(),
            x.default_val(),
            x.value(),
            opt(&x.min),
            opt(&x.max),
            opt(&x.map)
        );
    }

    let x = dynamic_pointer_cast::<FloatValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": {},\n        \"current\": {},\n        \"min\": {},\n        \"max\": {}\n    }},",
            x.name(),
            x.description(),
            format_float(x.default_val()),
            format_float(x.value()),
            opt(&x.min),
            opt(&x.max)
        );
    }

    let x = dynamic_pointer_cast::<CssGapValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": \"{}\",\n        \"current\": \"{}\",\n        \"min\": {},\n        \"max\": {}\n    }},",
            x.name(),
            x.description(),
            x.default_val().to_string(),
            x.value().to_string(),
            opt(&x.min),
            opt(&x.max)
        );
    }

    let x = dynamic_pointer_cast::<FontWeightValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": \"{}\",\n        \"current\": \"{}\"\n    }},",
            x.name(),
            x.description(),
            x.default_val().to_string(),
            x.value().to_string()
        );
    }

    let x = dynamic_pointer_cast::<GradientValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": \"{}\",\n        \"current\": \"{}\"\n    }},",
            x.name(),
            x.description(),
            x.default_val().to_string(),
            x.value().to_string()
        );
    }

    let x = dynamic_pointer_cast::<StringValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": \"{}\",\n        \"current\": \"{}\"\n    }},",
            x.name(),
            x.description(),
            x.default_val(),
            x.value()
        );
    }

    let x = dynamic_pointer_cast::<Vec2Value, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": [{}, {}],\n        \"current\": [{}, {}]\n    }},",
            x.name(),
            x.description(),
            format_float(x.default_val().x),
            format_float(x.default_val().y),
            format_float(x.value().x),
            format_float(x.value().y)
        );
    }

    let x = dynamic_pointer_cast::<ColorValue, _>(v);
    if x.valid() {
        return format!(
            "\n    {{\n        \"name\": \"{}\",\n        \"description\": \"{}\",\n        \"default\": \"{}\",\n        \"current\": \"{}\"\n    }},",
            x.name(),
            x.description(),
            format_hex(x.default_val()),
            format_hex(x.value())
        );
    }

    log(
        LogLevel::Err,
        &format!("values/jsonify: invalid value {}", v.name()),
    );
    "{},".to_string()
}

pub fn get_as_json() -> std::string::String {
    get_as_json_of(&config_values())
}

/// The JSON dump of any list of values (the option table in `get_as_json`).
pub fn get_as_json_of(values: &[Sp<dyn IValue>]) -> std::string::String {
    let mut json = std::string::String::from("[\n");
    for v in values {
        json += &jsonify(v);
    }
    json.pop();
    json += "\n]";
    json
}

pub fn get_config_values() -> Vec<Sp<dyn IValue>> {
    // Builds one option and converts it to a shared `IValue`.
    fn ms<T: SValueOptions>(
        name: &'static str,
        description: &'static str,
        def: T::Def,
        options: T::Type,
    ) -> Sp<dyn IValue> {
        upcast_value(make_config_value::<T>(name, description, def, options))
    }

    vec![
        // general:
        ms::<Int>(
            "general:border_size",
            "size of the border around windows",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(20),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<CssGap>(
            "general:gaps_in",
            "gaps between windows",
            5,
            CssGapValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<CssGap>(
            "general:gaps_out",
            "gaps between windows and monitor edges",
            20,
            CssGapValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<CssGap>(
            "general:float_gaps",
            "gaps between windows and monitor edges for floating windows",
            0,
            CssGapValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "general:gaps_workspaces",
            "gaps between workspaces. Stacks with gaps_out.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "general:col.inactive_border",
            "border color for inactive windows",
            ColorRgba::from_hex(0xff444444),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "general:col.active_border",
            "border color for the active window",
            ColorRgba::from_hex(0xffffffff),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "general:col.nogroup_border",
            "inactive border color for window that cannot be added to a group",
            ColorRgba::from_hex(0xffffaaff),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "general:col.nogroup_border_active",
            "active border color for window that cannot be added to a group",
            ColorRgba::from_hex(0xffff00ff),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "general:layout",
            "which layout to use. [dwindle/master/scrolling/monocle]",
            "dwindle",
            StringValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "general:no_focus_fallback",
            "if true, will not fall back to the next available window when moving focus in a direction where no window was found",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "general:resize_on_border",
            "enables resizing windows by clicking and dragging on borders and gaps",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "general:extend_border_grab_area",
            "extends the area around the border where you can click and drag on, only used when general:resize_on_border is on.",
            15,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "general:hover_icon_on_border",
            "show a cursor icon when hovering over borders, only used when general:resize_on_border is on.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "general:allow_tearing",
            "master switch for allowing tearing to occur.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "general:resize_corner",
            "force floating windows to use a specific corner when being resized (1-4 going clockwise from top left, 0 to disable)",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(4),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("top_left", 1),
                    ("top_right", 2),
                    ("bottom_right", 3),
                    ("bottom_left", 4),
                ])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "general:snap:enabled",
            "enable snapping for floating windows",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "general:snap:window_gap",
            "minimum gap in pixels between windows before snapping",
            10,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "general:snap:monitor_gap",
            "minimum gap in pixels between window and monitor edges before snapping",
            10,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "general:snap:border_overlap",
            "if true, windows snap such that only one border's worth of space is between them",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "general:snap:respect_gaps",
            "if true, snapping will respect gaps between windows",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "general:modal_parent_blocking",
            "if true, parent windows of modals will not be interactive.",
            true,
            Default::default(),
        ),
        ms::<String>(
            "general:locale",
            "overrides the system locale",
            "",
            Default::default(),
        ),
        // decoration:
        ms::<Int>(
            "decoration:rounding",
            "rounded corners' radius (in layout px)",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                refresh: supplementary::REFRESH_WINDOW_STATES | supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:rounding_power",
            "rounding power of corners (2 is a circle)",
            2.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_WINDOW_STATES | supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:active_opacity",
            "opacity of active windows.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:inactive_opacity",
            "opacity of inactive windows.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:fullscreen_opacity",
            "opacity of fullscreen windows.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:shadow:enabled",
            "enable drop shadows on windows",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:shadow:range",
            "Shadow range (size) in layout px",
            4,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:shadow:render_power",
            "in what power to render the falloff (more power, the faster the falloff)",
            3,
            IntValueOptions {
                min: Some(1),
                max: Some(4),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:shadow:sharp",
            "whether the shadow should be sharp or not.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "decoration:shadow:color",
            "shadow's color. Alpha dictates shadow's opacity.",
            ColorRgba::from_hex(0xee1a1a1a),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "decoration:shadow:color_inactive",
            "inactive shadow color. (if not set, will fall back to col.shadow)",
            ColorRgba::from_hex(-1_i64 as u64),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Vec2>(
            "decoration:shadow:offset",
            "shadow's rendering offset.",
            Vec2Data::default(),
            Vec2ValueOptions {
                validator: Some(vec2_range(-250.0, -250.0, 250.0, 250.0)),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:shadow:scale",
            "shadow's scale.",
            1.0,
            FloatValueOptions {
                min: Some(0.01),
                max: Some(2.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:glow:enabled",
            "enable inner glow on windows",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:glow:range",
            "glow range (size) in layout px",
            10,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:glow:render_power",
            "in what power to render the falloff (more power, the faster the falloff)",
            3,
            IntValueOptions {
                min: Some(1),
                max: Some(4),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "decoration:glow:color",
            "glow's color. Alpha dictates glow's opacity.",
            ColorRgba::from_hex(0xee33ccff),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "decoration:glow:color_inactive",
            "inactive glow color. (if not set, will fall back to decoration:glow:color)",
            ColorRgba::from_hex(-1_i64 as u64),
            GradientValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:dim_modal",
            "enables dimming of parents of modal windows",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:dim_inactive",
            "enables dimming of inactive windows",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:dim_strength",
            "how much inactive windows should be dimmed",
            0.5,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:dim_special",
            "how much to dim the rest of the screen by when a special workspace is open.",
            0.2,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:dim_around",
            "how much the dimaround window rule should dim by.",
            0.4,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "decoration:screen_shader",
            "a path to a custom shader to be applied at the end of rendering.",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_SCREEN_SHADER,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:border_part_of_window",
            "whether the border should be treated as a part of the window.",
            true,
            Default::default(),
        ),
        // blur:
        ms::<Bool>(
            "decoration:blur:enabled",
            "enable window background blur",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:blur:variant",
            "set the blur variant. Blur variants enhance regular blur, but may increase GPU and CPU usage, significantly so if they are animated.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(10),
                map: Some(option_map(&[
                    ("kawase", 0),
                    ("frost", 1),
                    ("ripple", 2),
                    ("drops", 3),
                    ("water", 4),
                    ("fluid_jar", 5),
                    ("prism", 6),
                    ("heat_shimmer", 7),
                    ("acrylic", 8),
                    ("aurora", 9),
                    ("haze", 10),
                ])),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:blur:size",
            "blur size (distance)",
            8,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:blur:passes",
            "the amount of passes to perform",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(10),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:ignore_opacity",
            "make the blur layer ignore the opacity of the window",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:new_optimizations",
            "whether to enable further optimizations to the blur.",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:xray",
            "if enabled, floating windows will ignore tiled windows in their blur.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:proportional",
            "if enabled, blur strength will be proportional to pixel opacity",
            false,
            Default::default(),
        ),
        ms::<Float>(
            "decoration:blur:noise",
            "how much noise to apply.",
            0.0117,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:contrast",
            "contrast modulation for blur.",
            0.8916,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(2.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:brightness",
            "brightness modulation for blur.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(2.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:vibrancy",
            "Increase saturation of blurred colors.",
            0.1696,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:vibrancy_darkness",
            "How strong the effect of vibrancy is on dark areas.",
            0.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:special",
            "whether to blur behind the special workspace (note: expensive)",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:popups",
            "whether to blur popups (e.g. right-click menus)",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:popups_ignorealpha",
            "works like ignorealpha in layer rules. If pixel opacity is below set value, will not blur.",
            0.2,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:blur:input_methods",
            "whether to blur input methods (e.g. fcitx5)",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:input_methods_ignorealpha",
            "works like ignorealpha in layer rules. If pixel opacity is below set value, will not blur.",
            0.2,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        // specific blur stuff
        ms::<Float>(
            "decoration:blur:glass:refraction",
            "maximum refraction displacement for glass blur types in pixels",
            20.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(20.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:glass:size",
            "pattern size for glass blur types in pixels",
            40.0,
            FloatValueOptions {
                min: Some(4.0),
                max: Some(512.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:glass:roughness",
            "strength of the glass relief shading",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:acrylic:refraction",
            "maximum acrylic lens displacement in pixels",
            24.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(48.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:acrylic:bulb",
            "width of the curved acrylic edge in pixels",
            48.0,
            FloatValueOptions {
                min: Some(4.0),
                max: Some(256.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:acrylic:clarity",
            "amount of sharp backdrop transmitted through the acrylic surface",
            0.82,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:acrylic:aberration",
            "relative chromatic separation in the acrylic lens",
            0.025,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(0.25),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Color>(
            "decoration:blur:acrylic:tint",
            "acrylic tint color. Alpha controls optical absorption.",
            0x14EEF5FF,
            ColorValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:drops:speed",
            "animation speed for drops blur. 0 disables the animation. Enabling will significantly increase GPU usage.",
            3.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:heat_shimmer:speed",
            "animation speed for heat shimmer blur. 0 disables the animation. Enabling will increase GPU usage.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:aurora:speed",
            "animation speed for aurora blur. 0 freezes the animation. Enabling will increase GPU usage.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:aurora:intensity",
            "strength of the aurora color contribution",
            0.35,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Color>(
            "decoration:blur:aurora:color1",
            "first aurora curtain color. Alpha controls its contribution.",
            0x29F0A0FF,
            ColorValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Color>(
            "decoration:blur:aurora:color2",
            "second aurora curtain color. Alpha controls its contribution.",
            0x7A4DFFFF,
            ColorValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:haze:intensity",
            "strength of the haze pearlescent sheen",
            0.35,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:haze:iridescence",
            "strength of the haze pearlescent color shift",
            0.7,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:ripple:strength",
            "maximum refraction displacement of click ripples in pixels",
            30.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(32.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:ripple:radius",
            "maximum radius of click ripples in pixels",
            400.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(1000.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:ripple:width",
            "width of click ripple waves in pixels",
            32.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(200.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:ripple:duration",
            "duration of click ripples in seconds",
            0.45,
            FloatValueOptions {
                min: Some(0.05),
                max: Some(5.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:water:strength",
            "maximum refraction displacement and injection strength for water blur in pixels",
            32.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(32.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:water:radius",
            "pointer radius for water blur in pixels",
            20.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(1000.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:water:speed",
            "propagation speed for water blur",
            0.76,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:water:damping",
            "decay damping for water blur",
            0.95,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:water:duration",
            "maximum water blur animation duration in seconds",
            12.0,
            FloatValueOptions {
                min: Some(0.5),
                max: Some(60.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Color>(
            "decoration:blur:fluid_jar:color",
            "fluid color for fluid jar blur",
            0xCC3399FF,
            ColorValueOptions {
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:fluid_jar:speed",
            "animation speed for fluid jar blur",
            3.7,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:fluid_jar:fill_amount",
            "fill amount for fluid jar blur",
            0.5,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:fluid_jar:mass",
            "inertial mass for fluid jar blur",
            1.4,
            FloatValueOptions {
                min: Some(0.1),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:fluid_jar:precision",
            "fluid simulation precision multiplier. 2x is a good compromise. 4x is expensive. 8x is extreme and unnecessary.",
            2.0,
            FloatValueOptions {
                min: Some(0.5),
                max: Some(8.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:fluid_jar:turbulence",
            "interior fluid turbulence multiplier",
            1.2,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(5.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:blur:fluid_jar:distortion",
            "fluid refraction distortion multiplier",
            8.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_BLUR_FB,
                ..Default::default()
            },
        ),
        // motion_blur:
        ms::<Bool>(
            "decoration:motion_blur:enabled",
            "enable motion blur for moving and resizing windows",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:motion_blur:samples",
            "amount of samples used for motion blur",
            7,
            IntValueOptions {
                min: Some(1),
                max: Some(64),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "decoration:wobble:enabled",
            "enable wobble deformation for moving and resizing windows",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "decoration:wobble:mesh",
            "amount of wobble mesh vertices per edge",
            12,
            IntValueOptions {
                min: Some(2),
                max: Some(32),
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:wobble:stiffness",
            "spring stiffness for wobble deformation",
            200.0,
            FloatValueOptions {
                min: Some(0.0001),
                max: Some(1000.0),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:wobble:damping",
            "spring damping for wobble deformation",
            12.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1000.0),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:wobble:mass",
            "spring mass for wobble deformation",
            1.0,
            FloatValueOptions {
                min: Some(0.0001),
                max: Some(1000.0),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:wobble:intensity",
            "wobble deformation impulse multiplier",
            0.2,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(2.0),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:wobble:value_epsilon",
            "position epsilon below which wobble is considered stable",
            0.25,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(100.0),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "decoration:wobble:velocity_epsilon",
            "velocity epsilon below which wobble is considered stable",
            2.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1000.0),
                ..Default::default()
            },
        ),
        // animations:
        ms::<Bool>(
            "animations:enabled",
            "enable animations",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "animations:workspace_wraparound",
            "changes the direction of slide animations between the first and last workspaces",
            false,
            Default::default(),
        ),
        // input:
        ms::<String>(
            "input:kb_model",
            "Appropriate XKB keymap parameter.",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:kb_layout",
            "Appropriate XKB keymap parameter",
            "us",
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:kb_variant",
            "Appropriate XKB keymap parameter",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:kb_options",
            "Appropriate XKB keymap parameter",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:kb_rules",
            "Appropriate XKB keymap parameter",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:kb_file",
            "Appropriate XKB keymap file",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:numlock_by_default",
            "Engage numlock by default.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:resolve_binds_by_sym",
            "Determines how keybinds act when multiple layouts are used.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:repeat_rate",
            "The repeat rate for held-down keys, in repeats per second.",
            25,
            IntValueOptions {
                min: Some(0),
                max: Some(200),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:repeat_delay",
            "Delay before a held-down key is repeated, in milliseconds.",
            600,
            IntValueOptions {
                min: Some(0),
                max: Some(2000),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "input:sensitivity",
            "Sets the mouse input sensitivity. Value is clamped to the range -1.0 to 1.0.",
            0.0,
            FloatValueOptions {
                min: Some(-1.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:accel_profile",
            "Sets the cursor acceleration profile. [adaptive/flat/custom]",
            STRVAL_EMPTY,
            StringValueOptions {
                validator: Some(str_choice(&["adaptive", "flat", "custom*"])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:force_no_accel",
            "Force no cursor acceleration.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:rotation",
            "Sets the rotation of a device in degrees clockwise. Value is clamped to the range 0 to 359.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(359),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:left_handed",
            "Switches RMB and LMB",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:scroll_points",
            "Sets the scroll acceleration profile, when accel_profile is set to custom.",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:scroll_method",
            "Sets the scroll method. [2fg/edge/on_button_down/no_scroll]",
            STRVAL_EMPTY,
            StringValueOptions {
                validator: Some(str_choice(&["2fg", "edge", "on_button_down", "no_scroll"])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:scroll_button",
            "Sets the scroll button. 0 means default.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(300),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:scroll_button_lock",
            "If the scroll button lock is enabled, the button does not need to be held down.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "input:scroll_factor",
            "Multiplier added to scroll movement for external mice.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(100.0),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:natural_scroll",
            "Inverts scrolling direction.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:follow_mouse",
            "Specify if and how cursor movement should affect window focus.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(3),
                map: Some(option_map(&[
                    ("disabled", 0),
                    ("follow", 1),
                    ("detached", 2),
                    ("separate", 3),
                ])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "input:follow_mouse_threshold",
            "The smallest distance in logical pixels the mouse needs to travel for the window under it to get focused.",
            0.0,
            Default::default(),
        ),
        ms::<Bool>(
            "input:swallow_focus_click",
            "If enabled, the click that changes window focus is not forwarded to the window.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "input:focus_on_close",
            "Controls the window focus behavior when a window is closed.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("next", 0), ("cursor", 1), ("mru", 2)])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:mouse_refocus",
            "if disabled, mouse focus won't switch to the hovered window unless the mouse crosses a window boundary when follow_mouse=1.",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "input:float_switch_override_focus",
            "If enabled (1 or 2), focus will change to the window under the cursor when changing from tiled-to-floating and vice versa. If 2, focus will also follow mouse on float-to-float switches.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:special_fallthrough",
            "if enabled, having only floating windows in the special workspace will not block focusing windows in the regular workspace.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "input:off_window_axis_events",
            "How to handle axis events around a focused window.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(3),
                map: Some(option_map(&[
                    ("ignore", 0),
                    ("send", 1),
                    ("clamp", 2),
                    ("warp", 3),
                ])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:emulate_discrete_scroll",
            "Emulates discrete scrolling from high resolution scrolling events.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("non_standard", 1),
                    ("force_all", 2),
                ])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:follow_mouse_shrink",
            "Shrinks the inactive window hitboxes used for focus detection by the specified number of pixels. This creates a dead zone in gaps between windows where moving the cursor will not change focus. Works only with follow_mouse = 1.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(300),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        // input:touchpad:
        ms::<Bool>(
            "input:touchpad:disable_while_typing",
            "Disable the touchpad while typing.",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:natural_scroll",
            "Inverts scrolling direction.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "input:touchpad:scroll_factor",
            "Multiplier applied to the amount of scroll movement.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(100.0),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:middle_button_emulation",
            "Sending LMB and RMB simultaneously will be interpreted as a middle click.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:touchpad:tap_button_map",
            "Sets the tap button mapping for touchpad button emulation. [lrm/lmr]",
            STRVAL_EMPTY,
            StringValueOptions {
                validator: Some(str_choice(&["lrm", "lmr"])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:clickfinger_behavior",
            "Button presses with 1, 2, or 3 fingers will be mapped to LMB, RMB, and MMB respectively.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:tap-to-click",
            "Tapping on the touchpad with 1, 2, or 3 fingers will send LMB, RMB, and MMB respectively.",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:touchpad:drag_lock",
            "When enabled, lifting the finger off while dragging will not drop the dragged item.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:tap-and-drag",
            "Sets the tap and drag mode for the touchpad",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:flip_x",
            "Inverts the horizontal movement of the touchpad",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchpad:flip_y",
            "Inverts the vertical movement of the touchpad",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:touchpad:drag_3fg",
            "Whether to use 3 or 4 finger drag.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("3_finger", 1),
                    ("4_finger", 2),
                ])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        // input:touchdevice:
        ms::<Int>(
            "input:touchdevice:transform",
            "Transform the input from touchdevices.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(6),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:touchdevice:output",
            "The monitor to bind touch devices.",
            "[[Auto]]",
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:touchdevice:enabled",
            "Whether input is enabled for touch devices.",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        // input:virtualkeyboard:
        ms::<Int>(
            "input:virtualkeyboard:share_states",
            "Unify key down states and modifier states with other keyboards.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("enable", 1),
                    ("only_non_ime", 2),
                ])),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:virtualkeyboard:release_pressed_on_close",
            "Release all pressed keys by virtual keyboard on close.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        // input:tablet:
        ms::<Bool>(
            "input:tablet:enabled",
            "Whether input is enabled for tablets.",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:tablet:transform",
            "transform the input from tablets.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(6),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "input:tablet:output",
            "the monitor to bind tablets.",
            STRVAL_EMPTY,
            StringValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Vec2>(
            "input:tablet:region_position",
            "position of the mapped region in monitor layout.",
            Vec2Data::default(),
            Vec2ValueOptions {
                validator: Some(vec2_range(-100000.0, -100000.0, 100000.0, 100000.0)),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:tablet:absolute_region_position",
            "whether to treat the region_position as an absolute position in monitor layout.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Vec2>(
            "input:tablet:region_size",
            "size of the mapped region.",
            Vec2Data::default(),
            Vec2ValueOptions {
                validator: Some(vec2_range(1.0, 1.0, 100000.0, 100000.0)),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:tablet:relative_input",
            "whether the input should be relative",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "input:tablet:left_handed",
            "if enabled, the tablet will be rotated 180 degrees",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Vec2>(
            "input:tablet:active_area_size",
            "size of tablet's active area in mm",
            Vec2Data::default(),
            Vec2ValueOptions {
                validator: Some(vec2_range(0.0, 0.0, 5000.0, 5000.0)),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Vec2>(
            "input:tablet:active_area_position",
            "position of the active area in mm",
            Vec2Data::default(),
            Vec2ValueOptions {
                validator: Some(vec2_range(0.0, 0.0, 5000.0, 5000.0)),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        // input:tablettool:
        ms::<Int>(
            "input:tablettool:eraser_button_mode",
            "Change the eraser button behavior on the tool. When set to 0, use the default hardware behavior of the tool. When set to 1, the eraser button on the tool sends a button event instead.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(6),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "input:tablettool:eraser_button_override",
            "Set a button to be button event when eraser_button_mode is set to 1. Has to be an int, cannot be a string. Must be a valid button (e.g. BTN_STYLUS) excluding fake buttons (e.g. BTN_TOOL_*) and keys (KEY_*). Check wev if you have any doubts regarding the ID. 0 means default.",
            0,
            IntValueOptions {
                min: Some(0),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "input:tablettool:pressure_range_min",
            "Set the minimum pressure range for the tool, a negative number will set the default minimum pressure value. This is usually 0.0",
            -1.0,
            FloatValueOptions {
                min: Some(-1.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "input:tablettool:pressure_range_max",
            "Set the maximum pressure range for the tool, a negative number will set the default maximum pressure value. This is usually 1.0",
            -1.0,
            FloatValueOptions {
                min: Some(-1.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_INPUT_DEVICES,
                ..Default::default()
            },
        ),
        // gestures:
        ms::<Int>(
            "gestures:workspace_swipe_distance",
            "in px, the distance of the touchpad gesture",
            300,
            IntValueOptions {
                min: Some(0),
                max: Some(2000),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_touch",
            "enable workspace swiping from the edge of a touchscreen",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_invert",
            "invert the direction (touchpad only)",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_touch_invert",
            "invert the direction (touchscreen only)",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "gestures:workspace_swipe_min_speed_to_force",
            "minimum speed in px per timepoint to force the change ignoring cancel_ratio.",
            30,
            IntValueOptions {
                min: Some(0),
                max: Some(200),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "gestures:workspace_swipe_cancel_ratio",
            "how much the swipe has to proceed in order to commence it.",
            0.5,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_create_new",
            "whether a swipe right on the last workspace should create a new one.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_direction_lock",
            "if enabled, switching direction will be locked when you swipe past the direction_lock_threshold.",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "gestures:workspace_swipe_direction_lock_threshold",
            "in px, the distance to swipe before direction lock activates.",
            10,
            IntValueOptions {
                min: Some(0),
                max: Some(200),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_forever",
            "if enabled, swiping will not clamp at the neighboring workspaces but continue to the further ones.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "gestures:workspace_swipe_use_r",
            "if enabled, swiping will use the r prefix instead of the m prefix for finding workspaces.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "gestures:close_max_timeout",
            "Timeout for closing windows with the close gesture, in ms.",
            1000,
            IntValueOptions {
                min: Some(10),
                max: Some(2000),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "gestures:scrolling:move_snap_to_grid",
            "When releasing the scroll move gesture, whether it shoud try to snap to the grid.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "gestures:scrolling:move_snap_cursor",
            "When releasing the scroll move gesture, whether it shoud snap the cursor to the newly focused window.",
            true,
            Default::default(),
        ),
        // group:
        ms::<Bool>(
            "group:insert_after_current",
            "whether new windows in a group spawn after current or at group tail",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "group:focus_removed_window",
            "whether HyperWM should focus on the window that has just been moved out of the group",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "group:merge_groups_on_drag",
            "whether window groups can be dragged into other groups",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "group:merge_groups_on_groupbar",
            "whether one group will be merged with another when dragged into its groupbar",
            true,
            Default::default(),
        ),
        ms::<Gradient>(
            "group:col.border_active",
            "active group border color",
            ColorRgba::from_hex(0x66ffff00),
            GradientValueOptions {
                refresh: supplementary::REFRESH_GRADIENTS_GROUPBAR,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "group:col.border_inactive",
            "inactive group border color",
            ColorRgba::from_hex(0x66777700),
            GradientValueOptions {
                refresh: supplementary::REFRESH_GRADIENTS_GROUPBAR,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "group:col.border_locked_inactive",
            "inactive locked group border color",
            ColorRgba::from_hex(0x66ff5500),
            GradientValueOptions {
                refresh: supplementary::REFRESH_GRADIENTS_GROUPBAR,
                ..Default::default()
            },
        ),
        ms::<Gradient>(
            "group:col.border_locked_active",
            "active locked group border color",
            ColorRgba::from_hex(0x66775500),
            GradientValueOptions {
                refresh: supplementary::REFRESH_GRADIENTS_GROUPBAR,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:auto_group",
            "automatically group new windows",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "group:drag_into_group",
            "whether dragging a window into a unlocked group will merge them.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("disabled", 0),
                    ("enabled", 1),
                    ("only_into_groupbar", 2),
                ])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:merge_floated_into_tiled_on_groupbar",
            "whether dragging a floating window into a tiled window groupbar will merge them",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "group:group_on_movetoworkspace",
            "whether using movetoworkspace[silent] will merge the window into the workspace's solitary unlocked group",
            false,
            Default::default(),
        ),
        // group:groupbar:
        ms::<Bool>(
            "group:groupbar:enabled",
            "enables groupbars",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:disable_when_only",
            "disable if contains single window. Considered only if enabled == true",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_WINDOW_STATES,
                ..Default::default()
            },
        ),
        ms::<String>(
            "group:groupbar:font_family",
            "font used to display groupbar titles",
            "[[EMPTY]]",
            Default::default(),
        ),
        ms::<FontWeight>(
            "group:groupbar:font_weight_active",
            "weight of the font used to display active groupbar titles",
            400,
            Default::default(),
        ),
        ms::<FontWeight>(
            "group:groupbar:font_weight_inactive",
            "weight of the font used to display inactive groupbar titles",
            400,
            Default::default(),
        ),
        ms::<Int>(
            "group:groupbar:font_size",
            "font size of groupbar title",
            8,
            IntValueOptions {
                min: Some(2),
                max: Some(64),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:gradients",
            "enables gradients",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "group:groupbar:height",
            "height of the groupbar",
            14,
            IntValueOptions {
                min: Some(1),
                max: Some(64),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "group:groupbar:indicator_gap",
            "height of the gap between the groupbar indicator and title",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(64),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "group:groupbar:indicator_height",
            "height of the groupbar indicator",
            3,
            IntValueOptions {
                min: Some(0),
                max: Some(64),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:stacked",
            "render the groupbar as a vertical stack",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "group:groupbar:priority",
            "sets the decoration priority for groupbars",
            3,
            IntValueOptions {
                min: Some(0),
                max: Some(6),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:render_titles",
            "whether to render titles in the group bar decoration",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "group:groupbar:scrolling",
            "whether scrolling in the groupbar changes group active window",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "group:groupbar:middle_click_close",
            "whether middle clicking the groupbar closes the clicked window",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "group:groupbar:rounding",
            "how much to round the groupbar",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(40),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "group:groupbar:rounding_power",
            "rounding power of groupbar corners (2 is a circle)",
            2.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(10.0),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "group:groupbar:gradient_rounding",
            "how much to round the groupbar gradient",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(40),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "group:groupbar:gradient_rounding_power",
            "rounding power of groupbar gradient corners (2 is a circle)",
            2.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(10.0),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:round_only_edges",
            "if yes, will only round at the groupbar edges",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "group:groupbar:gradient_round_only_edges",
            "if yes, will only round at the groupbar gradient edges",
            true,
            Default::default(),
        ),
        ms::<Color>(
            "group:groupbar:text_color",
            "color for window titles in the groupbar",
            0xffffffff,
            Default::default(),
        ),
        ms::<Color>(
            "group:groupbar:text_color_inactive",
            "color for inactive windows' titles in the groupbar",
            -1,
            Default::default(),
        ),
        ms::<Color>(
            "group:groupbar:text_color_locked_active",
            "color for the active window's title in a locked group",
            -1,
            Default::default(),
        ),
        ms::<Color>(
            "group:groupbar:text_color_locked_inactive",
            "color for inactive windows' titles in locked groups",
            -1,
            Default::default(),
        ),
        ms::<Gradient>(
            "group:groupbar:col.active",
            "active group border color",
            ColorRgba::from_hex(0x66ffff00),
            Default::default(),
        ),
        ms::<Gradient>(
            "group:groupbar:col.inactive",
            "inactive (out of focus) group border color",
            ColorRgba::from_hex(0x66777700),
            Default::default(),
        ),
        ms::<Gradient>(
            "group:groupbar:col.locked_active",
            "active locked group border color",
            ColorRgba::from_hex(0x66ff5500),
            Default::default(),
        ),
        ms::<Gradient>(
            "group:groupbar:col.locked_inactive",
            "inactive locked group border color",
            ColorRgba::from_hex(0x66775500),
            Default::default(),
        ),
        ms::<Int>(
            "group:groupbar:gaps_out",
            "gap between gradients and window",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(20),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "group:groupbar:gaps_in",
            "gap between gradients",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(20),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:keep_upper_gap",
            "keep an upper gap above gradient",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "group:groupbar:text_offset",
            "set an offset for a text",
            0,
            IntValueOptions {
                min: Some(-20),
                max: Some(20),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "group:groupbar:text_padding",
            "set horizontal padding for a text",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(22),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "group:groupbar:blur",
            "enable background blur for groupbars",
            false,
            Default::default(),
        ),
        // misc:
        ms::<Bool>(
            "misc:disable_default_wallpaper",
            "disables the default wallpaper image (wall<N>.png from the data directory)",
            false,
            Default::default(),
        ),
        ms::<String>(
            "misc:font_family",
            "Set the global default font to render the text.",
            "Sans",
            Default::default(),
        ),
        ms::<Int>(
            "misc:force_default_wallpaper",
            "Force any of the 3 default wallpapers. [-1/0/1/2]",
            -1,
            IntValueOptions {
                min: Some(-1),
                max: Some(2),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "misc:vrr",
            "controls the VRR (Adaptive Sync) of your monitors",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(3),
                map: Some(option_map(&[
                    ("off", 0),
                    ("on", 1),
                    ("fullscreen", 2),
                    ("fullscreen_game", 3),
                ])),
                refresh: supplementary::REFRESH_MONITOR_STATES,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:mouse_move_enables_dpms",
            "If DPMS is set to off, wake up the monitors if the mouse moves",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:key_press_enables_dpms",
            "If DPMS is set to off, wake up the monitors if a key is pressed.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:name_vk_after_proc",
            "Name virtual keyboards after the processes that create them.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:always_follow_on_dnd",
            "Will make mouse focus follow the mouse when drag and dropping.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:layers_hog_keyboard_focus",
            "If true, will make keyboard-interactive layers keep their focus on mouse move.",
            true,
            BoolValueOptions {
                deprecation_notice: Some(
                    "Moved to layers category. Use layers:layers_hog_keyboard_focus instead.",
                ),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:animate_manual_resizes",
            "If true, will animate manual window resizes/moves",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:animate_mouse_windowdragging",
            "If true, will animate windows being dragged by mouse.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:disable_autoreload",
            "If true, the config will not reload automatically on save.",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_CONFIG_WATCHER,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:enable_swallow",
            "Enable window swallowing",
            false,
            Default::default(),
        ),
        ms::<String>(
            "misc:swallow_regex",
            "The class regex to be used for windows that should be swallowed.",
            STRVAL_EMPTY,
            Default::default(),
        ),
        ms::<String>(
            "misc:swallow_exception_regex",
            "The title regex to be used for windows that should not be swallowed.",
            STRVAL_EMPTY,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:focus_on_activate",
            "Whether HyperWM should focus an app that requests to be focused.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:mouse_move_focuses_monitor",
            "Whether mouse moving into a different monitor should focus it",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:allow_session_lock_restore",
            "if true, will allow you to restart a lockscreen app in case it crashes.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:session_lock_xray",
            "keep rendering workspaces below your lockscreen",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:session_lock_blur",
            "Enable blur for lockscreen. You probably want to enable `session_lock_xray`.",
            false,
            Default::default(),
        ),
        ms::<Color>(
            "misc:background_color",
            "change the background color.",
            0xff111111,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:close_special_on_empty",
            "close the special workspace if the last window is removed",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "misc:on_focus_under_fullscreen",
            "if there is a fullscreen or maximized window, decide whether a tiled window requested to focus should replace it.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("ignore", 0),
                    ("take_over", 1),
                    ("exit_fullscreen", 2),
                ])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "misc:exit_window_retains_fullscreen",
            "whether closing a fullscreen window makes the next focused window to be fullscreened",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(3),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("enable", 1),
                    ("only_when_grouped", 2),
                    ("only_when_nongrouped", 3),
                ])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "misc:initial_workspace_tracking",
            "if enabled, windows will open on the workspace they were invoked on.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "misc:initial_workspace_token_timeout",
            "the time in seconds a window has to open on its invoked workspace before the tracking token expires.",
            10,
            IntValueOptions {
                min: Some(1),
                max: Some(3600),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:middle_click_paste",
            "whether to enable middle-click-paste (aka primary selection)",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "misc:render_unfocused_fps",
            "the maximum limit for renderunfocused windows' fps in the background",
            15,
            IntValueOptions {
                min: Some(1),
                max: Some(120),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:disable_xdg_env_checks",
            "disable the warning if XDG environment is externally managed",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:disable_dialog_check",
            "disable the warning if hyperwm-dialog is missing",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:disable_watchdog_warning",
            "whether to disable the warning about not using start-hyperwm.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "misc:lockdead_screen_delay",
            "the delay in ms after the lockdead screen appears.",
            1000,
            IntValueOptions {
                min: Some(0),
                max: Some(5000),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:enable_anr_dialog",
            "whether to enable the ANR (app not responding) dialog when your apps hang",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "misc:anr_missed_pings",
            "number of missed pings before showing the ANR dialog",
            5,
            IntValueOptions {
                min: Some(1),
                max: Some(20),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "misc:screencopy_force_8b",
            "forces 8 bit screencopy",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:disable_scale_notification",
            "disables notification popup when a monitor fails to set a suitable scale",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "misc:size_limits_tiled",
            "whether to apply minsize and maxsize rules to tiled windows",
            false,
            Default::default(),
        ),
        ms::<String>(
            "misc:bell_sound",
            "path to custom wav/ogg system bell. `none` or an empty string mute it. `default` uses the system's current one.",
            "default",
            Default::default(),
        ),
        ms::<Int>(
            "misc:new_float_force_onscreen",
            "whether new floating windows must be placed fully/partially on-screen",
            2,
            Default::default(),
        ),
        ms::<Int>(
            "misc:float_force_onscreen",
            "whether existing floating windows must remain fully/partially on-screen",
            0,
            Default::default(),
        ),
        // layer:
        ms::<Bool>(
            "layers:allow_new_top_layers_over_existing_fullscreen",
            "If false, newly mapped layers are not allowed to render over existing covering fullscreen window. Note that fullscreen hides all pre-existing top layers regardless of this setting",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "layers:layers_hog_keyboard_focus",
            "If true, will make keyboard-interactive layers keep their focus on mouse move.",
            true,
            Default::default(),
        ),
        // binds:
        ms::<Bool>(
            "binds:pass_mouse_when_bound",
            "if disabled, will not pass the mouse events to apps / dragging windows around if a keybind has been triggered.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "binds:scroll_event_delay",
            "in ms, how many ms to wait after a scroll event to allow passing another one for the binds.",
            300,
            IntValueOptions {
                min: Some(0),
                max: Some(2000),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "binds:workspace_back_and_forth",
            "An attempt to switch to the currently focused workspace will instead switch to the previous workspace.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("disabled", 0),
                    ("all_monitors", 1),
                    ("per_monitor", 2),
                ])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "binds:hide_special_on_workspace_change",
            "If enabled, changing the active workspace will hide the special workspace on the monitor.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:allow_workspace_cycles",
            "If enabled, workspaces don't forget their previous workspace.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "binds:workspace_center_on",
            "Whether switching workspaces should center the cursor on the workspace (0) or on the last active window (1)",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "binds:focus_preferred_method",
            "sets the preferred focus finding method when using focuswindow/movewindow/etc with a direction.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "binds:ignore_group_lock",
            "If enabled, dispatchers like moveintogroup, moveoutofgroup and movewindoworgroup will ignore lock per group.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:movefocus_cycles_fullscreen",
            "If enabled, when on a fullscreen window, movefocus will cycle fullscreen.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:movefocus_cycles_groupfirst",
            "If enabled, when in a grouped window, movefocus will cycle windows in the groups first.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:disable_keybind_grabbing",
            "If enabled, apps that request keybinds to be disabled will not be able to do so.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:window_direction_monitor_fallback",
            "If enabled, moving a window or focus over the edge of a monitor with a direction will move it to the next monitor.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:allow_pin_fullscreen",
            "Allows fullscreen to pinned windows, and restore their pinned status afterwards",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "binds:client_requested_fs_uses_layout_handler",
            "If false, client requested FS will use default FS handler",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "binds:drag_threshold",
            "Movement threshold in pixels for window dragging and c/g bind flags. 0 to disable.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(i32::MAX as i64),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "binds:drag_center_window",
            "If enabled, dragging a tiled or fullscreen window will center it on the cursor when it becomes floating.",
            true,
            Default::default(),
        ),
        // xwayland:
        ms::<Bool>(
            "xwayland:enabled",
            "allow running applications using X11",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "xwayland:use_nearest_neighbor",
            "uses the nearest neighbor filtering for xwayland apps, making them pixelated rather than blurry",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "xwayland:force_zero_scaling",
            "forces a scale of 1 on xwayland windows on scaled displays.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "xwayland:create_abstract_socket",
            "Create the abstract Unix domain socket for XWayland",
            false,
            Default::default(),
        ),
        // opengl:
        ms::<Bool>(
            "opengl:nvidia_anti_flicker",
            "reduces flickering on nvidia at the cost of possible frame drops on lower-end GPUs.",
            true,
            Default::default(),
        ),
        // render:
        ms::<Int>(
            "render:direct_scanout",
            "Enables direct scanout.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "render:expand_undersized_textures",
            "Whether to expand textures that have not yet resized to be larger.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "render:xp_mode",
            "Disable back buffer and bottom layer rendering.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "render:ctm_animation",
            "Whether to enable a fade animation for CTM changes.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "render:cm_enabled",
            "Enable Color Management pipelines (requires restart to fully take effect)",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "render:send_content_type",
            "Report content type to allow monitor profile autoswitch",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "render:cm_auto_hdr",
            "Auto-switch to hdr mode when fullscreen app is in hdr",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("hdr", 1), ("hdredid", 2)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "render:new_render_scheduling",
            "enable new render scheduling, which should improve FPS on underpowered devices.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "render:async_commit",
            "Submit eligible output commits asynchronously.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "render:non_shader_cm",
            "Enable CM without shader.",
            3,
            IntValueOptions {
                min: Some(0),
                max: Some(3),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("always", 1),
                    ("ondemand", 2),
                    ("ignore", 3),
                ])),
                ..Default::default()
            },
        ),
        ms::<String>(
            "render:cm_sdr_eotf",
            "Default transfer function for displaying SDR apps.",
            "default",
            Default::default(),
        ),
        ms::<Bool>(
            "render:commit_timing_enabled",
            "Enable commit timing proto. Requires restart",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "render:icc_vcgt_enabled",
            "Enable sending VCGT ramps to KMS with ICC profiles",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "render:use_shader_blur_blend",
            "Use experimental blurred bg blending",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "render:use_fp16",
            "Use experimental internal FP16 buffer.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "render:keep_unmodified_copy",
            "Keep umodified SDR frame copy for sreensharing.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "render:non_shader_cm_interop",
            "non_shader_cm interaction with ctm proto (blue-light filters and similar).",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "render:fp16_sdr_tf",
            "Internal workbuffer transfer function for fp16 in SDR mode",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                map: Some(option_map(&[("monitor", 0), ("linear", 1)])),
                ..Default::default()
            },
        ),
        // HyperWM's own option (docs/PICTURE.md section 11), in the general table so that every reader of the render
        // options finds it.
        ms::<Int>(
            "render:cm_tonemap",
            "the tone mapping of HDR content brighter than its output, for windows without a tonemap window rule and for the shell's layers: bt2390 the ITU-R BT.2390 EETF (1:1 below a knee, the content peak on the output's peak), on the extended Reinhard curve, limited a knee curve, clamp clips at the output's peak, off none",
            4,
            IntValueOptions {
                min: Some(0),
                max: Some(4),
                map: Some(option_map(&[
                    ("off", 0),
                    ("on", 1),
                    ("clamp", 2),
                    ("limited", 3),
                    ("bt2390", 4),
                ])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "render:not_shown_fifo_lock",
            "Control fifo locking for not shown surfaces. always - use fifo lock for any surface, ignore_unfocused - ignore render_unfocused windows, never - skip locking invisible surfaces",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("always", 0),
                    ("ignore_unfocused", 1),
                    ("never", 2),
                ])),
                ..Default::default()
            },
        ),
        // cursor:
        ms::<Bool>(
            "cursor:invisible",
            "don't render cursors",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "cursor:no_hardware_cursors",
            "disables hardware cursors.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("Disabled", 0), ("Enabled", 1), ("Auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "cursor:no_break_fs_vrr",
            "disables scheduling new frames on cursor movement for fullscreen apps with VRR enabled.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "cursor:min_refresh_rate",
            "minimum refresh rate for cursor movement when no_break_fs_vrr is active.",
            24,
            IntValueOptions {
                min: Some(10),
                max: Some(500),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "cursor:hotspot_padding",
            "the padding, in logical px, between screen edges and the cursor",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(20),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "cursor:inactive_timeout",
            "in seconds, after how many seconds of cursor's inactivity to hide it. Set to 0 for never.",
            0.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1000.0),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "cursor:no_warps",
            "if true, will not warp the cursor in many cases",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:persistent_warps",
            "When a window is refocused, the cursor returns to its last position relative to that window.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "cursor:warp_on_change_workspace",
            "Move the cursor to the last focused window after changing the workspace.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("force", 2)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "cursor:warp_on_monitor_change",
            "Move the cursor to the last focused window when focusing a different monitor.",
            -1,
            IntValueOptions {
                min: Some(-1),
                max: Some(2),
                map: Some(option_map(&[
                    ("same_as_warp_on_change_workspace", -1),
                    ("disable", 0),
                    ("enable", 1),
                    ("force", 2),
                ])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "cursor:warp_on_toggle_special",
            "Move the cursor to the last focused window when toggling a special workspace.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("force", 2)])),
                ..Default::default()
            },
        ),
        ms::<String>(
            "cursor:default_monitor",
            "the name of a default monitor for the cursor to be set to on startup",
            STRVAL_EMPTY,
            Default::default(),
        ),
        ms::<Float>(
            "cursor:zoom_factor",
            "the factor to zoom by around the cursor. 1 means no zoom.",
            1.0,
            FloatValueOptions {
                min: Some(1.0),
                max: Some(10.0),
                refresh: supplementary::REFRESH_CURSOR_ZOOMS,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "cursor:zoom_rigid",
            "whether the zoom should follow the cursor rigidly or loosely",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:zoom_disable_aa",
            "If enabled, when zooming, no antialiasing will be used",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:zoom_detached_camera",
            "Detaches the camera from the mouse when zoomed in",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:hide_on_key_press",
            "Hides the cursor when you press any key until the mouse is moved.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:hide_on_touch",
            "Hides the cursor when the last input was a touch input until a mouse input is done.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:hide_on_tablet",
            "Hides the cursor when the last input was a tablet input until a mouse input is done.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "cursor:use_cpu_buffer",
            "Makes HW cursors use a CPU buffer.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "cursor:sync_gsettings_theme",
            "sync xcursor theme with gsettings",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "cursor:warp_back_after_non_mouse_input",
            "warp the cursor back to where it was after using a non-mouse input to move it.",
            false,
            Default::default(),
        ),
        // ecosystem:
        ms::<Bool>(
            "ecosystem:no_update_news",
            "disable the popup that shows up when you update HyperWM to a new version.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "ecosystem:no_donation_nag",
            "disable the popup that shows up twice a year encouraging to donate.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "ecosystem:enforce_permissions",
            "whether to enable permission control.",
            false,
            Default::default(),
        ),
        // debug:
        ms::<Bool>(
            "debug:overlay",
            "print the debug performance overlay.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:damage_blink",
            "flash damaged areas",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:gl_debugging",
            "enable OpenGL debugging and error checking.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:disable_logs",
            "disable logging to a file",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:disable_time",
            "disables time logging",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "debug:damage_tracking",
            "redraw only the needed bits of the display.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("monitor", 1), ("full", 2)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "debug:enable_stdout_logs",
            "enables logging to stdout",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "debug:manual_crash",
            "set to 1 and then back to 0 to crash HyperWM.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "debug:suppress_errors",
            "if true, do not display config file parsing errors.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:disable_scale_checks",
            "disables verification of the scale factors.",
            false,
            Default::default(),
        ),
        ms::<Int>(
            "debug:error_limit",
            "limits the number of displayed config file parsing errors.",
            5,
            IntValueOptions {
                min: Some(0),
                max: Some(20),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "debug:error_position",
            "sets the position of the error bar.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                map: Some(option_map(&[("top", 0), ("bottom", 1)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "debug:colored_stdout_logs",
            "enables colors in the stdout logs.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:log_damage",
            "enables logging the damage.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:pass",
            "enables render pass debugging.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:full_cm_proto",
            "claims support for all cm proto features (requires restart)",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:ds_handle_same_buffer",
            "Special case for DS with unmodified buffer",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:ds_handle_same_buffer_fifo",
            "Special case for DS with unmodified buffer unlocks fifo",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:render_solitary_wo_damage",
            "Render solitary window with empty damage",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "debug:vfr",
            "controls the VFR status of HyperWM. Do not turn off unless debugging",
            true,
            Default::default(),
        ),
        ms::<Int>(
            "debug:invalidate_buffers",
            "allow buffer invalidation.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                map: Some(option_map(&[("disable", 0), ("enable", 1)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "debug:invalidate_fp16",
            "allow fp16 buffer invalidation.",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("disable", 0), ("enable", 1), ("auto", 2)])),
                deprecation_notice: Some(
                    "no longer does anything, use debug:invalidate_buffers instead.",
                ),
                ..Default::default()
            },
        ),
        // layout:
        ms::<Vec2>(
            "layout:single_window_aspect_ratio",
            "If specified, whenever only a single window is open, it will be coerced into the specified aspect ratio.",
            Vec2Data { x: 0.0, y: 0.0 },
            Vec2ValueOptions {
                validator: Some(vec2_range(0.0, 0.0, 1000.0, 1000.0)),
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "layout:single_window_aspect_ratio_tolerance",
            "Minimum distance for single_window_aspect_ratio to take effect.",
            0.1,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        // dwindle:
        ms::<Int>(
            "dwindle:force_split",
            "force a split direction for new windows",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("follow_mouse", 0),
                    ("left", 1),
                    ("right", 2),
                ])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "dwindle:preserve_split",
            "if enabled, the split will not change regardless of what happens to the container.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "dwindle:smart_split",
            "if enabled, allows a more precise control over the window split direction based on the cursor's position.",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "dwindle:smart_resizing",
            "if enabled, resizing direction will be determined by the mouse's position on the window.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "dwindle:permanent_direction_override",
            "if enabled, makes the preselect direction persist.",
            false,
            Default::default(),
        ),
        ms::<Float>(
            "dwindle:special_scale_factor",
            "specifies the scale factor of windows on the special workspace",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                deprecation_notice: Some("Use workspace rules to achieve the same effect"),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "dwindle:split_width_multiplier",
            "specifies the auto-split width multiplier",
            1.0,
            FloatValueOptions {
                min: Some(0.1),
                max: Some(3.0),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "dwindle:use_active_for_splits",
            "whether to prefer the active window or the mouse position for splits",
            true,
            Default::default(),
        ),
        ms::<Float>(
            "dwindle:default_split_ratio",
            "the default split ratio on window open.",
            1.0,
            FloatValueOptions {
                min: Some(0.1),
                max: Some(1.9),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "dwindle:split_bias",
            "specifies which window will receive the split ratio.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                map: Some(option_map(&[("directional", 0), ("current", 1)])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "dwindle:precise_mouse_move",
            "if enabled, bindm movewindow will drop the window more precisely depending on where your mouse is.",
            false,
            Default::default(),
        ),
        // master:
        ms::<Bool>(
            "master:allow_small_split",
            "enable adding additional master windows in a horizontal split style",
            false,
            Default::default(),
        ),
        ms::<Float>(
            "master:special_scale_factor",
            "the scale of the special workspace windows.",
            1.0,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                deprecation_notice: Some("Use workspace rules to achieve the same effect"),
                ..Default::default()
            },
        ),
        ms::<Float>(
            "master:mfact",
            "the size as a percentage of the master window.",
            0.55,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<String>(
            "master:new_status",
            "`master`: new window becomes master; `slave`: new windows are added to slave stack; `inherit`: inherit from focused window",
            "slave",
            Default::default(),
        ),
        ms::<Bool>(
            "master:new_on_top",
            "whether a newly open window should be on the top of the stack",
            false,
            Default::default(),
        ),
        ms::<String>(
            "master:new_on_active",
            "`before`, `after`: place new window relative to the focused window; `none`: place new window according to new_on_top.",
            "none",
            Default::default(),
        ),
        ms::<String>(
            "master:orientation",
            "default placement of the master area",
            "left",
            StringValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Int>(
            "master:slave_count_for_center_master",
            "when using orientation=center, make the master window centered only when at least this many slave windows are open.",
            2,
            IntValueOptions {
                min: Some(0),
                max: Some(10),
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<String>(
            "master:center_master_fallback",
            "Set fallback for center master when slaves are less than slave_count_for_center_master",
            "left",
            StringValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "master:center_ignores_reserved",
            "centers the master window on monitor ignoring reserved areas",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "master:smart_resizing",
            "if enabled, resizing direction will be determined by the mouse's position on the window.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "master:drop_at_cursor",
            "when enabled, dragging and dropping windows will put them at the cursor position.",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "master:always_keep_position",
            "whether to keep the master window in its configured position when there are no slave windows",
            false,
            BoolValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "master:focus_master_on_close",
            "when enabled, closing a window focuses the master window",
            false,
            Default::default(),
        ),
        // scrolling:
        ms::<Bool>(
            "scrolling:fullscreen_on_one_column",
            "when enabled, a single column on a workspace will always span the entire screen.",
            true,
            BoolValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Float>(
            "scrolling:column_width",
            "the default width of a column.",
            0.5,
            FloatValueOptions {
                min: Some(0.1),
                max: Some(1.0),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "scrolling:focus_fit_method",
            "When a column is focused, what method should be used to bring it into view",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(1),
                map: Some(option_map(&[("center", 0), ("fit", 1)])),
                ..Default::default()
            },
        ),
        ms::<Int>(
            "scrolling:follow_focus",
            "Behaviour of the scrolling tape when a window is in focus. 0: Focus doesn't cause tape move. 1: Focus may cause tape move, mouse click always moves the tape. 2: Focus may cause tape move.",
            1,
            Default::default(),
        ),
        ms::<Float>(
            "scrolling:follow_min_visible",
            "when a window is focused, require that at least a given fraction of it is visible for focus to follow",
            0.4,
            FloatValueOptions {
                min: Some(0.0),
                max: Some(1.0),
                ..Default::default()
            },
        ),
        ms::<String>(
            "scrolling:explicit_column_widths",
            "A comma-separated list of preconfigured widths for colresize +conf/-conf",
            "0.333, 0.5, 0.667, 1.0",
            Default::default(),
        ),
        ms::<String>(
            "scrolling:direction",
            "Direction in which new windows appear and the layout scrolls",
            "right",
            StringValueOptions {
                refresh: supplementary::REFRESH_LAYOUTS,
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "scrolling:wrap_focus",
            "Determines if column focus wraps around",
            true,
            Default::default(),
        ),
        ms::<Bool>(
            "scrolling:wrap_swapcol",
            "Determines if column movement wraps around",
            true,
            Default::default(),
        ),
        // experimental:
        ms::<Bool>(
            "experimental:wp_cm_1_2",
            "Allow wp-cm-v1 version 2",
            true,
            Default::default(),
        ),
        // input_capture:
        ms::<Bool>(
            "input-capture:capture_modifiers",
            "If enabled, modifiers are also captured and sent to the program",
            false,
            Default::default(),
        ),
        ms::<Bool>(
            "input-capture:enforce_barriers",
            "If enabled, throw a wayland error when a invalid barrier is received",
            true,
            Default::default(),
        ),
        // quirks:
        ms::<Int>(
            "quirks:prefer_hdr",
            "Prefer HDR mode.",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[
                    ("disable", 0),
                    ("enable", 1),
                    ("gamescope_only", 2),
                ])),
                ..Default::default()
            },
        ),
        ms::<Bool>(
            "quirks:skip_non_kms_dmabuf_formats",
            "Do not report dmabuf formats which cannot be imported into KMS",
            false,
            Default::default(),
        ),
    ]
}
