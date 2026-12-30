// Ported from libdisplay-info 0.3.0 (MIT):
//   edid.c
//   include/edid.h
//   include/libdisplay-info/edid.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// Low-level EDID API.
//
// PORT: the NULL-terminated pointer arrays of upstream are `Vec`s, the "priv"
// structs that carry the storage behind the public structs are merged into
// them, and pointers that may be NULL are `Option`s.

use crate::Error;
use crate::bits::{get_bit_range, has_bit, range_i32};
use crate::cta::Cta;
use crate::displayid::Displayid;
use crate::displayid2::Displayid2;
use crate::dmt::{DMT_TIMINGS, DmtTiming};
use crate::log::Logger;
use crate::memory_stream::MemoryStream;

pub const EDID_MAX_BLOCK_COUNT: usize = 256;
pub const EDID_MAX_STANDARD_TIMING_COUNT: usize = 8;
pub const EDID_BYTE_DESCRIPTOR_COUNT: usize = 4;
pub const EDID_BYTE_DESCRIPTOR_SIZE: usize = 18;
pub const EDID_MAX_DESCRIPTOR_STANDARD_TIMING_COUNT: usize = 6;
pub const EDID_MAX_DESCRIPTOR_COLOR_POINT_COUNT: usize = 2;
pub const EDID_MAX_DESCRIPTOR_ESTABLISHED_TIMING_III_COUNT: usize = 44;
pub const EDID_MAX_DESCRIPTOR_CVT_TIMING_CODES_COUNT: usize = 4;

const EDID_BLOCK_SIZE: usize = 128;
const EDID_STANDARD_TIMING_SIZE: usize = 2;
const EDID_CVT_TIMING_CODE_SIZE: usize = 3;

/// The EDID header.
const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];

/// Vendor and product identification (`struct di_edid_vendor_product`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VendorProduct {
    /// Three-letter PNP manufacturer ID.
    pub manufacturer: [u8; 3],
    pub product: u16,
    /// Zero if unset.
    pub serial: u32,
    /// Zero if unset.
    pub manufacture_week: i32,
    /// Zero if unset.
    pub manufacture_year: i32,
    /// Zero if unset.
    pub model_year: i32,
}

open_enum! {
    /// `enum di_edid_video_input_analog_signal_level_std`.
    pub struct VideoInputAnalogSignalLevelStd {
        LEVEL_0 = 0x00,
        LEVEL_1 = 0x01,
        LEVEL_2 = 0x02,
        LEVEL_3 = 0x03,
    }
}

open_enum! {
    /// `enum di_edid_video_input_analog_video_setup`.
    pub struct VideoInputAnalogVideoSetup {
        BLANK_LEVEL_EQ_BLACK = 0,
        BLANK_TO_BLACK_SETUP_PEDESTAL = 1,
    }
}

/// `struct di_edid_video_input_analog`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoInputAnalog {
    pub signal_level_std: VideoInputAnalogSignalLevelStd,
    pub video_setup: VideoInputAnalogVideoSetup,
    pub sync_separate: bool,
    pub sync_composite: bool,
    pub sync_on_green: bool,
    pub sync_serrations: bool,
}

open_enum! {
    /// `enum di_edid_video_input_digital_interface`.
    pub struct VideoInputDigitalInterface {
        UNDEFINED = 0x00,
        DVI = 0x01,
        HDMI_A = 0x02,
        HDMI_B = 0x03,
        MDDI = 0x04,
        DISPLAYPORT = 0x05,
    }
}

/// `struct di_edid_video_input_digital`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoInputDigital {
    /// Set if the display is compatible with VESA DFP 1.x (EDID 1.2 and 1.3).
    pub dfp1: bool,
    /// Zero if undefined (EDID 1.4 and later).
    pub color_bit_depth: i32,
    /// EDID 1.4 and later.
    pub interface: VideoInputDigitalInterface,
}

/// `struct di_edid_screen_size`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScreenSize {
    /// Zero if unset.
    pub width_cm: i32,
    /// Zero if unset.
    pub height_cm: i32,
    /// Zero if unset.
    pub landscape_aspect_ratio: f32,
    /// Zero if unset (the field name keeps upstream's spelling).
    pub portait_aspect_ratio: f32,
}

/// `struct di_edid_dpms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Dpms {
    pub standby: bool,
    pub suspend: bool,
    pub off: bool,
}

open_enum! {
    /// `enum di_edid_display_color_type`.
    pub struct DisplayColorType {
        MONOCHROME = 0x00,
        RGB = 0x01,
        NON_RGB = 0x02,
        UNDEFINED = 0x03,
    }
}

/// `struct di_edid_color_encoding_formats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColorEncodingFormats {
    pub rgb444: bool,
    pub ycrcb444: bool,
    pub ycrcb422: bool,
}

/// `struct di_edid_misc_features`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MiscFeatures {
    pub has_preferred_timing: bool,
    /// EDID 1.3 and earlier.
    pub default_gtf: bool,
    pub srgb_is_primary: bool,
    /// EDID 1.4 and later.
    pub preferred_timing_is_native: bool,
    /// EDID 1.4 and later.
    pub continuous_freq: bool,
}

/// `struct di_edid_chromaticity_coords`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ChromaticityCoords {
    pub red_x: f32,
    pub red_y: f32,
    pub green_x: f32,
    pub green_y: f32,
    pub blue_x: f32,
    pub blue_y: f32,
    pub white_x: f32,
    pub white_y: f32,
}

/// `struct di_edid_established_timings_i_ii`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EstablishedTimingsIIi {
    pub has_720x400_70hz: bool,
    pub has_720x400_88hz: bool,
    pub has_640x480_60hz: bool,
    pub has_640x480_67hz: bool,
    pub has_640x480_72hz: bool,
    pub has_640x480_75hz: bool,
    pub has_800x600_56hz: bool,
    pub has_800x600_60hz: bool,
    pub has_800x600_72hz: bool,
    pub has_800x600_75hz: bool,
    pub has_832x624_75hz: bool,
    pub has_1024x768_87hz_interlaced: bool,
    pub has_1024x768_60hz: bool,
    pub has_1024x768_70hz: bool,
    pub has_1024x768_75hz: bool,
    pub has_1280x1024_75hz: bool,
    pub has_1152x870_75hz: bool,
}

open_enum! {
    /// `enum di_edid_standard_timing_aspect_ratio`.
    pub struct StandardTimingAspectRatio {
        /// 16:10 (EDID 1.3 and later; 1:1 before).
        RATIO_16_10 = 0,
        RATIO_4_3 = 1,
        RATIO_5_4 = 2,
        RATIO_16_9 = 3,
    }
}

/// `struct di_edid_standard_timing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StandardTiming {
    pub horiz_video: i32,
    pub aspect_ratio: StandardTimingAspectRatio,
    pub refresh_rate_hz: i32,
}

impl StandardTiming {
    /// `di_edid_standard_timing_get_vert_video()`.
    pub fn get_vert_video(&self) -> i32 {
        match self.aspect_ratio {
            StandardTimingAspectRatio::RATIO_16_10 => self.horiz_video * 10 / 16,
            StandardTimingAspectRatio::RATIO_4_3 => self.horiz_video * 3 / 4,
            StandardTimingAspectRatio::RATIO_5_4 => self.horiz_video * 4 / 5,
            StandardTimingAspectRatio::RATIO_16_9 => self.horiz_video * 9 / 16,
            _ => unreachable!(), // PORT: upstream abort()s; the value has two bits
        }
    }

    /// `di_edid_standard_timing_get_dmt()`.
    pub fn get_dmt(&self) -> Option<&'static DmtTiming> {
        let vert_video = self.get_vert_video();
        DMT_TIMINGS.iter().find(|dmt| {
            dmt.horiz_video == self.horiz_video
                && dmt.vert_video == vert_video
                && dmt.refresh_rate_hz == self.refresh_rate_hz as f32
                && dmt.edid_std_id != 0
        })
    }
}

open_enum! {
    /// `enum di_edid_detailed_timing_def_stereo`.
    pub struct DetailedTimingDefStereo {
        NONE = 0,
        FIELD_SEQ_RIGHT = 1,
        FIELD_SEQ_LEFT = 2,
        TWO_WAY_INTERLEAVED_RIGHT = 3,
        TWO_WAY_INTERLEAVED_LEFT = 4,
        FOUR_WAY_INTERLEAVED = 5,
        SIDE_BY_SIDE_INTERLEAVED = 6,
    }
}

