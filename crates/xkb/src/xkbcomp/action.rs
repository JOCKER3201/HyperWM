// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/action.h
//   src/xkbcomp/action.c
// See LICENSES/libxkbcommon-MIT.txt.

//! Compilation of key actions.

use crate::context::Context;
use crate::context::xkb_atom_text;
use crate::keymap::*;
use crate::keymap_priv::action_equal;
use crate::messages_codes::*;
use crate::text::{
    ACTION_TYPE_NAMES, ActionTypeText, CTRL_MASK_NAMES, LookupEntry, LookupString, LookupValue,
};
use crate::utils::istreq;
use crate::xkbcommon::xkbcommon::{KeymapFormat, LayoutIndex, ModMask, XKB_KEYMAP_FORMAT_TEXT_V2};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::stmt_type_str;
use crate::xkbcomp::expr::*;

/// `ActionsInfo`: the default action of each type.
#[derive(Clone, Copy, Debug)]
pub struct ActionsInfo {
    pub actions: [Action; _ACTION_TYPE_NUM_ENTRIES as usize],
}

#[allow(non_snake_case)]
#[inline]
pub fn isModsUnLockOnPressSupported(format: KeymapFormat) -> bool {
    // Lax bound
    format >= XKB_KEYMAP_FORMAT_TEXT_V2
}

#[allow(non_snake_case)]
#[inline]
pub fn isGroupLockOnReleaseSupported(format: KeymapFormat) -> bool {
    // Lax bound
    format >= XKB_KEYMAP_FORMAT_TEXT_V2
}

#[allow(non_snake_case)]
#[inline]
pub fn isModsLatchOnPressSupported(format: KeymapFormat) -> bool {
    // Lax bound
    format >= XKB_KEYMAP_FORMAT_TEXT_V2
}

const CONST_TRUE: ExprDef = ExprDef::Boolean(true);
const CONST_FALSE: ExprDef = ExprDef::Boolean(false);

/// `enum action_field`.
type ActionField = u32;
const ACTION_FIELD_CLEAR_LOCKS: ActionField = 0;
const ACTION_FIELD_LATCH_TO_LOCK: ActionField = 1;
const ACTION_FIELD_GEN_KEY_EVENT: ActionField = 2;
const ACTION_FIELD_REPORT: ActionField = 3;
const ACTION_FIELD_DEFAULT: ActionField = 4;
const ACTION_FIELD_AFFECT: ActionField = 5;
const ACTION_FIELD_INCREMENT: ActionField = 6;
const ACTION_FIELD_MODIFIERS: ActionField = 7;
const ACTION_FIELD_GROUP: ActionField = 8;
const ACTION_FIELD_X: ActionField = 9;
const ACTION_FIELD_Y: ActionField = 10;
const ACTION_FIELD_ACCEL: ActionField = 11;
const ACTION_FIELD_BUTTON: ActionField = 12;
const ACTION_FIELD_VALUE: ActionField = 13;
const ACTION_FIELD_CONTROLS: ActionField = 14;
const ACTION_FIELD_TYPE: ActionField = 15;
const ACTION_FIELD_COUNT: ActionField = 16;
const ACTION_FIELD_SCREEN: ActionField = 17;
const ACTION_FIELD_SAME: ActionField = 18;
const ACTION_FIELD_DATA: ActionField = 19;
const ACTION_FIELD_DEVICE: ActionField = 20;
const ACTION_FIELD_KEYCODE: ActionField = 21;
const ACTION_FIELD_MODS_TO_CLEAR: ActionField = 22;
const ACTION_FIELD_LOCK_ON_RELEASE: ActionField = 23;
const ACTION_FIELD_UNLOCK_ON_PRESS: ActionField = 24;
const ACTION_FIELD_LATCH_ON_PRESS: ActionField = 25;

// Fields kept for the lookup table only.
const _: [ActionField; 6] = [
    ACTION_FIELD_GEN_KEY_EVENT,
    ACTION_FIELD_REPORT,
    ACTION_FIELD_DEFAULT,
    ACTION_FIELD_INCREMENT,
    ACTION_FIELD_DEVICE,
    ACTION_FIELD_KEYCODE,
];

