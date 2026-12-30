// HyperWM tests of the matrix/shaper transforms and black point compensation.
mod support;

use hyperwm_icc::color::{
    D50_XYZ, XyY, Xyz, adaptation_matrix, mat3_inverse, mat3_mul, xyy_to_xyz, xyz_to_xyy,
};
use hyperwm_icc::profile::Profile;
use hyperwm_icc::transform::{
    BlackPointCompensation, Destination, Direction, MatrixShaper, Transform, TransformError,
};
use support::*;

fn model(trc: Vec<u8>) -> MatrixShaper {
    MatrixShaper::from_profile(
        &Profile::open(&matrix_profile(trc)).unwrap(),
        Direction::FromPcs,
    )
    .unwrap()
}

#[test]
fn transform_linear_srgb_matches_icc_colorants() {
    // Bradford-adapted D65 sRGB colorants agree with the ICC sRGB colorants.
    let m = *MatrixShaper::linear_srgb().unwrap().colorants();
    let want = [
        [SRGB_R[0], SRGB_G[0], SRGB_B[0]],
        [SRGB_R[1], SRGB_G[1], SRGB_B[1]],
        [SRGB_R[2], SRGB_G[2], SRGB_B[2]],
    ];
    for i in 0..3 {
        for j in 0..3 {
            assert!(
                (m[i][j] - want[i][j]).abs() < 5e-4,
                "[{i}][{j}] {} vs {}",
                m[i][j],
                want[i][j]
            );
        }
    }
    // White maps to D50.
    let w = hyperwm_icc::color::mat3_mul_vec(&m, [1.0, 1.0, 1.0]);
    assert!(
        (w[0] - D50_XYZ.x).abs() < 2e-4
            && (w[1] - 1.0).abs() < 2e-4
            && (w[2] - D50_XYZ.z).abs() < 2e-4
    );
}

#[test]
fn transform_pcs_round_trip() {
    let m = model(srgb_para());
    for rgb in [[0.1, 0.5, 0.9], [1.0, 0.0, 0.3], [0.0, 0.0, 0.0]] {
        let back = m.from_pcs(m.to_pcs(rgb));
        for c in 0..3 {
            assert!((back[c] - rgb[c]).abs() < 1e-6, "{rgb:?} -> {back:?}");
        }
    }
}

#[test]
fn transform_to_xyz_white_is_d50() {
    let p = Profile::open(&matrix_profile(srgb_para())).unwrap();
    let t = Transform::new(
        MatrixShaper::from_profile(&p, Direction::ToPcs).unwrap(),
        Destination::Xyz,
        true,
    );
    let w = t.apply([1.0, 1.0, 1.0]);
    assert!((f64::from(w[0]) - 0.9642).abs() < 1e-3 && (f64::from(w[1]) - 1.0).abs() < 1e-3);
}

#[test]
fn transform_black_point_of_zero_trc_is_zero() {
    let b = model(srgb_para()).black_point();
    assert_eq!(b, Xyz::default());
}

#[test]
fn transform_bpc_maps_black_and_keeps_white() {
    // A TRC whose black is lifted: 0 maps to ~0.05.
    let table: Vec<u16> = (0..=16u32)
        .map(|i| (3277.0 + f64::from(i) / 16.0 * (65535.0 - 3277.0)) as u16)
        .collect();
    let dst = model(curv_table(&table));
    let black = dst.black_point();
    assert!(black.y > 0.0 && black.y < 0.2);
    let src = MatrixShaper::linear_srgb().unwrap();
    let with = Transform::new(src.clone(), Destination::Rgb(Box::new(dst.clone())), true);
    let without = Transform::new(src, Destination::Rgb(Box::new(dst)), false);
    let white = with.apply([1.0, 1.0, 1.0]);
    assert!(white.iter().all(|c| (c - 1.0).abs() < 2e-3), "{white:?}");
    let black_out = with.apply([0.0, 0.0, 0.0]);
    assert!(black_out.iter().all(|c| c.abs() < 2e-3), "{black_out:?}");
    // Without BPC a mid-gray lands elsewhere.
    let a = with.apply([0.5, 0.5, 0.5])[0];
    let b = without.apply([0.5, 0.5, 0.5])[0];
    assert!((a - b).abs() > 1e-3, "{a} vs {b}");
}

#[test]
fn transform_bpc_none_for_identical_black() {
    assert!(BlackPointCompensation::new(Xyz::default(), Xyz::default()).is_some());
    let t = Transform::new(
        MatrixShaper::linear_srgb().unwrap(),
        Destination::Rgb(Box::new(model(curv_identity()))),
        true,
    );
    // Identical black points (0): the transform is the plain matrix path.
    let out = t.apply([0.25, 0.5, 0.75]);
    assert!((out[0] - 0.25).abs() < 2e-3 && (out[2] - 0.75).abs() < 2e-3);
}

#[test]
fn transform_rejects_lut_and_missing() {
    let lut = Profile::open(
        &ProfileBuilder::new()
            .matrix_trc(curv_identity())
            .tag(b"A2B0", vec![0; 8])
            .build(),
    )
    .unwrap();
    assert_eq!(
        MatrixShaper::from_profile(&lut, Direction::ToPcs).unwrap_err(),
        TransformError::LutProfile("A2B0")
    );
    // A B2A tag does not matter in the device-to-PCS direction.
    let b2a = Profile::open(
        &ProfileBuilder::new()
            .matrix_trc(curv_identity())
            .tag(b"B2A0", vec![0; 8])
            .build(),
    )
    .unwrap();
    assert!(MatrixShaper::from_profile(&b2a, Direction::ToPcs).is_ok());
    assert_eq!(
        MatrixShaper::from_profile(&b2a, Direction::FromPcs).unwrap_err(),
        TransformError::LutProfile("B2A0")
    );
    let none = Profile::open(&ProfileBuilder::new().build()).unwrap();
    assert_eq!(
        MatrixShaper::from_profile(&none, Direction::ToPcs).unwrap_err(),
        TransformError::MissingTag("rXYZ")
    );
}

#[test]
fn transform_singular_colorants() {
    let bytes = ProfileBuilder::new()
        .tag(b"rXYZ", xyz_tag([0.1, 0.1, 0.1]))
        .tag(b"gXYZ", xyz_tag([0.1, 0.1, 0.1]))
        .tag(b"bXYZ", xyz_tag([0.1, 0.1, 0.1]))
        .tag(b"rTRC", curv_identity())
        .tag(b"gTRC", curv_identity())
        .tag(b"bTRC", curv_identity())
        .build();
    let p = Profile::open(&bytes).unwrap();
    assert_eq!(
        MatrixShaper::from_profile(&p, Direction::ToPcs).unwrap_err(),
        TransformError::SingularMatrix
    );
}

#[test]
fn color_helpers() {
    let d65 = xyy_to_xyz(XyY {
        x: 0.3127,
        y: 0.3290,
        luminance: 1.0,
    });
    let a = adaptation_matrix(d65, D50_XYZ).unwrap();
    let inv = mat3_inverse(&a).unwrap();
    let id = mat3_mul(&a, &inv);
    for (i, row) in id.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            assert!((v - if i == j { 1.0 } else { 0.0 }).abs() < 1e-9);
        }
    }
    let xyy = xyz_to_xyy(d65).unwrap();
    assert!((xyy.x - 0.3127).abs() < 1e-12);
    assert!(xyz_to_xyy(Xyz::default()).is_none());
}
