// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/parser.h
//   src/compose/parser.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the goto-based state machine of parse() is a loop over an enum of the same labels.
// PORT: token values live in a Vec<u8> holding the scanner buffer including its trailing NUL,
// PORT: exactly like upstream's `union lvalue` (str, len) pair.
// PORT: add_production addresses tree nodes by index instead of through `uint32_t *pptr`.
// PORT: strerror(errno) is the I/O error text without Rust's "(os error N)" suffix.

//! Parser of Compose files.
//!
//! Grammar adapted from libX11/modules/im/ximcp/imLcPrs.c.
//! See also the XCompose(5) manpage.
//!
//! ```text
//! FILE          ::= { [PRODUCTION] [COMMENT] "\n" | INCLUDE }
//! INCLUDE       ::= "include" '"' INCLUDE_STRING '"'
//! PRODUCTION    ::= LHS ":" RHS [ COMMENT ]
//! COMMENT       ::= "#" {<any character except null or newline>}
//! LHS           ::= EVENT { EVENT }
//! EVENT         ::= [MODIFIER_LIST] "<" keysym ">"
//! MODIFIER_LIST ::= (["!"] {MODIFIER} ) | "None"
//! MODIFIER      ::= ["~"] MODIFIER_NAME
//! MODIFIER_NAME ::= ("Ctrl"|"Lock"|"Caps"|"Shift"|"Alt"|"Meta")
//! RHS           ::= ( STRING | keysym | STRING keysym )
//! STRING        ::= '"' { CHAR } '"'
//! CHAR          ::= GRAPHIC_CHAR | ESCAPED_CHAR
//! GRAPHIC_CHAR  ::= locale (codeset) dependent code
//! ESCAPED_CHAR  ::= ('\\' | '\"' | OCTAL | HEX )
//! OCTAL         ::= '\' OCTAL_CHAR [OCTAL_CHAR [OCTAL_CHAR]]
//! OCTAL_CHAR    ::= (0|1|2|3|4|5|6|7)
//! HEX           ::= '\' (x|X) HEX_CHAR [HEX_CHAR]]
//! HEX_CHAR      ::= (0|1|2|3|4|5|6|7|8|9|A|B|C|D|E|F|a|b|c|d|e|f)
//! ```
//!
//! INCLUDE_STRING is a filesystem path, with the following %-expansions:
//!
//! - `%%` - '%'.
//! - `%H` - The user's home directory (the $HOME environment variable).
//! - `%L` - The name of the locale specific Compose file (e.g.,
//!   "/usr/share/X11/locale/<localename>/Compose").
//! - `%S` - The name of the system directory for Compose files (e.g.,
//!   "/usr/share/X11/locale").

use std::ffi::OsStr;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::rc::Rc;

use crate::compose::constants::{
    COMPOSE_MAX_INCLUDE_DEPTH, COMPOSE_MAX_LHS_LEN, XKB_COMPOSE_MAX_STRING_SIZE,
};
use crate::compose::paths::{get_locale_compose_file_path, get_xlocaledir_path};
use crate::compose::table::{ComposeNode, ComposeTable, MAX_COMPOSE_NODES, utf8_cstr};
use crate::context::{Context, xkb_context_getenv};
use crate::keysym::{self, xkb_keysym_from_name};
use crate::messages_codes::{
    XKB_ERROR_INVALID_COMPOSE_LOCALE, XKB_ERROR_INVALID_COMPOSE_SYNTAX,
    XKB_ERROR_INVALID_FILE_ENCODING, XKB_LOG_MESSAGE_NO_ID, XKB_WARNING_INVALID_ESCAPE_SEQUENCE,
    XKB_WARNING_UNKNOWN_CHAR_ESCAPE_SEQUENCE,
};
use crate::scanner_utils::{
    Scanner, scanner_buf_append, scanner_buf_appends, scanner_check_supported_char_encoding,
    scanner_chr, scanner_eof, scanner_eol, scanner_hex, scanner_init, scanner_next, scanner_oct,
    scanner_peek, scanner_skip_to_eol,
};
use crate::utf8::is_valid_utf8;
use crate::utils::{is_alnum, is_alpha, is_space, is_valid_char, map_file};
use crate::xkbcommon::xkbcommon::{
    Keysym, ModIndex, ModMask, XKB_KEYSYM_NO_FLAGS, XKB_MOD_INVALID,
};
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

