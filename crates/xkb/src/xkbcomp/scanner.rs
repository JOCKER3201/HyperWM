// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/scanner.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `YYSTYPE` is the enum `YyStype`; string literals are byte vectors (truncated at the
// PORT: first NUL, as `strdup` would). XkbParseStringInit returns the scanner.

//! The keymap scanner (lexer).

use std::fs::File;
use std::rc::Rc;

use crate::atom::Atom;
use crate::context::{Context, xkb_atom_intern};
use crate::messages_codes::{
    XKB_ERROR_INVALID_FILE_ENCODING, XKB_ERROR_MALFORMED_NUMBER_LITERAL, XKB_LOG_MESSAGE_NO_ID,
    XKB_WARNING_INVALID_ESCAPE_SEQUENCE, XKB_WARNING_INVALID_UNICODE_ESCAPE_SEQUENCE,
    XKB_WARNING_UNKNOWN_CHAR_ESCAPE_SEQUENCE,
};
use crate::scanner_utils::*;
use crate::utils::{is_alnum, is_alpha, is_graph, is_space, is_valid_char, map_file};
use crate::xkbcomp::ast::XkbFile;
use crate::xkbcomp::keywords::keyword_to_token;
use crate::xkbcomp::parser::*;

pub const DECIMAL_SEPARATOR: u8 = b'.';

/// The semantic value of a token (`YYSTYPE` as produced by the lexer).
#[derive(Clone, Debug, Default)]
pub enum YyStype<'a> {
    #[default]
    None,
    Num(i64),
    Str(Vec<u8>),
    Sval(Sval<'a>),
    Atom(Atom),
}

fn number(s: &mut Scanner<'_>, out: &mut i64, out_tok: &mut i32) -> bool {
    if scanner_lit(s, b"0x") {
        match scanner_hex_int64(s, out) {
            -1 => {
                *out_tok = ERROR_TOK;
                true
            }
            0 => false,
            _ => {
                *out_tok = INTEGER;
                true
            }
        }
    } else {
        let mut is_digit = false;
        match scanner_dec_int64(s, out) {
            -1 => {
                *out_tok = ERROR_TOK;
                return true;
            }
            0 => return false,
            1 => is_digit = true,
            _ => {}
        }
        if scanner_chr(s, DECIMAL_SEPARATOR) {
            // Since the parser does not use floats, we do not care of the
            // actual floating-point number value: we just need to ensure that
            // the syntax is correct. So just truncate it!
            let mut dec = 0i64;
            if scanner_dec_int64(s, &mut dec) < 0 {
                *out_tok = ERROR_TOK;
                return true;
            }
            *out_tok = FLOAT;
        } else if is_digit {
            *out_tok = DECIMAL_DIGIT;
        } else {
            *out_tok = INTEGER;
        }
        true
    }
}

