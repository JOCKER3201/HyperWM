// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/ast-build.c
//   src/xkbcomp/ast-build.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: constructors return owned values; allocation failure is not reported (Rust aborts).
// PORT: FreeStmt/FreeXkbFile/FreeInclude are `Drop`.

//! Constructors of the abstract syntax tree.

use std::rc::Rc;

use crate::atom::Atom;
use crate::context::Context;
use crate::keymap_priv::XkbEscapeMapName;
use crate::messages_codes::{
    XKB_ERROR_INVALID_FILE_ENCODING, XKB_ERROR_INVALID_INCLUDE_STATEMENT, XKB_LOG_MESSAGE_NO_ID,
};
use crate::scanner_utils::Scanner;
use crate::utf8_decoding::{INVALID_UTF8_CODE_POINT, utf8_next_code_point};
use crate::xkbcommon::xkbcommon::Keysym;
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;
use crate::xkbcomp::ast::*;
use crate::xkbcomp::include::{MERGE_AUGMENT_PREFIX, MERGE_REPLACE_PREFIX, ParseIncludeMap};
use crate::xkbcomp::rules::ComponentNames;

#[allow(non_snake_case)]
pub fn ExprCreateString(str_: Atom) -> ExprDef {
    ExprDef::String(str_)
}

#[allow(non_snake_case)]
pub fn ExprCreateInteger(ival: i64) -> ExprDef {
    ExprDef::Integer(ival)
}

#[allow(non_snake_case)]
pub fn ExprCreateFloat() -> ExprDef {
    ExprDef::Float
}

#[allow(non_snake_case)]
pub fn ExprCreateBoolean(set: bool) -> ExprDef {
    ExprDef::Boolean(set)
}

#[allow(non_snake_case)]
pub fn ExprCreateKeyName(key_name: Atom) -> ExprDef {
    ExprDef::KeyName(key_name)
}

#[allow(non_snake_case)]
pub fn ExprCreateKeySym(keysym: Keysym) -> ExprDef {
    ExprDef::KeySym(keysym)
}

#[allow(non_snake_case)]
pub fn ExprCreateIdent(ident: Atom) -> ExprDef {
    ExprDef::Ident(ident)
}

#[allow(non_snake_case)]
pub fn ExprCreateUnary(op: StmtType, child: ExprDef) -> ExprDef {
    ExprDef::Unary {
        op,
        child: Box::new(child),
    }
}

#[allow(non_snake_case)]
pub fn ExprCreateBinary(op: StmtType, left: ExprDef, right: ExprDef) -> ExprDef {
    ExprDef::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    }
}

#[allow(non_snake_case)]
pub fn ExprCreateFieldRef(element: Atom, field: Atom) -> ExprDef {
    ExprDef::FieldRef { element, field }
}

#[allow(non_snake_case)]
pub fn ExprCreateArrayRef(element: Atom, field: Atom, entry: ExprDef) -> ExprDef {
    ExprDef::ArrayRef {
        element,
        field,
        entry: Box::new(entry),
    }
}

#[allow(non_snake_case)]
pub fn ExprEmptyList() -> ExprDef {
    ExprDef::EmptyList
}

#[allow(non_snake_case)]
pub fn ExprCreateAction(name: Atom, args: Vec<ExprDef>) -> ExprDef {
    ExprDef::Action { name, args }
}

#[allow(non_snake_case)]
pub fn ExprCreateActionList(actions: Vec<ExprDef>) -> ExprDef {
    ExprDef::ActionList(actions)
}

#[allow(non_snake_case)]
pub fn ExprCreateKeySymList(sym: Keysym) -> ExprDef {
    let mut syms = Vec::new();
    if sym == XKB_KEY_NoSymbol {
        // Discard NoSymbol
    } else {
        syms.push(sym);
    }
    ExprDef::KeysymList(syms)
}

#[allow(non_snake_case)]
pub fn ExprAppendKeySymList(mut expr: ExprDef, sym: Keysym) -> ExprDef {
    if sym == XKB_KEY_NoSymbol {
        // Discard NoSymbol
    } else if let ExprDef::KeysymList(syms) = &mut expr {
        syms.push(sym);
    }
    expr
}

