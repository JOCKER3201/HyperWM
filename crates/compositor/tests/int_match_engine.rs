// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::desktop::rule::match_engine::int_match_engine::IntMatchEngine;
use hyperwm_compositor::desktop::rule::match_engine::match_engine::IMatchEngine;

#[test]
fn int_match_engine_positive_integer() {
    let engine = IntMatchEngine::new("42");
    assert!(engine.match_int(42));
    assert!(!engine.match_int(41));
    assert!(!engine.match_int(0));
}

#[test]
fn int_match_engine_zero() {
    let engine = IntMatchEngine::new("0");
    assert!(engine.match_int(0));
    assert!(!engine.match_int(1));
}

#[test]
fn int_match_engine_negative_integer() {
    let engine = IntMatchEngine::new("-5");
    assert!(engine.match_int(-5));
    assert!(!engine.match_int(5));
}

#[test]
fn int_match_engine_invalid_string_defaults_to_zero() {
    let engine = IntMatchEngine::new("abc");
    assert!(engine.match_int(0));
    assert!(!engine.match_int(1));
}

#[test]
fn int_match_engine_empty_string_defaults_to_zero() {
    let engine = IntMatchEngine::new("");
    assert!(engine.match_int(0));
    assert!(!engine.match_int(1));
}

#[test]
fn int_match_engine_leading_whitespace() {
    let engine = IntMatchEngine::new(" 123");
    assert!(engine.match_int(123));
}

#[test]
fn int_match_engine_trailing_non_digits() {
    let engine = IntMatchEngine::new("123abc");
    assert!(engine.match_int(123));
}

#[test]
fn int_match_engine_large_value() {
    let engine = IntMatchEngine::new("999999");
    assert!(engine.match_int(999999));
    assert!(!engine.match_int(0));
}
