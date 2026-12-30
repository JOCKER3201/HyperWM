// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test support (unit compositor-on-lua): the private Lua
// configuration of the tests. Every environment has its own directories
// under the target's temporary directory: the configuration directory
// (HYPERDE_CONFIG_DIR), the packaged defaults (HYPERDE_DEFAULTS_DIR) and the
// state directory (HYPERDE_STATE_DIR). The variables are set in the test
// process while the environment lives, under a lock that serialises the
// environments of one test binary; HYPERWM_CONFIG, HYPERDE_SAFE_MODE and
// HYPERDE_MODE are removed then. Nothing here reads or writes the user's
// ~/.config, ~/.local/state or dconf database.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hyperwm_compositor::config::config_manager::{IConfigManager, init_config_manager, set_mgr};
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::supplementary::jeremy::jeremy;
use hyperwm_lua::hypertk_luaconf::paths::Program;
use hyperwm_lua::hypertk_luaconf::plan::Plan;
use hyperwm_lua::hypertk_luaconf::stage::Generation;
use hyperwm_lua::{LoadError, Loaded, Pending};
use hyperwm_utils::memory::{Pinned, Up};

static COUNTER: AtomicUsize = AtomicUsize::new(0);
static ENV_LOCK: Mutex<()> = Mutex::new(());

/// The variables an environment sets.
pub const CONFIG_DIR_ENV: &str = "HYPERDE_CONFIG_DIR";
pub const DEFAULTS_DIR_ENV: &str = "HYPERDE_DEFAULTS_DIR";
pub const STATE_DIR_ENV: &str = "HYPERDE_STATE_DIR";
/// The variables an environment removes while it lives.
pub const CLEARED_ENV: &[&str] = &["HYPERWM_CONFIG", "HYPERDE_SAFE_MODE", "HYPERDE_MODE"];

/// How long the helpers wait for a reload.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The packaged defaults of the repository (crates/config/data/defaults).
pub fn packaged_defaults() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/data/defaults/hyperwm.lua")
}

/// One private Lua configuration.
pub struct LuaEnv {
    /// The root of the environment's directories.
    pub root: PathBuf,
    /// `$CFG` (HYPERDE_CONFIG_DIR).
    pub config_dir: PathBuf,
    /// `$DEFAULTS` (HYPERDE_DEFAULTS_DIR).
    pub defaults_dir: PathBuf,
    /// `$STATE` (HYPERDE_STATE_DIR).
    pub state_dir: PathBuf,
    saved: std::cell::RefCell<Vec<(String, Option<std::ffi::OsString>)>>,
    _lock: MutexGuard<'static, ()>,
}

impl LuaEnv {
    /// A new environment whose packaged defaults are one comments-only
    /// `hyperwm.lua` (so that no default sets anything) and whose user
    /// files do not exist yet.
    pub fn new(tag: &str) -> LuaEnv {
        let env = Self::empty(tag);
        env.write_defaults("-- the test's packaged defaults\n");
        env
    }

    /// A new environment with the repository's packaged defaults
    /// (crates/config/data/defaults/hyperwm.lua).
    pub fn with_packaged_defaults(tag: &str) -> LuaEnv {
        let env = Self::empty(tag);
        let text = std::fs::read_to_string(packaged_defaults()).expect("the packaged defaults");
        env.write_defaults(&text);
        env
    }

    /// A new environment without any file, not even the packaged defaults.
    pub fn empty(tag: &str) -> LuaEnv {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "lua-env-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let config_dir = root.join("config");
        let defaults_dir = root.join("defaults");
        let state_dir = root.join("state");
        for d in [&config_dir, &defaults_dir, &state_dir] {
            std::fs::create_dir_all(d).expect("the environment's directories");
        }
        let mut saved = Vec::new();
        let names = [CONFIG_DIR_ENV, DEFAULTS_DIR_ENV, STATE_DIR_ENV]
            .into_iter()
            .chain(CLEARED_ENV.iter().copied());
        for name in names {
            saved.push((name.to_string(), std::env::var_os(name)));
        }
        // SAFETY: the variables are changed only under ENV_LOCK, which the
        // environment holds until it is dropped.
        unsafe {
            std::env::set_var(CONFIG_DIR_ENV, &config_dir);
            std::env::set_var(DEFAULTS_DIR_ENV, &defaults_dir);
            std::env::set_var(STATE_DIR_ENV, &state_dir);
            for name in CLEARED_ENV {
                std::env::remove_var(name);
            }
        }
        LuaEnv {
            root,
            config_dir,
            defaults_dir,
            state_dir,
            saved: std::cell::RefCell::new(saved),
            _lock: lock,
        }
    }

    /// Sets a variable while the environment lives (its value before is
    /// restored when the environment is dropped).
    pub fn set_var(&self, name: &str, value: impl AsRef<std::ffi::OsStr>) {
        self.save(name);
        // SAFETY: under ENV_LOCK (held by self).
        unsafe { std::env::set_var(name, value) };
    }

    /// Removes a variable while the environment lives (restored when the
    /// environment is dropped).
    pub fn remove_var(&self, name: &str) {
        self.save(name);
        // SAFETY: under ENV_LOCK (held by self).
        unsafe { std::env::remove_var(name) };
    }

