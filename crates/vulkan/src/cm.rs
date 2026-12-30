// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The Vulkan GLSL files under crates/vulkan/shaders/glsl/cm/ (compiled by
// `cargo xtask shaders`) hold the colour-management shader helpers (CM, cm_helpers,
// tonemap, gain, constants, defines), the loose GL uniforms become one std140
// uniform block, `CmUniforms`, and the named primaries and transfer functions
// follow the colour-management protocol.
// Every GLSL function also has a Rust counterpart here (f64), used by the CPU
// colour conversions and the tests.
// The primaries matrices repeat the colour code of hyperwm-graphics because
// hyperwm-vulkan depends on no crate of the graphics stack (docs/FOUNDATION.md
// section 2); hyperwm-graphics holds the canonical implementation.

//! Colour-management shader helpers: transfer functions, primaries
//! conversion, tone mapping and SDR gain, shared by every shader that
//! samples client content.
//!
//! The GLSL lives in `shaders/glsl/cm/` (`CM.glsl`, `cm_helpers.glsl`,
//! `tonemap.glsl`, `gain.glsl`, `primaries.glsl`, `constants.h`,
//! `defines.h`); a shader includes `CM.glsl` (which declares the
//! [`CmUniforms`] block) after defining the `USE_*` feature switches it
//! needs. The Rust functions below are the same formulas on `f64`, with
//! matrices row-major (`m[row][column]`, as the `Matrix3` of hyperwm-graphics); GLSL's
//! `mat3` is column-major, so a GLSL `mat3(a, b, c, ...)` literal is the
//! transpose of the row-major array written in the same order.

/// A row-major 3x3 matrix (`m[row][column]`).
pub type Mat3 = [[f64; 3]; 3];
/// An RGB triple.
pub type Vec3 = [f64; 3];
/// An RGBA quadruple (premultiplied where the GLSL code treats it so).
pub type Vec4 = [f64; 4];

/// The transfer functions (`CM_TRANSFER_FUNCTION_*`), with the values of `constants.h`.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TransferFunction {
    /// Internal, not normalised linear light.
    Linear = 0,
    Bt1886 = 1,
    #[default]
    Gamma22 = 2,
    Gamma28 = 3,
    St240 = 4,
    ExtLinear = 5,
    Log100 = 6,
    Log316 = 7,
    Xvycc = 8,
    Srgb = 9,
    ExtSrgb = 10,
    St2084Pq = 11,
    St428 = 12,
    Hlg = 13,
}

impl TransferFunction {
    /// Every transfer function, in enum order.
    pub const ALL: [TransferFunction; 14] = [
        TransferFunction::Linear,
        TransferFunction::Bt1886,
        TransferFunction::Gamma22,
        TransferFunction::Gamma28,
        TransferFunction::St240,
        TransferFunction::ExtLinear,
        TransferFunction::Log100,
        TransferFunction::Log316,
        TransferFunction::Xvycc,
        TransferFunction::Srgb,
        TransferFunction::ExtSrgb,
        TransferFunction::St2084Pq,
        TransferFunction::St428,
        TransferFunction::Hlg,
    ];

    /// The value a shader receives (`int tf`).
    pub fn as_raw(self) -> i32 {
        self as i32
    }

    /// The transfer function of a raw value; values outside the enum
    /// behave as sRGB, the `default:` branch of the GLSL switches.
    pub fn from_raw(raw: i32) -> TransferFunction {
        usize::try_from(raw)
            .ok()
            .and_then(|i| TransferFunction::ALL.get(i).copied())
            .unwrap_or(TransferFunction::Srgb)
    }

    /// The name of the transfer function.
    pub fn name(self) -> &'static str {
        match self {
            TransferFunction::Linear => "TF:INTERNAL LINEAR NOT NORMALISED",
            TransferFunction::Bt1886 => "TF:BT1886",
            TransferFunction::Gamma22 => "TF:GAMMA22",
            TransferFunction::Gamma28 => "TF:GAMMA28",
            TransferFunction::St240 => "TF:ST240",
            TransferFunction::ExtLinear => "TF:EXT_LINEAR",
            TransferFunction::Log100 => "TF:LOG_100",
            TransferFunction::Log316 => "TF:LOG_316",
            TransferFunction::Xvycc => "TF:XVYCC",
            TransferFunction::Srgb => "TF:SRGB",
            TransferFunction::ExtSrgb => "TF:EXT_SRGB",
            TransferFunction::St2084Pq => "TF:ST2084_PQ",
            TransferFunction::St428 => "TF:ST428",
            TransferFunction::Hlg => "TF:HLG",
        }
    }
}

/// The constants of `constants.h`.
pub mod constants {
    // sRGB constants
    pub const SRGB_POW: f64 = 2.4;
    pub const SRGB_CUT: f64 = 0.0031308;
    pub const SRGB_SCALE: f64 = 12.92;
    pub const SRGB_ALPHA: f64 = 1.055;

    pub const BT1886_POW: f64 = 1.0 / 0.45;
    pub const BT1886_CUT: f64 = 0.018053968510807;
    pub const BT1886_SCALE: f64 = 4.5;
    pub const BT1886_ALPHA: f64 = 1.0 + 5.5 * BT1886_CUT;

    // See SMPTE 240M.
    pub const ST240_POW: f64 = 1.0 / 0.45;
    pub const ST240_CUT: f64 = 0.0228;
    pub const ST240_SCALE: f64 = 4.0;
    pub const ST240_ALPHA: f64 = 1.1115;

    pub const ST428_POW: f64 = 2.6;
    pub const ST428_SCALE: f64 = 52.37 / 48.0;

    // PQ constants
    pub const PQ_M1: f64 = 0.1593017578125;
    pub const PQ_M2: f64 = 78.84375;
    pub const PQ_INV_M1: f64 = 1.0 / PQ_M1;
    pub const PQ_INV_M2: f64 = 1.0 / PQ_M2;
    pub const PQ_C1: f64 = 0.8359375;
    pub const PQ_C2: f64 = 18.8515625;
    pub const PQ_C3: f64 = 18.6875;

    // HLG constants
    pub const HLG_D_CUT: f64 = 1.0 / 12.0;
    pub const HLG_E_CUT: f64 = 0.5;
    pub const HLG_A: f64 = 0.17883277;
    pub const HLG_B: f64 = 0.28466892;
    pub const HLG_C: f64 = 0.55991073;

    pub const SDR_MIN_LUMINANCE: f64 = 0.2;
    pub const SDR_MAX_LUMINANCE: f64 = 80.0;
    pub const HDR_MIN_LUMINANCE: f64 = 0.005;
    pub const HDR_MAX_LUMINANCE: f64 = 10000.0;
    pub const HLG_MAX_LUMINANCE: f64 = 1000.0;

    /// `M_E` (2.718281828459045 in constants.h).
    pub const M_E: f64 = std::f64::consts::E;

    // HyperWM (cm_helpers.glsl): the tone-mapping modes of `CmUniforms.tonemapMode`.
    pub const CM_TONEMAP_OFF: i32 = 0;
    /// The extended Reinhard curve (`on` in the window rule and the option).
    pub const CM_TONEMAP_REINHARD: i32 = 1;
    pub const CM_TONEMAP_CLAMP: i32 = 2;
    /// The knee curve (`limited`), the USE_ALT_TONEMAP variant.
    pub const CM_TONEMAP_LIMITED: i32 = 3;
    /// The EETF of ITU-R BT.2390.
    pub const CM_TONEMAP_BT2390: i32 = 4;

    /// HDR reference white (ITU-R BT.2408), cd/m²: the reference the
    /// unmodified copy uses for an HDR source when the draw has no
    /// tone-mapping uniforms (a module without USE_TONEMAP).
    pub const HDR_REF_LUMINANCE: f64 = 203.0;
}

use constants::*;

/// `BT2020toLMS` of `tonemap.glsl`, row-major.
pub const BT2020_TO_LMS: Mat3 = [
    [0.3592, 0.6976, -0.0358],
    [-0.1922, 1.1004, 0.0755],
    [0.0070, 0.0749, 0.8434],
];

/// `LMStoBT2020` of `tonemap.glsl` (the inverse of [`BT2020_TO_LMS`]), row-major.
// The digits are tonemap.glsl's, kept as written.
#[allow(clippy::excessive_precision)]
pub const LMS_TO_BT2020: Mat3 = [
    [
        2.0701800566956135096,
        -1.3264568761030210255,
        0.20661600684785517081,
    ],
    [
        0.36498825003265747974,
        0.68046736285223514102,
        -0.045421753075853231409,
    ],
    [
        -0.049595542238932107896,
        -0.049421161186757487412,
        1.1879959417328034394,
    ],
];

/// `ICtCpPQ` of `tonemap.glsl` (ITU-R BT.2100's L'M'S' to ICtCp matrix), row-major.
pub const ICTCP_PQ: Mat3 = [
    [0.5, 0.5, 0.0],
    [1.61376953125, -3.323486328125, 1.709716796875],
    [4.378173828125, -4.24560546875, -0.132568359375],
];

/// `ICtCpPQInv` of `tonemap.glsl`, row-major.
// The digits are tonemap.glsl's, kept as written.
#[allow(clippy::excessive_precision)]
pub const ICTCP_PQ_INV: Mat3 = [
    [1.0, 0.0086090370379327566, 0.11102962500302595656],
    [1.0, -0.0086090370379327566, -0.11102962500302595656],
    [1.0, 0.560031335710679118, -0.32062717498731885185],
];

/// The 3x3 identity.
pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

// --- GLSL built-ins with GLSL semantics ---------------------------------------------------------

/// GLSL `sign`: 0 for 0 (Rust's `signum` gives 1).
fn sign(x: f64) -> f64 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn map3(v: Vec3, f: impl Fn(f64) -> f64) -> Vec3 {
    [f(v[0]), f(v[1]), f(v[2])]
}

fn rgb(c: Vec4) -> Vec3 {
    [c[0], c[1], c[2]]
}

fn with_rgb(c: Vec4, v: Vec3) -> Vec4 {
    [v[0], v[1], v[2], c[3]]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `m * v`.
pub fn mat3_mul_vec(m: &Mat3, v: Vec3) -> Vec3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

/// `a * b`.
pub fn mat3_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut res = [[0.0; 3]; 3];
    for (i, row) in res.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            for k in 0..3 {
                *cell += a[i][k] * b[k][j];
            }
        }
    }
    res
}

/// The inverse (GLSL `inverse`).
pub fn mat3_inverse(m: &Mat3) -> Mat3 {
    let inv_det = 1.0
        / (m[0][0] * (m[1][1] * m[2][2] - m[2][1] * m[1][2])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]));
    [
        [
            (m[1][1] * m[2][2] - m[2][1] * m[1][2]) * inv_det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
            (m[1][0] * m[0][2] - m[0][0] * m[1][2]) * inv_det,
        ],
        [
            (m[1][0] * m[2][1] - m[2][0] * m[1][1]) * inv_det,
            (m[2][0] * m[0][1] - m[0][0] * m[2][1]) * inv_det,
            (m[0][0] * m[1][1] - m[1][0] * m[0][1]) * inv_det,
        ],
    ]
}

/// The columns of a row-major matrix as GLSL `mat3` columns, each padded to
/// a `vec4` (std140), `passCMUniforms`'s column-major upload.
pub fn mat3_std140(m: &Mat3) -> [[f32; 4]; 3] {
    let col = |j: usize| [m[0][j] as f32, m[1][j] as f32, m[2][j] as f32, 0.0];
    [col(0), col(1), col(2)]
}

// --- primaries ----------------------------

/// A CIE 1931 chromaticity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

/// `xy2xyz`: the XYZ of a chromaticity with Y = 1 (as in `cm_helpers.glsl`).
pub fn xy2xyz(xy: Xy) -> Vec3 {
    if xy.y == 0.0 {
        return [0.0, 0.0, 0.0];
    }
    [xy.x / xy.y, 1.0, (1.0 - xy.x - xy.y) / xy.y]
}

