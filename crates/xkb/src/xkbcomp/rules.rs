// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/rules.h
//   src/xkbcomp/rules.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the goto state machine of matcher_match() is a loop over an enum of the same labels.
// PORT: svals into the rules file become owned byte vectors where they outlive the file
// PORT: (groups, current rule); upstream keeps pointers into the unmapped file.
// PORT: darray_char outputs are Vec<u8>; the NUL terminators of the darray_*_nullterminate
// PORT: helpers are not stored.
// PORT: `union { layout_idx, variant_idx }` / `{ layout_idx_min, layout_idx_max }` are four
// PORT: fields, all reset together; `active` / `layouts_candidates_mask` stays one field
// PORT: because upstream relies on a zero mask deactivating the mapping.
// PORT: `struct xkb_component_names` (xkbcomp-priv.h) is `ComponentNames`; the string members
// PORT: are `Option<String>` (NULL where upstream's darray_steal of an empty array gives NULL).

//! Resolution of RMLVO names to KcCGST components using XKB rules files.
//!
//! # Overview of the rules format
//!
//! A rules file is a list of rule sets, introduced by a `!` mapping line that names the
//! RMLVO components to match (left of `=`) and the KcCGST components to produce (right of
//! `=`); every following line is a rule that gives one value for each component of the
//! mapping.  The first rule of a set that matches wins, except for sets matching options.
//! `$name = a b c` defines a group, `include` pulls another rules file.

use std::fs::File;
use std::rc::Rc;

use crate::context::{Context, xkb_context_sanitize_rule_names};
use crate::keymap::XKB_MAX_GROUPS;
use crate::messages_codes::{
    XKB_ERROR_CANNOT_RESOLVE_RMLVO, XKB_ERROR_INVALID_FILE_ENCODING, XKB_ERROR_INVALID_PATH,
    XKB_ERROR_INVALID_RULES_SYNTAX, XKB_ERROR_RULES_INVALID_LAYOUT_INDEX_PERCENT_EXPANSION,
    XKB_ERROR_UNSUPPORTED_GROUP_INDEX, XKB_LOG_MESSAGE_NO_ID, XKB_LOG_VERBOSITY_DETAILED,
};
use crate::rmlvo::{
    RMLVO_LAYOUT, RMLVO_MODEL, RMLVO_OPTIONS, RMLVO_RULES, RMLVO_VARIANT, RmlvoBuilder,
};
use crate::scanner_utils::{
    Scanner, scanner_check_supported_char_encoding, scanner_chr, scanner_eof, scanner_eol,
    scanner_init, scanner_lit, scanner_next, scanner_peek, scanner_skip_to_eol, svaleq,
    svaleq_prefix,
};
use crate::utils::{is_graph, is_space, map_file};
use crate::utils_numbers::parse_dec_to_uint32_t;
use crate::utils_paths::is_absolute_path;
use crate::xkbcommon::xkbcommon::{LayoutIndex, LayoutMask, RuleNames, XKB_LAYOUT_INVALID};
use crate::xkbcomp::ast::FILE_TYPE_RULES;
use crate::xkbcomp::include::{
    FindFileInXkbPath, MERGE_AUGMENT_PREFIX, MERGE_DEFAULT_PREFIX, MERGE_OVERRIDE_PREFIX,
    MERGE_REPLACE_PREFIX, PATH_MAX, expand_path, is_merge_mode_prefix,
};

const MAX_INCLUDE_DEPTH: u32 = 5;

/// Maximum length of a layout index string:
///
/// length = ceiling (bitsize(xkb_layout_index_t) * logBase 10 2)
///        < ceiling (bitsize(xkb_layout_index_t) * 5 / 16)
///        < 1 + floor (bitsize(xkb_layout_index_t) * 5 / 16)
pub const MAX_LAYOUT_INDEX_STR_LENGTH: usize = 1 + ((4 * 8 * 5) >> 4);

pub const OPTIONS_GROUP_SPECIFIER_PREFIX: u8 = b'!';

/// `struct xkb_component_names`: the KcCGST components resolved from RMLVO.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentNames {
    pub keycodes: Option<String>,
    pub types: Option<String>,
    pub compatibility: Option<String>,
    pub symbols: Option<String>,
    pub geometry: Option<String>,
}

// --- Scanner / Lexer ---------------------------------------------------------------------

/// `enum rules_token`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RulesToken {
    EndOfFile,
    EndOfLine,
    Identifier,
    GroupName,
    Bang,
    Equals,
    WildCardStar,
    WildCardNone,
    WildCardSome,
    WildCardAny,
    Include,
    Error,
}

#[inline]
fn is_ident(ch: u8) -> bool {
    is_graph(ch) && ch != b'\\'
}

/// `lex`: the token and its value (identifier or group name) as a slice of the input.
fn lex<'a>(s: &mut Scanner<'a>) -> (RulesToken, &'a [u8]) {
    let src: &'a [u8] = s.s;
    let none: &'a [u8] = &[];

    loop {
        // skip_more_whitespace_and_comments:
        // Skip spaces.
        while scanner_chr(s, b' ') || scanner_chr(s, b'\t') || scanner_chr(s, b'\r') {}

        // Skip comments.
        if scanner_lit(s, b"//") {
            scanner_skip_to_eol(s);
        }

        // New line.
        if scanner_eol(s) {
            while scanner_eol(s) {
                scanner_next(s);
            }
            return (RulesToken::EndOfLine, none);
        }

        // Escaped line continuation.
        if scanner_chr(s, b'\\') {
            // Optional \r.
            scanner_chr(s, b'\r');
            if !scanner_eol(s) {
                scanner_err!(
                    *s,
                    XKB_ERROR_INVALID_RULES_SYNTAX,
                    "illegal new line escape; must appear at end of line"
                );
                return (RulesToken::Error, none);
            }
            scanner_next(s);
            continue;
        }
        break;
    }

    // See if we're done.
    if scanner_eof(s) {
        return (RulesToken::EndOfFile, none);
    }

    // New token.
    s.token_pos = s.pos;

    // Operators and punctuation.
    if scanner_chr(s, b'!') {
        return (RulesToken::Bang, none);
    }
    if scanner_chr(s, b'=') {
        return (RulesToken::Equals, none);
    }

    // Wild cards
    if scanner_chr(s, b'*') {
        return (RulesToken::WildCardStar, none);
    }
    if scanner_lit(s, b"<none>") {
        return (RulesToken::WildCardNone, none);
    }
    if scanner_lit(s, b"<some>") {
        return (RulesToken::WildCardSome, none);
    }
    if scanner_lit(s, b"<any>") {
        return (RulesToken::WildCardAny, none);
    }

    // Group name.
    if scanner_chr(s, b'$') {
        let start = s.pos;
        let mut len = 0;
        while is_ident(scanner_peek(s)) {
            scanner_next(s);
            len += 1;
        }
        if len == 0 {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "unexpected character after '$'; expected name"
            );
            return (RulesToken::Error, none);
        }
        return (RulesToken::GroupName, &src[start..start + len]);
    }

    // Include statement.
    if scanner_lit(s, b"include") {
        return (RulesToken::Include, none);
    }

    // Identifier.
    // Ensure that we can parse KcCGST values with merge modes
    debug_assert!(is_ident(MERGE_OVERRIDE_PREFIX));
    debug_assert!(is_ident(MERGE_AUGMENT_PREFIX));
    debug_assert!(is_ident(MERGE_REPLACE_PREFIX));
    if is_ident(scanner_peek(s)) {
        let start = s.pos;
        let mut len = 0;
        while is_ident(scanner_peek(s)) {
            scanner_next(s);
            len += 1;
        }
        return (RulesToken::Identifier, &src[start..start + len]);
    }

    scanner_err!(*s, XKB_ERROR_INVALID_RULES_SYNTAX, "unrecognized token");
    (RulesToken::Error, none)
}

// --- Data structures ---------------------------------------------------------------------

/// `enum rules_mlvo` (as indices into the per-position arrays).
type Mlvo = usize;
const MLVO_MODEL: Mlvo = 0;
const MLVO_LAYOUT: Mlvo = 1;
const MLVO_VARIANT: Mlvo = 2;
const MLVO_OPTION: Mlvo = 3;
const NUM_MLVO_ENTRIES: usize = 4;

static RULES_MLVO_SVALS: [&[u8]; NUM_MLVO_ENTRIES] = [b"model", b"layout", b"variant", b"option"];

/// `enum rules_kccgst`.
type Kccgst = usize;
const KCCGST_KEYCODES: Kccgst = 0;
const KCCGST_TYPES: Kccgst = 1;
const KCCGST_COMPAT: Kccgst = 2;
const KCCGST_SYMBOLS: Kccgst = 3;
const KCCGST_GEOMETRY: Kccgst = 4;
const NUM_KCCGST_ENTRIES: usize = 5;

static RULES_KCCGST_SVALS: [&[u8]; NUM_KCCGST_ENTRIES] =
    [b"keycodes", b"types", b"compat", b"symbols", b"geometry"];

const _: () = assert!(
    XKB_MAX_GROUPS < (1u32 << 30),
    "Layout index does not fix in matched_sval::layout"
);
const OPTIONS_MATCH_ALL_GROUPS: LayoutIndex = XKB_MAX_GROUPS;

/// We use this to keep score whether an mlvo was matched or not; if not,
/// we warn the user that his preference was ignored.
#[derive(Clone, Debug, Default)]
struct MatchedSval {
    sval: Vec<u8>,
    matched: bool,
    /// Used for layout-specific options
    layout: LayoutIndex,
}

