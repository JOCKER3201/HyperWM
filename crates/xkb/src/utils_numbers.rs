// Ported from libxkbcommon 1.13.2 (MIT):
//   src/utils-numbers.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the MAKE_PARSE_*_TO macros are expanded by hand; input is a byte slice (the length
// PORT: argument is the slice length). The return value is the number of parsed bytes, or -1
// PORT: when the number does not fit, as upstream.

//! Decimal and hexadecimal number parsing.

use crate::utils::is_xdigit;

macro_rules! make_parse_dec_to {
    ($name:ident, $ty:ty) => {
        /// Parse decimal digits; returns the count of parsed bytes, or -1 on overflow.
        pub fn $name(s: &[u8], out: &mut $ty) -> i32 {
            let max = <$ty>::MAX;
            let mut result: $ty = 0;
            let mut i = 0;
            while i < s.len()
                && s[i].wrapping_sub(b'0') < 10
                && result <= max / 10
                && result * 10 <= max - <$ty>::from(s[i].wrapping_sub(b'0'))
            {
                result = result * 10 + <$ty>::from(s[i] - b'0');
                i += 1;
            }
            *out = result;
            // Check if there is more to parse
            if i >= s.len() || s[i].wrapping_sub(b'0') >= 10 {
                i as i32
            } else {
                -1
            }
        }
    };
}

make_parse_dec_to!(parse_dec_to_uint32_t, u32);
make_parse_dec_to!(parse_dec_to_uint64_t, u64);

#[inline]
fn hex_digit(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => 0xff,
    }
}

macro_rules! make_parse_hex_to {
    ($name:ident, $ty:ty) => {
        /// Parse hexadecimal digits; returns the count of parsed bytes, or -1 on overflow.
        pub fn $name(s: &[u8], out: &mut $ty) -> i32 {
            let max = <$ty>::MAX;
            let mut result: $ty = 0;
            let mut i = 0;
            while i < s.len() && hex_digit(s[i]) < 16 && result <= (max >> 4) {
                result = result * 16 + <$ty>::from(hex_digit(s[i]));
                i += 1;
            }
            *out = result;
            // Check if there is more to parse
            if i >= s.len() || !is_xdigit(s[i]) {
                i as i32
            } else {
                -1
            }
        }
    };
}

make_parse_hex_to!(parse_hex_to_uint32_t, u32);
make_parse_hex_to!(parse_hex_to_uint64_t, u64);

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from test/utils.c (test_parse_dec_to_uint, test_parse_hex_to_uint) in spirit:
    // the same boundary cases.
    #[test]
    fn utils_numbers_parse_dec() {
        let mut v32 = 0u32;
        assert_eq!(parse_dec_to_uint32_t(b"", &mut v32), 0);
        assert_eq!(parse_dec_to_uint32_t(b"0", &mut v32), 1);
        assert_eq!(v32, 0);
        assert_eq!(parse_dec_to_uint32_t(b"123x", &mut v32), 3);
        assert_eq!(v32, 123);
        assert_eq!(parse_dec_to_uint32_t(b"4294967295", &mut v32), 10);
        assert_eq!(v32, u32::MAX);
        assert_eq!(parse_dec_to_uint32_t(b"4294967296", &mut v32), -1);
        let mut v64 = 0u64;
        assert_eq!(parse_dec_to_uint64_t(b"18446744073709551615", &mut v64), 20);
        assert_eq!(v64, u64::MAX);
        assert_eq!(parse_dec_to_uint64_t(b"18446744073709551616", &mut v64), -1);
    }

    #[test]
    fn utils_numbers_parse_hex() {
        let mut v32 = 0u32;
        assert_eq!(parse_hex_to_uint32_t(b"fF", &mut v32), 2);
        assert_eq!(v32, 0xff);
        assert_eq!(parse_hex_to_uint32_t(b"ffffffff", &mut v32), 8);
        assert_eq!(v32, u32::MAX);
        assert_eq!(parse_hex_to_uint32_t(b"100000000", &mut v32), -1);
        assert_eq!(parse_hex_to_uint32_t(b"12g", &mut v32), 2);
        assert_eq!(v32, 0x12);
        let mut v64 = 0u64;
        assert_eq!(parse_hex_to_uint64_t(b"ffffffffffffffff", &mut v64), 16);
        assert_eq!(parse_hex_to_uint64_t(b"10000000000000000", &mut v64), -1);
    }
}