open_enum! {
    /// `enum di_edid_detailed_timing_def_signal_type`.
    pub struct DetailedTimingDefSignalType {
        ANALOG_COMPOSITE = 0x00,
        BIPOLAR_ANALOG_COMPOSITE = 0x01,
        DIGITAL_COMPOSITE = 0x02,
        DIGITAL_SEPARATE = 0x03,
    }
}

open_enum! {
    /// `enum di_edid_detailed_timing_def_sync_polarity`.
    pub struct DetailedTimingDefSyncPolarity {
        NEGATIVE = 0,
        POSITIVE = 1,
    }
}

/// `struct di_edid_detailed_timing_analog_composite`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DetailedTimingAnalogComposite {
    pub sync_serrations: bool,
    pub sync_on_green: bool,
}

/// `struct di_edid_detailed_timing_bipolar_analog_composite`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DetailedTimingBipolarAnalogComposite {
    pub sync_serrations: bool,
    pub sync_on_green: bool,
}

/// `struct di_edid_detailed_timing_digital_composite`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DetailedTimingDigitalComposite {
    pub sync_serrations: bool,
    pub sync_horiz_polarity: DetailedTimingDefSyncPolarity,
}

/// `struct di_edid_detailed_timing_digital_separate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DetailedTimingDigitalSeparate {
    pub sync_vert_polarity: DetailedTimingDefSyncPolarity,
    pub sync_horiz_polarity: DetailedTimingDefSyncPolarity,
}

/// `struct di_edid_detailed_timing_def`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DetailedTimingDef {
    pub pixel_clock_hz: i32,
    pub horiz_video: i32,
    pub vert_video: i32,
    pub horiz_blank: i32,
    pub vert_blank: i32,
    pub horiz_front_porch: i32,
    pub vert_front_porch: i32,
    pub horiz_sync_pulse: i32,
    pub vert_sync_pulse: i32,
    /// Zero if unset.
    pub horiz_image_mm: i32,
    /// Zero if unset.
    pub vert_image_mm: i32,
    pub horiz_border: i32,
    pub vert_border: i32,
    pub interlaced: bool,
    pub stereo: DetailedTimingDefStereo,
    pub signal_type: DetailedTimingDefSignalType,
    /// Set if the signal type is analog composite.
    pub analog_composite: Option<DetailedTimingAnalogComposite>,
    /// Set if the signal type is bipolar analog composite.
    pub bipolar_analog_composite: Option<DetailedTimingBipolarAnalogComposite>,
    /// Set if the signal type is digital composite.
    pub digital_composite: Option<DetailedTimingDigitalComposite>,
    /// Set if the signal type is digital separate.
    pub digital_separate: Option<DetailedTimingDigitalSeparate>,
}

open_enum! {
    /// `enum di_edid_display_descriptor_tag`.
    pub struct DisplayDescriptorTag {
        PRODUCT_SERIAL = 0xFF,
        DATA_STRING = 0xFE,
        RANGE_LIMITS = 0xFD,
        PRODUCT_NAME = 0xFC,
        COLOR_POINT = 0xFB,
        STD_TIMING_IDS = 0xFA,
        DCM_DATA = 0xF9,
        CVT_TIMING_CODES = 0xF8,
        ESTABLISHED_TIMINGS_III = 0xF7,
        DUMMY = 0x10,
    }
}

open_enum! {
    /// `enum di_edid_display_range_limits_type`.
    pub struct DisplayRangeLimitsType {
        BARE = 0,
        DEFAULT_GTF = 1,
        SECONDARY_GTF = 2,
        CVT = 3,
    }
}

/// `struct di_edid_display_range_limits_secondary_gtf`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DisplayRangeLimitsSecondaryGtf {
    pub start_freq_hz: i32,
    pub c: f32,
    pub m: f32,
    pub k: f32,
    pub j: f32,
}

open_enum! {
    /// `enum di_edid_cvt_aspect_ratio`.
    pub struct CvtAspectRatio {
        RATIO_4_3 = 1 << 7,
        RATIO_16_9 = 1 << 6,
        RATIO_16_10 = 1 << 5,
        RATIO_5_4 = 1 << 4,
        RATIO_15_9 = 1 << 3,
    }
}

open_enum! {
    /// `enum di_edid_cvt_scaling`.
    pub struct CvtScaling {
        HORIZ_SHRINK = 1 << 7,
        HORIZ_STRETCH = 1 << 6,
        VERT_SHRINK = 1 << 5,
        VERT_STRETCH = 1 << 4,
    }
}

/// `struct di_edid_display_range_limits_cvt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisplayRangeLimitsCvt {
    pub version: i32,
    pub revision: i32,
    /// Zero if unset.
    pub max_horiz_px: i32,
    /// Bitfield of [`CvtAspectRatio`] values.
    pub supported_aspect_ratio: u32,
    pub preferred_aspect_ratio: CvtAspectRatio,
    pub standard_blanking: bool,
    pub reduced_blanking: bool,
    /// Bitfield of [`CvtScaling`] values.
    pub supported_scaling: u32,
    pub preferred_vert_refresh_hz: i32,
}

/// `struct di_edid_display_range_limits`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DisplayRangeLimits {
    pub min_vert_rate_hz: i32,
    pub max_vert_rate_hz: i32,
    pub min_horiz_rate_hz: i32,
    pub max_horiz_rate_hz: i32,
    /// Zero if unset.
    pub max_pixel_clock_hz: i64,
    pub type_: DisplayRangeLimitsType,
    /// Set if the type is secondary GTF.
    pub secondary_gtf: Option<DisplayRangeLimitsSecondaryGtf>,
    /// Set if the type is CVT.
    pub cvt: Option<DisplayRangeLimitsCvt>,
}

/// `struct di_edid_color_point`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColorPoint {
    pub index: i32,
    pub white_x: f32,
    pub white_y: f32,
    /// Zero if unset.
    pub gamma: f32,
}

/// `struct di_edid_color_management_data`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColorManagementData {
    pub version: i32,
    pub red_a3: f32,
    pub red_a2: f32,
    pub green_a3: f32,
    pub green_a2: f32,
    pub blue_a3: f32,
    pub blue_a2: f32,
}

open_enum! {
    /// `enum di_edid_cvt_timing_code_aspect_ratio`.
    pub struct CvtTimingCodeAspectRatio {
        RATIO_4_3 = 0,
        RATIO_16_9 = 1,
        RATIO_16_10 = 2,
        RATIO_15_9 = 3,
    }
}

open_enum! {
    /// `enum di_edid_cvt_timing_code_preferred_vrate`.
    pub struct CvtTimingCodePreferredVrate {
        HZ_50 = 0,
        HZ_60 = 1,
        HZ_75 = 2,
        HZ_85 = 3,
    }
}

/// `struct di_edid_cvt_timing_code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CvtTimingCode {
    pub addressable_lines_per_field: i32,
    pub aspect_ratio: CvtTimingCodeAspectRatio,
    pub supports_50hz_sb: bool,
    pub supports_60hz_sb: bool,
    pub supports_75hz_sb: bool,
    pub supports_85hz_sb: bool,
    pub supports_60hz_rb: bool,
    pub preferred_vertical_rate: CvtTimingCodePreferredVrate,
}

/// `struct di_edid_display_descriptor`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DisplayDescriptor {
    pub tag: DisplayDescriptorTag,
    /// The text of the string descriptors, up to the first NUL or newline.
    pub str: Vec<u8>,
    pub range_limits: DisplayRangeLimits,
    pub standard_timings: Vec<StandardTiming>,
    pub color_points: Vec<ColorPoint>,
    pub established_timings_iii: Vec<&'static DmtTiming>,
    pub dcm_data: ColorManagementData,
    pub cvt_timing_codes: Vec<CvtTimingCode>,
}

impl DisplayDescriptor {
    /// `di_edid_display_descriptor_get_tag()`.
    pub fn get_tag(&self) -> DisplayDescriptorTag {
        self.tag
    }

