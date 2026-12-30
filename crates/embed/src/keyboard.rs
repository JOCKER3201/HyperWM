// HyperWM: the keyboard state handed to the shell.

//! Keymap and modifier state.
//!
//! The keymap travels as its xkb text (the format `wl_keyboard.keymap`
//! sends); the shell compiles it with hyperwm-xkb, the port of libxkbcommon
//! that HyperTK already uses, and keeps its own state from the
//! [`ModifierState`] updates.

use std::rc::Rc;

/// The format of a keymap's text.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeymapFormat {
    /// `XKB_KEYMAP_FORMAT_TEXT_V1`.
    #[default]
    XkbV1,
}

/// A keymap.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    /// Format of `text`.
    pub format: KeymapFormat,
    /// The keymap in that format.
    pub text: Rc<str>,
    /// Names of the layouts (groups), in group order.
    pub layout_names: Vec<String>,
}

/// Modifier and group state, as `wl_keyboard.modifiers` sends it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ModifierState {
    /// Depressed modifiers.
    pub depressed: u32,
    /// Latched modifiers.
    pub latched: u32,
    /// Locked modifiers.
    pub locked: u32,
    /// Effective layout group.
    pub group: u32,
}

/// The state of the keyboard the compositor routes to the shell.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardState {
    /// The active keymap.
    pub keymap: Keymap,
    /// Modifiers and group.
    pub modifiers: ModifierState,
    /// Key repeat rate in characters per second (0: no repeat).
    pub repeat_rate: i32,
    /// Key repeat delay in milliseconds.
    pub repeat_delay: i32,
}

/// The modifiers the shell's virtual keyboard holds around a key
/// ([`crate::host::Host::virtual_keyboard_key`], contract 1.9). A set of
/// flags combined with `|`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HeldModifiers(u8);

impl HeldModifiers {
    /// No modifier.
    pub const NONE: HeldModifiers = HeldModifiers(0);
    /// Shift.
    pub const SHIFT: HeldModifiers = HeldModifiers(1);
    /// Control.
    pub const CONTROL: HeldModifiers = HeldModifiers(1 << 1);
    /// Alt.
    pub const ALT: HeldModifiers = HeldModifiers(1 << 2);
    /// The logo key (Super).
    pub const LOGO: HeldModifiers = HeldModifiers(1 << 3);

    /// Whether every modifier of `other` is held.
    pub const fn contains(self, other: HeldModifiers) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no modifier is held.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for HeldModifiers {
    type Output = HeldModifiers;

    fn bitor(self, rhs: HeldModifiers) -> HeldModifiers {
        HeldModifiers(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for HeldModifiers {
    fn bitor_assign(&mut self, rhs: HeldModifiers) {
        self.0 |= rhs.0;
    }
}
