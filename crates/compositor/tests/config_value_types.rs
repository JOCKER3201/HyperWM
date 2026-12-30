// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the config value types: the values are GVariant values (the
// typed representation of an option's value): booleans, integers, doubles, strings, arrays/tuples
// and dictionaries. Converting a value to its stored form is `to_variant`
// (called `push` in the test names).

use std::f32::consts::PI;
use std::rc::Rc;

use hypertk_gvariant::{Variant, VariantType};
use hyperwm_compositor::config::typed_values::*;
use hyperwm_compositor::config::values::config_values::{Validator, ValidatorInfo};
use hyperwm_config::config_value::ConfigSlot;
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::macros::STRVAL_EMPTY;
use hyperwm_config::shared::types::Vec2;
use hyperwm_utils::memory::Object;

fn vec2_table(x: f64, y: f64) -> Variant {
    Variant::Array(
        VariantType::new("d").unwrap(),
        vec![Variant::Double(x), Variant::Double(y)],
    )
}

fn expression_vec2_table(x: &str, y: &str) -> Variant {
    Variant::string_array(&[x, y])
}

fn dict(entries: &[(&str, Variant)]) -> Variant {
    Variant::Array(
        VariantType::new("{sv}").unwrap(),
        entries
            .iter()
            .map(|(k, v)| {
                Variant::DictEntry(
                    Box::new(Variant::String((*k).into())),
                    Box::new(Variant::Variant(Box::new(v.clone()))),
                )
            })
            .collect(),
    )
}

fn float_eq(a: f32, b: f32) -> bool {
    (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs()).max(1.0)
}

#[test]
fn config_value_types_bool_parse_and_reset() {
    let value = ConfigBool::new(false);
    let set_by_user = value.slot();
    assert!(!value.parsed());
    assert!(!value.set_by_user());
    assert!(!set_by_user.set_by_user());

    let err = value.parse(&Variant::Boolean(true));

    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert!(value.parsed());
    assert!(value.set_by_user());
    assert!(Rc::ptr_eq(&value.slot(), &set_by_user));
    assert!(set_by_user.set_by_user());

    IConfigValue::reset(&value);
    assert!(!value.parsed());
    assert!(value.set_by_user());
    assert!(set_by_user.set_by_user());

    value.reset_set_by_user();
    assert!(!value.set_by_user());
    assert!(Rc::ptr_eq(&value.slot(), &set_by_user));
    assert!(!set_by_user.set_by_user());
}

#[test]
fn config_value_types_bool_bad_type() {
    let value = ConfigBool::new(false);

    let err = value.parse(&Variant::Int64(2));

    assert_eq!(err.error_code, ParseErrorCode::BadType);
    assert!(err.message.contains("requires a bool"));
}

#[test]
fn config_value_types_int_boolean_cast_and_range_and_map() {
    let ranged = ConfigInt::ranged(0, 0, 10);

    let err = ranged.parse(&Variant::Boolean(true));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(ranged.parsed(), 1);

    let err = ranged.parse(&Variant::Int64(11));
    assert_eq!(err.error_code, ParseErrorCode::OutOfRange);

    let mapped = ConfigInt::new(
        0,
        None,
        None,
        Some(vec![("auto".into(), -1), ("on".into(), 1)]),
    );

    let err = mapped.parse(&Variant::String("auto".into()));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(mapped.parsed(), -1);

    let err = mapped.parse(&Variant::String("missing".into()));
    assert_eq!(err.error_code, ParseErrorCode::BadValue);
    assert!(err.message.contains("unknown string value"));
}

#[test]
fn config_value_types_float_parse_and_range() {
    let value = ConfigFloat::ranged(0.0, -1.0, 1.0);

    let err = value.parse(&Variant::Double(0.5));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert!(float_eq(value.parsed(), 0.5));

    let err = value.parse(&Variant::Int64(2));
    assert_eq!(err.error_code, ParseErrorCode::OutOfRange);
}