/// `enum rules_token` of compose/parser.c.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    EndOfFile,
    EndOfLine,
    Include,
    IncludeString,
    LhsKeysym,
    Colon,
    Bang,
    Tilde,
    String,
    Ident,
    Error,
}

/// The text of a token value: the bytes up to the first NUL.
fn val_bytes(val: &[u8]) -> &[u8] {
    let end = val.iter().position(|&c| c == 0).unwrap_or(val.len());
    &val[..end]
}

fn val_text(val: &[u8]) -> String {
    String::from_utf8_lossy(val_bytes(val)).into_owned()
}

/// Store the scanner buffer (`val->string.str = s->buf; val->string.len = s->buf_pos`).
fn set_val(val: &mut Vec<u8>, s: &Scanner<'_>) {
    val.clear();
    val.extend_from_slice(s.buf_bytes());
}

/// `strerror(errno)`.
fn strerror(err: &std::io::Error) -> String {
    let text = err.to_string();
    match text.rfind(" (os error ") {
        Some(pos) => text[..pos].to_owned(),
        None => text,
    }
}

fn lex(s: &mut Scanner<'_>, val: &mut Vec<u8>) -> Token {
    'skip_more_whitespace_and_comments: loop {
        // Skip spaces.
        while is_space(scanner_peek(s)) {
            if scanner_next(s) == b'\n' {
                return Token::EndOfLine;
            }
        }

        // Skip comments.
        if scanner_chr(s, b'#') {
            scanner_skip_to_eol(s);
            continue 'skip_more_whitespace_and_comments;
        }
        break;
    }

    // See if we're done.
    if scanner_eof(s) {
        return Token::EndOfFile;
    }

    // New token.
    s.token_pos = s.pos;
    s.buf_pos = 0;

    // LHS Keysym.
    if scanner_chr(s, b'<') {
        while scanner_peek(s) != b'>' && !scanner_eol(s) && !scanner_eof(s) {
            let c = scanner_next(s);
            scanner_buf_append(s, c);
        }
        if !scanner_chr(s, b'>') {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                "unterminated keysym literal"
            );
            return Token::Error;
        }
        if !scanner_buf_append(s, 0) {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                "keysym literal is too long"
            );
            return Token::Error;
        }
        set_val(val, s);
        return Token::LhsKeysym;
    }

    // Colon.
    if scanner_chr(s, b':') {
        return Token::Colon;
    }
    if scanner_chr(s, b'!') {
        return Token::Bang;
    }
    if scanner_chr(s, b'~') {
        return Token::Tilde;
    }

    // String literal.
    if scanner_chr(s, b'"') {
        while !scanner_eof(s) && !scanner_eol(s) && scanner_peek(s) != b'"' {
            if scanner_chr(s, b'\\') {
                let mut o: u8 = 0;
                let start_pos = s.pos;
                if scanner_chr(s, b'\\') {
                    scanner_buf_append(s, b'\\');
                } else if scanner_chr(s, b'"') {
                    scanner_buf_append(s, b'"');
                } else if scanner_chr(s, b'x') || scanner_chr(s, b'X') {
                    if scanner_hex(s, &mut o) && is_valid_char(u32::from(o)) {
                        scanner_buf_append(s, o);
                    } else {
                        let seq = String::from_utf8_lossy(&s.s[start_pos - 1..s.pos]).into_owned();
                        scanner_warn!(
                            *s,
                            XKB_WARNING_INVALID_ESCAPE_SEQUENCE,
                            "illegal hexadecimal escape sequence \"{}\" in string literal",
                            seq
                        );
                    }
                } else if scanner_oct(s, &mut o) && is_valid_char(u32::from(o)) {
                    scanner_buf_append(s, o);
                } else if s.pos > start_pos {
                    let seq = String::from_utf8_lossy(&s.s[start_pos - 1..s.pos]).into_owned();
                    scanner_warn!(
                        *s,
                        XKB_WARNING_INVALID_ESCAPE_SEQUENCE,
                        "illegal octal escape sequence \"{}\" in string literal",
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
        if !scanner_chr(s, b'"') {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                "unterminated string literal"
            );
            return Token::Error;
        }
        if !scanner_buf_append(s, 0) {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                "string literal is too long"
            );
            return Token::Error;
        }
        if !is_valid_utf8(&s.buf[..s.buf_pos - 1]) {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_FILE_ENCODING,
                "string literal is not a valid UTF-8 string"
            );
            return Token::Error;
        }
        set_val(val, s);
        return Token::String;
    }

    // Identifier or include.
    if is_alpha(scanner_peek(s)) || scanner_peek(s) == b'_' {
        s.buf_pos = 0;
        while is_alnum(scanner_peek(s)) || scanner_peek(s) == b'_' {
            let c = scanner_next(s);
            scanner_buf_append(s, c);
        }
        if !scanner_buf_append(s, 0) {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                "identifier is too long"
            );
            return Token::Error;
        }

        if val_bytes(s.buf_bytes()) == b"include" {
            return Token::Include;
        }

        set_val(val, s);
        return Token::Ident;
    }

    scanner_err!(*s, XKB_ERROR_INVALID_COMPOSE_SYNTAX, "unrecognized token");
    // Discard rest of line.
    scanner_skip_to_eol(s);
    Token::Error
}

