// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Colour spaces are plain structs at module level (`Srgb`, `Hsl`, `OkLab`, `Xy`,
// `Xyz`) and `PcPrimaries` holds a set of primaries.
// `Matrix3::mul_xyz` multiplies a matrix with an XYZ colour and
// `Matrix3::mul_matrix` two matrices; both are also `std::ops::Mul` impls.
// `BRADFORD` and `BRADFORD_INV` are lazily initialised statics (`LazyLock`).

//! Colours and colour-management matrices.

use std::ops::{Div, Mul};
use std::sync::LazyLock;

/// sRGB (not linear) 0.0 - 1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Srgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

/// HSL 0.0 - 1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsl {
    pub h: f64,
    pub s: f64,
    pub l: f64,
}

/// OkLab 0.0 - 1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OkLab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

/// chromaticity 0.0 - 1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

/// XYZ 0.0 - 1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Xyz {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Div for Xyz {
    type Output = Xyz;

    /// `XYZ::operator/`: per-component division.
    fn div(self, other: Xyz) -> Xyz {
        Xyz {
            x: self.x / other.x,
            y: self.y / other.y,
            z: self.z / other.z,
        }
    }
}

fn gamma_to_linear(input: f64) -> f64 {
    if input >= 0.04045 {
        ((input + 0.055) / 1.055).powf(2.4)
    } else {
        input / 12.92
    }
}

fn linear_to_gamma(input: f64) -> f64 {
    if input >= 0.0031308 {
        (1.055 * input.powf(0.41666666666)) - 0.055
    } else {
        12.92 * input
    }
}

fn hue_to_rgb(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + ((q - p) * 6.0 * t);
    }
    if t < 1.0 / 2.0 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + ((q - p) * (2.0 / 3.0 - t) * 6.0);
    }
    p
}

/// A colour, stored as sRGB.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    // SRGB space for internal color storage
    r: f64,
    g: f64,
    b: f64,
}

impl Color {
    /// Black.
    pub fn new() -> Color {
        Color::default()
    }

    /// The colour of sRGB components.
    pub fn from_rgb(rgb: &Srgb) -> Color {
        Color {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        }
    }

    /// The colour of HSL components.
    pub fn from_hsl(hsl: &Hsl) -> Color {
        let (r, g, b);
        if hsl.s <= 0.0 {
            r = hsl.l;
            g = hsl.l;
            b = hsl.l;
        } else {
            let q = if hsl.l < 0.5 {
                hsl.l * (1.0 + hsl.s)
            } else {
                hsl.l + hsl.s - (hsl.l * hsl.s)
            };
            let p = (2.0 * hsl.l) - q;
            r = hue_to_rgb(p, q, hsl.h + (1.0 / 3.0));
            g = hue_to_rgb(p, q, hsl.h);
            b = hue_to_rgb(p, q, hsl.h - (1.0 / 3.0));
        }
        Color { r, g, b }
    }

    /// The colour of Oklab components.
    pub fn from_oklab(lab: &OkLab) -> Color {
        let l = (lab.l + (lab.a * 0.3963377774) + (lab.b * 0.2158037573)).powf(3.0);
        let m = (lab.l + (lab.a * (-0.1055613458)) + (lab.b * (-0.0638541728))).powf(3.0);
        let s = (lab.l + (lab.a * (-0.0894841775)) + (lab.b * (-1.2914855480))).powf(3.0);

        Color {
            r: linear_to_gamma((l * 4.0767416621) + (m * -3.3077115913) + (s * 0.2309699292)),
            g: linear_to_gamma((l * (-1.2684380046)) + (m * 2.6097574011) + (s * (-0.3413193965))),
            b: linear_to_gamma((l * (-0.0041960863)) + (m * (-0.7034186147)) + (s * 1.7076147010)),
        }
    }

