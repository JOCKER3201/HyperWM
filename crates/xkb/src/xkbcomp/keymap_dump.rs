// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/keymap-dump.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `struct buf` with vsnprintf/realloc is a `String`; `write_buf` cannot fail, so the
// PORT: writers return nothing; printf paddings (`%*s`, `%-20s`) are Rust width specifiers.
// PORT: a level's keysyms are read directly (group and level are always in range here) so that
// PORT: the upper-case keysyms stored after them are not serialized.

//! Serialization of a keymap to the text format.

use std::fmt::Write as _;

use crate::context::xkb_atom_text;
use crate::keymap::*;
use crate::keymap_priv::xkb_keymap_key_get_actions_by_level;
use crate::messages_codes::*;
use crate::text::{
    ActionTypeText, ControlMaskText, GROUP_COMPONENT_MASK_NAMES, KeyNameText, KeysymText,
    LedStateMaskText, MOD_COMPONENT_MASK_NAMES, ModIndexText, ModMaskText, SIMatchText,
};
use crate::xkbcommon::xkbcommon::{
    KeymapFormat, KeymapSerializeFlags, Keysym, LayoutIndex, XKB_KEYMAP_FORMAT_TEXT_V1,
    XKB_KEYMAP_FORMAT_TEXT_V2, XKB_KEYMAP_SERIALIZE_KEEP_UNUSED, XKB_KEYMAP_SERIALIZE_PRETTY,
    XKB_MOD_INVALID, XKB_STATE_LAYOUT_EFFECTIVE, XKB_STATE_MODS_EFFECTIVE,
};
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;
use crate::xkbcomp::action::{
    isGroupLockOnReleaseSupported, isModsLatchOnPressSupported, isModsUnLockOnPressSupported,
};
use crate::xkbcomp::keymap::default_interpret;
use crate::xkbcomp::symbols::level_syms;

/// `write_buf(buf, ...)`.
macro_rules! write_buf {
    ($buf:expr, $($arg:tt)*) => {
        let _ = write!($buf, $($arg)*);
    };
}

fn atom_str(keymap: &Keymap, atom: u32) -> std::rc::Rc<str> {
    xkb_atom_text(&keymap.ctx, atom).unwrap_or_else(|| std::rc::Rc::from("(null)"))
}

fn check_write_string_literal(buf: &mut String, string: &str) {
    buf.push('"');

    // Write chunks, separated by characters requiring escape sequence
    for c in string.chars() {
        match c {
            // `\n` would break strings
            '\n' => buf.push_str("\\n"),
            // `\` would create escape sequences
            '\\' => buf.push_str("\\\\"),
            // Handle `"` (would break strings) and ASCII control characters
            // with an octal escape sequence. Xorg xkbcomp does not parse the
            // escape sequence `\"` nor xkbcommon < 1.9.0, so in order to be
            // backward compatible we must use the octal escape sequence in
            // xkbcomp style `\0nnn` with *4* digits.
            c if (c as u32) < 0x20 || c == '"' => {
                let b = c as u32;
                buf.push('\\');
                buf.push('0');
                buf.push('0');
                buf.push(char::from(b'0' + (b >> 3) as u8));
                buf.push(char::from(b'0' + (b & 0x7) as u8));
            }
            // Expand the chunk
            c => buf.push(c),
        }
    }

    buf.push('"');
}

fn write_vmods(keymap: &Keymap, format: KeymapFormat, buf: &mut String) {
    let mut has_some = false;

    for (vmod, m) in xkb_vmods_enumerate(&keymap.mods) {
        if !has_some {
            buf.push_str("\tvirtual_modifiers ");
            has_some = true;
        } else {
            buf.push(',');
        }
        write_buf!(buf, "{}", atom_str(keymap, m.name));

        // Ensure to always honor explicit mappings when auto canonical vmods
        // is enabled, so that parsing/serializing can round-trip. This is not
        // required when the feature is disabled (keymap format v1).
        let auto_canonical_mods = format >= XKB_KEYMAP_FORMAT_TEXT_V2;

        if (keymap.mods.explicit_vmods & (1u32 << vmod)) != 0
            && (auto_canonical_mods || m.mapping != 0)
        {
            // Explicit non-default mapping
            // NOTE: we can only pretty-print *real* modifiers in this context.
            write_buf!(
                buf,
                "={}",
                ModMaskText(&keymap.ctx, MOD_REAL, &keymap.mods, m.mapping)
            );
        }
    }

    if has_some {
        buf.push_str(";\n\n");
    }
}

