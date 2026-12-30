// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/test_util.rs (`close`, `assert_close`, `assert_fuzzy`, `assert_compare`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): unit overview-motion; docs/OVERVIEW.md section 12.6.

//! What the ported tests share: QtTest's comparison of two numbers, which is fuzzy, so that `0.55 * 100` equals `55`
//! as it does in the QML tests the shell's tests came from.

#![allow(dead_code)]

/// `qFuzzyIsNull`.
fn fuzzy_is_null(value: f64) -> bool {
    value.abs() <= 0.000_000_000_001
}

/// QtTest's comparison of two doubles: infinities and NaNs by kind, others by `qFuzzyCompare` (relative 1e-12), and
/// anything near zero against an expected zero.
pub fn close(actual: f64, expected: f64) -> bool {
    if expected.is_infinite() {
        return actual.is_infinite() && (expected < 0.0) == (actual < 0.0);
    }
    if expected.is_nan() {
        return actual.is_nan();
    }
    if fuzzy_is_null(expected) {
        return fuzzy_is_null(actual);
    }
    (actual - expected).abs() * 1_000_000_000_000.0 <= actual.abs().min(expected.abs())
}

/// Asserts `close(actual, expected)`.
#[track_caller]
pub fn assert_close(actual: f64, expected: f64) {
    assert!(
        close(actual, expected),
        "left: {actual:?}, right: {expected:?}"
    );
}

/// QML's `fuzzyCompare(actual, expected, delta)`: the two differ by at most `delta`.
#[track_caller]
pub fn assert_fuzzy(actual: f64, expected: f64, delta: f64) {
    assert!(
        (actual - expected).abs() <= delta,
        "left: {actual:?}, right: {expected:?}, delta: {delta:?}"
    );
}

/// QML's `compare(actual, expected)` of two numbers (TestCase.qml, qtest_compareInternal): equal, or within 0.00001
/// of each other, or both NaN.
#[track_caller]
pub fn assert_compare(actual: f64, expected: f64) {
    assert!(
        actual == expected
            || (actual - expected).abs() <= 0.00001
            || (actual.is_nan() && expected.is_nan()),
        "left: {actual:?}, right: {expected:?}"
    );
}
