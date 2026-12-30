// Ported from libxkbcommon 1.13.2 (MIT):
//   src/utf8.h
//   src/utf8.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: utf32_to_utf8 writes into a `[u8; 7]` buffer and keeps the upstream return value
// PORT: (bytes written including the terminating NUL, 0 on ill-formed input).

//! UTF-32 to UTF-8 conversion and UTF-8 validation.

use crate::utils::is_surrogate;

/// Encode `unichar` as UTF-8 into `buffer` followed by a NUL byte.
/// Returns the number of bytes written including the NUL, or 0 on failure.
pub fn utf32_to_utf8(unichar: u32, buffer: &mut [u8; 7]) -> i32 {
    let length: usize;
    let head: u8;

    if unichar <= 0x007f {
        buffer[0] = unichar as u8;
        buffer[1] = 0;
        return 2;
    } else if unichar <= 0x07FF {
        length = 2;
        head = 0xc0;
    }
    // Handle surrogates
    else if is_surrogate(unichar) {
        buffer[0] = 0;
        return 0;
    } else if unichar <= 0xffff {
        length = 3;
        head = 0xe0;
    } else if unichar <= 0x10ffff {
        length = 4;
        head = 0xf0;
    } else {
        buffer[0] = 0;
        return 0;
    }

    let mut shift = 0;
    let mut count = length - 1;
    while count > 0 {
        buffer[count] = (0x80 | ((unichar >> shift) & 0x3f)) as u8;
        count -= 1;
        shift += 6;
    }
    buffer[0] = (u32::from(head) | ((unichar >> shift) & 0x3f)) as u8;
    buffer[length] = 0;
    (length + 1) as i32
}

/// Convenience over `utf32_to_utf8`: the encoded bytes without the NUL, empty on failure.
pub fn utf32_to_utf8_string(unichar: u32) -> String {
    char::from_u32(unichar)
        .map(String::from)
        .unwrap_or_default()
}

/// Validate UTF-8 per the Unicode Standard Version 6.2, Table 3.7.
pub fn is_valid_utf8(s: &[u8]) -> bool {
    let len = s.len();
    let mut i = 0;
    let mut tail_bytes: usize;

    while i < len {
        if s[i] <= 0x7F {
            tail_bytes = 0;
        } else if (0xC2..=0xDF).contains(&s[i]) {
            tail_bytes = 1;
        } else if s[i] == 0xE0 {
            i += 1;
            if i >= len || !(0xA0..=0xBF).contains(&s[i]) {
                return false;
            }
            tail_bytes = 1;
        } else if (0xE1..=0xEC).contains(&s[i]) {
            tail_bytes = 2;
        } else if s[i] == 0xED {
            i += 1;
            if i >= len || !(0x80..=0x9F).contains(&s[i]) {
                return false;
            }
            tail_bytes = 1;
        } else if (0xEE..=0xEF).contains(&s[i]) {
            tail_bytes = 2;
        } else if s[i] == 0xF0 {
            i += 1;
            if i >= len || !(0x90..=0xBF).contains(&s[i]) {
                return false;
            }
            tail_bytes = 2;
        } else if (0xF1..=0xF3).contains(&s[i]) {
            tail_bytes = 3;
        } else if s[i] == 0xF4 {
            i += 1;
            if i >= len || !(0x80..=0x8F).contains(&s[i]) {
                return false;
            }
            tail_bytes = 2;
        } else {
            return false;
        }

        i += 1;

        while i < len && tail_bytes > 0 && (0x80..=0xBF).contains(&s[i]) {
            i += 1;
            tail_bytes -= 1;
        }

        if tail_bytes != 0 {
            return false;
        }
    }

    true
}
