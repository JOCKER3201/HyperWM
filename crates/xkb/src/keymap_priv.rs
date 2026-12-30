// Ported from libxkbcommon 1.13.2 (MIT):
//   src/keymap-priv.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: xkb_keymap_new returns an owned `Keymap` (wrapped in `Rc` once compiled).
// PORT: XkbEscapeMapName works on the bytes of the string; a replaced byte inside a UTF-8
// PORT: sequence leaves a sequence that is decoded lossily.
// PORT: xkb_keymap_key_get_actions_by_level returns a slice (empty on error).

//! Private keymap helpers shared by the compiler and the state.

use std::rc::Rc;

use crate::atom::Atom;
use crate::context::{Context, xkb_atom_intern};
use crate::keymap::{
    _ACTION_TYPE_NUM_ENTRIES, ACTION_TYPE_CTRL_LOCK, ACTION_TYPE_CTRL_SET, ACTION_TYPE_GROUP_LATCH,
    ACTION_TYPE_GROUP_LOCK, ACTION_TYPE_GROUP_SET, ACTION_TYPE_INTERNAL, ACTION_TYPE_MOD_LATCH,
    ACTION_TYPE_MOD_LOCK, ACTION_TYPE_MOD_SET, ACTION_TYPE_NONE, ACTION_TYPE_PTR_BUTTON,
    ACTION_TYPE_PTR_DEFAULT, ACTION_TYPE_PTR_LOCK, ACTION_TYPE_PTR_MOVE, ACTION_TYPE_SWITCH_VT,
    ACTION_TYPE_TERMINATE, ACTION_TYPE_UNSUPPORTED_LEGACY, ACTION_TYPE_VOID, Action, Key, Keymap,
    Led, Level, MOD_REAL, MOD_REAL_MASK_ALL, ModSet, ModType, RANGE_REDIRECT, RANGE_SATURATE,
    RangeExceedType, XKB_MAX_LEDS, XkbKeyNumLevels, xkb_mods_enumerate,
};
use crate::xkbcommon::xkbcommon::{
    KeymapCompileFlags, KeymapFormat, LayoutIndex, LevelIndex, ModIndex, XKB_LAYOUT_INVALID,
    XKB_MOD_INVALID,
};
use crate::xkbcommon::xkbcommon_names::{
    XKB_MOD_NAME_CAPS, XKB_MOD_NAME_CTRL, XKB_MOD_NAME_MOD1, XKB_MOD_NAME_MOD2, XKB_MOD_NAME_MOD3,
    XKB_MOD_NAME_MOD4, XKB_MOD_NAME_MOD5, XKB_MOD_NAME_SHIFT,
};

fn update_builtin_keymap_fields(keymap: &mut Keymap) {
    // Predefined (AKA real, core, X11) modifiers. The order is important!
    const BUILTIN_MODS: [&str; 8] = [
        XKB_MOD_NAME_SHIFT,
        XKB_MOD_NAME_CAPS,
        XKB_MOD_NAME_CTRL,
        XKB_MOD_NAME_MOD1,
        XKB_MOD_NAME_MOD2,
        XKB_MOD_NAME_MOD3,
        XKB_MOD_NAME_MOD4,
        XKB_MOD_NAME_MOD5,
    ];

    for (i, name) in BUILTIN_MODS.iter().enumerate() {
        keymap.mods.mods[i].name = xkb_atom_intern(&keymap.ctx, name);
        keymap.mods.mods[i].type_ = MOD_REAL;
        // Real modifiers have a canonical mapping
        keymap.mods.mods[i].mapping = 1u32 << i;
    }
    keymap.mods.num_mods = BUILTIN_MODS.len() as ModIndex;
    keymap.canonical_state_mask = MOD_REAL_MASK_ALL;
}

/// `xkb_keymap_new`: an empty keymap with the builtin modifiers.
pub fn xkb_keymap_new(
    ctx: &Rc<Context>,
    format: KeymapFormat,
    flags: KeymapCompileFlags,
) -> Option<Keymap> {
    let mut keymap = Keymap {
        ctx: ctx.clone(),
        flags,
        format,
        enabled_ctrls: 0,
        min_key_code: 0,
        max_key_code: 0,
        num_keys_low: 0,
        keys: Vec::new(),
        key_names: Vec::new(),
        key_aliases: Vec::new(),
        types: Vec::new(),
        sym_interprets: Vec::new(),
        mods: ModSet::default(),
        canonical_state_mask: 0,
        num_groups: 0,
        group_names: Vec::new(),
        leds: [Led::default(); XKB_MAX_LEDS as usize],
        num_leds: 0,
        keycodes_section_name: None,
        symbols_section_name: None,
        types_section_name: None,
        compat_section_name: None,
    };

    update_builtin_keymap_fields(&mut keymap);

    Some(keymap)
}