/// A broken-down version of xkb_rule_names (without the rules, obviously).
#[derive(Debug, Default)]
struct RuleNamesBroken {
    model: MatchedSval,
    layouts: Vec<MatchedSval>,
    variants: Vec<MatchedSval>,
    options: Vec<MatchedSval>,
}

#[derive(Debug, Default)]
struct Group {
    name: Vec<u8>,
    elements: Vec<Vec<u8>>,
}

#[derive(Debug)]
struct Mapping {
    mlvo_at_pos: [Mlvo; NUM_MLVO_ENTRIES],
    num_mlvo: usize,
    defined_mlvo_mask: u8,
    has_layout_idx_range: bool,
    // Keep track of layout and variant indices while parsing MLVO headers.
    layout_idx: LayoutIndex,
    variant_idx: LayoutIndex,
    // Store layout/variant range afterwards.
    layout_idx_min: LayoutIndex,
    layout_idx_max: LayoutIndex,
    /// This member has 2 uses:
    /// - Check if the mapping is active by interpreting the value as a boolean.
    /// - Keep track of the remaining layout indices to match.
    active: LayoutMask,
    kccgst_at_pos: [Kccgst; NUM_KCCGST_ENTRIES],
    num_kccgst: usize,
    defined_kccgst_mask: u8,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            mlvo_at_pos: [NUM_MLVO_ENTRIES; NUM_MLVO_ENTRIES],
            num_mlvo: 0,
            defined_mlvo_mask: 0,
            has_layout_idx_range: false,
            layout_idx: XKB_LAYOUT_INVALID,
            variant_idx: XKB_LAYOUT_INVALID,
            layout_idx_min: XKB_LAYOUT_INVALID,
            layout_idx_max: XKB_LAYOUT_INVALID,
            active: 0,
            kccgst_at_pos: [NUM_KCCGST_ENTRIES; NUM_KCCGST_ENTRIES],
            num_kccgst: 0,
            defined_kccgst_mask: 0,
        }
    }
}

/// `enum mlvo_match_type`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MlvoMatchType {
    /// Match the given plain value
    #[default]
    Normal,
    /// Match depending on the value of `wildcard_match_type`
    WildcardLegacy,
    /// Match empty value
    WildcardNone,
    /// Match non-empty value
    WildcardSome,
    /// Match any value, optionally empty
    WildcardAny,
    /// Match any entry in a group
    Group,
}

/// `enum wildcard_match_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WildcardMatchType {
    /// '*' matches only non-empty strings
    NonEmpty,
    /// '*' matches all strings
    All,
}

#[derive(Debug, Default)]
struct Rule {
    mlvo_value_at_pos: [Vec<u8>; NUM_MLVO_ENTRIES],
    match_type_at_pos: [MlvoMatchType; NUM_MLVO_ENTRIES],
    num_mlvo_values: usize,
    kccgst_value_at_pos: [Vec<u8>; NUM_KCCGST_ENTRIES],
    num_kccgst_values: usize,
    skip: bool,
}

/// `struct kccgst_buffer_slice`.
#[derive(Clone, Copy, Debug)]
struct KccgstBufferSlice {
    length: usize,
    kccgst: Kccgst,
    layout: LayoutIndex,
}

/// Buffer for pending KcCGST values
#[derive(Debug, Default)]
struct KccgstBuffer {
    buffer: Vec<u8>,
    /// Slice corresponding to each value in the buffer
    slices: Vec<KccgstBufferSlice>,
}

/// This is the main object used to match a given RMLVO against a rules
/// file and aggregate the results in a KcCGST. It goes through a simple
/// matching state machine, with tokens as transitions (see
/// matcher_match()).
struct Matcher {
    ctx: Rc<Context>,
    // Input.
    rmlvo: RuleNamesBroken,
    groups: Vec<Group>,
    // Current mapping.
    mapping: Mapping,
    // Current rule.
    rule: Rule,
    // Buffers for pending KcCGST values. Required in case of using layout
    // index ranges, to ensure that the values are merged in the expected order.
    // See the note: "Layout index ranges and merging KcCGST values".
    pending_kccgst: KccgstBuffer,
    // Output.
    kccgst: [Vec<u8>; NUM_KCCGST_ENTRIES],
}

fn strip_spaces(mut v: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = v {
        if is_space(*first) {
            v = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = v {
        if is_space(*last) {
            v = rest;
        } else {
            break;
        }
    }
    v
}

fn lossy(v: &[u8]) -> String {
    String::from_utf8_lossy(v).into_owned()
}

fn split_comma_separated_mlvo(ctx: &Context, mlvo: Mlvo, s: Option<&str>) -> Vec<MatchedSval> {
    let mut arr: Vec<MatchedSval> = Vec::new();

    // Make sure the array returned by this function always includes at
    // least one value, e.g. "" -> { "" } and "," -> { "", "" }.

    let Some(s) = s else {
        arr.push(MatchedSval {
            sval: Vec::new(),
            matched: false,
            layout: 0,
        });
        return arr;
    };
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;

    loop {
        let start = i;
        let mut val = MatchedSval {
            sval: Vec::new(),
            matched: false,
            // NOTE: Cannot store XKB_LAYOUT_INVALID
            layout: OPTIONS_MATCH_ALL_GROUPS,
        };
        while i < n && b[i] != b',' && b[i] != OPTIONS_GROUP_SPECIFIER_PREFIX {
            i += 1;
        }
        val.sval = strip_spaces(&b[start..i]).to_vec();

        if i < n && b[i] == OPTIONS_GROUP_SPECIFIER_PREFIX {
            // Handle numeric layout index
            i += 1;
            let layout_start = i;
            let mut layout: LayoutIndex = XKB_LAYOUT_INVALID;

            let count = parse_dec_to_uint32_t(&b[i..], &mut layout);
            if count > 0 {
                // Note: 1-indexed layout
                i += count as usize;
                if layout == 0 || layout > XKB_MAX_GROUPS {
                    log_err!(
                        ctx,
                        XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
                        "Invalid layout index {} for the RMVLO component: \"{}\"\n",
                        layout,
                        lossy(&val.sval)
                    );
                } else if mlvo != MLVO_OPTION {
                    log_warn!(
                        ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "Layout index {} is not supported for the RMLVO component: \"{}\"\n",
                        layout,
                        lossy(&val.sval)
                    );
                } else {
                    val.layout = layout - 1;
                }
            }

            // Consume until reaching next item or end of string
            let layout_index_end = i;
            while i < n && b[i] != b',' {
                i += 1;
            }
            if count <= 0 || layout_index_end != i {
                log_err!(
                    ctx,
                    XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
                    "Invalid layout index \"{}\" for the RMLVO component \"{}\"; discarding specifier.\n",
                    lossy(&b[layout_start..i]),
                    lossy(&val.sval)
                );
                val.layout = OPTIONS_MATCH_ALL_GROUPS;
            }
        }

        arr.push(val);

        if i >= n {
            break;
        }
        if b[i] == b',' {
            i += 1;
        }
    }

    arr
}

/// Resize `variants` to the length of `layouts`, warning or failing like upstream.
fn reconcile_layouts_and_variants(
    ctx: &Context,
    layouts: &[MatchedSval],
    variants: &mut Vec<MatchedSval>,
    layout: Option<&str>,
    variant: Option<&str>,
) {
    if layouts.len() > variants.len() {
        // Do not warn if no variants was provided
        if !variant.is_none_or(str::is_empty) {
            log_warn!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "More layouts than variants: \"{}\" vs. \"{}\".\n",
                layout.unwrap_or("(none)"),
                variant.unwrap_or("(none)")
            );
        }
        variants.resize_with(layouts.len(), MatchedSval::default);
    } else if layouts.len() < variants.len() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Less layouts than variants: \"{}\" vs. \"{}\".\n",
            layout.unwrap_or("(none)"),
            variant.unwrap_or("(none)")
        );
        variants.truncate(layouts.len());
        variants.shrink_to_fit();
    }
}