fn write_keycodes(keymap: &Keymap, pretty: bool, buf: &mut String) {
    match &keymap.keycodes_section_name {
        Some(name) => {
            write_buf!(buf, "xkb_keycodes \"{}\" {{\n", name);
        }
        None => buf.push_str("xkb_keycodes {\n"),
    }

    // xkbcomp and X11 really want to see keymaps with a minimum of 8, and
    // a maximum of at least 255, else XWayland really starts hating life.
    // If this is a problem and people really need strictly bounded keymaps,
    // we should probably control this with a flag.
    write_buf!(buf, "\tminimum = {};\n", keymap.min_key_code.min(8));
    write_buf!(buf, "\tmaximum = {};\n", keymap.max_key_code.max(255));

    for key in xkb_keys_foreach(keymap) {
        if key.name == 0 {
            continue;
        }

        if pretty {
            write_buf!(buf, "\t{:<20}", KeyNameText(&keymap.ctx, key.name));
        } else {
            write_buf!(buf, "\t{}", KeyNameText(&keymap.ctx, key.name));
        }
        write_buf!(buf, " = {};\n", key.keycode);
    }

    for (idx, led) in xkb_leds_enumerate(keymap) {
        if led.name != 0 {
            write_buf!(buf, "\tindicator {} = ", idx + 1);
            check_write_string_literal(buf, &atom_str(keymap, led.name));
            buf.push_str(";\n");
        }
    }

    for alias in &keymap.key_aliases {
        if pretty {
            write_buf!(buf, "\talias {:<14}", KeyNameText(&keymap.ctx, alias.alias));
        } else {
            write_buf!(buf, "\talias {}", KeyNameText(&keymap.ctx, alias.alias));
        }
        write_buf!(buf, " = {};\n", KeyNameText(&keymap.ctx, alias.real));
    }

    buf.push_str("};\n\n");
}

fn write_types(keymap: &Keymap, format: KeymapFormat, drop_unused: bool, buf: &mut String) {
    match &keymap.types_section_name {
        Some(name) => {
            write_buf!(buf, "xkb_types \"{}\" {{\n", name);
        }
        None => buf.push_str("xkb_types {\n"),
    }

    write_vmods(keymap, format, buf);

    for type_ in &keymap.types {
        if !type_.required && drop_unused {
            continue;
        }

        buf.push_str("\ttype ");
        check_write_string_literal(buf, &atom_str(keymap, type_.name));
        buf.push_str(" {\n");

        write_buf!(
            buf,
            "\t\tmodifiers= {};\n",
            ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, type_.mods.mods)
        );

        for entry in &type_.entries {
            // Printing level 1 entries is redundant, it's the default,
            // unless there's preserve info.
            if entry.level == 0 && entry.preserve.mods == 0 {
                continue;
            }

            let s = ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, entry.mods.mods);
            write_buf!(buf, "\t\tmap[{}]= {};\n", s, entry.level + 1);

            if entry.preserve.mods != 0 {
                write_buf!(
                    buf,
                    "\t\tpreserve[{}]= {};\n",
                    s,
                    ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, entry.preserve.mods)
                );
            }
        }

        for (n, &name) in type_.level_names.iter().enumerate() {
            if name != 0 {
                write_buf!(buf, "\t\tlevel_name[{}]= ", n + 1);
                check_write_string_literal(buf, &atom_str(keymap, name));
                buf.push_str(";\n");
            }
        }

        buf.push_str("\t};\n");
    }

    buf.push_str("};\n\n");
}

