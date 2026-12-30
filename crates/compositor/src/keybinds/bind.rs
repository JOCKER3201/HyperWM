// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// `BindCallback` is `Rc<dyn Fn() -> BindResult>`; `Bind::make` takes it as an `Option` (an empty callback is `None`: "Bad callback").
// The extra bind argument `devices` is a `BTreeSet<String>`.
// The held keys of a `BindEventContext` are a slice, so the context carries a lifetime.
// `PBind` is declared here, where the callers of the Skeleton import it; registry.rs re-exports it.
// The result of making a bind is `Result<Bind, String>`.

use std::collections::BTreeSet;
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp};

use crate::devices::i_hid::IHID;
use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT, ModifierMask,
};
use crate::keybinds::key::{Key, ResolvedKey};
use crate::keybinds::resolver::modifier_from_string;

/// The bind flags.
pub type BindFlags = u16;

pub const BIND_FLAG_LOCKED: BindFlags = 1 << 0;
pub const BIND_FLAG_RELEASE: BindFlags = 1 << 1;
pub const BIND_FLAG_REPEAT: BindFlags = 1 << 2;
pub const BIND_FLAG_LONG_PRESS: BindFlags = 1 << 3;
pub const BIND_FLAG_NON_CONSUMING: BindFlags = 1 << 4;
pub const BIND_FLAG_AUTO_CONSUMING: BindFlags = 1 << 5;
pub const BIND_FLAG_TRANSPARENT: BindFlags = 1 << 6;
pub const BIND_FLAG_IGNORE_MODS: BindFlags = 1 << 7;
pub const BIND_FLAG_DONT_INHIBIT: BindFlags = 1 << 8;
pub const BIND_FLAG_CLICK: BindFlags = 1 << 9;
pub const BIND_FLAG_DRAG: BindFlags = 1 << 10;
pub const BIND_FLAG_SUBMAP_UNIVERSAL: BindFlags = 1 << 11;
pub const BIND_FLAG_ALLOW_INPUT_CAPTURE: BindFlags = 1 << 12;
pub const BIND_FLAG_DEVICE_INCLUSIVE: BindFlags = 1 << 13;
pub const BIND_FLAG_CATCH_ALL: BindFlags = 1 << 14;
pub const BIND_FLAG_MOUSE: BindFlags = 1 << 15;

/// The bind metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BindMetadata {
    pub display_key: String,
    pub description: Option<String>,
    pub handler: String,
    pub argument: String,
    pub submap: String,
    pub submap_reset: String,
}

/// The extra bind args.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtraBindArgs {
    pub devices: BTreeSet<String>,
    pub metadata: BindMetadata,
}

/// The bind follow up.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BindFollowUp {
    #[default]
    None = 0,
    TriggerRelease,
}

/// The bind result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindResult {
    pub pass_event: bool,
    pub success: bool,
    pub error: String,
    pub follow_up: BindFollowUp,
}

impl Default for BindResult {
    fn default() -> Self {
        Self {
            pass_event: false,
            success: true,
            error: String::new(),
            follow_up: BindFollowUp::None,
        }
    }
}

/// The bind callback.
pub type BindCallback = Rc<dyn Fn() -> BindResult>;

/// The bind event context.
#[derive(Clone)]
pub struct BindEventContext<'a> {
    pub held_keys: &'a [ResolvedKey],
    pub trigger: Option<ResolvedKey>,
    pub modifiers_now: ModifierMask,
    pub modifiers_at_press: ModifierMask,
    pub pressed: bool,
    pub device: Sp<dyn IHID>,
    pub submap: String,
}

impl Default for BindEventContext<'_> {
    fn default() -> Self {
        BindEventContext {
            held_keys: &[],
            trigger: None,
            modifiers_now: MODIFIER_NONE,
            modifiers_at_press: MODIFIER_NONE,
            pressed: true,
            device: Sp::null(),
            submap: String::new(),
        }
    }
}

/// The bind match.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BindMatch {
    #[default]
    None = 0,
    Partial,
    Full,
}

/// The p bind.
pub type PBind = Sp<Bind>;

/// A modifier with a side (its name and its XKB name).
struct SidedMod {
    name: &'static str,
    xkb: &'static str,
    mask: ModifierMask,
}

