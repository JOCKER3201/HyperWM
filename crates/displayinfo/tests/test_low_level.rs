// HyperWM test (upstream checks the low-level API
// through the di-edid-decode tool and edid-decode, which are not ported):
// exercises the EDID, CTA-861, DisplayID v2, DMT and table APIs on the
// upstream test data and on small hand-made DisplayID v2 sections.

use std::path::PathBuf;

use hyperwm_displayinfo::Error;
use hyperwm_displayinfo::cta::{self, DataBlockTag, VideoFormatSyncPolarity};
use hyperwm_displayinfo::displayid2::{DataBlockTag as Displayid2DataBlockTag, Displayid2};
use hyperwm_displayinfo::dmt::DMT_TIMINGS;
use hyperwm_displayinfo::edid::{
    DetailedTimingDefSignalType, DisplayDescriptorTag, Edid, StandardTiming,
    StandardTimingAspectRatio,
};
use hyperwm_displayinfo::info::Info;
use hyperwm_displayinfo::log::Logger;
use hyperwm_displayinfo::memory_stream::MemoryStream;

fn read(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(format!("{name}.edid"));
    std::fs::read(path).unwrap()
}

#[test]
fn vendor_product_and_timing() {
    let info = Info::parse_edid(&read("dell-2408wfp-dp")).unwrap();
    assert_eq!(info.get_failure_msg(), None);

    let edid = info.get_edid();
    assert_eq!(edid.get_version(), 1);
    let vp = edid.get_vendor_product();
    assert_eq!(&vp.manufacturer, b"DEL");
    assert_eq!(vp.product, 41003);
    assert_eq!(vp.manufacture_week, 47);
    assert_eq!(vp.manufacture_year, 2008);

    let dtd = &edid.get_detailed_timing_defs()[0];
    assert_eq!(dtd.pixel_clock_hz, 154_000_000);
    assert_eq!((dtd.horiz_video, dtd.vert_video), (1920, 1200));
    assert_eq!(
        dtd.signal_type,
        DetailedTimingDefSignalType::DIGITAL_SEPARATE
    );
    assert!(dtd.digital_separate.is_some());
    assert!(dtd.analog_composite.is_none());
}

#[test]
fn failure_messages() {
    let info = Info::parse_edid(&read("samsung-q800t-hdmi2.0")).unwrap();
    assert_eq!(
        info.get_failure_msg(),
        Some(
            "Block 1, CTA-861 Extension Block:\n  \
             Colorimetry Data Block: Reserved bits MD0-MD3 must be 0.\n  \
             Vendor-Specific Video Data Block (HDR10+), OUI 90-84-8B: \
             Peak luminance index 0 is reserved.\n"
        )
    );
}

#[test]
fn cta_data_blocks() {
    let info = Info::parse_edid(&read("samsung-q800t-hdmi2.0")).unwrap();
    let ext = &info.get_edid().get_extensions()[0];
    let cta = ext.get_cta().expect("CTA-861 extension");
    assert!(ext.get_displayid().is_none());
    assert_eq!(cta.get_revision(), 3);
    assert!(cta.get_flags().it_underscan);

    for block in cta.get_data_blocks() {
        // The getters hand out a payload exactly for the tag they belong to.
        match block.get_tag() {
            DataBlockTag::VIDEO => assert!(block.get_video().is_some()),
            DataBlockTag::AUDIO => assert!(block.get_audio().is_some()),
            DataBlockTag::VENDOR_HDMI => assert!(block.get_vendor_hdmi().is_some()),
            DataBlockTag::COLORIMETRY => assert!(block.get_colorimetry().is_some()),
            DataBlockTag::HDR10PLUS => assert!(block.get_hdr10plus().is_some()),
            _ => {}
        }
    }
}

#[test]
fn display_descriptors() {
    let info = Info::parse_edid(&read("acer-p1276")).unwrap();
    let names: Vec<_> = info
        .get_edid()
        .get_display_descriptors()
        .iter()
        .filter(|d| d.get_tag() == DisplayDescriptorTag::PRODUCT_NAME)
        .map(|d| d.get_string().unwrap())
        .collect();
    assert_eq!(names, [b"P1276".as_slice()]);
    assert_eq!(info.get_model().as_deref(), Some("P1276"));
}