fn lex_include_string(s: &mut Scanner<'_>, table: &ComposeTable, val_out: &mut Vec<u8>) -> Token {
    while is_space(scanner_peek(s)) {
        if scanner_next(s) == b'\n' {
            return Token::EndOfLine;
        }
    }

    s.token_pos = s.pos;
    s.buf_pos = 0;

    if !scanner_chr(s, b'"') {
        scanner_err!(
            *s,
            XKB_ERROR_INVALID_COMPOSE_SYNTAX,
            "include statement must be followed by a path"
        );
        return Token::Error;
    }

    while !scanner_eof(s) && !scanner_eol(s) && scanner_peek(s) != b'"' {
        if scanner_chr(s, b'%') {
            if scanner_chr(s, b'%') {
                scanner_buf_append(s, b'%');
            } else if scanner_chr(s, b'H') {
                let Some(home) = xkb_context_getenv(&table.ctx, "HOME") else {
                    scanner_err!(
                        *s,
                        XKB_LOG_MESSAGE_NO_ID,
                        "%H was used in an include statement, but the HOME environment variable is not set"
                    );
                    return Token::Error;
                };
                if !scanner_buf_appends(s, home.as_bytes()) {
                    scanner_err!(
                        *s,
                        XKB_LOG_MESSAGE_NO_ID,
                        "include path after expanding %H is too long"
                    );
                    return Token::Error;
                }
            } else if scanner_chr(s, b'L') {
                let Some(path) = get_locale_compose_file_path(&table.ctx, &table.locale) else {
                    scanner_err!(
                        *s,
                        XKB_ERROR_INVALID_COMPOSE_LOCALE,
                        "failed to expand %L to the locale Compose file"
                    );
                    return Token::Error;
                };
                if !scanner_buf_appends(s, path.as_bytes()) {
                    scanner_err!(
                        *s,
                        XKB_LOG_MESSAGE_NO_ID,
                        "include path after expanding %L is too long"
                    );
                    return Token::Error;
                }
            } else if scanner_chr(s, b'S') {
                let xlocaledir = get_xlocaledir_path(&table.ctx);
                if !scanner_buf_appends(s, xlocaledir.as_bytes()) {
                    scanner_err!(
                        *s,
                        XKB_LOG_MESSAGE_NO_ID,
                        "include path after expanding %S is too long"
                    );
                    return Token::Error;
                }
            } else {
                let c = scanner_peek(s) as char;
                scanner_err!(
                    *s,
                    XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                    "unknown % format ({}) in include statement",
                    c
                );
                return Token::Error;
            }
        } else {
            let c = scanner_next(s);
            scanner_buf_append(s, c);
        }
    }
    if !scanner_chr(s, b'"') {
        scanner_err!(
            *s,
            XKB_ERROR_INVALID_COMPOSE_SYNTAX,
            "unterminated include statement"
        );
        return Token::Error;
    }
    if !scanner_buf_append(s, 0) {
        scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "include path is too long");
        return Token::Error;
    }
    set_val(val_out, s);
    Token::IncludeString
}

