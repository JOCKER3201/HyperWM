// Tests of the option table (hyperwm_config::values): its size, the shape of
// sample options of every value type, the validators, the value types'
// behaviour before and after binding, the number formats and the JSON dump.

mod common;

use std::any::TypeId;
use std::collections::HashSet;

use common::{OptionDefault, specs};
use hyperwm_config::shared::complex::complex_data_type::IComplexConfigValue;
use hyperwm_config::shared::complex::complex_data_types::{
    CssGapData, FontWeightConfigValueData, GradientValueData,
};
use hyperwm_config::shared::types::Vec2;
use hyperwm_config::values::config_values::{
    BoolValue, CONFIG_DEVICE_VALUE_NAMES, ColorValue, CssGapValue, FloatValue, FontWeightValue,
    GradientValue, IValue, IntValue, IntValueOptions, StringValue, ValidatorInfo, Vec2Value,
    config_values, format_float, format_hex, get_as_json, get_as_json_of, get_config_values,
    make_config_value, str_choice, upcast_value, vec2_range,
};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

fn cast<T: 'static>(v: &Sp<dyn IValue>) -> Sp<T> {
    dynamic_pointer_cast::<T, _>(v)
}

#[test]
fn the_table_has_404_options() {
    // 403 from upstream and HyperWM's render:cm_tonemap.
    assert_eq!(config_values().len(), 404);
}

/// Spot checks of the table: the kind, default, range and map of options of
/// every value type.
#[test]
fn sample_options_have_the_documented_shape() {
    let specs = specs();
    let find = |name: &str| {
        specs
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} missing"))
    };

    let s = find("general:border_size");
    assert_eq!(s.kind, "Int");
    assert_eq!(s.default, OptionDefault::Int(1));
    assert_eq!(s.int_range, (Some(0), Some(20)));
    assert_eq!(s.refresh, common::refresh_flags()["REFRESH_WINDOW_STATES"]);

    let s = find("general:resize_corner");
    assert_eq!(s.int_range, (Some(0), Some(4)));
    assert_eq!(
        s.map,
        Some(
            [
                ("disable", 0),
                ("top_left", 1),
                ("top_right", 2),
                ("bottom_right", 3),
                ("bottom_left", 4),
            ]
            .map(|(k, v)| (k.to_string(), v))
            .to_vec()
        )
    );

    let s = find("binds:drag_threshold");
    assert_eq!(s.int_range, (Some(0), Some(i32::MAX as i64)));

    let s = find("general:allow_tearing");
    assert_eq!(s.kind, "Bool");
    assert_eq!(s.default, OptionDefault::Bool(false));

    let s = find("decoration:rounding_power");
    assert_eq!(s.kind, "Float");
    assert_eq!(s.default, OptionDefault::Float(2.0));
    assert_eq!(s.float_range, (Some(1.0), Some(10.0)));

    let s = find("general:layout");
    assert_eq!(s.kind, "String");
    assert_eq!(s.default, OptionDefault::Str("dwindle".into()));
    assert_eq!(s.validator, None);

    let s = find("input:accel_profile");
    assert_eq!(s.default, OptionDefault::Str("[[EMPTY]]".into()));
    assert_eq!(
        s.validator,
        Some(ValidatorInfo::StrChoice(vec![
            "adaptive".into(),
            "flat".into(),
            "custom*".into()
        ]))
    );

    let s = find("general:gaps_in");
    assert_eq!(s.kind, "CssGap");
    assert_eq!(s.default, OptionDefault::CssGap(5, 5, 5, 5));

    let s = find("general:col.inactive_border");
    assert_eq!(s.kind, "Gradient");
    assert_eq!(s.default, OptionDefault::Gradient(0xff444444));

    let s = find("decoration:shadow:offset");
    assert_eq!(s.kind, "Vec2");
    assert_eq!(s.default, OptionDefault::Vec2(0.0, 0.0));
    assert_eq!(
        s.validator,
        Some(ValidatorInfo::Vec2Range {
            min_x: -250.0,
            min_y: -250.0,
            max_x: 250.0,
            max_y: 250.0
        })
    );

    let s = find("group:groupbar:font_weight_active");
    assert_eq!(s.kind, "FontWeight");
    assert_eq!(s.default, OptionDefault::FontWeight(400));

    let s = find("group:groupbar:text_color_inactive");
    assert_eq!(s.kind, "Color");
    assert_eq!(s.default, OptionDefault::Color(-1));

    let s = find("debug:invalidate_fp16");
    assert_eq!(
        s.deprecation_notice.as_deref(),
        Some("no longer does anything, use debug:invalidate_buffers instead.")
    );
}