#[test]
fn standard_timing_dmt_lookup() {
    let t = StandardTiming {
        horiz_video: 1024,
        aspect_ratio: StandardTimingAspectRatio::RATIO_4_3,
        refresh_rate_hz: 60,
    };
    assert_eq!(t.get_vert_video(), 768);
    let dmt = t.get_dmt().expect("DMT 1024x768@60");
    assert_eq!(dmt.dmt_id, 0x10);
    assert_eq!(dmt.pixel_clock_hz, 65_000_000);

    let none = StandardTiming {
        refresh_rate_hz: 61,
        ..t
    };
    assert!(none.get_dmt().is_none());
}

#[test]
fn dmt_table_ids_are_unique() {
    assert_eq!(DMT_TIMINGS.len(), 86);
    let mut ids: Vec<u8> = DMT_TIMINGS.iter().map(|t| t.dmt_id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 86);
}

#[test]
fn vic_tables() {
    let f = cta::video_format_from_vic(16).expect("VIC 16");
    assert_eq!((f.h_active, f.v_active), (1920, 1080));
    assert_eq!(f.pixel_clock_hz, 148_500_000);
    assert!(!f.interlaced);
    assert_eq!(f.h_sync_polarity, VideoFormatSyncPolarity::POSITIVE);

    assert!(cta::video_format_from_vic(0).is_none());
    assert!(cta::video_format_from_vic(220).is_none());
    assert!(cta::video_format_from_vic(255).is_none());

    let h = cta::hdmi_video_format_from_hdmi_vic(1).expect("HDMI VIC 1");
    assert_eq!((h.h_active, h.v_active), (3840, 2160));
    assert!(cta::hdmi_video_format_from_hdmi_vic(5).is_none());
}

#[test]
fn rejects_invalid_data() {
    let good = read("qemu");
    let mut m = MemoryStream::open();

    assert_eq!(
        Edid::parse(&good[..127], &mut m).unwrap_err(),
        Error::Invalid
    );

    let mut bad_header = good.clone();
    bad_header[1] = 0;
    assert_eq!(
        Edid::parse(&bad_header, &mut m).unwrap_err(),
        Error::Invalid
    );

    let mut bad_sum = good.clone();
    bad_sum[0x7F] = bad_sum[0x7F].wrapping_add(1);
    assert_eq!(Edid::parse(&bad_sum, &mut m).unwrap_err(), Error::Invalid);

    // EDID version 2 is not supported; fix the checksum up to get that far.
    let mut v2 = good.clone();
    v2[0x12] = 2;
    v2[0x7F] = v2[0x7F].wrapping_sub(1);
    assert_eq!(Edid::parse(&v2, &mut m).unwrap_err(), Error::NotSupported);
    assert_eq!(Info::parse_edid(&v2).unwrap_err(), Error::NotSupported);
}

#[test]
fn displayid2_cta_data_blocks() {
    // An OLED laptop panel that declares its HDR static metadata and its
    // colorimetry only in the CTA-861 data block of its DisplayID v2 extension.
    let info = Info::parse_edid(&read("asus-ux3405")).unwrap();
    let ext = &info.get_edid().get_extensions()[0];
    assert!(ext.get_cta().is_none());
    assert!(ext.get_displayid().is_none());
    let displayid2 = ext.get_displayid2().expect("DisplayID v2 extension");

    let tags: Vec<_> = displayid2
        .get_data_blocks()
        .iter()
        .map(|block| block.get_tag())
        .collect();
    assert_eq!(
        tags,
        [
            Displayid2DataBlockTag::PRODUCT_ID,
            Displayid2DataBlockTag::DISPLAY_PARAMS,
            Displayid2DataBlockTag::DISPLAY_INTERFACE_FEATURES,
            Displayid2DataBlockTag::TYPE_VII_TIMING,
            Displayid2DataBlockTag::CTA861,
        ]
    );
    for block in &displayid2.get_data_blocks()[..4] {
        assert!(block.get_cta_data_blocks().is_none());
    }

    // The AMD vendor-specific data block in front of them is skipped.
    let cta_blocks = displayid2.get_data_blocks()[4]
        .get_cta_data_blocks()
        .expect("CTA data blocks");
    let cta_tags: Vec<_> = cta_blocks.iter().map(|block| block.get_tag()).collect();
    assert_eq!(
        cta_tags,
        [DataBlockTag::COLORIMETRY, DataBlockTag::HDR_STATIC_METADATA]
    );

    let colorimetry = cta_blocks[0].get_colorimetry().expect("colorimetry");
    assert!(colorimetry.bt2020_rgb);
    assert!(!colorimetry.bt2020_ycc);

    let hdr = cta_blocks[1]
        .get_hdr_static_metadata()
        .expect("HDR static metadata");
    assert!(hdr.eotfs.traditional_sdr);
    assert!(hdr.eotfs.pq);
    assert!(!hdr.eotfs.hlg);
    assert!(hdr.descriptors.type1);
    assert!((hdr.desired_content_max_luminance - 616.884_34).abs() < 1e-3);
    assert!((hdr.desired_content_max_frame_avg_luminance - 400.0).abs() < 1e-3);

    // The high-level API finds them there.
    assert!(info.get_hdr_static_metadata().pq);
    assert!(info.get_supported_signal_colorimetry().bt2020_rgb);
}