    fn save(&self, name: &str) {
        let mut saved = self.saved.borrow_mut();
        if !saved.iter().any(|(n, _)| n == name) {
            saved.push((name.to_string(), std::env::var_os(name)));
        }
    }

    /// `$CFG/hyperwm.lua`.
    pub fn main_file(&self) -> PathBuf {
        self.config_dir.join("hyperwm.lua")
    }

    /// `$CFG/hyperwm.lua.d`.
    pub fn module_dir(&self) -> PathBuf {
        self.config_dir.join("hyperwm.lua.d")
    }

    /// `$CFG/hyperwm.lua.d/<name>`.
    pub fn module_file(&self, name: &str) -> PathBuf {
        self.module_dir().join(name)
    }

    /// Writes the user's main file.
    pub fn write_main(&self, code: &str) -> PathBuf {
        let path = self.main_file();
        write_file(&path, code);
        path
    }

    /// Writes a module of the user's `hyperwm.lua.d`.
    pub fn write_module(&self, name: &str, code: &str) -> PathBuf {
        let path = self.module_file(name);
        write_file(&path, code);
        path
    }

    /// Writes the packaged defaults' `hyperwm.lua`.
    pub fn write_defaults(&self, code: &str) -> PathBuf {
        let path = self.defaults_dir.join("hyperwm.lua");
        write_file(&path, code);
        path
    }

    /// Writes a module of the packaged defaults' `hyperwm.lua.d`.
    pub fn write_defaults_module(&self, name: &str, code: &str) -> PathBuf {
        let path = self.defaults_dir.join("hyperwm.lua.d").join(name);
        write_file(&path, code);
        path
    }

    /// Writes a file anywhere below the configuration directory (helpers in
    /// `hyperwm.lua.d/lib/`, explicit main files).
    pub fn write_config_file(&self, relative: &str, code: &str) -> PathBuf {
        let path = self.config_dir.join(relative);
        write_file(&path, code);
        path
    }

    /// Starts the configuration manager as the compositor does
    /// (`init_config_manager`, then `init`), with a fresh Lua engine of this
    /// thread.
    pub fn start(&self) -> Pinned<LuaConfigManager> {
        hyperwm_compositor::lua::reset_engine();
        hyperwm_compositor::config::supplementary::jeremy::jeremy::flush_cached_cfg_path();
        assert!(init_config_manager());
        let m = LuaConfigManager::current().expect("the manager");
        m.init();
        m
    }

    /// Calls the manager's watcher until it reloaded (or [`TIMEOUT`]);
    /// returns whether it did.
    pub fn wait_for_watcher_reload(&self, m: &LuaConfigManager) -> bool {
        let before = m.reload_count();
        wait_until(TIMEOUT, || {
            m.poll_watcher(Instant::now());
            m.reload_count() > before
        })
    }

    /// Calls the manager's watcher for `quiet` and returns whether it
    /// reloaded (a check that nothing reloads).
    pub fn watcher_reloads_within(&self, m: &LuaConfigManager, quiet: Duration) -> bool {
        let before = m.reload_count();
        let deadline = Instant::now() + quiet;
        while Instant::now() < deadline {
            m.poll_watcher(Instant::now());
            if m.reload_count() > before {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

/// The plan of the current environment's `hyperwm.lua` (what the manager
/// builds at a load).
pub fn plan() -> Plan {
    let locations = jeremy::locations().expect("the environment's locations");
    Plan::build(
        Program::HyperWm,
        &locations,
        jeremy::main_override().as_deref(),
    )
}

/// Evaluates and commits the planned files in the thread's engine without
/// the managers (the files' effects on the Lua state only: handlers, timers,
/// layouts, queued actions); `previous` is the generation it replaces.
pub fn load_engine(previous: Option<&Generation>) -> Result<Loaded, LoadError> {
    hyperwm_compositor::lua::engine().load(&plan(), previous)
}

/// Evaluates the planned files in the thread's engine and leaves the
/// generation pending (the live state is untouched until it is committed or
/// dropped).
pub fn evaluate_engine(previous: Option<&Generation>) -> Result<Pending, LoadError> {
    hyperwm_compositor::lua::engine().evaluate(&plan(), previous)
}

/// Stops the manager of this thread and drops its Lua engine.
pub fn stop_manager() {
    set_mgr(Up::null());
    hyperwm_compositor::lua::reset_engine();
}

/// The errors of the current manager as `hyperctl configerrors` lists them.
pub fn config_errors() -> Vec<String> {
    hyperwm_compositor::config::config_manager::mgr()
        .map(|m| {
            m.get_errors()
                .lines()
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Writes a file (and its directory).
pub fn write_file(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).expect("the file's directory");
    }
    std::fs::write(path, text).expect("the file");
}

/// Calls `f` until it is true or `timeout` passes.
pub fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if f() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Drop for LuaEnv {
    fn drop(&mut self) {
        // SAFETY: still under ENV_LOCK (released after this body).
        unsafe {
            for (name, value) in self.saved.borrow().iter() {
                match value {
                    Some(v) => std::env::set_var(name, v),
                    None => std::env::remove_var(name),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