/// Ranges, maps and validators only exist on the value types that carry them.
#[test]
fn options_carry_only_what_their_type_has() {
    for s in specs() {
        let ctx = &s.name;
        assert!(!s.description.is_empty(), "{ctx}: description");
        assert!(s.name.contains(':'), "{ctx}: no section");
        if !matches!(s.kind, "Int" | "CssGap") {
            assert_eq!(s.int_range, (None, None), "{ctx}");
        }
        if s.kind != "Float" {
            assert_eq!(s.float_range, (None, None), "{ctx}");
        }
        if s.kind != "Int" {
            assert!(s.map.is_none(), "{ctx}");
        }
        if !matches!(s.kind, "String" | "Vec2") {
            assert!(s.validator.is_none(), "{ctx}");
        }
        match (s.kind, &s.validator) {
            ("String", Some(ValidatorInfo::Vec2Range { .. })) => {
                panic!("{ctx}: vec2 range on a string")
            }
            ("Vec2", Some(ValidatorInfo::StrChoice(_))) => panic!("{ctx}: choices on a vec2"),
            _ => {}
        }
        if let (Some(lo), Some(hi)) = s.int_range {
            assert!(lo <= hi, "{ctx}: range");
        }
        match s.default {
            OptionDefault::Int(d) => {
                if let Some(lo) = s.int_range.0 {
                    assert!(d >= lo, "{ctx}: default below the range");
                }
                if let Some(hi) = s.int_range.1 {
                    assert!(d <= hi, "{ctx}: default above the range");
                }
            }
            OptionDefault::Float(d) => {
                if let Some(lo) = s.float_range.0 {
                    assert!(d >= lo, "{ctx}: default below the range");
                }
                if let Some(hi) = s.float_range.1 {
                    assert!(d <= hi, "{ctx}: default above the range");
                }
            }
            _ => {}
        }
    }
}

#[test]
fn option_names_are_unique() {
    let mut seen = HashSet::new();
    for v in config_values() {
        assert!(seen.insert(v.name()), "duplicate option {}", v.name());
    }
}

#[test]
fn device_value_names_are_listed_and_exist() {
    let ours: Vec<&str> = CONFIG_DEVICE_VALUE_NAMES.to_vec();
    assert_eq!(ours, common::DEVICE_VALUE_NAMES);
    let names: HashSet<&str> = config_values().iter().map(|v| v.name()).collect();
    for n in CONFIG_DEVICE_VALUE_NAMES {
        // Every device value has a generic counterpart.
        assert!(names.contains(n), "{n} has no generic counterpart");
    }
}

#[test]
fn refresh_flags_have_the_documented_values() {
    use hyperwm_config::supplementary::prop_refresher::prop_refresher as s;
    let flags = common::refresh_flags();
    let ours = [
        ("REFRESH_LAYOUTS", s::REFRESH_LAYOUTS),
        ("REFRESH_INPUT_DEVICES", s::REFRESH_INPUT_DEVICES),
        ("REFRESH_SCREEN_SHADER", s::REFRESH_SCREEN_SHADER),
        ("REFRESH_BLUR_FB", s::REFRESH_BLUR_FB),
        ("REFRESH_RULES", s::REFRESH_RULES),
        ("REFRESH_WINDOW_STATES", s::REFRESH_WINDOW_STATES),
        ("REFRESH_MONITOR_STATES", s::REFRESH_MONITOR_STATES),
        ("REFRESH_CURSOR_ZOOMS", s::REFRESH_CURSOR_ZOOMS),
        ("REFRESH_CONFIG_WATCHER", s::REFRESH_CONFIG_WATCHER),
        ("REFRESH_GRADIENTS_GROUPBAR", s::REFRESH_GRADIENTS_GROUPBAR),
    ];
    assert_eq!(flags.len(), ours.len());
    for (name, value) in ours {
        assert_eq!(flags[name], value, "{name}");
    }
    assert_eq!(s::REFRESH_ALL, u16::MAX);
}

