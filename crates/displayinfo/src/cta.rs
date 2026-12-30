// Ported from libdisplay-info 0.3.0 (MIT):
//   cta.c
//   include/cta.h
//   include/libdisplay-info/cta.h
// with the parser context of libdisplay-info 0.4.0 that lets DisplayID v2
// parse CTA data blocks (upstream commits d535192a "cta: introduce struct
// di_cta", 34b36355 "cta: make di_cta.flags optional" and 47135051 "cta:
// expose _di_cta_data_block_{parse,destroy}").
// See LICENSES/libdisplay-info-MIT.txt.
//
// Low-level CTA-861 API.
//
// PORT: the NULL-terminated pointer arrays of upstream are `Vec`s, the "priv"
// structs that carry the storage behind the public structs are merged into
// them, and pointers that may be NULL are `Option`s. Pointers that upstream
// always sets (`eotfs`, `descriptors`, `supported_sample_rates`, `timing`) are
// plain fields. The tagged union of `struct di_cta_data_block` is the
// `DataBlockData` enum.
//
// PORT: upstream's "Unknown CTA-861 Data Block (tag 0x"PRIx8", length %zu)."
// formats lack the `%` before the PRIx8 macro, so they print a literal "0xx"
// and the tag where the length belongs; the port prints the intended text.

use std::fmt;

use crate::Error;
use crate::bits::{get_bit_range, has_bit, range_i32};
use crate::cta_vic_table::{HDMI_VIDEO_FORMATS, VIDEO_FORMATS};
use crate::displayid::{self, TypeIIiViiTiming};
use crate::edid::{DetailedTimingDef, EDID_BYTE_DESCRIPTOR_SIZE};
use crate::log::Logger;

/// The maximum number of data blocks in an EDID CTA block.
///
/// Each data block takes at least 1 byte, the CTA block can hold 128 bytes, and
/// the mandatory fields take up 5 bytes (4 header bytes + checksum).
pub const EDID_CTA_MAX_DATA_BLOCKS: usize = 123;

/// The maximum number of detailed timing definitions included in an EDID CTA
/// block.
///
/// The CTA extension leaves at most 122 bytes for timings, and each timing takes
/// 18 bytes.
pub const EDID_CTA_MAX_DETAILED_TIMING_DEFS: usize = 6;

/// The maximum number of SVD entries in a video data block.
pub const EDID_CTA_MAX_VIDEO_BLOCK_ENTRIES: usize = 63;

/// The maximum number of SAD entries in an audio data block.
pub const EDID_CTA_MAX_AUDIO_BLOCK_ENTRIES: usize = 21;

/// The maximum number of Capability Bit Map entries in a YCbCr 4:2:0 video data
/// block.
pub const EDID_CTA_MAX_YCBCR420_CAP_MAP_BLOCK_ENTRIES: usize = 63;

/// The maximum number of Short InfoFrame Descriptor or Short Vendor-Specific
/// InfoFrame Descriptor entries in a InfoFrame data block.
pub const EDID_CTA_INFOFRAME_BLOCK_ENTRIES: usize = 61;

/// The maximum number of Speaker Location Descriptors in a Speaker Location data
/// block.
pub const EDID_CTA_MAX_SPEAKER_LOCATION_BLOCK_ENTRIES: usize = 31;

/// The maximum number of SVR entries in a video format preference block.
pub const EDID_CTA_MAX_VIDEO_FORMAT_PREF_BLOCK_ENTRIES: usize = 63;

/// The maximum number of format entries in a HDMI audio block.
pub const EDID_CTA_MAX_HDMI_AUDIO_BLOCK_ENTRIES: usize = 15;

const CTA_HEADER_SIZE: usize = 4;
const CTA_DTD_END: usize = 127;
const CTA_SAD_SIZE: usize = 3;
const CTA_HDMI_AUDIO_3D_DESCRIPTOR_SIZE: usize = 4;

const IEEE_OUI_DOLBY: u32 = 0x00D046;
const IEEE_OUI_HDR10PLUS: u32 = 0x90848B;
const IEEE_OUI_HDMI: u32 = 0x000C03;
const IEEE_OUI_HDMI_FORUM: u32 = 0xC45DD8;

open_enum! {
    /// `enum di_cta_video_format_picture_aspect_ratio`.
    pub struct VideoFormatPictureAspectRatio {
        R4_3 = 0,
        R16_9 = 1,
        R64_27 = 2,
        R256_135 = 3,
    }
}

open_enum! {
    /// `enum di_cta_video_format_sync_polarity`.
    pub struct VideoFormatSyncPolarity {
        NEGATIVE = 0,
        POSITIVE = 1,
    }
}

/// A CTA-861 video format (`struct di_cta_video_format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFormat {
    pub vic: u8,
    pub h_active: i32,
    pub v_active: i32,
    pub h_front: i32,
    pub v_front: i32,
    pub h_sync: i32,
    pub v_sync: i32,
    pub h_back: i32,
    pub v_back: i32,
    pub h_sync_polarity: VideoFormatSyncPolarity,
    pub v_sync_polarity: VideoFormatSyncPolarity,
    pub pixel_clock_hz: i64,
    pub interlaced: bool,
    pub picture_aspect_ratio: VideoFormatPictureAspectRatio,
}

/// `di_cta_video_format_from_vic()`: `None` if the VIC is unknown.
pub fn video_format_from_vic(vic: u8) -> Option<&'static VideoFormat> {
    // PORT: upstream compares with `>`, which reads one entry past the table
    // for `vic == len`; the bound here is exclusive.
    let format = VIDEO_FORMATS.get(usize::from(vic))?;
    if format.vic == 0 {
        return None;
    }
    Some(format)
}

/// An HDMI video format (`struct di_cta_hdmi_video_format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HdmiVideoFormat {
    pub vic: u8,
    pub h_active: i32,
    pub v_active: i32,
    pub h_front: i32,
    pub v_front: i32,
    pub h_sync: i32,
    pub v_sync: i32,
    pub h_back: i32,
    pub v_back: i32,
    pub pixel_clock_hz: i64,
}

/// `di_cta_hdmi_video_format_from_hdmi_vic()`: `None` if the HDMI VIC is unknown.
pub fn hdmi_video_format_from_hdmi_vic(hdmi_vic: u8) -> Option<&'static HdmiVideoFormat> {
    HDMI_VIDEO_FORMATS.iter().find(|f| f.vic == hdmi_vic)
}

/// `struct di_edid_cta_flags`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CtaFlags {
    /// Sink underscans IT Video Formats by default.
    pub it_underscan: bool,
    /// Sink supports Basic Audio.
    pub basic_audio: bool,
    /// Sink supports YCbCr 4:4:4 in addition to RGB.
    pub ycc444: bool,
    /// Sink supports YCbCr 4:2:2 in addition to RGB.
    pub ycc422: bool,
    /// Total number of native detailed timing descriptors.
    pub native_dtds: i32,
}

open_enum! {
    /// `enum di_cta_data_block_tag`.
    pub struct DataBlockTag {
        AUDIO = 1,
        VIDEO = 2,
        SPEAKER_ALLOC = 3,
        VESA_DISPLAY_TRANSFER_CHARACTERISTIC = 4,
        VIDEO_FORMAT = 5,
        VIDEO_CAP = 6,
        VESA_DISPLAY_DEVICE = 7,
        COLORIMETRY = 8,
        HDR_STATIC_METADATA = 9,
        HDR_DYNAMIC_METADATA = 10,
        NATIVE_VIDEO_RESOLUTION = 11,
        VIDEO_FORMAT_PREF = 12,
        YCBCR420 = 13,
        YCBCR420_CAP_MAP = 14,
        HDMI_AUDIO = 15,
        ROOM_CONFIG = 16,
        SPEAKER_LOCATION = 17,
        INFOFRAME = 18,
        DISPLAYID_VIDEO_TIMING_VII = 19,
        DISPLAYID_VIDEO_TIMING_VIII = 20,
        DISPLAYID_VIDEO_TIMING_X = 21,
        HDMI_EDID_EXT_OVERRIDE = 22,
        HDMI_SINK_CAP = 23,
        VENDOR_HDMI = 24,
        DOLBY_VIDEO = 25,
        HDR10PLUS = 26,
        VENDOR_HDMI_FORUM = 27,
    }
}

open_enum! {
    /// `enum di_cta_audio_format`.
    pub struct AudioFormat {
        LPCM = 1,
        AC3 = 2,
        MPEG1 = 3,
        MP3 = 4,
        MPEG2 = 5,
        AAC_LC = 6,
        DTS = 7,
        ATRAC = 8,
        ONE_BIT_AUDIO = 9,
        ENHANCED_AC3 = 10,
        DTS_HD = 11,
        MAT = 12,
        DST = 13,
        WMA_PRO = 14,
        MPEG4_HE_AAC = 15,
        MPEG4_HE_AAC_V2 = 16,
        MPEG4_AAC_LC = 17,
        DRA = 18,
        MPEG4_HE_AAC_MPEG_SURROUND = 19,
        MPEG4_AAC_LC_MPEG_SURROUND = 20,
        MPEGH_3D = 21,
        AC4 = 22,
        LPCM_3D = 23,
    }
}

/// `struct di_cta_sad_sample_rates`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadSampleRates {
    pub has_192_khz: bool,
    pub has_176_4_khz: bool,
    pub has_96_khz: bool,
    pub has_88_2_khz: bool,
    pub has_48_khz: bool,
    pub has_44_1_khz: bool,
    pub has_32_khz: bool,
}

open_enum! {
    /// `enum di_cta_sad_mpegh_3d_level`.
    pub struct SadMpegh3dLevel {
        UNSPECIFIED = 0,
        LEVEL_1 = 1,
        LEVEL_2 = 2,
        LEVEL_3 = 3,
        LEVEL_4 = 4,
        LEVEL_5 = 5,
    }
}

/// `struct di_cta_sad_mpegh_3d`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadMpegh3d {
    pub level: SadMpegh3dLevel,
    pub low_complexity_profile: bool,
    pub baseline_profile: bool,
}

/// `struct di_cta_sad_mpeg_aac`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadMpegAac {
    pub has_frame_length_960: bool,
    pub has_frame_length_1024: bool,
}

open_enum! {
    /// `enum di_cta_sad_mpeg_surround_signaling`.
    pub struct SadMpegSurroundSignaling {
        IMPLICIT = 0,
        IMPLICIT_AND_EXPLICIT = 1,
    }
}

/// `struct di_cta_sad_mpeg_surround`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadMpegSurround {
    pub signaling: SadMpegSurroundSignaling,
}

/// `struct di_cta_sad_mpeg_aac_le`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadMpegAacLe {
    pub supports_multichannel_sound: bool,
}

/// `struct di_cta_sad_lpcm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadLpcm {
    pub has_sample_size_24_bits: bool,
    pub has_sample_size_20_bits: bool,
    pub has_sample_size_16_bits: bool,
}

/// `struct di_cta_sad_enhanced_ac3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadEnhancedAc3 {
    pub supports_joint_object_coding: bool,
    /// Upstream's spelling of the field is `supports_joint_object_coding_ACMOD28`.
    pub supports_joint_object_coding_acmod28: bool,
}

/// `struct di_cta_sad_mat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadMat {
    pub supports_object_audio_and_channel_based: bool,
    pub requires_hash_calculation: bool,
}

/// `struct di_cta_sad_wma_pro`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SadWmaPro {
    pub profile: i32,
}

/// A Short Audio Descriptor (`struct di_cta_sad`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sad {
    pub format: AudioFormat,
    pub max_channels: i32,
    pub supported_sample_rates: SadSampleRates,
    pub max_bitrate_kbs: i32,
    pub lpcm: Option<SadLpcm>,
    pub mpegh_3d: Option<SadMpegh3d>,
    pub mpeg_aac: Option<SadMpegAac>,
    pub mpeg_surround: Option<SadMpegSurround>,
    pub mpeg_aac_le: Option<SadMpegAacLe>,
    pub enhanced_ac3: Option<SadEnhancedAc3>,
    pub mat: Option<SadMat>,
    pub wma_pro: Option<SadWmaPro>,
}

/// `struct di_cta_audio_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioBlock {
    pub sads: Vec<Sad>,
}

/// `struct di_cta_speaker_allocation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpeakerAllocation {
    pub flw_frw: bool,
    pub flc_frc: bool,
    pub bc: bool,
    pub bl_br: bool,
    pub fc: bool,
    pub lfe1: bool,
    pub fl_fr: bool,
    pub tpsil_tpsir: bool,
    pub sil_sir: bool,
    pub tpbc: bool,
    pub lfe2: bool,
    pub ls_rs: bool,
    pub tpfc: bool,
    pub tpc: bool,
    pub tpfl_tpfr: bool,
    pub btfl_btfr: bool,
    pub btfc: bool,
    pub tpbl_tpbr: bool,
}

/// `struct di_cta_speaker_alloc_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpeakerAllocBlock {
    pub speakers: SpeakerAllocation,
}

open_enum! {
    /// `enum di_cta_video_cap_over_underscan`.
    pub struct VideoCapOverUnderscan {
        UNKNOWN_OVER_UNDERSCAN = 0x00,
        ALWAYS_OVERSCAN = 0x01,
        ALWAYS_UNDERSCAN = 0x02,
        BOTH_OVER_UNDERSCAN = 0x03,
    }
}

/// `struct di_cta_video_cap_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoCapBlock {
    pub selectable_ycc_quantization_range: bool,
    pub selectable_rgb_quantization_range: bool,
    pub pt_over_underscan: VideoCapOverUnderscan,
    pub it_over_underscan: VideoCapOverUnderscan,
    pub ce_over_underscan: VideoCapOverUnderscan,
}