/// `matcher_new_from_rmlvo`: the matcher and the rules name to load.
fn matcher_new_from_rmlvo(rmlvo: &RmlvoBuilder) -> (Matcher, Option<String>) {
    let mut m = Matcher::new(rmlvo.ctx.clone());

    // Sanitize
    let mut names = RuleNames {
        rules: rmlvo.rules.clone(),
        model: rmlvo.model.clone(),
        // Initial values only used to detect missing entries
        layout: if rmlvo.layouts.is_empty() {
            None
        } else {
            Some("x".to_owned())
        },
        variant: if rmlvo.layouts.is_empty() {
            None
        } else {
            Some("x".to_owned())
        },
        options: if rmlvo.options.is_empty() {
            None
        } else {
            Some("x".to_owned())
        },
    };
    let changed = xkb_context_sanitize_rule_names(&rmlvo.ctx, &mut names);

    // Initialize matcher with sanitized names, if relevant
    let rules = if changed & RMLVO_RULES != 0 {
        names.rules.clone()
    } else {
        rmlvo.rules.clone()
    };

    // NOTE: upstream takes the length from the builder's model even when it was replaced by the
    // default one, so a defaulted (previously NULL or empty) model is the empty string here.
    if changed & RMLVO_MODEL == 0 {
        m.rmlvo.model.sval = rmlvo.model.as_deref().unwrap_or("").as_bytes().to_vec();
    }
    m.rmlvo.model.layout = OPTIONS_MATCH_ALL_GROUPS;

    debug_assert!(changed & RMLVO_LAYOUT != 0 || changed & RMLVO_VARIANT == 0);
    if changed & RMLVO_LAYOUT != 0 {
        // Layout and variant are tied together
        m.rmlvo.layouts = split_comma_separated_mlvo(&m.ctx, MLVO_LAYOUT, names.layout.as_deref());
        m.rmlvo.variants =
            split_comma_separated_mlvo(&m.ctx, MLVO_VARIANT, names.variant.as_deref());
        reconcile_layouts_and_variants(
            &m.ctx,
            &m.rmlvo.layouts,
            &mut m.rmlvo.variants,
            names.layout.as_deref(),
            names.variant.as_deref(),
        );
    } else {
        for layout in &rmlvo.layouts {
            m.rmlvo.layouts.push(MatchedSval {
                sval: layout.layout.as_bytes().to_vec(),
                layout: OPTIONS_MATCH_ALL_GROUPS,
                matched: false,
            });
            m.rmlvo.variants.push(MatchedSval {
                sval: layout.variant.as_deref().unwrap_or("").as_bytes().to_vec(),
                layout: OPTIONS_MATCH_ALL_GROUPS,
                matched: false,
            });
        }
    }

    if changed & RMLVO_OPTIONS != 0 {
        m.rmlvo.options = split_comma_separated_mlvo(&m.ctx, MLVO_OPTION, names.options.as_deref());
    } else {
        for option in &rmlvo.options {
            m.rmlvo.options.push(MatchedSval {
                sval: option.option.as_bytes().to_vec(),
                layout: if option.layout == XKB_LAYOUT_INVALID {
                    OPTIONS_MATCH_ALL_GROUPS
                } else {
                    option.layout
                },
                matched: false,
            });
        }
    }

    (m, rules)
}

fn matcher_new_from_names(ctx: &Rc<Context>, rmlvo: &RuleNames) -> Matcher {
    let mut m = Matcher::new(ctx.clone());

    m.rmlvo.model.sval = rmlvo.model.as_deref().unwrap_or("").as_bytes().to_vec();
    m.rmlvo.model.layout = OPTIONS_MATCH_ALL_GROUPS;
    m.rmlvo.layouts = split_comma_separated_mlvo(ctx, MLVO_LAYOUT, rmlvo.layout.as_deref());
    m.rmlvo.variants = split_comma_separated_mlvo(ctx, MLVO_VARIANT, rmlvo.variant.as_deref());
    m.rmlvo.options = split_comma_separated_mlvo(ctx, MLVO_OPTION, rmlvo.options.as_deref());

    reconcile_layouts_and_variants(
        ctx,
        &m.rmlvo.layouts,
        &mut m.rmlvo.variants,
        rmlvo.layout.as_deref(),
        rmlvo.variant.as_deref(),
    );

    m
}

// --- Special layout indices --------------------------------------------------------------

/// Special layout indices (`enum layout_index_ranges`).
const LAYOUT_INDEX_SINGLE: LayoutIndex = XKB_LAYOUT_INVALID - 4;
const LAYOUT_INDEX_FIRST: LayoutIndex = XKB_LAYOUT_INVALID - 3;
const LAYOUT_INDEX_LATER: LayoutIndex = XKB_LAYOUT_INVALID - 2;
const LAYOUT_INDEX_ANY: LayoutIndex = XKB_LAYOUT_INVALID - 1;

const _: () = assert!(
    XKB_MAX_GROUPS < LAYOUT_INDEX_SINGLE
        && LAYOUT_INDEX_SINGLE < LAYOUT_INDEX_FIRST
        && LAYOUT_INDEX_FIRST < LAYOUT_INDEX_LATER
        && LAYOUT_INDEX_LATER < LAYOUT_INDEX_ANY
        && LAYOUT_INDEX_ANY < XKB_LAYOUT_INVALID,
    "Special indices must respect certain order"
);

/// `parse_layout_int_index`: `s` is the text starting at `[`.
fn parse_layout_int_index(s: &[u8], max_len: usize, out: &mut LayoutIndex) -> i32 {
    // We expect a NULL-terminated string of at least length 3
    debug_assert!(max_len >= 3);
    let mut val: u32 = 0;
    let count = parse_dec_to_uint32_t(&s[1..max_len - 1], &mut val);
    if count <= 0 || s.get(1 + count as usize) != Some(&b']') || val == 0 || val > XKB_MAX_GROUPS {
        return -1;
    }
    // To zero-based index.
    *out = val - 1;
    count + 2 // == length "[index]"
}

/// Parse Kccgst layout index:
/// "[%i]" or "[n]", where "n" is a decimal number
fn extract_layout_index(s: &[u8], max_len: usize, out: &mut LayoutIndex) -> i32 {
    // This function is pretty stupid, but works for now.
    *out = XKB_LAYOUT_INVALID;
    if max_len < 3 || s[0] != b'[' {
        return -1;
    }
    if max_len > 3 && s[1] == b'%' && s[2] == b'i' && s[3] == b']' {
        // Special index: %i
        return 4; // == length "[%i]"
    }
    // Numeric index
    parse_layout_int_index(s, max_len, out)
}

/// Parse index of layout/variant in MLVO mapping
fn extract_mapping_layout_index(s: &[u8], max_len: usize, out: &mut LayoutIndex) -> i32 {
    static NAMES: [(&[u8], LayoutIndex); 4] = [
        (b"single]", LAYOUT_INDEX_SINGLE),
        (b"first]", LAYOUT_INDEX_FIRST),
        (b"later]", LAYOUT_INDEX_LATER),
        (b"any]", LAYOUT_INDEX_ANY),
    ];

    // Check for minimal `[` + index + `]`
    if max_len < 3 || s[0] != b'[' {
        *out = XKB_LAYOUT_INVALID;
        return -1;
    }

    // Try named indices ranges
    for (name, range) in NAMES {
        if s[1..max_len].starts_with(name) {
            *out = range;
            return name.len() as i32 + 1; // == length "[index]"
        }
    }

    // Try numeric index
    *out = XKB_LAYOUT_INVALID;
    parse_layout_int_index(s, max_len, out)
}

fn match_group(groups: &[Group], group_name: &[u8], to: &[u8]) -> bool {
    let Some(group) = groups.iter().find(|g| svaleq(&g.name, group_name)) else {
        // rules/evdev intentionally uses some undeclared group names
        // in rules (e.g. commented group definitions which may be
        // uncommented if needed). So we continue silently.
        return false;
    };

    group.elements.iter().any(|element| svaleq(to, element))
}

fn match_value(
    groups: &[Group],
    val: &[u8],
    to: &[u8],
    match_type: MlvoMatchType,
    wildcard_type: WildcardMatchType,
) -> bool {
    match match_type {
        // Match empty values only if explicitly required
        MlvoMatchType::WildcardLegacy => wildcard_type == WildcardMatchType::All || !to.is_empty(),
        MlvoMatchType::WildcardNone => to.is_empty(),
        MlvoMatchType::WildcardSome => !to.is_empty(),
        // Contrary to the legacy '*', this wild card *always* matches
        MlvoMatchType::WildcardAny => true,
        MlvoMatchType::Group => match_group(groups, val, to),
        MlvoMatchType::Normal => svaleq(val, to),
    }
}

fn match_value_and_mark(
    groups: &[Group],
    val: &[u8],
    to: &mut MatchedSval,
    match_type: MlvoMatchType,
    wildcard_type: WildcardMatchType,
) -> bool {
    let matched = match_value(groups, val, &to.sval, match_type, wildcard_type);
    if matched {
        to.matched = true;
    }
    matched
}

/// `concat_kccgst`: merge `from` into `into`.
///
/// Appending  bar to  foo ->  foo (not an error if this happens)
/// Appending +bar to  foo ->  foo+bar
/// Appending  bar to +foo ->  bar+foo
/// Appending +bar to +foo -> +foo+bar
fn concat_kccgst(into: &mut Vec<u8>, from: &[u8]) {
    let from_plus = is_merge_mode_prefix(from[0]);
    if from_plus || into.is_empty() {
        into.extend_from_slice(from);
    } else {
        let into_plus = is_merge_mode_prefix(into[0]);
        if into_plus {
            into.splice(0..0, from.iter().copied());
        }
    }
}

impl Matcher {
    fn new(ctx: Rc<Context>) -> Self {
        Self {
            ctx,
            rmlvo: RuleNamesBroken::default(),
            groups: Vec::new(),
            mapping: Mapping::default(),
            rule: Rule::default(),
            pending_kccgst: KccgstBuffer::default(),
            kccgst: Default::default(),
        }
    }

    fn matcher_group_start_new(&mut self, name: &[u8]) {
        self.groups.push(Group {
            name: name.to_vec(),
            elements: Vec::new(),
        });
    }

    fn matcher_group_add_element(&mut self, element: &[u8]) {
        if let Some(group) = self.groups.last_mut() {
            group.elements.push(element.to_vec());
        }
    }

