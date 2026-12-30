// HyperWM tests of the ICC container.
mod support;

use hyperwm_icc::profile::{Profile, ProfileError, sig};
use support::*;

#[test]
fn profile_header_and_tags() {
    let bytes = ProfileBuilder::new()
        .matrix_trc(srgb_para())
        .tag(b"wtpt", xyz_tag(D50))
        .tag(b"lumi", xyz_tag([0.0, 120.5, 0.0]))
        .tag(
            b"chad",
            sf32_tag([
                1.0478, 0.0229, -0.0501, 0.0295, 0.9905, -0.0171, -0.0092, 0.0151, 0.7519,
            ]),
        )
        .build();
    let p = Profile::open(&bytes).unwrap();
    assert_eq!(p.version_major(), 4);
    assert_eq!(p.color_space(), sig::RGB_DATA);
    assert_eq!(p.device_class(), sig::DISPLAY_CLASS);
    assert_eq!(p.tags().len(), 9);
    assert!(p.is_tag(sig::R_XYZ));
    assert!(!p.is_tag(sig::VCGT));
    let w = p.media_white_point().unwrap();
    assert!((w.x - 0.9642).abs() < 1e-4 && (w.z - 0.8249).abs() < 1e-4);
    assert!((p.luminance().unwrap() - 120.5).abs() < 1e-4);
    let chad = p.chromatic_adaptation().unwrap();
    assert!((chad[0][0] - 1.0478).abs() < 1e-4 && (chad[2][2] - 0.7519).abs() < 1e-4);
    assert!((p.header().illuminant.y - 1.0).abs() < 1e-4);
}

#[test]
fn profile_v2_opens() {
    let mut b = ProfileBuilder::new().matrix_trc(curv_gamma(2.2));
    b.version = 0x0220_0000;
    let p = Profile::open(&b.build()).unwrap();
    assert_eq!(p.version_major(), 2);
}

#[test]
fn profile_rejects_garbage() {
    assert_eq!(
        Profile::open(&[0u8; 10]).unwrap_err(),
        ProfileError::Truncated
    );
    let mut bytes = matrix_profile(curv_identity());
    bytes[36] = b'x';
    assert_eq!(
        Profile::open(&bytes).unwrap_err(),
        ProfileError::BadSignature
    );
    let mut b = ProfileBuilder::new();
    b.version = 0x0500_0000;
    assert_eq!(
        Profile::open(&b.build()).unwrap_err(),
        ProfileError::UnsupportedVersion(5)
    );
}

#[test]
fn profile_too_many_tags() {
    let mut bytes = matrix_profile(curv_identity());
    bytes[128..132].copy_from_slice(&101u32.to_be_bytes());
    assert_eq!(
        Profile::open(&bytes).unwrap_err(),
        ProfileError::TooManyTags(101)
    );
}

#[test]
fn profile_ignores_out_of_range_tag() {
    let mut bytes = matrix_profile(curv_identity());
    // Point the first tag entry past the end of the file.
    bytes[136..140].copy_from_slice(&0x00ff_ffffu32.to_be_bytes());
    let p = Profile::open(&bytes).unwrap();
    assert!(!p.is_tag(sig::R_XYZ));
    assert!(p.is_tag(sig::G_XYZ));
}

#[test]
fn profile_raw_tag_is_exact() {
    let bytes = ProfileBuilder::new()
        .tag(b"vcgt", vec![1, 2, 3, 4, 5])
        .build();
    let p = Profile::open(&bytes).unwrap();
    assert_eq!(p.read_raw_tag(sig::VCGT).unwrap(), &[1, 2, 3, 4, 5]);
}

#[test]
fn profile_duplicate_tag_keeps_first() {
    let bytes = ProfileBuilder::new()
        .tag(b"wtpt", xyz_tag([0.1, 0.2, 0.3]))
        .tag(b"wtpt", xyz_tag(D50))
        .build();
    let p = Profile::open(&bytes).unwrap();
    assert!((p.media_white_point().unwrap().x - 0.1).abs() < 1e-4);
}
