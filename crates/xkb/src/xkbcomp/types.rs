// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/types.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the parse tree is borrowed; strings upstream steals from it are cloned.

//! Compilation of the `xkb_types` section.

use std::rc::Rc;

use crate::atom::{Atom, XKB_ATOM_NONE};
use crate::context::{Context, xkb_atom_intern, xkb_context_get_log_verbosity};
use crate::keymap::{KeyType, KeyTypeEntry, Keymap, MOD_BOTH, ModSet, Mods};
use crate::keymap_priv::XkbEscapeMapName;
use crate::messages_codes::*;
use crate::text::ModMaskText;
use crate::utils::istreq;
use crate::xkbcommon::xkbcommon::{LevelIndex, ModMask};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::stmt_type_str;
use crate::xkbcomp::expr::{
    ExprResolveLevel, ExprResolveLhs, ExprResolveModMask, ExprResolveString,
};
use crate::xkbcomp::include::{ExceedsIncludeMaxDepth, ProcessIncludeFile};
use crate::xkbcomp::vmod::{HandleVModDef, InitVMods, MergeModSets};
use crate::xkbcomp::xkbcomp::{ReportBadType, ReportShouldBeArray, atext, safe_map_name};

/// `enum type_field`.
type TypeField = u32;
const TYPE_FIELD_MASK: TypeField = 1 << 0;
const TYPE_FIELD_MAP: TypeField = 1 << 1;
const TYPE_FIELD_PRESERVE: TypeField = 1 << 2;
const TYPE_FIELD_LEVEL_NAME: TypeField = 1 << 3;

#[derive(Clone, Debug, Default)]
struct KeyTypeInfo {
    defined: TypeField,
    merge: MergeMode,

    name: Atom,
    mods: ModMask,
    num_levels: LevelIndex,
    entries: Vec<KeyTypeEntry>,
    level_names: Vec<Atom>,
}

struct KeyTypesInfo {
    name: Option<String>,
    error_count: i32,
    include_depth: u32,

    types: Vec<KeyTypeInfo>,
    mods: ModSet,

    ctx: Rc<Context>,
}

impl KeyTypesInfo {
    fn map_entry_txt(&self, entry: &KeyTypeEntry) -> String {
        ModMaskText(&self.ctx, MOD_BOTH, &self.mods, entry.mods.mods).into_owned()
    }

    fn type_txt(&self, type_: &KeyTypeInfo) -> Rc<str> {
        atext(&self.ctx, type_.name)
    }

    fn type_mask_txt(&self, type_: &KeyTypeInfo) -> String {
        ModMaskText(&self.ctx, MOD_BOTH, &self.mods, type_.mods).into_owned()
    }

    fn mask_txt(&self, mask: ModMask) -> String {
        ModMaskText(&self.ctx, MOD_BOTH, &self.mods, mask).into_owned()
    }

    fn report_type_should_be_array(&self, type_: &KeyTypeInfo, field: &str) -> bool {
        ReportShouldBeArray(&self.ctx, "key type", field, &self.type_txt(type_))
    }

    fn report_type_bad_type(
        &self,
        code: u32,
        type_: &KeyTypeInfo,
        field: &str,
        wanted: &str,
    ) -> bool {
        ReportBadType(
            &self.ctx,
            code,
            "key type",
            field,
            &self.type_txt(type_),
            wanted,
        )
    }

    /// `InitKeyTypesInfo`.
    fn new(ctx: &Rc<Context>, include_depth: u32, mods: &ModSet) -> Self {
        let mut info = Self {
            name: None,
            error_count: 0,
            include_depth,
            types: Vec::new(),
            mods: ModSet::default(),
            ctx: ctx.clone(),
        };
        InitVMods(&mut info.mods, mods, include_depth > 0);
        info
    }
}

#[allow(non_snake_case)]
fn FindMatchingKeyType(info: &KeyTypesInfo, name: Atom) -> Option<usize> {
    info.types.iter().position(|old| old.name == name)
}

