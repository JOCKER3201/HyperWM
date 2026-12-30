// ICC profile container (header, tag table, raw tag access and the tag types
// needed for RGB matrix/TRC display profiles), written from ICC.1 versions 2 and
// 4. Replaces the lcms2 `cmsOpenProfileFromFile`, `cmsIsTag`, `cmsReadRawTag` and
// `cmsGetColorSpace` calls.

//! ICC profile container: header, tag table and tag decoding.

use crate::color::{Mat3, Xyz};
use crate::tone_curve::{CurveError, ToneCurve};
use std::fmt;

/// Builds a four-character signature.
pub const fn make_sig(a: u8, b: u8, c: u8, d: u8) -> u32 {
    (a as u32) << 24 | (b as u32) << 16 | (c as u32) << 8 | d as u32
}

/// Profile, color space and tag signatures used by this crate.
pub mod sig {
    use super::make_sig;

    pub const ACSP: u32 = make_sig(b'a', b'c', b's', b'p');
    pub const RGB_DATA: u32 = make_sig(b'R', b'G', b'B', b' ');
    pub const GRAY_DATA: u32 = make_sig(b'G', b'R', b'A', b'Y');
    pub const CMYK_DATA: u32 = make_sig(b'C', b'M', b'Y', b'K');
    pub const XYZ_DATA: u32 = make_sig(b'X', b'Y', b'Z', b' ');
    pub const LAB_DATA: u32 = make_sig(b'L', b'a', b'b', b' ');
    pub const DISPLAY_CLASS: u32 = make_sig(b'm', b'n', b't', b'r');
    pub const R_XYZ: u32 = make_sig(b'r', b'X', b'Y', b'Z');
    pub const G_XYZ: u32 = make_sig(b'g', b'X', b'Y', b'Z');
    pub const B_XYZ: u32 = make_sig(b'b', b'X', b'Y', b'Z');
    pub const R_TRC: u32 = make_sig(b'r', b'T', b'R', b'C');
    pub const G_TRC: u32 = make_sig(b'g', b'T', b'R', b'C');
    pub const B_TRC: u32 = make_sig(b'b', b'T', b'R', b'C');
    pub const WTPT: u32 = make_sig(b'w', b't', b'p', b't');
    pub const CHAD: u32 = make_sig(b'c', b'h', b'a', b'd');
    pub const LUMI: u32 = make_sig(b'l', b'u', b'm', b'i');
    pub const VCGT: u32 = make_sig(b'v', b'c', b'g', b't');
    pub const A2B0: u32 = make_sig(b'A', b'2', b'B', b'0');
    pub const A2B1: u32 = make_sig(b'A', b'2', b'B', b'1');
    pub const B2A0: u32 = make_sig(b'B', b'2', b'A', b'0');
    pub const B2A1: u32 = make_sig(b'B', b'2', b'A', b'1');
    pub const D2B0: u32 = make_sig(b'D', b'2', b'B', b'0');
    pub const D2B1: u32 = make_sig(b'D', b'2', b'B', b'1');
    pub const B2D0: u32 = make_sig(b'B', b'2', b'D', b'0');
    pub const B2D1: u32 = make_sig(b'B', b'2', b'D', b'1');
}

/// Size of the fixed profile header.
pub const HEADER_SIZE: usize = 128;

/// Largest tag count accepted (the same sanity limit lcms2 uses).
pub const MAX_TABLE_TAG: u32 = 100;

/// An error while opening a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    /// The data is shorter than the header or the tag table it declares.
    Truncated,
    /// The `acsp` signature is missing.
    BadSignature,
    /// The tag table declares more than [`MAX_TABLE_TAG`] tags.
    TooManyTags(u32),
    /// The profile major version is newer than 4.
    UnsupportedVersion(u8),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileError::Truncated => write!(f, "profile data is truncated"),
            ProfileError::BadSignature => write!(f, "not an ICC profile, invalid signature"),
            ProfileError::TooManyTags(n) => write!(f, "too many tags ({})", n),
            ProfileError::UnsupportedVersion(v) => {
                write!(f, "unsupported ICC profile version {}", v)
            }
        }
    }
}

impl std::error::Error for ProfileError {}

/// The decoded 128-byte profile header.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    /// Declared profile size.
    pub size: u32,
    /// Preferred CMM signature.
    pub cmm: u32,
    /// Encoded version (`major << 24 | minor << 20 | bugfix << 16`).
    pub version: u32,
    /// Profile/device class signature.
    pub device_class: u32,
    /// Data color space signature.
    pub color_space: u32,
    /// Profile connection space signature.
    pub pcs: u32,
    /// Primary platform signature.
    pub platform: u32,
    /// Profile flags.
    pub flags: u32,
    /// Device manufacturer signature.
    pub manufacturer: u32,
    /// Device model signature.
    pub model: u32,
    /// Device attributes.
    pub attributes: u64,
    /// Rendering intent.
    pub rendering_intent: u32,
    /// PCS illuminant.
    pub illuminant: Xyz,
    /// Profile creator signature.
    pub creator: u32,
    /// Profile ID (MD5), all zero when not computed.
    pub profile_id: [u8; 16],
}

/// One entry of the tag table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagEntry {
    pub sig: u32,
    pub offset: usize,
    pub size: usize,
}

/// An opened ICC profile.
#[derive(Clone, Debug)]
pub struct Profile {
    header: Header,
    tags: Vec<TagEntry>,
    data: Vec<u8>,
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn s15fixed16(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(i32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?)) / 65536.0)
}

