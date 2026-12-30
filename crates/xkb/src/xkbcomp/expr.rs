// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/expr.c
//   src/xkbcomp/expr.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `IdentLookupFunc` + `void *priv` become an optional closure.
// PORT: ExprResolveLhs returns owned element/field strings.

//! Expression evaluation.

use crate::atom::{Atom, XKB_ATOM_NONE};
use crate::context::{Context, xkb_atom_text};
use crate::keymap::{MOD_REAL_MASK_ALL, ModSet, ModType, XKB_LEVEL_MAX_IMPL};
use crate::keymap_priv::XkbModNameToIndex;
use crate::messages_codes::*;
use crate::text::{BUTTON_NAMES, GROUP_MASK_NAMES, LookupEntry};
use crate::utils::{istreq, istrneq};
use crate::utils_numbers::parse_dec_to_uint32_t;
use crate::xkbcommon::xkbcommon::{LayoutIndex, LevelIndex, ModIndex, ModMask, XKB_MOD_INVALID};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::{stmt_type_str, stmt_type_to_operator_char};
use crate::xkbcomp::xkbcomp::atext;

/// `IdentLookupFunc`.
type IdentLookupFunc<'f> = &'f dyn Fn(&Context, Atom, &mut u32) -> bool;

/// `ExprResolveLhs`: (element, field, index).
#[allow(non_snake_case)]
pub fn ExprResolveLhs<'e>(
    ctx: &Context,
    expr: &'e ExprDef,
    elem_rtrn: &mut Option<String>,
    field_rtrn: &mut Option<String>,
    index_rtrn: &mut Option<&'e ExprDef>,
) -> bool {
    let text = |a: Atom| xkb_atom_text(ctx, a).map(|s| s.to_string());
    match expr {
        ExprDef::Ident(ident) => {
            *elem_rtrn = None;
            *field_rtrn = text(*ident);
            *index_rtrn = None;
            return field_rtrn.is_some();
        }
        ExprDef::FieldRef { element, field } => {
            *elem_rtrn = text(*element);
            *field_rtrn = text(*field);
            *index_rtrn = None;
            return elem_rtrn.is_some() && field_rtrn.is_some();
        }
        ExprDef::ArrayRef {
            element,
            field,
            entry,
        } => {
            *elem_rtrn = text(*element);
            *field_rtrn = text(*field);
            *index_rtrn = Some(entry);
            if *element != XKB_ATOM_NONE && elem_rtrn.is_none() {
                return false;
            }
            if field_rtrn.is_none() {
                return false;
            }
            return true;
        }
        _ => {}
    }
    log_wsgo!(
        ctx,
        XKB_ERROR_INVALID_XKB_SYNTAX,
        "Unexpected operator {} in ResolveLhs\n",
        expr.stmt_type()
    );
    false
}

#[allow(non_snake_case)]
fn SimpleLookup(
    ctx: &Context,
    priv_: Option<&[LookupEntry]>,
    field: Atom,
    val_rtrn: &mut u32,
) -> bool {
    let Some(entries) = priv_ else { return false };
    if field == XKB_ATOM_NONE {
        return false;
    }

    let s = xkb_atom_text(ctx, field);
    let s = s.as_deref().unwrap_or("");
    for entry in entries {
        if istreq(s, entry.name) {
            *val_rtrn = entry.value;
            return true;
        }
    }

    false
}

/// `struct named_integer_pattern`.
struct NamedIntegerPattern {
    prefix: &'static str,
    min: u32,
    max: u32,
    entries: Option<&'static [LookupEntry]>,
    is_mask: bool,
    error_id: u32,
}

