// HyperWM tests of the ICC loader; profiles are synthetic and built in code.
mod support;

use hyperwm_icc::IccImageDescription;
use std::path::PathBuf;
use support::*;

fn tmp_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("icc_icc");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn lut_at(img: &IccImageDescription, r: usize, g: usize, b: usize) -> [f32; 3] {
    let n = img.icc.lut_size;
    let o = (b * n * n + g * n + r) * 3;
    [
        img.icc.lut_data_packed[o],
        img.icc.lut_data_packed[o + 1],
        img.icc.lut_data_packed[o + 2],
    ]
}

fn xy(x: [f64; 3]) -> (f64, f64) {
    let s = x[0] + x[1] + x[2];
    (x[0] / s, x[1] / s)
}

#[test]
fn icc_file_errors() {
    let dir = tmp_dir();
    assert_eq!(
        IccImageDescription::from_icc(&dir.join("missing.icc"), true).unwrap_err(),
        "Invalid file"
    );
    let empty = dir.join("empty.icc");
    std::fs::write(&empty, b"").unwrap();
    assert_eq!(
        IccImageDescription::from_icc(&empty, true).unwrap_err(),
        "Failed to read file"
    );
    assert_eq!(
        IccImageDescription::from_icc(&dir, true).unwrap_err(),
        "Failed to read file"
    );
    let junk = dir.join("junk.icc");
    std::fs::write(&junk, vec![7u8; 400]).unwrap();
    assert!(
        IccImageDescription::from_icc(&junk, true)
            .unwrap_err()
            .starts_with("CMS failed to open icc file")
    );
}

#[test]
fn icc_only_rgb() {
    let mut b = ProfileBuilder::new().tag(b"kTRC", curv_gamma(2.2));
    b.space = *b"GRAY";
    assert_eq!(
        IccImageDescription::from_icc_data(b.build(), true).unwrap_err(),
        "Only RGB display profiles are supported"
    );
}

#[test]
fn icc_lut_profiles_are_rejected() {
    let bytes = ProfileBuilder::new()
        .matrix_trc(curv_identity())
        .tag(b"B2A0", vec![0; 32])
        .build();
    let err = IccImageDescription::from_icc_data(bytes, true).unwrap_err();
    assert!(
        err.contains("LUT-based profiles are not supported"),
        "{err}"
    );
}

#[test]
fn icc_missing_tags() {
    let bytes = ProfileBuilder::new().tag(b"rXYZ", xyz_tag(SRGB_R)).build();
    let err = IccImageDescription::from_icc_data(bytes, true).unwrap_err();
    assert!(err.contains("missing gXYZ tag"), "{err}");
}

#[test]
fn icc_file_round_trip_linear_is_identity() {
    // Linear TRCs with sRGB colorants: linear sRGB in gives the same values out.
    let path = tmp_dir().join("linear.icc");
    std::fs::write(&path, matrix_profile(curv_identity())).unwrap();
    let img = IccImageDescription::from_icc(&path, true).unwrap();
    assert!(img.icc.present);
    assert_eq!(img.icc.lut_size, 33);
    assert_eq!(img.icc.lut_data_packed.len(), 33 * 33 * 33 * 3);
    assert_eq!(img.raw_icc, std::fs::read(&path).unwrap());
    for (r, g, b) in [
        (0, 0, 0),
        (32, 32, 32),
        (32, 0, 0),
        (0, 32, 0),
        (0, 0, 32),
        (16, 8, 24),
        (5, 30, 11),
    ] {
        let out = lut_at(&img, r, g, b);
        let want = [r as f32 / 32.0, g as f32 / 32.0, b as f32 / 32.0];
        for c in 0..3 {
            assert!(
                (out[c] - want[c]).abs() < 2e-3,
                "{r},{g},{b}: {out:?} vs {want:?}"
            );
        }
    }
}

#[test]
fn icc_gamma_lut_encodes() {
    let img = IccImageDescription::from_icc_data(matrix_profile(curv_gamma(2.0)), true).unwrap();
    let out = lut_at(&img, 16, 16, 16);
    let want = 0.5f32.powf(1.0 / 2.0);
    for c in out {
        assert!((c - want).abs() < 2e-3, "{c} vs {want}");
    }
    assert!(lut_at(&img, 0, 0, 0).iter().all(|c| c.abs() < 1e-4));
    assert!(
        lut_at(&img, 32, 32, 32)
            .iter()
            .all(|c| (c - 1.0).abs() < 2e-3)
    );
}