#[allow(non_snake_case)]
fn AddKeyType(info: &mut KeyTypesInfo, new: KeyTypeInfo, same_file: bool) -> bool {
    let verbosity = xkb_context_get_log_verbosity(&info.ctx);

    if let Some(old) = FindMatchingKeyType(info, new.name) {
        if new.merge != MERGE_AUGMENT {
            if (same_file && verbosity > 0) || verbosity > 9 {
                log_warn!(
                    info.ctx,
                    XKB_WARNING_CONFLICTING_KEY_TYPE_DEFINITIONS,
                    "Multiple definitions of the {} key type; Earlier definition ignored\n",
                    atext(&info.ctx, new.name)
                );
            }

            info.types[old] = new;
            return true;
        }

        if same_file {
            log_vrb!(
                info.ctx,
                XKB_LOG_VERBOSITY_DETAILED,
                XKB_WARNING_CONFLICTING_KEY_TYPE_DEFINITIONS,
                "Multiple definitions of the {} key type; Later definition ignored\n",
                atext(&info.ctx, new.name)
            );
        }

        return true;
    }

    info.types.push(new);
    true
}

#[allow(non_snake_case)]
fn MergeIncludedKeyTypes(into: &mut KeyTypesInfo, from: &mut KeyTypesInfo, merge: MergeMode) {
    if from.error_count > 0 {
        into.error_count += from.error_count;
        return;
    }

    MergeModSets(&into.ctx, &mut into.mods, &from.mods, merge);

    if into.name.is_none() {
        into.name = from.name.take();
    }

    if into.types.is_empty() {
        into.types = std::mem::take(&mut from.types);
    } else {
        for mut type_ in std::mem::take(&mut from.types) {
            type_.merge = merge;
            if !AddKeyType(into, type_, false) {
                into.error_count += 1;
            }
        }
    }
}

#[allow(non_snake_case)]
fn HandleIncludeKeyTypes(info: &mut KeyTypesInfo, include: &IncludeStmt) -> bool {
    if ExceedsIncludeMaxDepth(&info.ctx, info.include_depth) {
        info.error_count += 10;
        return false;
    }

    let mut included = KeyTypesInfo::new(&info.ctx, info.include_depth + 1, &info.mods);
    included.name = include.stmt.clone();

    let mut stmt = Some(include);
    while let Some(s) = stmt {
        let Some(file) = ProcessIncludeFile(&info.ctx, s, FILE_TYPE_TYPES) else {
            info.error_count += 10;
            return false;
        };

        let mut next_incl = KeyTypesInfo::new(&info.ctx, info.include_depth + 1, &included.mods);

        HandleKeyTypesFile(&mut next_incl, &file);

        MergeIncludedKeyTypes(&mut included, &mut next_incl, s.merge);

        stmt = s.next_incl.as_deref();
    }

    MergeIncludedKeyTypes(info, &mut included, include.merge);

    info.error_count == 0
}

#[allow(non_snake_case)]
fn SetModifiers(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let mut mods: ModMask = 0;

    if array_ndx.is_some() {
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "The modifiers field of a key type is not an array; Illegal array subscript ignored\n"
        );
        return false;
    }

    if !ExprResolveModMask(&info.ctx, value, MOD_BOTH, &info.mods, &mut mods) {
        log_err!(
            info.ctx,
            XKB_ERROR_UNSUPPORTED_MODIFIER_MASK,
            "Key type mask field must be a modifier mask; Key type definition ignored\n"
        );
        return false;
    }

    if type_.defined & TYPE_FIELD_MASK != 0 {
        log_warn!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Multiple modifier mask definitions for key type {}; Using {}, ignoring {}\n",
            atext(&info.ctx, type_.name),
            info.type_mask_txt(type_),
            info.mask_txt(mods)
        );
        return false;
    }

    type_.mods = mods;
    true
}

#[allow(non_snake_case)]
fn FindMatchingMapEntry(type_: &KeyTypeInfo, mods: ModMask) -> Option<usize> {
    type_.entries.iter().position(|e| e.mods.mods == mods)
}

