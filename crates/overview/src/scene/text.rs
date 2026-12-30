// HyperWM: how the overview measures its texts. hyper-shell's `Text` items measured
// themselves with HyperTK's text stack (`Fonts.text`: Google Sans Flex, else sans-serif; QML int pixel sizes;
// "MEDIUM" drawn at wght 400 by the owner's choice: the shell's widgets/icon.rs and core/fonts.rs); the compositor
// implements `TextMeasurer` with hypertk-text (crates/compositor/src/overview/text.rs) and the renderer lays out and
// draws the runs. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect (written in full); unit overview-scene keeps it; docs/OVERVIEW.md section 12.

//! Text styles and measuring.

/// A font weight as the shell names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontWeight {
    /// 400.
    #[default]
    Normal,
    /// The shell's MEDIUM, drawn at wght 400 by the owner's choice (`widgets/icon.rs`).
    Medium,
}

impl FontWeight {
    /// The OpenType weight to draw with: 400 for both (the owner's choice for MEDIUM).
    pub fn wght(self) -> f32 {
        400.0
    }
}

/// How a text is drawn: `Fonts.text` (Google Sans Flex when installed, else the system's sans-serif) at a QML int
/// pixel size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// The pixel size (logical pixels; QML int sizes: `floor(s + 0.5)` of the shell's size).
    pub pixel_size: f64,
    pub weight: FontWeight,
}

/// A text's measurements in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextMetrics {
    /// `implicitWidth`: the advance width of the whole text on one line.
    pub width: f64,
    /// `implicitHeight`: the line height.
    pub height: f64,
    /// The ascent above the baseline.
    pub ascent: f64,
}

/// Measures texts as the renderer will lay them out (implemented by the compositor with hypertk-text; tests use a
/// fixed advance).
pub trait TextMeasurer {
    /// The measurements of `text` on one line in `style`.
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics;
}