const SIDED_MODIFIER_NAMES: [SidedMod; 10] = [
    SidedMod {
        name: "SHIFT_L",
        xkb: "SHIFT_L",
        mask: MODIFIER_SHIFT,
    },
    SidedMod {
        name: "SHIFT_R",
        xkb: "SHIFT_R",
        mask: MODIFIER_SHIFT,
    },
    SidedMod {
        name: "CONTROL_L",
        xkb: "CONTROL_L",
        mask: MODIFIER_CTRL,
    },
    SidedMod {
        name: "CTRL_L",
        xkb: "CONTROL_L",
        mask: MODIFIER_CTRL,
    },
    SidedMod {
        name: "CONTROL_R",
        xkb: "CONTROL_R",
        mask: MODIFIER_CTRL,
    },
    SidedMod {
        name: "CTRL_R",
        xkb: "CONTROL_R",
        mask: MODIFIER_CTRL,
    },
    SidedMod {
        name: "ALT_L",
        xkb: "ALT_L",
        mask: MODIFIER_ALT,
    },
    SidedMod {
        name: "ALT_R",
        xkb: "ALT_R",
        mask: MODIFIER_ALT,
    },
    SidedMod {
        name: "SUPER_L",
        xkb: "SUPER_L",
        mask: MODIFIER_META,
    },
    SidedMod {
        name: "SUPER_R",
        xkb: "SUPER_R",
        mask: MODIFIER_META,
    },
];

fn match_case_insensitive(a: &str, b: &str) -> bool {
    if a.len() != b.len() || a.is_empty() || b.is_empty() {
        return false;
    }

    a.eq_ignore_ascii_case(b)
}

/// The recursive matcher of `match_key_sets`.
fn try_match(
    bound_idx: usize,
    bound: &[&Key],
    held: &[&ResolvedKey],
    held_matches: &mut [i32],
    seen: &mut [bool],
) -> bool {
    for held_idx in 0..held.len() {
        if seen[held_idx] || !bound[bound_idx].matches(held[held_idx]) {
            continue;
        }

        seen[held_idx] = true;

        if held_matches[held_idx] == -1
            || try_match(
                held_matches[held_idx] as usize,
                bound,
                held,
                held_matches,
                seen,
            )
        {
            held_matches[held_idx] = bound_idx as i32;
            return true;
        }
    }

    false
}

fn match_key_sets(bound: &[&Key], held: &[&ResolvedKey]) -> BindMatch {
    let mut held_matches: Vec<i32> = vec![-1; held.len()];

    let mut matches = 0usize;
    for bound_idx in 0..bound.len() {
        let mut seen = vec![false; held.len()];
        if try_match(bound_idx, bound, held, &mut held_matches, &mut seen) {
            matches += 1;
        }
    }

    if matches == bound.len() && matches == held.len() {
        return BindMatch::Full;
    }

    if matches > 0 {
        return BindMatch::Partial;
    }

    BindMatch::None
}

fn match_key_chord(bound: &[&Key], held: &[&ResolvedKey], trigger: &ResolvedKey) -> BindMatch {
    let mut matches = 0usize;
    let mut trigger_matches = false;

    // Held keys retain press order. Only the event advancing the prefix can claim a partial match.
    for key in held {
        if matches == bound.len() {
            break;
        }
        if !bound[matches].matches(key) {
            continue;
        }

        matches += 1;
        trigger_matches = key.code == trigger.code && key.sym == trigger.sym;
    }

    if !trigger_matches {
        return BindMatch::None;
    }

    if matches == bound.len() && matches == held.len() {
        BindMatch::Full
    } else {
        BindMatch::Partial
    }
}

/// The bind.
pub struct Bind {
    callback: BindCallback,
    flags: BindFlags,
    modmask: ModifierMask,
    keys: Vec<Key>,
    key_names: Vec<String>,
    devices: BTreeSet<String>,
    metadata: BindMetadata,
    enabled: Mut<bool>,
}

impl Object for Bind {}
hyperwm_utils::impl_castable!(Bind);