#[allow(non_snake_case)]
fn AddMapEntry(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    new: &KeyTypeEntry,
    clobber: bool,
    report: bool,
) -> bool {
    if let Some(old_idx) = FindMatchingMapEntry(type_, new.mods.mods) {
        let old_level = type_.entries[old_idx].level;
        if report && old_level != new.level {
            log_warn!(
                info.ctx,
                XKB_WARNING_CONFLICTING_KEY_TYPE_MAP_ENTRY,
                "Multiple map entries for {} in {}; Using {}, ignoring {}\n",
                info.map_entry_txt(new),
                info.type_txt(type_),
                (if clobber { new.level } else { old_level }) + 1,
                (if clobber { old_level } else { new.level }) + 1
            );
        } else {
            log_vrb!(
                info.ctx,
                XKB_LOG_VERBOSITY_VERBOSE,
                XKB_WARNING_CONFLICTING_KEY_TYPE_MAP_ENTRY,
                "Multiple occurrences of map[{}]= {} in {}; Ignored\n",
                info.map_entry_txt(new),
                new.level + 1,
                info.type_txt(type_)
            );
            return true;
        }

        if clobber {
            if new.level >= type_.num_levels {
                type_.num_levels = new.level + 1;
            }
            type_.entries[old_idx].level = new.level;
        }

        return true;
    }

    if new.level >= type_.num_levels {
        type_.num_levels = new.level + 1;
    }

    type_.entries.push(*new);
    true
}

#[allow(non_snake_case)]
fn SetMapEntry(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let mut entry = KeyTypeEntry::default();

    let Some(array_ndx) = array_ndx else {
        return info.report_type_should_be_array(type_, "map entry");
    };

    if !ExprResolveModMask(
        &info.ctx,
        array_ndx,
        MOD_BOTH,
        &info.mods,
        &mut entry.mods.mods,
    ) {
        return info.report_type_bad_type(
            XKB_ERROR_UNSUPPORTED_MODIFIER_MASK,
            type_,
            "map entry",
            "modifier mask",
        );
    }

    if entry.mods.mods & !type_.mods != 0 {
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_UNDECLARED_MODIFIERS_IN_KEY_TYPE,
            "Map entry for modifiers not used by type {}; Using {} instead of {}\n",
            info.type_txt(type_),
            info.mask_txt(entry.mods.mods & type_.mods),
            info.map_entry_txt(&entry)
        );
        entry.mods.mods &= type_.mods;
    }

    if !ExprResolveLevel(&info.ctx, value, &mut entry.level) {
        log_err!(
            info.ctx,
            XKB_ERROR_UNSUPPORTED_SHIFT_LEVEL,
            "Level specifications in a key type must be integer; Ignoring malformed level specification\n"
        );
        return false;
    }

    entry.preserve.mods = 0;

    AddMapEntry(info, type_, &entry, true, true)
}

#[allow(non_snake_case)]
fn AddPreserve(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    mods: ModMask,
    preserve_mods: ModMask,
) -> bool {
    for i in 0..type_.entries.len() {
        if type_.entries[i].mods.mods != mods {
            continue;
        }

        // Map exists without previous preserve (or "None"); override.
        if type_.entries[i].preserve.mods == 0 {
            type_.entries[i].preserve.mods = preserve_mods;
            return true;
        }

        // Map exists with same preserve; do nothing.
        if type_.entries[i].preserve.mods == preserve_mods {
            log_vrb!(
                info.ctx,
                XKB_LOG_VERBOSITY_VERBOSE,
                XKB_WARNING_DUPLICATE_ENTRY,
                "Identical definitions for preserve[{}] in {}; Ignored\n",
                info.mask_txt(mods),
                info.type_txt(type_)
            );
            return true;
        }

        // Map exists with different preserve; latter wins.
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_CONFLICTING_KEY_TYPE_PRESERVE_ENTRIES,
            "Multiple definitions for preserve[{}] in {}; Using {}, ignoring {}\n",
            info.mask_txt(mods),
            info.type_txt(type_),
            info.mask_txt(preserve_mods),
            info.mask_txt(type_.entries[i].preserve.mods)
        );

        type_.entries[i].preserve.mods = preserve_mods;
        return true;
    }

    // Map does not exist, i.e. preserve[] came before map[].
    // Create a map with the specified mask mapping to Level1. The level
    // may be overridden later with an explicit map[] statement.
    type_.entries.push(KeyTypeEntry {
        level: 0,
        mods: Mods { mods, mask: 0 },
        preserve: Mods {
            mods: preserve_mods,
            mask: 0,
        },
    });
    true
}

