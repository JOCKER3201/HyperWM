// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::string::{is_number, replace_in_string, trim, trim_string, truthy};

#[test]
fn string_string() {
    assert_eq!(trim("               a             "), "a");
    assert_eq!(trim("   a   a           "), "a   a");
    assert_eq!(trim("a"), "a");
    assert_eq!(trim("                           "), "");

    assert!(is_number("99214123434", false));
    assert!(is_number("-35252345234", false));
    assert!(!is_number("---3423--432", false));
    assert!(!is_number("s---3423--432", false));
    assert!(!is_number("---3423--432s", false));
    assert!(!is_number("1s", false));
    assert!(!is_number("", false));
    assert!(!is_number("-", false));
    assert!(!is_number("--0", false));
    assert!(!is_number("abc", false));
    assert!(is_number("0.0", true));
    assert!(is_number("0.2", true));
    assert!(!is_number("0.", true));
    assert!(!is_number(".0", true));
    assert!(!is_number("", true));
    assert!(!is_number("vvss", true));
    assert!(!is_number("0.9999s", true));
    assert!(!is_number("s0.9999", true));
    assert!(is_number("-1.0", true));
    assert!(!is_number("-1..0", true));
    assert!(is_number("-10.0000000001", true));

    assert!(!truthy("frgeujgeruibger"));
    assert!(!truthy("false"));
    assert!(!truthy("0"));
    assert!(!truthy("yees"));
    assert!(!truthy("naa"));
    assert!(!truthy("-1"));
    assert!(truthy("true"));
    assert!(truthy("true eeee ee"));
    assert!(truthy("yesss"));
    assert!(truthy("1"));
    assert!(truthy("on"));
    assert!(truthy("onn"));
}

// HyperWM additions: the owned-string variant of `trim` and `replace_in_string`.
#[test]
fn string_trim_string() {
    assert_eq!(trim_string("\t a b \n"), "a b".to_string());
    assert_eq!(trim_string(""), "");
}

#[test]
fn string_replace_in_string() {
    let mut s = "a-b-c".to_string();
    replace_in_string(&mut s, "-", "--");
    assert_eq!(s, "a--b--c");

    let mut s = "aaa".to_string();
    replace_in_string(&mut s, "a", "aa");
    assert_eq!(s, "aaaaaa");

    let mut s = "héllo wörld".to_string();
    replace_in_string(&mut s, "ö", "o");
    assert_eq!(s, "héllo world");

    let mut s = "x".to_string();
    replace_in_string(&mut s, "", "y");
    assert_eq!(s, "x");
}
