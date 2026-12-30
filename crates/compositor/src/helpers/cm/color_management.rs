// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): the names other units use
// (`ImageDescription`, `PImageDescription`); owner: helpers, which owns the
// whole file (colour management: primaries, transfer functions, image
// descriptions and their registry).
//
// Notes:
// - The enums are `Primaries`, `TransferFunction` and `NoShader`; the primaries class is `PrimariesInfo` and the image description data is `ImageDescriptionData` (their names would collide with the enum and the contract's `ImageDescription`); its nested luminance and ICC data are `PcLuminances`, `PcMasteringLuminances` and `IccData`.
// - The conversions from the protocol enums panic on values the enums do not have (unsupported values must be rejected earlier).
// - The conversion functions carry suffixes instead of overloads (`*_to_wp`/`*_from_wp`, `from_primaries`/`from_name`/`from_id`, `from_data`/`from_id`, `convert_color`/`convert_color_rgba`); default arguments are written at the call sites.
// - The registries (known primaries, known descriptions, primaries conversion) are thread-local (pointers are `!Send`, docs/CONVENTIONS.md section 5). The built-in image descriptions (`default_gamma22_image_description()` ...) are functions; the registry registers them first, in declaration order, so their ids are stable.
// - `convert_matrix` returns the cached matrix by value.
// - `RgbaColor` is a struct with the named channels in `c` and `Index`/`IndexMut` for `v[i]`.
// - The primaries are formatted by `format_primaries` (the type is hyperwm-graphics'); the luminances and the image description are `Display`.
// - `from_icc` reads `render:icc_vcgt_enabled` as the boolean option of the option table.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{DivAssign, Index, IndexMut, MulAssign};
use std::path::Path;

use hyperwm_graphics::color::{Matrix3, PcPrimaries, Xy, Xyz, xy2xyz};
use hyperwm_protocols::color_management_v1::{
    WpColorManagerV1Primaries, WpColorManagerV1TransferFunction,
};
use hyperwm_utils::math::{Mat3x3, clamp};
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_unique};

use crate::config::config_value::ConfigValue;
use crate::helpers::color::ColorRgba;
use crate::helpers::transfer_function::{self, Tf};
use crate::log;
use crate::render::texture::ITexture;
use crate::render::types::{CmSettings, TfRange};

pub const SDR_MIN_LUMINANCE: f32 = 0.2;
pub const SDR_MAX_LUMINANCE: f32 = 80.0;
pub const SDR_REF_LUMINANCE: f32 = 80.0;
pub const HDR_MIN_LUMINANCE: f32 = 0.005;
pub const HDR_MAX_LUMINANCE: f32 = 10000.0;
pub const HDR_REF_LUMINANCE: f32 = 203.0;
pub const HLG_MAX_LUMINANCE: f32 = 1000.0;

/// How a monitor can do colour management without a shader.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NoShader {
    #[default]
    Disable = 0,
    Always = 1,
    Ondemand = 2,
    Ignore = 3,
}

/// The named colour primaries.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Primaries {
    #[default]
    Srgb = 1,
    PalM = 2,
    Pal = 3,
    Ntsc = 4,
    GenericFilm = 5,
    Bt2020 = 6,
    Cie1931Xyz = 7,
    DciP3 = 8,
    DisplayP3 = 9,
    AdobeRgb = 10,
}

impl Primaries {
    /// The primaries of a raw value, for the values the enum has.
    pub fn from_u32(value: u32) -> Option<Primaries> {
        Some(match value {
            1 => Primaries::Srgb,
            2 => Primaries::PalM,
            3 => Primaries::Pal,
            4 => Primaries::Ntsc,
            5 => Primaries::GenericFilm,
            6 => Primaries::Bt2020,
            7 => Primaries::Cie1931Xyz,
            8 => Primaries::DciP3,
            9 => Primaries::DisplayP3,
            10 => Primaries::AdobeRgb,
            _ => return None,
        })
    }
}

/// The named transfer functions.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TransferFunction {
    Linear = 0,
    Bt1886 = 1,
    #[default]
    Gamma22 = 2,
    Gamma28 = 3,
    St240 = 4,
    ExtLinear = 5,
    Log100 = 6,
    Log316 = 7,
    Xvycc = 8,
    Srgb = 9,
    ExtSrgb = 10,
    St2084Pq = 11,
    St428 = 12,
    Hlg = 13,
}

impl TransferFunction {
    /// The transfer function of a raw value, for the values the enum has.
    pub fn from_u32(value: u32) -> Option<TransferFunction> {
        Some(match value {
            0 => TransferFunction::Linear,
            1 => TransferFunction::Bt1886,
            2 => TransferFunction::Gamma22,
            3 => TransferFunction::Gamma28,
            4 => TransferFunction::St240,
            5 => TransferFunction::ExtLinear,
            6 => TransferFunction::Log100,
            7 => TransferFunction::Log316,
            8 => TransferFunction::Xvycc,
            9 => TransferFunction::Srgb,
            10 => TransferFunction::ExtSrgb,
            11 => TransferFunction::St2084Pq,
            12 => TransferFunction::St428,
            13 => TransferFunction::Hlg,
            _ => return None,
        })
    }
}

// NOTE should be ok this way. unsupported primaries/tfs must be rejected earlier. supported enum values should be in sync with proto.
// might need a proper switch-case and additional INVALID enum value.
/// Converts the primaries to wp.
pub fn convert_primaries_to_wp(primaries: Primaries) -> WpColorManagerV1Primaries {
    WpColorManagerV1Primaries(primaries as u32)
}

/// Converts the primaries from wp.
pub fn convert_primaries_from_wp(primaries: WpColorManagerV1Primaries) -> Primaries {
    Primaries::from_u32(primaries.0).unwrap_or_else(|| {
        panic!(
            "convert_primaries: unsupported primaries {} must be rejected earlier",
            primaries.0
        )
    })
}

/// Converts the transfer function to wp.
pub fn convert_transfer_function_to_wp(
    tf: TransferFunction,
    use_v1_srgb: bool,
) -> WpColorManagerV1TransferFunction {
    match tf {
        TransferFunction::Linear => {
            log!(
                Trace,
                "CM_TRANSFER_FUNCTION_LINEAR is internal and buffers with this TF shouldn't go outside. Returning \
                 WP_COLOR_MANAGER_V1_TRANSFER_FUNCTION_EXT_LINEAR for preferred description instead"
            );
            WpColorManagerV1TransferFunction::EXT_LINEAR
        }
        TransferFunction::Srgb => {
            if use_v1_srgb {
                WpColorManagerV1TransferFunction::SRGB
            } else {
                WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4
            }
        }
        _ => WpColorManagerV1TransferFunction(tf as u32),
    }
}