#[allow(non_snake_case)]
fn SetPreserve(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let Some(array_ndx) = array_ndx else {
        return info.report_type_should_be_array(type_, "preserve entry");
    };

    let mut mods: ModMask = 0;
    if !ExprResolveModMask(&info.ctx, array_ndx, MOD_BOTH, &info.mods, &mut mods) {
        return info.report_type_bad_type(
            XKB_ERROR_UNSUPPORTED_MODIFIER_MASK,
            type_,
            "preserve entry",
            "modifier mask",
        );
    }

    if mods & !type_.mods != 0 {
        let before = info.mask_txt(mods);
        mods &= type_.mods;
        let after = info.mask_txt(mods);

        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_UNDECLARED_MODIFIERS_IN_KEY_TYPE,
            "Preserve entry for modifiers not used by the {} type; Index {} converted to {}\n",
            info.type_txt(type_),
            before,
            after
        );
    }

    let mut preserve_mods: ModMask = 0;
    if !ExprResolveModMask(&info.ctx, value, MOD_BOTH, &info.mods, &mut preserve_mods) {
        log_err!(
            info.ctx,
            XKB_ERROR_UNSUPPORTED_MODIFIER_MASK,
            "Preserve value in a key type is not a modifier mask; Ignoring preserve[{}] in type {}\n",
            info.mask_txt(mods),
            info.type_txt(type_)
        );
        return false;
    }

    if preserve_mods & !mods != 0 {
        let before = info.mask_txt(preserve_mods);
        preserve_mods &= mods;
        let after = info.mask_txt(preserve_mods);

        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_ILLEGAL_KEY_TYPE_PRESERVE_RESULT,
            "Illegal value for preserve[{}] in type {}; Converted {} to {}\n",
            info.mask_txt(mods),
            info.type_txt(type_),
            before,
            after
        );
    }

    AddPreserve(info, type_, mods, preserve_mods)
}

#[allow(non_snake_case)]
fn AddLevelName(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    level: LevelIndex,
    name: Atom,
    clobber: bool,
) -> bool {
    let l = level as usize;
    if l >= type_.level_names.len() {
        // New name.
        type_.level_names.resize(l + 1, XKB_ATOM_NONE);
    } else if type_.level_names[l] == name {
        // Same level, same name.
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_VERBOSE,
            XKB_WARNING_DUPLICATE_ENTRY,
            "Duplicate names for level {} of key type {}; Ignored\n",
            level + 1,
            info.type_txt(type_)
        );
        return true;
    } else if type_.level_names[l] != XKB_ATOM_NONE {
        // Same level, different name.
        let old = atext(&info.ctx, type_.level_names[l]);
        let new = atext(&info.ctx, name);
        log_vrb!(
            info.ctx,
            XKB_LOG_VERBOSITY_BRIEF,
            XKB_WARNING_CONFLICTING_KEY_TYPE_LEVEL_NAMES,
            "Multiple names for level {} of key type {}; Using {}, ignoring {}\n",
            level + 1,
            info.type_txt(type_),
            if clobber { &new } else { &old },
            if clobber { &old } else { &new }
        );

        if !clobber {
            return true;
        }
    }

    // FIXME: What about different level, same name?

    type_.level_names[l] = name;
    true
}