/// `struct production`.
struct Production {
    lhs: [Keysym; COMPOSE_MAX_LHS_LEN],
    len: usize,
    keysym: Keysym,
    /// The string, without its NUL terminator.
    string: Vec<u8>,
    // At least one of these is true.
    has_keysym: bool,
    has_string: bool,

    /// The matching is as follows: (active_mods & modmask) == mods.
    modmask: ModMask,
    mods: ModMask,
}

impl Production {
    fn new() -> Self {
        Self {
            lhs: [0; COMPOSE_MAX_LHS_LEN],
            len: 0,
            keysym: 0,
            string: Vec::new(),
            has_keysym: false,
            has_string: false,
            modmask: 0,
            mods: 0,
        }
    }
}

/// A node pointer (`uint32_t *pptr`): the field of a node that holds an offset.
#[derive(Clone, Copy)]
enum Pptr {
    Lokid(usize),
    Hikid(usize),
    Eqkid(usize),
}

fn add_production(table: &mut ComposeTable, s: &mut Scanner<'_>, production: &Production) {
    let mut lhs_pos = 0;
    let mut curr: u32 = if table.nodes.len() == 1 { 0 } else { 1 };
    let mut pptr: Option<Pptr> = None;

    // Warn before potentially going over the limit, discard silently after.
    if table.nodes.len() + production.len + COMPOSE_MAX_LHS_LEN > MAX_COMPOSE_NODES as usize {
        scanner_warn!(
            *s,
            XKB_LOG_MESSAGE_NO_ID,
            "too many sequences for one Compose file; will ignore further lines"
        );
    }
    if table.nodes.len() + production.len >= MAX_COMPOSE_NODES as usize {
        return;
    }

    // Insert the sequence to the ternary search tree, creating new nodes as
    // needed.
    //
    // TODO: We insert in the order given, this means some inputs can create
    // long O(n) chains, which results in total O(n^2) parsing time. We should
    // ensure the tree is reasonably balanced somehow.
    loop {
        let keysym = production.lhs[lhs_pos];
        let last = lhs_pos + 1 == production.len;

        if curr == 0 {
            // Create a new node and update the parent pointer to it.
            let new = ComposeNode {
                keysym,
                ..ComposeNode::default()
            };
            curr = table.nodes.len() as u32;
            if let Some(p) = pptr.take() {
                match p {
                    Pptr::Lokid(i) => table.nodes[i].lokid = curr,
                    Pptr::Hikid(i) => table.nodes[i].hikid = curr,
                    Pptr::Eqkid(i) => table.nodes[i].eqkid = curr,
                }
            }
            table.nodes.push(new);
        }

        let idx = curr as usize;
        let node_keysym = table.nodes[idx].keysym;

        if keysym < node_keysym {
            pptr = Some(Pptr::Lokid(idx));
            curr = table.nodes[idx].lokid;
        } else if keysym > node_keysym {
            pptr = Some(Pptr::Hikid(idx));
            curr = table.nodes[idx].hikid;
        } else if !last {
            if table.nodes[idx].is_leaf {
                scanner_warn!(
                    *s,
                    XKB_LOG_MESSAGE_NO_ID,
                    "a sequence already exists which is a prefix of this sequence; overriding"
                );
                table.nodes[idx].eqkid = 0;
                table.nodes[idx].is_leaf = false;
            }
            lhs_pos += 1;
            pptr = Some(Pptr::Eqkid(idx));
            curr = table.nodes[idx].eqkid;
        } else {
            let node = table.nodes[idx];
            if node.is_leaf {
                let same_string = (node.utf8 == 0 && !production.has_string)
                    || (node.utf8 != 0
                        && production.has_string
                        && utf8_cstr(&table.utf8, node.utf8) == production.string.as_slice());
                let same_keysym = (node.leaf_keysym == XKB_KEY_NoSymbol && !production.has_keysym)
                    || (node.leaf_keysym != XKB_KEY_NoSymbol
                        && production.has_keysym
                        && node.leaf_keysym == production.keysym);
                if same_string && same_keysym {
                    scanner_warn!(
                        *s,
                        XKB_LOG_MESSAGE_NO_ID,
                        "this compose sequence is a duplicate of another; skipping line"
                    );
                    return;
                }
                scanner_warn!(
                    *s,
                    XKB_LOG_MESSAGE_NO_ID,
                    "this compose sequence already exists; overriding"
                );
            } else if node.eqkid != 0 {
                scanner_warn!(
                    *s,
                    XKB_LOG_MESSAGE_NO_ID,
                    "this compose sequence is a prefix of another; overriding"
                );
                table.nodes[idx].eqkid = 0;
            }

            // NOTE: If there was a previous entry, its string may *not* be
            // reused in the UTF8 table and the corresponding memory is then
            // wasted!
            if production.has_string {
                let len = production.string.len();
                if node.is_leaf && node.utf8 != 0 && len <= utf8_cstr(&table.utf8, node.utf8).len()
                {
                    // There is a previous entry with an overwritable string
                    let off = node.utf8 as usize;
                    table.utf8[off..off + len].copy_from_slice(&production.string);
                    table.utf8[off + len] = 0;
                } else {
                    // Cannot reuse string: allocate new one
                    table.nodes[idx].utf8 = table.utf8.len() as u32;
                    table.utf8.extend_from_slice(&production.string);
                    table.utf8.push(0);
                }
            } else {
                // Ensure we reset possible previous entry
                table.nodes[idx].utf8 = 0;
            }

            if production.has_keysym {
                table.nodes[idx].leaf_keysym = production.keysym;
            } else {
                // Ensure we reset possible previous entry
                table.nodes[idx].leaf_keysym = XKB_KEY_NoSymbol;
            }

            table.nodes[idx].is_leaf = true;
            return;
        }
    }
}

