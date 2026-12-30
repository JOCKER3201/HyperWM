// Ported from libxkbcommon 1.13.2 (MIT):
//   src/text.h
//   src/text.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: LookupEntry tables are slices without the NULL sentinel; the *Text() helpers return
// PORT: `Cow<'static, str>` instead of pointers into the context text buffer (no truncation
// PORT: at 1024 bytes). `None` is upstream's NULL.

//! Name tables and textual representations of keymap values.

use std::borrow::Cow;

use crate::atom::Atom;
use crate::context::{Context, xkb_atom_text};
use crate::keymap::{
    ACTION_TYPE_CTRL_LOCK, ACTION_TYPE_CTRL_SET, ACTION_TYPE_GROUP_LATCH, ACTION_TYPE_GROUP_LOCK,
    ACTION_TYPE_GROUP_SET, ACTION_TYPE_MOD_LATCH, ACTION_TYPE_MOD_LOCK, ACTION_TYPE_MOD_SET,
    ACTION_TYPE_NONE, ACTION_TYPE_PRIVATE, ACTION_TYPE_PTR_BUTTON, ACTION_TYPE_PTR_DEFAULT,
    ACTION_TYPE_PTR_LOCK, ACTION_TYPE_PTR_MOVE, ACTION_TYPE_SWITCH_VT, ACTION_TYPE_TERMINATE,
    ACTION_TYPE_UNSUPPORTED_LEGACY, ACTION_TYPE_VOID, ActionControls, ActionType, CONTROL_ALL,
    CONTROL_AX, CONTROL_AX_FEEDBACK, CONTROL_AX_TIMEOUT, CONTROL_BELL, CONTROL_DEBOUNCE,
    CONTROL_IGNORE_GROUP_LOCK, CONTROL_MOUSEKEYS, CONTROL_MOUSEKEYS_ACCEL, CONTROL_REPEAT,
    CONTROL_SLOW, CONTROL_STICKY, MATCH_ALL, MATCH_ANY, MATCH_ANY_OR_NONE, MATCH_EXACTLY,
    MATCH_NONE, MOD_BOTH, MOD_REAL, MOD_REAL_MASK_ALL, MatchOperation, ModSet, ModType,
    XKB_ALL_GROUPS, XKB_MOD_NONE, xkb_mods_mask_foreach,
};
use crate::utils::istreq;
use crate::xkbcommon::xkbcommon::{
    Keysym, ModIndex, ModMask, StateComponent, XKB_MOD_INVALID, XKB_STATE_LAYOUT_DEPRESSED,
    XKB_STATE_LAYOUT_EFFECTIVE, XKB_STATE_LAYOUT_LATCHED, XKB_STATE_LAYOUT_LOCKED,
    XKB_STATE_MODS_DEPRESSED, XKB_STATE_MODS_EFFECTIVE, XKB_STATE_MODS_LATCHED,
    XKB_STATE_MODS_LOCKED,
};

/// `LookupEntry`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookupEntry {
    pub name: &'static str,
    pub value: u32,
}

const fn e(name: &'static str, value: u32) -> LookupEntry {
    LookupEntry { name, value }
}

/// `LookupString`: case-insensitive lookup of `string` in `tab`.
#[allow(non_snake_case)]
pub fn LookupString(tab: &[LookupEntry], string: Option<&str>) -> Option<u32> {
    let string = string?;
    tab.iter()
        .find(|entry| istreq(entry.name, string))
        .map(|entry| entry.value)
}

/// `LookupValue`: the first name of `value` in `tab`.
#[allow(non_snake_case)]
pub fn LookupValue(tab: &[LookupEntry], value: u32) -> Option<&'static str> {
    tab.iter()
        .find(|entry| entry.value == value)
        .map(|entry| entry.name)
}

