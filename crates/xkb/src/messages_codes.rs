// Ported from libxkbcommon 1.13.2 (MIT):
//   src/messages-codes.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the PREPEND_MESSAGE_ID preprocessor trick becomes `prepend_message_id`, used by the log macros.

//! Log verbosity levels and the message registry codes.

/// Verbosity of the log messages (`enum xkb_log_verbosity`).
pub type LogVerbosity = i32;
pub const XKB_LOG_VERBOSITY_SILENT: LogVerbosity = -1;
pub const XKB_LOG_VERBOSITY_MINIMAL: LogVerbosity = 0;
pub const XKB_LOG_VERBOSITY_BRIEF: LogVerbosity = 1;
pub const XKB_LOG_VERBOSITY_DETAILED: LogVerbosity = 5;
pub const XKB_LOG_VERBOSITY_VERBOSE: LogVerbosity = 10;
pub const XKB_LOG_VERBOSITY_COMPREHENSIVE: LogVerbosity = 11;
pub const XKB_LOG_VERBOSITY_DEFAULT: LogVerbosity = XKB_LOG_VERBOSITY_MINIMAL;

/// Message code (`xkb_message_code_t`).
pub type MessageCode = u32;

/// Special code for messages that have no registered ID.
pub const XKB_LOG_MESSAGE_NO_ID: MessageCode = 0;