    fn matcher_include(
        &mut self,
        parent_scanner: &mut Scanner<'_>,
        include_depth: u32,
        inc: &[u8],
    ) {
        if include_depth >= MAX_INCLUDE_DEPTH {
            scanner_err!(
                *parent_scanner,
                XKB_LOG_MESSAGE_NO_ID,
                "maximum include depth ({}) exceeded; maybe there is an include loop?",
                MAX_INCLUDE_DEPTH
            );
            return;
        }

        let mut stmt_file: String = lossy(inc);

        // Process %-expansion, if any
        let parent_file_name = parent_scanner.file_name.clone();
        let expanded = match expand_path(
            &self.ctx,
            &parent_file_name,
            &stmt_file,
            FILE_TYPE_RULES,
            PATH_MAX,
        ) {
            // Error
            Err(()) => return,
            Ok(expanded) => expanded,
        };
        let is_expanded = expanded.is_some();
        if let Some(path) = expanded {
            // %-expanded
            stmt_file = path;
        }

        // Lookup the first candidate
        let mut offset: u32 = 0;
        let absolute_path = is_absolute_path(&stmt_file);
        let mut found: Option<(File, String)>;
        if absolute_path {
            // Absolute path: no need for lookup in XKB paths
            if !is_expanded && stmt_file.len() >= PATH_MAX {
                // No %expansion: ensure it fits the path buffer
                log_err!(
                    self.ctx,
                    XKB_ERROR_INVALID_PATH,
                    "Path is too long: {} > {}, got raw path: {}\n",
                    stmt_file.len(),
                    PATH_MAX,
                    stmt_file
                );
                return;
            }
            found = File::open(&stmt_file).ok().map(|f| (f, stmt_file.clone()));
        } else if is_expanded {
            // Relative path after expansion
            //
            // Unlikely to happen, because %-expansion is meant to use absolute
            // paths. Considering that:
            // - we do not resolve paths before expansion, leading to unexpected
            //   result here;
            // - we need the buffer afterwards, but it currently contains the
            //   expanded path;
            // - this is an edge case;
            // we simply make the lookup fail.
            found = None;
        } else {
            // Relative path: lookup the first XKB path
            found = include_find_file(&self.ctx, &parent_file_name, &stmt_file, &mut offset, true);
        }

        while let Some((mut file, buf)) = found {
            let ret = read_rules_file(&self.ctx.clone(), self, include_depth + 1, &mut file, &buf);
            drop(file);
            if ret {
                return;
            }
            // Failed to parse rules or get all the components
            log_err!(
                self.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "No components returned from included XKB rules \"{}\"\n",
                buf
            );

            if absolute_path {
                // There is no point to search further if the path is absolute
                break;
            }

            // Try next XKB path
            offset += 1;
            found = include_find_file(&self.ctx, &parent_file_name, &stmt_file, &mut offset, true);
        }

        log_err!(
            self.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Failed to open included XKB rules \"{}\"\n",
            stmt_file
        );
    }

    fn matcher_mapping_start_new(&mut self) {
        let mapping = &mut self.mapping;
        mapping.mlvo_at_pos = [NUM_MLVO_ENTRIES; NUM_MLVO_ENTRIES];
        mapping.kccgst_at_pos = [NUM_KCCGST_ENTRIES; NUM_KCCGST_ENTRIES];
        mapping.has_layout_idx_range = false;
        mapping.layout_idx = XKB_LAYOUT_INVALID;
        mapping.variant_idx = XKB_LAYOUT_INVALID;
        mapping.layout_idx_min = XKB_LAYOUT_INVALID;
        mapping.layout_idx_max = XKB_LAYOUT_INVALID;
        mapping.num_mlvo = 0;
        mapping.num_kccgst = 0;
        mapping.defined_mlvo_mask = 0;
        mapping.defined_kccgst_mask = 0;
        mapping.active = 1;
    }

    #[inline]
    fn is_mlvo_mask_defined(&self, mlvo: Mlvo) -> bool {
        self.mapping.defined_mlvo_mask & (1u8 << mlvo) != 0
    }

    fn matcher_mapping_set_mlvo(&mut self, s: &mut Scanner<'_>, ident: &[u8]) {
        let mut mlvo: Mlvo = 0;
        while mlvo < NUM_MLVO_ENTRIES {
            if svaleq_prefix(RULES_MLVO_SVALS[mlvo], ident) {
                break;
            }
            mlvo += 1;
        }

        // Not found.
        if mlvo >= NUM_MLVO_ENTRIES {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: \"{}\" is not a valid value here; ignoring rule set",
                lossy(ident)
            );
            self.mapping.active = 0;
            return;
        }
        let mlvo_sval = RULES_MLVO_SVALS[mlvo];