/// `InitActionsInfo`.
#[allow(non_snake_case)]
pub fn InitActionsInfo() -> ActionsInfo {
    let mut info = ActionsInfo {
        actions: [Action::default(); _ACTION_TYPE_NUM_ENTRIES as usize],
    };
    for (type_, a) in info.actions.iter_mut().enumerate() {
        a.type_ = type_ as ActionType;
    }

    // Apply some "factory defaults".

    // Increment default button.
    info.actions[ACTION_TYPE_PTR_DEFAULT as usize].flags = 0;
    info.actions[ACTION_TYPE_PTR_DEFAULT as usize].dflt.value = 1;
    info.actions[ACTION_TYPE_PTR_MOVE as usize].flags = ACTION_ACCEL;
    info.actions[ACTION_TYPE_SWITCH_VT as usize].flags = ACTION_SAME_SCREEN;
    info
}

const fn e(name: &'static str, value: u32) -> LookupEntry {
    LookupEntry { name, value }
}

static FIELD_STRINGS: &[LookupEntry] = &[
    e("clearLocks", ACTION_FIELD_CLEAR_LOCKS),
    e("latchToLock", ACTION_FIELD_LATCH_TO_LOCK),
    e("genKeyEvent", ACTION_FIELD_GEN_KEY_EVENT),
    e("generateKeyEvent", ACTION_FIELD_GEN_KEY_EVENT),
    e("report", ACTION_FIELD_REPORT),
    e("default", ACTION_FIELD_DEFAULT),
    e("affect", ACTION_FIELD_AFFECT),
    e("increment", ACTION_FIELD_INCREMENT),
    e("modifiers", ACTION_FIELD_MODIFIERS),
    e("mods", ACTION_FIELD_MODIFIERS),
    e("group", ACTION_FIELD_GROUP),
    e("x", ACTION_FIELD_X),
    e("y", ACTION_FIELD_Y),
    e("accel", ACTION_FIELD_ACCEL),
    e("accelerate", ACTION_FIELD_ACCEL),
    e("repeat", ACTION_FIELD_ACCEL),
    e("button", ACTION_FIELD_BUTTON),
    e("value", ACTION_FIELD_VALUE),
    e("controls", ACTION_FIELD_CONTROLS),
    e("ctrls", ACTION_FIELD_CONTROLS),
    e("type", ACTION_FIELD_TYPE),
    e("count", ACTION_FIELD_COUNT),
    e("screen", ACTION_FIELD_SCREEN),
    e("same", ACTION_FIELD_SAME),
    e("sameServer", ACTION_FIELD_SAME),
    e("data", ACTION_FIELD_DATA),
    e("device", ACTION_FIELD_DEVICE),
    e("dev", ACTION_FIELD_DEVICE),
    e("key", ACTION_FIELD_KEYCODE),
    e("keycode", ACTION_FIELD_KEYCODE),
    e("kc", ACTION_FIELD_KEYCODE),
    e("clearmods", ACTION_FIELD_MODS_TO_CLEAR),
    e("clearmodifiers", ACTION_FIELD_MODS_TO_CLEAR),
    e("lockOnRelease", ACTION_FIELD_LOCK_ON_RELEASE),
    e("unlockOnPress", ACTION_FIELD_UNLOCK_ON_PRESS),
    e("latchOnPress", ACTION_FIELD_LATCH_ON_PRESS),
];

#[allow(non_snake_case)]
fn stringToActionType(s: Option<&str>) -> Option<ActionType> {
    LookupString(ACTION_TYPE_NAMES, s)
}

#[allow(non_snake_case)]
fn stringToField(s: Option<&str>) -> Option<ActionField> {
    LookupString(FIELD_STRINGS, s)
}

#[allow(non_snake_case)]
fn fieldText(field: ActionField) -> &'static str {
    LookupValue(FIELD_STRINGS, field).unwrap_or("(null)")
}

#[allow(non_snake_case)]
fn ReportMismatch(
    ctx: &Context,
    code: u32,
    action: ActionType,
    field: ActionField,
    type_: &str,
) -> bool {
    log_err!(
        ctx,
        code,
        "Value of {} field must be of type {}; Action {} definition ignored\n",
        fieldText(field),
        type_,
        ActionTypeText(action)
    );
    false
}

#[allow(non_snake_case)]
fn ReportFormatVersionMismatch(
    ctx: &Context,
    action: ActionType,
    field: ActionField,
    format: KeymapFormat,
    versions: &str,
) -> bool {
    log_err!(
        ctx,
        XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT,
        "Field {} for an action of type {} requires keymap text format {},  but got: {}; Action definition ignored\n",
        fieldText(field),
        ActionTypeText(action),
        versions,
        format
    );
    false
}