/// Converts the transfer function from wp.
pub fn convert_transfer_function_from_wp(tf: WpColorManagerV1TransferFunction) -> TransferFunction {
    match tf {
        WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4 => TransferFunction::Srgb,
        _ => TransferFunction::from_u32(tf.0).unwrap_or_else(|| {
            panic!("convert_transfer_function: unsupported transfer function {} must be rejected earlier", tf.0)
        }),
    }
}

pub fn tf_to_string(tf: TransferFunction) -> String {
    match tf {
        TransferFunction::Linear => "TF:INTERNAL LINEAR NOT NORMALISED",
        TransferFunction::Bt1886 => "TF:BT1886",
        TransferFunction::Gamma22 => "TF:GAMMA22",
        TransferFunction::Gamma28 => "TF:GAMMA28",
        TransferFunction::St240 => "TF:ST240",
        TransferFunction::ExtLinear => "TF:EXT_LINEAR",
        TransferFunction::Log100 => "TF:LOG_100",
        TransferFunction::Log316 => "TF:LOG_316",
        TransferFunction::Xvycc => "TF:XVYCC",
        TransferFunction::Srgb => "TF:SRGB",
        TransferFunction::ExtSrgb => "TF:EXT_SRGB",
        TransferFunction::St2084Pq => "TF:ST2084_PQ",
        TransferFunction::St428 => "TF:ST428",
        TransferFunction::Hlg => "TF:HLG",
    }
    .to_string()
}

/// `SPCPRimaries`.
pub type SpcPrimaries = PcPrimaries;

const fn prim(
    rx: f64,
    ry: f64,
    gx: f64,
    gy: f64,
    bx: f64,
    by: f64,
    wx: f64,
    wy: f64,
) -> PcPrimaries {
    PcPrimaries {
        red: Xy { x: rx, y: ry },
        green: Xy { x: gx, y: gy },
        blue: Xy { x: bx, y: by },
        white: Xy { x: wx, y: wy },
    }
}

/// The color primaries module.
pub mod color_primaries {
    use super::{PcPrimaries, prim};

    pub static BT709: PcPrimaries = prim(0.64, 0.33, 0.30, 0.60, 0.15, 0.06, 0.3127, 0.3290);

    pub static DEFAULT_PRIMARIES: PcPrimaries = BT709;

    pub static PAL_M: PcPrimaries = prim(0.67, 0.33, 0.21, 0.71, 0.14, 0.08, 0.310, 0.316);

    pub static PAL: PcPrimaries = prim(0.640, 0.330, 0.290, 0.600, 0.150, 0.060, 0.3127, 0.3290);

    pub static NTSC: PcPrimaries = prim(0.630, 0.340, 0.310, 0.595, 0.155, 0.070, 0.3127, 0.3290);

    // ITU-T H.273 lists the colour primaries 8 (generic film) as green, blue,
    // red; red is (0.681, 0.319).
    pub static GENERIC_FILM: PcPrimaries =
        prim(0.681, 0.319, 0.243, 0.692, 0.145, 0.049, 0.310, 0.316);

    pub static BT2020: PcPrimaries = prim(0.708, 0.292, 0.170, 0.797, 0.131, 0.046, 0.3127, 0.3290);

    pub static CIE1931_XYZ: PcPrimaries = prim(1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0 / 3.0, 1.0 / 3.0);

    pub static DCI_P3: PcPrimaries = prim(0.680, 0.320, 0.265, 0.690, 0.150, 0.060, 0.314, 0.351);

    pub static DISPLAY_P3: PcPrimaries =
        prim(0.680, 0.320, 0.265, 0.690, 0.150, 0.060, 0.3127, 0.3290);

    pub static ADOBE_RGB: PcPrimaries = prim(
        0.6400, 0.3300, 0.2100, 0.7100, 0.1500, 0.0600, 0.3127, 0.3290,
    );
}

/// `SVCGTTable16`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VcgtTable16 {
    pub channels: u16,
    pub entries: u16,
    pub entry_size: u16,
    pub ch: [Vec<u16>; 3],
}

/// Returns the primaries.
pub fn get_primaries(name: Primaries) -> &'static PcPrimaries {
    match name {
        Primaries::Srgb => &color_primaries::BT709,
        Primaries::Bt2020 => &color_primaries::BT2020,
        Primaries::PalM => &color_primaries::PAL_M,
        Primaries::Pal => &color_primaries::PAL,
        Primaries::Ntsc => &color_primaries::NTSC,
        Primaries::GenericFilm => &color_primaries::GENERIC_FILM,
        Primaries::Cie1931Xyz => &color_primaries::CIE1931_XYZ,
        Primaries::DciP3 => &color_primaries::DCI_P3,
        Primaries::DisplayP3 => &color_primaries::DISPLAY_P3,
        Primaries::AdobeRgb => &color_primaries::ADOBE_RGB,
    }
}

/// Formats the primaries.
pub fn format_primaries(primaries: &PcPrimaries) -> String {
    format!(
        "[r={},{} g={},{} b={},{} w={},{}]",
        primaries.red.x,
        primaries.red.y,
        primaries.green.x,
        primaries.green.y,
        primaries.blue.x,
        primaries.blue.y,
        primaries.white.x,
        primaries.white.y
    )
}

// ---------------------------------------------------------------------------
// Registries
// ---------------------------------------------------------------------------

// Entries are never removed: an id names one record for the whole session
// (the protocol forbids reusing identities). The lookups go through hash
// indexes (hash of the compared fields -> positions), confirmed with
// `PartialEq`, so equal values keep finding the same record.
#[derive(Default)]
struct Registry {
    known_primaries: Vec<Up<PrimariesInfo>>,
    primaries_index: HashMap<u64, Vec<usize>>,
    known_descriptions: Vec<Up<ImageDescription>>,
    descriptions_index: HashMap<u64, Vec<usize>>,
    primaries_conversion: BTreeMap<(u32, u32), Matrix3>,
    defaults: Vec<PImageDescription>,
}

/// The hash key bits of a float: equal floats give equal bits (both zeros
/// are one key). NaNs hash to their bits but never compare equal, so they
/// never find a record.
fn float_key(value: f64) -> u64 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

fn hash_primaries(primaries: &PcPrimaries, hasher: &mut DefaultHasher) {
    for c in [
        primaries.red,
        primaries.green,
        primaries.blue,
        primaries.white,
    ] {
        float_key(c.x).hash(hasher);
        float_key(c.y).hash(hasher);
    }
}

/// The hash of the primaries, consistent with their `PartialEq`.
fn primaries_hash(primaries: &PcPrimaries) -> u64 {
    let mut hasher = DefaultHasher::new();
    hash_primaries(primaries, &mut hasher);
    hasher.finish()
}