        if self.is_mlvo_mask_defined(mlvo) {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: \"{}\" appears twice on the same line; ignoring rule set",
                lossy(mlvo_sval)
            );
            self.mapping.active = 0;
            return;
        }

        // If there are leftovers still, it must be an index.
        if mlvo_sval.len() < ident.len() {
            let mut idx: LayoutIndex = XKB_LAYOUT_INVALID;
            let rest = &ident[mlvo_sval.len()..];
            let consumed = extract_mapping_layout_index(rest, rest.len(), &mut idx);
            if rest.len() as i32 != consumed {
                scanner_err!(
                    *s,
                    XKB_ERROR_INVALID_RULES_SYNTAX,
                    "invalid mapping: \"{}\" may only be followed by a valid group index; ignoring rule set",
                    lossy(mlvo_sval)
                );
                self.mapping.active = 0;
                return;
            }

            if mlvo == MLVO_LAYOUT {
                self.mapping.layout_idx = idx;
            } else if mlvo == MLVO_VARIANT {
                self.mapping.variant_idx = idx;
            } else {
                scanner_err!(
                    *s,
                    XKB_ERROR_INVALID_RULES_SYNTAX,
                    "invalid mapping: \"{}\" cannot be followed by a group index; ignoring rule set",
                    lossy(mlvo_sval)
                );
                self.mapping.active = 0;
                return;
            }
        } else if mlvo == MLVO_LAYOUT {
            self.mapping.layout_idx = LAYOUT_INDEX_SINGLE;
        } else if mlvo == MLVO_VARIANT {
            self.mapping.variant_idx = LAYOUT_INDEX_SINGLE;
        }

        // Check that if both layout and variant are defined, then they must have
        // the same index
        if ((mlvo == MLVO_LAYOUT && self.is_mlvo_mask_defined(MLVO_VARIANT))
            || (mlvo == MLVO_VARIANT && self.is_mlvo_mask_defined(MLVO_LAYOUT)))
            && self.mapping.layout_idx != self.mapping.variant_idx
        {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: \"layout\" index must be the same as the \"variant\" index"
            );
            self.mapping.active = 0;
            return;
        }

        self.mapping.mlvo_at_pos[self.mapping.num_mlvo] = mlvo;
        self.mapping.defined_mlvo_mask |= 1u8 << mlvo;
        self.mapping.num_mlvo += 1;
    }

    fn matcher_mapping_set_layout_bounds(&mut self) {
        // Handle case where one of the index is XKB_LAYOUT_INVALID
        let mut idx = self.mapping.layout_idx.min(self.mapping.variant_idx);
        let num_layouts = self.rmlvo.layouts.len() as u32;
        let mapping_bounds_max = XKB_MAX_GROUPS.min(num_layouts);
        match idx {
            XKB_LAYOUT_INVALID => {
                // No layout nor variant
                debug_assert!(
                    !self.is_mlvo_mask_defined(MLVO_LAYOUT)
                        && !self.is_mlvo_mask_defined(MLVO_VARIANT)
                );
                let m = &mut self.mapping;
                m.has_layout_idx_range = false;
                m.layout_idx_min = XKB_LAYOUT_INVALID;
                m.layout_idx_max = XKB_LAYOUT_INVALID;
                m.active = 0x1;
            }
            LAYOUT_INDEX_LATER => {
                let m = &mut self.mapping;
                m.has_layout_idx_range = true;
                m.layout_idx_min = 1;
                m.layout_idx_max = mapping_bounds_max;
                // All but the first layout
                m.active = (((1u64 << m.layout_idx_max) - 1) & !1u64) as LayoutMask;
            }
            LAYOUT_INDEX_ANY => {
                let m = &mut self.mapping;
                m.has_layout_idx_range = true;
                m.layout_idx_min = 0;
                m.layout_idx_max = mapping_bounds_max;
                // All layouts
                m.active = ((1u64 << m.layout_idx_max) - 1) as LayoutMask;
            }
            _ => {
                if idx == LAYOUT_INDEX_SINGLE || idx == LAYOUT_INDEX_FIRST {
                    // No index or first index
                    idx = 0;
                }
                // Mere layout index
                let m = &mut self.mapping;
                m.has_layout_idx_range = false;
                m.layout_idx_min = idx;
                m.layout_idx_max = idx + 1;
                m.active = 1u32 << idx;
            }
        }
    }

    fn matcher_mapping_set_kccgst(&mut self, s: &mut Scanner<'_>, ident: &[u8]) {
        let mut kccgst: Kccgst = 0;
        while kccgst < NUM_KCCGST_ENTRIES {
            if svaleq(RULES_KCCGST_SVALS[kccgst], ident) {
                break;
            }
            kccgst += 1;
        }

        // Not found.
        if kccgst >= NUM_KCCGST_ENTRIES {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: \"{}\" is not a valid value here; ignoring rule set",
                lossy(ident)
            );
            self.mapping.active = 0;
            return;
        }

        if self.mapping.defined_kccgst_mask & (1u8 << kccgst) != 0 {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: \"{}\" appears twice on the same line; ignoring rule set",
                lossy(RULES_KCCGST_SVALS[kccgst])
            );
            self.mapping.active = 0;
            return;
        }

        self.mapping.kccgst_at_pos[self.mapping.num_kccgst] = kccgst;
        self.mapping.defined_kccgst_mask |= 1u8 << kccgst;
        self.mapping.num_kccgst += 1;
    }

    fn matcher_mapping_verify(&mut self, s: &mut Scanner<'_>) -> bool {
        if self.mapping.num_mlvo == 0 {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: must have at least one value on the left hand side; ignoring rule set"
            );
            return self.matcher_mapping_skip();
        }

        if self.mapping.num_kccgst == 0 {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid mapping: must have at least one value on the right hand side; ignoring rule set"
            );
            return self.matcher_mapping_skip();
        }

        // This following is very stupid, but this is how it works.
        // See the "Notes" section in the overview above.

        if self.is_mlvo_mask_defined(MLVO_LAYOUT) {
            debug_assert!(self.mapping.layout_idx != XKB_LAYOUT_INVALID);
            let n = self.rmlvo.layouts.len();
            match self.mapping.layout_idx {
                LAYOUT_INDEX_SINGLE => {
                    // Layout rule without index matches when
                    // exactly 1 layout is specified
                    if n > 1 {
                        return self.matcher_mapping_skip();
                    }
                }
                // No restrictions
                LAYOUT_INDEX_ANY | LAYOUT_INDEX_LATER | LAYOUT_INDEX_FIRST => {}
                // Layout rule with index matches when at least 2 layouts are
                // specified. Index must be in valid range.
                idx => {
                    if n < 2 || idx as usize >= n {
                        return self.matcher_mapping_skip();
                    }
                }
            }
        }

        if self.is_mlvo_mask_defined(MLVO_VARIANT) {
            debug_assert!(self.mapping.variant_idx != XKB_LAYOUT_INVALID);
            let n = self.rmlvo.variants.len();
            match self.mapping.variant_idx {
                LAYOUT_INDEX_SINGLE => {
                    // Variant rule without index matches
                    // when exactly 1 variant is specified
                    if n > 1 {
                        return self.matcher_mapping_skip();
                    }
                }
                // No restriction
                LAYOUT_INDEX_ANY | LAYOUT_INDEX_LATER | LAYOUT_INDEX_FIRST => {}
                // Variant rule with index matches when at least 2 variants are
                // specified. Index must be in valid range.
                idx => {
                    if n < 2 || idx as usize >= n {
                        return self.matcher_mapping_skip();
                    }
                }
            }
        }

        true
    }

    /// The `skip:` label of matcher_mapping_verify.
    fn matcher_mapping_skip(&mut self) -> bool {
        self.mapping.active = 0;
        false
    }

    fn matcher_rule_start_new(&mut self) {
        self.rule = Rule {
            skip: self.mapping.active == 0,
            ..Rule::default()
        };
    }

    fn matcher_rule_set_mlvo_common(
        &mut self,
        s: &mut Scanner<'_>,
        ident: &[u8],
        match_type: MlvoMatchType,
    ) {
        if self.rule.num_mlvo_values >= self.mapping.num_mlvo {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid rule: has more values than the mapping line; ignoring rule"
            );
            self.rule.skip = true;
            return;
        }
        let n = self.rule.num_mlvo_values;
        self.rule.match_type_at_pos[n] = match_type;
        self.rule.mlvo_value_at_pos[n] = ident.to_vec();
        self.rule.num_mlvo_values += 1;
    }

    fn matcher_rule_set_mlvo_wildcard(&mut self, s: &mut Scanner<'_>, match_type: MlvoMatchType) {
        self.matcher_rule_set_mlvo_common(s, &[], match_type);
    }

    fn matcher_rule_set_mlvo_group(&mut self, s: &mut Scanner<'_>, ident: &[u8]) {
        self.matcher_rule_set_mlvo_common(s, ident, MlvoMatchType::Group);
    }

    fn matcher_rule_set_mlvo(&mut self, s: &mut Scanner<'_>, ident: &[u8]) {
        self.matcher_rule_set_mlvo_common(s, ident, MlvoMatchType::Normal);
    }

    fn matcher_rule_set_kccgst(&mut self, s: &mut Scanner<'_>, ident: &[u8]) {
        if self.rule.num_kccgst_values >= self.mapping.num_kccgst {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid rule: has more values than the mapping line; ignoring rule"
            );
            self.rule.skip = true;
            return;
        }
        let n = self.rule.num_kccgst_values;
        self.rule.kccgst_value_at_pos[n] = ident.to_vec();
        self.rule.num_kccgst_values += 1;
    }

    /// This function performs %-expansion on `value` (see overview above),
    /// and appends the result to `expanded`.
    fn expand_rmlvo_in_kccgst_value(
        &mut self,
        s: &mut Scanner<'_>,
        value: &[u8],
        layout_idx: LayoutIndex,
        expanded: &mut Vec<u8>,
        i: &mut usize,
    ) -> bool {
        let str_ = value;
        let len = value.len();

        // Some ugly hand-lexing here, but going through the scanner is more
        // trouble than it's worth, and the format is ugly on its own merit.

        // %i not as layout/variant index "%l[%i]" but as qualifier ":%i"
        if str_[*i] == b'i' && (*i + 1 == len || is_merge_mode_prefix(str_[*i + 1])) {
            if layout_idx == XKB_LAYOUT_INVALID {
                scanner_err!(
                    *s,
                    XKB_ERROR_RULES_INVALID_LAYOUT_INDEX_PERCENT_EXPANSION,
                    "Invalid %i in %-expansion: there is no corresponding layout nor variant in the MLVO fields of the rules header."
                );
                return expansion_error(s);
            }
            *i += 1;
            expanded.extend_from_slice((layout_idx + 1).to_string().as_bytes());
            return true;
        }

        let mut pfx: u8 = 0;
        let mut sfx: u8 = 0;

        // Check for prefix.
        if str_[*i] == b'('
            || is_merge_mode_prefix(str_[*i])
            || str_[*i] == b'_'
            || str_[*i] == b'-'
        {
            pfx = str_[*i];
            if str_[*i] == b'(' {
                sfx = b')';
            }
            *i += 1;
            if *i >= len {
                return expansion_error(s);
            }
        }

        // Mandatory model/layout/variant specifier.
        let mlv: Mlvo = {
            let c = str_[*i];
            *i += 1;
            match c {
                b'm' => MLVO_MODEL,
                b'l' => MLVO_LAYOUT,
                b'v' => MLVO_VARIANT,
                _ => return expansion_error(s),
            }
        };

        // Check for index.
        let mut idx: LayoutIndex = XKB_LAYOUT_INVALID;
        let mut expanded_index = false;
        if *i < len && str_[*i] == b'[' {
            if mlv != MLVO_LAYOUT && mlv != MLVO_VARIANT {
                scanner_err!(
                    *s,
                    XKB_ERROR_INVALID_RULES_SYNTAX,
                    "invalid index in %-expansion; may only index layout or variant"
                );
                return expansion_error(s);
            }

            let consumed = extract_layout_index(&str_[*i..], len - *i, &mut idx);
            if consumed == -1 {
                return expansion_error(s);
            }
            if idx == XKB_LAYOUT_INVALID {
                // %i encountered
                debug_assert!(layout_idx != XKB_LAYOUT_INVALID);
                idx = layout_idx;
                expanded_index = true;
            }
            *i += consumed as usize;
        }

        // Check for suffix, if there supposed to be one.
        if sfx != 0 {
            if *i >= len {
                return expansion_error(s);
            }
            let c = str_[*i];
            *i += 1;
            if c != sfx {
                return expansion_error(s);
            }
        }

        // Get the expanded value.
        let expanded_value: Option<&mut MatchedSval> = if mlv == MLVO_LAYOUT {
            let list = &mut self.rmlvo.layouts;
            if idx == XKB_LAYOUT_INVALID {
                // No index provided: match only if single layout
                if list.len() == 1 {
                    Some(&mut list[0])
                } else {
                    None
                }
            // Some index provided: expand only if it is %i or
            // if there are multiple layouts
            } else if (idx as usize) < list.len() && (expanded_index || list.len() > 1) {
                Some(&mut list[idx as usize])
            } else {
                None
            }
        } else if mlv == MLVO_VARIANT {
            let list = &mut self.rmlvo.variants;
            if idx == XKB_LAYOUT_INVALID {
                // No index provided: match only if single variant
                if list.len() == 1 {
                    Some(&mut list[0])
                } else {
                    None
                }
            // Some index provided: expand only if it is %i or
            // if there are multiple variants
            } else if (idx as usize) < list.len() && (expanded_index || list.len() > 1) {
                Some(&mut list[idx as usize])
            } else {
                None
            }
        } else {
            Some(&mut self.rmlvo.model)
        };

        // If we didn't get one, skip silently.
        let Some(expanded_value) = expanded_value else {
            return true;
        };
        if expanded_value.sval.is_empty() {
            return true;
        }

        if pfx != 0 {
            expanded.push(pfx);
        }
        expanded.extend_from_slice(&expanded_value.sval);
        if sfx != 0 {
            expanded.push(sfx);
        }
        expanded_value.matched = true;

        true
    }

    /// This function performs :all replacement on `value` (see overview above),
    /// and appends the result to `expanded`.
    #[allow(clippy::too_many_arguments)] // PORT: same parameters as upstream
    fn expand_qualifier_in_kccgst_value(
        &self,
        s: &mut Scanner<'_>,
        value: &[u8],
        expanded: &mut Vec<u8>,
        has_layout_idx_range: bool,
        has_separator: bool,
        prefix_idx: usize,
        i: &mut usize,
    ) {
        let str_ = value;
        let len = value.len();

        // "all" followed by nothing or by a layout separator
        if *i + 2 < len
            && str_[*i] == b'a'
            && str_[*i + 1] == b'l'
            && str_[*i + 2] == b'l'
            && (*i + 3 == len || is_merge_mode_prefix(str_[*i + 3]))
        {
            if has_layout_idx_range {
                scanner_vrb!(
                    *s,
                    XKB_LOG_VERBOSITY_DETAILED,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Using :all qualifier with indices range is not recommended."
                );
            }
            // Add at least one layout
            expanded.push(b'1');
            // Check for more layouts (slow path)
            if self.rmlvo.layouts.len() > 1 {
                let prefix_length = expanded.len() - prefix_idx - 1;
                let upper = XKB_MAX_GROUPS.min(self.rmlvo.layouts.len() as u32);
                for l in 1..upper {
                    if !has_separator {
                        expanded.push(MERGE_DEFAULT_PREFIX);
                    }
                    // Append prefix
                    let prefix: Vec<u8> = expanded[prefix_idx..prefix_idx + prefix_length].to_vec();
                    expanded.extend_from_slice(&prefix);
                    // Append index
                    expanded.extend_from_slice((l + 1).to_string().as_bytes());
                }
            }
            *i += 3;
        }
    }

    /// This function performs %-expansion and :all-expansion on `value`
    /// (see overview above), and appends the result to `to`.
    fn append_expanded_kccgst_value(
        &mut self,
        s: &mut Scanner<'_>,
        merge: bool,
        to: &mut Vec<u8>,
        value: &[u8],
        layout_idx: LayoutIndex,
    ) -> bool {
        let str_ = value;
        let mut expanded: Vec<u8> = Vec::new();
        let mut last_item_idx = 0;
        let mut has_separator = false;

        let mut i = 0;
        while i < value.len() {
            // Check if that's a start of an expansion or qualifier
            match str_[i] {
                // Qualifier
                b':' => {
                    expanded.push(str_[i]);
                    i += 1;
                    let has_layout_idx_range = self.mapping.has_layout_idx_range;
                    self.expand_qualifier_in_kccgst_value(
                        s,
                        value,
                        &mut expanded,
                        has_layout_idx_range,
                        has_separator,
                        last_item_idx,
                        &mut i,
                    );
                }
                // Expansion
                b'%' => {
                    i += 1;
                    if i >= value.len()
                        || !self.expand_rmlvo_in_kccgst_value(
                            s,
                            value,
                            layout_idx,
                            &mut expanded,
                            &mut i,
                        )
                    {
                        return false;
                    }
                }
                // New item
                MERGE_OVERRIDE_PREFIX | MERGE_AUGMENT_PREFIX | MERGE_REPLACE_PREFIX => {
                    expanded.push(str_[i]);
                    i += 1;
                    last_item_idx = expanded.len() - 1;
                    has_separator = true;
                }
                // Just a normal character.
                _ => {
                    expanded.push(str_[i]);
                    i += 1;
                }
            }
        }

        // See note: "Layout index ranges and merging KcCGST values"
        if merge {
            if !expanded.is_empty() {
                concat_kccgst(to, &expanded);
            }
        } else {
            to.extend_from_slice(&expanded);
        }
        true
    }

    fn matcher_append_pending_kccgst(&mut self) -> bool {
        if !self.mapping.has_layout_idx_range {
            return true;
        }
        // Handle pending KcCGST values
        // See note: "Layout index ranges and merging KcCGST values"
        for i in 0..self.mapping.num_kccgst {
            let kccgst = self.mapping.kccgst_at_pos[i];
            // For each relevant layout, append the relevant KcCGST values to
            // the output.
            for layout in self.mapping.layout_idx_min..self.mapping.layout_idx_max {
                // There may be multiple values to add if the rule set involved
                // options. Process them sequentially.
                let buf = &self.pending_kccgst;
                let mut offset = 0;
                for slice in &buf.slices {
                    if slice.kccgst == kccgst && slice.layout == layout && slice.length != 0 {
                        concat_kccgst(
                            &mut self.kccgst[kccgst],
                            &buf.buffer[offset..offset + slice.length],
                        );
                    }
                    offset += slice.length;
                }
            }
        }
        // Ensure we won't come here before the next relevant rule set
        self.mapping.has_layout_idx_range = false;
        true
    }

    fn matcher_rule_verify(&mut self, s: &mut Scanner<'_>) {
        if self.rule.num_mlvo_values != self.mapping.num_mlvo
            || self.rule.num_kccgst_values != self.mapping.num_kccgst
        {
            scanner_err!(
                *s,
                XKB_ERROR_INVALID_RULES_SYNTAX,
                "invalid rule: must have same number of values as mapping line; ignoring rule"
            );
            self.rule.skip = true;
        }
    }

    fn matcher_rule_apply_if_matches(&mut self, s: &mut Scanner<'_>) {
        // Initial candidates (used if self.mapping.has_layout_idx_range == true)
        let mut candidate_layouts: LayoutMask = self.mapping.active;
        // Loop over MLVO pattern components
        for i in 0..self.mapping.num_mlvo {
            let mlvo = self.mapping.mlvo_at_pos[i];
            let value = std::mem::take(&mut self.rule.mlvo_value_at_pos[i]);
            let match_type = self.rule.match_type_at_pos[i];
            let mut matched = false;
            let groups = &self.groups;

            // NOTE: Wild card * matches empty values only for model and options, as
            // implemented in libxkbfile and xserver. The reason for such different
            // treatment is not documented.
            if mlvo == MLVO_MODEL {
                matched = match_value_and_mark(
                    groups,
                    &value,
                    &mut self.rmlvo.model,
                    match_type,
                    WildcardMatchType::All,
                );
            } else if self.mapping.has_layout_idx_range {
                // Special index: loop over the index range
                let mut idx = self.mapping.layout_idx_min;
                while idx < self.mapping.layout_idx_max && candidate_layouts != 0 {
                    // Process only if index not skipped
                    let mask: LayoutMask = 1u32 << idx;
                    if candidate_layouts & mask != 0 {
                        match mlvo {
                            MLVO_LAYOUT => {
                                let to = &mut self.rmlvo.layouts[idx as usize];
                                if match_value_and_mark(
                                    groups,
                                    &value,
                                    to,
                                    match_type,
                                    WildcardMatchType::NonEmpty,
                                ) {
                                    // Mark matched, keep index
                                    matched = true;
                                } else {
                                    // Not matched, remove index
                                    candidate_layouts &= !mask;
                                }
                            }
                            MLVO_VARIANT => {
                                let to = &mut self.rmlvo.variants[idx as usize];
                                if match_value_and_mark(
                                    groups,
                                    &value,
                                    to,
                                    match_type,
                                    WildcardMatchType::NonEmpty,
                                ) {
                                    // Mark matched, keep index
                                    matched = true;
                                } else {
                                    // Not matched, remove index
                                    candidate_layouts &= !mask;
                                }
                            }
                            _ => {
                                debug_assert!(mlvo == MLVO_OPTION);
                                let mut found_option = false;
                                for to in &mut self.rmlvo.options {
                                    // Skip if layout-specific option and the target
                                    // layout does not match.
                                    if to.layout != OPTIONS_MATCH_ALL_GROUPS && to.layout != idx {
                                        continue;
                                    }
                                    if match_value_and_mark(
                                        groups,
                                        &value,
                                        to,
                                        match_type,
                                        WildcardMatchType::All,
                                    ) {
                                        // Mark matched, keep index
                                        matched = true;
                                        found_option = true;
                                        break;
                                    }
                                }
                                if !found_option {
                                    // Not matched, remove index
                                    candidate_layouts &= !mask;
                                }
                            }
                        }
                    }
                    idx += 1;
                }
            } else {
                // Numeric index or no index
                match mlvo {
                    MLVO_LAYOUT => {
                        let to = &mut self.rmlvo.layouts[self.mapping.layout_idx_min as usize];
                        matched = match_value_and_mark(
                            groups,
                            &value,
                            to,
                            match_type,
                            WildcardMatchType::NonEmpty,
                        );
                    }
                    MLVO_VARIANT => {
                        let to = &mut self.rmlvo.variants[self.mapping.layout_idx_min as usize];
                        matched = match_value_and_mark(
                            groups,
                            &value,
                            to,
                            match_type,
                            WildcardMatchType::NonEmpty,
                        );
                    }
                    _ => {
                        debug_assert!(mlvo == MLVO_OPTION);
                        for to in &mut self.rmlvo.options {
                            // Skip if it is a layout-specific option and either:
                            // - the rule has no layout nor variant field
                            //   (layout_idx_min == XKB_LAYOUT_INVALID), or
                            // - the target layout index does not match.
                            if to.layout != OPTIONS_MATCH_ALL_GROUPS
                                && to.layout != self.mapping.layout_idx_min
                            {
                                continue;
                            }
                            matched = match_value_and_mark(
                                groups,
                                &value,
                                to,
                                match_type,
                                WildcardMatchType::All,
                            );
                            if matched {
                                break;
                            }
                        }
                    }
                }
            }

            self.rule.mlvo_value_at_pos[i] = value;
            if !matched {
                return;
            }
        }

        if self.mapping.has_layout_idx_range {
            // Special index: loop over the index range
            for idx in self.mapping.layout_idx_min..self.mapping.layout_idx_max {
                if candidate_layouts & (1u32 << idx) != 0 {
                    for i in 0..self.mapping.num_kccgst {
                        let kccgst = self.mapping.kccgst_at_pos[i];
                        let value = self.rule.kccgst_value_at_pos[i].clone();
                        // [NOTE] Layout index ranges and merging KcCGST values
                        //
                        // Layout indices match following first the order of the
                        // rules in the file, then their natural order. So do not
                        // merge with the output for now but buffer the resulting
                        // KcCGST value and wait reaching the end of the rule set.
                        //
                        // Because the rule set may also involve options, it may
                        // match multiple times for the *same* layout index. So
                        // buffer the result of *each* match.
                        //
                        // When the end of the rule set is reached, merge buffered
                        // KcCGST sequentially, following first the layouts order,
                        // then the order of the rules in the file.
                        //
                        // Example:
                        //
                        // ! model = symbols
                        //   *     = pc
                        // ! layout[any] option = symbols
                        //   C           1      = +c1:%i
                        //   C           2      = +c2:%i
                        //   B           3      = skip
                        //   B           4      = +b:%i
                        //
                        // The result of {layout: "A,B,C", options: "4,3,2,1"} is:
                        // symbols = pc+b:2+c1:3+c2:3.
                        //
                        // - `skip` was dropped because it has no explicit merge
                        //   mode;
                        // - although every rule was matched in order, the resulting
                        //   order of the symbols follows the order of the layouts,
                        //   so `+b` appears before `+c1` and `+c2`.
                        // - the relative order of the options for layout C follows
                        //   the order within the rule set, not the order of RMLVO.
                        let mut buffer = std::mem::take(&mut self.pending_kccgst.buffer);
                        let prev_buffer_length = buffer.len();
                        self.append_expanded_kccgst_value(s, false, &mut buffer, &value, idx);
                        let length = buffer.len() - prev_buffer_length;
                        self.pending_kccgst.buffer = buffer;
                        self.pending_kccgst.slices.push(KccgstBufferSlice {
                            length,
                            kccgst,
                            layout: idx,
                        });
                    }
                }
            }
        } else {
            // Numeric index or no index
            for i in 0..self.mapping.num_kccgst {
                let kccgst = self.mapping.kccgst_at_pos[i];
                let value = self.rule.kccgst_value_at_pos[i].clone();
                let mut to = std::mem::take(&mut self.kccgst[kccgst]);
                let layout_idx = self.mapping.layout_idx_min;
                self.append_expanded_kccgst_value(s, true, &mut to, &value, layout_idx);
                self.kccgst[kccgst] = to;
            }
        }

        // If a rule matches in a rule set, the rest of the set should be
        // skipped. However, rule sets matching against options may contain
        // several legitimate rules, so they are processed entirely.
        if !self.is_mlvo_mask_defined(MLVO_OPTION) {
            self.mapping.active &= !candidate_layouts;
        }
    }
}

