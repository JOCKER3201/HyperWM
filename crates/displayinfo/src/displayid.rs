// Ported from libdisplay-info 0.3.0 (MIT):
//   displayid.c
//   include/displayid.h
//   include/libdisplay-info/displayid.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// Low-level DisplayID API.
//
// PORT: the NULL-terminated pointer arrays of upstream are `Vec`s, the "priv"
// structs that carry the storage behind the public structs are merged into
// them, and pointers that may be NULL are `Option`s. The tagged union of
// `struct di_displayid_data_block` is the `DataBlockData` enum.

use crate::Error;
use crate::bits::{get_bit_range, has_bit, range_i32};
use crate::log::Logger;

/// The maximum number of data blocks in a DisplayID section.
///
/// A DisplayID section has a payload size of 251 bytes, and each data block has
/// a minimum size of 3 bytes.
pub const DISPLAYID_MAX_DATA_BLOCKS: usize = 83;

/// The maximum number of type I timings in a data block.
///
/// A DisplayID data block has a maximum payload size of 248 bytes, and each type
/// I timing takes up 20 bytes.
pub const DISPLAYID_MAX_TYPE_I_TIMINGS: usize = 12;

/// The maximum number of type II timings in a data block.
///
/// A DisplayID data block has a maximum payload size of 248 bytes, and each type
/// II timing takes up 11 bytes.
pub const DISPLAYID_MAX_TYPE_II_TIMINGS: usize = 22;

/// The maximum number of type III timings in a data block.
///
/// A DisplayID data block has a maximum payload size of 248 bytes, and each type
/// III timing takes up 3 bytes.
pub const DISPLAYID_MAX_TYPE_III_TIMINGS: usize = 82;

const DISPLAYID_MIN_SIZE: usize = 5;
const DISPLAYID_MAX_SIZE: usize = 256;
const DISPLAYID_DATA_BLOCK_HEADER_SIZE: usize = 3;
const DISPLAYID_TYPE_I_TIMING_SIZE: usize = 20;
const DISPLAYID_TYPE_II_TIMING_SIZE: usize = 11;
const DISPLAYID_TYPE_III_TIMING_SIZE: usize = 3;

open_enum! {
    /// `enum di_displayid_product_type`.
    pub struct ProductType {
        EXTENSION = 0x00,
        TEST = 0x01,
        DISPLAY_PANEL = 0x02,
        STANDALONE_DISPLAY = 0x03,
        TV_RECEIVER = 0x04,
        REPEATER = 0x05,
        DIRECT_DRIVE = 0x06,
    }
}

open_enum! {
    /// `enum di_displayid_data_block_tag`.
    pub struct DataBlockTag {
        PRODUCT_ID = 0x00,
        DISPLAY_PARAMS = 0x01,
        COLOR_CHARACT = 0x02,
        TYPE_I_TIMING = 0x03,
        TYPE_II_TIMING = 0x04,
        TYPE_III_TIMING = 0x05,
        TYPE_IV_TIMING = 0x06,
        VESA_TIMING = 0x07,
        CEA_TIMING = 0x08,
        TIMING_RANGE_LIMITS = 0x09,
        PRODUCT_SERIAL = 0x0A,
        ASCII_STRING = 0x0B,
        DISPLAY_DEVICE_DATA = 0x0C,
        INTERFACE_POWER_SEQ = 0x0D,
        TRANSFER_CHARACT = 0x0E,
        DISPLAY_INTERFACE = 0x0F,
        STEREO_DISPLAY_INTERFACE = 0x10,
        TYPE_V_TIMING = 0x11,
        TILED_DISPLAY_TOPO = 0x12,
        TYPE_VI_TIMING = 0x13,
    }
}

/// `struct di_displayid_display_params_features`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisplayParamsFeatures {
    pub audio: bool,
    pub separate_audio_inputs: bool,
    pub audio_input_override: bool,
    pub power_management: bool,
    pub fixed_timing: bool,
    pub fixed_pixel_format: bool,
    pub ai: bool,
    pub deinterlacing: bool,
}

/// `struct di_displayid_display_params`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DisplayParams {
    pub horiz_image_mm: f32,
    pub vert_image_mm: f32,
    pub horiz_pixels: i32,
    pub vert_pixels: i32,
    pub features: DisplayParamsFeatures,
    /// Zero if unset.
    pub gamma: f32,
    pub aspect_ratio: f32,
    pub bits_per_color_overall: i32,
    pub bits_per_color_native: i32,
}