#[allow(non_snake_case)]
fn NamedIntegerPatternLookup(
    ctx: &Context,
    pattern: &NamedIntegerPattern,
    field: Atom,
    val_rtrn: &mut u32,
) -> bool {
    if field == XKB_ATOM_NONE {
        return false;
    }

    let s = xkb_atom_text(ctx, field);
    let s = s.as_deref().unwrap_or("").as_bytes();
    let plen = pattern.prefix.len();

    let count = if istrneq(s, pattern.prefix.as_bytes(), plen) && s.len() >= plen {
        parse_dec_to_uint32_t(&s[plen..], val_rtrn)
    } else {
        0
    };

    if count > 0 && plen + count as usize == s.len() {
        if *val_rtrn < pattern.min || *val_rtrn > pattern.max {
            log_err!(
                ctx,
                pattern.error_id,
                "{} index {} is out of range ({}..{})\n",
                pattern.prefix,
                *val_rtrn,
                pattern.min,
                pattern.max
            );
            return false;
        }
        if pattern.is_mask {
            // Compute mask (bit 0 = min index)
            *val_rtrn = 1u32 << (*val_rtrn - pattern.min);
        }
        true
    } else {
        pattern.entries.is_some() && SimpleLookup(ctx, pattern.entries, field, val_rtrn)
    }
}

#[allow(non_snake_case)]
fn LookupModMask(
    ctx: &Context,
    mods: &ModSet,
    mod_type: ModType,
    field: Atom,
    val_rtrn: &mut ModMask,
) -> bool {
    let Some(s) = xkb_atom_text(ctx, field) else {
        return false;
    };

    if istreq(&s, "all") {
        *val_rtrn = MOD_REAL_MASK_ALL;
        return true;
    }

    if istreq(&s, "none") {
        *val_rtrn = 0;
        return true;
    }

    let ndx = XkbModNameToIndex(mods, field, mod_type);
    if ndx == XKB_MOD_INVALID {
        return false;
    }

    *val_rtrn = 1u32 << ndx;
    true
}

#[allow(non_snake_case)]
pub fn ExprResolveBoolean(ctx: &Context, expr: &ExprDef, set_rtrn: &mut bool) -> bool {
    let t = expr.stmt_type();
    match expr {
        ExprDef::Boolean(set) => {
            *set_rtrn = *set;
            return true;
        }

        ExprDef::String(_)
        | ExprDef::Integer(_)
        | ExprDef::Float
        | ExprDef::KeyName(_)
        | ExprDef::KeySym(_) => {
            log_err!(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                "Found {} where boolean was expected\n",
                stmt_type_str(t)
            );
            return false;
        }

        ExprDef::Ident(ident) => {
            let ident = xkb_atom_text(ctx, *ident);
            if let Some(ident) = &ident {
                if istreq(ident, "true") || istreq(ident, "yes") || istreq(ident, "on") {
                    *set_rtrn = true;
                    return true;
                } else if istreq(ident, "false") || istreq(ident, "no") || istreq(ident, "off") {
                    *set_rtrn = false;
                    return true;
                }
            }
            log_err!(
                ctx,
                XKB_ERROR_INVALID_IDENTIFIER,
                "Identifier \"{}\" of type boolean is unknown\n",
                ident.as_deref().unwrap_or("(null)")
            );
            return false;
        }

        ExprDef::FieldRef { element, field } => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_EXPRESSION_TYPE,
                "Default \"{}.{}\" of type boolean is unknown\n",
                atext(ctx, *element),
                atext(ctx, *field)
            );
            return false;
        }

        ExprDef::Unary { op, child } if *op == STMT_EXPR_INVERT || *op == STMT_EXPR_NOT => {
            let ok = ExprResolveBoolean(ctx, child, set_rtrn);
            if ok {
                *set_rtrn = !*set_rtrn;
            }
            return ok;
        }
        ExprDef::Binary { .. }
        | ExprDef::Unary { .. }
        | ExprDef::EmptyList
        | ExprDef::Action { .. }
        | ExprDef::ActionList(_)
        | ExprDef::KeysymList(_) => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_OPERATION,
                "{} of boolean values not permitted\n",
                stmt_type_str(t)
            );
        }

        _ => {
            log_wsgo!(
                ctx,
                XKB_ERROR_UNKNOWN_OPERATOR,
                "Unknown operator {} in ResolveBoolean\n",
                t
            );
        }
    }

    false
}

