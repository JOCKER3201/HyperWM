// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `ColorRgba` is built on hyperwm-graphics' `Color`, `Srgb`, `Hsl` and `OkLab`.
// Subtraction and scaled addition are stubs that panic; they exist so that
// `ColorRgba` is an animatable type of hyperwm-utils' animation
// (`AnimatedType`, `AnimableType`).

use std::ops::Sub;
use std::sync::LazyLock;

use hyperwm_graphics::color::Color;
pub use hyperwm_graphics::color::{Hsl, OkLab, Srgb};
use hyperwm_utils::animation::{AnimableType, AnimatedType};

fn alpha(c: u64) -> f64 {
    ((c >> 24) & 0xff) as f64 / 255.0
}

fn red(c: u64) -> f64 {
    ((c >> 16) & 0xff) as f64 / 255.0
}

fn green(c: u64) -> f64 {
    ((c >> 8) & 0xff) as f64 / 255.0
}

fn blue(c: u64) -> f64 {
    (c & 0xff) as f64 / 255.0
}

/// An sRGB colour with alpha and a cached OkLab value.
#[derive(Clone, Copy, Debug, Default)]
pub struct ColorRgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,

    ok_lab: OkLab, // cache for the OkLab representation
}

impl ColorRgba {
    /// Creates a colour from its channels.
    pub fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        let mut s = Self {
            r: r as f64,
            g: g as f64,
            b: b as f64,
            a: a as f64,
            ok_lab: OkLab::default(),
        };
        s.ok_lab = Color::from_rgb(&Srgb {
            r: s.r,
            g: s.g,
            b: s.b,
        })
        .as_oklab();
        s
    }

    /// Creates a colour from `0xAARRGGBB`.
    pub fn from_hex(hex: u64) -> Self {
        let mut s = Self {
            r: red(hex),
            g: green(hex),
            b: blue(hex),
            a: alpha(hex),
            ok_lab: OkLab::default(),
        };
        s.ok_lab = Color::from_rgb(&Srgb {
            r: s.r,
            g: s.g,
            b: s.b,
        })
        .as_oklab();
        s
    }

    /// Creates a colour from a graphics colour and an alpha.
    pub fn from_color(color: &Color, a: f32) -> Self {
        let srgb = color.as_rgb();
        Self {
            r: srgb.r,
            g: srgb.g,
            b: srgb.b,
            a: a as f64,
            ok_lab: color.as_oklab(),
        }
    }

    /// The colour as `0xAARRGGBB`.
    pub fn get_as_hex(&self) -> u32 {
        // Truncation of `x * 255`, saturating where the conversion is out of range.
        let channel = |x: f64| (x * 255.0_f32 as f64) as u32;
        channel(self.a)
            .wrapping_mul(0x1000000)
            .wrapping_add(channel(self.r).wrapping_mul(0x10000))
            .wrapping_add(channel(self.g).wrapping_mul(0x100))
            .wrapping_add(channel(self.b))
    }

    pub fn as_rgb(&self) -> Srgb {
        Srgb {
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }

    pub fn as_ok_lab(&self) -> OkLab {
        self.ok_lab
    }

    pub fn as_hsl(&self) -> Hsl {
        Color::from_oklab(&self.ok_lab).as_hsl()
    }

    pub fn strip_a(&self) -> ColorRgba {
        ColorRgba::new(self.r as f32, self.g as f32, self.b as f32, 1.0)
    }

    pub fn modify_a(&self, newa: f32) -> ColorRgba {
        ColorRgba::new(self.r as f32, self.g as f32, self.b as f32, newa)
    }
}

impl PartialEq for ColorRgba {
    fn eq(&self, c2: &Self) -> bool {
        c2.r == self.r && c2.g == self.g && c2.b == self.b && c2.a == self.a
    }
}

// stubs for the animation manager
impl Sub for ColorRgba {
    type Output = ColorRgba;

    fn sub(self, _c2: ColorRgba) -> ColorRgba {
        panic!("ColorRgba: - is a STUB");
    }
}

