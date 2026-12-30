// HyperWM test support (fleet Picture and tools, unit overlays): the fixtures of the overlays'
// tests, built here so that no test depends on the machine's fonts or images.
//
// - `font()`: a TrueType font of squares. 1000 units per em, ascender 800, descender 200, no line gap. Every glyph from
//   `!` to `~` is the same solid rectangle from x = 100 to 500 and y = 0 to 700 (so 0.4 em wide and 0.7 em high on the
//   baseline), advance 600; the space and `.notdef` are empty with the same advance. At a size of S px a glyph is
//   therefore S * 0.6 px wide on the pen, its ink a rectangle 0.4 S wide starting 0.1 S after the pen and 0.7 S high above
//   the baseline, which lies 0.8 S below the line's top; the line is ceil(S) px high.
// - `png()`: an uncompressed PNG of straight RGBA pixels.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The font's family name.
pub const FAMILY: &str = "Overlay Test Sans";

/// Units per em of the font.
pub const UNITS_PER_EM: i32 = 1000;
/// The advance of every glyph, in font units.
pub const ADVANCE: i32 = 600;
/// The ink of a glyph: x from, x to, y from, y to, in font units.
pub const INK: (i32, i32, i32, i32) = (100, 500, 0, 700);

fn u16s(out: &mut Vec<u8>, values: &[u16]) {
    for value in values {
        out.extend_from_slice(&value.to_be_bytes());
    }
}

/// A TrueType font file (see the file's header).
pub fn font() -> Vec<u8> {
    // Glyph 0 is .notdef, glyph 1 the space, glyph n the character 0x20 + n - 1 up to `~` (0x7e): 96 glyphs.
    let glyphs: u16 = 96;

    // The rectangle: one contour of four on-curve points, 16 bit deltas.
    let rect = {
        let mut g = Vec::new();
        u16s(
            &mut g,
            &[1, INK.0 as u16, INK.2 as u16, INK.1 as u16, INK.3 as u16],
        ); // contours, bounding box
        u16s(&mut g, &[3, 0]); // end point of the contour, no instructions
        g.extend_from_slice(&[1, 1, 1, 1]); // flags: on curve, 16 bit x and y deltas
        let (x0, x1, y0, y1) = (INK.0 as i16, INK.1 as i16, INK.2 as i16, INK.3 as i16);
        for dx in [x0, 0, x1 - x0, 0] {
            g.extend_from_slice(&dx.to_be_bytes());
        }
        for dy in [y0, y1 - y0, 0, y0 - y1] {
            g.extend_from_slice(&dy.to_be_bytes());
        }
        while g.len() % 4 != 0 {
            g.push(0);
        }
        g
    };

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for glyph in 0..=glyphs {
        u16s(&mut loca, &[(glyf.len() / 2) as u16]);
        if glyph >= 2 && glyph < glyphs {
            glyf.extend_from_slice(&rect);
        }
    }

    let mut head = Vec::new();
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // font revision
    head.extend_from_slice(&0u32.to_be_bytes()); // checksum adjustment
    head.extend_from_slice(&0x5f0f_3cf5u32.to_be_bytes()); // magic
    u16s(&mut head, &[0x000b, UNITS_PER_EM as u16]); // flags, units per em
    head.extend_from_slice(&[0; 16]); // created, modified
    u16s(
        &mut head,
        &[0, (-200i16) as u16, ADVANCE as u16, 800, 0, 8, 2, 0, 0],
    );

    let mut hhea = Vec::new();
    hhea.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    u16s(
        &mut hhea,
        &[
            800,
            (-200i16) as u16,
            0,
            ADVANCE as u16,
            0,
            0,
            ADVANCE as u16,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            glyphs,
        ],
    );

    let mut maxp = Vec::new();
    maxp.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    u16s(&mut maxp, &[glyphs, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);

    let mut hmtx = Vec::new();
    for glyph in 0..glyphs {
        let lsb = if glyph >= 2 { INK.0 as u16 } else { 0 };
        u16s(&mut hmtx, &[ADVANCE as u16, lsb]);
    }

    // cmap: one Windows Unicode BMP subtable, format 4, 0x20..=0x7e -> glyphs 1..=95.
    let mut cmap = Vec::new();
    u16s(&mut cmap, &[0, 1, 3, 1]);
    cmap.extend_from_slice(&12u32.to_be_bytes());
    u16s(
        &mut cmap,
        &[
            4,
            32,
            0,
            4,
            4,
            1,
            0,
            0x7e,
            0xffff,
            0,
            0x20,
            0xffff,
            1u16.wrapping_sub(0x20),
            1,
            0,
            0,
        ],
    );

    // name: the family (1), the subfamily (2) and the PostScript name (6), Windows Unicode English.
    let strings: Vec<(u16, Vec<u8>)> = [
        (1, FAMILY.to_owned()),
        (2, "Regular".to_owned()),
        (6, FAMILY.replace(' ', "")),
    ]
    .into_iter()
    .map(|(id, text)| (id, text.encode_utf16().flat_map(u16::to_be_bytes).collect()))
    .collect();
    let mut name = Vec::new();
    u16s(
        &mut name,
        &[0, strings.len() as u16, 6 + 12 * strings.len() as u16],
    );
    let mut offset = 0u16;
    for (id, bytes) in &strings {
        u16s(&mut name, &[3, 1, 0x0409, *id, bytes.len() as u16, offset]);
        offset += bytes.len() as u16;
    }
    for (_, bytes) in &strings {
        name.extend_from_slice(bytes);
    }

    let tables: [(&[u8; 4], Vec<u8>); 8] = [
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
    ];
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    u16s(&mut out, &[tables.len() as u16, 128, 3, 0]);
    let mut data_offset = 12 + 16 * tables.len();
    let mut data = Vec::new();
    for (tag, bytes) in &tables {
        let checksum = bytes
            .chunks(4)
            .map(|chunk| {
                let mut word = [0u8; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                u32::from_be_bytes(word)
            })
            .fold(0u32, u32::wrapping_add);
        out.extend_from_slice(*tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(data_offset as u32).to_be_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        let mut padded = bytes.clone();
        while padded.len() % 4 != 0 {
            padded.push(0);
        }
        data_offset += padded.len();
        data.extend_from_slice(&padded);
    }
    out.extend_from_slice(&data);
    out
}

/// A directory under `root` holding the font; the path to give `FontSource::Dirs`.
pub fn font_dir(root: &Path) -> PathBuf {
    let dir = root.join("fonts");
    std::fs::create_dir_all(&dir).expect("the font directory");
    std::fs::write(dir.join("overlay-test-sans.ttf"), font()).expect("the font");
    dir
}

/// A directory under `root` holding no font.
pub fn empty_font_dir(root: &Path) -> PathBuf {
    let dir = root.join("no-fonts");
    std::fs::create_dir_all(&dir).expect("the font directory");
    dir
}

/// CRC-32 (the PNG polynomial), bitwise.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Adler-32 of the zlib stream's data.
fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in bytes {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// An 8 bit RGBA PNG of `width` x `height` straight (not premultiplied) pixels, stored without compression.
pub fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    let mut raw = Vec::new();
    for row in rgba.chunks((width * 4) as usize) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }

    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}