/// `_xkbcommon_lex`.
pub fn _xkbcommon_lex<'a>(yylval: &mut YyStype<'a>, s: &mut Scanner<'a>) -> i32 {
    loop {
        // Skip spaces.
        while is_space(scanner_peek(s)) {
            scanner_next(s);
        }

        // Skip U+200E LEFT-TO-RIGHT MARK and U+200F RIGHT-TO-LEFT MARK, assuming
        // UTF-8 encoding. These Unicode code points are useful for forcing the text
        // directionality when displaying/editing an XKB file.
        if scanner_lit(s, "\u{200E}".as_bytes()) || scanner_lit(s, "\u{200F}".as_bytes()) {
            continue;
        }

        // Skip comments.
        if scanner_lit(s, b"//") || scanner_chr(s, b'#') {
            scanner_skip_to_eol(s);
            continue;
        }
        break;
    }

    // See if we're done.
    if scanner_eof(s) {
        return END_OF_FILE;
    }

    // New token.
    s.token_pos = s.pos;
    s.buf_pos = 0;

    // String literal.
    if scanner_chr(s, b'"') {
        while !scanner_eof(s) && !scanner_eol(s) && scanner_peek(s) != b'"' {
            if scanner_chr(s, b'\\') {
                let mut o = 0u8;
                let start_pos = s.pos;
                if scanner_chr(s, b'\\') {
                    scanner_buf_append(s, b'\\');
                } else if scanner_chr(s, b'"') {
                    scanner_buf_append(s, b'"');
                } else if scanner_chr(s, b'n') {
                    scanner_buf_append(s, b'\n');
                } else if scanner_chr(s, b't') {
                    scanner_buf_append(s, b'\t');
                } else if scanner_chr(s, b'r') {
                    scanner_buf_append(s, b'\r');
                } else if scanner_chr(s, b'b') {
                    scanner_buf_append(s, 0x08);
                } else if scanner_chr(s, b'f') {
                    scanner_buf_append(s, 0x0c);
                } else if scanner_chr(s, b'v') {
                    scanner_buf_append(s, 0x0b);
                } else if scanner_chr(s, b'e') {
                    scanner_buf_append(s, 0x1b);
                } else if scanner_chr(s, b'u') {
                    // Unicode escape sequence
                    let mut cp = 0u32;
                    if scanner_unicode_code_point(s, &mut cp) && is_valid_char(cp) {
                        // Encode code point using UTF-8
                        scanner_buf_appends_code_point(s, cp);
                    } else {
                        let seq = String::from_utf8_lossy(&s.s[start_pos - 1..s.pos]).into_owned();
                        scanner_warn!(
                            *s,
                            XKB_WARNING_INVALID_UNICODE_ESCAPE_SEQUENCE,
                            "invalid Unicode escape sequence \"{}\" in string literal",
                            seq
                        );
                        // Ignore.
                    }
                } else if scanner_oct(s, &mut o) && is_valid_char(o as u32) {
                    scanner_buf_append(s, o);
                } else if s.pos > start_pos {
                    let seq = String::from_utf8_lossy(&s.s[start_pos - 1..s.pos]).into_owned();
                    scanner_warn!(
                        *s,
                        XKB_WARNING_INVALID_ESCAPE_SEQUENCE,
                        "invalid octal escape sequence \"{}\" in string literal",
                        seq
                    );
                    // Ignore.
                } else {
                    let c = scanner_peek(s) as char;
                    scanner_warn!(
                        *s,
                        XKB_WARNING_UNKNOWN_CHAR_ESCAPE_SEQUENCE,
                        "unknown escape sequence \"\\{}\" in string literal",
                        c
                    );
                    // Ignore.
                }
            } else {
                let c = scanner_next(s);
                scanner_buf_append(s, c);
            }
        }
        if !scanner_buf_append(s, b'\0') || !scanner_chr(s, b'"') {
            scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "unterminated string literal");
            return ERROR_TOK;
        }
        // PORT: strdup stops at the first NUL.
        let buf = s.buf_bytes();
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        *yylval = YyStype::Str(buf[..end].to_vec());
        return STRING;
    }

    // Key name literal.
    if scanner_chr(s, b'<') {
        while is_graph(scanner_peek(s)) && scanner_peek(s) != b'>' {
            scanner_next(s);
        }
        if !scanner_chr(s, b'>') {
            scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "unterminated key name literal");
            return ERROR_TOK;
        }
        // Empty key name literals are allowed.
        let start = s.token_pos + 1;
        let len = s.pos - s.token_pos - 2;
        let name = String::from_utf8_lossy(&s.s[start..start + len]).into_owned();
        *yylval = YyStype::Atom(xkb_atom_intern(&s.ctx, &name));
        return KEYNAME;
    }

    // Operators and punctuation.
    for (ch, tok) in [
        (b';', SEMI),
        (b'{', OBRACE),
        (b'}', CBRACE),
        (b'=', EQUALS),
        (b'[', OBRACKET),
        (b']', CBRACKET),
        (b'(', OPAREN),
        (b')', CPAREN),
        (b'.', DOT),
        (b',', COMMA),
        (b'+', PLUS),
        (b'-', MINUS),
        (b'*', TIMES),
        (b'/', DIVIDE),
        (b'!', EXCLAM),
        (b'~', INVERT),
    ] {
        if scanner_chr(s, ch) {
            return tok;
        }
    }

    let mut tok = ERROR_TOK;

    // Identifier.
    if is_alpha(scanner_peek(s)) || scanner_peek(s) == b'_' {
        while is_alnum(scanner_peek(s)) || scanner_peek(s) == b'_' {
            scanner_next(s);
        }

        let input: &'a [u8] = s.s;
        let start = &input[s.token_pos..s.pos];

        // Keyword.
        tok = keyword_to_token(start);
        if tok >= 0 {
            return tok;
        }

        *yylval = YyStype::Sval(start);
        return IDENT;
    }

    // Number literal (hexadecimal / decimal / float).
    let mut num = 0i64;
    if number(s, &mut num, &mut tok) {
        if tok == ERROR_TOK {
            scanner_err!(
                *s,
                XKB_ERROR_MALFORMED_NUMBER_LITERAL,
                "malformed number literal"
            );
            return ERROR_TOK;
        }
        *yylval = YyStype::Num(num);
        return tok;
    }

    scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "unrecognized token");
    ERROR_TOK
}

/// `XkbParseStringInit`: the initialized scanner, or None on an unsupported encoding.
#[allow(non_snake_case)]
pub fn XkbParseStringInit<'a>(
    ctx: &Rc<Context>,
    string: &'a [u8],
    file_name: &str,
    _map: Option<&str>,
) -> Option<Scanner<'a>> {
    let mut scanner = scanner_init(ctx, string, file_name);

    // Basic detection of wrong character encoding.
    // The first character relevant to the grammar must be ASCII:
    // whitespace, section, comment
    if !scanner_check_supported_char_encoding(&mut scanner) {
        scanner_err!(
            scanner,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "This could be a file encoding issue. Supported encodings must be backward compatible with ASCII."
        );
        scanner_err!(
            scanner,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "E.g. ISO/CEI 8859 and UTF-8 are supported but UTF-16, UTF-32 and CP1026 are not."
        );
        return None;
    }

    Some(scanner)
}

/// `XkbParseString`.
#[allow(non_snake_case)]
pub fn XkbParseString(
    ctx: &Rc<Context>,
    string: &[u8],
    file_name: &str,
    map: Option<&str>,
) -> Option<XkbFile> {
    let mut scanner = XkbParseStringInit(ctx, string, file_name, map)?;
    parse(ctx, &mut scanner, map)
}

/// `XkbParseStringNext`.
#[allow(non_snake_case)]
pub fn XkbParseStringNext(
    ctx: &Rc<Context>,
    scanner: &mut Scanner<'_>,
    map: Option<&str>,
    out: &mut Option<XkbFile>,
) -> bool {
    if map.is_some() {
        *out = parse(ctx, scanner, map);
        out.is_some()
    } else {
        parse_next(ctx, scanner, out)
    }
}

/// `XkbParseFile`.
#[allow(non_snake_case)]
pub fn XkbParseFile(
    ctx: &Rc<Context>,
    file: &mut File,
    file_name: &str,
    map: Option<&str>,
) -> Option<XkbFile> {
    let Some(string) = map_file(file) else {
        let err = std::io::Error::last_os_error();
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Couldn't read XKB file {}: {}\n",
            file_name,
            err
        );
        return None;
    };

    XkbParseString(ctx, &string, file_name, map)
}
