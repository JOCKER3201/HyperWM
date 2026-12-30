// HyperWM test support code.

//! Synthetic ICC profile writer for tests (no third-party profiles are bundled).
#![allow(dead_code)]

pub const D50: [f64; 3] = [0.9642, 1.0, 0.8249];
/// sRGB colorants adapted to D50 (the values the sRGB ICC profiles carry).
pub const SRGB_R: [f64; 3] = [0.4360747, 0.2225045, 0.0139322];
pub const SRGB_G: [f64; 3] = [0.3850649, 0.7168786, 0.0971045];
pub const SRGB_B: [f64; 3] = [0.1430804, 0.0606169, 0.7141733];

pub fn s15(v: f64) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

pub fn xyz_tag(v: [f64; 3]) -> Vec<u8> {
    let mut out = b"XYZ \0\0\0\0".to_vec();
    for c in v {
        out.extend_from_slice(&s15(c));
    }
    out
}

pub fn curv_gamma(g: f64) -> Vec<u8> {
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&((g * 256.0).round() as u16).to_be_bytes());
    out
}

pub fn curv_identity() -> Vec<u8> {
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&0u32.to_be_bytes());
    out
}

pub fn curv_table(table: &[u16]) -> Vec<u8> {
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&(table.len() as u32).to_be_bytes());
    for v in table {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

pub fn para(func_type: u16, params: &[f64]) -> Vec<u8> {
    let mut out = b"para\0\0\0\0".to_vec();
    out.extend_from_slice(&func_type.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    for p in params {
        out.extend_from_slice(&s15(*p));
    }
    out
}

pub fn srgb_para() -> Vec<u8> {
    para(3, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])
}

pub fn sf32_tag(m: [f64; 9]) -> Vec<u8> {
    let mut out = b"sf32\0\0\0\0".to_vec();
    for v in m {
        out.extend_from_slice(&s15(v));
    }
    out
}

/// `vcgt` table tag. `offset18` writes the data directly after the 16-bit
/// table header, otherwise a reserved u16 precedes it.
pub fn vcgt_table(
    channels: u16,
    entries: u16,
    entry_size: u16,
    data: &[Vec<u16>],
    offset18: bool,
) -> Vec<u8> {
    let mut out = b"vcgt\0\0\0\0".to_vec();
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&channels.to_be_bytes());
    out.extend_from_slice(&entries.to_be_bytes());
    out.extend_from_slice(&entry_size.to_be_bytes());
    if !offset18 {
        out.extend_from_slice(&[0, 0]);
    }
    for ch in data {
        for v in ch {
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    out
}

pub fn vcgt_formula() -> Vec<u8> {
    let mut out = b"vcgt\0\0\0\0".to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&[0; 36]);
    out
}

pub struct ProfileBuilder {
    pub version: u32,
    pub class: [u8; 4],
    pub space: [u8; 4],
    pub tags: Vec<([u8; 4], Vec<u8>)>,
}

impl ProfileBuilder {
    pub fn new() -> Self {
        ProfileBuilder {
            version: 0x0430_0000,
            class: *b"mntr",
            space: *b"RGB ",
            tags: Vec::new(),
        }
    }

    pub fn tag(mut self, sig: &[u8; 4], data: Vec<u8>) -> Self {
        self.tags.push((*sig, data));
        self
    }

    pub fn matrix_trc(self, trc: Vec<u8>) -> Self {
        self.tag(b"rXYZ", xyz_tag(SRGB_R))
            .tag(b"gXYZ", xyz_tag(SRGB_G))
            .tag(b"bXYZ", xyz_tag(SRGB_B))
            .tag(b"rTRC", trc.clone())
            .tag(b"gTRC", trc.clone())
            .tag(b"bTRC", trc)
    }

    pub fn build(&self) -> Vec<u8> {
        let table_len = 4 + self.tags.len() * 12;
        let mut body = Vec::new();
        let mut entries = Vec::new();
        for (sig, data) in &self.tags {
            let offset = 128 + table_len + body.len();
            entries.push((*sig, offset as u32, data.len() as u32));
            body.extend_from_slice(data);
            while body.len() % 4 != 0 {
                body.push(0);
            }
        }
        let total = 128 + table_len + body.len();
        let mut out = vec![0u8; 128];
        out[0..4].copy_from_slice(&(total as u32).to_be_bytes());
        out[8..12].copy_from_slice(&self.version.to_be_bytes());
        out[12..16].copy_from_slice(&self.class);
        out[16..20].copy_from_slice(&self.space);
        out[20..24].copy_from_slice(b"XYZ ");
        out[36..40].copy_from_slice(b"acsp");
        out[64..68].copy_from_slice(&1u32.to_be_bytes());
        for (i, c) in D50.iter().enumerate() {
            out[68 + i * 4..72 + i * 4].copy_from_slice(&s15(*c));
        }
        out.extend_from_slice(&(self.tags.len() as u32).to_be_bytes());
        for (sig, offset, size) in entries {
            out.extend_from_slice(&sig);
            out.extend_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(&size.to_be_bytes());
        }
        out.extend_from_slice(&body);
        out
    }
}

/// A matrix/TRC profile with sRGB colorants and the given TRC tag data.
pub fn matrix_profile(trc: Vec<u8>) -> Vec<u8> {
    ProfileBuilder::new().matrix_trc(trc).build()
}