open_enum! {
    /// `enum di_displayid_type_i_ii_vii_timing_stereo_3d`.
    pub struct TypeIIiViiTimingStereo3d {
        NEVER = 0x00,
        ALWAYS = 0x01,
        USER = 0x02,
    }
}

open_enum! {
    /// `enum di_displayid_timing_aspect_ratio`.
    pub struct TimingAspectRatio {
        RATIO_1_1 = 0x00,
        RATIO_5_4 = 0x01,
        RATIO_4_3 = 0x02,
        RATIO_15_9 = 0x03,
        RATIO_16_9 = 0x04,
        RATIO_16_10 = 0x05,
        RATIO_64_27 = 0x06,
        RATIO_256_135 = 0x07,
        UNDEFINED = 0x08,
    }
}

open_enum! {
    /// `enum di_displayid_type_i_ii_vii_timing_sync_polarity`.
    pub struct TypeIIiViiTimingSyncPolarity {
        NEGATIVE = 0x00,
        POSITIVE = 0x01,
    }
}

/// `struct di_displayid_type_i_ii_vii_timing`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TypeIIiViiTiming {
    /// In MHz.
    pub pixel_clock_mhz: f64,
    pub preferred: bool,
    pub stereo_3d: TypeIIiViiTimingStereo3d,
    pub interlaced: bool,
    pub aspect_ratio: TimingAspectRatio,
    pub horiz_active: i32,
    pub vert_active: i32,
    pub horiz_blank: i32,
    pub vert_blank: i32,
    pub horiz_offset: i32,
    pub vert_offset: i32,
    pub horiz_sync_width: i32,
    pub vert_sync_width: i32,
    pub horiz_sync_polarity: TypeIIiViiTimingSyncPolarity,
    pub vert_sync_polarity: TypeIIiViiTimingSyncPolarity,
}

open_enum! {
    /// `enum di_displayid_tiled_topo_missing_recv_behavior`.
    pub struct TiledTopoMissingRecvBehavior {
        UNDEF = 0,
        TILE_ONLY = 1,
    }
}

open_enum! {
    /// `enum di_displayid_tiled_topo_single_recv_behavior`.
    pub struct TiledTopoSingleRecvBehavior {
        UNDEF = 0,
        TILE_ONLY = 1,
        SCALED = 2,
        CLONED = 3,
    }
}

/// `struct di_displayid_tiled_topo_caps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TiledTopoCaps {
    pub single_enclosure: bool,
    pub missing_recv_behavior: TiledTopoMissingRecvBehavior,
    pub single_recv_behavior: TiledTopoSingleRecvBehavior,
}

/// `struct di_displayid_tiled_topo_bezel`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TiledTopoBezel {
    pub top_px: f32,
    pub bottom_px: f32,
    pub right_px: f32,
    pub left_px: f32,
}

/// `struct di_displayid_tiled_topo`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TiledTopo {
    pub caps: TiledTopoCaps,
    pub total_horiz_tiles: i32,
    pub total_vert_tiles: i32,
    pub horiz_tile_location: i32,
    pub vert_tile_location: i32,
    pub horiz_tile_pixels: i32,
    pub vert_tile_lines: i32,
    /// Set if the bezel information is present.
    pub bezel: Option<TiledTopoBezel>,
    pub vendor_id: [u8; 3],
    pub product_code: u16,
    pub serial_number: u32,
}

open_enum! {
    /// `enum di_displayid_type_iii_timing_algo`.
    pub struct TypeIiiTimingAlgo {
        CVT_STANDARD_BLANKING = 0,
        CVT_REDUCED_BLANKING = 1,
    }
}

/// `struct di_displayid_type_iii_timing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TypeIiiTiming {
    pub preferred: bool,
    pub algo: TypeIiiTimingAlgo,
    pub aspect_ratio: TimingAspectRatio,
    pub horiz_active: i32,
    pub interlaced: bool,
    pub refresh_rate_hz: i32,
}

/// The payload of a data block: the tagged union of
/// `struct di_displayid_data_block`.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum DataBlockData {
    /// Blocks upstream recognizes but does not parse.
    #[default]
    None,
    DisplayParams(DisplayParams),
    TypeITimings(Vec<TypeIIiViiTiming>),
    TypeIiTimings(Vec<TypeIIiViiTiming>),
    TypeIiiTimings(Vec<TypeIiiTiming>),
    TiledTopo(TiledTopo),
}

/// A DisplayID data block (`struct di_displayid_data_block`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DataBlock {
    pub tag: DataBlockTag,
    pub data: DataBlockData,
}

