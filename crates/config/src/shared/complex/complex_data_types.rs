// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Constructors are named (`from_color`, `from_colors`, `from_global`, ...).
// `parse_gap_data` and `parse_weight` return the integer parse error and leave
// the value unchanged.

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::LazyLock;

use hyperwm_utils::string::stoi::{StoError, stoi};
use hyperwm_utils::string::var_list2::VarList2;

use super::complex_data_type::{ConfigValueDataTypes, IComplexConfigValue};
use crate::helpers::color::ColorRgba;
use crate::log::{LogLevel, log};

/// A gradient: colours and an angle.
#[derive(Clone, Debug, Default)]
pub struct GradientValueData {
    /* Vector containing the colors */
    pub colors: Vec<ColorRgba>,

    /* Vector containing pure colors for shoving into opengl */
    pub colors_ok_lab_a: Vec<f32>,

    /* Float corresponding to the angle (rad) */
    pub angle: f32,
}

impl GradientValueData {
    /// Creates an empty gradient.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a gradient of one colour.
    pub fn from_color(col: ColorRgba) -> Self {
        let mut s = Self::default();
        s.colors.push(col);
        s.update_colors_ok();
        s
    }

    /// Creates a gradient of the given colours and angle.
    pub fn from_colors(cols: Vec<ColorRgba>, ang: f32) -> Self {
        let mut s = Self {
            colors: cols,
            colors_ok_lab_a: Vec::new(),
            angle: ang,
        };
        s.update_colors_ok();
        s
    }

    pub fn reset(&mut self, col: ColorRgba) {
        self.colors.clear();
        self.colors.push(col);
        self.angle = 0.0;
        self.update_colors_ok();
    }

    pub fn update_colors_ok(&mut self) {
        self.colors_ok_lab_a.clear();
        for c in &self.colors {
            let oklab = c.as_ok_lab();
            self.colors_ok_lab_a.push(oklab.l as f32);
            self.colors_ok_lab_a.push(oklab.a as f32);
            self.colors_ok_lab_a.push(oklab.b as f32);
            self.colors_ok_lab_a.push(c.a as f32);
        }
    }
}

impl IComplexConfigValue for GradientValueData {
    fn get_data_type(&self) -> ConfigValueDataTypes {
        ConfigValueDataTypes::Gradient
    }

    fn to_string(&self) -> String {
        let mut result = String::new();
        for c in &self.colors {
            result += &format!("{:x} ", c.get_as_hex());
        }

        result += &format!("{}deg", (self.angle as f64 * 180.0 / PI) as i32);
        result
    }
}

impl PartialEq for GradientValueData {
    fn eq(&self, other: &Self) -> bool {
        if other.colors.len() != self.colors.len() || self.angle != other.angle {
            return false;
        }

        for i in 0..self.colors.len() {
            if self.colors[i] != other.colors[i] {
                return false;
            }
        }

        true
    }
}

/// A gap in CSS shorthand style (top, right, bottom, left).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CssGapData {
    /* Css like directions */
    pub top: i64,
    pub right: i64,
    pub bottom: i64,
    pub left: i64,
}

impl CssGapData {
    /// Creates a zero gap.
    pub fn new() -> Self {
        Self {
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
        }
    }

    /// Creates a gap with the same value on every side.
    pub fn from_global(global: i64) -> Self {
        Self {
            top: global,
            right: global,
            bottom: global,
            left: global,
        }
    }