#[allow(non_snake_case)]
fn ReportIllegal(ctx: &Context, action: ActionType, field: ActionField) -> bool {
    log_err!(
        ctx,
        XKB_ERROR_INVALID_ACTION_FIELD,
        "Field {} is not defined for an action of type {}; Action definition ignored\n",
        fieldText(field),
        ActionTypeText(action)
    );
    false
}

#[allow(non_snake_case)]
fn ReportActionNotArray(ctx: &Context, action: ActionType, field: ActionField) -> bool {
    log_err!(
        ctx,
        XKB_ERROR_WRONG_FIELD_TYPE,
        "The {} field in the {} action is not an array; Action definition ignored\n",
        fieldText(field),
        ActionTypeText(action)
    );
    false
}

type ActionHandler = fn(
    &Context,
    KeymapFormat,
    &ModSet,
    &mut Action,
    ActionField,
    Option<&ExprDef>,
    &ExprDef,
) -> bool;

#[allow(non_snake_case)]
fn HandleNoAction(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    _array_ndx: Option<&ExprDef>,
    _value: &ExprDef,
) -> bool {
    log_err!(
        ctx,
        XKB_ERROR_INVALID_ACTION_FIELD,
        "The \"{}\" action takes no argument, but got \"{}\" field; Action definition ignored\n",
        ActionTypeText(action.type_),
        fieldText(field)
    );
    false
}

#[allow(non_snake_case)]
fn CheckBooleanFlag(
    ctx: &Context,
    action: ActionType,
    field: ActionField,
    flag: ActionFlags,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    flags_inout: &mut ActionFlags,
) -> bool {
    let mut set = false;

    if array_ndx.is_some() {
        return ReportActionNotArray(ctx, action, field);
    }

    if !ExprResolveBoolean(ctx, value, &mut set) {
        return ReportMismatch(ctx, XKB_ERROR_WRONG_FIELD_TYPE, action, field, "boolean");
    }

    if set {
        *flags_inout |= flag;
    } else {
        *flags_inout &= !flag;
    }

    true
}

#[allow(non_snake_case)]
fn CheckModifierField(
    ctx: &Context,
    mods: &ModSet,
    action: ActionType,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    flags_inout: &mut ActionFlags,
    mods_rtrn: &mut ModMask,
) -> bool {
    if array_ndx.is_some() {
        return ReportActionNotArray(ctx, action, ACTION_FIELD_MODIFIERS);
    }

    if let ExprDef::Ident(ident) = value
        && let Some(val_str) = xkb_atom_text(ctx, *ident)
        && (istreq(&val_str, "usemodmapmods") || istreq(&val_str, "modmapmods"))
    {
        *mods_rtrn = 0;
        *flags_inout |= ACTION_MODS_LOOKUP_MODMAP;
        return true;
    }

    if !ExprResolveModMask(ctx, value, MOD_BOTH, mods, mods_rtrn) {
        return ReportMismatch(
            ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            action,
            ACTION_FIELD_MODIFIERS,
            "modifier mask",
        );
    }

    *flags_inout &= !ACTION_MODS_LOOKUP_MODMAP;
    true
}

static LOCK_WHICH: &[LookupEntry] = &[
    e("both", 0),
    e("lock", ACTION_LOCK_NO_UNLOCK),
    e("neither", ACTION_LOCK_NO_LOCK | ACTION_LOCK_NO_UNLOCK),
    e("unlock", ACTION_LOCK_NO_LOCK),
];

#[allow(non_snake_case)]
fn CheckAffectField(
    ctx: &Context,
    action: ActionType,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    flags_inout: &mut ActionFlags,
) -> bool {
    if array_ndx.is_some() {
        return ReportActionNotArray(ctx, action, ACTION_FIELD_AFFECT);
    }

    let mut flags: u32 = 0;
    if !ExprResolveEnum(ctx, value, &mut flags, LOCK_WHICH) {
        return ReportMismatch(
            ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            action,
            ACTION_FIELD_AFFECT,
            "lock, unlock, both, neither",
        );
    }

    *flags_inout &= !(ACTION_LOCK_NO_LOCK | ACTION_LOCK_NO_UNLOCK);
    *flags_inout |= flags;
    true
}

