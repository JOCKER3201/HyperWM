// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::config::shared::parser_utils::parser_utils::{parse_color, parse_int};

#[test]
fn parser_utils_parse_int_decimal() {
    assert_eq!(parse_int("42").unwrap(), 42);
    assert_eq!(parse_int("0").unwrap(), 0);
    assert_eq!(parse_int("-1").unwrap(), -1);
}

#[test]
fn parser_utils_parse_int_hex() {
    assert_eq!(parse_int("0xFF").unwrap(), 255);
    assert_eq!(parse_int("0x00").unwrap(), 0);
    assert_eq!(parse_int("0x10").unwrap(), 16);
}

#[test]
fn parser_utils_parse_int_boolean_strings() {
    // "true", "yes", "on" -> 1; "false", "no", "off" -> 0
    assert_eq!(parse_int("true").unwrap(), 1);
    assert_eq!(parse_int("yes").unwrap(), 1);
    assert_eq!(parse_int("on").unwrap(), 1);
    assert_eq!(parse_int("false").unwrap(), 0);
    assert_eq!(parse_int("no").unwrap(), 0);
    assert_eq!(parse_int("off").unwrap(), 0);
}

#[test]
fn parser_utils_parse_int_invalid() {
    assert!(parse_int("").is_err());
    assert!(parse_int("abc").is_err());
    assert!(parse_int("rgba(20,20,20,5)").is_err());
    assert!(parse_int("#fff").is_err());
}

#[test]
fn parser_utils_parse_color() {
    assert_eq!(parse_color("0xDEADBEEF").unwrap_or(0), 0xDEADBEEF);
    assert_eq!(
        parse_color("rgba(20, 21, 22, 0.5)").unwrap_or(0),
        0x7F141516
    );
    assert_eq!(parse_color("rgb(20, 21, 22)").unwrap_or(0), 0xFF141516);
    assert_eq!(parse_color("rgb(141516)").unwrap_or(0), 0xFF141516);
    assert_eq!(parse_color("rgba(1415167f)").unwrap_or(0), 0x7F141516);
    assert_eq!(parse_color("4279506198").unwrap_or(0), 0xFF141516);
    assert_eq!(parse_color("1").unwrap_or(0), 0x1);
    assert_eq!(parse_color("#fed").unwrap_or(0), 0xFFFFEEDD);
    assert_eq!(parse_color("#FED").unwrap_or(0), 0xFFFFEEDD);
    assert_eq!(parse_color("#deffad").unwrap_or(0), 0xFFDEFFAD);
    assert_eq!(parse_color("#DEFFaD").unwrap_or(0), 0xFFDEFFAD);
    assert_eq!(parse_color("#DEFFaDAA").unwrap_or(0), 0xAADEFFAD);
    assert_eq!(parse_color("#DEFFaDaa").unwrap_or(0), 0xAADEFFAD);
}

#[test]
fn parser_utils_parse_color_bad() {
    assert!(parse_color("mak").is_err());
    assert!(parse_color("true").is_err());
    assert!(parse_color("on").is_err());
    assert!(parse_color("fucker").is_err());
    assert!(parse_color("I sniff glue").is_err());
    assert!(parse_color("0DEADBEEF").is_err());
    assert!(parse_color("6270000000").is_err());
    assert!(parse_color("rgba(20, 21, 22)").is_err());
    assert!(parse_color("rgb(20, 21, 22, 0.2)").is_err());
    assert!(parse_color("#afed").is_err());
    assert!(parse_color("#FE").is_err());
    assert!(parse_color("#defd").is_err());
    assert!(parse_color("#DEFFD").is_err());
    assert!(parse_color("#DEFFaDAAe").is_err());
    assert!(parse_color("#DEFFaDa").is_err());
}