/// Should match resolve_modifier().
const ALL_MODS_MASK: ModMask = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3);

fn resolve_modifier(name: &[u8]) -> ModIndex {
    const MODS: [(&[u8], ModIndex); 6] = [
        (b"Shift", 0),
        (b"Ctrl", 2),
        (b"Alt", 3),
        (b"Meta", 3),
        (b"Lock", 1),
        (b"Caps", 1),
    ];

    for (mod_name, index) in MODS {
        if name == mod_name {
            return index;
        }
    }

    XKB_MOD_INVALID
}

/// Parse a string literal ("...") and return the corresponding unescaped string,
/// or `None` if it fails.
/// This is aimed only for testing (un)escaping characters.
pub fn parse_string_literal(ctx: &Rc<Context>, string: &str) -> Option<String> {
    let mut s = scanner_init(ctx, string.as_bytes(), "(unnamed)");
    let mut val = Vec::new();
    match lex(&mut s, &mut val) {
        Token::String => Some(val_text(&val)),
        _ => {
            eprintln!("ERROR: {}", String::from_utf8_lossy(s.s));
            None
        }
    }
}

fn do_include(
    table: &mut ComposeTable,
    s: &mut Scanner<'_>,
    path: &[u8],
    include_depth: u32,
) -> bool {
    if include_depth >= COMPOSE_MAX_INCLUDE_DEPTH {
        scanner_err!(
            *s,
            XKB_LOG_MESSAGE_NO_ID,
            "maximum include depth ({}) exceeded; maybe there is an include loop?",
            COMPOSE_MAX_INCLUDE_DEPTH
        );
        return false;
    }

    let path_text = String::from_utf8_lossy(path).into_owned();
    let mut file = match File::open(Path::new(OsStr::from_bytes(path))) {
        Ok(f) => f,
        Err(e) => {
            scanner_err!(
                *s,
                XKB_LOG_MESSAGE_NO_ID,
                "failed to open included Compose file \"{}\": {}",
                path_text,
                strerror(&e)
            );
            return false;
        }
    };

    let Some(string) = map_file(&mut file) else {
        let err = strerror(&std::io::Error::last_os_error());
        scanner_err!(
            *s,
            XKB_LOG_MESSAGE_NO_ID,
            "failed to read included Compose file \"{}\": {}",
            path_text,
            err
        );
        return false;
    };
    drop(file);

    let ctx = table.ctx.clone();
    let mut new_s = scanner_init(&ctx, &string, &path_text);

    parse(table, &mut new_s, include_depth + 1)
}

