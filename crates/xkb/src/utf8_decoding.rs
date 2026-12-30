// Ported from libxkbcommon 1.13.2 (MIT):
//   src/utf8-decoding.h
//   src/utf8-decoding.c
// See LICENSES/libxkbcommon-MIT.txt.

//! Decoding of single UTF-8 code points.

use crate::utils::is_surrogate;

/// Returned by `utf8_next_code_point` on invalid input.
pub const INVALID_UTF8_CODE_POINT: u32 = u32::MAX;

/// Sequence length of a UTF-8 sequence from its leading byte (0 when invalid).
pub fn utf8_sequence_length(s: &[u8]) -> u8 {
    match s.first().copied().unwrap_or(0) {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 0,
    }
}

/// Decode the next code point of `s` (`max_size` is `s.len()`); stores the number of
/// consumed bytes in `size_out` (0 on error).
pub fn utf8_next_code_point(s: &[u8], size_out: &mut usize) -> u32 {
    let max_size = s.len();
    let len = utf8_sequence_length(s) as usize;
    *size_out = 0;

    if max_size == 0 || len > max_size {
        return INVALID_UTF8_CODE_POINT;
    }

    // Handle leading byte
    let mut cp = match len {
        1 => {
            *size_out = 1;
            return u32::from(s[0]);
        }
        2 => u32::from(s[0]) & 0x1f,
        3 => u32::from(s[0]) & 0x0f,
        4 => u32::from(s[0]) & 0x07,
        _ => return INVALID_UTF8_CODE_POINT,
    };

    // Process remaining bytes of the UTF-8 sequence
    for &b in &s[1..len] {
        if (u32::from(b) & 0xc0) != 0x80 {
            return INVALID_UTF8_CODE_POINT;
        }
        cp <<= 6;
        cp |= u32::from(b) & 0x3f;
    }

    // Check surrogates
    if is_surrogate(cp) {
        return INVALID_UTF8_CODE_POINT;
    }

    *size_out = len;
    cp
}
