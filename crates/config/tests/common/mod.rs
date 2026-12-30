// Support code of the option table tests: describes every option as plain
// data (kind, default, range, map, refresh flags, validator), so that the
// tests can check the table and the list layouts by a route that does not run
// the code under test.

#![allow(dead_code)]

use std::collections::BTreeMap;

use hyperwm_config::values::config_values::{
    BoolValue, ColorValue, CssGapValue, FloatValue, FontWeightValue, GradientValue, IValue,
    IntValue, StringValue, ValidatorInfo, Vec2Value,
};
use hyperwm_config::values::hyperwm_values::all_config_values;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

/// The default of an option as the plain value its type stores.
#[derive(Clone, PartialEq, Debug)]
pub enum OptionDefault {
    Bool(bool),
    Int(i64),
    Float(f32),
    Str(String),
    /// A gradient of one colour and angle 0: the colour as `0xAARRGGBB`.
    Gradient(u32),
    Vec2(f32, f32),
    /// Top, right, bottom and left.
    CssGap(i64, i64, i64, i64),
    FontWeight(i64),
    Color(i64),
}

/// One option as plain data.
#[derive(Clone, PartialEq, Debug)]
pub struct OptionSpec {
    pub kind: &'static str,
    pub name: String,
    pub description: String,
    pub default: OptionDefault,
    pub int_range: (Option<i64>, Option<i64>),
    pub float_range: (Option<f32>, Option<f32>),
    pub map: Option<Vec<(String, i64)>>,
    pub refresh: u16,
    pub validator: Option<ValidatorInfo>,
    pub deprecation_notice: Option<String>,
}

fn cast<T: 'static>(v: &Sp<dyn IValue>) -> Sp<T> {
    dynamic_pointer_cast::<T, _>(v)
}

/// The kind of an option: the name of its value type.
pub fn kind_of(v: &Sp<dyn IValue>) -> &'static str {
    if cast::<BoolValue>(v).valid() {
        "Bool"
    } else if cast::<ColorValue>(v).valid() {
        "Color"
    } else if cast::<CssGapValue>(v).valid() {
        "CssGap"
    } else if cast::<FloatValue>(v).valid() {
        "Float"
    } else if cast::<FontWeightValue>(v).valid() {
        "FontWeight"
    } else if cast::<GradientValue>(v).valid() {
        "Gradient"
    } else if cast::<IntValue>(v).valid() {
        "Int"
    } else if cast::<StringValue>(v).valid() {
        "String"
    } else if cast::<Vec2Value>(v).valid() {
        "Vec2"
    } else {
        panic!("unknown value class for {}", v.name())
    }
}

/// `0xAARRGGBB` of a colour from its channels: each channel is truncated from
/// `channel * 255`.
fn channels_hex(a: f64, r: f64, g: f64, b: f64) -> u32 {
    let ch = |x: f64| (x * 255.0) as u32;
    ch(a) * 0x1000000 + ch(r) * 0x10000 + ch(g) * 0x100 + ch(b)
}

pub fn spec_of(v: &Sp<dyn IValue>) -> OptionSpec {
    let kind = kind_of(v);
    let mut spec = OptionSpec {
        kind,
        name: v.name().to_string(),
        description: v.description().to_string(),
        default: OptionDefault::Bool(false),
        int_range: (None, None),
        float_range: (None, None),
        map: None,
        refresh: v.refresh_bits(),
        validator: None,
        deprecation_notice: v.deprecation_notice().map(str::to_string),
    };
    match kind {
        "Bool" => spec.default = OptionDefault::Bool(cast::<BoolValue>(v).default_val()),
        "Color" => spec.default = OptionDefault::Color(cast::<ColorValue>(v).default_val()),
        "CssGap" => {
            let x = cast::<CssGapValue>(v);
            let d = x.default_val();
            spec.default = OptionDefault::CssGap(d.top, d.right, d.bottom, d.left);
            spec.int_range = (x.min, x.max);
        }
        "Float" => {
            let x = cast::<FloatValue>(v);
            spec.default = OptionDefault::Float(x.default_val());
            spec.float_range = (x.min, x.max);
        }
        "FontWeight" => {
            spec.default = OptionDefault::FontWeight(cast::<FontWeightValue>(v).default_val().value)
        }
        "Gradient" => {
            let d = cast::<GradientValue>(v).default_val();
            assert_eq!(d.colors.len(), 1, "{}", v.name());
            assert_eq!(d.angle, 0.0, "{}", v.name());
            let c = &d.colors[0];
            spec.default = OptionDefault::Gradient(channels_hex(c.a, c.r, c.g, c.b));
        }
        "Int" => {
            let x = cast::<IntValue>(v);
            spec.default = OptionDefault::Int(x.default_val());
            spec.int_range = (x.min, x.max);
            spec.map = x.map.clone();
        }
        "String" => {
            let x = cast::<StringValue>(v);
            spec.default = OptionDefault::Str(x.default_val());
            spec.validator = x.validator().map(|f| f.info().clone());
        }
        "Vec2" => {
            let x = cast::<Vec2Value>(v);
            let d = x.default_val();
            spec.default = OptionDefault::Vec2(d.x, d.y);
            spec.validator = x.validator().map(|f| f.info().clone());
        }
        other => panic!("unknown kind {other}"),
    }
    spec
}

/// Every option the compositor knows, as plain data, in table order.
pub fn specs() -> Vec<OptionSpec> {
    all_config_values().iter().map(spec_of).collect()
}

/// The refresh flags by name, with the values the schema's `Refresh` line
/// names them by (a combined flag includes the bits it implies).
pub fn refresh_flags() -> BTreeMap<String, u16> {
    [
        ("REFRESH_LAYOUTS", 1 << 0),
        ("REFRESH_INPUT_DEVICES", 1 << 1),
        ("REFRESH_SCREEN_SHADER", 1 << 2),
        ("REFRESH_BLUR_FB", 1 << 3),
        ("REFRESH_RULES", 1 << 4),
        ("REFRESH_WINDOW_STATES", (1 << 5) | (1 << 4)),
        ("REFRESH_MONITOR_STATES", (1 << 6) | (1 << 0)),
        ("REFRESH_CURSOR_ZOOMS", 1 << 7),
        ("REFRESH_CONFIG_WATCHER", 1 << 8),
        ("REFRESH_GRADIENTS_GROUPBAR", 1 << 9),
    ]
    .into_iter()
    .map(|(name, bits)| (name.to_string(), bits))
    .collect()
}

/// The options every input device may override, in the order of
/// `CONFIG_DEVICE_VALUE_NAMES`.
pub const DEVICE_VALUE_NAMES: &[&str] = &[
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
