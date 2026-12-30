// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the conversion of the option table's values into the configuration manager's
// typed values (crate::config::typed_values); the values are parsed from GVariant
// values.

use std::any::TypeId;

use hypertk_gvariant::{Variant, VariantType};
use hyperwm_compositor::config::supplementary::prop_refresher::prop_refresher::{
    REFRESH_LAYOUTS, REFRESH_WINDOW_STATES,
};
use hyperwm_compositor::config::typed_values::*;
use hyperwm_compositor::config::values::config_values::*;
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::shared::types::Vec2;
use hyperwm_config::values::types::i_value::ValueBase;
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::upcast;

fn sp<T: IValue + Object + 'static>(v: T) -> Sp<dyn IValue> {
    upcast!(make_shared(v), dyn IValue)
}

struct UnsupportedValue {
    base: ValueBase,
}

impl IValue for UnsupportedValue {
    fn value_base(&self) -> &ValueBase {
        &self.base
    }

    fn underlying(&self) -> TypeId {
        TypeId::of::<()>()
    }

    fn commence(&self) {}
}

impl Object for UnsupportedValue {}
hyperwm_utils::impl_castable!(UnsupportedValue: dyn IValue);

#[test]
fn config_value_conversion_from_generic_value_maps_supported_types() {
    let out = from_generic_value(&sp(IntValue::new("a", "", 1, Default::default())));
    assert!(out.valid());
    assert!(downcast_value::<ConfigInt>(&*out).is_some());

    let out = from_generic_value(&sp(FloatValue::new("a", "", 1.0, Default::default())));
    assert!(downcast_value::<ConfigFloat>(&*out).is_some());

    let out = from_generic_value(&sp(BoolValue::new("a", "", true, Default::default())));
    assert!(downcast_value::<ConfigBool>(&*out).is_some());

    let out = from_generic_value(&sp(StringValue::new("a", "", "x", Default::default())));
    assert!(downcast_value::<ConfigString>(&*out).is_some());

    let out = from_generic_value(&sp(ColorValue::new(
        "a",
        "",
        0xFF000000,
        Default::default(),
    )));
    assert!(downcast_value::<ConfigColor>(&*out).is_some());

    let out = from_generic_value(&sp(Vec2Value::new(
        "a",
        "",
        Vec2 { x: 1.0, y: 2.0 },
        Default::default(),
    )));
    assert!(downcast_value::<ConfigVec2>(&*out).is_some());

    let out = from_generic_value(&sp(CssGapValue::new("a", "", 5, Default::default())));
    assert!(downcast_value::<ConfigCssGap>(&*out).is_some());

    let out = from_generic_value(&sp(FontWeightValue::new("a", "", 500, Default::default())));
    assert!(downcast_value::<ConfigFontWeight>(&*out).is_some());

    let out = from_generic_value(&sp(GradientValue::new(
        "a",
        "",
        ColorRgba::from_hex(0xFF112233),
        Default::default(),
    )));
    assert!(downcast_value::<ConfigGradient>(&*out).is_some());
}

#[test]
fn config_value_conversion_from_generic_value_returns_null_for_unsupported_type() {
    let out = from_generic_value(&sp(UnsupportedValue {
        base: ValueBase::new(0, None, "unsupported", "unsupported"),
    }));
    assert!(!out.valid());
}

#[test]
fn config_value_conversion_from_generic_value_copies_refresh_bits() {
    let refresh = REFRESH_LAYOUTS | REFRESH_WINDOW_STATES;

    let out = from_generic_value(&sp(IntValue::new(
        "a",
        "",
        1,
        IntValueOptions {
            refresh,
            ..Default::default()
        },
    )));
    assert!(out.valid());
    assert_eq!(out.refresh_bits(), refresh);
}

