// Ported from libxkbcommon 1.13.2 (MIT):
//   src/keymap-compare.h
//   src/keymap-compare.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// Copyright © 2025 Pierre Le Marre <dev@wismill.eu>
//
// SPDX-License-Identifier: MIT
//
// PORT: `enum xkb_keymap_compare_property` is a `u32` alias with the upstream constant names.
// PORT: a missing atom text prints as "(null)", like glibc's `%s` of a NULL pointer.
// PORT: upstream quirks are kept as they are: the keys of the second keymap are read from the
// PORT: first one, and the max keycode mismatch message prints the min keycodes.
// PORT: the keysym count of a level is `level_num_syms` (the lower-case keysyms only).

//! Keymap comparison used by the tests.

use std::rc::Rc;

use crate::context::{Context, xkb_atom_text};
use crate::keymap::{KeyType, Keymap, Level};
use crate::keymap_priv::action_equal;
use crate::messages_codes::XKB_LOG_MESSAGE_NO_ID;
use crate::state::level_num_syms;
use crate::utils::streq_null;
use crate::xkbcommon::xkbcommon::{Keycode, LayoutIndex, LevelIndex};

/// Keymap properties to compare in `xkb_keymap_compare()`.
///
/// The level of detail should be adjusted to the need.
pub type KeymapCompareProperty = u32;
pub const XKB_KEYMAP_CMP_MODS: KeymapCompareProperty = 1 << 0;
pub const XKB_KEYMAP_CMP_LEDS: KeymapCompareProperty = 1 << 1;
pub const XKB_KEYMAP_CMP_TYPES: KeymapCompareProperty = 1 << 2;
// TODO: compat entries
pub const XKB_KEYMAP_CMP_KEYCODES: KeymapCompareProperty = 1 << 3;
pub const XKB_KEYMAP_CMP_SYMBOLS: KeymapCompareProperty = 1 << 4;
pub const XKB_KEYMAP_CMP_ALL: KeymapCompareProperty = XKB_KEYMAP_CMP_MODS
    | XKB_KEYMAP_CMP_LEDS
    | XKB_KEYMAP_CMP_TYPES
    | XKB_KEYMAP_CMP_KEYCODES
    | XKB_KEYMAP_CMP_SYMBOLS;
// TODO: add interprets to next
pub const XKB_KEYMAP_CMP_POSSIBLY_DROPPED: KeymapCompareProperty = XKB_KEYMAP_CMP_TYPES;

// NOTE: these keymap comparison utilities are pretty basic and require that
//       items have the *same order* in the compared keymaps.

// TODO: enable to relax the order on some items, such as: aliases, etc.

/// The text of an atom of a keymap's context.
fn atom_text(keymap: &Keymap, atom: crate::atom::Atom) -> Option<Rc<str>> {
    xkb_atom_text(&keymap.ctx, atom)
}

/// `%s` of a possibly missing string.
fn s(text: &Option<Rc<str>>) -> &str {
    text.as_deref().unwrap_or("(null)")
}

fn keymap_compare_mods(ctx: &Context, keymap1: &Keymap, keymap2: &Keymap) -> bool {
    let mut identical = true;
    // Check that the keymaps have the same virtual modifiers

    // Check common modifiers
    let mod_max = keymap1.mods.num_mods.min(keymap2.mods.num_mods);
    for mod_ in 0..mod_max {
        let mod1 = &keymap1.mods.mods[mod_ as usize];
        let mod2 = &keymap2.mods.mods[mod_ as usize];
        // NOTE: cannot compare atoms: keymaps may use different contexts
        let name1 = atom_text(keymap1, mod1.name);
        let name2 = atom_text(keymap2, mod2.name);
        if !streq_null(name1.as_deref(), name2.as_deref()) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Modifier #{} names do not match: \"{}\" != \"{}\"\n",
                mod_,
                s(&name1),
                s(&name2)
            );
            identical = false;
        }
        if mod1.type_ != mod2.type_ {
            // Unlikely, only for completeness
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Modifier #{} types do not match: {} != {}\n",
                mod_,
                mod1.type_,
                mod2.type_
            );
            identical = false;
        }
        if mod1.mapping != mod2.mapping {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Modifier #{} mappings do not match: {:#x} != {:#x}\n",
                mod_,
                mod1.mapping,
                mod2.mapping
            );
            identical = false;
        }
    }

    // Check non-common modifiers
    if keymap1.mods.num_mods != keymap2.mods.num_mods {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Modifiers counts do not match: {} != {}\n",
            keymap1.mods.num_mods,
            keymap2.mods.num_mods
        );
        identical = false;
    }

    identical
}