#[allow(non_snake_case)]
fn HandleSetLatchLockMods(
    ctx: &Context,
    format: KeymapFormat,
    mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let type_ = action.type_;

    if field == ACTION_FIELD_MODIFIERS {
        return CheckModifierField(
            ctx,
            mods,
            type_,
            array_ndx,
            value,
            &mut action.flags,
            &mut action.mods.mods.mods,
        );
    }
    if field == ACTION_FIELD_UNLOCK_ON_PRESS {
        if isModsUnLockOnPressSupported(format) {
            return CheckBooleanFlag(
                ctx,
                type_,
                field,
                ACTION_UNLOCK_ON_PRESS,
                array_ndx,
                value,
                &mut action.flags,
            );
        } else {
            return ReportFormatVersionMismatch(ctx, type_, field, format, ">= 2");
        }
    }
    if (type_ == ACTION_TYPE_MOD_SET || type_ == ACTION_TYPE_MOD_LATCH)
        && field == ACTION_FIELD_CLEAR_LOCKS
    {
        return CheckBooleanFlag(
            ctx,
            type_,
            field,
            ACTION_LOCK_CLEAR,
            array_ndx,
            value,
            &mut action.flags,
        );
    }
    if type_ == ACTION_TYPE_MOD_LATCH {
        if field == ACTION_FIELD_LATCH_TO_LOCK {
            return CheckBooleanFlag(
                ctx,
                type_,
                field,
                ACTION_LATCH_TO_LOCK,
                array_ndx,
                value,
                &mut action.flags,
            );
        }
        if field == ACTION_FIELD_LATCH_ON_PRESS {
            if isModsLatchOnPressSupported(format) {
                return CheckBooleanFlag(
                    ctx,
                    type_,
                    field,
                    ACTION_LATCH_ON_PRESS,
                    array_ndx,
                    value,
                    &mut action.flags,
                );
            } else {
                return ReportFormatVersionMismatch(ctx, type_, field, format, ">= 2");
            }
        }
    }
    if type_ == ACTION_TYPE_MOD_LOCK && field == ACTION_FIELD_AFFECT {
        return CheckAffectField(ctx, type_, array_ndx, value, &mut action.flags);
    }

    ReportIllegal(ctx, type_, field)
}

#[allow(non_snake_case)]
fn CheckGroupField(
    ctx: &Context,
    action: ActionType,
    max_groups: LayoutIndex,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    flags_inout: &mut ActionFlags,
    group_rtrn: &mut i32,
) -> bool {
    let mut idx: LayoutIndex = 0;
    let mut flags = *flags_inout;

    if array_ndx.is_some() {
        return ReportActionNotArray(ctx, action, ACTION_FIELD_GROUP);
    }

    let t = value.stmt_type();
    let relative = t == STMT_EXPR_NEGATE || t == STMT_EXPR_UNARY_PLUS;
    let spec = match value {
        ExprDef::Unary { child, .. } if relative => {
            flags &= !ACTION_ABSOLUTE_SWITCH;
            &**child
        }
        _ => {
            flags |= ACTION_ABSOLUTE_SWITCH;
            value
        }
    };

    if !ExprResolveGroup(ctx, max_groups, spec, &mut idx) {
        return ReportMismatch(
            ctx,
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            action,
            ACTION_FIELD_GROUP,
            "integer",
        );
    }

    // `+n`, `-n` are relative, `n` is absolute.
    if relative {
        *group_rtrn = idx as i32;
        if t == STMT_EXPR_NEGATE {
            *group_rtrn = -*group_rtrn;
        }
    } else {
        *group_rtrn = idx as i32 - 1;
    }
    *flags_inout = flags;
    true
}

#[allow(non_snake_case)]
fn HandleSetLatchLockGroup(
    ctx: &Context,
    format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let type_ = action.type_;

    if field == ACTION_FIELD_GROUP {
        let max_groups = format_max_groups(format);
        return CheckGroupField(
            ctx,
            type_,
            max_groups,
            array_ndx,
            value,
            &mut action.flags,
            &mut action.group.group,
        );
    }
    if (type_ == ACTION_TYPE_GROUP_SET || type_ == ACTION_TYPE_GROUP_LATCH)
        && field == ACTION_FIELD_CLEAR_LOCKS
    {
        return CheckBooleanFlag(
            ctx,
            type_,
            field,
            ACTION_LOCK_CLEAR,
            array_ndx,
            value,
            &mut action.flags,
        );
    }
    if type_ == ACTION_TYPE_GROUP_LATCH && field == ACTION_FIELD_LATCH_TO_LOCK {
        return CheckBooleanFlag(
            ctx,
            type_,
            field,
            ACTION_LATCH_TO_LOCK,
            array_ndx,
            value,
            &mut action.flags,
        );
    }
    if type_ == ACTION_TYPE_GROUP_LOCK && field == ACTION_FIELD_LOCK_ON_RELEASE {
        // TODO: support this for `ACTION_TYPE_MOD_LOCK` too?
        if isGroupLockOnReleaseSupported(format) {
            return CheckBooleanFlag(
                ctx,
                type_,
                field,
                ACTION_LOCK_ON_RELEASE,
                array_ndx,
                value,
                &mut action.flags,
            );
        } else {
            return ReportFormatVersionMismatch(ctx, type_, field, format, ">= v2");
        }
    }

    ReportIllegal(ctx, type_, field)
}