impl Bind {
    pub fn make(
        keys: Vec<String>,
        flags: BindFlags,
        callback: Option<BindCallback>,
        args: ExtraBindArgs,
    ) -> Result<Bind, String> {
        let Some(callback) = callback else {
            return Err("Bad callback".into());
        };

        let mut ret = Bind {
            callback,
            flags,
            modmask: MODIFIER_NONE,
            keys: Vec::new(),
            key_names: Vec::new(),
            devices: args.devices,
            metadata: args.metadata,
            enabled: Mut::new(true),
        };

        let mut finished_mods = false;
        let mut external_keys = 0usize;
        let mut ordinary_keys = 0usize;

        for k in &keys {
            let normalized = k.to_ascii_uppercase();

            if let Some(modifier) = modifier_from_string(&normalized) {
                if finished_mods {
                    return Err("Modifiers cannot appear after keys".into());
                }

                ret.modmask |= modifier;
                continue;
            }

            if let Some(x) = SIDED_MODIFIER_NAMES
                .iter()
                .find(|m| match_case_insensitive(k, m.name))
            {
                if finished_mods {
                    return Err("Modifiers cannot appear after keys".into());
                }

                ret.modmask |= x.mask;
                ret.keys.push(Key::from_modifier(x.mask, x.xkb));
                ret.key_names.push(k.clone());
                continue;
            }

            finished_mods = true;

            let key = Key::from_string(k);
            if !key.valid() {
                return Err(format!("Unknown key: {k}"));
            }

            if key.event().is_some() {
                external_keys += 1;
            } else {
                ordinary_keys += 1;
            }

            ret.keys.push(key);
            ret.key_names.push(k.clone());
        }

        if ret.keys.is_empty() {
            return Err("A bind requires a trigger".into());
        }

        if external_keys > 1 || (external_keys > 0 && ordinary_keys > 0) {
            return Err("External events cannot be combined with other keys".into());
        }

        Ok(ret)
    }

    /// Whether the bind's device filter accepts `dev`.
    fn matches_device(&self, dev: &Sp<dyn IHID>) -> bool {
        if !dev.valid() {
            return self.flags & BIND_FLAG_DEVICE_INCLUSIVE == 0;
        }

        let base = dev.hid_base();
        let listed = self.devices.contains(&base.config_name.get())
            || base
                .device_tags
                .with(|tags| tags.iter().any(|tag| self.devices.contains(tag)));
        if self.flags & BIND_FLAG_DEVICE_INCLUSIVE != 0 {
            listed
        } else {
            !listed
        }
    }

    /// The keys of the bind split into the modifiers with a side and the
    /// other keys (the first half of `matches` and `is_fully_held`).
    fn split_keys(&self) -> (Vec<&Key>, Vec<&Key>) {
        let mut bound_sided_mods = Vec::new();
        let mut bound_keys = Vec::new();

        for key in &self.keys {
            if key.is_mod() {
                bound_sided_mods.push(key);
            } else {
                bound_keys.push(key);
            }
        }

        (bound_sided_mods, bound_keys)
    }

