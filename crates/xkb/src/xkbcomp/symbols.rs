// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/symbols.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `SymbolsInfo::keymap` (a const keymap pointer used during parsing) is replaced by the
// PORT: data it is read for: a shared copy of the key name LUT, the format and the expected
// PORT: number of groups; the keymap is passed explicitly when copying into it.
// PORT: keys are addressed by index into `Keymap::keys` instead of pointers.
// PORT: a level's single/multiple keysym and action storage is always the vector; the
// PORT: upper-case keysyms of a multi-keysym level follow the lower-case ones (`has_upper`),
// PORT: as in the C array.

//! Compilation of the `xkb_symbols` section.

use std::rc::Rc;

use crate::atom::{Atom, XKB_ATOM_NONE};
use crate::context::{Context, xkb_atom_intern, xkb_atom_text, xkb_context_get_log_verbosity};
use crate::keymap::*;
use crate::keymap_priv::{
    XkbEscapeMapName, XkbLevelsSameActions, XkbLevelsSameSyms, XkbModNameToIndex,
};
use crate::keysym::{
    xkb_keysym_is_keypad, xkb_keysym_is_lower, xkb_keysym_is_upper_or_title, xkb_keysym_to_upper,
};
use crate::messages_codes::*;
use crate::text::{ActionTypeText, KeyNameText, KeysymText, LookupEntry, ModIndexText};
use crate::utils::{istreq, istreq_prefix};
use crate::xkbcommon::xkbcommon::{
    KeymapFormat, Keysym, LayoutIndex, LevelIndex, ModIndex, ModMask, XKB_LAYOUT_INVALID,
    XKB_MOD_INVALID,
};
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;
use crate::xkbcomp::action::{
    ActionsInfo, HandleActionDef, InitActionsInfo, SetDefaultActionField,
};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::stmt_type_str;
use crate::xkbcomp::expr::*;
use crate::xkbcomp::include::{ExceedsIncludeMaxDepth, ProcessIncludeFile};
use crate::xkbcomp::vmod::{HandleVModDef, InitVMods, MergeModSets};
use crate::xkbcomp::xkbcomp::{atext, safe_map_name};

/// `enum key_repeat`.
type KeyRepeat = u32;
const KEY_REPEAT_UNDEFINED: KeyRepeat = 0;
const KEY_REPEAT_YES: KeyRepeat = 1;
const KEY_REPEAT_NO: KeyRepeat = 2;

/// `enum group_field`.
type GroupField = u32;
const GROUP_FIELD_SYMS: GroupField = 1 << 0;
const GROUP_FIELD_ACTS: GroupField = 1 << 1;
const GROUP_FIELD_TYPE: GroupField = 1 << 2;

/// `enum key_field`.
type KeyField = u32;
const KEY_FIELD_REPEAT: KeyField = 1 << 0;
const KEY_FIELD_DEFAULT_TYPE: KeyField = 1 << 1;
const KEY_FIELD_GROUPINFO: KeyField = 1 << 2;
const KEY_FIELD_VMODMAP: KeyField = 1 << 3;

#[derive(Clone, Debug, Default)]
struct GroupInfo {
    defined: GroupField,
    levels: Vec<Level>,
    type_: Atom,
}

#[derive(Clone, Debug, Default)]
struct KeyInfo {
    defined: KeyField,
    merge: MergeMode,

    name: Atom,

    groups: Vec<GroupInfo>,

    repeat: KeyRepeat,
    vmodmap: ModMask,
    default_type: Atom,

    out_of_range_group_action: RangeExceedType,
    out_of_range_group_number: LayoutIndex,
}

/// The keysyms of a level, without the upper-case ones (`level->num_syms` entries).
pub fn level_syms(level: &Level) -> &[Keysym] {
    if level.has_upper && level.syms.len() > 1 {
        &level.syms[..level.syms.len() / 2]
    } else {
        &level.syms
    }
}

/// `s.sym` of a level with at most one keysym.
fn level_sym(level: &Level) -> Keysym {
    level.syms.first().copied().unwrap_or(XKB_KEY_NoSymbol)
}

/// `a.action.type` of a level with at most one action.
fn level_action_type(level: &Level) -> ActionType {
    level
        .actions
        .first()
        .map(|a| a.type_)
        .unwrap_or(ACTION_TYPE_NONE)
}

#[allow(non_snake_case)]
fn StealLevelInfo(into: &mut Level, from: &mut Level) {
    clear_level(into);
    into.syms = std::mem::take(&mut from.syms);
    into.actions = std::mem::take(&mut from.actions);
}

#[allow(non_snake_case)]
fn InitKeyInfo(ctx: &Context) -> KeyInfo {
    KeyInfo {
        name: xkb_atom_intern(ctx, "*"),
        out_of_range_group_action: RANGE_WRAP,
        ..Default::default()
    }
}

/// `ModMapEntry`.
#[derive(Clone, Copy, Debug)]
struct ModMapEntry {
    merge: MergeMode,
    have_symbol: bool,
    /// NOTE: Can also be XKB_MOD_NONE, meaning
    ///       “don’t add a modifier to the modmap”.
    modifier: ModIndex,
    /// `u.keyName`
    key_name: Atom,
    /// `u.keySym`
    key_sym: Keysym,
}

struct SymbolsInfo {
    /// e.g. pc+us+inet(evdev)
    name: Option<String>,
    error_count: i32,
    include_depth: u32,
    explicit_group: LayoutIndex,
    keys: Vec<KeyInfo>,
    default_key: KeyInfo,
    default_actions: ActionsInfo,
    group_names: Vec<Atom>,
    modmaps: Vec<ModMapEntry>,
    mods: ModSet,

    max_groups: LayoutIndex,
    ctx: Rc<Context>,
    /// Needed for AddKeySymbols (`keymap->key_names`).
    key_names: Rc<Vec<KeycodeMatch>>,
    /// `keymap->format`
    format: KeymapFormat,
    /// `keymap->num_groups`
    keymap_num_groups: LayoutIndex,
}

impl SymbolsInfo {
    /// `InitSymbolsInfo`.
    fn new(
        ctx: &Rc<Context>,
        key_names: &Rc<Vec<KeycodeMatch>>,
        format: KeymapFormat,
        keymap_num_groups: LayoutIndex,
        include_depth: u32,
        mods: &ModSet,
    ) -> Self {
        let mut info = Self {
            name: None,
            error_count: 0,
            include_depth,
            explicit_group: XKB_LAYOUT_INVALID,
            keys: Vec::new(),
            default_key: InitKeyInfo(ctx),
            default_actions: InitActionsInfo(),
            group_names: Vec::new(),
            modmaps: Vec::new(),
            mods: ModSet::default(),
            max_groups: format_max_groups(format),
            ctx: ctx.clone(),
            key_names: key_names.clone(),
            format,
            keymap_num_groups,
        };
        InitVMods(&mut info.mods, mods, include_depth > 0);
        info
    }

    fn child(&self, include_depth: u32, mods: &ModSet) -> Self {
        Self::new(
            &self.ctx,
            &self.key_names,
            self.format,
            self.keymap_num_groups,
            include_depth,
            mods,
        )
    }
}

#[allow(non_snake_case)]
fn KeyInfoText(info: &SymbolsInfo, keyi: &KeyInfo) -> String {
    KeyNameText(&info.ctx, keyi.name)
}

