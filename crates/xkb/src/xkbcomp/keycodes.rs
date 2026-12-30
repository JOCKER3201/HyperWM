// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/keycodes.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the parse tree is borrowed; strings upstream steals from it are cloned.

//! Compilation of the `xkb_keycodes` section.

use std::rc::Rc;

use crate::atom::{Atom, XKB_ATOM_NONE};
use crate::context::{Context, xkb_context_get_log_verbosity};
use crate::keymap::{Key, KeycodeMatch, Keymap, XKB_KEYCODE_MAX_CONTIGUOUS, XKB_MAX_LEDS};
use crate::keymap_priv::XkbEscapeMapName;
use crate::messages_codes::*;
use crate::text::KeyNameText;
use crate::utils::istreq;
use crate::xkbcommon::xkbcommon::{Keycode, LedIndex, XKB_KEYCODE_INVALID, XKB_KEYCODE_MAX};
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::stmt_type_str;
use crate::xkbcomp::expr::{ExprResolveLhs, ExprResolveString};
use crate::xkbcomp::include::{ExceedsIncludeMaxDepth, ProcessIncludeFile};
use crate::xkbcomp::xkbcomp::{ReportBadType, atext, safe_map_name};

#[derive(Clone, Copy, Debug, Default)]
struct HighKeycodeEntry {
    keycode: Keycode,
    name: Atom,
}

#[derive(Clone, Debug)]
struct KeycodeStore {
    /// Minimum keycode
    min: Keycode,
    /// keycode -> name mapping, stored contiguously
    /// keycode <= XKB_KEYCODE_MAX_CONTIGUOUS
    low: Vec<Atom>,
    /// keycode -> name mapping, sorted entries, possibly noncontiguous keycodes
    /// keycode > XKB_KEYCODE_MAX_CONTIGUOUS
    high: Vec<HighKeycodeEntry>,
    /// name -> keycode mapping
    names: Vec<KeycodeMatch>,
}

impl KeycodeStore {
    fn new() -> Self {
        Self {
            min: XKB_KEYCODE_INVALID,
            low: Vec::new(),
            high: Vec::new(),
            names: Vec::new(),
        }
    }

    fn resize_names(&mut self, name: Atom) {
        if name as usize >= self.names.len() {
            self.names
                .resize(name as usize + 1, KeycodeMatch::default());
        }
    }

    fn update_key(&mut self, m: KeycodeMatch, name: Atom) {
        if !m.found || m.is_alias {
            return;
        } else if m.low {
            self.low[m.index as usize] = name;
        } else {
            self.high[m.index as usize].name = name;
        }

        // Names lookup
        self.resize_names(name);
        self.names[name as usize] = m;
    }

    fn insert_key(&mut self, kc: Keycode, name: Atom) -> bool {
        self.resize_names(name);
        if kc <= XKB_KEYCODE_MAX_CONTIGUOUS {
            // Low keycode
            if kc as usize >= self.low.len() {
                self.low.resize(kc as usize + 1, XKB_ATOM_NONE);
            }
            self.low[kc as usize] = name;
            if kc < self.min {
                self.min = kc;
            }
            self.names[name as usize] = KeycodeMatch {
                found: true,
                low: true,
                is_alias: false,
                index: kc,
                real: 0,
            };
        } else {
            // High keycode: insert into a sorted list
            let idx = self.high.len();
            if idx > 0 && self.high[idx - 1].keycode > kc {
                // Slow path: need to sort the keys. Since we maintain the list
                // sorted, we simply need to look for the insertion index.
                let mut lower = 0usize;
                let mut upper = idx;
                while lower < upper {
                    let mid = lower + (upper - 1 - lower) / 2;
                    let entry = &self.high[mid];
                    if entry.keycode < kc {
                        lower = mid + 1;
                    } else if entry.keycode > kc {
                        upper = mid;
                    } else {
                        // Unreachable: there is no repetition in the list
                        unreachable!("duplicate high keycode");
                    }
                }

                // Update references to entries that will be moved
                for i in lower..self.high.len() {
                    let n = self.high[i].name as usize;
                    self.names[n].index += 1;
                }

                self.high
                    .insert(lower, HighKeycodeEntry { keycode: kc, name });
                self.names[name as usize] = KeycodeMatch {
                    found: true,
                    low: false,
                    is_alias: false,
                    index: lower as u32,
                    real: 0,
                };
            } else {
                // Fast path: no need to sort
                self.high.push(HighKeycodeEntry { keycode: kc, name });
                self.names[name as usize] = KeycodeMatch {
                    found: true,
                    low: false,
                    is_alias: false,
                    index: idx as u32,
                    real: 0,
                };
            }
            if self.low.is_empty() {
                self.min = self.high[0].keycode;
            }
        }
        true
    }