    /// The held keys split into the sided modifiers the bind constrains and
    /// the other keys (the second half of `matches` and `is_fully_held`).
    fn split_held<'a>(
        bound_sided_mods: &[&Key],
        held: &'a [ResolvedKey],
    ) -> (Vec<&'a ResolvedKey>, Vec<&'a ResolvedKey>) {
        let mut held_sided_mods = Vec::new();
        let mut held_keys = Vec::new();

        for key in held {
            if key.event.is_some() {
                continue;
            }

            if key.modifier.is_none() {
                held_keys.push(key);
                continue;
            }

            let side_is_constrained = bound_sided_mods
                .iter()
                .any(|bound| bound.modifier() == key.modifier);
            if side_is_constrained {
                held_sided_mods.push(key);
            }
        }

        (held_sided_mods, held_keys)
    }

    /// Matches the bind against an event context; `BindEventContext::default()` is the default context.
    pub fn matches(&self, ctx: &BindEventContext) -> BindMatch {
        if !self.matches_context(ctx) {
            return BindMatch::None;
        }

        let (bound_sided_mods, bound_keys) = self.split_keys();
        let (held_sided_mods, held_keys) = Self::split_held(&bound_sided_mods, ctx.held_keys);

        if !bound_sided_mods.is_empty()
            && match_key_sets(&bound_sided_mods, &held_sided_mods) != BindMatch::Full
        {
            return BindMatch::None;
        }

        let key_match = match &ctx.trigger {
            Some(trigger) if bound_keys.len() > 1 && trigger.modifier.is_none() => {
                match_key_chord(&bound_keys, &held_keys, trigger)
            }
            _ => match_key_sets(&bound_keys, &held_keys),
        };
        let trigger_matches = ctx
            .trigger
            .as_ref()
            .is_some_and(|t| self.keys.last().is_some_and(|k| k.matches(t)));
        let trigger_only = bound_keys.len() == 1
            || ((self.flags & BIND_FLAG_RELEASE != 0) && (bound_keys.is_empty() || !ctx.pressed));

        if key_match == BindMatch::None
            && ctx
                .trigger
                .as_ref()
                .is_some_and(|t| bound_sided_mods.iter().any(|key| key.matches(t)))
        {
            return BindMatch::Partial;
        }

        if key_match != BindMatch::Full && !(trigger_only && trigger_matches) {
            return key_match;
        }

        if !trigger_matches {
            return BindMatch::None;
        }

        if self.flags & BIND_FLAG_RELEASE != 0 {
            return if ctx.pressed {
                BindMatch::Partial
            } else {
                BindMatch::Full
            };
        }

        if ctx.pressed {
            BindMatch::Full
        } else {
            BindMatch::None
        }
    }

    pub fn matches_context(&self, ctx: &BindEventContext) -> bool {
        if !self.enabled.get() || !self.matches_device(&ctx.device) {
            return false;
        }

        if self.flags & BIND_FLAG_SUBMAP_UNIVERSAL == 0 && self.metadata.submap != ctx.submap {
            return false;
        }

        let mut effective_mods = if ctx.pressed {
            ctx.modifiers_now
        } else {
            ctx.modifiers_at_press
        };
        // Only the trigger's modifier may be missing from XKB; held keys can have remapped modifier actions.
        if let Some(modifier) = ctx.trigger.as_ref().and_then(|t| t.modifier) {
            effective_mods |= modifier;
        }

        (self.flags & BIND_FLAG_IGNORE_MODS != 0) || effective_mods == self.modmask
    }

    pub fn invoke(&self) -> BindResult {
        (self.callback)()
    }

    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }

    /// Sets the enabled.
    pub fn set_enabled(&self, x: bool) {
        self.enabled.set(x);
    }

    /// Whether it has flag.
    pub fn has_flag(&self, flag: BindFlags) -> bool {
        self.flags & flag != 0
    }

    pub fn flags(&self) -> BindFlags {
        self.flags
    }

    pub fn modifier_mask(&self) -> ModifierMask {
        self.modmask
    }

    pub fn chord_size(&self) -> usize {
        self.keys.iter().filter(|key| !key.is_mod()).count()
    }

    pub fn contains_key(&self, key: &ResolvedKey) -> bool {
        self.keys.iter().any(|pattern| pattern.matches(key))
    }

    /// Whether fully held.
    pub fn is_fully_held(&self, ctx: &BindEventContext) -> bool {
        let Some(trigger) = &ctx.trigger else {
            return false;
        };
        if !self.matches_context(ctx) || !self.keys.last().is_some_and(|k| k.matches(trigger)) {
            return false;
        }

        let (bound_sided_mods, bound_keys) = self.split_keys();
        let (held_sided_mods, held_keys) = Self::split_held(&bound_sided_mods, ctx.held_keys);

        let key_match = if bound_keys.len() > 1 {
            match_key_chord(&bound_keys, &held_keys, trigger)
        } else {
            match_key_sets(&bound_keys, &held_keys)
        };
        match_key_sets(&bound_sided_mods, &held_sided_mods) == BindMatch::Full
            && key_match == BindMatch::Full
    }

    /// Whether sub chord of.
    pub fn is_sub_chord_of(&self, other: &Bind, ctx: &BindEventContext) -> bool {
        if self.chord_size() >= other.chord_size() {
            return false;
        }

        let mut used_held = vec![false; ctx.held_keys.len()];
        let mut used_other = vec![false; other.keys.len()];

        for key in &self.keys {
            if key.is_mod() {
                continue;
            }

            let mut matched = false;
            for (held_idx, held) in ctx.held_keys.iter().enumerate() {
                if matched {
                    break;
                }

                if used_held[held_idx] || held.modifier.is_some() || !key.matches(held) {
                    continue;
                }

                for (other_idx, other_key) in other.keys.iter().enumerate() {
                    if used_other[other_idx] || other_key.is_mod() || !other_key.matches(held) {
                        continue;
                    }

                    used_held[held_idx] = true;
                    used_other[other_idx] = true;
                    matched = true;
                    break;
                }
            }

            if !matched {
                return false;
            }
        }

        true
    }

    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    pub fn key_names(&self) -> &[String] {
        &self.key_names
    }

    pub fn devices(&self) -> &BTreeSet<String> {
        &self.devices
    }

    pub fn metadata(&self) -> &BindMetadata {
        &self.metadata
    }
}
