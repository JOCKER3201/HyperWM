// HyperWM (vulkan-core).

//! The persistent pipeline cache.
//!
//! The file holds exactly what `vkGetPipelineCacheData` returned. That data
//! starts with a `VkPipelineCacheHeaderVersionOne` (Vulkan specification,
//! "Pipeline Cache"): the header length, the header version, the vendor and
//! device ids and the `pipelineCacheUUID` of the device and driver that
//! wrote it, all little endian. A file whose header does not match the
//! device (another GPU, a driver update) is ignored and the cache starts
//! empty; the next save replaces it. A [`crate::Context`] with a cache path
//! saves when its last clone is dropped ([`crate::Context::save_pipeline_cache`]
//! saves at once). Saving writes a temporary file next to the cache and
//! renames it, so a crash never leaves a torn cache.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// `VK_PIPELINE_CACHE_HEADER_VERSION_ONE`.
pub const HEADER_VERSION_ONE: u32 = 1;
/// The size of `VkPipelineCacheHeaderVersionOne`.
pub const HEADER_VERSION_ONE_SIZE: usize = 32;

/// The file name of the default cache.
pub const DEFAULT_FILE_NAME: &str = "pipeline-cache.bin";

/// The default pipeline cache file:
/// `$XDG_CACHE_HOME/hyperwm/pipeline-cache.bin` (`$HOME/.cache/...` when
/// `XDG_CACHE_HOME` is unset or relative); `None` without either variable.
pub fn default_pipeline_cache_path() -> Option<PathBuf> {
    pipeline_cache_path_from(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

/// [`default_pipeline_cache_path`] for given values of `XDG_CACHE_HOME` and
/// `HOME`.
pub fn pipeline_cache_path_from(
    xdg_cache_home: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let cache = xdg_cache_home
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|path| path.is_absolute())
                .map(|home| home.join(".cache"))
        })?;
    Some(cache.join("hyperwm").join(DEFAULT_FILE_NAME))
}

fn u32_le(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Whether `data` is a pipeline cache this device can use (the
/// `VkPipelineCacheHeaderVersionOne` fields match).
pub fn header_matches(data: &[u8], vendor_id: u32, device_id: u32, uuid: &[u8; 16]) -> bool {
    if data.len() < HEADER_VERSION_ONE_SIZE {
        return false;
    }
    let header_size = u32_le(data, 0) as usize;
    header_size >= HEADER_VERSION_ONE_SIZE
        && header_size <= data.len()
        && u32_le(data, 4) == HEADER_VERSION_ONE
        && u32_le(data, 8) == vendor_id
        && u32_le(data, 12) == device_id
        && data[16..32] == uuid[..]
}

/// Builds a `VkPipelineCacheHeaderVersionOne` (tests, and checks of driver
/// output).
pub fn header_version_one(
    vendor_id: u32,
    device_id: u32,
    uuid: &[u8; 16],
) -> [u8; HEADER_VERSION_ONE_SIZE] {
    let mut header = [0u8; HEADER_VERSION_ONE_SIZE];
    header[0..4].copy_from_slice(&(HEADER_VERSION_ONE_SIZE as u32).to_le_bytes());
    header[4..8].copy_from_slice(&HEADER_VERSION_ONE.to_le_bytes());
    header[8..12].copy_from_slice(&vendor_id.to_le_bytes());
    header[12..16].copy_from_slice(&device_id.to_le_bytes());
    header[16..32].copy_from_slice(uuid);
    header
}

/// Reads a cache file; `None` when it is missing or unreadable.
pub fn read_cache_file(path: &Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(data) => Some(data),
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                crate::context::log(
                    crate::context::LogLevel::Warning,
                    &format!(
                        "vulkan: cannot read the pipeline cache {}: {e}",
                        path.display()
                    ),
                );
            }
            None
        }
    }
}

/// The temporary file a save of `path` writes before the rename: unique per
/// process and per save, so that concurrent saves (two threads saving one
/// context, a context dropped while another thread saves) never share it.
fn temporary_path(path: &Path) -> PathBuf {
    static SAVES: AtomicU64 = AtomicU64::new(0);
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    PathBuf::from(temporary)
}

