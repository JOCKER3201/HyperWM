// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `ProcLockFlags`, `ProcLockObtainingError` and `ProcLockData` are module level
// types (`properties` is the property map). The constructor takes owned
// arguments. The per-process random seed is the one of std's `RandomState`. The
// lock file's text is read as lossy UTF-8.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::semaphore::Semaphore;
use crate::string::str_to_number;

const LOCK_SUBDIR: &str = ".hyperwm-locks";

/// Additional lock flags for obtaining the lock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ProcLockFlags {
    NoFlags,

    // This session MUST NOT match any other existing lock
    Exclusive,
}

/// `operator&` of the flags.
fn flags_and(lhs: ProcLockFlags, rhs: ProcLockFlags) -> bool {
    ((lhs as u8) & (rhs as u8)) != 0
}

/// Attempt to obtain the lock. If EXCLUSIVE is set, this will return an error if another
/// running lock matches this lock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ProcLockObtainingError {
    Unknown,
    // lock aleady exists
    AlreadyTaken,
    // XDG_RUNTIME_DIR is unset
    NoEnvironment,
    // an instance is already running, and we are in exclusive
    AlreadyRunning,
    // permissions insufficient to create locks
    PermissionsInsufficient,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcLockData {
    pub instance: String,
    pub pid: i32,
    pub properties: HashMap<String, String>,
}

impl Default for ProcLockData {
    fn default() -> Self {
        Self {
            instance: String::new(),
            pid: -1,
            properties: HashMap::new(),
        }
    }
}

fn process_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }

    // SAFETY: signal 0 only checks that the process exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }

    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EPERM) => true,
        Some(libc::ESRCH) => false,
        _ => false,
    }
}

fn random_number() -> u32 {
    RandomState::new().build_hasher().finish() as u32
}

fn get_locks_dir() -> Option<PathBuf> {
    let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    if xdg_runtime_dir.is_empty() {
        return None;
    }

    Some(Path::new(&xdg_runtime_dir).join(LOCK_SUBDIR))
}

fn write_lock_file(
    instance: &str,
    props: &HashMap<String, String>,
) -> Result<PathBuf, ProcLockObtainingError> {
    let Some(locks_dir) = get_locks_dir() else {
        return Err(ProcLockObtainingError::NoEnvironment);
    };

    if !locks_dir.try_exists().unwrap_or(false) && std::fs::create_dir_all(&locks_dir).is_err() {
        return Err(ProcLockObtainingError::PermissionsInsufficient);
    }

    if !locks_dir.try_exists().unwrap_or(false) {
        return Err(ProcLockObtainingError::PermissionsInsufficient);
    }

    let pid = std::process::id() as i32;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let lockfile_name = format!(".lock-{pid}-{millis}-{}", random_number());

    let lock_file_path = locks_dir.join(lockfile_name);
    let Ok(mut ofs) = std::fs::File::create(&lock_file_path) else {
        return Err(ProcLockObtainingError::PermissionsInsufficient);
    };

    let mut write_all = || -> std::io::Result<()> {
        writeln!(ofs, "pid={pid}")?;
        writeln!(ofs, "instance={instance}")?;
        for (k, v) in props {
            writeln!(ofs, "{k}={v}")?;
        }
        ofs.flush()
    };

    if write_all().is_err() {
        let _ = std::fs::remove_file(&lock_file_path);
        return Err(ProcLockObtainingError::PermissionsInsufficient);
    }

    Ok(lock_file_path)
}

fn read_lock_file(path: &Path, instance: Option<&str>) -> Option<ProcLockData> {
    let mut data = ProcLockData::default();

    let content = std::fs::read(path).ok()?;
    let content = String::from_utf8_lossy(&content);

    // `std::getline`: the text after the last '\n' is a line if it is not empty
    let mut lines: Vec<&str> = content.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }

    for line in lines {
        if let Some(pid_str) = line.strip_prefix("pid=") {
            let pid = str_to_number::<i32>(pid_str).ok()?;
            data.pid = pid;

            if !process_alive(pid) {
                let _ = std::fs::remove_file(path);
                return None;
            }

            continue;
        }

        if let Some(ins) = line.strip_prefix("instance=") {
            if instance.is_some_and(|i| ins != i) {
                return None;
            }
            data.instance = ins.to_string();
            continue;
        }

        let Some(equals_pos) = line.find('=') else {
            continue;
        };

        let k = line[..equals_pos].to_string();
        let v = line[equals_pos + 1..].to_string();

        data.properties.entry(k).or_insert(v);
    }

    if data.instance.is_empty() || data.pid <= 0 {
        return None;
    }

    if instance.is_some_and(|i| data.instance != i) {
        return None;
    }

    Some(data)
}

