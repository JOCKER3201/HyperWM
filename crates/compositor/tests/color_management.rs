// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::cm::color_management::*;
use hyperwm_compositor::render::types::{CmSettings, TfRange};

fn convert_without_tonemapping(
    color: RgbaColor,
    source: &PImageDescription,
    target: &PImageDescription,
) -> RgbaColor {
    let (src, dst) = (source.pin(), target.pin());
    let settings = CmSettings {
        source_tf: src.value().transfer_function,
        target_tf: dst.value().transfer_function,
        src_tf_range: TfRange {
            min: src.value().get_tf_min_luminance(-1.0),
            max: src.value().get_tf_max_luminance(-1),
        },
        dst_tf_range: TfRange {
            min: dst.value().get_tf_min_luminance(-1.0),
            max: dst.value().get_tf_max_luminance(-1),
        },
        ..Default::default()
    };
    drop((src, dst));
    convert_color(color, source, target, &settings)
}

fn expect_neutral_color(color: &RgbaColor, luminance: f64, alpha: f64) {
    assert!(
        (color.c.r - luminance).abs() <= 0.0001,
        "r {} != {}",
        color.c.r,
        luminance
    );
    assert!(
        (color.c.g - luminance).abs() <= 0.0001,
        "g {} != {}",
        color.c.g,
        luminance
    );
    assert!(
        (color.c.b - luminance).abs() <= 0.0001,
        "b {} != {}",
        color.c.b,
        luminance
    );
    assert_eq!(color.c.a, alpha);
}

fn native_linear_description(luminances: PcLuminances) -> PImageDescription {
    ImageDescription::from_data(&ImageDescriptionData {
        transfer_function: TransferFunction::ExtLinear,
        primaries_name_set: true,
        primaries_named: Primaries::Srgb,
        luminances,
        ..Default::default()
    })
}

fn lum(min: f32, max: u32, reference: u32) -> PcLuminances {
    PcLuminances {
        min,
        max,
        reference,
    }
}

#[test]
fn color_management_windows_sc_rgb_decodes_reference_white() {
    let color = convert_without_tonemapping(
        RgbaColor::new(2.5375, 2.5375, 2.5375, 1.0),
        &scrgb_image_description(),
        &linear_nn_image_description(),
    );
    expect_neutral_color(&color, 203.0, 1.0);
}

#[test]
fn color_management_work_buffer_preserves_sc_rgb_encoding_with_monitor_metadata() {
    for luminances in [lum(0.2, 80, 80), lum(0.005, 600, 203), lum(0.0, 10000, 203)] {
        let work_buffer = linear_image_description().pin().with(&luminances);
        assert_eq!(work_buffer.pin().value().luminances, luminances);

        let encoded = convert_without_tonemapping(
            RgbaColor::new(203.0, 203.0, 203.0, 1.0),
            &linear_nn_image_description(),
            &work_buffer,
        );
        expect_neutral_color(&encoded, 2.5375, 1.0);

        let decoded =
            convert_without_tonemapping(encoded, &work_buffer, &linear_nn_image_description());
        expect_neutral_color(&decoded, 203.0, 1.0);
    }
}

#[test]
fn color_management_equivalent_encodings_do_not_require_conversion() {
    let work_buffer = linear_image_description().pin().with(&lum(0.0, 80, 203));
    let mut native = work_buffer.pin().value().clone();
    native.is_windows = false;
    let source = ImageDescription::from_data(&native);

    assert_ne!(source.pin().id(), work_buffer.pin().id());
    assert!(!source.pin().needs_cm(&work_buffer));
    assert!(!work_buffer.pin().needs_cm(&source));
    assert!(!work_buffer.pin().needs_cm(&work_buffer));
}

#[test]
fn color_management_native_linear_reference_white_uses_declared_range() {
    let source = native_linear_description(lum(0.0, 10000, 203));
    let work_buffer = linear_image_description()
        .pin()
        .with(&source.pin().value().luminances);

    let encoded = convert_without_tonemapping(
        RgbaColor::new(0.0203, 0.0203, 0.0203, 1.0),
        &source,
        &work_buffer,
    );
    expect_neutral_color(&encoded, 2.5375, 1.0);

    let decoded =
        convert_without_tonemapping(encoded, &work_buffer, &linear_nn_image_description());
    expect_neutral_color(&decoded, 203.0, 1.0);
}

#[test]
fn color_management_matching_metadata_with_different_encoding_requires_conversion() {
    for luminances in [lum(0.2, 80, 80), lum(0.0, 10000, 203)] {
        let source = native_linear_description(luminances);
        let work_buffer = linear_image_description().pin().with(&luminances);

        let (s, w) = (source.pin(), work_buffer.pin());
        assert_eq!(s.value().luminances, w.value().luminances);
        assert_eq!(s.value().transfer_function, w.value().transfer_function);
        assert_eq!(s.value().get_primaries(), w.value().get_primaries());
        assert!(s.needs_cm(&work_buffer));
        assert!(w.needs_cm(&source));
    }
}