#[allow(non_snake_case)]
fn HandleMovePtr(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if field == ACTION_FIELD_X || field == ACTION_FIELD_Y {
        let mut val: i64 = 0;
        let t = value.stmt_type();
        let absolute = t != STMT_EXPR_NEGATE && t != STMT_EXPR_UNARY_PLUS;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        if !ExprResolveInteger(ctx, value, &mut val) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "integer",
            );
        }

        if val < i16::MIN as i64 || val > i16::MAX as i64 {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "The {} field in the {} action must be in range {}..{}, but got {}. Action definition ignored\n",
                fieldText(field),
                ActionTypeText(action.type_),
                i16::MIN,
                i16::MAX,
                val
            );
            return false;
        }

        if field == ACTION_FIELD_X {
            if absolute {
                action.flags |= ACTION_ABSOLUTE_X;
            }
            action.ptr.x = val as i16;
        } else {
            if absolute {
                action.flags |= ACTION_ABSOLUTE_Y;
            }
            action.ptr.y = val as i16;
        }

        return true;
    } else if field == ACTION_FIELD_ACCEL {
        return CheckBooleanFlag(
            ctx,
            action.type_,
            field,
            ACTION_ACCEL,
            array_ndx,
            value,
            &mut action.flags,
        );
    }

    ReportIllegal(ctx, action.type_, field)
}

#[allow(non_snake_case)]
fn HandlePtrBtn(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if field == ACTION_FIELD_BUTTON {
        let mut btn: i64 = 0;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        if !ExprResolveButton(ctx, value, &mut btn) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "integer (range 1..5)",
            );
        }

        if !(0..=5).contains(&btn) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Button must specify default or be in the range 1..5; Illegal button value {} ignored\n",
                btn
            );
            return false;
        }

        action.btn.button = btn as u8;
        return true;
    } else if action.type_ == ACTION_TYPE_PTR_LOCK && field == ACTION_FIELD_AFFECT {
        return CheckAffectField(ctx, action.type_, array_ndx, value, &mut action.flags);
    } else if field == ACTION_FIELD_COUNT {
        let mut val: i64 = 0;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        if !ExprResolveInteger(ctx, value, &mut val) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "integer",
            );
        }

        if !(0..=255).contains(&val) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "The count field must have a value in the range 0..255; Illegal count {} ignored\n",
                val
            );
            return false;
        }

        action.btn.count = val as u8;
        return true;
    }

    ReportIllegal(ctx, action.type_, field)
}

static PTR_DFLTS: &[LookupEntry] = &[e("dfltbtn", 1), e("defaultbutton", 1), e("button", 1)];

#[allow(non_snake_case)]
fn HandleSetPtrDflt(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if field == ACTION_FIELD_AFFECT {
        let mut val: u32 = 0;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        if !ExprResolveEnum(ctx, value, &mut val, PTR_DFLTS) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "pointer component",
            );
        }
        return true;
    } else if field == ACTION_FIELD_BUTTON || field == ACTION_FIELD_VALUE {
        let mut btn: i64 = 0;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        let t = value.stmt_type();
        let button = match value {
            ExprDef::Unary { child, .. } if t == STMT_EXPR_NEGATE || t == STMT_EXPR_UNARY_PLUS => {
                action.flags &= !ACTION_ABSOLUTE_SWITCH;
                &**child
            }
            _ => {
                action.flags |= ACTION_ABSOLUTE_SWITCH;
                value
            }
        };

        if !ExprResolveButton(ctx, button, &mut btn) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "integer (range 1..5)",
            );
        }

        if !(0..=5).contains(&btn) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "New default button value must be in the range 1..5; Illegal default button value {} ignored\n",
                btn
            );
            return false;
        }
        if btn == 0 {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Cannot set default pointer button to \"default\"; Illegal default button setting ignored\n"
            );
            return false;
        }

        action.dflt.value = (if t == STMT_EXPR_NEGATE { -btn } else { btn }) as i8;
        return true;
    }

    ReportIllegal(ctx, action.type_, field)
}