// vec2_range: "value out of range [min x, min y] - [max x, max y]" with the
// floats written by `format_float`.
#[test]
fn vec2_range_validator() {
    let v = vec2_range(-250.0, -250.0, 250.0, 250.0);
    assert_eq!(v.call(&Vec2 { x: 0.0, y: 250.0 }), Ok(()));
    assert_eq!(
        v.call(&Vec2 { x: -250.5, y: 0.0 }),
        Err("value out of range [-250, -250] - [250, 250]".into())
    );
    let v = vec2_range(-100000.0, -100000.0, 100000.0, 100000.0);
    assert_eq!(
        v.call(&Vec2 {
            x: 0.0,
            y: 100001.0
        }),
        Err("value out of range [-1e+05, -1e+05] - [1e+05, 1e+05]".into())
    );
    assert_eq!(
        *v.info(),
        ValidatorInfo::Vec2Range {
            min_x: -100000.0,
            min_y: -100000.0,
            max_x: 100000.0,
            max_y: 100000.0
        }
    );
}

// str_choice: exact entries, `*` prefixes, empty entries skipped, and
// "bad value \"<value>\", allowed values are: <entries>" listing every entry quoted.
#[test]
fn str_choice_validator() {
    let v = str_choice(&["adaptive", "flat", "custom*"]);
    assert_eq!(v.call("flat"), Ok(()));
    assert_eq!(v.call("custom 0.2 0.0 0.5 1 1.2 1.5"), Ok(()));
    assert_eq!(
        v.call("custo"),
        Err("bad value \"custo\", allowed values are: \"adaptive\", \"flat\", \"custom*\"".into())
    );
    assert_eq!(
        v.call(""),
        Err("bad value \"\", allowed values are: \"adaptive\", \"flat\", \"custom*\"".into())
    );
    let v = str_choice(&["", "lrm"]);
    assert_eq!(
        v.call(""),
        Err("bad value \"\", allowed values are: \"\", \"lrm\"".into())
    );
    assert_eq!(v.call("lrm"), Ok(()));
}

#[test]
#[should_panic(expected = "empty choice list")]
fn str_choice_with_no_entries_panics() {
    let _ = str_choice(&[]).call("x");
}

#[test]
fn underlying_types() {
    let values = config_values();
    let find = |name: &str| values.iter().find(|v| v.name() == name).unwrap().clone();
    assert_eq!(
        find("general:border_size").underlying(),
        TypeId::of::<i64>()
    );
    assert_eq!(
        find("general:allow_tearing").underlying(),
        TypeId::of::<bool>()
    );
    assert_eq!(
        find("decoration:rounding_power").underlying(),
        TypeId::of::<f32>()
    );
    assert_eq!(find("general:layout").underlying(), TypeId::of::<String>());
    assert_eq!(
        find("group:groupbar:text_color_inactive").underlying(),
        TypeId::of::<i64>()
    );
    assert_eq!(
        find("general:gaps_in").underlying(),
        TypeId::of::<CssGapData>()
    );
    assert_eq!(
        find("general:col.active_border").underlying(),
        TypeId::of::<GradientValueData>()
    );
    assert_eq!(
        find("decoration:shadow:offset").underlying(),
        TypeId::of::<Vec2>()
    );
    assert_eq!(
        find("group:groupbar:font_weight_active").underlying(),
        TypeId::of::<*const dyn IComplexConfigValue>()
    );
}