fn write_led_map(keymap: &Keymap, buf: &mut String, led: &Led) {
    buf.push_str("\tindicator ");
    check_write_string_literal(buf, &atom_str(keymap, led.name));
    buf.push_str(" {\n");

    if led.which_groups != 0 {
        if led.which_groups != XKB_STATE_LAYOUT_EFFECTIVE {
            write_buf!(
                buf,
                "\t\twhichGroupState= {};\n",
                LedStateMaskText(&keymap.ctx, GROUP_COMPONENT_MASK_NAMES, led.which_groups)
            );
        }
        write_buf!(buf, "\t\tgroups= 0x{:02x};\n", led.groups);
    }

    if led.which_mods != 0 {
        if led.which_mods != XKB_STATE_MODS_EFFECTIVE {
            write_buf!(
                buf,
                "\t\twhichModState= {};\n",
                LedStateMaskText(&keymap.ctx, MOD_COMPONENT_MASK_NAMES, led.which_mods)
            );
        }
        write_buf!(
            buf,
            "\t\tmodifiers= {};\n",
            ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, led.mods.mods)
        );
    }

    if led.ctrls != 0 {
        write_buf!(
            buf,
            "\t\tcontrols= {};\n",
            ControlMaskText(&keymap.ctx, led.ctrls)
        );
    }

    buf.push_str("\t};\n");
}

fn affect_lock_text(flags: ActionFlags, show_both: bool) -> &'static str {
    match flags & (ACTION_LOCK_NO_LOCK | ACTION_LOCK_NO_UNLOCK) {
        0 => {
            if show_both {
                ",affect=both"
            } else {
                ""
            }
        }
        ACTION_LOCK_NO_UNLOCK => ",affect=lock",
        ACTION_LOCK_NO_LOCK => ",affect=unlock",
        _ => ",affect=neither",
    }
}

const SYMBOL_PADDING: usize = 15;
const ACTION_PADDING: usize = 30;

