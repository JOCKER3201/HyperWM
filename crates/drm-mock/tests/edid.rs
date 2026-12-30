//! EDIDs from `edid::build`, parsed back by hyperwm-displayinfo; expected
//! values follow VESA E-EDID 1.4, CVT 1.2 and CTA-861 (luminance coding
//! `50 * 2^(CV / 32)` and `max * (CV / 255)^2 / 100`).

use hyperwm_displayinfo::edid::DisplayDescriptorTag;
use hyperwm_displayinfo::info::Info;
use hyperwm_drm_mock::edid::{self, EdidSpec};
use hyperwm_drm_mock::{MockDrmConfig, cvt_rb_mode};

fn hdr_spec() -> EdidSpec {
    EdidSpec {
        manufacturer: "HWM".into(),
        product_code: 0x2710,
        serial: 0x1234_5678,
        name: "Mock HDR DP".into(),
        serial_string: "MOCK0002".into(),
        width_mm: 597,
        height_mm: 336,
        timings: vec![
            (2560, 1440, 144_000),
            (1920, 1080, 60_000),
            (1280, 720, 60_000),
            (1024, 768, 60_000),
        ],
        vrr_range: Some((48, 144)),
        hdr: Some((600.0, 400.0, 0.05)),
        bt2020: true,
        chromaticity: edid::BT2020_CHROMATICITY,
    }
}

#[test]
fn blocks_are_checksummed() {
    let data = edid::build(&hdr_spec());
    assert_eq!(data.len(), 256);
    assert_eq!(
        &data[..8],
        &[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]
    );
    for block in data.chunks(128) {
        assert_eq!(block.iter().fold(0u8, |a, b| a.wrapping_add(*b)), 0);
    }
    // One extension block, a CTA-861 revision 3 block.
    assert_eq!(data[126], 1);
    assert_eq!((data[128], data[129]), (0x02, 3));
    let plain = edid::build(&EdidSpec {
        manufacturer: "ABC".into(),
        timings: vec![(1920, 1080, 60_000)],
        ..Default::default()
    });
    assert_eq!(plain.len(), 128);
    assert_eq!(plain[126], 0);
}

#[test]
fn the_base_block_parses() {
    let info = Info::parse_edid(&edid::build(&hdr_spec())).unwrap();
    assert_eq!(info.get_failure_msg(), None);
    let edid = info.get_edid();
    assert_eq!((edid.get_version(), edid.get_revision()), (1, 4));
    let vp = edid.get_vendor_product();
    assert_eq!(&vp.manufacturer, b"HWM");
    assert_eq!(vp.product, 0x2710);
    assert_eq!(vp.serial, 0x1234_5678);
    assert_eq!(vp.manufacture_year, 2024);
    assert_eq!(info.get_model().as_deref(), Some("Mock HDR DP"));
    assert_eq!(info.get_serial().as_deref(), Some("MOCK0002"));
    let size = edid.get_screen_size();
    assert_eq!((size.width_cm, size.height_cm), (60, 34));
    assert_eq!(edid.get_basic_gamma(), 2.2);
    let digital = edid.get_video_input_digital().unwrap();
    assert_eq!(digital.color_bit_depth, 10);
    let misc = edid.get_misc_features();
    assert!(misc.preferred_timing_is_native && misc.continuous_freq && !misc.srgb_is_primary);
    // Chromaticity in 10-bit precision.
    let c = edid.get_chromaticity_coords();
    for (got, want) in [
        (c.red_x, 0.708),
        (c.red_y, 0.292),
        (c.green_x, 0.170),
        (c.green_y, 0.797),
        (c.blue_x, 0.131),
        (c.blue_y, 0.046),
        (c.white_x, 0.3127),
        (c.white_y, 0.3290),
    ] {
        assert!((got as f64 - want).abs() <= 1.0 / 1024.0, "{got} vs {want}");
    }
}