pub static CTRL_MASK_NAMES: &[LookupEntry] = &[
    e("RepeatKeys", CONTROL_REPEAT),
    e("Repeat", CONTROL_REPEAT),
    e("AutoRepeat", CONTROL_REPEAT),
    e("SlowKeys", CONTROL_SLOW),
    e("BounceKeys", CONTROL_DEBOUNCE),
    e("StickyKeys", CONTROL_STICKY),
    e("MouseKeys", CONTROL_MOUSEKEYS),
    e("MouseKeysAccel", CONTROL_MOUSEKEYS_ACCEL),
    e("AccessXKeys", CONTROL_AX),
    e("AccessXTimeout", CONTROL_AX_TIMEOUT),
    e("AccessXFeedback", CONTROL_AX_FEEDBACK),
    e("AudibleBell", CONTROL_BELL),
    e("IgnoreGroupLock", CONTROL_IGNORE_GROUP_LOCK),
    e("all", CONTROL_ALL),
    e("none", 0),
    e("Overlay1", 0),
    e("Overlay2", 0),
];

pub static MOD_COMPONENT_MASK_NAMES: &[LookupEntry] = &[
    e("base", XKB_STATE_MODS_DEPRESSED),
    e("latched", XKB_STATE_MODS_LATCHED),
    e("locked", XKB_STATE_MODS_LOCKED),
    e("effective", XKB_STATE_MODS_EFFECTIVE),
    e("compat", XKB_STATE_MODS_EFFECTIVE),
    e("any", XKB_STATE_MODS_EFFECTIVE),
    e("none", 0),
];

pub static GROUP_COMPONENT_MASK_NAMES: &[LookupEntry] = &[
    e("base", XKB_STATE_LAYOUT_DEPRESSED),
    e("latched", XKB_STATE_LAYOUT_LATCHED),
    e("locked", XKB_STATE_LAYOUT_LOCKED),
    e("effective", XKB_STATE_LAYOUT_EFFECTIVE),
    e("any", XKB_STATE_LAYOUT_EFFECTIVE),
    e("none", 0),
];

pub static GROUP_MASK_NAMES: &[LookupEntry] = &[e("none", 0x00), e("all", XKB_ALL_GROUPS as u32)];

pub static BUTTON_NAMES: &[LookupEntry] = &[
    e("Button1", 1),
    e("Button2", 2),
    e("Button3", 3),
    e("Button4", 4),
    e("Button5", 5),
    e("default", 0),
];

pub static USE_MOD_MAP_VALUE_NAMES: &[LookupEntry] = &[
    e("LevelOne", 1),
    e("Level1", 1),
    e("AnyLevel", 0),
    e("any", 0),
];

