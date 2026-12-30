// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/compat.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the pointer comparisons `si == &info->default_interp` and `ledi == &info->default_led`
// PORT: become an explicit `is_default` argument; merges into an element of `info` work on a
// PORT: copy that is written back, so that `info` can be borrowed for logging meanwhile.

//! Compilation of the `xkb_compatibility` section.

use std::rc::Rc;

use crate::atom::XKB_ATOM_NONE;
use crate::context::{Context, xkb_atom_text, xkb_context_get_log_verbosity};
use crate::keymap::*;
use crate::keymap_priv::XkbEscapeMapName;
use crate::messages_codes::*;
use crate::text::{
    CTRL_MASK_NAMES, GROUP_COMPONENT_MASK_NAMES, KeysymText, LookupString,
    MOD_COMPONENT_MASK_NAMES, ModMaskText, SIMatchText, SYM_INTERPRET_MATCH_MASK_NAMES,
    USE_MOD_MAP_VALUE_NAMES,
};
use crate::utils::istreq;
use crate::xkbcommon::xkbcommon::{
    KeymapFormat, LedIndex, ModIndex, ModMask, XKB_MOD_INVALID, XKB_STATE_LAYOUT_EFFECTIVE,
    XKB_STATE_MODS_EFFECTIVE,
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
use crate::xkbcomp::xkbcomp::{ReportBadField, ReportBadType, ReportNotArray, safe_map_name};

/// `enum si_field`.
type SiField = u32;
const SI_FIELD_VIRTUAL_MOD: SiField = 1 << 0;
const SI_FIELD_ACTION: SiField = 1 << 1;
const SI_FIELD_AUTO_REPEAT: SiField = 1 << 2;
const SI_FIELD_LEVEL_ONE_ONLY: SiField = 1 << 3;

#[derive(Clone, Debug, Default)]
struct SymInterpInfo {
    defined: SiField,
    merge: MergeMode,

    interp: SymInterpret,
}

/// `enum led_field`.
type LedField = u32;
const LED_FIELD_MODS: LedField = 1 << 0;
const LED_FIELD_GROUPS: LedField = 1 << 1;
const LED_FIELD_CTRLS: LedField = 1 << 2;

#[derive(Clone, Copy, Debug, Default)]
struct LedInfo {
    defined: LedField,
    merge: MergeMode,

    led: Led,
}

struct CompatInfo {
    name: Option<String>,
    error_count: i32,
    include_depth: u32,
    default_interp: SymInterpInfo,
    interps: Vec<SymInterpInfo>,
    default_led: LedInfo,
    leds: [LedInfo; XKB_MAX_LEDS as usize],
    num_leds: LedIndex,
    default_actions: ActionsInfo,
    mods: ModSet,

    format: KeymapFormat,
    ctx: Rc<Context>,
}

#[allow(non_snake_case)]
fn siText(si: &SymInterpInfo, info: &CompatInfo, is_default: bool) -> String {
    if is_default {
        return "default".to_owned();
    }

    let mut s = format!(
        "{}+{}({})",
        KeysymText(&info.ctx, si.interp.sym),
        SIMatchText(si.interp.match_).unwrap_or("(null)"),
        ModMaskText(&info.ctx, MOD_BOTH, &info.mods, si.interp.mods)
    );
    // snprintf into a 128-byte buffer
    if s.len() > 127 {
        let mut end = 127;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

#[allow(non_snake_case)]
fn ReportSINotArray(info: &CompatInfo, si: &SymInterpInfo, is_default: bool, field: &str) -> bool {
    ReportNotArray(
        &info.ctx,
        "symbol interpretation",
        field,
        &siText(si, info, is_default),
    )
}

#[allow(non_snake_case)]
fn ReportSIBadType(
    info: &CompatInfo,
    si: &SymInterpInfo,
    is_default: bool,
    field: &str,
    wanted: &str,
) -> bool {
    ReportBadType(
        &info.ctx,
        XKB_ERROR_WRONG_FIELD_TYPE,
        "symbol interpretation",
        field,
        &siText(si, info, is_default),
        wanted,
    )
}

#[allow(non_snake_case)]
fn LEDText(info: &CompatInfo, ledi: &LedInfo, is_default: bool) -> Rc<str> {
    if is_default {
        Rc::from("default")
    } else {
        xkb_atom_text(&info.ctx, ledi.led.name).unwrap_or_else(|| Rc::from("(null)"))
    }
}

#[allow(non_snake_case)]
fn ReportLedBadType(
    info: &CompatInfo,
    ledi: &LedInfo,
    is_default: bool,
    field: &str,
    wanted: &str,
) -> bool {
    ReportBadType(
        &info.ctx,
        XKB_ERROR_WRONG_FIELD_TYPE,
        "indicator map",
        field,
        &LEDText(info, ledi, is_default),
        wanted,
    )
}

#[allow(non_snake_case)]
fn ReportLedNotArray(info: &CompatInfo, ledi: &LedInfo, is_default: bool, field: &str) -> bool {
    ReportNotArray(
        &info.ctx,
        "indicator map",
        field,
        &LEDText(info, ledi, is_default),
    )
}

#[allow(non_snake_case)]
fn InitInterp() -> SymInterpInfo {
    let mut info = SymInterpInfo {
        merge: MERGE_DEFAULT,
        ..Default::default()
    }; // Unused
    info.interp.virtual_mod = XKB_MOD_INVALID;
    info
}

#[allow(non_snake_case)]
fn InitLED() -> LedInfo {
    LedInfo {
        merge: MERGE_DEFAULT,
        ..Default::default()
    } // Unused
}

impl CompatInfo {
    /// `InitCompatInfo`.
    fn new(ctx: &Rc<Context>, include_depth: u32, format: KeymapFormat, mods: &ModSet) -> Self {
        let mut info = Self {
            name: None,
            error_count: 0,
            include_depth,
            default_interp: InitInterp(),
            interps: Vec::new(),
            default_led: InitLED(),
            leds: [LedInfo::default(); XKB_MAX_LEDS as usize],
            num_leds: 0,
            default_actions: InitActionsInfo(),
            mods: ModSet::default(),
            format,
            ctx: ctx.clone(),
        };
        InitVMods(&mut info.mods, mods, include_depth > 0);
        info
    }
}

#[allow(non_snake_case)]
fn FindMatchingInterp(info: &CompatInfo, new: &SymInterpInfo) -> Option<usize> {
    info.interps.iter().position(|old| {
        old.interp.sym == new.interp.sym
            && old.interp.mods == new.interp.mods
            && old.interp.match_ == new.interp.match_
    })
}

#[allow(non_snake_case)]
fn UseNewInterpField(
    field: SiField,
    old: SiField,
    new: SiField,
    clobber: bool,
    report: bool,
    collide: &mut SiField,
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
fn MergeInterp(
    info: &CompatInfo,
    old: &mut SymInterpInfo,
    old_is_default: bool,
    new: &mut SymInterpInfo,
    same_file: bool,
) -> bool {
    let clobber = new.merge != MERGE_AUGMENT;
    let verbosity = xkb_context_get_log_verbosity(&info.ctx);
    let report = (same_file && verbosity > 0) || verbosity > 9;
    let mut collide: SiField = 0;

    if new.merge == MERGE_REPLACE {
        if report {
            log_warn!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Multiple definitions for \"{}\"; Earlier interpretation ignored\n",
                siText(new, info, false)
            );
        }
        *old = new.clone();
        return true;
    }

    if UseNewInterpField(
        SI_FIELD_VIRTUAL_MOD,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.interp.virtual_mod = new.interp.virtual_mod;
        old.defined |= SI_FIELD_VIRTUAL_MOD;
    }
    if UseNewInterpField(
        SI_FIELD_ACTION,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.interp.actions = std::mem::take(&mut new.interp.actions);
        old.defined |= SI_FIELD_ACTION;
    }
    if UseNewInterpField(
        SI_FIELD_AUTO_REPEAT,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.interp.repeat = new.interp.repeat;
        old.defined |= SI_FIELD_AUTO_REPEAT;
    }
    if UseNewInterpField(
        SI_FIELD_LEVEL_ONE_ONLY,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.interp.level_one_only = new.interp.level_one_only;
        old.defined |= SI_FIELD_LEVEL_ONE_ONLY;
    }

    if collide != 0 {
        log_warn!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Multiple interpretations of \"{}\"; Using {} definition for duplicate fields\n",
            siText(old, info, old_is_default),
            if clobber { "last" } else { "first" }
        );
    }

    true
}

#[allow(non_snake_case)]
fn AddInterp(info: &mut CompatInfo, new: &mut SymInterpInfo, same_file: bool) -> bool {
    if let Some(i) = FindMatchingInterp(info, new) {
        let mut old = info.interps[i].clone();
        let r = MergeInterp(info, &mut old, false, new, same_file);
        info.interps[i] = old;
        return r;
    }

    info.interps.push(new.clone());
    true
}

#[allow(non_snake_case)]
fn ResolveStateAndPredicate(
    expr: Option<&ExprDef>,
    pred_rtrn: &mut MatchOperation,
    mods_rtrn: &mut ModMask,
    info: &CompatInfo,
) -> bool {
    let Some(mut expr) = expr else {
        *pred_rtrn = MATCH_ANY_OR_NONE;
        *mods_rtrn = MOD_REAL_MASK_ALL;
        return true;
    };

    *pred_rtrn = MATCH_EXACTLY;
    match expr {
        ExprDef::Action { name, args } => {
            let pred_txt = xkb_atom_text(&info.ctx, *name);
            let pred = LookupString(SYM_INTERPRET_MATCH_MASK_NAMES, pred_txt.as_deref());
            match pred {
                Some(pred) if args.len() == 1 => {
                    *pred_rtrn = pred;
                    expr = &args[0];
                }
                _ => {
                    log_err!(
                        info.ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "Illegal modifier predicate \"{}\"; Ignored\n",
                        pred_txt.as_deref().unwrap_or("(null)")
                    );
                    return false;
                }
            }
        }
        ExprDef::Ident(ident) => {
            let pred_txt = xkb_atom_text(&info.ctx, *ident);
            if pred_txt.is_some_and(|p| istreq(&p, "any")) {
                *pred_rtrn = MATCH_ANY;
                *mods_rtrn = MOD_REAL_MASK_ALL;
                return true;
            }
        }
        _ => {}
    }

    ExprResolveModMask(&info.ctx, expr, MOD_REAL, &info.mods, mods_rtrn)
}

#[allow(non_snake_case)]
fn UseNewLEDField(
    field: LedField,
    old: LedField,
    new: LedField,
    clobber: bool,
    report: bool,
    collide: &mut LedField,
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
fn MergeLedMap(
    info: &CompatInfo,
    old: &mut LedInfo,
    old_is_default: bool,
    new: &LedInfo,
    same_file: bool,
) -> bool {
    let clobber = new.merge != MERGE_AUGMENT;
    let verbosity = xkb_context_get_log_verbosity(&info.ctx);
    let report = (same_file && verbosity > 0) || verbosity > 9;

    if old.led.mods.mods == new.led.mods.mods
        && old.led.groups == new.led.groups
        && old.led.ctrls == new.led.ctrls
        && old.led.which_mods == new.led.which_mods
        && old.led.which_groups == new.led.which_groups
    {
        old.defined |= new.defined;
        return true;
    }

    if new.merge == MERGE_REPLACE {
        if report {
            log_warn!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Map for indicator {} redefined; Earlier definition ignored\n",
                LEDText(info, old, old_is_default)
            );
        }
        *old = *new;
        return true;
    }

    let mut collide: LedField = 0;
    if UseNewLEDField(
        LED_FIELD_MODS,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.led.which_mods = new.led.which_mods;
        old.led.mods = new.led.mods;
        old.defined |= LED_FIELD_MODS;
    }
    if UseNewLEDField(
        LED_FIELD_GROUPS,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.led.which_groups = new.led.which_groups;
        old.led.groups = new.led.groups;
        old.defined |= LED_FIELD_GROUPS;
    }
    if UseNewLEDField(
        LED_FIELD_CTRLS,
        old.defined,
        new.defined,
        clobber,
        report,
        &mut collide,
    ) {
        old.led.ctrls = new.led.ctrls;
        old.defined |= LED_FIELD_CTRLS;
    }

    if collide != 0 {
        log_warn!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Map for indicator {} redefined; Using {} definition for duplicate fields\n",
            LEDText(info, old, old_is_default),
            if clobber { "last" } else { "first" }
        );
    }

    true
}

#[allow(non_snake_case)]
fn AddLedMap(info: &mut CompatInfo, new: &LedInfo, same_file: bool) -> bool {
    for i in 0..info.num_leds as usize {
        if info.leds[i].led.name != new.led.name {
            continue;
        }

        let mut old = info.leds[i];
        let r = MergeLedMap(info, &mut old, false, new, same_file);
        info.leds[i] = old;
        return r;
    }

    if info.num_leds >= XKB_MAX_LEDS {
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Too many LEDs defined (maximum {})\n",
            XKB_MAX_LEDS
        );
        return false;
    }
    info.leds[info.num_leds as usize] = *new;
    info.num_leds += 1;
    true
}