    /// The colour as sRGB.
    pub fn as_rgb(&self) -> Srgb {
        Srgb {
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }

    /// The colour as HSL.
    pub fn as_hsl(&self) -> Hsl {
        let (r, g, b) = (self.r, self.g, self.b);
        let vmax = r.max(g).max(b);
        let vmin = r.min(g).min(b);
        let mut h = 0.0;
        let l = (vmax + vmin) / 2.0;

        if vmax == vmin {
            return Hsl { h: 0.0, s: 0.0, l };
        }

        let d = vmax - vmin;
        let s = if l > 0.5 {
            d / (2.0 - vmax - vmin)
        } else {
            d / (vmax + vmin)
        };

        if vmax == r {
            h = (g - b) / d + (if g < b { 6.0 } else { 0.0 });
        }
        if vmax == g {
            h = (b - r) / d + 2.0;
        }
        if vmax == b {
            h = (r - g) / d + 4.0;
        }

        h /= 6.0;

        Hsl { h, s, l }
    }

    /// The colour as OkLab.
    pub fn as_oklab(&self) -> OkLab {
        let lin_r = gamma_to_linear(self.r);
        let lin_g = gamma_to_linear(self.g);
        let lin_b = gamma_to_linear(self.b);

        // The cube root is taken in single precision: the double argument is narrowed to f32 and the result widened again, which keeps the output stable.
        let l = ((0.4122214708 * lin_r) + (0.5363325363 * lin_g) + (0.0514459929 * lin_b)) as f32;
        let m = ((0.2119034982 * lin_r) + (0.6806995451 * lin_g) + (0.1073969566 * lin_b)) as f32;
        let s = ((0.0883024619 * lin_r) + (0.2817188376 * lin_g) + (0.6299787005 * lin_b)) as f32;
        let l = f64::from(l.cbrt());
        let m = f64::from(m.cbrt());
        let s = f64::from(s.cbrt());

        OkLab {
            l: (l * 0.2104542553) + (m * 0.7936177850) + (s * (-0.0040720468)),
            a: (l * 1.9779984951) + (m * (-2.4285922050)) + (s * 0.4505937099),
            b: (l * 0.0259040371) + (m * 0.7827717662) + (s * (-0.8086757660)),
        }
    }
}

/// A 3x3 matrix for colour-management transformations.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Matrix3 {
    m: [[f64; 3]; 3],
}

static IDENTITY3: Matrix3 = Matrix3 {
    m: [
        [1.0, 0.0, 0.0], //
        [0.0, 1.0, 0.0], //
        [0.0, 0.0, 1.0], //
    ],
};

impl Matrix3 {
    /// The matrix of `values` (row-major).
    pub fn new(values: [[f64; 3]; 3]) -> Matrix3 {
        Matrix3 { m: values }
    }

    /// The determinant.
    pub fn determinant(&self) -> f64 {
        let m = &self.m;
        m[0][0] * (m[1][1] * m[2][2] - m[2][1] * m[1][2])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// The inverse matrix, or `None` when the matrix is singular (a zero or
    /// non-finite determinant).
    pub fn try_invert(&self) -> Option<Matrix3> {
        let det = self.determinant();
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        Some(self.invert())
    }

    /// Whether every element is finite.
    pub fn is_finite(&self) -> bool {
        self.m.iter().flatten().all(|v| v.is_finite())
    }

    /// The inverse matrix (non-finite elements when the matrix is singular;
    /// see `try_invert`).
    pub fn invert(&self) -> Matrix3 {
        let m = &self.m;
        let inv_det = 1.0
            / (
                0.0 + m[0][0] * (m[1][1] * m[2][2] - m[2][1] * m[1][2])
                    - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                    + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
                //
            );

        Matrix3::new([
            [
                (m[1][1] * m[2][2] - m[2][1] * m[1][2]) * inv_det,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det, //
            ],
            [
                (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
                (m[1][0] * m[0][2] - m[0][0] * m[1][2]) * inv_det, //
            ],
            [
                (m[1][0] * m[2][1] - m[2][0] * m[1][1]) * inv_det,
                (m[2][0] * m[0][1] - m[0][0] * m[2][1]) * inv_det,
                (m[0][0] * m[1][1] - m[1][0] * m[0][1]) * inv_det, //
            ],
        ])
    }

    /// The matrix applied to an XYZ value.
    pub fn mul_xyz(&self, value: &Xyz) -> Xyz {
        let m = &self.m;
        Xyz {
            x: (m[0][0] * value.x) + (m[0][1] * value.y) + (m[0][2] * value.z), //
            y: (m[1][0] * value.x) + (m[1][1] * value.y) + (m[1][2] * value.z), //
            z: (m[2][0] * value.x) + (m[2][1] * value.y) + (m[2][2] * value.z), //
        }
    }

    /// The matrix product `self * other`.
    pub fn mul_matrix(&self, other: &Matrix3) -> Matrix3 {
        let mut res = [[0.0; 3]; 3];
        for (i, row) in res.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                for k in 0..3 {
                    *cell += self.m[i][k] * other.m[k][j];
                }
            }
        }
        Matrix3::new(res)
    }

    /// The rows of the matrix.
    pub fn mat(&self) -> &[[f64; 3]; 3] {
        &self.m
    }

    /// The identity matrix.
    pub fn identity() -> &'static Matrix3 {
        &IDENTITY3
    }
}

impl Mul<Xyz> for Matrix3 {
    type Output = Xyz;

    fn mul(self, value: Xyz) -> Xyz {
        self.mul_xyz(&value)
    }
}

impl Mul<Matrix3> for Matrix3 {
    type Output = Matrix3;

