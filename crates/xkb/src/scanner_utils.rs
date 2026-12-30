// Ported from libxkbcommon 1.13.2 (MIT):
//   src/scanner-utils.h
//   src/scanner-utils.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the scanner borrows its input as a byte slice; `struct sval` is `Sval<'a>` (a sub-slice).
// PORT: `void *priv` is dropped: owners keep their state next to the scanner.
// PORT: the scanner_* log macros take Rust format strings; they append the trailing "\n".
// PORT: `scanner_lit` is `scanner_str` with a byte-string literal.

//! Low-level scanner shared by the keymap, rules and Compose parsers.

use std::rc::Rc;

use crate::context::Context;
use crate::messages_codes::XKB_ERROR_INVALID_FILE_ENCODING;
use crate::utf8::utf32_to_utf8;
use crate::utils::{is_ascii, is_xdigit, istrncmp};
use crate::utils_numbers::{parse_dec_to_uint64_t, parse_hex_to_uint32_t, parse_hex_to_uint64_t};

/// A string view into the scanned input (`struct sval`).
pub type Sval<'a> = &'a [u8];

#[inline]
pub fn svaleq(s1: Sval<'_>, s2: Sval<'_>) -> bool {
    s1 == s2
}

#[inline]
pub fn isvaleq(s1: Sval<'_>, s2: Sval<'_>) -> bool {
    s1.len() == s2.len() && istrncmp(s1, s2, s1.len()) == 0
}

#[inline]
pub fn svaleq_prefix(s1: Sval<'_>, s2: Sval<'_>) -> bool {
    s2.starts_with(s1)
}

/// `struct scanner_loc`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScannerLoc {
    pub line: usize,
    pub column: usize,
}

/// Size of the scanner's internal buffer.
pub const SCANNER_BUF_SIZE: usize = 1024;

/// `struct scanner`.
pub struct Scanner<'a> {
    pub s: &'a [u8],
    pub pos: usize,
    pub len: usize,
    /// Internal buffer.
    /// Since this is used to handle paths that are possibly absolute, in theory
    /// we should size it to PATH_MAX. However it is very unlikely to reach such
    /// long paths in our context.
    pub buf: [u8; SCANNER_BUF_SIZE],
    pub buf_pos: usize,
    /// The position of the start of the current token.
    pub token_pos: usize,
    /// Cached values used by scanner_token_location.
    pub cached_pos: usize,
    pub cached_loc: ScannerLoc,
    pub file_name: String,
    pub ctx: Rc<Context>,
}

/// `scanner_log_with_code(scanner, level, verbosity, id, fmt, ...)`: prefixes
/// `file:line:column: ` and appends a newline.
#[macro_export]
macro_rules! scanner_log_with_code {
    ($scanner:expr, $level:expr, $verbosity:expr, $id:expr, $fmt:literal $($arg:tt)*) => {{
        let loc = $crate::scanner_utils::scanner_token_location(&mut $scanner);
        $crate::xkb_log_with_code!(
            $scanner.ctx, $level, $verbosity, $id,
            concat!("{}:{}:{}: ", $fmt, "\n"),
            $scanner.file_name, loc.line, loc.column $($arg)*
        )
    }};
}