#[allow(non_snake_case)]
fn MergeIncludedCompatMaps(into: &mut CompatInfo, from: &mut CompatInfo, merge: MergeMode) {
    if from.error_count > 0 {
        into.error_count += from.error_count;
        return;
    }

    MergeModSets(&into.ctx, &mut into.mods, &from.mods, merge);

    if into.name.is_none() {
        into.name = from.name.take();
    }

    if into.interps.is_empty() {
        into.interps = std::mem::take(&mut from.interps);
    } else {
        for si in &mut from.interps {
            si.merge = merge;
            if !AddInterp(into, si, false) {
                into.error_count += 1;
            }
        }
    }

    if into.num_leds == 0 {
        let n = from.num_leds as usize;
        into.leds[..n].copy_from_slice(&from.leds[..n]);
        into.num_leds = from.num_leds;
        from.num_leds = 0;
    } else {
        for i in 0..from.num_leds as usize {
            let ledi = &mut from.leds[i];
            ledi.merge = merge;
            let ledi = *ledi;
            if !AddLedMap(into, &ledi, false) {
                into.error_count += 1;
            }
        }
    }
}

#[allow(non_snake_case)]
fn HandleIncludeCompatMap(info: &mut CompatInfo, include: &IncludeStmt) -> bool {
    if ExceedsIncludeMaxDepth(&info.ctx, info.include_depth) {
        info.error_count += 10;
        return false;
    }

    let mut included = CompatInfo::new(&info.ctx, info.include_depth + 1, info.format, &info.mods);
    included.name = include.stmt.clone();

    let mut stmt = Some(include);
    while let Some(s) = stmt {
        let Some(file) = ProcessIncludeFile(&info.ctx, s, FILE_TYPE_COMPAT) else {
            info.error_count += 10;
            return false;
        };

        let mut next_incl = CompatInfo::new(
            &info.ctx,
            info.include_depth + 1,
            info.format,
            &included.mods,
        );
        next_incl.default_interp = info.default_interp.clone();
        next_incl.default_led = info.default_led;

        HandleCompatMapFile(&mut next_incl, &file);

        MergeIncludedCompatMaps(&mut included, &mut next_incl, s.merge);

        stmt = s.next_incl.as_deref();
    }

    MergeIncludedCompatMaps(info, &mut included, include.merge);

    info.error_count == 0
}

