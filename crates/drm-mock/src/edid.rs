// HyperWM (mock-drm): EDIDs built from
// the VESA E-EDID 1.4 and CTA-861 structure (header, vendor/product block,
// detailed timing descriptors, display name and serial descriptors, range
// limits, CTA HDR static metadata and colorimetry blocks, checksums).

//! EDIDs for mock monitors.

use crate::config::cvt_rb_mode;

/// The sRGB / BT.709 primaries and the D65 white point.
pub const SRGB_CHROMATICITY: [(f64, f64); 4] = [
    (0.640, 0.330),
    (0.300, 0.600),
    (0.150, 0.060),
    (0.3127, 0.3290),
];
/// The BT.2020 primaries and the D65 white point.
pub const BT2020_CHROMATICITY: [(f64, f64); 4] = [
    (0.708, 0.292),
    (0.170, 0.797),
    (0.131, 0.046),
    (0.3127, 0.3290),
];

/// What an EDID describes.
#[derive(Clone, Debug, Default)]
pub struct EdidSpec {
    /// Three-letter PNP id.
    pub manufacturer: String,
    pub product_code: u16,
    pub serial: u32,
    pub name: String,
    pub serial_string: String,
    pub width_mm: u32,
    pub height_mm: u32,
    /// (width, height, refresh in mHz) of the preferred and further detailed
    /// timings; each becomes a detailed timing descriptor with CVT reduced
    /// blanking timings (the refresh rounded to whole Hz).
    pub timings: Vec<(u32, u32, u32)>,
    /// Range limits (min and max vertical rate) for VRR-capable monitors.
    pub vrr_range: Option<(u32, u32)>,
    /// A CTA extension with an HDR static metadata block (PQ, max/avg/min luminance).
    pub hdr: Option<(f32, f32, f32)>,
    /// BT.2020 colorimetry in the CTA extension.
    pub bt2020: bool,
    /// Chromaticity coordinates (red, green, blue, white) as (x, y).
    pub chromaticity: [(f64, f64); 4],
}

/// The size of an EDID block.
pub const EDID_BLOCK_SIZE: usize = 128;
/// The size of an 18-byte descriptor.
const DESCRIPTOR_SIZE: usize = 18;

/// Sets the last byte of `block` so that its bytes sum to 0 (mod 256).
fn checksum(block: &mut [u8]) {
    let sum = block[..EDID_BLOCK_SIZE - 1]
        .iter()
        .fold(0u8, |acc, b| acc.wrapping_add(*b));
    block[EDID_BLOCK_SIZE - 1] = 0u8.wrapping_sub(sum);
}

/// The 16-bit big-endian manufacturer id: three 5-bit letters, 'A' = 1.
fn manufacturer_id(pnp: &str) -> [u8; 2] {
    let mut letters = [b'X'; 3];
    for (slot, c) in letters.iter_mut().zip(pnp.bytes()) {
        *slot = c.to_ascii_uppercase();
    }
    let code = letters.iter().fold(0u16, |acc, c| {
        (acc << 5) | (c.wrapping_sub(b'@') as u16 & 0x1f)
    });
    code.to_be_bytes()
}

/// A 10-bit chromaticity code (`round(coordinate * 1024)`).
fn chroma_code(value: f64) -> u16 {
    (value * 1024.0).round().clamp(0.0, 1023.0) as u16
}

/// The detailed timing descriptor of a timing (CVT reduced blanking).
fn detailed_timing(
    width: u32,
    height: u32,
    refresh_mhz: u32,
    width_mm: u32,
    height_mm: u32,
) -> [u8; DESCRIPTOR_SIZE] {
    let mode = cvt_rb_mode(width, height, (refresh_mhz + 500) / 1000);
    let hactive = mode.hdisplay as u32;
    let hblank = mode.htotal as u32 - hactive;
    let hso = mode.hsync_start as u32 - hactive;
    let hsw = mode.hsync_end as u32 - mode.hsync_start as u32;
    let vactive = mode.vdisplay as u32;
    let vblank = mode.vtotal as u32 - vactive;
    let vso = mode.vsync_start as u32 - vactive;
    let vsw = mode.vsync_end as u32 - mode.vsync_start as u32;
    let clock = (mode.clock / 10) as u16;
    let (wmm, hmm) = (width_mm.min(4095), height_mm.min(4095));
    let mut d = [0u8; DESCRIPTOR_SIZE];
    d[0..2].copy_from_slice(&clock.to_le_bytes());
    d[2] = hactive as u8;
    d[3] = hblank as u8;
    d[4] = (((hactive >> 8) & 0xf) << 4 | ((hblank >> 8) & 0xf)) as u8;
    d[5] = vactive as u8;
    d[6] = vblank as u8;
    d[7] = (((vactive >> 8) & 0xf) << 4 | ((vblank >> 8) & 0xf)) as u8;
    d[8] = hso as u8;
    d[9] = hsw as u8;
    d[10] = (((vso & 0xf) << 4) | (vsw & 0xf)) as u8;
    d[11] = ((((hso >> 8) & 0x3) << 6)
        | (((hsw >> 8) & 0x3) << 4)
        | (((vso >> 4) & 0x3) << 2)
        | ((vsw >> 4) & 0x3)) as u8;
    d[12] = wmm as u8;
    d[13] = hmm as u8;
    d[14] = ((((wmm >> 8) & 0xf) << 4) | ((hmm >> 8) & 0xf)) as u8;
    // Digital separate sync, +hsync, -vsync (CVT reduced blanking).
    d[17] = 0x18 | 0x02;
    d
}

