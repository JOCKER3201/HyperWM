// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Where the configuration files are (docs/CONFIG.md): hypertk-luaconf's
// `Locations` from the environment (HYPERDE_CONFIG_DIR, XDG_CONFIG_HOME,
// HOME, HYPERDE_DEFAULTS_DIR, HYPERDE_STATE_DIR, HYPERDE_MODE,
// HYPERDE_SAFE_MODE) plus the compositor's `--safe-mode`, and the main
// file: `$CFG/hyperwm.lua`, or an explicit file (`--config FILE`, else
// `$HYPERWM_CONFIG`) whose modules are in `FILE.d`. An explicit file
// replaces only the user layer; the built-ins and the packaged defaults
// still apply. Safe mode reads only the built-ins and the packaged
// defaults; its main path is the packaged defaults' main file and its type
// `Special`.
// The last safe-mode state, the configuration path and the path recheck
// flag are thread-local, like the compositor's globals.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use hypertk_luaconf::paths::{Locations, PathError, Program};

use crate::compositor::G_COMPOSITOR;
use crate::log;

/// The kind of a configuration path.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConfigType {
    /// `$CFG/hyperwm.lua`.
    #[default]
    Regular = 0,
    /// `--config FILE` or `$HYPERWM_CONFIG`.
    Explicit,
    /// Safe mode: the packaged defaults only.
    Special,
    Err,
}

/// The configuration path in use and its kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigStateReply {
    /// The main file (absolute).
    pub path: String,
    pub type_: ConfigType,
}

struct JeremyState {
    needs_path_recheck: bool,
    last_safe_mode: Option<bool>,
    config_path: Option<Result<ConfigStateReply, String>>,
}

thread_local! {
    static STATE: RefCell<JeremyState> = const {
        RefCell::new(JeremyState {
            needs_path_recheck: false,
            last_safe_mode: None,
            config_path: None,
        })
    };
}

/// Whether the compositor runs in safe mode (`--safe-mode`).
fn compositor_safe_mode() -> bool {
    G_COMPOSITOR.valid() && G_COMPOSITOR.pin().safe_mode.get()
}

/// The message of a location error.
fn path_error_text(e: &PathError) -> String {
    match e {
        PathError::NoHome => {
            "cannot find the configuration directory: HOME is unset or empty".to_string()
        }
        PathError::NotAbsolute { var, value } => format!(
            "{var} must be an absolute path, not \"{}\"",
            value.to_string_lossy()
        ),
    }
}

/// The locations of the configuration files from the process environment,
/// with the compositor's `--safe-mode`.
pub fn locations() -> Result<Locations, String> {
    locations_from(&|name| std::env::var_os(name), compositor_safe_mode())
}

/// The locations from the variables `get` returns (tests pass their own).
pub fn locations_from(
    get: &dyn Fn(&str) -> Option<OsString>,
    safe_mode: bool,
) -> Result<Locations, String> {
    Locations::from_vars(get)
        .map(|l| l.with_safe_mode(safe_mode))
        .map_err(|e| path_error_text(&e))
}

/// The explicit main file: `--config FILE`, else `$HYPERWM_CONFIG` (made
/// absolute against the current directory); `None` for the regular file.
pub fn main_override() -> Option<PathBuf> {
    let explicit = if G_COMPOSITOR.valid() {
        G_COMPOSITOR.pin().explicit_config_path.get()
    } else {
        String::new()
    };
    main_override_from(&explicit, std::env::var_os("HYPERWM_CONFIG"))
}

/// [`main_override`] from the value of `--config` (empty: none) and of
/// `$HYPERWM_CONFIG`. A `$HYPERWM_CONFIG` that names a directory is ignored
/// with a warning.
pub fn main_override_from(explicit: &str, cfg_env: Option<OsString>) -> Option<PathBuf> {
    if !explicit.is_empty() {
        return Some(absolute(Path::new(explicit)));
    }
    let cfg_env = cfg_env.filter(|v| !v.is_empty())?;
    let path = absolute(Path::new(&cfg_env));
    if path.is_dir() {
        log!(
            Warn,
            "[cfg] HYPERWM_CONFIG (\"{}\") is a directory, not a file; using the default configuration file",
            path.display()
        );
        return None;
    }
    Some(path)
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn get_cfg_path() -> Result<ConfigStateReply, String> {
    let safe_mode = compositor_safe_mode();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.last_safe_mode = Some(safe_mode);
        s.needs_path_recheck = false;
    });
    let locations = locations()?;
    Ok(config_state(&locations, main_override()))
}

