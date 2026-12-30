// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Fleet Picture and tools, unit overlays: the text drawing of the renderer on hypertk-text: fonts from the
// system's fontconfig configuration, shaping, layout and glyph coverage, painted into premultiplied ARGB8888 pixels
// (the CAIRO_FORMAT_ARGB32 layout: B, G, R, A in memory).
//
// Text is laid out with unhinted advances (no hinted metrics that round every advance to whole pixels), so a text's
// width can differ from a hinted layout's by a pixel or two.
// A font size in points is converted at 96 dpi, so a size of 16 is 21.33 px; an absolute size is in pixels. Both are
// kept: see `TextSpec`.
// Markup is the subset hypertk-text draws: `b`, `i`, `u` (and `span`, `big`, `small`, `s`, `sub`, `sup`, `tt` as
// plain groups whose attributes are ignored). Any other tag, a wrong nesting or a bad entity makes the markup
// invalid, and the text is then shown as it is.
// An ellipsized layout without a height is one line for the whole text, not one line per paragraph.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use hypertk_text::{
    Align, Elide, Family, FontDb, FontQuery, GlyphFormat, GlyphImage, GlyphKey, ParagraphStyle,
    Rasterizer, RichText, Shaper, Span, Style, TextLayout, TextStyle, Weight, Wrap, layout,
};
use hyperwm_utils::math::Vector2D;

use crate::render::async_resource_gatherer::{ResourceAsset, TextAlignmentMode};

/// The most glyph images the cache keeps before it starts over.
const GLYPH_CACHE_LIMIT: usize = 4096;

// ----------------------------------------------------------------------------------------------------------------
// Font descriptions
// ----------------------------------------------------------------------------------------------------------------

/// What `pango_font_description_from_string` reads out of `[FAMILY-LIST] [STYLE-OPTIONS] [SIZE]`.
#[derive(Clone, Debug, PartialEq)]
pub struct FontDescription {
    /// The family list, generic names mapped to hypertk-text's generic families; never empty.
    pub families: Vec<Family>,
    /// A weight named in the string (`Bold`, `Light`...).
    pub weight: Option<u16>,
    /// A slant named in the string (`Italic`, `Oblique`, `Roman`).
    pub style: Option<Style>,
}

/// The weight a pango style word names.
fn weight_word(word: &str) -> Option<u16> {
    Some(match word {
        "thin" => 100,
        "ultralight" | "extralight" => 200,
        "light" => 300,
        "semilight" => 350,
        "book" => 380,
        "regular" => 400,
        "medium" => 500,
        "semibold" | "demibold" => 600,
        "bold" => 700,
        "ultrabold" | "extrabold" => 800,
        "heavy" | "black" => 900,
        "ultraheavy" => 1000,
        _ => return None,
    })
}

/// Style words pango accepts and this implementation has no use for (variants, stretches, gravities, `Normal`).
fn ignored_style_word(word: &str) -> bool {
    matches!(
        word,
        "normal"
            | "smallcaps"
            | "allsmallcaps"
            | "ultracondensed"
            | "extracondensed"
            | "condensed"
            | "semicondensed"
            | "semiexpanded"
            | "expanded"
            | "extraexpanded"
            | "ultraexpanded"
            | "gravitysouth"
            | "gravityeast"
            | "gravitynorth"
            | "gravitywest"
            | "gravityauto"
    )
}

/// `families_from_list`'s name mapping: pango and fontconfig's names for the generic families.
fn family_from_name(name: &str) -> Family {
    let key: String = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect();
    match key.as_str() {
        "sans" | "sansserif" | "system-ui" | "systemui" => Family::SansSerif,
        "serif" => Family::Serif,
        "mono" | "monospace" => Family::Monospace,
        "emoji" => Family::Emoji,
        _ => Family::Name(name.to_owned()),
    }
}

/// A comma separated family list (`pango_font_description_set_family`).
pub fn families_from_list(list: &str) -> Vec<Family> {
    let mut families: Vec<Family> = list
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(family_from_name)
        .collect();
    if families.is_empty() {
        families.push(Family::SansSerif);
    }
    families
}

