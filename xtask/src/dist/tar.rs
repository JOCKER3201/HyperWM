// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! A minimal reproducible tar writer: ustar headers, pax extended headers for
//! names ustar cannot hold, owner 0:0 with empty owner names, and only the
//! modes 0644, 0755 (files, directories) and 0777 (links).

use std::io::{self, Read, Write};

const BLOCK: usize = 512;
/// GNU tar's default record: archives are padded to a multiple of it.
const RECORD: u64 = 10240;
/// The largest value the 11-digit octal size and mtime fields hold.
const MAX_FIELD: u64 = 0o77_777_777_777;

/// Writes entries one after another; the caller supplies them in the order
/// they should appear.
pub struct Writer<W: Write> {
    out: W,
    mtime: u64,
    written: u64,
    pax_count: u64,
}

impl<W: Write> Writer<W> {
    /// A writer that stamps every entry with `mtime` (seconds since the
    /// epoch).
    pub fn new(out: W, mtime: u64) -> io::Result<Self> {
        if mtime > MAX_FIELD {
            return Err(invalid("modification time does not fit a tar header"));
        }
        Ok(Self {
            out,
            mtime,
            written: 0,
            pax_count: 0,
        })
    }

    /// Adds a directory; `path` has no trailing slash.
    pub fn add_dir(&mut self, path: &[u8]) -> io::Result<()> {
        let mut full = path.to_vec();
        full.push(b'/');
        self.add_header(&full, 0o755, 0, b'5', &[])
    }

    /// Adds a symbolic link pointing at `target`.
    pub fn add_symlink(&mut self, path: &[u8], target: &[u8]) -> io::Result<()> {
        self.add_header(path, 0o777, 0, b'2', target)
    }

    /// Adds a regular file of exactly `size` bytes read from `data`; the mode
    /// is 0755 when `executable`, else 0644. Fails when `data` holds more or
    /// fewer bytes than `size`.
    pub fn add_file(
        &mut self,
        path: &[u8],
        executable: bool,
        size: u64,
        data: &mut impl Read,
    ) -> io::Result<()> {
        let mode = if executable { 0o755 } else { 0o644 };
        self.add_header(path, mode, size, b'0', &[])?;
        let copied = io::copy(&mut data.by_ref().take(size), &mut self.out)?;
        if copied != size {
            return Err(invalid("a file is shorter than it was when it was listed"));
        }
        let mut probe = [0u8; 1];
        if data.read(&mut probe)? != 0 {
            return Err(invalid("a file grew while it was being packed"));
        }
        self.written += size;
        self.pad(size)
    }

    /// Writes the end-of-archive blocks and the record padding, and returns
    /// the underlying writer.
    pub fn finish(mut self) -> io::Result<W> {
        self.out.write_all(&[0u8; 2 * BLOCK])?;
        self.written += 2 * BLOCK as u64;
        let rest = self.written % RECORD;
        if rest != 0 {
            let padding = vec![0u8; (RECORD - rest) as usize];
            self.out.write_all(&padding)?;
        }
        Ok(self.out)
    }

    fn pad(&mut self, size: u64) -> io::Result<()> {
        let rest = (size % BLOCK as u64) as usize;
        if rest != 0 {
            let padding = [0u8; BLOCK];
            let pad = BLOCK - rest;
            self.out.write_all(&padding[..pad])?;
            self.written += pad as u64;
        }
        Ok(())
    }

    fn add_header(
        &mut self,
        path: &[u8],
        mode: u32,
        size: u64,
        kind: u8,
        link: &[u8],
    ) -> io::Result<()> {
        if size > MAX_FIELD {
            return Err(invalid("a file is too large for a tar header"));
        }
        let mut pax: Vec<(&str, &[u8])> = Vec::new();
        let (prefix, name) = match split_name(path) {
            Some(parts) => parts,
            None => {
                pax.push(("path", path));
                (&path[..0], &path[..100])
            }
        };
        let link_field = if link.len() > 100 {
            pax.push(("linkpath", link));
            &link[..100]
        } else {
            link
        };
        if !pax.is_empty() {
            self.add_pax(&pax)?;
        }
        let header = header(prefix, name, mode, size, self.mtime, kind, link_field);
        self.out.write_all(&header)?;
        self.written += BLOCK as u64;
        Ok(())
    }

