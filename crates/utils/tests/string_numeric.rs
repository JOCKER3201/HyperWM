// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::string::{NumericParseResult, str_to_number};

#[test]
fn numeric_int_success() {
    assert_eq!(str_to_number::<i32>("42"), Ok(42));
    assert_eq!(str_to_number::<i32>("-7"), Ok(-7));
    assert_eq!(str_to_number::<i32>("0"), Ok(0));
}

#[test]
fn numeric_int_bounds() {
    let max_str = i32::MAX.to_string();
    assert_eq!(str_to_number::<i32>(&max_str), Ok(i32::MAX));

    let min_str = i32::MIN.to_string();
    assert_eq!(str_to_number::<i32>(&min_str), Ok(i32::MIN));
}

#[test]
fn numeric_out_of_range() {
    assert_eq!(
        str_to_number::<i8>("999"),
        Err(NumericParseResult::OutOfRange)
    );

    // from_chars rejects '-' for unsigned types as invalid argument, not out-of-range
    assert_eq!(str_to_number::<u8>("-1"), Err(NumericParseResult::Bad));
}

#[test]
fn numeric_garbage() {
    assert_eq!(
        str_to_number::<i32>("12abc"),
        Err(NumericParseResult::Garbage)
    );

    assert_eq!(
        str_to_number::<f64>("1.0xyz"),
        Err(NumericParseResult::Garbage)
    );
}

#[test]
fn numeric_bad() {
    assert_eq!(str_to_number::<i32>(""), Err(NumericParseResult::Bad));

    assert_eq!(str_to_number::<i32>("abc"), Err(NumericParseResult::Bad));

    assert_eq!(str_to_number::<i32>("--1"), Err(NumericParseResult::Bad));
}

// The literal 3.14 trips `clippy::approx_constant`.
#[test]
#[allow(clippy::approx_constant)]
fn numeric_float_success() {
    assert_eq!(str_to_number::<f64>("3.14"), Ok(3.14));

    assert_eq!(str_to_number::<f32>("-0.5"), Ok(-0.5_f32));

    assert_eq!(str_to_number::<f64>("100"), Ok(100.0));
}

#[test]
fn numeric_unsigned_types() {
    assert_eq!(str_to_number::<u64>("18446744073709551615"), Ok(u64::MAX));

    assert_eq!(str_to_number::<u32>("0"), Ok(0));
}

#[test]
fn numeric_hex_success() {
    assert_eq!(str_to_number::<i32>("0xAF23"), Ok(0xAF23));

    assert_eq!(str_to_number::<u32>("0xFF"), Ok(0xFF));

    assert_eq!(str_to_number::<u64>("0xDEADBEEF"), Ok(0xDEADBEEF));

    // uppercase X prefix
    assert_eq!(str_to_number::<i32>("0XFF"), Ok(0xFF));

    // lowercase hex digits
    assert_eq!(str_to_number::<u32>("0xdeadbeef"), Ok(0xDEADBEEF));

    // zero value
    assert_eq!(str_to_number::<i32>("0x0"), Ok(0));
}

#[test]
fn numeric_hex_errors() {
    // incomplete prefix (just "0x")
    assert_eq!(str_to_number::<i32>("0x"), Err(NumericParseResult::Bad));

    // garbage after valid hex digits
    assert_eq!(
        str_to_number::<i32>("0xFF_ZZ"),
        Err(NumericParseResult::Garbage)
    );

    // out of range for type
    assert_eq!(
        str_to_number::<u8>("0xFFF"),
        Err(NumericParseResult::OutOfRange)
    );

    // floats do not accept hex prefix
    assert_eq!(
        str_to_number::<f64>("0xFF"),
        Err(NumericParseResult::Garbage)
    );
}

// HyperWM additions: the from_chars floating point grammar.
#[test]
fn numeric_float_grammar() {
    assert_eq!(str_to_number::<f64>("+1.5"), Err(NumericParseResult::Bad));
    assert_eq!(str_to_number::<f64>(".5"), Ok(0.5));
    assert_eq!(str_to_number::<f64>("5."), Ok(5.0));
    assert_eq!(str_to_number::<f64>("1e3"), Ok(1000.0));
    assert_eq!(str_to_number::<f64>("1e"), Err(NumericParseResult::Garbage));
    assert_eq!(
        str_to_number::<f64>("1e999"),
        Err(NumericParseResult::OutOfRange)
    );
    assert_eq!(str_to_number::<f64>("-inf"), Ok(f64::NEG_INFINITY));
    assert!(str_to_number::<f64>("NaN").unwrap().is_nan());
    assert_eq!(str_to_number::<f64>("."), Err(NumericParseResult::Bad));
    assert_eq!(str_to_number::<f32>("0"), Ok(0.0));
}