    fn insert_alias(&mut self, alias: Atom, real: Atom) -> bool {
        self.resize_names(alias);
        self.names[alias as usize] = KeycodeMatch {
            found: true,
            is_alias: true,
            low: false,
            index: 0,
            real,
        };
        true
    }

    fn update_alias(&mut self, alias: Atom, real: Atom) -> bool {
        self.names[alias as usize].real = real;
        true
    }

    fn delete_name(&mut self, name: Atom) {
        self.names[name as usize].found = false;
    }

    fn delete_key(&mut self, m: KeycodeMatch) {
        if !m.found || m.is_alias {
            return;
        } else if m.low {
            let n = self.low[m.index as usize] as usize;
            self.names[n].found = false;
            if m.index as usize + 1 == self.low.len() {
                // Highest low keycode: shrink
                if self.min == m.index {
                    // No low keycode left
                    self.low.clear();
                } else {
                    // Look for previous defined low keycode
                    let mut idx = m.index as usize;
                    while idx > 0 {
                        if self.low[idx - 1] != XKB_ATOM_NONE {
                            self.low.truncate(idx);
                            break;
                        }
                        idx -= 1;
                    }
                }
            } else {
                // Lower keycode: reset
                self.low[m.index as usize] = XKB_ATOM_NONE;
            }
        } else {
            let n = self.high[m.index as usize].name as usize;
            self.names[n].found = false;
            self.high.remove(m.index as usize);
            // Update LUT indexes of high codes after the deleted one, if any
            for entry in &mut self.names {
                if entry.found && !entry.is_alias && !entry.low && entry.index > m.index {
                    entry.index -= 1;
                }
            }
        }

        // Update bounds
        if self.low.is_empty() {
            self.min = if self.high.is_empty() {
                XKB_KEYCODE_INVALID
            } else {
                self.high[0].keycode
            };
        } else {
            let mut kc = self.min;
            while (kc as usize) < self.low.len() {
                if self.low[kc as usize] != XKB_ATOM_NONE {
                    self.min = kc;
                    break;
                }
                kc += 1;
            }
        }
    }

    fn get_keycode(&self, m: KeycodeMatch) -> Keycode {
        if !m.found || m.is_alias {
            XKB_KEYCODE_INVALID
        } else if m.low {
            m.index
        } else {
            self.high[m.index as usize].keycode
        }
    }

    fn get_key_name(&self, m: KeycodeMatch) -> Atom {
        if !m.found || m.is_alias {
            XKB_ATOM_NONE
        } else if m.low {
            self.low[m.index as usize]
        } else {
            self.high[m.index as usize].name
        }
    }

    fn lookup_keycode(&self, kc: Keycode) -> KeycodeMatch {
        // Low keycodes
        if (kc as usize) < self.low.len() {
            return KeycodeMatch {
                found: true,
                low: true,
                is_alias: false,
                index: kc,
                real: 0,
            };
        } else if kc <= XKB_KEYCODE_MAX_CONTIGUOUS {
            return KeycodeMatch::default();
        }

        // High keycodes: use binary search
        let mut lower = 0usize;
        let mut upper = self.high.len();
        while lower < upper {
            let mid = lower + (upper - 1 - lower) / 2;
            let entry = &self.high[mid];
            if entry.keycode < kc {
                lower = mid + 1;
            } else if entry.keycode > kc {
                upper = mid;
            } else {
                return KeycodeMatch {
                    found: true,
                    low: false,
                    is_alias: false,
                    index: mid as u32,
                    real: 0,
                };
            }
        }

        KeycodeMatch::default()
    }