#[allow(non_snake_case, clippy::too_many_arguments)]
fn MergeGroups(
    info: &SymbolsInfo,
    into: &mut GroupInfo,
    from: &mut GroupInfo,
    clobber: bool,
    report: bool,
    group: LayoutIndex,
    key_name: Atom,
) -> bool {
    // First find the type of the merged group.
    if into.type_ != from.type_ {
        if from.type_ == XKB_ATOM_NONE {
            // it's empty for consistency with other comparisons
        } else if into.type_ == XKB_ATOM_NONE {
            into.type_ = from.type_;
        } else {
            let use_ = if clobber { from.type_ } else { into.type_ };
            let ignore = if clobber { into.type_ } else { from.type_ };

            if report {
                log_warn!(
                    info.ctx,
                    XKB_WARNING_CONFLICTING_KEY_TYPE_MERGING_GROUPS,
                    "Multiple definitions for group {} type of key {}; Using {}, ignoring {}\n",
                    group + 1,
                    KeyNameText(&info.ctx, key_name),
                    atext(&info.ctx, use_),
                    atext(&info.ctx, ignore)
                );
            }

            into.type_ = use_;
        }
    }
    into.defined |= from.defined & GROUP_FIELD_TYPE;

    // Now look at the levels.

    if from.levels.is_empty() {
        *from = GroupInfo::default();
        return true;
    }

    if into.levels.is_empty() {
        from.type_ = into.type_;
        *into = std::mem::take(from);
        return true;
    }

    // Merge the actions and syms.
    let levels_in_both = into.levels.len().min(from.levels.len());
    let mut from_keysyms_count = 0usize;
    let mut from_actions_count = 0usize;
    for i in 0..levels_in_both {
        let into_level = &mut into.levels[i];
        let from_level = &mut from.levels[i];

        let from_has_no_keysym = from_level.syms.is_empty();
        let from_has_no_action = from_level.actions.is_empty();
        if from_has_no_keysym && from_has_no_action {
            // Empty `from`: do nothing
            continue;
        }

        let into_has_no_keysym = into_level.syms.is_empty();
        let into_has_no_action = into_level.actions.is_empty();
        if into_has_no_keysym && into_has_no_action {
            // Empty `into`: use `from` keysyms and actions
            StealLevelInfo(into_level, from_level);
            from_keysyms_count += 1;
            from_actions_count += 1;
            continue;
        }

        // Possible level conflict

        // Handle keysyms
        if !XkbLevelsSameSyms(from_level, into_level) {
            // Incompatible keysyms
            if report && !(into_has_no_keysym || from_has_no_keysym) {
                log_warn!(
                    info.ctx,
                    XKB_WARNING_CONFLICTING_KEY_SYMBOL,
                    "Multiple symbols for level {}/group {} on key {}; Using {}, ignoring {}\n",
                    i + 1,
                    group + 1,
                    KeyNameText(&info.ctx, key_name),
                    if clobber { "from" } else { "to" },
                    if clobber { "to" } else { "from" }
                );
            }
            if from_has_no_keysym {
                // No keysym to copy
            } else if clobber {
                // Override: copy any defined keysym from `from`
                if from_level.syms.len() > 1 {
                    // Multiple keysyms: always replace, all syms are defined
                    into_level.syms = std::mem::take(&mut from_level.syms);
                    from_keysyms_count += 1;
                } else if level_sym(from_level) != XKB_KEY_NoSymbol {
                    // Single defined keysym
                    into_level.syms = vec![level_sym(from_level)];
                    from_keysyms_count += 1;
                }
            } else {
                // Augment: copy only the keysyms from `from` that are
                // undefined in `into`
                if into_level.syms.len() > 1 {
                    // Multiple keysyms: always ignore, all syms are defined
                } else if level_sym(into_level) == XKB_KEY_NoSymbol {
                    // Single undefined keysym
                    if from_level.syms.len() > 1 {
                        // Steal
                        into_level.syms = std::mem::take(&mut from_level.syms);
                    } else {
                        into_level.syms = vec![level_sym(from_level)];
                    }
                    from_keysyms_count += 1;
                }
            }
        }

        // Handle actions
        if !XkbLevelsSameActions(into_level, from_level) {
            // Incompatible actions
            if report && !(into_has_no_action || from_has_no_action) {
                if into_level.actions.len() > 1 {
                    log_warn!(
                        info.ctx,
                        XKB_WARNING_CONFLICTING_KEY_ACTION,
                        "Multiple actions for level {}/group {} on key {}; {}\n",
                        i + 1,
                        group + 1,
                        KeyNameText(&info.ctx, key_name),
                        if clobber {
                            "Using from, ignoring to"
                        } else {
                            "Using to, ignoring from"
                        }
                    );
                } else {
                    let (use_, ignore) = if clobber {
                        (level_action_type(from_level), level_action_type(into_level))
                    } else {
                        (level_action_type(into_level), level_action_type(from_level))
                    };

                    log_warn!(
                        info.ctx,
                        XKB_WARNING_CONFLICTING_KEY_ACTION,
                        "Multiple actions for level {}/group {} on key {}; Using {}, ignoring {}\n",
                        i + 1,
                        group + 1,
                        KeyNameText(&info.ctx, key_name),
                        ActionTypeText(use_),
                        ActionTypeText(ignore)
                    );
                }
            }
            if from_has_no_action {
                // No action to copy
            } else if clobber {
                // Override: copy any defined action from `from`
                if from_level.actions.len() > 1 {
                    // Multiple actions: always replace, all syms are defined
                    into_level.actions = std::mem::take(&mut from_level.actions);
                    from_actions_count += 1;
                } else if level_action_type(from_level) != ACTION_TYPE_NONE {
                    // Single defined action
                    into_level.actions = vec![from_level.actions[0]];
                    from_actions_count += 1;
                }
            } else {
                // Augment: copy only the actions from `from` that are
                // undefined in `into`
                if into_level.actions.len() > 1 {
                    // Multiple keysyms: always ignore, all syms are defined
                } else if level_action_type(into_level) == ACTION_TYPE_NONE {
                    // Single undefined keysym
                    if from_level.actions.len() > 1 {
                        // Steal
                        into_level.actions = std::mem::take(&mut from_level.actions);
                    } else {
                        into_level.actions = vec![from_level.actions[0]];
                    }
                    from_actions_count += 1;
                }
            }
        }
    }
    // If @from has extra levels, get them as well.
    for level in from.levels.drain(levels_in_both..) {
        into.levels.push(level);
        from_keysyms_count += 1;
        from_actions_count += 1;
    }
    if from_keysyms_count > 0 {
        // Reset defined keysyms field if we used no keysym from `into`
        if from_keysyms_count == into.levels.len() {
            into.defined &= !GROUP_FIELD_SYMS;
        }
        into.defined |= from.defined & GROUP_FIELD_SYMS;
    }
    if from_actions_count > 0 {
        // Reset defined actions field if we used no action from `into`
        if from_actions_count == into.levels.len() {
            into.defined &= !GROUP_FIELD_ACTS;
        }
        into.defined |= from.defined & GROUP_FIELD_ACTS;
    }

    true
}

#[allow(non_snake_case)]
fn UseNewKeyField(
    field: KeyField,
    old: KeyField,
    new: KeyField,
    clobber: bool,
    report: bool,
    collide: &mut KeyField,
) -> bool {
    if old & field == 0 {
        return new & field != 0;
    }

    if new & field != 0 {
        if report {
            *collide |= field;
        }

        return clobber;
    }

    false
}