    fn add_pax(&mut self, records: &[(&str, &[u8])]) -> io::Result<()> {
        let mut body = Vec::new();
        for (key, value) in records {
            body.extend_from_slice(&pax_record(key, value));
        }
        self.pax_count += 1;
        let name = format!("PaxHeaders/{}", self.pax_count);
        let block = header(
            b"",
            name.as_bytes(),
            0o644,
            body.len() as u64,
            self.mtime,
            b'x',
            b"",
        );
        self.out.write_all(&block)?;
        self.out.write_all(&body)?;
        self.written += BLOCK as u64 + body.len() as u64;
        self.pad(body.len() as u64)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// One pax record: `<length> <key>=<value>\n`, where the length counts the
/// whole record including its own digits.
fn pax_record(key: &str, value: &[u8]) -> Vec<u8> {
    let rest = 1 + key.len() + 1 + value.len() + 1;
    let mut length = rest + 1;
    while length.to_string().len() + rest != length {
        length = length.to_string().len() + rest;
    }
    let mut record = format!("{length} {key}=").into_bytes();
    record.extend_from_slice(value);
    record.push(b'\n');
    record
}

/// Splits `path` into the ustar prefix and name fields, or `None` when the
/// path needs a pax header.
fn split_name(path: &[u8]) -> Option<(&[u8], &[u8])> {
    if path.len() <= 100 {
        return Some((&path[..0], path));
    }
    // The last slash that leaves a prefix of at most 155 bytes; a trailing
    // slash (directories) stays in the name.
    let limit = path.len().saturating_sub(1).min(156);
    let cut = path[..limit].iter().rposition(|&b| b == b'/')?;
    let (prefix, name) = (&path[..cut], &path[cut + 1..]);
    (cut > 0 && prefix.len() <= 155 && !name.is_empty() && name.len() <= 100)
        .then_some((prefix, name))
}

fn octal(field: &mut [u8], value: u64) {
    let digits = field.len() - 1;
    let text = format!("{value:0digits$o}");
    field[..digits].copy_from_slice(text.as_bytes());
    field[digits] = 0;
}

fn header(
    prefix: &[u8],
    name: &[u8],
    mode: u32,
    size: u64,
    mtime: u64,
    kind: u8,
    link: &[u8],
) -> [u8; BLOCK] {
    let mut block = [0u8; BLOCK];
    block[..name.len()].copy_from_slice(name);
    octal(&mut block[100..108], u64::from(mode));
    octal(&mut block[108..116], 0);
    octal(&mut block[116..124], 0);
    octal(&mut block[124..136], size);
    octal(&mut block[136..148], mtime);
    block[148..156].fill(b' ');
    block[156] = kind;
    block[157..157 + link.len()].copy_from_slice(link);
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    octal(&mut block[329..337], 0);
    octal(&mut block[337..345], 0);
    block[345..345 + prefix.len()].copy_from_slice(prefix);
    let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
    let text = format!("{sum:06o}");
    block[148..154].copy_from_slice(text.as_bytes());
    block[154] = 0;
    block[155] = b' ';
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pax_record_length_counts_itself() {
        let record = pax_record("path", b"abc");
        assert_eq!(record, b"12 path=abc\n");
        assert_eq!(record.len(), 12);
        let long = pax_record("path", &[b'x'; 200]);
        assert!(long.starts_with(b"210 path="));
        assert_eq!(long.len(), 210);
        for value_len in 80..130 {
            let edge = pax_record("path", &vec![b'x'; value_len]);
            let digits: String = edge
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .map(|&b| b as char)
                .collect();
            assert_eq!(digits.parse::<usize>().unwrap(), edge.len(), "{value_len}");
        }
    }

    #[test]
    fn names_split_at_a_slash_or_need_pax() {
        assert_eq!(split_name(b"a/b"), Some((&b""[..], &b"a/b"[..])));
        let deep = format!("{}/{}/{}", "d".repeat(60), "e".repeat(60), "f".repeat(30));
        let (prefix, name) = split_name(deep.as_bytes()).unwrap();
        assert_eq!(prefix.len(), 121);
        assert_eq!(name.len(), 30);
        let single = "x".repeat(150);
        assert_eq!(split_name(single.as_bytes()), None);
        let too_long_name = format!("p/{}", "x".repeat(101));
        assert_eq!(split_name(too_long_name.as_bytes()), None);
    }

    #[test]
    fn header_checksum_is_valid() {
        let block = header(b"", b"file", 0o644, 5, 1_700_000_000, b'0', b"");
        let mut copy = block;
        copy[148..156].fill(b' ');
        let sum: u32 = copy.iter().map(|&b| u32::from(b)).sum();
        let stored = std::str::from_utf8(&block[148..154]).unwrap();
        assert_eq!(u32::from_str_radix(stored, 8).unwrap(), sum);
        assert_eq!(block[154], 0);
        assert_eq!(block[155], b' ');
    }

    #[test]
    fn archive_is_padded_to_a_record() {
        let mut writer = Writer::new(Vec::new(), 0).unwrap();
        writer
            .add_file(b"a", false, 3, &mut io::Cursor::new(b"abc"))
            .unwrap();
        let bytes = writer.finish().unwrap();
        assert_eq!(bytes.len() as u64 % RECORD, 0);
    }

    #[test]
    fn size_mismatch_is_an_error() {
        let mut writer = Writer::new(Vec::new(), 0).unwrap();
        assert!(
            writer
                .add_file(b"a", false, 5, &mut io::Cursor::new(b"abc"))
                .is_err()
        );
        let mut writer = Writer::new(Vec::new(), 0).unwrap();
        assert!(
            writer
                .add_file(b"a", false, 2, &mut io::Cursor::new(b"abc"))
                .is_err()
        );
    }
}
