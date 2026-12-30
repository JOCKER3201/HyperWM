// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/ast.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the intrusive `ParseCommon *next` lists become `Vec`s owned by their parent node;
// PORT: `union ExprDef` is the enum `ExprDef` and the statement list is the enum `Stmt`.
// PORT: `stmt_type` stays an integer alias with the upstream constant names (used in messages).
// PORT: the sub-files of a keymap file (`XkbFile::defs` holding `XkbFile`s) are `XkbFile::files`.

//! The keymap compiler's abstract syntax tree.

use crate::atom::Atom;
use crate::xkbcommon::xkbcommon::Keysym;

/// `enum xkb_file_type`.
pub type XkbFileType = u32;
// Component files, by order of compilation.
pub const FILE_TYPE_KEYCODES: XkbFileType = 0;
pub const FILE_TYPE_TYPES: XkbFileType = 1;
pub const FILE_TYPE_COMPAT: XkbFileType = 2;
pub const FILE_TYPE_SYMBOLS: XkbFileType = 3;
// File types which must be found in a keymap file.
pub const FIRST_KEYMAP_FILE_TYPE: XkbFileType = FILE_TYPE_KEYCODES;
pub const LAST_KEYMAP_FILE_TYPE: XkbFileType = FILE_TYPE_SYMBOLS;
/// Geometry is not compiled any more.
pub const FILE_TYPE_GEOMETRY: XkbFileType = 4;
/// A top level file which includes the above files.
pub const FILE_TYPE_KEYMAP: XkbFileType = 5;
/// This one doesn't mix with the others, but useful here as well.
pub const FILE_TYPE_RULES: XkbFileType = 6;
pub const _FILE_TYPE_NUM_ENTRIES: XkbFileType = 7;
pub const FILE_TYPE_INVALID: XkbFileType = _FILE_TYPE_NUM_ENTRIES;

/// `enum stmt_type`.
pub type StmtType = u32;
pub const STMT_UNKNOWN: StmtType = 0;
pub const STMT_INCLUDE: StmtType = 1;
pub const STMT_KEYCODE: StmtType = 2;
pub const STMT_ALIAS: StmtType = 3;
pub const STMT_EXPR_STRING_LITERAL: StmtType = 4;
pub const STMT_EXPR_INTEGER_LITERAL: StmtType = 5;
pub const STMT_EXPR_FLOAT_LITERAL: StmtType = 6;
pub const STMT_EXPR_BOOLEAN_LITERAL: StmtType = 7;
pub const STMT_EXPR_KEYNAME_LITERAL: StmtType = 8;
pub const STMT_EXPR_KEYSYM_LITERAL: StmtType = 9;
pub const STMT_EXPR_IDENT: StmtType = 10;
pub const STMT_EXPR_ACTION_DECL: StmtType = 11;
pub const STMT_EXPR_FIELD_REF: StmtType = 12;
pub const STMT_EXPR_ARRAY_REF: StmtType = 13;
/// Needed because of the ambiguity between keysym and action empty lists
pub const STMT_EXPR_EMPTY_LIST: StmtType = 14;
pub const STMT_EXPR_KEYSYM_LIST: StmtType = 15;
pub const STMT_EXPR_ACTION_LIST: StmtType = 16;
pub const STMT_EXPR_ADD: StmtType = 17;
pub const STMT_EXPR_SUBTRACT: StmtType = 18;
pub const STMT_EXPR_MULTIPLY: StmtType = 19;
pub const STMT_EXPR_DIVIDE: StmtType = 20;
pub const STMT_EXPR_ASSIGN: StmtType = 21;
pub const STMT_EXPR_NOT: StmtType = 22;
pub const STMT_EXPR_NEGATE: StmtType = 23;
pub const STMT_EXPR_INVERT: StmtType = 24;
pub const STMT_EXPR_UNARY_PLUS: StmtType = 25;
pub const STMT_VAR: StmtType = 26;
pub const STMT_TYPE: StmtType = 27;
pub const STMT_INTERP: StmtType = 28;
pub const STMT_VMOD: StmtType = 29;
pub const STMT_SYMBOLS: StmtType = 30;
pub const STMT_MODMAP: StmtType = 31;
pub const STMT_GROUP_COMPAT: StmtType = 32;
pub const STMT_LED_MAP: StmtType = 33;
pub const STMT_LED_NAME: StmtType = 34;
pub const _STMT_NUM_VALUES: StmtType = 35;