open_enum! {
    /// `enum di_cta_vesa_display_device_interface_type`.
    pub struct VesaDisplayDeviceInterfaceType {
        VGA = 0,
        NAVI_V = 1,
        NAVI_D = 2,
        LVDS = 3,
        RSDS = 4,
        DVI_D = 5,
        DVI_I_ANALOG = 6,
        DVI_I_DIGITAL = 7,
        HDMI_A = 8,
        HDMI_B = 9,
        MDDI = 10,
        DISPLAYPORT = 11,
        IEEE_1394 = 12,
        M1_ANALOG = 13,
        M1_DIGITAL = 14,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_content_protection`.
    pub struct VesaDisplayDeviceContentProtection {
        NONE = 0x00,
        HDCP = 0x01,
        DTCP = 0x02,
        DPCP = 0x03,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_default_orientation`.
    pub struct VesaDisplayDeviceDefaultOrientation {
        LANDSCAPE = 0,
        PORTAIT = 1,
        UNFIXED = 2,
        UNDEFINED = 3,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_rotation_cap`.
    pub struct VesaDisplayDeviceRotationCap {
        NONE = 0,
        DEG90_CLOCKWISE = 1,
        DEG90_COUNTERCLOCKWISE = 2,
        DEG90_EITHER = 3,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_zero_pixel_location`.
    pub struct VesaDisplayDeviceZeroPixelLocation {
        UPPER_LEFT = 0,
        UPPER_RIGHT = 1,
        LOWER_LEFT = 2,
        LOWER_RIGHT = 3,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_scan_direction`.
    pub struct VesaDisplayDeviceScanDirection {
        UNDEFINED = 0,
        FAST_LONG_SLOW_SHORT = 1,
        FAST_SHORT_SLOW_LONG = 2,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_subpixel_layout`.
    pub struct VesaDisplayDeviceSubpixelLayout {
        UNDEFINED = 0x00,
        RGB_VERT = 0x01,
        RGB_HORIZ = 0x02,
        EDID_CHROM_VERT = 0x03,
        EDID_CHROM_HORIZ = 0x04,
        QUAD_RGGB = 0x05,
        QUAD_GBRG = 0x06,
        DELTA_RGB = 0x07,
        MOSAIC = 0x08,
        QUAD_ANY = 0x09,
        FIVE = 0x0A,
        SIX = 0x0B,
        CLAIRVOYANTE_PENTILE = 0x0C,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_dithering_type`.
    pub struct VesaDisplayDeviceDitheringType {
        NONE = 0,
        SPACIAL = 1,
        TEMPORAL = 2,
        SPATIAL_AND_TEMPORAL = 3,
    }
}

/// `struct di_cta_vesa_display_device_additional_primary_chromaticity`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VesaDisplayDeviceAdditionalPrimaryChromaticity {
    pub x: f32,
    pub y: f32,
}

open_enum! {
    /// `enum di_cta_vesa_display_device_frame_rate_conversion`.
    pub struct VesaDisplayDeviceFrameRateConversion {
        NONE = 0,
        SINGLE_BUFFERING = 1,
        DOUBLE_BUFFERING = 2,
        ADVANCED = 3,
    }
}

open_enum! {
    /// `enum di_cta_vesa_display_device_resp_time_transition`.
    pub struct VesaDisplayDeviceRespTimeTransition {
        BLACK_TO_WHITE = 0,
        WHITE_TO_BLACK = 1,
    }
}

/// `struct di_cta_vesa_display_device_block`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VesaDisplayDeviceBlock {
    pub interface_type: VesaDisplayDeviceInterfaceType,
    pub num_channels: i32,
    pub interface_version: i32,
    pub interface_release: i32,
    pub content_protection: VesaDisplayDeviceContentProtection,
    pub min_clock_freq_mhz: i32,
    pub max_clock_freq_mhz: i32,
    pub native_horiz_pixels: i32,
    pub native_vert_pixels: i32,
    pub aspect_ratio: f32,
    pub default_orientation: VesaDisplayDeviceDefaultOrientation,
    pub rotation_cap: VesaDisplayDeviceRotationCap,
    pub zero_pixel_location: VesaDisplayDeviceZeroPixelLocation,
    pub scan_direction: VesaDisplayDeviceScanDirection,
    pub subpixel_layout: VesaDisplayDeviceSubpixelLayout,
    pub horiz_pitch_mm: f32,
    pub vert_pitch_mm: f32,
    pub dithering_type: VesaDisplayDeviceDitheringType,
    pub direct_drive: bool,
    pub overdrive_not_recommended: bool,
    pub deinterlacing: bool,
    pub audio_support: bool,
    pub separate_audio_inputs: bool,
    pub audio_input_override: bool,
    pub audio_delay_provided: bool,
    pub audio_delay_ms: i32,
    pub frame_rate_conversion: VesaDisplayDeviceFrameRateConversion,
    pub frame_rate_range_hz: i32,
    pub frame_rate_native_hz: i32,
    pub bit_depth_interface: i32,
    pub bit_depth_display: i32,
    pub additional_primary_chromaticities_len: usize,
    pub additional_primary_chromaticities: [VesaDisplayDeviceAdditionalPrimaryChromaticity; 3],
    pub resp_time_transition: VesaDisplayDeviceRespTimeTransition,
    pub resp_time_ms: i32,
    pub overscan_horiz_pct: i32,
    pub overscan_vert_pct: i32,
}

/// `struct di_cta_colorimetry_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColorimetryBlock {
    pub xvycc_601: bool,
    pub xvycc_709: bool,
    pub sycc_601: bool,
    pub opycc_601: bool,
    pub oprgb: bool,
    pub bt2020_cycc: bool,
    pub bt2020_ycc: bool,
    pub bt2020_rgb: bool,
    pub st2113_rgb: bool,
    pub ictcp: bool,
}

/// `struct di_cta_hdr_static_metadata_eotfs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrStaticMetadataEotfs {
    pub traditional_sdr: bool,
    pub traditional_hdr: bool,
    pub pq: bool,
    pub hlg: bool,
}

/// `struct di_cta_hdr_static_metadata_descriptors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrStaticMetadataDescriptors {
    pub type1: bool,
}

/// `struct di_cta_hdr_static_metadata_block`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HdrStaticMetadataBlock {
    /// Zero if unset.
    pub desired_content_max_luminance: f32,
    /// Zero if unset.
    pub desired_content_max_frame_avg_luminance: f32,
    /// Zero if unset.
    pub desired_content_min_luminance: f32,
    pub eotfs: HdrStaticMetadataEotfs,
    pub descriptors: HdrStaticMetadataDescriptors,
}

/// `struct di_cta_hdr_dynamic_metadata_type1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrDynamicMetadataType1 {
    pub type_1_hdr_metadata_version: u8,
}

/// `struct di_cta_hdr_dynamic_metadata_type2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrDynamicMetadataType2 {
    pub ts_103_433_spec_version: u8,
    pub ts_103_433_1_capable: bool,
    pub ts_103_433_2_capable: bool,
    pub ts_103_433_3_capable: bool,
}

/// `struct di_cta_hdr_dynamic_metadata_type3` (opaque upstream).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrDynamicMetadataType3 {
    unused: u8,
}

/// `struct di_cta_hdr_dynamic_metadata_type4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrDynamicMetadataType4 {
    pub type_4_hdr_metadata_version: u8,
}

/// `struct di_cta_hdr_dynamic_metadata_type256`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrDynamicMetadataType256 {
    pub graphics_overlay_flag_version: u8,
}

/// `struct di_cta_hdr_dynamic_metadata_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdrDynamicMetadataBlock {
    pub type1: Option<HdrDynamicMetadataType1>,
    pub type2: Option<HdrDynamicMetadataType2>,
    pub type3: Option<HdrDynamicMetadataType3>,
    pub type4: Option<HdrDynamicMetadataType4>,
    pub type256: Option<HdrDynamicMetadataType256>,
}

/// A Short Video Descriptor (`struct di_cta_svd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Svd {
    pub vic: u8,
    /// Index of the SVD in the data block, including the ones that were skipped.
    pub original_index: u8,
    pub native: bool,
}

/// `struct di_cta_video_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoBlock {
    pub svds: Vec<Svd>,
}

/// `struct di_cta_ycbcr420_video_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ycbcr420VideoBlock {
    pub svds: Vec<Svd>,
}

open_enum! {
    /// `enum di_cta_vesa_transfer_characteristics_usage`.
    pub struct VesaTransferCharacteristicsUsage {
        WHITE = 0,
        RED = 1,
        GREEN = 2,
        BLUE = 3,
    }
}

/// `struct di_cta_vesa_transfer_characteristics_block`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VesaTransferCharacteristicsBlock {
    pub usage: VesaTransferCharacteristicsUsage,
    pub points_len: u8,
    pub points: [f32; 32],
}

/// `struct di_cta_ycbcr420_cap_map_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ycbcr420CapMapBlock {
    pub all: bool,
    pub svd_bitmap: [u8; EDID_CTA_MAX_YCBCR420_CAP_MAP_BLOCK_ENTRIES],
}

impl Default for Ycbcr420CapMapBlock {
    fn default() -> Self {
        Self {
            all: false,
            svd_bitmap: [0; EDID_CTA_MAX_YCBCR420_CAP_MAP_BLOCK_ENTRIES],
        }
    }
}

impl Ycbcr420CapMapBlock {
    /// `di_cta_ycbcr420_cap_map_supported()`: whether the SVD at `svd_index`
    /// of the video data block supports YCbCr 4:2:0.
    pub fn supported(&self, svd_index: usize) -> bool {
        if self.all {
            return true;
        }

        let byte = svd_index / 8;
        let bit = svd_index % 8;
        if byte >= EDID_CTA_MAX_YCBCR420_CAP_MAP_BLOCK_ENTRIES {
            return false;
        }

        self.svd_bitmap[byte] & (1 << bit) != 0
    }
}

open_enum! {
    /// `enum di_cta_hdmi_audio_3d_channels`.
    pub struct HdmiAudio3dChannels {
        UNKNOWN = 0,
        CH_10_2 = 1,
        CH_22_2 = 2,
        CH_30_2 = 3,
    }
}

/// `struct di_cta_hdmi_audio_3d`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HdmiAudio3d {
    pub sads: Vec<Sad>,
    pub channels: HdmiAudio3dChannels,
    pub speakers: SpeakerAllocation,
}

/// `struct di_cta_hdmi_audio_multi_stream`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdmiAudioMultiStream {
    pub max_streams: i32,
    pub supports_non_mixed: bool,
}

/// `struct di_cta_hdmi_audio_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HdmiAudioBlock {
    pub multi_stream: Option<HdmiAudioMultiStream>,
    pub audio_3d: Option<HdmiAudio3d>,
}

/// `struct di_cta_hdr10plus_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hdr10plusBlock {
    pub version: i32,
    pub peak_lum: i32,
    pub ff_peak_lum: i32,
}

open_enum! {
    /// `enum di_cta_dolby_video_colorimetry`.
    pub struct DolbyVideoColorimetry {
        BT_709 = 0,
        P3_D65 = 1,
    }
}

open_enum! {
    /// `enum di_cta_dolby_video_yuv444`.
    pub struct DolbyVideoYuv444 {
        NONE = 0,
        BITS_10 = 1,
        BITS_12 = 2,
    }
}

/// `struct di_cta_dolby_video_block_v0`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DolbyVideoBlockV0 {
    pub yuv422_12bit: bool,
    pub global_dimming: bool,
    pub supports_2160p60: bool,
    pub dynamic_metadata_version_major: i32,
    pub dynamic_metadata_version_minor: i32,
    pub target_pq_12b_level_min: i32,
    pub target_pq_12b_level_max: i32,
    pub red_x: f64,
    pub red_y: f64,
    pub green_x: f64,
    pub green_y: f64,
    pub blue_x: f64,
    pub blue_y: f64,
    pub white_x: f64,
    pub white_y: f64,
}

/// `struct di_cta_dolby_video_block_v1`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DolbyVideoBlockV1 {
    pub yuv422_12bit: bool,
    pub global_dimming: bool,
    pub supports_2160p60: bool,
    pub dynamic_metadata_version: i32,
    pub colorimetry: DolbyVideoColorimetry,
    pub target_luminance_min: f64,
    pub target_luminance_max: f64,
    pub mode_low_latency: bool,
    pub unique_primaries: bool,
    pub red_x: f64,
    pub red_y: f64,
    pub green_x: f64,
    pub green_y: f64,
    pub blue_x: f64,
    pub blue_y: f64,
}

/// `struct di_cta_dolby_video_block_v2`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DolbyVideoBlockV2 {
    pub yuv422_12bit: bool,
    pub global_dimming: bool,
    pub dynamic_metadata_version: i32,
    pub backlight_control: bool,
    pub backlight_luminance_min: f64,
    pub mode_standard: bool,
    pub mode_low_latency_hdmi: bool,
    pub yuv444: DolbyVideoYuv444,
    pub target_pq_12b_level_min: i32,
    pub target_pq_12b_level_max: i32,
    pub red_x: f64,
    pub red_y: f64,
    pub green_x: f64,
    pub green_y: f64,
    pub blue_x: f64,
    pub blue_y: f64,
}

open_enum! {
    /// `enum di_cta_dolby_video_version`.
    pub struct DolbyVideoVersion {
        VERSION0 = 0,
        VERSION1 = 1,
        VERSION2 = 2,
    }
}

/// `struct di_cta_dolby_video_block`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DolbyVideoBlock {
    pub version: DolbyVideoVersion,
    pub v0: Option<DolbyVideoBlockV0>,
    pub v1: Option<DolbyVideoBlockV1>,
    pub v2: Option<DolbyVideoBlockV2>,
}

open_enum! {
    /// `enum di_cta_infoframe_type`.
    pub struct InfoframeType {
        AUXILIARY_VIDEO_INFORMATION = 0,
        SOURCE_PRODUCT_DESCRIPTION = 1,
        AUDIO = 2,
        MPEG_SOURCE = 3,
        NTSC_VBI = 4,
        DYNAMIC_RANGE_AND_MASTERING = 5,
    }
}

/// `struct di_cta_infoframe_descriptor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InfoframeDescriptor {
    pub type_: InfoframeType,
}

/// `struct di_cta_infoframe_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InfoframeBlock {
    pub num_simultaneous_vsifs: i32,
    pub infoframes: Vec<InfoframeDescriptor>,
}

/// `struct di_cta_room_configuration_block`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RoomConfigurationBlock {
    pub speakers: SpeakerAllocation,
    pub speaker_count: i32,
    pub has_speaker_location_descriptors: bool,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
    pub display_x: f64,
    pub display_y: f64,
    pub display_z: f64,
}

open_enum! {
    /// `enum di_cta_speaker_placement`.
    pub struct SpeakerPlacement {
        FL = 0x00,
        FR = 0x01,
        FC = 0x02,
        LFE1 = 0x03,
        BL = 0x04,
        BR = 0x05,
        FLC = 0x06,
        FRC = 0x07,
        BC = 0x08,
        LFE2 = 0x09,
        SIL = 0x0a,
        SIR = 0x0b,
        TPFL = 0x0c,
        TPFR = 0x0d,
        TPFC = 0x0e,
        TPC = 0x0f,
        TPBL = 0x10,
        TPBR = 0x11,
        TPSIL = 0x12,
        TPSIR = 0x13,
        TPBC = 0x14,
        BTFC = 0x15,
        BTFL = 0x16,
        BRFR = 0x17,
        FLW = 0x18,
        FRW = 0x19,
        LS = 0x1a,
        RS = 0x1b,
    }
}

/// `struct di_cta_speaker_location_descriptor`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpeakerLocationDescriptor {
    pub channel_index: i32,
    pub is_active: bool,
    pub has_coords: bool,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub speaker_id: SpeakerPlacement,
}

/// `struct di_cta_speaker_location_block`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpeakerLocationBlock {
    pub locations: Vec<SpeakerLocationDescriptor>,
}

/// `struct di_cta_type_vii_timing_block`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TypeViiTimingBlock {
    pub timing: TypeIIiViiTiming,
}

/// `struct di_cta_vendor_hdmi_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VendorHdmiBlock {
    pub source_phys_addr: u16,
    pub supports_ai: bool,
    pub supports_dc_48bit: bool,
    pub supports_dc_36bit: bool,
    pub supports_dc_30bit: bool,
    pub supports_dc_y444: bool,
    pub supports_dvi_dual: bool,
    pub max_tmds_clock: i32,
    pub supports_content_graphics: bool,
    pub supports_content_photo: bool,
    pub supports_content_cinema: bool,
    pub supports_content_game: bool,
    pub has_latency: bool,
    pub has_interlaced_latency: bool,
    pub supports_progressive_video: bool,
    pub supports_progressive_audio: bool,
    pub supports_interlaced_video: bool,
    pub supports_interlaced_audio: bool,
    pub progressive_video_latency: i32,
    pub progressive_audio_latency: i32,
    pub interlaced_video_latency: i32,
    pub interlaced_audio_latency: i32,
    /// HDMI VICs.
    pub vics: Vec<u8>,
}

open_enum! {
    /// `enum di_cta_hdmi_frl`.
    pub struct HdmiFrl {
        UNSUPPORTED = 0,
        GBPS3_LANES3 = 1,
        GBPS6_LANES3 = 2,
        GBPS6_LANES4 = 3,
        GBPS8_LANES4 = 4,
        GBPS10_LANES4 = 5,
        GBPS12_LANES4 = 6,
    }
}