#[allow(non_snake_case)]
fn SetInterpField(
    info: &mut CompatInfo,
    si: &mut SymInterpInfo,
    field: &str,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    if istreq(field, "action") {
        if array_ndx.is_some() {
            return ReportSINotArray(info, si, false, field);
        }

        if let ExprDef::ActionList(acts) = value {
            let num_actions = acts.len();

            if num_actions > MAX_ACTIONS_PER_LEVEL as usize {
                log_err!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Interpret {} has too many actions; expected max {}, got: {}\n",
                    siText(si, info, false),
                    MAX_ACTIONS_PER_LEVEL,
                    num_actions
                );
                return false;
            }

            si.interp.actions = Vec::new();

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
                    return false;
                }
                if to_act.type_ == ACTION_TYPE_NONE {
                    // Drop action
                } else if num_actions == 1 {
                    // Only one action: do not allocate
                    si.interp.actions = vec![to_act];
                } else {
                    actions.push(to_act);
                }
            }
            match actions.len() {
                0 => {
                    // No action or exactly one action: already processed
                }
                1 => {
                    // One action: some actions were dropped
                    // PORT: upstream reads `darray_item(actions, 1)`, past the end; the
                    // PORT: single remaining action (index 0) is used.
                    si.interp.actions = actions;
                }
                _ => {
                    // Multiple actions; no NoAction() left
                    actions.shrink_to_fit();
                    si.interp.actions = actions;
                }
            }
        } else {
            let mut act = Action::default();
            if HandleActionDef(
                &info.ctx,
                info.format,
                &info.default_actions,
                &info.mods,
                value,
                &mut act,
            ) {
                si.interp.actions = if act.type_ != ACTION_TYPE_NONE {
                    vec![act]
                } else {
                    Vec::new()
                };
            } else {
                return false;
            }
        }

        si.defined |= SI_FIELD_ACTION;
    } else if istreq(field, "virtualmodifier") || istreq(field, "virtualmod") {
        if array_ndx.is_some() {
            return ReportSINotArray(info, si, false, field);
        }

        let mut ndx: ModIndex = 0;
        if !ExprResolveMod(&info.ctx, value, MOD_VIRT, &info.mods, &mut ndx) {
            return ReportSIBadType(info, si, false, field, "virtual modifier");
        }

        si.interp.virtual_mod = ndx;
        si.defined |= SI_FIELD_VIRTUAL_MOD;
    } else if istreq(field, "repeat") {
        let mut set = false;

        if array_ndx.is_some() {
            return ReportSINotArray(info, si, false, field);
        }

        if !ExprResolveBoolean(&info.ctx, value, &mut set) {
            return ReportSIBadType(info, si, false, field, "boolean");
        }

        si.interp.repeat = set;

        si.defined |= SI_FIELD_AUTO_REPEAT;
    } else if istreq(field, "locking") {
        log_dbg!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "The \"locking\" field in symbol interpretation is unsupported; Ignored\n"
        );
    } else if istreq(field, "usemodmap") || istreq(field, "usemodmapmods") {
        let mut val: u32 = 0;

        if array_ndx.is_some() {
            return ReportSINotArray(info, si, false, field);
        }

        if !ExprResolveEnum(&info.ctx, value, &mut val, USE_MOD_MAP_VALUE_NAMES) {
            return ReportSIBadType(info, si, false, field, "level specification");
        }

        si.interp.level_one_only = val != 0;
        si.defined |= SI_FIELD_LEVEL_ONE_ONLY;
    } else {
        return ReportBadField(
            &info.ctx,
            "symbol interpretation",
            field,
            &siText(si, info, false),
        );
    }

    true
}

