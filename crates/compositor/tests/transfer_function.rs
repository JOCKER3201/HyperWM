// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::transfer_function::{Tf, from_config, from_string, to_string};

#[test]
fn helpers_transfer_function_from_string_named() {
    assert_eq!(from_string("default"), Tf::Default);
    assert_eq!(from_string("auto"), Tf::Auto);
    assert_eq!(from_string("srgb"), Tf::Srgb);
    assert_eq!(from_string("gamma22"), Tf::Gamma22);
    assert_eq!(from_string("gamma22force"), Tf::ForcedGamma22);
}

#[test]
fn helpers_transfer_function_from_string_numeric() {
    assert_eq!(from_string("0"), Tf::Default);
    assert_eq!(from_string("1"), Tf::Gamma22);
    assert_eq!(from_string("2"), Tf::ForcedGamma22);
    assert_eq!(from_string("3"), Tf::Srgb);
}

#[test]
fn helpers_transfer_function_from_string_invalid() {
    assert_eq!(from_string(""), Tf::Default);
    assert_eq!(from_string("invalid"), Tf::Default);
    assert_eq!(from_string("SRGB"), Tf::Default);
    assert_eq!(from_string("Gamma22"), Tf::Default);
}

#[test]
fn helpers_transfer_function_to_string() {
    assert!(!to_string(Tf::Default).is_empty());
    assert!(!to_string(Tf::Auto).is_empty());
    assert!(!to_string(Tf::Srgb).is_empty());
    assert!(!to_string(Tf::Gamma22).is_empty());
    assert!(!to_string(Tf::ForcedGamma22).is_empty());
}

#[test]
fn helpers_transfer_function_round_trip() {
    for tf in [
        Tf::Default,
        Tf::Auto,
        Tf::Srgb,
        Tf::Gamma22,
        Tf::ForcedGamma22,
    ] {
        assert_eq!(from_string(&to_string(tf)), tf);
    }
}

// Further test (expected value: `use_icc` returns TF_SRGB without reading
// the configuration).

#[test]
fn transfer_function_from_config_with_icc() {
    assert_eq!(from_config(true), Tf::Srgb);
}