/// `check_deprecated_keysyms(scanner_warn, s, s->ctx, keysym, name, name, "%s", "")`.
fn check_deprecated_keysyms(s: &mut Scanner<'_>, keysym: Keysym, name: &str) {
    let ctx = s.ctx.clone();
    if let Some(warning) = keysym::check_deprecated_keysyms(&ctx, keysym, Some(name)) {
        match warning.reference_name {
            None => scanner_warn!(*s, warning.code, "deprecated keysym \"{}\".", name),
            Some(r) => scanner_warn!(
                *s,
                warning.code,
                "deprecated keysym name \"{}\"; please use \"{}\" instead.",
                name,
                r
            ),
        }
    }
}

/// The labels of the upstream state machine.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Initial,
    InitialEol,
    Include,
    IncludeEol,
    Lhs,
    LhsTok,
    LhsKeysym,
    LhsKeysymTok,
    LhsModList,
    LhsModListTok,
    Rhs,
    Unexpected,
    Error,
    Skip,
}

fn keysym_from_val(val: &[u8]) -> Keysym {
    match std::str::from_utf8(val_bytes(val)) {
        Ok(name) => xkb_keysym_from_name(name, XKB_KEYSYM_NO_FLAGS),
        Err(_) => XKB_KEY_NoSymbol,
    }
}