#[allow(non_snake_case)]
fn MergeKeys(info: &SymbolsInfo, into: &mut KeyInfo, from: &mut KeyInfo, same_file: bool) -> bool {
    let mut collide: KeyField = 0;
    let verbosity = xkb_context_get_log_verbosity(&info.ctx);
    let clobber = from.merge != MERGE_AUGMENT;
    let report = (same_file && verbosity > 0) || verbosity > 9;

    if from.merge == MERGE_REPLACE {
        *into = std::mem::replace(from, InitKeyInfo(&info.ctx));
        return true;
    }

    let groups_in_both = into.groups.len().min(from.groups.len());
    for i in 0..groups_in_both {
        let name = into.name;
        MergeGroups(
            info,
            &mut into.groups[i],
            &mut from.groups[i],
            clobber,
            report,
            i as LayoutIndex,
            name,
        );
    }
    // If @from has extra groups, just move them to @into.
    for i in groups_in_both..from.groups.len() {
        into.groups.push(std::mem::take(&mut from.groups[i]));
    }

    if UseNewKeyField(
        KEY_FIELD_VMODMAP,
        into.defined,
        from.defined,
        clobber,
        report,
        &mut collide,
    ) {
        into.vmodmap = from.vmodmap;
        into.defined |= KEY_FIELD_VMODMAP;
    }
    if UseNewKeyField(
        KEY_FIELD_REPEAT,
        into.defined,
        from.defined,
        clobber,
        report,
        &mut collide,
    ) {
        into.repeat = from.repeat;
        into.defined |= KEY_FIELD_REPEAT;
    }
    if UseNewKeyField(
        KEY_FIELD_DEFAULT_TYPE,
        into.defined,
        from.defined,
        clobber,
        report,
        &mut collide,
    ) {
        into.default_type = from.default_type;
        into.defined |= KEY_FIELD_DEFAULT_TYPE;
    }
    if UseNewKeyField(
        KEY_FIELD_GROUPINFO,
        into.defined,
        from.defined,
        clobber,
        report,
        &mut collide,
    ) {
        into.out_of_range_group_action = from.out_of_range_group_action;
        into.out_of_range_group_number = from.out_of_range_group_number;
        into.defined |= KEY_FIELD_GROUPINFO;
    }

    if collide != 0 {
        log_warn!(
            info.ctx,
            XKB_WARNING_CONFLICTING_KEY_FIELDS,
            "Symbol map for key {} redefined; Using {} definition for conflicting fields\n",
            KeyNameText(&info.ctx, into.name),
            if clobber { "first" } else { "last" }
        );
    }

    *from = InitKeyInfo(&info.ctx);
    true
}

/// `XkbKeyByName`: the index of the key in `keymap.keys`.
#[allow(non_snake_case)]
fn XkbKeyByName(key_names: &[KeycodeMatch], name: Atom, use_aliases: bool) -> Option<usize> {
    if (name as usize) < key_names.len() {
        let m = key_names[name as usize];
        if m.found {
            if !m.is_alias {
                return Some(m.index as usize);
            } else if use_aliases {
                return Some(key_names[m.real as usize].index as usize);
            }
        }
    }
    None
}

#[allow(non_snake_case)]
fn XkbResolveKeyAlias(key_names: &[KeycodeMatch], name: Atom) -> Atom {
    if (name as usize) < key_names.len() {
        let m = key_names[name as usize];
        if m.found && m.is_alias {
            return m.real;
        }
    }
    name
}

#[allow(non_snake_case)]
fn AddKeySymbols(info: &mut SymbolsInfo, keyi: &mut KeyInfo, same_file: bool) -> bool {
    // Don't keep aliases in the keys array; this guarantees that
    // searching for keys to merge with by straight comparison (see the
    // following loop) is enough, and we won't get multiple KeyInfo's
    // for the same key because of aliases.
    keyi.name = XkbResolveKeyAlias(&info.key_names, keyi.name);

    if let Some(i) = info.keys.iter().position(|iter| iter.name == keyi.name) {
        let mut into = std::mem::take(&mut info.keys[i]);
        let r = MergeKeys(info, &mut into, keyi, same_file);
        info.keys[i] = into;
        return r;
    }

    info.keys
        .push(std::mem::replace(keyi, InitKeyInfo(&info.ctx)));
    true
}

#[allow(non_snake_case)]
fn AddModMapEntry(info: &mut SymbolsInfo, new: &ModMapEntry) -> bool {
    let clobber = new.merge != MERGE_AUGMENT;

    for i in 0..info.modmaps.len() {
        let old = info.modmaps[i];

        if (new.have_symbol != old.have_symbol)
            || (new.have_symbol && new.key_sym != old.key_sym)
            || (!new.have_symbol && new.key_name != old.key_name)
        {
            continue;
        }

        if new.modifier == old.modifier {
            return true;
        }

        let use_ = if clobber { new.modifier } else { old.modifier };
        let ignore = if clobber { old.modifier } else { new.modifier };

        let use_txt = ModIndexText(&info.ctx, &info.mods, use_);
        let ignore_txt = ModIndexText(&info.ctx, &info.mods, ignore);
        if new.have_symbol {
            log_warn!(
                info.ctx,
                XKB_WARNING_CONFLICTING_MODMAP,
                "Symbol \"{}\" added to modifier map for multiple modifiers; Using {}, ignoring {}\n",
                KeysymText(&info.ctx, new.key_sym),
                use_txt.as_deref().unwrap_or("(null)"),
                ignore_txt.as_deref().unwrap_or("(null)")
            );
        } else {
            log_warn!(
                info.ctx,
                XKB_WARNING_CONFLICTING_MODMAP,
                "Key \"{}\" added to modifier map for multiple modifiers; Using {}, ignoring {}\n",
                KeyNameText(&info.ctx, new.key_name),
                use_txt.as_deref().unwrap_or("(null)"),
                ignore_txt.as_deref().unwrap_or("(null)")
            );
        }
        info.modmaps[i].modifier = use_;
        return true;
    }

    info.modmaps.push(*new);
    true
}

#[allow(non_snake_case)]
fn MergeIncludedSymbols(into: &mut SymbolsInfo, from: &mut SymbolsInfo, merge: MergeMode) {
    if from.error_count > 0 {
        into.error_count += from.error_count;
        return;
    }

    MergeModSets(&into.ctx, &mut into.mods, &from.mods, merge);

    if into.name.is_none() {
        into.name = from.name.take();
    }

    let group_names_in_both = into.group_names.len().min(from.group_names.len());
    for i in 0..group_names_in_both {
        if from.group_names[i] == XKB_ATOM_NONE {
            continue;
        }

        if merge == MERGE_AUGMENT && into.group_names[i] != XKB_ATOM_NONE {
            continue;
        }

        into.group_names[i] = from.group_names[i];
    }
    // If @from has more, get them as well.
    into.group_names
        .extend_from_slice(&from.group_names[group_names_in_both..]);

    if into.keys.is_empty() {
        into.keys = std::mem::take(&mut from.keys);
    } else {
        for keyi in &mut from.keys {
            keyi.merge = merge;
            if !AddKeySymbols(into, keyi, false) {
                into.error_count += 1;
            }
        }
    }

    if into.modmaps.is_empty() {
        into.modmaps = std::mem::take(&mut from.modmaps);
    } else {
        for mm in &mut from.modmaps {
            mm.merge = merge;
            if !AddModMapEntry(into, mm) {
                into.error_count += 1;
            }
        }
    }
}

/// `atoi`: leading whitespace, optional sign, decimal digits; 0 when there are none.
fn atoi(s: &str) -> i32 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for c in rest.bytes() {
        if !c.is_ascii_digit() {
            break;
        }
        v = v.wrapping_mul(10).wrapping_add((c - b'0') as i64);
    }
    (if neg { -v } else { v }) as i32
}

#[allow(non_snake_case)]
fn HandleIncludeSymbols(info: &mut SymbolsInfo, include: &IncludeStmt) -> bool {
    if ExceedsIncludeMaxDepth(&info.ctx, info.include_depth) {
        info.error_count += 10;
        return false;
    }

    let mut included = info.child(info.include_depth + 1, &info.mods);
    included.name = include.stmt.clone();

    let mut stmt = Some(include);
    while let Some(s) = stmt {
        let Some(file) = ProcessIncludeFile(&info.ctx, s, FILE_TYPE_SYMBOLS) else {
            info.error_count += 10;
            return false;
        };

        let mut next_incl = info.child(info.include_depth + 1, &included.mods);
        if let Some(modifier) = &s.modifier {
            next_incl.explicit_group = (atoi(modifier) as LayoutIndex).wrapping_sub(1);
            if next_incl.explicit_group >= info.max_groups {
                log_err!(
                    info.ctx,
                    XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
                    "Cannot set explicit group to {} - must be between 1..{}; Ignoring group number\n",
                    next_incl.explicit_group.wrapping_add(1),
                    info.max_groups
                );
                next_incl.explicit_group = info.explicit_group;
            }
        } else if info.keymap_num_groups != 0 && next_incl.include_depth == 1 {
            // If keymap is the result of RMLVO resolution and we are at the
            // first include depth, transform e.g. `pc` into `pc:1` in order to
            // force only one group per key using the explicit group.
            //
            // NOTE: X11’s xkbcomp does not apply this rule.
            next_incl.explicit_group = 0;
        } else {
            // The keymap was not generated from rules or this is not the first
            // level of include: take the parent’s explicit group.
            next_incl.explicit_group = info.explicit_group;
        }

        HandleSymbolsFile(&mut next_incl, &file);

        MergeIncludedSymbols(&mut included, &mut next_incl, s.merge);

        stmt = s.next_incl.as_deref();
    }

    MergeIncludedSymbols(info, &mut included, include.merge);

    info.error_count == 0
}

