// The state store of HyperTK apps
// (docs/BACKGROUND.md sections 3.7 and 4): the latest state of each app
// instance, kept outside the app's process, keyed by app id and instance
// token, in `$XDG_RUNTIME_DIR/hyperde/app-state/` (cleared when the session
// ends) and, for apps that ask, in `$XDG_STATE_HOME/hyperde/app-state/`
// (kept across reboots, as Android's persistable state).
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! Saved states.

use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The largest state an app may push (a state is the interface's state,
/// not the app's data; docs/BACKGROUND.md section 2.2 "Resume").
pub const MAX_STATE: usize = 8 << 20;

/// Whether a name is safe as a path component: 1 to 255 bytes of
/// `[A-Za-z0-9._-]`, not starting with a dot.
pub fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A new instance token: 128 bits from the standard library's randomly
/// keyed hasher, mixed with the time and a counter, in hex.
pub fn new_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let state = std::collections::hash_map::RandomState::new();
    let mut words = [0u64; 2];
    for (i, word) in words.iter_mut().enumerate() {
        let mut hasher = state.build_hasher();
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.write_usize(i);
        hasher.write_u128(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        hasher.write_u32(std::process::id());
        *word = hasher.finish();
    }
    format!("{:016x}{:016x}", words[0], words[1])
}

/// The store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateStore {
    runtime: PathBuf,
    persistent: PathBuf,
}

impl StateStore {
    /// The store below the session's runtime directory and state home.
    pub fn new(runtime_dir: &Path, state_home: &Path) -> StateStore {
        StateStore {
            runtime: runtime_dir.join("hyperde/app-state"),
            persistent: state_home.join("hyperde/app-state"),
        }
    }

    /// The session's directory.
    pub fn runtime_dir(&self) -> &Path {
        &self.runtime
    }

    /// The directory kept across reboots.
    pub fn persistent_dir(&self) -> &Path {
        &self.persistent
    }

    fn file(dir: &Path, app_id: &str, instance: &str) -> io::Result<PathBuf> {
        if !valid_component(app_id) || !valid_component(instance) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid app id or instance token",
            ));
        }
        Ok(dir.join(app_id).join(instance))
    }

    /// Stores the newest state (written to a temporary file and renamed, so
    /// a crash leaves the previous state). With `persist` it is also kept
    /// across reboots; without, a persistent copy is removed.
    pub fn put(&self, app_id: &str, instance: &str, state: &[u8], persist: bool) -> io::Result<()> {
        if state.len() > MAX_STATE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "state too large",
            ));
        }
        write_atomic(
            &self.runtime,
            &Self::file(&self.runtime, app_id, instance)?,
            state,
        )?;
        let persistent = Self::file(&self.persistent, app_id, instance)?;
        if persist {
            write_atomic(&self.persistent, &persistent, state)?;
        } else if persistent.exists() {
            fs::remove_file(&persistent)?;
        }
        Ok(())
    }

    /// The stored state (the session's first, then the persistent one).
    pub fn get(&self, app_id: &str, instance: &str) -> Option<Vec<u8>> {
        [&self.runtime, &self.persistent]
            .into_iter()
            .find_map(|dir| fs::read(Self::file(dir, app_id, instance).ok()?).ok())
    }

    /// Whether a state is stored.
    pub fn has(&self, app_id: &str, instance: &str) -> bool {
        [&self.runtime, &self.persistent]
            .into_iter()
            .any(|dir| Self::file(dir, app_id, instance).is_ok_and(|p| p.is_file()))
    }

    /// Forgets an instance's state (both copies).
    pub fn remove(&self, app_id: &str, instance: &str) {
        for dir in [&self.runtime, &self.persistent] {
            if let Ok(path) = Self::file(dir, app_id, instance) {
                let _ = fs::remove_file(path);
                // Only an empty directory goes.
                let _ = fs::remove_dir(dir.join(app_id));
            }
        }
    }

    /// The newest persistent instance of an app (after a reboot, starting
    /// the app passes this token).
    pub fn latest_persistent(&self, app_id: &str) -> Option<String> {
        if !valid_component(app_id) {
            return None;
        }
        fs::read_dir(self.persistent.join(app_id))
            .ok()?
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_owned();
                (valid_component(&name) && !name.ends_with(".tmp"))
                    .then(|| Some((e.metadata().ok()?.modified().ok()?, name)))?
            })
            .max()
            .map(|(_, name)| name)
    }

    /// Clears the session's states (the session ended).
    pub fn clear_session(&self) {
        let _ = fs::remove_dir_all(&self.runtime);
    }
}

/// Writes `path` below the store directory `root` through a temporary file.
///
/// A state holds what an app showed (the text of an open document, its
/// place in it), so only the user may read it: the store's directories are
/// 0700 (made so, or narrowed when an older run left them wider) and the
/// files 0600, also in `$XDG_STATE_HOME`, which other users may be able to
/// list. The temporary file's name starts with a dot, so that it is never
/// the name of an instance ([`valid_component`]).
fn write_atomic(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    for private in [root, dir] {
        if fs::metadata(private)?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(private, fs::Permissions::from_mode(0o700))?;
        }
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
        .to_string_lossy();
    let tmp = dir.join(format!(".{name}.tmp"));
    // A temporary file a crash left behind may have other permissions.
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(data)?;
        file.sync_data()?;
    }
    fs::rename(&tmp, path)
}
