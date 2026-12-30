// HyperWM: the overview's text measurer on hypertk-text (Apache-2.0), with hyper-shell's
// fonts as its core/fonts.rs chooses them (Google Sans Flex when installed, else the system's sans-serif; QML int
// pixel sizes; MEDIUM drawn at wght 400). The renderer lays out and draws the same runs
// (render::pass::overview_pass_element), and draws the overview's symbols with the shell's icon font from this database.
// BSD-3-Clause, as the rest of the compositor.
// Follows hyper-shell (Apache-2.0), commit fd0c645: crates/hyper-shell/src/core/fonts.rs. See
// LICENSES/Apache-2.0.txt and NOTICE.
//
// The measurements are those of HyperTK's `Text` item, which the shell's texts were: `implicitWidth` is the natural
// width of the text on one line (the advances plus the last glyph's overhang), `implicitHeight` the height of its
// layout, the ascent the first line's baseline below its top.
//
// The shell added Google Sans Flex from its own data directory (`fonts/google-sans-flex/GoogleSansFlex.ttf`
// under `share/hyper-shell`); HyperWM looks for that file under every XDG data directory's `hyper-shell` (where the
// shell's package installs it) besides the fonts fontconfig knows, and asks for the family by name with sans-serif
// after it, so a system without it gets sans-serif (docs/OVERVIEW.md sections 5 and 11). Likewise the shell's icon
// font (`fonts/material-symbols/MaterialSymbolsRounded.ttf`), whose glyphs the overview's pass element draws by name;
// without it the pass element draws plain shapes.
//
// Owner (fleet Overview): unit overview-scene; docs/OVERVIEW.md section 12. The architect wrote the signatures.

//! Measuring the overview's texts.

use std::cell::RefCell;
use std::path::PathBuf;

use hypertk_text::{Family, ParagraphStyle, RichText, Shaper, Weight};
use hyperwm_overview::scene::text::{TextMeasurer, TextMetrics, TextStyle};

/// The shell's text font (`Fonts.text` once it is loaded).
pub const TEXT_FAMILY: &str = "Google Sans Flex";
/// The shell's text font under its data directory (`core/fonts.rs`' `TEXT_FONT_FILE`).
pub const TEXT_FONT_FILE: &str = "hyper-shell/fonts/google-sans-flex/GoogleSansFlex.ttf";
/// The shell's icon font under its data directory (`core/fonts.rs`' `ICON_FONT_FILE`; Apache-2.0).
pub const ICON_FONT_FILE: &str = "hyper-shell/fonts/material-symbols/MaterialSymbolsRounded.ttf";
/// The family the icon font's faces carry: the shell's file names it "DCommon Material Symbols Rounded" (name ID 1),
/// a system package "Material Symbols Rounded"; both contain this.
pub const ICON_FAMILY: &str = "Material Symbols Rounded";

/// The font database and a shaper, for measuring.
pub struct FontMeasurer {
    db: hypertk_text::FontDb,
    shaper: RefCell<Shaper>,
}

impl FontMeasurer {
    /// The system's fonts (fontconfig's configuration), loaded once, and the shell's text and icon fonts where its
    /// package installs them.
    pub fn new() -> FontMeasurer {
        let mut db = hypertk_text::FontDb::new();
        if let Err(error) = db.load_system_fonts() {
            crate::log!(Warn, "overview: the system's fonts: {}", error);
        }
        let xdg = hypertk_core::xdg::XdgDirs::from_env();
        for font in [TEXT_FONT_FILE, ICON_FONT_FILE] {
            for dir in xdg.data_search_path() {
                let file = dir.join(font);
                if file.is_file() && db.add_file(&file).is_ok() {
                    break;
                }
            }
        }
        FontMeasurer::from_db(db)
    }

    /// A measurer over the fonts of `dirs` only (tests: fixture directories under the target directory).
    pub fn with_dirs(dirs: &[PathBuf]) -> FontMeasurer {
        let mut db = hypertk_text::FontDb::new();
        for dir in dirs {
            if let Err(error) = db.add_dir(dir) {
                crate::log!(Warn, "overview: fonts in {}: {}", dir.display(), error);
            }
        }
        FontMeasurer::from_db(db)
    }

    fn from_db(db: hypertk_text::FontDb) -> FontMeasurer {
        FontMeasurer {
            db,
            shaper: RefCell::new(Shaper::new()),
        }
    }

    /// The font database.
    pub fn db(&self) -> &hypertk_text::FontDb {
        &self.db
    }

    /// hypertk-text's style of an overview text: Google Sans Flex, else sans-serif, at the pixel size, wght 400.
    pub fn text_style(style: &TextStyle) -> hypertk_text::TextStyle {
        hypertk_text::TextStyle {
            families: vec![Family::Name(TEXT_FAMILY.to_owned()), Family::SansSerif],
            size: style.pixel_size as f32,
            weight: Weight(style.weight.wght().round() as u16),
            ..hypertk_text::TextStyle::default()
        }
    }
}

impl Default for FontMeasurer {
    fn default() -> Self {
        FontMeasurer::new()
    }
}

impl TextMeasurer for FontMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        let layout = hypertk_text::layout(
            &self.db,
            &mut self.shaper.borrow_mut(),
            &RichText::plain(text),
            &FontMeasurer::text_style(style),
            &ParagraphStyle::default(),
        );
        let ascent = layout
            .lines
            .first()
            .map_or(0.0, |line| line.baseline - line.rect.y);
        TextMetrics {
            width: f64::from(layout.size.width),
            height: f64::from(layout.size.height),
            ascent: f64::from(ascent),
        }
    }
}