fn write_action(
    keymap: &Keymap,
    format: KeymapFormat,
    max_groups: LayoutIndex,
    buf: &mut String,
    action: &Action,
    prefix: Option<&str>,
    suffix: Option<&str>,
) {
    let prefix = prefix.unwrap_or("");
    let suffix = suffix.unwrap_or("");

    let type_ = ActionTypeText(action.type_);

    let write_void = |buf: &mut String| {
        // VoidAction() is a libxkbcommon extension.
        // Use LockControls as a backward-compatible fallback.
        // We cannot serialize it to `NoAction()`, as it would be dropped in
        // e.g. the context of multiple actions.
        // We better not use `Private` either, because it could still be
        // interpreted by X11.
        if format == XKB_KEYMAP_FORMAT_TEXT_V1 {
            write_buf!(
                buf,
                "{}LockControls(controls=none,affect=neither){}",
                prefix,
                suffix
            );
        } else {
            write_buf!(buf, "{}VoidAction(){}", prefix, suffix);
        }
    };

    match action.type_ {
        ACTION_TYPE_MOD_SET | ACTION_TYPE_MOD_LATCH | ACTION_TYPE_MOD_LOCK => {
            let args = if action.flags & ACTION_MODS_LOOKUP_MODMAP != 0 {
                "modMapMods".into()
            } else {
                ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, action.mods.mods.mods)
            };
            let mut unlock_on_press = action.flags & ACTION_UNLOCK_ON_PRESS != 0;
            if unlock_on_press && !isModsUnLockOnPressSupported(format) {
                log_err!(
                    keymap.ctx,
                    XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT,
                    "Cannot use \"{}(unlockOnPress=true)\" in keymap format {}\n",
                    ActionTypeText(action.type_),
                    format
                );
                unlock_on_press = false;
            }
            let mut latch_on_press = action.type_ == ACTION_TYPE_MOD_LATCH
                && (action.flags & ACTION_LATCH_ON_PRESS) != 0;
            if latch_on_press && !isModsLatchOnPressSupported(format) {
                log_err!(
                    keymap.ctx,
                    XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT,
                    "Cannot use \"LatchMods(latchOnPress=true)\" in keymap format {}\n",
                    format
                );
                latch_on_press = false;
            }
            write_buf!(
                buf,
                "{}{}(modifiers={}{}{}{}{}{}){}",
                prefix,
                type_,
                args,
                if action.type_ != ACTION_TYPE_MOD_LOCK && (action.flags & ACTION_LOCK_CLEAR) != 0 {
                    ",clearLocks"
                } else {
                    ""
                },
                if action.type_ != ACTION_TYPE_MOD_LOCK
                    && (action.flags & ACTION_LATCH_TO_LOCK) != 0
                {
                    ",latchToLock"
                } else {
                    ""
                },
                if action.type_ == ACTION_TYPE_MOD_LOCK {
                    affect_lock_text(action.flags, false)
                } else {
                    ""
                },
                if unlock_on_press {
                    ",unlockOnPress"
                } else {
                    ""
                },
                if latch_on_press { ",latchOnPress" } else { "" },
                suffix
            );
        }

        ACTION_TYPE_GROUP_SET | ACTION_TYPE_GROUP_LATCH | ACTION_TYPE_GROUP_LOCK => {
            let absolute = action.flags & ACTION_ABSOLUTE_SWITCH != 0;
            if action.group.group.unsigned_abs() < max_groups + (!absolute) as u32 {
                let mut lock_on_release = action.type_ == ACTION_TYPE_GROUP_LOCK
                    && (action.flags & ACTION_LOCK_ON_RELEASE) != 0;
                if lock_on_release && !isGroupLockOnReleaseSupported(format) {
                    log_err!(
                        keymap.ctx,
                        XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT,
                        "Cannot use \"GroupLock(lockOnRelease=true)\" in keymap format {}\n",
                        format
                    );
                    lock_on_release = false;
                }
                write_buf!(
                    buf,
                    "{}{}(group={}{}{}{}{}){}",
                    prefix,
                    type_,
                    if !absolute && action.group.group > 0 {
                        "+"
                    } else {
                        ""
                    },
                    if absolute {
                        action.group.group.wrapping_add(1)
                    } else {
                        action.group.group
                    },
                    if action.type_ != ACTION_TYPE_GROUP_LOCK
                        && (action.flags & ACTION_LOCK_CLEAR) != 0
                    {
                        ",clearLocks"
                    } else {
                        ""
                    },
                    if action.type_ != ACTION_TYPE_GROUP_LOCK
                        && (action.flags & ACTION_LATCH_TO_LOCK) != 0
                    {
                        ",latchToLock"
                    } else {
                        ""
                    },
                    if lock_on_release {
                        ",lockOnRelease"
                    } else {
                        ""
                    },
                    suffix
                );
            } else {
                // Unsupported group index: degrade to VoidAction()
                write_void(buf);
            }
        }

        ACTION_TYPE_TERMINATE => {
            write_buf!(buf, "{}{}(){}", prefix, type_, suffix);
        }

        ACTION_TYPE_PTR_MOVE => {
            write_buf!(
                buf,
                "{}{}(x={}{},y={}{}{}){}",
                prefix,
                type_,
                if (action.flags & ACTION_ABSOLUTE_X) == 0 && action.ptr.x >= 0 {
                    "+"
                } else {
                    ""
                },
                action.ptr.x,
                if (action.flags & ACTION_ABSOLUTE_Y) == 0 && action.ptr.y >= 0 {
                    "+"
                } else {
                    ""
                },
                action.ptr.y,
                if action.flags & ACTION_ACCEL != 0 {
                    ""
                } else {
                    ",!accel"
                },
                suffix
            );
        }

        ACTION_TYPE_PTR_LOCK | ACTION_TYPE_PTR_BUTTON => {
            let args = if action.type_ == ACTION_TYPE_PTR_LOCK {
                Some(affect_lock_text(action.flags, true))
            } else {
                None
            };
            write_buf!(buf, "{}{}(button=", prefix, type_);
            if action.btn.button > 0 && action.btn.button <= 5 {
                write_buf!(buf, "{}", action.btn.button);
            } else {
                buf.push_str("default");
            }
            if action.btn.count != 0 {
                write_buf!(buf, ",count={}", action.btn.count);
            }
            if let Some(args) = args {
                write_buf!(buf, "{}", args);
            }
            write_buf!(buf, "){}", suffix);
        }

        ACTION_TYPE_PTR_DEFAULT => {
            write_buf!(buf, "{}{}(", prefix, type_);
            write_buf!(
                buf,
                "affect=button,button={}{}",
                if (action.flags & ACTION_ABSOLUTE_SWITCH) == 0 && action.dflt.value >= 0 {
                    "+"
                } else {
                    ""
                },
                action.dflt.value
            );
            write_buf!(buf, "){}", suffix);
        }

        ACTION_TYPE_SWITCH_VT => {
            write_buf!(
                buf,
                "{}{}(screen={}{},{}same){}",
                prefix,
                type_,
                if (action.flags & ACTION_ABSOLUTE_SWITCH) == 0 && action.screen.screen >= 0 {
                    "+"
                } else {
                    ""
                },
                action.screen.screen,
                if action.flags & ACTION_SAME_SCREEN != 0 {
                    ""
                } else {
                    "!"
                },
                suffix
            );
        }

        ACTION_TYPE_CTRL_SET | ACTION_TYPE_CTRL_LOCK => {
            write_buf!(
                buf,
                "{}{}(controls={}{}){}",
                prefix,
                type_,
                ControlMaskText(&keymap.ctx, action.ctrls.ctrls),
                if action.type_ == ACTION_TYPE_CTRL_LOCK {
                    affect_lock_text(action.flags, false)
                } else {
                    ""
                },
                suffix
            );
        }

        ACTION_TYPE_NONE => {
            write_buf!(buf, "{}NoAction(){}", prefix, suffix);
        }

        ACTION_TYPE_VOID => write_void(buf),

        _ => {
            // Unsupported legacy actions should have degraded to NoAction
            let d = &action.priv_.data;
            write_buf!(
                buf,
                "{}{}(type=0x{:02x},data[0]=0x{:02x},data[1]=0x{:02x},data[2]=0x{:02x},data[3]=0x{:02x},data[4]=0x{:02x},data[5]=0x{:02x},data[6]=0x{:02x}){}",
                prefix,
                type_,
                action.type_,
                d[0],
                d[1],
                d[2],
                d[3],
                d[4],
                d[5],
                d[6],
                suffix
            );
        }
    }
}