/// The Bradford cone response matrix used by white point adaptation.
pub const BRADFORD: Mat3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// `adaptWhite`: the Bradford chromatic adaptation from white `src` to `dst`.
pub fn adapt_white(src: Xy, dst: Xy) -> Mat3 {
    if src == dst {
        return IDENTITY;
    }
    let src_xyz = mat3_mul_vec(&BRADFORD, xy2xyz(src));
    let dst_xyz = mat3_mul_vec(&BRADFORD, xy2xyz(dst));
    let factors = [
        dst_xyz[0] / src_xyz[0],
        dst_xyz[1] / src_xyz[1],
        dst_xyz[2] / src_xyz[2],
    ];
    let diag = [
        [factors[0], 0.0, 0.0],
        [0.0, factors[1], 0.0],
        [0.0, 0.0, factors[2]],
    ];
    mat3_mul(&mat3_mul(&mat3_inverse(&BRADFORD), &diag), &BRADFORD)
}

/// Colour primaries and white point (`SPCPRimaries`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Primaries {
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
}

impl Primaries {
    /// `toXYZ()`: RGB with these primaries to XYZ.
    pub fn to_xyz(&self) -> Mat3 {
        let r = xy2xyz(self.red);
        let g = xy2xyz(self.green);
        let b = xy2xyz(self.blue);
        let w = xy2xyz(self.white);
        let inv = mat3_inverse(&[[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]]);
        let s = mat3_mul_vec(&inv, w);
        [
            [s[0] * r[0], s[1] * g[0], s[2] * b[0]],
            [s[0] * r[1], s[1] * g[1], s[2] * b[1]],
            [s[0] * r[2], s[1] * g[2], s[2] * b[2]],
        ]
    }

    /// `convertMatrix(dst)`: RGB with these primaries to RGB with `dst`'s,
    /// white adapted with Bradford.
    pub fn convert_matrix(&self, dst: &Primaries) -> Mat3 {
        mat3_mul(
            &mat3_mul(
                &mat3_inverse(&dst.to_xyz()),
                &adapt_white(self.white, dst.white),
            ),
            &self.to_xyz(),
        )
    }
}

const fn xy(x: f64, y: f64) -> Xy {
    Xy { x, y }
}

/// The named colour primaries.
pub mod color_primaries {
    use super::{Primaries, xy};

    pub const BT709: Primaries = Primaries {
        red: xy(0.64, 0.33),
        green: xy(0.30, 0.60),
        blue: xy(0.15, 0.06),
        white: xy(0.3127, 0.3290),
    };
    pub const DEFAULT_PRIMARIES: Primaries = BT709;
    pub const PAL_M: Primaries = Primaries {
        red: xy(0.67, 0.33),
        green: xy(0.21, 0.71),
        blue: xy(0.14, 0.08),
        white: xy(0.310, 0.316),
    };
    pub const PAL: Primaries = Primaries {
        red: xy(0.640, 0.330),
        green: xy(0.290, 0.600),
        blue: xy(0.150, 0.060),
        white: xy(0.3127, 0.3290),
    };
    pub const NTSC: Primaries = Primaries {
        red: xy(0.630, 0.340),
        green: xy(0.310, 0.595),
        blue: xy(0.155, 0.070),
        white: xy(0.3127, 0.3290),
    };
    pub const GENERIC_FILM: Primaries = Primaries {
        red: xy(0.243, 0.692),
        green: xy(0.145, 0.049),
        blue: xy(0.681, 0.319),
        white: xy(0.310, 0.316),
    };
    pub const BT2020: Primaries = Primaries {
        red: xy(0.708, 0.292),
        green: xy(0.170, 0.797),
        blue: xy(0.131, 0.046),
        white: xy(0.3127, 0.3290),
    };
    pub const CIE1931_XYZ: Primaries = Primaries {
        red: xy(1.0, 0.0),
        green: xy(0.0, 1.0),
        blue: xy(0.0, 0.0),
        white: xy(1.0 / 3.0, 1.0 / 3.0),
    };
    pub const DCI_P3: Primaries = Primaries {
        red: xy(0.680, 0.320),
        green: xy(0.265, 0.690),
        blue: xy(0.150, 0.060),
        white: xy(0.314, 0.351),
    };
    pub const DISPLAY_P3: Primaries = Primaries {
        red: xy(0.680, 0.320),
        green: xy(0.265, 0.690),
        blue: xy(0.150, 0.060),
        white: xy(0.3127, 0.3290),
    };
    pub const ADOBE_RGB: Primaries = Primaries {
        red: xy(0.6400, 0.3300),
        green: xy(0.2100, 0.7100),
        blue: xy(0.1500, 0.0600),
        white: xy(0.3127, 0.3290),
    };
}

/// The named primaries (`CM_PRIMARIES_*`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NamedPrimaries {
    Srgb = 1,
    PalM = 2,
    Pal = 3,
    Ntsc = 4,
    GenericFilm = 5,
    Bt2020 = 6,
    Cie1931Xyz = 7,
    DciP3 = 8,
    DisplayP3 = 9,
    AdobeRgb = 10,
}

impl NamedPrimaries {
    /// `getPrimaries(name)`.
    pub fn primaries(self) -> Primaries {
        match self {
            NamedPrimaries::Srgb => color_primaries::BT709,
            NamedPrimaries::PalM => color_primaries::PAL_M,
            NamedPrimaries::Pal => color_primaries::PAL,
            NamedPrimaries::Ntsc => color_primaries::NTSC,
            NamedPrimaries::GenericFilm => color_primaries::GENERIC_FILM,
            NamedPrimaries::Bt2020 => color_primaries::BT2020,
            NamedPrimaries::Cie1931Xyz => color_primaries::CIE1931_XYZ,
            NamedPrimaries::DciP3 => color_primaries::DCI_P3,
            NamedPrimaries::DisplayP3 => color_primaries::DISPLAY_P3,
            NamedPrimaries::AdobeRgb => color_primaries::ADOBE_RGB,
        }
    }
}

// --- cm_helpers.glsl ----------------------------------------------------------------------------

/// `saturate` (USE_SDR_MOD): mixes towards the luminance given by row Y of
/// the target primaries-to-XYZ matrix.
pub fn saturate(color: Vec4, primaries: &Mat3, saturation: f64) -> Vec4 {
    if saturation == 1.0 {
        return color;
    }
    let brightness = primaries[1];
    let y = dot(rgb(color), brightness);
    with_rgb(color, map3(rgb(color), |c| y + (c - y) * saturation))
}

/// A 3D lookup table as `applyIcc3DLut` samples it: `size`³ RGB entries,
/// red varying fastest (texel `(r, g, b)` at `r + g * size + b * size * size`).
#[derive(Clone, Copy, Debug)]
pub struct IccLut<'a> {
    pub size: usize,
    pub data: &'a [[f32; 3]],
}

impl IccLut<'_> {
    /// `texture(iccLut3D, coord)` with linear filtering and clamp-to-edge.
    fn sample(&self, coord: Vec3) -> Vec3 {
        let n = self.size;
        let texel = |x: usize, y: usize, z: usize| {
            let v = self.data[x + y * n + z * n * n];
            [v[0] as f64, v[1] as f64, v[2] as f64]
        };
        // Texel space: coordinate * size - 0.5, split into the two neighbours and a weight.
        let split = |c: f64| {
            let u = (c * n as f64 - 0.5).clamp(0.0, (n - 1) as f64);
            let i0 = u.floor() as usize;
            let i1 = (i0 + 1).min(n - 1);
            (i0, i1, u - i0 as f64)
        };
        let (x0, x1, fx) = split(coord[0]);
        let (y0, y1, fy) = split(coord[1]);
        let (z0, z1, fz) = split(coord[2]);
        let lerp = |a: Vec3, b: Vec3, t: f64| {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]
        };
        let c00 = lerp(texel(x0, y0, z0), texel(x1, y0, z0), fx);
        let c10 = lerp(texel(x0, y1, z0), texel(x1, y1, z0), fx);
        let c01 = lerp(texel(x0, y0, z1), texel(x1, y0, z1), fx);
        let c11 = lerp(texel(x0, y1, z1), texel(x1, y1, z1), fx);
        lerp(lerp(c00, c10, fy), lerp(c01, c11, fy), fz)
    }
}

/// `applyIcc3DLut`.
pub fn apply_icc_3d_lut(linear_rgb01: Vec3, lut: &IccLut<'_>) -> Vec3 {
    let x = map3(linear_rgb01, |c| c.clamp(0.0, 1.0));
    // Map [0..1] to texel centers to avoid edge issues
    let n = lut.size as f64;
    let coord = map3(x, |c| (c * (n - 1.0) + 0.5) / n);
    lut.sample(coord)
}

/// `tfInvPQ`.
pub fn tf_inv_pq(color: Vec3) -> Vec3 {
    map3(color, |c| {
        let e = c.clamp(0.0, 1.0).powf(PQ_INV_M2);
        ((e - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * e)).powf(PQ_INV_M1)
    })
}

/// `tfInvHLG`.
pub fn tf_inv_hlg(color: Vec3) -> Vec3 {
    map3(color, |c| {
        if c <= HLG_E_CUT {
            c * c / 3.0
        } else {
            (((c - HLG_C) / HLG_A).exp() + HLG_B) / 12.0
        }
    })
}

/// `tfInvLinPow`: the linear segment for small values and a power function
/// for larger ones, from which sRGB, BT.1886 and others derive.
pub fn tf_inv_lin_pow(color: Vec3, gamma: f64, thres: f64, scale: f64, alpha: f64) -> Vec3 {
    map3(color, |c| {
        if c <= thres * scale {
            c / scale
        } else {
            ((c + alpha - 1.0) / alpha).powf(gamma)
        }
    })
}

/// `tfInvSRGB`.
pub fn tf_inv_srgb(color: Vec3) -> Vec3 {
    tf_inv_lin_pow(color, SRGB_POW, SRGB_CUT, SRGB_SCALE, SRGB_ALPHA)
}

/// `tfInvExtSRGB`: sRGB mirrored around 0.
pub fn tf_inv_ext_srgb(color: Vec3) -> Vec3 {
    let mag = tf_inv_srgb(map3(color, f64::abs));
    [
        sign(color[0]) * mag[0],
        sign(color[1]) * mag[1],
        sign(color[2]) * mag[2],
    ]
}

/// `tfInvBT1886`.
pub fn tf_inv_bt1886(color: Vec3) -> Vec3 {
    tf_inv_lin_pow(color, BT1886_POW, BT1886_CUT, BT1886_SCALE, BT1886_ALPHA)
}

/// `tfInvXVYCC`: BT.1886 mirrored around 0.
pub fn tf_inv_xvycc(color: Vec3) -> Vec3 {
    let mag = tf_inv_bt1886(map3(color, f64::abs));
    [
        sign(color[0]) * mag[0],
        sign(color[1]) * mag[1],
        sign(color[2]) * mag[2],
    ]
}

/// `tfInvST240`.
pub fn tf_inv_st240(color: Vec3) -> Vec3 {
    tf_inv_lin_pow(color, ST240_POW, ST240_CUT, ST240_SCALE, ST240_ALPHA)
}

/// `tfPQ`.
pub fn tf_pq(color: Vec3) -> Vec3 {
    map3(color, |c| {
        let e = c.clamp(0.0, 1.0).powf(PQ_M1);
        ((PQ_C1 + PQ_C2 * e) / (1.0 + PQ_C3 * e)).powf(PQ_M2)
    })
}

/// `tfHLG`.
pub fn tf_hlg(color: Vec3) -> Vec3 {
    map3(color, |c| {
        if c <= HLG_D_CUT {
            (c.max(0.0) * 3.0).sqrt()
        } else {
            HLG_A * (12.0 * c - HLG_B).max(0.0001).ln() + HLG_C
        }
    })
}

/// `tfLinPow`.
pub fn tf_lin_pow(color: Vec3, gamma: f64, thres: f64, scale: f64, alpha: f64) -> Vec3 {
    map3(color, |c| {
        if c <= thres {
            c * scale
        } else {
            c.powf(1.0 / gamma) * alpha - (alpha - 1.0)
        }
    })
}

/// `tfSRGB`.
pub fn tf_srgb(color: Vec3) -> Vec3 {
    tf_lin_pow(color, SRGB_POW, SRGB_CUT, SRGB_SCALE, SRGB_ALPHA)
}

/// `tfExtSRGB`.
pub fn tf_ext_srgb(color: Vec3) -> Vec3 {
    let mag = tf_srgb(map3(color, f64::abs));
    [
        sign(color[0]) * mag[0],
        sign(color[1]) * mag[1],
        sign(color[2]) * mag[2],
    ]
}