#[allow(non_snake_case)]
pub fn ExprKeySymListAppendString(
    scanner: &mut Scanner<'_>,
    mut expr: ExprDef,
    string: &[u8],
) -> Option<ExprDef> {
    let len = string.len();
    let mut idx = 0usize;
    let mut idx_cp = 1usize;
    while idx < len {
        let mut count = 0usize;
        let cp = utf8_next_code_point(&string[idx..], &mut count);
        if cp == INVALID_UTF8_CODE_POINT {
            scanner_err!(
                *scanner,
                XKB_ERROR_INVALID_FILE_ENCODING,
                "Cannot convert string to keysyms: Invalid UTF-8 encoding starting at byte position {} (code point position: {}).",
                idx + 1,
                idx_cp
            );
            return None;
        }
        let sym = crate::keysym::xkb_utf32_to_keysym(cp);
        if sym == XKB_KEY_NoSymbol {
            scanner_err!(
                *scanner,
                XKB_LOG_MESSAGE_NO_ID,
                "Cannot convert string to keysyms: Unicode code point U+04{:X} has no keysym equivalent(byte position: {}, code point position: {}).",
                cp,
                idx + 1,
                idx_cp
            );
            return None;
        }
        if let ExprDef::KeysymList(syms) = &mut expr {
            syms.push(sym);
        }
        idx += count;
        idx_cp += 1;
    }
    Some(expr)
}

#[allow(non_snake_case)]
pub fn KeysymParseString(scanner: &mut Scanner<'_>, string: &[u8]) -> Keysym {
    let len = string.len();
    if len == 0 {
        scanner_err!(
            *scanner,
            XKB_LOG_MESSAGE_NO_ID,
            "Cannot convert string to single keysym: empty string."
        );
        return XKB_KEY_NoSymbol;
    }
    let mut count = 0usize;
    let cp = utf8_next_code_point(string, &mut count);
    if cp == INVALID_UTF8_CODE_POINT {
        scanner_err!(
            *scanner,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "Cannot convert string to single keysym: Invalid UTF-8 encoding."
        );
        return XKB_KEY_NoSymbol;
    } else if count != len {
        scanner_err!(
            *scanner,
            XKB_ERROR_INVALID_FILE_ENCODING,
            "Cannot convert string to single keysym: Expected a single Unicode code point, got: \"{}\".",
            String::from_utf8_lossy(string)
        );
        return XKB_KEY_NoSymbol;
    }
    let sym = crate::keysym::xkb_utf32_to_keysym(cp);
    if sym == XKB_KEY_NoSymbol {
        scanner_err!(
            *scanner,
            XKB_LOG_MESSAGE_NO_ID,
            "Cannot convert string to single keysym: Unicode code point U+{:04X} has no keysym equivalent.",
            cp
        );
    }
    sym
}

#[allow(non_snake_case)]
pub fn KeycodeCreate(name: Atom, value: i64) -> KeycodeDef {
    KeycodeDef {
        merge: MERGE_DEFAULT,
        name,
        value,
    }
}

#[allow(non_snake_case)]
pub fn KeyAliasCreate(alias: Atom, real: Atom) -> KeyAliasDef {
    KeyAliasDef {
        merge: MERGE_DEFAULT,
        alias,
        real,
    }
}

#[allow(non_snake_case)]
pub fn VModCreate(name: Atom, value: Option<ExprDef>) -> VModDef {
    VModDef {
        merge: MERGE_DEFAULT,
        name,
        value,
    }
}

#[allow(non_snake_case)]
pub fn VarCreate(name: Option<ExprDef>, value: ExprDef) -> VarDef {
    VarDef {
        merge: MERGE_DEFAULT,
        name,
        value: Some(value),
        value_next: Vec::new(),
    }
}

#[allow(non_snake_case)]
pub fn BoolVarCreate(ident: Atom, set: bool) -> VarDef {
    let name = ExprCreateIdent(ident);
    let value = ExprCreateBoolean(set);
    VarCreate(Some(name), value)
}

#[allow(non_snake_case)]
pub fn InterpCreate(sym: Keysym, match_: Option<ExprDef>) -> InterpDef {
    InterpDef {
        merge: MERGE_DEFAULT,
        sym,
        match_,
        def: Vec::new(),
    }
}

#[allow(non_snake_case)]
pub fn KeyTypeCreate(name: Atom, body: Vec<VarDef>) -> KeyTypeDef {
    KeyTypeDef {
        merge: MERGE_DEFAULT,
        name,
        body,
    }
}