fn parse(table: &mut ComposeTable, s: &mut Scanner<'_>, include_depth: u32) -> bool {
    const MAX_ERRORS: i32 = 10;
    let mut num_errors = 0;
    let mut tok = Token::EndOfFile;
    let mut val: Vec<u8> = Vec::new();
    let mut production = Production::new();

    // Basic detection of wrong character encoding.
    // The first character relevant to the grammar must be ASCII:
    // whitespace, include, modifier list, keysym, comment
    if !scanner_check_supported_char_encoding(s) {
        scanner_err!(
            *s,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "This could be a file encoding issue. Supported file encodings are ASCII and UTF-8."
        );
        scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "failed to parse file");
        return false;
    }

    let mut state = State::Initial;
    loop {
        match state {
            State::Initial => {
                production.len = 0;
                production.has_keysym = false;
                production.has_string = false;
                production.mods = 0;
                production.modmask = 0;
                state = State::InitialEol;
            }

            State::InitialEol => {
                tok = lex(s, &mut val);
                state = match tok {
                    Token::EndOfLine => State::InitialEol,
                    Token::EndOfFile => return true,
                    Token::Include => State::Include,
                    _ => State::LhsTok,
                };
            }

            State::Include => {
                tok = lex_include_string(s, table, &mut val);
                state = match tok {
                    Token::IncludeString => State::IncludeEol,
                    _ => State::Unexpected,
                };
            }

            State::IncludeEol => {
                tok = lex(s, &mut val);
                match tok {
                    Token::EndOfLine => {
                        let path = val_bytes(&val).to_vec();
                        if !do_include(table, s, &path, include_depth) {
                            scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "failed to parse file");
                            return false;
                        }
                        state = State::Initial;
                    }
                    _ => state = State::Unexpected,
                }
            }

            State::Lhs => {
                tok = lex(s, &mut val);
                state = State::LhsTok;
            }

            State::LhsTok => match tok {
                Token::Colon => {
                    if production.len == 0 {
                        scanner_warn!(
                            *s,
                            XKB_LOG_MESSAGE_NO_ID,
                            "expected at least one keysym on left-hand side; skipping line"
                        );
                        state = State::Skip;
                    } else {
                        state = State::Rhs;
                    }
                }
                Token::Ident => {
                    if val_bytes(&val) == b"None" {
                        production.mods = 0;
                        production.modmask = ALL_MODS_MASK;
                        state = State::LhsKeysym;
                    } else {
                        state = State::LhsModListTok;
                    }
                }
                Token::Tilde => state = State::LhsModListTok,
                Token::Bang => {
                    production.modmask = ALL_MODS_MASK;
                    state = State::LhsModList;
                }
                _ => state = State::LhsKeysymTok,
            },

            State::LhsKeysym => {
                tok = lex(s, &mut val);
                state = State::LhsKeysymTok;
            }

            State::LhsKeysymTok => match tok {
                Token::LhsKeysym => {
                    let keysym = keysym_from_val(&val);
                    if keysym == XKB_KEY_NoSymbol {
                        let name = val_text(&val);
                        scanner_err!(
                            *s,
                            XKB_LOG_MESSAGE_NO_ID,
                            "unrecognized keysym \"{}\" on left-hand side",
                            name
                        );
                        state = State::Error;
                        continue;
                    }
                    check_deprecated_keysyms(s, keysym, &val_text(&val));
                    if production.len + 1 > COMPOSE_MAX_LHS_LEN {
                        scanner_warn!(
                            *s,
                            XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                            "too many keysyms ({}) on left-hand side; skipping line",
                            COMPOSE_MAX_LHS_LEN + 1
                        );
                        state = State::Skip;
                        continue;
                    }
                    production.lhs[production.len] = keysym;
                    production.len += 1;
                    production.mods = 0;
                    production.modmask = 0;
                    state = State::Lhs;
                }
                _ => state = State::Unexpected,
            },

            State::LhsModList => {
                tok = lex(s, &mut val);
                state = State::LhsModListTok;
            }

            State::LhsModListTok => {
                let mut tilde = false;

                if tok != Token::Tilde && tok != Token::Ident {
                    state = State::LhsKeysymTok;
                    continue;
                }

                if tok == Token::Tilde {
                    tilde = true;
                    tok = lex(s, &mut val);
                }

                if tok != Token::Ident {
                    state = State::Unexpected;
                    continue;
                }

                let modifier = resolve_modifier(val_bytes(&val));
                if modifier == XKB_MOD_INVALID {
                    let name = val_text(&val);
                    scanner_err!(
                        *s,
                        XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                        "unrecognized modifier \"{}\"",
                        name
                    );
                    state = State::Error;
                    continue;
                }

                production.modmask |= 1u32 << modifier;
                if tilde {
                    production.mods &= !(1u32 << modifier);
                } else {
                    production.mods |= 1u32 << modifier;
                }

                state = State::LhsModList;
            }

            State::Rhs => {
                tok = lex(s, &mut val);
                match tok {
                    Token::String => {
                        if production.has_string {
                            scanner_warn!(
                                *s,
                                XKB_LOG_MESSAGE_NO_ID,
                                "right-hand side can have at most one string; skipping line"
                            );
                            state = State::Skip;
                            continue;
                        }
                        // The value length includes the NUL terminator.
                        if val.is_empty() {
                            scanner_warn!(
                                *s,
                                XKB_LOG_MESSAGE_NO_ID,
                                "right-hand side string must not be empty; skipping line"
                            );
                            state = State::Skip;
                            continue;
                        }
                        if val.len() > XKB_COMPOSE_MAX_STRING_SIZE {
                            scanner_warn!(
                                *s,
                                XKB_LOG_MESSAGE_NO_ID,
                                "right-hand side string is too long: expected max: {}, got: {}; skipping line",
                                XKB_COMPOSE_MAX_STRING_SIZE - 1,
                                val.len() - 1
                            );
                            state = State::Skip;
                            continue;
                        }
                        production.string = val_bytes(&val).to_vec();
                        production.has_string = true;
                        state = State::Rhs;
                    }
                    Token::Ident | Token::EndOfLine => {
                        if tok == Token::Ident {
                            let keysym = keysym_from_val(&val);
                            if keysym == XKB_KEY_NoSymbol {
                                let name = val_text(&val);
                                scanner_err!(
                                    *s,
                                    XKB_LOG_MESSAGE_NO_ID,
                                    "unrecognized keysym \"{}\" on right-hand side",
                                    name
                                );
                                state = State::Error;
                                continue;
                            }
                            check_deprecated_keysyms(s, keysym, &val_text(&val));
                            if production.has_keysym {
                                scanner_warn!(
                                    *s,
                                    XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                                    "right-hand side can have at most one keysym; skipping line"
                                );
                                state = State::Skip;
                                continue;
                            }
                            production.keysym = keysym;
                            production.has_keysym = true;
                            // fallthrough
                        }
                        if !production.has_string && !production.has_keysym {
                            scanner_warn!(
                                *s,
                                XKB_ERROR_INVALID_COMPOSE_SYNTAX,
                                "right-hand side must have at least one of string or keysym; skipping line"
                            );
                            state = State::Skip;
                            continue;
                        }
                        add_production(table, s, &production);
                        state = State::Initial;
                    }
                    _ => state = State::Unexpected,
                }
            }

            State::Unexpected => {
                if tok != Token::Error {
                    scanner_err!(*s, XKB_ERROR_INVALID_COMPOSE_SYNTAX, "unexpected token");
                }
                state = State::Error;
            }

            State::Error => {
                num_errors += 1;
                if num_errors <= MAX_ERRORS {
                    state = State::Skip;
                    continue;
                }

                scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "too many errors");
                scanner_err!(*s, XKB_LOG_MESSAGE_NO_ID, "failed to parse file");
                return false;
            }

            State::Skip => {
                while tok != Token::EndOfLine && tok != Token::EndOfFile {
                    tok = lex(s, &mut val);
                }
                state = State::Initial;
            }
        }
    }
}

/// `parse_string`.
pub fn parse_string(table: &mut ComposeTable, string: &[u8], file_name: &str) -> bool {
    let ctx = table.ctx.clone();
    let mut s = scanner_init(&ctx, string, file_name);
    if !parse(table, &mut s, 0) {
        return false;
    }
    // Maybe the allocator can use the excess space.
    table.nodes.shrink_to_fit();
    table.utf8.shrink_to_fit();
    true
}

/// `parse_file`.
pub fn parse_file(table: &mut ComposeTable, file: &mut File, file_name: &str) -> bool {
    let Some(string) = map_file(file) else {
        let err = strerror(&std::io::Error::last_os_error());
        log_err!(
            table.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Couldn't read Compose file {}: {}\n",
            file_name,
            err
        );
        return false;
    };

    parse_string(table, &string, file_name)
}