#[allow(non_snake_case)]
fn GetGroupIndex(
    info: &SymbolsInfo,
    keyi: &mut KeyInfo,
    array_ndx: Option<&ExprDef>,
    field: GroupField,
    ndx_rtrn: &mut LayoutIndex,
) -> bool {
    let name = if field == GROUP_FIELD_SYMS {
        "symbols"
    } else {
        "actions"
    };

    let Some(array_ndx) = array_ndx else {
        for (i, groupi) in keyi.groups.iter().enumerate() {
            if groupi.defined & field == 0 {
                *ndx_rtrn = i as LayoutIndex;
                return true;
            }
        }
        let i = keyi.groups.len() as LayoutIndex;

        if i >= info.max_groups {
            log_err!(
                info.ctx,
                XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
                "Too many groups of {} for key {} (max {}); Ignoring {} defined for extra groups\n",
                name,
                KeyInfoText(info, keyi),
                info.max_groups,
                name
            );
            return false;
        }

        keyi.groups.push(GroupInfo::default());
        *ndx_rtrn = keyi.groups.len() as LayoutIndex - 1;
        return true;
    };

    if !ExprResolveGroup(&info.ctx, info.max_groups, array_ndx, ndx_rtrn) {
        log_err!(
            info.ctx,
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            "Illegal group index for {} of key {}\nDefinition with non-integer array index ignored\n",
            name,
            KeyInfoText(info, keyi)
        );
        return false;
    }

    *ndx_rtrn -= 1;
    if *ndx_rtrn as usize >= keyi.groups.len() {
        keyi.groups
            .resize(*ndx_rtrn as usize + 1, GroupInfo::default());
    }

    true
}

/// The value list of a field: `value` and its siblings.
fn value_list<'v>(
    value: &'v ExprDef,
    value_next: &'v [ExprDef],
) -> impl Iterator<Item = &'v ExprDef> {
    std::iter::once(value).chain(value_next.iter())
}

#[allow(non_snake_case)]
fn AddSymbolsToKey(
    info: &SymbolsInfo,
    keyi: &mut KeyInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    value_next: &[ExprDef],
) -> bool {
    let mut ndx: LayoutIndex = 0;

    if !GetGroupIndex(info, keyi, array_ndx, GROUP_FIELD_SYMS, &mut ndx) {
        return false;
    }

    if matches!(value, ExprDef::EmptyList) {
        keyi.groups[ndx as usize].defined |= GROUP_FIELD_SYMS;
        return true;
    }

    if !matches!(value, ExprDef::KeysymList(_)) {
        log_err!(
            info.ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "Expected a list of symbols, found {}; Ignoring symbols for group {} of {}\n",
            stmt_type_str(value.stmt_type()),
            ndx + 1,
            KeyInfoText(info, keyi)
        );
        return false;
    }

    if keyi.groups[ndx as usize].defined & GROUP_FIELD_SYMS != 0 {
        log_err!(
            info.ctx,
            XKB_ERROR_CONFLICTING_KEY_SYMBOLS_ENTRY,
            "Symbols for key {}, group {} already defined; Ignoring duplicate definition\n",
            KeyInfoText(info, keyi),
            ndx + 1
        );
        return false;
    }

    let mut n_levels = 0usize;
    let mut non_empty_levels = 0usize;
    // Contrary to actions, keysyms are already parsed at this point so we drop
    // trailing symbols by not adding them in the first place.
    for keysym_list in value_list(value, value_next) {
        n_levels += 1;
        // Drop trailing NoSymbol
        if let ExprDef::KeysymList(syms) = keysym_list
            && !syms.is_empty()
        {
            non_empty_levels = n_levels;
        }
    }
    if non_empty_levels < n_levels {
        n_levels = non_empty_levels;
    }
    let key_text = KeyInfoText(info, keyi);
    let groupi = &mut keyi.groups[ndx as usize];
    if groupi.levels.len() < n_levels {
        groupi.levels.resize(n_levels, Level::default());
    }

    groupi.defined |= GROUP_FIELD_SYMS;

    for (level, keysym_list) in value_list(value, value_next).take(n_levels).enumerate() {
        let syms: &[Keysym] = match keysym_list {
            ExprDef::KeysymList(syms) => syms,
            _ => &[],
        };
        let leveli = &mut groupi.levels[level];

        if syms.len() > MAX_KEYSYMS_PER_LEVEL as usize {
            log_err!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {} has too many keysyms for group {}, level {}; expected max {}, got: {}\n",
                key_text,
                ndx + 1,
                level + 1,
                MAX_KEYSYMS_PER_LEVEL,
                syms.len()
            );
            return false;
        }

        leveli.syms = syms.to_vec();
    }

    true
}

#[allow(non_snake_case)]
fn AddActionsToKey(
    info: &SymbolsInfo,
    keyi: &mut KeyInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    value_next: &[ExprDef],
) -> bool {
    let mut ndx: LayoutIndex = 0;

    if !GetGroupIndex(info, keyi, array_ndx, GROUP_FIELD_ACTS, &mut ndx) {
        return false;
    }

    if matches!(value, ExprDef::EmptyList) {
        keyi.groups[ndx as usize].defined |= GROUP_FIELD_ACTS;
        return true;
    }

    if !matches!(value, ExprDef::ActionList(_)) {
        log_wsgo!(
            info.ctx,
            XKB_ERROR_INVALID_EXPRESSION_TYPE,
            "Bad expression type ({}) for action list value; Ignoring actions for group {} of {}\n",
            value.stmt_type(),
            ndx,
            KeyInfoText(info, keyi)
        );
        return false;
    }

    if keyi.groups[ndx as usize].defined & GROUP_FIELD_ACTS != 0 {
        log_wsgo!(
            info.ctx,
            XKB_WARNING_CONFLICTING_KEY_ACTION,
            "Actions for key {}, group {} already defined\n",
            KeyInfoText(info, keyi),
            ndx
        );
        return false;
    }

    // Contrary to keysyms with trailing `NoSymbol`, we cannot detect trailing
    // `NoAction()` now, because we need to parse the actions first. Jusr count
    // explicit actions for now.
    let n_levels = 1 + value_next.len();
    let key_text = KeyInfoText(info, keyi);
    let groupi = &mut keyi.groups[ndx as usize];
    if groupi.levels.len() < n_levels {
        groupi.levels.resize(n_levels, Level::default());
    }

    groupi.defined |= GROUP_FIELD_ACTS;

    let mut non_empty_levels = 0usize;
    for (level, action_list) in value_list(value, value_next).enumerate() {
        let acts: &[ExprDef] = match action_list {
            ExprDef::ActionList(acts) => acts,
            _ => &[],
        };
        let num_actions = acts.len();

        if num_actions > MAX_ACTIONS_PER_LEVEL as usize {
            log_err!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Key {} has too many actions for group {}, level {}; expected max {}, got: {}\n",
                key_text,
                ndx + 1,
                level + 1,
                MAX_ACTIONS_PER_LEVEL,
                num_actions
            );
            return false;
        }

        // Parse actions and add only defined actions
        let mut actions: Vec<Action> = Vec::new();
        for act in acts {
            let mut to_act = Action::default();
            if !HandleActionDef(
                &info.ctx,
                info.format,
                &info.default_actions,
                &info.mods,
                act,
                &mut to_act,
            ) {
                log_err!(
                    info.ctx,
                    XKB_ERROR_INVALID_VALUE,
                    "Illegal action definition for {}; Action for group {}/level {} ignored\n",
                    key_text,
                    ndx + 1,
                    level + 1
                );
                // Ensure action type is reset
                to_act.type_ = ACTION_TYPE_NONE;
            }
            if to_act.type_ == ACTION_TYPE_NONE {
                // Drop action
            } else {
                actions.push(to_act);
            }
        }
        actions.shrink_to_fit();
        let leveli = &mut groupi.levels[level];
        leveli.actions = actions;

        // Check trailing `NoAction()`, but count as empty level only if there
        // is no corresponding keysym.
        if !leveli.actions.is_empty() || !leveli.syms.is_empty() {
            non_empty_levels = level + 1;
        }
    }

    if non_empty_levels < n_levels {
        // Drop trailing `NoAction()`.
        // No need to clear dropped levels: there are no keysyms nor actions
        groupi.levels.truncate(non_empty_levels);
        groupi.levels.shrink_to_fit();
    }

    true
}