/// `tfBT1886`.
pub fn tf_bt1886(color: Vec3) -> Vec3 {
    tf_lin_pow(color, BT1886_POW, BT1886_CUT, BT1886_SCALE, BT1886_ALPHA)
}

/// `tfXVYCC`.
pub fn tf_xvycc(color: Vec3) -> Vec3 {
    let mag = tf_bt1886(map3(color, f64::abs));
    [
        sign(color[0]) * mag[0],
        sign(color[1]) * mag[1],
        sign(color[2]) * mag[2],
    ]
}

/// `tfST240`.
pub fn tf_st240(color: Vec3) -> Vec3 {
    tf_lin_pow(color, ST240_POW, ST240_CUT, ST240_SCALE, ST240_ALPHA)
}

/// `toLinearRGB`: decodes `color` with `tf`.
pub fn to_linear_rgb(color: Vec3, tf: TransferFunction) -> Vec3 {
    use TransferFunction as Tf;
    let ln10 = 10f64.ln();
    match tf {
        Tf::Linear => color,
        Tf::ExtLinear => color,
        Tf::St2084Pq => tf_inv_pq(color),
        Tf::Gamma22 => map3(color, |c| c.max(0.0).powf(2.2)),
        Tf::Gamma28 => map3(color, |c| c.max(0.0).powf(2.8)),
        Tf::Hlg => tf_inv_hlg(color),
        Tf::ExtSrgb => tf_inv_ext_srgb(color),
        Tf::Bt1886 => tf_inv_bt1886(color),
        Tf::St240 => tf_inv_st240(color),
        Tf::Log100 => map3(color, |c| {
            if c <= 0.0 {
                0.0
            } else {
                ((c - 1.0) * 2.0 * ln10).exp()
            }
        }),
        Tf::Log316 => map3(color, |c| {
            if c <= 0.0 {
                0.0
            } else {
                ((c - 1.0) * 2.5 * ln10).exp()
            }
        }),
        Tf::Xvycc => tf_inv_xvycc(color),
        Tf::St428 => map3(color, |c| c.max(0.0).powf(ST428_POW) * ST428_SCALE),
        Tf::Srgb => tf_inv_srgb(color),
    }
}

/// `toLinear`: un-premultiplies, decodes and premultiplies again.
pub fn to_linear(color: Vec4, tf: TransferFunction) -> Vec4 {
    if tf == TransferFunction::ExtLinear {
        return color;
    }
    let a = color[3];
    let straight = map3(rgb(color), |c| c / a.max(0.001));
    with_rgb(color, map3(to_linear_rgb(straight, tf), |c| c * a))
}

/// `toNit`: maps normalised values to `range` (cd/m²).
pub fn to_nit(color: Vec4, range: [f64; 2]) -> Vec4 {
    with_rgb(
        color,
        map3(rgb(color), |c| c * (range[1] - range[0]) + range[0]),
    )
}

/// `fromLinearRGB`: encodes linear `color` with `tf`.
pub fn from_linear_rgb(color: Vec3, tf: TransferFunction) -> Vec3 {
    use TransferFunction as Tf;
    let ln10 = 10f64.ln();
    match tf {
        Tf::ExtLinear => color,
        Tf::St2084Pq => tf_pq(color),
        Tf::Gamma22 => map3(color, |c| c.max(0.0).powf(1.0 / 2.2)),
        Tf::Gamma28 => map3(color, |c| c.max(0.0).powf(1.0 / 2.8)),
        Tf::Hlg => tf_hlg(color),
        Tf::ExtSrgb => tf_ext_srgb(color),
        Tf::Bt1886 => tf_bt1886(color),
        Tf::St240 => tf_st240(color),
        Tf::Log100 => map3(color, |c| {
            if c <= 0.01 {
                0.0
            } else {
                1.0 + c.ln() / ln10 / 2.0
            }
        }),
        Tf::Log316 => map3(color, |c| {
            if c <= 10f64.sqrt() / 1000.0 {
                0.0
            } else {
                1.0 + c.ln() / ln10 / 2.5
            }
        }),
        Tf::Xvycc => tf_xvycc(color),
        Tf::St428 => map3(color, |c| (c.max(0.0) / ST428_SCALE).powf(1.0 / ST428_POW)),
        // The linear transfer function has no case of its own here and takes the sRGB default.
        Tf::Srgb | Tf::Linear => tf_srgb(color),
    }
}

/// `fromLinear`.
pub fn from_linear(color: Vec4, tf: TransferFunction) -> Vec4 {
    if tf == TransferFunction::ExtLinear || tf == TransferFunction::Linear {
        return color;
    }
    let a = color[3];
    let straight = map3(rgb(color), |c| c / a.max(0.001));
    with_rgb(color, map3(from_linear_rgb(straight, tf), |c| c * a))
}

/// `fromLinearNit`: normalises premultiplied cd/m² from `range` and encodes with `tf`.
pub fn from_linear_nit(color: Vec4, tf: TransferFunction, range: [f64; 2]) -> Vec4 {
    if tf == TransferFunction::Linear {
        return color;
    }
    let a = color[3];
    let normalised = map3(rgb(color), |c| (c - range[0] * a) / (range[1] - range[0]));
    let straight = map3(normalised, |c| c / a.max(0.001));
    with_rgb(color, map3(from_linear_rgb(straight, tf), |c| c * a))
}

// --- HyperWM: BT.2390, the HLG OOTF and the unmodified copy (cm_helpers.glsl) ---------------------

/// `pqFromNits`: the PQ encoding of an absolute luminance (cd/m²).
pub fn pq_from_nits(nits: f64) -> f64 {
    tf_pq([nits / HDR_MAX_LUMINANCE; 3])[0]
}

/// The luminance (cd/m²) of a PQ value (the inverse of [`pq_from_nits`]; no
/// GLSL counterpart).
pub fn nits_from_pq(e: f64) -> f64 {
    tf_inv_pq([e; 3])[0] * HDR_MAX_LUMINANCE
}

/// `eetfBT2390`: the EETF of ITU-R BT.2390 (section 5.4) on the PQ value `e`,
/// from a source peak to a target peak (both PQ), with black at 0: unchanged
/// below the knee `KS = 1.5 * dst / src - 0.5`, a Hermite spline from the
/// knee to the target peak above it, the target peak above the source peak.
/// The spline's start slope is at most three times its secant, so the curve
/// stays monotonic where BT.2390's knee would be negative.
pub fn eetf_bt2390(e: f64, src_peak_pq: f64, dst_peak_pq: f64) -> f64 {
    if src_peak_pq <= dst_peak_pq || src_peak_pq <= 0.0 {
        return e;
    }
    let e1 = (e / src_peak_pq).clamp(0.0, 1.0);
    let max_lum = dst_peak_pq / src_peak_pq;
    let ks = (1.5 * max_lum - 0.5).max(0.0);
    if e1 <= ks {
        return e1 * src_peak_pq;
    }
    let t = (e1 - ks) / (1.0 - ks);
    let t2 = t * t;
    let t3 = t2 * t;
    let slope = (1.0 - ks).min(3.0 * (max_lum - ks));
    let e2 = (2.0 * t3 - 3.0 * t2 + 1.0) * ks
        + (t3 - 2.0 * t2 + t) * slope
        + (-2.0 * t3 + 3.0 * t2) * max_lum;
    e2 * src_peak_pq
}

/// `hlgOOTF`: the HLG OOTF of ITU-R BT.2100 (Lb = 0) for a display of `peak`
/// cd/m²: scene light to display light (both 0..1), `Ys^(gamma - 1) * E` with
/// gamma `1.2 + 0.42 * log10(peak / 1000)` and Ys from the BT.2020 weights.
pub fn hlg_ootf(scene_linear: Vec3, peak: f64) -> Vec3 {
    let gamma = 1.2 + 0.42 * (peak.max(1.0) / HLG_MAX_LUMINANCE).log10();
    let ys = dot(map3(scene_linear, |c| c.max(0.0)), [0.2627, 0.6780, 0.0593]);
    if ys <= 0.0 {
        return [0.0; 3];
    }
    let k = ys.powf(gamma - 1.0);
    map3(scene_linear, |c| c * k)
}

/// `hlgReferenceWhite`: the display light (cd/m²) of HLG's reference white,
/// the signal 0.75 (ITU-R BT.2408), after the OOTF for the display peak
/// `range[1]`, over the source range (about 203 cd/m² at 1000 cd/m²).
pub fn hlg_reference_white(range: [f64; 2]) -> f64 {
    let scene = tf_inv_hlg([0.75; 3]);
    let display = hlg_ootf(scene, range[1]);
    display[1] * (range[1] - range[0]) + range[0]
}

/// `mirrorColorOf`: the colour of the unmodified SDR copy from the
/// premultiplied cd/m² before the output's tone mapping. SDR sources (Gamma
/// 2.2, sRGB) go back to their own encoding over `src_tf_range` (exact); HDR
/// sources are divided by their reference white (sRGB white): `src_ref`, or
/// for HLG [`hlg_reference_white`] of the OOTF's display peak. A colour whose
/// brightest channel exceeds white is scaled down to it as a whole (hue
/// kept), and the result is encoded as sRGB.
pub fn mirror_color_of(
    color: Vec4,
    src_tf: TransferFunction,
    src_tf_range: [f64; 2],
    src_ref: f64,
) -> Vec4 {
    if src_tf == TransferFunction::Gamma22 || src_tf == TransferFunction::Srgb {
        return from_linear_nit(color, src_tf, src_tf_range);
    }
    let a = color[3];
    let reference = if src_tf == TransferFunction::Hlg {
        hlg_reference_white(src_tf_range)
    } else if src_ref > 0.0 {
        src_ref
    } else {
        HDR_REF_LUMINANCE
    };
    let mut relative = map3(rgb(color), |c| (c / a.max(0.001)).max(0.0) / reference);
    let m = relative[0].max(relative[1]).max(relative[2]);
    if m > 1.0 {
        relative = map3(relative, |c| c / m);
    }
    let encoded = from_linear_rgb(relative, TransferFunction::Srgb);
    [encoded[0] * a, encoded[1] * a, encoded[2] * a, a]
}

// --- tonemap.glsl -------------------------------------------------------------------------------

/// The tone-mapping inputs of `doColorManagement` (USE_TONEMAP).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonemapParams {
    pub max_luminance: f64,
    pub dst_max_luminance: f64,
    pub dst_ref_luminance: f64,
    pub src_ref_luminance: f64,
    /// 0 off, 1 Reinhard, 2 clamp, 3 limited, 4 BT.2390 (`CM_TONEMAP_*`).
    pub tonemap_mode: i32,
    /// USE_ALT_TONEMAP: the knee curve.
    pub alt_tonemap: bool,
}

/// `tonemapTargetIsExtended`: whether a target encoded with `dst_tf` keeps
/// values outside [0, 1], so that the tone mapping clamps nothing there.
pub fn tonemap_target_is_extended(dst_tf: TransferFunction) -> bool {
    matches!(
        dst_tf,
        TransferFunction::ExtLinear
            | TransferFunction::Linear
            | TransferFunction::ExtSrgb
            | TransferFunction::Xvycc
    )
}

