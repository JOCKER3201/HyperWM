// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// `KeyEvent` is an enum with one variant per kind of pattern; matching is a `match`.
// The constructors of `Key` are `Key::from_modifier`, `Key::from_keycode` and `Key::from_string`.
// `matches_event` matches a `KeyEvent` and `matches` matches a `ResolvedKey`.

use hyperwm_utils::string::str_to_number;
use hyperwm_xkb::keysym::xkb_keysym_from_name;
use hyperwm_xkb::state::State as XkbState;
use hyperwm_xkb::xkbcommon::xkbcommon::{Keycode, Keysym, XKB_KEYSYM_CASE_INSENSITIVE};
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

use crate::input::keys::ModifierMask;

/// The keysym pattern.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeysymPattern {
    pub sym: Keysym,
}

/// The keycode pattern.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeycodePattern {
    pub sym: Option<Keysym>,
    pub code: Keycode,
}

/// The sided modifier pattern.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SidedModifierPattern {
    pub sym: Keysym,
    pub mod_mask: ModifierMask,
}

/// The external event pattern.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalEventPattern {
    pub ev: String,
}

/// The key event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    Keysym(KeysymPattern),
    Keycode(KeycodePattern),
    SidedModifier(SidedModifierPattern),
    ExternalEvent(ExternalEventPattern),
}

/// The resolved key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedKey {
    pub sym: Keysym,
    pub code: Keycode,
    pub modifier: Option<ModifierMask>,
    pub event: Option<String>,
}

/// Whether valid event.
fn is_valid_event(e: &str) -> bool {
    e == "catchall"
        || e.starts_with("mouse:")
        || e.starts_with("switch:")
        || e == "mouse_down"
        || e == "mouse_left"
        || e == "mouse_up"
        || e == "mouse_right"
}

/// The key.
#[derive(Clone, Debug, Default)]
pub struct Key {
    sym: Option<Keysym>,
    code: Option<Keycode>,
    mod_: Option<ModifierMask>,
    event: Option<String>,
}

impl Key {
    pub fn from_modifier(modifier: ModifierMask, sided: &str) -> Key {
        let mut key = Key {
            mod_: Some(modifier),
            ..Key::default()
        };

        if sided.is_empty() {
            return key;
        }

        let sym = xkb_keysym_from_name(sided, XKB_KEYSYM_CASE_INSENSITIVE);
        if sym != XKB_KEY_NoSymbol {
            key.sym = Some(sym);
        }

        key
    }

    pub fn from_keycode(code: Keycode) -> Key {
        Key {
            code: Some(code),
            ..Key::default()
        }
    }

    pub fn from_string(string: &str) -> Key {
        let mut key = Key::default();

        if is_valid_event(string) {
            key.event = Some(string.to_string());
            return key;
        }

        if let Some(code) = string.strip_prefix("code:") {
            let Ok(num) = str_to_number::<u32>(code) else {
                return key;
            };

            key.code = Some(num);
            return key;
        }

        let sym = xkb_keysym_from_name(string, XKB_KEYSYM_CASE_INSENSITIVE);
        if sym != XKB_KEY_NoSymbol {
            key.sym = Some(sym);
        }

        key
    }

    /// Whether the key has no code, modifier, symbol or event.
    fn empty(&self) -> bool {
        self.code.is_none() && self.mod_.is_none() && self.sym.is_none() && self.event.is_none()
    }

    /// Whether mod.
    pub fn is_mod(&self) -> bool {
        self.mod_.is_some()
    }

    pub fn keysym(&self) -> Option<Keysym> {
        self.sym
    }

    pub fn keycode(&self) -> Option<Keycode> {
        self.code
    }

    pub fn modifier(&self) -> Option<ModifierMask> {
        self.mod_
    }

    pub fn event(&self) -> Option<&str> {
        self.event.as_deref()
    }

    pub fn valid(&self) -> bool {
        !self.empty()
    }

    /// Matches the key against an event. The state is unused.
    pub fn matches_event(&self, ev: &KeyEvent, _relative: Option<&XkbState>) -> bool {
        if self.empty() {
            return false;
        }

        match ev {
            KeyEvent::Keysym(value) => self.sym.is_some_and(|s| value.sym == s),
            KeyEvent::Keycode(value) => {
                (self.sym.is_some_and(|s| value.sym == Some(s)))
                    || (self.code.is_some_and(|c| value.code == c))
            }
            KeyEvent::SidedModifier(value) => {
                // modifier will match obviously for a sided key
                self.sym.is_some_and(|s| value.sym == s)
                    || (self.sym.is_none() /* un-sided */
                        && self.mod_.is_some_and(|m| value.mod_mask == m))
            }
            KeyEvent::ExternalEvent(value) => self.event.as_deref().is_some_and(|e| value.ev == e),
        }
    }