pub const XKB_LOG_MESSAGE_MIN_CODE: MessageCode = 34;
pub const XKB_ERROR_MALFORMED_NUMBER_LITERAL: MessageCode = 34;
pub const XKB_WARNING_CONFLICTING_KEY_TYPE_PRESERVE_ENTRIES: MessageCode = 43;
pub const XKB_ERROR_INTEGER_OVERFLOW: MessageCode = 52;
pub const XKB_ERROR_UNSUPPORTED_MODIFIER_MASK: MessageCode = 60;
pub const XKB_ERROR_EXPECTED_ARRAY_ENTRY: MessageCode = 77;
pub const XKB_ERROR_INVALID_NUMERIC_KEYSYM: MessageCode = 82;
pub const XKB_WARNING_ILLEGAL_KEYCODE_ALIAS: MessageCode = 101;
pub const XKB_WARNING_UNRECOGNIZED_KEYSYM: MessageCode = 107;
pub const XKB_ERROR_UNDECLARED_VIRTUAL_MODIFIER: MessageCode = 123;
pub const XKB_ERROR_INSUFFICIENT_BUFFER_SIZE: MessageCode = 134;
pub const XKB_ERROR_WRONG_STATEMENT_TYPE: MessageCode = 150;
pub const XKB_ERROR_INVALID_PATH: MessageCode = 161;
pub const XKB_WARNING_UNSUPPORTED_GEOMETRY_SECTION: MessageCode = 172;
pub const XKB_WARNING_CANNOT_INFER_KEY_TYPE: MessageCode = 183;
pub const XKB_WARNING_INVALID_ESCAPE_SEQUENCE: MessageCode = 193;
pub const XKB_WARNING_ILLEGAL_KEY_TYPE_PRESERVE_RESULT: MessageCode = 195;
pub const XKB_ERROR_INVALID_INCLUDE_STATEMENT: MessageCode = 203;
pub const XKB_ERROR_INVALID_MODMAP_ENTRY: MessageCode = 206;
pub const XKB_ERROR_UNSUPPORTED_GROUP_INDEX: MessageCode = 237;
pub const XKB_WARNING_CONFLICTING_KEY_TYPE_LEVEL_NAMES: MessageCode = 239;
pub const XKB_ERROR_INVALID_SET_DEFAULT_STATEMENT: MessageCode = 254;
pub const XKB_WARNING_CONFLICTING_KEY_TYPE_MAP_ENTRY: MessageCode = 266;
pub const XKB_WARNING_UNDEFINED_KEY_TYPE: MessageCode = 286;
pub const XKB_WARNING_DEPRECATED_KEYSYM: MessageCode = 301;
pub const XKB_WARNING_DEPRECATED_KEYSYM_NAME: MessageCode = 302;
pub const XKB_WARNING_NON_BASE_GROUP_NAME: MessageCode = 305;
pub const XKB_ERROR_UNSUPPORTED_SHIFT_LEVEL: MessageCode = 312;
pub const XKB_ERROR_INCLUDED_FILE_NOT_FOUND: MessageCode = 338;
pub const XKB_ERROR_UNKNOWN_OPERATOR: MessageCode = 345;
pub const XKB_WARNING_UNSUPPORTED_LEGACY_ACTION: MessageCode = 362;
pub const XKB_WARNING_DUPLICATE_ENTRY: MessageCode = 378;
pub const XKB_ERROR_RECURSIVE_INCLUDE: MessageCode = 386;
pub const XKB_WARNING_CONFLICTING_KEY_TYPE_DEFINITIONS: MessageCode = 407;
pub const XKB_ERROR_GLOBAL_DEFAULTS_WRONG_SCOPE: MessageCode = 428;
pub const XKB_WARNING_MISSING_DEFAULT_SECTION: MessageCode = 433;
pub const XKB_WARNING_CONFLICTING_KEY_SYMBOL: MessageCode = 461;
pub const XKB_ERROR_INVALID_OPERATION: MessageCode = 478;
pub const XKB_WARNING_NUMERIC_KEYSYM: MessageCode = 489;
pub const XKB_WARNING_EXTRA_SYMBOLS_IGNORED: MessageCode = 516;
pub const XKB_WARNING_CONFLICTING_KEY_NAME: MessageCode = 523;
pub const XKB_ERROR_INVALID_FILE_ENCODING: MessageCode = 542;
pub const XKB_ERROR_ALLOCATION_ERROR: MessageCode = 550;
pub const XKB_ERROR_INVALID_ACTION_FIELD: MessageCode = 563;
pub const XKB_ERROR_WRONG_FIELD_TYPE: MessageCode = 578;
pub const XKB_ERROR_CANNOT_RESOLVE_RMLVO: MessageCode = 595;
pub const XKB_WARNING_INVALID_UNICODE_ESCAPE_SEQUENCE: MessageCode = 607;
pub const XKB_ERROR_INVALID_REAL_MODIFIER: MessageCode = 623;
pub const XKB_ERROR_NO_VALID_DEFAULT_INCLUDE_PATH: MessageCode = 632;
pub const XKB_ERROR_UNKNOWN_DEFAULT_FIELD: MessageCode = 639;
pub const XKB_WARNING_UNKNOWN_CHAR_ESCAPE_SEQUENCE: MessageCode = 645;
pub const XKB_ERROR_INVALID_INCLUDED_FILE: MessageCode = 661;
pub const XKB_ERROR_INVALID_COMPOSE_LOCALE: MessageCode = 679;
pub const XKB_ERROR_INVALID_COMPOSE_SYNTAX: MessageCode = 685;
pub const XKB_ERROR_INCOMPATIBLE_ACTIONS_AND_KEYSYMS_COUNT: MessageCode = 693;
pub const XKB_WARNING_MULTIPLE_GROUPS_AT_ONCE: MessageCode = 700;
pub const XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD: MessageCode = 711;
pub const XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT: MessageCode = 742;
pub const XKB_ERROR_RULES_INVALID_LAYOUT_INDEX_PERCENT_EXPANSION: MessageCode = 762;
pub const XKB_ERROR_INVALID_XKB_SYNTAX: MessageCode = 769;
pub const XKB_WARNING_UNDEFINED_KEYCODE: MessageCode = 770;
pub const XKB_ERROR_INVALID_EXPRESSION_TYPE: MessageCode = 784;
pub const XKB_ERROR_INVALID_VALUE: MessageCode = 796;
pub const XKB_WARNING_CONFLICTING_MODMAP: MessageCode = 800;
pub const XKB_ERROR_UNKNOWN_FIELD: MessageCode = 812;
pub const XKB_ERROR_KEYMAP_COMPILATION_FAILED: MessageCode = 822;
pub const XKB_ERROR_UNKNOWN_ACTION_TYPE: MessageCode = 844;
pub const XKB_WARNING_CONFLICTING_KEY_ACTION: MessageCode = 883;
pub const XKB_WARNING_CONFLICTING_KEY_TYPE_MERGING_GROUPS: MessageCode = 893;
pub const XKB_ERROR_CONFLICTING_KEY_SYMBOLS_ENTRY: MessageCode = 901;
pub const XKB_WARNING_MISSING_SYMBOLS_GROUP_NAME_INDEX: MessageCode = 903;
pub const XKB_WARNING_CONFLICTING_KEY_FIELDS: MessageCode = 935;
pub const XKB_ERROR_INVALID_IDENTIFIER: MessageCode = 949;
pub const XKB_WARNING_UNRESOLVED_KEYMAP_SYMBOL: MessageCode = 965;
pub const XKB_ERROR_INVALID_RULES_SYNTAX: MessageCode = 967;
pub const XKB_WARNING_UNDECLARED_MODIFIERS_IN_KEY_TYPE: MessageCode = 971;
pub const XKB_LOG_MESSAGE_MAX_CODE: MessageCode = 971;

/// Prefix of a message with a registered ID (`FORMAT_MESSAGE_WITH_ID`): `"[XKB-%03d] "`;
/// messages without ID (`XKB_LOG_MESSAGE_NO_ID`) get no prefix.
pub fn prepend_message_id(id: MessageCode, out: &mut String) {
    if id != XKB_LOG_MESSAGE_NO_ID {
        out.push_str(&format!("[XKB-{id:03}] "));
    }
}