    /// `di_edid_display_descriptor_get_string()`.
    pub fn get_string(&self) -> Option<&[u8]> {
        match self.tag {
            DisplayDescriptorTag::PRODUCT_SERIAL
            | DisplayDescriptorTag::DATA_STRING
            | DisplayDescriptorTag::PRODUCT_NAME => Some(&self.str),
            _ => None,
        }
    }

    /// `di_edid_display_descriptor_get_range_limits()`.
    pub fn get_range_limits(&self) -> Option<&DisplayRangeLimits> {
        (self.tag == DisplayDescriptorTag::RANGE_LIMITS).then_some(&self.range_limits)
    }

    /// `di_edid_display_descriptor_get_standard_timings()`.
    pub fn get_standard_timings(&self) -> Option<&[StandardTiming]> {
        (self.tag == DisplayDescriptorTag::STD_TIMING_IDS)
            .then_some(self.standard_timings.as_slice())
    }

    /// `di_edid_display_descriptor_get_color_points()`.
    pub fn get_color_points(&self) -> Option<&[ColorPoint]> {
        (self.tag == DisplayDescriptorTag::COLOR_POINT).then_some(self.color_points.as_slice())
    }

    /// `di_edid_display_descriptor_get_established_timings_iii()`.
    pub fn get_established_timings_iii(&self) -> Option<&[&'static DmtTiming]> {
        (self.tag == DisplayDescriptorTag::ESTABLISHED_TIMINGS_III)
            .then_some(self.established_timings_iii.as_slice())
    }

    /// `di_edid_display_descriptor_get_color_management_data()`.
    pub fn get_color_management_data(&self) -> Option<&ColorManagementData> {
        (self.tag == DisplayDescriptorTag::DCM_DATA).then_some(&self.dcm_data)
    }

    /// `di_edid_display_descriptor_get_cvt_timing_codes()`.
    pub fn get_cvt_timing_codes(&self) -> Option<&[CvtTimingCode]> {
        (self.tag == DisplayDescriptorTag::CVT_TIMING_CODES)
            .then_some(self.cvt_timing_codes.as_slice())
    }
}

open_enum! {
    /// `enum di_edid_ext_tag`.
    pub struct ExtTag {
        CEA = 0x02,
        VTB = 0x10,
        DI = 0x40,
        LS = 0x50,
        DPVL = 0x60,
        BLOCK_MAP = 0xF0,
        VENDOR = 0xFF,
        DISPLAYID = 0x70,
    }
}

/// An EDID extension block (`struct di_edid_ext`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ext {
    pub tag: ExtTag,
    pub cta: Option<Cta>,
    pub displayid_version: i32,
    pub displayid: Option<Displayid>,
    pub displayid2: Option<Displayid2>,
}

impl Ext {
    /// `di_edid_ext_get_tag()`.
    pub fn get_tag(&self) -> ExtTag {
        self.tag
    }

    /// `di_edid_ext_get_cta()`.
    pub fn get_cta(&self) -> Option<&Cta> {
        if self.tag != ExtTag::CEA {
            return None;
        }
        self.cta.as_ref()
    }

    /// `di_edid_ext_get_displayid()`.
    pub fn get_displayid(&self) -> Option<&Displayid> {
        if self.tag != ExtTag::DISPLAYID || self.displayid_version != 1 {
            return None;
        }
        self.displayid.as_ref()
    }

    /// `di_edid_ext_get_displayid2()`.
    pub fn get_displayid2(&self) -> Option<&Displayid2> {
        if self.tag != ExtTag::DISPLAYID || self.displayid_version != 2 {
            return None;
        }
        self.displayid2.as_ref()
    }
}

/// A parsed EDID (`struct di_edid`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Edid {
    pub vendor_product: VendorProduct,
    pub version: i32,
    pub revision: i32,
    pub is_digital: bool,
    pub video_input_analog: VideoInputAnalog,
    pub video_input_digital: VideoInputDigital,
    pub screen_size: ScreenSize,
    pub gamma: f32,
    pub dpms: Dpms,
    pub display_color_type: DisplayColorType,
    pub color_encoding_formats: ColorEncodingFormats,
    pub misc_features: MiscFeatures,
    pub chromaticity_coords: ChromaticityCoords,
    pub established_timings_i_ii: EstablishedTimingsIIi,
    pub standard_timings: Vec<StandardTiming>,
    pub detailed_timing_defs: Vec<DetailedTimingDef>,
    pub display_descriptors: Vec<DisplayDescriptor>,
    pub exts: Vec<Ext>,
}

fn parse_version_revision(data: &[u8]) -> (i32, i32) {
    (i32::from(data[0x12]), i32::from(data[0x13]))
}

fn parse_ext_count(data: &[u8]) -> usize {
    usize::from(data[0x7E])
}

fn validate_block_checksum(data: &[u8]) -> bool {
    let sum = data[..EDID_BLOCK_SIZE]
        .iter()
        .fold(0u8, |sum, &b| sum.wrapping_add(b));
    sum == 0
}

fn parse_vendor_product(edid: &mut Edid, logger: &mut Logger<'_>, data: &[u8]) {
    let revision = edid.revision;
    let out = &mut edid.vendor_product;
    let mut year = 0;

    // The ASCII 3-letter manufacturer code is encoded in 5-bit codes.
    let man = (u16::from(data[0x08]) << 8) | u16::from(data[0x09]);
    out.manufacturer[0] = ((man >> 10) & 0x1F) as u8 + b'@';
    out.manufacturer[1] = ((man >> 5) & 0x1F) as u8 + b'@';
    out.manufacturer[2] = (man & 0x1F) as u8 + b'@';

    out.product = u16::from(data[0x0A]) | (u16::from(data[0x0B]) << 8);
    out.serial = u32::from(data[0x0C])
        | (u32::from(data[0x0D]) << 8)
        | (u32::from(data[0x0E]) << 16)
        | (u32::from(data[0x0F]) << 24);

    let raw_week = data[0x10];
    let raw_year = data[0x11];

    if raw_year >= 0x10 || revision < 4 {
        year = i32::from(data[0x11]) + 1990;
    } else if revision == 4 {
        add_failure!(logger, "Year set to reserved value.");
    }

    if raw_week == 0xFF {
        out.model_year = year;
    } else {
        out.manufacture_year = year;
        if raw_week > 54 {
            add_failure_until!(
                logger,
                revision,
                4,
                "Invalid week {} of manufacture.",
                raw_week
            );
        } else if raw_week > 0 {
            out.manufacture_week = i32::from(raw_week);
        }
    }
}

fn parse_video_input_digital(edid: &mut Edid, logger: &mut Logger<'_>, video_input: u8) {
    let revision = edid.revision;
    let digital = &mut edid.video_input_digital;

    if revision < 2 {
        if get_bit_range(video_input, 6, 0) != 0 {
            add_failure!(
                logger,
                "Digital Video Interface Standard set to reserved value 0x{:02x}.",
                video_input
            );
        }
        return;
    }

    if revision < 4 {
        if get_bit_range(video_input, 6, 1) != 0 {
            add_failure!(
                logger,
                "Digital Video Interface Standard set to reserved value 0x{:02x}.",
                video_input
            );
        }
        digital.dfp1 = has_bit(video_input, 0);
        return;
    }

    let color_bit_depth = get_bit_range(video_input, 6, 4);
    if color_bit_depth == 0x07 {
        add_failure_until!(
            logger,
            revision,
            4,
            "Color Bit Depth set to reserved value."
        );
    } else if color_bit_depth != 0 {
        digital.color_bit_depth = 2 * i32::from(color_bit_depth) + 4;
    }

    let interface = get_bit_range(video_input, 3, 0);
    match VideoInputDigitalInterface(u32::from(interface)) {
        VideoInputDigitalInterface::UNDEFINED
        | VideoInputDigitalInterface::DVI
        | VideoInputDigitalInterface::HDMI_A
        | VideoInputDigitalInterface::HDMI_B
        | VideoInputDigitalInterface::MDDI
        | VideoInputDigitalInterface::DISPLAYPORT => {
            digital.interface = VideoInputDigitalInterface(u32::from(interface));
        }
        _ => {
            add_failure_until!(
                logger,
                revision,
                4,
                "Digital Video Interface Standard set to reserved value 0x{:02x}.",
                interface
            );
            digital.interface = VideoInputDigitalInterface::UNDEFINED;
        }
    }
}

