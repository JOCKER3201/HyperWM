// Ported from libdisplay-info 0.3.0 (MIT):
//   info.c
//   include/info.h
//   include/libdisplay-info/info.h
// with the search for CTA data blocks in DisplayID v2 extensions of
// libdisplay-info 0.4.0 (upstream commits 73ab82d6 "info: don't use di_ prefix
// for static helpers" and 73ec53d8 "info: search CTA blocks in DisplayID v2
// extensions"), which finds the HDR static metadata and the colorimetry of
// displays that declare them only there, such as OLED laptop panels.
// See LICENSES/libdisplay-info-MIT.txt.
//
// High-level API: make, model, serial, HDR static metadata, color primaries
// and supported signal colorimetry.
//
// PORT: `pnp_id_table()` is the runtime lookup in [`crate::pnp`] (the table is
// never bundled); the strings are returned as `String`s instead of
// `malloc`ed `char *`.

use std::fmt::Write as _;

use crate::Error;
use crate::cta::{DataBlock, DataBlockTag};
use crate::displayid::{DataBlockTag as DisplayidDataBlockTag, DisplayParams, Displayid};
use crate::displayid2::Displayid2;
use crate::edid::{DisplayDescriptorTag, Edid, ExtTag};
use crate::memory_stream::MemoryStream;
use crate::pnp::{PnpIds, system_pnp_ids};

/// `struct di_hdr_static_metadata`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HdrStaticMetadata {
    pub desired_content_max_luminance: f32,
    pub desired_content_max_frame_avg_luminance: f32,
    pub desired_content_min_luminance: f32,
    pub type1: bool,
    pub traditional_sdr: bool,
    pub traditional_hdr: bool,
    pub pq: bool,
    pub hlg: bool,
}

/// `struct di_chromaticity_cie1931`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ChromaticityCie1931 {
    pub x: f32,
    pub y: f32,
}

/// `struct di_color_primaries`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColorPrimaries {
    pub has_primaries: bool,
    pub has_default_white_point: bool,
    /// Red, green and blue.
    pub primary: [ChromaticityCie1931; 3],
    pub default_white: ChromaticityCie1931,
}

/// `struct di_supported_signal_colorimetry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SupportedSignalColorimetry {
    pub bt2020_cycc: bool,
    pub bt2020_ycc: bool,
    pub bt2020_rgb: bool,
    pub st2113_rgb: bool,
    pub ictcp: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Derived {
    hdr_static_metadata: HdrStaticMetadata,
    color_primaries: ColorPrimaries,
    supported_signal_colorimetry: SupportedSignalColorimetry,
}

/// The high-level view of a display (`struct di_info`).
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    edid: Edid,
    failure_msg: Option<String>,
    derived: Derived,
}

fn cta_data_block_allowed_multiple(tag: DataBlockTag) -> bool {
    !matches!(
        tag,
        DataBlockTag::SPEAKER_ALLOC
            | DataBlockTag::VESA_DISPLAY_TRANSFER_CHARACTERISTIC
            | DataBlockTag::VIDEO_CAP
            | DataBlockTag::VESA_DISPLAY_DEVICE
            | DataBlockTag::COLORIMETRY
            | DataBlockTag::HDR_STATIC_METADATA
            | DataBlockTag::VIDEO_FORMAT_PREF
            | DataBlockTag::YCBCR420_CAP_MAP
            | DataBlockTag::HDMI_AUDIO
            | DataBlockTag::ROOM_CONFIG
            | DataBlockTag::HDMI_EDID_EXT_OVERRIDE
            | DataBlockTag::HDMI_SINK_CAP
    )
}

fn find_cta_data_block(blocks: &[DataBlock], tag: DataBlockTag) -> Option<&DataBlock> {
    blocks.iter().find(|block| block.get_tag() == tag)
}

fn displayid2_get_cta_data_block(displayid2: &Displayid2, tag: DataBlockTag) -> Option<&DataBlock> {
    displayid2
        .get_data_blocks()
        .iter()
        .filter_map(|data_block| data_block.get_cta_data_blocks())
        .find_map(|cta_data_blocks| find_cta_data_block(cta_data_blocks, tag))
}