/// The main file and its kind for these locations and override.
pub fn config_state(locations: &Locations, main_override: Option<PathBuf>) -> ConfigStateReply {
    if locations.safe_mode {
        return ConfigStateReply {
            path: locations
                .defaults_dir
                .join(Program::HyperWm.file_name())
                .to_string_lossy()
                .into_owned(),
            type_: ConfigType::Special,
        };
    }
    match main_override {
        Some(path) => ConfigStateReply {
            path: path.to_string_lossy().into_owned(),
            type_: ConfigType::Explicit,
        },
        None => ConfigStateReply {
            path: locations
                .main_file(Program::HyperWm)
                .to_string_lossy()
                .into_owned(),
            type_: ConfigType::Regular,
        },
    }
}

/// Flushes the cached cfg path.
pub fn flush_cached_cfg_path() {
    STATE.with(|s| s.borrow_mut().needs_path_recheck = true);
}

/// Returns the main config path.
pub fn get_main_config_path() -> Result<ConfigStateReply, String> {
    let (cached, last_safe_mode, recheck) = STATE.with(|s| {
        let s = s.borrow();
        (
            s.config_path.clone(),
            s.last_safe_mode,
            s.needs_path_recheck,
        )
    });

    match cached {
        Some(p) if last_safe_mode == Some(compositor_safe_mode()) && !recheck => p,
        _ => {
            let p = get_cfg_path();
            STATE.with(|s| s.borrow_mut().config_path = Some(p.clone()));
            p
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The process environment is never read or changed here: the variables
    // are passed in.

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn regular_path_is_the_main_file_in_the_config_dir() {
        let get = vars(&[("HYPERDE_CONFIG_DIR", "/cfg"), ("HOME", "/h/u")]);
        let loc = locations_from(&get, false).unwrap();
        let p = config_state(&loc, None);
        assert_eq!(p.type_, ConfigType::Regular);
        assert_eq!(p.path, "/cfg/hyperwm.lua");
    }

    #[test]
    fn xdg_config_home_gives_the_hyperde_directory() {
        let get = vars(&[("XDG_CONFIG_HOME", "/x"), ("HOME", "/h/u")]);
        let loc = locations_from(&get, false).unwrap();
        assert_eq!(config_state(&loc, None).path, "/x/HyperDE/hyperwm.lua");
    }

    #[test]
    fn an_override_is_explicit() {
        let get = vars(&[("HOME", "/h/u")]);
        let loc = locations_from(&get, false).unwrap();
        let p = config_state(&loc, main_override_from("/etc/test/wm.lua", None));
        assert_eq!(p.type_, ConfigType::Explicit);
        assert_eq!(p.path, "/etc/test/wm.lua");
    }

    #[test]
    fn config_flag_beats_the_environment() {
        assert_eq!(
            main_override_from("/a/x.lua", Some("/b/y.lua".into())),
            Some(PathBuf::from("/a/x.lua"))
        );
        assert_eq!(
            main_override_from("", Some("/b/y.lua".into())),
            Some(PathBuf::from("/b/y.lua"))
        );
        assert_eq!(main_override_from("", Some("".into())), None);
        assert_eq!(main_override_from("", None), None);
    }

    #[test]
    fn a_relative_override_is_made_absolute() {
        let p = main_override_from("conf/wm.lua", None).unwrap();
        assert!(p.is_absolute());
        assert!(p.ends_with("conf/wm.lua"));
    }

    #[test]
    fn an_environment_directory_is_ignored() {
        let dir = std::env::temp_dir();
        assert_eq!(main_override_from("", Some(dir.into_os_string())), None);
    }

    #[test]
    fn safe_mode_reads_the_packaged_defaults() {
        let get = vars(&[("HOME", "/h/u"), ("HYPERDE_DEFAULTS_DIR", "/defaults")]);
        let loc = locations_from(&get, true).unwrap();
        assert!(loc.safe_mode);
        let p = config_state(&loc, main_override_from("/a/x.lua", None));
        assert_eq!(p.type_, ConfigType::Special);
        assert_eq!(p.path, "/defaults/hyperwm.lua");
    }

    #[test]
    fn a_relative_config_dir_is_an_error() {
        let get = vars(&[("HYPERDE_CONFIG_DIR", "rel"), ("HOME", "/h/u")]);
        let e = locations_from(&get, false).unwrap_err();
        assert!(e.contains("HYPERDE_CONFIG_DIR"), "{e}");
    }
}