fn parse_video_input_analog(edid: &mut Edid, video_input: u8) {
    let analog = &mut edid.video_input_analog;

    analog.signal_level_std =
        VideoInputAnalogSignalLevelStd(u32::from(get_bit_range(video_input, 6, 5)));
    analog.video_setup = VideoInputAnalogVideoSetup(u32::from(has_bit(video_input, 4)));
    analog.sync_separate = has_bit(video_input, 3);
    analog.sync_composite = has_bit(video_input, 2);
    analog.sync_on_green = has_bit(video_input, 1);
    analog.sync_serrations = has_bit(video_input, 0);
}

fn parse_basic_params_features(edid: &mut Edid, logger: &mut Logger<'_>, data: &[u8]) {
    let video_input = data[0x14];
    edid.is_digital = has_bit(video_input, 7);
    if edid.is_digital {
        parse_video_input_digital(edid, logger, video_input);
    } else {
        parse_video_input_analog(edid, video_input);
    }

    let width = data[0x15];
    let height = data[0x16];
    let screen_size = &mut edid.screen_size;
    if width > 0 && height > 0 {
        screen_size.width_cm = i32::from(width);
        screen_size.height_cm = i32::from(height);
    } else if edid.revision >= 4 {
        if width > 0 {
            screen_size.landscape_aspect_ratio = (f32::from(width) + 99.0) / 100.0;
        } else if height > 0 {
            screen_size.portait_aspect_ratio = (f32::from(height) + 99.0) / 100.0;
        }
    }

    if data[0x17] != 0xFF {
        edid.gamma = (f32::from(data[0x17]) + 100.0) / 100.0;
    } else {
        edid.gamma = 0.0;
    }

    let features = data[0x18];
    edid.dpms.standby = has_bit(features, 7);
    edid.dpms.suspend = has_bit(features, 6);
    edid.dpms.off = has_bit(features, 5);

    if edid.is_digital && edid.revision >= 4 {
        edid.color_encoding_formats.rgb444 = true;
        edid.color_encoding_formats.ycrcb444 = has_bit(features, 3);
        edid.color_encoding_formats.ycrcb422 = has_bit(features, 4);
        edid.display_color_type = DisplayColorType::UNDEFINED;
    } else {
        edid.display_color_type = DisplayColorType(u32::from(get_bit_range(features, 4, 3)));
    }

    if edid.revision >= 4 {
        edid.misc_features.has_preferred_timing = true;
        edid.misc_features.continuous_freq = has_bit(features, 0);
        edid.misc_features.preferred_timing_is_native = has_bit(features, 1);
    } else {
        edid.misc_features.default_gtf = has_bit(features, 0);
        edid.misc_features.has_preferred_timing = has_bit(features, 1);
    }
    edid.misc_features.srgb_is_primary = has_bit(features, 2);
}

fn decode_chromaticity_coord(hi: u8, lo: u8) -> f32 {
    // 10-bit unsigned fixed-point number
    let raw = (u16::from(hi) << 2) | u16::from(lo);
    f32::from(raw) / 1024.0
}

fn parse_chromaticity_coords(edid: &mut Edid, logger: &mut Logger<'_>, data: &[u8]) {
    let coords = &mut edid.chromaticity_coords;

    let lo = data[0x19];
    coords.red_x = decode_chromaticity_coord(data[0x1B], get_bit_range(lo, 7, 6));
    coords.red_y = decode_chromaticity_coord(data[0x1C], get_bit_range(lo, 5, 4));
    coords.green_x = decode_chromaticity_coord(data[0x1D], get_bit_range(lo, 3, 2));
    coords.green_y = decode_chromaticity_coord(data[0x1E], get_bit_range(lo, 1, 0));

    let lo = data[0x1A];
    coords.blue_x = decode_chromaticity_coord(data[0x1F], get_bit_range(lo, 7, 6));
    coords.blue_y = decode_chromaticity_coord(data[0x20], get_bit_range(lo, 5, 4));
    coords.white_x = decode_chromaticity_coord(data[0x21], get_bit_range(lo, 3, 2));
    coords.white_y = decode_chromaticity_coord(data[0x22], get_bit_range(lo, 1, 0));

    let any_set = coords.red_x != 0.0
        || coords.red_y != 0.0
        || coords.green_x != 0.0
        || coords.green_y != 0.0
        || coords.blue_x != 0.0
        || coords.blue_y != 0.0;
    let all_set = coords.red_x != 0.0
        && coords.red_y != 0.0
        && coords.green_x != 0.0
        && coords.green_y != 0.0
        && coords.blue_x != 0.0
        && coords.blue_y != 0.0;
    if any_set && !all_set {
        add_failure!(logger, "Some but not all primaries coordinates are unset.");
    }
    if coords.white_x == 0.0 || coords.white_y == 0.0 {
        add_failure!(logger, "White-point coordinates are unset.");
    }
}

fn parse_established_timings_i_ii(edid: &mut Edid, data: &[u8]) {
    let timings = &mut edid.established_timings_i_ii;

    timings.has_720x400_70hz = has_bit(data[0x23], 7);
    timings.has_720x400_88hz = has_bit(data[0x23], 6);
    timings.has_640x480_60hz = has_bit(data[0x23], 5);
    timings.has_640x480_67hz = has_bit(data[0x23], 4);
    timings.has_640x480_72hz = has_bit(data[0x23], 3);
    timings.has_640x480_75hz = has_bit(data[0x23], 2);
    timings.has_800x600_56hz = has_bit(data[0x23], 1);
    timings.has_800x600_60hz = has_bit(data[0x23], 0);
    timings.has_800x600_72hz = has_bit(data[0x24], 7);
    timings.has_800x600_75hz = has_bit(data[0x24], 6);
    timings.has_832x624_75hz = has_bit(data[0x24], 5);
    timings.has_1024x768_87hz_interlaced = has_bit(data[0x24], 4);
    timings.has_1024x768_60hz = has_bit(data[0x24], 3);
    timings.has_1024x768_70hz = has_bit(data[0x24], 2);
    timings.has_1024x768_75hz = has_bit(data[0x24], 1);
    timings.has_1280x1024_75hz = has_bit(data[0x24], 0);
    timings.has_1152x870_75hz = has_bit(data[0x25], 7);
}

fn parse_standard_timing(
    revision: i32,
    logger: &mut Logger<'_>,
    data: &[u8],
) -> Option<StandardTiming> {
    if data[0] == 0x01 && data[1] == 0x01 {
        // Unused
        return None;
    }

    if data[0] == 0x00 {
        add_failure_until!(
            logger,
            revision,
            4,
            "Use 0x0101 as the invalid Standard Timings code, not 0x{:02x}{:02x}.",
            data[0],
            data[1]
        );
        return None;
    }

    Some(StandardTiming {
        horiz_video: (i32::from(data[0]) + 31) * 8,
        aspect_ratio: StandardTimingAspectRatio(u32::from(get_bit_range(data[1], 7, 6))),
        refresh_rate_hz: i32::from(get_bit_range(data[1], 5, 0)) + 60,
    })
}