fn void_action() -> Action {
    Action {
        type_: ACTION_TYPE_VOID,
        ..Default::default()
    }
}

fn write_actions(
    keymap: &Keymap,
    format: KeymapFormat,
    max_groups: LayoutIndex,
    buf: &mut String,
    key: &Key,
    group: LayoutIndex,
) {
    let no_action = Action {
        type_: ACTION_TYPE_NONE,
        ..Default::default()
    };
    let void_actions = [void_action()];

    for level in 0..XkbKeyNumLevels(keymap, key, group) {
        if level != 0 {
            buf.push_str(", ");
        }

        let mut actions = xkb_keymap_key_get_actions_by_level(keymap, Some(key), group, level);

        if actions.len() > 1 && format < XKB_KEYMAP_FORMAT_TEXT_V2 {
            // V1: Degrade multiple actions to VoidAction()
            actions = &void_actions;
            log_err!(
                keymap.ctx,
                XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT,
                "Cannot serialize multiple actions per level in keymap format {}; degrade to VoidAction()\n",
                format
            );
        }

        let mut buf2 = String::new();
        match actions.len() {
            0 => {
                write_action(
                    keymap, format, max_groups, &mut buf2, &no_action, None, None,
                );
            }
            1 => {
                write_action(
                    keymap,
                    format,
                    max_groups,
                    &mut buf2,
                    &actions[0],
                    None,
                    None,
                );
            }
            _ => {
                buf2.push_str("{ ");
                for (k, act) in actions.iter().enumerate() {
                    if k != 0 {
                        buf2.push_str(", ");
                    }
                    let old_size = buf2.len();
                    write_action(keymap, format, max_groups, &mut buf2, act, None, None);
                    // Check if padding is necessary
                    if buf2.len() >= old_size + ACTION_PADDING {
                        continue;
                    }
                    // Compute and write padding, then write the action again
                    let padding = old_size + ACTION_PADDING - buf2.len();
                    buf2.truncate(old_size);
                    write_buf!(buf2, "{:>width$}", "", width = padding);
                    write_action(keymap, format, max_groups, &mut buf2, act, None, None);
                }
                buf2.push_str(" }");
            }
        }
        write_buf!(buf, "{:>width$}", buf2, width = ACTION_PADDING);
    }
}