/// `enum merge_mode`.
pub type MergeMode = u32;
pub const MERGE_DEFAULT: MergeMode = 0;
pub const MERGE_AUGMENT: MergeMode = 1;
pub const MERGE_OVERRIDE: MergeMode = 2;
pub const MERGE_REPLACE: MergeMode = 3;
pub const _MERGE_MODE_NUM_ENTRIES: MergeMode = 4;

/// `IncludeStmt`.
#[derive(Clone, Debug, Default)]
pub struct IncludeStmt {
    pub merge: MergeMode,
    pub stmt: Option<String>,
    pub file: String,
    pub map: Option<String>,
    pub modifier: Option<String>,
    pub next_incl: Option<Box<IncludeStmt>>,
}

/// `union ExprDef`.
#[derive(Clone, Debug)]
pub enum ExprDef {
    /// `ExprString`
    String(Atom),
    /// `ExprInteger`
    Integer(i64),
    /// `ExprFloat`: we don't support floats, but we still represent them in the AST, in
    /// order to provide proper error messages.
    Float,
    /// `ExprBoolean`
    Boolean(bool),
    /// `ExprKeyName`
    KeyName(Atom),
    /// `ExprKeySym`: keysyms are resolved early, so this might contain `NoSymbol` in case of
    /// failure, to enable error recovery.
    KeySym(Keysym),
    /// `ExprIdent`
    Ident(Atom),
    /// `ExprAction`
    Action { name: Atom, args: Vec<ExprDef> },
    /// `ExprFieldRef`
    FieldRef { element: Atom, field: Atom },
    /// `ExprArrayRef`
    ArrayRef {
        element: Atom,
        field: Atom,
        entry: Box<ExprDef>,
    },
    /// `STMT_EXPR_EMPTY_LIST`
    EmptyList,
    /// `ExprKeysymList`: list of keysym for a single level.
    KeysymList(Vec<Keysym>),
    /// `ExprActionList`: list of actions for a single level.
    ActionList(Vec<ExprDef>),
    /// `ExprBinary` (`op` is one of the binary `STMT_EXPR_*`)
    Binary {
        op: StmtType,
        left: Box<ExprDef>,
        right: Box<ExprDef>,
    },
    /// `ExprUnary` (`op` is one of the unary `STMT_EXPR_*`)
    Unary { op: StmtType, child: Box<ExprDef> },
}

impl ExprDef {
    /// `expr->common.type`.
    pub fn stmt_type(&self) -> StmtType {
        match self {
            ExprDef::String(_) => STMT_EXPR_STRING_LITERAL,
            ExprDef::Integer(_) => STMT_EXPR_INTEGER_LITERAL,
            ExprDef::Float => STMT_EXPR_FLOAT_LITERAL,
            ExprDef::Boolean(_) => STMT_EXPR_BOOLEAN_LITERAL,
            ExprDef::KeyName(_) => STMT_EXPR_KEYNAME_LITERAL,
            ExprDef::KeySym(_) => STMT_EXPR_KEYSYM_LITERAL,
            ExprDef::Ident(_) => STMT_EXPR_IDENT,
            ExprDef::Action { .. } => STMT_EXPR_ACTION_DECL,
            ExprDef::FieldRef { .. } => STMT_EXPR_FIELD_REF,
            ExprDef::ArrayRef { .. } => STMT_EXPR_ARRAY_REF,
            ExprDef::EmptyList => STMT_EXPR_EMPTY_LIST,
            ExprDef::KeysymList(_) => STMT_EXPR_KEYSYM_LIST,
            ExprDef::ActionList(_) => STMT_EXPR_ACTION_LIST,
            ExprDef::Binary { op, .. } => *op,
            ExprDef::Unary { op, .. } => *op,
        }
    }
}

/// `VarDef`.
#[derive(Clone, Debug)]
pub struct VarDef {
    pub merge: MergeMode,
    pub name: Option<ExprDef>,
    pub value: Option<ExprDef>,
    /// PORT: the siblings of `value` (`value->common.next`) in a multi-level
    /// keysym/action list such as `[a, b]`; empty otherwise.
    pub value_next: Vec<ExprDef>,
}

/// `VModDef`.
#[derive(Clone, Debug)]
pub struct VModDef {
    pub merge: MergeMode,
    pub name: Atom,
    pub value: Option<ExprDef>,
}

/// `KeycodeDef`.
#[derive(Clone, Debug)]
pub struct KeycodeDef {
    pub merge: MergeMode,
    pub name: Atom,
    pub value: i64,
}

