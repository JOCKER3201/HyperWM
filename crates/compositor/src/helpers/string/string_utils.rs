// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The byte-wise comparisons take `impl AsRef<[u8]>` (they compare bytes, not characters, and accept any byte sequence); `trunc_utf8_in_place` works on a `String` (the default `max_bytes = 512` is written at the call sites).

use hyperwm_backend::backend::backend::BackendType;
use hyperwm_utils::string::{NumericParseResult, is_number2, str_to_number};

fn lower(c: u8) -> u8 {
    if c.is_ascii_uppercase() {
        c + (b'a' - b'A')
    } else {
        c
    }
}

/// Whether haystack contains needle,
/// ignoring ASCII case only; all other bytes must match exactly.
pub fn contains_case_insensitive(haystack: impl AsRef<[u8]>, needle: impl AsRef<[u8]>) -> bool {
    let haystack = haystack.as_ref();
    let needle = needle.as_ref();

    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        let mut j = 0;
        while j < needle.len() && lower(haystack[i + j]) == lower(needle[j]) {
            j += 1;
        }

        if j == needle.len() {
            return true;
        }
        i += 1;
    }

    false
}

pub fn cmp_case_insensitive(a: impl AsRef<[u8]>, b: impl AsRef<[u8]>) -> bool {
    let a = a.as_ref();
    let b = b.as_ref();
    if a.len() != b.len() {
        return false;
    }

    for i in 0..a.len() {
        if lower(a[i]) != lower(b[i]) {
            return false;
        }
    }

    true
}

pub fn backend_str(t: BackendType) -> String {
    match t {
        BackendType::Drm => "drm".to_string(),
        BackendType::Headless => "headless".to_string(),
        BackendType::Wayland => "wayland".to_string(),
        _ => "?".to_string(),
    }
}

pub fn truthy(sv: &str) -> bool {
    if sv.starts_with("true") || sv.starts_with("yes") || sv.starts_with("on") {
        return true;
    }

    if is_number2(sv, false) {
        let n = str_to_number::<i64>(sv);

        return matches!(n, Ok(n) if n != 0);
    }

    false
}

pub fn parse_error_to_string(r: NumericParseResult) -> &'static str {
    match r {
        NumericParseResult::Ok => "ok",
        NumericParseResult::Garbage => "bad input",
        NumericParseResult::Bad => "bad input",
        NumericParseResult::OutOfRange => "out of range",
    }
}

pub fn trunc_utf8_in_place(x: &mut String, max_bytes: usize) {
    if x.len() <= max_bytes {
        return;
    }

    let bytes = x.as_bytes();
    let mut cut = max_bytes;

    while cut > 0 && (bytes[cut] & 0xC0) == 0x80 {
        cut -= 1;
    }

    x.truncate(cut);
}