/// A display descriptor (`tag` 0xFC name, 0xFF serial, 0xFE text) holding up
/// to 13 characters, terminated by a line feed and padded with spaces.
fn text_descriptor(tag: u8, text: &str) -> [u8; DESCRIPTOR_SIZE] {
    let mut d = [0u8; DESCRIPTOR_SIZE];
    d[3] = tag;
    let payload = &mut d[5..];
    payload.fill(0x20);
    let bytes: Vec<u8> = text
        .bytes()
        .filter(|b| b.is_ascii() && !b.is_ascii_control())
        .take(13)
        .collect();
    payload[..bytes.len()].copy_from_slice(&bytes);
    if bytes.len() < 13 {
        payload[bytes.len()] = 0x0a;
    }
    d
}

/// The display range limits descriptor (tag 0xFD, "range limits only").
fn range_limits(min_v: u32, max_v: u32, max_clock_khz: u32) -> [u8; DESCRIPTOR_SIZE] {
    let mut d = [0u8; DESCRIPTOR_SIZE];
    d[3] = 0xfd;
    d[5] = min_v.min(255) as u8;
    d[6] = max_v.min(255) as u8;
    d[7] = 1;
    d[8] = 255;
    // Maximum pixel clock in units of 10 MHz, rounded up.
    d[9] = max_clock_khz.div_ceil(10_000).clamp(1, 255) as u8;
    d[10] = 0x01;
    d[11] = 0x0a;
    d[12..].fill(0x20);
    d
}

/// The dummy descriptor (tag 0x10) for unused descriptor slots.
fn dummy_descriptor() -> [u8; DESCRIPTOR_SIZE] {
    let mut d = [0u8; DESCRIPTOR_SIZE];
    d[3] = 0x10;
    d
}

/// The CTA-861 luminance code of a maximum or maximum frame-average
/// luminance: `L = 50 * 2^(CV / 32)`.
pub fn cta_max_luminance_code(nits: f32) -> u8 {
    if nits <= 0.0 {
        return 0;
    }
    (32.0 * (nits as f64 / 50.0).log2())
        .round()
        .clamp(0.0, 255.0) as u8
}