/// `pango_font_description_from_string`: the size, then the style words, are taken off the end; what is left is the
/// family list.
pub fn parse_font_description(desc: &str) -> FontDescription {
    let mut tokens: Vec<&str> = desc.split_whitespace().collect();

    // The size: `12`, `12.5` or `12px`.
    if let Some(last) = tokens.last() {
        let number = last.strip_suffix("px").unwrap_or(last);
        if number.parse::<f32>().is_ok() {
            tokens.pop();
        }
    }

    let mut weight = None;
    let mut style = None;
    while let Some(last) = tokens.last() {
        let word: String = last
            .chars()
            .filter(|c| !matches!(c, '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect();
        if let Some(w) = weight_word(&word) {
            weight.get_or_insert(w);
        } else if word == "italic" {
            style.get_or_insert(Style::Italic);
        } else if word == "oblique" {
            style.get_or_insert(Style::Oblique);
        } else if word == "roman" {
            style.get_or_insert(Style::Normal);
        } else if !ignored_style_word(&word) {
            break;
        }
        tokens.pop();
    }

    FontDescription {
        families: families_from_list(&tokens.join(" ")),
        weight,
        style,
    }
}

// ----------------------------------------------------------------------------------------------------------------
// Markup
// ----------------------------------------------------------------------------------------------------------------

/// The tags of pango's markup language this implementation understands.
fn markup_tag_known(name: &str) -> bool {
    matches!(
        name,
        "b" | "big" | "i" | "s" | "span" | "sub" | "sup" | "small" | "tt" | "u"
    )
}

/// The character an entity names (`amp`, `lt`, `gt`, `quot`, `apos`, `#N`, `#xN`).
fn entity_char(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let digits = name.strip_prefix('#')?;
            let code = match digits
                .strip_prefix('x')
                .or_else(|| digits.strip_prefix('X'))
            {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => digits.parse::<u32>().ok()?,
            };
            char::from_u32(code).filter(|c| *c != '\0')
        }
    }
}

/// The attributes of a `span` that this implementation draws: `weight`, `font_weight`, `style`, `font_style`, `underline`.
fn span_flags(attributes: &str) -> (bool, bool, bool) {
    let (mut bold, mut italic, mut underline) = (false, false, false);
    let mut rest = attributes.trim_start();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        let value = &after[1..1 + end];
        match name {
            "weight" | "font_weight" => {
                bold |= value == "bold"
                    || value == "ultrabold"
                    || value == "heavy"
                    || value.parse::<u16>().is_ok_and(|w| w >= 600)
            }
            "style" | "font_style" => italic |= value == "italic" || value == "oblique",
            "underline" => underline |= value != "none",
            _ => {}
        }
        rest = after[end + 2..].trim_start();
    }
    (bold, italic, underline)
}

/// `pango_parse_markup`: the text and its styled ranges, or `None` when the markup is invalid.
pub fn parse_markup(markup: &str) -> Option<RichText> {
    struct Open {
        name: String,
        flags: (bool, bool, bool),
    }

    let mut text = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();

    let flags_now = |stack: &[Open]| {
        stack.iter().fold((false, false, false), |acc, o| {
            (acc.0 | o.flags.0, acc.1 | o.flags.1, acc.2 | o.flags.2)
        })
    };
    let push =
        |text: &mut String, spans: &mut Vec<Span>, piece: &str, flags: (bool, bool, bool)| {
            if piece.is_empty() {
                return;
            }
            let start = text.len();
            text.push_str(piece);
            if !(flags.0 || flags.1 || flags.2) {
                return;
            }
            match spans.last_mut() {
                Some(last)
                    if last.range.end == start
                        && (last.bold, last.italic, last.underline) == flags =>
                {
                    last.range.end = text.len();
                }
                _ => spans.push(Span {
                    range: start..text.len(),
                    bold: flags.0,
                    italic: flags.1,
                    underline: flags.2,
                    link: None,
                }),
            }
        };

    let mut rest = markup;
    while !rest.is_empty() {
        let next = rest.find(['<', '&']).unwrap_or(rest.len());
        let flags = flags_now(&stack);
        push(&mut text, &mut spans, &rest[..next], flags);
        rest = &rest[next..];
        let Some(first) = rest.chars().next() else {
            break;
        };

        if first == '&' {
            let end = rest.find(';')?;
            let c = entity_char(&rest[1..end])?;
            let mut buf = [0u8; 4];
            push(&mut text, &mut spans, c.encode_utf8(&mut buf), flags);
            rest = &rest[end + 1..];
            continue;
        }

        // A tag.
        let end = rest.find('>')?;
        let inner = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = inner.strip_prefix('/') {
            let open = stack.pop()?;
            if open.name != name.trim() {
                return None;
            }
            continue;
        }
        let (inner, self_closing) = match inner.strip_suffix('/') {
            Some(i) => (i, true),
            None => (inner, false),
        };
        let (name, attributes) = match inner.find(char::is_whitespace) {
            Some(i) => (&inner[..i], &inner[i..]),
            None => (inner, ""),
        };
        if !markup_tag_known(name) || (name != "span" && !attributes.trim().is_empty()) {
            return None;
        }
        let flags = match name {
            "b" => (true, false, false),
            "i" => (false, true, false),
            "u" => (false, false, true),
            "span" => span_flags(attributes),
            _ => (false, false, false),
        };
        if !self_closing {
            stack.push(Open {
                name: name.to_owned(),
                flags,
            });
        }
    }

    if !stack.is_empty() {
        return None;
    }
    Some(RichText {
        text,
        spans,
        links: Vec::new(),
        images: Vec::new(),
    })
}

