// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Collecting a tree's files and writing the tarball.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use flate2::{Compression, GzBuilder};

use super::sha256::{self, Sha256};
use super::{Error, git, io_error, tar};

/// The modification time of every entry when nothing else is known:
/// 1980-01-01, the earliest time a zip file can hold too.
const FALLBACK_MTIME: u64 = 315_532_800;
/// The gzip header's "operating system" byte: Unix.
const GZIP_OS_UNIX: u8 = 3;

/// What to pack and where to put it.
#[derive(Clone, Debug)]
pub struct Options {
    /// The package name; the tarball is `<name>-<version>.tar.gz`.
    pub name: String,
    /// The package version.
    pub version: String,
    /// The trees (git working trees); each is stored under its directory name.
    pub trees: Vec<PathBuf>,
    /// The directory the tarball is written to; created when missing, and
    /// never inside a tree.
    pub output: PathBuf,
    /// The modification time of every entry (`SOURCE_DATE_EPOCH`); when
    /// `None`, the newest commit time of the trees.
    pub source_date_epoch: Option<u64>,
}

/// Where the entries' modification time came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MtimeSource {
    /// `SOURCE_DATE_EPOCH`.
    Environment,
    /// The newest commit time of the trees.
    Commit,
    /// No commit exists in any tree: a fixed time.
    Fallback,
}

/// The finished tarball.
#[derive(Clone, Debug)]
pub struct Packed {
    /// The absolute path of the tarball.
    pub path: PathBuf,
    /// Its SHA-256 as 64 hexadecimal digits.
    pub sha256: String,
    /// The number of files and links stored.
    pub entries: usize,
    /// The modification time stored in every entry.
    pub mtime: u64,
    /// Where `mtime` came from.
    pub mtime_source: MtimeSource,
}

enum Entry {
    Dir,
    File {
        source: PathBuf,
        executable: bool,
        size: u64,
    },
    Symlink {
        target: Vec<u8>,
    },
}

/// Packs the trees into `<output>/<name>-<version>.tar.gz`. The trees are only
/// read.
pub fn pack(options: &Options) -> Result<Packed, Error> {
    check_word("name", &options.name)?;
    check_word("version", &options.version)?;
    if options.trees.is_empty() {
        return Err(Error::new("at least one tree is required"));
    }
    let mut trees = Vec::new();
    for tree in &options.trees {
        let real = fs::canonicalize(tree).map_err(io_error(tree.display()))?;
        if !real.is_dir() {
            return Err(Error::new(format!("{} is not a directory", real.display())));
        }
        let base = real
            .file_name()
            .ok_or_else(|| Error::new(format!("{} has no directory name", real.display())))?
            .to_owned();
        if trees.iter().any(|(_, other): &(PathBuf, _)| other == &base) {
            return Err(Error::new(format!(
                "two trees are both named {}",
                base.to_string_lossy()
            )));
        }
        trees.push((real, base));
    }
    // Decided before anything is created, so a refused output leaves no trace.
    let output = resolve(&options.output)?;
    if let Some((tree, _)) = trees.iter().find(|(tree, _)| output.starts_with(tree)) {
        return Err(Error::new(format!(
            "the output directory {} is inside the tree {}; nothing is written there",
            output.display(),
            tree.display()
        )));
    }
    fs::create_dir_all(&output).map_err(io_error(output.display()))?;

    let top = format!("{}-{}", options.name, options.version);
    let mut entries: BTreeMap<Vec<u8>, Entry> = BTreeMap::new();
    add_dir(&mut entries, top.as_bytes())?;
    let mut stored = 0usize;
    for (tree, base) in &trees {
        let root = [top.as_bytes(), b"/", base.as_bytes()].concat();
        add_dir(&mut entries, &root)?;
        for relative in git::list_files(tree)? {
            let source = git::join(tree, &relative);
            let meta = match fs::symlink_metadata(&source) {
                Ok(meta) => meta,
                // Listed by git but deleted from the working tree.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_error(source.display())(e)),
            };
            let entry = if meta.file_type().is_symlink() {
                let target = fs::read_link(&source).map_err(io_error(source.display()))?;
                Entry::Symlink {
                    target: target.as_os_str().as_bytes().to_vec(),
                }
            } else if meta.is_file() {
                Entry::File {
                    source,
                    executable: meta.permissions().mode() & 0o111 != 0,
                    size: meta.len(),
                }
            } else {
                // Directories (submodules) and special files are not sources.
                continue;
            };
            let path = [&root[..], b"/", &relative[..]].concat();
            let parent_end = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
            let mut dir = &path[..parent_end];
            let mut missing = Vec::new();
            while dir.len() > root.len() {
                missing.push(dir);
                let end = dir.iter().rposition(|&b| b == b'/').unwrap_or(0);
                dir = &dir[..end];
            }
            for dir in missing {
                add_dir(&mut entries, dir)?;
            }
            if entries.insert(path.clone(), entry).is_some() {
                return Err(Error::new(format!(
                    "{} is listed twice",
                    String::from_utf8_lossy(&path)
                )));
            }
            stored += 1;
        }
    }

    let (mtime, mtime_source) = match options.source_date_epoch {
        Some(epoch) => (epoch, MtimeSource::Environment),
        None => match trees
            .iter()
            .filter_map(|(tree, _)| git::commit_time(tree))
            .max()
        {
            Some(time) => (time, MtimeSource::Commit),
            None => (FALLBACK_MTIME, MtimeSource::Fallback),
        },
    };

    let file_name = format!("{top}.tar.gz");
    let target = output.join(&file_name);
    let temporary = output.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let result = write_archive(&temporary, &entries, mtime);
    let digest = match result {
        Ok(digest) => digest,
        Err(e) => {
            let _ = fs::remove_file(&temporary);
            return Err(e);
        }
    };
    fs::rename(&temporary, &target).map_err(io_error(target.display()))?;
    Ok(Packed {
        path: target,
        sha256: sha256::hex(&digest),
        entries: stored,
        mtime,
        mtime_source,
    })
}