#[allow(non_snake_case)]
fn HandleSwitchScreen(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if field == ACTION_FIELD_SCREEN {
        let mut val: i64 = 0;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        let t = value.stmt_type();
        let scrn = match value {
            ExprDef::Unary { child, .. } if t == STMT_EXPR_NEGATE || t == STMT_EXPR_UNARY_PLUS => {
                action.flags &= !ACTION_ABSOLUTE_SWITCH;
                &**child
            }
            _ => {
                action.flags |= ACTION_ABSOLUTE_SWITCH;
                value
            }
        };

        if !ExprResolveInteger(ctx, scrn, &mut val) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "integer (-128..127)",
            );
        }

        let val = if t == STMT_EXPR_NEGATE {
            val.wrapping_neg()
        } else {
            val
        };
        if val < i8::MIN as i64 || val > i8::MAX as i64 {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Screen index must be in the range {}..{}; Illegal screen value {} ignored\n",
                i8::MIN,
                i8::MAX,
                val
            );
            return false;
        }

        action.screen.screen = val as i8;
        return true;
    } else if field == ACTION_FIELD_SAME {
        return CheckBooleanFlag(
            ctx,
            action.type_,
            field,
            ACTION_SAME_SCREEN,
            array_ndx,
            value,
            &mut action.flags,
        );
    }

    ReportIllegal(ctx, action.type_, field)
}

#[allow(non_snake_case)]
fn HandleSetLockControls(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if field == ACTION_FIELD_CONTROLS {
        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        let mut mask: u32 = 0;
        if !ExprResolveMask(ctx, value, &mut mask, CTRL_MASK_NAMES) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                action.type_,
                field,
                "controls mask",
            );
        }

        action.ctrls.ctrls = mask;
        return true;
    } else if field == ACTION_FIELD_AFFECT && action.type_ == ACTION_TYPE_CTRL_LOCK {
        return CheckAffectField(ctx, action.type_, array_ndx, value, &mut action.flags);
    }

    ReportIllegal(ctx, action.type_, field)
}

#[allow(non_snake_case)]
fn HandleUnsupportedLegacy(
    _ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    _action: &mut Action,
    _field: ActionField,
    _array_ndx: Option<&ExprDef>,
    _value: &ExprDef,
) -> bool {
    // Do not check any field
    true
}

/// Size of `struct xkb_private_action::data`.
const PRIVATE_DATA_SIZE: usize = 7;