impl Profile {
    /// Opens a profile from its bytes. The data is copied.
    pub fn open(data: &[u8]) -> Result<Self, ProfileError> {
        let truncated = || ProfileError::Truncated;
        if data.len() < HEADER_SIZE + 4 {
            return Err(truncated());
        }
        if be_u32(data, 36).ok_or_else(truncated)? != sig::ACSP {
            return Err(ProfileError::BadSignature);
        }
        let version = be_u32(data, 8).ok_or_else(truncated)?;
        let major = (version >> 24) as u8;
        if major > 4 {
            return Err(ProfileError::UnsupportedVersion(major));
        }

        let attributes = u64::from(be_u32(data, 56).ok_or_else(truncated)?) << 32
            | u64::from(be_u32(data, 60).ok_or_else(truncated)?);
        let mut profile_id = [0u8; 16];
        profile_id.copy_from_slice(&data[84..100]);
        let header = Header {
            size: be_u32(data, 0).ok_or_else(truncated)?,
            cmm: be_u32(data, 4).ok_or_else(truncated)?,
            version,
            device_class: be_u32(data, 12).ok_or_else(truncated)?,
            color_space: be_u32(data, 16).ok_or_else(truncated)?,
            pcs: be_u32(data, 20).ok_or_else(truncated)?,
            platform: be_u32(data, 40).ok_or_else(truncated)?,
            flags: be_u32(data, 44).ok_or_else(truncated)?,
            manufacturer: be_u32(data, 48).ok_or_else(truncated)?,
            model: be_u32(data, 52).ok_or_else(truncated)?,
            attributes,
            rendering_intent: be_u32(data, 64).ok_or_else(truncated)?,
            illuminant: Xyz {
                x: s15fixed16(data, 68).ok_or_else(truncated)?,
                y: s15fixed16(data, 72).ok_or_else(truncated)?,
                z: s15fixed16(data, 76).ok_or_else(truncated)?,
            },
            creator: be_u32(data, 80).ok_or_else(truncated)?,
            profile_id,
        };

        // The declared size is capped to what is actually present.
        let limit = (header.size as usize).min(data.len());
        if limit < HEADER_SIZE + 4 {
            return Err(truncated());
        }

        let tag_count = be_u32(data, HEADER_SIZE).ok_or_else(truncated)?;
        if tag_count > MAX_TABLE_TAG {
            return Err(ProfileError::TooManyTags(tag_count));
        }

        let mut tags: Vec<TagEntry> = Vec::with_capacity(tag_count as usize);
        for i in 0..tag_count as usize {
            let at = HEADER_SIZE + 4 + i * 12;
            let (Some(tag_sig), Some(offset), Some(size)) =
                (be_u32(data, at), be_u32(data, at + 4), be_u32(data, at + 8))
            else {
                return Err(truncated());
            };
            let (offset, size) = (offset as usize, size as usize);
            // Tags that do not fall inside the profile are ignored.
            match offset.checked_add(size) {
                Some(end) if end <= limit => {}
                _ => continue,
            }
            // A duplicated signature keeps the first entry.
            if tags.iter().any(|t| t.sig == tag_sig) {
                continue;
            }
            tags.push(TagEntry {
                sig: tag_sig,
                offset,
                size,
            });
        }

        Ok(Profile {
            header,
            tags,
            data: data[..limit].to_vec(),
        })
    }

    /// The decoded header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The valid tag table entries.
    pub fn tags(&self) -> &[TagEntry] {
        &self.tags
    }

    /// Major version of the profile (2 or 4 in practice).
    pub fn version_major(&self) -> u8 {
        (self.header.version >> 24) as u8
    }

    /// Data color space signature.
    pub fn color_space(&self) -> u32 {
        self.header.color_space
    }

    /// Profile class signature.
    pub fn device_class(&self) -> u32 {
        self.header.device_class
    }

    /// Whether the tag exists and lies inside the profile.
    pub fn is_tag(&self, tag_sig: u32) -> bool {
        self.tags.iter().any(|t| t.sig == tag_sig)
    }

    /// The raw tag data including the type signature, or `None` when absent.
    pub fn read_raw_tag(&self, tag_sig: u32) -> Option<&[u8]> {
        let entry = self.tags.iter().find(|t| t.sig == tag_sig)?;
        self.data.get(entry.offset..entry.offset + entry.size)
    }

    /// Reads a single-value `XYZType` tag.
    pub fn read_xyz_tag(&self, tag_sig: u32) -> Option<Xyz> {
        let raw = self.read_raw_tag(tag_sig)?;
        if raw.len() < 20 || &raw[0..4] != b"XYZ " {
            return None;
        }
        Some(Xyz {
            x: s15fixed16(raw, 8)?,
            y: s15fixed16(raw, 12)?,
            z: s15fixed16(raw, 16)?,
        })
    }

    /// Reads a `curv` or `para` tone curve tag. `None` when the tag is absent.
    pub fn read_curve_tag(&self, tag_sig: u32) -> Option<Result<ToneCurve, CurveError>> {
        Some(ToneCurve::from_tag_data(self.read_raw_tag(tag_sig)?))
    }

    /// The media white point (`wtpt`), when present.
    pub fn media_white_point(&self) -> Option<Xyz> {
        self.read_xyz_tag(sig::WTPT)
    }

    /// The luminance tag (`lumi`) in cd/m2 (the `Y` component), when present.
    pub fn luminance(&self) -> Option<f64> {
        self.read_xyz_tag(sig::LUMI).map(|xyz| xyz.y)
    }

    /// The chromatic adaptation matrix (`chad`, `sf32` type), when present.
    pub fn chromatic_adaptation(&self) -> Option<Mat3> {
        let raw = self.read_raw_tag(sig::CHAD)?;
        if raw.len() < 8 + 9 * 4 || &raw[0..4] != b"sf32" {
            return None;
        }
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = s15fixed16(raw, 8 + (i * 3 + j) * 4)?;
            }
        }
        Some(m)
    }
}
