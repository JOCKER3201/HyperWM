// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// The key resolution returns `Result<u32, String>`; the modifiers are an `Option<ModifierMask>`.
// `resolver()` is a thread-local `Sp<Resolver>`, the form the Skeleton's callers use.
// A number too large for an int is not a key: the key is not found.
// A keyboard without a keymap or symbol state cannot resolve keys: the key is not found.

use std::collections::HashMap;

use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_utils::string::{is_number, stoi};
use hyperwm_xkb::keymap::{xkb_keymap_max_keycode, xkb_keymap_min_keycode};
use hyperwm_xkb::keysym::xkb_keysym_from_name;
use hyperwm_xkb::state::xkb_state_key_get_one_sym;
use hyperwm_xkb::xkbcommon::xkbcommon::{Keycode, XKB_KEYSYM_CASE_INSENSITIVE};

use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CAPS, MODIFIER_CTRL, MODIFIER_META, MODIFIER_MOD2, MODIFIER_MOD3,
    MODIFIER_MOD5, MODIFIER_NONE, MODIFIER_SHIFT, ModifierMask,
};

pub const MODIFIER_NAMES: &[(&str, ModifierMask)] = &[
    ("SHIFT", MODIFIER_SHIFT),
    ("CAPS", MODIFIER_CAPS),
    ("CTRL", MODIFIER_CTRL),
    ("CONTROL", MODIFIER_CTRL),
    ("ALT", MODIFIER_ALT),
    ("MOD1", MODIFIER_ALT),
    ("MOD2", MODIFIER_MOD2),
    ("MOD3", MODIFIER_MOD3),
    ("SUPER", MODIFIER_META),
    ("WIN", MODIFIER_META),
    ("LOGO", MODIFIER_META),
    ("MOD4", MODIFIER_META),
    ("META", MODIFIER_META),
    ("MOD5", MODIFIER_MOD5),
];

pub fn modifier_from_string(modifier: &str) -> Option<ModifierMask> {
    MODIFIER_NAMES
        .iter()
        .find(|(name, _)| *name == modifier)
        .map(|(_, m)| *m)
}

pub fn mod_mask_from_string(modifiers: &str) -> ModifierMask {
    let mut mod_mask = MODIFIER_NONE;
    let modifiers = modifiers.to_ascii_uppercase();

    for (name, modifier) in MODIFIER_NAMES {
        if modifiers.contains(name) {
            mod_mask |= *modifier;
        }
    }

    mod_mask
}

/// The resolver.
#[derive(Default)]
pub struct Resolver {
    key_to_code_cache: Mut<HashMap<String, Keycode>>,
}

impl Object for Resolver {}
hyperwm_utils::impl_castable!(Resolver);

impl Resolver {
    pub fn resolve_keycode(&self, key: &str) -> Result<u32, String> {
        if is_number(key, false) {
            match stoi(key) {
                Ok(n) if n > 9 => return Ok(n as u32),
                Ok(_) => {}
                Err(_) => return Err("key not found".to_string()),
            }
        }

        if let Some(code) = key.strip_prefix("code:")
            && is_number(code, false)
        {
            return match stoi(code) {
                Ok(n) => Ok(n as u32),
                Err(_) => Err("key not found".to_string()),
            };
        }

        if let Some(button) = key.strip_prefix("mouse:")
            && is_number(button, false)
        {
            let Ok(code) = stoi(button) else {
                return Err("key not found".to_string());
            };
            let code = code as u32;
            if code < 272 {
                return Err("invalid mouse button".to_string());
            }
            return Ok(code);
        }

        let keysym = xkb_keysym_from_name(key, XKB_KEYSYM_CASE_INSENSITIVE);

        let Some(seat_manager) = crate::managers::seat_manager::G_SEAT_MANAGER.try_pin() else {
            return Err("no keyboard".to_string());
        };
        let kb = seat_manager.keyboard.lock();
        if !kb.valid() {
            return Err("no keyboard".to_string());
        }

        let key_pair_string = format!("{}{}", kb.addr(), key);

        if let Some(code) = self
            .key_to_code_cache
            .with(|c| c.get(&key_pair_string).copied())
        {
            return Ok(code);
        }

        let base = kb.keyboard_base();
        let (Some(km), Some(ks)) = (base.xkb_keymap.get(), base.xkb_sym_state.get()) else {
            return Err("key not found".to_string());
        };
        let keycode_min = xkb_keymap_min_keycode(&km);
        let keycode_max = xkb_keymap_max_keycode(&km);
        let mut keycode: u32 = 0;

        for kc in keycode_min..=keycode_max {
            let sym = xkb_state_key_get_one_sym(&ks, kc);
            if sym == keysym {
                keycode = kc;
                self.key_to_code_cache
                    .with_mut(|c| c.insert(key_pair_string.clone(), keycode));
            }
        }

        if keycode == 0 {
            return Err("key not found".to_string());
        }

        Ok(keycode)
    }

    pub fn clear_keycode_cache(&self) {
        self.key_to_code_cache.with_mut(|c| c.clear());
    }
}

thread_local! {
    static RESOLVER: Sp<Resolver> = make_shared(Resolver::default());
}

pub fn resolver() -> Sp<Resolver> {
    RESOLVER.with(|r| r.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_masks() {
        assert_eq!(
            mod_mask_from_string("super shift"),
            MODIFIER_META | MODIFIER_SHIFT
        );
        assert_eq!(mod_mask_from_string(""), MODIFIER_NONE);
        assert_eq!(modifier_from_string("MOD4"), Some(MODIFIER_META));
        assert_eq!(modifier_from_string("mod4"), None);
    }
}