#[allow(non_snake_case)]
pub fn SymbolsCreate(key_name: Atom, symbols: Vec<VarDef>) -> SymbolsDef {
    SymbolsDef {
        merge: MERGE_DEFAULT,
        key_name,
        symbols,
    }
}

#[allow(non_snake_case)]
pub fn GroupCompatCreate(group: i64, val: ExprDef) -> GroupCompatDef {
    GroupCompatDef {
        merge: MERGE_DEFAULT,
        group,
        def: val,
    }
}

#[allow(non_snake_case)]
pub fn ModMapCreate(modifier: Atom, keys: Vec<ExprDef>) -> ModMapDef {
    ModMapDef {
        merge: MERGE_DEFAULT,
        modifier,
        keys,
    }
}

#[allow(non_snake_case)]
pub fn LedMapCreate(name: Atom, body: Vec<VarDef>) -> LedMapDef {
    LedMapDef {
        merge: MERGE_DEFAULT,
        name,
        body,
    }
}

#[allow(non_snake_case)]
pub fn LedNameCreate(ndx: i64, name: ExprDef, virtual_: bool) -> LedNameDef {
    LedNameDef {
        merge: MERGE_DEFAULT,
        ndx,
        name,
        virtual_,
    }
}

#[allow(non_snake_case)]
pub fn IncludeCreate(ctx: &Context, str_: &str, mut merge: MergeMode) -> Option<IncludeStmt> {
    // PORT: the chain is collected in a Vec and linked at the end.
    let mut incls: Vec<IncludeStmt> = Vec::new();
    let stmt = str_.to_owned();
    let mut tmp: Option<&str> = Some(str_);
    while let Some(t) = tmp {
        if t.is_empty() {
            break;
        }
        let mut file = None;
        let mut map = None;
        let mut nextop = 0u8;
        let mut extra_data = None;

        if !ParseIncludeMap(&mut tmp, &mut file, &mut map, &mut nextop, &mut extra_data) {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_INCLUDE_STATEMENT,
                "Illegal include statement \"{}\"; Ignored\n",
                stmt
            );
            return None;
        }

        // Given an RMLVO (here layout) like 'us,,fr', the rules parser
        // will give out something like 'pc+us+:2+fr:3+inet(evdev)'.
        // We should just skip the ':2' in this case and leave it to the
        // appropriate section to deal with the empty group.
        let Some(file) = file.filter(|f| !f.is_empty()) else {
            continue;
        };

        incls.push(IncludeStmt {
            merge,
            stmt: None,
            file,
            map,
            modifier: extra_data,
            next_incl: None,
        });

        merge = match nextop {
            MERGE_AUGMENT_PREFIX => MERGE_AUGMENT,
            MERGE_REPLACE_PREFIX => MERGE_REPLACE,
            _ => MERGE_OVERRIDE,
        };
    }

    let mut first: Option<IncludeStmt> = None;
    while let Some(mut incl) = incls.pop() {
        incl.next_incl = first.map(Box::new);
        first = Some(incl);
    }
    if let Some(first) = &mut first {
        first.stmt = Some(stmt);
    }
    first
}

#[allow(non_snake_case)]
pub fn XkbFileCreate(
    type_: XkbFileType,
    mut name: Option<String>,
    defs: Vec<Stmt>,
    flags: XkbMapFlags,
) -> XkbFile {
    XkbEscapeMapName(name.as_mut());
    XkbFile {
        file_type: type_,
        name,
        defs,
        files: Vec::new(),
        flags,
    }
}

#[allow(non_snake_case)]
pub fn XkbFileFromComponents(ctx: &Rc<Context>, kkctgs: &ComponentNames) -> Option<XkbFile> {
    let components: [&str; 4] = [
        kkctgs.keycodes.as_deref().unwrap_or(""),
        kkctgs.types.as_deref().unwrap_or(""),
        kkctgs.compatibility.as_deref().unwrap_or(""),
        kkctgs.symbols.as_deref().unwrap_or(""),
    ];
    let mut defs = Vec::new();

    for type_ in FIRST_KEYMAP_FILE_TYPE..=LAST_KEYMAP_FILE_TYPE {
        let include = IncludeCreate(ctx, components[type_ as usize], MERGE_DEFAULT)?;
        let file = XkbFileCreate(type_, None, vec![Stmt::Include(include)], 0);
        defs.push(file);
    }

    let mut file = XkbFileCreate(FILE_TYPE_KEYMAP, None, Vec::new(), 0);
    file.files = defs;
    Some(file)
}