/// The absolute path of `path` with symbolic links in its existing part
/// resolved, whether or not it exists yet.
fn resolve(path: &Path) -> Result<PathBuf, Error> {
    let absolute = std::path::absolute(path).map_err(io_error(path.display()))?;
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    while !existing.exists() {
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name.to_owned());
                existing = parent;
            }
            _ => break,
        }
    }
    let mut resolved = fs::canonicalize(existing).map_err(io_error(existing.display()))?;
    for name in missing.iter().rev() {
        if name == ".." {
            return Err(Error::new(format!(
                "{} goes through a directory that does not exist",
                path.display()
            )));
        }
        resolved.push(name);
    }
    Ok(resolved)
}

/// Names end up in a file name: letters, digits and `._+-` only.
fn check_word(what: &str, value: &str) -> Result<(), Error> {
    let fine = !value.is_empty()
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'));
    if fine {
        Ok(())
    } else {
        Err(Error::new(format!(
            "invalid {what} '{value}': use letters, digits and . _ + - only"
        )))
    }
}

fn add_dir(entries: &mut BTreeMap<Vec<u8>, Entry>, path: &[u8]) -> Result<(), Error> {
    match entries.entry(path.to_vec()) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(Entry::Dir);
            Ok(())
        }
        std::collections::btree_map::Entry::Occupied(slot) => match slot.get() {
            Entry::Dir => Ok(()),
            _ => Err(Error::new(format!(
                "{} is both a file and a directory",
                String::from_utf8_lossy(path)
            ))),
        },
    }
}

/// Hashes everything written through it.
struct HashWriter<W: Write> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(data)?;
        self.hasher.update(&data[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn write_archive(
    path: &Path,
    entries: &BTreeMap<Vec<u8>, Entry>,
    mtime: u64,
) -> Result<[u8; 32], Error> {
    let file = File::create(path).map_err(io_error(path.display()))?;
    let hashing = HashWriter {
        inner: BufWriter::new(file),
        hasher: Sha256::new(),
    };
    // mtime 0 and no file name: nothing in the header depends on the run.
    let gzip = GzBuilder::new()
        .mtime(0)
        .operating_system(GZIP_OS_UNIX)
        .write(hashing, Compression::best());
    let mut archive = tar::Writer::new(gzip, mtime).map_err(io_error("tar"))?;
    for (name, entry) in entries {
        let written = match entry {
            Entry::Dir => archive.add_dir(name),
            Entry::Symlink { target } => archive.add_symlink(name, target),
            Entry::File {
                source,
                executable,
                size,
            } => File::open(source)
                .and_then(|mut file| archive.add_file(name, *executable, *size, &mut file))
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", source.display()))),
        };
        written.map_err(|e| Error::new(format!("{}: {e}", String::from_utf8_lossy(name))))?;
    }
    let gzip = archive.finish().map_err(io_error("tar"))?;
    let mut hashing = gzip.finish().map_err(io_error(path.display()))?;
    hashing.flush().map_err(io_error(path.display()))?;
    Ok(hashing.hasher.finish())
}