impl DataBlock {
    /// `di_displayid_data_block_get_tag()`.
    pub fn get_tag(&self) -> DataBlockTag {
        self.tag
    }

    /// `di_displayid_data_block_get_display_params()`.
    pub fn get_display_params(&self) -> Option<&DisplayParams> {
        match &self.data {
            DataBlockData::DisplayParams(p) => Some(p),
            _ => None,
        }
    }

    /// `di_displayid_data_block_get_type_i_timings()`.
    pub fn get_type_i_timings(&self) -> Option<&[TypeIIiViiTiming]> {
        match &self.data {
            DataBlockData::TypeITimings(t) => Some(t),
            _ => None,
        }
    }

    /// `di_displayid_data_block_get_type_ii_timings()`.
    pub fn get_type_ii_timings(&self) -> Option<&[TypeIIiViiTiming]> {
        match &self.data {
            DataBlockData::TypeIiTimings(t) => Some(t),
            _ => None,
        }
    }

    /// `di_displayid_data_block_get_tiled_topo()`.
    pub fn get_tiled_topo(&self) -> Option<&TiledTopo> {
        match &self.data {
            DataBlockData::TiledTopo(t) => Some(t),
            _ => None,
        }
    }

    /// `di_displayid_data_block_get_type_iii_timings()`.
    pub fn get_type_iii_timings(&self) -> Option<&[TypeIiiTiming]> {
        match &self.data {
            DataBlockData::TypeIiiTimings(t) => Some(t),
            _ => None,
        }
    }
}

/// A parsed DisplayID section (`struct di_displayid`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Displayid {
    pub version: i32,
    pub revision: i32,
    pub product_type: ProductType,
    pub data_blocks: Vec<DataBlock>,
}

fn is_all_zeroes(data: &[u8]) -> bool {
    data.iter().all(|&b| b == 0)
}

fn check_data_block_revision(
    logger: &mut Logger<'_>,
    data: &[u8],
    block_name: &str,
    max_revision: u8,
) {
    let flags = get_bit_range(data[0x01], 7, 3);
    let revision = get_bit_range(data[0x01], 2, 0);

    if revision > max_revision {
        add_failure!(
            logger,
            "{}: Unexpected revision ({} != {}).",
            block_name,
            revision,
            max_revision
        );
    }
    if flags != 0 {
        add_failure!(
            logger,
            "{}: Unexpected flags (0x{:02x}).",
            block_name,
            flags
        );
    }
}

fn parse_display_params_block(logger: &mut Logger<'_>, data: &[u8]) -> Option<DisplayParams> {
    let size = data.len();

    check_data_block_revision(logger, data, "Display Parameters Data Block", 0);

    if size != 0x0F {
        add_failure!(
            logger,
            "Display Parameters Data Block: DisplayID payload length is different than expected ({} != {})",
            size,
            0x0F
        );
        return None;
    }

    let mut params = DisplayParams {
        horiz_image_mm: 0.1 * f32::from(u16::from(data[0x03]) | (u16::from(data[0x04]) << 8)),
        vert_image_mm: 0.1 * f32::from(u16::from(data[0x05]) | (u16::from(data[0x06]) << 8)),
        horiz_pixels: i32::from(data[0x07]) | (i32::from(data[0x08]) << 8),
        vert_pixels: i32::from(data[0x09]) | (i32::from(data[0x0A]) << 8),
        ..Default::default()
    };

    let raw_features = data[0x0B];
    params.features.audio = has_bit(raw_features, 7);
    params.features.separate_audio_inputs = has_bit(raw_features, 6);
    params.features.audio_input_override = has_bit(raw_features, 5);
    params.features.power_management = has_bit(raw_features, 4);
    params.features.fixed_timing = has_bit(raw_features, 3);
    params.features.fixed_pixel_format = has_bit(raw_features, 2);
    params.features.ai = has_bit(raw_features, 1);
    params.features.deinterlacing = has_bit(raw_features, 0);

    if data[0x0C] != 0xFF {
        params.gamma = f32::from(data[0x0C]) / 100.0 + 1.0;
    }

    params.aspect_ratio = f32::from(data[0x0D]) / 100.0 + 1.0;

    params.bits_per_color_overall = range_i32(data[0x0E], 7, 4) + 1;
    params.bits_per_color_native = range_i32(data[0x0E], 3, 0) + 1;

    Some(params)
}

