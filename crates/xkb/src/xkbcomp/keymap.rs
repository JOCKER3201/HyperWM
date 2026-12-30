// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/keymap.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: keys are addressed by index so that the interpretation lookup (shared borrow of the
// PORT: keymap) and the key update (mutable borrow) do not overlap; interpretations are
// PORT: referenced by index, `None` standing for `&default_interpret`.
// PORT: the key alias list is built in a new Vec instead of reusing the key name LUT memory;
// PORT: the LUT (only used during compilation) is released afterwards in every case.

//! Compilation of a whole keymap from its sections.

use crate::keymap::*;
use crate::messages_codes::*;
use crate::state::mod_mask_get_effective;
use crate::text::{KeyNameText, KeysymText};
use crate::xkbcommon::xkbcommon::{
    LayoutIndex, LevelIndex, ModMask, XKB_KEYMAP_FORMAT_TEXT_V2, XKB_MOD_INVALID,
};
use crate::xkbcommon::xkbcommon_keysyms::{XKB_KEY_NoSymbol, XKB_KEY_VoidSymbol};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::xkb_file_type_to_string;
use crate::xkbcomp::compat::CompileCompatMap;
use crate::xkbcomp::keycodes::CompileKeycodes;
use crate::xkbcomp::symbols::{CompileSymbols, level_syms};
use crate::xkbcomp::types::CompileKeyTypes;
use crate::xkbcomp::xkbcomp::safe_map_name;

fn has_unbound_vmods(keymap: &Keymap, mask: ModMask) -> bool {
    for (k, m) in xkb_vmods_enumerate(&keymap.mods) {
        if (mask & (1u32 << k)) != 0 && m.mapping == 0 {
            return true;
        }
    }
    false
}

#[allow(non_snake_case)]
#[inline]
fn ComputeEffectiveMask(keymap: &Keymap, mods: &mut Mods) {
    // Since we accept numeric values for the vmod mask in the keymap, we may
    // have extra bits set that encode no real/virtual modifier. Keep them
    // unchanged for consistency.
    let unknown_mods = !(((1u64 << keymap.mods.num_mods) - 1) as ModMask);
    mods.mask = mod_mask_get_effective(keymap, mods.mods) | (mods.mods & unknown_mods);
}

#[allow(non_snake_case)]
fn UpdateActionMods(keymap: &Keymap, act: &mut Action, modmap: ModMask) {
    match act.type_ {
        ACTION_TYPE_MOD_SET | ACTION_TYPE_MOD_LATCH | ACTION_TYPE_MOD_LOCK => {
            if act.flags & ACTION_MODS_LOOKUP_MODMAP != 0 {
                act.mods.mods.mods = modmap;
            }
            ComputeEffectiveMask(keymap, &mut act.mods.mods);
        }
        _ => {}
    }
}

/// `default_interpret`.
pub fn default_interpret() -> SymInterpret {
    SymInterpret {
        // Keysym unused for when applying interpretation, but used as a default
        // entry when dumping the keymap
        sym: XKB_KEY_VoidSymbol,
        repeat: true,
        match_: MATCH_ANY_OR_NONE,
        mods: 0,
        virtual_mod: XKB_MOD_INVALID,
        level_one_only: false,
        required: false,
        actions: Vec::new(),
    }
}