pub static ACTION_TYPE_NAMES: &[LookupEntry] = &[
    e("NoAction", ACTION_TYPE_NONE),
    e("VoidAction", ACTION_TYPE_VOID),
    e("SetMods", ACTION_TYPE_MOD_SET),
    e("LatchMods", ACTION_TYPE_MOD_LATCH),
    e("LockMods", ACTION_TYPE_MOD_LOCK),
    e("SetGroup", ACTION_TYPE_GROUP_SET),
    e("LatchGroup", ACTION_TYPE_GROUP_LATCH),
    e("LockGroup", ACTION_TYPE_GROUP_LOCK),
    e("MovePtr", ACTION_TYPE_PTR_MOVE),
    e("MovePointer", ACTION_TYPE_PTR_MOVE),
    e("PtrBtn", ACTION_TYPE_PTR_BUTTON),
    e("PointerButton", ACTION_TYPE_PTR_BUTTON),
    e("LockPtrBtn", ACTION_TYPE_PTR_LOCK),
    e("LockPtrButton", ACTION_TYPE_PTR_LOCK),
    e("LockPointerButton", ACTION_TYPE_PTR_LOCK),
    e("LockPointerBtn", ACTION_TYPE_PTR_LOCK),
    e("SetPtrDflt", ACTION_TYPE_PTR_DEFAULT),
    e("SetPointerDefault", ACTION_TYPE_PTR_DEFAULT),
    e("Terminate", ACTION_TYPE_TERMINATE),
    e("TerminateServer", ACTION_TYPE_TERMINATE),
    e("SwitchScreen", ACTION_TYPE_SWITCH_VT),
    e("SetControls", ACTION_TYPE_CTRL_SET),
    e("LockControls", ACTION_TYPE_CTRL_LOCK),
    e("Private", ACTION_TYPE_PRIVATE),
    // deprecated actions below here - unused
    e("RedirectKey", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("Redirect", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("ISOLock", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("ActionMessage", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("MessageAction", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("Message", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DeviceBtn", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DevBtn", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DevButton", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DeviceButton", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("LockDeviceBtn", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("LockDevBtn", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("LockDevButton", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("LockDeviceButton", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DeviceValuator", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DevVal", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DeviceVal", ACTION_TYPE_UNSUPPORTED_LEGACY),
    e("DevValuator", ACTION_TYPE_UNSUPPORTED_LEGACY),
];

pub static SYM_INTERPRET_MATCH_MASK_NAMES: &[LookupEntry] = &[
    e("NoneOf", MATCH_NONE),
    e("AnyOfOrNone", MATCH_ANY_OR_NONE),
    e("AnyOf", MATCH_ANY),
    e("AllOf", MATCH_ALL),
    e("Exactly", MATCH_EXACTLY),
];

/// `ModIndexText`.
#[allow(non_snake_case)]
pub fn ModIndexText(ctx: &Context, mods: &ModSet, ndx: ModIndex) -> Option<Cow<'static, str>> {
    if ndx == XKB_MOD_INVALID {
        return Some(Cow::Borrowed("none"));
    }

    if ndx == XKB_MOD_NONE {
        return Some(Cow::Borrowed("None"));
    }

    if ndx >= mods.num_mods {
        return None;
    }

    xkb_atom_text(ctx, mods.mods[ndx as usize].name).map(|s| Cow::Owned(s.to_string()))
}

/// `ActionTypeText`.
#[allow(non_snake_case)]
pub fn ActionTypeText(type_: ActionType) -> &'static str {
    LookupValue(ACTION_TYPE_NAMES, type_).unwrap_or("Private")
}

/// `KeysymText`.
#[allow(non_snake_case)]
pub fn KeysymText(_ctx: &Context, sym: Keysym) -> String {
    crate::keysym::xkb_keysym_get_name(sym).unwrap_or_default()
}

/// `KeyNameText`: `<name>`.
#[allow(non_snake_case)]
pub fn KeyNameText(ctx: &Context, name: Atom) -> String {
    let sname = xkb_atom_text(ctx, name);
    format!("<{}>", sname.as_deref().unwrap_or(""))
}

/// `SIMatchText`.
#[allow(non_snake_case)]
pub fn SIMatchText(type_: MatchOperation) -> Option<&'static str> {
    LookupValue(SYM_INTERPRET_MATCH_MASK_NAMES, type_)
}

/// `ModMaskText`.
#[allow(non_snake_case)]
pub fn ModMaskText(
    ctx: &Context,
    type_: ModType,
    mods: &ModSet,
    mask: ModMask,
) -> Cow<'static, str> {
    // We want to avoid boolean blindness, but we expected only 2 values
    assert!(type_ == MOD_REAL || type_ == MOD_BOTH);

    if mask == 0 {
        return Cow::Borrowed("none");
    }

    if mask == MOD_REAL_MASK_ALL {
        return Cow::Borrowed("all");
    }

    if (type_ == MOD_REAL && (mask & !MOD_REAL_MASK_ALL) != 0)
        || (u64::from(mask) & !((1u64 << mods.num_mods) - 1)) != 0
    {
        // If we get a mask that cannot be expressed with the known modifiers
        // of the given type, print it as hexadecimal
        Cow::Owned(format!("{mask:#x}"))
    } else {
        // Print known mods
        let mut buf = String::new();
        for mod_ in xkb_mods_mask_foreach(mask, mods) {
            if !buf.is_empty() {
                buf.push('+');
            }
            buf.push_str(xkb_atom_text(ctx, mod_.name).as_deref().unwrap_or("(null)"));
        }
        Cow::Owned(buf)
    }
}

/// Join the names of the set bits of `mask` from `lookup` with `+`.
fn mask_text(lookup: &[LookupEntry], mut mask: u32) -> String {
    let mut buf = String::new();
    let mut i = 0;
    while mask != 0 {
        if mask & (1u32 << i) == 0 {
            i += 1;
            continue;
        }

        mask &= !(1u32 << i);
        let mask_text = LookupValue(lookup, 1u32 << i).expect("mask bit has no name");
        if !buf.is_empty() {
            buf.push('+');
        }
        buf.push_str(mask_text);
        i += 1;
    }
    buf
}

/// `LedStateMaskText`.
#[allow(non_snake_case)]
pub fn LedStateMaskText(
    _ctx: &Context,
    lookup: &[LookupEntry],
    mask: StateComponent,
) -> Cow<'static, str> {
    if mask == 0 {
        return Cow::Borrowed("0");
    }
    Cow::Owned(mask_text(lookup, mask))
}

/// `ControlMaskText`.
#[allow(non_snake_case)]
pub fn ControlMaskText(_ctx: &Context, mask: ActionControls) -> Cow<'static, str> {
    if mask == 0 {
        return Cow::Borrowed("none");
    }

    if mask == CONTROL_ALL {
        return Cow::Borrowed("all");
    }

    Cow::Owned(mask_text(CTRL_MASK_NAMES, mask))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::xkb_context_new;
    use crate::keymap_priv::xkb_keymap_new;
    use crate::xkbcommon::xkbcommon::{XKB_CONTEXT_NO_DEFAULT_INCLUDES, XKB_KEYMAP_FORMAT_TEXT_V2};

    #[test]
    fn text_lookup() {
        assert_eq!(
            LookupString(ACTION_TYPE_NAMES, Some("setmods")),
            Some(ACTION_TYPE_MOD_SET)
        );
        assert_eq!(LookupString(ACTION_TYPE_NAMES, Some("nope")), None);
        assert_eq!(LookupString(ACTION_TYPE_NAMES, None), None);
        assert_eq!(ActionTypeText(ACTION_TYPE_PTR_MOVE), "MovePtr");
        assert_eq!(ActionTypeText(200), "Private");
        assert_eq!(SIMatchText(MATCH_ALL), Some("AllOf"));
        assert_eq!(SIMatchText(99), None);
    }

    #[test]
    fn text_masks() {
        let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
        let keymap = xkb_keymap_new(&ctx, XKB_KEYMAP_FORMAT_TEXT_V2, 0).unwrap();
        assert_eq!(ModMaskText(&ctx, MOD_REAL, &keymap.mods, 0), "none");
        assert_eq!(ModMaskText(&ctx, MOD_REAL, &keymap.mods, 0xff), "all");
        assert_eq!(
            ModMaskText(&ctx, MOD_REAL, &keymap.mods, 0x5),
            "Shift+Control"
        );
        assert_eq!(ModMaskText(&ctx, MOD_REAL, &keymap.mods, 0x100), "0x100");
        assert_eq!(ModMaskText(&ctx, MOD_BOTH, &keymap.mods, 0x100), "0x100");
        assert_eq!(ModIndexText(&ctx, &keymap.mods, 1).as_deref(), Some("Lock"));
        assert_eq!(
            ModIndexText(&ctx, &keymap.mods, XKB_MOD_INVALID).as_deref(),
            Some("none")
        );
        assert_eq!(ModIndexText(&ctx, &keymap.mods, 20), None);
        assert_eq!(ControlMaskText(&ctx, 0), "none");
        assert_eq!(ControlMaskText(&ctx, CONTROL_ALL), "all");
        assert_eq!(
            ControlMaskText(&ctx, CONTROL_REPEAT | CONTROL_BELL),
            "RepeatKeys+AudibleBell"
        );
        assert_eq!(
            LedStateMaskText(
                &ctx,
                MOD_COMPONENT_MASK_NAMES,
                XKB_STATE_MODS_LATCHED | XKB_STATE_MODS_EFFECTIVE
            ),
            "latched+effective"
        );
        assert_eq!(LedStateMaskText(&ctx, MOD_COMPONENT_MASK_NAMES, 0), "0");
        let shift = crate::context::xkb_atom_intern(&ctx, "LFSH");
        assert_eq!(KeyNameText(&ctx, shift), "<LFSH>");
        assert_eq!(KeyNameText(&ctx, 0), "<>");
    }
}