// ----------------------------------------------------------------------------------------------------------------
// The engine
// ----------------------------------------------------------------------------------------------------------------

/// Where the fonts come from.
#[derive(Clone, Debug, Default)]
pub enum FontSource {
    /// The system's fontconfig configuration and its directories.
    #[default]
    System,
    /// Only the fonts in these directories (tests).
    Dirs(Vec<PathBuf>),
}

/// What one drawn text is made of: the arguments of drawing a text with `Renderer::render_text` and of a text resource, as one description.
#[derive(Clone, Debug)]
pub struct TextSpec {
    /// The text.
    pub text: String,
    /// Whether `text` is pango markup (it is for a text resource, not for `Renderer::render_text`).
    pub markup: bool,
    /// A pango font description (`Sans Bold`), or the family list for `render_text` (`family_list`).
    pub font: String,
    /// `font` is only a comma separated family list (`pango_font_description_set_family`), no style words.
    pub family_list: bool,
    /// The size in pixels.
    pub size_px: f32,
    /// The colour, straight RGBA in sRGB.
    pub color: [f32; 4],
    /// A weight overriding the description's.
    pub weight: Option<u16>,
    /// A slant overriding the description's.
    pub italic: Option<bool>,
    /// The alignment inside the layout width.
    pub align: TextAlignmentMode,
    /// The layout width limit in pixels.
    pub max_width: Option<f32>,
    /// The layout height limit in pixels (only with `ellipsize`).
    pub max_height: Option<f32>,
    /// Ellipsize the end (`PANGO_ELLIPSIZE_END`).
    pub ellipsize: bool,
    /// Lines that may be shown (the one-line ellipsis of `render_text`).
    pub max_lines: Option<u32>,
    /// `PANGO_WRAP_WORD_CHAR` (else `PANGO_WRAP_WORD`, pango's default).
    pub wrap_chars: bool,
    /// The surface also covers the ink that sticks out of the logical box (`render_text`).
    pub ink_extents: bool,
}

/// A glyph image placed on the surface.
struct Placed {
    x: i32,
    y: i32,
    image: GlyphImage,
}

/// The font database, the shaper and the glyph rasteriser with a glyph cache.
pub struct TextEngine {
    db: FontDb,
    shaper: Shaper,
    rasterizer: Rasterizer,
    glyphs: HashMap<GlyphKey, Option<GlyphImage>>,
}

impl TextEngine {
    /// An engine over `source`'s fonts.
    pub fn new(source: &FontSource) -> TextEngine {
        let mut db = FontDb::new();
        match source {
            FontSource::System => {
                if let Err(error) = db.load_system_fonts() {
                    crate::log!(Warn, "text: loading the system's fonts: {}", error);
                }
            }
            FontSource::Dirs(dirs) => {
                for dir in dirs {
                    if let Err(error) = db.add_dir(dir) {
                        crate::log!(
                            Warn,
                            "text: loading fonts from {}: {}",
                            dir.display(),
                            error
                        );
                    }
                }
            }
        }
        if db.faces().is_empty() {
            crate::log!(Err, "text: no fonts are installed, texts will be empty");
        }
        TextEngine {
            db,
            shaper: Shaper::new(),
            rasterizer: Rasterizer::new(),
            glyphs: HashMap::new(),
        }
    }

