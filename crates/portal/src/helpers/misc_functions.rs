// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// Notifications go through HyperWM's `hyperctl notify`.
// Shared memory files are memfds; the read-only twin is reopened through /proc/self/fd and the writable one loses its permission bits.
// The environment is read through helpers::environment (a thread may carry its own variables).

use std::os::fd::{AsFd, OwnedFd};

use hyperwm_utils::os::process::Process;
use rustix::fs::{Access, MemfdFlags, Mode, OFlags};

use crate::helpers::environment;

/// Runs `cmd` with `/bin/sh -c` and returns its stdout,
/// or "error" when it cannot run.
pub fn exec_and_get(cmd: &str) -> String {
    // Standard error is not captured.
    let mut proc = Process::new("/bin/sh", ["-c", cmd]);
    environment::apply_to(&mut proc);

    if !proc.run_sync() {
        return "error".to_owned();
    }

    proc.std_out().into_owned()
}

/// Shows a notification through `hyperctl notify`.
pub fn send_notification(icon: &str, time_ms: f32, color: &str, message: &str) {
    // argv, never /bin/sh -c: `message` can carry untrusted text (e.g. an app_id) a shell would expand
    let time = format!("{time_ms}");
    let mut proc = Process::new("hyperctl", ["notify", icon, time.as_str(), color, message]);
    environment::apply_to(&mut proc);
    proc.run_async();
}

/// Whether `exec` is an existing path, or a file in a directory of `PATH`.
pub fn in_shell_path(exec: &str) -> bool {
    if exec.starts_with('/') || exec.starts_with("./") || exec.starts_with("../") {
        return std::path::Path::new(exec).exists();
    }

    // we are relative to our PATH
    let Some(path) = environment::get_env("PATH") else {
        return false;
    };

    // collect paths
    let mut paths: Vec<&str> = Vec::new();
    let mut next_begin = 0usize;
    for (i, c) in path.char_indices() {
        if c == ':' {
            paths.push(&path[next_begin..i]);
            next_begin = i + 1;
        }
    }

    if next_begin < path.len() {
        paths.push(&path[next_begin..]);
    }

    paths
        .iter()
        .any(|p| rustix::fs::access(format!("{p}/{exec}"), Access::EXEC_OK).is_ok())
}

fn create_memfd() -> Option<OwnedFd> {
    rustix::fs::memfd_create(
        "hyperwm-portal-shm",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )
    .ok()
}

fn truncate(fd: &OwnedFd, len: u64) -> bool {
    loop {
        match rustix::fs::ftruncate(fd, len) {
            Ok(()) => return true,
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return false,
        }
    }
}

/// An anonymous file of `len` bytes.
pub fn allocate_shm_file(len: usize) -> Option<OwnedFd> {
    let fd = create_memfd()?;

    if !truncate(&fd, len as u64) {
        return None;
    }

    Some(fd)
}

/// Allocates one file as a writable and a read-only descriptor; the writable one cannot be reopened writable.
pub fn allocate_shm_file_pair(size: usize) -> Option<(OwnedFd, OwnedFd)> {
    let fd = create_memfd()?;

    // CLOEXEC is set on both descriptors.
    let ro_fd = reopen_read_only(&fd)?;

    // Make sure the file cannot be re-opened in read-write mode (e.g. via
    // "/proc/self/fd/" on Linux)
    if rustix::fs::fchmod(&fd, Mode::empty()).is_err() {
        return None;
    }

    if !truncate(&fd, size as u64) {
        return None;
    }

    Some((fd, ro_fd))
}

fn reopen_read_only(fd: &OwnedFd) -> Option<OwnedFd> {
    use std::os::fd::AsRawFd;
    let path = format!("/proc/self/fd/{}", fd.as_fd().as_raw_fd());
    rustix::fs::open(path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn shell_path_lookup_follows_path_entries() {
        // Unit tests have no CARGO_TARGET_TMPDIR: the crate's target directory.
        let dir = std::path::Path::new(env!("OUT_DIR"))
            .join(format!("portal-misc-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("fake-tool");
        std::fs::write(&exe, b"").unwrap();
        let mut vars = HashMap::new();
        vars.insert(
            "PATH".to_owned(),
            Some(format!("/nonexistent-dir:{}", dir.display())),
        );
        environment::set_overrides(vars);
        // Not executable yet.
        assert!(!in_shell_path("fake-tool"));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(in_shell_path("fake-tool"));
        assert!(!in_shell_path("missing-tool"));
        // Absolute and relative paths only check existence.
        assert!(in_shell_path(exe.to_str().unwrap()));
        assert!(!in_shell_path("/nonexistent-dir/fake-tool"));
        environment::set_overrides(HashMap::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_path_means_nothing_is_found() {
        let mut vars = HashMap::new();
        vars.insert("PATH".to_owned(), None);
        environment::set_overrides(vars);
        assert!(!in_shell_path("sh"));
        environment::set_overrides(HashMap::new());
    }

    #[test]
    fn exec_and_get_returns_stdout_only() {
        assert_eq!(exec_and_get("echo out; echo err 1>&2"), "out\n");
    }

    #[test]
    fn shm_files_have_their_size() {
        let fd = allocate_shm_file(4096).unwrap();
        assert_eq!(rustix::fs::fstat(&fd).unwrap().st_size, 4096);
    }

    #[test]
    fn shm_file_pair_is_one_file_and_cannot_be_reopened_writable() {
        let (rw, ro) = allocate_shm_file_pair(64).unwrap();
        let a = rustix::fs::fstat(&rw).unwrap();
        let b = rustix::fs::fstat(&ro).unwrap();
        assert_eq!(a.st_ino, b.st_ino);
        assert_eq!(b.st_size, 64);
        assert_eq!(a.st_mode & 0o777, 0);
        // The read-only descriptor refuses writes.
        assert!(rustix::io::write(&ro, b"x").is_err());
        assert_eq!(rustix::io::write(&rw, b"x").unwrap(), 1);
    }
}