    pub fn matches(&self, key: &ResolvedKey) -> bool {
        if self.empty() {
            return false;
        }

        if self.event.is_some() || key.event.is_some() {
            return self.event.is_some() && key.event.is_some() && self.event == key.event;
        }

        if let Some(m) = self.mod_ {
            return key.modifier == Some(m) && self.sym.is_none_or(|s| key.sym == s);
        }

        self.sym.is_some_and(|s| key.sym == s) || self.code.is_some_and(|c| key.code == c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keys::{MODIFIER_META, MODIFIER_SHIFT};

    fn sym(name: &str) -> Keysym {
        xkb_keysym_from_name(name, XKB_KEYSYM_CASE_INSENSITIVE)
    }

    #[test]
    fn from_string_parses_events_codes_and_symbols() {
        for e in [
            "catchall",
            "mouse:272",
            "switch:on:Lid Switch",
            "mouse_down",
            "mouse_up",
            "mouse_left",
            "mouse_right",
        ] {
            let k = Key::from_string(e);
            assert!(k.valid());
            assert_eq!(k.event(), Some(e));
            assert_eq!(k.keysym(), None);
            assert_eq!(k.keycode(), None);
        }

        let k = Key::from_string("code:38");
        assert_eq!(k.keycode(), Some(38));
        assert_eq!(k.event(), None);
        // a code that is no number leaves the key empty
        assert!(!Key::from_string("code:x").valid());
        assert!(!Key::from_string("code:").valid());

        let k = Key::from_string("K");
        assert_eq!(k.keysym(), Some(sym("k")));
        assert!(!k.is_mod());
        assert!(!Key::from_string("NoSuchKeyName").valid());
    }

    #[test]
    fn modifier_keys_keep_their_side() {
        let sided = Key::from_modifier(MODIFIER_SHIFT, "SHIFT_L");
        assert!(sided.is_mod());
        assert_eq!(sided.modifier(), Some(MODIFIER_SHIFT));
        assert_eq!(sided.keysym(), Some(sym("Shift_L")));

        let unsided = Key::from_modifier(MODIFIER_META, "");
        assert!(unsided.is_mod());
        assert_eq!(unsided.keysym(), None);
        assert!(unsided.valid());
    }

    #[test]
    fn matches_resolved_keys() {
        let k = Key::from_string("K");
        let hit = ResolvedKey {
            sym: sym("k"),
            code: 45,
            ..ResolvedKey::default()
        };
        let miss = ResolvedKey {
            sym: sym("a"),
            code: 38,
            ..ResolvedKey::default()
        };
        assert!(k.matches(&hit));
        assert!(!k.matches(&miss));

        // a keycode pattern matches by code
        let c = Key::from_keycode(38);
        assert!(c.matches(&miss));
        assert!(!c.matches(&hit));

        // events only match events
        let ev = Key::from_string("mouse:272");
        let pressed = ResolvedKey {
            event: Some("mouse:272".into()),
            ..ResolvedKey::default()
        };
        assert!(ev.matches(&pressed));
        assert!(!ev.matches(&hit));
        assert!(!k.matches(&pressed));

        // an empty key matches nothing
        assert!(!Key::default().matches(&hit));
    }

    #[test]
    fn sided_modifiers_match_the_resolved_modifier_and_symbol() {
        let shift_l = Key::from_modifier(MODIFIER_SHIFT, "SHIFT_L");
        let shift = Key::from_modifier(MODIFIER_SHIFT, "");
        let left = ResolvedKey {
            sym: sym("Shift_L"),
            code: 50,
            modifier: Some(MODIFIER_SHIFT),
            event: None,
        };
        let right = ResolvedKey {
            sym: sym("Shift_R"),
            code: 62,
            modifier: Some(MODIFIER_SHIFT),
            event: None,
        };
        assert!(shift_l.matches(&left));
        assert!(!shift_l.matches(&right));
        assert!(shift.matches(&left));
        assert!(shift.matches(&right));
        // a plain key is not a modifier
        assert!(!shift.matches(&ResolvedKey {
            sym: sym("k"),
            code: 45,
            ..ResolvedKey::default()
        }));
    }

    #[test]
    fn matches_event_patterns() {
        let k = Key::from_string("K");
        assert!(k.matches_event(&KeyEvent::Keysym(KeysymPattern { sym: sym("k") }), None));
        assert!(!k.matches_event(&KeyEvent::Keysym(KeysymPattern { sym: sym("a") }), None));

        let code = Key::from_keycode(7);
        assert!(code.matches_event(
            &KeyEvent::Keycode(KeycodePattern { sym: None, code: 7 }),
            None
        ));
        assert!(k.matches_event(
            &KeyEvent::Keycode(KeycodePattern {
                sym: Some(sym("k")),
                code: 0
            }),
            None
        ));

        let sided = Key::from_modifier(MODIFIER_SHIFT, "SHIFT_R");
        assert!(sided.matches_event(
            &KeyEvent::SidedModifier(SidedModifierPattern {
                sym: sym("Shift_R"),
                mod_mask: MODIFIER_NONE_FOR_TEST
            }),
            None
        ));
        let unsided = Key::from_modifier(MODIFIER_SHIFT, "");
        assert!(unsided.matches_event(
            &KeyEvent::SidedModifier(SidedModifierPattern {
                sym: sym("Shift_R"),
                mod_mask: MODIFIER_SHIFT
            }),
            None
        ));

        let ev = Key::from_string("switch:on:x");
        assert!(ev.matches_event(
            &KeyEvent::ExternalEvent(ExternalEventPattern {
                ev: "switch:on:x".into()
            }),
            None
        ));
        assert!(!ev.matches_event(
            &KeyEvent::ExternalEvent(ExternalEventPattern { ev: "other".into() }),
            None
        ));
        assert!(
            !Key::default().matches_event(&KeyEvent::Keysym(KeysymPattern { sym: sym("k") }), None)
        );
    }

    // The pattern's own mask is irrelevant for a sided key (the symbol decides).
    const MODIFIER_NONE_FOR_TEST: ModifierMask = crate::input::keys::MODIFIER_NONE;
}
