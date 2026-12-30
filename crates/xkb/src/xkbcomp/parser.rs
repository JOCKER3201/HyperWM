// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/parser.y
//   src/xkbcomp/parser-priv.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the bison LALR(1) parser is a hand-written recursive-descent parser for the same
// PORT: grammar, precedences (%right EQUALS, %left PLUS MINUS, %left TIMES DIVIDE) and
// PORT: semantic actions. Where the LALR automaton needs one token, the descent peeks up to
// PORT: three tokens ahead (e.g. `{` + `}` empty lists, `type "name"` vs `type.field`).
// PORT: Syntax errors use bison's `parse.error detailed` wording ("syntax error, unexpected X,
// PORT: expecting A or B"); the expected list is given where the grammar position has at
// PORT: most four expected tokens, as bison does, and omitted otherwise.
// PORT: like the grammar (it has no `error` rules), the first syntax error aborts the parse.

//! The keymap parser.

use std::collections::VecDeque;
use std::rc::Rc;

use crate::atom::{Atom, XKB_ATOM_NONE};
use crate::context::{Context, xkb_atom_intern};
use crate::messages_codes::{
    XKB_ERROR_INVALID_NUMERIC_KEYSYM, XKB_ERROR_INVALID_XKB_SYNTAX, XKB_LOG_MESSAGE_NO_ID,
    XKB_LOG_VERBOSITY_COMPREHENSIVE, XKB_LOG_VERBOSITY_DETAILED,
    XKB_WARNING_MISSING_DEFAULT_SECTION, XKB_WARNING_NUMERIC_KEYSYM,
    XKB_WARNING_UNRECOGNIZED_KEYSYM,
};
use crate::scanner_utils::{Scanner, Sval, isvaleq};
use crate::utils::streq_not_null;
use crate::xkbcommon::xkbcommon::{Keysym, XKB_KEYSYM_MAX};
use crate::xkbcommon::xkbcommon_keysyms::{
    XKB_KEY_0, XKB_KEY_NoSymbol, XKB_KEY_VoidSymbol, XKB_KEY_section,
};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::*;
use crate::xkbcomp::scanner::{_xkbcommon_lex, YyStype};

// Tokens (`enum yytokentype` of the bison-generated parser.h).
pub const END_OF_FILE: i32 = 0;
pub const ERROR_TOK: i32 = 255;
pub const XKB_KEYMAP: i32 = 1;
pub const XKB_KEYCODES: i32 = 2;
pub const XKB_TYPES: i32 = 3;
pub const XKB_SYMBOLS: i32 = 4;
pub const XKB_COMPATMAP: i32 = 5;
pub const XKB_GEOMETRY: i32 = 6;
pub const XKB_SEMANTICS: i32 = 7;
pub const XKB_LAYOUT: i32 = 8;
pub const INCLUDE: i32 = 10;
pub const OVERRIDE: i32 = 11;
pub const AUGMENT: i32 = 12;
pub const REPLACE: i32 = 13;
pub const ALTERNATE: i32 = 14;
pub const VIRTUAL_MODS: i32 = 20;
pub const TYPE: i32 = 21;
pub const INTERPRET: i32 = 22;
pub const ACTION_TOK: i32 = 23;
pub const KEY: i32 = 24;
pub const ALIAS: i32 = 25;
pub const GROUP: i32 = 26;
pub const MODIFIER_MAP: i32 = 27;
pub const INDICATOR: i32 = 28;
pub const SHAPE: i32 = 29;
pub const KEYS: i32 = 30;
pub const ROW: i32 = 31;
pub const SECTION: i32 = 32;
pub const OVERLAY: i32 = 33;
pub const TEXT: i32 = 34;
pub const OUTLINE: i32 = 35;
pub const SOLID: i32 = 36;
pub const LOGO: i32 = 37;
pub const VIRTUAL: i32 = 38;
pub const EQUALS: i32 = 40;
pub const PLUS: i32 = 41;
pub const MINUS: i32 = 42;
pub const DIVIDE: i32 = 43;
pub const TIMES: i32 = 44;
pub const OBRACE: i32 = 45;
pub const CBRACE: i32 = 46;
pub const OPAREN: i32 = 47;
pub const CPAREN: i32 = 48;
pub const OBRACKET: i32 = 49;
pub const CBRACKET: i32 = 50;
pub const DOT: i32 = 51;
pub const COMMA: i32 = 52;
pub const SEMI: i32 = 53;
pub const EXCLAM: i32 = 54;
pub const INVERT: i32 = 55;
pub const STRING: i32 = 60;
pub const DECIMAL_DIGIT: i32 = 61;
pub const INTEGER: i32 = 62;
pub const FLOAT: i32 = 63;
pub const IDENT: i32 = 64;
pub const KEYNAME: i32 = 65;
pub const PARTIAL: i32 = 70;
pub const DEFAULT: i32 = 71;
pub const HIDDEN: i32 = 72;
pub const ALPHANUMERIC_KEYS: i32 = 73;
pub const MODIFIER_KEYS: i32 = 74;
pub const KEYPAD_KEYS: i32 = 75;
pub const FUNCTION_KEYS: i32 = 76;
pub const ALTERNATE_GROUP: i32 = 77;

/// The tokens in declaration order (bison's symbol order) with their names.
static TOKEN_NAMES: &[(i32, &str)] = &[
    (END_OF_FILE, "end of file"),
    (ERROR_TOK, "invalid token"),
    (XKB_KEYMAP, "xkb_keymap"),
    (XKB_KEYCODES, "xkb_keycodes"),
    (XKB_TYPES, "xkb_types"),
    (XKB_SYMBOLS, "xkb_symbols"),
    (XKB_COMPATMAP, "xkb_compatibility"),
    (XKB_GEOMETRY, "xkb_geometry"),
    (XKB_SEMANTICS, "xkb_semantics"),
    (XKB_LAYOUT, "xkb_layout"),
    (INCLUDE, "include"),
    (OVERRIDE, "override"),
    (AUGMENT, "augment"),
    (REPLACE, "replace"),
    (ALTERNATE, "alternate"),
    (VIRTUAL_MODS, "virtual_modifiers"),
    (TYPE, "type"),
    (INTERPRET, "interpret"),
    (ACTION_TOK, "action"),
    (KEY, "key"),
    (ALIAS, "alias"),
    (GROUP, "group"),
    (MODIFIER_MAP, "modifier_map"),
    (INDICATOR, "indicator"),
    (SHAPE, "shape"),
    (KEYS, "keys"),
    (ROW, "row"),
    (SECTION, "section"),
    (OVERLAY, "overlay"),
    (TEXT, "text"),
    (OUTLINE, "outline"),
    (SOLID, "solid"),
    (LOGO, "logo"),
    (VIRTUAL, "virtual"),
    (EQUALS, "="),
    (PLUS, "+"),
    (MINUS, "-"),
    (DIVIDE, "/"),
    (TIMES, "*"),
    (OBRACE, "{"),
    (CBRACE, "}"),
    (OPAREN, "("),
    (CPAREN, ")"),
    (OBRACKET, "["),
    (CBRACKET, "]"),
    (DOT, "."),
    (COMMA, ","),
    (SEMI, ";"),
    (EXCLAM, "!"),
    (INVERT, "~"),
    (STRING, "string literal"),
    (DECIMAL_DIGIT, "decimal digit"),
    (INTEGER, "integer literal"),
    (FLOAT, "float literal"),
    (IDENT, "identifier"),
    (KEYNAME, "key name"),
    (PARTIAL, "partial"),
    (DEFAULT, "default"),
    (HIDDEN, "hidden"),
    (ALPHANUMERIC_KEYS, "alphanumeric_keys"),
    (MODIFIER_KEYS, "modifier_keys"),
    (KEYPAD_KEYS, "keypad_keys"),
    (FUNCTION_KEYS, "function_keys"),
    (ALTERNATE_GROUP, "alternate_group"),
];