/// `FindInterpForKey`: the matching interpretations, by index (`None` is the default one).
#[allow(non_snake_case)]
fn FindInterpForKey(
    keymap: &Keymap,
    key: &Key,
    group: LayoutIndex,
    level: LevelIndex,
    interprets: &mut Vec<Option<usize>>,
) -> bool {
    // PORT: the level is read directly (group and level are in range) so that the upper-case
    // PORT: keysyms stored after the keysyms are skipped.
    let syms = key.groups[group as usize]
        .levels
        .get(level as usize)
        .map(level_syms)
        .unwrap_or(&[]);
    if syms.is_empty() {
        return false;
    }

    // There may be multiple matchings interprets; we should always return
    // the most specific. Here we rely on compat.c to set up the
    // sym_interprets array from the most specific to the least specific,
    // such that when we find a match we return immediately.
    for (s, &sym) in syms.iter().enumerate() {
        let mut found = false;
        let mut matched: Option<usize> = None;
        'interps: for (i, interp) in keymap.sym_interprets.iter().enumerate() {
            found = false;

            if interp.sym != sym && interp.sym != XKB_KEY_NoSymbol {
                continue;
            }

            let mods = if interp.level_one_only && level != 0 {
                0
            } else {
                key.modmap
            };

            found = match interp.match_ {
                MATCH_NONE => interp.mods & mods == 0,
                MATCH_ANY_OR_NONE => mods == 0 || (interp.mods & mods) != 0,
                MATCH_ANY => interp.mods & mods != 0,
                MATCH_ALL => (interp.mods & mods) == interp.mods,
                MATCH_EXACTLY => interp.mods == mods,
                _ => false,
            };

            if found && i > 0 && interp.sym == XKB_KEY_NoSymbol {
                // For an interpretation matching Any keysym, we may get the
                // same interpretation for multiple keysyms. This may result in
                // unwanted duplicate actions. So set this interpretation only
                // if no previous keysym was matched with this interpret at this
                // level, else set the default interpretation.
                if interprets.contains(&Some(i)) {
                    found = false;
                    log_warn!(
                        keymap.ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "Repeated interpretation ignored for keysym #{} \"{}\" at level {}/group {} on key {}.\n",
                        s + 1,
                        KeysymText(&keymap.ctx, sym),
                        level + 1,
                        group + 1,
                        KeyNameText(&keymap.ctx, key.name)
                    );
                    break 'interps;
                }
            }
            if found {
                matched = Some(i);
                break;
            }
        }
        if found {
            interprets.push(matched);
        } else {
            interprets.push(None);
        }
    }
    true
}

#[allow(non_snake_case)]
fn ApplyInterpsToKey(keymap: &mut Keymap, key_idx: usize) -> bool {
    let mut vmodmap: ModMask = 0;
    let mut interprets: Vec<Option<usize>> = Vec::new();
    let mut actions: Vec<Action> = Vec::new();
    let dflt = default_interpret();

    let num_groups = keymap.keys[key_idx].num_groups();
    for group in 0..num_groups {
        // Skip any interpretation for this group if it has explicit actions
        if keymap.keys[key_idx].groups[group as usize].explicit_actions {
            continue;
        }

        let num_levels = XkbKeyNumLevels(keymap, &keymap.keys[key_idx], group);
        for level in 0..num_levels {
            interprets.clear();

            let found =
                FindInterpForKey(keymap, &keymap.keys[key_idx], group, level, &mut interprets);
            if !found {
                continue;
            }

            for interp_idx in &interprets {
                if let Some(i) = interp_idx {
                    keymap.sym_interprets[*i].required = true;
                }
                let interp = match interp_idx {
                    Some(i) => &keymap.sym_interprets[*i],
                    None => &dflt,
                };
                let key = &keymap.keys[key_idx];
                // Infer default key behaviours from the base level.
                let set_repeats = group == 0
                    && level == 0
                    && (key.explicit & EXPLICIT_REPEAT) == 0
                    && interp.repeat;

                if ((group == 0 && level == 0) || !interp.level_one_only)
                    && interp.virtual_mod != XKB_MOD_INVALID
                {
                    vmodmap |= 1u32 << interp.virtual_mod;
                }

                actions.extend_from_slice(&interp.actions);
                if set_repeats {
                    keymap.keys[key_idx].repeats = true;
                }
            }

            // Copy the actions
            if actions.len() > MAX_ACTIONS_PER_LEVEL as usize {
                log_warn!(
                    keymap.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Could not append interpret actions to key {}: maximum is {}, got: {}. Dropping excessive actions\n",
                    KeyNameText(&keymap.ctx, keymap.keys[key_idx].name),
                    MAX_ACTIONS_PER_LEVEL,
                    actions.len()
                );
                actions.truncate(MAX_ACTIONS_PER_LEVEL as usize);
            }
            keymap.keys[key_idx].groups[group as usize].levels[level as usize].actions =
                std::mem::take(&mut actions);
        }
    }

    let key = &mut keymap.keys[key_idx];
    if key.explicit & EXPLICIT_VMODMAP == 0 {
        key.vmodmap = vmodmap;
    }

    true
}

#[inline]
fn is_mod_action(action: &Action) -> bool {
    matches!(
        action.type_,
        ACTION_TYPE_MOD_SET | ACTION_TYPE_MOD_LATCH | ACTION_TYPE_MOD_LOCK
    )
}

#[inline]
fn is_group_action(action: &Action) -> bool {
    matches!(
        action.type_,
        ACTION_TYPE_GROUP_SET | ACTION_TYPE_GROUP_LATCH | ACTION_TYPE_GROUP_LOCK
    )
}

