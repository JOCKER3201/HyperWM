// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The running test and its checks. Every check logs `OK: ...` or
// `FAILED: ... at <file>:<line>` into the test log; string checks add the
// haystack. `check_*` macros mark the test failed and go on, `require_*`
// macros also end the test with `Err(Abort)`.

//! The running test ([`Test`]) and the check macros.

use std::ops::{Deref, DerefMut};

use crate::Abort;
use crate::instance::Instance;
use crate::log::LogSink;

/// The running test: the instance it runs on and its check results.
pub struct Test<'a> {
    instance: &'a mut Instance,
    log: LogSink,
    failed: bool,
    just_failed: bool,
    failures: usize,
    first_failure: Option<String>,
}

impl<'a> Test<'a> {
    /// A test on `instance` that logs into the instance's log.
    pub fn new(instance: &'a mut Instance) -> Test<'a> {
        let log = instance.log_sink();
        Test {
            instance,
            log,
            failed: false,
            just_failed: false,
            failures: 0,
            first_failure: None,
        }
    }

    /// Writes a message into the test log.
    pub fn log(&self, msg: impl AsRef<str>) {
        self.log.line(msg);
    }

    /// Logs a passed check.
    pub fn pass(&mut self, msg: impl AsRef<str>) {
        self.just_failed = false;
        self.log.line(format!("OK: {}", msg.as_ref()));
    }

    /// Logs a failed check and marks the test failed.
    pub fn mark_failed(&mut self, msg: impl AsRef<str>) {
        let msg = msg.as_ref();
        self.failed = true;
        self.just_failed = true;
        self.failures += 1;
        if self.first_failure.is_none() {
            self.first_failure = Some(msg.lines().next().unwrap_or("").to_string());
        }
        self.log.line(format!("FAILED: {msg}"));
    }

    /// Marks the test failed with `msg` and returns the value that ends it.
    pub fn fail(&mut self, msg: impl AsRef<str>) -> Abort {
        self.mark_failed(msg);
        Abort
    }

    /// Whether any check failed.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// Whether the last check failed.
    pub fn just_failed(&self) -> bool {
        self.just_failed
    }

    /// How many checks failed so far.
    pub fn failure_count(&self) -> usize {
        self.failures
    }

    /// The first line of the first failure.
    pub fn first_failure(&self) -> Option<&str> {
        self.first_failure.as_deref()
    }

    /// Records the outcome of a check: `ok` with the description `what`, the
    /// detail `detail` (logged on failure) and the source location.
    pub fn record(&mut self, ok: bool, what: &str, detail: &str, file: &str, line: u32) -> bool {
        if ok {
            self.pass(what);
        } else if detail.is_empty() {
            self.mark_failed(format!("{what} at {file}:{line}"));
        } else {
            self.mark_failed(format!("{what} at {file}:{line}\n{detail}"));
        }
        ok
    }
}

impl Deref for Test<'_> {
    type Target = Instance;
    fn deref(&self) -> &Instance {
        self.instance
    }
}

impl DerefMut for Test<'_> {
    fn deref_mut(&mut self) -> &mut Instance {
        self.instance
    }
}

/// Text for a string check's haystack.
pub fn haystack(text: &str) -> String {
    format!("haystack:\n{text}")
}

/// `check!(t, cond, "format", args...)`: a free-form check.
#[macro_export]
macro_rules! check {
    ($t:expr, $cond:expr $(,)?) => {
        $t.record($cond, stringify!($cond), "", file!(), line!())
    };
    ($t:expr, $cond:expr, $($fmt:tt)+) => {
        $t.record($cond, &format!($($fmt)+), "", file!(), line!())
    };
}