/// `scanner_err(scanner, id, fmt, ...)`.
#[macro_export]
macro_rules! scanner_err {
    ($scanner:expr, $id:expr, $($arg:tt)+) => {
        $crate::scanner_log_with_code!($scanner, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_ERROR,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `scanner_warn(scanner, id, fmt, ...)`.
#[macro_export]
macro_rules! scanner_warn {
    ($scanner:expr, $id:expr, $($arg:tt)+) => {
        $crate::scanner_log_with_code!($scanner, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_WARNING,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `scanner_vrb(scanner, verbosity, id, fmt, ...)`.
#[macro_export]
macro_rules! scanner_vrb {
    ($scanner:expr, $verbosity:expr, $id:expr, $($arg:tt)+) => {
        $crate::scanner_log_with_code!($scanner, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_WARNING,
            $verbosity, $id, $($arg)+)
    };
}

impl<'a> Scanner<'a> {
    /// `scanner_init`.
    pub fn new(ctx: &Rc<Context>, string: &'a [u8], file_name: &str) -> Self {
        Self {
            s: string,
            len: string.len(),
            pos: 0,
            buf: [0; SCANNER_BUF_SIZE],
            buf_pos: 0,
            token_pos: 0,
            cached_pos: 0,
            cached_loc: ScannerLoc { line: 1, column: 1 },
            file_name: file_name.to_owned(),
            ctx: ctx.clone(),
        }
    }

    /// The content of the internal buffer (`s->buf`, `s->buf_pos`).
    pub fn buf_bytes(&self) -> &[u8] {
        &self.buf[..self.buf_pos]
    }
}

/// `scanner_init`.
pub fn scanner_init<'a>(ctx: &Rc<Context>, string: &'a [u8], file_name: &str) -> Scanner<'a> {
    Scanner::new(ctx, string, file_name)
}

#[inline]
pub fn scanner_peek(s: &Scanner<'_>) -> u8 {
    if s.pos >= s.len {
        return 0;
    }
    s.s[s.pos]
}

#[inline]
pub fn scanner_eof(s: &Scanner<'_>) -> bool {
    s.pos >= s.len
}

#[inline]
pub fn scanner_eol(s: &Scanner<'_>) -> bool {
    scanner_peek(s) == b'\n'
}

#[inline]
pub fn scanner_skip_to_eol(s: &mut Scanner<'_>) {
    s.pos = match s.s[s.pos..s.len].iter().position(|&c| c == b'\n') {
        Some(off) => s.pos + off,
        None => s.len,
    };
}

#[inline]
pub fn scanner_next(s: &mut Scanner<'_>) -> u8 {
    if scanner_eof(s) {
        return 0;
    }
    let c = s.s[s.pos];
    s.pos += 1;
    c
}

#[inline]
pub fn scanner_chr(s: &mut Scanner<'_>, ch: u8) -> bool {
    if scanner_peek(s) != ch {
        return false;
    }
    s.pos += 1;
    true
}

#[inline]
pub fn scanner_str(s: &mut Scanner<'_>, string: &[u8]) -> bool {
    let len = string.len();
    if s.len - s.pos < len {
        return false;
    }
    if &s.s[s.pos..s.pos + len] != string {
        return false;
    }
    s.pos += len;
    true
}

/// `scanner_lit(s, literal)`.
#[inline]
pub fn scanner_lit(s: &mut Scanner<'_>, literal: &[u8]) -> bool {
    scanner_str(s, literal)
}

#[inline]
pub fn scanner_buf_append(s: &mut Scanner<'_>, ch: u8) -> bool {
    if s.buf_pos + 1 >= SCANNER_BUF_SIZE {
        return false;
    }
    s.buf[s.buf_pos] = ch;
    s.buf_pos += 1;
    true
}

#[inline]
pub fn scanner_buf_appends(s: &mut Scanner<'_>, str_: &[u8]) -> bool {
    // snprintf needs room for the NUL terminator.
    if str_.len() >= SCANNER_BUF_SIZE - s.buf_pos {
        return false;
    }
    s.buf[s.buf_pos..s.buf_pos + str_.len()].copy_from_slice(str_);
    s.buf_pos += str_.len();
    s.buf[s.buf_pos] = 0;
    true
}

#[inline]
pub fn scanner_buf_appends_code_point(s: &mut Scanner<'_>, c: u32) -> bool {
    // Up to 4 bytes + NULL
    if s.buf_pos + 5 <= SCANNER_BUF_SIZE {
        let mut tmp = [0u8; 7];
        let mut count = utf32_to_utf8(c, &mut tmp);
        if count == 0 {
            // Handle encoding failure with U+FFFD REPLACEMENT CHARACTER
            count = utf32_to_utf8(0xfffd, &mut tmp);
        }
        if count == 0 {
            return false;
        }
        // `count` counts the NULL byte
        let n = count as usize;
        s.buf[s.buf_pos..s.buf_pos + n].copy_from_slice(&tmp[..n]);
        s.buf_pos += n - 1;
        true
    } else {
        false
    }
}

#[inline]
pub fn scanner_oct(s: &mut Scanner<'_>, out: &mut u8) -> bool {
    let mut i: u8 = 0;
    let mut c: u8 = 0;
    while (b'0'..=b'7').contains(&scanner_peek(s)) && i < 4 {
        // Test overflow
        if c < 0o40 {
            c = c * 8 + scanner_next(s) - b'0';
        } else {
            // Consume valid digit, but mark result as invalid
            scanner_next(s);
            *out = c;
            return false;
        }
        i += 1;
    }
    *out = c;
    i > 0
}

#[inline]
pub fn scanner_hex(s: &mut Scanner<'_>, out: &mut u8) -> bool {
    let mut i: u8 = 0;
    *out = 0;
    while is_xdigit(scanner_peek(s)) && i < 2 {
        let c = scanner_next(s);
        let offset = if c.is_ascii_digit() {
            b'0'
        } else if (b'a'..=b'f').contains(&c) {
            b'a' - 10
        } else {
            b'A' - 10
        };
        *out = out.wrapping_mul(16).wrapping_add(c - offset);
        i += 1;
    }
    i > 0
}

/// Parse a positive decimal integer; returns the count of parsed bytes, or -1 on overflow.
#[inline]
pub fn scanner_dec_int64(s: &mut Scanner<'_>, out: &mut i64) -> i32 {
    let mut val: u64 = 0;
    let count = parse_dec_to_uint64_t(&s.s[s.pos..s.len], &mut val);
    if count > 0 {
        // NOTE: Since the sign is handled as a token, we parse only *positive*
        //       values here. So that means that *we cannot parse INT64_MIN*,
        //       because abs(INT64_MIN) > INT64_MAX. But we use 64-bit integers
        //       only to avoid under/overflow in expressions: we do not use
        //       64-bit integers in the keymap, only up to 32 bits. So we expect
        //       to parse only 32 bits integers in realistic keymap files and
        //       the limitation should not be an issue.
        if val > i64::MAX as u64 {
            return -1;
        }
        s.pos += count as usize;
        *out = val as i64;
    }
    count
}

/// Parse a positive hexadecimal integer; returns the count of parsed bytes, or -1 on overflow.
#[inline]
pub fn scanner_hex_int64(s: &mut Scanner<'_>, out: &mut i64) -> i32 {
    let mut val: u64 = 0;
    let count = parse_hex_to_uint64_t(&s.s[s.pos..s.len], &mut val);
    if count > 0 {
        // See comment in `scanner_dec_int64()` above
        if val > i64::MAX as u64 {
            return -1;
        }
        s.pos += count as usize;
        *out = val as i64;
    }
    count
}

#[inline]
pub fn scanner_unicode_code_point(s: &mut Scanner<'_>, out: &mut u32) -> bool {
    if !scanner_chr(s, b'{') {
        return false;
    }

    let mut cp: u32 = 0;
    let count = parse_hex_to_uint32_t(&s.s[s.pos..s.len], &mut cp);
    if count > 0 {
        s.pos += count as usize;
    }

    // Try to consume everything within the string until the next `}`
    let last_valid = s.pos;
    while !scanner_eof(s) && !scanner_eol(s) && scanner_peek(s) != b'"' && scanner_peek(s) != b'}' {
        scanner_next(s);
    }

    if scanner_chr(s, b'}') {
        // End of the escape sequence; code point may be invalid
        *out = cp;
        return count > 0 && s.pos == last_valid + 1 && cp <= 0x10ffff;
    }

    // No closing `}` within the string: rollback to last valid position
    s.pos = last_valid;
    false
}

#[inline]
pub fn scanner_check_supported_char_encoding(scanner: &mut Scanner<'_>) -> bool {
    // Skip UTF-8 encoded BOM (U+FEFF)
    // See: https://www.unicode.org/faq/utf_bom.html#bom5
    if scanner_str(scanner, b"\xef\xbb\xbf") || scanner.len < 2 {
        // Assume UTF-8 encoding or trivial short input
        return true;
    }

    // Early detection of wrong file encoding, e.g. UTF-16 or UTF-32
    if scanner.s[0] == 0 || scanner.s[1] == 0 {
        scanner_err!(
            *scanner,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "unexpected NULL character."
        );
        return false;
    }
    // Enforce the first character to be ASCII.
    // See the note before the use of this function, that explains the relevant
    // parts of the grammars of rules, keymap components and Compose.
    if !is_ascii(scanner.s[0]) {
        scanner_err!(
            *scanner,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "unexpected non-ASCII character."
        );
        return false;
    }

    true
}

/// `scanner_token_location`.
pub fn scanner_token_location(s: &mut Scanner<'_>) -> ScannerLoc {
    // The following article and accompying code compares some algorithms:
    // https://lemire.me/blog/2017/02/14/how-fast-can-you-count-lines/
    // https://github.com/lemire/Code-used-on-Daniel-Lemire-s-blog/blob/master/2017/02/14/newlines.c
    // This is the fastest portable one for me, and it's simple.
    //
    // To avoid rescanning on each call, cache the previously found position
    // and start from that on the next call. This is effective as long as the
    // tokens go forward.
    let mut line_pos = 0;

    if s.cached_pos > s.token_pos {
        s.cached_pos = 0;
        s.cached_loc.line = 1;
        s.cached_loc.column = 1;
    }

    let mut line = s.cached_loc.line;

    for (off, &c) in s.s[s.cached_pos..s.token_pos].iter().enumerate() {
        if c == b'\n' {
            line += 1;
            line_pos = s.cached_pos + off + 1;
        }
    }

    let column = if line == s.cached_loc.line {
        s.cached_loc.column + (s.token_pos - s.cached_pos)
    } else {
        s.token_pos - line_pos + 1
    };

    let loc = ScannerLoc { line, column };
    s.cached_pos = s.token_pos;
    s.cached_loc = loc;
    loc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::xkb_context_new;
    use crate::xkbcommon::xkbcommon::XKB_CONTEXT_NO_DEFAULT_INCLUDES;

    #[test]
    fn scanner_utils_basic() {
        let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
        let input = b"ab\ncd 0x1F 077 \\u{41}";
        let mut s = Scanner::new(&ctx, input, "test");
        assert!(scanner_check_supported_char_encoding(&mut s));
        assert_eq!(scanner_peek(&s), b'a');
        assert!(scanner_lit(&mut s, b"ab"));
        assert!(scanner_eol(&s));
        assert_eq!(scanner_next(&mut s), b'\n');
        s.token_pos = s.pos;
        assert_eq!(
            scanner_token_location(&mut s),
            ScannerLoc { line: 2, column: 1 }
        );
        assert!(scanner_chr(&mut s, b'c'));
        assert!(!scanner_chr(&mut s, b'x'));
        s.token_pos = s.pos;
        assert_eq!(
            scanner_token_location(&mut s),
            ScannerLoc { line: 2, column: 2 }
        );
        scanner_next(&mut s);
        scanner_next(&mut s);
        assert!(scanner_lit(&mut s, b"0x"));
        let mut v = 0i64;
        assert_eq!(scanner_hex_int64(&mut s, &mut v), 2);
        assert_eq!(v, 0x1f);
        scanner_next(&mut s);
        let mut o = 0u8;
        assert!(scanner_oct(&mut s, &mut o));
        assert_eq!(o, 0o77);
        scanner_next(&mut s);
        assert!(scanner_lit(&mut s, b"\\u"));
        let mut cp = 0u32;
        assert!(scanner_unicode_code_point(&mut s, &mut cp));
        assert_eq!(cp, 0x41);
        assert!(scanner_eof(&s));
        assert_eq!(scanner_next(&mut s), 0);
    }

    #[test]
    fn scanner_utils_buffer() {
        let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
        let mut s = Scanner::new(&ctx, b"", "test");
        assert!(scanner_buf_append(&mut s, b'x'));
        assert!(scanner_buf_appends(&mut s, b"yz"));
        assert!(scanner_buf_appends_code_point(&mut s, 0xe9));
        assert!(scanner_buf_appends_code_point(&mut s, 0xd800));
        assert_eq!(s.buf_bytes(), "xyzé\u{fffd}".as_bytes());
        let mut d = 0i64;
        let mut s2 = Scanner::new(&ctx, b"99999999999999999999", "test");
        assert_eq!(scanner_dec_int64(&mut s2, &mut d), -1);
    }

    #[test]
    fn scanner_utils_encoding() {
        let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
        crate::context::xkb_context_set_log_level(
            &ctx,
            crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_CRITICAL,
        );
        let mut s = Scanner::new(&ctx, b"a\0b", "test");
        assert!(!scanner_check_supported_char_encoding(&mut s));
        let mut s = Scanner::new(&ctx, "éa".as_bytes(), "test");
        assert!(!scanner_check_supported_char_encoding(&mut s));
        let mut s = Scanner::new(&ctx, b"\xef\xbb\xbfx", "test");
        assert!(scanner_check_supported_char_encoding(&mut s));
        assert_eq!(s.pos, 3);
    }
}