pub fn xkb_file_type_to_string(type_: XkbFileType) -> &'static str {
    match type_ {
        FILE_TYPE_KEYCODES => "xkb_keycodes",
        FILE_TYPE_TYPES => "xkb_types",
        FILE_TYPE_COMPAT => "xkb_compatibility",
        FILE_TYPE_SYMBOLS => "xkb_symbols",
        FILE_TYPE_GEOMETRY => "xkb_geometry",
        FILE_TYPE_KEYMAP => "xkb_keymap",
        FILE_TYPE_RULES => "rules",
        _ => "unknown",
    }
}

pub fn stmt_type_to_string(type_: StmtType) -> Option<&'static str> {
    Some(match type_ {
        STMT_UNKNOWN => "unknown statement",
        STMT_INCLUDE => "include statement",
        STMT_KEYCODE => "key name definition",
        STMT_ALIAS => "key alias definition",
        STMT_EXPR_STRING_LITERAL => "string literal expression",
        STMT_EXPR_INTEGER_LITERAL => "integer literal expression",
        STMT_EXPR_FLOAT_LITERAL => "float literal expression",
        STMT_EXPR_BOOLEAN_LITERAL => "boolean literal expression",
        STMT_EXPR_KEYNAME_LITERAL => "key name expression",
        STMT_EXPR_KEYSYM_LITERAL => "keysym expression",
        STMT_EXPR_IDENT => "identifier expression",
        STMT_EXPR_ACTION_DECL => "action declaration expression",
        STMT_EXPR_FIELD_REF => "field reference expression",
        STMT_EXPR_ARRAY_REF => "array reference expression",
        STMT_EXPR_EMPTY_LIST => "empty list expression",
        STMT_EXPR_KEYSYM_LIST => "keysym list expression",
        STMT_EXPR_ACTION_LIST => "action list expression",
        STMT_EXPR_ADD => "addition expression",
        STMT_EXPR_SUBTRACT => "substraction expression",
        STMT_EXPR_MULTIPLY => "multiplication expression",
        STMT_EXPR_DIVIDE => "division expression",
        STMT_EXPR_ASSIGN => "assignment expression",
        STMT_EXPR_NOT => "logical negation expression",
        STMT_EXPR_NEGATE => "arithmetic negation expression",
        STMT_EXPR_INVERT => "bitwise inversion expression",
        STMT_EXPR_UNARY_PLUS => "unary plus expression",
        STMT_VAR => "variable definition",
        STMT_TYPE => "key type definition",
        STMT_INTERP => "symbol interpretation definition",
        STMT_VMOD => "virtual modifiers definition",
        STMT_SYMBOLS => "key symbols definition",
        STMT_MODMAP => "modifier map declaration",
        STMT_GROUP_COMPAT => "group declaration",
        STMT_LED_MAP => "indicator map declaration",
        STMT_LED_NAME => "indicator name declaration",
        _ => return None,
    })
}

/// `stmt_type_to_string` for messages: `(null)` where upstream would print a NULL string.
pub fn stmt_type_str(type_: StmtType) -> &'static str {
    stmt_type_to_string(type_).unwrap_or("(null)")
}

pub fn stmt_type_to_operator_char(type_: StmtType) -> char {
    match type_ {
        STMT_EXPR_ADD => '+',
        STMT_EXPR_SUBTRACT => '-',
        STMT_EXPR_MULTIPLY => '*',
        STMT_EXPR_DIVIDE => '/',
        STMT_EXPR_NOT => '!',
        STMT_EXPR_NEGATE => '-',
        STMT_EXPR_INVERT => '~',
        STMT_EXPR_UNARY_PLUS => '+',
        _ => '\0',
    }
}

/// `VarCreate` with a multi-level value list (`value` linked to its siblings upstream).
#[allow(non_snake_case)]
pub fn VarCreateList(name: Option<ExprDef>, mut values: Vec<ExprDef>) -> VarDef {
    let head = values.remove(0);
    VarDef {
        merge: MERGE_DEFAULT,
        name,
        value: Some(head),
        value_next: values,
    }
}