/// `tonemap`: maps premultiplied cd/m² in the target primaries (`dst_xyz`
/// is their primaries-to-XYZ matrix, `dst_tf` the target's transfer
/// function) to the target's luminance range, through the intensity of
/// ICtCp (PQ) on the straight colour. BT.2390 first scales the colour by
/// `dst_ref_luminance / src_ref_luminance`. An extended target is never
/// clamped; any other is clamped in its primaries with the hue kept.
pub fn tonemap(color: Vec4, dst_xyz: &Mat3, p: &TonemapParams, dst_tf: TransferFunction) -> Vec4 {
    let alpha = color[3];
    let mut straight = map3(rgb(color), |c| c / alpha.max(0.001));
    let extended = tonemap_target_is_extended(dst_tf);
    if !p.alt_tonemap && p.tonemap_mode == CM_TONEMAP_BT2390 && p.src_ref_luminance > 0.0 {
        let k = p.dst_ref_luminance / p.src_ref_luminance;
        straight = map3(straight, |c| c * k);
    }
    let premultiply = |v: Vec3| [v[0] * alpha, v[1] * alpha, v[2] * alpha, alpha];

    if p.max_luminance < p.dst_max_luminance * 1.01 || p.tonemap_mode == CM_TONEMAP_CLAMP {
        if p.tonemap_mode == CM_TONEMAP_CLAMP || !extended {
            straight = map3(straight, |c| c.min(p.dst_max_luminance));
        }
        if !extended {
            straight = map3(straight, |c| c.max(0.0));
        }
        return premultiply(straight);
    }

    let to_lms = mat3_mul(&BT2020_TO_LMS, dst_xyz);
    let from_lms = mat3_mul(&mat3_inverse(dst_xyz), &LMS_TO_BT2020);

    let lms_in = map3(mat3_mul_vec(&to_lms, straight), |c| c / HDR_MAX_LUMINANCE);
    let lms = rgb(from_linear(
        [lms_in[0], lms_in[1], lms_in[2], 1.0],
        TransferFunction::St2084Pq,
    ));
    let mut ictcp = mat3_mul_vec(&ICTCP_PQ, lms);

    let luminance_of = |i: f64| {
        let e = i.clamp(0.0, 1.0).powf(PQ_INV_M2);
        ((e - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * e)).powf(PQ_INV_M1) * HDR_MAX_LUMINANCE
    };
    let encode = |new_luminance: f64| {
        let e = (new_luminance / HDR_MAX_LUMINANCE)
            .clamp(0.0, 1.0)
            .powf(PQ_M1);
        ((PQ_C1 + PQ_C2 * e) / (1.0 + PQ_C3 * e)).powf(PQ_M2)
    };

    if p.alt_tonemap {
        // suggested by LionHeartP
        let luminance = luminance_of(ictcp[0]);
        let mut new_luminance = luminance;
        let knee_ratio = (p.dst_max_luminance / p.max_luminance).clamp(0.5, 0.85);
        let knee = p.dst_max_luminance * knee_ratio;
        if luminance > knee {
            let knee_alpha = (p.max_luminance - p.dst_max_luminance)
                / ((p.max_luminance - knee) * (p.dst_max_luminance - knee));
            new_luminance = knee + (luminance - knee) / (1.0 + knee_alpha * (luminance - knee));
        }
        ictcp[0] = encode(new_luminance);
    } else if p.tonemap_mode == CM_TONEMAP_BT2390 {
        let i1 = ictcp[0].clamp(0.0, 1.0);
        let i2 = eetf_bt2390(
            i1,
            pq_from_nits(p.max_luminance),
            pq_from_nits(p.dst_max_luminance),
        );
        if i1 > 0.0 && i2 > 0.0 {
            let k = (i1 / i2).min(i2 / i1);
            ictcp[1] *= k;
            ictcp[2] *= k;
        }
        ictcp[0] = i2;
    } else {
        let luminance = luminance_of(ictcp[0]);
        let luminance_ratio = (luminance / p.dst_ref_luminance).max(0.0);
        let src_scale = p.max_luminance / p.dst_ref_luminance;
        let dst_scale = p.dst_max_luminance / p.dst_ref_luminance;
        let v = (dst_scale * (1.0 + src_scale) - src_scale) / src_scale.powf(2.0);
        let new_luminance = (luminance_ratio * (1.0 + luminance_ratio * v)
            / (1.0 + luminance_ratio))
            * p.dst_ref_luminance;
        ictcp[0] = encode(new_luminance);
    }

    let back = mat3_mul_vec(&ICTCP_PQ_INV, ictcp);
    let linear = rgb(to_linear(
        [back[0], back[1], back[2], 1.0],
        TransferFunction::St2084Pq,
    ));
    let mut out = map3(mat3_mul_vec(&from_lms, linear), |c| c * HDR_MAX_LUMINANCE);
    if !extended {
        out = map3(out, |c| c.max(0.0));
        let brightest = out[0].max(out[1]).max(out[2]);
        if brightest > p.dst_max_luminance {
            out = map3(out, |c| c * p.dst_max_luminance / brightest);
        }
    }
    premultiply(out)
}

// --- doColorManagement --------------------------------------------------------------------------

/// The inputs of `doColorManagement` beyond the pixel; the `Option`s are
/// the compile-time switches USE_ICC, USE_TONEMAP and USE_SDR_MOD, `mirror`
/// is USE_MIRROR.
#[derive(Clone, Copy, Debug)]
pub struct CmParams<'a> {
    pub additional_alpha: f64,
    pub src_tf: TransferFunction,
    pub dst_tf: TransferFunction,
    pub convert_matrix: Mat3,
    pub src_tf_range: [f64; 2],
    pub dst_tf_range: [f64; 2],
    pub linear_noise: f64,
    /// USE_ICC: the target's 3D LUT replaces the matrix path.
    pub icc: Option<IccLut<'a>>,
    /// The target primaries-to-XYZ matrix (USE_TONEMAP or USE_SDR_MOD).
    pub dst_xyz: Mat3,
    pub tonemap: Option<TonemapParams>,
    /// USE_SDR_MOD: (`sdrSaturation`, `sdrBrightnessMultiplier`).
    pub sdr_mod: Option<(f64, f64)>,
    pub mirror: bool,
}

/// `doColorManagement`: the colour of `pix_color` (premultiplied, encoded
/// with `src_tf`) encoded for the target, and with USE_MIRROR the sRGB
/// colour for a mirrored SDR output.
pub fn do_color_management(pix_color: Vec4, p: &CmParams<'_>) -> (Vec4, Option<Vec4>) {
    let source_alpha = pix_color[3];
    let final_alpha = source_alpha * p.additional_alpha;

    let straight = map3(rgb(pix_color), |c| c / source_alpha.max(0.001));
    let mut linear = to_linear_rgb(straight, p.src_tf);
    if p.src_tf == TransferFunction::Hlg {
        linear = hlg_ootf(linear, p.src_tf_range[1]);
    }
    let linear = map3(linear, |c| c + p.linear_noise);
    let mut pix_color = with_rgb(pix_color, linear);

    if let Some(lut) = &p.icc {
        let mapped = apply_icc_3d_lut(rgb(pix_color), lut);
        pix_color = [
            mapped[0] * final_alpha,
            mapped[1] * final_alpha,
            mapped[2] * final_alpha,
            final_alpha,
        ];
        return (pix_color, None);
    }

    pix_color = with_rgb(pix_color, mat3_mul_vec(&p.convert_matrix, rgb(pix_color)));
    if p.src_tf != TransferFunction::Linear {
        pix_color = to_nit(pix_color, p.src_tf_range);
    }
    pix_color[3] = final_alpha;
    pix_color = with_rgb(pix_color, map3(rgb(pix_color), |c| c * final_alpha));
    // The copy is taken before the output's tone mapping.
    let mirror = p.mirror.then(|| {
        let reference = p.tonemap.map_or(HDR_REF_LUMINANCE, |t| t.src_ref_luminance);
        mirror_color_of(pix_color, p.src_tf, p.src_tf_range, reference)
    });
    if let Some(t) = &p.tonemap {
        pix_color = tonemap(pix_color, &p.dst_xyz, t, p.dst_tf);
    }
    pix_color = from_linear_nit(pix_color, p.dst_tf, p.dst_tf_range);
    if let Some((saturation, brightness)) = p.sdr_mod {
        pix_color = saturate(pix_color, &p.dst_xyz, saturation);
        pix_color = with_rgb(pix_color, map3(rgb(pix_color), |c| c * brightness));
    }
    (pix_color, mirror)
}

// --- gain.glsl ----------------------------------------------------------------------------------

/// `gain`: Schlick's gain (an S curve around 0.5 with exponent `k`).
pub fn gain(src: Vec3, k: f64) -> Vec3 {
    map3(src, |s| {
        let x = s.clamp(0.0, 1.0);
        let t = if x < 0.5 { 0.0 } else { 1.0 };
        let y = x + ((1.0 - x) - x) * t;
        let a = 0.5 * (2.0 * y).powf(k);
        a + ((1.0 - a) - a) * t
    })
}

// --- the uniforms (passCMUniforms, SCMSettings) -------------------------------------------------

/// `STFRange`: the luminance range (cd/m²) a transfer function's 0..1 maps to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TfRange {
    pub min: f32,
    pub max: f32,
}

impl Default for TfRange {
    fn default() -> Self {
        TfRange {
            min: 0.0,
            max: 80.0,
        }
    }
}

/// What the renderer computes per source and target image description and
/// [`CmUniforms::from_settings`] uploads. It is defined here because the
/// uniform block is; the renderer (fleet "Picture and tools") fills it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CmSettings {
    pub source_tf: TransferFunction,
    pub target_tf: TransferFunction,
    pub src_tf_range: TfRange,
    pub dst_tf_range: TfRange,
    pub src_ref_luminance: f32,
    pub dst_ref_luminance: f32,
    pub convert_matrix: Mat3,

    pub needs_tonemap: bool,
    /// 0 off, 1 Reinhard, 2 clamp, 3 limited, 4 BT.2390 (`constants::CM_TONEMAP_*`)
    pub tonemap_mode: i32,
    pub max_luminance: f32,
    pub dst_max_luminance: f32,
    pub dst_primaries_2_xyz: Mat3,
    pub needs_sdr_mod: bool,
    pub sdr_saturation: f32,
    pub sdr_brightness_multiplier: f32,
}

impl Default for CmSettings {
    fn default() -> Self {
        CmSettings {
            source_tf: TransferFunction::Gamma22,
            target_tf: TransferFunction::Gamma22,
            src_tf_range: TfRange::default(),
            dst_tf_range: TfRange::default(),
            src_ref_luminance: 80.0,
            dst_ref_luminance: 80.0,
            convert_matrix: [[0.0; 3]; 3],
            needs_tonemap: false,
            tonemap_mode: 1,
            max_luminance: 80.0,
            dst_max_luminance: 80.0,
            dst_primaries_2_xyz: [[0.0; 3]; 3],
            needs_sdr_mod: false,
            sdr_saturation: 1.0,
            sdr_brightness_multiplier: 1.0,
        }
    }
}

/// The colour-management uniform block (std140), filled from the renderer's
/// `SCMSettings` (`passCMUniforms`). `CM.glsl` declares the same block:
///
/// ```glsl
/// layout(std140, set = CM_SET, binding = CM_BINDING) uniform CmUniforms {
///     vec2  srcTFRange;              // offset 0
///     vec2  dstTFRange;              // 8
///     float srcRefLuminance;         // 16
///     float dstRefLuminance;         // 20
///     float maxLuminance;            // 24
///     float dstMaxLuminance;         // 28
///     int   tonemapMode;             // 32
///     float sdrSaturation;           // 36
///     float sdrBrightnessMultiplier; // 40
///     int   sourceTF;                // 44
///     int   targetTF;                // 48
///     float iccLutSize;              // 52
///     mat3  convertMatrix;           // 64 (three vec4 columns)
///     mat3  targetPrimariesXYZ;      // 112
/// };                                 // 160 bytes
/// ```
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CmUniforms {
    pub src_tf_range: [f32; 2],
    pub dst_tf_range: [f32; 2],
    pub src_ref_luminance: f32,
    pub dst_ref_luminance: f32,
    pub max_luminance: f32,
    pub dst_max_luminance: f32,
    pub tonemap_mode: i32,
    pub sdr_saturation: f32,
    pub sdr_brightness_multiplier: f32,
    /// `sourceTF` (the shaders that take it as a uniform; others compile `SOURCE_TF` in).
    pub source_tf: i32,
    /// `targetTF`.
    pub target_tf: i32,
    /// `iccLutSize` (USE_ICC).
    pub icc_lut_size: f32,
    pub _pad: [f32; 2],
    /// `convertMatrix`: source to target primaries, std140 columns.
    pub convert_matrix: [[f32; 4]; 3],
    /// `targetPrimariesXYZ`: target primaries to XYZ, std140 columns.
    pub target_primaries_xyz: [[f32; 4]; 3],
}

impl CmUniforms {
    /// The size of the block in bytes.
    pub const SIZE: usize = std::mem::size_of::<CmUniforms>();