#[allow(non_snake_case)]
fn ExprResolveIntegerLookup(
    ctx: &Context,
    expr: &ExprDef,
    val_rtrn: &mut i64,
    lookup: Option<IdentLookupFunc<'_>>,
) -> bool {
    let t = expr.stmt_type();
    let mut l: i64 = 0;
    let mut r: i64 = 0;

    match expr {
        ExprDef::Integer(ival) => {
            *val_rtrn = *ival;
            return true;
        }

        ExprDef::String(_)
        | ExprDef::Float
        | ExprDef::Boolean(_)
        | ExprDef::KeyName(_)
        | ExprDef::KeySym(_) => {
            log_err!(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                "Found {} where an int was expected\n",
                stmt_type_str(t)
            );
            return false;
        }

        ExprDef::Ident(ident) => {
            let mut u: u32 = 0;
            let ok = match lookup {
                Some(lookup) => lookup(ctx, *ident, &mut u),
                None => false,
            };

            if !ok {
                log_err!(
                    ctx,
                    XKB_ERROR_INVALID_IDENTIFIER,
                    "Identifier \"{}\" of type int is unknown\n",
                    atext(ctx, *ident)
                );
            } else {
                *val_rtrn = u as i64;
            }

            return ok;
        }

        ExprDef::FieldRef { element, field } => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_EXPRESSION_TYPE,
                "Default \"{}.{}\" of type int is unknown\n",
                atext(ctx, *element),
                atext(ctx, *field)
            );
            return false;
        }

        ExprDef::Binary { op, left, right } if *op != STMT_EXPR_ASSIGN => {
            if !ExprResolveIntegerLookup(ctx, left, &mut l, lookup)
                || !ExprResolveIntegerLookup(ctx, right, &mut r, lookup)
            {
                return false;
            }

            match *op {
                STMT_EXPR_ADD => match l.checked_add(r) {
                    Some(v) => *val_rtrn = v,
                    None => {
                        log_err!(
                            ctx,
                            XKB_ERROR_INTEGER_OVERFLOW,
                            "Addition {} + {} has an invalid mathematical result: {}\n",
                            l,
                            r,
                            l.wrapping_add(r)
                        );
                        return false;
                    }
                },
                STMT_EXPR_SUBTRACT => match l.checked_sub(r) {
                    Some(v) => *val_rtrn = v,
                    None => {
                        log_err!(
                            ctx,
                            XKB_ERROR_INTEGER_OVERFLOW,
                            "Substraction {} - {} has an invalid mathematical result: {}\n",
                            l,
                            r,
                            l.wrapping_sub(r)
                        );
                        return false;
                    }
                },
                STMT_EXPR_MULTIPLY => match l.checked_mul(r) {
                    Some(v) => *val_rtrn = v,
                    None => {
                        log_err!(
                            ctx,
                            XKB_ERROR_INTEGER_OVERFLOW,
                            "Multiplication {} * {} has an invalid mathematical result: {}\n",
                            l,
                            r,
                            l.wrapping_mul(r)
                        );
                        return false;
                    }
                },
                STMT_EXPR_DIVIDE => {
                    if r == 0 {
                        log_err!(
                            ctx,
                            XKB_ERROR_INVALID_OPERATION,
                            "Cannot divide by zero: {} / {}\n",
                            l,
                            r
                        );
                        return false;
                    }
                    *val_rtrn = l.wrapping_div(r);
                }
                _ => {
                    log_err!(
                        ctx,
                        XKB_ERROR_INVALID_OPERATION,
                        "{} of integers not permitted\n",
                        stmt_type_str(t)
                    );
                    return false;
                }
            }

            return true;
        }

        ExprDef::Binary { .. } => {
            log_wsgo!(
                ctx,
                XKB_ERROR_INVALID_OPERATION,
                "Assignment operator not implemented yet\n"
            );
        }

        ExprDef::Unary { op, child } => match *op {
            STMT_EXPR_NOT => {
                log_err!(
                    ctx,
                    XKB_ERROR_INVALID_OPERATION,
                    "The ! operator cannot be applied to an integer\n"
                );
                return false;
            }
            STMT_EXPR_INVERT | STMT_EXPR_NEGATE => {
                if !ExprResolveIntegerLookup(ctx, child, &mut l, lookup) {
                    return false;
                }

                *val_rtrn = if *op == STMT_EXPR_NEGATE {
                    l.wrapping_neg()
                } else {
                    !l
                };
                return true;
            }
            _ => {
                // STMT_EXPR_UNARY_PLUS
                return ExprResolveIntegerLookup(ctx, child, val_rtrn, lookup);
            }
        },

        _ => {
            log_wsgo!(
                ctx,
                XKB_ERROR_UNKNOWN_OPERATOR,
                "Unknown operator {} in ResolveInteger\n",
                t
            );
        }
    }

    false
}