open_enum! {
    /// `enum di_cta_hdmi_dsc_max_slices`.
    pub struct HdmiDscMaxSlices {
        UNSUPPORTED = 0,
        SLICES1_340MHZ = 1,
        SLICES2_340MHZ = 2,
        SLICES4_340MHZ = 3,
        SLICES8_340MHZ = 4,
        SLICES8_400MHZ = 5,
        SLICES12_400MHZ = 6,
        SLICES16_400MHZ = 7,
    }
}

/// `struct di_cta_hdmi_dsc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdmiDsc {
    pub supports_10bpc: bool,
    pub supports_12bpc: bool,
    pub supports_all_bpc: bool,
    pub supports_native_420: bool,
    pub max_slices: HdmiDscMaxSlices,
    pub max_frl_rate: HdmiFrl,
    pub max_total_chunk_bytes: i32,
}

/// `struct di_cta_hdmi_scds`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdmiScds {
    pub version: i32,
    pub max_tmds_char_rate_mhz: i32,
    pub supports_3d_osd_disparity: bool,
    pub supports_3d_dual_view: bool,
    pub supports_3d_independent_view: bool,
    pub supports_lte_340mcsc_scramble: bool,
    pub supports_ccbpci: bool,
    pub supports_cable_status: bool,
    pub supports_scdc_read_request: bool,
    pub supports_scdc: bool,
    pub supports_dc_30bit_420: bool,
    pub supports_dc_36bit_420: bool,
    pub supports_dc_48bit_420: bool,
    pub supports_uhd_vic: bool,
    pub max_frl_rate: HdmiFrl,
    pub supports_fapa_start_location: bool,
    pub supports_allm: bool,
    pub supports_fva: bool,
    pub supports_neg_mvrr: bool,
    pub supports_cinema_vrr: bool,
    pub m_delta: bool,
    pub supports_qms: bool,
    pub supports_fapa_end_extended: bool,
    pub vrr_min_hz: i32,
    pub vrr_max_hz: i32,
    pub qms_tfr_min: bool,
    pub qms_tfr_max: bool,
    pub dsc: Option<HdmiDsc>,
}

/// `struct di_cta_vendor_hdmi_forum_block`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VendorHdmiForumBlock {
    pub scds: HdmiScds,
}

/// `struct di_cta_hdmi_forum_sink_cap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HdmiForumSinkCap {
    pub scds: HdmiScds,
}

open_enum! {
    /// `enum di_cta_svr_type`.
    pub struct SvrType {
        VIC = 0,
        DTD_INDEX = 1,
        T7T10VTDB = 2,
        FIRST_T8VTDB = 3,
    }
}

/// A Short Video Reference (`struct di_cta_svr`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Svr {
    pub type_: SvrType,
    pub vic: u8,
    pub dtd_index: u8,
    pub t7_t10_vtdb_index: u8,
}

/// `struct di_cta_video_format_pref_block`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoFormatPrefBlock {
    pub svrs: Vec<Svr>,
}

/// The payload of a data block: the tagged union of `struct di_cta_data_block`.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum DataBlockData {
    /// Blocks upstream recognizes but does not parse.
    #[default]
    None,
    Video(VideoBlock),
    Ycbcr420(Ycbcr420VideoBlock),
    Audio(AudioBlock),
    SpeakerAlloc(SpeakerAllocBlock),
    VideoCap(VideoCapBlock),
    VesaDisplayDevice(VesaDisplayDeviceBlock),
    Colorimetry(ColorimetryBlock),
    HdrStaticMetadata(HdrStaticMetadataBlock),
    HdrDynamicMetadata(HdrDynamicMetadataBlock),
    VesaTransferCharacteristics(VesaTransferCharacteristicsBlock),
    Ycbcr420CapMap(Ycbcr420CapMapBlock),
    HdmiAudio(HdmiAudioBlock),
    Infoframe(InfoframeBlock),
    RoomConfig(RoomConfigurationBlock),
    SpeakerLocation(SpeakerLocationBlock),
    VideoFormatPref(VideoFormatPrefBlock),
    DidViiTiming(TypeViiTimingBlock),
    VendorHdmi(VendorHdmiBlock),
    Hdr10plus(Hdr10plusBlock),
    DolbyVideo(DolbyVideoBlock),
    HdmiSinkCap(HdmiForumSinkCap),
    VendorHdmiForum(VendorHdmiForumBlock),
}

/// A CTA-861 data block (`struct di_cta_data_block`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DataBlock {
    pub tag: DataBlockTag,
    pub data: DataBlockData,
}