fn keymap_compare_keycodes(ctx: &Context, keymap1: &Keymap, keymap2: &Keymap) -> bool {
    let mut identical = true;

    // Check keycode range
    if keymap1.num_keys() != keymap2.num_keys() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Keycodes counts do not match: {} != {}\n",
            keymap1.num_keys(),
            keymap2.num_keys()
        );
        identical = false;
    }
    if keymap1.min_key_code != keymap2.min_key_code {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Min keycodes do not match: {} != {}\n",
            keymap1.min_key_code,
            keymap2.min_key_code
        );
        identical = false;
    }
    if keymap1.max_key_code != keymap2.max_key_code {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Low keycodes counts do not match: {} != {}\n",
            keymap1.num_keys_low,
            keymap2.num_keys_low
        );
        identical = false;
    }
    if keymap1.max_key_code != keymap2.max_key_code {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Max keycodes do not match: {} != {}\n",
            keymap1.min_key_code,
            keymap2.min_key_code
        );
        identical = false;
    }

    // Check common keys
    let k_max = keymap1.keys.len().min(keymap2.keys.len());
    for k in 0..k_max {
        let key1 = &keymap1.keys[k];
        // PORT: upstream reads both keys from keymap1
        let key2 = &keymap1.keys[k];
        if key1.keycode != key2.keycode {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key #{} keycodes do not match: {:x} != {:x}\n",
                k,
                key1.keycode,
                key2.keycode
            );
            identical = false;
            // It does not make sense to compare further properties
            continue;
        }

        let kc = key1.keycode;

        // NOTE: cannot compare atoms: keymaps may use different contexts
        let name1 = atom_text(keymap1, key1.name);
        let name2 = atom_text(keymap1, key2.name);
        if !streq_null(name1.as_deref(), name2.as_deref()) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x} names do not match: \"{}\" != \"{}\"\n",
                kc,
                s(&name1),
                s(&name2)
            );
            identical = false;
        }
    }

    // Check common aliases
    let a_max = keymap1.key_aliases.len().min(keymap2.key_aliases.len());
    for a in 0..a_max {
        let entry1 = &keymap1.key_aliases[a];
        let entry2 = &keymap2.key_aliases[a];

        // NOTE: cannot compare atoms: keymaps may use different contexts
        let alias1 = atom_text(keymap1, entry1.alias);
        let alias2 = atom_text(keymap2, entry2.alias);
        if !streq_null(alias1.as_deref(), alias2.as_deref()) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Alias #{} names do not match: \"{}\" != \"{}\"\n",
                a,
                s(&alias1),
                s(&alias2)
            );
            identical = false;
        }

        let real1 = atom_text(keymap1, entry1.real);
        let real2 = atom_text(keymap2, entry2.real);
        if !streq_null(real1.as_deref(), real2.as_deref()) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Alias #{} \"{}\" target do not match: \"{}\" != \"{}\"\n",
                a,
                s(&alias1),
                s(&real1),
                s(&real2)
            );
            identical = false;
        }
    }
    if keymap1.key_aliases.len() != keymap2.key_aliases.len() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Aliases count do not match: {} != {}\n",
            keymap1.key_aliases.len(),
            keymap2.key_aliases.len()
        );
        identical = false;
    }

    identical
}