/// The hash of the fields `ImageDescriptionData`'s `PartialEq` compares, or
/// `None` for an ICC description (never equal to anything).
fn description_hash(data: &ImageDescriptionData) -> Option<u64> {
    if data.icc.present {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    data.is_windows.hash(&mut hasher);
    data.transfer_function.hash(&mut hasher);
    float_key(f64::from(data.transfer_function_power)).hash(&mut hasher);
    data.primaries_name_set.hash(&mut hasher);
    if data.primaries_name_set {
        data.primaries_named.hash(&mut hasher);
    } else {
        hash_primaries(&data.primaries, &mut hasher);
    }
    hash_primaries(&data.mastering_primaries, &mut hasher);
    float_key(f64::from(data.luminances.min)).hash(&mut hasher);
    data.luminances.max.hash(&mut hasher);
    data.luminances.reference.hash(&mut hasher);
    float_key(f64::from(data.mastering_luminances.min)).hash(&mut hasher);
    data.mastering_luminances.max.hash(&mut hasher);
    data.max_cll.hash(&mut hasher);
    data.max_fall.hash(&mut hasher);
    Some(hasher.finish())
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
    static DEFAULTS_STATE: Cell<u8> = const { Cell::new(0) };
}

/// Registers the `inline const` image descriptions of the header, in their
/// declaration order, before anything else uses the registry.
fn ensure_defaults() {
    if DEFAULTS_STATE.with(|s| s.get()) != 0 {
        return;
    }
    DEFAULTS_STATE.with(|s| s.set(1));

    let descriptions = [
        ImageDescriptionData {
            transfer_function: TransferFunction::Gamma22,
            primaries_name_set: true,
            primaries_named: Primaries::Srgb,
            primaries: *get_primaries(Primaries::Srgb),
            luminances: PcLuminances {
                min: SDR_MIN_LUMINANCE,
                max: 80,
                reference: 80,
            },
            ..Default::default()
        },
        ImageDescriptionData {
            transfer_function: TransferFunction::Srgb,
            primaries_name_set: true,
            primaries_named: Primaries::Srgb,
            primaries: *get_primaries(Primaries::Srgb),
            luminances: PcLuminances {
                min: SDR_MIN_LUMINANCE,
                max: 80,
                reference: 80,
            },
            ..Default::default()
        },
        ImageDescriptionData {
            transfer_function: TransferFunction::St2084Pq,
            primaries_name_set: true,
            primaries_named: Primaries::Bt2020,
            primaries: *get_primaries(Primaries::Bt2020),
            luminances: PcLuminances {
                min: HDR_MIN_LUMINANCE,
                max: 10000,
                reference: 203,
            },
            ..Default::default()
        },
        ImageDescriptionData {
            transfer_function: TransferFunction::ExtLinear,
            is_windows: true,
            primaries_name_set: true,
            primaries_named: Primaries::Srgb,
            primaries: color_primaries::BT709,
            luminances: PcLuminances {
                reference: 203,
                ..Default::default()
            },
            ..Default::default()
        },
        ImageDescriptionData {
            transfer_function: TransferFunction::St2084Pq,
            is_windows: true,
            primaries_name_set: true,
            primaries_named: Primaries::Bt2020,
            primaries: color_primaries::BT2020,
            luminances: PcLuminances {
                reference: 203,
                ..Default::default()
            },
            ..Default::default()
        },
        ImageDescriptionData {
            transfer_function: TransferFunction::ExtLinear,
            // Keep scRGB's 80-nit encoding independently of the monitor's luminance metadata.
            is_windows: true,
            primaries_name_set: true,
            primaries_named: Primaries::Srgb,
            primaries: color_primaries::BT709,
            luminances: PcLuminances {
                min: 0.0,
                max: 10000,
                reference: 80,
            },
            ..Default::default()
        },
        // For internal use only
        // not normalised to 0.0 - 1.0
        // luminance values should be set to default SDR settings in SDR mode and to output settings in HDR mode
        // keep srgb primaries to avoid conversions for image exports
        ImageDescriptionData {
            transfer_function: TransferFunction::Linear,
            primaries_name_set: true,
            primaries_named: Primaries::Srgb,
            primaries: color_primaries::BT709,
            ..Default::default()
        },
    ];

    let registered: Vec<PImageDescription> = descriptions
        .iter()
        .map(ImageDescription::from_data_internal)
        .collect();
    REGISTRY.with(|r| r.borrow_mut().defaults = registered);
    DEFAULTS_STATE.with(|s| s.set(2));
}

fn default_description(index: usize) -> PImageDescription {
    ensure_defaults();
    REGISTRY.with(|r| r.borrow().defaults[index].clone())
}

pub fn default_gamma22_image_description() -> PImageDescription {
    default_description(0)
}

pub fn default_srgb_image_description() -> PImageDescription {
    default_description(1)
}

pub fn default_hdr_image_description() -> PImageDescription {
    default_description(2)
}

pub fn scrgb_image_description() -> PImageDescription {
    default_description(3)
}

pub fn bt2100_image_description() -> PImageDescription {
    default_description(4)
}

pub fn linear_image_description() -> PImageDescription {
    default_description(5)
}

pub fn linear_nn_image_description() -> PImageDescription {
    default_description(6)
}

// ---------------------------------------------------------------------------
// Primaries
// ---------------------------------------------------------------------------

/// A set of primaries with its derived matrices.
pub struct PrimariesInfo {
    id: u32,
    primaries: PcPrimaries,

    primaries2_xyz: Matrix3,
}

impl Object for PrimariesInfo {}
hyperwm_utils::impl_castable!(PrimariesInfo);

impl PrimariesInfo {
    fn new(primaries: &PcPrimaries, primaries_id: u32) -> Self {
        if !primaries.is_valid() {
            log!(
                Err,
                "Primaries {} describe no colour space, converting them as the identity",
                format_primaries(primaries)
            );
        }
        Self {
            id: primaries_id,
            primaries: *primaries,
            primaries2_xyz: primaries.to_xyz(),
        }
    }

    /// Creates a value from primaries.
    pub fn from_primaries(primaries: &PcPrimaries) -> Wp<PrimariesInfo> {
        ensure_defaults();
        Self::from_primaries_internal(primaries)
    }

    fn from_primaries_internal(primaries: &PcPrimaries) -> Wp<PrimariesInfo> {
        let hash = primaries_hash(primaries);
        let known = REGISTRY.with(|r| {
            let r = r.borrow();
            r.primaries_index.get(&hash).and_then(|positions| {
                positions
                    .iter()
                    .map(|&i| &r.known_primaries[i])
                    .find(|k| k.value() == primaries)
                    .map(|k| k.downgrade())
            })
        });
        if let Some(known) = known {
            return known;
        }

        let id = REGISTRY.with(|r| r.borrow().known_primaries.len() as u32 + 1);
        let up = make_unique(PrimariesInfo::new(primaries, id));
        let weak = up.downgrade();
        REGISTRY.with(|r| {
            let mut r = r.borrow_mut();
            let position = r.known_primaries.len();
            r.known_primaries.push(up);
            r.primaries_index.entry(hash).or_default().push(position);
        });
        weak
    }

    /// Creates a value from name.
    pub fn from_name(name: Primaries) -> Wp<PrimariesInfo> {
        Self::from_primaries(get_primaries(name))
    }

    /// Creates a value from id.
    pub fn from_id(primaries_id: u32) -> Wp<PrimariesInfo> {
        ensure_defaults();
        REGISTRY.with(|r| {
            let r = r.borrow();
            crate::assert_or_abort!(primaries_id as usize <= r.known_primaries.len());
            r.known_primaries[primaries_id as usize - 1].downgrade()
        })
    }

    /// `value`.
    pub fn value(&self) -> &PcPrimaries {
        &self.primaries
    }

    /// `id`.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// The matrix that converts rgb to xyz.
    pub fn to_xyz(&self) -> &Matrix3 {
        &self.primaries2_xyz
    }

    /// The matrix that converts rgb with these primaries to rgb with the `dst`
    /// primaries.
    pub fn convert_matrix(&self, dst: &Wp<PrimariesInfo>) -> Matrix3 {
        let dst = dst.pin();
        let cache_key = (self.id, dst.id);
        let cached = REGISTRY.with(|r| r.borrow().primaries_conversion.get(&cache_key).copied());
        if let Some(m) = cached {
            return m;
        }

        let m = self.primaries.convert_matrix(&dst.primaries);
        REGISTRY.with(|r| r.borrow_mut().primaries_conversion.insert(cache_key, m));
        m
    }
}

// ---------------------------------------------------------------------------
// Image description data
// ---------------------------------------------------------------------------

/// Luminances in cd/m²; protos and drm
/// expect min * 10000.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PcLuminances {
    /// 0.2 cd/m²
    pub min: f32,
    /// 80 cd/m²
    pub max: u32,
    /// 80 cd/m²
    pub reference: u32,
}