const fn e(name: &'static str, value: u32) -> LookupEntry {
    LookupEntry { name, value }
}

static REPEAT_ENTRIES: &[LookupEntry] = &[
    e("true", KEY_REPEAT_YES),
    e("yes", KEY_REPEAT_YES),
    e("on", KEY_REPEAT_YES),
    e("false", KEY_REPEAT_NO),
    e("no", KEY_REPEAT_NO),
    e("off", KEY_REPEAT_NO),
    e("default", KEY_REPEAT_UNDEFINED),
];

#[allow(non_snake_case)]
fn SetSymbolsField(
    info: &SymbolsInfo,
    keyi: &mut KeyInfo,
    field: &str,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    value_next: &[ExprDef],
) -> bool {
    if istreq(field, "type") {
        let mut ndx: LayoutIndex = 0;
        let mut val = XKB_ATOM_NONE;

        if !ExprResolveString(&info.ctx, value, &mut val) {
            log_err!(
                info.ctx,
                XKB_ERROR_WRONG_FIELD_TYPE,
                "The type field of a key symbol map must be a string; Ignoring illegal type definition\n"
            );
            return false;
        }

        match array_ndx {
            None => {
                keyi.default_type = val;
                keyi.defined |= KEY_FIELD_DEFAULT_TYPE;
            }
            Some(array_ndx) => {
                if !ExprResolveGroup(&info.ctx, info.max_groups, array_ndx, &mut ndx) {
                    log_err!(
                        info.ctx,
                        XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
                        "Illegal group index for type of key {}; Definition with non-integer array index ignored\n",
                        KeyInfoText(info, keyi)
                    );
                    return false;
                }
                ndx -= 1;
                if ndx as usize >= keyi.groups.len() {
                    keyi.groups.resize(ndx as usize + 1, GroupInfo::default());
                }
                keyi.groups[ndx as usize].type_ = val;
                keyi.groups[ndx as usize].defined |= GROUP_FIELD_TYPE;
            }
        }
    } else if istreq(field, "symbols") {
        return AddSymbolsToKey(info, keyi, array_ndx, value, value_next);
    } else if istreq(field, "actions") {
        return AddActionsToKey(info, keyi, array_ndx, value, value_next);
    } else if istreq(field, "vmods")
        || istreq(field, "virtualmods")
        || istreq(field, "virtualmodifiers")
    {
        let mut mask: ModMask = 0;

        if !ExprResolveModMask(&info.ctx, value, MOD_VIRT, &info.mods, &mut mask) {
            log_err!(
                info.ctx,
                XKB_ERROR_UNSUPPORTED_MODIFIER_MASK,
                "Expected a virtual modifier mask, found {}; Ignoring virtual modifiers definition for key {}\n",
                stmt_type_str(value.stmt_type()),
                KeyInfoText(info, keyi)
            );
            return false;
        }

        keyi.vmodmap = mask;
        keyi.defined |= KEY_FIELD_VMODMAP;
    } else if istreq(field, "locking") || istreq(field, "lock") || istreq(field, "locks") {
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Key behaviors not supported; Ignoring locking specification for key {}\n",
            KeyInfoText(info, keyi)
        );
    } else if istreq(field, "radiogroup")
        || istreq(field, "permanentradiogroup")
        || istreq(field, "allownone")
    {
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Radio groups not supported; Ignoring radio group specification for key {}\n",
            KeyInfoText(info, keyi)
        );
    } else if istreq_prefix("overlay", field) || istreq_prefix("permanentoverlay", field) {
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Overlays not supported; Ignoring overlay specification for key {}\n",
            KeyInfoText(info, keyi)
        );
    } else if istreq(field, "repeating") || istreq(field, "repeats") || istreq(field, "repeat") {
        let mut val: u32 = 0;

        if !ExprResolveEnum(&info.ctx, value, &mut val, REPEAT_ENTRIES) {
            log_err!(
                info.ctx,
                XKB_ERROR_INVALID_VALUE,
                "Illegal repeat setting for {}; Non-boolean repeat setting ignored\n",
                KeyInfoText(info, keyi)
            );
            return false;
        }

        keyi.repeat = val;
        keyi.defined |= KEY_FIELD_REPEAT;
    } else if istreq(field, "groupswrap") || istreq(field, "wrapgroups") {
        let mut set = false;

        if !ExprResolveBoolean(&info.ctx, value, &mut set) {
            log_err!(
                info.ctx,
                XKB_ERROR_INVALID_VALUE,
                "Illegal groupsWrap setting for {}; Non-boolean value ignored\n",
                KeyInfoText(info, keyi)
            );
            return false;
        }

        keyi.out_of_range_group_action = if set { RANGE_WRAP } else { RANGE_SATURATE };
        keyi.defined |= KEY_FIELD_GROUPINFO;
    } else if istreq(field, "groupsclamp") || istreq(field, "clampgroups") {
        let mut set = false;

        if !ExprResolveBoolean(&info.ctx, value, &mut set) {
            log_err!(
                info.ctx,
                XKB_ERROR_INVALID_VALUE,
                "Illegal groupsClamp setting for {}; Non-boolean value ignored\n",
                KeyInfoText(info, keyi)
            );
            return false;
        }

        keyi.out_of_range_group_action = if set { RANGE_SATURATE } else { RANGE_WRAP };
        keyi.defined |= KEY_FIELD_GROUPINFO;
    } else if istreq(field, "groupsredirect") || istreq(field, "redirectgroups") {
        let mut grp: LayoutIndex = 0;

        if !ExprResolveGroup(&info.ctx, info.max_groups, value, &mut grp) {
            log_err!(
                info.ctx,
                XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
                "Illegal group index for redirect of key {}; Definition with non-integer group ignored\n",
                KeyInfoText(info, keyi)
            );
            return false;
        }

        keyi.out_of_range_group_action = RANGE_REDIRECT;
        keyi.out_of_range_group_number = grp - 1;
        keyi.defined |= KEY_FIELD_GROUPINFO;
    } else {
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_FIELD,
            "Unknown field \"{}\" in a symbol interpretation; Definition ignored\n",
            field
        );
        return false;
    }

    true
}