#[test]
fn config_values_value_options_copy_deprecation_notice() {
    const NOTICE: &str = "use another option";

    let check_notice = |value: Sp<dyn IValue>| {
        assert_eq!(value.deprecation_notice(), Some(NOTICE));
        // and the stored value carries it on
        assert_eq!(
            from_generic_value(&value).deprecation_notice(),
            Some(NOTICE)
        );
    };

    check_notice(sp(BoolValue::new(
        "a",
        "",
        false,
        BoolValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(ColorValue::new(
        "a",
        "",
        0,
        ColorValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(CssGapValue::new(
        "a",
        "",
        0,
        CssGapValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(FloatValue::new(
        "a",
        "",
        0.0,
        FloatValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(FontWeightValue::new(
        "a",
        "",
        400,
        FontWeightValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(GradientValue::new(
        "a",
        "",
        ColorRgba::from_hex(0),
        GradientValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(IntValue::new(
        "a",
        "",
        0,
        IntValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(StringValue::new(
        "a",
        "",
        "",
        StringValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));
    check_notice(sp(Vec2Value::new(
        "a",
        "",
        Vec2::default(),
        Vec2ValueOptions {
            deprecation_notice: Some(NOTICE),
            ..Default::default()
        },
    )));

    let default_value = sp(BoolValue::new("a", "", false, Default::default()));
    assert!(default_value.deprecation_notice().is_none());
}

#[test]
fn config_value_conversion_from_generic_value_copies_validation_metadata() {
    {
        let out = from_generic_value(&sp(IntValue::new(
            "a",
            "",
            1,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(vec![("mapped".into(), 2)]),
                ..Default::default()
            },
        )));
        let value = downcast_value::<ConfigInt>(&*out).expect("int");

        assert_eq!(
            value.parse(&Variant::String("mapped".into())).error_code,
            ParseErrorCode::Ok
        );
        assert_eq!(
            value.parse(&Variant::Int64(3)).error_code,
            ParseErrorCode::OutOfRange
        );
    }

    {
        let out = from_generic_value(&sp(FloatValue::new(
            "a",
            "",
            0.0,
            FloatValueOptions {
                min: Some(-1.0),
                max: Some(1.0),
                ..Default::default()
            },
        )));
        let value = downcast_value::<ConfigFloat>(&*out).expect("float");

        assert_eq!(
            value.parse(&Variant::Double(-2.0)).error_code,
            ParseErrorCode::OutOfRange
        );
    }

    {
        let out = from_generic_value(&sp(StringValue::new(
            "a",
            "",
            "valid",
            StringValueOptions {
                validator: Some(Validator::new(ValidatorInfo::Custom, |value: &str| {
                    if value == "valid" {
                        return Ok(());
                    }
                    Err("invalid value".into())
                })),
                ..Default::default()
            },
        )));
        let value = downcast_value::<ConfigString>(&*out).expect("string");

        assert_eq!(
            value.parse(&Variant::String("invalid".into())).error_code,
            ParseErrorCode::BadValue
        );
    }

    {
        let out = from_generic_value(&sp(Vec2Value::new(
            "a",
            "",
            Vec2::default(),
            Vec2ValueOptions {
                validator: Some(Validator::new(ValidatorInfo::Custom, |value: &Vec2| {
                    if value.x >= 0.0 && value.y >= 0.0 {
                        return Ok(());
                    }
                    Err("negative component".into())
                })),
                ..Default::default()
            },
        )));
        let value = downcast_value::<ConfigVec2>(&*out).expect("vec2");

        let table = Variant::Array(
            VariantType::new("d").unwrap(),
            vec![Variant::Double(-1.0), Variant::Double(0.0)],
        );
        assert_eq!(value.parse(&table).error_code, ParseErrorCode::BadValue);
    }

    {
        let out = from_generic_value(&sp(CssGapValue::new(
            "a",
            "",
            1,
            CssGapValueOptions {
                min: Some(0),
                max: Some(2),
                ..Default::default()
            },
        )));
        let value = downcast_value::<ConfigCssGap>(&*out).expect("css gap");

        assert_eq!(
            value.parse(&Variant::Int64(3)).error_code,
            ParseErrorCode::OutOfRange
        );
    }
}

#[test]
fn config_value_conversion_typed_accessors_read_stored_values() {
    let bool_false = ConfigBool::new(false);
    let bool_true = ConfigBool::new(true);
    let int_value = ConfigInt::with_default(2);
    let float_value = ConfigFloat::with_default(1.25);
    let vec_value = ConfigVec2::new(Vec2 { x: 3.0, y: 4.0 }, None);
    let string_value = ConfigString::with_default("value");

    assert_eq!(bool_false.as_int(), 0);
    assert_eq!(bool_true.as_int(), 1);
    assert_eq!(int_value.as_int(), 2);
    assert_eq!(float_value.as_float(), 1.25);

    let vec = vec_value.as_vec2();
    assert_eq!(vec.x, 3.0);
    assert_eq!(vec.y, 4.0);
    assert_eq!(string_value.as_string(), "value");
}