fn timing_aspect_ratio_is_valid(raw: u8) -> bool {
    matches!(
        TimingAspectRatio(u32::from(raw)),
        TimingAspectRatio::RATIO_1_1
            | TimingAspectRatio::RATIO_5_4
            | TimingAspectRatio::RATIO_4_3
            | TimingAspectRatio::RATIO_15_9
            | TimingAspectRatio::RATIO_16_9
            | TimingAspectRatio::RATIO_16_10
            | TimingAspectRatio::RATIO_64_27
            | TimingAspectRatio::RATIO_256_135
            | TimingAspectRatio::UNDEFINED
    )
}

/// `_di_displayid_parse_type_1_7_timing()`: parses a type I or type VII
/// timing; upstream's boolean result is always true.
pub fn parse_type_1_7_timing(
    logger: &mut Logger<'_>,
    prefix: &str,
    data: &[u8],
    is_type7: bool,
) -> TypeIIiViiTiming {
    let mut t = TypeIIiViiTiming::default();

    let raw_pixel_clock =
        i32::from(data[0]) | (i32::from(data[1]) << 8) | (i32::from(data[2]) << 16);
    if is_type7 {
        t.pixel_clock_mhz = f64::from(1 + raw_pixel_clock) * 0.001;
    } else {
        t.pixel_clock_mhz = f64::from(1 + raw_pixel_clock) * 0.01;
    }

    t.preferred = has_bit(data[3], 7);
    t.interlaced = has_bit(data[3], 4);

    let stereo_3d = get_bit_range(data[3], 6, 5);
    match TypeIIiViiTimingStereo3d(u32::from(stereo_3d)) {
        s @ (TypeIIiViiTimingStereo3d::NEVER
        | TypeIIiViiTimingStereo3d::ALWAYS
        | TypeIIiViiTimingStereo3d::USER) => t.stereo_3d = s,
        _ => add_failure!(logger, "{}: Reserved stereo 0x{:02x}.", prefix, stereo_3d),
    }

    let aspect_ratio = get_bit_range(data[3], 3, 0);
    if timing_aspect_ratio_is_valid(aspect_ratio) {
        t.aspect_ratio = TimingAspectRatio(u32::from(aspect_ratio));
    } else {
        t.aspect_ratio = TimingAspectRatio::UNDEFINED;
        add_failure!(logger, "{}: Unknown aspect 0x{:02x}.", prefix, aspect_ratio);
    }

    t.horiz_active = 1 + (i32::from(data[4]) | (i32::from(data[5]) << 8));
    t.horiz_blank = 1 + (i32::from(data[6]) | (i32::from(data[7]) << 8));
    t.horiz_offset = 1 + (i32::from(data[8]) | (range_i32(data[9], 6, 0) << 8));
    t.horiz_sync_polarity = TypeIIiViiTimingSyncPolarity(u32::from(has_bit(data[9], 7)));
    t.horiz_sync_width = 1 + (i32::from(data[10]) | (i32::from(data[11]) << 8));
    t.vert_active = 1 + (i32::from(data[12]) | (i32::from(data[13]) << 8));
    t.vert_blank = 1 + (i32::from(data[14]) | (i32::from(data[15]) << 8));
    t.vert_offset = 1 + (i32::from(data[16]) | (range_i32(data[17], 6, 0) << 8));
    t.vert_sync_polarity = TypeIIiViiTimingSyncPolarity(u32::from(has_bit(data[17], 7)));
    t.vert_sync_width = 1 + (i32::from(data[18]) | (i32::from(data[19]) << 8));

    t
}

fn parse_type_i_timing_block(logger: &mut Logger<'_>, data: &[u8]) -> Vec<TypeIIiViiTiming> {
    let size = data.len();
    let mut timings = Vec::new();

    check_data_block_revision(
        logger,
        data,
        "Video Timing Modes Type 1 - Detailed Timings Data Block",
        1,
    );

    if !(size - DISPLAYID_DATA_BLOCK_HEADER_SIZE).is_multiple_of(DISPLAYID_TYPE_I_TIMING_SIZE) {
        add_failure!(
            logger,
            "Video Timing Modes Type 1 - Detailed Timings Data Block: payload size not divisible by element size."
        );
    }

    let mut i = DISPLAYID_DATA_BLOCK_HEADER_SIZE;
    while i + DISPLAYID_TYPE_I_TIMING_SIZE <= size {
        let t = parse_type_1_7_timing(
            logger,
            "Video Timing Modes Type 1 - Detailed Timings Data Block",
            &data[i..],
            false,
        );
        assert!(timings.len() < DISPLAYID_MAX_TYPE_I_TIMINGS);
        timings.push(t);
        i += DISPLAYID_TYPE_I_TIMING_SIZE;
    }

    timings
}