fn edid_get_cta_data_block(edid: &Edid, tag: DataBlockTag) -> Option<&DataBlock> {
    // Here we do not handle blocks that are allowed to occur in multiple
    // instances.
    assert!(!cta_data_block_allowed_multiple(tag));

    edid.get_extensions()
        .iter()
        .find_map(|ext| match ext.get_tag() {
            ExtTag::CEA => ext
                .get_cta()
                .and_then(|cta| find_cta_data_block(cta.get_data_blocks(), tag)),
            ExtTag::DISPLAYID => ext
                .get_displayid2()
                .and_then(|displayid2| displayid2_get_cta_data_block(displayid2, tag)),
            _ => None, // Ignore
        })
}

fn derive_edid_hdr_static_metadata(edid: &Edid, hsm: &mut HdrStaticMetadata) {
    // If an EDID has no CTA HDR static metadata block, it is an SDR display.
    hsm.traditional_sdr = true;

    let Some(block) = edid_get_cta_data_block(edid, DataBlockTag::HDR_STATIC_METADATA) else {
        return;
    };
    let cta_hsm = block
        .get_hdr_static_metadata()
        .expect("HDR static metadata block without payload");

    hsm.desired_content_max_luminance = cta_hsm.desired_content_max_luminance;
    hsm.desired_content_max_frame_avg_luminance = cta_hsm.desired_content_max_frame_avg_luminance;
    hsm.desired_content_min_luminance = cta_hsm.desired_content_min_luminance;
    hsm.type1 = cta_hsm.descriptors.type1;
    hsm.traditional_sdr = cta_hsm.eotfs.traditional_sdr;
    hsm.traditional_hdr = cta_hsm.eotfs.traditional_hdr;
    hsm.pq = cta_hsm.eotfs.pq;
    hsm.hlg = cta_hsm.eotfs.hlg;
}

fn derive_edid_color_primaries(edid: &Edid, cc: &mut ColorPrimaries) {
    let misc = edid.get_misc_features();
    if misc.srgb_is_primary {
        // sRGB (BT.709) primaries and the D65 white point
        cc.primary[0].x = 0.640;
        cc.primary[0].y = 0.330;
        cc.primary[1].x = 0.300;
        cc.primary[1].y = 0.600;
        cc.primary[2].x = 0.150;
        cc.primary[2].y = 0.060;
        cc.has_primaries = true;
        cc.default_white.x = 0.3127;
        cc.default_white.y = 0.3290;
        cc.has_default_white_point = true;
        return;
    }

    let cm = edid.get_chromaticity_coords();
    if cm.red_x > 0.0
        && cm.red_y > 0.0
        && cm.green_x > 0.0
        && cm.green_y > 0.0
        && cm.blue_x > 0.0
        && cm.blue_y > 0.0
    {
        cc.primary[0].x = cm.red_x;
        cc.primary[0].y = cm.red_y;
        cc.primary[1].x = cm.green_x;
        cc.primary[1].y = cm.green_y;
        cc.primary[2].x = cm.blue_x;
        cc.primary[2].y = cm.blue_y;
        cc.has_primaries = true;
    }

    if cm.white_x > 0.0 && cm.white_y > 0.0 {
        cc.default_white.x = cm.white_x;
        cc.default_white.y = cm.white_y;
        cc.has_default_white_point = true;
    }
}

fn derive_edid_supported_signal_colorimetry(edid: &Edid, ssc: &mut SupportedSignalColorimetry) {
    let Some(block) = edid_get_cta_data_block(edid, DataBlockTag::COLORIMETRY) else {
        return;
    };
    let cm = block
        .get_colorimetry()
        .expect("colorimetry block without payload");

    ssc.bt2020_cycc = cm.bt2020_cycc;
    ssc.bt2020_ycc = cm.bt2020_ycc;
    ssc.bt2020_rgb = cm.bt2020_rgb;
    ssc.st2113_rgb = cm.st2113_rgb;
    ssc.ictcp = cm.ictcp;
}

fn encode_ascii_byte(out: &mut String, c: u8) {
    if !(0x20..0x7f).contains(&c) {
        let _ = write!(out, "\\x{:02x}", c);
    } else {
        out.push(char::from(c));
    }
}

fn encode_ascii_string(out: &mut String, s: &[u8]) {
    for &c in s {
        encode_ascii_byte(out, c);
    }
}