#[allow(non_snake_case, clippy::needless_late_init)]
fn SetGroupName(
    info: &mut SymbolsInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
    merge: MergeMode,
) -> bool {
    let Some(array_ndx) = array_ndx else {
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_MISSING_SYMBOLS_GROUP_NAME_INDEX,
            "You must specify an index when specifying a group name; Group name definition without array subscript ignored\n"
        );
        return false;
    };

    let mut group: LayoutIndex = 0;
    if !ExprResolveGroup(&info.ctx, info.max_groups, array_ndx, &mut group) {
        log_err!(
            info.ctx,
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            "Illegal index in group name definition; Definition with non-integer array index ignored\n"
        );
        return false;
    }

    let mut name = XKB_ATOM_NONE;
    if !ExprResolveString(&info.ctx, value, &mut name) {
        log_err!(
            info.ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "Group name must be a string; Illegal name for group {} ignored\n",
            group
        );
        return false;
    }

    let group_to_use: LayoutIndex;
    if info.explicit_group == XKB_LAYOUT_INVALID {
        group_to_use = group - 1;
    } else if group - 1 == 0 {
        group_to_use = info.explicit_group;
    } else {
        log_warn!(
            info.ctx,
            XKB_WARNING_NON_BASE_GROUP_NAME,
            "An explicit group was specified for the '{}' map, but it provides a name for a group other than Group1 ({}); Ignoring group name '{}'\n",
            info.name.as_deref().unwrap_or("(null)"),
            group,
            atext(&info.ctx, name)
        );
        return false;
    }

    let g = group_to_use as usize;
    if g >= info.group_names.len() {
        info.group_names.resize(g + 1, XKB_ATOM_NONE);
    } else {
        let old_name = info.group_names[g];
        if old_name != XKB_ATOM_NONE && old_name != name {
            let replace = merge != MERGE_AUGMENT;
            let use_ = if replace { name } else { old_name };
            let ignore = if replace { old_name } else { name };
            log_warn!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Multiple definitions of group {} name in map '{}'; Using '{}', ignoring '{}'\n",
                group_to_use,
                info.name.as_deref().unwrap_or("(null)"),
                atext(&info.ctx, use_),
                atext(&info.ctx, ignore)
            );
            name = use_;
        }
    }
    info.group_names[g] = name;

    true
}

#[allow(non_snake_case)]
fn HandleGlobalVar(info: &mut SymbolsInfo, stmt: &VarDef) -> bool {
    let mut elem = None;
    let mut field = None;
    let mut array_ndx = None;

    let Some(name) = &stmt.name else { return false };
    if !ExprResolveLhs(&info.ctx, name, &mut elem, &mut field, &mut array_ndx) {
        return false;
    }
    let field = field.unwrap_or_default();
    let Some(value) = &stmt.value else {
        return false;
    };

    let ret;
    if elem.as_deref().is_some_and(|e| istreq(e, "key")) {
        let mut temp = InitKeyInfo(&info.ctx);
        // Do not replace the whole key, only the current field
        temp.merge = if temp.merge == MERGE_REPLACE {
            MERGE_OVERRIDE
        } else {
            stmt.merge
        };
        ret = SetSymbolsField(info, &mut temp, &field, array_ndx, value, &stmt.value_next);
        let mut dflt = std::mem::take(&mut info.default_key);
        MergeKeys(info, &mut dflt, &mut temp, true);
        info.default_key = dflt;
    } else if elem.is_none() && (istreq(&field, "name") || istreq(&field, "groupname")) {
        ret = SetGroupName(info, array_ndx, value, stmt.merge);
    } else if elem.is_none() && (istreq(&field, "groupswrap") || istreq(&field, "wrapgroups")) {
        log_err!(
            info.ctx,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Global \"groupswrap\" not supported; Ignored\n"
        );
        ret = true;
    } else if elem.is_none() && (istreq(&field, "groupsclamp") || istreq(&field, "clampgroups")) {
        log_err!(
            info.ctx,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Global \"groupsclamp\" not supported; Ignored\n"
        );
        ret = true;
    } else if elem.is_none()
        && (istreq(&field, "groupsredirect") || istreq(&field, "redirectgroups"))
    {
        log_err!(
            info.ctx,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Global \"groupsredirect\" not supported; Ignored\n"
        );
        ret = true;
    } else if elem.is_none() && istreq(&field, "allownone") {
        log_err!(
            info.ctx,
            XKB_WARNING_UNSUPPORTED_SYMBOLS_FIELD,
            "Radio groups not supported; Ignoring \"allownone\" specification\n"
        );
        ret = true;
    } else if let Some(elem) = &elem {
        let mods = info.mods;
        ret = SetDefaultActionField(
            &info.ctx,
            info.format,
            &mut info.default_actions,
            &mods,
            elem,
            &field,
            array_ndx,
            value,
            stmt.merge,
        );
    } else {
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_DEFAULT_FIELD,
            "Default defined for unknown field \"{}\"; Ignored\n",
            field
        );
        return false;
    }

    ret
}

#[allow(non_snake_case)]
fn HandleSymbolsBody(info: &mut SymbolsInfo, defs: &[VarDef], keyi: &mut KeyInfo) -> bool {
    if defs.is_empty() {
        return true; // Empty body
    }

    let mut all_valid_entries = true;

    for def in defs {
        let field: String;
        let mut array_ndx: Option<&ExprDef> = None;
        let mut ok = true;

        match &def.name {
            None => {
                field = if !matches!(def.value, Some(ExprDef::ActionList(_))) {
                    "symbols".to_owned() // Default to symbols field
                } else {
                    "actions".to_owned()
                };
            }
            Some(name) => {
                let mut elem = None;
                let mut f = None;
                ok = ExprResolveLhs(&info.ctx, name, &mut elem, &mut f, &mut array_ndx);
                field = f.unwrap_or_else(|| "(null)".to_owned());
                if ok && let Some(elem) = elem {
                    log_err!(
                        info.ctx,
                        XKB_ERROR_GLOBAL_DEFAULTS_WRONG_SCOPE,
                        "Cannot set global defaults for \"{}\" element within a key statement: move statements to the global file scope. Assignment to \"{}.{}\" ignored.\n",
                        elem,
                        elem,
                        field
                    );
                    ok = false;
                }
            }
        }

        let Some(value) = &def.value else {
            log_err!(
                info.ctx,
                XKB_ERROR_ALLOCATION_ERROR,
                "Could not allocate the value of field \"{}\". Statement ignored.\n",
                field
            );
            all_valid_entries = false;
            continue;
        };

        if !ok || !SetSymbolsField(info, keyi, &field, array_ndx, value, &def.value_next) {
            all_valid_entries = false;
        }
    }

    all_valid_entries
}

#[allow(non_snake_case)]
fn SetExplicitGroup(info: &SymbolsInfo, keyi: &mut KeyInfo) -> bool {
    let mut warn = false;

    if info.explicit_group == XKB_LAYOUT_INVALID {
        return true;
    }

    for groupi in keyi.groups.iter_mut().skip(1) {
        if groupi.defined != 0 {
            warn = true;
            *groupi = GroupInfo::default();
        }
    }

    if warn {
        log_warn!(
            info.ctx,
            XKB_WARNING_MULTIPLE_GROUPS_AT_ONCE,
            "For the map {} the explicit group {} is specified, but key {} has more than one group defined; All groups except first one will be ignored\n",
            info.name.as_deref().unwrap_or("(null)"),
            info.explicit_group + 1,
            KeyInfoText(info, keyi)
        );
    }

    keyi.groups
        .resize(info.explicit_group as usize + 1, GroupInfo::default());
    if info.explicit_group > 0 {
        let g0 = std::mem::take(&mut keyi.groups[0]);
        keyi.groups[info.explicit_group as usize] = g0;
    }

    true
}

#[allow(non_snake_case)]
fn HandleSymbolsDef(info: &mut SymbolsInfo, stmt: &SymbolsDef) -> bool {
    let mut keyi = info.default_key.clone();
    keyi.merge = stmt.merge;
    keyi.name = stmt.key_name;

    if HandleSymbolsBody(info, &stmt.symbols, &mut keyi)
        && SetExplicitGroup(info, &mut keyi)
        && AddKeySymbols(info, &mut keyi, true)
    {
        return true;
    }

    info.error_count += 1;
    false
}