fn token_index(tok: i32) -> usize {
    TOKEN_NAMES
        .iter()
        .position(|(t, _)| *t == tok)
        .unwrap_or(usize::MAX)
}

fn token_name(tok: i32) -> &'static str {
    TOKEN_NAMES
        .iter()
        .find(|(t, _)| *t == tok)
        .map(|(_, n)| *n)
        .unwrap_or("invalid token")
}

/// Bison's YYARGS_MAX - 1: the maximum number of expected tokens reported.
const YYARGS_MAX_EXPECTED: usize = 4;

/// `yyparse` result: `Err` is a syntax error, YYERROR or YYABORT (non-zero return).
type PResult<T> = Result<T, ()>;

fn is_flag(t: i32) -> bool {
    matches!(
        t,
        PARTIAL
            | DEFAULT
            | HIDDEN
            | ALPHANUMERIC_KEYS
            | MODIFIER_KEYS
            | KEYPAD_KEYS
            | FUNCTION_KEYS
            | ALTERNATE_GROUP
    )
}

fn is_composite_type(t: i32) -> bool {
    matches!(t, XKB_KEYMAP | XKB_SEMANTICS | XKB_LAYOUT)
}

fn is_file_type(t: i32) -> bool {
    matches!(
        t,
        XKB_KEYCODES | XKB_TYPES | XKB_COMPATMAP | XKB_SYMBOLS | XKB_GEOMETRY
    )
}

fn is_merge_mode(t: i32) -> bool {
    matches!(t, INCLUDE | AUGMENT | OVERRIDE | REPLACE | ALTERNATE)
}

fn is_element(t: i32) -> bool {
    matches!(
        t,
        ACTION_TOK
            | INTERPRET
            | TYPE
            | KEY
            | GROUP
            | MODIFIER_MAP
            | INDICATOR
            | SHAPE
            | ROW
            | SECTION
            | TEXT
    )
}

fn is_field_spec(t: i32) -> bool {
    t == IDENT || t == DEFAULT || is_element(t)
}

fn is_keysym_lit(t: i32) -> bool {
    matches!(t, IDENT | SECTION | DECIMAL_DIGIT | INTEGER)
}

fn starts_expr(t: i32) -> bool {
    matches!(
        t,
        MINUS
            | PLUS
            | EXCLAM
            | INVERT
            | OPAREN
            | OBRACE
            | STRING
            | INTEGER
            | DECIMAL_DIGIT
            | FLOAT
            | KEYNAME
    ) || is_field_spec(t)
}

/// A buffered token.
struct Token<'a> {
    tok: i32,
    val: YyStype<'a>,
    /// `scanner->token_pos` when the token was scanned.
    token_pos: usize,
}

/// `struct parser_param`.
struct ParserParam<'s, 'a> {
    ctx: Rc<Context>,
    scanner: &'s mut Scanner<'a>,
    rtrn: Option<XkbFile>,
    more_maps: bool,
    /// Lookahead tokens.
    la: VecDeque<Token<'a>>,
}

macro_rules! parser_err {
    ($param:expr, $id:expr, $($arg:tt)+) => { scanner_err!(*$param.scanner, $id, $($arg)+) };
}

macro_rules! parser_warn {
    ($param:expr, $id:expr, $($arg:tt)+) => { scanner_warn!(*$param.scanner, $id, $($arg)+) };
}

macro_rules! parser_vrb {
    ($param:expr, $vrb:expr, $id:expr, $($arg:tt)+) => {
        scanner_vrb!(*$param.scanner, $vrb, $id, $($arg)+)
    };
}

impl<'s, 'a> ParserParam<'s, 'a> {
    fn new(ctx: &Rc<Context>, scanner: &'s mut Scanner<'a>) -> Self {
        Self {
            ctx: ctx.clone(),
            scanner,
            rtrn: None,
            more_maps: false,
            la: VecDeque::new(),
        }
    }

    fn fill(&mut self, n: usize) {
        while self.la.len() <= n {
            let mut val = YyStype::None;
            let tok = _xkbcommon_lex(&mut val, self.scanner);
            let token_pos = self.scanner.token_pos;
            self.la.push_back(Token {
                tok,
                val,
                token_pos,
            });
        }
    }

    /// The token `n` positions ahead (0 = the lookahead).
    fn peek_n(&mut self, n: usize) -> i32 {
        self.fill(n);
        self.la[n].tok
    }

    fn peek(&mut self) -> i32 {
        self.peek_n(0)
    }

