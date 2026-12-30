// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::byte_operations::*;

#[test]
fn helpers_byte_operators_integral() {
    assert_eq!(kb(1), 1024u64);
    assert_eq!(mb(1), 1024u64 * 1024);
    assert_eq!(gb(1), 1024u64 * 1024 * 1024);
    assert_eq!(tb(1), 1024u64 * 1024 * 1024 * 1024);
    assert_eq!(mb(5), 5u64 * 1024 * 1024);
}

#[test]
fn helpers_byte_operators_floating() {
    assert_eq!(kb_f64(1.5), 1.5 * 1024.0);
    assert_eq!(mb_f64(0.5), 0.5 * 1024.0 * 1024.0);
    assert_eq!(gb_f64(2.5), 2.5 * 1024.0 * 1024.0 * 1024.0);
    assert_eq!(tb_f64(0.25), 0.25 * 1024.0 * 1024.0 * 1024.0 * 1024.0);
}

#[test]
fn helpers_byte_operators_zero() {
    assert_eq!(kb(0), 0u64);
    assert_eq!(mb(0), 0u64);
    assert_eq!(gb(0), 0u64);
    assert_eq!(tb(0), 0u64);
}

#[test]
fn helpers_byte_conversion_functions() {
    assert_eq!(kb_to_bytes(1u64), 1024u64);
    assert_eq!(mb_to_bytes(1u64), 1024u64 * 1024);
    assert_eq!(gb_to_bytes(1u64), 1024u64 * 1024 * 1024);
    assert_eq!(tb_to_bytes(1u64), 1024u64 * 1024 * 1024 * 1024);
    assert_eq!(kb_to_bytes(0u64), 0u64);
}

#[test]
fn helpers_byte_operators_chain() {
    assert_eq!(mb(1), kb(1024));
    assert_eq!(gb(1), mb(1024));
    assert_eq!(tb(1), gb(1024));
}
