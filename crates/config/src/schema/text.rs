// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The GVariant text format of option values, written from the GVariant text
// format specification; no GLib code is read. The compositor keeps option
// values as GVariant values internally, and the classic conversion
// (`schema::classic`, `hyperctl keyword`) produces this text.

//! The GVariant text of option values.

use std::f64::consts::PI;

use crate::shared::complex::complex_data_types::{CssGapData, GradientValueData};
use crate::shared::types::Vec2;

/// A boolean in the text format.
pub fn bool_text(v: bool) -> String {
    if v { "true".into() } else { "false".into() }
}

/// An `int64` in the text format.
pub fn int_text(v: i64) -> String {
    v.to_string()
}

/// A `double` in the text format, always with a `.` or an exponent so it never reads as an integer.
pub fn double_text(v: f64) -> String {
    format!("{v:?}")
}

/// A `float` option value as a `double`: the shortest decimal form of the `f32`, so the stored double
/// reads back as the same `f32`.
pub fn float_text(v: f32) -> String {
    format!("{v:?}")
}

/// A string in the text format: single quotes, with `\` and `'` escaped.
pub fn string_text(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('\'');
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// A gradient as `(axd)`.
pub fn gradient_text(v: &GradientValueData) -> String {
    let colors: Vec<String> = v
        .colors
        .iter()
        .map(|c| int_text(c.get_as_hex() as i64))
        .collect();
    format!(
        "([{}], {})",
        colors.join(", "),
        double_text(v.angle as f64 * 180.0 / PI)
    )
}

/// A vector as `(dd)`.
pub fn vec2_text(v: Vec2) -> String {
    format!("({}, {})", float_text(v.x), float_text(v.y))
}

/// CSS gaps as `(xxxx)`.
pub fn css_gap_text(v: CssGapData) -> String {
    format!("({}, {}, {}, {})", v.top, v.right, v.bottom, v.left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::color::ColorRgba;

    #[test]
    fn text_format() {
        assert_eq!(bool_text(true), "true");
        assert_eq!(int_text(-1), "-1");
        assert_eq!(float_text(2.0), "2.0");
        assert_eq!(float_text(0.0117), "0.0117");
        assert_eq!(double_text(f64::MAX), "1.7976931348623157e308");
        assert_eq!(string_text("a'b\\c"), "'a\\'b\\\\c'");
        assert_eq!(string_text("[[EMPTY]]"), "'[[EMPTY]]'");
        assert_eq!(
            gradient_text(&GradientValueData::from_color(ColorRgba::from_hex(
                0xff444444
            ))),
            "([4282664004], 0.0)"
        );
        assert_eq!(vec2_text(Vec2 { x: 0.0, y: -1.5 }), "(0.0, -1.5)");
        assert_eq!(css_gap_text(CssGapData::from_global(5)), "(5, 5, 5, 5)");
    }
}