#[test]
fn icc_srgb_parametric_lut() {
    let img = IccImageDescription::from_icc_data(matrix_profile(srgb_para()), true).unwrap();
    // 0.2 linear encodes to about 0.4845 with the sRGB curve.
    let n = 32.0f32;
    let i = (0.5f32 * n) as usize; // 16 -> input 0.5
    let out = lut_at(&img, i, i, i);
    let want = 1.055 * 0.5f32.powf(1.0 / 2.4) - 0.055;
    for c in out {
        assert!((c - want).abs() < 2e-3, "{c} vs {want}");
    }
}

#[test]
fn icc_table_curve_lut() {
    let table: Vec<u16> = (0..=16u32)
        .map(|i| ((f64::from(i) / 16.0).powf(2.0) * 65535.0).round() as u16)
        .collect();
    let img = IccImageDescription::from_icc_data(matrix_profile(curv_table(&table)), true).unwrap();
    let out = lut_at(&img, 16, 16, 16);
    for c in out {
        assert!((c - 0.5f32.sqrt()).abs() < 3e-3, "{c}");
    }
}

#[test]
fn icc_lut_clamps_out_of_gamut() {
    // A narrow-gamut display (sRGB colorants scaled towards white) cannot show saturated sRGB.
    let narrow = |c: [f64; 3]| {
        [
            c[0] * 0.6 + 0.4 * D50[0] / 3.0,
            c[1] * 0.6 + 0.4 / 3.0,
            c[2] * 0.6 + 0.4 * D50[2] / 3.0,
        ]
    };
    let bytes = ProfileBuilder::new()
        .tag(b"rXYZ", xyz_tag(narrow(SRGB_R)))
        .tag(b"gXYZ", xyz_tag(narrow(SRGB_G)))
        .tag(b"bXYZ", xyz_tag(narrow(SRGB_B)))
        .tag(b"rTRC", curv_identity())
        .tag(b"gTRC", curv_identity())
        .tag(b"bTRC", curv_identity())
        .build();
    let img = IccImageDescription::from_icc_data(bytes, true).unwrap();
    for v in &img.icc.lut_data_packed {
        assert!((0.0..=1.0).contains(v));
    }
    let red = lut_at(&img, 32, 0, 0);
    assert_eq!(red[1], 0.0);
    assert!(red[0] > 1.0 - 1e-3);
}

#[test]
fn icc_primaries_match_colorants() {
    let img = IccImageDescription::from_icc_data(matrix_profile(srgb_para()), true).unwrap();
    let (rx, ry) = xy(SRGB_R);
    let (gx, gy) = xy(SRGB_G);
    let (bx, by) = xy(SRGB_B);
    for (got, want) in [
        (img.primaries.red, (rx, ry)),
        (img.primaries.green, (gx, gy)),
        (img.primaries.blue, (bx, by)),
    ] {
        assert!(
            (got.x - want.0).abs() < 1e-5 && (got.y - want.1).abs() < 1e-5,
            "{got:?} vs {want:?}"
        );
    }
    // The white is the sum of the colorants: D50.
    assert!((img.primaries.white.x - 0.3457).abs() < 1e-3);
    assert!((img.primaries.white.y - 0.3585).abs() < 1e-3);
}

#[test]
fn icc_primaries_v2_gamma() {
    let mut b = ProfileBuilder::new().matrix_trc(curv_gamma(2.2));
    b.version = 0x0240_0000;
    let img = IccImageDescription::from_icc_data(b.build(), true).unwrap();
    assert!((img.primaries.red.x - 0.6484).abs() < 1e-3);
}

fn ramp(entries: u16, last: u16) -> Vec<u16> {
    (0..entries)
        .map(|i| (u32::from(i) * u32::from(last) / u32::from(entries - 1)) as u16)
        .collect()
}

fn with_vcgt(tag: Vec<u8>) -> Vec<u8> {
    ProfileBuilder::new()
        .matrix_trc(curv_identity())
        .tag(b"vcgt", tag)
        .build()
}

#[test]
fn vcgt_absent() {
    let img = IccImageDescription::from_icc_data(matrix_profile(curv_identity()), true).unwrap();
    assert!(img.icc.vcgt.is_none());
}