    fn lookup_name(&self, name: Atom) -> KeycodeMatch {
        if name as usize >= self.names.len() {
            KeycodeMatch::default()
        } else {
            self.names[name as usize]
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LedNameInfo {
    merge: MergeMode,
    name: Atom,
}

struct KeyNamesInfo {
    name: Option<String>,
    error_count: i32,
    include_depth: u32,

    keycodes: KeycodeStore,
    led_names: [LedNameInfo; XKB_MAX_LEDS as usize],
    num_led_names: LedIndex,

    ctx: Rc<Context>,
}

impl KeyNamesInfo {
    /// `InitKeyNamesInfo`.
    fn new(ctx: &Rc<Context>, include_depth: u32) -> Self {
        Self {
            name: None,
            error_count: 0,
            include_depth,
            keycodes: KeycodeStore::new(),
            led_names: [LedNameInfo::default(); XKB_MAX_LEDS as usize],
            num_led_names: 0,
            ctx: ctx.clone(),
        }
    }
}

#[allow(non_snake_case)]
fn FindLedByName(info: &KeyNamesInfo, name: Atom) -> Option<LedIndex> {
    (0..info.num_led_names).find(|&idx| info.led_names[idx as usize].name == name)
}

#[allow(non_snake_case)]
fn AddLedName(
    info: &mut KeyNamesInfo,
    _same_file: bool,
    new: &LedNameInfo,
    new_idx: LedIndex,
    report: bool,
) -> bool {
    let replace = new.merge != MERGE_AUGMENT;

    // Check if LED with the same name already exists.
    if let Some(old_idx) = FindLedByName(info, new.name) {
        if old_idx == new_idx {
            if report {
                log_warn!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Multiple indicators named \"{}\"; Identical definitions ignored\n",
                    atext(&info.ctx, new.name)
                );
            }
            return true;
        }

        if report {
            let use_ = if replace { new_idx + 1 } else { old_idx + 1 };
            let ignore = if replace { old_idx + 1 } else { new_idx + 1 };
            log_warn!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Multiple indicators named {}; Using {}, ignoring {}\n",
                atext(&info.ctx, new.name),
                use_,
                ignore
            );
        }

        if replace {
            // Unset previous
            info.led_names[old_idx as usize].name = XKB_ATOM_NONE;
        } else {
            return true;
        }
    }

    if new_idx >= info.num_led_names {
        info.num_led_names = new_idx + 1;
    }

    // Check if LED with the same index already exists.
    let old = info.led_names[new_idx as usize];
    if old.name != XKB_ATOM_NONE {
        if report {
            let use_ = if replace { new.name } else { old.name };
            let ignore = if replace { old.name } else { new.name };
            log_warn!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Multiple names for indicator {}; Using {}, ignoring {}\n",
                new_idx + 1,
                atext(&info.ctx, use_),
                atext(&info.ctx, ignore)
            );
        }

        if replace {
            info.led_names[new_idx as usize] = *new;
        }

        return true;
    }

    info.led_names[new_idx as usize] = *new;
    true
}