// value(): Bool and Float return false/0 when unbound, the others their default.
#[test]
fn value_before_and_after_binding() {
    let values = get_config_values();
    let find = |name: &str| values.iter().find(|v| v.name() == name).unwrap().clone();

    let b = cast::<BoolValue>(&find("animations:enabled"));
    assert!(b.default_val());
    assert!(!b.value());
    b.commence();
    assert_eq!(b.config_value().borrow().value_name(), "animations:enabled");
    b.config_value().borrow_mut().populate(true, false);
    assert!(b.value());

    let f = cast::<FloatValue>(&find("decoration:dim_strength"));
    assert_eq!(f.default_val(), 0.5);
    assert_eq!(f.value(), 0.0);
    f.commence();
    f.config_value().borrow_mut().populate(0.25, true);
    assert_eq!(f.value(), 0.25);

    let i = cast::<IntValue>(&find("general:border_size"));
    assert_eq!(i.value(), 1);
    i.commence();
    assert_eq!(i.value(), 1);
    i.config_value().borrow_mut().populate(4, true);
    assert_eq!(i.value(), 4);

    let s = cast::<StringValue>(&find("general:layout"));
    assert_eq!(s.value(), "dwindle");
    let c = cast::<ColorValue>(&find("group:groupbar:text_color_inactive"));
    assert_eq!(c.value(), -1);
    let g = cast::<CssGapValue>(&find("general:gaps_out"));
    assert_eq!(g.value().to_string(), "20 20 20 20");
    let w = cast::<FontWeightValue>(&find("group:groupbar:font_weight_inactive"));
    assert_eq!(w.value(), FontWeightConfigValueData::from_value(400));
    let v = cast::<Vec2Value>(&find("layout:single_window_aspect_ratio"));
    assert_eq!(v.value(), Vec2::default());
    let gr = cast::<GradientValue>(&find("general:col.inactive_border"));
    assert_eq!(gr.value().to_string(), "ff444444 0deg");
}

#[test]
fn config_values_is_one_table_per_thread() {
    let a = config_values();
    let b = config_values();
    assert!(a.iter().zip(b.iter()).all(|(x, y)| x == y));
    let c = get_config_values();
    assert!(a[0] != c[0]);
}

// Floats: shortest round trip, fixed or exponent form (C exponent), fixed on a tie.
#[test]
fn float_formatting() {
    assert_eq!(format_float(1.0), "1");
    assert_eq!(format_float(0.0), "0");
    assert_eq!(format_float(-0.0), "-0");
    assert_eq!(format_float(0.0117), "0.0117");
    assert_eq!(format_float(0.0001), "1e-04");
    assert_eq!(format_float(0.001), "0.001");
    assert_eq!(format_float(100000.0), "1e+05");
    assert_eq!(format_float(1000.0), "1000");
    assert_eq!(format_float(-250.0), "-250");
    assert_eq!(format_float(0.025), "0.025");
    assert_eq!(format_float(123456.0), "123456");
    assert_eq!(format_float(1.5e10), "1.5e+10");
    assert_eq!(format_float(f32::INFINITY), "inf");
    assert_eq!(format_hex(-1), "-1");
    assert_eq!(format_hex(0x14EEF5FF), "14eef5ff");
}