#[allow(non_snake_case)]
fn HandlePrivate(
    ctx: &Context,
    _format: KeymapFormat,
    _mods: &ModSet,
    action: &mut Action,
    field: ActionField,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if field == ACTION_FIELD_TYPE {
        let mut type_: i64 = 0;

        if array_ndx.is_some() {
            return ReportActionNotArray(ctx, action.type_, field);
        }

        if !ExprResolveInteger(ctx, value, &mut type_) {
            return ReportMismatch(
                ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                ACTION_TYPE_PRIVATE,
                field,
                "integer",
            );
        }

        if !(0..=255).contains(&type_) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Private action type must be in the range 0..255; Illegal type {} ignored\n",
                type_
            );
            return false;
        }

        // It's possible for someone to write something like this:
        //      actions = [ Private(type=3,data[0]=1,data[1]=3,data[2]=3) ]
        // where the type refers to some existing action type, e.g. LockMods.
        // This assumes that this action's struct is laid out in memory
        // exactly as described in the XKB specification and libraries.
        // We, however, have changed these structs in various ways, so this
        // assumption is no longer true. Since this is a lousy "feature", we
        // make actions like these no-ops for now.
        if type_ < ACTION_TYPE_PRIVATE as i64 {
            log_info!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Private actions of type {} are not supported; Ignored\n",
                ActionTypeText(type_ as ActionType)
            );
            action.type_ = ACTION_TYPE_NONE;
        } else {
            action.type_ = type_ as ActionType;
        }

        return true;
    } else if field == ACTION_FIELD_DATA {
        match array_ndx {
            None => {
                let mut val = 0;

                if !ExprResolveString(ctx, value, &mut val) {
                    return ReportMismatch(
                        ctx,
                        XKB_ERROR_WRONG_FIELD_TYPE,
                        action.type_,
                        field,
                        "string",
                    );
                }

                let s = xkb_atom_text(ctx, val).unwrap_or_else(|| "".into());
                let bytes = s.as_bytes();
                let len = bytes.len();
                if !(1..=PRIVATE_DATA_SIZE).contains(&len) {
                    log_warn!(
                        ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "A private action has {} data bytes; Illegal data ignored\n",
                        PRIVATE_DATA_SIZE
                    );
                    return false;
                }

                // act->data may not be null-terminated, this is intentional
                action.priv_.data = [0; PRIVATE_DATA_SIZE];
                action.priv_.data[..len].copy_from_slice(bytes);
                return true;
            }
            Some(array_ndx) => {
                let mut ndx: i64 = 0;
                let mut datum: i64 = 0;

                if !ExprResolveInteger(ctx, array_ndx, &mut ndx) {
                    log_err!(
                        ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "Array subscript must be integer; Illegal subscript ignored\n"
                    );
                    return false;
                }

                if ndx < 0 || ndx as usize >= PRIVATE_DATA_SIZE {
                    log_err!(
                        ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "The data for a private action is {} bytes long; Attempt to use data[{}] ignored\n",
                        PRIVATE_DATA_SIZE,
                        ndx
                    );
                    return false;
                }

                if !ExprResolveInteger(ctx, value, &mut datum) {
                    return ReportMismatch(
                        ctx,
                        XKB_ERROR_WRONG_FIELD_TYPE,
                        action.type_,
                        field,
                        "integer",
                    );
                }

                if !(0..=255).contains(&datum) {
                    log_err!(
                        ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "All data for a private action must be 0..255; Illegal datum {} ignored\n",
                        datum
                    );
                    return false;
                }

                action.priv_.data[ndx as usize] = datum as u8;
                return true;
            }
        }
    }

    ReportIllegal(ctx, ACTION_TYPE_NONE, field)
}

static HANDLE_ACTION: [ActionHandler; _ACTION_TYPE_NUM_ENTRIES as usize - 1] = [
    HandleNoAction,          // ACTION_TYPE_NONE
    HandleNoAction,          // ACTION_TYPE_VOID
    HandleSetLatchLockMods,  // ACTION_TYPE_MOD_SET
    HandleSetLatchLockMods,  // ACTION_TYPE_MOD_LATCH
    HandleSetLatchLockMods,  // ACTION_TYPE_MOD_LOCK
    HandleSetLatchLockGroup, // ACTION_TYPE_GROUP_SET
    HandleSetLatchLockGroup, // ACTION_TYPE_GROUP_LATCH
    HandleSetLatchLockGroup, // ACTION_TYPE_GROUP_LOCK
    HandleMovePtr,           // ACTION_TYPE_PTR_MOVE
    HandlePtrBtn,            // ACTION_TYPE_PTR_BUTTON
    HandlePtrBtn,            // ACTION_TYPE_PTR_LOCK
    HandleSetPtrDflt,        // ACTION_TYPE_PTR_DEFAULT
    HandleNoAction,          // ACTION_TYPE_TERMINATE
    HandleSwitchScreen,      // ACTION_TYPE_SWITCH_VT
    HandleSetLockControls,   // ACTION_TYPE_CTRL_SET
    HandleSetLockControls,   // ACTION_TYPE_CTRL_LOCK
    HandleUnsupportedLegacy, // ACTION_TYPE_UNSUPPORTED_LEGACY
    HandlePrivate,           // ACTION_TYPE_PRIVATE
];

