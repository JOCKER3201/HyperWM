// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::misc_functions::*;

use std::f64::consts::PI;

fn near(a: f64, b: f64, e: f64) -> bool {
    (a - b).abs() <= e
}

/// EXPECT_DOUBLE_EQ: within 4 ULPs.
fn double_eq(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
}

/// EXPECT_FLOAT_EQ: within 4 ULPs of `float`.
fn float_eq(a: f32, b: f32) -> bool {
    a == b || (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs())
}

// escape_json_strings

#[test]
fn helpers_escape_json_strings_basic() {
    assert_eq!(escape_json_strings("hello"), "hello");
    assert_eq!(escape_json_strings(""), "");
}

#[test]
fn helpers_escape_json_strings_special_chars() {
    assert_eq!(escape_json_strings("say \"hello\""), "say \\\"hello\\\"");
    assert_eq!(escape_json_strings("back\\slash"), "back\\\\slash");
    assert_eq!(escape_json_strings("line\nbreak"), "line\\nbreak");
    assert_eq!(escape_json_strings("tab\there"), "tab\\there");
    assert_eq!(escape_json_strings("cr\rhere"), "cr\\rhere");
}

// is_direction

#[test]
fn helpers_is_direction_string() {
    assert!(is_direction("l"));
    assert!(is_direction("r"));
    assert!(is_direction("u"));
    assert!(is_direction("d"));
    assert!(is_direction("t"));
    assert!(is_direction("b"));
    assert!(is_direction("left"));
    assert!(is_direction("right"));
    assert!(is_direction("up"));
    assert!(is_direction("down"));
    assert!(is_direction("top"));
    assert!(is_direction("bottom"));
    assert!(!is_direction("x"));
    assert!(!is_direction("leftover"));
    assert!(!is_direction("desc:Monitor"));
    assert!(!is_direction(""));
    assert!(!is_direction("i_am_single"));
}

#[test]
fn helpers_special_workspace_empty_name_uses_canonical_default_address() {
    use hyperwm_compositor::state::workspace::resolver::resolver;
    use hyperwm_compositor::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};
    use hyperwm_compositor::workspace::workspace_utils::special_workspace_address_from_name;

    assert_eq!(special_workspace_address_from_name(""), "special:special");
    assert_eq!(
        special_workspace_address_from_name("magic"),
        "special:magic"
    );

    let default_target =
        resolver().get_workspace_target_from_string(&special_workspace_address_from_name(""), None);
    assert!(default_target.valid());
    assert!(default_target.id.is_some());
    assert!(matches!(default_target.id, Some(WorkspaceId::Special(_))));
    assert_eq!(default_target.type_, WorkspaceType::Special);
    assert_eq!(default_target.address, "special:special");

    let named_target = resolver().get_workspace_target_from_string("name:special:magic", None);
    assert!(named_target.valid());
    assert!(named_target.id.is_some());
    assert!(matches!(named_target.id, Some(WorkspaceId::Special(_))));
    assert_eq!(named_target.type_, WorkspaceType::Normal);
    assert_eq!(named_target.address, "special:magic");

    let numbered_target = resolver().get_workspace_target_from_string("7", None);
    assert!(numbered_target.valid());
    assert!(numbered_target.id.is_some());
    assert!(matches!(numbered_target.id, Some(WorkspaceId::Numbered(_))));
    assert_eq!(numbered_target.type_, WorkspaceType::Normal);

    let invalid_target = resolver().get_workspace_target_from_string("special:", None);
    assert!(!invalid_target.valid());
    assert!(invalid_target.id.is_none());
}

// normalize_angle_rad

#[test]
fn helpers_normalize_angle_rad_in_range() {
    assert!(double_eq(normalize_angle_rad(0.0), 0.0));
    assert!(double_eq(normalize_angle_rad(PI), PI));
    assert!(double_eq(normalize_angle_rad(PI * 2.0), PI * 2.0));
}

#[test]
fn helpers_normalize_angle_rad_negative() {
    assert!(near(normalize_angle_rad(-PI), PI, 0.001));
    assert!(near(normalize_angle_rad(-PI / 2.0), 3.0 * PI / 2.0, 0.001));
}

#[test]
fn helpers_normalize_angle_rad_large() {
    assert!(near(normalize_angle_rad(3.0 * PI), PI, 0.001));
    assert!(near(normalize_angle_rad(5.0 * PI), PI, 0.001));
}

// string_to_percentage

#[test]
fn helpers_string_to_percentage_percent() {
    assert!(float_eq(string_to_percentage("50%", 200.0).unwrap(), 100.0));
    assert!(float_eq(
        string_to_percentage("100%", 500.0).unwrap(),
        500.0
    ));
    assert!(float_eq(string_to_percentage("0%", 1000.0).unwrap(), 0.0));
    assert!(float_eq(string_to_percentage("25%", 400.0).unwrap(), 100.0));
}

#[test]
fn helpers_string_to_percentage_absolute() {
    assert!(float_eq(string_to_percentage("42", 999.0).unwrap(), 42.0));
    assert!(float_eq(string_to_percentage("0", 999.0).unwrap(), 0.0));
    assert!(float_eq(string_to_percentage("1.5", 999.0).unwrap(), 1.5));
}

// truthy

#[test]
fn helpers_truthy_true() {
    assert!(truthy("1"));
    assert!(truthy("true"));
    assert!(truthy("True"));
    assert!(truthy("TRUE"));
    assert!(truthy("yes"));
    assert!(truthy("Yes"));
    assert!(truthy("on"));
    assert!(truthy("On"));
}

#[test]
fn helpers_truthy_false() {
    assert!(!truthy("0"));
    assert!(!truthy("false"));
    assert!(!truthy("no"));
    assert!(!truthy("off"));
    assert!(!truthy(""));
    assert!(!truthy("random"));
}