#[allow(non_snake_case)]
pub fn ExprResolveInteger(ctx: &Context, expr: &ExprDef, val_rtrn: &mut i64) -> bool {
    ExprResolveIntegerLookup(ctx, expr, val_rtrn, None)
}

#[allow(non_snake_case)]
pub fn ExprResolveGroup(
    ctx: &Context,
    max_groups: LayoutIndex,
    expr: &ExprDef,
    group_rtrn: &mut LayoutIndex,
) -> bool {
    let group_name_pattern = NamedIntegerPattern {
        // Prefix is title-cased, because it is also used in error messages
        prefix: "Group",
        min: 1,
        max: max_groups,
        is_mask: false,
        entries: None,
        error_id: XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
    };
    let mut result: i64 = 0;
    let lookup =
        |c: &Context, a: Atom, v: &mut u32| NamedIntegerPatternLookup(c, &group_name_pattern, a, v);
    if !ExprResolveIntegerLookup(ctx, expr, &mut result, Some(&lookup)) {
        return false;
    }

    if result < 1 || result > max_groups as i64 {
        log_err!(
            ctx,
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            "Group index {} is out of range (1..{})\n",
            result,
            max_groups
        );
        return false;
    }

    *group_rtrn = result as LayoutIndex;
    true
}

#[allow(non_snake_case)]
pub fn ExprResolveLevel(ctx: &Context, expr: &ExprDef, level_rtrn: &mut LevelIndex) -> bool {
    let level_name_pattern = NamedIntegerPattern {
        // Prefix is title-cased, because it is also used in error messages
        prefix: "Level",
        min: 1,
        max: XKB_LEVEL_MAX_IMPL,
        is_mask: false,
        entries: None,
        error_id: XKB_ERROR_UNSUPPORTED_SHIFT_LEVEL,
    };
    let mut result: i64 = 0;
    let lookup =
        |c: &Context, a: Atom, v: &mut u32| NamedIntegerPatternLookup(c, &level_name_pattern, a, v);
    if !ExprResolveIntegerLookup(ctx, expr, &mut result, Some(&lookup)) {
        return false;
    }

    if result < 1 || result > XKB_LEVEL_MAX_IMPL as i64 {
        log_err!(
            ctx,
            XKB_ERROR_UNSUPPORTED_SHIFT_LEVEL,
            "Shift level {} is out of range (1..{})\n",
            result,
            XKB_LEVEL_MAX_IMPL
        );
        return false;
    }

    // Level is zero-indexed from now on.
    *level_rtrn = (result - 1) as LevelIndex;
    true
}

#[allow(non_snake_case)]
pub fn ExprResolveButton(ctx: &Context, expr: &ExprDef, btn_rtrn: &mut i64) -> bool {
    let lookup = |c: &Context, a: Atom, v: &mut u32| SimpleLookup(c, Some(BUTTON_NAMES), a, v);
    ExprResolveIntegerLookup(ctx, expr, btn_rtrn, Some(&lookup))
}

#[allow(non_snake_case)]
pub fn ExprResolveString(ctx: &Context, expr: &ExprDef, val_rtrn: &mut Atom) -> bool {
    let t = expr.stmt_type();
    match expr {
        ExprDef::String(s) => {
            *val_rtrn = *s;
            return true;
        }

        ExprDef::Integer(_)
        | ExprDef::Float
        | ExprDef::Boolean(_)
        | ExprDef::KeyName(_)
        | ExprDef::KeySym(_) => {
            log_err!(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                "Found {}, expected a string\n",
                stmt_type_str(t)
            );
            return false;
        }

        ExprDef::Ident(ident) => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_IDENTIFIER,
                "Identifier \"{}\" of type string not found\n",
                atext(ctx, *ident)
            );
            return false;
        }

        ExprDef::FieldRef { element, field } => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_EXPRESSION_TYPE,
                "Default \"{}.{}\" of type string not found\n",
                atext(ctx, *element),
                atext(ctx, *field)
            );
            return false;
        }

        ExprDef::Binary { .. }
        | ExprDef::Unary { .. }
        | ExprDef::EmptyList
        | ExprDef::Action { .. }
        | ExprDef::ActionList(_)
        | ExprDef::KeysymList(_) => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_XKB_SYNTAX,
                "{} of strings not permitted\n",
                stmt_type_str(t)
            );
            return false;
        }

        _ => {
            log_wsgo!(
                ctx,
                XKB_ERROR_UNKNOWN_OPERATOR,
                "Unknown operator {} in ResolveString\n",
                t
            );
        }
    }
    false
}