#[test]
fn vcgt_disabled_by_config() {
    let r = ramp(256, 65535);
    let tag = vcgt_table(3, 256, 2, &[r.clone(), r.clone(), r], false);
    let img = IccImageDescription::from_icc_data(with_vcgt(tag), false).unwrap();
    assert!(img.icc.vcgt.is_none());
}

#[test]
fn vcgt_offset_20() {
    let r = ramp(256, 65535);
    let g = ramp(256, 60000);
    let b = ramp(256, 50000);
    let tag = vcgt_table(3, 256, 2, &[r.clone(), g.clone(), b.clone()], false);
    let t = IccImageDescription::from_icc_data(with_vcgt(tag), true)
        .unwrap()
        .icc
        .vcgt
        .unwrap();
    assert_eq!((t.channels, t.entries, t.entry_size), (3, 256, 2));
    assert_eq!(t.ch, [r, g, b]);
}

#[test]
fn vcgt_offset_18_fits_by_size() {
    // Too short for offset 20, so the table is read at offset 18.
    let r = ramp(16, 65535);
    let tag = vcgt_table(3, 16, 2, &[r.clone(), r.clone(), r.clone()], true);
    let t = IccImageDescription::from_icc_data(with_vcgt(tag), true)
        .unwrap()
        .icc
        .vcgt
        .unwrap();
    assert_eq!(t.ch[0], r);
    assert_eq!(t.ch[2], r);
}

#[test]
fn vcgt_offset_18_detected_by_low_last_value() {
    // Offset 18 data followed by padding: reading at 20 gives a low last value and is retried at 18.
    let r = ramp(16, 65535);
    let mut tag = vcgt_table(3, 16, 2, &[r.clone(), r.clone(), r.clone()], true);
    tag.extend_from_slice(&[0, 0, 0, 0]);
    let t = IccImageDescription::from_icc_data(with_vcgt(tag), true)
        .unwrap()
        .icc
        .vcgt
        .unwrap();
    assert_eq!(t.ch[0], r);
}

#[test]
fn vcgt_errors() {
    let r = ramp(16, 65535);
    let full = [r.clone(), r.clone(), r.clone()];
    let err = |tag: Vec<u8>| IccImageDescription::from_icc_data(with_vcgt(tag), true).unwrap_err();
    assert_eq!(err(vec![0; 10]), "Malformed vcgt tag");
    assert_eq!(
        err(vcgt_formula()),
        "VCGT formula type is not supported by HyperWM"
    );
    assert_eq!(
        err(vcgt_table(1, 16, 2, &full, false)),
        "invalid vcgt table size"
    );
    assert_eq!(
        err(vcgt_table(3, 16, 1, &full, false)),
        "invalid vcgt table size"
    );
    assert_eq!(
        err(vcgt_table(3, 0, 2, &full, false)),
        "invalid vcgt table size"
    );
    // Declares 16 entries but carries 8.
    let short = [ramp(8, 65535), ramp(8, 65535), ramp(8, 65535)];
    assert_eq!(
        err(vcgt_table(3, 16, 2, &short, true)),
        "table is too short"
    );
    // Last value of the ramp is far too low.
    let low = [ramp(16, 1000), ramp(16, 1000), ramp(16, 1000)];
    assert_eq!(
        err(vcgt_table(3, 16, 2, &low, false)),
        "invalid table values"
    );
}

#[test]
fn malformed_profiles_never_panic() {
    // Deterministic byte flips and truncations of valid profiles must produce an error or a
    // result, never a panic.
    let r = ramp(16, 65535);
    let vcgt = vcgt_table(3, 16, 2, &[r.clone(), r.clone(), r], false);
    let table: Vec<u16> = (0..=16u32).map(|i| (i * 4095) as u16).collect();
    let bases = [
        ProfileBuilder::new()
            .matrix_trc(curv_table(&table))
            .tag(b"vcgt", vcgt)
            .build(),
        matrix_profile(srgb_para()),
        matrix_profile(curv_gamma(2.2)),
    ];
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for base in &bases {
        for len in (0..base.len()).step_by(7) {
            let _ = IccImageDescription::from_icc_data(base[..len].to_vec(), true);
        }
        for _ in 0..300 {
            let mut bytes = base.clone();
            for _ in 0..1 + next() % 4 {
                let at = (next() % bytes.len() as u64) as usize;
                bytes[at] = next() as u8;
            }
            let _ = IccImageDescription::from_icc_data(bytes, true);
        }
    }
}