fn parse_type_ii_timing(logger: &mut Logger<'_>, data: &[u8]) -> TypeIIiViiTiming {
    let mut t = TypeIIiViiTiming {
        aspect_ratio: TimingAspectRatio::UNDEFINED,
        ..Default::default()
    };

    let raw_pixel_clock =
        i32::from(data[0]) | (i32::from(data[1]) << 8) | (i32::from(data[2]) << 16);
    t.pixel_clock_mhz = f64::from(1 + raw_pixel_clock) * 0.01;

    t.preferred = has_bit(data[3], 7);
    t.interlaced = has_bit(data[3], 4);

    let stereo_3d = get_bit_range(data[3], 6, 5);
    match TypeIIiViiTimingStereo3d(u32::from(stereo_3d)) {
        s @ (TypeIIiViiTimingStereo3d::NEVER
        | TypeIIiViiTimingStereo3d::ALWAYS
        | TypeIIiViiTimingStereo3d::USER) => t.stereo_3d = s,
        _ => add_failure!(
            logger,
            "Video Timing Modes Type 2 - Detailed Timings Data Block: Reserved stereo 0x{:02x}.",
            stereo_3d
        ),
    }

    t.horiz_sync_polarity = TypeIIiViiTimingSyncPolarity(u32::from(has_bit(data[3], 3)));
    t.vert_sync_polarity = TypeIIiViiTimingSyncPolarity(u32::from(has_bit(data[3], 2)));

    if get_bit_range(data[3], 1, 0) != 0 {
        add_failure!(
            logger,
            "Video Timing Modes Type 2 - Detailed Timings Data Block: Timing Options bit 1-0 are reserved."
        );
    }

    t.horiz_active = 8 + 8 * (i32::from(data[4]) | (range_i32(data[5], 0, 0) << 8));
    t.horiz_blank = 8 + 8 * range_i32(data[5], 7, 1);
    t.horiz_offset = 8 + 8 * range_i32(data[6], 7, 4);
    t.horiz_sync_width = 8 + 8 * range_i32(data[6], 3, 0);
    t.vert_active = 1 + (i32::from(data[7]) | (range_i32(data[8], 3, 0) << 8));
    if get_bit_range(data[8], 7, 4) != 0 {
        add_failure!(
            logger,
            "Video Timing Modes Type 2 - Detailed Timings Data Block: Vertical Active Image bits 7-4 are reserved."
        );
    }
    t.vert_blank = 1 + i32::from(data[9]);
    t.vert_offset = 1 + range_i32(data[9], 7, 4);
    t.vert_sync_width = 1 + range_i32(data[9], 3, 0);

    t
}

fn parse_type_ii_timing_block(logger: &mut Logger<'_>, data: &[u8]) -> Vec<TypeIIiViiTiming> {
    let size = data.len();
    let mut timings = Vec::new();

    check_data_block_revision(
        logger,
        data,
        "Video Timing Modes Type 2 - Detailed Timings Data Block",
        0,
    );

    if !(size - DISPLAYID_DATA_BLOCK_HEADER_SIZE).is_multiple_of(DISPLAYID_TYPE_II_TIMING_SIZE) {
        add_failure!(
            logger,
            "Video Timing Modes Type 2 - Detailed Timings Data Block: payload size not divisible by element size."
        );
    }

    let mut i = DISPLAYID_DATA_BLOCK_HEADER_SIZE;
    while i + DISPLAYID_TYPE_II_TIMING_SIZE <= size {
        let t = parse_type_ii_timing(logger, &data[i..]);
        assert!(timings.len() < DISPLAYID_MAX_TYPE_II_TIMINGS);
        timings.push(t);
        i += DISPLAYID_TYPE_II_TIMING_SIZE;
    }

    timings
}