/// The `error:` label of expand_rmlvo_in_kccgst_value.
fn expansion_error(s: &mut Scanner<'_>) -> bool {
    scanner_err!(
        *s,
        XKB_ERROR_INVALID_RULES_SYNTAX,
        "invalid %-expansion in value; not used"
    );
    false
}

/// The labels of matcher_match().
#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchState {
    Initial,
    Bang,
    GroupName,
    GroupElement,
    IncludeStatement,
    IncludeStatementEnd,
    MappingMlvo,
    MappingKccgst,
    RuleMlvoFirst,
    RuleMlvo,
    RuleMlvoNoTok,
    RuleKccgst,
}

fn matcher_match(m: &mut Matcher, s: &mut Scanner<'_>, include_depth: u32) -> bool {
    let mut tok: RulesToken;
    let mut val: &[u8] = &[];
    let mut state = MatchState::Initial;

    // Shared tail of every `default: goto unexpected;`.
    macro_rules! unexpected {
        ($tok:expr) => {{
            if $tok == RulesToken::Error {
                return false;
            }
            scanner_err!(*s, XKB_ERROR_INVALID_RULES_SYNTAX, "unexpected token");
            return false;
        }};
    }

    // Tokens are read through this to keep `val` assigned like upstream's `m->val`.
    macro_rules! gettok {
        () => {{
            let (t, v) = lex(s);
            if matches!(t, RulesToken::Identifier | RulesToken::GroupName) {
                val = v;
            }
            t
        }};
    }

    tok = RulesToken::EndOfFile;
    loop {
        match state {
            MatchState::Initial => {
                tok = gettok!();
                match tok {
                    RulesToken::Bang => state = MatchState::Bang,
                    RulesToken::EndOfLine => state = MatchState::Initial,
                    RulesToken::EndOfFile => return true,
                    _ => unexpected!(tok),
                }
            }

            MatchState::Bang => {
                tok = gettok!();
                match tok {
                    RulesToken::GroupName => {
                        m.matcher_group_start_new(val);
                        state = MatchState::GroupName;
                    }
                    RulesToken::Include => state = MatchState::IncludeStatement,
                    RulesToken::Identifier => {
                        m.matcher_mapping_start_new();
                        m.matcher_mapping_set_mlvo(s, val);
                        state = MatchState::MappingMlvo;
                    }
                    _ => unexpected!(tok),
                }
            }

            MatchState::GroupName => {
                tok = gettok!();
                match tok {
                    RulesToken::Equals => state = MatchState::GroupElement,
                    _ => unexpected!(tok),
                }
            }

            MatchState::GroupElement => {
                tok = gettok!();
                match tok {
                    RulesToken::Identifier => {
                        m.matcher_group_add_element(val);
                        state = MatchState::GroupElement;
                    }
                    RulesToken::EndOfLine => state = MatchState::Initial,
                    _ => unexpected!(tok),
                }
            }

            MatchState::IncludeStatement => {
                tok = gettok!();
                match tok {
                    RulesToken::Identifier => {
                        m.matcher_include(s, include_depth, val);
                        state = MatchState::IncludeStatementEnd;
                    }
                    _ => unexpected!(tok),
                }
            }

            MatchState::IncludeStatementEnd => {
                tok = gettok!();
                match tok {
                    RulesToken::EndOfLine => state = MatchState::Initial,
                    _ => unexpected!(tok),
                }
            }

            MatchState::MappingMlvo => {
                tok = gettok!();
                match tok {
                    RulesToken::Identifier => {
                        if m.mapping.active != 0 {
                            m.matcher_mapping_set_mlvo(s, val);
                        }
                        state = MatchState::MappingMlvo;
                    }
                    RulesToken::Equals => state = MatchState::MappingKccgst,
                    _ => unexpected!(tok),
                }
            }

            MatchState::MappingKccgst => {
                tok = gettok!();
                match tok {
                    RulesToken::Identifier => {
                        if m.mapping.active != 0 {
                            m.matcher_mapping_set_kccgst(s, val);
                        }
                        state = MatchState::MappingKccgst;
                    }
                    RulesToken::EndOfLine => {
                        if m.mapping.active != 0 && m.matcher_mapping_verify(s) {
                            m.matcher_mapping_set_layout_bounds();
                            if m.mapping.has_layout_idx_range {
                                // Lazily reset buffers for layout index ranges.
                                // We'll reuse the allocations.
                                m.pending_kccgst.buffer.clear();
                                m.pending_kccgst.slices.clear();
                            }
                        }
                        state = MatchState::RuleMlvoFirst;
                    }
                    _ => unexpected!(tok),
                }
            }

            MatchState::RuleMlvoFirst => {
                tok = gettok!();
                match tok {
                    RulesToken::Bang => {
                        m.matcher_append_pending_kccgst();
                        state = MatchState::Bang;
                    }
                    RulesToken::EndOfLine => state = MatchState::RuleMlvoFirst,
                    RulesToken::EndOfFile => {
                        m.matcher_append_pending_kccgst();
                        return true;
                    }
                    _ => {
                        m.matcher_rule_start_new();
                        state = MatchState::RuleMlvoNoTok;
                    }
                }
            }

            MatchState::RuleMlvo => {
                tok = gettok!();
                state = MatchState::RuleMlvoNoTok;
            }

            MatchState::RuleMlvoNoTok => match tok {
                RulesToken::Identifier => {
                    if !m.rule.skip {
                        if val.len() == 1 && val[0] == b'+' {
                            m.matcher_rule_set_mlvo_wildcard(s, MlvoMatchType::WildcardSome);
                        } else {
                            m.matcher_rule_set_mlvo(s, val);
                        }
                    }
                    state = MatchState::RuleMlvo;
                }
                RulesToken::WildCardStar => {
                    if !m.rule.skip {
                        m.matcher_rule_set_mlvo_wildcard(s, MlvoMatchType::WildcardLegacy);
                    }
                    state = MatchState::RuleMlvo;
                }
                RulesToken::WildCardNone => {
                    if !m.rule.skip {
                        m.matcher_rule_set_mlvo_wildcard(s, MlvoMatchType::WildcardNone);
                    }
                    state = MatchState::RuleMlvo;
                }
                RulesToken::WildCardSome => {
                    if !m.rule.skip {
                        m.matcher_rule_set_mlvo_wildcard(s, MlvoMatchType::WildcardSome);
                    }
                    state = MatchState::RuleMlvo;
                }
                RulesToken::WildCardAny => {
                    if !m.rule.skip {
                        m.matcher_rule_set_mlvo_wildcard(s, MlvoMatchType::WildcardAny);
                    }
                    state = MatchState::RuleMlvo;
                }
                RulesToken::GroupName => {
                    if !m.rule.skip {
                        m.matcher_rule_set_mlvo_group(s, val);
                    }
                    state = MatchState::RuleMlvo;
                }
                RulesToken::Equals => state = MatchState::RuleKccgst,
                _ => unexpected!(tok),
            },

            MatchState::RuleKccgst => {
                tok = gettok!();
                match tok {
                    RulesToken::Identifier => {
                        if !m.rule.skip {
                            m.matcher_rule_set_kccgst(s, val);
                        }
                        state = MatchState::RuleKccgst;
                    }
                    RulesToken::EndOfLine => {
                        if !m.rule.skip {
                            m.matcher_rule_verify(s);
                        }
                        if !m.rule.skip {
                            m.matcher_rule_apply_if_matches(s);
                        }
                        state = MatchState::RuleMlvoFirst;
                    }
                    _ => unexpected!(tok),
                }
            }
        }
    }
}