fn keymap_compare_leds(ctx: &Context, keymap1: &Keymap, keymap2: &Keymap) -> bool {
    let mut identical = true;

    // Check common LEDs
    let led_max = keymap1.num_leds.min(keymap2.num_leds);
    for led in 0..led_max {
        let led1 = &keymap1.leds[led as usize];
        let led2 = &keymap2.leds[led as usize];

        // NOTE: cannot compare atoms: keymaps may use different contexts
        let name1 = atom_text(keymap1, led1.name);
        let name2 = atom_text(keymap2, led2.name);
        if !streq_null(name1.as_deref(), name2.as_deref()) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "LED #{} names do not match: \"{}\" != \"{}\"\n",
                led,
                s(&name1),
                s(&name2)
            );
            identical = false;
        }

        if led1.which_groups != led2.which_groups {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "LED #{} \"{}\" `which_groups` do not match: {:#x} != {:#x}\n",
                led,
                s(&name1),
                led1.which_groups,
                led2.which_groups
            );
            identical = false;
        }

        if led1.groups != led2.groups {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "LED #{} \"{}\" `groups` do not match: {:#x} != {:#x}\n",
                led,
                s(&name1),
                led1.groups,
                led2.groups
            );
            identical = false;
        }

        if led1.which_mods != led2.which_mods {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "LED #{} \"{}\" `which_mods` do not match: {:#x} != {:#x}\n",
                led,
                s(&name1),
                led1.which_mods,
                led2.which_mods
            );
            identical = false;
        }

        if led1.mods.mods != led2.mods.mods {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "LED #{} \"{}\" `mods` do not match: {:#x} != {:#x}\n",
                led,
                s(&name1),
                led1.mods.mods,
                led2.mods.mods
            );
            identical = false;
        }

        if led1.ctrls != led2.ctrls {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "LED #{} \"{}\" `ctrls` do not match: {:#x} != {:#x}\n",
                led,
                s(&name1),
                led1.ctrls,
                led2.ctrls
            );
            identical = false;
        }
    }

    if keymap1.num_leds != keymap2.num_leds {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "LEDs count do not match: {} != {}\n",
            keymap1.num_leds,
            keymap2.num_leds
        );
        identical = false;
    }

    identical
}

fn compare_types(
    ctx: &Context,
    keymap1: &Keymap,
    keymap2: &Keymap,
    type1: &KeyType,
    type2: &KeyType,
) -> bool {
    let mut identical = true;

    // NOTE: cannot compare atoms: keymaps may use different contexts
    let name1 = atom_text(keymap1, type1.name);
    let name2 = atom_text(keymap2, type2.name);
    if !streq_null(name1.as_deref(), name2.as_deref()) {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key type names do not match: \"{}\" != \"{}\"\n",
            s(&name1),
            s(&name2)
        );
        identical = false;
    }

    // From here we will use the name of `type1` as the reference

    if type1.mods.mods != type2.mods.mods {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key type \"{}\" mods do not match: {:#x} != {:#x}\n",
            s(&name1),
            type1.mods.mods,
            type2.mods.mods
        );
        // No point to check further properties
        return false;
    }

    if type1.num_levels != type2.num_levels {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key type \"{}\" levels count do not match: {} != {}\n",
            s(&name1),
            type1.num_levels,
            type2.num_levels
        );
        // No point to check further properties
        return false;
    }

    if type1.level_names.len() != type2.level_names.len() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key type \"{}\" level names count do not match: {} != {}\n",
            s(&name1),
            type1.level_names.len(),
            type2.level_names.len()
        );
        identical = false;
    } else {
        for l in 0..type1.level_names.len() {
            // NOTE: cannot compare atoms: keymaps may use different contexts
            let lname1 = atom_text(keymap1, type1.level_names[l]);
            let lname2 = atom_text(keymap2, type2.level_names[l]);
            if !streq_null(lname1.as_deref(), lname2.as_deref()) {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Key type \"{}\" level #{} names do not match: \"{}\" != \"{}\"\n",
                    s(&name1),
                    l,
                    s(&lname1),
                    s(&lname2)
                );
                identical = false;
            }
        }
    }

    if type1.entries.len() != type2.entries.len() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key type \"{}\" entries count do not match: {} != {}\n",
            s(&name1),
            type1.entries.len(),
            type2.entries.len()
        );
        identical = false;
    } else {
        for e in 0..type1.entries.len() {
            let entry1 = &type1.entries[e];
            let entry2 = &type2.entries[e];
            if entry1.level != entry2.level {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Key type \"{}\" entry #{} levels do not match: {} != {}\n",
                    s(&name1),
                    e,
                    entry1.level,
                    entry2.level
                );
                identical = false;
            }
            if entry1.mods.mods != entry2.mods.mods {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Key type \"{}\" entry #{} mods do not match: {:#x} != {:#x}\n",
                    s(&name1),
                    e,
                    entry1.mods.mods,
                    entry2.mods.mods
                );
                identical = false;
            }
            if entry1.preserve.mods != entry2.preserve.mods {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Key type \"{}\" entry #{} preserve do not match: {:#x} != {:#x}\n",
                    s(&name1),
                    e,
                    entry1.preserve.mods,
                    entry2.preserve.mods
                );
                identical = false;
            }
        }
    }

    identical
}