    /// The font database (tests).
    pub fn db(&self) -> &FontDb {
        &self.db
    }

    /// Whether some font (the families', then the fallbacks) has a glyph for every character of `text`: what pango's
    /// `pango_layout_get_unknown_glyphs_count() == 0` says of a layout.
    pub fn has_all_glyphs(&self, font_family: &str, text: &str) -> bool {
        let query = FontQuery {
            families: families_from_list(font_family),
            ..FontQuery::default()
        };
        text.chars()
            .all(|c| c.is_control() || self.db.fallback(c, &query).is_some())
    }

    /// Lays `spec` out and paints it: ARGB8888, premultiplied, tightly packed. A text without ink or box is a
    /// 0 x 0 asset.
    pub fn render(&mut self, spec: &TextSpec) -> ResourceAsset {
        let description = if spec.family_list {
            FontDescription {
                families: families_from_list(&spec.font),
                weight: None,
                style: None,
            }
        } else {
            parse_font_description(&spec.font)
        };
        let style = TextStyle {
            families: description.families.clone(),
            size: spec.size_px,
            weight: Weight(spec.weight.or(description.weight).unwrap_or(400)),
            style: match spec.italic {
                Some(true) => Style::Italic,
                Some(false) => Style::Normal,
                None => description.style.unwrap_or(Style::Normal),
            },
            ..TextStyle::default()
        };
        let rich = if spec.markup {
            parse_markup(&spec.text).unwrap_or_else(|| RichText::plain(&spec.text))
        } else {
            RichText::plain(&spec.text)
        };

        // The natural size first: `pango_layout_get_pixel_extents` before any width is set.
        let natural = layout(
            &self.db,
            &mut self.shaper,
            &rich,
            &style,
            &ParagraphStyle::default(),
        );
        let natural_width = natural.size.width.ceil();
        let natural_height = natural.size.height.ceil();

        let mut paragraph = ParagraphStyle {
            align: match spec.align {
                TextAlignmentMode::Left => Align::Left,
                TextAlignmentMode::Center => Align::Center,
                TextAlignmentMode::Right => Align::Right,
            },
            wrap: if spec.wrap_chars {
                Wrap::WordOrAnywhere
            } else {
                Wrap::Word
            },
            elide: if spec.ellipsize {
                Elide::End
            } else {
                Elide::None
            },
            max_lines: spec.max_lines,
            ..ParagraphStyle::default()
        };
        if let Some(width) = spec.max_width.filter(|w| *w >= 0.0) {
            paragraph.max_width = Some(natural_width.min(width));
        }
        let mut laid = layout(&self.db, &mut self.shaper, &rich, &style, &paragraph);
        if let (Some(height), true) = (spec.max_height.filter(|h| *h >= 0.0), spec.ellipsize)
            && paragraph.max_lines.is_none()
            && let Some(first) = laid.lines.first()
        {
            // pango_layout_set_height: the lines that fit, at least one.
            let fits =
                ((natural_height.min(height) / first.rect.height.max(1.0)).floor() as u32).max(1);
            if (laid.lines.len() as u32) > fits {
                paragraph.max_lines = Some(fits);
                laid = layout(&self.db, &mut self.shaper, &rich, &style, &paragraph);
            }
        }

        self.paint(spec, &laid)
    }

    /// The glyph image of `key`, rasterised once.
    fn glyph(
        &mut self,
        key: &GlyphKey,
        variations: &[hypertk_text::Variation],
    ) -> Option<GlyphImage> {
        if let Some(found) = self.glyphs.get(key) {
            return found.clone();
        }
        if self.glyphs.len() >= GLYPH_CACHE_LIMIT {
            self.glyphs.clear();
        }
        let image = self.rasterizer.rasterize(&self.db, key, variations);
        self.glyphs.insert(*key, image.clone());
        image
    }