macro_rules! data_block_getter {
    ($(#[$meta:meta])* $name:ident, $variant:ident, $ty:ty) => {
        $(#[$meta])*
        pub fn $name(&self) -> Option<&$ty> {
            match &self.data {
                DataBlockData::$variant(b) => Some(b),
                _ => None,
            }
        }
    };
}

impl DataBlock {
    /// `di_cta_data_block_get_tag()`.
    pub fn get_tag(&self) -> DataBlockTag {
        self.tag
    }

    data_block_getter!(
        /// `di_cta_data_block_get_video()`.
        get_video, Video, VideoBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_ycbcr420_video()`.
        get_ycbcr420_video, Ycbcr420, Ycbcr420VideoBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_video_format_pref()`.
        get_video_format_pref, VideoFormatPref, VideoFormatPrefBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_audio()`.
        get_audio, Audio, AudioBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_speaker_alloc()`.
        get_speaker_alloc, SpeakerAlloc, SpeakerAllocBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_colorimetry()`.
        get_colorimetry, Colorimetry, ColorimetryBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_hdr_static_metadata()`.
        get_hdr_static_metadata, HdrStaticMetadata, HdrStaticMetadataBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_hdr_dynamic_metadata()`.
        get_hdr_dynamic_metadata, HdrDynamicMetadata, HdrDynamicMetadataBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_video_cap()`.
        get_video_cap, VideoCap, VideoCapBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_vesa_display_device()`.
        get_vesa_display_device, VesaDisplayDevice, VesaDisplayDeviceBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_ycbcr420_cap_map()`.
        get_ycbcr420_cap_map, Ycbcr420CapMap, Ycbcr420CapMapBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_hdmi_audio()`.
        get_hdmi_audio, HdmiAudio, HdmiAudioBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_infoframe()`.
        get_infoframe, Infoframe, InfoframeBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_speaker_locations()`.
        get_speaker_locations, SpeakerLocation, SpeakerLocationBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_did_type_vii_timing()`.
        get_did_type_vii_timing, DidViiTiming, TypeViiTimingBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_hdr10plus()`.
        get_hdr10plus, Hdr10plus, Hdr10plusBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_dolby_video()`.
        get_dolby_video, DolbyVideo, DolbyVideoBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_vesa_transfer_characteristics()`.
        get_vesa_transfer_characteristics, VesaTransferCharacteristics, VesaTransferCharacteristicsBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_room_configuration()`.
        get_room_configuration, RoomConfig, RoomConfigurationBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_vendor_hdmi()`.
        get_vendor_hdmi, VendorHdmi, VendorHdmiBlock
    );
    data_block_getter!(
        /// `di_cta_data_block_get_hdmi_sink_cap()`.
        get_hdmi_sink_cap, HdmiSinkCap, HdmiForumSinkCap
    );
    data_block_getter!(
        /// `di_cta_data_block_get_vendor_hdmi_forum()`.
        get_vendor_hdmi_forum, VendorHdmiForum, VendorHdmiForumBlock
    );
}

/// A parsed CTA-861 extension block (`struct di_edid_cta`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cta {
    pub revision: i32,
    pub flags: CtaFlags,
    pub data_blocks: Vec<DataBlock>,
    pub detailed_timing_defs: Vec<DetailedTimingDef>,
}

/// The context of the data block parsers (`struct di_cta`): the revision, the
/// flags and the logger of the structure being parsed.
pub(crate) struct Ctx<'l, 'a> {
    pub(crate) revision: i32,
    /// The flags of the EDID CTA extension block, `None` for data blocks
    /// outside one (such as those of a DisplayID v2 CTA-861 data block).
    pub(crate) flags: Option<CtaFlags>,
    pub(crate) logger: &'l mut Logger<'a>,
}

impl Ctx<'_, '_> {
    fn add_failure(&mut self, args: fmt::Arguments<'_>) {
        self.logger.add_failure(args);
    }

    fn add_failure_until(&mut self, revision: i32, args: fmt::Arguments<'_>) {
        self.logger.add_failure_until(self.revision, revision, args);
    }
}

macro_rules! fail {
    ($cx:expr, $($arg:tt)*) => {
        $cx.add_failure(format_args!($($arg)*))
    };
}

macro_rules! fail_until {
    ($cx:expr, $revision:expr, $($arg:tt)*) => {
        $cx.add_failure_until($revision, format_args!($($arg)*))
    };
}

fn parse_svd(cx: &mut Ctx<'_, '_>, raw: u8, original_index: u8, prefix: &str) -> Option<Svd> {
    if raw == 0 || raw == 128 || raw >= 254 {
        fail_until!(cx, 3, "{}: Unknown VIC {}.", prefix, raw);
        None
    } else if raw <= 127 || raw >= 193 {
        Some(Svd {
            vic: raw,
            original_index,
            native: false,
        })
    } else {
        Some(Svd {
            vic: get_bit_range(raw, 6, 0),
            original_index,
            native: true,
        })
    }
}

fn parse_video_block(cx: &mut Ctx<'_, '_>, video: &mut VideoBlock, data: &[u8]) -> bool {
    let size = data.len();
    if size == 0 {
        fail!(cx, "Video Data Block: Empty Data Block");
    }

    assert!(size < (1 << 8));
    for (i, &raw) in data.iter().enumerate() {
        let Some(svd) = parse_svd(cx, raw, i as u8, "Video Data Block") else {
            continue;
        };
        assert!(video.svds.len() < EDID_CTA_MAX_VIDEO_BLOCK_ENTRIES);
        video.svds.push(svd);
    }

    true
}

fn hdmi_latency_from_raw(cx: &mut Ctx<'_, '_>, block_name: &str, type_: &str, raw: u8) -> i32 {
    if raw == 0 {
        // Latency unknown
        return 0;
    }
    if raw == 255 {
        // Not supported
        return 0;
    }
    if raw > 251 {
        fail!(
            cx,
            "{}: {} latency byte is {}, but the ceil supported by spec is 251.",
            block_name,
            type_,
            raw
        );
        return 0;
    }

    2 * (i32::from(raw) - 1)
}

fn parse_vendor_hdmi_block(cx: &mut Ctx<'_, '_>, block: &mut VendorHdmiBlock, data: &[u8]) -> bool {
    // Upstream indexes with the offset of the HDMI-specific data in the
    // original data block; `data` here is the block with the three OUI bytes.
    let size = data.len();
    let block_name = "Vendor-Specific Data Block (HDMI), OUI 00-0C-03";

    if size < 5 {
        fail!(cx, "{}: Empty Data Block", block_name);
        return false;
    }

    block.source_phys_addr = (u16::from(data[3]) << 8) | u16::from(data[4]);
    if size < 6 {
        return true;
    }

    block.supports_ai = has_bit(data[5], 7);
    block.supports_dc_48bit = has_bit(data[5], 6);
    block.supports_dc_36bit = has_bit(data[5], 5);
    block.supports_dc_30bit = has_bit(data[5], 4);
    block.supports_dc_y444 = has_bit(data[5], 3);
    if get_bit_range(data[5], 2, 1) != 0 {
        fail!(cx, "{}: Bits 2 and 1 of byte 6 are reserved.", block_name);
    }
    block.supports_dvi_dual = has_bit(data[5], 0);
    if size < 7 {
        return true;
    }

    block.max_tmds_clock = i32::from(data[6]) * 5;
    if size < 8 {
        return true;
    }

    block.supports_content_game = has_bit(data[7], 3);
    block.supports_content_cinema = has_bit(data[7], 2);
    block.supports_content_photo = has_bit(data[7], 1);
    block.supports_content_graphics = has_bit(data[7], 0);
    block.has_latency = has_bit(data[7], 7);
    block.has_interlaced_latency = has_bit(data[7], 6);
    if has_bit(data[7], 4) {
        fail!(cx, "{}: Bit 4 of byte 8 is reserved.", block_name);
    }

    if block.has_interlaced_latency && !block.has_latency {
        fail!(
            cx,
            "{}: Interlaced Latency support flag set, but Latency support flag is not",
            block_name
        );
        return false;
    }

    let mut index = 8usize;
    if block.has_latency {
        if size <= index + 1 {
            // We need two bytes
            fail!(
                cx,
                "{}: Latency support flag set, but bytes are missing",
                block_name
            );
            return false;
        }

        let val = data[index];
        index += 1;
        block.supports_progressive_video = val != 255;
        block.progressive_video_latency = hdmi_latency_from_raw(cx, block_name, "Video", val);

        let val = data[index];
        index += 1;
        block.supports_progressive_audio = val != 255;
        block.progressive_audio_latency = hdmi_latency_from_raw(cx, block_name, "Audio", val);
    }

    if block.has_interlaced_latency {
        if size <= index + 1 {
            fail!(
                cx,
                "{}: Interlaced Latency support flag set, but bytes are missing",
                block_name
            );
            return false;
        }

        let val = data[index];
        index += 1;
        block.supports_interlaced_video = val != 255;
        block.interlaced_video_latency =
            hdmi_latency_from_raw(cx, block_name, "Interlaced Video", val);

        let val = data[index];
        index += 1;
        block.supports_interlaced_audio = val != 255;
        block.interlaced_audio_latency =
            hdmi_latency_from_raw(cx, block_name, "Interlaced Audio", val);
    }

    // Skip the 3D present and the Image Size bits.
    if size <= index {
        return true;
    }
    index += 1;

    if size <= index {
        return true;
    }

    let mut len_vic = usize::from(get_bit_range(data[index], 7, 5));
    index += 1;
    if len_vic == 0 {
        fail!(
            cx,
            "{}: Extended Video Details flag but HDMI VIC list size 0",
            block_name
        );
        return false;
    }

    if size < index + len_vic {
        fail!(
            cx,
            "{}: HDMI VIC list size {} does not fit block of size {}",
            block_name,
            len_vic,
            size
        );
        len_vic = size - index;
    }

    for _ in 0..len_vic {
        let val = data[index];
        index += 1;
        if !(1..=4).contains(&val) {
            fail!(cx, "{}: HDMI VIC {} is invalid", block_name, val);
            continue;
        }
        block.vics.push(val);
    }

    true
}

fn parse_hdmi_frl(value: u8) -> Option<HdmiFrl> {
    match HdmiFrl(u32::from(value)) {
        f @ (HdmiFrl::UNSUPPORTED
        | HdmiFrl::GBPS3_LANES3
        | HdmiFrl::GBPS6_LANES3
        | HdmiFrl::GBPS6_LANES4
        | HdmiFrl::GBPS8_LANES4
        | HdmiFrl::GBPS10_LANES4
        | HdmiFrl::GBPS12_LANES4) => Some(f),
        _ => None,
    }
}

fn parse_hdmi_scds(
    cx: &mut Ctx<'_, '_>,
    scds: &mut HdmiScds,
    data: &[u8],
    block_name: &str,
) -> bool {
    // Upstream indexes with the offset of the SCDS in the original data block;
    // `data` here starts at the OUI (or the extended tag for the sink
    // capability block), one byte before the version.
    let size = data.len();
    let mut dsc = HdmiDsc::default();

    if size < 7 {
        fail!(cx, "{}: Empty Data Block", block_name);
        return false;
    }

    scds.version = i32::from(data[3]);
    if scds.version != 1 {
        fail!(cx, "{}: Unsupported version {}.", block_name, scds.version);
        return false;
    }

    scds.max_tmds_char_rate_mhz = 5 * i32::from(data[4]);
    if scds.max_tmds_char_rate_mhz != 0 && scds.max_tmds_char_rate_mhz <= 340 {
        fail!(cx, "{}: Max TMDS rate is != 0 and <= 340.", block_name);
    }

    scds.supports_3d_osd_disparity = has_bit(data[5], 0);
    scds.supports_3d_dual_view = has_bit(data[5], 1);
    scds.supports_3d_independent_view = has_bit(data[5], 2);
    scds.supports_lte_340mcsc_scramble = has_bit(data[5], 3);
    scds.supports_ccbpci = has_bit(data[5], 4);
    scds.supports_cable_status = has_bit(data[5], 5);
    scds.supports_scdc_read_request = has_bit(data[5], 6);
    scds.supports_scdc = has_bit(data[5], 7);

    scds.supports_dc_30bit_420 = has_bit(data[6], 0);
    scds.supports_dc_36bit_420 = has_bit(data[6], 1);
    scds.supports_dc_48bit_420 = has_bit(data[6], 2);
    scds.supports_uhd_vic = has_bit(data[6], 3);

    let max_frl_rate = get_bit_range(data[6], 7, 4);
    match parse_hdmi_frl(max_frl_rate) {
        Some(f) => scds.max_frl_rate = f,
        None => fail!(
            cx,
            "{}: Unknown Max Fixed Rate Link (0x{:02x}).",
            block_name,
            max_frl_rate
        ),
    }

    if HdmiFrl(u32::from(max_frl_rate)) == HdmiFrl::GBPS3_LANES3
        && scds.max_tmds_char_rate_mhz < 300
    {
        fail!(
            cx,
            "{}: Max Fixed Rate Link is 1, but Max TMDS rate < 300.",
            block_name
        );
    }
    if HdmiFrl(u32::from(max_frl_rate)) >= HdmiFrl::GBPS6_LANES3
        && scds.max_tmds_char_rate_mhz != 600
    {
        fail!(
            cx,
            "{}: Max Fixed Rate Link is >= 2, but Max TMDS rate != 600.",
            block_name
        );
    }

    if size < 8 {
        return true;
    }

    scds.supports_fapa_start_location = has_bit(data[7], 0);
    scds.supports_allm = has_bit(data[7], 1);
    scds.supports_fva = has_bit(data[7], 2);
    scds.supports_neg_mvrr = has_bit(data[7], 3);
    scds.supports_cinema_vrr = has_bit(data[7], 4);
    if scds.supports_cinema_vrr {
        fail!(
            cx,
            "{}: CinemaVRR is deprecated and must be cleared.",
            block_name
        );
    }
    scds.m_delta = has_bit(data[7], 5);
    scds.supports_qms = has_bit(data[7], 6);
    scds.supports_fapa_end_extended = has_bit(data[7], 7);

    if size < 10 {
        return true;
    }

    scds.vrr_min_hz = range_i32(data[8], 5, 0);
    scds.vrr_max_hz = (range_i32(data[8], 7, 6) << 8) | i32::from(data[9]);
    if scds.vrr_min_hz > 48 {
        fail!(cx, "{}: VRRmin > 48.", block_name);
    }
    if scds.vrr_min_hz == 0 && scds.vrr_max_hz != 0 {
        fail!(cx, "{}: VRRmin == 0, but VRRmax isn't.", block_name);
    }
    if scds.vrr_max_hz < 100 {
        fail!(cx, "{}: VRRmax < 100.", block_name);
    }

    if size < 13 {
        return true;
    }

    dsc.supports_10bpc = has_bit(data[10], 0);
    dsc.supports_12bpc = has_bit(data[10], 1);
    dsc.supports_all_bpc = has_bit(data[10], 3);
    scds.qms_tfr_min = has_bit(data[10], 4);
    scds.qms_tfr_max = has_bit(data[10], 5);
    if scds.qms_tfr_min && !scds.supports_qms {
        fail!(cx, "{}: QMS_TFR_min is set but QMS is not.", block_name);
    }
    if scds.qms_tfr_max && !scds.supports_qms {
        fail!(cx, "{}: QMS_TFR_max is set but QMS is not.", block_name);
    }
    dsc.supports_native_420 = has_bit(data[10], 6);
    if has_bit(data[10], 2) {
        fail!(cx, "{}: DSC_16bpc bit is reserved.", block_name);
    }
    if get_bit_range(data[10], 5, 4) != 0 {
        fail!(cx, "{}: Bits 4 and 5 of byte 11 are reserved.", block_name);
    }

    let max_slices = get_bit_range(data[11], 3, 0);
    match HdmiDscMaxSlices(u32::from(max_slices)) {
        s @ (HdmiDscMaxSlices::UNSUPPORTED
        | HdmiDscMaxSlices::SLICES1_340MHZ
        | HdmiDscMaxSlices::SLICES2_340MHZ
        | HdmiDscMaxSlices::SLICES4_340MHZ
        | HdmiDscMaxSlices::SLICES8_340MHZ
        | HdmiDscMaxSlices::SLICES8_400MHZ
        | HdmiDscMaxSlices::SLICES12_400MHZ
        | HdmiDscMaxSlices::SLICES16_400MHZ) => dsc.max_slices = s,
        _ => fail!(
            cx,
            "{}: Unknown DSC Max Slices (0x{:02x}).",
            block_name,
            max_slices
        ),
    }

    let max_frl_rate = get_bit_range(data[11], 7, 4);
    match parse_hdmi_frl(max_frl_rate) {
        Some(f) => dsc.max_frl_rate = f,
        None => fail!(
            cx,
            "{}: Unknown Max Fixed Rate Link (0x{:02x}).",
            block_name,
            max_frl_rate
        ),
    }

    dsc.max_total_chunk_bytes = 1024 * (1 + range_i32(data[12], 5, 0));
    if get_bit_range(data[12], 7, 6) != 0 {
        fail!(cx, "{}: Bits 6 and 7 of byte 13 are reserved.", block_name);
    }

    if has_bit(data[10], 7) {
        scds.dsc = Some(dsc);
    } else if data[10] != 0 || data[11] != 0 || data[12] != 0 {
        fail!(
            cx,
            "{}: DSC_1p2 is unset but DSC bits are not zero.",
            block_name
        );
    }

    for (i, &byte) in data.iter().enumerate().skip(13) {
        if byte != 0 {
            // PORT: upstream passes no argument for the %d; the byte index is printed.
            fail!(cx, "{}: Byte {} is reserved.", block_name, i);
        }
    }

    true
}

fn parse_vendor_hdmi_forum_block(
    cx: &mut Ctx<'_, '_>,
    block: &mut VendorHdmiForumBlock,
    data: &[u8],
) -> bool {
    let block_name = "Vendor-Specific Data Block (HDMI Forum), OUI C4-5D-D8";
    parse_hdmi_scds(cx, &mut block.scds, data, block_name)
}

fn parse_hdmi_forum_sink_cap(
    cx: &mut Ctx<'_, '_>,
    block: &mut HdmiForumSinkCap,
    data: &[u8],
) -> bool {
    let block_name = "HDMI Forum Sink Capability Data Block";
    parse_hdmi_scds(cx, &mut block.scds, data, block_name)
}

fn parse_ycbcr420_block(
    cx: &mut Ctx<'_, '_>,
    ycbcr420: &mut Ycbcr420VideoBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size == 0 {
        fail!(cx, "YCbCr 4:2:0 Video Data Block: Empty Data Block");
    }

    assert!(size < (1 << 8));
    for (i, &raw) in data.iter().enumerate() {
        let Some(svd) = parse_svd(cx, raw, i as u8, "YCbCr 4:2:0 Video Data Block") else {
            continue;
        };
        assert!(ycbcr420.svds.len() < EDID_CTA_MAX_VIDEO_BLOCK_ENTRIES);
        ycbcr420.svds.push(svd);
    }

    true
}

fn parse_sad_format(
    cx: &mut Ctx<'_, '_>,
    code: u8,
    code_ext: u8,
    prefix: &str,
) -> Option<AudioFormat> {
    Some(match code {
        0x0 => {
            fail_until!(cx, 3, "{}: Audio Format Code 0x00 is reserved.", prefix);
            return None;
        }
        0x1 => AudioFormat::LPCM,
        0x2 => AudioFormat::AC3,
        0x3 => AudioFormat::MPEG1,
        0x4 => AudioFormat::MP3,
        0x5 => AudioFormat::MPEG2,
        0x6 => AudioFormat::AAC_LC,
        0x7 => AudioFormat::DTS,
        0x8 => AudioFormat::ATRAC,
        0x9 => AudioFormat::ONE_BIT_AUDIO,
        0xA => AudioFormat::ENHANCED_AC3,
        0xB => AudioFormat::DTS_HD,
        0xC => AudioFormat::MAT,
        0xD => AudioFormat::DST,
        0xE => AudioFormat::WMA_PRO,
        0xF => match code_ext {
            0x04 => AudioFormat::MPEG4_HE_AAC,
            0x05 => AudioFormat::MPEG4_HE_AAC_V2,
            0x06 => AudioFormat::MPEG4_AAC_LC,
            0x07 => AudioFormat::DRA,
            0x08 => AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND,
            0x0A => AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND,
            0x0B => AudioFormat::MPEGH_3D,
            0x0C => AudioFormat::AC4,
            0x0D => AudioFormat::LPCM_3D,
            _ => {
                fail_until!(
                    cx,
                    3,
                    "{}: Unknown Audio Ext Format 0x{:02x}.",
                    prefix,
                    code_ext
                );
                return None;
            }
        },
        _ => {
            fail_until!(cx, 3, "{}: Unknown Audio Format 0x{:02x}.", prefix, code);
            return None;
        }
    })
}

fn parse_sad(cx: &mut Ctx<'_, '_>, audio: &mut AudioBlock, data: &[u8]) {
    assert!(data.len() >= CTA_SAD_SIZE);

    let code = get_bit_range(data[0], 6, 3);
    let code_ext = get_bit_range(data[2], 7, 3);
    let Some(format) = parse_sad_format(cx, code, code_ext, "Audio Data Block") else {
        return;
    };

    let mut sad = Sad {
        format,
        ..Default::default()
    };

    match format {
        AudioFormat::LPCM
        | AudioFormat::AC3
        | AudioFormat::MPEG1
        | AudioFormat::MP3
        | AudioFormat::MPEG2
        | AudioFormat::AAC_LC
        | AudioFormat::DTS
        | AudioFormat::ATRAC
        | AudioFormat::ONE_BIT_AUDIO
        | AudioFormat::ENHANCED_AC3
        | AudioFormat::DTS_HD
        | AudioFormat::MAT
        | AudioFormat::DST
        | AudioFormat::WMA_PRO
        | AudioFormat::MPEG4_HE_AAC
        | AudioFormat::MPEG4_HE_AAC_V2
        | AudioFormat::MPEG4_AAC_LC
        | AudioFormat::DRA
        | AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND
        | AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND => {
            sad.max_channels = range_i32(data[0], 2, 0) + 1;
        }
        AudioFormat::LPCM_3D => {
            sad.max_channels = (range_i32(data[0], 2, 0)
                | (range_i32(data[0], 7, 7) << 3)
                | (range_i32(data[1], 7, 7) << 4))
                + 1;
        }
        // MPEG-H 3D Audio and AC-4 have no channel count here.
        _ => {}
    }

    let sample_rates = &mut sad.supported_sample_rates;
    match format {
        AudioFormat::LPCM
        | AudioFormat::AC3
        | AudioFormat::MPEG1
        | AudioFormat::MP3
        | AudioFormat::MPEG2
        | AudioFormat::AAC_LC
        | AudioFormat::DTS
        | AudioFormat::ATRAC
        | AudioFormat::ONE_BIT_AUDIO
        | AudioFormat::ENHANCED_AC3
        | AudioFormat::DTS_HD
        | AudioFormat::MAT
        | AudioFormat::DST
        | AudioFormat::WMA_PRO
        | AudioFormat::DRA
        | AudioFormat::MPEGH_3D
        | AudioFormat::LPCM_3D
        | AudioFormat::MPEG4_HE_AAC
        | AudioFormat::MPEG4_HE_AAC_V2
        | AudioFormat::MPEG4_AAC_LC
        | AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND
        | AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND => {
            // The 192 and 176.4 kHz bits exist for the first group only
            // (upstream falls through from the first group into the second).
            if !matches!(
                format,
                AudioFormat::MPEG4_HE_AAC
                    | AudioFormat::MPEG4_HE_AAC_V2
                    | AudioFormat::MPEG4_AAC_LC
                    | AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND
                    | AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND
            ) {
                sample_rates.has_192_khz = has_bit(data[1], 6);
                sample_rates.has_176_4_khz = has_bit(data[1], 5);
            }
            sample_rates.has_96_khz = has_bit(data[1], 4);
            sample_rates.has_88_2_khz = has_bit(data[1], 3);
            sample_rates.has_48_khz = has_bit(data[1], 2);
            sample_rates.has_44_1_khz = has_bit(data[1], 1);
            sample_rates.has_32_khz = has_bit(data[1], 0);
        }
        AudioFormat::AC4 => {
            sample_rates.has_192_khz = has_bit(data[1], 6);
            sample_rates.has_96_khz = has_bit(data[1], 4);
            sample_rates.has_48_khz = has_bit(data[1], 2);
            sample_rates.has_44_1_khz = has_bit(data[1], 1);
        }
        _ => {}
    }

    match format {
        AudioFormat::AC3
        | AudioFormat::MPEG1
        | AudioFormat::MP3
        | AudioFormat::MPEG2
        | AudioFormat::AAC_LC
        | AudioFormat::DTS
        | AudioFormat::ATRAC => {
            sad.max_bitrate_kbs = i32::from(data[2]) * 8;
        }
        _ => {}
    }

    if matches!(format, AudioFormat::LPCM | AudioFormat::LPCM_3D) {
        sad.lpcm = Some(SadLpcm {
            has_sample_size_24_bits: has_bit(data[2], 2),
            has_sample_size_20_bits: has_bit(data[2], 1),
            has_sample_size_16_bits: has_bit(data[2], 0),
        });
    }

    match format {
        AudioFormat::MPEG4_HE_AAC
        | AudioFormat::MPEG4_HE_AAC_V2
        | AudioFormat::MPEG4_AAC_LC
        | AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND
        | AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND => {
            sad.mpeg_aac = Some(SadMpegAac {
                has_frame_length_1024: has_bit(data[2], 2),
                has_frame_length_960: has_bit(data[2], 1),
            });
        }
        _ => {}
    }

    if format == AudioFormat::MPEG4_AAC_LC {
        sad.mpeg_aac_le = Some(SadMpegAacLe {
            supports_multichannel_sound: has_bit(data[2], 0),
        });
    }

    match format {
        AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND | AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND => {
            sad.mpeg_surround = Some(SadMpegSurround {
                signaling: SadMpegSurroundSignaling(u32::from(has_bit(data[2], 0))),
            });
        }
        _ => {}
    }

    if format == AudioFormat::MPEGH_3D {
        let mut mpegh_3d = SadMpegh3d {
            low_complexity_profile: has_bit(data[2], 0),
            baseline_profile: has_bit(data[2], 1),
            level: SadMpegh3dLevel(u32::from(get_bit_range(data[0], 2, 0))),
        };
        if mpegh_3d.level > SadMpegh3dLevel::LEVEL_5 {
            fail_until!(
                cx,
                3,
                "Unknown MPEG-H 3D Audio Level 0x{:02x}.",
                mpegh_3d.level.0
            );
            mpegh_3d.level = SadMpegh3dLevel::UNSPECIFIED;
        }
        sad.mpegh_3d = Some(mpegh_3d);
    }

    if format == AudioFormat::ENHANCED_AC3 {
        sad.enhanced_ac3 = Some(SadEnhancedAc3 {
            supports_joint_object_coding: has_bit(data[2], 0),
            supports_joint_object_coding_acmod28: has_bit(data[2], 1),
        });
    }

    if format == AudioFormat::MAT {
        let mut mat = SadMat {
            supports_object_audio_and_channel_based: has_bit(data[2], 0),
            requires_hash_calculation: false,
        };
        if mat.supports_object_audio_and_channel_based {
            mat.requires_hash_calculation = !has_bit(data[2], 0);
        }
        sad.mat = Some(mat);
    }

    if format == AudioFormat::WMA_PRO {
        sad.wma_pro = Some(SadWmaPro {
            profile: range_i32(data[2], 2, 0),
        });
    }

    // ONE_BIT_AUDIO, DTS_HD and DST have no format-specific fields here.

    match format {
        AudioFormat::LPCM | AudioFormat::WMA_PRO => {
            if has_bit(data[0], 7) || has_bit(data[1], 7) || get_bit_range(data[2], 7, 3) != 0 {
                fail_until!(cx, 3, "Bits F17, F27, F37:F33 must be 0.");
            }
        }
        AudioFormat::AC3
        | AudioFormat::MPEG1
        | AudioFormat::MP3
        | AudioFormat::MPEG2
        | AudioFormat::AAC_LC
        | AudioFormat::DTS
        | AudioFormat::ATRAC
        | AudioFormat::ONE_BIT_AUDIO
        | AudioFormat::ENHANCED_AC3
        | AudioFormat::DTS_HD
        | AudioFormat::MAT
        | AudioFormat::DST => {
            if has_bit(data[0], 7) || has_bit(data[1], 7) {
                fail_until!(cx, 3, "Bits F17, F27 must be 0.");
            }
        }
        AudioFormat::MPEG4_HE_AAC
        | AudioFormat::MPEG4_HE_AAC_V2
        | AudioFormat::MPEG4_AAC_LC
        | AudioFormat::MPEG4_HE_AAC_MPEG_SURROUND
        | AudioFormat::MPEG4_AAC_LC_MPEG_SURROUND => {
            if has_bit(data[0], 7) || get_bit_range(data[2], 7, 5) != 0 {
                fail_until!(cx, 3, "Bits F17, F27:F25 must be 0.");
            }
        }
        AudioFormat::MPEGH_3D => {
            if has_bit(data[0], 7) || has_bit(data[1], 7) || has_bit(data[2], 2) {
                fail_until!(cx, 3, "Bits F17, F27, F32 must be 0.");
            }
        }
        AudioFormat::AC4 if (data[0] & 0x87) != 0 || (data[1] & 0xA9) != 0 => {
            fail_until!(cx, 3, "Bits F17, F12:F10, F27, F25, F23, F20 must be 0.");
        }
        // DRA and LPCM_3D have no reserved bits to check.
        _ => {}
    }

    assert!(audio.sads.len() < EDID_CTA_MAX_AUDIO_BLOCK_ENTRIES);
    audio.sads.push(sad);
}

fn parse_audio_block(cx: &mut Ctx<'_, '_>, audio: &mut AudioBlock, data: &[u8]) -> bool {
    let size = data.len();
    if !size.is_multiple_of(3) {
        fail!(cx, "Broken CTA-861 audio block length {}.", size);
    }

    let mut i = 0;
    while i + 3 <= size {
        parse_sad(cx, audio, &data[i..]);
        i += 3;
    }

    true
}

fn parse_speaker_alloc(
    cx: &mut Ctx<'_, '_>,
    speaker_alloc: &mut SpeakerAllocation,
    data: &[u8],
    prefix: &str,
) {
    speaker_alloc.flw_frw = has_bit(data[0], 7);
    let rlc_rrc = has_bit(data[0], 6);
    speaker_alloc.flc_frc = has_bit(data[0], 5);
    speaker_alloc.bc = has_bit(data[0], 4);
    speaker_alloc.bl_br = has_bit(data[0], 3);
    speaker_alloc.fc = has_bit(data[0], 2);
    speaker_alloc.lfe1 = has_bit(data[0], 1);
    speaker_alloc.fl_fr = has_bit(data[0], 0);

    if rlc_rrc {
        if cx.revision >= 3 {
            fail!(cx, "{}: Deprecated bit F16 must be 0.", prefix);
        } else {
            speaker_alloc.bl_br = true;
        }
    }

    speaker_alloc.tpsil_tpsir = has_bit(data[1], 7);
    speaker_alloc.sil_sir = has_bit(data[1], 6);
    speaker_alloc.tpbc = has_bit(data[1], 5);
    speaker_alloc.lfe2 = has_bit(data[1], 4);
    speaker_alloc.ls_rs = has_bit(data[1], 3);
    speaker_alloc.tpfc = has_bit(data[1], 2);
    speaker_alloc.tpc = has_bit(data[1], 1);
    speaker_alloc.tpfl_tpfr = has_bit(data[1], 0);

    if get_bit_range(data[2], 7, 4) != 0 {
        fail!(cx, "{}: Bits F37, F36, F34 must be 0.", prefix);
    }
    if cx.revision >= 3 && has_bit(data[2], 3) {
        fail!(cx, "{}: Deprecated bit F33 must be 0.", prefix);
    }

    speaker_alloc.btfl_btfr = has_bit(data[2], 2);
    speaker_alloc.btfc = has_bit(data[2], 1);
    speaker_alloc.tpbl_tpbr = has_bit(data[2], 0);
}

fn parse_speaker_alloc_block(
    cx: &mut Ctx<'_, '_>,
    speaker_alloc: &mut SpeakerAllocBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size < 3 {
        fail!(
            cx,
            "Speaker Allocation Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    parse_speaker_alloc(
        cx,
        &mut speaker_alloc.speakers,
        data,
        "Speaker Allocation Data Block",
    );
    true
}

fn parse_video_cap_block(cx: &mut Ctx<'_, '_>, video_cap: &mut VideoCapBlock, data: &[u8]) -> bool {
    let size = data.len();
    if size < 1 {
        fail!(
            cx,
            "Video Capability Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    video_cap.selectable_ycc_quantization_range = has_bit(data[0], 7);
    video_cap.selectable_rgb_quantization_range = has_bit(data[0], 6);
    video_cap.pt_over_underscan = VideoCapOverUnderscan(u32::from(get_bit_range(data[0], 5, 4)));
    video_cap.it_over_underscan = VideoCapOverUnderscan(u32::from(get_bit_range(data[0], 3, 2)));
    video_cap.ce_over_underscan = VideoCapOverUnderscan(u32::from(get_bit_range(data[0], 1, 0)));

    if !video_cap.selectable_rgb_quantization_range && cx.revision >= 3 {
        fail!(
            cx,
            "Video Capability Data Block: Set Selectable RGB Quantization to avoid interop issues."
        );
    }

    match video_cap.it_over_underscan {
        VideoCapOverUnderscan::ALWAYS_OVERSCAN => {
            if cx.flags.is_some_and(|flags| flags.it_underscan) {
                fail!(
                    cx,
                    "Video Capability Data Block: IT video formats are always overscanned, but bit 7 of Byte 3 of the CTA-861 Extension header is set to underscanned."
                );
            }
        }
        VideoCapOverUnderscan::ALWAYS_UNDERSCAN
            if cx.flags.is_some_and(|flags| !flags.it_underscan) =>
        {
            fail!(
                cx,
                "Video Capability Data Block: IT video formats are always underscanned, but bit 7 of Byte 3 of the CTA-861 Extension header is set to overscanned."
            );
        }
        _ => {}
    }

    true
}

fn check_vesa_display_device_num_channels(
    interface: VesaDisplayDeviceInterfaceType,
    num_channels: u8,
) -> bool {
    use VesaDisplayDeviceInterfaceType as I;

    match interface {
        I::VGA | I::NAVI_V | I::NAVI_D => num_channels == 0,
        I::LVDS | I::RSDS => true,
        I::DVI_D => num_channels == 1 || num_channels == 2,
        I::DVI_I_ANALOG => num_channels == 0,
        I::DVI_I_DIGITAL => num_channels == 1 || num_channels == 2,
        I::HDMI_A => num_channels == 1,
        I::HDMI_B => num_channels == 2,
        I::MDDI => num_channels == 1 || num_channels == 2,
        I::DISPLAYPORT => num_channels == 1 || num_channels == 2 || num_channels == 4,
        I::IEEE_1394 | I::M1_ANALOG => num_channels == 0,
        I::M1_DIGITAL => num_channels == 1 || num_channels == 2,
        _ => unreachable!(), // PORT: upstream abort()s; callers only pass parsed interfaces
    }
}

fn parse_vesa_display_device_additional_primary_chromaticity(
    low: u8,
    high: &[u8],
) -> VesaDisplayDeviceAdditionalPrimaryChromaticity {
    // 10-bit unsigned fixed-point numbers
    let raw_x = (u16::from(high[0]) << 2) | u16::from(get_bit_range(low, 3, 2));
    let raw_y = (u16::from(high[1]) << 2) | u16::from(get_bit_range(low, 1, 0));

    VesaDisplayDeviceAdditionalPrimaryChromaticity {
        x: f32::from(raw_x) / 1024.0,
        y: f32::from(raw_y) / 1024.0,
    }
}

fn parse_vesa_display_device(
    cx: &mut Ctx<'_, '_>,
    dddb: &mut VesaDisplayDeviceBlock,
    data: &[u8],
) -> bool {
    use VesaDisplayDeviceInterfaceType as I;

    let size = data.len();
    // Offset of the first data byte in the data block (the tag and the
    // extended tag come first); the spec numbers bytes from the block start.
    const OFFSET: usize = 2;

    if size + OFFSET != 32 {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Invalid length {}.",
            size
        );
        return false;
    }

    let interface_type = get_bit_range(data[0x02 - OFFSET], 7, 4);
    let mut num_channels = get_bit_range(data[0x02 - OFFSET], 3, 0);
    match interface_type {
        0x0 => {
            // Analog
            dddb.interface_type = match num_channels {
                0x0 => I::VGA,
                0x1 => I::NAVI_V,
                0x2 => I::NAVI_D,
                _ => {
                    fail!(
                        cx,
                        "VESA Video Display Device Data Block: Unknown analog interface type 0x{:x}.",
                        num_channels
                    );
                    return false;
                }
            };
            num_channels = 0;
        }
        0x1 => dddb.interface_type = I::LVDS,
        0x2 => dddb.interface_type = I::RSDS,
        0x3 => dddb.interface_type = I::DVI_D,
        0x4 => dddb.interface_type = I::DVI_I_ANALOG,
        0x5 => dddb.interface_type = I::DVI_I_DIGITAL,
        0x6 => dddb.interface_type = I::HDMI_A,
        0x7 => dddb.interface_type = I::HDMI_B,
        0x8 => dddb.interface_type = I::MDDI,
        0x9 => dddb.interface_type = I::DISPLAYPORT,
        0xA => dddb.interface_type = I::IEEE_1394,
        0xB => dddb.interface_type = I::M1_ANALOG,
        0xC => dddb.interface_type = I::M1_DIGITAL,
        _ => {
            fail!(
                cx,
                "VESA Video Display Device Data Block: Unknown interface type 0x{:x}.",
                interface_type
            );
            return false;
        }
    }

    if check_vesa_display_device_num_channels(dddb.interface_type, num_channels) {
        dddb.num_channels = i32::from(num_channels);
    } else {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Invalid number of lanes/channels {}.",
            num_channels
        );
    }

    dddb.interface_version = range_i32(data[0x03 - OFFSET], 7, 4);
    dddb.interface_release = range_i32(data[0x03 - OFFSET], 3, 0);

    let content_protection = data[0x04 - OFFSET];
    match VesaDisplayDeviceContentProtection(u32::from(content_protection)) {
        c @ (VesaDisplayDeviceContentProtection::NONE
        | VesaDisplayDeviceContentProtection::HDCP
        | VesaDisplayDeviceContentProtection::DTCP
        | VesaDisplayDeviceContentProtection::DPCP) => dddb.content_protection = c,
        _ => fail!(
            cx,
            "VESA Video Display Device Data Block: Invalid content protection 0x{:x}.",
            content_protection
        ),
    }

    dddb.min_clock_freq_mhz = range_i32(data[0x05 - OFFSET], 7, 2);
    dddb.max_clock_freq_mhz =
        (range_i32(data[0x05 - OFFSET], 1, 0) << 8) | i32::from(data[0x06 - OFFSET]);
    if dddb.min_clock_freq_mhz > dddb.max_clock_freq_mhz {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Minimum clock frequency ({} MHz) greater than maximum ({} MHz).",
            dddb.min_clock_freq_mhz,
            dddb.max_clock_freq_mhz
        );
        dddb.min_clock_freq_mhz = 0;
        dddb.max_clock_freq_mhz = 0;
    }

    dddb.native_horiz_pixels =
        i32::from(data[0x07 - OFFSET]) | (i32::from(data[0x08 - OFFSET]) << 8);
    dddb.native_vert_pixels =
        i32::from(data[0x09 - OFFSET]) | (i32::from(data[0x0A - OFFSET]) << 8);

    dddb.aspect_ratio = f32::from(data[0x0B - OFFSET]) / 100.0 + 1.0;

    dddb.default_orientation =
        VesaDisplayDeviceDefaultOrientation(u32::from(get_bit_range(data[0x0C - OFFSET], 7, 6)));
    dddb.rotation_cap =
        VesaDisplayDeviceRotationCap(u32::from(get_bit_range(data[0x0C - OFFSET], 5, 4)));
    dddb.zero_pixel_location =
        VesaDisplayDeviceZeroPixelLocation(u32::from(get_bit_range(data[0x0C - OFFSET], 3, 2)));
    let scan_direction = get_bit_range(data[0x0C - OFFSET], 1, 0);
    if scan_direction != 3 {
        dddb.scan_direction = VesaDisplayDeviceScanDirection(u32::from(scan_direction));
    } else {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Invalid scan direction 0x{:x}.",
            scan_direction
        );
    }

    let subpixel_layout = data[0x0D - OFFSET];
    match VesaDisplayDeviceSubpixelLayout(u32::from(subpixel_layout)) {
        l @ (VesaDisplayDeviceSubpixelLayout::UNDEFINED
        | VesaDisplayDeviceSubpixelLayout::RGB_VERT
        | VesaDisplayDeviceSubpixelLayout::RGB_HORIZ
        | VesaDisplayDeviceSubpixelLayout::EDID_CHROM_VERT
        | VesaDisplayDeviceSubpixelLayout::EDID_CHROM_HORIZ
        | VesaDisplayDeviceSubpixelLayout::QUAD_RGGB
        | VesaDisplayDeviceSubpixelLayout::QUAD_GBRG
        | VesaDisplayDeviceSubpixelLayout::DELTA_RGB
        | VesaDisplayDeviceSubpixelLayout::MOSAIC
        | VesaDisplayDeviceSubpixelLayout::QUAD_ANY
        | VesaDisplayDeviceSubpixelLayout::FIVE
        | VesaDisplayDeviceSubpixelLayout::SIX
        | VesaDisplayDeviceSubpixelLayout::CLAIRVOYANTE_PENTILE) => dddb.subpixel_layout = l,
        _ => fail!(
            cx,
            "VESA Video Display Device Data Block: Invalid subpixel layout 0x{:x}.",
            subpixel_layout
        ),
    }

    dddb.horiz_pitch_mm = f32::from(data[0x0E - OFFSET]) * 0.01;
    dddb.vert_pitch_mm = f32::from(data[0x0F - OFFSET]) * 0.01;

    dddb.dithering_type =
        VesaDisplayDeviceDitheringType(u32::from(get_bit_range(data[0x10 - OFFSET], 7, 6)));
    dddb.direct_drive = has_bit(data[0x10 - OFFSET], 5);
    dddb.overdrive_not_recommended = has_bit(data[0x10 - OFFSET], 4);
    dddb.deinterlacing = has_bit(data[0x10 - OFFSET], 3);
    if get_bit_range(data[0x10 - OFFSET], 2, 0) != 0 {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Reserved miscellaneous display capabilities bits 2-0 must be 0."
        );
    }

    dddb.audio_support = has_bit(data[0x11 - OFFSET], 7);
    dddb.separate_audio_inputs = has_bit(data[0x11 - OFFSET], 6);
    dddb.audio_input_override = has_bit(data[0x11 - OFFSET], 5);
    if get_bit_range(data[0x11 - OFFSET], 4, 0) != 0 {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Reserved audio bits 4-0 must be 0."
        );
    }

    dddb.audio_delay_provided = data[0x12 - OFFSET] != 0;
    dddb.audio_delay_ms = 2 * range_i32(data[0x12 - OFFSET], 6, 0);
    if !has_bit(data[0x12 - OFFSET], 7) {
        dddb.audio_delay_ms = -dddb.audio_delay_ms;
    }

    dddb.frame_rate_conversion =
        VesaDisplayDeviceFrameRateConversion(u32::from(get_bit_range(data[0x13 - OFFSET], 7, 6)));
    dddb.frame_rate_range_hz = range_i32(data[0x13 - OFFSET], 5, 0);
    dddb.frame_rate_native_hz = i32::from(data[0x14 - OFFSET]);

    dddb.bit_depth_interface = range_i32(data[0x15 - OFFSET], 7, 4) + 1;
    dddb.bit_depth_display = range_i32(data[0x15 - OFFSET], 3, 0) + 1;

    dddb.additional_primary_chromaticities_len =
        usize::from(get_bit_range(data[0x17 - OFFSET], 1, 0));
    dddb.additional_primary_chromaticities[0] =
        parse_vesa_display_device_additional_primary_chromaticity(
            get_bit_range(data[0x16 - OFFSET], 7, 4),
            &data[0x18 - OFFSET..],
        );
    dddb.additional_primary_chromaticities[1] =
        parse_vesa_display_device_additional_primary_chromaticity(
            get_bit_range(data[0x16 - OFFSET], 3, 0),
            &data[0x1A - OFFSET..],
        );
    dddb.additional_primary_chromaticities[2] =
        parse_vesa_display_device_additional_primary_chromaticity(
            get_bit_range(data[0x17 - OFFSET], 7, 4),
            &data[0x1C - OFFSET..],
        );
    if get_bit_range(data[0x17 - OFFSET], 3, 2) != 0 {
        fail!(
            cx,
            "VESA Video Display Device Data Block: Reserved additional primary chromaticities bits 3-2 of byte 0x17 must be 0."
        );
    }

    dddb.resp_time_transition =
        VesaDisplayDeviceRespTimeTransition(u32::from(has_bit(data[0x1E - OFFSET], 7)));
    dddb.resp_time_ms = range_i32(data[0x1E - OFFSET], 6, 0);

    dddb.overscan_horiz_pct = range_i32(data[0x1F - OFFSET], 7, 4);
    dddb.overscan_vert_pct = range_i32(data[0x1F - OFFSET], 3, 0);

    true
}

fn parse_colorimetry_block(
    cx: &mut Ctx<'_, '_>,
    colorimetry: &mut ColorimetryBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size < 2 {
        fail!(
            cx,
            "Colorimetry Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    colorimetry.bt2020_rgb = has_bit(data[0], 7);
    colorimetry.bt2020_ycc = has_bit(data[0], 6);
    colorimetry.bt2020_cycc = has_bit(data[0], 5);
    colorimetry.oprgb = has_bit(data[0], 4);
    colorimetry.opycc_601 = has_bit(data[0], 3);
    colorimetry.sycc_601 = has_bit(data[0], 2);
    colorimetry.xvycc_709 = has_bit(data[0], 1);
    colorimetry.xvycc_601 = has_bit(data[0], 0);

    colorimetry.st2113_rgb = has_bit(data[1], 7);
    colorimetry.ictcp = has_bit(data[1], 6);

    if get_bit_range(data[1], 5, 0) != 0 {
        fail_until!(
            cx,
            3,
            "Colorimetry Data Block: Reserved bits MD0-MD3 must be 0."
        );
    }

    true
}

fn parse_max_luminance(raw: u8) -> f32 {
    if raw == 0 {
        return 0.0;
    }
    50.0 * 2f32.powf(f32::from(raw) / 32.0)
}

fn parse_min_luminance(raw: u8, max: f32) -> f32 {
    if raw == 0 {
        return 0.0;
    }
    max * (f32::from(raw) / 255.0).powf(2.0) / 100.0
}

fn parse_hdr_static_metadata_block(
    cx: &mut Ctx<'_, '_>,
    metadata: &mut HdrStaticMetadataBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size < 2 {
        fail!(
            cx,
            "HDR Static Metadata Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    let eotfs = data[0];
    metadata.eotfs.traditional_sdr = has_bit(eotfs, 0);
    metadata.eotfs.traditional_hdr = has_bit(eotfs, 1);
    metadata.eotfs.pq = has_bit(eotfs, 2);
    metadata.eotfs.hlg = has_bit(eotfs, 3);
    if get_bit_range(eotfs, 7, 4) != 0 {
        fail_until!(cx, 3, "HDR Static Metadata Data Block: Unknown EOTF.");
    }

    let descriptors = data[1];
    metadata.descriptors.type1 = has_bit(descriptors, 0);
    if get_bit_range(descriptors, 7, 1) != 0 {
        fail_until!(
            cx,
            3,
            "HDR Static Metadata Data Block: Unknown descriptor type."
        );
    }

    if size > 2 {
        metadata.desired_content_max_luminance = parse_max_luminance(data[2]);
    }
    if size > 3 {
        metadata.desired_content_max_frame_avg_luminance = parse_max_luminance(data[3]);
    }
    if size > 4 {
        if metadata.desired_content_max_luminance == 0.0 {
            fail!(
                cx,
                "HDR Static Metadata Data Block: Desired content min luminance is set, but max luminance is unset."
            );
        } else {
            metadata.desired_content_min_luminance =
                parse_min_luminance(data[4], metadata.desired_content_max_luminance);
        }
    }

    true
}

fn parse_hdr_dynamic_metadata_block(
    cx: &mut Ctx<'_, '_>,
    base: &mut HdrDynamicMetadataBlock,
    data: &[u8],
) -> bool {
    let mut size = data.len();
    let mut data = data;

    if size < 3 {
        fail!(
            cx,
            "HDR Dynamic Metadata Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    while size >= 3 {
        let length = usize::from(data[0]);
        if size < length + 1 {
            fail!(
                cx,
                "HDR Dynamic Metadata Data Block: Length of type bigger than block size."
            );
            return false;
        }
        if length < 2 {
            fail!(
                cx,
                "HDR Dynamic Metadata Data Block: Type has wrong length."
            );
            return false;
        }

        let type_ = (u32::from(data[2]) << 8) | u32::from(data[1]);
        match type_ {
            0x0001 => 'case: {
                if length < 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 1 missing Support Flags."
                    );
                    break 'case;
                }
                if length != 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 1 length must be 3."
                    );
                }

                base.type1 = Some(HdrDynamicMetadataType1 {
                    type_1_hdr_metadata_version: get_bit_range(data[3], 3, 0),
                });
                if get_bit_range(data[3], 7, 4) != 0 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 1 support flags bits 7-4 must be 0."
                    );
                }
            }
            0x0002 => 'case: {
                if length < 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 2 missing Support Flags."
                    );
                    break 'case;
                }
                if length != 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 2 length must be 3."
                    );
                }

                let version = get_bit_range(data[3], 3, 0);
                if version == 0 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 2 spec version of 0 is not allowed."
                    );
                    break 'case;
                }
                base.type2 = Some(HdrDynamicMetadataType2 {
                    ts_103_433_spec_version: version,
                    ts_103_433_1_capable: has_bit(data[3], 4),
                    ts_103_433_2_capable: has_bit(data[3], 5),
                    ts_103_433_3_capable: has_bit(data[3], 6),
                });
                if has_bit(data[3], 7) {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 1 support flags bit 7 must be 0."
                    );
                }
            }
            0x0003 => {
                if length != 2 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 3 length must be 2."
                    );
                }
                base.type3 = Some(HdrDynamicMetadataType3::default());
            }
            0x0004 => 'case: {
                if length < 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 4 missing Support Flags."
                    );
                    break 'case;
                }
                if length != 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 4 length must be 3."
                    );
                }

                base.type4 = Some(HdrDynamicMetadataType4 {
                    type_4_hdr_metadata_version: get_bit_range(data[3], 3, 0),
                });
                if get_bit_range(data[3], 7, 4) != 0 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 4 support flags bits 7-4 must be 0."
                    );
                }
            }
            0x0100 => 'case: {
                if length < 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 256 missing Support Flags."
                    );
                    break 'case;
                }
                if length != 3 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 256 length must be 3."
                    );
                }

                base.type256 = Some(HdrDynamicMetadataType256 {
                    graphics_overlay_flag_version: get_bit_range(data[3], 3, 0),
                });
                if get_bit_range(data[3], 7, 4) != 0 {
                    fail!(
                        cx,
                        "HDR Dynamic Metadata Data Block: Type 256 support flags bits 7-4 must be 0."
                    );
                }
            }
            _ => {
                fail!(
                    cx,
                    "HDR Dynamic Metadata Data Block: Unknown Type 0x{:04x}.",
                    type_
                );
            }
        }

        size -= length + 1;
        data = &data[length + 1..];
    }

    true
}

fn parse_vesa_transfer_characteristics_block(
    cx: &mut Ctx<'_, '_>,
    tf: &mut VesaTransferCharacteristicsBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size != 7 && size != 15 && size != 31 {
        fail!(cx, "Invalid length {}.", size);
        return false;
    }

    tf.points_len = size as u8 + 1;

    tf.usage = VesaTransferCharacteristicsUsage(u32::from(get_bit_range(data[0], 7, 6)));

    // The first sample is the 6 least significant bits of the first byte
    tf.points[0] = f32::from(get_bit_range(data[0], 5, 0)) / 1023.0;
    let mut i = 1;
    while i < size {
        tf.points[i] = tf.points[i - 1] + f32::from(data[i]) / 1023.0;
        i += 1;
    }
    // The last sample is implied to be 1.0
    tf.points[i] = 1.0;

    true
}

fn parse_video_format_pref_block(
    cx: &mut Ctx<'_, '_>,
    vfpdb: &mut VideoFormatPrefBlock,
    data: &[u8],
) -> bool {
    for &code in data {
        if code == 0 || code == 128 || (161..=192).contains(&code) || code == 255 {
            fail!(
                cx,
                "Video Format Preference Data Block: using reserved Short Video Reference value {}.",
                code
            );
            continue;
        }

        let mut svr = Svr::default();
        if (1..=127).contains(&code) || (193..=253).contains(&code) {
            svr.type_ = SvrType::VIC;
            svr.vic = code;
        } else if (129..=144).contains(&code) {
            svr.type_ = SvrType::DTD_INDEX;
            svr.dtd_index = code - 129;
        } else if (145..=160).contains(&code) {
            svr.type_ = SvrType::T7T10VTDB;
            svr.dtd_index = code - 145;
        } else if code == 254 {
            svr.type_ = SvrType::FIRST_T8VTDB;
        } else {
            unreachable!(); // PORT: upstream abort()s
        }

        assert!(vfpdb.svrs.len() < EDID_CTA_MAX_VIDEO_FORMAT_PREF_BLOCK_ENTRIES);
        vfpdb.svrs.push(svr);
    }

    true
}

fn parse_ycbcr420_cap_map(ycbcr420_cap_map: &mut Ycbcr420CapMapBlock, data: &[u8]) {
    let size = data.len();
    if size == 0 {
        ycbcr420_cap_map.all = true;
        return;
    }

    assert!(size <= ycbcr420_cap_map.svd_bitmap.len());
    ycbcr420_cap_map.svd_bitmap[..size].copy_from_slice(data);
}

fn parse_hdmi_audio_3d_descriptor(cx: &mut Ctx<'_, '_>, data: &[u8]) -> Option<Sad> {
    assert!(data.len() >= CTA_HDMI_AUDIO_3D_DESCRIPTOR_SIZE);

    let code = get_bit_range(data[0], 3, 0);
    let format = parse_sad_format(cx, code, 0, "HDMI Audio Data Block")?;

    if format != AudioFormat::LPCM && format != AudioFormat::ONE_BIT_AUDIO {
        fail!(
            cx,
            "HDMI Audio Data Block: Unsupported 3D Audio Format 0x{:04x}.",
            code
        );
        return None;
    }

    let mut sad = Sad {
        format,
        max_channels: range_i32(data[1], 4, 0) + 1,
        ..Default::default()
    };

    sad.supported_sample_rates = SadSampleRates {
        has_192_khz: has_bit(data[2], 6),
        has_176_4_khz: has_bit(data[2], 5),
        has_96_khz: has_bit(data[2], 4),
        has_88_2_khz: has_bit(data[2], 3),
        has_48_khz: has_bit(data[2], 2),
        has_44_1_khz: has_bit(data[2], 1),
        has_32_khz: has_bit(data[2], 0),
    };

    if format == AudioFormat::LPCM {
        sad.lpcm = Some(SadLpcm {
            has_sample_size_24_bits: has_bit(data[3], 2),
            has_sample_size_20_bits: has_bit(data[3], 1),
            has_sample_size_16_bits: has_bit(data[3], 0),
        });
    }

    // One Bit Audio has no format-specific fields here.

    Some(sad)
}

fn parse_hdmi_audio_block(
    cx: &mut Ctx<'_, '_>,
    hdmi_audio: &mut HdmiAudioBlock,
    data: &[u8],
) -> bool {
    let mut data = data;
    let mut size = data.len();

    if size < 1 {
        fail!(cx, "HDMI Audio Data Block: Empty Data Block with length 0.");
        return false;
    }

    let multi_stream = get_bit_range(data[0], 1, 0);
    let ms_non_mixed = has_bit(data[0], 2);
    if multi_stream > 0 {
        hdmi_audio.multi_stream = Some(HdmiAudioMultiStream {
            max_streams: i32::from(multi_stream) + 1,
            supports_non_mixed: ms_non_mixed,
        });
    } else if ms_non_mixed {
        fail!(
            cx,
            "HDMI Audio Data Block: MS NonMixed support indicated but Max Stream Count == 0."
        );
    }

    if size < 2 {
        return true;
    }

    let num_3d_audio_descs = usize::from(get_bit_range(data[1], 2, 0));
    if num_3d_audio_descs == 0 {
        return true;
    }
    let mut num_descs = num_3d_audio_descs + 1;

    size -= 2;
    data = &data[2..];

    if num_descs > size / CTA_HDMI_AUDIO_3D_DESCRIPTOR_SIZE {
        fail!(
            cx,
            "HDMI Audio Data Block: More descriptors indicated than block size allows."
        );
        return true;
    }

    let mut a3d = HdmiAudio3d::default();

    while num_descs > 1 {
        if let Some(sad) = parse_hdmi_audio_3d_descriptor(cx, data) {
            assert!(a3d.sads.len() < EDID_CTA_MAX_HDMI_AUDIO_BLOCK_ENTRIES);
            a3d.sads.push(sad);
        }

        num_descs -= 1;
        data = &data[CTA_HDMI_AUDIO_3D_DESCRIPTOR_SIZE..];
    }

    let channels = get_bit_range(data[3], 7, 4);
    a3d.channels = match HdmiAudio3dChannels(u32::from(channels)) {
        c @ (HdmiAudio3dChannels::UNKNOWN
        | HdmiAudio3dChannels::CH_10_2
        | HdmiAudio3dChannels::CH_22_2
        | HdmiAudio3dChannels::CH_30_2) => c,
        _ => HdmiAudio3dChannels::UNKNOWN,
    };

    parse_speaker_alloc(cx, &mut a3d.speakers, data, "Room Configuration Data Block");

    hdmi_audio.audio_3d = Some(a3d);
    true
}

fn parse_infoframe(cx: &mut Ctx<'_, '_>, type_: u8) -> Option<InfoframeDescriptor> {
    if (8..=0x1f).contains(&type_) {
        fail!(cx, "InfoFrame Data Block: Type code {} is reserved.", type_);
        return None;
    }
    if type_ >= 0x20 {
        fail!(
            cx,
            "InfoFrame Data Block: Type code {} is forbidden.",
            type_
        );
        return None;
    }

    if type_ == 1 {
        // Short Vendor-Specific InfoFrame Descriptors are not exposed.
        return None;
    }

    let type_ = match type_ {
        0x02 => InfoframeType::AUXILIARY_VIDEO_INFORMATION,
        0x03 => InfoframeType::SOURCE_PRODUCT_DESCRIPTION,
        0x04 => InfoframeType::AUDIO,
        0x05 => InfoframeType::MPEG_SOURCE,
        0x06 => InfoframeType::NTSC_VBI,
        0x07 => InfoframeType::DYNAMIC_RANGE_AND_MASTERING,
        _ => unreachable!(), // PORT: upstream abort()s
    };

    Some(InfoframeDescriptor { type_ })
}

fn parse_infoframe_block(cx: &mut Ctx<'_, '_>, ifb: &mut InfoframeBlock, data: &[u8]) -> bool {
    let size = data.len();
    if size < 2 {
        fail!(
            cx,
            "InfoFrame Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    ifb.num_simultaneous_vsifs = i32::from(data[1]) + 1;

    let mut index = usize::from(get_bit_range(data[0], 7, 5)) + 2;
    if get_bit_range(data[0], 4, 0) != 0 {
        fail!(
            cx,
            "InfoFrame Data Block: InfoFrame Processing Descriptor Header bits F14-F10 shall be 0."
        );
    }

    loop {
        if index == size {
            break;
        }
        if index > size {
            fail!(
                cx,
                "InfoFrame Data Block: Payload length exceeds block size."
            );
            return false;
        }

        let mut length = usize::from(get_bit_range(data[index], 7, 5));
        let type_ = get_bit_range(data[index], 4, 0);
        if type_ == 0 {
            fail!(
                cx,
                "InfoFrame Data Block: Short InfoFrame Descriptor with type 0 is forbidden."
            );
            return false;
        } else if type_ == 1 {
            length += 4;
        } else {
            length += 1;
        }

        if index + length > size {
            fail!(
                cx,
                "InfoFrame Data Block: Payload length exceeds block size."
            );
            return false;
        }

        if let Some(infoframe) = parse_infoframe(cx, type_) {
            assert!(ifb.infoframes.len() < EDID_CTA_INFOFRAME_BLOCK_ENTRIES);
            ifb.infoframes.push(infoframe);
        }

        index += length;
    }

    true
}

fn decode_coord(x: u8) -> f64 {
    let s = x as i8;
    f64::from(s) / 64.0
}

fn parse_room_config_block(
    cx: &mut Ctx<'_, '_>,
    rc: &mut RoomConfigurationBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size < 4 {
        fail!(
            cx,
            "Room Configuration Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    let has_display_coords = has_bit(data[0], 7);
    let has_speaker_count = has_bit(data[0], 6);
    rc.has_speaker_location_descriptors = has_bit(data[0], 5);
    if has_speaker_count {
        rc.speaker_count = range_i32(data[0], 4, 0) + 1;
    } else {
        if get_bit_range(data[0], 4, 0) != 0 {
            fail!(
                cx,
                "Room Configuration Data Block: 'Speaker' flag is 0, but the Speaker Count is not 0."
            );
        }
        if rc.has_speaker_location_descriptors {
            fail!(
                cx,
                "Room Configuration Data Block: 'Speaker' flag is 0, but there are Speaker Location Descriptors."
            );
        }
    }

    parse_speaker_alloc(
        cx,
        &mut rc.speakers,
        &data[1..],
        "Room Configuration Data Block",
    );

    // Default values if the Display and Maximum coordinates are not present
    rc.max_x = 16;
    rc.max_y = 16;
    rc.max_z = 8;
    rc.display_x = 0.0;
    rc.display_y = 1.0;
    rc.display_z = 0.0;

    if size < 7 {
        if has_display_coords {
            fail!(
                cx,
                "Room Configuration Data Block: 'Display' flag is 1, but the Display and Maximum coordinates are not present."
            );
        }
        return true;
    }

    rc.max_x = i32::from(data[4]);
    rc.max_y = i32::from(data[5]);
    rc.max_z = i32::from(data[6]);

    if size < 10 {
        if has_display_coords {
            fail!(
                cx,
                "Room Configuration Data Block: 'Display' flag is 1, but the Display coordinates are not present."
            );
        }
        return true;
    }

    rc.display_x = decode_coord(data[7]);
    rc.display_y = decode_coord(data[8]);
    rc.display_z = decode_coord(data[9]);

    true
}

fn parse_speaker_location_block(
    cx: &mut Ctx<'_, '_>,
    sldb: &mut SpeakerLocationBlock,
    data: &[u8],
) -> bool {
    let mut size = data.len();
    let mut data = data;

    if size < 2 {
        fail!(
            cx,
            "Speaker Location Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    while size >= 2 {
        let mut speaker_loc = SpeakerLocationDescriptor {
            has_coords: has_bit(data[0], 6),
            is_active: has_bit(data[0], 5),
            channel_index: range_i32(data[0], 4, 0),
            speaker_id: SpeakerPlacement(u32::from(get_bit_range(data[1], 4, 0))),
            ..Default::default()
        };

        if has_bit(data[0], 7) || get_bit_range(data[1], 7, 5) != 0 {
            fail!(
                cx,
                "Speaker Location Data Block: Bits F27-F25, F17 must be 0."
            );
        }

        if speaker_loc.has_coords && size >= 5 {
            speaker_loc.x = decode_coord(data[2]);
            speaker_loc.y = decode_coord(data[3]);
            speaker_loc.z = decode_coord(data[4]);
            size -= 5;
            data = &data[5..];
        } else if speaker_loc.has_coords {
            fail!(
                cx,
                "Speaker Location Data Block: COORD bit set but contains no Coordinates."
            );
            return false;
        } else {
            size -= 2;
            data = &data[2..];
        }

        assert!(sldb.locations.len() < EDID_CTA_MAX_SPEAKER_LOCATION_BLOCK_ENTRIES);
        sldb.locations.push(speaker_loc);
    }

    true
}

fn parse_did_type_vii_timing(
    cx: &mut Ctx<'_, '_>,
    t: &mut TypeViiTimingBlock,
    data: &[u8],
) -> bool {
    let size = data.len();
    if size != 21 {
        fail!(
            cx,
            "DisplayID Type VII Video Timing Data Block: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    if get_bit_range(data[0], 6, 4) != 0 {
        fail!(
            cx,
            "DisplayID Type VII Video Timing Data Block: T7_M shall be 000b."
        );
        return false;
    }

    let revision = get_bit_range(data[0], 2, 0);
    if revision != 2 {
        fail!(
            cx,
            "DisplayID Type VII Video Timing Data Block: Unexpected revision ({} != {}).",
            revision,
            2
        );
        return false;
    }

    if has_bit(data[0], 3) {
        fail!(
            cx,
            "DisplayID Type VII Video Timing Data Block: DSC_PT shall be 0."
        );
    }
    if has_bit(data[0], 7) {
        fail!(
            cx,
            "DisplayID Type VII Video Timing Data Block: Block Revision and Other Data Bit 7 must be 0."
        );
    }

    let data = &data[1..];

    t.timing = displayid::parse_type_1_7_timing(
        cx.logger,
        "DisplayID Type VII Video Timing Data Block",
        data,
        true,
    );
    true
}

fn peak_lum_index_to_nits(index: i32) -> i32 {
    match index {
        1 => 200,
        2 => 300,
        3 => 400,
        4 => 500,
        5 => 600,
        6 => 800,
        7 => 1000,
        8 => 1200,
        9 => 1500,
        10 => 2000,
        11 => 2500,
        12 => 3000,
        13 => 4000,
        14 => 6000,
        15 => 8000,
        _ => 0,
    }
}

fn ff_peak_lum_index_to_nits(index: i32, peak_lum: i32) -> i32 {
    if peak_lum == 0 {
        return 0;
    }

    let mult = match index {
        0 => 0.1f32,
        1 => 0.2,
        2 => 0.4,
        3 => 0.8,
        _ => 0.0,
    };

    (peak_lum as f32 * mult).round() as i32
}

fn parse_hdr10plus_block(cx: &mut Ctx<'_, '_>, block: &mut Hdr10plusBlock, data: &[u8]) -> bool {
    let size = data.len();
    if size < 1 {
        fail!(
            cx,
            "Vendor-Specific Video Data Block (HDR10+), OUI 90-84-8B: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    block.version = range_i32(data[0], 1, 0);
    if block.version != 1 {
        fail!(
            cx,
            "Vendor-Specific Video Data Block (HDR10+), OUI 90-84-8B: We were expecting application version 1, but got {}.",
            block.version
        );
        return false;
    }

    let peak_lum_index = range_i32(data[0], 7, 4);
    if peak_lum_index == 0 {
        fail!(
            cx,
            "Vendor-Specific Video Data Block (HDR10+), OUI 90-84-8B: Peak luminance index 0 is reserved."
        );
    }
    block.peak_lum = peak_lum_index_to_nits(peak_lum_index);

    let ff_peak_lum_index = range_i32(data[0], 3, 2);
    block.ff_peak_lum = ff_peak_lum_index_to_nits(ff_peak_lum_index, block.peak_lum);

    true
}

fn parse_dolby_video_block(cx: &mut Ctx<'_, '_>, dv: &mut DolbyVideoBlock, data: &[u8]) -> bool {
    let size = data.len();
    if size < 1 {
        fail!(
            cx,
            "Vendor-Specific Video Data Block (Dolby), OUI 00-D0-46: Empty Data Block with length {}.",
            size
        );
        return false;
    }

    let coord12 = |hi: u8, lo_byte: u8, lo_high: usize, lo_low: usize| -> f64 {
        f64::from((i32::from(hi) << 4) | range_i32(lo_byte, lo_high, lo_low)) / 4096.0
    };

    let version = get_bit_range(data[0], 7, 5);
    if version == 0 {
        dv.version = DolbyVideoVersion::VERSION0;
        if size < 17 {
            fail!(
                cx,
                "Vendor-Specific Video Data Block (Dolby), OUI 00-D0-46: Expected length of 17 for Version 0, but got length {}.",
                size
            );
            return false;
        }

        let mut v0 = DolbyVideoBlockV0 {
            global_dimming: has_bit(data[0], 2),
            supports_2160p60: has_bit(data[0], 1),
            yuv422_12bit: has_bit(data[0], 0),
            dynamic_metadata_version_major: range_i32(data[16], 7, 4),
            dynamic_metadata_version_minor: range_i32(data[16], 3, 0),
            target_pq_12b_level_min: (i32::from(data[14]) << 4) | range_i32(data[13], 7, 4),
            target_pq_12b_level_max: (i32::from(data[15]) << 4) | range_i32(data[13], 3, 0),
            ..Default::default()
        };
        v0.red_x = coord12(data[2], data[1], 7, 4);
        v0.red_y = coord12(data[3], data[1], 3, 0);
        v0.green_x = coord12(data[5], data[4], 7, 4);
        v0.green_y = coord12(data[6], data[4], 3, 0);
        v0.blue_x = coord12(data[8], data[7], 7, 4);
        v0.blue_y = coord12(data[9], data[7], 3, 0);
        v0.white_x = coord12(data[11], data[10], 7, 4);
        v0.white_y = coord12(data[12], data[10], 3, 0);
        dv.v0 = Some(v0);
    } else if version == 1 {
        dv.version = DolbyVideoVersion::VERSION1;
        if size < 7 {
            fail!(
                cx,
                "Vendor-Specific Video Data Block (Dolby), OUI 00-D0-46: Expected length of at least 7 for Version 1, but got length {}.",
                size
            );
            return false;
        }

        let mut v1 = DolbyVideoBlockV1 {
            dynamic_metadata_version: range_i32(data[0], 4, 2) + 2,
            supports_2160p60: has_bit(data[0], 1),
            yuv422_12bit: has_bit(data[0], 0),
            global_dimming: has_bit(data[1], 0),
            colorimetry: if has_bit(data[2], 0) {
                DolbyVideoColorimetry::P3_D65
            } else {
                DolbyVideoColorimetry::BT_709
            },
            ..Default::default()
        };
        if has_bit(data[3], 0) {
            v1.mode_low_latency = true;
        }

        let lm = f64::from(range_i32(data[2], 7, 1)) / 127.0;
        v1.target_luminance_min = lm * lm;
        let lm = (f64::from(range_i32(data[1], 7, 1)) * 50.0) + 100.0;
        v1.target_luminance_max = lm;

        if size >= 10 {
            v1.unique_primaries = false;
            v1.red_x = f64::from(data[4]) / 256.0;
            v1.red_y = f64::from(data[5]) / 256.0;
            v1.green_x = f64::from(data[6]) / 256.0;
            v1.green_y = f64::from(data[7]) / 256.0;
            v1.blue_x = f64::from(data[8]) / 256.0;
            v1.blue_y = f64::from(data[9]) / 256.0;
        } else {
            v1.unique_primaries = true;

            let xmin = 0.625;
            let xstep = (0.74609375 - xmin) / 31.0;
            v1.red_x = xmin + xstep * f64::from(data[6] >> 3);

            let ymin = 0.25;
            let ystep = (0.37109375 - ymin) / 31.0;
            let steps = (range_i32(data[6], 2, 0) << 2)
                | (range_i32(data[5], 0, 0) << 1)
                | range_i32(data[4], 0, 0);
            v1.red_y = ymin + ystep * f64::from(steps);

            let xstep = 0.49609375 / 127.0;
            v1.green_x = xstep * f64::from(range_i32(data[4], 7, 1));

            let ymin = 0.5;
            let ystep = (0.99609375 - ymin) / 127.0;
            v1.green_y = ymin + ystep * f64::from(range_i32(data[5], 7, 1));

            let xmin = 0.125;
            let xstep = (0.15234375 - xmin) / 7.0;
            v1.blue_x = xmin + xstep * f64::from(range_i32(data[3], 7, 5));

            let ymin = 0.03125;
            let ystep = (0.05859375 - ymin) / 7.0;
            v1.blue_y = ymin + ystep * f64::from(range_i32(data[3], 4, 2));
        }
        dv.v1 = Some(v1);
    } else if version == 2 {
        dv.version = DolbyVideoVersion::VERSION2;
        if size < 7 {
            fail!(
                cx,
                "Vendor-Specific Video Data Block (Dolby), OUI 00-D0-46: Expected length of at least 7 for Version 2, but got length {}.",
                size
            );
            return false;
        }

        let mut v2 = DolbyVideoBlockV2 {
            dynamic_metadata_version: range_i32(data[0], 4, 2) + 2,
            backlight_control: has_bit(data[0], 1),
            yuv422_12bit: has_bit(data[0], 0),
            global_dimming: has_bit(data[1], 2),
            backlight_luminance_min: 25.0 + f64::from(range_i32(data[1], 1, 0)) * 25.0,
            ..Default::default()
        };

        match get_bit_range(data[2], 1, 0) {
            0 => {}
            1 => v2.mode_low_latency_hdmi = true,
            2 => v2.mode_standard = true,
            3 => {
                v2.mode_standard = true;
                v2.mode_low_latency_hdmi = true;
            }
            _ => unreachable!(), // PORT: upstream abort()s
        }

        v2.yuv444 = DolbyVideoYuv444(
            (u32::from(get_bit_range(data[3], 0, 0)) << 1)
                | u32::from(get_bit_range(data[4], 0, 0)),
        );
        match v2.yuv444 {
            DolbyVideoYuv444::NONE | DolbyVideoYuv444::BITS_10 | DolbyVideoYuv444::BITS_12 => {}
            _ => {
                fail!(
                    cx,
                    "Vendor-Specific Video Data Block (Dolby), OUI 00-D0-46: Reserved YUV444 mode 0x{:02x}.",
                    v2.yuv444.0
                );
                return false;
            }
        }

        v2.target_pq_12b_level_min = 20 * range_i32(data[1], 7, 3);
        v2.target_pq_12b_level_max = 2055 + 65 * range_i32(data[2], 7, 3);

        v2.red_x = 0.625 + f64::from(range_i32(data[5], 7, 3)) / 256.0;
        v2.red_y = 0.25 + f64::from(range_i32(data[6], 7, 3)) / 256.0;
        v2.green_x = f64::from(range_i32(data[3], 7, 1)) / 256.0;
        v2.green_y = 0.5 + f64::from(range_i32(data[4], 7, 1)) / 256.0;
        v2.blue_x = 0.125 + f64::from(range_i32(data[5], 2, 0)) / 256.0;
        v2.blue_y = 0.03125 + f64::from(range_i32(data[6], 2, 0)) / 256.0;
        dv.v2 = Some(v2);
    }

    true
}

/// The result of parsing one data block.
#[allow(clippy::large_enum_variant)] // PORT: a transient value, boxing would only add noise
enum ParsedBlock {
    /// The block was recognized and parsed.
    Parsed(DataBlockTag, DataBlockData),
    /// Upstream's `goto skip`: the block is dropped and parsing continues.
    Skip,
    /// Upstream's `goto error`: parsing of the whole CTA block fails.
    Error,
}

fn parse_vendor_specific_video_block(cx: &mut Ctx<'_, '_>, data: &[u8]) -> ParsedBlock {
    let size = data.len();
    if size < 3 {
        fail!(
            cx,
            "Vendor-Specific Video Data Block: Empty Data Block with length {}.",
            size
        );
        return ParsedBlock::Skip;
    }

    let oui = (u32::from(data[2]) << 16) | (u32::from(data[1]) << 8) | u32::from(data[0]);
    let data = &data[3..];

    match oui {
        IEEE_OUI_DOLBY => {
            let mut block = DolbyVideoBlock::default();
            if !parse_dolby_video_block(cx, &mut block, data) {
                return ParsedBlock::Skip;
            }
            ParsedBlock::Parsed(DataBlockTag::DOLBY_VIDEO, DataBlockData::DolbyVideo(block))
        }
        IEEE_OUI_HDR10PLUS => {
            let mut block = Hdr10plusBlock::default();
            if !parse_hdr10plus_block(cx, &mut block, data) {
                return ParsedBlock::Skip;
            }
            ParsedBlock::Parsed(DataBlockTag::HDR10PLUS, DataBlockData::Hdr10plus(block))
        }
        _ => ParsedBlock::Skip,
    }
}

fn parse_vendor_specific_block(cx: &mut Ctx<'_, '_>, data: &[u8]) -> ParsedBlock {
    let size = data.len();
    if size < 3 {
        fail!(
            cx,
            "Vendor-Specific Data Block: Empty Data Block with length ({}).",
            size
        );
        return ParsedBlock::Skip;
    }

    let oui = (u32::from(data[2]) << 16) | (u32::from(data[1]) << 8) | u32::from(data[0]);

    match oui {
        IEEE_OUI_HDMI => {
            let mut block = VendorHdmiBlock::default();
            if !parse_vendor_hdmi_block(cx, &mut block, data) {
                return ParsedBlock::Skip;
            }
            ParsedBlock::Parsed(DataBlockTag::VENDOR_HDMI, DataBlockData::VendorHdmi(block))
        }
        IEEE_OUI_HDMI_FORUM => {
            let mut block = VendorHdmiForumBlock::default();
            if !parse_vendor_hdmi_forum_block(cx, &mut block, data) {
                return ParsedBlock::Skip;
            }
            ParsedBlock::Parsed(
                DataBlockTag::VENDOR_HDMI_FORUM,
                DataBlockData::VendorHdmiForum(block),
            )
        }
        _ => ParsedBlock::Skip,
    }
}

/// Parses a data block with the extended tag `extended_tag`; `data` starts at
/// the extended tag byte.
fn parse_extended_data_block(cx: &mut Ctx<'_, '_>, raw_data: &[u8]) -> ParsedBlock {
    if raw_data.is_empty() {
        fail!(cx, "Empty block with extended tag.");
        return ParsedBlock::Skip;
    }
    let extended_tag = raw_data[0];
    let data = &raw_data[1..];

    // The `skip` arm: an unsuccessful block parser means "skip".
    macro_rules! block {
        ($tag:ident, $variant:ident, $ty:ty, $parser:ident) => {{
            let mut block = <$ty>::default();
            if !$parser(cx, &mut block, data) {
                return ParsedBlock::Skip;
            }
            ParsedBlock::Parsed(DataBlockTag::$tag, DataBlockData::$variant(block))
        }};
    }

    match extended_tag {
        0 => block!(VIDEO_CAP, VideoCap, VideoCapBlock, parse_video_cap_block),
        2 => block!(
            VESA_DISPLAY_DEVICE,
            VesaDisplayDevice,
            VesaDisplayDeviceBlock,
            parse_vesa_display_device
        ),
        5 => block!(
            COLORIMETRY,
            Colorimetry,
            ColorimetryBlock,
            parse_colorimetry_block
        ),
        6 => block!(
            HDR_STATIC_METADATA,
            HdrStaticMetadata,
            HdrStaticMetadataBlock,
            parse_hdr_static_metadata_block
        ),
        7 => block!(
            HDR_DYNAMIC_METADATA,
            HdrDynamicMetadata,
            HdrDynamicMetadataBlock,
            parse_hdr_dynamic_metadata_block
        ),
        8 => ParsedBlock::Parsed(DataBlockTag::NATIVE_VIDEO_RESOLUTION, DataBlockData::None),
        13 => block!(
            VIDEO_FORMAT_PREF,
            VideoFormatPref,
            VideoFormatPrefBlock,
            parse_video_format_pref_block
        ),
        14 => block!(YCBCR420, Ycbcr420, Ycbcr420VideoBlock, parse_ycbcr420_block),
        15 => {
            let mut block = Ycbcr420CapMapBlock::default();
            parse_ycbcr420_cap_map(&mut block, data);
            ParsedBlock::Parsed(
                DataBlockTag::YCBCR420_CAP_MAP,
                DataBlockData::Ycbcr420CapMap(block),
            )
        }
        18 => block!(
            HDMI_AUDIO,
            HdmiAudio,
            HdmiAudioBlock,
            parse_hdmi_audio_block
        ),
        19 => block!(
            ROOM_CONFIG,
            RoomConfig,
            RoomConfigurationBlock,
            parse_room_config_block
        ),
        20 => block!(
            SPEAKER_LOCATION,
            SpeakerLocation,
            SpeakerLocationBlock,
            parse_speaker_location_block
        ),
        32 => block!(INFOFRAME, Infoframe, InfoframeBlock, parse_infoframe_block),
        34 => block!(
            DISPLAYID_VIDEO_TIMING_VII,
            DidViiTiming,
            TypeViiTimingBlock,
            parse_did_type_vii_timing
        ),
        35 => ParsedBlock::Parsed(
            DataBlockTag::DISPLAYID_VIDEO_TIMING_VIII,
            DataBlockData::None,
        ),
        42 => ParsedBlock::Parsed(DataBlockTag::DISPLAYID_VIDEO_TIMING_X, DataBlockData::None),
        120 => ParsedBlock::Parsed(DataBlockTag::HDMI_EDID_EXT_OVERRIDE, DataBlockData::None),
        121 => {
            // The sink capability block is parsed with the extended tag byte
            // included, like the HDMI Forum vendor-specific block.
            let mut block = HdmiForumSinkCap::default();
            if !parse_hdmi_forum_sink_cap(cx, &mut block, raw_data) {
                return ParsedBlock::Skip;
            }
            ParsedBlock::Parsed(
                DataBlockTag::HDMI_SINK_CAP,
                DataBlockData::HdmiSinkCap(block),
            )
        }
        1 => {
            // Vendor-Specific Video Data Block
            parse_vendor_specific_video_block(cx, data)
        }
        17 => {
            // Vendor-Specific Audio Data Block, ignored
            ParsedBlock::Skip
        }
        _ => {
            fail_until!(
                cx,
                3,
                "Unknown CTA-861 Data Block (extended tag 0x{:02x}, length {}).",
                extended_tag,
                data.len()
            );
            ParsedBlock::Skip
        }
    }
}

/// `_di_cta_data_block_parse()`: parses one data block, `raw_tag` being the
/// tag of its header byte and `data` its payload. `Ok(None)` is a data block
/// that is skipped, `Err` a failure that ends the parse of the structure the
/// data block is in.
pub(crate) fn parse_data_block(
    cx: &mut Ctx<'_, '_>,
    raw_tag: u8,
    data: &[u8],
) -> Result<Option<DataBlock>, Error> {
    let parsed = match raw_tag {
        1 => {
            let mut block = AudioBlock::default();
            if !parse_audio_block(cx, &mut block, data) {
                ParsedBlock::Error
            } else {
                ParsedBlock::Parsed(DataBlockTag::AUDIO, DataBlockData::Audio(block))
            }
        }
        2 => {
            let mut block = VideoBlock::default();
            if !parse_video_block(cx, &mut block, data) {
                ParsedBlock::Error
            } else {
                ParsedBlock::Parsed(DataBlockTag::VIDEO, DataBlockData::Video(block))
            }
        }
        3 => parse_vendor_specific_block(cx, data),
        4 => {
            let mut block = SpeakerAllocBlock::default();
            if !parse_speaker_alloc_block(cx, &mut block, data) {
                ParsedBlock::Error
            } else {
                ParsedBlock::Parsed(
                    DataBlockTag::SPEAKER_ALLOC,
                    DataBlockData::SpeakerAlloc(block),
                )
            }
        }
        5 => {
            let mut block = VesaTransferCharacteristicsBlock::default();
            if !parse_vesa_transfer_characteristics_block(cx, &mut block, data) {
                ParsedBlock::Error
            } else {
                ParsedBlock::Parsed(
                    DataBlockTag::VESA_DISPLAY_TRANSFER_CHARACTERISTIC,
                    DataBlockData::VesaTransferCharacteristics(block),
                )
            }
        }
        6 => ParsedBlock::Parsed(DataBlockTag::VIDEO_FORMAT, DataBlockData::None),
        7 => parse_extended_data_block(cx, data),
        _ => {
            fail_until!(
                cx,
                3,
                "Unknown CTA-861 Data Block (tag 0x{:x}, length {}).",
                raw_tag,
                data.len()
            );
            ParsedBlock::Skip
        }
    };

    match parsed {
        ParsedBlock::Parsed(tag, data) => Ok(Some(DataBlock { tag, data })),
        ParsedBlock::Skip => Ok(None),
        ParsedBlock::Error => Err(Error::Invalid),
    }
}

impl Cta {
    /// `_di_edid_cta_parse()`: parses a 128-byte CTA-861 extension block.
    pub fn parse(data: &[u8], logger: &mut Logger<'_>) -> Result<Self, Error> {
        let size = data.len();
        assert_eq!(size, 128);
        assert_eq!(data[0], 0x02);

        let mut cta = Self {
            revision: i32::from(data[1]),
            ..Default::default()
        };
        let dtd_start = usize::from(data[2]);
        let flags = data[3];

        if cta.revision >= 2 {
            cta.flags.it_underscan = has_bit(flags, 7);
            cta.flags.basic_audio = has_bit(flags, 6);
            cta.flags.ycc444 = has_bit(flags, 5);
            cta.flags.ycc422 = has_bit(flags, 4);
            cta.flags.native_dtds = range_i32(flags, 3, 0);
        } else if flags != 0 {
            logger.add_failure(format_args!("Non-zero byte 3."));
        }

        let mut cx = Ctx {
            revision: cta.revision,
            flags: Some(cta.flags),
            logger,
        };

        if dtd_start == 0 {
            // No detailed timing descriptors and no data blocks
            return Ok(cta);
        } else if dtd_start < CTA_HEADER_SIZE || dtd_start >= size {
            return Err(Error::Invalid);
        }

        let mut i = CTA_HEADER_SIZE;
        while i < dtd_start {
            let data_block_header = data[i];
            let data_block_tag = get_bit_range(data_block_header, 7, 5);
            let mut data_block_size = usize::from(get_bit_range(data_block_header, 4, 0));

            if i + 1 + data_block_size > dtd_start {
                data_block_size = dtd_start - i - 1;
                if data_block_size == 0 {
                    fail!(
                        cx,
                        "Data Block at offset {} overlaps Detailed Timing Definitions. No room for other blocks, skipping all further Data Blocks.",
                        i
                    );
                    break;
                }
                fail!(
                    cx,
                    "Data Block at offset {} overlaps Detailed Timing Definitions. Adjusted its size to attempt parsing.",
                    i
                );
            }

            match parse_data_block(
                &mut cx,
                data_block_tag,
                &data[i + 1..i + 1 + data_block_size],
            ) {
                Ok(Some(data_block)) => {
                    assert!(cta.data_blocks.len() < EDID_CTA_MAX_DATA_BLOCKS);
                    cta.data_blocks.push(data_block);
                }
                Ok(None) => {}
                // PORT: upstream fails without errno, see the note in edid.rs.
                Err(_) => return Err(Error::Invalid),
            }

            i += 1 + data_block_size;
        }

        if i != dtd_start {
            fail!(cx, "Offset is {}, but should be {}.", dtd_start, i);
        }

        i = dtd_start;
        while i + EDID_BYTE_DESCRIPTOR_SIZE <= CTA_DTD_END {
            if data[i] == 0 && data[i + 1] == 0 {
                break;
            }

            assert!(cta.detailed_timing_defs.len() < EDID_CTA_MAX_DETAILED_TIMING_DEFS);
            cta.detailed_timing_defs
                .push(DetailedTimingDef::parse(&data[i..]));
            i += EDID_BYTE_DESCRIPTOR_SIZE;
        }

        while i < CTA_DTD_END {
            if data[i] != 0 {
                fail!(cx, "Padding: Contains non-zero bytes.");
                break;
            }
            i += 1;
        }

        Ok(cta)
    }

    /// `di_edid_cta_get_revision()`.
    pub fn get_revision(&self) -> i32 {
        self.revision
    }

    /// `di_edid_cta_get_flags()`.
    pub fn get_flags(&self) -> &CtaFlags {
        &self.flags
    }

    /// `di_edid_cta_get_data_blocks()`.
    pub fn get_data_blocks(&self) -> &[DataBlock] {
        &self.data_blocks
    }

    /// `di_edid_cta_get_detailed_timing_defs()`.
    pub fn get_detailed_timing_defs(&self) -> &[DetailedTimingDef] {
        &self.detailed_timing_defs
    }
}