fn read_rules_file(
    ctx: &Rc<Context>,
    matcher: &mut Matcher,
    include_depth: u32,
    file: &mut File,
    path: &str,
) -> bool {
    let Some(string) = map_file(file) else {
        let err = std::io::Error::last_os_error().to_string();
        let err = err
            .split(" (os error")
            .next()
            .unwrap_or_default()
            .to_owned();
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Couldn't read rules file \"{}\": {}\n",
            path,
            err
        );
        return false;
    };

    let mut scanner = scanner_init(&matcher.ctx.clone(), &string, path);

    // Basic detection of wrong character encoding.
    // The first character relevant to the grammar must be ASCII:
    // whitespace, !, / (for comment)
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
        return false;
    }

    matcher_match(matcher, &mut scanner, include_depth)
}

// --- Includes (xkbcomp/include.rs) -------------------------------------------------------

/// `FindFileInXkbPath` for rules files: the open file and its path.
fn include_find_file(
    ctx: &Rc<Context>,
    parent_file_name: &str,
    name: &str,
    offset: &mut u32,
    required: bool,
) -> Option<(File, String)> {
    let mut path = String::new();
    let file = FindFileInXkbPath(
        ctx,
        parent_file_name,
        name,
        FILE_TYPE_RULES,
        &mut path,
        offset,
        required,
    )?;
    Some((file, path))
}