#[test]
fn detailed_timings_are_cvt_reduced_blanking() {
    let info = Info::parse_edid(&edid::build(&hdr_spec())).unwrap();
    let dtds = info.get_edid().get_detailed_timing_defs();
    // The preferred timing; 1920x1080 is the second descriptor slot after
    // the range limits, name and serial: it goes to the CTA block.
    let first = &dtds[0];
    // CVT-RB 2560x1440@144: 160 pixels blanking (48 front porch, 32 sync),
    // 103 lines blanking (3 front porch, 5 sync for 16:9), 604.25 MHz.
    assert_eq!(
        (
            first.horiz_video,
            first.horiz_blank,
            first.horiz_front_porch,
            first.horiz_sync_pulse
        ),
        (2560, 160, 48, 32)
    );
    assert_eq!(
        (
            first.vert_video,
            first.vert_blank,
            first.vert_front_porch,
            first.vert_sync_pulse
        ),
        (1440, 103, 3, 5)
    );
    assert_eq!(first.pixel_clock_hz, 604_250_000);
    assert_eq!((first.horiz_image_mm, first.vert_image_mm), (597, 336));
    assert_eq!(dtds.len(), 1);
    let cta = info.get_edid().get_extensions()[0].get_cta().unwrap();
    let extra = cta.get_detailed_timing_defs();
    assert_eq!(extra.len(), 3);
    // CVT-RB 1920x1080@60: 138.5 MHz, 2080x1111.
    assert_eq!(
        (
            extra[0].horiz_video,
            extra[0].vert_video,
            extra[0].pixel_clock_hz
        ),
        (1920, 1080, 138_500_000)
    );
    assert_eq!((extra[0].horiz_blank, extra[0].vert_blank), (160, 31));
    // 1024x768 (4:3): vsync 4 lines.
    assert_eq!(extra[2].vert_sync_pulse, 4);
    // The mode list of a config and its EDID agree.
    let mode = cvt_rb_mode(2560, 1440, 144);
    assert_eq!(mode.clock as i64 * 1000, first.pixel_clock_hz as i64);
    assert_eq!(
        (mode.htotal as i32, mode.vtotal as i32),
        (
            first.horiz_video + first.horiz_blank,
            first.vert_video + first.vert_blank
        )
    );
}

#[test]
fn range_limits_and_names() {
    let info = Info::parse_edid(&edid::build(&hdr_spec())).unwrap();
    let descriptors = info.get_edid().get_display_descriptors();
    let range = descriptors
        .iter()
        .find_map(|d| d.get_range_limits())
        .unwrap();
    assert_eq!((range.min_vert_rate_hz, range.max_vert_rate_hz), (48, 144));
    // 604.25 MHz rounded up to 10 MHz units.
    assert_eq!(range.max_pixel_clock_hz, 610_000_000);
    assert!(
        descriptors
            .iter()
            .any(|d| d.get_tag() == DisplayDescriptorTag::PRODUCT_NAME)
    );
    assert!(
        descriptors
            .iter()
            .any(|d| d.get_tag() == DisplayDescriptorTag::PRODUCT_SERIAL)
    );
}

#[test]
fn hdr_static_metadata_and_colorimetry() {
    let info = Info::parse_edid(&edid::build(&hdr_spec())).unwrap();
    let hdr = info.get_hdr_static_metadata();
    assert!(hdr.traditional_sdr && hdr.pq && !hdr.hlg);
    // CV = round(32 * log2(600 / 50)) = 115; round(32 * log2(400 / 50)) = 96;
    // round(255 * sqrt(0.05 * 100 / 600)) = 23.
    let max = 50.0 * 2f64.powf(115.0 / 32.0);
    let avg = 50.0 * 2f64.powf(96.0 / 32.0);
    let min = max * (23.0f64 / 255.0).powi(2) / 100.0;
    assert!((hdr.desired_content_max_luminance as f64 - max).abs() < 0.01);
    assert!((hdr.desired_content_max_frame_avg_luminance as f64 - avg).abs() < 0.01);
    assert!((hdr.desired_content_min_luminance as f64 - min).abs() < 0.0001);
    assert_eq!(
        (
            edid::cta_max_luminance_code(600.0),
            edid::cta_max_luminance_code(400.0)
        ),
        (115, 96)
    );
    assert_eq!(edid::cta_min_luminance_code(0.05, 600.0), 23);
    let colorimetry = info.get_supported_signal_colorimetry();
    assert!(colorimetry.bt2020_rgb && colorimetry.bt2020_ycc);
    let primaries = info.get_default_color_primaries();
    assert!(primaries.has_primaries);
    assert!((primaries.primary[0].x - 0.708).abs() < 0.001);
}

#[test]
fn srgb_monitors_say_so() {
    let data = edid::build(&EdidSpec {
        manufacturer: "ABC".into(),
        chromaticity: edid::SRGB_CHROMATICITY,
        timings: vec![(1920, 1080, 60_000)],
        ..Default::default()
    });
    let info = Info::parse_edid(&data).unwrap();
    assert_eq!(info.get_failure_msg(), None);
    assert!(info.get_edid().get_misc_features().srgb_is_primary);
    assert_eq!(
        info.get_edid()
            .get_video_input_digital()
            .unwrap()
            .color_bit_depth,
        8
    );
}

#[test]
fn the_preset_edids_parse() {
    for config in [MockDrmConfig::single_output(), MockDrmConfig::dual_output()] {
        for connector in &config.connectors {
            let info = Info::parse_edid(connector.edid.as_ref().unwrap()).unwrap();
            assert_eq!(info.get_failure_msg(), None);
            let dtd = &info.get_edid().get_detailed_timing_defs()[0];
            assert_eq!(
                (dtd.horiz_video as u16, dtd.vert_video as u16),
                (connector.modes[0].hdisplay, connector.modes[0].vdisplay)
            );
        }
    }
}
