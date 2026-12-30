// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Written in full by the architect of the fleet Skeleton (every unit calls
// `rassert!` from the start); owner: compositor-init.
//
// Notes:
// - `rassert!` and `assert_or_abort!` are the assertion macros (docs/CONVENTIONS.md, section 10); `assert_impl` is their shared failure path.
// - `STRVAL_EMPTY` is hyperwm-config's (crates/config/src/macros.rs), re-exported here.
// - `ISDEBUG` is a constant `false`: no debug-only code paths are compiled in.

use std::fmt;

pub mod class;
pub mod enums;

pub use hyperwm_config::macros::STRVAL_EMPTY;

/// Whether debug-only code paths are compiled in (never).
pub const ISDEBUG: bool = false;

/// The id of a monitor that does not exist.
pub const MONITOR_INVALID: i64 = -1;
/// The id of the fallback monitor.
pub const MONITOR_FALLBACK: i64 = -2;

/// The smallest size of a window in either dimension.
pub const MIN_WINDOW_SIZE: f64 = 20.0;

/// The length of the pointer pressed history (at most 32 because the kill mask is an int uniform).
pub const POINTER_PRESSED_HISTORY_LENGTH: usize = 32;

/// Whether the point is inside the rectangle (`x1 <= x < x2`, `y1 <= y < y2`).
#[inline]
pub fn vec_in_rect(vec: hyperwm_utils::math::Vector2D, x1: f64, y1: f64, x2: f64, y2: f64) -> bool {
    vec.x >= x1 && vec.x < x2 && vec.y >= y1 && vec.y < y2
}

/// Whether the point is outside the rectangle.
#[inline]
pub fn vec_not_in_rect(
    vec: hyperwm_utils::math::Vector2D,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
) -> bool {
    vec.x < x1 || vec.x >= x2 || vec.y < y1 || vec.y >= y2
}

/// Whether `a` and `b` differ by less than `delta`.
#[inline]
pub fn delta_less_than(a: f64, b: f64, delta: f64) -> bool {
    (a - b).abs() < delta
}

/// Whether `a` and `b` are within two units of each other.
#[inline]
pub fn sticks(a: f64, b: f64) -> bool {
    (a - b).abs() < 2.0
}

/// Logs the failed assertion and aborts the process (SIGABRT).
#[cold]
#[inline(never)]
pub fn assert_impl(line: u32, filename: &str, reason: fmt::Arguments<'_>) -> ! {
    let filename = filename.rsplit('/').next().unwrap_or(filename);
    crate::log!(
        Crit,
        "\n==========================================================================================\nASSERTION FAILED! \n\n{}\n\nat: line {} in {}",
        reason,
        line,
        filename
    );
    eprint!(
        "Assertion failed! See the log in $XDG_RUNTIME_DIR/hyperwm/<signature>/hyperwm.log for more info."
    );
    std::process::abort()
}

/// `rassert!(expr, reason, ...)`: when `expr` is false, logs the formatted
/// reason with the location and aborts.
#[macro_export]
macro_rules! rassert {
    ($expr:expr, $($reason:tt)+) => {
        if !($expr) {
            $crate::macros::assert_impl(::core::line!(), ::core::file!(), ::core::format_args!($($reason)+));
        }
    };
}

/// `assert_or_abort!(expr)`: `rassert!(expr, "?")`.
#[macro_export]
macro_rules! assert_or_abort {
    ($expr:expr) => {
        $crate::rassert!($expr, "?")
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_utils::math::Vector2D;

    #[test]
    fn constants_have_their_documented_values() {
        let isdebug = ISDEBUG;
        assert!(!isdebug);
        assert_eq!(STRVAL_EMPTY, "[[EMPTY]]");
        assert_eq!(MONITOR_INVALID, -1);
        assert_eq!(MONITOR_FALLBACK, -2);
        assert_eq!(MIN_WINDOW_SIZE, 20.0);
        assert_eq!(POINTER_PRESSED_HISTORY_LENGTH, 32);
    }

    #[test]
    fn rect_and_delta_helpers() {
        // `vec_in_rect`: x1 <= x < x2, y1 <= y < y2
        assert!(vec_in_rect(Vector2D::new(0.0, 0.0), 0.0, 0.0, 10.0, 10.0));
        assert!(!vec_in_rect(Vector2D::new(10.0, 5.0), 0.0, 0.0, 10.0, 10.0));
        assert!(!vec_in_rect(Vector2D::new(5.0, -0.5), 0.0, 0.0, 10.0, 10.0));
        assert!(vec_not_in_rect(
            Vector2D::new(10.0, 5.0),
            0.0,
            0.0,
            10.0,
            10.0
        ));
        assert!(!vec_not_in_rect(
            Vector2D::new(9.9, 9.9),
            0.0,
            0.0,
            10.0,
            10.0
        ));
        assert!(delta_less_than(1.0, 1.4, 0.5));
        assert!(!delta_less_than(1.0, 1.5, 0.5));
        assert!(sticks(3.0, 1.5));
        assert!(!sticks(3.0, 1.0));
    }

    #[test]
    fn rassert_passes_when_true() {
        crate::rassert!(1 + 1 == 2, "never: {}", 0);
        crate::assert_or_abort!(true);
    }
}