    /// Creates a gap from a vertical and a horizontal value.
    pub fn from_vertical_horizontal(vertical: i64, horizontal: i64) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }

    /// Creates a gap from top, horizontal and bottom values.
    pub fn from_top_horizontal_bottom(top: i64, horizontal: i64, bottom: i64) -> Self {
        Self {
            top,
            right: horizontal,
            bottom,
            left: horizontal,
        }
    }

    /// Creates a gap from all four sides.
    pub fn from_sides(top: i64, right: i64, bottom: i64, left: i64) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    pub fn parse_gap_data(&mut self, varlist: &VarList2) -> Result<(), StoError> {
        let to_int = |string: &str| -> Result<i32, StoError> { stoi(string) };

        match varlist.size() {
            1 => {
                *self = CssGapData::from_global(to_int(varlist.get(0))? as i64);
            }
            2 => {
                *self = CssGapData::from_vertical_horizontal(
                    to_int(varlist.get(0))? as i64,
                    to_int(varlist.get(1))? as i64,
                );
            }
            3 => {
                *self = CssGapData::from_top_horizontal_bottom(
                    to_int(varlist.get(0))? as i64,
                    to_int(varlist.get(1))? as i64,
                    to_int(varlist.get(2))? as i64,
                );
            }
            4 => {
                *self = CssGapData::from_sides(
                    to_int(varlist.get(0))? as i64,
                    to_int(varlist.get(1))? as i64,
                    to_int(varlist.get(2))? as i64,
                    to_int(varlist.get(3))? as i64,
                );
            }
            _ => {
                log(LogLevel::Warn, "Too many arguments provided for gaps.");
                *self = CssGapData::from_sides(
                    to_int(varlist.get(0))? as i64,
                    to_int(varlist.get(1))? as i64,
                    to_int(varlist.get(2))? as i64,
                    to_int(varlist.get(3))? as i64,
                );
            }
        }
        Ok(())
    }

    pub fn reset(&mut self, global: i64) {
        self.top = global;
        self.right = global;
        self.bottom = global;
        self.left = global;
    }
}

impl IComplexConfigValue for CssGapData {
    fn get_data_type(&self) -> ConfigValueDataTypes {
        ConfigValueDataTypes::CssValue
    }

    fn to_string(&self) -> String {
        format!("{} {} {} {}", self.top, self.right, self.bottom, self.left)
    }
}

/// The named font weights.
pub static WEIGHTS: LazyLock<BTreeMap<&'static str, i32>> = LazyLock::new(|| {
    BTreeMap::from([
        ("thin", 100),
        ("ultralight", 200),
        ("light", 300),
        ("semilight", 350),
        ("book", 380),
        ("normal", 400),
        ("medium", 500),
        ("semibold", 600),
        ("bold", 700),
        ("ultrabold", 800),
        ("heavy", 900),
        ("ultraheavy", 1000),
    ])
});

/// A font weight.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FontWeightConfigValueData {
    pub value: i64, // default to normal weight
}

impl Default for FontWeightConfigValueData {
    fn default() -> Self {
        Self { value: 400 }
    }
}

impl FontWeightConfigValueData {
    /// Creates the normal weight (400).
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a weight from a name or a number.
    pub fn from_weight(weight: &str) -> Result<Self, StoError> {
        let mut s = Self::default();
        s.parse_weight(weight)?;
        Ok(s)
    }

    /// Creates a weight with the given value.
    pub fn from_value(def: i64) -> Self {
        Self { value: def }
    }

    pub fn parse_weight(&mut self, str_weight: &str) -> Result<(), StoError> {
        let lc_weight = str_weight.to_ascii_lowercase();

        if let Some(weight) = WEIGHTS.get(lc_weight.as_str()) {
            self.value = *weight as i64;
        } else {
            // A number inside [100, 1000] leaves the value unchanged.
            let w_i = stoi(str_weight)?;
            if !(100..=1000).contains(&w_i) {
                self.value = 400;
            }
        }
        Ok(())
    }
}

impl IComplexConfigValue for FontWeightConfigValueData {
    fn get_data_type(&self) -> ConfigValueDataTypes {
        ConfigValueDataTypes::FontWeight
    }

