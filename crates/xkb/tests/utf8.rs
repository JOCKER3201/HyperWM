// Ported from libxkbcommon 1.13.2 (MIT):
//   test/utf8.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// Copyright © 2014 Ran Benita <ran234@gmail.com>
// SPDX-License-Identifier: MIT
//
// PORT: `VALID(lit)`/`INVALID(lit)` are `check(true|false, lit)` on byte strings; adjacent C
// PORT: string literals are joined with Rust's `\` line continuation.

use hyperwm_xkb::utf8::{is_valid_utf8, utf32_to_utf8};
use hyperwm_xkb::utf8_decoding::{INVALID_UTF8_CODE_POINT, utf8_next_code_point};
use hyperwm_xkb::utils::is_surrogate;

fn check(valid: bool, lit: &[u8]) {
    assert_eq!(is_valid_utf8(lit), valid, "{lit:x?}");
}

#[test]
fn test_is_valid_utf8() {
    // Mostly taken from:
    // https://www.cl.cam.ac.uk/~mgk25/ucs/examples/UTF-8-test.txt

    check(true, b"ascii");
    check(true, b"\xCE\xBA\xE1\xBD\xB9\xCF\x83\xCE\xBC\xCE\xB5");

    check(true, b"");
    check(true, b"\x00");
    check(true, b"\x00\x00");

    check(true, b"\x50");
    check(true, b"\xC2\x80");
    check(true, b"\xE0\xA0\x80");
    check(true, b"\xF0\x90\x80\x80");

    check(false, b"\xF8\x88\x80\x80\x80");
    check(false, b"\xFC\x84\x80\x80\x80\x80");

    check(true, b"\x7F");
    check(true, b"\xDF\xBF");
    check(true, b"\xEF\xBF\xBF");
    // VALID("\xF7\xBF\xBF\xBF");

    check(false, b"\xFB\xBF\xBF\xBF\xBF");
    check(false, b"\xFD\xBFxBF\xBF\xBF");

    check(true, b"\xED\x9F\xBF");
    check(true, b"\xEE\x80\x80");
    check(true, b"\xEF\xBF\xBD");
    check(true, b"\xF4\x8F\xBF\xBF");
    // VALID("\xF4\x90\x80\x80");

    check(false, b"\x80");
    check(false, b"\xBF");
    check(false, b"\x80\xBF");
    check(false, b"\x80\xBF\x80");
    check(false, b"\x80\xBF\x80\xBF");
    check(false, b"\x80\xBF\x80\xBF\x80");
    check(false, b"\x80\xBF\x80\xBF\x80\xBF");
    check(false, b"\x80\xBF\x80\xBF\x80\xBF\x80");
    check(
        false,
        b"\x80\x81\x82\x83\x84\x85\x86\x87\x88\x89\x8A\x8B\x8C\x8D\x8E\x8F\
            \x90\x91\x92\x93\x94\x95\x96\x97\x98\x99\x9A\x9B\x9C\x9D\x9E\x9F\
            \xA0\xA1\xA2\xA3\xA4\xA5\xA6\xA7\xA8\xA9\xAA\xAB\xAC\xAD\xAE\xAF\
            \xB0\xB1\xB2\xB3\xB4\xB5\xB6\xB7\xB8\xB9\xBA\xBB\xBC\xBD\xBE\xBF",
    );

    check(
        false,
        b"\xC0 \xC1 \xC2 \xC3 \xC4 \xC5 \xC6 \xC7 \xC8 \xC9 \xCA \xCB \xCC \
            \xCD \xCE \xCF \
            \xD0 \xD1 \xD2 \xD3 \xD4 \xD5 \xD6 \xD7 \xD8 \xD9 \xDA \xDB \xDD \
            \xDD \xDE \xDF ",
    );
    check(false, b"\xF0 \xF1 \xF2 \xF3 \xF4 \xF5 \xF6 \xF7 ");
    check(false, b"\xF8 \xF9 \xFA \xFB ");
    check(false, b"\xFC \xFD ");

    check(false, b"\xC0");
    check(false, b"\xE0\x80");
    check(false, b"\xF0\x80\x80");
    check(false, b"\xF8\x80\x80\x80");
    check(false, b"\xFC\x80\x80\x80\x80");
    check(false, b"\xDF");
    check(false, b"\xEF\xBF");
    check(false, b"\xF7\xBF\xBF");
    check(false, b"\xFB\xBF\xBF\xBF");
    check(false, b"\xFD\xBF\xBF\xBF\xBF");

    check(
        false,
        b"\xC0\xE0\x80\xF0\x80\x80\xF8\x80\x80\x80\xFC\x80\x80\x80\x80\
            \xDF\xEF\xBF\xF7\xBF\xBF\xFB\xBF\xBF\xBF\xFD\xBF\xBF\xBF\xBF",
    );

    check(false, b"\xFE");
    check(false, b"\xFF");
    check(false, b"\xFE\xFE\xFF\xFF");

    check(false, b"\xC0\xAF");
    check(false, b"\xE0\x80\xAF");
    check(false, b"\xF0\x80\x80\xAF");
    check(false, b"\xF8\x80\x80\x80\xAF");
    check(false, b"\xFC\x80\x80\x80\x80\xAF");

    check(false, b"\xC1\xBF");
    check(false, b"\xE0\x9F\xBF");
    check(false, b"\xF0\x8F\xBF\xBF");
    check(false, b"\xF8\x87\xBF\xBF\xBF");
    check(false, b"\xFC\x83\xBF\xBF\xBF\xBF");

    check(false, b"\xC0\x80");
    check(false, b"\xE0\x80\x80");
    check(false, b"\xF0\x80\x80\x80");
    check(false, b"\xF8\x80\x80\x80\x80");
    check(false, b"\xFC\x80\x80\x80\x80\x80");

    check(false, b"\xED\xA0\x80");
    check(false, b"\xED\xAD\xBF");
    check(false, b"\xED\xAE\x80");
    check(false, b"\xED\xAF\xBF");
    check(false, b"\xED\xB0\x80");
    check(false, b"\xED\xBE\x80");
    check(false, b"\xED\xBF\xBF");

    check(false, b"\xED\xA0\x80\xED\xB0\x80");
    check(false, b"\xED\xA0\x80\xED\xBF\xBF");
    check(false, b"\xED\xAD\xBF\xED\xB0\x80");
    check(false, b"\xED\xAD\xBF\xED\xBF\xBF");
    check(false, b"\xED\xAE\x80\xED\xB0\x80");
    check(false, b"\xED\xAE\x80\xED\xBF\xBF");
    check(false, b"\xED\xAF\xBF\xED\xB0\x80");
    check(false, b"\xED\xAF\xBF\xED\xBF\xBF");

    // INVALID("\xEF\xBF\xBE");
    // INVALID("\xEF\xBF\xBF");
}

