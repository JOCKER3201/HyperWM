// Float RGB transforms for matrix/shaper profiles with relative colorimetric
// intent and black point compensation, written from ICC.1 and the documented
// behavior of `cmsCreateTransform` as display colour management uses it (linear
// sRGB profile to display profile, display profile to XYZ). No lcms2 code is
// used.
//
// Values are evaluated analytically in f64; tabulated TRCs are interpolated
// without the 16-bit quantization of lcms2.

//! Matrix/shaper transforms between RGB profiles and XYZ.

use crate::color::{
    D50_XYZ, Mat3, XyY, Xyz, adapt_matrix_to_d50, lab_to_xyz, mat3_inverse, mat3_mul_vec,
    rgb_to_xyz_matrix, xyz_to_lab,
};
use crate::profile::{Profile, sig};
use crate::tone_curve::{CurveError, ToneCurve};
use std::fmt;

/// An error while building a transform.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformError {
    /// A required tag is missing.
    MissingTag(&'static str),
    /// A tag could not be decoded.
    BadCurve(&'static str, CurveError),
    /// The profile uses LUT tags, which are not supported.
    LutProfile(&'static str),
    /// The colorant matrix cannot be inverted.
    SingularMatrix,
    /// The primaries or white point are degenerate.
    BadPrimaries,
}

impl fmt::Display for TransformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransformError::MissingTag(tag) => write!(f, "missing {} tag", tag),
            TransformError::BadCurve(tag, e) => write!(f, "bad {} tag: {}", tag, e),
            TransformError::LutProfile(tag) => write!(
                f,
                "LUT-based profiles are not supported (found {} tag)",
                tag
            ),
            TransformError::SingularMatrix => write!(f, "colorant matrix is singular"),
            TransformError::BadPrimaries => write!(f, "degenerate primaries or white point"),
        }
    }
}

impl std::error::Error for TransformError {}

/// Which direction of a profile a transform uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Device to PCS (the profile is the transform's input).
    ToPcs,
    /// PCS to device (the profile is the transform's output).
    FromPcs,
}

/// A matrix/shaper RGB model: three TRCs and a colorant matrix to the D50 PCS.
#[derive(Clone, Debug, PartialEq)]
pub struct MatrixShaper {
    curves: [ToneCurve; 3],
    colorants: Mat3,
    colorants_inverse: Mat3,
}

impl MatrixShaper {
    /// Builds a model from TRCs and the colorant matrix (columns are the
    /// device primaries as D50-relative XYZ).
    pub fn new(curves: [ToneCurve; 3], colorants: Mat3) -> Result<Self, TransformError> {
        let colorants_inverse = mat3_inverse(&colorants).ok_or(TransformError::SingularMatrix)?;
        Ok(MatrixShaper {
            curves,
            colorants,
            colorants_inverse,
        })
    }

    /// Builds a model from primaries and white point, adapted to D50 with the
    /// Bradford method (the model of `cmsCreateRGBProfile`).
    pub fn from_primaries(
        white: XyY,
        primaries: [XyY; 3],
        curves: [ToneCurve; 3],
    ) -> Result<Self, TransformError> {
        let m = rgb_to_xyz_matrix(white, primaries).ok_or(TransformError::BadPrimaries)?;
        let adapted = adapt_matrix_to_d50(&m, white).ok_or(TransformError::BadPrimaries)?;
        Self::new(curves, adapted)
    }

    /// The linear sRGB (Rec.709, D65) model used as the source.
    pub fn linear_srgb() -> Result<Self, TransformError> {
        let primary = |x, y| XyY {
            x,
            y,
            luminance: 1.0,
        };
        Self::from_primaries(
            XyY {
                x: 0.3127,
                y: 0.3290,
                luminance: 1.0,
            },
            [
                primary(0.6400, 0.3300),
                primary(0.3000, 0.6000),
                primary(0.1500, 0.0600),
            ],
            [
                ToneCurve::gamma(1.0),
                ToneCurve::gamma(1.0),
                ToneCurve::gamma(1.0),
            ],
        )
    }

