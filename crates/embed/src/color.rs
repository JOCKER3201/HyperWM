// HyperWM: colour descriptions, HDR metadata, gamma
// ramps and colour transform matrices of the embedding interface. The named
// primaries and transfer functions are those of the color-management-v1
// protocol (wayland-protocols), which HyperWM implements.

//! Colour descriptions, HDR metadata, gamma ramps and CTMs.

/// CIE 1931 xy chromaticity coordinates of a set of primaries and its white
/// point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chromaticities {
    /// Red primary (x, y).
    pub red: (f64, f64),
    /// Green primary (x, y).
    pub green: (f64, f64),
    /// Blue primary (x, y).
    pub blue: (f64, f64),
    /// White point (x, y).
    pub white: (f64, f64),
}

/// Colour primaries, the named sets of color-management-v1 plus custom
/// chromaticities.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Primaries {
    /// BT.709 / sRGB.
    #[default]
    Srgb,
    /// PAL-M.
    PalM,
    /// PAL / BT.601 625 lines.
    Pal,
    /// NTSC / BT.601 525 lines.
    Ntsc,
    /// Generic film.
    GenericFilm,
    /// BT.2020 / BT.2100.
    Bt2020,
    /// CIE 1931 XYZ.
    CieXyz,
    /// DCI-P3.
    DciP3,
    /// Display P3.
    DisplayP3,
    /// Adobe RGB.
    AdobeRgb,
    /// Explicit chromaticities.
    Custom(Chromaticities),
}

/// Transfer functions, the named ones of color-management-v1 plus a pure
/// power curve.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TransferFunction {
    /// The sRGB piecewise curve.
    #[default]
    Srgb,
    /// BT.1886.
    Bt1886,
    /// Gamma 2.2.
    Gamma22,
    /// Gamma 2.8.
    Gamma28,
    /// SMPTE ST 240.
    St240,
    /// Linear, values may exceed 1.0 (scRGB style).
    ExtLinear,
    /// Logarithmic, 100:1.
    Log100,
    /// Logarithmic, 316:1.
    Log316,
    /// IEC 61966-2-4 (xvYCC).
    Xvycc,
    /// Extended sRGB.
    ExtSrgb,
    /// SMPTE ST 2084 (PQ).
    St2084Pq,
    /// SMPTE ST 428.
    St428,
    /// Hybrid log-gamma.
    Hlg,
    /// A pure power curve with this exponent.
    Power(f64),
}

/// Luminance levels of a colour description, in cd/m².
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Luminances {
    /// Minimum luminance.
    pub min: f64,
    /// Maximum luminance.
    pub max: f64,
    /// Reference white luminance.
    pub reference: f64,
}

/// The mastering display of HDR content (SMPTE ST 2086).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MasteringDisplay {
    /// Primaries and white point of the mastering display.
    pub primaries: Chromaticities,
    /// Minimum mastering luminance.
    pub min_luminance: f64,
    /// Maximum mastering luminance.
    pub max_luminance: f64,
}

/// How pixel values are to be interpreted: an output's colour description,
/// or that of an image (sRGB for ordinary shell content, PQ for an HDR
/// wallpaper).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorDescription {
    /// Primaries.
    pub primaries: Primaries,
    /// Transfer function.
    pub transfer: TransferFunction,
    /// Luminance levels.
    pub luminances: Luminances,
    /// Target (mastering) display, when known.
    pub mastering: Option<MasteringDisplay>,
    /// Maximum content light level, when known.
    pub max_cll: Option<f64>,
    /// Maximum frame-average light level, when known.
    pub max_fall: Option<f64>,
}

impl ColorDescription {
    /// sRGB with the sRGB transfer function and the reference levels of
    /// color-management-v1 for it (0.2 to 80 cd/m², reference 80).
    pub fn srgb() -> ColorDescription {
        ColorDescription {
            primaries: Primaries::Srgb,
            transfer: TransferFunction::Srgb,
            luminances: Luminances {
                min: 0.2,
                max: 80.0,
                reference: 80.0,
            },
            mastering: None,
            max_cll: None,
            max_fall: None,
        }
    }

    /// BT.2020 primaries with the PQ transfer function and the levels of
    /// color-management-v1 for PQ (0.005 to 10000 cd/m², reference 203).
    pub fn bt2020_pq() -> ColorDescription {
        ColorDescription {
            primaries: Primaries::Bt2020,
            transfer: TransferFunction::St2084Pq,
            luminances: Luminances {
                min: 0.005,
                max: 10000.0,
                reference: 203.0,
            },
            mastering: None,
            max_cll: None,
            max_fall: None,
        }
    }
}

impl Default for ColorDescription {
    fn default() -> Self {
        ColorDescription::srgb()
    }
}

/// HDR static metadata an output is driven with (CTA-861.3 infoframe
/// content).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HdrMetadata {
    /// The transfer function signalled to the display.
    pub transfer: TransferFunction,
    /// Mastering display.
    pub mastering: MasteringDisplay,
    /// Maximum content light level.
    pub max_cll: f64,
    /// Maximum frame-average light level.
    pub max_fall: f64,
}

/// A gamma ramp: one 16-bit value per entry and channel, as many entries as
/// the output's `gamma_size` (night light, screen effects).
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GammaRamp {
    /// Red channel.
    pub red: Vec<u16>,
    /// Green channel.
    pub green: Vec<u16>,
    /// Blue channel.
    pub blue: Vec<u16>,
}

impl GammaRamp {
    /// A ramp from its three channels (which must have the same length).
    pub fn new(red: Vec<u16>, green: Vec<u16>, blue: Vec<u16>) -> GammaRamp {
        GammaRamp { red, green, blue }
    }
}

/// A colour transform matrix, 3x3 in row-major order, applied to linear
/// values (as in HyperWM's CTM control protocol).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ctm(pub [f64; 9]);

impl Ctm {
    /// The identity matrix.
    pub const IDENTITY: Ctm = Ctm([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
}

impl Default for Ctm {
    fn default() -> Self {
        Ctm::IDENTITY
    }
}