fn write_compat(
    keymap: &Keymap,
    format: KeymapFormat,
    max_groups: LayoutIndex,
    drop_unused: bool,
    pretty: bool,
    buf: &mut String,
) {
    match &keymap.compat_section_name {
        Some(name) => {
            write_buf!(buf, "xkb_compatibility \"{}\" {{\n", name);
        }
        None => buf.push_str("xkb_compatibility {\n"),
    }

    write_vmods(keymap, format, buf);

    buf.push_str("\tinterpret.useModMapMods= AnyLevel;\n");
    buf.push_str("\tinterpret.repeat= False;\n");

    // xkbcomp requires at least one interpret entry.
    let dflt = [default_interpret()];
    let sym_interprets: &[SymInterpret] = if keymap.sym_interprets.is_empty() {
        &dflt
    } else {
        &keymap.sym_interprets
    };

    let void_actions = [void_action()];
    for si in sym_interprets {
        if !si.required && drop_unused {
            continue;
        }

        if pretty || si.sym == 0 {
            write_buf!(
                buf,
                "\tinterpret {}+{}({}) {{",
                if si.sym != 0 {
                    KeysymText(&keymap.ctx, si.sym)
                } else {
                    "Any".to_owned()
                },
                SIMatchText(si.match_).unwrap_or("(null)"),
                ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, si.mods)
            );
        } else {
            write_buf!(
                buf,
                "\tinterpret 0x{:x}+{}({}) {{",
                si.sym,
                SIMatchText(si.match_).unwrap_or("(null)"),
                ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, si.mods)
            );
        }

        let mut has_explicit_properties = false;

        if si.virtual_mod != XKB_MOD_INVALID {
            write_buf!(
                buf,
                "\n\t\tvirtualModifier= {};",
                ModIndexText(&keymap.ctx, &keymap.mods, si.virtual_mod)
                    .as_deref()
                    .unwrap_or("(null)")
            );
            has_explicit_properties = true;
        }

        if si.level_one_only {
            buf.push_str("\n\t\tuseModMapMods=level1;");
            has_explicit_properties = true;
        }

        if si.repeat {
            buf.push_str("\n\t\trepeat= True;");
            has_explicit_properties = true;
        }

        let none = Action::default();
        let mut action: &Action = &none;
        let mut action_count = si.actions.len();
        if action_count <= 1 {
            if let Some(a) = si.actions.first() {
                action = a;
            }
        } else if format < XKB_KEYMAP_FORMAT_TEXT_V2 {
            // V1: Degrade multiple actions to VoidAction()
            action = &void_actions[0];
            action_count = 1;
            log_err!(
                keymap.ctx,
                XKB_ERROR_INCOMPATIBLE_KEYMAP_TEXT_FORMAT,
                "Cannot serialize multiple actions per level in keymap format {}; degrade to VoidAction()\n",
                format
            );
        }

        if action_count > 1 {
            buf.push_str("\n\t\taction= {");
            const SUFFIX: &str = ", ";
            for a in &si.actions {
                write_action(keymap, format, max_groups, buf, a, Some(""), Some(SUFFIX));
            }
            buf.truncate(buf.len() - SUFFIX.len()); // trailing comma
            buf.push_str("};");
            has_explicit_properties = true;
        } else if action_count == 1 {
            write_action(
                keymap,
                format,
                max_groups,
                buf,
                action,
                Some("\n\t\taction= "),
                Some(";"),
            );
            has_explicit_properties = true;
        }
        buf.push_str(if has_explicit_properties {
            "\n\t};\n"
        } else {
            // Empty interpret is a syntax error in xkbcomp, so
            // use a dummy entry
            "\n\t\taction= NoAction();\n\t};\n"
        });
    }

    for led in xkb_leds_foreach(keymap) {
        if led.which_groups != 0
            || led.groups != 0
            || led.which_mods != 0
            || led.mods.mods != 0
            || led.ctrls != 0
        {
            write_led_map(keymap, buf, led);
        }
    }

    buf.push_str("};\n\n");
}