#[allow(non_snake_case)]
pub fn ExprResolveEnum(
    ctx: &Context,
    expr: &ExprDef,
    val_rtrn: &mut u32,
    values: &[LookupEntry],
) -> bool {
    let ExprDef::Ident(ident) = expr else {
        log_err!(
            ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "Found a {} where an enumerated value was expected\n",
            stmt_type_str(expr.stmt_type())
        );
        return false;
    };

    if !SimpleLookup(ctx, Some(values), *ident, val_rtrn) {
        log_err!(
            ctx,
            XKB_ERROR_INVALID_IDENTIFIER,
            "Illegal identifier {}; expected one of:\n",
            atext(ctx, *ident)
        );
        for v in values {
            log_err!(ctx, XKB_ERROR_INVALID_IDENTIFIER, "\t{}\n", v.name);
        }
        return false;
    }

    true
}

fn mask_out_of_range(ctx: &Context, v: i64) {
    log_err!(
        ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "Mask {}{:#x} is out of range (0..{:#x})\n",
        if v < 0 { "-" } else { "" },
        v.unsigned_abs(),
        u32::MAX
    );
}

#[allow(non_snake_case)]
fn ExprResolveMaskLookup(
    ctx: &Context,
    expr: &ExprDef,
    val_rtrn: &mut u32,
    lookup: IdentLookupFunc<'_>,
) -> bool {
    let t = expr.stmt_type();
    let mut l: u32 = 0;
    let mut r: u32 = 0;
    let mut v: i64 = 0;

    match expr {
        ExprDef::Integer(ival) => {
            if *ival < 0 || *ival > u32::MAX as i64 {
                mask_out_of_range(ctx, *ival);
                return false;
            }
            *val_rtrn = *ival as u32;
            return true;
        }

        ExprDef::String(_)
        | ExprDef::Float
        | ExprDef::Boolean(_)
        | ExprDef::KeyName(_)
        | ExprDef::KeySym(_) => {
            log_err!(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                "Found {} where a mask was expected\n",
                stmt_type_str(t)
            );
            return false;
        }

        ExprDef::Ident(ident) => {
            let ok = lookup(ctx, *ident, val_rtrn);
            if !ok {
                log_err!(
                    ctx,
                    XKB_ERROR_INVALID_IDENTIFIER,
                    "Identifier \"{}\" of type int is unknown\n",
                    atext(ctx, *ident)
                );
            }
            return ok;
        }

        ExprDef::FieldRef { element, field } => {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_EXPRESSION_TYPE,
                "Default \"{}.{}\" of type int is unknown\n",
                atext(ctx, *element),
                atext(ctx, *field)
            );
            return false;
        }

        ExprDef::ArrayRef { .. } | ExprDef::Action { .. } => {
            let bogus = if matches!(expr, ExprDef::ArrayRef { .. }) {
                "array reference"
            } else {
                "function use"
            };
            log_err!(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                "Unexpected {} in mask expression; Expression Ignored\n",
                bogus
            );
            return false;
        }

        ExprDef::Binary { op, left, right } if *op != STMT_EXPR_ASSIGN => {
            if !ExprResolveMaskLookup(ctx, left, &mut l, lookup)
                || !ExprResolveMaskLookup(ctx, right, &mut r, lookup)
            {
                return false;
            }

            match *op {
                STMT_EXPR_ADD => *val_rtrn = l | r,
                STMT_EXPR_SUBTRACT => *val_rtrn = l & !r,
                _ => {
                    log_err!(
                        ctx,
                        XKB_ERROR_INVALID_OPERATION,
                        "Cannot {} masks; Illegal operation ignored\n",
                        if *op == STMT_EXPR_DIVIDE {
                            "divide"
                        } else {
                            "multiply"
                        }
                    );
                    return false;
                }
            }

            return true;
        }

        ExprDef::Binary { .. } => {
            log_wsgo!(
                ctx,
                XKB_ERROR_INVALID_OPERATION,
                "Assignment operator not implemented yet\n"
            );
        }

        ExprDef::Unary { op, child } if *op == STMT_EXPR_INVERT => {
            let lk = |c: &Context, a: Atom, out: &mut u32| lookup(c, a, out);
            if !ExprResolveIntegerLookup(ctx, child, &mut v, Some(&lk)) {
                return false;
            }
            if v < 0 || v > u32::MAX as i64 {
                mask_out_of_range(ctx, v);
                return false;
            }
            *val_rtrn = !(v as u32);
            return true;
        }

        ExprDef::Unary { op, child } => {
            let lk = |c: &Context, a: Atom, out: &mut u32| lookup(c, a, out);
            if !ExprResolveIntegerLookup(ctx, child, &mut v, Some(&lk)) {
                return false;
            }
            log_err!(
                ctx,
                XKB_ERROR_INVALID_OPERATION,
                "The '{}' unary operator cannot be used with a mask\n",
                stmt_type_to_operator_char(*op)
            );
            return false;
        }

        _ => {
            log_wsgo!(
                ctx,
                XKB_ERROR_UNKNOWN_OPERATOR,
                "Unknown operator type {} in ResolveMask\n",
                t
            );
        }
    }

    false
}

