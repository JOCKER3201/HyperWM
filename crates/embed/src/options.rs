// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: the compositor's options as the shell reads them (contract 1.6).
// The embedded shell reads the options it follows (the decorations'
// rounding, border and gaps) in process, typed, instead of asking the IPC
// request `getoption` and parsing its reply.

//! Options: typed values of the compositor's configuration
//! ([`crate::Host::option`], contract 1.6).
//!
//! An option is named as `hyperctl getoption` names it (`general:gaps_out`,
//! `decoration:rounding`, `general:col.active_border`). The value is the
//! effective one: what the configuration files give (`hyperwm.lua`, its
//! modules and the packaged defaults), or what `hyperctl keyword` or a Lua
//! call set at run time on top of it. [`crate::Event::ConfigReloaded`] follows every
//! configuration reload; a shell that follows options reads them again then.

/// A colour as the compositor's options keep it: red, green, blue and alpha,
/// each from 0 to 1 (straight alpha).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba {
    /// Red.
    pub r: f64,
    /// Green.
    pub g: f64,
    /// Blue.
    pub b: f64,
    /// Alpha.
    pub a: f64,
}

impl Rgba {
    /// The colour of an `0xAARRGGBB` value, as the colour options store it.
    pub fn from_argb(argb: u32) -> Rgba {
        let channel = |shift: u32| f64::from((argb >> shift) & 0xff) / 255.0;
        Rgba {
            r: channel(16),
            g: channel(8),
            b: channel(0),
            a: channel(24),
        }
    }

    /// The colour as `0xAARRGGBB` (each channel clamped to 0..=1 and rounded).
    pub fn to_argb(self) -> u32 {
        let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        (channel(self.a) << 24) | (channel(self.r) << 16) | (channel(self.g) << 8) | channel(self.b)
    }
}

/// A gradient option (borders): its colours in order and its angle.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gradient {
    /// The colours, at least one for a set gradient.
    pub colors: Vec<Rgba>,
    /// The angle in radians.
    pub angle: f64,
}

/// Gaps on the four sides, in logical pixels, as HyperWM's gap options and
/// workspace rules keep them (the CSS order: top, right, bottom, left).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Gaps {
    /// Top.
    pub top: i64,
    /// Right.
    pub right: i64,
    /// Bottom.
    pub bottom: i64,
    /// Left.
    pub left: i64,
}

impl Gaps {
    /// The same gap on every side.
    pub const fn uniform(gap: i64) -> Gaps {
        Gaps {
            top: gap,
            right: gap,
            bottom: gap,
            left: gap,
        }
    }

    /// The smallest of the four sides.
    pub fn min_side(&self) -> i64 {
        self.top.min(self.right).min(self.bottom).min(self.left)
    }
}

/// The value of an option ([`crate::Host::option`]).
///
/// The variants follow the types of the option table and what the IPC
/// request `getoption` prints for them: `int`, `float`, `bool`, `str`,
/// `vec2`, `css gap data` and `gradient data`; a colour option, which
/// `getoption` prints as `int`, is [`OptionValue::Color`]. Types without a
/// variant of their own come as [`OptionValue::Text`], in the form
/// `getoption` prints them.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum OptionValue {
    /// An integer option.
    Int(i64),
    /// A floating-point option. The table keeps single precision; the value
    /// is the shortest decimal that reads back to it (0.3, not
    /// 0.30000001192092896).
    Float(f64),
    /// A boolean option.
    Bool(bool),
    /// A string option.
    String(String),
    /// A two-component vector option (`x`, `y`).
    Vec2(f64, f64),
    /// A colour option.
    Color(Rgba),
    /// A gradient option.
    Gradient(Gradient),
    /// A gaps option (`general:gaps_in`, `general:gaps_out`,
    /// `general:float_gaps`).
    Gaps(Gaps),
    /// An option of another type, as text (a font weight, say).
    Text(String),
}