fn check_utf32_to_utf8(unichar: u32, expected_length: i32, expected: &[u8]) {
    let mut buffer = [0u8; 7];
    let length = utf32_to_utf8(unichar, &mut buffer);
    assert_eq!(length, expected_length);
    let end = buffer.iter().position(|&b| b == 0).unwrap();
    assert_eq!(&buffer[..end], expected);
}

#[test]
fn test_utf32_to_utf8() {
    check_utf32_to_utf8(0x0, 2, b"");
    check_utf32_to_utf8(0x40, 2, b"\x40");
    check_utf32_to_utf8(0xA1, 3, b"\xc2\xa1");
    check_utf32_to_utf8(0x2701, 4, b"\xe2\x9c\x81");
    check_utf32_to_utf8(0xd800, 0, b""); // Unicode surrogates
    check_utf32_to_utf8(0xdfff, 0, b""); // Unicode surrogates
    check_utf32_to_utf8(0x1f004, 5, b"\xf0\x9f\x80\x84");
    check_utf32_to_utf8(0x110000, 0, b"");
    check_utf32_to_utf8(0xffffffff, 0, b"");
}

/// Check roundtrip UTF-32 → UTF-8 → UTF-32
#[test]
fn test_utf8_to_utf32() {
    let mut buffer = [0u8; 7];
    for cp in 0..0x10ffff_u32 {
        let length = utf32_to_utf8(cp, &mut buffer) - 1;
        // Check surrogates
        if is_surrogate(cp) {
            assert_eq!(length, -1);
        } else {
            assert!(length > 0);
            let mut length2 = 0usize;
            let cp2 = utf8_next_code_point(&buffer[..length as usize], &mut length2);
            assert!(cp2 != INVALID_UTF8_CODE_POINT && cp2 == cp && length2 == length as usize);
        }
    }
}