    fn to_string(&self) -> String {
        format!("{}", self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varlist(s: &str) -> VarList2 {
        VarList2::new_str(s, 0, 's', true, true)
    }

    // Expected values: the CSS shorthand of the gap constructors.
    #[test]
    fn css_gap_parse() {
        let mut g = CssGapData::new();
        g.parse_gap_data(&varlist("5")).unwrap();
        assert_eq!(g, CssGapData::from_sides(5, 5, 5, 5));
        g.parse_gap_data(&varlist("1 2")).unwrap();
        assert_eq!(g, CssGapData::from_sides(1, 2, 1, 2));
        g.parse_gap_data(&varlist("1 2 3")).unwrap();
        assert_eq!(g, CssGapData::from_sides(1, 2, 3, 2));
        g.parse_gap_data(&varlist("1 2 3 4")).unwrap();
        assert_eq!(g, CssGapData::from_sides(1, 2, 3, 4));
        assert_eq!(g.to_string(), "1 2 3 4");
        assert_eq!(g.get_data_type(), ConfigValueDataTypes::CssValue);
    }

    #[test]
    fn css_gap_too_many_arguments_warns_and_takes_four() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink_seen = seen.clone();
        crate::log::set_log_sink(Some(Rc::new(move |level, msg: &str| {
            sink_seen.borrow_mut().push((level, msg.to_string()))
        })));
        let mut g = CssGapData::new();
        g.parse_gap_data(&varlist("1 2 3 4 5")).unwrap();
        crate::log::set_log_sink(None);
        assert_eq!(g, CssGapData::from_sides(1, 2, 3, 4));
        assert_eq!(
            seen.borrow().as_slice(),
            &[(
                LogLevel::Warn,
                "Too many arguments provided for gaps.".to_string()
            )]
        );
    }

    #[test]
    fn css_gap_invalid_number_is_an_error_and_keeps_the_value() {
        let mut g = CssGapData::from_global(7);
        assert_eq!(
            g.parse_gap_data(&varlist("abc")),
            Err(StoError::InvalidArgument)
        );
        assert_eq!(g, CssGapData::from_global(7));
        // An empty list falls into the default branch and parses "" (an invalid-argument error).
        assert_eq!(
            g.parse_gap_data(&varlist("")),
            Err(StoError::InvalidArgument)
        );
        g.reset(3);
        assert_eq!(g, CssGapData::from_global(3));
    }

    // Expected values: the named weights and the numeric parsing.
    #[test]
    fn font_weight_parse() {
        assert_eq!(FontWeightConfigValueData::new().value, 400);
        assert_eq!(
            FontWeightConfigValueData::from_weight("Bold")
                .unwrap()
                .value,
            700
        );
        assert_eq!(
            FontWeightConfigValueData::from_weight("ultraheavy")
                .unwrap()
                .value,
            1000
        );
        assert_eq!(
            FontWeightConfigValueData::from_weight("50").unwrap().value,
            400
        );
        assert_eq!(
            FontWeightConfigValueData::from_weight("2000")
                .unwrap()
                .value,
            400
        );
        // In range: parsing leaves the value as it was (400 for a new object).
        assert_eq!(
            FontWeightConfigValueData::from_weight("650").unwrap().value,
            400
        );
        let mut w = FontWeightConfigValueData::from_value(300);
        w.parse_weight("650").unwrap();
        assert_eq!(w.value, 300);
        assert_eq!(w.parse_weight("heavyish"), Err(StoError::InvalidArgument));
        assert_eq!(w.to_string(), "300");
        assert_eq!(w.get_data_type(), ConfigValueDataTypes::FontWeight);
    }

    // Expected values: `to_string` writes each colour as hex of `get_as_hex`,
    // then the angle in whole degrees.
    #[test]
    fn gradient_to_string_and_equality() {
        let g = GradientValueData::from_color(ColorRgba::from_hex(0xff444444));
        assert_eq!(g.to_string(), "ff444444 0deg");
        assert_eq!(g.colors_ok_lab_a.len(), 4);
        assert_eq!(g.colors_ok_lab_a[3], 1.0);
        let two = GradientValueData::from_colors(
            vec![
                ColorRgba::from_hex(0xffff0000),
                ColorRgba::from_hex(0x8000ff00),
            ],
            std::f32::consts::FRAC_PI_4,
        );
        assert_eq!(two.to_string(), "ffff0000 8000ff00 45deg");
        assert_ne!(g, two);
        let mut r = two.clone();
        assert_eq!(r, two);
        r.reset(ColorRgba::from_hex(0xff444444));
        assert_eq!(r, g);
        assert_eq!(r.get_data_type(), ConfigValueDataTypes::Gradient);
        assert!(GradientValueData::new().colors.is_empty());
    }
}
