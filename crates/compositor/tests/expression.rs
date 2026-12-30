// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::math::expression::{Expression, parse_expression_vec2};

fn near(a: f64, b: f64, e: f64) -> bool {
    (a - b).abs() <= e
}

#[test]
fn helpers_expression_basic_arithmetic() {
    let mut expr = Expression::new();
    assert_eq!(expr.compute("2 + 3").unwrap(), 5.0);
    assert_eq!(expr.compute("10 - 4").unwrap(), 6.0);
    assert_eq!(expr.compute("3 * 7").unwrap(), 21.0);
    assert_eq!(expr.compute("10 / 4").unwrap(), 2.5);
}

#[test]
fn helpers_expression_order_of_operations() {
    let mut expr = Expression::new();
    assert_eq!(expr.compute("2 + 3 * 4").unwrap(), 14.0);
    assert_eq!(expr.compute("(2 + 3) * 4").unwrap(), 20.0);
    assert_eq!(expr.compute("10 - 2 * 3").unwrap(), 4.0);
    assert_eq!(expr.compute("(10 - 2) * 3").unwrap(), 24.0);
}

#[test]
fn helpers_expression_negative_numbers() {
    let mut expr = Expression::new();
    assert_eq!(expr.compute("-5 + 3").unwrap(), -2.0);
    assert_eq!(expr.compute("-5 * -3").unwrap(), 15.0);
    assert_eq!(expr.compute("0 - 10").unwrap(), -10.0);
}

#[test]
fn helpers_expression_floating_point() {
    let mut expr = Expression::new();
    assert_eq!(expr.compute("1.5 + 2.5").unwrap(), 4.0);
    assert_eq!(expr.compute("0.1 * 10").unwrap(), 1.0);
    assert!(near(expr.compute("1 / 3").unwrap(), 0.3333, 0.001));
}

#[test]
fn helpers_expression_with_variables() {
    let mut expr = Expression::new();
    expr.add_variable("x", 10.0);
    assert_eq!(expr.compute("x * 2").unwrap(), 20.0);
    assert_eq!(expr.compute("x + 5").unwrap(), 15.0);
    assert_eq!(expr.compute("x * x").unwrap(), 100.0);
}

#[test]
fn helpers_expression_multiple_variables() {
    let mut expr = Expression::new();
    expr.add_variable("w", 1920.0);
    expr.add_variable("h", 1080.0);
    assert_eq!(expr.compute("w / 2").unwrap(), 960.0);
    assert_eq!(expr.compute("w + h").unwrap(), 3000.0);
    assert_eq!(expr.compute("w * h").unwrap(), 1920.0 * 1080.0);
}

#[test]
fn helpers_expression_invalid_input() {
    let mut expr = Expression::new();
    assert_eq!(expr.compute(""), None);
    assert_eq!(expr.compute("2 +"), None);
    assert_eq!(expr.compute("abc"), None);
    assert_eq!(expr.compute("* 5"), None);
}

#[test]
fn helpers_expression_zero() {
    let mut expr = Expression::new();
    assert_eq!(expr.compute("0").unwrap(), 0.0);
    assert_eq!(expr.compute("0 * 999").unwrap(), 0.0);
    assert_eq!(expr.compute("5 - 5").unwrap(), 0.0);
}

#[test]
fn helpers_expression_vec2_parses_legacy_string() {
    let parsed = parse_expression_vec2("monitor_w*0.5 monitor_h*0.25");
    let parsed = parsed.unwrap_or_else(|e| panic!("{e}"));

    assert_eq!(parsed.x, "monitor_w*0.5");
    assert_eq!(parsed.y, "monitor_h*0.25");
    assert_eq!(parsed.to_string(), "monitor_w*0.5 monitor_h*0.25");

    assert!(parse_expression_vec2("monitor_w*0.5").is_err());
}