impl Default for PcLuminances {
    fn default() -> Self {
        Self {
            min: 0.2,
            max: 80,
            reference: 80,
        }
    }
}

impl fmt::Display for PcLuminances {
    /// Formats the value for display.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}-{}({})]", self.min, self.max, self.reference)
    }
}

/// The mastering luminances of an image description.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PcMasteringLuminances {
    pub min: f32,
    pub max: u32,
}

/// Matrix data from ICC.
#[derive(Clone)]
pub struct IccData {
    pub present: bool,
    pub lut_size: usize,
    pub lut_data_packed: Vec<f32>,
    pub lut_texture: Sp<dyn ITexture>,
    pub vcgt: Option<VcgtTable16>,
}

impl Default for IccData {
    fn default() -> Self {
        Self {
            present: false,
            lut_size: 33,
            lut_data_packed: Vec::new(),
            lut_texture: Sp::null(),
            vcgt: None,
        }
    }
}

/// The data of an image description: primaries, transfer function and luminances.
#[derive(Clone)]
pub struct ImageDescriptionData {
    pub raw_icc: Vec<u8>,

    pub transfer_function: TransferFunction,
    pub transfer_function_power: f32,
    pub is_windows: bool,

    pub primaries_name_set: bool,
    pub primaries_named: Primaries,
    // primaries are stored as FP values with the same scale as standard defines (0.0 - 1.0)
    // wayland protocol expects int32_t values multiplied by 1000000
    // drm expects uint16_t values multiplied by 50000
    pub primaries: PcPrimaries,
    pub mastering_primaries: PcPrimaries,

    pub luminances: PcLuminances,
    pub mastering_luminances: PcMasteringLuminances,

    pub icc: IccData,

    pub max_cll: u32,
    pub max_fall: u32,
}

impl Default for ImageDescriptionData {
    fn default() -> Self {
        Self {
            raw_icc: Vec::new(),
            transfer_function: TransferFunction::Gamma22,
            transfer_function_power: 1.0,
            is_windows: false,
            primaries_name_set: false,
            primaries_named: Primaries::Srgb,
            primaries: PcPrimaries::default(),
            mastering_primaries: PcPrimaries::default(),
            luminances: PcLuminances::default(),
            mastering_luminances: PcMasteringLuminances::default(),
            icc: IccData::default(),
            max_cll: 0,
            max_fall: 0,
        }
    }
}

impl PartialEq for ImageDescriptionData {
    fn eq(&self, d2: &Self) -> bool {
        if self.icc.present || d2.icc.present {
            return false;
        }

        self.is_windows == d2.is_windows
            && self.transfer_function == d2.transfer_function
            && self.transfer_function_power == d2.transfer_function_power
            && (self.primaries_name_set == d2.primaries_name_set
                && (if self.primaries_name_set {
                    self.primaries_named == d2.primaries_named
                } else {
                    self.primaries == d2.primaries
                }))
            && self.mastering_primaries == d2.mastering_primaries
            && self.luminances == d2.luminances
            && self.mastering_luminances == d2.mastering_luminances
            && self.max_cll == d2.max_cll
            && self.max_fall == d2.max_fall
    }
}

impl fmt::Display for ImageDescriptionData {
    /// Formats the value for display.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}{}, primaries={}, luminances={}]",
            tf_to_string(self.transfer_function),
            if self.transfer_function_power != 1.0 {
                format!("^{}", self.transfer_function_power)
            } else {
                String::new()
            },
            format_primaries(self.get_primaries()),
            self.luminances
        )
    }
}

impl ImageDescriptionData {
    /// Creates a value from icc.
    pub fn from_icc(file: &Path) -> Result<ImageDescriptionData, String> {
        let pvcgtenabled = ConfigValue::<bool>::new("render:icc_vcgt_enabled");

        if !file.exists() {
            return Err("Invalid file".to_string());
        }

        let vcgt_enabled = pvcgtenabled.get();
        let loaded = hyperwm_icc::IccImageDescription::from_icc(file, vcgt_enabled)?;

        log!(Debug, "============= Begin ICC load =============");
        log!(Debug, "ICC size: {} bytes", loaded.raw_icc.len());

        let p = loaded.primaries;
        let image = ImageDescriptionData {
            raw_icc: loaded.raw_icc,
            primaries: prim(
                p.red.x, p.red.y, p.green.x, p.green.y, p.blue.x, p.blue.y, p.white.x, p.white.y,
            ),
            icc: IccData {
                present: loaded.icc.present,
                lut_size: loaded.icc.lut_size,
                lut_data_packed: loaded.icc.lut_data_packed,
                lut_texture: Sp::null(),
                vcgt: loaded.icc.vcgt.map(|v| VcgtTable16 {
                    channels: v.channels,
                    entries: v.entries,
                    entry_size: v.entry_size,
                    ch: v.ch,
                }),
            },
            ..Default::default()
        };

        if vcgt_enabled {
            if image.icc.vcgt.is_none() {
                log!(Debug, "ICC profile has no VCGT data");
            }
        } else {
            log!(Debug, "Skipping VCGT load, disabled by config");
        }

        log!(Debug, "============= End ICC load =============");

        Ok(image)
    }

