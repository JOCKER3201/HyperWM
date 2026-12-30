// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// The registry's list is a `Mut<Vec<PBind>>`, so the methods take `&self` and `binds` returns a snapshot (a slice would dangle when a bind callback adds or removes a bind).
// `PBind` is declared in bind.rs (where the Skeleton's callers import it) and re-exported here.
// `find_shortcut_conflict` returns a null `PBind` for "no conflict".

use hyperwm_utils::memory::{Mut, make_shared};
use hyperwm_xkb::state::{State as XkbState, xkb_state_key_get_one_sym};
use hyperwm_xkb::xkbcommon::xkbcommon::Keysym;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

use crate::input::keys::ModifierMask;
pub use crate::keybinds::bind::PBind;
use crate::keybinds::bind::{BIND_FLAG_MOUSE, Bind};
use crate::keybinds::key::Key;

/// The registry.
#[derive(Default)]
pub struct Registry {
    binds: Mut<Vec<PBind>>,
}

impl Registry {
    pub fn add(&self, bind: Bind) -> PBind {
        let result = make_shared(bind);
        self.binds.push(result.clone());
        result
    }

    pub fn remove(&self, bind: &PBind) -> bool {
        self.binds.erase_if(|b| b == bind) > 0
    }

    pub fn remove_by_display_key(&self, display_key: &str) -> usize {
        let normalized = Self::normalize_display_key(display_key);
        self.binds.erase_if(|bind| {
            Self::normalize_display_key(&bind.metadata().display_key) == normalized
        })
    }

    pub fn find_by_display_key(&self, display_key: &str) -> Vec<PBind> {
        let normalized = Self::normalize_display_key(display_key);
        self.binds.with(|binds| {
            binds
                .iter()
                .filter(|bind| {
                    Self::normalize_display_key(&bind.metadata().display_key) == normalized
                })
                .cloned()
                .collect()
        })
    }

    pub fn clear(&self) {
        self.binds.clear();
    }

    pub fn binds(&self) -> Vec<PBind> {
        self.binds.snapshot()
    }

    pub fn contains(&self, bind: &PBind) -> bool {
        self.binds.any(|b| b == bind)
    }

    pub fn empty(&self) -> bool {
        self.binds.is_empty()
    }

    pub fn size(&self) -> usize {
        self.binds.len()
    }

    /// Whether it has submap.
    pub fn has_submap(&self, submap: &str) -> bool {
        self.binds.any(|bind| bind.metadata().submap == submap)
    }

    /// Finds the bind that conflicts with a shortcut (the XKB state is optional).
    pub fn find_shortcut_conflict(
        &self,
        keysym: Keysym,
        modifiers: ModifierMask,
        xkb_state: Option<&XkbState>,
    ) -> PBind {
        for bind in self.binds.snapshot() {
            if !bind.enabled()
                || bind.has_flag(BIND_FLAG_MOUSE)
                || !bind.metadata().submap.is_empty()
                || bind.modifier_mask() != modifiers
            {
                continue;
            }

            let mut trigger: Option<&Key> = None;
            for key in bind.keys() {
                if key.is_mod() {
                    continue;
                }
                if trigger.is_some() {
                    trigger = None;
                    break;
                }

                trigger = Some(key);
            }

            let Some(trigger) = trigger else {
                continue;
            };

            let mut bind_sym = trigger.keysym().unwrap_or(XKB_KEY_NoSymbol);
            if bind_sym == XKB_KEY_NoSymbol
                && let (Some(code), Some(state)) = (trigger.keycode(), xkb_state)
            {
                bind_sym = xkb_state_key_get_one_sym(state, code);
            }

            if bind_sym == keysym {
                return bind.clone();
            }
        }

        PBind::null()
    }

    /// The display key without whitespace, in ASCII lowercase.
    fn normalize_display_key(display_key: &str) -> String {
        let mut normalized = String::with_capacity(display_key.len());

        for c in display_key.bytes() {
            // whitespace as in the "C" locale: space, \t,
            // , \v, \f, \r
            if matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
                continue;
            }

            normalized.push(c.to_ascii_lowercase() as char);
        }

        normalized
    }
}
