// The small colorimetry subset of lcms2 (XYZ, xyY, Lab, Bradford adaptation,
// primaries to matrix) that display colour management relies on, written from
// the ICC.1 specification and standard colorimetry (no lcms2 code).

//! Colorimetry helpers: XYZ, xyY, Lab, matrices and chromatic adaptation.

/// A row-major 3x3 matrix.
pub type Mat3 = [[f64; 3]; 3];

/// Determinant tolerance below which a matrix is considered singular.
pub const MATRIX_DET_TOLERANCE: f64 = 0.0001;

/// A CIE XYZ tristimulus value.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Xyz {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// A CIE xyY value.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct XyY {
    pub x: f64,
    pub y: f64,
    pub luminance: f64,
}

/// A CIE L*a*b* value.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Lab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

/// The ICC PCS illuminant (D50) as XYZ.
pub const D50_XYZ: Xyz = Xyz {
    x: 0.9642,
    y: 1.0,
    z: 0.8249,
};

/// The ICC PCS illuminant (D50) as xyY.
pub const D50_XYY: XyY = XyY {
    x: 0.3457,
    y: 0.3585,
    luminance: 1.0,
};

/// The identity matrix.
pub const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The Bradford cone response matrix.
const BRADFORD: Mat3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// Returns `a * b`.
pub fn mat3_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut r = [[0.0; 3]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    r
}

/// Returns `m * v`.
pub fn mat3_mul_vec(m: &Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Returns the inverse of `m`, or `None` when its determinant is below
/// [`MATRIX_DET_TOLERANCE`].
pub fn mat3_inverse(m: &Mat3) -> Option<Mat3> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = m[1][2] * m[2][0] - m[1][0] * m[2][2];
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if det.abs() < MATRIX_DET_TOLERANCE {
        return None;
    }
    let inv_det = 1.0 / det;
    Some([
        [
            c00 * inv_det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
        ],
        [
            c01 * inv_det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
        ],
        [
            c02 * inv_det,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
        ],
    ])
}

/// Converts xyY to XYZ.
pub fn xyy_to_xyz(src: XyY) -> Xyz {
    Xyz {
        x: (src.x / src.y) * src.luminance,
        y: src.luminance,
        z: ((1.0 - src.x - src.y) / src.y) * src.luminance,
    }
}

/// Converts XYZ to xyY. Returns `None` for a zero or non-finite sum, where the
/// chromaticity is undefined.
pub fn xyz_to_xyy(src: Xyz) -> Option<XyY> {
    let sum = src.x + src.y + src.z;
    if sum <= 0.0 || !sum.is_finite() {
        return None;
    }
    Some(XyY {
        x: src.x / sum,
        y: src.y / sum,
        luminance: src.y,
    })
}

const LAB_EPSILON: f64 = 24.0 / 116.0;

fn lab_f(t: f64) -> f64 {
    if t <= LAB_EPSILON * LAB_EPSILON * LAB_EPSILON {
        (841.0 / 108.0) * t + 16.0 / 116.0
    } else {
        t.cbrt()
    }
}

fn lab_f_inverse(t: f64) -> f64 {
    if t <= LAB_EPSILON {
        (108.0 / 841.0) * (t - 16.0 / 116.0)
    } else {
        t * t * t
    }
}

/// Converts XYZ to L*a*b* relative to the white point `white`.
pub fn xyz_to_lab(white: Xyz, xyz: Xyz) -> Lab {
    let fx = lab_f(xyz.x / white.x);
    let fy = lab_f(xyz.y / white.y);
    let fz = lab_f(xyz.z / white.z);
    Lab {
        l: 116.0 * fy - 16.0,
        a: 500.0 * (fx - fy),
        b: 200.0 * (fy - fz),
    }
}

/// Converts L*a*b* to XYZ relative to the white point `white`.
pub fn lab_to_xyz(white: Xyz, lab: Lab) -> Xyz {
    let y = (lab.l + 16.0) / 116.0;
    let x = y + 0.002 * lab.a;
    let z = y - 0.005 * lab.b;
    Xyz {
        x: lab_f_inverse(x) * white.x,
        y: lab_f_inverse(y) * white.y,
        z: lab_f_inverse(z) * white.z,
    }
}

/// Bradford chromatic adaptation matrix taking XYZ values relative to the
/// white `from` to values relative to the white `to`.
pub fn adaptation_matrix(from: Xyz, to: Xyz) -> Option<Mat3> {
    let cone_src = mat3_mul_vec(&BRADFORD, [from.x, from.y, from.z]);
    let cone_dst = mat3_mul_vec(&BRADFORD, [to.x, to.y, to.z]);
    if cone_src.contains(&0.0) {
        return None;
    }
    let scale = [
        [cone_dst[0] / cone_src[0], 0.0, 0.0],
        [0.0, cone_dst[1] / cone_src[1], 0.0],
        [0.0, 0.0, cone_dst[2] / cone_src[2]],
    ];
    let bradford_inv = mat3_inverse(&BRADFORD)?;
    Some(mat3_mul(&bradford_inv, &mat3_mul(&scale, &BRADFORD)))
}

/// Builds the matrix that maps linear RGB with the given primaries and white
/// point to XYZ relative to that white (columns are the colorants).
pub fn rgb_to_xyz_matrix(white: XyY, primaries: [XyY; 3]) -> Option<Mat3> {
    let xn = white.x;
    let yn = white.y;
    let [r, g, b] = primaries;
    let prim = [
        [r.x, g.x, b.x],
        [r.y, g.y, b.y],
        [1.0 - r.x - r.y, 1.0 - g.x - g.y, 1.0 - b.x - b.y],
    ];
    let prim_inv = mat3_inverse(&prim)?;
    let coef = mat3_mul_vec(&prim_inv, [xn / yn, 1.0, (1.0 - xn - yn) / yn]);
    let diag = [
        [coef[0], 0.0, 0.0],
        [0.0, coef[1], 0.0],
        [0.0, 0.0, coef[2]],
    ];
    Some(mat3_mul(&prim, &diag))
}

/// Adapts a colorant matrix defined relative to `white` to the D50 PCS
/// illuminant with the Bradford method.
pub fn adapt_matrix_to_d50(m: &Mat3, white: XyY) -> Option<Mat3> {
    let adaptation = adaptation_matrix(xyy_to_xyz(white), D50_XYZ)?;
    Some(mat3_mul(&adaptation, m))
}