fn parse_tiled_topo_block(logger: &mut Logger<'_>, data: &[u8]) -> Option<TiledTopo> {
    let size = data.len();

    check_data_block_revision(logger, data, "Tiled Display Topology Data Block", 0);

    if size - DISPLAYID_DATA_BLOCK_HEADER_SIZE != 22 {
        add_failure!(
            logger,
            "Tiled Display Topology Data Block: DisplayID payload length is different than expected ({} != {})",
            size - DISPLAYID_DATA_BLOCK_HEADER_SIZE,
            22
        );
        return None;
    }

    let mut tiled_topo = TiledTopo::default();

    let raw_caps = data[0x03];
    tiled_topo.caps.single_enclosure = has_bit(raw_caps, 7);
    let mut has_bezel = has_bit(raw_caps, 6);
    let raw_missing_recv_behavior = get_bit_range(raw_caps, 4, 3);
    let raw_single_recv_behavior = get_bit_range(raw_caps, 2, 0);

    if has_bit(raw_caps, 5) {
        add_failure!(
            logger,
            "Tiled Display Topology Data Block: Capability bit 5 is reserved."
        );
    }

    match TiledTopoMissingRecvBehavior(u32::from(raw_missing_recv_behavior)) {
        b @ (TiledTopoMissingRecvBehavior::UNDEF | TiledTopoMissingRecvBehavior::TILE_ONLY) => {
            tiled_topo.caps.missing_recv_behavior = b;
        }
        _ => add_failure!(
            logger,
            "Tiled Display Topology Data Block: Behavior if more than one tile and fewer than total number of tiles set to reserved value 0x{:02x}.",
            raw_missing_recv_behavior
        ),
    }

    match TiledTopoSingleRecvBehavior(u32::from(raw_single_recv_behavior)) {
        b @ (TiledTopoSingleRecvBehavior::UNDEF
        | TiledTopoSingleRecvBehavior::TILE_ONLY
        | TiledTopoSingleRecvBehavior::SCALED
        | TiledTopoSingleRecvBehavior::CLONED) => {
            tiled_topo.caps.single_recv_behavior = b;
        }
        _ => add_failure!(
            logger,
            "Tiled Display Topology Data Block: Behavior if it is the only tile set to reserved value 0x{:02x}.",
            raw_single_recv_behavior
        ),
    }

    tiled_topo.total_horiz_tiles =
        1 + (range_i32(data[0x04], 7, 4) | (range_i32(data[0x06], 7, 6) << 4));
    tiled_topo.total_vert_tiles =
        1 + (range_i32(data[0x04], 3, 0) | (range_i32(data[0x06], 5, 4) << 4));

    tiled_topo.horiz_tile_location =
        1 + (range_i32(data[0x05], 7, 4) | (range_i32(data[0x06], 3, 2) << 4));
    tiled_topo.vert_tile_location =
        1 + (range_i32(data[0x05], 3, 0) | (range_i32(data[0x06], 1, 0) << 4));

    tiled_topo.horiz_tile_pixels = 1 + (i32::from(data[0x07]) | (i32::from(data[0x08]) << 8));
    tiled_topo.vert_tile_lines = 1 + (i32::from(data[0x09]) | (i32::from(data[0x0A]) << 8));

    let px_mult = f32::from(data[0x0B]);
    if has_bezel && px_mult == 0.0 {
        add_failure!(
            logger,
            "Tiled Display Topology Data Block: Bezel information bit is set, but the pixel multiplier is zero."
        );
        has_bezel = false;
    }

    if has_bezel {
        tiled_topo.bezel = Some(TiledTopoBezel {
            top_px: px_mult * f32::from(data[0x0C]) * 0.1,
            bottom_px: px_mult * f32::from(data[0x0D]) * 0.1,
            right_px: px_mult * f32::from(data[0x0E]) * 0.1,
            left_px: px_mult * f32::from(data[0x0F]) * 0.1,
        });
    } else {
        if px_mult != 0.0 {
            add_failure!(
                logger,
                "Tiled Display Topology Data Block: No bezel information, but the pixel multiplier is non-zero."
            );
        }
        if !is_all_zeroes(&data[0x0C..0x0C + 4]) {
            add_failure!(
                logger,
                "Tiled Display Topology Data Block: No bezel information, but the bezel size is non-zero."
            );
        }
    }

    tiled_topo.vendor_id.copy_from_slice(&data[0x10..0x13]);
    tiled_topo.product_code = u16::from(data[0x13]) | (u16::from(data[0x14]) << 8);
    tiled_topo.serial_number = u32::from(data[0x15])
        | (u32::from(data[0x16]) << 8)
        | (u32::from(data[0x17]) << 16)
        | (u32::from(data[0x18]) << 24);

    Some(tiled_topo)
}