    /// Paints a layout into a surface.
    fn paint(&mut self, spec: &TextSpec, laid: &TextLayout) -> ResourceAsset {
        // The logical box: the union of the lines, from the left-most to the right-most edge (alignment moves lines).
        let (mut left, mut right) = (f32::MAX, 0.0f32);
        for line in &laid.lines {
            left = left.min(line.rect.x);
            right = right.max(line.rect.x + line.rect.width);
        }
        if laid.lines.is_empty() {
            left = 0.0;
        }
        // `cairo_move_to(-logical.x, -logical.y)`: the surface starts at the left-most line.
        let shift = -left;
        let logical_w = (right + shift).ceil().max(0.0) as i32;
        let logical_h = laid.size.height.ceil().max(0.0) as i32;

        // Glyph images at their places.
        let mut placed = Vec::new();
        for run in &laid.runs {
            for g in &run.glyphs {
                let pen_x = run.origin.x + g.x + shift;
                let pen_y = run.origin.y + g.y;
                let (key, ix) = GlyphKey::new(&run.font, g.id, pen_x);
                let Some(image) = self.glyph(&key, &run.font.variations) else {
                    continue;
                };
                placed.push(Placed {
                    x: ix + image.left,
                    y: pen_y.round() as i32 + image.top,
                    image,
                });
            }
        }

        let (mut width, mut height) = (logical_w, logical_h);
        if spec.ink_extents {
            for p in &placed {
                width = width.max(p.x + p.image.width as i32);
                height = height.max(p.y + p.image.height as i32);
            }
        }
        if width <= 0 || height <= 0 {
            return ResourceAsset {
                pixels: Vec::new(),
                stride: 0,
                pixel_size: Vector2D::new(0.0, 0.0),
            };
        }

        let stride = width as usize * 4;
        let mut pixels = vec![0u8; stride * height as usize];
        let channel = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u32;
        let (cr, cg, cb, ca) = (
            channel(spec.color[0]),
            channel(spec.color[1]),
            channel(spec.color[2]),
            channel(spec.color[3]),
        );

        for p in &placed {
            let image = &p.image;
            for row in 0..image.height as i32 {
                let y = p.y + row;
                if y < 0 || y >= height {
                    continue;
                }
                for col in 0..image.width as i32 {
                    let x = p.x + col;
                    if x < 0 || x >= width {
                        continue;
                    }
                    let (sr, sg, sb, sa) = match image.format {
                        GlyphFormat::Alpha8 => {
                            let cov = u32::from(
                                image.data[(row as u32 * image.width + col as u32) as usize],
                            );
                            if cov == 0 {
                                continue;
                            }
                            let sa = (cov * ca + 127) / 255;
                            (
                                (cr * sa + 127) / 255,
                                (cg * sa + 127) / 255,
                                (cb * sa + 127) / 255,
                                sa,
                            )
                        }
                        GlyphFormat::Rgba8Premultiplied => {
                            let i = ((row as u32 * image.width + col as u32) * 4) as usize;
                            let px = &image.data[i..i + 4];
                            let scale = |v: u8| (u32::from(v) * ca + 127) / 255;
                            (scale(px[0]), scale(px[1]), scale(px[2]), scale(px[3]))
                        }
                    };
                    over(
                        &mut pixels[y as usize * stride + x as usize * 4..][..4],
                        sb,
                        sg,
                        sr,
                        sa,
                    );
                }
            }
        }

        // Underlines and strikeouts.
        for rect in &laid.decorations {
            let x0 = ((rect.x + shift).round() as i32).max(0);
            let x1 = ((rect.x + shift + rect.width).round() as i32).min(width);
            let y0 = (rect.y.round() as i32).max(0);
            let y1 = ((rect.y + rect.height).round() as i32)
                .max(y0 + 1)
                .min(height);
            for y in y0..y1 {
                for x in x0..x1 {
                    let sa = ca;
                    over(
                        &mut pixels[y as usize * stride + x as usize * 4..][..4],
                        (cb * sa + 127) / 255,
                        (cg * sa + 127) / 255,
                        (cr * sa + 127) / 255,
                        sa,
                    );
                }
            }
        }

        ResourceAsset {
            pixels,
            stride: stride as u32,
            pixel_size: Vector2D::new(f64::from(width), f64::from(height)),
        }
    }
}

/// `dst = src over dst` in premultiplied 8 bit, B, G, R, A.
fn over(dst: &mut [u8], sb: u32, sg: u32, sr: u32, sa: u32) {
    let inverse = 255 - sa;
    let blend = |d: u8, s: u32| (s + (u32::from(d) * inverse + 127) / 255).min(255) as u8;
    dst[0] = blend(dst[0], sb);
    dst[1] = blend(dst[1], sg);
    dst[2] = blend(dst[2], sr);
    dst[3] = blend(dst[3], sa);
}