#[allow(non_snake_case)]
fn SetLedMapField(
    info: &mut CompatInfo,
    ledi: &mut LedInfo,
    is_default: bool,
    field: &str,
    array_ndx: Option<&ExprDef>,
    value: &ExprDef,
) -> bool {
    let mut ok = true;

    if istreq(field, "modifiers") || istreq(field, "mods") {
        if array_ndx.is_some() {
            return ReportLedNotArray(info, ledi, is_default, field);
        }

        if !ExprResolveModMask(
            &info.ctx,
            value,
            MOD_BOTH,
            &info.mods,
            &mut ledi.led.mods.mods,
        ) {
            return ReportLedBadType(info, ledi, is_default, field, "modifier mask");
        }

        ledi.defined |= LED_FIELD_MODS;
    } else if istreq(field, "groups") {
        let mut mask: u32 = 0;

        if array_ndx.is_some() {
            return ReportLedNotArray(info, ledi, is_default, field);
        }

        let max_groups = format_max_groups(info.format);
        if !ExprResolveGroupMask(&info.ctx, max_groups, value, &mut mask) {
            return ReportLedBadType(info, ledi, is_default, field, "group mask");
        }

        ledi.led.groups = mask;
        ledi.defined |= LED_FIELD_GROUPS;
    } else if istreq(field, "controls") || istreq(field, "ctrls") {
        let mut mask: u32 = 0;

        if array_ndx.is_some() {
            return ReportLedNotArray(info, ledi, is_default, field);
        }

        if !ExprResolveMask(&info.ctx, value, &mut mask, CTRL_MASK_NAMES) {
            return ReportLedBadType(info, ledi, is_default, field, "controls mask");
        }

        ledi.led.ctrls = mask;
        ledi.defined |= LED_FIELD_CTRLS;
    } else if istreq(field, "allowexplicit") {
        log_dbg!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "The \"allowExplicit\" field in indicator statements is unsupported; Ignored\n"
        );
    } else if istreq(field, "whichmodstate") || istreq(field, "whichmodifierstate") {
        let mut mask: u32 = 0;

        if array_ndx.is_some() {
            return ReportLedNotArray(info, ledi, is_default, field);
        }

        if !ExprResolveMask(&info.ctx, value, &mut mask, MOD_COMPONENT_MASK_NAMES) {
            return ReportLedBadType(
                info,
                ledi,
                is_default,
                field,
                "mask of modifier state components",
            );
        }

        ledi.led.which_mods = mask;
    } else if istreq(field, "whichgroupstate") {
        let mut mask: u32 = 0;

        if array_ndx.is_some() {
            return ReportLedNotArray(info, ledi, is_default, field);
        }

        if !ExprResolveMask(&info.ctx, value, &mut mask, GROUP_COMPONENT_MASK_NAMES) {
            return ReportLedBadType(
                info,
                ledi,
                is_default,
                field,
                "mask of group state components",
            );
        }

        ledi.led.which_groups = mask;
    } else if istreq(field, "driveskbd")
        || istreq(field, "driveskeyboard")
        || istreq(field, "leddriveskbd")
        || istreq(field, "leddriveskeyboard")
        || istreq(field, "indicatordriveskbd")
        || istreq(field, "indicatordriveskeyboard")
    {
        log_dbg!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "The \"{}\" field in indicator statements is unsupported; Ignored\n",
            field
        );
    } else if istreq(field, "index") {
        // Users should see this, it might cause unexpected behavior.
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "The \"index\" field in indicator statements is unsupported; Ignored\n"
        );
    } else {
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Unknown field \"{}\" in map for {} indicator; Definition ignored\n",
            field,
            LEDText(info, ledi, is_default)
        );
        ok = false;
    }

    ok
}