    /// Builds the model from an RGB profile's colorant and TRC tags.
    ///
    /// Profiles with LUT tags for the relative colorimetric intent (or the
    /// perceptual fallback) are rejected, because lcms2 would prefer the LUT.
    pub fn from_profile(profile: &Profile, direction: Direction) -> Result<Self, TransformError> {
        let lut_tags: [(u32, &'static str); 4] = match direction {
            Direction::ToPcs => [
                (sig::A2B1, "A2B1"),
                (sig::A2B0, "A2B0"),
                (sig::D2B1, "D2B1"),
                (sig::D2B0, "D2B0"),
            ],
            Direction::FromPcs => [
                (sig::B2A1, "B2A1"),
                (sig::B2A0, "B2A0"),
                (sig::B2D1, "B2D1"),
                (sig::B2D0, "B2D0"),
            ],
        };
        if let Some((_, name)) = lut_tags.iter().find(|(s, _)| profile.is_tag(*s)) {
            return Err(TransformError::LutProfile(name));
        }

        let colorant = |s, name: &'static str| {
            profile
                .read_xyz_tag(s)
                .ok_or(TransformError::MissingTag(name))
        };
        let r = colorant(sig::R_XYZ, "rXYZ")?;
        let g = colorant(sig::G_XYZ, "gXYZ")?;
        let b = colorant(sig::B_XYZ, "bXYZ")?;
        let curve = |s, name: &'static str| match profile.read_curve_tag(s) {
            None => Err(TransformError::MissingTag(name)),
            Some(Ok(c)) => Ok(c),
            Some(Err(e)) => Err(TransformError::BadCurve(name, e)),
        };
        let curves = [
            curve(sig::R_TRC, "rTRC")?,
            curve(sig::G_TRC, "gTRC")?,
            curve(sig::B_TRC, "bTRC")?,
        ];
        let colorants = [[r.x, g.x, b.x], [r.y, g.y, b.y], [r.z, g.z, b.z]];
        Self::new(curves, colorants)
    }

    /// The TRCs of the red, green and blue channels.
    pub fn curves(&self) -> &[ToneCurve; 3] {
        &self.curves
    }

    /// The colorant matrix (device linear RGB to D50 XYZ).
    pub fn colorants(&self) -> &Mat3 {
        &self.colorants
    }

    /// Converts encoded device RGB to D50 PCS XYZ.
    pub fn to_pcs(&self, rgb: [f64; 3]) -> [f64; 3] {
        let lin = [
            self.curves[0].eval(rgb[0]),
            self.curves[1].eval(rgb[1]),
            self.curves[2].eval(rgb[2]),
        ];
        mat3_mul_vec(&self.colorants, lin)
    }

    /// Converts D50 PCS XYZ to encoded device RGB.
    pub fn from_pcs(&self, xyz: [f64; 3]) -> [f64; 3] {
        let lin = mat3_mul_vec(&self.colorants_inverse, xyz);
        [
            self.curves[0].eval_reverse(lin[0]),
            self.curves[1].eval_reverse(lin[1]),
            self.curves[2].eval_reverse(lin[2]),
        ]
    }

    /// The black point as the darkest colorant: the neutral color of the
    /// device black, with L* clipped to 50, as XYZ.
    pub fn black_point(&self) -> Xyz {
        let xyz = self.to_pcs([0.0, 0.0, 0.0]);
        let mut lab = xyz_to_lab(
            D50_XYZ,
            Xyz {
                x: xyz[0],
                y: xyz[1],
                z: xyz[2],
            },
        );
        lab.a = 0.0;
        lab.b = 0.0;
        if lab.l > 50.0 {
            lab.l = 50.0;
        }
        lab_to_xyz(D50_XYZ, lab)
    }
}

/// Black point compensation as a per-channel affine map in XYZ.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlackPointCompensation {
    scale: [f64; 3],
    offset: [f64; 3],
}

impl BlackPointCompensation {
    /// Maps the black point `bp_in` to `bp_out` and keeps D50 fixed. `None`
    /// when `bp_in` coincides with D50 on some channel.
    pub fn new(bp_in: Xyz, bp_out: Xyz) -> Option<Self> {
        let channel = |white: f64, bi: f64, bo: f64| {
            let t = bi - white;
            if t == 0.0 {
                None
            } else {
                Some(((bo - white) / t, -white * (bo - bi) / t))
            }
        };
        let (ax, bx) = channel(D50_XYZ.x, bp_in.x, bp_out.x)?;
        let (ay, by) = channel(D50_XYZ.y, bp_in.y, bp_out.y)?;
        let (az, bz) = channel(D50_XYZ.z, bp_in.z, bp_out.z)?;
        Some(BlackPointCompensation {
            scale: [ax, ay, az],
            offset: [bx, by, bz],
        })
    }

    fn apply(&self, xyz: [f64; 3]) -> [f64; 3] {
        [
            self.scale[0] * xyz[0] + self.offset[0],
            self.scale[1] * xyz[1] + self.offset[1],
            self.scale[2] * xyz[2] + self.offset[2],
        ]
    }
}

/// The output side of a [`Transform`].
#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
    /// Encoded RGB of a matrix/shaper profile.
    Rgb(Box<MatrixShaper>),
    /// XYZ relative to D50 (the `cmsCreateXYZProfile` profile).
    Xyz,
}

/// A float RGB transform with relative colorimetric intent.
#[derive(Clone, Debug, PartialEq)]
pub struct Transform {
    src: MatrixShaper,
    dst: Destination,
    bpc: Option<BlackPointCompensation>,
}

impl Transform {
    /// Creates a transform. With `black_point_compensation` the source black
    /// is mapped to the destination black, as `cmsFLAGS_BLACKPOINTCOMPENSATION`
    /// does (the XYZ profile has a zero black point).
    pub fn new(src: MatrixShaper, dst: Destination, black_point_compensation: bool) -> Self {
        let bpc = if black_point_compensation {
            let bp_in = src.black_point();
            let bp_out = match &dst {
                Destination::Rgb(m) => m.black_point(),
                Destination::Xyz => Xyz::default(),
            };
            if bp_in == bp_out {
                None
            } else {
                BlackPointCompensation::new(bp_in, bp_out)
            }
        } else {
            None
        };
        Transform { src, dst, bpc }
    }

    /// Transforms one pixel. For an RGB destination the result is encoded
    /// RGB, for [`Destination::Xyz`] it is XYZ with Y = 1 for the white.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let mut xyz = self
            .src
            .to_pcs([f64::from(rgb[0]), f64::from(rgb[1]), f64::from(rgb[2])]);
        if let Some(bpc) = &self.bpc {
            xyz = bpc.apply(xyz);
        }
        let out = match &self.dst {
            Destination::Rgb(m) => m.from_pcs(xyz),
            Destination::Xyz => xyz,
        };
        [out[0] as f32, out[1] as f32, out[2] as f32]
    }
}