#[allow(non_snake_case)]
pub fn ExprResolveMask(
    ctx: &Context,
    expr: &ExprDef,
    mask_rtrn: &mut u32,
    values: &[LookupEntry],
) -> bool {
    let lookup = |c: &Context, a: Atom, v: &mut u32| SimpleLookup(c, Some(values), a, v);
    ExprResolveMaskLookup(ctx, expr, mask_rtrn, &lookup)
}

#[allow(non_snake_case)]
pub fn ExprResolveModMask(
    ctx: &Context,
    expr: &ExprDef,
    mod_type: ModType,
    mods: &ModSet,
    mask_rtrn: &mut ModMask,
) -> bool {
    let lookup = |c: &Context, a: Atom, v: &mut u32| LookupModMask(c, mods, mod_type, a, v);
    ExprResolveMaskLookup(ctx, expr, mask_rtrn, &lookup)
}

#[allow(non_snake_case)]
pub fn ExprResolveMod(
    ctx: &Context,
    def: &ExprDef,
    mod_type: ModType,
    mods: &ModSet,
    ndx_rtrn: &mut ModIndex,
) -> bool {
    let ExprDef::Ident(name) = def else {
        log_err!(
            ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "Cannot resolve virtual modifier: found {} where a virtual modifier name was expected\n",
            stmt_type_str(def.stmt_type())
        );
        return false;
    };

    let ndx = XkbModNameToIndex(mods, *name, mod_type);
    if ndx == XKB_MOD_INVALID {
        log_err!(
            ctx,
            XKB_ERROR_UNDECLARED_VIRTUAL_MODIFIER,
            "Cannot resolve virtual modifier: \"{}\" was not previously declared\n",
            atext(ctx, *name)
        );
        return false;
    }

    *ndx_rtrn = ndx;
    true
}

#[allow(non_snake_case)]
pub fn ExprResolveGroupMask(
    ctx: &Context,
    max_groups: LayoutIndex,
    expr: &ExprDef,
    group_rtrn: &mut LayoutIndex,
) -> bool {
    let group_name_pattern = NamedIntegerPattern {
        // Prefix is title-cased, because it is also used in error messages
        prefix: "Group",
        min: 1,
        max: max_groups,
        is_mask: true,
        entries: Some(GROUP_MASK_NAMES),
        error_id: XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
    };
    let lookup =
        |c: &Context, a: Atom, v: &mut u32| NamedIntegerPatternLookup(c, &group_name_pattern, a, v);
    ExprResolveMaskLookup(ctx, expr, group_rtrn, &lookup)
}