#[allow(non_snake_case)]
fn HandleGlobalVar(info: &mut CompatInfo, stmt: &VarDef) -> bool {
    let mut elem = None;
    let mut field = None;
    let mut ndx = None;

    let resolved = match &stmt.name {
        Some(name) => ExprResolveLhs(&info.ctx, name, &mut elem, &mut field, &mut ndx),
        None => false,
    };
    let field = field.unwrap_or_else(|| "(null)".to_owned());
    let Some(value) = &stmt.value else {
        return false;
    };
    if !resolved {
        false
    } else if elem.as_deref().is_some_and(|e| istreq(e, "interpret")) {
        let mut temp = InitInterp();
        // Do not replace the whole interpret, only the current field
        temp.merge = if temp.merge == MERGE_REPLACE {
            MERGE_OVERRIDE
        } else {
            stmt.merge
        };
        let ret = SetInterpField(info, &mut temp, &field, ndx, value);
        let mut dflt = info.default_interp.clone();
        MergeInterp(info, &mut dflt, true, &mut temp, true);
        info.default_interp = dflt;
        ret
    } else if elem.as_deref().is_some_and(|e| istreq(e, "indicator")) {
        let mut temp = InitLED();
        // Do not replace the whole LED, only the current field
        temp.merge = if temp.merge == MERGE_REPLACE {
            MERGE_OVERRIDE
        } else {
            stmt.merge
        };
        let ret = SetLedMapField(info, &mut temp, false, &field, ndx, value);
        let mut dflt = info.default_led;
        MergeLedMap(info, &mut dflt, true, &temp, true);
        info.default_led = dflt;
        ret
    } else if let Some(elem) = &elem {
        let mods = info.mods;
        SetDefaultActionField(
            &info.ctx,
            info.format,
            &mut info.default_actions,
            &mods,
            elem,
            &field,
            ndx,
            value,
            stmt.merge,
        )
    } else {
        log_err!(
            info.ctx,
            XKB_ERROR_UNKNOWN_DEFAULT_FIELD,
            "Default defined for unknown field \"{}\"; Ignored\n",
            field
        );
        false
    }
}