#[allow(non_snake_case)]
fn CheckMultipleActionsCategories(keymap: &mut Keymap, key_idx: usize) {
    let num_groups = keymap.keys[key_idx].num_groups();
    for g in 0..num_groups {
        let num_levels = XkbKeyNumLevels(keymap, &keymap.keys[key_idx], g);
        for l in 0..num_levels {
            let key_name = keymap.keys[key_idx].name;
            let n = keymap.keys[key_idx].groups[g as usize].levels[l as usize]
                .actions
                .len();
            if n <= 1 {
                continue;
            }
            for i in 0..n {
                let action1 = keymap.keys[key_idx].groups[g as usize].levels[l as usize].actions[i];
                let mod_action = is_mod_action(&action1);
                let group_action = is_group_action(&action1);
                if !(mod_action || group_action) {
                    continue;
                }
                for j in i + 1..n {
                    let action2 =
                        keymap.keys[key_idx].groups[g as usize].levels[l as usize].actions[j];
                    if (mod_action && is_mod_action(&action2))
                        || (group_action && is_group_action(&action2))
                    {
                        log_err!(
                            keymap.ctx,
                            XKB_LOG_MESSAGE_NO_ID,
                            "Cannot use multiple {} actions in the same level. Action #{} for key {} in group {}/level {} ignored.\n",
                            if mod_action { "modifiers" } else { "group" },
                            j + 1,
                            KeyNameText(&keymap.ctx, key_name),
                            g + 1,
                            l + 1
                        );
                        keymap.keys[key_idx].groups[g as usize].levels[l as usize].actions[j]
                            .type_ = ACTION_TYPE_NONE;
                    }
                }
            }
        }
    }
}

#[allow(non_snake_case)]
fn UpdateDerivedKeymapFields(keymap: &mut Keymap) -> bool {
    // Create the key alias list
    let mut aliases = Vec::new();
    for (alias, entry) in keymap.key_names.iter().enumerate() {
        if entry.is_alias && entry.found {
            aliases.push(KeyAlias {
                alias: alias as u32,
                real: entry.real,
            });
        }
    }
    keymap.key_aliases = aliases;
    keymap.key_names = Vec::new();

    // Find all the interprets for the key and bind them to actions,
    // which will also update the vmodmap.
    let first = xkb_keys_first_index(keymap);
    for key_idx in first..keymap.keys.len() {
        if !ApplyInterpsToKey(keymap, key_idx) {
            return false;
        }
        CheckMultipleActionsCategories(keymap, key_idx);
    }

    // Update keymap->mods, the virtual -> real mod mapping.
    for key_idx in first..keymap.keys.len() {
        let (vmodmap, modmap) = (keymap.keys[key_idx].vmodmap, keymap.keys[key_idx].modmap);
        let end = (keymap.mods.num_mods as usize).max(_XKB_MOD_INDEX_NUM_ENTRIES as usize);
        for idx in _XKB_MOD_INDEX_NUM_ENTRIES as usize..end {
            if vmodmap & (1u32 << idx) != 0 {
                keymap.mods.mods[idx].mapping |= modmap;
            }
        }
    }

    let vmods_end = (keymap.mods.num_mods as usize).max(_XKB_MOD_INDEX_NUM_ENTRIES as usize);
    if keymap.format >= XKB_KEYMAP_FORMAT_TEXT_V2 {
        // XKB extension: canonical virtual modifiers (incompatible with X11)
        //
        // Virtual modifiers that are not mapped, map to their canonical
        // encoding, i.e. themselves.
        //
        // This excludes:
        // - Modifiers mapped *explicitly*: e.g. `virtual_modifiers M = 0x1;`.
        // - Modifiers mapped *implicitly* via vmodmap/modifier_map, i.e. the
        //   usual X11 way used in xkeyboard-config.
        for idx in _XKB_MOD_INDEX_NUM_ENTRIES as usize..vmods_end {
            let mask: ModMask = 1u32 << idx;
            if keymap.mods.mods[idx].mapping == 0 && (keymap.mods.explicit_vmods & mask) == 0 {
                keymap.mods.mods[idx].mapping = mask;
                // Make the mapping explicit, so that it is interoperable
                // without relying on the implementation-specific virtual
                // modifiers indices.
                keymap.mods.explicit_vmods |= mask;
            }
        }
    }

    // Update the canonical modifiers state mask
    let mut extra_canonical_mods: ModMask = 0;
    for (_, m) in xkb_vmods_enumerate(&keymap.mods) {
        extra_canonical_mods |= m.mapping;
    }
    keymap.canonical_state_mask |= extra_canonical_mods;

    // Now update the level masks for all the types to reflect the vmods.
    let mut types = std::mem::take(&mut keymap.types);
    for type_ in &mut types {
        ComputeEffectiveMask(keymap, &mut type_.mods);

        for entry in &mut type_.entries {
            if has_unbound_vmods(keymap, entry.mods.mods) {
                // Map entries which specify unbound virtual modifiers are not
                // considered (see the XKB protocol, section “Determining the
                // KeySym Associated with a Key Event”).
                //
                // Deactivate entry by zeroing its mod mask and skipping further
                // processing.
                //
                // See also: `entry_is_active`.
                entry.mods.mask = 0;
                continue;
            }
            ComputeEffectiveMask(keymap, &mut entry.mods);
            ComputeEffectiveMask(keymap, &mut entry.preserve);
        }
    }
    keymap.types = types;

    // Update action modifiers.
    let mut keys = std::mem::take(&mut keymap.keys);
    for key in keys.iter_mut().skip(first) {
        let modmap = key.modmap;
        for i in 0..key.groups.len() {
            let num_levels = keymap.types[key.groups[i].type_].num_levels as usize;
            for level in key.groups[i].levels.iter_mut().take(num_levels) {
                for act in &mut level.actions {
                    UpdateActionMods(keymap, act, modmap);
                }
            }
        }
    }
    keymap.keys = keys;

    // Update vmod -> led maps.
    let mut leds = keymap.leds;
    for led in leds.iter_mut().take(keymap.num_leds as usize) {
        ComputeEffectiveMask(keymap, &mut led.mods);
    }
    keymap.leds = leds;

    // Find maximum number of groups out of all keys in the keymap.
    let max = xkb_keys_foreach(keymap)
        .iter()
        .map(|k| k.num_groups())
        .max()
        .unwrap_or(0);
    keymap.num_groups = keymap.num_groups.max(max);

    true
}