impl Info {
    /// `di_info_parse_edid()`.
    pub fn parse_edid(data: &[u8]) -> Result<Self, Error> {
        let mut failure_msg = MemoryStream::open();
        let edid = Edid::parse(data, &mut failure_msg)?;

        let failure_msg_str = failure_msg.close();
        let failure_msg = if failure_msg_str.is_empty() {
            None
        } else {
            Some(failure_msg_str)
        };

        let mut derived = Derived::default();
        derive_edid_hdr_static_metadata(&edid, &mut derived.hdr_static_metadata);
        derive_edid_color_primaries(&edid, &mut derived.color_primaries);
        derive_edid_supported_signal_colorimetry(&edid, &mut derived.supported_signal_colorimetry);

        Ok(Self {
            edid,
            failure_msg,
            derived,
        })
    }

    /// `di_info_get_edid()`.
    pub fn get_edid(&self) -> &Edid {
        &self.edid
    }

    /// `di_info_get_failure_msg()`: `None` if the EDID parsed without
    /// failures.
    pub fn get_failure_msg(&self) -> Option<&str> {
        self.failure_msg.as_deref()
    }

    /// `di_info_get_make()`, with the PNP IDs of the running system.
    pub fn get_make(&self) -> Option<String> {
        self.get_make_with(system_pnp_ids())
    }

    /// `di_info_get_make()`, with an explicit PNP ID table.
    pub fn get_make_with(&self, pnp_ids: &PnpIds) -> Option<String> {
        let mut out = String::new();

        let evp = self.edid.get_vendor_product();
        let pnp_id = evp.manufacturer;

        if let Some(manuf) = pnp_ids.lookup(&pnp_id) {
            encode_ascii_string(&mut out, manuf.as_bytes());
            return Some(out);
        }

        out.push_str("PNP(");
        encode_ascii_string(&mut out, &pnp_id);
        out.push(')');
        Some(out)
    }

    /// `di_info_get_model()`.
    pub fn get_model(&self) -> Option<String> {
        let mut out = String::new();

        for desc in self.edid.get_display_descriptors() {
            if desc.get_tag() != DisplayDescriptorTag::PRODUCT_NAME {
                continue;
            }

            let str = desc.get_string().unwrap_or_default();
            if str.is_empty() {
                continue;
            }

            encode_ascii_string(&mut out, str);
            return Some(out);
        }

        let evp = self.edid.get_vendor_product();
        let _ = write!(out, "0x{:04X}", evp.product);
        Some(out)
    }

    /// `di_info_get_serial()`: `None` if the display has no serial number.
    pub fn get_serial(&self) -> Option<String> {
        let mut out = String::new();

        for desc in self.edid.get_display_descriptors() {
            if desc.get_tag() != DisplayDescriptorTag::PRODUCT_SERIAL {
                continue;
            }

            let str = desc.get_string().unwrap_or_default();
            if str.is_empty() {
                continue;
            }

            encode_ascii_string(&mut out, str);
            return Some(out);
        }

        let evp = self.edid.get_vendor_product();
        if evp.serial != 0 {
            let _ = write!(out, "0x{:08X}", evp.serial);
            return Some(out);
        }

        None
    }

    /// `di_info_get_hdr_static_metadata()`.
    pub fn get_hdr_static_metadata(&self) -> &HdrStaticMetadata {
        &self.derived.hdr_static_metadata
    }

    /// `di_info_get_default_color_primaries()`.
    pub fn get_default_color_primaries(&self) -> &ColorPrimaries {
        &self.derived.color_primaries
    }

    /// `di_info_get_supported_signal_colorimetry()`.
    pub fn get_supported_signal_colorimetry(&self) -> &SupportedSignalColorimetry {
        &self.derived.supported_signal_colorimetry
    }

    /// `di_info_get_default_gamma()`.
    pub fn get_default_gamma(&self) -> f32 {
        let edid = &self.edid;

        if let Some(did) = edid_get_displayid(edid)
            && let Some(did_params) = displayid_get_display_params(did)
        {
            return did_params.gamma;
        }

        let misc = edid.get_misc_features();
        if misc.srgb_is_primary {
            return 2.2;
        }

        edid.get_basic_gamma()
    }
}

fn edid_get_displayid(edid: &Edid) -> Option<&Displayid> {
    for ext in edid.get_extensions() {
        if ext.get_tag() == ExtTag::DISPLAYID {
            // PORT: like upstream, only the first DisplayID extension block is
            // considered, even when it is not a DisplayID 1 section.
            return ext.get_displayid();
        }
    }

    None
}

fn displayid_get_display_params(did: &Displayid) -> Option<&DisplayParams> {
    for block in did.get_data_blocks() {
        if block.get_tag() == DisplayidDataBlockTag::DISPLAY_PARAMS {
            return block.get_display_params();
        }
    }

    None
}