    fn mul(self, other: Matrix3) -> Matrix3 {
        self.mul_matrix(&other)
    }
}

/// `xy2xyz`.
pub fn xy2xyz(xy: &Xy) -> Xyz {
    if xy.y == 0.0 {
        return Xyz {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        };
    }

    Xyz {
        x: xy.x / xy.y,
        y: 1.0,
        z: (1.0 - xy.x - xy.y) / xy.y,
    }
}

static BRADFORD: LazyLock<Matrix3> = LazyLock::new(|| {
    Matrix3::new([
        [0.8951, 0.2664, -0.1614], //
        [-0.7502, 1.7135, 0.0367], //
        [0.0389, -0.0685, 1.0296], //
    ])
});

static BRADFORD_INV: LazyLock<Matrix3> = LazyLock::new(|| BRADFORD.invert());

/// The Bradford adaptation from white point `src` to `dst`.
pub fn adapt_white(src: &Xy, dst: &Xy) -> Matrix3 {
    if src == dst {
        return *Matrix3::identity();
    }

    let src_xyz = xy2xyz(src);
    let dst_xyz = xy2xyz(dst);
    let factors = BRADFORD.mul_xyz(&dst_xyz) / BRADFORD.mul_xyz(&src_xyz);

    BRADFORD_INV
        .mul_matrix(&Matrix3::new([
            [factors.x, 0.0, 0.0], //
            [0.0, factors.y, 0.0], //
            [0.0, 0.0, factors.z], //
        ]))
        .mul_matrix(&BRADFORD)
}

/// A set of colour primaries with a white point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PcPrimaries {
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
}

impl PcPrimaries {
    /// The smallest absolute determinant of the chromaticity matrix that
    /// counts as a colour space. Real primaries span a triangle whose
    /// determinant is about 0.1 or more; collinear chromaticities give zero
    /// up to rounding.
    const MIN_DETERMINANT: f64 = 1e-9;

    /// The matrix that maps linear RGB to XYZ with these primaries, or `None`
    /// when the primaries do not describe a colour space (collinear
    /// chromaticities, a white point with y = 0, non-finite values).
    pub fn try_to_xyz(&self) -> Option<Matrix3> {
        // Each primary is the chromaticity column (x, y, 1 - x - y), which is
        // its XYZ direction. Unlike `xy2xyz` (Y normalised to 1) this also
        // holds primaries on the y = 0 line, such as the CIE 1931 XYZ set
        // (red (1, 0), green (0, 1), blue (0, 0)), whose matrix is diagonal.
        let column = |c: &Xy| [c.x, c.y, 1.0 - c.x - c.y];
        let (r, g, b) = (column(&self.red), column(&self.green), column(&self.blue));
        let chromaticities = Matrix3::new([
            [r[0], g[0], b[0]], //
            [r[1], g[1], b[1]], //
            [r[2], g[2], b[2]], //
        ]);
        if self.white.y == 0.0
            || !self.white.x.is_finite()
            || !self.white.y.is_finite()
            || chromaticities.determinant().abs() < Self::MIN_DETERMINANT
        {
            return None;
        }

        let s = chromaticities.try_invert()?.mul_xyz(&xy2xyz(&self.white));

        let m = Matrix3::new([
            [s.x * r[0], s.y * g[0], s.z * b[0]], //
            [s.x * r[1], s.y * g[1], s.z * b[1]], //
            [s.x * r[2], s.y * g[2], s.z * b[2]], //
        ]);
        // A white point on an edge of the triangle leaves a zero column.
        (m.is_finite() && m.determinant().abs() >= Self::MIN_DETERMINANT).then_some(m)
    }

    /// Whether the primaries describe a colour space (`try_to_xyz` succeeds).
    pub fn is_valid(&self) -> bool {
        self.try_to_xyz().is_some()
    }

    /// The matrix that maps linear RGB to XYZ with these primaries. Primaries
    /// that describe no colour space map to the identity instead of
    /// non-finite values; callers that must reject them check `is_valid`.
    pub fn to_xyz(&self) -> Matrix3 {
        self.try_to_xyz().unwrap_or(IDENTITY3)
    }

    /// The matrix that maps linear RGB with these primaries to linear RGB with the `dst` primaries.
    /// Primaries that describe no colour space (see `is_valid`) on either
    /// side give the identity instead of non-finite values.
    pub fn convert_matrix(&self, dst: &PcPrimaries) -> Matrix3 {
        let (Some(src_to_xyz), Some(dst_to_xyz)) = (self.try_to_xyz(), dst.try_to_xyz()) else {
            return IDENTITY3;
        };
        dst_to_xyz
            .invert()
            .mul_matrix(&adapt_white(&self.white, &dst.white))
            .mul_matrix(&src_to_xyz)
    }
}