/// The index of the first key visited by `xkb_keys_foreach`.
fn xkb_keys_first_index(keymap: &Keymap) -> usize {
    keymap.keys.len() - xkb_keys_foreach(keymap).len()
}

type CompileFileFn = fn(Option<&XkbFile>, &mut Keymap) -> bool;

const COMPILE_FILE_FNS: [CompileFileFn; LAST_KEYMAP_FILE_TYPE as usize + 1] = [
    CompileKeycodes,
    CompileKeyTypes,
    CompileCompatMap,
    CompileSymbols,
];

#[allow(non_snake_case)]
pub fn CompileKeymap(file: &XkbFile, keymap: &mut Keymap) -> bool {
    let mut files: [Option<&XkbFile>; LAST_KEYMAP_FILE_TYPE as usize + 1] = [None; 4];
    let ctx = keymap.ctx.clone();

    // Collect section files and check for duplicates.
    for file in &file.files {
        if file.file_type > LAST_KEYMAP_FILE_TYPE {
            if file.file_type == FILE_TYPE_GEOMETRY {
                log_vrb!(
                    ctx,
                    XKB_LOG_VERBOSITY_BRIEF,
                    XKB_WARNING_UNSUPPORTED_GEOMETRY_SECTION,
                    "Geometry sections are not supported; ignoring\n"
                );
            } else {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Cannot define {} in a keymap file\n",
                    xkb_file_type_to_string(file.file_type)
                );
            }
            continue;
        }

        if files[file.file_type as usize].is_some() {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "More than one {} section in keymap file; All sections after the first ignored\n",
                xkb_file_type_to_string(file.file_type)
            );
            continue;
        }

        files[file.file_type as usize] = Some(file);
    }

    // Compile sections
    //
    // NOTE: Any component is optional.
    for type_ in FIRST_KEYMAP_FILE_TYPE..=LAST_KEYMAP_FILE_TYPE {
        match files[type_ as usize] {
            None => {
                log_dbg!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Component {} not provided in keymap\n",
                    xkb_file_type_to_string(type_)
                );
            }
            Some(f) => {
                log_dbg!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Compiling {} \"{}\"\n",
                    xkb_file_type_to_string(type_),
                    safe_map_name(f)
                );
            }
        }

        // Missing components are initialized with defaults
        let ok = COMPILE_FILE_FNS[type_ as usize](files[type_ as usize], keymap);
        if !ok {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Failed to compile {}\n",
                xkb_file_type_to_string(type_)
            );
            return false;
        }
    }

    UpdateDerivedKeymapFields(keymap)
}