    /// Consume the lookahead token. The scanner location points at it, so that the
    /// messages of the semantic actions refer to it.
    fn next(&mut self) -> Token<'a> {
        self.fill(0);
        let t = self.la.pop_front().unwrap_or(Token {
            tok: END_OF_FILE,
            val: YyStype::None,
            token_pos: 0,
        });
        self.scanner.token_pos = t.token_pos;
        t
    }

    /// `_xkbcommon_error` with bison's detailed message.
    fn syntax_error<T>(&mut self, expected: &[i32]) -> PResult<T> {
        self.fill(0);
        let tok = self.la[0].tok;
        self.scanner.token_pos = self.la[0].token_pos;
        let mut msg = format!("syntax error, unexpected {}", token_name(tok));
        if !expected.is_empty() && expected.len() <= YYARGS_MAX_EXPECTED {
            let mut exp = expected.to_vec();
            exp.sort_by_key(|&t| token_index(t));
            for (i, t) in exp.iter().enumerate() {
                msg.push_str(if i == 0 { ", expecting " } else { " or " });
                msg.push_str(token_name(*t));
            }
        }
        parser_err!(self, XKB_ERROR_INVALID_XKB_SYNTAX, "{}", msg);
        Err(())
    }

    fn expect(&mut self, tok: i32, expected: &[i32]) -> PResult<Token<'a>> {
        if self.peek() != tok {
            return self.syntax_error(expected);
        }
        Ok(self.next())
    }

    fn intern(&self, s: &str) -> Atom {
        xkb_atom_intern(&self.ctx, s)
    }

    // --- Values ----------------------------------------------------------------

    fn take_str(t: Token<'a>) -> Vec<u8> {
        match t.val {
            YyStype::Str(s) => s,
            _ => Vec::new(),
        }
    }

    fn take_num(t: &Token<'a>) -> i64 {
        match t.val {
            YyStype::Num(n) => n,
            _ => 0,
        }
    }

    // --- Grammar ---------------------------------------------------------------

    /// XkbFile: XkbCompositeMap | XkbMapConfig | END_OF_FILE
    fn xkb_file(&mut self) -> PResult<()> {
        if self.peek() == END_OF_FILE {
            self.next();
            self.rtrn = None;
            self.more_maps = false;
            return Ok(());
        }
        let flags = self.opt_flags();
        let t = self.peek();
        if is_composite_type(t) {
            let file = self.xkb_composite_map(flags)?;
            self.rtrn = Some(file);
            self.more_maps = true;
            // $accept: XkbFile $end
            if self.peek() != END_OF_FILE {
                self.rtrn = None;
                return self.syntax_error(&[END_OF_FILE]);
            }
            Ok(())
        } else if is_file_type(t) {
            let file = self.xkb_map_config_after_flags(flags)?;
            self.rtrn = Some(file);
            self.more_maps = true;
            // YYACCEPT
            Ok(())
        } else {
            self.syntax_error(&[])
        }
    }

    /// XkbCompositeMap: OptFlags XkbCompositeType OptMapName OBRACE XkbMapConfigList CBRACE SEMI
    fn xkb_composite_map(&mut self, flags: XkbMapFlags) -> PResult<XkbFile> {
        self.next(); // XkbCompositeType: all are FILE_TYPE_KEYMAP
        let name = self.opt_map_name();
        self.expect(OBRACE, &[OBRACE])?;
        let mut files = Vec::new();
        loop {
            let t = self.peek();
            if t == CBRACE {
                break;
            }
            if is_flag(t) || is_file_type(t) {
                files.push(self.xkb_map_config()?);
                continue;
            }
            return self.syntax_error(&[]);
        }
        self.next();
        self.expect(SEMI, &[SEMI])?;
        let mut file = XkbFileCreate(FILE_TYPE_KEYMAP, name, Vec::new(), flags);
        file.files = files;
        Ok(file)
    }

    /// XkbMapConfig: OptFlags FileType OptMapName OBRACE DeclList CBRACE SEMI
    fn xkb_map_config(&mut self) -> PResult<XkbFile> {
        let flags = self.opt_flags();
        if !is_file_type(self.peek()) {
            return self.syntax_error(&[]);
        }
        self.xkb_map_config_after_flags(flags)
    }

    fn xkb_map_config_after_flags(&mut self, flags: XkbMapFlags) -> PResult<XkbFile> {
        let file_type = match self.next().tok {
            XKB_KEYCODES => FILE_TYPE_KEYCODES,
            XKB_TYPES => FILE_TYPE_TYPES,
            XKB_COMPATMAP => FILE_TYPE_COMPAT,
            XKB_SYMBOLS => FILE_TYPE_SYMBOLS,
            _ => FILE_TYPE_GEOMETRY,
        };
        let name = self.opt_map_name();
        self.expect(OBRACE, &[OBRACE])?;
        let defs = self.decl_list()?;
        self.next(); // CBRACE (checked by decl_list)
        self.expect(SEMI, &[SEMI])?;
        Ok(XkbFileCreate(file_type, name, defs, flags))
    }

    /// OptFlags: Flags | <empty>
    fn opt_flags(&mut self) -> XkbMapFlags {
        let mut flags = 0;
        loop {
            let f = match self.peek() {
                PARTIAL => MAP_IS_PARTIAL,
                DEFAULT => MAP_IS_DEFAULT,
                HIDDEN => MAP_IS_HIDDEN,
                ALPHANUMERIC_KEYS => MAP_HAS_ALPHANUMERIC,
                MODIFIER_KEYS => MAP_HAS_MODIFIER,
                KEYPAD_KEYS => MAP_HAS_KEYPAD,
                FUNCTION_KEYS => MAP_HAS_FN,
                ALTERNATE_GROUP => MAP_IS_ALTGR,
                _ => return flags,
            };
            self.next();
            flags |= f;
        }
    }

    /// OptMapName: MapName | <empty>
    fn opt_map_name(&mut self) -> Option<String> {
        if self.peek() == STRING {
            let t = self.next();
            Some(String::from_utf8_lossy(&Self::take_str(t)).into_owned())
        } else {
            None
        }
    }

    /// DeclList: DeclList Decl | DeclList OptMergeMode VModDecl | <empty>
    /// Stops at (without consuming) the closing CBRACE.
    fn decl_list(&mut self) -> PResult<Vec<Stmt>> {
        let mut defs = Vec::new();
        loop {
            if self.peek() == CBRACE {
                return Ok(defs);
            }
            self.decl(&mut defs)?;
        }
    }

    /// MergeMode
    fn merge_mode(&mut self) -> MergeMode {
        match self.next().tok {
            INCLUDE => MERGE_DEFAULT,
            AUGMENT => MERGE_AUGMENT,
            OVERRIDE => MERGE_OVERRIDE,
            REPLACE => MERGE_REPLACE,
            _ => {
                // This used to be MERGE_ALT_FORM. This functionality was
                // unused and has been removed.
                parser_warn!(
                    self,
                    XKB_LOG_MESSAGE_NO_ID,
                    "ignored unsupported legacy merge mode \"alternate\""
                );
                MERGE_DEFAULT
            }
        }
    }

    /// Decl
    fn decl(&mut self, defs: &mut Vec<Stmt>) -> PResult<()> {
        let mut merge = MERGE_DEFAULT;
        if is_merge_mode(self.peek()) {
            merge = self.merge_mode();
            if self.peek() == STRING {
                // MergeMode STRING
                let t = self.next();
                let s = String::from_utf8_lossy(&Self::take_str(t)).into_owned();
                if let Some(incl) = IncludeCreate(&self.ctx, &s, merge) {
                    defs.push(Stmt::Include(incl));
                }
                return Ok(());
            }
        }
        let t = self.peek();
        let t1 = if matches!(
            t,
            INTERPRET | TYPE | KEY | MODIFIER_MAP | GROUP | INDICATOR | SHAPE | SECTION | TEXT
        ) {
            self.peek_n(1)
        } else {
            END_OF_FILE
        };
        match t {
            VIRTUAL_MODS => {
                for mut vmod in self.vmod_decl()? {
                    vmod.merge = merge;
                    defs.push(Stmt::VMod(vmod));
                }
            }
            INTERPRET if is_keysym_lit(t1) || t1 == STRING => {
                let mut def = self.interpret_decl()?;
                def.merge = merge;
                defs.push(Stmt::Interp(def));
            }
            KEYNAME => {
                let mut def = self.key_name_decl()?;
                def.merge = merge;
                defs.push(Stmt::Keycode(def));
            }
            ALIAS => {
                let mut def = self.key_alias_decl()?;
                def.merge = merge;
                defs.push(Stmt::Alias(def));
            }
            TYPE if t1 == STRING => {
                let mut def = self.key_type_decl()?;
                def.merge = merge;
                defs.push(Stmt::Type(def));
            }
            KEY if t1 == KEYNAME => {
                let mut def = self.symbols_decl()?;
                def.merge = merge;
                defs.push(Stmt::Symbols(def));
            }
            MODIFIER_MAP if t1 == IDENT || t1 == DEFAULT => {
                let mut def = self.mod_map_decl()?;
                def.merge = merge;
                defs.push(Stmt::ModMap(def));
            }
            GROUP if t1 == INTEGER || t1 == DECIMAL_DIGIT => {
                let mut def = self.group_compat_decl()?;
                def.merge = merge;
                defs.push(Stmt::GroupCompat(def));
            }
            INDICATOR if t1 == STRING => {
                let mut def = self.led_map_decl()?;
                def.merge = merge;
                defs.push(Stmt::LedMap(def));
            }
            INDICATOR if t1 == INTEGER || t1 == DECIMAL_DIGIT => {
                let mut def = self.led_name_decl()?;
                def.merge = merge;
                defs.push(Stmt::LedName(def));
            }
            VIRTUAL => {
                let mut def = self.led_name_decl()?;
                def.merge = merge;
                defs.push(Stmt::LedName(def));
            }
            SHAPE if t1 == STRING => self.shape_decl()?,
            SECTION if t1 == STRING => self.section_decl()?,
            TEXT if t1 == STRING => self.doodad_decl()?,
            OUTLINE | SOLID | LOGO => self.doodad_decl()?,
            _ if t == EXCLAM || is_field_spec(t) => {
                let mut def = self.var_decl()?;
                def.merge = merge;
                defs.push(Stmt::Var(def));
            }
            _ => return self.syntax_error(&[]),
        }
        Ok(())
    }

    /// VarDecl: Lhs EQUALS Expr SEMI | Ident SEMI | EXCLAM Ident SEMI
    fn var_decl(&mut self) -> PResult<VarDef> {
        let t = self.peek();
        if t == EXCLAM {
            self.next();
            let ident = self.ident()?;
            self.expect(SEMI, &[SEMI])?;
            return Ok(BoolVarCreate(ident, false));
        }
        if (t == IDENT || t == DEFAULT) && self.peek_n(1) == SEMI {
            let ident = self.ident()?;
            self.next();
            return Ok(BoolVarCreate(ident, true));
        }
        let lhs = self.lhs()?;
        self.expect(EQUALS, &[EQUALS])?;
        let expr = self.expr()?;
        self.expect(SEMI, &[])?;
        Ok(VarCreate(Some(lhs), expr))
    }

    /// KeyNameDecl: KEYNAME EQUALS KeyCode SEMI
    fn key_name_decl(&mut self) -> PResult<KeycodeDef> {
        let name = self.keyname_atom();
        self.expect(EQUALS, &[EQUALS])?;
        let t = self.peek();
        if t != INTEGER && t != DECIMAL_DIGIT {
            return self.syntax_error(&[DECIMAL_DIGIT, INTEGER]);
        }
        let code = Self::take_num(&self.next());
        self.expect(SEMI, &[SEMI])?;
        Ok(KeycodeCreate(name, code))
    }

    fn keyname_atom(&mut self) -> Atom {
        match self.next().val {
            YyStype::Atom(a) => a,
            _ => XKB_ATOM_NONE,
        }
    }

    /// KeyAliasDecl: ALIAS KEYNAME EQUALS KEYNAME SEMI
    fn key_alias_decl(&mut self) -> PResult<KeyAliasDef> {
        self.next();
        if self.peek() != KEYNAME {
            return self.syntax_error(&[KEYNAME]);
        }
        let alias = self.keyname_atom();
        self.expect(EQUALS, &[EQUALS])?;
        if self.peek() != KEYNAME {
            return self.syntax_error(&[KEYNAME]);
        }
        let real = self.keyname_atom();
        self.expect(SEMI, &[SEMI])?;
        Ok(KeyAliasCreate(alias, real))
    }

    /// VModDecl: VIRTUAL_MODS VModDefList SEMI
    fn vmod_decl(&mut self) -> PResult<Vec<VModDef>> {
        self.next();
        let mut list = vec![self.vmod_def()?];
        while self.peek() == COMMA {
            self.next();
            list.push(self.vmod_def()?);
        }
        self.expect(SEMI, &[])?;
        Ok(list)
    }

    /// VModDef: Ident | Ident EQUALS Expr
    fn vmod_def(&mut self) -> PResult<VModDef> {
        let ident = self.ident()?;
        if self.peek() == EQUALS {
            self.next();
            let expr = self.expr()?;
            Ok(VModCreate(ident, Some(expr)))
        } else {
            Ok(VModCreate(ident, None))
        }
    }

    /// InterpretDecl: INTERPRET InterpretMatch OBRACE VarDeclList CBRACE SEMI
    fn interpret_decl(&mut self) -> PResult<InterpDef> {
        self.next();
        // InterpretMatch: KeySym PLUS Expr | KeySym
        let sym = self.keysym()?;
        let mut def = if self.peek() == PLUS {
            self.next();
            let expr = self.expr()?;
            InterpCreate(sym, Some(expr))
        } else {
            InterpCreate(sym, None)
        };
        self.expect(OBRACE, &[PLUS, OBRACE])?;
        def.def = self.var_decl_list()?;
        self.expect(SEMI, &[SEMI])?;
        Ok(def)
    }

    /// VarDeclList: VarDeclList VarDecl | <empty>, followed by CBRACE (consumed).
    fn var_decl_list(&mut self) -> PResult<Vec<VarDef>> {
        let mut list = Vec::new();
        loop {
            let t = self.peek();
            if t == CBRACE {
                self.next();
                return Ok(list);
            }
            if t == EXCLAM || is_field_spec(t) {
                list.push(self.var_decl()?);
            } else {
                return self.syntax_error(&[]);
            }
        }
    }

    /// KeyTypeDecl: TYPE String OBRACE VarDeclList CBRACE SEMI
    fn key_type_decl(&mut self) -> PResult<KeyTypeDef> {
        self.next();
        let name = self.string_atom();
        self.expect(OBRACE, &[OBRACE])?;
        let body = self.var_decl_list()?;
        self.expect(SEMI, &[SEMI])?;
        Ok(KeyTypeCreate(name, body))
    }

    fn string_atom(&mut self) -> Atom {
        let t = self.next();
        let s = String::from_utf8_lossy(&Self::take_str(t)).into_owned();
        self.intern(&s)
    }

    /// SymbolsDecl: KEY KEYNAME OBRACE OptSymbolsBody CBRACE SEMI
    fn symbols_decl(&mut self) -> PResult<SymbolsDef> {
        self.next();
        let name = self.keyname_atom();
        self.expect(OBRACE, &[OBRACE])?;
        let mut body = Vec::new();
        if self.peek() != CBRACE {
            // SymbolsBody: SymbolsBody COMMA SymbolsVarDecl | SymbolsVarDecl
            body.push(self.symbols_var_decl()?);
            while self.peek() == COMMA {
                self.next();
                body.push(self.symbols_var_decl()?);
            }
        }
        self.expect(CBRACE, &[])?;
        self.expect(SEMI, &[SEMI])?;
        Ok(SymbolsCreate(name, body))
    }

    /// SymbolsVarDecl
    fn symbols_var_decl(&mut self) -> PResult<VarDef> {
        let t = self.peek();
        if t == EXCLAM {
            self.next();
            let ident = self.ident()?;
            return Ok(BoolVarCreate(ident, false));
        }
        if t == OBRACKET {
            let list = self.multi_keysym_or_action_list()?;
            return Ok(VarCreateList(None, list));
        }
        if (t == IDENT || t == DEFAULT) && matches!(self.peek_n(1), COMMA | CBRACE) {
            let ident = self.ident()?;
            return Ok(BoolVarCreate(ident, true));
        }
        if !is_field_spec(t) {
            return self.syntax_error(&[]);
        }
        let lhs = self.lhs()?;
        self.expect(EQUALS, &[EQUALS])?;
        if self.peek() == OBRACKET {
            let list = self.multi_keysym_or_action_list()?;
            Ok(VarCreateList(Some(lhs), list))
        } else {
            let expr = self.expr()?;
            Ok(VarCreate(Some(lhs), expr))
        }
    }

    /// Whether the token at `n` starts an action (FieldSpec OPAREN).
    fn is_action_at(&mut self, n: usize) -> bool {
        let t = self.peek_n(n);
        if t == IDENT || t == SECTION {
            self.peek_n(n + 1) == OPAREN
        } else {
            is_field_spec(t)
        }
    }

    /// MultiKeySymOrActionList: the list of levels, i.e. `$$` with its siblings.
    fn multi_keysym_or_action_list(&mut self) -> PResult<Vec<ExprDef>> {
        self.next(); // OBRACKET
        // NoSymbolOrActionList
        let mut n: u32 = 0;
        let mut comma = false;
        if self.peek() == OBRACE && self.peek_n(1) == CBRACE {
            self.next();
            self.next();
            n = 1;
            while self.peek() == COMMA {
                if self.peek_n(1) == OBRACE && self.peek_n(2) == CBRACE {
                    self.next();
                    self.next();
                    self.next();
                    n += 1;
                } else {
                    self.next();
                    comma = true;
                    break;
                }
            }
        }
        if !comma {
            if self.peek() == CBRACKET {
                // OBRACKET NoSymbolOrActionList CBRACKET
                self.next();
                return Ok(vec![ExprEmptyList()]);
            }
            if n > 0 {
                return self.syntax_error(&[CBRACKET, COMMA]);
            }
        }
        // Decide between MultiKeySymList and MultiActionList.
        let t = self.peek();
        let is_actions = if t == OBRACE {
            self.is_action_at(1)
        } else if is_keysym_lit(t) || t == STRING {
            self.is_action_at(0)
        } else if is_field_spec(t) {
            true
        } else {
            return self.syntax_error(&[]);
        };
        let mut list = if is_actions {
            let mut list = self.multi_action_list()?;
            // Prepend n times NoAction()
            for _ in 0..n {
                list.insert(0, ExprCreateActionList(Vec::new()));
            }
            list
        } else {
            let mut list = self.multi_keysym_list()?;
            // Prepend n times NoSymbol
            for _ in 0..n {
                list.insert(0, ExprCreateKeySymList(XKB_KEY_NoSymbol));
            }
            list
        };
        self.expect(CBRACKET, &[CBRACKET, COMMA])?;
        list.shrink_to_fit();
        Ok(list)
    }

    /// MultiActionList: (Action | Actions) separated by COMMA
    fn multi_action_list(&mut self) -> PResult<Vec<ExprDef>> {
        let mut list = Vec::new();
        loop {
            if self.peek() == OBRACE {
                list.push(self.actions()?);
            } else {
                let action = self.action()?;
                list.push(ExprCreateActionList(vec![action]));
            }
            if self.peek() != COMMA {
                return Ok(list);
            }
            self.next();
        }
    }

    /// MultiKeySymList: (KeySymLit | KeySyms) separated by COMMA
    fn multi_keysym_list(&mut self) -> PResult<Vec<ExprDef>> {
        let mut list = Vec::new();
        loop {
            let t = self.peek();
            if t == OBRACE {
                self.next();
                if self.peek() == CBRACE {
                    // OBRACE CBRACE
                    self.next();
                    list.push(ExprCreateKeySymList(XKB_KEY_NoSymbol));
                } else {
                    // OBRACE KeySymList CBRACE
                    let syms = self.keysym_list()?;
                    self.expect(CBRACE, &[CBRACE, COMMA])?;
                    list.push(syms);
                }
            } else if t == STRING {
                // NonEmptyKeySyms: STRING
                let tok = self.next();
                let s = Self::take_str(tok);
                let expr = ExprCreateKeySymList(XKB_KEY_NoSymbol);
                let Some(expr) = ExprKeySymListAppendString(self.scanner, expr, &s) else {
                    return Err(()); // YYERROR
                };
                list.push(expr);
            } else if is_keysym_lit(t) {
                let sym = self.keysym_lit();
                list.push(ExprCreateKeySymList(sym));
            } else {
                return self.syntax_error(&[]);
            }
            if self.peek() != COMMA {
                return Ok(list);
            }
            self.next();
        }
    }

    /// KeySymList: (KeySymLit | STRING) separated by COMMA
    fn keysym_list(&mut self) -> PResult<ExprDef> {
        let mut expr: Option<ExprDef> = None;
        loop {
            let t = self.peek();
            if t == STRING {
                let tok = self.next();
                let s = Self::take_str(tok);
                let e = expr
                    .take()
                    .unwrap_or_else(|| ExprCreateKeySymList(XKB_KEY_NoSymbol));
                match ExprKeySymListAppendString(self.scanner, e, &s) {
                    Some(e) => expr = Some(e),
                    None => return Err(()), // YYERROR
                }
            } else if is_keysym_lit(t) {
                let sym = self.keysym_lit();
                expr = Some(match expr.take() {
                    Some(e) => ExprAppendKeySymList(e, sym),
                    None => ExprCreateKeySymList(sym),
                });
            } else {
                return self.syntax_error(&[]);
            }
            if self.peek() != COMMA {
                return Ok(expr.unwrap_or_else(|| ExprCreateKeySymList(XKB_KEY_NoSymbol)));
            }
            self.next();
        }
    }

    /// GroupCompatDecl: GROUP Integer EQUALS Expr SEMI
    fn group_compat_decl(&mut self) -> PResult<GroupCompatDef> {
        self.next();
        let group = Self::take_num(&self.next());
        self.expect(EQUALS, &[EQUALS])?;
        let expr = self.expr()?;
        self.expect(SEMI, &[])?;
        Ok(GroupCompatCreate(group, expr))
    }

    /// ModMapDecl: MODIFIER_MAP Ident OBRACE KeyOrKeySymList CBRACE SEMI
    fn mod_map_decl(&mut self) -> PResult<ModMapDef> {
        self.next();
        let ident = self.ident()?;
        self.expect(OBRACE, &[OBRACE])?;
        let mut keys = Vec::new();
        loop {
            // KeyOrKeySym: KEYNAME | KeySym
            if self.peek() == KEYNAME {
                let name = self.keyname_atom();
                keys.push(ExprCreateKeyName(name));
            } else {
                let sym = self.keysym()?;
                keys.push(ExprCreateKeySym(sym));
            }
            if self.peek() != COMMA {
                break;
            }
            self.next();
        }
        self.expect(CBRACE, &[CBRACE, COMMA])?;
        self.expect(SEMI, &[SEMI])?;
        Ok(ModMapCreate(ident, keys))
    }

    /// LedMapDecl: INDICATOR String OBRACE VarDeclList CBRACE SEMI
    fn led_map_decl(&mut self) -> PResult<LedMapDef> {
        self.next();
        let name = self.string_atom();
        self.expect(OBRACE, &[OBRACE])?;
        let body = self.var_decl_list()?;
        self.expect(SEMI, &[SEMI])?;
        Ok(LedMapCreate(name, body))
    }

    /// LedNameDecl: INDICATOR Integer EQUALS Expr SEMI | VIRTUAL INDICATOR Integer EQUALS Expr SEMI
    fn led_name_decl(&mut self) -> PResult<LedNameDef> {
        let virtual_ = self.next().tok == VIRTUAL;
        if virtual_ {
            self.expect(INDICATOR, &[INDICATOR])?;
        }
        let t = self.peek();
        if t != INTEGER && t != DECIMAL_DIGIT {
            return self.syntax_error(&[DECIMAL_DIGIT, INTEGER]);
        }
        let ndx = Self::take_num(&self.next());
        self.expect(EQUALS, &[EQUALS])?;
        let expr = self.expr()?;
        self.expect(SEMI, &[])?;
        Ok(LedNameCreate(ndx, expr, virtual_))
    }

    /// ShapeDecl: SHAPE String OBRACE OutlineList CBRACE SEMI | SHAPE String OBRACE CoordList CBRACE SEMI
    fn shape_decl(&mut self) -> PResult<()> {
        self.next();
        self.next(); // String
        self.expect(OBRACE, &[OBRACE])?;
        if self.peek() == OBRACKET {
            self.coord_list()?;
        } else {
            // OutlineList: OutlineList COMMA OutlineInList | OutlineInList
            loop {
                self.outline_in_list()?;
                if self.peek() != COMMA {
                    break;
                }
                self.next();
            }
        }
        self.expect(CBRACE, &[CBRACE, COMMA])?;
        self.expect(SEMI, &[SEMI])?;
        Ok(())
    }

    /// OutlineInList: OBRACE CoordList CBRACE | Ident EQUALS OBRACE CoordList CBRACE | Ident EQUALS Expr
    fn outline_in_list(&mut self) -> PResult<()> {
        if self.peek() == OBRACE {
            self.next();
            self.coord_list()?;
            self.expect(CBRACE, &[CBRACE, COMMA])?;
            return Ok(());
        }
        self.ident()?;
        self.expect(EQUALS, &[EQUALS])?;
        if self.peek() == OBRACE && self.peek_n(1) == OBRACKET {
            self.next();
            self.coord_list()?;
            self.expect(CBRACE, &[CBRACE, COMMA])?;
        } else {
            self.expr()?;
        }
        Ok(())
    }

    /// CoordList: CoordList COMMA Coord | Coord
    fn coord_list(&mut self) -> PResult<()> {
        loop {
            // Coord: OBRACKET SignedNumber COMMA SignedNumber CBRACKET
            self.expect(OBRACKET, &[OBRACKET])?;
            self.signed_number()?;
            self.expect(COMMA, &[COMMA])?;
            self.signed_number()?;
            self.expect(CBRACKET, &[CBRACKET])?;
            if self.peek() != COMMA || self.peek_n(1) != OBRACKET {
                return Ok(());
            }
            self.next();
        }
    }

    /// SignedNumber: MINUS Number | Number
    fn signed_number(&mut self) -> PResult<i64> {
        let neg = if self.peek() == MINUS {
            self.next();
            true
        } else {
            false
        };
        let t = self.peek();
        if !matches!(t, FLOAT | DECIMAL_DIGIT | INTEGER) {
            return self.syntax_error(if neg {
                &[DECIMAL_DIGIT, INTEGER, FLOAT]
            } else {
                &[MINUS, DECIMAL_DIGIT, INTEGER, FLOAT]
            });
        }
        let n = Self::take_num(&self.next());
        Ok(if neg { n.wrapping_neg() } else { n })
    }

    /// SectionDecl: SECTION String OBRACE SectionBody CBRACE SEMI
    fn section_decl(&mut self) -> PResult<()> {
        self.next();
        self.next(); // String
        self.expect(OBRACE, &[OBRACE])?;
        // SectionBody: SectionBody SectionBodyItem | SectionBodyItem
        loop {
            self.section_body_item()?;
            if self.peek() == CBRACE {
                break;
            }
        }
        self.next();
        self.expect(SEMI, &[SEMI])?;
        Ok(())
    }

    /// SectionBodyItem
    fn section_body_item(&mut self) -> PResult<()> {
        let t = self.peek();
        let t1 = self.peek_n(1);
        match t {
            ROW if t1 == OBRACE => {
                self.next();
                self.next();
                // RowBody: RowBody RowBodyItem | RowBodyItem
                loop {
                    // RowBodyItem: KEYS OBRACE Keys CBRACE SEMI | VarDecl
                    if self.peek() == KEYS {
                        self.next();
                        self.expect(OBRACE, &[OBRACE])?;
                        // Keys: Keys COMMA Key | Key
                        loop {
                            // Key: KEYNAME | OBRACE ExprList CBRACE
                            if self.peek() == KEYNAME {
                                self.next();
                            } else if self.peek() == OBRACE {
                                self.next();
                                self.expr_list()?;
                                self.expect(CBRACE, &[])?;
                            } else {
                                return self.syntax_error(&[OBRACE, KEYNAME]);
                            }
                            if self.peek() != COMMA {
                                break;
                            }
                            self.next();
                        }
                        self.expect(CBRACE, &[CBRACE, COMMA])?;
                        self.expect(SEMI, &[SEMI])?;
                    } else if self.peek() == EXCLAM || is_field_spec(self.peek()) {
                        self.var_decl()?;
                    } else {
                        return self.syntax_error(&[]);
                    }
                    if self.peek() == CBRACE {
                        break;
                    }
                }
                self.next();
                self.expect(SEMI, &[SEMI])?;
            }
            TEXT if t1 == STRING => self.doodad_decl()?,
            OUTLINE | SOLID | LOGO => self.doodad_decl()?,
            INDICATOR if t1 == STRING => {
                self.led_map_decl()?;
            }
            OVERLAY => {
                // OverlayDecl: OVERLAY String OBRACE OverlayKeyList CBRACE SEMI
                self.next();
                if self.peek() != STRING {
                    return self.syntax_error(&[STRING]);
                }
                self.next();
                self.expect(OBRACE, &[OBRACE])?;
                loop {
                    // OverlayKey: KEYNAME EQUALS KEYNAME
                    self.expect(KEYNAME, &[KEYNAME])?;
                    self.expect(EQUALS, &[EQUALS])?;
                    self.expect(KEYNAME, &[KEYNAME])?;
                    if self.peek() != COMMA {
                        break;
                    }
                    self.next();
                }
                self.expect(CBRACE, &[CBRACE, COMMA])?;
                self.expect(SEMI, &[SEMI])?;
            }
            _ if t == EXCLAM || is_field_spec(t) => {
                self.var_decl()?;
            }
            _ => return self.syntax_error(&[]),
        }
        Ok(())
    }

    /// DoodadDecl: DoodadType String OBRACE VarDeclList CBRACE SEMI
    fn doodad_decl(&mut self) -> PResult<()> {
        self.next();
        if self.peek() != STRING {
            return self.syntax_error(&[STRING]);
        }
        self.next();
        self.expect(OBRACE, &[OBRACE])?;
        self.var_decl_list()?;
        self.expect(SEMI, &[SEMI])?;
        Ok(())
    }

    /// FieldSpec: Ident | Element
    fn field_spec(&mut self) -> PResult<Atom> {
        let t = self.peek();
        let lit = match t {
            IDENT | DEFAULT => return self.ident(),
            ACTION_TOK => "action",
            INTERPRET => "interpret",
            TYPE => "type",
            KEY => "key",
            GROUP => "group",
            MODIFIER_MAP => "modifier_map",
            INDICATOR => "indicator",
            SHAPE => "shape",
            ROW => "row",
            SECTION => "section",
            TEXT => "text",
            _ => return self.syntax_error(&[]),
        };
        self.next();
        Ok(self.intern(lit))
    }

    /// Ident: IDENT | DEFAULT
    fn ident(&mut self) -> PResult<Atom> {
        match self.peek() {
            IDENT => {
                let t = self.next();
                let s = match t.val {
                    YyStype::Sval(s) => String::from_utf8_lossy(s).into_owned(),
                    _ => String::new(),
                };
                Ok(self.intern(&s))
            }
            DEFAULT => {
                self.next();
                Ok(self.intern("default"))
            }
            _ => self.syntax_error(&[IDENT, DEFAULT]),
        }
    }

    /// Lhs: FieldSpec | FieldSpec DOT FieldSpec | FieldSpec OBRACKET Expr CBRACKET
    ///    | FieldSpec DOT FieldSpec OBRACKET Expr CBRACKET
    fn lhs(&mut self) -> PResult<ExprDef> {
        let f = self.field_spec()?;
        self.lhs_rest(f)
    }

    fn lhs_rest(&mut self, f1: Atom) -> PResult<ExprDef> {
        match self.peek() {
            DOT => {
                self.next();
                let f2 = self.field_spec()?;
                if self.peek() == OBRACKET {
                    self.next();
                    let entry = self.expr()?;
                    self.expect(CBRACKET, &[])?;
                    Ok(ExprCreateArrayRef(f1, f2, entry))
                } else {
                    Ok(ExprCreateFieldRef(f1, f2))
                }
            }
            OBRACKET => {
                self.next();
                let entry = self.expr()?;
                self.expect(CBRACKET, &[])?;
                Ok(ExprCreateArrayRef(XKB_ATOM_NONE, f1, entry))
            }
            _ => Ok(ExprCreateIdent(f1)),
        }
    }

    /// Expr
    fn expr(&mut self) -> PResult<ExprDef> {
        self.expr_prec(0)
    }

    fn expr_prec(&mut self, min_prec: u8) -> PResult<ExprDef> {
        let mut left = self.expr_operand()?;
        loop {
            let t = self.peek();
            let (prec, op) = match t {
                PLUS => (1, STMT_EXPR_ADD),
                MINUS => (1, STMT_EXPR_SUBTRACT),
                TIMES => (2, STMT_EXPR_MULTIPLY),
                DIVIDE => (2, STMT_EXPR_DIVIDE),
                _ => return Ok(left),
            };
            if prec < min_prec {
                return Ok(left);
            }
            self.next();
            // %left: the right operand binds tighter.
            let right = self.expr_prec(prec + 1)?;
            left = ExprCreateBinary(op, left, right);
        }
    }

    /// An operand at the Expr level: `Lhs EQUALS Expr` or Term.
    fn expr_operand(&mut self) -> PResult<ExprDef> {
        if is_field_spec(self.peek()) {
            let f = self.field_spec()?;
            if self.peek() == OPAREN {
                return self.action_rest(f);
            }
            let lhs = self.lhs_rest(f)?;
            if self.peek() == EQUALS {
                // Expr: Lhs EQUALS Expr (%right EQUALS: shift)
                self.next();
                let right = self.expr()?;
                return Ok(ExprCreateBinary(STMT_EXPR_ASSIGN, lhs, right));
            }
            return Ok(lhs);
        }
        self.term()
    }

    /// Term
    fn term(&mut self) -> PResult<ExprDef> {
        let t = self.peek();
        match t {
            MINUS | PLUS | EXCLAM | INVERT => {
                self.next();
                let child = self.term()?;
                let op = match t {
                    MINUS => STMT_EXPR_NEGATE,
                    PLUS => STMT_EXPR_UNARY_PLUS,
                    EXCLAM => STMT_EXPR_NOT,
                    _ => STMT_EXPR_INVERT,
                };
                Ok(ExprCreateUnary(op, child))
            }
            OBRACE => self.actions(),
            OPAREN => {
                self.next();
                let expr = self.expr()?;
                self.expect(CPAREN, &[])?;
                Ok(expr)
            }
            STRING => {
                let atom = self.string_atom();
                Ok(ExprCreateString(atom))
            }
            INTEGER | DECIMAL_DIGIT => {
                let n = Self::take_num(&self.next());
                Ok(ExprCreateInteger(n))
            }
            FLOAT => {
                self.next();
                Ok(ExprCreateFloat())
            }
            KEYNAME => {
                let name = self.keyname_atom();
                Ok(ExprCreateKeyName(name))
            }
            _ if is_field_spec(t) => {
                let f = self.field_spec()?;
                if self.peek() == OPAREN {
                    return self.action_rest(f);
                }
                self.lhs_rest(f)
            }
            _ => self.syntax_error(&[]),
        }
    }

    /// FieldSpec OPAREN ExprList CPAREN, after FieldSpec.
    fn action_rest(&mut self, name: Atom) -> PResult<ExprDef> {
        self.expect(OPAREN, &[OPAREN])?;
        let (args, last_expr) = self.expr_list()?;
        if self.peek() != CPAREN {
            return self.syntax_error(if last_expr { &[] } else { &[CPAREN, COMMA] });
        }
        self.next();
        Ok(ExprCreateAction(name, args))
    }

    /// Action: FieldSpec OPAREN ExprList CPAREN
    fn action(&mut self) -> PResult<ExprDef> {
        let name = self.field_spec()?;
        self.action_rest(name)
    }

    /// Actions: NonEmptyActions | OBRACE CBRACE
    fn actions(&mut self) -> PResult<ExprDef> {
        self.next(); // OBRACE
        if self.peek() == CBRACE {
            self.next();
            return Ok(ExprCreateActionList(Vec::new()));
        }
        // ActionList: ActionList COMMA Action | Action
        let mut list = vec![self.action()?];
        while self.peek() == COMMA {
            self.next();
            list.push(self.action()?);
        }
        self.expect(CBRACE, &[CBRACE, COMMA])?;
        Ok(ExprCreateActionList(list))
    }

    /// ExprList: ExprList COMMA Expr | Expr | <empty>; also whether it ended with an Expr.
    fn expr_list(&mut self) -> PResult<(Vec<ExprDef>, bool)> {
        let mut list = Vec::new();
        let mut last_expr = false;
        if starts_expr(self.peek()) {
            list.push(self.expr()?);
            last_expr = true;
        }
        while self.peek() == COMMA {
            self.next();
            list.push(self.expr()?);
            last_expr = true;
        }
        Ok((list, last_expr))
    }

    /// KeySym: KeySymLit | STRING
    fn keysym(&mut self) -> PResult<Keysym> {
        let t = self.peek();
        if t == STRING {
            let tok = self.next();
            let s = Self::take_str(tok);
            let sym = KeysymParseString(self.scanner, &s);
            if sym == XKB_KEY_NoSymbol {
                return Err(()); // YYERROR
            }
            return Ok(sym);
        }
        if is_keysym_lit(t) {
            return Ok(self.keysym_lit());
        }
        self.syntax_error(&[])
    }

    /// KeySymLit: IDENT | SECTION | DECIMAL_DIGIT | INTEGER
    fn keysym_lit(&mut self) -> Keysym {
        let t = self.next();
        match t.tok {
            IDENT => {
                let YyStype::Sval(name) = t.val else {
                    return XKB_KEY_NoSymbol;
                };
                match self.resolve_keysym(name) {
                    Some(sym) => sym,
                    None => {
                        let n = String::from_utf8_lossy(name).into_owned();
                        parser_warn!(
                            self,
                            XKB_WARNING_UNRECOGNIZED_KEYSYM,
                            "unrecognized keysym \"{}\"",
                            n
                        );
                        XKB_KEY_NoSymbol
                    }
                }
            }
            // Handle keysym that is also a keyword
            SECTION => XKB_KEY_section,
            DECIMAL_DIGIT => {
                // Special case for digits 0..9:
                // map to XKB_KEY_0 .. XKB_KEY_9, consistent with
                // other keysym names: <name> → XKB_KEY_<name>.
                XKB_KEY_0 + Self::take_num(&t) as Keysym
            }
            _ => {
                let v = Self::take_num(&t);
                if v < 0 {
                    // Negative value
                    parser_warn!(
                        self,
                        XKB_ERROR_INVALID_NUMERIC_KEYSYM,
                        "unrecognized keysym \"-{:#06x}\" ({})",
                        v.wrapping_neg(),
                        v
                    );
                    XKB_KEY_NoSymbol
                } else {
                    // Integers 0..9 are handled with DECIMAL_DIGIT if
                    // they were formatted as single characters '0'..'9'.
                    // Otherwise they are handled here as raw keysyms
                    // values. E.g. `01` and `0x1` are interpreted as
                    // the keysym 0x0001, while `1` is interpreted as
                    // XKB_KEY_1.
                    let sym = if v <= XKB_KEYSYM_MAX as i64 {
                        // Valid keysym
                        // No normalization is performed and value
                        // is used as is.
                        let sym = v as Keysym;
                        self.check_deprecated(sym, None, &format!("{:#06x}", sym));
                        sym
                    } else {
                        // Invalid keysym
                        parser_warn!(
                            self,
                            XKB_ERROR_INVALID_NUMERIC_KEYSYM,
                            "unrecognized keysym \"{:#06x}\" ({})",
                            v,
                            v
                        );
                        XKB_KEY_NoSymbol
                    };
                    // Require an extra high verbosity, because
                    // keysyms are formatted as number unless
                    // enabling pretty-pretting for the
                    // serialization.
                    parser_vrb!(
                        self,
                        XKB_LOG_VERBOSITY_COMPREHENSIVE,
                        XKB_WARNING_NUMERIC_KEYSYM,
                        "numeric keysym \"{:#06x}\" ({})",
                        v,
                        v
                    );
                    sym
                }
            }
        }
    }

    /// `check_deprecated_keysyms(parser_warn, param, ...)`.
    fn check_deprecated(&mut self, sym: Keysym, name: Option<&str>, token: &str) {
        if let Some(w) = crate::keysym::check_deprecated_keysyms(&self.ctx, sym, name) {
            match w.reference_name {
                None => {
                    parser_warn!(self, w.code, "deprecated keysym \"{}\".", token);
                }
                Some(r) => {
                    parser_warn!(
                        self,
                        w.code,
                        "deprecated keysym name \"{}\"; please use \"{}\" instead.",
                        token,
                        r
                    );
                }
            }
        }
    }

    /// `resolve_keysym`.
    fn resolve_keysym(&mut self, name: Sval<'_>) -> Option<Keysym> {
        if isvaleq(name, b"any") || isvaleq(name, b"nosymbol") {
            return Some(XKB_KEY_NoSymbol);
        }

        if isvaleq(name, b"none") || isvaleq(name, b"voidsymbol") {
            return Some(XKB_KEY_VoidSymbol);
        }

        // xkb_keysym_from_name needs a C string.
        if name.len() >= crate::keysym::XKB_KEYSYM_NAME_MAX_SIZE {
            return None;
        }
        let buf = std::str::from_utf8(name).ok()?;

        let sym = crate::keysym::xkb_keysym_from_name(buf, crate::XKB_KEYSYM_NO_FLAGS);
        if sym != XKB_KEY_NoSymbol {
            self.check_deprecated(sym, Some(buf), buf);
            return Some(sym);
        }

        None
    }
}