fn write_keysyms(
    keymap: &Keymap,
    buf: &mut String,
    key: &Key,
    group: LayoutIndex,
    pretty: bool,
    show_actions: bool,
) {
    let padding = if pretty {
        if show_actions {
            ACTION_PADDING
        } else {
            SYMBOL_PADDING
        }
    } else {
        0
    };
    for level in 0..XkbKeyNumLevels(keymap, key, group) {
        if level != 0 {
            buf.push_str(", ");
        }

        let no_symbol = [XKB_KEY_NoSymbol];
        let mut syms: &[Keysym] = key.groups[group as usize]
            .levels
            .get(level as usize)
            .map(level_syms)
            .unwrap_or(&[]);

        if syms.is_empty() {
            syms = &no_symbol;
        }

        // NOTE: Use `NoSymbol` even without pretty output, for compatibility
        // with xkbcomp and libxkbcommon < 1.12

        if syms.len() == 1 {
            if pretty || syms[0] == XKB_KEY_NoSymbol {
                write_buf!(
                    buf,
                    "{:>width$}",
                    KeysymText(&keymap.ctx, syms[0]),
                    width = padding
                );
            } else {
                write_buf!(buf, "0x{:x}", syms[0]);
            }
        } else if pretty {
            let mut buf2 = String::from("{ ");
            for (s, &sym) in syms.iter().enumerate() {
                if s != 0 {
                    buf2.push_str(", ");
                }
                write_buf!(
                    buf2,
                    "{:>width$}",
                    KeysymText(&keymap.ctx, sym),
                    width = if show_actions { padding } else { 0 }
                );
            }
            buf2.push_str(" }");
            write_buf!(buf, "{:>width$}", buf2, width = padding);
        } else {
            buf.push('{');
            for (s, &sym) in syms.iter().enumerate() {
                if s != 0 {
                    buf.push(',');
                }
                if sym == XKB_KEY_NoSymbol {
                    buf.push_str("NoSymbol");
                } else {
                    write_buf!(buf, "0x{:x}", sym);
                }
            }
            buf.push('}');
        }
    }
}

fn write_key(
    keymap: &Keymap,
    format: KeymapFormat,
    max_groups: LayoutIndex,
    pretty: bool,
    buf: &mut String,
    key: &Key,
) {
    let mut simple = true;
    let num_groups = key.num_groups().min(max_groups);

    if pretty {
        write_buf!(buf, "\tkey {:<20} {{", KeyNameText(&keymap.ctx, key.name));
    } else {
        write_buf!(buf, "\tkey {} {{", KeyNameText(&keymap.ctx, key.name));
    }

    if key.explicit & EXPLICIT_TYPES != 0 {
        simple = false;

        let multi_type =
            (1..num_groups).any(|g| key.groups[g as usize].type_ != key.groups[0].type_);

        if multi_type {
            for group in 0..num_groups {
                if !key.groups[group as usize].explicit_type {
                    continue;
                }

                let type_ = &keymap.types[key.groups[group as usize].type_];
                write_buf!(buf, "\n\t\ttype[{}]= ", group + 1);
                check_write_string_literal(buf, &atom_str(keymap, type_.name));
                buf.push(',');
            }
        } else {
            let type_ = &keymap.types[key.groups[0].type_];
            buf.push_str("\n\t\ttype= ");
            check_write_string_literal(buf, &atom_str(keymap, type_.name));
            buf.push(',');
        }
    }

    // NOTE: we use key->explicit and not key->group[i].explicit_actions, in
    // order to have X11 and the previous versions of libxkbcommon (without this
    // group property) parse the keymap as intended, by setting explicitly for
    // this key all actions in all groups.
    //
    // One side effect is that no interpretation will be run on this key anymore,
    // so we may have to set some extra fields explicitly: repeat, virtualMods.
    let show_actions = key.explicit & EXPLICIT_INTERP != 0;

    // If we show actions, interprets are not going to be used to set this
    // field, so make it explicit.
    if (key.explicit & EXPLICIT_REPEAT) != 0 || show_actions {
        if key.repeats {
            buf.push_str("\n\t\trepeat= Yes,");
        } else {
            buf.push_str("\n\t\trepeat= No,");
        }
    }

    // If we show actions, interprets are not going to be used to set this
    // field, so make it explicit.
    if (key.explicit & EXPLICIT_VMODMAP) != 0 || (show_actions && key.vmodmap != 0) {
        write_buf!(
            buf,
            "\n\t\tvirtualMods= {},",
            ModMaskText(&keymap.ctx, MOD_BOTH, &keymap.mods, key.vmodmap)
        );
    }

    match key.out_of_range_group_action {
        RANGE_SATURATE => buf.push_str("\n\t\tgroupsClamp,"),
        // TODO: Fallback or warning if condition fails?
        RANGE_REDIRECT if key.out_of_range_group_number < num_groups => {
            write_buf!(
                buf,
                "\n\t\tgroupsRedirect= {},",
                key.out_of_range_group_number + 1
            );
        }
        _ => {}
    }

    if num_groups > 1 || show_actions {
        simple = false;
    }

    if simple {
        let only_symbols = key.explicit == EXPLICIT_SYMBOLS;
        if num_groups == 0 {
            // Remove trailing comma
            if buf.ends_with(',') {
                buf.pop();
            }
        } else {
            if !only_symbols {
                buf.push_str("\n\t");
            }
            buf.push_str("\t[ ");
            write_keysyms(keymap, buf, key, 0, pretty, false);
            buf.push_str(" ]");
        }
        buf.push_str(if only_symbols { " };\n" } else { "\n\t};\n" });
    } else {
        for group in 0..num_groups {
            if group != 0 {
                buf.push(',');
            }
            write_buf!(buf, "\n\t\tsymbols[{}]= [ ", group + 1);
            write_keysyms(keymap, buf, key, group, pretty, show_actions);
            buf.push_str(" ]");
            if show_actions {
                write_buf!(buf, ",\n\t\tactions[{}]= [ ", group + 1);
                write_actions(keymap, format, max_groups, buf, key, group);
                buf.push_str(" ]");
            }
        }
        buf.push_str("\n\t};\n");
    }
}