/// XKB extension: append all *.pre or *.post optional partial rules files.
/// This is a lightweight extension mechanism to enable *simple* rules files
/// composition: rules files are just processed sequentially using the matcher
/// resulting from the previous file.
fn xkb_resolve_partial_rules(
    ctx: &Rc<Context>,
    rules: &str,
    suffix: &str,
    matcher: &mut Matcher,
) -> bool {
    // Set partial rules filename: canonical rules filename + suffix
    let partial_rules = format!("{rules}{suffix}");
    // Arbitrary, but we do not expect long names
    if partial_rules.len() >= 60 {
        log_err!(
            ctx,
            XKB_ERROR_CANNOT_RESOLVE_RMLVO,
            "Cannot load XKB rules \"{}{}\"\n",
            rules,
            suffix
        );
        return false;
    }

    // Traverse all include paths and resolve all corresponding partial rules.
    // These files are optional, but required to be valid if present.
    let mut offset: u32 = 0;
    while let Some((mut file, path)) =
        include_find_file(ctx, "(unknown)", &partial_rules, &mut offset, false)
    {
        let ok = read_rules_file(ctx, matcher, 0, &mut file, &path);
        drop(file);
        if !ok {
            log_err!(
                ctx,
                XKB_ERROR_CANNOT_RESOLVE_RMLVO,
                "Error while parsing XKB rules \"{}\"\n",
                path
            );
            return false;
        }
        offset += 1;
    }

    true
}

fn into_component(buf: &mut Vec<u8>) -> Option<String> {
    if buf.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&std::mem::take(buf)).into_owned())
}

fn xkb_resolve_rules(
    ctx: &Rc<Context>,
    rules: &str,
    matcher: &mut Matcher,
    out: &mut ComponentNames,
    explicit_layouts: Option<&mut LayoutIndex>,
) -> bool {
    // First check if the main rules file exists or error early
    let mut offset: u32 = 0;
    let Some((mut file, path)) = include_find_file(ctx, "(unknown)", rules, &mut offset, true)
    else {
        log_err!(
            ctx,
            XKB_ERROR_CANNOT_RESOLVE_RMLVO,
            "Cannot load XKB rules \"{}\"\n",
            rules
        );
        return false;
    };

    // Final rule set is equivalent to:
    //
    // ! include <include path 1>/rules/<rules>.pre  // only if defined
    // …
    // ! include <include path n>/rules/<rules>.pre  // only if defined
    // ! include <rules>                             // main rules file
    // ! include <include path 1>/rules/<rules>.post // only if defined
    // …
    // ! include <include path n>/rules/<rules>.post // only if defined

    // XKB extension: resolve optional <rules>.pre files
    if !xkb_resolve_partial_rules(ctx, rules, ".pre", matcher) {
        return false;
    }

    // Resolve main <rules> file
    let ret = read_rules_file(ctx, matcher, 0, &mut file, &path);
    drop(file);
    if !ret {
        log_err!(
            ctx,
            XKB_ERROR_CANNOT_RESOLVE_RMLVO,
            "Error while parsing XKB rules \"{}\"\n",
            path
        );
        return false;
    }

    // XKB extension: resolve optional <rules>.post files
    if !xkb_resolve_partial_rules(ctx, rules, ".post", matcher) {
        return false;
    }

    // Check we got required components
    if matcher.kccgst[KCCGST_KEYCODES].is_empty()
        || matcher.kccgst[KCCGST_TYPES].is_empty()
        || matcher.kccgst[KCCGST_COMPAT].is_empty()
        // || matcher.kccgst[KCCGST_GEOMETRY].is_empty() ||
        || matcher.kccgst[KCCGST_SYMBOLS].is_empty()
    {
        log_err!(
            ctx,
            XKB_ERROR_CANNOT_RESOLVE_RMLVO,
            "No components returned from XKB rules \"{}\"\n",
            rules
        );
        return false;
    }

    out.keycodes = into_component(&mut matcher.kccgst[KCCGST_KEYCODES]);
    out.types = into_component(&mut matcher.kccgst[KCCGST_TYPES]);
    out.compatibility = into_component(&mut matcher.kccgst[KCCGST_COMPAT]);
    out.symbols = into_component(&mut matcher.kccgst[KCCGST_SYMBOLS]);
    out.geometry = into_component(&mut matcher.kccgst[KCCGST_GEOMETRY]);

    let mval = &matcher.rmlvo.model;
    if !mval.matched && !mval.sval.is_empty() {
        log_err!(
            matcher.ctx,
            XKB_ERROR_CANNOT_RESOLVE_RMLVO,
            "Unrecognized RMLVO model \"{}\" was ignored\n",
            lossy(&mval.sval)
        );
    }
    for mval in &matcher.rmlvo.layouts {
        if !mval.matched && !mval.sval.is_empty() {
            log_err!(
                matcher.ctx,
                XKB_ERROR_CANNOT_RESOLVE_RMLVO,
                "Unrecognized RMLVO layout \"{}\" was ignored\n",
                lossy(&mval.sval)
            );
        }
    }
    for mval in &matcher.rmlvo.variants {
        if !mval.matched && !mval.sval.is_empty() {
            log_err!(
                matcher.ctx,
                XKB_ERROR_CANNOT_RESOLVE_RMLVO,
                "Unrecognized RMLVO variant \"{}\" was ignored\n",
                lossy(&mval.sval)
            );
        }
    }
    for mval in &matcher.rmlvo.options {
        if !mval.matched && !mval.sval.is_empty() {
            log_err!(
                matcher.ctx,
                XKB_ERROR_CANNOT_RESOLVE_RMLVO,
                "Unrecognized RMLVO option \"{}\" was ignored\n",
                lossy(&mval.sval)
            );
        }
    }

    // Set the number of explicit layouts
    if let (Some(symbols), Some(explicit_layouts)) = (out.symbols.as_deref(), explicit_layouts) {
        *explicit_layouts = 1; // at least one group
        let b = symbols.as_bytes();
        let mut pos = 0;
        // Take the highest modifier
        while let Some(off) = b[pos..].iter().position(|&c| c == b':') {
            pos += off;
            if pos + 1 >= b.len() {
                break;
            }
            pos += 1;
            let mut group: LayoutIndex = 0;
            let count = parse_dec_to_uint32_t(&b[pos..], &mut group);
            // Update only when valid group index, but continue parsing
            // even on invalid ones, as we do not handle them here.
            if count > 0
                && (pos + count as usize >= b.len()
                    || is_merge_mode_prefix(b[pos + count as usize]))
                && group > 0
                && group <= XKB_MAX_GROUPS
            {
                *explicit_layouts = (*explicit_layouts).max(group);
                pos += count as usize;
            }
        }
    }

    true
}

/// `xkb_components_from_rmlvo_builder`.
pub fn xkb_components_from_rmlvo_builder(
    rmlvo: &RmlvoBuilder,
    out: &mut ComponentNames,
    explicit_layouts: Option<&mut LayoutIndex>,
) -> bool {
    let (mut matcher, rules) = matcher_new_from_rmlvo(rmlvo);

    xkb_resolve_rules(
        &rmlvo.ctx,
        rules.as_deref().unwrap_or(""),
        &mut matcher,
        out,
        explicit_layouts,
    )
}

/// `xkb_components_from_rules_names`.
pub fn xkb_components_from_rules_names(
    ctx: &Rc<Context>,
    rmlvo: &RuleNames,
    out: &mut ComponentNames,
    explicit_layouts: Option<&mut LayoutIndex>,
) -> bool {
    let mut matcher = matcher_new_from_names(ctx, rmlvo);

    xkb_resolve_rules(
        ctx,
        rmlvo.rules.as_deref().unwrap_or(""),
        &mut matcher,
        out,
        explicit_layouts,
    )
}