/// All latin-1 alphanumerics, plus parens, slash, minus, underscore and
/// wildcards (`XkbEscapeMapName`).
#[allow(non_snake_case)]
pub fn XkbEscapeMapName(name: Option<&mut String>) {
    const LEGAL: [u8; 32] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0xa7, 0xff, 0x83, 0xfe, 0xff, 0xff, 0x87, 0xfe, 0xff, 0xff,
        0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff,
        0x7f, 0xff,
    ];

    let Some(name) = name else {
        return;
    };

    let mut bytes = std::mem::take(name).into_bytes();
    for c in bytes.iter_mut() {
        if LEGAL[(*c / 8) as usize] & (1u8 << (*c % 8)) == 0 {
            *c = b'_';
        }
    }
    *name = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
}

/// `XkbModNameToIndex`.
#[allow(non_snake_case)]
pub fn XkbModNameToIndex(mods: &ModSet, name: Atom, type_: ModType) -> ModIndex {
    for (i, mod_) in xkb_mods_enumerate(mods) {
        if (mod_.type_ & type_) != 0 && name == mod_.name {
            return i;
        }
    }

    XKB_MOD_INVALID
}

/// `XkbLevelsSameSyms`.
#[allow(non_snake_case)]
pub fn XkbLevelsSameSyms(a: &Level, b: &Level) -> bool {
    a.syms == b.syms
}

/// `action_equal`.
pub fn action_equal(a: &Action, b: &Action) -> bool {
    if a.type_ != b.type_ {
        return false;
    }

    // Ensure we support all action types
    const _: () =
        assert!(ACTION_TYPE_INTERNAL == 18 && ACTION_TYPE_INTERNAL + 1 == _ACTION_TYPE_NUM_ENTRIES);

    match a.type_ {
        ACTION_TYPE_NONE | ACTION_TYPE_VOID => true,
        ACTION_TYPE_MOD_SET | ACTION_TYPE_MOD_LATCH | ACTION_TYPE_MOD_LOCK => {
            a.flags == b.flags
                && a.mods.mods.mask == b.mods.mods.mask
                && a.mods.mods.mods == b.mods.mods.mods
        }
        ACTION_TYPE_GROUP_SET | ACTION_TYPE_GROUP_LATCH | ACTION_TYPE_GROUP_LOCK => {
            a.flags == b.flags && a.group.group == b.group.group
        }
        ACTION_TYPE_PTR_MOVE => a.flags == b.flags && a.ptr.x == b.ptr.x && a.ptr.y == b.ptr.y,
        ACTION_TYPE_PTR_BUTTON | ACTION_TYPE_PTR_LOCK => {
            a.flags == b.flags && a.btn.button == b.btn.button && a.btn.count == b.btn.count
        }
        ACTION_TYPE_PTR_DEFAULT => a.flags == b.flags && a.dflt.value == b.dflt.value,
        ACTION_TYPE_TERMINATE => true,
        ACTION_TYPE_SWITCH_VT => a.flags == b.flags && a.screen.screen == b.screen.screen,
        ACTION_TYPE_CTRL_SET | ACTION_TYPE_CTRL_LOCK => {
            a.flags == b.flags && a.ctrls.ctrls == b.ctrls.ctrls
        }
        ACTION_TYPE_UNSUPPORTED_LEGACY => true,
        // ACTION_TYPE_PRIVATE processed in the default case
        ACTION_TYPE_INTERNAL => {
            a.internal.flags == b.internal.flags
                && a.internal.clear_latched_mods == b.internal.clear_latched_mods
        }
        // Private/custom action
        _ => a.priv_.data == b.priv_.data,
    }
}

/// `XkbLevelsSameActions`.
#[allow(non_snake_case)]
pub fn XkbLevelsSameActions(a: &Level, b: &Level) -> bool {
    if a.actions.len() != b.actions.len() {
        return false;
    }
    a.actions
        .iter()
        .zip(&b.actions)
        .all(|(x, y)| action_equal(x, y))
}

/// See: XkbAdjustGroup in Xorg xserver (`XkbWrapGroupIntoRange`).
#[allow(non_snake_case)]
pub fn XkbWrapGroupIntoRange(
    group: i32,
    num_groups: LayoutIndex,
    out_of_range_group_action: RangeExceedType,
    out_of_range_group_number: LayoutIndex,
) -> LayoutIndex {
    if num_groups == 0 {
        return XKB_LAYOUT_INVALID;
    }

    if group >= 0 && (group as LayoutIndex) < num_groups {
        return group as LayoutIndex;
    }

    match out_of_range_group_action {
        RANGE_REDIRECT => {
            if out_of_range_group_number >= num_groups {
                return 0;
            }
            out_of_range_group_number
        }
        RANGE_SATURATE => {
            if group < 0 {
                0
            } else {
                num_groups - 1
            }
        }
        // RANGE_WRAP and default
        _ => {
            // % returns the *remainder* of the division, not the modulus (see C11
            // standard 6.5.5 "Multiplicative operators": a % b = a - (a/b)*b. While
            // both operators return the same result for positive operands, they do
            // not for e.g. a negative dividend: remainder may be negative (in the
            // open interval ]-num_groups, num_groups[) while the modulus is always
            // positive. So if the remainder is negative, we must add `num_groups`
            // to get the modulus.
            let rem = group % num_groups as i32;
            (if rem >= 0 {
                rem
            } else {
                rem + num_groups as i32
            }) as LayoutIndex
        }
    }
}