#[allow(non_snake_case)]
fn HandleModMapDef(info: &mut SymbolsInfo, def: &ModMapDef) -> bool {
    let ctx = info.ctx.clone();
    let modifier_name = xkb_atom_text(&ctx, def.modifier);

    let ndx = if modifier_name.as_deref().is_some_and(|m| istreq(m, "none")) {
        // Handle special "None" entry
        XKB_MOD_NONE
    } else {
        // Handle normal entry
        let ndx = XkbModNameToIndex(&info.mods, def.modifier, MOD_REAL);
        if ndx == XKB_MOD_INVALID {
            log_err!(
                info.ctx,
                XKB_ERROR_INVALID_REAL_MODIFIER,
                "Illegal modifier map definition; Ignoring map for non-modifier \"{}\"\n",
                atext(&ctx, def.modifier)
            );
            return false;
        }
        ndx
    };

    let mut ok = true;
    let mut tmp = ModMapEntry {
        merge: def.merge,
        have_symbol: false,
        modifier: ndx,
        key_name: XKB_ATOM_NONE,
        key_sym: XKB_KEY_NoSymbol,
    };

    for key in &def.keys {
        match key {
            ExprDef::KeyName(name) => {
                tmp.have_symbol = false;
                tmp.key_name = *name;
            }
            ExprDef::KeySym(sym) => {
                if *sym == XKB_KEY_NoSymbol {
                    // Invalid keysym: ignore. Error message already printed
                    continue;
                } else {
                    tmp.have_symbol = true;
                    tmp.key_sym = *sym;
                }
            }
            _ => {
                let txt = ModIndexText(&info.ctx, &info.mods, tmp.modifier);
                log_err!(
                    info.ctx,
                    XKB_ERROR_INVALID_MODMAP_ENTRY,
                    "Modmap entries may contain only key names or keysyms; Illegal definition for {} modifier ignored\n",
                    txt.as_deref().unwrap_or("(null)")
                );
                continue;
            }
        }

        ok = AddModMapEntry(info, &tmp) && ok;
    }
    ok
}

#[allow(non_snake_case)]
fn HandleSymbolsFile(info: &mut SymbolsInfo, file: &XkbFile) {
    info.name = file.name.clone();

    for stmt in &file.defs {
        let ok = match stmt {
            Stmt::Include(s) => HandleIncludeSymbols(info, s),
            Stmt::Symbols(s) => HandleSymbolsDef(info, s),
            Stmt::Var(s) => HandleGlobalVar(info, s),
            Stmt::VMod(s) => HandleVModDef(&info.ctx, &mut info.mods, s),
            Stmt::ModMap(s) => HandleModMapDef(info, s),
            _ => {
                log_err!(
                    info.ctx,
                    XKB_ERROR_WRONG_STATEMENT_TYPE,
                    "Symbols files may not include other types; Ignoring {}\n",
                    stmt_type_str(stmt.stmt_type())
                );
                false
            }
        };

        if !ok {
            info.error_count += 1;
        }

        if info.error_count > 10 {
            log_err!(
                info.ctx,
                XKB_ERROR_INVALID_XKB_SYNTAX,
                "Abandoning symbols file \"{}\"\n",
                safe_map_name(file)
            );
            break;
        }
    }
}

/// `FindKeyForSymbol`: the index of the key in `keymap.keys`.
#[allow(non_snake_case)]
fn FindKeyForSymbol(keymap: &Keymap, sym: Keysym) -> Option<usize> {
    let first = keymap.keys.len() - xkb_keys_foreach(keymap).len();
    let mut group: LayoutIndex = 0;
    loop {
        let mut level: LevelIndex = 0;
        let mut got_one_group = false;
        loop {
            let mut got_one_level = false;
            for (idx, key) in keymap.keys.iter().enumerate().skip(first) {
                if group < key.num_groups() && level < XkbKeyNumLevels(keymap, key, group) {
                    got_one_group = true;
                    got_one_level = true;
                    let leveli = &key.groups[group as usize].levels[level as usize];
                    if level_syms(leveli).contains(&sym) {
                        return Some(idx);
                    }
                }
            }
            level += 1;
            if !got_one_level {
                break;
            }
        }
        group += 1;
        if !got_one_group {
            break;
        }
    }

    None
}

#[allow(non_snake_case)]
fn FindAutomaticType(ctx: &Context, groupi: &GroupInfo) -> Atom {
    let width = groupi.levels.len();

    let get_sym = |level: usize| -> Keysym {
        groupi.levels[level]
            .syms
            .first()
            .copied()
            .unwrap_or(XKB_KEY_NoSymbol)
    };

    if width <= 1 {
        return xkb_atom_intern(ctx, "ONE_LEVEL");
    }

    let sym0 = get_sym(0);
    let sym1 = get_sym(1);

    if width == 2 {
        if xkb_keysym_is_lower(sym0) && xkb_keysym_is_upper_or_title(sym1) {
            return xkb_atom_intern(ctx, "ALPHABETIC");
        }

        if xkb_keysym_is_keypad(sym0) || xkb_keysym_is_keypad(sym1) {
            return xkb_atom_intern(ctx, "KEYPAD");
        }

        return xkb_atom_intern(ctx, "TWO_LEVEL");
    }

    if width <= 4 {
        if xkb_keysym_is_lower(sym0) && xkb_keysym_is_upper_or_title(sym1) {
            let sym2 = get_sym(2);
            let sym3 = if width == 4 {
                get_sym(3)
            } else {
                XKB_KEY_NoSymbol
            };

            if xkb_keysym_is_lower(sym2) && xkb_keysym_is_upper_or_title(sym3) {
                return xkb_atom_intern(ctx, "FOUR_LEVEL_ALPHABETIC");
            }

            return xkb_atom_intern(ctx, "FOUR_LEVEL_SEMIALPHABETIC");
        }

        if xkb_keysym_is_keypad(sym0) || xkb_keysym_is_keypad(sym1) {
            return xkb_atom_intern(ctx, "FOUR_LEVEL_KEYPAD");
        }

        return xkb_atom_intern(ctx, "FOUR_LEVEL");
    }

    XKB_ATOM_NONE
}

/// `FindTypeForGroup`: the index of the type in `keymap.types`.
#[allow(non_snake_case)]
fn FindTypeForGroup(
    keymap: &mut Keymap,
    keyi: &KeyInfo,
    group: usize,
    explicit_type: &mut bool,
) -> usize {
    let groupi = &keyi.groups[group];
    let mut type_name = groupi.type_;

    *explicit_type = true;

    if type_name == XKB_ATOM_NONE {
        if keyi.default_type != XKB_ATOM_NONE {
            type_name = keyi.default_type;
        } else {
            type_name = FindAutomaticType(&keymap.ctx, groupi);
            if type_name != XKB_ATOM_NONE {
                *explicit_type = false;
            }
        }
    }

    'use_default: {
        if type_name == XKB_ATOM_NONE {
            log_warn!(
                keymap.ctx,
                XKB_WARNING_CANNOT_INFER_KEY_TYPE,
                "Couldn't find an automatic type for key '{}' group {} with {} levels; Using the default type\n",
                KeyNameText(&keymap.ctx, keyi.name),
                group + 1,
                groupi.levels.len()
            );
            break 'use_default;
        }

        let Some(i) = keymap.types.iter().position(|t| t.name == type_name) else {
            log_warn!(
                keymap.ctx,
                XKB_WARNING_UNDEFINED_KEY_TYPE,
                "The type \"{}\" for key '{}' group {} was not previously defined; Using the default type\n",
                atext(&keymap.ctx, type_name),
                KeyNameText(&keymap.ctx, keyi.name),
                group + 1
            );
            break 'use_default;
        };

        keymap.types[i].required = true;
        return i;
    }

    // Index 0 is guaranteed to contain something, usually
    // ONE_LEVEL or at least some default one-level type.
    keymap.types[0].required = true;
    0
}