#[allow(non_snake_case)]
fn HandleInterpBody(info: &mut CompatInfo, defs: &[VarDef], si: &mut SymInterpInfo) -> bool {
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
            ok = false;
            continue;
        }
        let field = field.unwrap_or_default();
        if let Some(elem) = elem {
            log_err!(
                info.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Cannot set a global default value for \"{}\" element from within an interpret statement; Move assignment to \"{}.{}\" to the global file scope\n",
                elem,
                elem,
                field
            );
            ok = false;
            continue;
        }
        let Some(value) = &def.value else {
            ok = false;
            continue;
        };
        if !SetInterpField(info, si, &field, array_ndx, value) {
            ok = false;
        }
    }

    ok
}

#[allow(non_snake_case)]
fn HandleInterpDef(info: &mut CompatInfo, def: &InterpDef) -> bool {
    let mut pred: MatchOperation = 0;
    let mut mods: ModMask = 0;

    if !ResolveStateAndPredicate(def.match_.as_ref(), &mut pred, &mut mods, info) {
        log_err!(
            info.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Couldn't determine matching modifiers; Symbol interpretation ignored\n"
        );
        return false;
    }

    let mut si = info.default_interp.clone();
    si.merge = def.merge;
    si.interp.sym = def.sym;
    si.interp.match_ = pred;
    si.interp.mods = mods;

    if !HandleInterpBody(info, &def.def, &mut si) {
        info.error_count += 1;
        return false;
    }

    if !AddInterp(info, &mut si, true) {
        info.error_count += 1;
        return false;
    }

    true
}