#[allow(non_snake_case)]
fn SetLevelName(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let Some(array_ndx) = array_ndx else {
        return info.report_type_should_be_array(type_, "level name");
    };

    let mut level: LevelIndex = 0;
    if !ExprResolveLevel(&info.ctx, array_ndx, &mut level) {
        return info.report_type_bad_type(
            XKB_ERROR_UNSUPPORTED_SHIFT_LEVEL,
            type_,
            "level name",
            "integer",
        );
    }

    let mut level_name = XKB_ATOM_NONE;
    if !ExprResolveString(&info.ctx, value, &mut level_name) {
        log_err!(
            info.ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "Non-string name for level {} in key type {}; Ignoring illegal level name definition\n",
            level + 1,
            atext(&info.ctx, type_.name)
        );
        return false;
    }

    AddLevelName(info, type_, level, level_name, true)
}

#[allow(non_snake_case)]
fn SetKeyTypeField(
    info: &mut KeyTypesInfo,
    type_: &mut KeyTypeInfo,
    field: &str,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let mut ok = false;
    let mut type_field: TypeField = 0;

    if istreq(field, "modifiers") {
        type_field = TYPE_FIELD_MASK;
        ok = SetModifiers(info, type_, array_ndx, value);
    } else if istreq(field, "map") {
        type_field = TYPE_FIELD_MAP;
        ok = SetMapEntry(info, type_, array_ndx, value);
    } else if istreq(field, "preserve") {
        type_field = TYPE_FIELD_PRESERVE;
        ok = SetPreserve(info, type_, array_ndx, value);
    } else if istreq(field, "levelname") || istreq(field, "level_name") {
        type_field = TYPE_FIELD_LEVEL_NAME;
        ok = SetLevelName(info, type_, array_ndx, value);
    } else {
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_FIELD,
            "Unknown field \"{}\" in key type \"{}\"; Definition ignored\n",
            field,
            info.type_txt(type_)
        );
    }

    type_.defined |= type_field;
    ok
}

#[allow(non_snake_case)]
fn HandleKeyTypeBody(info: &mut KeyTypesInfo, defs: &[VarDef], type_: &mut KeyTypeInfo) -> bool {
    let mut ok = true;

    for def in defs {
        let mut elem = None;
        let mut field = None;
        let mut array_ndx = None;
        let resolved = match &def.name {
            Some(name) => ExprResolveLhs(&info.ctx, name, &mut elem, &mut field, &mut array_ndx),
            None => false,
        };
        if !resolved {
            // internal error, already reported
            ok = false;
            continue;
        }
        let field = field.unwrap_or_default();

        if let Some(elem) = elem {
            if istreq(&elem, "type") {
                log_err!(
                    info.ctx,
                    XKB_ERROR_INVALID_SET_DEFAULT_STATEMENT,
                    "Support for changing the default type has been removed; Statement \"{}.{}\" ignored.\n",
                    elem,
                    field
                );
            } else {
                log_err!(
                    info.ctx,
                    XKB_ERROR_GLOBAL_DEFAULTS_WRONG_SCOPE,
                    "Cannot set global defaults for \"{}\" element within a key type statement: move statements to the global file scope. Assignment to \"{}.{}\" ignored.\n",
                    elem,
                    elem,
                    field
                );
                ok = false;
            }
            continue;
        }

        let Some(value) = &def.value else {
            ok = false;
            continue;
        };
        if !SetKeyTypeField(info, type_, &field, array_ndx, value) {
            ok = false;
        }
    }

    ok
}

#[allow(non_snake_case)]
fn HandleKeyTypeDef(info: &mut KeyTypesInfo, def: &KeyTypeDef) -> bool {
    let mut type_ = KeyTypeInfo {
        defined: 0,
        merge: def.merge,
        name: def.name,
        mods: 0,
        num_levels: 1,
        entries: Vec::new(),
        level_names: Vec::new(),
    };

    if !HandleKeyTypeBody(info, &def.body, &mut type_) || !AddKeyType(info, type_, true) {
        info.error_count += 1;
        return false;
    }

    true
}