#[allow(non_snake_case)]
fn AddKeyName(
    info: &mut KeyNamesInfo,
    kc: Keycode,
    name: Atom,
    merge: MergeMode,
    report: bool,
) -> bool {
    let match_name = info.keycodes.lookup_name(name);
    if match_name.found {
        let clobber = merge != MERGE_AUGMENT;

        if match_name.is_alias {
            // There is already an alias with this name.
            //
            // Contrary to Xorg’s xkbcomp, keys and aliases share the same
            // namespace. So we need to resolve name conflicts as they arise,
            // while xkbcomp will resolve them just before copying aliases into
            // the keymap.

            if report {
                log_warn!(
                    info.ctx,
                    XKB_WARNING_CONFLICTING_KEY_NAME,
                    "Key name {} already assigned to an alias; Using {}, ignoring {}\n",
                    KeyNameText(&info.ctx, name),
                    if clobber { "key" } else { "alias" },
                    if clobber { "alias" } else { "key" }
                );
            }

            if clobber {
                // Override the alias. If there is a conflict with the keycode
                // afterwards, the old key entry will be also overriden thanks
                // to “clobber”.
                info.keycodes.delete_name(name);
            } else {
                return true;
            }
        } else {
            let old_kc = info.keycodes.get_keycode(match_name);
            if old_kc != kc {
                // There is already a different key with this name.

                if report {
                    let use_ = if clobber { kc } else { old_kc };
                    let ignore = if clobber { old_kc } else { kc };
                    log_warn!(
                        info.ctx,
                        XKB_WARNING_CONFLICTING_KEY_NAME,
                        "Key name {} assigned to multiple keys; Using {}, ignoring {}\n",
                        KeyNameText(&info.ctx, name),
                        use_,
                        ignore
                    );
                }

                if clobber {
                    // Remove conflicting key name mapping
                    info.keycodes.delete_key(match_name);
                } else {
                    return true;
                }
            }
        }
    }

    let match_kc = info.keycodes.lookup_keycode(kc);
    let old_name = info.keycodes.get_key_name(match_kc);
    if old_name != XKB_ATOM_NONE {
        // There is already a key with this keycode.

        if old_name == name {
            if report {
                log_warn!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Multiple identical key name definitions; Later occurrences of \"{} = {}\" ignored\n",
                    KeyNameText(&info.ctx, old_name),
                    kc
                );
            }
            return true;
        }

        let clobber = merge != MERGE_AUGMENT;
        if report {
            let kname = KeyNameText(&info.ctx, name);
            let old_kname = KeyNameText(&info.ctx, old_name);
            let (use_, ignore) = if clobber {
                (kname, old_kname)
            } else {
                (old_kname, kname)
            };
            log_warn!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Multiple names for keycode {}; Using {}, ignoring {}\n",
                kc,
                use_,
                ignore
            );
        }
        if clobber {
            info.keycodes.delete_name(old_name);
            info.keycodes.update_key(match_kc, name);
        }
    } else {
        // No previous keycode
        if !info.keycodes.insert_key(kc, name) {
            log_err!(info.ctx, XKB_ERROR_ALLOCATION_ERROR, "Cannot add keycode\n");
            return false;
        }
    }

    true
}

#[allow(non_snake_case)]
fn MergeKeycodeStores(
    into: &mut KeyNamesInfo,
    from: &mut KeyNamesInfo,
    merge: MergeMode,
    report: bool,
) {
    if into.keycodes.low.is_empty()
        && into.keycodes.high.is_empty()
        && into.keycodes.names.is_empty()
    {
        // Fast path: steal “from”
        into.keycodes = std::mem::replace(&mut from.keycodes, KeycodeStore::new());
    } else {
        // Slow path: check for conflicts

        // Low keycodes
        let mut kc = from.keycodes.min;
        while (kc as usize) < from.keycodes.low.len() {
            // Skip undefined keycodes
            let name = from.keycodes.low[kc as usize];
            if name != XKB_ATOM_NONE && !AddKeyName(into, kc, name, merge, report) {
                into.error_count += 1;
            }
            kc += 1;
        }

        // High keycodes
        for new in from.keycodes.high.clone() {
            if !AddKeyName(into, new.keycode, new.name, merge, report) {
                into.error_count += 1;
            }
        }

        // Aliases.
        for (alias, m) in from.keycodes.names.clone().iter().enumerate() {
            if !m.found || !m.is_alias {
                continue;
            }

            let def = KeyAliasDef {
                merge,
                alias: alias as Atom,
                real: m.real,
            };
            if !HandleAliasDef(into, &def, report) {
                into.error_count += 1;
            }
        }
    }
}

