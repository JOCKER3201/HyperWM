// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/escape.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the input is a `&str` and the result a `String` (no allocation failure).

//! Escaping of UTF-8 string literals for Compose files.

use crate::utils::is_xdigit;

/// Ad-hoc escaping for UTF-8 string
///
/// Note that it only escapes the strict minimum to get a valid Compose file.
/// It also escapes hexadecimal digits after an hexadecimal escape. This is not
/// strictly needed by the current implementation: "\x0abcg" parses as "␊bcg",
/// but better be cautious than sorry and produce "\x0a\x62\x63g" instead.
/// In the latter string there is no ambiguity and no need to know the maximum
/// number of digits supported by the escape sequence.
pub fn escape_utf8_string_literal(from: &str) -> String {
    let from = from.as_bytes();
    let length = from.len();
    // Longest escape is converting ASCII character to "\xNN"
    let mut to: Vec<u8> = Vec::with_capacity(4 * length + 1);

    let mut previous_is_hex_escape = false;
    let mut f = 0;
    while f < length {
        let c = from[f];
        if c < 0x80 {
            // ASCII
            if c <= 0x10 || c == 0x7f || (is_xdigit(c) && previous_is_hex_escape) {
                // Control character or
                // hexadecimal digit following an hexadecimal escape
                to.extend_from_slice(format!("\\x{c:02x}").as_bytes());
                previous_is_hex_escape = true;
            } else if c == b'"' || c == b'\\' {
                // Quote and backslash
                to.push(b'\\');
                to.push(c);
                previous_is_hex_escape = false;
            } else {
                // Other characters
                to.push(c);
                previous_is_hex_escape = false;
            }
            f += 1;
            continue;
        }
        // Test next byte for the next Unicode codepoint's bytes count
        let nbytes = if c < 0xe0 {
            2
        } else if c < 0xf0 {
            3
        } else {
            4
        };
        to.extend_from_slice(&from[f..f + nbytes]);
        f += nbytes;
        previous_is_hex_escape = false;
    }
    // The input is valid UTF-8 and only whole code points were copied.
    String::from_utf8(to).unwrap_or_default()
}