impl DetailedTimingDef {
    /// `_di_edid_parse_detailed_timing_def()`.
    pub fn parse(data: &[u8]) -> Self {
        let mut def = Self::default();

        let raw = (i32::from(data[1]) << 8) | i32::from(data[0]);
        def.pixel_clock_hz = raw * 10 * 1000;

        def.horiz_video = (range_i32(data[4], 7, 4) << 8) | i32::from(data[2]);
        def.horiz_blank = (range_i32(data[4], 3, 0) << 8) | i32::from(data[3]);

        def.vert_video = (range_i32(data[7], 7, 4) << 8) | i32::from(data[5]);
        def.vert_blank = (range_i32(data[7], 3, 0) << 8) | i32::from(data[6]);

        def.horiz_front_porch = (range_i32(data[11], 7, 6) << 8) | i32::from(data[8]);
        def.horiz_sync_pulse = (range_i32(data[11], 5, 4) << 8) | i32::from(data[9]);

        def.vert_front_porch = (range_i32(data[11], 3, 2) << 4) | range_i32(data[10], 7, 4);
        def.vert_sync_pulse = (range_i32(data[11], 1, 0) << 4) | range_i32(data[10], 3, 0);

        def.horiz_image_mm = (range_i32(data[14], 7, 4) << 8) | i32::from(data[12]);
        def.vert_image_mm = (range_i32(data[14], 3, 0) << 8) | i32::from(data[13]);

        // Some sinks use 16:9 or 4:3 here instead of an actual size.
        if (def.horiz_image_mm == 16 && def.vert_image_mm == 9)
            || (def.horiz_image_mm == 4 && def.vert_image_mm == 3)
        {
            def.horiz_image_mm = 0;
            def.vert_image_mm = 0;
        }

        def.horiz_border = i32::from(data[15]);
        def.vert_border = i32::from(data[16]);

        let flags = data[17];
        def.interlaced = has_bit(flags, 7);

        let stereo_hi = get_bit_range(flags, 6, 5);
        let stereo_lo = get_bit_range(flags, 0, 0);
        if stereo_hi == 0 {
            def.stereo = DetailedTimingDefStereo::NONE;
        } else {
            def.stereo = match (stereo_hi << 1) | stereo_lo {
                x if x == (1 << 1) => DetailedTimingDefStereo::FIELD_SEQ_RIGHT,
                x if x == (2 << 1) => DetailedTimingDefStereo::FIELD_SEQ_LEFT,
                x if x == (1 << 1) | 1 => DetailedTimingDefStereo::TWO_WAY_INTERLEAVED_RIGHT,
                x if x == (2 << 1) | 1 => DetailedTimingDefStereo::TWO_WAY_INTERLEAVED_LEFT,
                x if x == (3 << 1) => DetailedTimingDefStereo::FOUR_WAY_INTERLEAVED,
                x if x == (3 << 1) | 1 => DetailedTimingDefStereo::SIDE_BY_SIDE_INTERLEAVED,
                _ => unreachable!(), // PORT: upstream abort()s
            };
        }

        def.signal_type = DetailedTimingDefSignalType(u32::from(get_bit_range(flags, 4, 3)));
        match def.signal_type {
            DetailedTimingDefSignalType::ANALOG_COMPOSITE => {
                def.analog_composite = Some(DetailedTimingAnalogComposite {
                    sync_serrations: has_bit(flags, 2),
                    sync_on_green: !has_bit(flags, 1),
                });
            }
            DetailedTimingDefSignalType::BIPOLAR_ANALOG_COMPOSITE => {
                def.bipolar_analog_composite = Some(DetailedTimingBipolarAnalogComposite {
                    sync_serrations: has_bit(flags, 2),
                    sync_on_green: !has_bit(flags, 1),
                });
            }
            DetailedTimingDefSignalType::DIGITAL_COMPOSITE => {
                def.digital_composite = Some(DetailedTimingDigitalComposite {
                    sync_serrations: has_bit(flags, 2),
                    sync_horiz_polarity: DetailedTimingDefSyncPolarity(u32::from(has_bit(
                        flags, 1,
                    ))),
                });
            }
            DetailedTimingDefSignalType::DIGITAL_SEPARATE => {
                def.digital_separate = Some(DetailedTimingDigitalSeparate {
                    sync_vert_polarity: DetailedTimingDefSyncPolarity(u32::from(has_bit(flags, 2))),
                    sync_horiz_polarity: DetailedTimingDefSyncPolarity(u32::from(has_bit(
                        flags, 1,
                    ))),
                });
            }
            _ => {}
        }

        def
    }
}

/// `_di_edid_parse_detailed_timing_def()` under its upstream name.
pub fn parse_detailed_timing_def(data: &[u8]) -> DetailedTimingDef {
    DetailedTimingDef::parse(data)
}

fn decode_display_range_limits_offset(
    revision: i32,
    logger: &mut Logger<'_>,
    flags: u8,
    max_offset: &mut i32,
    min_offset: &mut i32,
) -> bool {
    match flags {
        0x00 => {}
        0x02 => *max_offset = 255,
        0x03 => {
            *max_offset = 255;
            *min_offset = 255;
        }
        _ => {
            add_failure_until!(
                logger,
                revision,
                4,
                "Range offset flags set to reserved value 0x{:02x}.",
                flags
            );
            return false;
        }
    }
    true
}

fn parse_display_range_limits(
    edid: &Edid,
    logger: &mut Logger<'_>,
    data: &[u8],
    base: &mut DisplayRangeLimits,
) -> bool {
    let revision = edid.revision;
    let mut max_vert_offset = 0;
    let mut min_vert_offset = 0;
    let mut max_horiz_offset = 0;
    let mut min_horiz_offset = 0;

    let offset_flags = data[4];
    if revision >= 4 {
        let vert_offset_flags = get_bit_range(offset_flags, 1, 0);
        let horiz_offset_flags = get_bit_range(offset_flags, 3, 2);
        if !decode_display_range_limits_offset(
            revision,
            logger,
            vert_offset_flags,
            &mut max_vert_offset,
            &mut min_vert_offset,
        ) {
            return false;
        }
        if !decode_display_range_limits_offset(
            revision,
            logger,
            horiz_offset_flags,
            &mut max_horiz_offset,
            &mut min_horiz_offset,
        ) {
            return false;
        }
        if revision <= 4 && get_bit_range(offset_flags, 7, 4) != 0 {
            add_failure!(
                logger,
                "Display Range Limits: Bits 7:4 of the range offset flags are reserved."
            );
        }
    } else if offset_flags != 0 {
        add_failure!(
            logger,
            "Display Range Limits: Range offset flags are unsupported in EDID 1.3."
        );
    }

    if revision <= 4 && (data[5] == 0 || data[6] == 0 || data[7] == 0 || data[8] == 0) {
        add_failure!(
            logger,
            "Display Range Limits: Range limits set to reserved values."
        );
        return false;
    }

    base.min_vert_rate_hz = i32::from(data[5]) + min_vert_offset;
    base.max_vert_rate_hz = i32::from(data[6]) + max_vert_offset;
    base.min_horiz_rate_hz = (i32::from(data[7]) + min_horiz_offset) * 1000;
    base.max_horiz_rate_hz = (i32::from(data[8]) + max_horiz_offset) * 1000;

    if base.min_vert_rate_hz > base.max_vert_rate_hz {
        add_failure!(
            logger,
            "Display Range Limits: Min vertical rate > max vertical rate."
        );
        return false;
    }
    if base.min_horiz_rate_hz > base.max_horiz_rate_hz {
        add_failure!(
            logger,
            "Display Range Limits: Min horizontal freq > max horizontal freq."
        );
        return false;
    }

    base.max_pixel_clock_hz = i64::from(data[9]) * 10 * 1000 * 1000;
    if revision == 4 && base.max_pixel_clock_hz == 0 {
        add_failure!(
            logger,
            "Display Range Limits: EDID 1.4 block does not set max dotclock."
        );
    }

    let support_flags = data[10];
    match support_flags {
        0x00 => {
            if revision >= 4 || edid.misc_features.default_gtf {
                base.type_ = DisplayRangeLimitsType::DEFAULT_GTF;
            } else {
                base.type_ = DisplayRangeLimitsType::BARE;
            }
        }
        0x01 => {
            if revision < 4 {
                add_failure!(
                    logger,
                    "Display Range Limits: 'Bare Limits' is not allowed for EDID < 1.4."
                );
                return false;
            }
            base.type_ = DisplayRangeLimitsType::BARE;
        }
        0x02 => base.type_ = DisplayRangeLimitsType::SECONDARY_GTF,
        0x04 => {
            if revision < 4 {
                add_failure!(
                    logger,
                    "Display Range Limits: 'CVT' is not allowed for EDID < 1.4."
                );
                return false;
            }
            base.type_ = DisplayRangeLimitsType::CVT;
        }
        _ => {
            if revision <= 4 {
                add_failure!(
                    logger,
                    "Display Range Limits: Unknown range class (0x{:02x}).",
                    support_flags
                );
                return false;
            }
            base.type_ = DisplayRangeLimitsType::BARE;
        }
    }

    if revision >= 4 && !edid.misc_features.continuous_freq {
        match base.type_ {
            DisplayRangeLimitsType::DEFAULT_GTF => {
                add_failure!(
                    logger,
                    "Display Range Limits: GTF is supported, but the display does not support continuous frequencies."
                );
                return false;
            }
            DisplayRangeLimitsType::SECONDARY_GTF => {
                add_failure!(
                    logger,
                    "Display Range Limits: Secondary GTF is supported, but the display does not support continuous frequencies."
                );
                return false;
            }
            DisplayRangeLimitsType::CVT => {
                add_failure!(
                    logger,
                    "Display Range Limits: CVT is supported, but the display does not support continuous frequencies."
                );
                return false;
            }
            _ => {}
        }
    }

    match base.type_ {
        DisplayRangeLimitsType::SECONDARY_GTF => {
            if data[11] != 0 {
                add_failure!(
                    logger,
                    "Display Range Limits: Byte 11 is 0x{:02x} instead of 0x00.",
                    data[11]
                );
            }
            base.secondary_gtf = Some(DisplayRangeLimitsSecondaryGtf {
                start_freq_hz: i32::from(data[12]) * 2 * 1000,
                c: f32::from(data[13]) / 2.0,
                m: f32::from((u16::from(data[15]) << 8) | u16::from(data[14])),
                k: f32::from(data[16]),
                j: f32::from(data[17]) / 2.0,
            });
        }
        DisplayRangeLimitsType::CVT => {
            let mut cvt = DisplayRangeLimitsCvt {
                version: range_i32(data[11], 7, 4),
                revision: range_i32(data[11], 3, 0),
                ..Default::default()
            };

            base.max_pixel_clock_hz -= i64::from(range_i32(data[12], 7, 2)) * 250 * 1000;

            cvt.max_horiz_px = 8 * ((range_i32(data[12], 1, 0) << 8) | i32::from(data[13]));

            cvt.supported_aspect_ratio = u32::from(data[14]);
            if get_bit_range(data[14], 2, 0) != 0 {
                add_failure_until!(
                    logger,
                    revision,
                    4,
                    "Display Range Limits: Reserved bits of byte 14 are non-zero."
                );
            }

            let preferred_aspect_ratio = get_bit_range(data[15], 7, 5);
            cvt.preferred_aspect_ratio = match preferred_aspect_ratio {
                0 => CvtAspectRatio::RATIO_4_3,
                1 => CvtAspectRatio::RATIO_16_9,
                2 => CvtAspectRatio::RATIO_16_10,
                3 => CvtAspectRatio::RATIO_5_4,
                4 => CvtAspectRatio::RATIO_15_9,
                _ => {
                    add_failure_until!(
                        logger,
                        revision,
                        4,
                        "Display Range Limits: Invalid preferred aspect ratio 0x{:02x}.",
                        preferred_aspect_ratio
                    );
                    return false;
                }
            };

            cvt.standard_blanking = has_bit(data[15], 3);
            cvt.reduced_blanking = has_bit(data[15], 4);
            if get_bit_range(data[15], 2, 0) != 0 {
                add_failure_until!(
                    logger,
                    revision,
                    4,
                    "Display Range Limits: Reserved bits of byte 15 are non-zero."
                );
            }

            cvt.supported_scaling = u32::from(data[16]);
            if get_bit_range(data[16], 3, 0) != 0 {
                add_failure_until!(
                    logger,
                    revision,
                    4,
                    "Display Range Limits: Reserved bits of byte 16 are non-zero."
                );
            }

            cvt.preferred_vert_refresh_hz = i32::from(data[17]);
            if cvt.preferred_vert_refresh_hz == 0 {
                add_failure_until!(
                    logger,
                    revision,
                    4,
                    "Display Range Limits: Preferred vertical refresh rate must be specified."
                );
                return false;
            }

            base.cvt = Some(cvt);
        }
        _ => {
            // BARE and DEFAULT_GTF
            if data[11] != 0x0A {
                add_failure!(
                    logger,
                    "Display Range Limits: Byte 11 is 0x{:02x} instead of 0x0a.",
                    data[11]
                );
            }
            if data[12..EDID_BYTE_DESCRIPTOR_SIZE]
                .iter()
                .any(|&b| b != 0x20)
            {
                add_failure!(logger, "Display Range Limits: Bytes 12-17 must be 0x20.");
            }
        }
    }

    true
}