    /// The uniforms without an ICC profile on the target: the values of
    /// `settings`, matrices transposed into GLSL's column-major layout.
    // The matrix is re-packed per call (there is no cache keyed by image description id).
    pub fn from_settings(settings: &CmSettings) -> CmUniforms {
        CmUniforms {
            src_tf_range: [settings.src_tf_range.min, settings.src_tf_range.max],
            dst_tf_range: [settings.dst_tf_range.min, settings.dst_tf_range.max],
            src_ref_luminance: settings.src_ref_luminance,
            dst_ref_luminance: settings.dst_ref_luminance,
            max_luminance: settings.max_luminance,
            dst_max_luminance: settings.dst_max_luminance,
            tonemap_mode: settings.tonemap_mode,
            sdr_saturation: settings.sdr_saturation,
            sdr_brightness_multiplier: settings.sdr_brightness_multiplier,
            source_tf: settings.source_tf.as_raw(),
            target_tf: settings.target_tf.as_raw(),
            icc_lut_size: 0.0,
            _pad: [0.0; 2],
            convert_matrix: mat3_std140(&settings.convert_matrix),
            target_primaries_xyz: mat3_std140(&settings.dst_primaries_2_xyz),
        }
    }

    /// `passCMUniforms` with an ICC profile on the target: the scalar values
    /// and `iccLutSize`; the LUT itself is bound as the 3D texture of
    /// `CM.glsl` (`CM_ICC_LUT_BINDING`) and the matrices are not uploaded.
    pub fn from_settings_icc(settings: &CmSettings, icc_lut_size: f32) -> CmUniforms {
        CmUniforms {
            icc_lut_size,
            convert_matrix: [[0.0; 4]; 3],
            target_primaries_xyz: [[0.0; 4]; 3],
            ..CmUniforms::from_settings(settings)
        }
    }

