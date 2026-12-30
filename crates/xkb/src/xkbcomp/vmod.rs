// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/vmod.c
//   src/xkbcomp/vmod.h
// See LICENSES/libxkbcommon-MIT.txt.

//! Virtual modifier declarations.

use crate::context::Context;
use crate::keymap::{MOD_REAL, MOD_VIRT, ModSet, XKB_MAX_MODS};
use crate::messages_codes::XKB_LOG_MESSAGE_NO_ID;
use crate::text::ModMaskText;
use crate::xkbcommon::xkbcommon::ModMask;
use crate::xkbcomp::ast::{MERGE_AUGMENT, MergeMode, VModDef};
use crate::xkbcomp::expr::ExprResolveModMask;
use crate::xkbcomp::xkbcomp::atext;

#[allow(non_snake_case)]
pub fn InitVMods(info: &mut ModSet, mods: &ModSet, reset: bool) {
    *info = *mods;

    if !reset {
        return;
    }

    for m in &mut info.mods[..info.num_mods as usize] {
        m.mapping = 0;
    }
    info.explicit_vmods = 0;
}

#[allow(non_snake_case)]
pub fn MergeModSets(ctx: &Context, into: &mut ModSet, from: &ModSet, merge: MergeMode) {
    let clobber = merge != MERGE_AUGMENT;
    debug_assert!(into.num_mods <= from.num_mods);
    for vmod in 0..from.num_mods {
        let m = from.mods[vmod as usize];
        let mask: ModMask = 1u32 << vmod;
        let into_mod = &mut into.mods[vmod as usize];

        if m.type_ != MOD_VIRT {
            // No modifier in `from` or real modifier: nothing to do
            continue;
        } else if into_mod.type_ == 0 {
            // No modifier in `into`: copy the whole modifier definition
            *into_mod = m;
            if from.explicit_vmods & mask != 0 {
                into.explicit_vmods |= mask;
            }
        } else {
            // Modifier exists in both
            if from.explicit_vmods & mask == 0 {
                // Implicit mapping in `from`: do nothing
            } else if into.explicit_vmods & mask == 0 {
                // Implicit mapping in `into`: replace
                into_mod.mapping = m.mapping;
                into.explicit_vmods |= mask;
            } else if m.mapping != into_mod.mapping {
                // Handle conflicting mappings
                let use_ = if clobber { m.mapping } else { into_mod.mapping };
                let ignore = if clobber { into_mod.mapping } else { m.mapping };

                log_warn!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Virtual modifier {} mapping defined multiple times; Using {}, ignoring {}\n",
                    atext(ctx, m.name),
                    ModMaskText(ctx, MOD_REAL, from, use_),
                    ModMaskText(ctx, MOD_REAL, from, ignore)
                );

                into.mods[vmod as usize].mapping = use_;
            }
        }
    }
    into.num_mods = from.num_mods;
}

#[allow(non_snake_case)]
pub fn HandleVModDef(ctx: &Context, mods: &mut ModSet, stmt: &VModDef) -> bool {
    let mut mapping: ModMask = 0;
    if let Some(value) = &stmt.value {
        // This is a statement such as 'virtualModifiers NumLock = Mod1';
        // it initialize the vmod-to-real-mod[s] mapping before going
        // through modifier_map.
        if !ExprResolveModMask(ctx, value, MOD_REAL, mods, &mut mapping) {
            log_err!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Declaration of {} ignored\n",
                atext(ctx, stmt.name)
            );
            return false;
        }
    }

    for vmod in 0..mods.num_mods {
        let m = mods.mods[vmod as usize];
        if m.name == stmt.name {
            if m.type_ != MOD_VIRT {
                log_err!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Can't add a virtual modifier named \"{}\"; there is already a non-virtual modifier with this name! Ignored\n",
                    atext(ctx, m.name)
                );
                return false;
            }

            let mask: ModMask = 1u32 << vmod;

            if stmt.value.is_none() {
                // No new explicit mapping: do nothing
                return true;
            } else if mods.explicit_vmods & mask == 0 {
                // No previous explicit mapping: add mapping
                mods.mods[vmod as usize].mapping = mapping;
            } else if m.mapping != mapping {
                // Handle conflicting mappings
                let clobber = stmt.merge != MERGE_AUGMENT;
                let use_ = if clobber { mapping } else { m.mapping };
                let ignore = if clobber { m.mapping } else { mapping };

                log_warn!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Virtual modifier {} mapping defined multiple times; Using {}, ignoring {}\n",
                    atext(ctx, stmt.name),
                    ModMaskText(ctx, MOD_REAL, mods, use_),
                    ModMaskText(ctx, MOD_REAL, mods, ignore)
                );

                mods.mods[vmod as usize].mapping = use_;
            }

            mods.explicit_vmods |= mask;

            return true;
        }
    }

    if mods.num_mods >= XKB_MAX_MODS {
        log_err!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Cannot define virtual modifier {}: too many modifiers defined (maximum {})\n",
            atext(ctx, stmt.name),
            XKB_MAX_MODS
        );
        return false;
    }

    let n = mods.num_mods as usize;
    mods.mods[n].name = stmt.name;
    mods.mods[n].type_ = MOD_VIRT;
    mods.mods[n].mapping = mapping;
    if stmt.value.is_some() {
        let mask: ModMask = 1u32 << mods.num_mods;
        mods.explicit_vmods |= mask;
    }
    mods.num_mods += 1;
    true
}