#[allow(non_snake_case)]
fn MergeIncludedKeycodes(
    into: &mut KeyNamesInfo,
    from: &mut KeyNamesInfo,
    merge: MergeMode,
    report: bool,
) {
    if from.error_count > 0 {
        into.error_count += from.error_count;
        return;
    }

    if into.name.is_none() {
        into.name = from.name.take();
    }

    // Merge key names.
    MergeKeycodeStores(into, from, merge, report);

    // Merge LED names.
    if into.num_led_names == 0 {
        let n = from.num_led_names as usize;
        into.led_names[..n].copy_from_slice(&from.led_names[..n]);
        into.num_led_names = from.num_led_names;
        from.num_led_names = 0;
    } else {
        for idx in 0..from.num_led_names {
            let ledi = &mut from.led_names[idx as usize];

            if ledi.name == XKB_ATOM_NONE {
                continue;
            }

            ledi.merge = merge;
            let ledi = *ledi;
            if !AddLedName(into, false, &ledi, idx, report) {
                into.error_count += 1;
            }
        }
    }
}

#[allow(non_snake_case)]
fn HandleIncludeKeycodes(info: &mut KeyNamesInfo, include: &IncludeStmt, report: bool) -> bool {
    if ExceedsIncludeMaxDepth(&info.ctx, info.include_depth) {
        info.error_count += 10;
        return false;
    }

    let mut included = KeyNamesInfo::new(&info.ctx, 0 /* unused */);
    included.name = include.stmt.clone();

    let mut stmt = Some(include);
    while let Some(s) = stmt {
        let Some(file) = ProcessIncludeFile(&info.ctx, s, FILE_TYPE_KEYCODES) else {
            info.error_count += 10;
            return false;
        };

        let mut next_incl = KeyNamesInfo::new(&info.ctx, info.include_depth + 1);

        HandleKeycodesFile(&mut next_incl, &file);

        MergeIncludedKeycodes(&mut included, &mut next_incl, s.merge, report);

        stmt = s.next_incl.as_deref();
    }

    MergeIncludedKeycodes(info, &mut included, include.merge, report);

    info.error_count == 0
}

#[allow(non_snake_case)]
fn HandleKeycodeDef(info: &mut KeyNamesInfo, stmt: &KeycodeDef, report: bool) -> bool {
    if stmt.value < 0 || stmt.value > XKB_KEYCODE_MAX as i64 {
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Illegal keycode {}: must be between 0..{}; Key ignored\n",
            stmt.value,
            XKB_KEYCODE_MAX
        );
        return false;
    }

    AddKeyName(info, stmt.value as Keycode, stmt.name, stmt.merge, report)
}

#[allow(non_snake_case)]
fn HandleAliasDef(info: &mut KeyNamesInfo, def: &KeyAliasDef, report: bool) -> bool {
    let match_name = info.keycodes.lookup_name(def.alias);
    if match_name.found {
        let clobber = def.merge != MERGE_AUGMENT;
        if match_name.is_alias {
            if def.real == match_name.real {
                if report {
                    log_warn!(
                        info.ctx,
                        XKB_WARNING_CONFLICTING_KEY_NAME,
                        "Alias of {} for {} declared more than once; First definition ignored\n",
                        KeyNameText(&info.ctx, def.alias),
                        KeyNameText(&info.ctx, def.real)
                    );
                }
            } else {
                let use_ = if clobber { def.real } else { match_name.real };
                let ignore = if clobber { match_name.real } else { def.real };

                if report {
                    log_warn!(
                        info.ctx,
                        XKB_WARNING_CONFLICTING_KEY_NAME,
                        "Multiple definitions for alias {}; Using {}, ignoring {}\n",
                        KeyNameText(&info.ctx, def.alias),
                        KeyNameText(&info.ctx, use_),
                        KeyNameText(&info.ctx, ignore)
                    );
                }

                info.keycodes.update_alias(def.alias, use_);
            }
            return true;
        } else {
            // There is already a real key with this name.
            //
            // Contrary to Xorg’s xkbcomp, keys and aliases share the same
            // namespace. So we need to resolve name conflicts as they arise,
            // while xkbcomp will resolve them just before copying aliases into
            // the keymap.
            //
            // Also contrary to xkbcomp, we enable aliases to override keys.
            if report {
                log_warn!(
                    info.ctx,
                    XKB_WARNING_CONFLICTING_KEY_NAME,
                    "Alias name {} already assigned to a real key; Using {}, ignoring {}\n",
                    KeyNameText(&info.ctx, def.alias),
                    if clobber { "alias" } else { "key" },
                    if clobber { "key" } else { "alias" }
                );
            }

            if clobber {
                // Note that we override the key even if the alias is proved
                // invalid afterwards. This would be a bug in the keycodes
                // files or rules, not libxkbcommon.
                info.keycodes.delete_key(match_name);
            } else {
                return true;
            }
        }
    }

    info.keycodes.insert_alias(def.alias, def.real)
}