fn enumerate_internal(inst: &str) -> Vec<ProcLockData> {
    let mut result = Vec::new();

    let Some(locks_dir) = get_locks_dir() else {
        return result;
    };

    let Ok(dir) = std::fs::read_dir(&locks_dir) else {
        return result;
    };

    for f in dir.flatten() {
        let path = f.path();
        if !path.is_file() {
            continue;
        }

        let Some(res) = read_lock_file(&path, Some(inst)) else {
            continue;
        };

        result.push(res);
    }

    result
}

/// A process lock allows an app to control single-instance, or discovery, based on the filesystem,
/// which means it does not rely on any session / system bus.
/// Locks operate on PIDs, namespaces and additional properties. Namespaces define what app we are.
/// Additional properties can be e.g. WAYLAND_DISPLAY to not enforce single-instance across display servers.
/// For example, a wallpaper daemon might refuse to spawn another instance, but should still be able to on
/// another WAYLAND_DISPLAY.
///
/// Releasing this lock (dropping it) will release the lock!
pub struct ProcLock {
    instance_name: String,
    properties: HashMap<String, String>,
    lock_path: PathBuf,
    owner_pid: i32,
}

impl ProcLock {
    pub fn new(instance_name: String, properties: HashMap<String, String>) -> Self {
        Self {
            instance_name,
            properties,
            lock_path: PathBuf::new(),
            owner_pid: -1,
        }
    }

    /// Attempt to obtain the lock. If EXCLUSIVE is set, this will return an error if another
    /// running lock matches this lock.
    pub fn obtain(&mut self, flags: ProcLockFlags) -> Result<(), ProcLockObtainingError> {
        let _sem = Semaphore::new("hyperwm_ProcLock");

        if !self.lock_path.as_os_str().is_empty() {
            return Err(ProcLockObtainingError::AlreadyTaken);
        }

        // WRITE_OR_ERR()
        let write_or_err = |this: &mut Self| -> Result<(), ProcLockObtainingError> {
            let r = write_lock_file(&this.instance_name, &this.properties)?;
            this.lock_path = r;
            this.owner_pid = std::process::id() as i32;
            Ok(())
        };

        if flags == ProcLockFlags::NoFlags {
            return write_or_err(self);
        }

        if flags_and(flags, ProcLockFlags::Exclusive) {
            let enumerated = enumerate_internal(&self.instance_name);

            if !enumerated.is_empty() {
                for e in &enumerated {
                    let mut properties_differ = false;
                    for (k, v) in &self.properties {
                        if !e
                            .properties
                            .iter()
                            .any(|property| property.0 == k && property.1 == v)
                        {
                            properties_differ = true;
                            break;
                        }
                    }

                    if !properties_differ {
                        return Err(ProcLockObtainingError::AlreadyRunning);
                    }
                }
            }
        }

        write_or_err(self)
    }

    /// Enumerate running locks of the same instance. This function also cleans up stale locks
    /// which might have been left by crashed applications (stale PID)
    pub fn enumerate(&self) -> Vec<ProcLockData> {
        let _sem = Semaphore::new("hyperwm_ProcLock");
        enumerate_internal(&self.instance_name)
    }

    fn release_lock(&self) {
        if self.lock_path.as_os_str().is_empty() || self.owner_pid != std::process::id() as i32 {
            return;
        }

        let _sem = Semaphore::new("hyperwm_ProcLock");

        //
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

impl Drop for ProcLock {
    fn drop(&mut self) {
        self.release_lock();
    }
}
