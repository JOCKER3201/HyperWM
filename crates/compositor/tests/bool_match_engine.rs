// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::desktop::rule::match_engine::bool_match_engine::BoolMatchEngine;
use hyperwm_compositor::desktop::rule::match_engine::match_engine::IMatchEngine;

#[test]
fn bool_match_engine_truthy_string_one() {
    let engine = BoolMatchEngine::new("1");
    assert!(engine.match_bool(true));
    assert!(!engine.match_bool(false));
}

#[test]
fn bool_match_engine_truthy_string_true() {
    let engine = BoolMatchEngine::new("true");
    assert!(engine.match_bool(true));
    assert!(!engine.match_bool(false));
}

#[test]
fn bool_match_engine_truthy_string_yes() {
    let engine = BoolMatchEngine::new("yes");
    assert!(engine.match_bool(true));
    assert!(!engine.match_bool(false));
}

#[test]
fn bool_match_engine_truthy_string_on() {
    let engine = BoolMatchEngine::new("on");
    assert!(engine.match_bool(true));
    assert!(!engine.match_bool(false));
}

#[test]
fn bool_match_engine_truthy_case_insensitive() {
    let upper = BoolMatchEngine::new("TRUE");
    assert!(upper.match_bool(true));

    let mixed = BoolMatchEngine::new("Yes");
    assert!(mixed.match_bool(true));

    let on_upper = BoolMatchEngine::new("ON");
    assert!(on_upper.match_bool(true));
}

#[test]
fn bool_match_engine_falsy_string_zero() {
    let engine = BoolMatchEngine::new("0");
    assert!(engine.match_bool(false));
    assert!(!engine.match_bool(true));
}

#[test]
fn bool_match_engine_falsy_string_false() {
    let engine = BoolMatchEngine::new("false");
    assert!(engine.match_bool(false));
    assert!(!engine.match_bool(true));
}

#[test]
fn bool_match_engine_falsy_string_no() {
    let engine = BoolMatchEngine::new("no");
    assert!(engine.match_bool(false));
    assert!(!engine.match_bool(true));
}

#[test]
fn bool_match_engine_falsy_string_empty() {
    let engine = BoolMatchEngine::new("");
    assert!(engine.match_bool(false));
    assert!(!engine.match_bool(true));
}

#[test]
fn bool_match_engine_falsy_string_arbitrary() {
    let engine = BoolMatchEngine::new("banana");
    assert!(engine.match_bool(false));
    assert!(!engine.match_bool(true));
}