fn write_symbols(
    keymap: &Keymap,
    format: KeymapFormat,
    max_groups: LayoutIndex,
    pretty: bool,
    buf: &mut String,
) {
    match &keymap.symbols_section_name {
        Some(name) => {
            write_buf!(buf, "xkb_symbols \"{}\" {{\n", name);
        }
        None => buf.push_str("xkb_symbols {\n"),
    }

    let num_group_names = keymap.group_names.len().min(max_groups as usize);
    let mut has_group_names = false;
    for group in 0..num_group_names {
        if keymap.group_names[group] != 0 {
            write_buf!(buf, "\tname[{}]=", group + 1);
            check_write_string_literal(buf, &atom_str(keymap, keymap.group_names[group]));
            buf.push_str(";\n");
            has_group_names = true;
        }
    }
    if has_group_names {
        buf.push('\n');
    }

    for key in xkb_keys_foreach(keymap) {
        // Skip keys with no explicit values
        if key.explicit != 0 {
            write_key(keymap, format, max_groups, pretty, buf, key);
        }
    }

    for (i, m) in xkb_rmods_enumerate(&keymap.mods) {
        let mut had_any = false;
        for key in xkb_keys_foreach(keymap) {
            if key.modmap & (1u32 << i) != 0 {
                if !had_any {
                    write_buf!(buf, "\tmodifier_map {} {{ ", atom_str(keymap, m.name));
                }
                write_buf!(
                    buf,
                    "{}{}",
                    if had_any { ", " } else { "" },
                    KeyNameText(&keymap.ctx, key.name)
                );
                had_any = true;
            }
        }
        if had_any {
            buf.push_str(" };\n");
        }
    }

    buf.push_str("};\n\n");
}

fn write_keymap(
    keymap: &Keymap,
    format: KeymapFormat,
    flags: KeymapSerializeFlags,
    buf: &mut String,
) -> bool {
    let max_groups = format_max_groups(format);
    if keymap.num_groups > max_groups {
        log_err!(
            keymap.ctx,
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            "Cannot serialize {} groups in keymap format {}: maximum is {}; discarding unsupported groups\n",
            keymap.num_groups,
            format,
            max_groups
        );
    }

    let pretty = flags & XKB_KEYMAP_SERIALIZE_PRETTY != 0;
    let drop_unused = flags & XKB_KEYMAP_SERIALIZE_KEEP_UNUSED == 0;

    buf.push_str("xkb_keymap {\n");
    write_keycodes(keymap, pretty, buf);
    write_types(keymap, format, drop_unused, buf);
    write_compat(keymap, format, max_groups, drop_unused, pretty, buf);
    write_symbols(keymap, format, max_groups, pretty, buf);
    buf.push_str("};\n");
    true
}

/// `text_v1_keymap_get_as_string`.
pub fn text_v1_keymap_get_as_string(
    keymap: &Keymap,
    format: KeymapFormat,
    flags: KeymapSerializeFlags,
) -> Option<String> {
    let mut buf = String::new();

    if !write_keymap(keymap, format, flags, &mut buf) {
        return None;
    }

    Some(buf)
}