#[test]
fn config_value_types_string_validator_and_empty_push() {
    let validated = ConfigString::new(
        "default",
        Some(Validator::new(ValidatorInfo::Custom, |s: &str| {
            if s.starts_with("ok:") {
                return Ok(());
            }
            Err("must start with ok:".into())
        })),
    );

    let err = validated.parse(&Variant::String("ok:value".into()));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(validated.parsed(), "ok:value");

    let err = validated.parse(&Variant::String("bad".into()));
    assert_eq!(err.error_code, ParseErrorCode::BadValue);
    assert!(err.message.contains("must start with ok:"));

    let empty_default = ConfigString::with_default(STRVAL_EMPTY);
    assert_eq!(empty_default.to_variant(), Variant::String(String::new()));
}

#[test]
fn config_value_types_color_parse_and_push() {
    let value = ConfigColor::new(0);

    let err = value.parse(&Variant::String("0xFF00FF00".into()));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed(), 0xFF00FF00);

    assert_eq!(value.to_string(), "0xFF00FF00");
    // the schema stores colors as integers
    assert_eq!(value.to_variant(), Variant::Int64(0xFF00FF00));

    let err = value.parse(&Variant::String("@@@notacolor@@@".into()));
    assert_eq!(err.error_code, ParseErrorCode::BadValue);

    // the schema's integer form reads as the color it names
    let err = value.parse(&Variant::Int64(0x7F141516));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed(), 0x7F141516);
}

#[test]
fn config_value_types_vec2_parse_validate_and_push() {
    let value = ConfigVec2::new(
        Vec2 { x: 0.0, y: 0.0 },
        Some(Validator::new(ValidatorInfo::Custom, |v: &Vec2| {
            if v.x < 0.0 || v.y < 0.0 {
                return Err("must be non-negative".into());
            }
            Ok(())
        })),
    );

    let err = value.parse(&vec2_table(10.0, 20.0));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert!(float_eq(value.parsed().x, 10.0));
    assert!(float_eq(value.parsed().y, 20.0));

    assert_eq!(
        value.to_variant(),
        Variant::Tuple(vec![Variant::Double(10.0), Variant::Double(20.0)])
    );

    let err = value.parse(&vec2_table(-1.0, 0.0));
    assert_eq!(err.error_code, ParseErrorCode::BadValue);
    assert!(err.message.contains("must be non-negative"));

    let three = Variant::Array(
        VariantType::new("d").unwrap(),
        vec![
            Variant::Double(1.0),
            Variant::Double(2.0),
            Variant::Double(3.0),
        ],
    );
    let err = value.parse(&three);
    assert_eq!(err.error_code, ParseErrorCode::BadValue);

    // the schema's (dd) tuple and the string form
    assert!(
        value
            .parse(&Variant::Tuple(vec![
                Variant::Double(3.0),
                Variant::Double(4.0)
            ]))
            .is_ok()
    );
    assert!(float_eq(value.parsed().y, 4.0));
    assert!(value.parse(&Variant::String("5, 6".into())).is_ok());
    assert!(float_eq(value.parsed().x, 5.0));
    assert_eq!(
        value.parse(&Variant::String("5 6 7".into())).error_code,
        ParseErrorCode::BadValue
    );
}

#[test]
fn config_value_types_expression_vec2_accepts_string_number_and_table_forms() {
    let value = ConfigExpressionVec2::default();

    let err = value.parse(&Variant::String("monitor_w*0.5 monitor_h*0.25".into()));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().x, "monitor_w*0.5");
    assert_eq!(value.parsed().y, "monitor_h*0.25");

    let err = value.parse(&vec2_table(150.0, 200.0));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().x, "150");
    assert_eq!(value.parsed().y, "200");

    let err = value.parse(&expression_vec2_table(
        "monitor_h * 0.5",
        "monitor_h * 0.25",
    ));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().x, "monitor_h * 0.5");
    assert_eq!(value.parsed().y, "monitor_h * 0.25");

    assert_eq!(
        value.to_variant(),
        Variant::Tuple(vec![
            Variant::String("monitor_h * 0.5".into()),
            Variant::String("monitor_h * 0.25".into())
        ])
    );

    let one = Variant::Array(VariantType::new("d").unwrap(), vec![Variant::Double(1.0)]);
    let err = value.parse(&one);
    assert_eq!(err.error_code, ParseErrorCode::BadValue);
}