/// `check_eq!(t, actual, expected)`.
#[macro_export]
macro_rules! check_eq {
    ($t:expr, $a:expr, $b:expr $(,)?) => {{
        let a = &$a;
        let b = &$b;
        let ok = *a == *b;
        let what = if ok {
            format!("{} == {:?}", stringify!($a), b)
        } else {
            format!("{}: expected {:?}, got {:?}", stringify!($a), b, a)
        };
        $t.record(ok, &what, "", file!(), line!())
    }};
}

/// `check_ne!(t, actual, unexpected)`.
#[macro_export]
macro_rules! check_ne {
    ($t:expr, $a:expr, $b:expr $(,)?) => {{
        let a = &$a;
        let b = &$b;
        let ok = *a != *b;
        let what = if ok {
            format!("{} != {:?} (got {:?})", stringify!($a), b, a)
        } else {
            format!("{}: expected anything but {:?}", stringify!($a), b)
        };
        $t.record(ok, &what, "", file!(), line!())
    }};
}

/// `check_contains!(t, haystack, needle)`.
#[macro_export]
macro_rules! check_contains {
    ($t:expr, $hay:expr, $needle:expr $(,)?) => {{
        let hay = &$hay;
        let needle = &$needle;
        let h: &str = ::core::convert::AsRef::<str>::as_ref(hay);
        let n: &str = ::core::convert::AsRef::<str>::as_ref(needle);
        let ok = h.contains(n);
        let what = if ok {
            format!("{} contains {:?}", stringify!($hay), n)
        } else {
            format!("{} should contain {:?} but does not", stringify!($hay), n)
        };
        $t.record(ok, &what, &$crate::check::haystack(h), file!(), line!())
    }};
}

/// `check_not_contains!(t, haystack, needle)`.
#[macro_export]
macro_rules! check_not_contains {
    ($t:expr, $hay:expr, $needle:expr $(,)?) => {{
        let hay = &$hay;
        let needle = &$needle;
        let h: &str = ::core::convert::AsRef::<str>::as_ref(hay);
        let n: &str = ::core::convert::AsRef::<str>::as_ref(needle);
        let ok = !h.contains(n);
        let what = if ok {
            format!("{} does not contain {:?}", stringify!($hay), n)
        } else {
            format!("{} should not contain {:?} but does", stringify!($hay), n)
        };
        $t.record(ok, &what, &$crate::check::haystack(h), file!(), line!())
    }};
}

/// `check_starts_with!(t, haystack, prefix)`.
#[macro_export]
macro_rules! check_starts_with {
    ($t:expr, $hay:expr, $needle:expr $(,)?) => {{
        let hay = &$hay;
        let needle = &$needle;
        let h: &str = ::core::convert::AsRef::<str>::as_ref(hay);
        let n: &str = ::core::convert::AsRef::<str>::as_ref(needle);
        let ok = h.starts_with(n);
        let what = if ok {
            format!("{} starts with {:?}", stringify!($hay), n)
        } else {
            format!(
                "{} should start with {:?} but does not",
                stringify!($hay),
                n
            )
        };
        $t.record(ok, &what, &$crate::check::haystack(h), file!(), line!())
    }};
}

/// `check_count!(t, haystack, needle, n)`: `needle` occurs exactly `n`
/// times.
#[macro_export]
macro_rules! check_count {
    ($t:expr, $hay:expr, $needle:expr, $n:expr $(,)?) => {{
        let hay = &$hay;
        let needle = &$needle;
        let h: &str = ::core::convert::AsRef::<str>::as_ref(hay);
        let n: &str = ::core::convert::AsRef::<str>::as_ref(needle);
        let got = $crate::text::count(h, n);
        let want = ($n) as usize;
        let ok = got == want;
        let what = if ok {
            format!("{} contains {:?} {} times", stringify!($hay), n, want)
        } else {
            format!(
                "{} should contain {:?} {} times but contains it {} times",
                stringify!($hay),
                n,
                want,
                got
            )
        };
        $t.record(ok, &what, &$crate::check::haystack(h), file!(), line!())
    }};
}