fn parse_standard_timings_descriptor(
    edid: &Edid,
    logger: &mut Logger<'_>,
    data: &[u8],
    desc: &mut DisplayDescriptor,
) {
    for i in 0..EDID_MAX_DESCRIPTOR_STANDARD_TIMING_COUNT {
        let timing_data = &data[5 + i * EDID_STANDARD_TIMING_SIZE..];
        if let Some(t) = parse_standard_timing(edid.revision, logger, timing_data) {
            assert!(desc.standard_timings.len() < EDID_MAX_DESCRIPTOR_STANDARD_TIMING_COUNT);
            desc.standard_timings.push(t);
        }
    }

    if data[17] != 0x0A {
        add_failure_until!(
            logger,
            edid.revision,
            4,
            "Standard Timing Identifications: Last byte must be a line feed."
        );
    }
}

/// DMT IDs of the established timings III, in bit order.
static ESTABLISHED_TIMINGS_III: [u8; EDID_MAX_DESCRIPTOR_ESTABLISHED_TIMING_III_COUNT] = [
    0x01, // 640x350@85
    0x02, // 640x400@85
    0x03, // 720x400@85
    0x07, // 640x480@85
    0x0e, // 848x480@60
    0x0c, // 800x600@85
    0x13, // 1024x768@85
    0x15, // 1152x864@75
    0x16, // 1280x768@60 (RB)
    0x17, // 1280x768@60
    0x18, // 1280x768@75
    0x19, // 1280x768@85
    0x20, // 1280x960@60
    0x21, // 1280x960@85
    0x23, // 1280x1024@60
    0x25, // 1280x1024@85
    0x27, // 1360x768@60
    0x2e, // 1440x900@60 (RB)
    0x2f, // 1440x900@60
    0x30, // 1440x900@75
    0x31, // 1440x900@85
    0x29, // 1400x1050@60 (RB)
    0x2a, // 1400x1050@60
    0x2b, // 1400x1050@75
    0x2c, // 1400x1050@85
    0x39, // 1680x1050@60 (RB)
    0x3a, // 1680x1050@60
    0x3b, // 1680x1050@75
    0x3c, // 1680x1050@85
    0x33, // 1600x1200@60
    0x34, // 1600x1200@65
    0x35, // 1600x1200@70
    0x36, // 1600x1200@75
    0x37, // 1600x1200@85
    0x3e, // 1792x1344@60
    0x3f, // 1792x1344@75
    0x41, // 1856x1392@60
    0x42, // 1856x1392@75
    0x44, // 1920x1200@60 (RB)
    0x45, // 1920x1200@60
    0x46, // 1920x1200@75
    0x47, // 1920x1200@85
    0x49, // 1920x1440@60
    0x4a, // 1920x1440@75
];

fn get_dmt_timing(dmt_id: u8) -> Option<&'static DmtTiming> {
    DMT_TIMINGS.iter().find(|t| t.dmt_id == dmt_id)
}

fn parse_established_timings_iii_descriptor(
    edid: &Edid,
    logger: &mut Logger<'_>,
    data: &[u8],
    desc: &mut DisplayDescriptor,
) {
    if edid.revision < 4 {
        add_failure!(
            logger,
            "Established timings III: Not allowed for EDID < 1.4."
        );
    }

    for (i, &dmt_id) in ESTABLISHED_TIMINGS_III.iter().enumerate() {
        let offset = 0x06 + i / 8;
        let bit = 7 - i % 8;
        assert!(offset < EDID_BYTE_DESCRIPTOR_SIZE);

        if has_bit(data[offset], bit) {
            let t = get_dmt_timing(dmt_id).expect("established timing III without DMT entry");
            desc.established_timings_iii.push(t);
        }
    }

    let mut has_zeroes = get_bit_range(data[11], 3, 0) == 0;
    for &b in &data[12..EDID_BYTE_DESCRIPTOR_SIZE] {
        has_zeroes = has_zeroes && b == 0;
    }
    if !has_zeroes {
        add_failure_until!(
            logger,
            edid.revision,
            4,
            "Established timings III: Reserved bits must be set to zero."
        );
    }
}

