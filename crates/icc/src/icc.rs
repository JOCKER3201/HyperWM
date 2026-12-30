// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// lcms2 is replaced by this crate's profile, tone curve and transform modules
// (ICC.1 based, matrix/TRC profiles only).
// `IccImageDescription::from_icc_data` fills a standalone description; the GPU
// texture upload of the 3D LUT stays with the renderer.
// The `render:icc_vcgt_enabled` config value is the `vcgt_enabled` argument; no
// logging happens here (no logging crate).
// Transform creation errors append the reason after "Failed to create ICC
// transform".
// A degenerate primary (zero XYZ sum) is an error instead of a NaN chromaticity.

//! ICC file loading for color management: 3D LUT, primaries and `vcgt`.

use crate::color::{Xyz, xyz_to_xyy};
use crate::profile::{Profile, sig};
use crate::transform::{Destination, Direction, MatrixShaper, Transform};
use std::path::Path;

/// A CIE xy chromaticity.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

/// RGB primaries and white point.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Primaries {
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
}

/// A `vcgt` gamma ramp table with 16-bit entries.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct VcgtTable16 {
    pub channels: u16,
    pub entries: u16,
    pub entry_size: u16,
    pub ch: [Vec<u16>; 3],
}

/// The ICC part of an image description.
#[derive(Clone, Debug, PartialEq)]
pub struct IccData {
    pub present: bool,
    pub lut_size: usize,
    pub lut_data_packed: Vec<f32>,
    pub vcgt: Option<VcgtTable16>,
}

impl Default for IccData {
    fn default() -> Self {
        IccData {
            present: false,
            lut_size: 33,
            lut_data_packed: Vec::new(),
            vcgt: None,
        }
    }
}

/// The image description an ICC profile yields.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct IccImageDescription {
    pub raw_icc: Vec<u8>,
    pub primaries: Primaries,
    pub icc: IccData,
}

fn read_binary(file: &Path) -> Vec<u8> {
    std::fs::read(file).unwrap_or_default()
}

fn big_endian_u16(p: &[u8]) -> u16 {
    (u16::from(p[0]) << 8) | u16::from(p[1])
}

fn big_endian_u32(p: &[u8]) -> u32 {
    (u32::from(p[0]) << 24) | (u32::from(p[1]) << 16) | (u32::from(p[2]) << 8) | u32::from(p[3])
}

/// The `vcgt` tag signature.
pub const VCGT_SIG: u32 = sig::VCGT;

//

fn read_vcgt16(prof: &Profile) -> Result<Option<VcgtTable16>, String> {
    if !prof.is_tag(VCGT_SIG) {
        return Ok(None);
    }

    let raw = prof.read_raw_tag(VCGT_SIG).unwrap_or_default();
    if raw.len() < 8 + 4 + 2 + 2 + 2 + 2 {
        // header + type + table header
        return Err("Malformed vcgt tag".to_string());
    }

    // raw layout:
    // 0 ... 3: 'vcgt'
    // 4 ... 7: reserved
    // 8 ... 11: gammaType (0 = table)
    let gamma_type = big_endian_u32(&raw[8..]);
    if gamma_type != 0 {
        return Err("VCGT formula type is not supported by HyperWM".to_string());
    }

    let mut table = VcgtTable16 {
        channels: big_endian_u16(&raw[12..]),
        entries: big_endian_u16(&raw[14..]),
        entry_size: big_endian_u16(&raw[16..]),
        ch: Default::default(),
    };
    // raw+18: reserved u16

    if table.channels != 3 || table.entry_size != 2 || table.entries == 0 {
        return Err("invalid vcgt table size".to_string());
    }

    let table_bytes =
        usize::from(table.channels) * usize::from(table.entries) * usize::from(table.entry_size);

    // VCGT tables exist both with the data at offset 18 and at offset 20.
    let mut table_off = 20usize;

    let read_table = |table: &mut VcgtTable16, table_off: usize| {
        let entries = usize::from(table.entries);
        for (c, channel) in table.ch.iter_mut().enumerate() {
            *channel = (0..entries)
                .map(|i| big_endian_u16(&raw[table_off + (c * entries + i) * 2..]))
                .collect(); // 0 ... 65535
        }
    };

    if raw.len() < table_off + table_bytes {
        table_off = 18;

        if raw.len() < table_off + table_bytes {
            return Err("table is too short".to_string());
        }

        // table is too short, but off = 18 fits. Attempting offset = 18

        read_table(&mut table, table_off);
    } else {
        read_table(&mut table, table_off);

        // if the table's last entry is suspiciously low, we more than likely read an 18 as a 20.
        if table.ch[0][usize::from(table.entries) - 1] < 30000 {
            table_off = 18;

            read_table(&mut table, table_off);
        }
    }

    if table.ch[0][usize::from(table.entries) - 1] < 30000 {
        // table is malformed, last value of a gamma ramp can't be that low
        return Err("invalid table values".to_string());
    }

    Ok(Some(table))
}