/// `xkb_keymap_key_get_actions_by_level`: the actions of a level, empty on error.
pub fn xkb_keymap_key_get_actions_by_level<'a>(
    keymap: &'a Keymap,
    key: Option<&'a Key>,
    layout: LayoutIndex,
    level: LevelIndex,
) -> &'a [Action] {
    let Some(key) = key else {
        return &[];
    };

    let layout = XkbWrapGroupIntoRange(
        layout as i32,
        key.num_groups(),
        key.out_of_range_group_action,
        key.out_of_range_group_number,
    );
    if layout == XKB_LAYOUT_INVALID {
        return &[];
    }

    if level >= XkbKeyNumLevels(keymap, key, layout) {
        return &[];
    }

    &key.groups[layout as usize].levels[level as usize].actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{ACTION_LOCK_CLEAR, ACTION_TYPE_PRIVATE, RANGE_WRAP};

    #[test]
    fn keymap_priv_wrap_group_into_range() {
        assert_eq!(
            XkbWrapGroupIntoRange(0, 0, RANGE_WRAP, 0),
            XKB_LAYOUT_INVALID
        );
        assert_eq!(XkbWrapGroupIntoRange(1, 3, RANGE_WRAP, 0), 1);
        assert_eq!(XkbWrapGroupIntoRange(4, 3, RANGE_WRAP, 0), 1);
        assert_eq!(XkbWrapGroupIntoRange(-1, 3, RANGE_WRAP, 0), 2);
        assert_eq!(XkbWrapGroupIntoRange(-4, 3, RANGE_WRAP, 0), 2);
        assert_eq!(XkbWrapGroupIntoRange(5, 3, RANGE_SATURATE, 0), 2);
        assert_eq!(XkbWrapGroupIntoRange(-5, 3, RANGE_SATURATE, 0), 0);
        assert_eq!(XkbWrapGroupIntoRange(5, 3, RANGE_REDIRECT, 1), 1);
        assert_eq!(XkbWrapGroupIntoRange(5, 3, RANGE_REDIRECT, 3), 0);
    }

    #[test]
    fn keymap_priv_action_equal() {
        let mut a = Action {
            type_: ACTION_TYPE_MOD_SET,
            flags: ACTION_LOCK_CLEAR,
            ..Default::default()
        };
        a.mods.mods.mods = 1;
        a.mods.mods.mask = 1;
        let mut b = a;
        assert_eq!(a, b);
        // Fields of other union members are ignored.
        b.group.group = 3;
        assert_eq!(a, b);
        b.mods.mods.mask = 2;
        assert_ne!(a, b);
        let p1 = Action {
            type_: ACTION_TYPE_PRIVATE,
            ..Default::default()
        };
        let mut p2 = Action {
            type_: ACTION_TYPE_PRIVATE,
            ..Default::default()
        };
        assert_eq!(p1, p2);
        p2.priv_.data[3] = 1;
        assert_ne!(p1, p2);
        // Raw private types above ACTION_TYPE_INTERNAL use the default branch.
        let r1 = Action {
            type_: 200,
            ..Default::default()
        };
        assert_eq!(r1, r1);
    }

    #[test]
    fn keymap_priv_escape_map_name() {
        let mut s = String::from("pc+us(intl):2 a*b");
        XkbEscapeMapName(Some(&mut s));
        assert_eq!(s, "pc_us(intl)_2_a*b");
        XkbEscapeMapName(None);
    }

    #[test]
    fn keymap_priv_new_has_real_mods() {
        let ctx = crate::context::xkb_context_new(
            crate::xkbcommon::xkbcommon::XKB_CONTEXT_NO_DEFAULT_INCLUDES
                | crate::xkbcommon::xkbcommon::XKB_CONTEXT_NO_ENVIRONMENT_NAMES,
        )
        .unwrap();
        let keymap = xkb_keymap_new(
            &ctx,
            crate::xkbcommon::xkbcommon::XKB_KEYMAP_FORMAT_TEXT_V2,
            0,
        )
        .unwrap();
        assert_eq!(keymap.mods.num_mods, 8);
        let shift = crate::context::xkb_atom_lookup(&ctx, "Shift");
        assert_eq!(XkbModNameToIndex(&keymap.mods, shift, MOD_REAL), 0);
        let mod5 = crate::context::xkb_atom_lookup(&ctx, "Mod5");
        assert_eq!(
            XkbModNameToIndex(&keymap.mods, mod5, crate::keymap::MOD_VIRT),
            XKB_MOD_INVALID
        );
        assert_eq!(keymap.mods.mods[7].mapping, 0x80);
        assert_eq!(keymap.canonical_state_mask, 0xff);
    }
}