    /// Returns the primaries.
    pub fn get_primaries(&self) -> &PcPrimaries {
        if self.primaries_name_set || self.primaries == PcPrimaries::default() {
            return get_primaries(self.primaries_named);
        }
        &self.primaries
    }

    /// The minimum luminance of the transfer function; `sdr_min_luminance`
    /// overrides the SDR default when it is not negative.
    pub fn get_tf_min_luminance(&self, sdr_min_luminance: f32) -> f32 {
        match self.transfer_function {
            TransferFunction::ExtLinear => {
                if self.is_windows {
                    0.0
                } else {
                    self.luminances.min
                }
            }
            TransferFunction::St2084Pq | TransferFunction::Hlg => HDR_MIN_LUMINANCE,
            TransferFunction::Bt1886 => 0.01,
            _ => {
                if sdr_min_luminance >= 0.0 {
                    sdr_min_luminance
                } else {
                    SDR_MIN_LUMINANCE
                }
            }
        }
    }

    /// The maximum luminance of the transfer function; `sdr_max_luminance`
    /// overrides the SDR default when it is not negative.
    pub fn get_tf_max_luminance(&self, sdr_max_luminance: i32) -> f32 {
        match self.transfer_function {
            // Windows scRGB uses a fixed 80-nit scale, independently of the luminance metadata.
            TransferFunction::ExtLinear => {
                if self.is_windows {
                    SDR_MAX_LUMINANCE
                } else {
                    self.luminances.max as f32
                }
            }
            TransferFunction::St2084Pq => HDR_MAX_LUMINANCE,
            TransferFunction::Hlg => HLG_MAX_LUMINANCE,
            TransferFunction::Bt1886 => 100.0,
            _ => {
                if sdr_max_luminance >= 0 {
                    sdr_max_luminance as f32
                } else {
                    SDR_MAX_LUMINANCE
                }
            }
        }
    }