fn keymap_compare_types(ctx: &Context, keymap1: &Keymap, keymap2: &Keymap) -> bool {
    let mut identical = true;

    // Compare common types
    let t_max = keymap1.types.len().min(keymap2.types.len());
    for t in 0..t_max {
        identical =
            compare_types(ctx, keymap1, keymap2, &keymap1.types[t], &keymap2.types[t]) && identical;
    }

    if keymap1.types.len() != keymap2.types.len() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key types counts do not match: {} != {}\n",
            keymap1.types.len(),
            keymap2.types.len()
        );
        identical = false;
    }

    identical
}

/// The keysyms to compare of a level: the lower-case ones.
fn level_syms(level: &Level) -> &[crate::xkbcommon::xkbcommon::Keysym] {
    &level.syms[..level_num_syms(level)]
}

#[allow(clippy::too_many_arguments)]
fn compare_groups(
    ctx: &Context,
    keymap1: &Keymap,
    keymap2: &Keymap,
    group2_keymap: &Keymap,
    kc: Keycode,
    g: LayoutIndex,
    group1: &crate::keymap::Group,
    group2: &crate::keymap::Group,
) -> bool {
    let type1 = &keymap1.types[group1.type_];
    // PORT: `group->type` points into the keymap that owns the group; with the upstream quirk
    // PORT: above, `group2` belongs to keymap1.
    let type2 = &group2_keymap.types[group2.type_];
    // TODO: repeatedly compare the same key types is inefficient!!
    if !compare_types(ctx, keymap1, keymap2, type1, type2) {
        let name1 = atom_text(keymap1, type1.name);
        let name2 = atom_text(keymap2, type2.name);
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Key {:#x}/group {} types do not match: \"{}\" != \"{}\"\n",
            kc,
            g,
            s(&name1),
            s(&name2)
        );
        // No relevant to compare groups with different types
        return false;
    }
    debug_assert!(type1.num_levels == type2.num_levels);

    let mut identical = true;
    for l in 0..type1.num_levels as usize {
        let level1 = &group1.levels[l];
        let level2 = &group2.levels[l];
        let l: LevelIndex = l as LevelIndex;

        // Keysyms
        let (syms1, syms2) = (level_syms(level1), level_syms(level2));
        if syms1.len() != syms2.len() {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x}/group {}/level {} keysyms count do not match: {} != {}\n",
                kc,
                g,
                l,
                syms1.len(),
                syms2.len()
            );
            identical = false;
        } else if syms1.len() > 1 {
            for k in 0..syms1.len() {
                if syms1[k] == syms2[k] {
                    continue;
                }
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Key {:#x}/group {}/level {} keysyms #{} do not match: {:#x} != {:#x}\n",
                    kc,
                    g,
                    l,
                    k,
                    syms1[k],
                    syms2[k]
                );
                identical = false;
            }
        } else if syms1.first() != syms2.first() {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x}/group {}/level {} keysyms do not match: {:#x} != {:#x}\n",
                kc,
                g,
                l,
                syms1.first().copied().unwrap_or(0),
                syms2.first().copied().unwrap_or(0)
            );
            identical = false;
        }

        // Actions
        if level1.actions.len() != level2.actions.len() {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x}/group {}/level {} actions count do not match: {} != {}\n",
                kc,
                g,
                l,
                level1.actions.len(),
                level2.actions.len()
            );
            identical = false;
        } else if level1.actions.len() > 1 {
            for a in 0..level1.actions.len() {
                if action_equal(&level1.actions[a], &level2.actions[a]) {
                    continue;
                }
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Key {:#x}/group {}/level {} actions #{} do not match\n",
                    kc,
                    g,
                    l,
                    a
                );
                identical = false;
            }
        } else if level1.actions.len() == 1 && !action_equal(&level1.actions[0], &level2.actions[0])
        {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x}/group {}/level {} actions do not match\n",
                kc,
                g,
                l
            );
            identical = false;
        }
    }
    identical
}

