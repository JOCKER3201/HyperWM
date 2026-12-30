// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `trim` takes and returns `&str`; `trim_string` is the variant for owned
// strings. Strings are scanned bytewise with the "C" locale `isspace`/`isdigit`.
// `replace_in_string` returns early for an empty `what`.

/// "C" locale `isspace`.
pub(crate) fn c_isspace(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// The first position of `needle` in `hay` at or after `from`, on bytes; `None` when there is none.
pub(crate) fn find_bytes(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    if needle.is_empty() {
        return Some(from);
    }
    if needle.len() > hay.len() - from {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

// trims beginning and end of whitespace characters
pub fn trim_string(input: &str) -> String {
    trim(input).to_string()
}

pub fn trim(sv: &str) -> &str {
    if sv.is_empty() {
        return sv;
    }

    let bytes = sv.as_bytes();

    let mut count_before = 0;
    while count_before < bytes.len() && c_isspace(bytes[count_before]) {
        count_before += 1;
    }

    let mut count_after = 0;
    while count_after < bytes.len() - count_before
        && c_isspace(bytes[bytes.len() - count_after - 1])
    {
        count_after += 1;
    }

    // Only ASCII bytes are stripped, so both cut points are char boundaries.
    &sv[count_before..bytes.len() - count_after]
}

pub fn is_number(str: &str, allowfloat: bool) -> bool {
    is_number2(str, allowfloat)
}

pub fn is_number2(str: &str, allowfloat: bool) -> bool {
    if str.is_empty() {
        return false;
    }

    let bytes = str.as_bytes();
    let mut decimal_parsed = false;

    for (i, &c) in bytes.iter().enumerate() {
        if i == 0 && c == b'-' {
            // only place where we allow -
            continue;
        }

        if !c.is_ascii_digit() {
            if !allowfloat {
                return false;
            }

            if c != b'.' {
                return false;
            }

            if i == 0 {
                return false;
            }

            if decimal_parsed {
                return false;
            }

            decimal_parsed = true;

            continue;
        }
    }

    bytes[bytes.len() - 1].is_ascii_digit()
}

pub fn replace_in_string(string: &mut String, what: &str, to: &str) {
    if string.is_empty() {
        return;
    }
    if what.is_empty() {
        // An empty `what` is a no-op (see the header).
        return;
    }
    let mut bytes = std::mem::take(string).into_bytes();
    let mut pos = 0;
    while let Some(found) = find_bytes(&bytes, what.as_bytes(), pos) {
        bytes.splice(found..found + what.len(), to.bytes());
        pos = found + to.len();
    }
    // `what` and `to` are valid UTF-8 and `what` matches whole code points
    // of a valid UTF-8 haystack, so the result is valid UTF-8.
    *string = String::from_utf8(bytes).expect("replace_in_string keeps UTF-8 valid");
}

pub fn truthy(input: &str) -> bool {
    if input == "1" {
        return true;
    }

    if input == "0" {
        return false;
    }

    let lower = input.to_ascii_lowercase();

    lower.starts_with("true") || lower.starts_with("yes") || lower.starts_with("on")
}
