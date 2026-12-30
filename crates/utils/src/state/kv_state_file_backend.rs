// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Errors are `std::io::Error`; stream failures are reported as EIO. The
// temporary file is created with mode 0600 and then restricted explicitly. The
// random temporary name comes from std's `RandomState`. `close()` is checked
// through `libc::close`.

use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, IntoRawFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::kv_state_file::{IKvStateFileBackend, KvStateFileSync};
use crate::impl_castable;
use crate::memory::{Object, Up, make_unique};
use crate::upcast;
use crate::utils::ScopeGuard;

fn io_error() -> io::Error {
    io::Error::from_raw_os_error(libc::EIO)
}

fn write_all(stream: &mut File, mut contents: &[u8]) -> io::Result<()> {
    while !contents.is_empty() {
        let count = contents.len().min(64 * 1024);
        if stream.write_all(&contents[..count]).is_err() {
            return Err(io_error());
        }
        contents = &contents[count..];
    }
    Ok(())
}

fn fsync(fd: RawFd) -> io::Result<()> {
    // SAFETY: fsync takes any descriptor value and reports failure through errno.
    if unsafe { libc::fsync(fd) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct KvStateFileBackend {
    path: Result<PathBuf, i32>,
    sync: KvStateFileSync,
}

impl KvStateFileBackend {
    fn new(path: PathBuf, sync: Option<KvStateFileSync>) -> Self {
        Self {
            path: std::path::absolute(&path)
                .map_err(|error| error.raw_os_error().unwrap_or(libc::EIO)),
            sync: sync.unwrap_or_else(|| Rc::new(fsync)),
        }
    }

    fn path(&self) -> io::Result<&Path> {
        match &self.path {
            Ok(path) => Ok(path),
            Err(errno) => Err(io::Error::from_raw_os_error(*errno)),
        }
    }

    fn synchronize(&self, fd: RawFd) -> io::Result<()> {
        loop {
            match (self.sync)(fd) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }
}

impl IKvStateFileBackend for KvStateFileBackend {
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let path = self.path()?;

        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            return Err(io::Error::from_raw_os_error(if metadata.is_dir() {
                libc::EISDIR
            } else {
                libc::EOPNOTSUPP
            }));
        }

        let Ok(mut stream) = File::open(path) else {
            return Err(io_error());
        };

        let mut contents = Vec::new();
        if stream.read_to_end(&mut contents).is_err() {
            return Err(io_error());
        }
        Ok(Some(contents))
    }

    fn write(&self, contents: &[u8]) -> io::Result<()> {
        let path = self.path()?;
        let parent_path = path.parent().unwrap_or(path);

        let parent_status = fs::metadata(parent_path)?;
        if !parent_status.is_dir() {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }

        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(parent_path)?;

        let hasher = RandomState::new();
        let (first, second) = (hasher.build_hasher().finish() as u32, {
            let mut h = hasher.build_hasher();
            h.write_u8(1);
            h.finish() as u32
        });
        let directory = parent_path.join(format!(".hyperwm-kvstate-{first:08x}{second:08x}"));
        let temporary = directory.join("state");
        let pending = Rc::new(Cell::new(false));
        let (cleanup_pending, cleanup_directory) = (pending.clone(), directory.clone());
        let _cleanup = ScopeGuard::new(move || {
            if cleanup_pending.get() {
                let _ = fs::remove_dir_all(&cleanup_directory);
            }
        });

        fs::create_dir(&directory)?;
        pending.set(true);

        // Prevent readers from opening the file before its permissions have been restricted.
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;

        let Ok(mut stream) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        else {
            return Err(io_error());
        };

        // Restrict the new file before writing any contents.
        stream.set_permissions(fs::Permissions::from_mode(0o600))?;
        write_all(&mut stream, contents)?;

        if stream.flush().is_err() {
            return Err(io_error());
        }
        self.synchronize(stream.as_raw_fd())?;

        // SAFETY: `into_raw_fd` releases ownership, so this is the only close.
        if unsafe { libc::close(stream.into_raw_fd()) } < 0 {
            return Err(io_error());
        }
        fs::rename(&temporary, path)?;

        // The replacement is already visible; a sync failure cannot roll it back.
        self.synchronize(parent.as_raw_fd())
    }
}

impl Object for KvStateFileBackend {}
impl_castable!(KvStateFileBackend: dyn IKvStateFileBackend);

/// The optional sync callback replaces fsync for tests.
pub fn make_kv_state_file_backend(
    path: PathBuf,
    sync: Option<KvStateFileSync>,
) -> Up<dyn IKvStateFileBackend> {
    let backend = make_unique(KvStateFileBackend::new(path, sync));
    upcast!(backend, dyn IKvStateFileBackend)
}