#[allow(non_snake_case)]
fn HandleLedMapDef(info: &mut CompatInfo, def: &LedMapDef) -> bool {
    let mut ledi = info.default_led;
    ledi.merge = def.merge;
    ledi.led.name = def.name;

    let mut ok = true;
    for var in &def.body {
        let mut elem = None;
        let mut field = None;
        let mut array_ndx = None;
        let resolved = match &var.name {
            Some(name) => ExprResolveLhs(&info.ctx, name, &mut elem, &mut field, &mut array_ndx),
            None => false,
        };
        if !resolved {
            ok = false;
            continue;
        }
        let field = field.unwrap_or_default();

        if let Some(elem) = elem {
            log_err!(
                info.ctx,
                XKB_ERROR_GLOBAL_DEFAULTS_WRONG_SCOPE,
                "Cannot set defaults for \"{}\" element in indicator map; Assignment to {}.{} ignored\n",
                elem,
                elem,
                field
            );
            ok = false;
        } else {
            let Some(value) = &var.value else {
                ok = false;
                continue;
            };
            ok = SetLedMapField(info, &mut ledi, false, &field, array_ndx, value) && ok;
        }
    }

    if ok {
        return AddLedMap(info, &ledi, true);
    }

    false
}

#[allow(non_snake_case)]
fn HandleCompatMapFile(info: &mut CompatInfo, file: &XkbFile) {
    info.name = file.name.clone();

    for stmt in &file.defs {
        let ok = match stmt {
            Stmt::Include(s) => HandleIncludeCompatMap(info, s),
            Stmt::Interp(s) => HandleInterpDef(info, s),
            Stmt::GroupCompat(_) => {
                log_dbg!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "The \"group\" statement in compat is unsupported; Ignored\n"
                );
                true
            }
            Stmt::LedMap(s) => HandleLedMapDef(info, s),
            Stmt::Var(s) => HandleGlobalVar(info, s),
            Stmt::VMod(s) => HandleVModDef(&info.ctx, &mut info.mods, s),
            _ => {
                log_err!(
                    info.ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Compat files may not include other types; Ignoring {}\n",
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
                "Abandoning compatibility map \"{}\"\n",
                safe_map_name(file)
            );
            break;
        }
    }
}