fn keymap_compare_symbols(ctx: &Context, keymap1: &Keymap, keymap2: &Keymap) -> bool {
    let mut identical = true;

    // Check groups
    if keymap1.num_groups != keymap2.num_groups {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Group counts do not match: {} != {}\n",
            keymap1.num_groups,
            keymap2.num_groups
        );
        identical = false;
    }

    if keymap1.group_names.len() != keymap2.group_names.len() {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Group name counts do not match: {} != {}\n",
            keymap1.group_names.len(),
            keymap2.group_names.len()
        );
        identical = false;
    } else {
        for g in 0..keymap1.group_names.len() {
            // NOTE: cannot compare atoms: keymaps may use different contexts
            let name1 = atom_text(keymap1, keymap1.group_names[g]);
            let name2 = atom_text(keymap2, keymap2.group_names[g]);
            if !streq_null(name1.as_deref(), name2.as_deref()) {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Group #{} names do not match: \"{}\" != \"{}\"\n",
                    g,
                    s(&name1),
                    s(&name2)
                );
                identical = false;
            }
        }
    }

    // Check common keycodes
    let k_max = keymap1.keys.len().min(keymap2.keys.len());
    for k in 0..k_max {
        let key1 = &keymap1.keys[k];
        // PORT: upstream reads both keys from keymap1
        let key2 = &keymap1.keys[k];
        if key1.keycode != key2.keycode {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key #{} keycodes do not match: {:x} != {:x}\n",
                k,
                key1.keycode,
                key2.keycode
            );
            identical = false;
            // It does not make sense to compare further properties
            continue;
        }

        let kc = key1.keycode;

        // NOTE: key name checked in `compare_keycodes()`

        if key1.modmap != key2.modmap {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x} modmap do not match: {:#x} != {:#x}\n",
                kc,
                key1.modmap,
                key2.modmap
            );
            identical = false;
        }
        if key1.vmodmap != key2.vmodmap {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x} vmodmap do not match: {:#x} != {:#x}\n",
                kc,
                key1.vmodmap,
                key2.vmodmap
            );
            identical = false;
        }
        if key1.repeats != key2.repeats {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x} repeats do not match: {} != {}\n",
                kc,
                i32::from(key1.repeats),
                i32::from(key2.repeats)
            );
            identical = false;
        }
        if key1.out_of_range_group_action != key2.out_of_range_group_action
            || key1.out_of_range_group_number != key2.out_of_range_group_number
        {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x} out-of-range do not match: {} != {} or {} != {}\n",
                kc,
                key1.out_of_range_group_action,
                key2.out_of_range_group_action,
                key1.out_of_range_group_number,
                key2.out_of_range_group_number
            );
            identical = false;
        }
        if key1.num_groups() != key2.num_groups() {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {:#x} groups counts do not match: {} != {}\n",
                kc,
                key1.num_groups(),
                key2.num_groups()
            );
            identical = false;
        }
        let g_max = key1.num_groups().min(key2.num_groups());
        for g in 0..g_max {
            identical = compare_groups(
                ctx,
                keymap1,
                keymap2,
                keymap1,
                kc,
                g,
                &key1.groups[g as usize],
                &key2.groups[g as usize],
            ) && identical;
        }
    }

    identical
}

/// Compare two keymaps.
///
/// This is primarily aimed for testing if two keymaps compiled from different
/// sources have the same properties.
///
/// Return `true` if the properties to compare are identical, `false` otherwise.
pub fn xkb_keymap_compare(
    ctx: &Context,
    keymap1: &Keymap,
    keymap2: &Keymap,
    properties: KeymapCompareProperty,
) -> bool {
    let mut identical = true;

    if properties & XKB_KEYMAP_CMP_MODS != 0 {
        identical = keymap_compare_mods(ctx, keymap1, keymap2) && identical;
    }

    if properties & XKB_KEYMAP_CMP_TYPES != 0 {
        identical = keymap_compare_types(ctx, keymap1, keymap2) && identical;
    }

    if properties & XKB_KEYMAP_CMP_LEDS != 0 {
        identical = keymap_compare_leds(ctx, keymap1, keymap2) && identical;
    }

    if properties & XKB_KEYMAP_CMP_KEYCODES != 0 {
        identical = keymap_compare_keycodes(ctx, keymap1, keymap2) && identical;
    }

    if properties & XKB_KEYMAP_CMP_SYMBOLS != 0 {
        identical = keymap_compare_symbols(ctx, keymap1, keymap2) && identical;
    }

    identical
}