/// A DisplayID v2 section (version 2.0, generic display, no extensions) around
/// `data_blocks`, which include any padding, with its checksum.
fn displayid2_section(data_blocks: &[u8]) -> Vec<u8> {
    let mut section = vec![0x20, u8::try_from(data_blocks.len()).unwrap(), 0x02, 0x00];
    section.extend_from_slice(data_blocks);
    let sum = section.iter().fold(0u8, |sum, &b| sum.wrapping_add(b));
    section.push(sum.wrapping_neg());
    section
}

/// Parses `section` and returns it with the failures logged on the way.
fn parse_displayid2(section: &[u8]) -> (Displayid2, String) {
    let mut m = MemoryStream::open();
    let displayid2 = {
        let mut logger = Logger::new(&mut m, "Block 1");
        Displayid2::parse(section, &mut logger).unwrap()
    };
    (displayid2, m.close())
}

#[test]
fn displayid2_cta_data_block_overrunning_its_container() {
    // A CTA-861 data block whose only CTA data block (extended tag, 5 bytes)
    // has 1 byte left: the overrun is logged and the CTA data blocks end there.
    let section = displayid2_section(&[0x81, 0x00, 0x02, 0xE5, 0x05, 0x00, 0x00, 0x00]);
    let (displayid2, failures) = parse_displayid2(&section);

    assert_eq!(displayid2.get_data_blocks().len(), 1);
    assert_eq!(
        displayid2.get_data_blocks()[0].get_cta_data_blocks(),
        Some(&[][..])
    );
    assert_eq!(
        failures,
        "Block 1:\n  CTA data block size (5) exceeds number of remaining bytes (1)\n"
    );
}

#[test]
fn displayid2_vendor_specific_and_unknown_data_blocks_are_skipped() {
    // A vendor-specific data block (0x7E) is skipped without a word, an
    // unknown one (0x30) with a failure.
    let section = displayid2_section(&[0x7E, 0x00, 0x01, 0xAA, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00]);
    let (displayid2, failures) = parse_displayid2(&section);

    assert!(displayid2.get_data_blocks().is_empty());
    assert_eq!(
        failures,
        "Block 1:\n  Unknown DisplayID v2 Data Block (0x30, length 0)\n"
    );
}

#[test]
fn displayid2_cta_data_blocks_have_no_edid_flags() {
    // A video capability data block that says IT formats are always
    // underscanned. In an EDID CTA extension the header flags would contradict
    // it; in DisplayID v2 there are no such flags to check against.
    let section = displayid2_section(&[0x81, 0x00, 0x03, 0xE2, 0x00, 0x48, 0x00, 0x00, 0x00]);
    let (displayid2, failures) = parse_displayid2(&section);

    let cta_blocks = displayid2.get_data_blocks()[0]
        .get_cta_data_blocks()
        .expect("CTA data blocks");
    assert_eq!(cta_blocks.len(), 1);
    assert_eq!(cta_blocks[0].get_tag(), DataBlockTag::VIDEO_CAP);
    assert!(cta_blocks[0].get_video_cap().is_some());
    assert_eq!(failures, "");
}