    /// The reference luminance of the transfer function; `sdr_max_luminance`
    /// overrides the SDR default when it is not negative.
    pub fn get_tf_ref_luminance(&self, sdr_ref_luminance: i32) -> f32 {
        match self.transfer_function {
            TransferFunction::ExtLinear => {
                if self.is_windows {
                    HDR_REF_LUMINANCE
                } else {
                    self.luminances.reference as f32
                }
            }
            TransferFunction::St2084Pq | TransferFunction::Hlg => HDR_REF_LUMINANCE,
            TransferFunction::Bt1886 => 100.0,
            _ => {
                if sdr_ref_luminance >= 0 {
                    sdr_ref_luminance as f32
                } else {
                    SDR_REF_LUMINANCE
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Image description
// ---------------------------------------------------------------------------

/// An image description: how colour values in an image or on an output are to be interpreted.
pub struct ImageDescription {
    id: u64,
    primaries_id: u32,
    image_description: ImageDescriptionData,
}

impl Object for ImageDescription {}
hyperwm_utils::impl_castable!(ImageDescription);

/// A weak reference to an image description.
pub type PImageDescription = Wp<ImageDescription>;

impl ImageDescription {
    fn new(image_description: &ImageDescriptionData, image_description_id: u64) -> Self {
        let primaries_id =
            PrimariesInfo::from_primaries_internal(image_description.get_primaries())
                .pin()
                .id();
        Self {
            id: image_description_id,
            primaries_id,
            image_description: image_description.clone(),
        }
    }

    /// Creates a value from data.
    pub fn from_data(image_description: &ImageDescriptionData) -> PImageDescription {
        ensure_defaults();
        Self::from_data_internal(image_description)
    }

    fn from_data_internal(image_description: &ImageDescriptionData) -> PImageDescription {
        let hash = description_hash(image_description);
        if let Some(hash) = hash {
            let known = REGISTRY.with(|r| {
                let r = r.borrow();
                r.descriptions_index.get(&hash).and_then(|positions| {
                    positions
                        .iter()
                        .map(|&i| &r.known_descriptions[i])
                        .find(|k| k.value() == image_description)
                        .map(|k| k.downgrade())
                })
            });
            if let Some(known) = known {
                return known;
            }
        }

        let id = REGISTRY.with(|r| r.borrow().known_descriptions.len() as u64 + 1);
        let up = make_unique(ImageDescription::new(image_description, id));
        let weak = up.downgrade();
        REGISTRY.with(|r| {
            let mut r = r.borrow_mut();
            let position = r.known_descriptions.len();
            r.known_descriptions.push(up);
            if let Some(hash) = hash {
                r.descriptions_index.entry(hash).or_default().push(position);
            }
        });
        weak
    }

    /// Creates a value from id.
    pub fn from_id(image_description_id: u64) -> PImageDescription {
        ensure_defaults();
        REGISTRY.with(|r| {
            let r = r.borrow();
            crate::assert_or_abort!(image_description_id as usize <= r.known_descriptions.len());
            r.known_descriptions[image_description_id as usize - 1].downgrade()
        })
    }

    /// `with`.
    pub fn with(&self, luminances: &PcLuminances) -> PImageDescription {
        let mut desc = self.image_description.clone();
        desc.luminances = *luminances;
        ImageDescription::from_data(&desc)
    }

    /// `value`.
    pub fn value(&self) -> &ImageDescriptionData {
        &self.image_description
    }

    /// `id`.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Returns the primaries.
    pub fn get_primaries(&self) -> Wp<PrimariesInfo> {
        PrimariesInfo::from_id(self.primaries_id)
    }

    /// Returns whether it needs cm.
    pub fn needs_cm(&self, target: &PImageDescription) -> bool {
        let target = target.pin();
        if self.id == target.id {
            return false;
        }

        let me = &self.image_description;
        let other = &target.image_description;
        me.icc.present || other.icc.present // TODO compare ICC
            || me.transfer_function != other.transfer_function
            // The transfer function power is not compared (unsupported).
            || me.get_primaries() != other.get_primaries()
            // The mastering primaries are not compared (unused).
            || me.luminances != other.luminances
            || me.get_tf_min_luminance(-1.0) != other.get_tf_min_luminance(-1.0)
            || me.get_tf_max_luminance(-1) != other.get_tf_max_luminance(-1)
        // The mastering luminances are not compared (unused).
    }
}

// ---------------------------------------------------------------------------
// Matrices
// ---------------------------------------------------------------------------

fn diag3(s: &[f32; 3]) -> Mat3x3 {
    Mat3x3::from_array([s[0], 0.0, 0.0, 0.0, s[1], 0.0, 0.0, 0.0, s[2]])
}

fn invert_mat3(m: &Mat3x3) -> Option<Mat3x3> {
    let arr = m.get_matrix();
    let (a, b, c) = (arr[0] as f64, arr[1] as f64, arr[2] as f64);
    let (d, e, f) = (arr[3] as f64, arr[4] as f64, arr[5] as f64);
    let (g, h, i) = (arr[6] as f64, arr[7] as f64, arr[8] as f64);

    let ca = e * i - f * h;
    let cb = -(d * i - f * g);
    let cc = d * h - e * g;
    let cd = -(b * i - c * h);
    let ce = a * i - c * g;
    let cf = -(a * h - b * g);
    let cg = b * f - c * e;
    let ch = -(a * f - c * d);
    let ci = a * e - b * d;

    let det = a * ca + b * cb + c * cc;
    if det.abs() < 1e-18 {
        return None;
    }

    let inv_det = 1.0 / det;
    let inv = Mat3x3::from_array([
        (ca * inv_det) as f32,
        (cd * inv_det) as f32,
        (cg * inv_det) as f32, //
        (cb * inv_det) as f32,
        (ce * inv_det) as f32,
        (ch * inv_det) as f32, //
        (cc * inv_det) as f32,
        (cf * inv_det) as f32,
        (ci * inv_det) as f32, //
    ]);
    Some(inv)
}

fn mat_by_vec(m: &Mat3x3, v: &[f32; 3]) -> [f32; 3] {
    let arr = m.get_matrix();
    [
        arr[0] * v[0] + arr[1] * v[1] + arr[2] * v[2],
        arr[3] * v[0] + arr[4] * v[1] + arr[5] * v[2],
        arr[6] * v[0] + arr[7] * v[1] + arr[8] * v[2],
    ]
}

/// The RGB to XYZ matrix of the primaries in single precision (row-major),
/// or `None` when they describe no colour space (`PcPrimaries::try_to_xyz`).
pub fn rgb_to_xyz_from_primaries(pr: PcPrimaries) -> Option<Mat3x3> {
    let m = pr.try_to_xyz()?;
    let m = m.mat();
    Some(Mat3x3::from_array([
        m[0][0] as f32,
        m[0][1] as f32,
        m[0][2] as f32,
        m[1][0] as f32,
        m[1][1] as f32,
        m[1][2] as f32,
        m[2][0] as f32,
        m[2][1] as f32,
        m[2][2] as f32,
    ]))
}

pub fn adapt_bradford(src_w: Xy, dst_w: Xy) -> Mat3x3 {
    let bradford = Mat3x3::from_array([
        0.8951, 0.2664, -0.1614, -0.7502, 1.7135, 0.0367, 0.0389, -0.0685, 1.0296,
    ]);
    let bradford_inv =
        invert_mat3(&bradford).expect("adapt_bradford: the Bradford matrix is invertible");

    let src_xyz = xy2xyz(&src_w);
    let dst_xyz = xy2xyz(&dst_w);

    let src_lms = mat_by_vec(
        &bradford,
        &[src_xyz.x as f32, src_xyz.y as f32, src_xyz.z as f32],
    );
    let dst_lms = mat_by_vec(
        &bradford,
        &[dst_xyz.x as f32, dst_xyz.y as f32, dst_xyz.z as f32],
    );

    let scale = [
        dst_lms[0] / src_lms[0],
        dst_lms[1] / src_lms[1],
        dst_lms[2] / src_lms[2],
    ];

    let mut result = bradford_inv;
    result.multiply(&diag3(&scale)).multiply(&bradford);

    result
}

// ---------------------------------------------------------------------------
// Colour conversion
// ---------------------------------------------------------------------------

/// The named channels of `RGBAColor`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// A colour with four double-precision channels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RgbaColor {
    pub c: Rgba,
}

impl RgbaColor {
    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self {
            c: Rgba { r, g, b, a },
        }
    }
}

impl Index<usize> for RgbaColor {
    type Output = f64;

    /// `v[i]`.
    fn index(&self, i: usize) -> &f64 {
        match i {
            0 => &self.c.r,
            1 => &self.c.g,
            2 => &self.c.b,
            3 => &self.c.a,
            _ => panic!("RGBAColor: index {i} out of range"),
        }
    }
}

impl IndexMut<usize> for RgbaColor {
    fn index_mut(&mut self, i: usize) -> &mut f64 {
        match i {
            0 => &mut self.c.r,
            1 => &mut self.c.g,
            2 => &mut self.c.b,
            3 => &mut self.c.a,
            _ => panic!("RGBAColor: index {i} out of range"),
        }
    }
}

impl MulAssign<f64> for RgbaColor {
    fn mul_assign(&mut self, value: f64) {
        self.c.r *= value;
        self.c.g *= value;
        self.c.b *= value;
    }
}

impl DivAssign<f64> for RgbaColor {
    fn div_assign(&mut self, value: f64) {
        self.c.r /= value;
        self.c.g /= value;
        self.c.b /= value;
    }
}

// sRGB constants
const SRGB_POW: f64 = 2.4;
const SRGB_CUT: f64 = 0.0031308;
const SRGB_SCALE: f64 = 12.92;
const SRGB_ALPHA: f64 = 1.055;

const BT1886_POW: f64 = 1.0 / 0.45;
const BT1886_CUT: f64 = 0.018053968510807;
const BT1886_SCALE: f64 = 4.5;
const BT1886_ALPHA: f64 = 1.0 + 5.5 * BT1886_CUT;

// See http://car.france3.mars.free.fr/HD/INA-%2026%20jan%2006/SMPTE%20normes%20et%20confs/s240m.pdf
const ST240_POW: f64 = 1.0 / 0.45;
const ST240_CUT: f64 = 0.0228;
const ST240_SCALE: f64 = 4.0;
const ST240_ALPHA: f64 = 1.1115;

const ST428_POW: f64 = 2.6;
const ST428_SCALE: f64 = 52.37 / 48.0;

// PQ constants
const PQ_M1: f64 = 0.1593017578125;
const PQ_M2: f64 = 78.84375;
const PQ_INV_M1: f64 = 1.0 / PQ_M1;
const PQ_INV_M2: f64 = 1.0 / PQ_M2;
const PQ_C1: f64 = 0.8359375;
const PQ_C2: f64 = 18.8515625;
const PQ_C3: f64 = 18.6875;

// HLG constants
const HLG_D_CUT: f64 = 1.0 / 12.0;
const HLG_E_CUT: f64 = 0.5;
const HLG_A: f64 = 0.17883277;
const HLG_B: f64 = 0.28466892;
const HLG_C: f64 = 0.55991073;

fn sign(value: f64) -> f64 {
    if value < 0.0 { -1.0 } else { 1.0 }
}

// Maximum where the first argument wins ties and NaN.
fn cmax(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

// The primary source for these transfer functions is https://www.itu.int/dms_pubrec/itu-r/rec/bt/R-REC-BT.1361-0-199802-W!!PDF-E.pdf
fn tf_inv_pq(mut color: RgbaColor) -> RgbaColor {
    for i in 0..=2 {
        let e = clamp(color[i], 0.0, 1.0).powf(PQ_INV_M2);
        color[i] = (cmax(e - PQ_C1, 0.0) / (PQ_C2 - PQ_C3 * e)).powf(PQ_INV_M1);
    }
    color
}

fn tf_inv_hlg(mut color: RgbaColor) -> RgbaColor {
    for i in 0..=2 {
        let is_low = color[i] <= HLG_E_CUT;
        color[i] = if is_low {
            color[i] * color[i] / 3.0
        } else {
            (((color[i] - HLG_C) / HLG_A).exp() + HLG_B) / 12.0
        };
    }
    color
}

// Many transfer functions (including sRGB) follow the same pattern: a linear
// segment for small values and a power function for larger values. The
// following function implements this pattern from which sRGB, BT.1886, and
// others can be derived by plugging in the right constants.
// The parameters are `f32`: the constants are narrowed first.
fn tf_inv_lin_pow(
    mut color: RgbaColor,
    gamma: f32,
    thres: f32,
    scale: f32,
    alpha: f32,
) -> RgbaColor {
    for i in 0..=2 {
        let is_low = color[i] <= (thres * scale) as f64;
        color[i] = if is_low {
            color[i] / scale as f64
        } else {
            ((color[i] + alpha as f64 - 1.0) / alpha as f64).powf(gamma as f64)
        };
    }
    color
}

fn tf_inv_srgb(color: RgbaColor) -> RgbaColor {
    tf_inv_lin_pow(
        color,
        SRGB_POW as f32,
        SRGB_CUT as f32,
        SRGB_SCALE as f32,
        SRGB_ALPHA as f32,
    )
}

fn mirrored(color: RgbaColor, f: fn(RgbaColor) -> RgbaColor) -> RgbaColor {
    let abs_color = f(RgbaColor::new(
        color.c.r.abs(),
        color.c.g.abs(),
        color.c.b.abs(),
        color.c.a,
    ));
    RgbaColor::new(
        abs_color.c.r * sign(color.c.r),
        abs_color.c.g * sign(color.c.g),
        abs_color.c.b * sign(color.c.b),
        abs_color.c.a,
    )
}

fn tf_inv_ext_srgb(color: RgbaColor) -> RgbaColor {
    // EXT sRGB is the sRGB transfer function mirrored around 0.
    mirrored(color, tf_inv_srgb)
}

fn tf_inv_bt1886(color: RgbaColor) -> RgbaColor {
    tf_inv_lin_pow(
        color,
        BT1886_POW as f32,
        BT1886_CUT as f32,
        BT1886_SCALE as f32,
        BT1886_ALPHA as f32,
    )
}

fn tf_inv_xvycc(color: RgbaColor) -> RgbaColor {
    // The inverse transfer function for XVYCC is the BT1886 transfer function mirrored around 0,
    // same as what EXT sRGB is to sRGB.
    mirrored(color, tf_inv_bt1886)
}

fn tf_inv_st240(color: RgbaColor) -> RgbaColor {
    tf_inv_lin_pow(
        color,
        ST240_POW as f32,
        ST240_CUT as f32,
        ST240_SCALE as f32,
        ST240_ALPHA as f32,
    )
}

// Forward transfer functions corresponding to the inverse functions above.
fn tf_pq(mut color: RgbaColor) -> RgbaColor {
    for i in 0..=2 {
        let e = clamp(color[i], 0.0, 1.0).powf(PQ_M1);
        color[i] = ((PQ_C1 + PQ_C2 * e) / (1.0 + PQ_C3 * e)).powf(PQ_M2);
    }
    color
}

fn tf_hlg(mut color: RgbaColor) -> RgbaColor {
    for i in 0..=2 {
        let is_low = color[i] <= HLG_D_CUT;
        color[i] = if is_low {
            (cmax(color[i], 0.0) * 3.0).sqrt()
        } else {
            HLG_A * cmax(12.0 * color[i] - HLG_B, 0.0001).ln() + HLG_C
        };
    }
    color
}

fn tf_lin_pow(mut color: RgbaColor, gamma: f32, thres: f32, scale: f32, alpha: f32) -> RgbaColor {
    for i in 0..=2 {
        let is_low = color[i] <= thres as f64;
        color[i] = if is_low {
            color[i] * scale as f64
        } else {
            color[i].powf(1.0 / gamma as f64) * alpha as f64 - (alpha as f64 - 1.0)
        };
    }
    color
}

fn tf_srgb(color: RgbaColor) -> RgbaColor {
    tf_lin_pow(
        color,
        SRGB_POW as f32,
        SRGB_CUT as f32,
        SRGB_SCALE as f32,
        SRGB_ALPHA as f32,
    )
}

fn tf_ext_srgb(color: RgbaColor) -> RgbaColor {
    // EXT sRGB is the sRGB transfer function mirrored around 0.
    mirrored(color, tf_srgb)
}

fn tf_bt1886(color: RgbaColor) -> RgbaColor {
    tf_lin_pow(
        color,
        BT1886_POW as f32,
        BT1886_CUT as f32,
        BT1886_SCALE as f32,
        BT1886_ALPHA as f32,
    )
}

fn tf_xvycc(color: RgbaColor) -> RgbaColor {
    // The transfer function for XVYCC is the BT1886 transfer function mirrored around 0,
    // same as what EXT sRGB is to sRGB.
    mirrored(color, tf_bt1886)
}

fn tf_st240(color: RgbaColor) -> RgbaColor {
    tf_lin_pow(
        color,
        ST240_POW as f32,
        ST240_CUT as f32,
        ST240_SCALE as f32,
        ST240_ALPHA as f32,
    )
}

fn tf_st428(mut color: RgbaColor) -> RgbaColor {
    for i in 0..=2 {
        color[i] = cmax(color[i], 0.0).powf(ST428_POW) * ST428_SCALE;
    }
    color
}

fn tf_inv_st428(mut color: RgbaColor) -> RgbaColor {
    for i in 0..=2 {
        color[i] = (cmax(color[i], 0.0) / ST428_SCALE).powf(1.0 / ST428_POW);
    }
    color
}

fn tf_gamma(mut color: RgbaColor, gamma: f32) -> RgbaColor {
    for i in 0..=2 {
        color[i] = cmax(color[i], 0.0).powf(gamma as f64);
    }
    color
}

fn tf_log(mut color: RgbaColor, mult: f32) -> RgbaColor {
    for i in 0..=2 {
        color[i] = if color[i] <= 0.0 {
            0.0
        } else {
            ((color[i] - 1.0) * mult as f64 * std::f64::consts::LN_10).exp()
        };
    }
    color
}

fn tf_inv_log(mut color: RgbaColor, mult: f32, min: f32) -> RgbaColor {
    for i in 0..=2 {
        color[i] = if color[i] <= min as f64 {
            0.0
        } else {
            1.0 + color[i].ln() / std::f64::consts::LN_10 / mult as f64
        };
    }
    color
}

fn to_linear_rgb(color: RgbaColor, tf: TransferFunction) -> RgbaColor {
    match tf {
        TransferFunction::Linear => color,
        TransferFunction::ExtLinear => color,
        TransferFunction::St2084Pq => tf_inv_pq(color),
        TransferFunction::Gamma22 => tf_gamma(color, 2.2),
        TransferFunction::Gamma28 => tf_gamma(color, 2.8),
        TransferFunction::Hlg => tf_inv_hlg(color),
        TransferFunction::ExtSrgb => tf_inv_ext_srgb(color),
        TransferFunction::Bt1886 => tf_inv_bt1886(color),
        TransferFunction::St240 => tf_inv_st240(color),
        TransferFunction::Log100 => tf_log(color, 2.0),
        TransferFunction::Log316 => tf_log(color, 2.5),
        TransferFunction::Xvycc => tf_inv_xvycc(color),
        TransferFunction::St428 => tf_st428(color),
        TransferFunction::Srgb => tf_inv_srgb(color),
    }
}

fn from_linear_rgb(color: RgbaColor, tf: TransferFunction) -> RgbaColor {
    match tf {
        TransferFunction::ExtLinear => color,
        TransferFunction::St2084Pq => tf_pq(color),
        TransferFunction::Gamma22 => tf_gamma(color, (1.0 / 2.2) as f32),
        TransferFunction::Gamma28 => tf_gamma(color, (1.0 / 2.8) as f32),
        TransferFunction::Hlg => tf_hlg(color),
        TransferFunction::ExtSrgb => tf_ext_srgb(color),
        TransferFunction::Bt1886 => tf_bt1886(color),
        TransferFunction::St240 => tf_st240(color),
        TransferFunction::Log100 => tf_inv_log(color, 2.0, 0.01),
        TransferFunction::Log316 => tf_inv_log(color, 2.5, (10.0_f64.sqrt() / 1000.0) as f32),
        TransferFunction::Xvycc => tf_xvycc(color),
        TransferFunction::St428 => tf_inv_st428(color),
        TransferFunction::Srgb | TransferFunction::Linear => tf_srgb(color),
    }
}

fn to_nit(mut color: RgbaColor, range: TfRange) -> RgbaColor {
    for i in 0..=2 {
        color[i] = color[i] * (range.max - range.min) as f64 + range.min as f64;
    }
    color
}

fn from_linear_nit(mut color: RgbaColor, tf: TransferFunction, range: TfRange) -> RgbaColor {
    if tf == TransferFunction::Linear {
        return color;
    }

    for i in 0..=2 {
        color[i] = (color[i] - range.min as f64 * color.c.a) / (range.max - range.min) as f64;
    }
    color /= cmax(color.c.a, 0.001);
    color = from_linear_rgb(color, tf);
    color *= color.c.a;
    color
}

fn saturate(mut color: RgbaColor, primaries: [[f64; 3]; 3], saturation: f32) -> RgbaColor {
    if saturation == 1.0 {
        return color;
    }

    let color_arr = [color[0], color[1], color[2]];
    let brightness = [primaries[1][0], primaries[1][1], primaries[1][2]];
    let y = color_arr
        .iter()
        .zip(brightness.iter())
        .fold(0.0, |acc, (c, b)| acc + c * b);
    for i in 0..=2 {
        color[i] = (color[i] * saturation as f64) + (y * (1.0 - saturation as f64));
    }
    color
}

fn tonemap(
    color: RgbaColor,
    _dst_xyz: [[f64; 3]; 3],
    _max_luminance: f32,
    _dst_max_luminance: f32,
    _dst_ref_luminance: f32,
    _src_ref_luminance: f32,
) -> RgbaColor {
    // TODO source color is expected to be in sRGB colorspace and tonemapping shouldn't be needed
    color
}

/// Converts the color.
pub fn convert_color(
    color: RgbaColor,
    src_desc: &PImageDescription,
    dst_desc: &PImageDescription,
    settings: &CmSettings,
) -> RgbaColor {
    let src = src_desc.pin();
    let dst = dst_desc.pin();
    let mut color = color;
    color /= cmax(color.c.a, 0.001);
    color = to_linear_rgb(color, src.value().transfer_function);
    if dst.value().icc.present {
        // color.rgb = applyIcc3DLut(color.rgb, iccLut3D, iccLutSize);
        color *= color.c.a;
    } else {
        let convert_matrix = src
            .get_primaries()
            .pin()
            .convert_matrix(&dst.get_primaries());
        let converted = convert_matrix.mul_xyz(&Xyz {
            x: color.c.r,
            y: color.c.g,
            z: color.c.b,
        });
        color.c.r = converted.x;
        color.c.g = converted.y;
        color.c.b = converted.z;
        if src.value().transfer_function != TransferFunction::Linear {
            color = to_nit(color, settings.src_tf_range);
        }
        color *= color.c.a;
        if settings.needs_tonemap {
            color = tonemap(
                color,
                settings.dst_primaries2_xyz,
                settings.max_luminance,
                settings.dst_max_luminance,
                settings.dst_ref_luminance,
                settings.src_ref_luminance,
            );
        }

        color = from_linear_nit(color, dst.value().transfer_function, settings.dst_tf_range);
        if settings.needs_sdr_mod {
            color = saturate(color, settings.dst_primaries2_xyz, settings.sdr_saturation);
            color *= settings.sdr_brightness_multiplier as f64;
        }
    }
    color
}

/// Converts the color rgba.
pub fn convert_color_rgba(
    color: &ColorRgba,
    src_desc: &PImageDescription,
    dst_desc: &PImageDescription,
    settings: &CmSettings,
) -> ColorRgba {
    let converted = convert_color(
        RgbaColor::new(color.r, color.g, color.b, color.a),
        src_desc,
        dst_desc,
        settings,
    );
    ColorRgba::new(
        converted.c.r as f32,
        converted.c.g as f32,
        converted.c.b as f32,
        converted.c.a as f32,
    )
}

/// Returns the default image description.
pub fn get_default_image_description() -> PImageDescription {
    let tf = transfer_function::from_config(false);
    match tf {
        Tf::Auto | Tf::Gamma22 | Tf::ForcedGamma22 => default_gamma22_image_description(),
        Tf::Default | Tf::Srgb => default_srgb_image_description(),
    }
}
