// HyperWM: the focused text-input client's state for
// the shell's on-screen keyboard. The content purposes and hints are those of
// text-input-unstable-v3 (wayland-protocols), which HyperWM
// implements together with input-method-v2.

//! Text input for the on-screen keyboard.

use crate::geometry::Rect;
use crate::ids::{OutputId, WindowId};

/// The purpose of a text field (`zwp_text_input_v3.content_purpose`).
#[non_exhaustive]
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContentPurpose {
    /// Default input.
    #[default]
    Normal = 0,
    /// Letters only.
    Alpha = 1,
    /// Digits only.
    Digits = 2,
    /// A number.
    Number = 3,
    /// A phone number.
    Phone = 4,
    /// A URL.
    Url = 5,
    /// An e-mail address.
    Email = 6,
    /// A name.
    Name = 7,
    /// A password.
    Password = 8,
    /// A PIN.
    Pin = 9,
    /// A date.
    Date = 10,
    /// A time.
    Time = 11,
    /// A date and time.
    Datetime = 12,
    /// A terminal.
    Terminal = 13,
}

/// Content hints (`zwp_text_input_v3.content_hint`, a bit set).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ContentHints(pub u32);

impl ContentHints {
    /// No hints.
    pub const NONE: ContentHints = ContentHints(0);
    /// Suggest completions.
    pub const COMPLETION: ContentHints = ContentHints(0x1);
    /// Suggest spelling corrections.
    pub const SPELLCHECK: ContentHints = ContentHints(0x2);
    /// Capitalize the first letter of sentences.
    pub const AUTO_CAPITALIZATION: ContentHints = ContentHints(0x4);
    /// Prefer lowercase.
    pub const LOWERCASE: ContentHints = ContentHints(0x8);
    /// Prefer uppercase.
    pub const UPPERCASE: ContentHints = ContentHints(0x10);
    /// Prefer title case.
    pub const TITLECASE: ContentHints = ContentHints(0x20);
    /// Characters are hidden.
    pub const HIDDEN_TEXT: ContentHints = ContentHints(0x40);
    /// Sensitive data, not to be learned.
    pub const SENSITIVE_DATA: ContentHints = ContentHints(0x80);
    /// Latin characters only.
    pub const LATIN: ContentHints = ContentHints(0x100);
    /// Several lines.
    pub const MULTILINE: ContentHints = ContentHints(0x200);

    /// Whether every hint of `other` is set.
    pub fn contains(self, other: ContentHints) -> bool {
        self.0 & other.0 == other.0
    }
}

/// The text around the cursor.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct SurroundingText {
    /// The text (UTF-8).
    pub text: String,
    /// Byte offset of the cursor in `text`.
    pub cursor: u32,
    /// Byte offset of the selection anchor in `text` (equal to `cursor`
    /// without a selection).
    pub anchor: u32,
}

/// The state of the focused text field.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextInputState {
    /// The window the text field belongs to.
    pub window: Option<WindowId>,
    /// Purpose.
    pub purpose: ContentPurpose,
    /// Hints.
    pub hints: ContentHints,
    /// Surrounding text, when the client sends it.
    pub surrounding: Option<SurroundingText>,
    /// The cursor rectangle in global logical coordinates, to place the
    /// keyboard and candidates.
    pub cursor_rect: Option<Rect>,
    /// The output the text field is on.
    pub output: Option<OutputId>,
}

/// Preedit text sent to the focused text field.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Preedit {
    /// The text.
    pub text: String,
    /// Byte offset where the cursor highlight begins (-1: hidden).
    pub cursor_begin: i32,
    /// Byte offset where it ends (-1: hidden).
    pub cursor_end: i32,
}

impl Preedit {
    /// Preedit `text` with the cursor at its end.
    pub fn new(text: impl Into<String>) -> Preedit {
        let text = text.into();
        let end = text.len() as i32;
        Preedit {
            text,
            cursor_begin: end,
            cursor_end: end,
        }
    }
}