/// A text engine shared between the gatherer's worker thread and the thread that draws text directly. The fonts are
/// loaded on first use (or by `warm_up`).
pub struct TextEngineShared {
    source: FontSource,
    engine: Mutex<Option<TextEngine>>,
}

impl TextEngineShared {
    /// A shared engine over `source`; nothing is loaded yet.
    pub fn new(source: FontSource) -> TextEngineShared {
        TextEngineShared {
            source,
            engine: Mutex::new(None),
        }
    }

    /// Loads the fonts now.
    pub fn warm_up(&self) {
        let mut slot = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        slot.get_or_insert_with(|| TextEngine::new(&self.source));
    }

    /// `spec` drawn (fonts loaded on the first call).
    pub fn render(&self, spec: &TextSpec) -> ResourceAsset {
        let mut slot = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        slot.get_or_insert_with(|| TextEngine::new(&self.source))
            .render(spec)
    }

    /// Whether this has all glyphs (fonts loaded on the first call).
    pub fn has_all_glyphs(&self, font_family: &str, text: &str) -> bool {
        self.with_engine(|engine| engine.has_all_glyphs(font_family, text))
    }

    /// Runs `f` on the engine (tests).
    pub fn with_engine<R>(&self, f: impl FnOnce(&mut TextEngine) -> R) -> R {
        let mut slot = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        f(slot.get_or_insert_with(|| TextEngine::new(&self.source)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(rich: &RichText) -> Vec<(String, bool, bool, bool)> {
        rich.spans
            .iter()
            .map(|s| {
                (
                    rich.text[s.range.clone()].to_owned(),
                    s.bold,
                    s.italic,
                    s.underline,
                )
            })
            .collect()
    }

    #[test]
    fn font_descriptions_split_family_style_and_size() {
        // pango: the size comes off the end, then the style words, the family list is what is left.
        let d = parse_font_description("Sans Serif");
        assert_eq!(d.families, vec![Family::SansSerif]);
        assert_eq!((d.weight, d.style), (None, None));

        let d = parse_font_description("DejaVu Sans, monospace Bold Italic 12");
        assert_eq!(
            d.families,
            vec![Family::Name("DejaVu Sans".to_owned()), Family::Monospace]
        );
        assert_eq!(d.weight, Some(700));
        assert_eq!(d.style, Some(Style::Italic));

        let d = parse_font_description("Noto Serif Semi-Light 9.5");
        assert_eq!(d.families, vec![Family::Name("Noto Serif".to_owned())]);
        assert_eq!(d.weight, Some(350));

        // An empty description is the default family.
        assert_eq!(parse_font_description("").families, vec![Family::SansSerif]);
        // The generic names, in either spelling.
        assert_eq!(families_from_list("Sans"), vec![Family::SansSerif]);
        assert_eq!(
            families_from_list("serif, Mono"),
            vec![Family::Serif, Family::Monospace]
        );
    }

    #[test]
    fn markup_gives_text_and_styled_ranges() {
        let rich = parse_markup("a <b>bold <i>both</i></b> &amp; &#65;&#x42; <u>u</u>")
            .expect("valid markup");
        assert_eq!(rich.text, "a bold both & AB u");
        assert_eq!(
            flags(&rich),
            vec![
                ("bold ".to_owned(), true, false, false),
                ("both".to_owned(), true, true, false),
                ("u".to_owned(), false, false, true),
            ]
        );
        // A span's attributes.
        let rich =
            parse_markup("<span weight=\"bold\" style='italic'>x</span>").expect("valid markup");
        assert_eq!(flags(&rich), vec![("x".to_owned(), true, true, false)]);
        // An empty element is nothing.
        assert_eq!(parse_markup("a<b/>b").expect("valid").text, "ab");
    }

    #[test]
    fn invalid_markup_is_none_so_the_text_stays_as_it_is() {
        for bad in [
            "<b>open",
            "close</b>",
            "<b>x</i>",
            "<foo>x</foo>",
            "a & b",
            "&bogus;",
            "<b",
            "x < y",
            "&#0;",
            "<b color='red'>x</b>",
        ] {
            assert!(parse_markup(bad).is_none(), "{bad:?} must be invalid");
        }
        // A plain `>` is text.
        assert_eq!(parse_markup("a > b").expect("valid").text, "a > b");
        assert_eq!(parse_markup("").expect("valid").text, "");
    }
}