#[test]
fn config_value_types_css_gap_parse_forms_and_range() {
    let value = ConfigCssGap::new(1, Some(0), Some(10));

    let err = value.parse(&Variant::Int64(7));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().top, 7);
    assert_eq!(value.parsed().right, 7);
    assert_eq!(value.parsed().bottom, 7);
    assert_eq!(value.parsed().left, 7);

    let err = value.parse(&dict(&[
        ("top", Variant::Int64(3)),
        ("left", Variant::Int64(4)),
    ]));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().top, 3);
    assert_eq!(value.parsed().right, 0);
    assert_eq!(value.parsed().bottom, 0);
    assert_eq!(value.parsed().left, 4);

    let err = value.parse(&dict(&[("top", Variant::Int64(100))]));
    assert_eq!(err.error_code, ParseErrorCode::OutOfRange);

    let err = value.parse(&dict(&[("top", Variant::String("bad".into()))]));
    assert_eq!(err.error_code, ParseErrorCode::BadType);

    // the schema's (top, right, bottom, left) tuple
    let err = value.parse(&Variant::Tuple(vec![
        Variant::Int64(1),
        Variant::Int64(2),
        Variant::Int64(3),
        Variant::Int64(4),
    ]));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!((value.parsed().top, value.parsed().left), (1, 4));
}

#[test]
fn config_value_types_font_weight_parse() {
    let value = ConfigFontWeight::new(400);

    let err = value.parse(&Variant::String("bold".into()));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().value, 700);

    let err = value.parse(&Variant::Int64(-1));
    assert_eq!(err.error_code, ParseErrorCode::OutOfRange);

    let err = value.parse(&Variant::String("definitely-not-a-weight".into()));
    assert_eq!(err.error_code, ParseErrorCode::BadValue);
}

#[test]
fn config_value_types_gradient_parse_and_push() {
    let value = ConfigGradient::new(ColorRgba::from_hex(0xFF000000));

    let err = value.parse(&Variant::String("0xFF112233".into()));
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().colors.len(), 1);

    let table = dict(&[
        (
            "colors",
            Variant::string_array(&["0xFF0000FF", "0xFFFF0000"]),
        ),
        ("angle", Variant::Double(90.0)),
    ]);

    let err = value.parse(&table);
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().colors.len(), 2);
    assert!((value.parsed().angle - PI / 2.0).abs() <= 0.0001);

    let pushed = value.to_variant();
    let Variant::Tuple(items) = &pushed else {
        panic!("gradient pushes (axd)");
    };
    assert_eq!(gradient_colors_as_strings(&value.parsed())[0], "0xFF0000FF");
    assert_eq!(
        items[0],
        Variant::Array(
            VariantType::new("x").unwrap(),
            vec![Variant::Int64(0xFF0000FF), Variant::Int64(0xFFFF0000)]
        )
    );
    assert!((items[1].as_f64().unwrap() - 90.0).abs() <= 0.001);

    let err = value.parse(&Variant::Array(VariantType::new("{sv}").unwrap(), vec![]));
    assert_eq!(err.error_code, ParseErrorCode::BadValue);

    // the schema's (axd) form round-trips
    let err = value.parse(&pushed);
    assert_eq!(err.error_code, ParseErrorCode::Ok);
    assert_eq!(value.parsed().colors.len(), 2);
}

#[test]
fn value_slots_are_shared_storage() {
    let value = ConfigInt::with_default(3);
    let slot: Rc<ConfigSlot> = value.slot();
    assert!(value.parse(&Variant::Int32(9)).is_ok());
    assert_eq!(
        slot.data(),
        hyperwm_config::config_value::ConfigData::Int(9)
    );
    assert!(slot.set_by_user());
    fn is_object<T: Object>(_: &T) {}
    is_object(&value);
}