fn parse_type_iii_timing(logger: &mut Logger<'_>, data: &[u8]) -> Option<TypeIiiTiming> {
    let mut t = TypeIiiTiming {
        preferred: has_bit(data[0], 7),
        ..Default::default()
    };

    let algo = get_bit_range(data[0], 6, 4);
    match TypeIiiTimingAlgo(u32::from(algo)) {
        a
        @ (TypeIiiTimingAlgo::CVT_STANDARD_BLANKING | TypeIiiTimingAlgo::CVT_REDUCED_BLANKING) => {
            t.algo = a
        }
        _ => {
            add_failure!(
                logger,
                "Video Timing Modes Type 3 - Short Timings Data Block: Reserved algorithm 0x{:02x}.",
                algo
            );
            return None;
        }
    }

    let aspect_ratio = get_bit_range(data[0], 3, 0);
    if timing_aspect_ratio_is_valid(aspect_ratio) {
        t.aspect_ratio = TimingAspectRatio(u32::from(aspect_ratio));
    } else {
        add_failure!(
            logger,
            "Video Timing Modes Type 3 - Short Timings Data Block: Reserved aspect ratio 0x{:02x}.",
            aspect_ratio
        );
        return None;
    }

    t.horiz_active = (i32::from(data[1]) + 1) * 8;
    t.interlaced = has_bit(data[2], 7);
    t.refresh_rate_hz = range_i32(data[2], 6, 0) + 1;

    Some(t)
}

fn parse_type_iii_timing_block(logger: &mut Logger<'_>, data: &[u8]) -> Vec<TypeIiiTiming> {
    let size = data.len();
    let mut timings = Vec::new();

    check_data_block_revision(
        logger,
        data,
        "Video Timing Modes Type 3 - Short Timings Data Block",
        1,
    );

    if !(size - DISPLAYID_DATA_BLOCK_HEADER_SIZE).is_multiple_of(DISPLAYID_TYPE_III_TIMING_SIZE) {
        add_failure!(
            logger,
            "Video Timing Modes Type 3 - Short Timings Data Block: payload size not divisible by element size."
        );
    }

    let mut i = DISPLAYID_DATA_BLOCK_HEADER_SIZE;
    while i + DISPLAYID_TYPE_III_TIMING_SIZE <= size {
        if let Some(t) = parse_type_iii_timing(logger, &data[i..]) {
            assert!(timings.len() < DISPLAYID_MAX_TYPE_III_TIMINGS);
            timings.push(t);
        }
        i += DISPLAYID_TYPE_III_TIMING_SIZE;
    }

    timings
}

/// Parses a data block and returns its size, or `None` if parsing of the
/// whole section fails (upstream returns -1).
fn parse_data_block(
    displayid: &mut Displayid,
    logger: &mut Logger<'_>,
    data: &[u8],
) -> Option<usize> {
    let size = data.len();
    assert!(size >= DISPLAYID_DATA_BLOCK_HEADER_SIZE);

    let tag = data[0x00];
    let data_block_size = usize::from(data[0x02]) + DISPLAYID_DATA_BLOCK_HEADER_SIZE;
    if data_block_size > size {
        add_failure!(
            logger,
            "The length of this DisplayID data block ({}) exceeds the number of bytes remaining ({})",
            data_block_size,
            size
        );
        return Some(data_block_size);
    }

    // Only the bytes of this data block are visible to the block parsers.
    let data = &data[..data_block_size];

    let block_data = match DataBlockTag(u32::from(tag)) {
        DataBlockTag::DISPLAY_PARAMS => {
            DataBlockData::DisplayParams(parse_display_params_block(logger, data)?)
        }
        DataBlockTag::TYPE_I_TIMING => {
            DataBlockData::TypeITimings(parse_type_i_timing_block(logger, data))
        }
        DataBlockTag::TILED_DISPLAY_TOPO => match parse_tiled_topo_block(logger, data) {
            Some(t) => DataBlockData::TiledTopo(t),
            None => return Some(data_block_size),
        },
        DataBlockTag::TYPE_II_TIMING => {
            DataBlockData::TypeIiTimings(parse_type_ii_timing_block(logger, data))
        }
        DataBlockTag::TYPE_III_TIMING => {
            DataBlockData::TypeIiiTimings(parse_type_iii_timing_block(logger, data))
        }
        DataBlockTag::PRODUCT_ID
        | DataBlockTag::COLOR_CHARACT
        | DataBlockTag::TYPE_IV_TIMING
        | DataBlockTag::VESA_TIMING
        | DataBlockTag::CEA_TIMING
        | DataBlockTag::TIMING_RANGE_LIMITS
        | DataBlockTag::PRODUCT_SERIAL
        | DataBlockTag::ASCII_STRING
        | DataBlockTag::DISPLAY_DEVICE_DATA
        | DataBlockTag::INTERFACE_POWER_SEQ
        | DataBlockTag::TRANSFER_CHARACT
        | DataBlockTag::DISPLAY_INTERFACE
        | DataBlockTag::STEREO_DISPLAY_INTERFACE
        | DataBlockTag::TYPE_V_TIMING
        | DataBlockTag::TYPE_VI_TIMING => DataBlockData::None, // Unsupported, ignored
        _ if tag == 0x7F => {
            // Vendor-specific data block, ignored
            return Some(data_block_size);
        }
        _ => {
            add_failure!(
                logger,
                "Unknown DisplayID Data Block (0x{:x}, length {})",
                tag,
                data_block_size - DISPLAYID_DATA_BLOCK_HEADER_SIZE
            );
            return Some(data_block_size);
        }
    };

    assert!(displayid.data_blocks.len() < DISPLAYID_MAX_DATA_BLOCKS);
    displayid.data_blocks.push(DataBlock {
        tag: DataBlockTag(u32::from(tag)),
        data: block_data,
    });
    Some(data_block_size)
}