#[test]
fn color_management_native_linear_decoding_includes_minimum_luminance() {
    let source = native_linear_description(lum(1.0, 1001, 101));
    for value in [0.0, 0.1, 1.0] {
        let decoded = convert_without_tonemapping(
            RgbaColor::new(value, value, value, 1.0),
            &source,
            &linear_nn_image_description(),
        );
        expect_neutral_color(&decoded, 1.0 + value * 1000.0, 1.0);
    }
}

#[test]
fn color_management_native_linear_conversion_preserves_premultiplied_alpha() {
    let source = native_linear_description(lum(1.0, 1001, 101));
    for alpha in [0.0, 0.25, 0.5, 1.0] {
        let value = 0.1 * alpha;
        let encoded = convert_without_tonemapping(
            RgbaColor::new(value, value, value, alpha),
            &source,
            &linear_image_description(),
        );
        expect_neutral_color(&encoded, 101.0 / 80.0 * alpha, alpha);

        let round_trip = convert_without_tonemapping(encoded, &linear_image_description(), &source);
        expect_neutral_color(&round_trip, value, alpha);
    }
}

#[test]
fn color_management_native_linear_conversion_preserves_extended_range() {
    let source = native_linear_description(lum(0.0, 10000, 203));
    let color = convert_without_tonemapping(
        RgbaColor::new(-0.0001, 0.0203, 1.25, 1.0),
        &source,
        &linear_nn_image_description(),
    );
    assert!((color.c.r - -1.0).abs() <= 0.0001);
    assert!((color.c.g - 203.0).abs() <= 0.0001);
    assert!((color.c.b - 12500.0).abs() <= 0.0001);
    assert_eq!(color.c.a, 1.0);
}

#[test]
fn color_management_generic_film_primaries_follow_h273() {
    // ITU-T H.273 colour primaries 8: green (0.243, 0.692), blue
    // (0.145, 0.049), red (0.681, 0.319), white C (0.310, 0.316).
    let p = get_primaries(Primaries::GenericFilm);
    assert_eq!((p.red.x, p.red.y), (0.681, 0.319));
    assert_eq!((p.green.x, p.green.y), (0.243, 0.692));
    assert_eq!((p.blue.x, p.blue.y), (0.145, 0.049));
    assert_eq!((p.white.x, p.white.y), (0.310, 0.316));
    // red maps to more X than Z: a red primary
    let m = p.to_xyz();
    assert!(m.mat()[0][0] > m.mat()[2][0]);
}

#[test]
fn color_management_cie1931_xyz_primaries_convert_finitely() {
    let xyz = PrimariesInfo::from_name(Primaries::Cie1931Xyz);
    let srgb = PrimariesInfo::from_name(Primaries::Srgb);
    let m = xyz.pin().convert_matrix(&srgb);
    assert!(m.is_finite(), "{m:?}");
    // XYZ white (E) is sRGB white after the Bradford adaptation to D65
    let white = m.mul_xyz(&hyperwm_graphics::color::Xyz {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    });
    for v in [white.x, white.y, white.z] {
        assert!((v - 1.0).abs() < 1e-9, "{white:?}");
    }
}

#[test]
fn color_management_registry_finds_equal_descriptions() {
    let base = ImageDescriptionData {
        transfer_function: TransferFunction::St2084Pq,
        primaries_name_set: true,
        primaries_named: Primaries::Bt2020,
        primaries: *get_primaries(Primaries::Bt2020),
        max_cll: 1234,
        ..Default::default()
    };
    let a = ImageDescription::from_data(&base);
    assert!(ImageDescription::from_data(&base.clone()) == a);
    // fields PartialEq ignores do not split records: with named primaries
    // the coordinates do not count
    let mut same = base.clone();
    same.primaries = SpcPrimaries::default();
    assert!(ImageDescription::from_data(&same) == a);
    // both zeros are one value
    let mut zero = base.clone();
    zero.luminances.min = 0.0;
    let mut negative_zero = base.clone();
    negative_zero.luminances.min = -0.0;
    assert!(ImageDescription::from_data(&zero) == ImageDescription::from_data(&negative_zero));
    // a compared field makes a new record with a new id
    let mut other = base.clone();
    other.max_fall = 1;
    let b = ImageDescription::from_data(&other);
    assert!(b != a);
    assert!(b.pin().id() > a.pin().id());
    assert!(ImageDescription::from_id(b.pin().id()) == b);
    // ICC descriptions never compare equal
    let mut icc = base.clone();
    icc.icc.present = true;
    assert!(ImageDescription::from_data(&icc) != ImageDescription::from_data(&icc));
}