impl AnimatedType for ColorRgba {}

impl AnimableType for ColorRgba {
    /// `begun + (delta * step)`: the multiplication is the first stub reached.
    fn add_scaled(_begun: &Self, _delta: &Self, _pointy: f32) -> Self {
        panic!("ColorRgba: * is a STUB");
    }
}

impl From<u64> for ColorRgba {
    fn from(hex: u64) -> Self {
        ColorRgba::from_hex(hex)
    }
}

/// Named colours.
pub mod colors {
    use super::{ColorRgba, LazyLock};

    pub static WHITE: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(1.0, 1.0, 1.0, 1.0));
    pub static GREEN: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(0.0, 1.0, 0.0, 1.0));
    pub static BLUE: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(0.0, 0.0, 1.0, 1.0));
    pub static RED: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(1.0, 0.0, 0.0, 1.0));
    pub static ORANGE: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(1.0, 0.5, 0.0, 1.0));
    pub static YELLOW: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(1.0, 1.0, 0.0, 1.0));
    pub static MAGENTA: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(1.0, 0.0, 1.0, 1.0));
    pub static PURPLE: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(0.5, 0.0, 0.5, 1.0));
    pub static LIME: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(0.5, 1.0, 0.1, 1.0));
    pub static LIGHT_BLUE: LazyLock<ColorRgba> =
        LazyLock::new(|| ColorRgba::new(0.1, 1.0, 1.0, 1.0));
    pub static BLACK: LazyLock<ColorRgba> = LazyLock::new(|| ColorRgba::new(0.0, 0.0, 0.0, 1.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values: the 0xAARRGGBB channel layout.
    #[test]
    fn hex_round_trip() {
        let c = ColorRgba::from_hex(0xff444444);
        assert_eq!(c.a, 1.0);
        assert_eq!(c.r, 0x44 as f64 / 255.0);
        assert_eq!(c.get_as_hex(), 0xff444444);
        assert_eq!(ColorRgba::from_hex(0x14EEF5FF).get_as_hex(), 0x14EEF5FF);
        // -1 converted to u64: every channel is 0xff.
        assert_eq!(ColorRgba::from_hex(-1_i64 as u64).get_as_hex(), 0xffffffff);
    }

    // Expected values: OkLab of sRGB white is (1, 0, 0) and of black (0, 0, 0)
    // (Björn Ottosson's OkLab definition).
    #[test]
    fn ok_lab_reference_points() {
        let w = colors::WHITE.as_ok_lab();
        assert!(
            (w.l - 1.0).abs() < 1e-4 && w.a.abs() < 1e-4 && w.b.abs() < 1e-4,
            "{w:?}"
        );
        let b = colors::BLACK.as_ok_lab();
        assert!(b.l.abs() < 1e-9 && b.a.abs() < 1e-9 && b.b.abs() < 1e-9);
    }

    // Expected values: HSL of pure red is (0, 1, 0.5), of pure blue (2/3, 1, 0.5).
    #[test]
    fn hsl_through_ok_lab() {
        let r = colors::RED.as_hsl();
        assert!(
            r.h.abs() < 1e-3 && (r.s - 1.0).abs() < 1e-3 && (r.l - 0.5).abs() < 1e-3,
            "{r:?}"
        );
        let b = colors::BLUE.as_hsl();
        assert!(
            (b.h - 2.0 / 3.0).abs() < 1e-3 && (b.l - 0.5).abs() < 1e-3,
            "{b:?}"
        );
    }

    #[test]
    fn strip_and_modify_alpha() {
        let c = ColorRgba::from_hex(0x80ff0000);
        assert_eq!(c.strip_a().get_as_hex(), 0xffff0000);
        assert_eq!(c.modify_a(0.0).get_as_hex(), 0x00ff0000);
        assert_eq!(c.strip_a(), ColorRgba::new(1.0, 0.0, 0.0, 1.0));
    }
}