#[allow(non_snake_case, clippy::needless_range_loop)]
fn CopySymbolsDefToKeymap(keymap: &mut Keymap, info: &SymbolsInfo, keyi: &mut KeyInfo) -> bool {
    // The name is guaranteed to be real and not an alias (see
    // AddKeySymbols), so 'false' is safe here.
    let Some(key_idx) = XkbKeyByName(&keymap.key_names, keyi.name, false) else {
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_DETAILED,
            XKB_WARNING_UNDEFINED_KEYCODE,
            "Key {} not found in keycodes; Symbols ignored\n",
            KeyInfoText(info, keyi)
        );
        return false;
    };

    // Find the range of groups we need.
    let mut num_groups = 0usize;
    for (i, groupi) in keyi.groups.iter().enumerate() {
        // Skip groups that have no levels and no explicit type.
        // Such group would be filled with `NoSymbol` anyway.
        let has_explicit_type = (keyi.defined & KEY_FIELD_DEFAULT_TYPE) != 0
            || (groupi.defined & GROUP_FIELD_TYPE) != 0;
        if !groupi.levels.is_empty() || has_explicit_type {
            num_groups = i + 1;
        }
        if has_explicit_type {
            keymap.keys[key_idx].explicit |= EXPLICIT_TYPES;
        }
    }
    keymap.keys[key_idx].groups = Vec::new();

    if num_groups > 0 {
        keyi.groups.resize(num_groups, GroupInfo::default());

        // If there are empty groups between non-empty ones, fill them with data
        // from the first group.
        // We can make a wrong assumption here. But leaving gaps is worse.
        let group0 = keyi.groups[0].clone();
        for groupi in keyi.groups.iter_mut().skip(1) {
            if groupi.defined != 0 {
                continue;
            }

            *groupi = group0.clone();
        }

        let mut groups = vec![Group::default(); num_groups];

        // Find and assign the groups' types in the keymap.
        for i in 0..num_groups {
            let mut explicit_type = false;
            let type_idx = FindTypeForGroup(keymap, keyi, i, &mut explicit_type);
            let type_num_levels = keymap.types[type_idx].num_levels as usize;
            let groupi = &mut keyi.groups[i];

            // Always have as many levels as the type specifies.
            if type_num_levels < groupi.levels.len() {
                log_vrb!(
                    info.ctx,
                    XKB_LOG_VERBOSITY_BRIEF,
                    XKB_WARNING_EXTRA_SYMBOLS_IGNORED,
                    "Type \"{}\" has {} levels, but {} has {} levels; Ignoring extra symbols\n",
                    atext(&keymap.ctx, keymap.types[type_idx].name),
                    type_num_levels,
                    KeyNameText(&info.ctx, keyi.name),
                    keyi.groups[i].levels.len()
                );
            }
            keyi.groups[i]
                .levels
                .resize(type_num_levels, Level::default());

            groups[i].explicit_type = explicit_type;
            groups[i].type_ = type_idx;
        }

        // Copy levels.
        let key = &mut keymap.keys[key_idx];
        for (i, groupi) in keyi.groups.iter_mut().enumerate() {
            // Compute the capitalization transformation of the keysyms.
            // This is necessary because `xkb_state_key_get_syms()` returns an
            // immutable array and does not use a buffer, so we must store them.
            // We apply only simple capitalization rules, so the keysyms count is
            // unchanged.
            for leveli in &mut groupi.levels {
                match leveli.syms.len() {
                    0 => leveli.upper = XKB_KEY_NoSymbol,
                    1 => leveli.upper = xkb_keysym_to_upper(leveli.syms[0]),
                    n => {
                        // Multiple keysyms: check if there is any cased keysym
                        leveli.has_upper = leveli.syms.iter().any(|&s| xkb_keysym_to_upper(s) != s);
                        if leveli.has_upper {
                            // Some cased keysyms: store the transformation result in
                            // the same array, right after the original keysyms.
                            leveli.syms.reserve_exact(n);
                            for k in 0..n {
                                let upper = xkb_keysym_to_upper(leveli.syms[k]);
                                leveli.syms.push(upper);
                            }
                        }
                    }
                }
            }

            // Copy the level
            groups[i].levels = std::mem::take(&mut groupi.levels);
            if keymap.types[groups[i].type_].num_levels > 1 || !groups[i].levels[0].syms.is_empty()
            {
                key.explicit |= EXPLICIT_SYMBOLS;
            }
            if groupi.defined & GROUP_FIELD_ACTS != 0 {
                // FIXME
                groups[i].explicit_actions = true;
                key.explicit |= EXPLICIT_INTERP;
            }
            if groups[i].explicit_type {
                key.explicit |= EXPLICIT_TYPES;
            }
        }
        key.groups = groups;

        key.out_of_range_group_number = keyi.out_of_range_group_number;
        key.out_of_range_group_action = keyi.out_of_range_group_action;
    } else if keyi.defined == 0 {
        // A key with no group may still have other fields defined
        return false;
    }

    // key_fields:
    let key = &mut keymap.keys[key_idx];
    if keyi.defined & KEY_FIELD_VMODMAP != 0 {
        key.vmodmap = keyi.vmodmap;
        key.explicit |= EXPLICIT_VMODMAP;
    }

    if keyi.repeat != KEY_REPEAT_UNDEFINED {
        key.repeats = keyi.repeat == KEY_REPEAT_YES;
        key.explicit |= EXPLICIT_REPEAT;
    }

    true
}

#[allow(non_snake_case)]
fn CopyModMapDefToKeymap(keymap: &mut Keymap, info: &SymbolsInfo, entry: &ModMapEntry) -> bool {
    let key_idx = if !entry.have_symbol {
        let Some(k) = XkbKeyByName(&keymap.key_names, entry.key_name, true) else {
            let txt = ModIndexText(&info.ctx, &info.mods, entry.modifier);
            log_vrb!(
                info.ctx,
                XKB_LOG_VERBOSITY_DETAILED,
                XKB_WARNING_UNDEFINED_KEYCODE,
                "Key {} not found in keycodes; Modifier map entry for {} not updated\n",
                KeyNameText(&info.ctx, entry.key_name),
                txt.as_deref().unwrap_or("(null)")
            );
            return false;
        };
        k
    } else {
        let Some(k) = FindKeyForSymbol(keymap, entry.key_sym) else {
            let txt = ModIndexText(&info.ctx, &info.mods, entry.modifier);
            log_vrb!(
                info.ctx,
                XKB_LOG_VERBOSITY_DETAILED,
                XKB_WARNING_UNRESOLVED_KEYMAP_SYMBOL,
                "Key \"{}\" not found in symbol map; Modifier map entry for {} not updated\n",
                KeysymText(&info.ctx, entry.key_sym),
                txt.as_deref().unwrap_or("(null)")
            );
            return false;
        };
        k
    };

    // Skip modMap None
    if entry.modifier != XKB_MOD_NONE {
        // Convert modifier index to modifier mask
        keymap.keys[key_idx].modmap |= 1u32 << entry.modifier;
    }

    true
}

#[allow(non_snake_case)]
fn CopySymbolsToKeymap(keymap: &mut Keymap, info: &mut SymbolsInfo) -> bool {
    keymap.symbols_section_name = info.name.clone();
    XkbEscapeMapName(keymap.symbols_section_name.as_mut());

    keymap.mods = info.mods;

    keymap.group_names = std::mem::take(&mut info.group_names);

    let mut keys = std::mem::take(&mut info.keys);
    for keyi in &mut keys {
        if !CopySymbolsDefToKeymap(keymap, info, keyi) {
            info.error_count += 1;
        }
    }

    if xkb_context_get_log_verbosity(&keymap.ctx) > 3 {
        for key in xkb_keys_foreach(keymap) {
            if key.name == XKB_ATOM_NONE {
                continue;
            }

            if key.num_groups() < 1 {
                log_info!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "No symbols defined for {}\n",
                    KeyNameText(&info.ctx, key.name)
                );
            }
        }
    }

    for mm in &info.modmaps.clone() {
        if !CopyModMapDefToKeymap(keymap, info, mm) {
            info.error_count += 1;
        }
    }

    // XXX: If we don't ignore errorCount, things break.
    true
}

#[allow(non_snake_case)]
pub fn CompileSymbols(file: Option<&XkbFile>, keymap: &mut Keymap) -> bool {
    let key_names = Rc::new(keymap.key_names.clone());
    let mut info = SymbolsInfo::new(
        &keymap.ctx,
        &key_names,
        keymap.format,
        keymap.num_groups,
        0,
        &keymap.mods,
    );

    if let Some(file) = file {
        HandleSymbolsFile(&mut info, file);
    }

    if info.error_count != 0 {
        return false;
    }

    CopySymbolsToKeymap(keymap, &mut info)
}