/// Run the parser for one map (`yyparse`): `Ok` is a 0 return.
fn yyparse(param: &mut ParserParam<'_, '_>) -> PResult<()> {
    let r = param.xkb_file();
    // Tokens read ahead but not consumed belong to the next map: rewind the scanner.
    if let Some(t) = param.la.front() {
        // PORT: bison reads at most one token ahead, which it then discards with the
        // PORT: parser state; rewinding keeps the next map intact for parse_next.
        let pos = t.token_pos;
        if t.tok != END_OF_FILE {
            param.scanner.pos = pos;
        }
    }
    param.la.clear();
    r
}

/// Parse a specific section (`parse`).
pub fn parse(ctx: &Rc<Context>, scanner: &mut Scanner<'_>, map: Option<&str>) -> Option<XkbFile> {
    let mut first: Option<XkbFile> = None;
    let mut param = ParserParam::new(ctx, scanner);

    // If we got a specific map, we look for it exclusively and return
    // immediately upon finding it. Otherwise, we need to get the
    // default map. If we find a map marked as default, we return it
    // immediately. If there are no maps marked as default, we return
    // the first map in the file.

    let ret = loop {
        let ret = yyparse(&mut param);
        if ret.is_err() || !param.more_maps {
            break ret;
        }
        let rtrn = param.rtrn.take().expect("more_maps implies a map");
        if let Some(map) = map {
            if streq_not_null(Some(map), rtrn.name.as_deref()) {
                return Some(rtrn);
            }
        } else if rtrn.flags & MAP_IS_DEFAULT != 0 {
            return Some(rtrn);
        } else if first.is_none() {
            first = Some(rtrn);
        }
    };

    if ret.is_err() {
        // Some error happend; clear the Xkbfiles parsed so far
        return None;
    }

    if let Some(first) = &first {
        log_vrb!(
            ctx,
            XKB_LOG_VERBOSITY_DETAILED,
            XKB_WARNING_MISSING_DEFAULT_SECTION,
            "No map in include statement, but \"{}\" contains several; Using first defined map, \"{}\"\n",
            param.scanner.file_name,
            first.name.as_deref().unwrap_or("(unnamed map)")
        );
    }

    first
}

/// Parse the next section (`parse_next`).
pub fn parse_next(
    ctx: &Rc<Context>,
    scanner: &mut Scanner<'_>,
    xkb_file: &mut Option<XkbFile>,
) -> bool {
    let mut param = ParserParam::new(ctx, scanner);
    let ret = yyparse(&mut param);
    if ret.is_ok() && param.more_maps {
        *xkb_file = param.rtrn.take();
        true
    } else {
        *xkb_file = None;
        ret.is_ok()
    }
}