fn parse_color_point_descriptor(
    logger: &mut Logger<'_>,
    data: &[u8],
    desc: &mut DisplayDescriptor,
) {
    if data[5] == 0 {
        add_failure!(logger, "White Point Index Number set to reserved value 0");
    }

    let mut c = ColorPoint {
        index: i32::from(data[5]),
        white_x: decode_chromaticity_coord(data[7], get_bit_range(data[6], 3, 2)),
        white_y: decode_chromaticity_coord(data[8], get_bit_range(data[6], 1, 0)),
        gamma: 0.0,
    };
    if data[9] != 0xFF {
        c.gamma = (f32::from(data[9]) + 100.0) / 100.0;
    }
    desc.color_points.push(c);

    if data[10] == 0 {
        return;
    }

    let mut c = ColorPoint {
        index: i32::from(data[10]),
        white_x: decode_chromaticity_coord(data[12], get_bit_range(data[11], 3, 2)),
        white_y: decode_chromaticity_coord(data[13], get_bit_range(data[11], 1, 0)),
        gamma: 0.0,
    };
    if data[14] != 0xFF {
        c.gamma = (f32::from(data[14]) + 100.0) / 100.0;
    }
    desc.color_points.push(c);
}

fn parse_color_management_data_descriptor(
    edid: &Edid,
    logger: &mut Logger<'_>,
    data: &[u8],
    desc: &mut DisplayDescriptor,
) {
    let word = |lo: usize| f32::from(u16::from(data[lo]) | (u16::from(data[lo + 1]) << 8)) / 100.0;

    desc.dcm_data.version = i32::from(data[5]);
    desc.dcm_data.red_a3 = word(6);
    desc.dcm_data.red_a2 = word(8);
    desc.dcm_data.green_a3 = word(10);
    desc.dcm_data.green_a2 = word(12);
    desc.dcm_data.blue_a3 = word(14);
    desc.dcm_data.blue_a2 = word(16);

    if desc.dcm_data.version != 3 {
        add_failure_until!(
            logger,
            edid.revision,
            4,
            "Color Management Data version must be 3"
        );
    }
}

fn is_cvt_timing_code_preferred_vrate_supported(t: &CvtTimingCode) -> bool {
    match t.preferred_vertical_rate {
        CvtTimingCodePreferredVrate::HZ_50 => t.supports_50hz_sb,
        CvtTimingCodePreferredVrate::HZ_60 => t.supports_60hz_sb || t.supports_60hz_rb,
        CvtTimingCodePreferredVrate::HZ_75 => t.supports_75hz_sb,
        CvtTimingCodePreferredVrate::HZ_85 => t.supports_85hz_sb,
        _ => unreachable!(), // PORT: upstream abort()s; the value has two bits
    }
}

fn parse_cvt_timing_code(
    logger: &mut Logger<'_>,
    data: &[u8],
    first: bool,
) -> Option<CvtTimingCode> {
    if !first && data[0] == 0 && data[1] == 0 && data[2] == 0 {
        return None;
    }

    if data[0] == 0 {
        add_failure!(logger, "CVT byte 0 is 0, which is a reserved value.");
    }

    let mut t = CvtTimingCode::default();

    let raw = i32::from(data[0]) | (range_i32(data[1], 7, 4) << 8);
    t.addressable_lines_per_field = (raw + 1) * 2;

    t.aspect_ratio = CvtTimingCodeAspectRatio(u32::from(get_bit_range(data[1], 3, 2)));

    if get_bit_range(data[1], 1, 0) != 0 {
        add_failure!(logger, "Reserved bits of CVT byte 1 are non-zero.");
    }

    t.supports_50hz_sb = has_bit(data[2], 4);
    t.supports_60hz_sb = has_bit(data[2], 3);
    t.supports_75hz_sb = has_bit(data[2], 2);
    t.supports_85hz_sb = has_bit(data[2], 1);
    t.supports_60hz_rb = has_bit(data[2], 0);
    if get_bit_range(data[2], 4, 0) == 0 {
        add_failure!(logger, "CVT byte 2 does not support any vertical rates.");
    }

    t.preferred_vertical_rate =
        CvtTimingCodePreferredVrate(u32::from(get_bit_range(data[2], 6, 5)));
    if has_bit(data[2], 7) {
        add_failure!(logger, "Reserved bit of CVT byte 2 is non-zero.");
    }

    if !is_cvt_timing_code_preferred_vrate_supported(&t) {
        add_failure!(logger, "The preferred CVT Vertical Rate is not supported.");
    }

    Some(t)
}

fn parse_cvt_timing_codes_descriptor(
    edid: &Edid,
    logger: &mut Logger<'_>,
    data: &[u8],
    desc: &mut DisplayDescriptor,
) {
    if data[5] != 1 {
        add_failure_until!(
            logger,
            edid.revision,
            4,
            "Invalid version number {}.",
            data[5]
        );
    }

    for i in 0..EDID_MAX_DESCRIPTOR_CVT_TIMING_CODES_COUNT {
        let timing_data = &data[6 + i * EDID_CVT_TIMING_CODE_SIZE..];
        if let Some(t) = parse_cvt_timing_code(logger, timing_data, i == 0) {
            assert!(desc.cvt_timing_codes.len() < EDID_MAX_DESCRIPTOR_CVT_TIMING_CODES_COUNT);
            desc.cvt_timing_codes.push(t);
        }
    }
}

fn parse_byte_descriptor(edid: &mut Edid, logger: &mut Logger<'_>, data: &[u8]) {
    if data[0] != 0 || data[1] != 0 {
        // Detailed timing definition
        if !edid.display_descriptors.is_empty() {
            add_failure!(logger, "Invalid detailed timing descriptor ordering.");
        }

        assert!(edid.detailed_timing_defs.len() < EDID_BYTE_DESCRIPTOR_COUNT);
        edid.detailed_timing_defs
            .push(DetailedTimingDef::parse(data));
        return;
    }

    // Display descriptor
    if edid.revision >= 3 && edid.revision <= 4 && edid.detailed_timing_defs.is_empty() {
        add_failure!(
            logger,
            "The first byte descriptor must contain the preferred timing."
        );
    }

    let mut desc = DisplayDescriptor::default();

    let tag = data[3];
    match DisplayDescriptorTag(u32::from(tag)) {
        DisplayDescriptorTag::PRODUCT_SERIAL
        | DisplayDescriptorTag::DATA_STRING
        | DisplayDescriptorTag::PRODUCT_NAME => {
            // The C string ends at the first NUL or newline.
            let raw = &data[5..5 + 13];
            let end = raw
                .iter()
                .position(|&b| b == 0 || b == b'\n')
                .unwrap_or(raw.len());
            desc.str = raw[..end].to_vec();
        }
        DisplayDescriptorTag::RANGE_LIMITS => {
            let mut range_limits = DisplayRangeLimits::default();
            if !parse_display_range_limits(edid, logger, data, &mut range_limits) {
                return;
            }
            desc.range_limits = range_limits;
        }
        DisplayDescriptorTag::STD_TIMING_IDS => {
            parse_standard_timings_descriptor(edid, logger, data, &mut desc);
        }
        DisplayDescriptorTag::ESTABLISHED_TIMINGS_III => {
            parse_established_timings_iii_descriptor(edid, logger, data, &mut desc);
        }
        DisplayDescriptorTag::COLOR_POINT => {
            parse_color_point_descriptor(logger, data, &mut desc);
        }
        DisplayDescriptorTag::DCM_DATA => {
            parse_color_management_data_descriptor(edid, logger, data, &mut desc);
        }
        DisplayDescriptorTag::CVT_TIMING_CODES => {
            parse_cvt_timing_codes_descriptor(edid, logger, data, &mut desc);
        }
        DisplayDescriptorTag::DUMMY => {
            // Ignore
        }
        _ => {
            if tag <= 0x0F {
                // Manufacturer-specific descriptor, ignore
            } else {
                add_failure_until!(logger, edid.revision, 4, "Unknown Type 0x{:02x}.", tag);
            }
            return;
        }
    }

    desc.tag = DisplayDescriptorTag(u32::from(tag));
    assert!(edid.display_descriptors.len() < EDID_BYTE_DESCRIPTOR_COUNT);
    edid.display_descriptors.push(desc);
}