#[allow(non_snake_case)]
fn CopyInterps(
    info: &CompatInfo,
    need_symbol: bool,
    pred: MatchOperation,
    collect: &mut Vec<SymInterpret>,
) {
    for si in &info.interps {
        if si.interp.match_ == pred && (si.interp.sym != XKB_KEY_NoSymbol) == need_symbol {
            collect.push(si.interp.clone());
        }
    }
}

#[allow(non_snake_case)]
fn CopyLedMapDefsToKeymap(keymap: &mut Keymap, info: &CompatInfo) {
    for idx in 0..info.num_leds as usize {
        let ledi = &info.leds[idx];

        // Find the LED with the given name, if it was already declared
        // in keycodes.
        let mut i = (0..keymap.num_leds as usize)
            .find(|&i| keymap.leds[i].name == ledi.led.name)
            .unwrap_or(keymap.num_leds as usize);

        // Not previously declared; create it with next free index.
        if i >= keymap.num_leds as usize {
            log_dbg!(
                keymap.ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Indicator name \"{}\" was not declared in the keycodes section; Adding new indicator\n",
                LEDText(info, ledi, false)
            );

            i = (0..keymap.num_leds as usize)
                .find(|&i| keymap.leds[i].name == XKB_ATOM_NONE)
                .unwrap_or(keymap.num_leds as usize);

            if i >= keymap.num_leds as usize {
                // Not place to put it; ignore.
                if i >= XKB_MAX_LEDS as usize {
                    log_err!(
                        keymap.ctx,
                        XKB_LOG_MESSAGE_NO_ID,
                        "Too many indicators (maximum is {}); Indicator name \"{}\" ignored\n",
                        XKB_MAX_LEDS,
                        LEDText(info, ledi, false)
                    );
                    continue;
                }

                // Add a new LED.
                i = keymap.num_leds as usize;
                keymap.num_leds += 1;
            }
        }

        let led = &mut keymap.leds[i];
        *led = ledi.led;
        if led.groups != 0 && led.which_groups == 0 {
            led.which_groups = XKB_STATE_LAYOUT_EFFECTIVE;
        }
        if led.mods.mods != 0 && led.which_mods == 0 {
            led.which_mods = XKB_STATE_MODS_EFFECTIVE;
        }
    }
}

#[allow(non_snake_case)]
fn CopyCompatToKeymap(keymap: &mut Keymap, info: &CompatInfo) -> bool {
    keymap.compat_section_name = info.name.clone();
    XkbEscapeMapName(keymap.compat_section_name.as_mut());

    keymap.mods = info.mods;

    if !info.interps.is_empty() {
        let mut collect = Vec::new();

        // Most specific to least specific.
        CopyInterps(info, true, MATCH_EXACTLY, &mut collect);
        CopyInterps(info, true, MATCH_ALL, &mut collect);
        CopyInterps(info, true, MATCH_NONE, &mut collect);
        CopyInterps(info, true, MATCH_ANY, &mut collect);
        CopyInterps(info, true, MATCH_ANY_OR_NONE, &mut collect);
        CopyInterps(info, false, MATCH_EXACTLY, &mut collect);
        CopyInterps(info, false, MATCH_ALL, &mut collect);
        CopyInterps(info, false, MATCH_NONE, &mut collect);
        CopyInterps(info, false, MATCH_ANY, &mut collect);
        CopyInterps(info, false, MATCH_ANY_OR_NONE, &mut collect);

        keymap.sym_interprets = collect;
    }

    CopyLedMapDefsToKeymap(keymap, info);

    true
}

#[allow(non_snake_case)]
pub fn CompileCompatMap(file: Option<&XkbFile>, keymap: &mut Keymap) -> bool {
    let mut info = CompatInfo::new(&keymap.ctx, 0, keymap.format, &keymap.mods);

    if let Some(file) = file {
        HandleCompatMapFile(&mut info, file);
    }

    if info.error_count != 0 {
        return false;
    }

    CopyCompatToKeymap(keymap, &info)
}