#[allow(non_snake_case)]
pub fn HandleActionDef(
    ctx: &Context,
    format: KeymapFormat,
    info: &ActionsInfo,
    mods: &ModSet,
    def: &ExprDef,
    action: &mut Action,
) -> bool {
    let ExprDef::Action { name, args } = def else {
        log_err!(
            ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "Expected an action definition, found {}\n",
            stmt_type_str(def.stmt_type())
        );
        return false;
    };

    let action_name = xkb_atom_text(ctx, *name);
    let Some(handler_type) = stringToActionType(action_name.as_deref()) else {
        log_err!(
            ctx,
            XKB_ERROR_UNKNOWN_ACTION_TYPE,
            "Unknown action {}\n",
            action_name.as_deref().unwrap_or("(null)")
        );
        return false;
    };

    // Get the default values for this action type, as modified by
    // statements such as:
    //     latchMods.clearLocks = True;
    *action = info.actions[handler_type as usize];

    if handler_type == ACTION_TYPE_UNSUPPORTED_LEGACY {
        log_warn!(
            ctx,
            XKB_WARNING_UNSUPPORTED_LEGACY_ACTION,
            "Unsupported legacy action type \"{}\".\n",
            action_name.as_deref().unwrap_or("(null)")
        );
        // Degrade to an uneffective supported action type.
        // Fields will still be processed with the original action type.
        action.type_ = ACTION_TYPE_NONE;
        // FIXME: Degrading to NoAction() has the following drawbacks:
        // - It disables overwriting a previous action.
        // - It enables interpretations.
    }

    // Now change the action properties as specified for this
    // particular instance, e.g. "modifiers" and "clearLocks" in:
    //     SetMods(modifiers=Alt,clearLocks);
    for arg in args {
        let (field, value): (&ExprDef, &ExprDef) = match arg {
            ExprDef::Binary { op, left, right } if *op == STMT_EXPR_ASSIGN => (left, right),
            ExprDef::Unary { op, child } if *op == STMT_EXPR_NOT || *op == STMT_EXPR_INVERT => {
                (child, &CONST_FALSE)
            }
            _ => (arg, &CONST_TRUE),
        };

        let mut elem_rtrn = None;
        let mut field_rtrn = None;
        let mut array_rtrn = None;
        if !ExprResolveLhs(ctx, field, &mut elem_rtrn, &mut field_rtrn, &mut array_rtrn) {
            return false;
        }

        if let Some(elem) = elem_rtrn {
            log_err!(
                ctx,
                XKB_ERROR_GLOBAL_DEFAULTS_WRONG_SCOPE,
                "Cannot change defaults in an action definition; Ignoring attempt to change \"{}.{}\".\n",
                elem,
                field_rtrn.as_deref().unwrap_or("(null)")
            );
            return false;
        }

        let Some(field_ndx) = stringToField(field_rtrn.as_deref()) else {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_ACTION_FIELD,
                "Unknown field name {}\n",
                field_rtrn.as_deref().unwrap_or("(null)")
            );
            return false;
        };

        if !HANDLE_ACTION[handler_type as usize](
            ctx, format, mods, action, field_ndx, array_rtrn, value,
        ) {
            return false;
        }
    }

    true
}

#[allow(non_snake_case, clippy::too_many_arguments)]
pub fn SetDefaultActionField(
    ctx: &Context,
    format: KeymapFormat,
    info: &mut ActionsInfo,
    mods: &ModSet,
    elem: &str,
    field: &str,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    merge: MergeMode,
) -> bool {
    let Some(action) = stringToActionType(Some(elem)) else {
        log_err!(
            ctx,
            XKB_ERROR_UNKNOWN_ACTION_TYPE,
            "Unknown action {}\n",
            elem
        );
        return false;
    };

    let Some(action_field) = stringToField(Some(field)) else {
        log_err!(
            ctx,
            XKB_ERROR_INVALID_ACTION_FIELD,
            "\"{}\" is not a legal field name\n",
            field
        );
        return false;
    };

    // Initialize with current defaults to enable comparison, see aftwerwards
    let mut from = info.actions[action as usize];

    // Parse action
    if !HANDLE_ACTION[action as usize](ctx, format, mods, &mut from, action_field, array_ndx, value)
    {
        return false;
    }

    // Merge action with its corresponding default
    //
    // NOTE: Contrary to other items, actions do not have a “defined” field, so
    // we fallback to compare all the actions fields. The drawback is that it
    // overmatches, as even setting an *explicit* default value for the first
    // time (and different from the “factory” default) would *always* display a
    // warning. So we guard the logging with a high verbosity, as best effort
    // mitigation.
    let into = &mut info.actions[action as usize];
    if !action_equal(into, &from) {
        let replace = merge != MERGE_AUGMENT;
        log_vrb!(
            ctx,
            XKB_LOG_VERBOSITY_VERBOSE,
            XKB_LOG_MESSAGE_NO_ID,
            "Conflicting field \"{}\" for default action \"{}\"; Using {}, ignore {}\n",
            fieldText(action_field),
            ActionTypeText(action),
            if replace { "from" } else { "into" },
            if replace { "into" } else { "from" }
        );
        if replace {
            *into = from;
        }
    }
    true
}
