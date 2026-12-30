// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A failed assertion panics with the condition and its source location
// (docs/CONVENTIONS.md section 10); the release profile of the compositor
// aborts on panic, tests keep unwinding.

/// Panics with the stringified condition and its source location when `cond` is false.
#[macro_export]
macro_rules! release_assert {
    ($cond:expr $(,)?) => {
        if !($cond) {
            ::std::panic!(
                "Assertion failed: {} @ {}:{}",
                ::core::stringify!($cond),
                ::core::file!(),
                ::core::line!()
            );
        }
    };
}

/// Like [`release_assert!`], with an additional message in the panic text.
#[macro_export]
macro_rules! release_assert_msg {
    ($cond:expr, $msg:expr $(,)?) => {
        if !($cond) {
            ::std::panic!(
                "Assertion failed: {} ({}) @ {}:{}",
                ::core::stringify!($cond),
                $msg,
                ::core::file!(),
                ::core::line!()
            );
        }
    };
}