#[allow(non_snake_case)]
fn HandleKeyNameVar(info: &mut KeyNamesInfo, stmt: &VarDef) -> bool {
    let mut elem = None;
    let mut field = None;
    let mut array_ndx = None;

    let Some(name) = &stmt.name else { return false };
    if !ExprResolveLhs(&info.ctx, name, &mut elem, &mut field, &mut array_ndx) {
        return false;
    }
    let field = field.unwrap_or_default();

    if let Some(elem) = elem {
        log_err!(
            info.ctx,
            XKB_ERROR_GLOBAL_DEFAULTS_WRONG_SCOPE,
            "Cannot set global defaults for \"{}\" element; Assignment to \"{}.{}\" ignored\n",
            elem,
            elem,
            field
        );
        return false;
    }

    if !istreq(&field, "minimum") && !istreq(&field, "maximum") {
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_DEFAULT_FIELD,
            "Default defined for unknown field \"{}\"; Ignored\n",
            field
        );
        return false;
    }

    // We ignore explicit min/max statements, we always use computed.
    true
}

#[allow(non_snake_case)]
fn HandleLedNameDef(info: &mut KeyNamesInfo, def: &LedNameDef, report: bool) -> bool {
    if def.ndx < 1 || def.ndx > XKB_MAX_LEDS as i64 {
        info.error_count += 1;
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Illegal indicator index ({}) specified; must be between 1 .. {}; Ignored\n",
            def.ndx,
            XKB_MAX_LEDS
        );
        return false;
    }

    let mut name = XKB_ATOM_NONE;
    if !ExprResolveString(&info.ctx, &def.name, &mut name) {
        let buf = format!("{}", def.ndx);
        info.error_count += 1;
        return ReportBadType(
            &info.ctx,
            XKB_ERROR_WRONG_FIELD_TYPE,
            "indicator",
            "name",
            &buf,
            "string",
        );
    }

    let ledi = LedNameInfo {
        merge: def.merge,
        name,
    };
    AddLedName(info, true, &ledi, (def.ndx - 1) as LedIndex, report)
}

#[allow(non_snake_case)]
fn HandleKeycodesFile(info: &mut KeyNamesInfo, file: &XkbFile) {
    // Conflicts in the same file probably require more attention than conflicts
    // with included files.
    let verbosity = xkb_context_get_log_verbosity(&info.ctx);
    let report_same_file = verbosity > 0;
    let report_include = verbosity > 7;

    info.name = file.name.clone();

    for stmt in &file.defs {
        let ok = match stmt {
            Stmt::Include(s) => HandleIncludeKeycodes(info, s, report_include),
            Stmt::Keycode(s) => HandleKeycodeDef(info, s, report_same_file),
            Stmt::Alias(s) => HandleAliasDef(info, s, report_same_file),
            Stmt::Var(s) => HandleKeyNameVar(info, s),
            Stmt::LedName(s) => HandleLedNameDef(info, s, report_same_file),
            _ => {
                log_err!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Keycode files may define key and indicator names only; Ignoring {}\n",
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
                XKB_LOG_MESSAGE_NO_ID,
                "Abandoning keycodes file \"{}\"\n",
                safe_map_name(file)
            );
            break;
        }
    }
}