// The JSON dump: one object per option, "current" from value() (unbound here).
#[test]
fn json_dump_format() {
    let json = get_as_json();
    assert!(json.starts_with("[\n\n    {\n        \"name\": \"general:border_size\""));
    assert!(json.ends_with("\n    }\n]"));
    assert_eq!(json.matches("\n    {\n        \"name\": ").count(), 404);

    let expect = [
        "\n    {\n        \"name\": \"general:border_size\",\n        \"description\": \"size of the border around windows\",\n        \"default\": 1,\n        \"current\": 1,\n        \"min\": 0,\n        \"max\": 20,\n        \"map\": null\n    },",
        "\n    {\n        \"name\": \"general:gaps_in\",\n        \"description\": \"gaps between windows\",\n        \"default\": \"5 5 5 5\",\n        \"current\": \"5 5 5 5\",\n        \"min\": null,\n        \"max\": null\n    },",
        "\n    {\n        \"name\": \"general:col.inactive_border\",\n        \"description\": \"border color for inactive windows\",\n        \"default\": \"ff444444 0deg\",\n        \"current\": \"ff444444 0deg\"\n    },",
        "\n    {\n        \"name\": \"general:layout\",\n        \"description\": \"which layout to use. [dwindle/master/scrolling/monocle]\",\n        \"default\": \"dwindle\",\n        \"current\": \"dwindle\"\n    },",
        "\n    {\n        \"name\": \"general:allow_tearing\",\n        \"description\": \"master switch for allowing tearing to occur.\",\n        \"default\": false,\n        \"current\": false\n    },",
        "\n    {\n        \"name\": \"general:resize_corner\",\n        \"description\": \"force floating windows to use a specific corner when being resized (1-4 going clockwise from top left, 0 to disable)\",\n        \"default\": 0,\n        \"current\": 0,\n        \"min\": 0,\n        \"max\": 4,\n        \"map\": [{ \"disable\": 0 },{ \"top_left\": 1 },{ \"top_right\": 2 },{ \"bottom_right\": 3 },{ \"bottom_left\": 4 }]\n    },",
        "\n    {\n        \"name\": \"decoration:rounding_power\",\n        \"description\": \"rounding power of corners (2 is a circle)\",\n        \"default\": 2,\n        \"current\": 0,\n        \"min\": 1,\n        \"max\": 10\n    },",
        "\n    {\n        \"name\": \"decoration:shadow:offset\",\n        \"description\": \"shadow's rendering offset.\",\n        \"default\": [0, 0],\n        \"current\": [0, 0]\n    },",
        "\n    {\n        \"name\": \"decoration:blur:acrylic:tint\",\n        \"description\": \"acrylic tint color. Alpha controls optical absorption.\",\n        \"default\": \"14eef5ff\",\n        \"current\": \"14eef5ff\"\n    },",
        "\n    {\n        \"name\": \"decoration:wobble:stiffness\",\n        \"description\": \"spring stiffness for wobble deformation\",\n        \"default\": 200,\n        \"current\": 0,\n        \"min\": 1e-04,\n        \"max\": 1000\n    },",
        "\n    {\n        \"name\": \"group:groupbar:font_weight_active\",\n        \"description\": \"weight of the font used to display active groupbar titles\",\n        \"default\": \"400\",\n        \"current\": \"400\"\n    },",
        "\n    {\n        \"name\": \"group:groupbar:text_color_inactive\",\n        \"description\": \"color for inactive windows' titles in the groupbar\",\n        \"default\": \"-1\",\n        \"current\": \"-1\"\n    },",
        "\n    {\n        \"name\": \"input:tablettool:eraser_button_override\",\n        \"description\": \"Set a button to be button event when eraser_button_mode is set to 1. Has to be an int, cannot be a string. Must be a valid button (e.g. BTN_STYLUS) excluding fake buttons (e.g. BTN_TOOL_*) and keys (KEY_*). Check wev if you have any doubts regarding the ID. 0 means default.\",\n        \"default\": 0,\n        \"current\": 0,\n        \"min\": 0,\n        \"max\": null,\n        \"map\": null\n    },",
        "\n    {\n        \"name\": \"binds:drag_threshold\",\n        \"description\": \"Movement threshold in pixels for window dragging and c/g bind flags. 0 to disable.\",\n        \"default\": 0,\n        \"current\": 0,\n        \"min\": 0,\n        \"max\": 2147483647,\n        \"map\": null\n    },",
    ];
    for e in expect {
        assert!(json.contains(e), "missing from the dump: {e}");
    }
    // The last object loses its trailing comma.
    assert!(json.ends_with("\"description\": \"Do not report dmabuf formats which cannot be imported into KMS\",\n        \"default\": false,\n        \"current\": false\n    }\n]"));
}

#[test]
fn json_dump_of_empty_list_and_empty_map() {
    // The newline of "[\n" is dropped when there is nothing to dump.
    assert_eq!(get_as_json_of(&[]), "[\n]");
    // The "[" of an empty map is dropped.
    let v = upcast_value(make_config_value::<IntValue>(
        "t:x",
        "d",
        0,
        IntValueOptions {
            map: Some(Vec::new()),
            ..Default::default()
        },
    ));
    assert!(get_as_json_of(&[v]).contains("\"map\": ]"));
}

/// HyperWM: the default tone mapping (docs/PICTURE.md section 11) takes the
/// window rule `tonemap`'s values (0 off, 1 on, 2 clamp, 3 limited) and 4
/// bt2390, its default.
#[test]
fn the_default_tone_mapping_is_bt2390() {
    let v = config_values()
        .into_iter()
        .find(|v| v.name() == "render:cm_tonemap")
        .expect("render:cm_tonemap");
    let i = cast::<IntValue>(&v);
    let i = i.try_deref().expect("an int option");
    assert_eq!((i.default_val(), i.min, i.max), (4, Some(0), Some(4)));
}