/// `check_max_delta!(t, actual, expected, delta)`: `|actual - expected| <=
/// delta`, compared as f64.
#[macro_export]
macro_rules! check_max_delta {
    ($t:expr, $a:expr, $b:expr, $delta:expr $(,)?) => {{
        let a = ($a) as f64;
        let b = ($b) as f64;
        let delta = ($delta) as f64;
        let ok = (a - b).abs() <= delta;
        let what = if ok {
            format!("{} within {} of {} (got {})", stringify!($a), delta, b, a)
        } else {
            format!(
                "{}: expected max delta of {} from {}, got {} (delta {})",
                stringify!($a),
                delta,
                b,
                a,
                a - b
            )
        };
        $t.record(ok, &what, "", file!(), line!())
    }};
}

/// `check_ok!(t, reply)`: the reply is exactly `ok`.
#[macro_export]
macro_rules! check_ok {
    ($t:expr, $reply:expr $(,)?) => {{
        let reply = &$reply;
        let r: &str = ::core::convert::AsRef::<str>::as_ref(reply);
        let ok = r == "ok";
        let what = if ok {
            format!("{} is ok", stringify!($reply))
        } else {
            format!("{}: expected \"ok\", got {:?}", stringify!($reply), r)
        };
        $t.record(ok, &what, "", file!(), line!())
    }};
}

/// `check_nok!(t, reply)`: the reply is anything but `ok`.
#[macro_export]
macro_rules! check_nok {
    ($t:expr, $reply:expr $(,)?) => {{
        let reply = &$reply;
        let r: &str = ::core::convert::AsRef::<str>::as_ref(reply);
        let ok = r != "ok";
        let what = if ok {
            format!("{} is not ok (got {:?})", stringify!($reply), r)
        } else {
            format!("{}: expected anything but \"ok\"", stringify!($reply))
        };
        $t.record(ok, &what, "", file!(), line!())
    }};
}

/// `require!(t, cond, ...)`: `check!` that ends the test on failure.
#[macro_export]
macro_rules! require {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_eq!(t, actual, expected)`.
#[macro_export]
macro_rules! require_eq {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_eq!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_ne!(t, actual, unexpected)`.
#[macro_export]
macro_rules! require_ne {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_ne!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_contains!(t, haystack, needle)`.
#[macro_export]
macro_rules! require_contains {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_contains!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_not_contains!(t, haystack, needle)`.
#[macro_export]
macro_rules! require_not_contains {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_not_contains!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_starts_with!(t, haystack, prefix)`.
#[macro_export]
macro_rules! require_starts_with {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_starts_with!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_count!(t, haystack, needle, n)`.
#[macro_export]
macro_rules! require_count {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_count!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_max_delta!(t, actual, expected, delta)`.
#[macro_export]
macro_rules! require_max_delta {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_max_delta!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_ok!(t, reply)`.
#[macro_export]
macro_rules! require_ok {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_ok!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `require_nok!(t, reply)`: the reply is anything but `ok`, else the test
/// ends.
#[macro_export]
macro_rules! require_nok {
    ($t:expr, $($rest:tt)+) => {
        if !$crate::check_nok!($t, $($rest)+) {
            return Err($crate::Abort);
        }
    };
}

/// `subtest!(t, name, expr)`: runs `expr` (a `TestResult`); when it returns
/// `Err` or a check inside it failed, the test fails with `subtest <name>
/// failed` and ends.
#[macro_export]
macro_rules! subtest {
    ($t:expr, $name:expr, $body:expr $(,)?) => {{
        let before = $t.failure_count();
        let result: $crate::TestResult = $body;
        if result.is_err() || $t.failure_count() > before {
            $t.mark_failed(format!(
                "subtest {} failed at {}:{}",
                $name,
                file!(),
                line!()
            ));
            return Err($crate::Abort);
        } else {
            $t.pass(format!("subtest {}", $name));
        }
    }};
}