#[allow(
    non_snake_case,
    clippy::needless_late_init,
    clippy::explicit_counter_loop
)]
fn CopyKeyNamesToKeymap(keymap: &mut Keymap, info: &KeyNamesInfo) -> bool {
    let num_keys: usize;
    if info.keycodes.low.is_empty() && info.keycodes.high.is_empty() {
        // If the keymap has no keys, let’s just use the safest pair we know.
        keymap.min_key_code = 8;
        keymap.max_key_code = 255;
        keymap.num_keys_low = keymap.max_key_code + 1;
        num_keys = keymap.num_keys_low as usize;
    } else {
        keymap.min_key_code = info.keycodes.min;
        keymap.max_key_code = match info.keycodes.high.last() {
            None => info.keycodes.low.len() as Keycode - 1,
            Some(e) => e.keycode,
        };
        keymap.num_keys_low = info.keycodes.low.len() as Keycode;
        num_keys = keymap.num_keys_low as usize + info.keycodes.high.len();
    }

    let mut keys = vec![Key::default(); num_keys];

    // Low keycodes
    for kc in keymap.min_key_code..keymap.num_keys_low {
        keys[kc as usize].keycode = kc;
    }

    let mut kc = info.keycodes.min;
    while (kc as usize) < info.keycodes.low.len() {
        keys[kc as usize].name = info.keycodes.low[kc as usize];
        kc += 1;
    }

    // High keycodes
    let mut idx = keymap.num_keys_low as usize; // First high keycode index
    for entry in &info.keycodes.high {
        keys[idx].keycode = entry.keycode;
        keys[idx].name = entry.name;
        idx += 1;
    }

    keymap.keys = keys;
    true
}

#[allow(non_snake_case)]
fn CopyKeycodeNameLUT(keymap: &mut Keymap, info: &mut KeyNamesInfo) -> bool {
    for name in 0..info.keycodes.names.len() {
        let m = info.keycodes.names[name];
        if !m.found {
            continue;
        }

        if m.is_alias {
            // Do some sanity checking on the aliases. We can’t do it before
            // because keys and their aliases may be added out-of-order.

            // Check that ->real is a key.
            let match_real = info.keycodes.lookup_name(m.real);
            if !match_real.found {
                log_vrb!(
                    info.ctx,
                    XKB_LOG_VERBOSITY_DETAILED,
                    XKB_WARNING_UNDEFINED_KEYCODE,
                    "Attempt to alias {} to non-existent key {}; Ignored\n",
                    KeyNameText(&info.ctx, name as Atom),
                    KeyNameText(&info.ctx, m.real)
                );
                info.keycodes.names[name].found = false;
                continue;
            }
        } else if !m.low {
            // Update to final index in keymap::keys
            info.keycodes.names[name].index += keymap.num_keys_low;
        }
    }

    keymap.key_names = std::mem::take(&mut info.keycodes.names);
    keymap.key_names.shrink_to_fit();
    true
}

#[allow(non_snake_case)]
fn CopyLedNamesToKeymap(keymap: &mut Keymap, info: &KeyNamesInfo) -> bool {
    keymap.num_leds = info.num_led_names;
    for idx in 0..info.num_led_names {
        let ledi = &info.led_names[idx as usize];

        if ledi.name == XKB_ATOM_NONE {
            continue;
        }

        keymap.leds[idx as usize].name = ledi.name;
    }

    true
}

#[allow(non_snake_case)]
fn CopyKeyNamesInfoToKeymap(keymap: &mut Keymap, info: &mut KeyNamesInfo) -> bool {
    // This function trashes keymap on error, but that's OK.
    if !CopyKeyNamesToKeymap(keymap, info)
        || !CopyKeycodeNameLUT(keymap, info)
        || !CopyLedNamesToKeymap(keymap, info)
    {
        return false;
    }

    keymap.keycodes_section_name = info.name.clone();
    XkbEscapeMapName(keymap.keycodes_section_name.as_mut());
    true
}

#[allow(non_snake_case)]
pub fn CompileKeycodes(file: Option<&XkbFile>, keymap: &mut Keymap) -> bool {
    let mut info = KeyNamesInfo::new(&keymap.ctx, 0);

    if let Some(file) = file {
        HandleKeycodesFile(&mut info, file);
    }

    if info.error_count != 0 {
        return false;
    }

    CopyKeyNamesInfoToKeymap(keymap, &mut info)
}