/// `KeyAliasDef`.
#[derive(Clone, Debug)]
pub struct KeyAliasDef {
    pub merge: MergeMode,
    pub alias: Atom,
    pub real: Atom,
}

/// `KeyTypeDef`.
#[derive(Clone, Debug)]
pub struct KeyTypeDef {
    pub merge: MergeMode,
    pub name: Atom,
    pub body: Vec<VarDef>,
}

/// `SymbolsDef`.
#[derive(Clone, Debug)]
pub struct SymbolsDef {
    pub merge: MergeMode,
    pub key_name: Atom,
    pub symbols: Vec<VarDef>,
}

/// `ModMapDef`.
#[derive(Clone, Debug)]
pub struct ModMapDef {
    pub merge: MergeMode,
    /// NOTE: Can also be “None”, rather than a modifier name.
    pub modifier: Atom,
    pub keys: Vec<ExprDef>,
}

/// `GroupCompatDef`.
#[derive(Clone, Debug)]
pub struct GroupCompatDef {
    pub merge: MergeMode,
    pub group: i64,
    pub def: ExprDef,
}

/// `InterpDef`.
#[derive(Clone, Debug)]
pub struct InterpDef {
    pub merge: MergeMode,
    pub sym: Keysym,
    pub match_: Option<ExprDef>,
    pub def: Vec<VarDef>,
}

/// `LedNameDef`.
#[derive(Clone, Debug)]
pub struct LedNameDef {
    pub merge: MergeMode,
    pub ndx: i64,
    pub name: ExprDef,
    pub virtual_: bool,
}

/// `LedMapDef`.
#[derive(Clone, Debug)]
pub struct LedMapDef {
    pub merge: MergeMode,
    pub name: Atom,
    pub body: Vec<VarDef>,
}

/// A declaration of a file (the `ParseCommon` statements other than expressions).
#[derive(Clone, Debug)]
pub enum Stmt {
    Include(IncludeStmt),
    Keycode(KeycodeDef),
    Alias(KeyAliasDef),
    Var(VarDef),
    Type(KeyTypeDef),
    Interp(InterpDef),
    VMod(VModDef),
    Symbols(SymbolsDef),
    ModMap(ModMapDef),
    GroupCompat(GroupCompatDef),
    LedMap(LedMapDef),
    LedName(LedNameDef),
}

impl Stmt {
    /// `stmt->type`.
    pub fn stmt_type(&self) -> StmtType {
        match self {
            Stmt::Include(_) => STMT_INCLUDE,
            Stmt::Keycode(_) => STMT_KEYCODE,
            Stmt::Alias(_) => STMT_ALIAS,
            Stmt::Var(_) => STMT_VAR,
            Stmt::Type(_) => STMT_TYPE,
            Stmt::Interp(_) => STMT_INTERP,
            Stmt::VMod(_) => STMT_VMOD,
            Stmt::Symbols(_) => STMT_SYMBOLS,
            Stmt::ModMap(_) => STMT_MODMAP,
            Stmt::GroupCompat(_) => STMT_GROUP_COMPAT,
            Stmt::LedMap(_) => STMT_LED_MAP,
            Stmt::LedName(_) => STMT_LED_NAME,
        }
    }
}

/// `enum xkb_map_flags`.
pub type XkbMapFlags = u32;
pub const MAP_IS_DEFAULT: XkbMapFlags = 1 << 0;
pub const MAP_IS_PARTIAL: XkbMapFlags = 1 << 1;
pub const MAP_IS_HIDDEN: XkbMapFlags = 1 << 2;
pub const MAP_HAS_ALPHANUMERIC: XkbMapFlags = 1 << 3;
pub const MAP_HAS_MODIFIER: XkbMapFlags = 1 << 4;
pub const MAP_HAS_KEYPAD: XkbMapFlags = 1 << 5;
pub const MAP_HAS_FN: XkbMapFlags = 1 << 6;
pub const MAP_IS_ALTGR: XkbMapFlags = 1 << 7;

/// `XkbFile`.
#[derive(Clone, Debug, Default)]
pub struct XkbFile {
    pub file_type: XkbFileType,
    pub name: Option<String>,
    /// Declarations of a component file.
    pub defs: Vec<Stmt>,
    /// PORT: component files of a `FILE_TYPE_KEYMAP` file (upstream: `defs`).
    pub files: Vec<XkbFile>,
    pub flags: XkbMapFlags,
}