fn is_data_block_end(data: &[u8]) -> bool {
    if data.len() < DISPLAYID_DATA_BLOCK_HEADER_SIZE {
        return true;
    }
    is_all_zeroes(&data[..DISPLAYID_DATA_BLOCK_HEADER_SIZE])
}

fn validate_checksum(data: &[u8]) -> bool {
    data.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

impl Displayid {
    /// `_di_displayid_parse_version()`.
    pub fn parse_version(data: &[u8]) -> i32 {
        if data.is_empty() {
            return 0;
        }
        i32::from(get_bit_range(data[0x00], 7, 4))
    }

    /// `_di_displayid_parse()`.
    pub fn parse(data: &[u8], logger: &mut Logger<'_>) -> Result<Self, Error> {
        let size = data.len();
        if size < DISPLAYID_MIN_SIZE {
            return Err(Error::Invalid);
        }

        let mut displayid = Self {
            version: Self::parse_version(data),
            revision: i32::from(get_bit_range(data[0x00], 3, 0)),
            ..Default::default()
        };

        // DisplayID v2 and later are not handled here.
        if displayid.version == 0 || displayid.version > 1 {
            return Err(Error::NotSupported);
        }

        let section_size = usize::from(data[0x01]) + DISPLAYID_MIN_SIZE;
        if section_size > DISPLAYID_MAX_SIZE || section_size > size {
            return Err(Error::Invalid);
        }

        if !validate_checksum(&data[..section_size]) {
            return Err(Error::Invalid);
        }

        let product_type = data[0x02];
        match ProductType(u32::from(product_type)) {
            p @ (ProductType::EXTENSION
            | ProductType::TEST
            | ProductType::DISPLAY_PANEL
            | ProductType::STANDALONE_DISPLAY
            | ProductType::TV_RECEIVER
            | ProductType::REPEATER
            | ProductType::DIRECT_DRIVE) => displayid.product_type = p,
            _ => return Err(Error::Invalid),
        }

        let mut i = DISPLAYID_MIN_SIZE - 1;
        let mut max_data_block_size = 0;
        while i < section_size - 1 {
            max_data_block_size = section_size - 1 - i;
            if is_data_block_end(&data[i..i + max_data_block_size]) {
                break;
            }

            let Some(data_block_size) =
                parse_data_block(&mut displayid, logger, &data[i..i + max_data_block_size])
            else {
                // PORT: upstream fails without errno, see the note in edid.rs.
                return Err(Error::Invalid);
            };
            assert!(data_block_size > 0);
            i += data_block_size;
        }

        // PORT: after an oversized data block upstream reads past the end of
        // the section here; the padding is checked up to the end of the data.
        let padding = data.get(i..).unwrap_or(&[]);
        let padding = &padding[..padding.len().min(max_data_block_size)];
        if !is_all_zeroes(padding) {
            if max_data_block_size < DISPLAYID_DATA_BLOCK_HEADER_SIZE {
                add_failure!(
                    logger,
                    "Not enough bytes remain ({}) for a DisplayID data block and the DisplayID filler is non-0.",
                    max_data_block_size
                );
            } else {
                add_failure!(logger, "Padding: Contains non-zero bytes.");
            }
        }

        Ok(displayid)
    }

    /// `di_displayid_get_version()`.
    pub fn get_version(&self) -> i32 {
        self.version
    }

    /// `di_displayid_get_revision()`.
    pub fn get_revision(&self) -> i32 {
        self.revision
    }

    /// `di_displayid_get_product_type()`.
    pub fn get_product_type(&self) -> ProductType {
        self.product_type
    }

    /// `di_displayid_get_data_blocks()`.
    pub fn get_data_blocks(&self) -> &[DataBlock] {
        &self.data_blocks
    }
}