/// The CTA-861 luminance code of a minimum luminance:
/// `L = max * (CV / 255)^2 / 100`.
pub fn cta_min_luminance_code(min: f32, max: f32) -> u8 {
    if min <= 0.0 || max <= 0.0 {
        return 0;
    }
    (255.0 * ((min as f64 * 100.0) / max as f64).sqrt())
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Builds the EDID bytes (128 bytes, plus 128 per extension).
pub fn build(spec: &EdidSpec) -> Vec<u8> {
    let mut base = vec![0u8; EDID_BLOCK_SIZE];
    base[0..8].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
    base[8..10].copy_from_slice(&manufacturer_id(&spec.manufacturer));
    base[10..12].copy_from_slice(&spec.product_code.to_le_bytes());
    base[12..16].copy_from_slice(&spec.serial.to_le_bytes());
    base[16] = 1; // week of manufacture
    base[17] = (2024 - 1990) as u8; // year of manufacture
    base[18] = 1; // EDID version 1.4
    base[19] = 4;
    let deep = spec.hdr.is_some() || spec.bt2020;
    // Digital input, 8 (or 10) bits per colour, DisplayPort.
    base[20] = 0x80 | if deep { 0x30 } else { 0x20 } | 0x05;
    base[21] = (spec.width_mm as f64 / 10.0).round().min(255.0) as u8;
    base[22] = (spec.height_mm as f64 / 10.0).round().min(255.0) as u8;
    base[23] = 120; // gamma 2.2
    let mut features = 0x02; // the preferred timing is the native format
    if spec.chromaticity == SRGB_CHROMATICITY {
        features |= 0x04;
    }
    if spec.vrr_range.is_some() {
        features |= 0x01; // continuous frequency: the range limits apply
    }
    base[24] = features;
    let codes: Vec<u16> = spec
        .chromaticity
        .iter()
        .flat_map(|&(x, y)| [chroma_code(x), chroma_code(y)])
        .collect();
    base[25] =
        (((codes[0] & 3) << 6) | ((codes[1] & 3) << 4) | ((codes[2] & 3) << 2) | (codes[3] & 3))
            as u8;
    base[26] =
        (((codes[4] & 3) << 6) | ((codes[5] & 3) << 4) | ((codes[6] & 3) << 2) | (codes[7] & 3))
            as u8;
    for (i, code) in codes.iter().enumerate() {
        base[27 + i] = (code >> 2) as u8;
    }
    // No established timings; unused standard timings are 0x01 0x01.
    for i in 0..8 {
        base[38 + i * 2] = 0x01;
        base[39 + i * 2] = 0x01;
    }

    let max_clock = spec
        .timings
        .iter()
        .map(|&(w, h, r)| cvt_rb_mode(w, h, (r + 500) / 1000).clock)
        .max()
        .unwrap_or(0);
    let mut descriptors: Vec<[u8; DESCRIPTOR_SIZE]> = Vec::new();
    let mut timings = spec.timings.iter();
    match timings.next() {
        Some(&(w, h, r)) => {
            descriptors.push(detailed_timing(w, h, r, spec.width_mm, spec.height_mm))
        }
        None => descriptors.push(dummy_descriptor()),
    }
    if let Some((min_v, max_v)) = spec.vrr_range {
        descriptors.push(range_limits(min_v, max_v, max_clock));
    }
    if !spec.name.is_empty() {
        descriptors.push(text_descriptor(0xfc, &spec.name));
    }
    if !spec.serial_string.is_empty() && descriptors.len() < 4 {
        descriptors.push(text_descriptor(0xff, &spec.serial_string));
    }
    let mut leftover = Vec::new();
    for &(w, h, r) in timings {
        if descriptors.len() < 4 {
            descriptors.push(detailed_timing(w, h, r, spec.width_mm, spec.height_mm));
        } else {
            leftover.push(detailed_timing(w, h, r, spec.width_mm, spec.height_mm));
        }
    }
    while descriptors.len() < 4 {
        descriptors.push(dummy_descriptor());
    }
    for (i, d) in descriptors.iter().take(4).enumerate() {
        base[54 + i * DESCRIPTOR_SIZE..54 + (i + 1) * DESCRIPTOR_SIZE].copy_from_slice(d);
    }

    let needs_cta = spec.hdr.is_some() || spec.bt2020 || !leftover.is_empty();
    base[126] = u8::from(needs_cta);
    checksum(&mut base);
    if !needs_cta {
        return base;
    }

    let mut cta = vec![0u8; EDID_BLOCK_SIZE];
    cta[0] = 0x02; // CTA extension tag
    cta[1] = 3; // revision 3
    let mut blocks: Vec<u8> = Vec::new();
    if spec.bt2020 {
        // Extended tag 5: colorimetry; BT2020_RGB (bit 7) and BT2020_YCC (bit 6).
        blocks.extend_from_slice(&[(7 << 5) | 3, 0x05, 0xc0, 0x00]);
    }
    if let Some((max, avg, min)) = spec.hdr {
        // Extended tag 6: HDR static metadata; SDR and SMPTE ST 2084 EOTFs,
        // static metadata type 1, then the desired content luminances.
        blocks.extend_from_slice(&[
            (7 << 5) | 6,
            0x06,
            0x01 | 0x04,
            0x01,
            cta_max_luminance_code(max),
            cta_max_luminance_code(avg),
            cta_min_luminance_code(min, max),
        ]);
    }
    let dtd_offset = 4 + blocks.len();
    cta[2] = dtd_offset as u8;
    cta[3] = 0;
    cta[4..dtd_offset].copy_from_slice(&blocks);
    let mut at = dtd_offset;
    for d in leftover {
        if at + DESCRIPTOR_SIZE > EDID_BLOCK_SIZE - 1 {
            break;
        }
        cta[at..at + DESCRIPTOR_SIZE].copy_from_slice(&d);
        at += DESCRIPTOR_SIZE;
    }
    checksum(&mut cta);
    base.extend_from_slice(&cta);
    base
}