/// Writes `data` to `path` atomically (temporary file in the same directory,
/// then rename), creating the directory.
pub fn write_cache_file(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = temporary_path(path);
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: [u8; 16] = *b"0123456789abcdef";

    #[test]
    fn header_layout_follows_the_specification() {
        let header = header_version_one(0x10de, 0x2b85, &UUID);
        assert_eq!(&header[0..4], &[32, 0, 0, 0]);
        assert_eq!(&header[4..8], &[1, 0, 0, 0]);
        assert_eq!(&header[8..12], &[0xde, 0x10, 0, 0]);
        assert_eq!(&header[12..16], &[0x85, 0x2b, 0, 0]);
        assert_eq!(&header[16..32], &UUID);
    }

    #[test]
    fn matching_header_is_accepted() {
        let mut data = header_version_one(0x1002, 0x744c, &UUID).to_vec();
        assert!(header_matches(&data, 0x1002, 0x744c, &UUID));
        data.extend_from_slice(&[9; 100]);
        assert!(header_matches(&data, 0x1002, 0x744c, &UUID));
    }

    #[test]
    fn foreign_or_damaged_headers_are_rejected() {
        let data = header_version_one(0x1002, 0x744c, &UUID);
        assert!(!header_matches(&data, 0x10de, 0x744c, &UUID), "vendor");
        assert!(!header_matches(&data, 0x1002, 0x7480, &UUID), "device");
        let mut other = UUID;
        other[15] ^= 1;
        assert!(!header_matches(&data, 0x1002, 0x744c, &other), "uuid");
        assert!(!header_matches(&data[..31], 0x1002, 0x744c, &UUID), "short");
        assert!(!header_matches(&[], 0x1002, 0x744c, &UUID), "empty");

        let mut version = data;
        version[4] = 2;
        assert!(!header_matches(&version, 0x1002, 0x744c, &UUID), "version");
        let mut size = data;
        size[0] = 16;
        assert!(
            !header_matches(&size, 0x1002, 0x744c, &UUID),
            "header size below the structure"
        );
        let mut size = data;
        size[0] = 64;
        assert!(
            !header_matches(&size, 0x1002, 0x744c, &UUID),
            "header size beyond the data"
        );
    }

    #[test]
    fn temporary_files_are_unique_per_save() {
        let path = Path::new("/cache/hyperwm/pipeline-cache.bin");
        let first = temporary_path(path);
        let second = temporary_path(path);
        assert_ne!(first, second, "two saves never share a temporary file");
        for temporary in [&first, &second] {
            assert_eq!(
                temporary.parent(),
                path.parent(),
                "the rename stays in one directory"
            );
            let name = temporary.file_name().unwrap().to_str().unwrap();
            assert!(
                name.starts_with(&format!("pipeline-cache.bin.tmp-{}-", std::process::id())),
                "{name}"
            );
        }
    }

    #[test]
    fn default_path_follows_the_xdg_rules() {
        let xdg = Some(PathBuf::from("/cache"));
        let home = Some(PathBuf::from("/home/someone"));
        assert_eq!(
            pipeline_cache_path_from(xdg.clone(), home.clone()),
            Some(PathBuf::from("/cache/hyperwm/pipeline-cache.bin"))
        );
        assert_eq!(
            pipeline_cache_path_from(Some(PathBuf::from("relative")), home.clone()),
            Some(PathBuf::from(
                "/home/someone/.cache/hyperwm/pipeline-cache.bin"
            ))
        );
        assert_eq!(
            pipeline_cache_path_from(None, home),
            Some(PathBuf::from(
                "/home/someone/.cache/hyperwm/pipeline-cache.bin"
            ))
        );
        assert_eq!(
            pipeline_cache_path_from(None, Some(PathBuf::from("relative"))),
            None
        );
        assert_eq!(pipeline_cache_path_from(None, None), None);
    }
}