fn create_linear_srgb_profile() -> Result<MatrixShaper, String> {
    MatrixShaper::linear_srgb().map_err(|e| format!("Failed to create linear sRGB profile: {e}"))
}

fn build_icc_3d_lut(profile: &Profile, image: &mut IccImageDescription) -> Result<(), String> {
    let src = create_linear_srgb_profile()?;

    // Rendering intent: RELATIVE_COLORIMETRIC is common for displays; add BPC to be safe.
    let dst = MatrixShaper::from_profile(profile, Direction::FromPcs)
        .map_err(|e| format!("Failed to create ICC transform: {e}"))?;

    // float->float transform (linear input, encoded output in dst device space)
    let xform = Transform::new(src, Destination::Rgb(Box::new(dst)), true);

    let lut_size = image.icc.lut_size;

    image.icc.present = true;
    image.icc.lut_data_packed.clear();
    image
        .icc
        .lut_data_packed
        .resize(lut_size * lut_size * lut_size * 3, 0.0);

    let idx = |r: usize, g: usize, b: usize| -> usize {
        (b * lut_size * lut_size + g * lut_size + r) * 3
    };

    for bz in 0..lut_size {
        for gy in 0..lut_size {
            for rx in 0..lut_size {
                let denom = (lut_size - 1) as f32;
                let input = [rx as f32 / denom, gy as f32 / denom, bz as f32 / denom];
                let mut out_rgb = xform.apply(input);

                // A malformed profile can yield NaN, which `clamp` would pass through into the texture.
                for c in &mut out_rgb {
                    *c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
                }

                let o = idx(rx, gy, bz);
                image.icc.lut_data_packed[o] = out_rgb[0];
                image.icc.lut_data_packed[o + 1] = out_rgb[1];
                image.icc.lut_data_packed[o + 2] = out_rgb[2];
            }
        }
    }

    // upload: the renderer creates the texture from lut_data_packed and lut_size.

    Ok(())
}

fn build_primary(xform: &Transform, rgb: [f32; 3]) -> Result<Xy, String> {
    let xyz_data = xform.apply(rgb);

    let xyz = Xyz {
        x: f64::from(xyz_data[0]),
        y: f64::from(xyz_data[1]),
        z: f64::from(xyz_data[2]),
    };
    let xyy =
        xyz_to_xyy(xyz).ok_or_else(|| "Failed to derive primaries: degenerate XYZ".to_string())?;
    Ok(Xy { x: xyy.x, y: xyy.y })
}

fn build_primaries(profile: &Profile, image: &mut IccImageDescription) -> Result<(), String> {
    // Rendering intent: relative colorimetric with black point compensation.
    let src = MatrixShaper::from_profile(profile, Direction::ToPcs)
        .map_err(|e| format!("Failed to create ICC transform: {e}"))?;

    // float->float transform
    let xform = Transform::new(src, Destination::Xyz, true);

    let red_xy = build_primary(&xform, [1.0, 0.0, 0.0])?;
    let green_xy = build_primary(&xform, [0.0, 1.0, 0.0])?;
    let blue_xy = build_primary(&xform, [0.0, 0.0, 1.0])?;
    let white_xy = build_primary(&xform, [1.0, 1.0, 1.0])?;

    image.primaries.red = red_xy;
    image.primaries.green = green_xy;
    image.primaries.blue = blue_xy;
    image.primaries.white = white_xy;

    Ok(())
}

impl IccImageDescription {
    /// Loads an ICC file into an image description. `vcgt_enabled` is
    /// the value of `render:icc_vcgt_enabled`.
    pub fn from_icc(file: &Path, vcgt_enabled: bool) -> Result<IccImageDescription, String> {
        if !file.exists() {
            return Err("Invalid file".to_string());
        }

        let raw = read_binary(file);

        if raw.is_empty() {
            return Err("Failed to read file".to_string());
        }

        Self::from_icc_data(raw, vcgt_enabled)
    }

    /// Loads an ICC profile from memory; the part of `fromICC` after the file
    /// has been read.
    pub fn from_icc_data(
        raw_icc: Vec<u8>,
        vcgt_enabled: bool,
    ) -> Result<IccImageDescription, String> {
        let mut image = IccImageDescription {
            raw_icc,
            ..Default::default()
        };

        let prof = Profile::open(&image.raw_icc)
            .map_err(|e| format!("CMS failed to open icc file: {e}"))?;

        // only handle RGB (typical display profiles)
        if prof.color_space() != sig::RGB_DATA {
            return Err("Only RGB display profiles are supported".to_string());
        }

        build_icc_3d_lut(&prof, &mut image)?;

        build_primaries(&prof, &mut image)?;

        if vcgt_enabled {
            image.icc.vcgt = read_vcgt16(&prof)?;
        }

        Ok(image)
    }
}