#[allow(non_snake_case)]
fn HandleGlobalVar(info: &mut KeyTypesInfo, stmt: &VarDef) -> bool {
    let mut elem = None;
    let mut field = None;
    let mut array_ndx = None;

    let Some(name) = &stmt.name else { return false };
    if !ExprResolveLhs(&info.ctx, name, &mut elem, &mut field, &mut array_ndx) {
        return false; // internal error, already reported
    }

    if let Some(elem) = &elem {
        if istreq(elem, "type") {
            log_err!(
                info.ctx,
                XKB_ERROR_WRONG_STATEMENT_TYPE,
                "Support for changing the default type has been removed; Statement ignored\n"
            );
            return true;
        }
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_DEFAULT_FIELD,
            "Default defined for unknown element \"{}\"; Value for field \"{}.{}\" ignored\n",
            elem,
            elem,
            field.as_deref().unwrap_or("(null)")
        );
    } else if let Some(field) = &field {
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_DEFAULT_FIELD,
            "Default defined for unknown field \"{}\"; Ignored\n",
            field
        );
    }

    false
}

#[allow(non_snake_case)]
fn HandleKeyTypesFile(info: &mut KeyTypesInfo, file: &XkbFile) {
    info.name = file.name.clone();

    for stmt in &file.defs {
        let ok = match stmt {
            Stmt::Include(s) => HandleIncludeKeyTypes(info, s),
            Stmt::Type(s) => HandleKeyTypeDef(info, s),
            Stmt::Var(s) => HandleGlobalVar(info, s),
            Stmt::VMod(s) => HandleVModDef(&info.ctx, &mut info.mods, s),
            _ => {
                log_err!(
                    info.ctx,
                    XKB_ERROR_WRONG_STATEMENT_TYPE,
                    "Key type files may not include other declarations; Ignoring {}\n",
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
                "Abandoning keytypes file \"{}\"\n",
                safe_map_name(file)
            );
            break;
        }
    }
}

#[allow(non_snake_case)]
fn CopyKeyTypesToKeymap(keymap: &mut Keymap, info: &mut KeyTypesInfo) -> bool {
    // The canonical key types (ONE_LEVEL, TWO_LEVEL, ALPHABETIC, KEYPAD) are never
    // dropped at serialization, to circumvent Xorg bugs; see upstream for details.
    let mut types: Vec<KeyType> = Vec::new();

    // If no types were specified, a default ONE_LEVEL type is
    // used for all keys.
    if info.types.is_empty() {
        types.push(KeyType {
            name: xkb_atom_intern(&keymap.ctx, "ONE_LEVEL"),
            mods: Mods::default(),
            required: true,
            num_levels: 1,
            level_names: Vec::new(),
            entries: Vec::new(),
        });
    } else {
        // HACK to circumvent Xorg bugs (see comment above)
        let canonical_types: [Atom; 4] = [
            xkb_atom_intern(&keymap.ctx, "ONE_LEVEL"),
            xkb_atom_intern(&keymap.ctx, "TWO_LEVEL"),
            xkb_atom_intern(&keymap.ctx, "ALPHABETIC"),
            xkb_atom_intern(&keymap.ctx, "KEYPAD"),
        ];

        for def in &mut info.types {
            let mut type_ = KeyType {
                name: def.name,
                mods: Mods {
                    mods: def.mods,
                    mask: 0,
                },
                num_levels: def.num_levels,
                level_names: std::mem::take(&mut def.level_names),
                entries: std::mem::take(&mut def.entries),
                required: false,
            };

            // HACK: Never drop canonical XKB key types (see comment above)
            if type_.num_levels <= 2 && canonical_types.contains(&type_.name) {
                type_.required = true;
            }
            types.push(type_);
        }
    }

    keymap.types_section_name = info.name.clone();
    XkbEscapeMapName(keymap.types_section_name.as_mut());
    keymap.types = types;
    keymap.mods = info.mods;
    true
}

#[allow(non_snake_case)]
pub fn CompileKeyTypes(file: Option<&XkbFile>, keymap: &mut Keymap) -> bool {
    let mut info = KeyTypesInfo::new(&keymap.ctx, 0, &keymap.mods);

    if let Some(file) = file {
        HandleKeyTypesFile(&mut info, file);
    }

    if info.error_count != 0 {
        return false;
    }

    CopyKeyTypesToKeymap(keymap, &mut info)
}