    /// The bytes to copy into the uniform buffer.
    pub fn as_bytes(&self) -> [u8; CmUniforms::SIZE] {
        let mut out = [0u8; CmUniforms::SIZE];
        let mut put =
            |offset: usize, bytes: [u8; 4]| out[offset..offset + 4].copy_from_slice(&bytes);
        put(0, self.src_tf_range[0].to_ne_bytes());
        put(4, self.src_tf_range[1].to_ne_bytes());
        put(8, self.dst_tf_range[0].to_ne_bytes());
        put(12, self.dst_tf_range[1].to_ne_bytes());
        put(16, self.src_ref_luminance.to_ne_bytes());
        put(20, self.dst_ref_luminance.to_ne_bytes());
        put(24, self.max_luminance.to_ne_bytes());
        put(28, self.dst_max_luminance.to_ne_bytes());
        put(32, self.tonemap_mode.to_ne_bytes());
        put(36, self.sdr_saturation.to_ne_bytes());
        put(40, self.sdr_brightness_multiplier.to_ne_bytes());
        put(44, self.source_tf.to_ne_bytes());
        put(48, self.target_tf.to_ne_bytes());
        put(52, self.icc_lut_size.to_ne_bytes());
        put(56, self._pad[0].to_ne_bytes());
        put(60, self._pad[1].to_ne_bytes());
        for (m, base) in [
            (&self.convert_matrix, 64),
            (&self.target_primaries_xyz, 112),
        ] {
            for (j, column) in m.iter().enumerate() {
                for (i, v) in column.iter().enumerate() {
                    put(base + j * 16 + i * 4, v.to_ne_bytes());
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[track_caller]
    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!(close(a, b, tol), "{a} != {b} (tolerance {tol})");
    }

    #[track_caller]
    fn assert_mat_close(a: &Mat3, b: &Mat3, tol: f64) {
        for (i, (row_a, row_b)) in a.iter().zip(b).enumerate() {
            for (j, (&x, &y)) in row_a.iter().zip(row_b).enumerate() {
                assert!(
                    close(x, y, tol),
                    "[{i}][{j}]: {x} != {y} (tolerance {tol})\n{a:?}\n{b:?}"
                );
            }
        }
    }

    fn s(v: f64) -> Vec3 {
        [v, v, v]
    }

    /// The std140 offsets of the block in CM.glsl.
    #[test]
    fn uniform_block_layout_is_std140() {
        assert_eq!(CmUniforms::SIZE, 160);
        assert_eq!(offset_of!(CmUniforms, src_tf_range), 0);
        assert_eq!(offset_of!(CmUniforms, dst_tf_range), 8);
        assert_eq!(offset_of!(CmUniforms, src_ref_luminance), 16);
        assert_eq!(offset_of!(CmUniforms, dst_ref_luminance), 20);
        assert_eq!(offset_of!(CmUniforms, max_luminance), 24);
        assert_eq!(offset_of!(CmUniforms, dst_max_luminance), 28);
        assert_eq!(offset_of!(CmUniforms, tonemap_mode), 32);
        assert_eq!(offset_of!(CmUniforms, sdr_saturation), 36);
        assert_eq!(offset_of!(CmUniforms, sdr_brightness_multiplier), 40);
        assert_eq!(offset_of!(CmUniforms, source_tf), 44);
        assert_eq!(offset_of!(CmUniforms, target_tf), 48);
        assert_eq!(offset_of!(CmUniforms, icc_lut_size), 52);
        // std140: a mat3 is three vec4-aligned columns (rule 5), aligned to 16.
        assert_eq!(offset_of!(CmUniforms, convert_matrix), 64);
        assert_eq!(offset_of!(CmUniforms, target_primaries_xyz), 112);
    }

    /// passCMUniforms uploads `{m[0][0], m[1][0], m[2][0], ...}` with
    /// transpose = false: GLSL column j is column j of the row-major matrix.
    #[test]
    fn from_settings_transposes_like_pass_cm_uniforms() {
        let settings = CmSettings {
            source_tf: TransferFunction::Srgb,
            target_tf: TransferFunction::St2084Pq,
            src_tf_range: TfRange {
                min: 0.2,
                max: 80.0,
            },
            dst_tf_range: TfRange {
                min: 0.005,
                max: 10000.0,
            },
            src_ref_luminance: 80.0,
            dst_ref_luminance: 203.0,
            convert_matrix: [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]],
            needs_tonemap: true,
            tonemap_mode: 3,
            max_luminance: 1000.0,
            dst_max_luminance: 600.0,
            dst_primaries_2_xyz: [[10.0, 20.0, 30.0], [40.0, 50.0, 60.0], [70.0, 80.0, 90.0]],
            needs_sdr_mod: true,
            sdr_saturation: 1.5,
            sdr_brightness_multiplier: 1.25,
        };
        let u = CmUniforms::from_settings(&settings);
        assert_eq!(u.src_tf_range, [0.2, 80.0]);
        assert_eq!(u.dst_tf_range, [0.005, 10000.0]);
        assert_eq!(u.src_ref_luminance, 80.0);
        assert_eq!(u.dst_ref_luminance, 203.0);
        assert_eq!(u.max_luminance, 1000.0);
        assert_eq!(u.dst_max_luminance, 600.0);
        assert_eq!(u.tonemap_mode, 3);
        assert_eq!(u.sdr_saturation, 1.5);
        assert_eq!(u.sdr_brightness_multiplier, 1.25);
        assert_eq!(u.source_tf, 9);
        assert_eq!(u.target_tf, 11);
        assert_eq!(
            u.convert_matrix,
            [
                [1.0, 4.0, 7.0, 0.0],
                [2.0, 5.0, 8.0, 0.0],
                [3.0, 6.0, 9.0, 0.0]
            ]
        );
        assert_eq!(
            u.target_primaries_xyz,
            [
                [10.0, 40.0, 70.0, 0.0],
                [20.0, 50.0, 80.0, 0.0],
                [30.0, 60.0, 90.0, 0.0]
            ]
        );

        let bytes = u.as_bytes();
        let f = |o: usize| f32::from_ne_bytes(bytes[o..o + 4].try_into().unwrap());
        let i = |o: usize| i32::from_ne_bytes(bytes[o..o + 4].try_into().unwrap());
        assert_eq!(f(4), 80.0);
        assert_eq!(i(32), 3);
        assert_eq!(i(48), 11);
        assert_eq!(f(64), 1.0);
        assert_eq!(f(68), 4.0);
        assert_eq!(f(80), 2.0);
        assert_eq!(f(76), 0.0);
        assert_eq!(f(112 + 32 + 8), 90.0);

        let icc = CmUniforms::from_settings_icc(&settings, 33.0);
        assert_eq!(icc.icc_lut_size, 33.0);
        assert_eq!(icc.convert_matrix, [[0.0; 4]; 3]);
        assert_eq!(icc.max_luminance, 1000.0);
    }

    /// The default values of the settings.
    #[test]
    fn settings_defaults() {
        let d = CmSettings::default();
        assert_eq!(d.source_tf, TransferFunction::Gamma22);
        assert_eq!(d.target_tf, TransferFunction::Gamma22);
        assert_eq!(
            d.src_tf_range,
            TfRange {
                min: 0.0,
                max: 80.0
            }
        );
        assert_eq!(d.src_ref_luminance, 80.0);
        assert_eq!(d.tonemap_mode, 1);
        assert_eq!(d.max_luminance, 80.0);
        assert_eq!(d.sdr_saturation, 1.0);
        assert!(!d.needs_tonemap && !d.needs_sdr_mod);
    }

    /// The enum values of constants.h / eTransferFunction.
    #[test]
    fn transfer_function_values() {
        for (i, tf) in TransferFunction::ALL.iter().enumerate() {
            assert_eq!(tf.as_raw(), i as i32);
            assert_eq!(TransferFunction::from_raw(i as i32), *tf);
        }
        assert_eq!(TransferFunction::St2084Pq.as_raw(), 11);
        assert_eq!(TransferFunction::from_raw(14), TransferFunction::Srgb);
        assert_eq!(TransferFunction::from_raw(-1), TransferFunction::Srgb);
        assert_eq!(TransferFunction::Hlg.name(), "TF:HLG");
    }

    /// IEC 61966-2-1: the encoded value 0.04045 is linear 0.0031308; mid
    /// grey 0.5 is 0.214041; 1 is 1.
    #[test]
    fn srgb_against_iec_61966_2_1() {
        assert_close(tf_inv_srgb(s(0.04045))[0], 0.0031308, 1e-6);
        assert_close(tf_inv_srgb(s(0.5))[0], 0.214041, 1e-6);
        assert_close(tf_inv_srgb(s(1.0))[0], 1.0, 1e-12);
        assert_close(tf_srgb(s(0.0031308))[0], 0.04045, 1e-6);
        assert_close(tf_srgb(s(0.214041))[0], 0.5, 1e-6);
        assert_close(tf_srgb(s(0.001))[0], 0.01292, 1e-12);
        // Extended sRGB is mirrored around 0 and keeps 0.
        assert_close(tf_inv_ext_srgb(s(-0.5))[0], -0.214041, 1e-6);
        assert_eq!(tf_inv_ext_srgb(s(0.0))[0], 0.0);
        assert_close(tf_ext_srgb(s(-0.214041))[0], -0.5, 1e-6);
        assert_close(
            to_linear_rgb(s(0.5), TransferFunction::Srgb)[0],
            0.214041,
            1e-6,
        );
    }

    /// SMPTE ST 2084 / ITU-R BT.2100 PQ: 100 cd/m² is 0.508078, 203 cd/m²
    /// (BT.2408 reference white) 0.580690, 1000 cd/m² 0.751827, 10000 cd/m² 1.
    #[test]
    fn pq_against_st_2084() {
        for (nits, code) in [
            (100.0, 0.508078),
            (203.0, 0.580690),
            (1000.0, 0.751827),
            (10000.0, 1.0),
        ] {
            assert_close(tf_pq(s(nits / HDR_MAX_LUMINANCE))[0], code, 2e-6);
            assert_close(tf_inv_pq(s(code))[0] * HDR_MAX_LUMINANCE, nits, nits * 2e-5);
        }
        assert_eq!(tf_inv_pq(s(0.0))[0], 0.0);
        // Clamped to [0, 1] on both sides.
        assert_close(tf_pq(s(2.0))[0], 1.0, 1e-12);
        assert_close(tf_inv_pq(s(1.5))[0], 1.0, 1e-12);
    }

    /// ITU-R BT.2100 HLG OETF: E = 1/12 gives 0.5, E = 1 gives 1.0 (to the
    /// precision of the published a, b, c), E = 0 gives 0.
    #[test]
    fn hlg_against_bt_2100() {
        assert_close(tf_hlg(s(1.0 / 12.0))[0], 0.5, 1e-12);
        assert_close(tf_hlg(s(1.0))[0], 1.0, 1e-6);
        assert_eq!(tf_hlg(s(0.0))[0], 0.0);
        assert_close(
            tf_hlg(s(0.25))[0],
            HLG_A * (3.0 - HLG_B).ln() + HLG_C,
            1e-12,
        );
        assert_close(tf_inv_hlg(s(0.5))[0], 1.0 / 12.0, 1e-12);
        assert_close(tf_inv_hlg(s(1.0))[0], 1.0, 1e-6);
    }

    /// ITU-R BT.709 / BT.1886 camera curve: 4.5 L below 0.018, 1.099 L^0.45 - 0.099 above.
    #[test]
    fn bt1886_against_bt_709() {
        assert_close(tf_bt1886(s(0.01))[0], 0.045, 1e-12);
        assert_close(tf_bt1886(s(1.0))[0], 1.0, 1e-12);
        assert_close(
            tf_bt1886(s(0.5))[0],
            1.099 * 0.5f64.powf(0.45) - 0.099,
            2e-4,
        );
        assert_close(tf_inv_bt1886(s(0.045))[0], 0.01, 1e-12);
        assert_close(tf_inv_bt1886(tf_bt1886(s(0.3)))[0], 0.3, 1e-12);
        assert_close(tf_xvycc(s(-0.01))[0], -0.045, 1e-12);
        assert_close(tf_inv_xvycc(s(-0.045))[0], -0.01, 1e-12);
    }

    /// SMPTE 240M: 4 L below 0.0228, 1.1115 L^0.45 - 0.1115 above.
    #[test]
    fn st240_against_smpte_240m() {
        assert_close(tf_st240(s(0.01))[0], 0.04, 1e-12);
        assert_close(
            tf_st240(s(0.5))[0],
            1.1115 * 0.5f64.powf(0.45) - 0.1115,
            1e-12,
        );
        assert_close(tf_inv_st240(tf_st240(s(0.7)))[0], 0.7, 1e-12);
    }

    /// SMPTE ST 428-1: E' = (48 E / 52.37)^(1/2.6); E = 52.37/48 encodes as 1.
    #[test]
    fn st428_against_smpte_428() {
        assert_close(
            from_linear_rgb(s(52.37 / 48.0), TransferFunction::St428)[0],
            1.0,
            1e-12,
        );
        assert_close(
            to_linear_rgb(s(1.0), TransferFunction::St428)[0],
            52.37 / 48.0,
            1e-12,
        );
        assert_close(
            to_linear_rgb(s(0.5), TransferFunction::St428)[0],
            0.5f64.powf(2.6) * 52.37 / 48.0,
            1e-12,
        );
    }

    /// H.273 logarithmic curves: LOG_100 covers 100:1 (E' = 1 + log10(L)/2),
    /// LOG_316 covers 316.22:1 (E' = 1 + log10(L)/2.5); below the range 0.
    #[test]
    fn log_curves_against_h273() {
        assert_close(
            from_linear_rgb(s(0.1), TransferFunction::Log100)[0],
            0.5,
            1e-12,
        );
        assert_eq!(from_linear_rgb(s(0.01), TransferFunction::Log100)[0], 0.0);
        assert_close(
            to_linear_rgb(s(0.5), TransferFunction::Log100)[0],
            0.1,
            1e-12,
        );
        assert_eq!(to_linear_rgb(s(0.0), TransferFunction::Log100)[0], 0.0);
        assert_close(
            from_linear_rgb(s(0.1), TransferFunction::Log316)[0],
            0.6,
            1e-12,
        );
        assert_eq!(
            from_linear_rgb(s(10f64.sqrt() / 1000.0), TransferFunction::Log316)[0],
            0.0
        );
        assert_close(
            to_linear_rgb(s(0.6), TransferFunction::Log316)[0],
            0.1,
            1e-12,
        );
    }

    #[test]
    fn gamma_curves() {
        assert_close(
            to_linear_rgb(s(0.5), TransferFunction::Gamma22)[0],
            0.5f64.powf(2.2),
            1e-15,
        );
        assert_close(
            to_linear_rgb(s(0.5), TransferFunction::Gamma28)[0],
            0.5f64.powf(2.8),
            1e-15,
        );
        assert_eq!(to_linear_rgb(s(-0.5), TransferFunction::Gamma22)[0], 0.0);
        assert_close(
            from_linear_rgb(s(0.25), TransferFunction::Gamma22)[0],
            0.25f64.powf(1.0 / 2.2),
            1e-15,
        );
    }

    /// Every transfer function decodes what it encodes inside its range.
    #[test]
    fn round_trips() {
        use TransferFunction as Tf;
        for tf in Tf::ALL {
            for v in [0.05, 0.2, 0.5, 0.8, 1.0] {
                let enc = from_linear_rgb(to_linear_rgb(s(v), tf), tf)[0];
                // LINEAR has no case of its own (sRGB default).
                if tf == Tf::Linear {
                    assert_close(enc, tf_srgb(s(v))[0], 1e-12);
                } else {
                    assert_close(enc, v, 1e-9);
                }
            }
        }
    }

    /// toLinear/fromLinear work on straight colour: premultiplied input
    /// keeps its alpha; EXT_LINEAR (and LINEAR in fromLinear) pass through.
    #[test]
    fn premultiplied_helpers() {
        let c = [0.25, 0.1, 0.5, 0.5];
        let lin = to_linear(c, TransferFunction::Gamma22);
        assert_close(lin[0], 0.5f64.powf(2.2) * 0.5, 1e-15);
        assert_close(lin[1], 0.2f64.powf(2.2) * 0.5, 1e-15);
        assert_eq!(lin[3], 0.5);
        assert_eq!(to_linear(c, TransferFunction::ExtLinear), c);
        assert_eq!(from_linear(c, TransferFunction::Linear), c);
        assert_eq!(from_linear(c, TransferFunction::ExtLinear), c);
        let back = from_linear(lin, TransferFunction::Gamma22);
        assert_close(back[0], 0.25, 1e-12);
        assert_eq!(
            to_nit([0.5, 0.0, 1.0, 0.3], [0.2, 80.0]),
            [0.5 * 79.8 + 0.2, 0.2, 80.0, 0.3]
        );
        // fromLinearNit: 100 cd/m² white in [0, 10000] is PQ 0.508078.
        let pq = from_linear_nit(
            [100.0, 100.0, 100.0, 1.0],
            TransferFunction::St2084Pq,
            [0.0, 10000.0],
        );
        assert_close(pq[0], 0.508078, 2e-6);
        let unchanged = [5.0, 6.0, 7.0, 1.0];
        assert_eq!(
            from_linear_nit(unchanged, TransferFunction::Linear, [0.0, 1.0]),
            unchanged
        );
    }

    /// IEC 61966-2-1's sRGB to XYZ matrix (D65).
    #[test]
    fn srgb_to_xyz_against_iec_61966_2_1() {
        let expected = [
            [0.4124, 0.3576, 0.1805],
            [0.2126, 0.7152, 0.0722],
            [0.0193, 0.1192, 0.9505],
        ];
        assert_mat_close(&color_primaries::BT709.to_xyz(), &expected, 1.5e-4);
    }

    /// ITU-R BT.2020 to XYZ; row Y is BT.2020's luma coefficients
    /// (0.2627, 0.6780, 0.0593).
    #[test]
    fn bt2020_to_xyz_against_bt_2020() {
        let m = color_primaries::BT2020.to_xyz();
        let expected = [
            [0.636958, 0.144617, 0.168881],
            [0.262700, 0.677998, 0.059302],
            [0.0, 0.028073, 1.060985],
        ];
        assert_mat_close(&m, &expected, 2e-6);
        assert_close(m[1][0], 0.2627, 5e-5);
        assert_close(m[1][1], 0.6780, 5e-5);
        assert_close(m[1][2], 0.0593, 5e-5);
    }

    /// SMPTE EG 432-1: Display P3 (D65) to XYZ.
    #[test]
    fn display_p3_to_xyz_against_eg_432_1() {
        let expected = [
            [0.4866, 0.2657, 0.1982],
            [0.2290, 0.6917, 0.0793],
            [0.0, 0.0451, 1.0439],
        ];
        assert_mat_close(&color_primaries::DISPLAY_P3.to_xyz(), &expected, 1e-4);
    }

    /// ITU-R BT.2087: the BT.709 to BT.2020 conversion of linear RGB, and its
    /// inverse back.
    #[test]
    fn bt709_to_bt2020_against_bt_2087() {
        let expected = [
            [0.6274, 0.3293, 0.0433],
            [0.0691, 0.9195, 0.0114],
            [0.0164, 0.0880, 0.8956],
        ];
        let m = color_primaries::BT709.convert_matrix(&color_primaries::BT2020);
        assert_mat_close(&m, &expected, 1e-4);
        let back = color_primaries::BT2020.convert_matrix(&color_primaries::BT709);
        assert_mat_close(&mat3_mul(&back, &m), &IDENTITY, 1e-12);
        // Same white point: white stays white.
        let w = mat3_mul_vec(&m, [1.0, 1.0, 1.0]);
        for c in w {
            assert_close(c, 1.0, 1e-12);
        }
        assert_mat_close(
            &color_primaries::BT709.convert_matrix(&color_primaries::BT709),
            &IDENTITY,
            1e-12,
        );
    }

    /// Bradford adaptation D65 -> D50 (Lindbloom's published matrix, computed
    /// from the same Bradford cone matrix; D65 there is (0.95047, 1, 1.08883)).
    #[test]
    fn bradford_d65_to_d50() {
        let expected = [
            [1.0478112, 0.0228866, -0.0501270],
            [0.0295424, 0.9904844, -0.0170491],
            [-0.0092345, 0.0150436, 0.7521316],
        ];
        let m = adapt_white(xy(0.3127, 0.3290), xy(0.3457, 0.3585));
        assert_mat_close(&m, &expected, 6e-4);
        // The source white maps to the destination white.
        let d65 = xy2xyz(xy(0.3127, 0.3290));
        let d50 = xy2xyz(xy(0.3457, 0.3585));
        let mapped = mat3_mul_vec(&m, d65);
        for (got, want) in mapped.iter().zip(d50) {
            assert_close(*got, want, 1e-12);
        }
        assert_eq!(adapt_white(xy(0.3, 0.3), xy(0.3, 0.3)), IDENTITY);
    }

    #[test]
    fn xy2xyz_values() {
        assert_eq!(xy2xyz(xy(0.5, 0.0)), [0.0, 0.0, 0.0]);
        let d65 = xy2xyz(xy(0.3127, 0.3290));
        assert_close(d65[0], 0.3127 / 0.3290, 1e-15);
        assert_eq!(d65[1], 1.0);
        assert_close(d65[2], (1.0 - 0.3127 - 0.3290) / 0.3290, 1e-15);
    }

    #[test]
    fn named_primaries() {
        assert_eq!(NamedPrimaries::Srgb as u8, 1);
        assert_eq!(NamedPrimaries::AdobeRgb as u8, 10);
        assert_eq!(NamedPrimaries::Bt2020.primaries(), color_primaries::BT2020);
        assert_eq!(NamedPrimaries::DciP3.primaries().white, xy(0.314, 0.351));
        assert_eq!(color_primaries::DEFAULT_PRIMARIES, color_primaries::BT709);
    }

    /// The constant matrices of tonemap.glsl: ICtCpPQ is BT.2100's matrix
    /// (2048, 2048, 0; 6610, -13613, 7003; 17933, -17390, -543) / 4096, and
    /// the two "Inv" matrices are inverses.
    #[test]
    fn tonemap_matrices_against_bt_2100() {
        let bt2100 = [
            [2048.0, 2048.0, 0.0],
            [6610.0, -13613.0, 7003.0],
            [17933.0, -17390.0, -543.0],
        ]
        .map(|r: [f64; 3]| r.map(|v| v / 4096.0));
        assert_mat_close(&ICTCP_PQ, &bt2100, 0.0);
        assert_mat_close(&mat3_mul(&ICTCP_PQ_INV, &ICTCP_PQ), &IDENTITY, 1e-12);
        assert_mat_close(&mat3_mul(&LMS_TO_BT2020, &BT2020_TO_LMS), &IDENTITY, 1e-12);
        assert_mat_close(&mat3_inverse(&BT2020_TO_LMS), &LMS_TO_BT2020, 1e-12);
    }

    /// For a neutral grey (D65 white maps to LMS (1, 1, 1), so Ct = Cp = 0)
    /// tonemap only changes the luminance, by the formula of tonemap.glsl:
    /// maxLuminance 1000, dstMaxLuminance 400, dstRefLuminance 200 give
    /// srcScale 5, dstScale 2, v = (2 * 6 - 5) / 25 = 0.28, and grey 200 cd/m²
    /// (ratio 1) becomes 1 * 1.28 / 2 * 200 = 128 cd/m².
    #[test]
    fn tonemap_grey_follows_the_curve() {
        let dst_xyz = color_primaries::BT709.to_xyz();
        let p = TonemapParams {
            max_luminance: 1000.0,
            dst_max_luminance: 400.0,
            dst_ref_luminance: 200.0,
            src_ref_luminance: 80.0,
            tonemap_mode: 1,
            alt_tonemap: false,
        };
        let pq = TransferFunction::St2084Pq;
        let out = tonemap([200.0, 200.0, 200.0, 1.0], &dst_xyz, &p, pq);
        for c in &out[..3] {
            assert_close(*c, 128.0, 0.05);
        }
        assert_eq!(out[3], 1.0);
        // Ratio 3 (600 cd/m²): 3 * (1 + 0.84) / 4 * 200 = 276.
        let out = tonemap([600.0, 600.0, 600.0, 1.0], &dst_xyz, &p, pq);
        assert_close(out[0], 276.0, 0.1);
        // Alternative curve: knee ratio clamp(0.4, 0.5, 0.85) = 0.5, knee 200; grey 100 stays.
        let alt = TonemapParams {
            alt_tonemap: true,
            ..p
        };
        assert_close(
            tonemap([100.0, 100.0, 100.0, 1.0], &dst_xyz, &alt, pq)[1],
            100.0,
            0.02,
        );
        // Grey 600: alpha = 600 / (800 * 200) = 0.00375; 200 + 400 / (1 + 1.5) = 360.
        assert_close(
            tonemap([600.0, 600.0, 600.0, 1.0], &dst_xyz, &alt, pq)[2],
            360.0,
            0.1,
        );
    }

    /// Below the threshold, or in mode 2, tonemap clamps the straight colour
    /// to [0, dstMaxLuminance] on a target that is not extended.
    #[test]
    fn tonemap_clamps() {
        let dst_xyz = color_primaries::BT709.to_xyz();
        let pq = TransferFunction::St2084Pq;
        let p = TonemapParams {
            max_luminance: 400.0,
            dst_max_luminance: 400.0,
            dst_ref_luminance: 200.0,
            src_ref_luminance: 200.0,
            tonemap_mode: 1,
            alt_tonemap: false,
        };
        assert_eq!(
            tonemap([500.0, -1.0, 100.0, 1.0], &dst_xyz, &p, pq),
            [400.0, 0.0, 100.0, 1.0]
        );
        let clamp_mode = TonemapParams {
            max_luminance: 4000.0,
            tonemap_mode: 2,
            ..p
        };
        assert_eq!(
            tonemap([500.0, -1.0, 100.0, 1.0], &dst_xyz, &clamp_mode, pq),
            [400.0, 0.0, 100.0, 1.0]
        );
        // Mapped output never exceeds the target's maximum.
        let mapped = TonemapParams {
            max_luminance: 4000.0,
            ..p
        };
        let out = tonemap([4000.0, 3000.0, 100.0, 1.0], &dst_xyz, &mapped, pq);
        assert!(
            out[..3].iter().all(|c| (0.0..=400.0).contains(c)),
            "{out:?}"
        );
    }

    /// HyperWM: the clamp applies to the straight colour, so a translucent
    /// pixel is limited to dstMaxLuminance * alpha: premultiplied
    /// (500, -1, 100) at alpha 0.7 is straight (714.3, -1.4, 142.9), clamped
    /// (400, 0, 142.9), premultiplied (280, 0, 100). (The upstream clamp gave
    /// (400, 0, 100), a straight 571 cd/m² above the target's peak.)
    #[test]
    fn tonemap_clamps_the_straight_colour() {
        let dst_xyz = color_primaries::BT709.to_xyz();
        let p = TonemapParams {
            max_luminance: 400.0,
            dst_max_luminance: 400.0,
            dst_ref_luminance: 200.0,
            src_ref_luminance: 200.0,
            tonemap_mode: 1,
            alt_tonemap: false,
        };
        let out = tonemap(
            [500.0, -1.0, 100.0, 0.7],
            &dst_xyz,
            &p,
            TransferFunction::St2084Pq,
        );
        assert_close(out[0], 280.0, 1e-9);
        assert_close(out[1], 0.0, 1e-12);
        assert_close(out[2], 100.0, 1e-9);
        assert_eq!(out[3], 0.7);
    }

    /// HyperWM: an extended target (the scRGB-like work buffer) keeps
    /// negative values (colours outside its primaries) in every mode; clamp
    /// mode still limits the channels to the peak.
    #[test]
    fn tonemap_keeps_negative_values_on_an_extended_target() {
        let dst_xyz = color_primaries::BT709.to_xyz();
        let ext = TransferFunction::ExtLinear;
        let p = TonemapParams {
            max_luminance: 400.0,
            dst_max_luminance: 400.0,
            dst_ref_luminance: 203.0,
            src_ref_luminance: 203.0,
            tonemap_mode: CM_TONEMAP_REINHARD,
            alt_tonemap: false,
        };
        assert_eq!(
            tonemap([500.0, -1.0, 100.0, 1.0], &dst_xyz, &p, ext),
            [500.0, -1.0, 100.0, 1.0]
        );
        let clamp_mode = TonemapParams {
            max_luminance: 4000.0,
            tonemap_mode: CM_TONEMAP_CLAMP,
            ..p
        };
        assert_eq!(
            tonemap([500.0, -1.0, 100.0, 1.0], &dst_xyz, &clamp_mode, ext),
            [400.0, -1.0, 100.0, 1.0]
        );
        for (mode, alt) in [
            (CM_TONEMAP_REINHARD, false),
            (CM_TONEMAP_LIMITED, true),
            (CM_TONEMAP_BT2390, false),
        ] {
            let mapped = TonemapParams {
                max_luminance: 4000.0,
                tonemap_mode: mode,
                alt_tonemap: alt,
                ..p
            };
            let green = bt2020_green_in_bt709(300.0);
            let out = tonemap([green[0], green[1], green[2], 1.0], &dst_xyz, &mapped, ext);
            assert!(out[0] < -1.0 && out[2] < -1.0, "mode {mode}: {out:?}");
        }
    }

    /// BT.2020's green primary with luminance `y` cd/m², in BT.709 primaries
    /// (outside BT.709: red and blue are negative).
    fn bt2020_green_in_bt709(y: f64) -> Vec3 {
        let to_709 = color_primaries::BT2020.convert_matrix(&color_primaries::BT709);
        let g = y / color_primaries::BT2020.to_xyz()[1][1];
        mat3_mul_vec(&to_709, [0.0, g, 0.0])
    }

    /// The hue angle atan2(Cp, Ct) of a linear colour (cd/m², primaries `xyz`).
    fn ictcp_hue(c: Vec3, xyz: &Mat3) -> f64 {
        let lms = map3(mat3_mul_vec(&mat3_mul(&BT2020_TO_LMS, xyz), c), |v| {
            v / HDR_MAX_LUMINANCE
        });
        let ictcp = mat3_mul_vec(&ICTCP_PQ, tf_pq(lms));
        ictcp[2].atan2(ictcp[1])
    }

    /// The BT.2390 EETF: unchanged below the knee, monotonic, the source peak
    /// on the target peak, values above the source peak on the target peak,
    /// and the identity when the target is not below the source.
    #[test]
    fn eetf_bt2390_curve() {
        let src = pq_from_nits(4000.0);
        let dst = pq_from_nits(1000.0);
        let ks = 1.5 * dst / src - 0.5;
        assert!(ks > 0.0);
        for k in 0..=100 {
            let e = ks * src * k as f64 / 100.0;
            assert_close(eetf_bt2390(e, src, dst), e, 1e-12);
        }
        assert_close(eetf_bt2390(src, src, dst), dst, 1e-12);
        assert_close(eetf_bt2390(1.0, src, dst), dst, 1e-12);
        // A tiny target (KS < 0 in BT.2390) stays monotonic and ends at the target too.
        for (s, d) in [
            (src, dst),
            (1.0, pq_from_nits(203.0)),
            (1.0, pq_from_nits(1.0)),
        ] {
            let mut last = -1.0;
            for k in 0..=1000 {
                let v = eetf_bt2390(s * k as f64 / 1000.0, s, d);
                assert!(v >= last - 1e-12, "not monotonic at {k}: {v} < {last}");
                assert!(v <= d + 1e-12, "{v} above the target peak {d}");
                last = v;
            }
            assert_close(last, d, 1e-12);
        }
        assert_eq!(eetf_bt2390(0.3, dst, src), 0.3);
    }

    /// Tone mapping with BT.2390 (mode 4): a grey below the knee keeps its
    /// luminance, the content peak lands on the target's peak, and the
    /// reference white of the source lands on the target's.
    #[test]
    fn tonemap_bt2390_grey() {
        let dst_xyz = color_primaries::BT709.to_xyz();
        let pq = TransferFunction::St2084Pq;
        let p = TonemapParams {
            max_luminance: 10000.0,
            dst_max_luminance: 1000.0,
            dst_ref_luminance: 203.0,
            src_ref_luminance: 203.0,
            tonemap_mode: CM_TONEMAP_BT2390,
            alt_tonemap: false,
        };
        // The knee: 1.5 * PQ(1000) / PQ(10000) - 0.5 in PQ, about 317 cd/m².
        let knee = nits_from_pq(1.5 * pq_from_nits(1000.0) - 0.5);
        assert!(knee > 300.0 && knee < 330.0, "{knee}");
        for grey in [0.5, 5.0, 100.0, 203.0, 250.0, 300.0] {
            let out = tonemap([grey, grey, grey, 1.0], &dst_xyz, &p, pq);
            for c in &out[..3] {
                assert_close(*c, grey, grey * 1e-6 + 1e-9);
            }
        }
        // (The 4-digit LMS matrices leave D65 grey a trace of chroma, which
        // BT.2390's chroma scaling changes: the tolerance is 0.05 %.)
        let out = tonemap([10000.0, 10000.0, 10000.0, 1.0], &dst_xyz, &p, pq);
        for c in &out[..3] {
            assert_close(*c, 1000.0, 0.5);
        }
        // An SDR target (reference 80): 203 cd/m² becomes 80, 50 becomes 50 * 80 / 203.
        let sdr = TonemapParams {
            max_luminance: 1000.0 * 80.0 / 203.0,
            dst_max_luminance: 80.0,
            dst_ref_luminance: 80.0,
            ..p
        };
        let out = tonemap(
            [50.0, 50.0, 50.0, 1.0],
            &dst_xyz,
            &sdr,
            TransferFunction::Srgb,
        );
        assert_close(out[0], 50.0 * 80.0 / 203.0, 1e-6);
        let out = tonemap(
            [1000.0, 1000.0, 1000.0, 1.0],
            &dst_xyz,
            &sdr,
            TransferFunction::Srgb,
        );
        assert_close(out[1], 80.0, 0.04);
    }

    /// A saturated BT.2020 colour tone mapped into the extended work buffer
    /// keeps its hue (the angle in ICtCp) in every mode, and its luminance
    /// follows the curve.
    #[test]
    fn tonemap_keeps_the_hue_of_a_saturated_colour() {
        let dst_xyz = color_primaries::BT709.to_xyz();
        let green = bt2020_green_in_bt709(900.0);
        let hue = ictcp_hue(green, &dst_xyz);
        for (mode, alt) in [
            (CM_TONEMAP_REINHARD, false),
            (CM_TONEMAP_LIMITED, true),
            (CM_TONEMAP_BT2390, false),
        ] {
            let p = TonemapParams {
                max_luminance: 4000.0,
                dst_max_luminance: 400.0,
                dst_ref_luminance: 203.0,
                src_ref_luminance: 203.0,
                tonemap_mode: mode,
                alt_tonemap: alt,
            };
            let out = tonemap(
                [green[0], green[1], green[2], 1.0],
                &dst_xyz,
                &p,
                TransferFunction::ExtLinear,
            );
            assert_close(ictcp_hue(rgb(out), &dst_xyz), hue, 1e-9);
            let y_out = dot(rgb(out), dst_xyz[1]);
            assert!(y_out < 900.0 && y_out > 50.0, "mode {mode}: Y {y_out}");
        }
    }

    /// The tone mapping of a premultiplied colour is that of the straight
    /// colour, premultiplied.
    #[test]
    fn tonemap_premultiplied() {
        let dst_xyz = color_primaries::BT2020.to_xyz();
        for (mode, alt) in [
            (CM_TONEMAP_REINHARD, false),
            (CM_TONEMAP_CLAMP, false),
            (CM_TONEMAP_LIMITED, true),
            (CM_TONEMAP_BT2390, false),
        ] {
            let p = TonemapParams {
                max_luminance: 4000.0,
                dst_max_luminance: 600.0,
                dst_ref_luminance: 203.0,
                src_ref_luminance: 203.0,
                tonemap_mode: mode,
                alt_tonemap: alt,
            };
            let straight = [2000.0, 900.0, 40.0];
            let opaque = tonemap(
                [straight[0], straight[1], straight[2], 1.0],
                &dst_xyz,
                &p,
                TransferFunction::St2084Pq,
            );
            for a in [0.25, 0.5, 0.9] {
                let out = tonemap(
                    [straight[0] * a, straight[1] * a, straight[2] * a, a],
                    &dst_xyz,
                    &p,
                    TransferFunction::St2084Pq,
                );
                for c in 0..3 {
                    assert_close(out[c], opaque[c] * a, 1e-6 * opaque[c].abs() + 1e-9);
                }
                assert_eq!(out[3], a);
            }
        }
    }

    /// HLG OOTF (ITU-R BT.2100 table 5): at 1000 cd/m² the system gamma is
    /// 1.2, so the reference white signal 0.75 (scene light 0.2647) shows at
    /// 0.2647^1.2 * 1000 = 203 cd/m² (ITU-R BT.2408); at 400 cd/m² the gamma
    /// is 1.2 + 0.42 * log10(0.4) = 1.0329; grey stays grey.
    #[test]
    fn hlg_ootf_values() {
        let scene = tf_inv_hlg(s(0.75));
        assert_close(scene[0], 0.26496, 1e-4);
        let display = hlg_ootf(scene, 1000.0);
        assert_close(display[0] * 1000.0, 203.0, 0.5);
        assert_close(display[1], display[0], 1e-15);
        let gamma = 1.2 + 0.42 * 0.4f64.log10();
        assert_close(hlg_ootf(s(0.5), 400.0)[0], 0.5f64.powf(gamma), 1e-12);
        // Colour: every channel scales by Ys^(gamma - 1).
        let c = [0.6, 0.3, 0.1];
        let ys: f64 = 0.2627 * 0.6 + 0.6780 * 0.3 + 0.0593 * 0.1;
        let out = hlg_ootf(c, 1000.0);
        for i in 0..3 {
            assert_close(out[i], c[i] * ys.powf(0.2), 1e-12);
        }
        assert_eq!(hlg_ootf([0.0; 3], 1000.0), [0.0; 3]);
        // doColorManagement applies it with the top of the source range as the peak.
        let p = CmParams {
            additional_alpha: 1.0,
            src_tf: TransferFunction::Hlg,
            dst_tf: TransferFunction::ExtLinear,
            convert_matrix: IDENTITY,
            src_tf_range: [0.0, 1000.0],
            dst_tf_range: [0.0, 1.0],
            linear_noise: 0.0,
            icc: None,
            dst_xyz: color_primaries::BT2020.to_xyz(),
            tonemap: None,
            sdr_mod: None,
            mirror: false,
        };
        let (out, _) = do_color_management([0.75, 0.75, 0.75, 1.0], &p);
        assert_close(out[0], 203.0, 0.5);
    }

    /// The unmodified copy: SDR content returns to its own encoding exactly;
    /// HDR content puts its reference white at sRGB white, keeps the level
    /// relative to it below white, and limits highlights to white with the
    /// hue kept.
    #[test]
    fn mirror_color_values() {
        // SDR (Gamma 2.2 and sRGB over the source range): the input comes back.
        for tf in [TransferFunction::Gamma22, TransferFunction::Srgb] {
            for v in [0.0, 0.1, 0.5, 0.9, 1.0] {
                let straight = to_linear_rgb(s(v), tf);
                let nits = to_nit([straight[0], straight[1], straight[2], 1.0], [0.2, 203.0]);
                let m = mirror_color_of(nits, tf, [0.2, 203.0], 203.0);
                assert_close(m[0], v, 1e-12);
            }
        }
        let pq = TransferFunction::St2084Pq;
        let range = [0.005, 10000.0];
        // Reference white (203 cd/m²) is sRGB white.
        let m = mirror_color_of([203.0, 203.0, 203.0, 1.0], pq, range, 203.0);
        for c in &m[..3] {
            assert_close(*c, 1.0, 1e-9);
        }
        // Below it the level relative to reference white is kept (sRGB of 20 / 203).
        let m = mirror_color_of([20.0, 20.0, 20.0, 1.0], pq, range, 203.0);
        assert_close(m[0], tf_srgb(s(20.0 / 203.0))[0], 1e-9);
        // A highlight is white; a saturated one keeps its channel ratios.
        let m = mirror_color_of([1000.0, 1000.0, 1000.0, 1.0], pq, range, 203.0);
        assert_close(m[1], 1.0, 1e-9);
        let m = mirror_color_of([900.0, 300.0, 0.0, 1.0], pq, range, 203.0);
        assert_close(m[0], 1.0, 1e-9);
        let lin = tf_inv_srgb([m[0], m[1], m[2]]);
        assert_close(lin[1] / lin[0], 300.0 / 900.0, 1e-9);
        // Premultiplied: half alpha halves the encoded colour.
        let half = mirror_color_of([450.0, 150.0, 0.0, 0.5], pq, range, 203.0);
        assert_close(half[0], m[0] * 0.5, 1e-9);
        assert_eq!(half[3], 0.5);
        // scRGB and other HDR sources take the same path; the default reference is 203.
        let m = mirror_color_of(
            [101.5, 101.5, 101.5, 1.0],
            TransferFunction::ExtLinear,
            [0.0, 80.0],
            0.0,
        );
        assert_close(m[0], tf_srgb(s(0.5))[0], 1e-9);
        // HLG: the signal 0.75 (reference white) is sRGB white whatever display peak its OOTF used (about
        // 203 cd/m² at 1000, about 138 at 600), and half of it is half of white; the client's reference is
        // not used.
        let hlg = TransferFunction::Hlg;
        assert_close(hlg_reference_white([0.0, 1000.0]), 203.1, 0.1);
        for peak in [1000.0, 600.0, 400.0] {
            let range = [0.005, peak];
            let scene = tf_inv_hlg([0.75; 3]);
            let display = hlg_ootf(scene, peak);
            let nits = to_nit([display[0], display[1], display[2], 1.0], range);
            let m = mirror_color_of(nits, hlg, range, 203.0);
            for c in &m[..3] {
                assert_close(*c, 1.0, 1e-9);
            }
            let reference = hlg_reference_white(range);
            let half = [reference * 0.5, reference * 0.5, reference * 0.5, 1.0];
            let m = mirror_color_of(half, hlg, range, 203.0);
            assert_close(m[0], tf_srgb(s(0.5))[0], 1e-9);
        }
        assert!(hlg_reference_white([0.005, 600.0]) < 150.0);
    }

    /// saturate mixes towards Y = row Y of primaries-to-XYZ . rgb.
    #[test]
    fn saturate_uses_luminance_row() {
        let m = color_primaries::BT709.to_xyz();
        let c = [1.0, 0.0, 0.0, 1.0];
        assert_eq!(saturate(c, &m, 1.0), c);
        let grey = saturate(c, &m, 0.0);
        for v in &grey[..3] {
            assert_close(*v, m[1][0], 1e-15);
        }
        let more = saturate(c, &m, 2.0);
        assert_close(more[0], m[1][0] + (1.0 - m[1][0]) * 2.0, 1e-15);
        assert_close(more[1], -m[1][0], 1e-15);
    }

    /// gain: k = 1 is the identity; 0.5 is a fixed point; the curve is
    /// symmetric around (0.5, 0.5); k = 2 at 0.25 gives 0.5 * 0.5^2 = 0.125.
    #[test]
    fn gain_curve() {
        for v in [0.0, 0.1, 0.3, 0.5, 0.7, 1.0] {
            assert_close(gain(s(v), 1.0)[0], v, 1e-15);
            assert_close(gain(s(v), 3.0)[0], 1.0 - gain(s(1.0 - v), 3.0)[0], 1e-15);
        }
        assert_close(gain(s(0.5), 4.0)[0], 0.5, 1e-15);
        assert_close(gain(s(0.25), 2.0)[0], 0.125, 1e-15);
        assert_close(gain(s(0.75), 2.0)[0], 0.875, 1e-15);
        assert_eq!(gain(s(-1.0), 2.0)[0], 0.0);
        assert_eq!(gain(s(2.0), 2.0)[0], 1.0);
    }

    /// doColorManagement: sRGB white with range [0, 100] to PQ BT.2020 with
    /// range [0, 10000] is PQ(100 cd/m²) = 0.508078 on every channel;
    /// premultiplied alpha and additionalAlpha scale the result.
    #[test]
    fn do_color_management_srgb_to_pq() {
        let p = CmParams {
            additional_alpha: 1.0,
            src_tf: TransferFunction::Srgb,
            dst_tf: TransferFunction::St2084Pq,
            convert_matrix: color_primaries::BT709.convert_matrix(&color_primaries::BT2020),
            src_tf_range: [0.0, 100.0],
            dst_tf_range: [0.0, 10000.0],
            linear_noise: 0.0,
            icc: None,
            dst_xyz: color_primaries::BT2020.to_xyz(),
            tonemap: None,
            sdr_mod: None,
            mirror: true,
        };
        let (out, mirror) = do_color_management([1.0, 1.0, 1.0, 1.0], &p);
        for c in &out[..3] {
            assert_close(*c, 0.508078, 2e-6);
        }
        assert_eq!(out[3], 1.0);
        // The mirror path encodes sRGB over the source range: white again.
        let mirror = mirror.expect("USE_MIRROR");
        for c in &mirror[..3] {
            assert_close(*c, 1.0, 1e-9);
        }

        // Half-transparent white with additionalAlpha 0.5: alpha 0.25, colour premultiplied.
        let half = CmParams {
            additional_alpha: 0.5,
            mirror: false,
            ..p
        };
        let (out, mirror) = do_color_management([0.5, 0.5, 0.5, 0.5], &half);
        assert!(mirror.is_none());
        assert_eq!(out[3], 0.25);
        assert_close(out[0], 0.508078 * 0.25, 1e-6);

        // SDR modification: saturation 0 makes grey, brightness scales.
        let sdr = CmParams {
            sdr_mod: Some((1.0, 0.5)),
            mirror: false,
            ..p
        };
        let (out, _) = do_color_management([1.0, 1.0, 1.0, 1.0], &sdr);
        assert_close(out[1], 0.508078 * 0.5, 1e-6);

        // ICC: the LUT replaces everything after linearisation.
        let lut_data: Vec<[f32; 3]> = (0..8)
            .map(|i| {
                [
                    (i & 1) as f32 * 0.5,
                    ((i >> 1) & 1) as f32 * 0.25,
                    ((i >> 2) & 1) as f32,
                ]
            })
            .collect();
        let icc = CmParams {
            icc: Some(IccLut {
                size: 2,
                data: &lut_data,
            }),
            mirror: false,
            ..p
        };
        let (out, _) = do_color_management([1.0, 0.0, 1.0, 1.0], &icc);
        assert_close(out[0], 0.5, 1e-12);
        assert_close(out[1], 0.0, 1e-12);
        assert_close(out[2], 1.0, 1e-12);
        // Mid grey 0.5 (linear 0.214) lands between the texels: trilinear interpolation.
        let (out, _) = do_color_management([0.5, 0.5, 0.5, 1.0], &icc);
        assert_close(out[0], 0.5 * tf_inv_srgb(s(0.5))[0], 1e-6);
    }
}