fn ext_tag_name(tag: ExtTag) -> &'static str {
    match tag {
        ExtTag::CEA => "CTA-861 Extension Block",
        ExtTag::VTB => "Video Timing Extension Block",
        ExtTag::DI => "Display Information Extension Block",
        ExtTag::LS => "Localized String Extension Block",
        ExtTag::DPVL => "Digital Packet Video Link Extension",
        ExtTag::BLOCK_MAP => "Block Map Extension Block",
        ExtTag::VENDOR => "Manufacturer-Specific Extension Block",
        ExtTag::DISPLAYID => "DisplayID Extension Block",
        _ => "Unknown Extension Block",
    }
}

fn parse_ext(edid: &mut Edid, base_logger: &mut Logger<'_>, data: &[u8]) {
    let mut ext = Ext {
        tag: ExtTag(u32::from(data[0x00])),
        ..Default::default()
    };

    let section_name = format!("Block {}, {}", edid.exts.len() + 1, ext_tag_name(ext.tag));
    let mut logger = Logger::new(&mut *base_logger.f, section_name);

    match ext.tag {
        ExtTag::CEA => match Cta::parse(&data[..EDID_BLOCK_SIZE], &mut logger) {
            Ok(cta) => ext.cta = Some(cta),
            // PORT: upstream returns `errno == EINVAL` here, but a malformed data
            // block fails without setting errno, so the result depends on a stale
            // errno; every parse failure skips the extension block instead.
            Err(_) => return,
        },
        ExtTag::VTB
        | ExtTag::DI
        | ExtTag::LS
        | ExtTag::DPVL
        | ExtTag::BLOCK_MAP
        | ExtTag::VENDOR => {
            // Unsupported, ignored
        }
        ExtTag::DISPLAYID => {
            // The DisplayID extension block is the DisplayID section with the
            // extension tag in front and the checksum at the end.
            let ext_data = &data[1..EDID_BLOCK_SIZE - 1];
            ext.displayid_version = Displayid::parse_version(ext_data);
            match ext.displayid_version {
                // PORT: same stale-errno case as above for failing data blocks.
                1 => match Displayid::parse(ext_data, &mut logger) {
                    Ok(displayid) => ext.displayid = Some(displayid),
                    Err(_) => return,
                },
                2 => match Displayid2::parse(ext_data, &mut logger) {
                    Ok(displayid2) => ext.displayid2 = Some(displayid2),
                    Err(_) => return,
                },
                _ => return,
            }
        }
        _ => {
            add_failure_until!(base_logger, edid.revision, 4, "Unknown Extension Block.");
            return;
        }
    }

    if !validate_block_checksum(data) {
        add_failure!(logger, "Invalid extension checksum.");
    }

    assert!(edid.exts.len() < EDID_MAX_BLOCK_COUNT - 1);
    edid.exts.push(ext);
}

impl Edid {
    /// `_di_edid_parse()`: parses an EDID, writing the failure messages into
    /// `failure_msg_file`.
    pub fn parse(data: &[u8], failure_msg_file: &mut MemoryStream) -> Result<Self, Error> {
        let size = data.len();

        if size < EDID_BLOCK_SIZE {
            return Err(Error::Invalid);
        }

        if data[..HEADER.len()] != HEADER {
            return Err(Error::Invalid);
        }

        let (version, revision) = parse_version_revision(data);
        if version != 1 {
            return Err(Error::NotSupported);
        }

        if !validate_block_checksum(data) {
            return Err(Error::Invalid);
        }

        let mut edid = Self {
            version,
            revision,
            ..Default::default()
        };
        let mut logger = Logger::new(failure_msg_file, "Block 0, Base EDID");

        if !size.is_multiple_of(EDID_BLOCK_SIZE) {
            add_failure!(logger, "The data is not a multiple of the block size.");
        }
        if size > EDID_MAX_BLOCK_COUNT * EDID_BLOCK_SIZE {
            add_failure!(logger, "The data is exceeding the maximum block count.");
        }

        let mut exts_len = (size / EDID_BLOCK_SIZE) - 1;
        let parsed_ext_len = parse_ext_count(data);
        if exts_len != parsed_ext_len {
            add_failure!(
                logger,
                "The data size does not match the encoded block count."
            );
        }
        if parsed_ext_len < exts_len {
            exts_len = parsed_ext_len;
        }
        assert!(exts_len < EDID_MAX_BLOCK_COUNT);

        parse_vendor_product(&mut edid, &mut logger, data);
        parse_basic_params_features(&mut edid, &mut logger, data);
        parse_chromaticity_coords(&mut edid, &mut logger, data);
        parse_established_timings_i_ii(&mut edid, data);

        for i in 0..EDID_MAX_STANDARD_TIMING_COUNT {
            let standard_timing_data = &data[0x26 + i * EDID_STANDARD_TIMING_SIZE..];
            if let Some(t) = parse_standard_timing(edid.revision, &mut logger, standard_timing_data)
            {
                assert!(edid.standard_timings.len() < EDID_MAX_STANDARD_TIMING_COUNT);
                edid.standard_timings.push(t);
            }
        }

        for i in 0..EDID_BYTE_DESCRIPTOR_COUNT {
            let byte_desc_data = &data[0x36 + i * EDID_BYTE_DESCRIPTOR_SIZE..];
            parse_byte_descriptor(&mut edid, &mut logger, byte_desc_data);
        }

        for i in 0..exts_len {
            let ext_data = &data[(i + 1) * EDID_BLOCK_SIZE..];
            parse_ext(&mut edid, &mut logger, ext_data);
        }

        Ok(edid)
    }

    /// `di_edid_get_version()`.
    pub fn get_version(&self) -> i32 {
        self.version
    }

    /// `di_edid_get_revision()`.
    pub fn get_revision(&self) -> i32 {
        self.revision
    }

    /// `di_edid_get_vendor_product()`.
    pub fn get_vendor_product(&self) -> &VendorProduct {
        &self.vendor_product
    }

    /// `di_edid_get_video_input_analog()`: `None` for digital inputs.
    pub fn get_video_input_analog(&self) -> Option<&VideoInputAnalog> {
        (!self.is_digital).then_some(&self.video_input_analog)
    }

    /// `di_edid_get_video_input_digital()`: `None` for analog inputs.
    pub fn get_video_input_digital(&self) -> Option<&VideoInputDigital> {
        self.is_digital.then_some(&self.video_input_digital)
    }

    /// `di_edid_get_screen_size()`.
    pub fn get_screen_size(&self) -> &ScreenSize {
        &self.screen_size
    }

    /// `di_edid_get_basic_gamma()`: zero if unset.
    pub fn get_basic_gamma(&self) -> f32 {
        self.gamma
    }

    /// `di_edid_get_dpms()`.
    pub fn get_dpms(&self) -> &Dpms {
        &self.dpms
    }

    /// `di_edid_get_display_color_type()`.
    pub fn get_display_color_type(&self) -> DisplayColorType {
        self.display_color_type
    }

    /// `di_edid_get_color_encoding_formats()`: `None` if not available
    /// (digital inputs of EDID 1.4 and later only).
    pub fn get_color_encoding_formats(&self) -> Option<&ColorEncodingFormats> {
        self.color_encoding_formats
            .rgb444
            .then_some(&self.color_encoding_formats)
    }

    /// `di_edid_get_misc_features()`.
    pub fn get_misc_features(&self) -> &MiscFeatures {
        &self.misc_features
    }

    /// `di_edid_get_chromaticity_coords()`.
    pub fn get_chromaticity_coords(&self) -> &ChromaticityCoords {
        &self.chromaticity_coords
    }

    /// `di_edid_get_established_timings_i_ii()`.
    pub fn get_established_timings_i_ii(&self) -> &EstablishedTimingsIIi {
        &self.established_timings_i_ii
    }

    /// `di_edid_get_standard_timings()`.
    pub fn get_standard_timings(&self) -> &[StandardTiming] {
        &self.standard_timings
    }

    /// `di_edid_get_detailed_timing_defs()`.
    pub fn get_detailed_timing_defs(&self) -> &[DetailedTimingDef] {
        &self.detailed_timing_defs
    }

    /// `di_edid_get_display_descriptors()`.
    pub fn get_display_descriptors(&self) -> &[DisplayDescriptor] {
        &self.display_descriptors
    }

    /// `di_edid_get_extensions()`.
    pub fn get_extensions(&self) -> &[Ext] {
        &self.exts
    }
}
