// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The variants that take an `extension` are `*_extension`
// (`check_config_exists_extension`, `full_config_path_extension`,
// `find_config_extension`); string parameters are `&str`.
// The environment caches of `get_home`, `get_xdg_config_dirs`,
// `get_xdg_config_home` and `find_config` are `OnceLock`s: the environment is
// read once, at the first call. Environment values that are not UTF-8 are read
// lossily.
// Paths are strings handled with the POSIX rules (`is_absolute` = leading '/',
// joining, lexical normalisation).
// The error of a failed `current_path` is the OS error text.
// The default `base = ""` is written at the call sites.

use std::path::Path;
use std::sync::OnceLock;

use crate::string::VarList;

fn env_lossy(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

fn path_exists(path: &str) -> bool {
    Path::new(path).try_exists().unwrap_or(false)
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// Check whether a config in the form base_path/hyperwm/program_name.conf exists.
/// - `base_path`: the path where the config will be searched
/// - `program_name`: name of the program (and config file) to search for
pub fn check_config_exists(base_path: &str, program_name: &str) -> bool {
    path_exists(&full_config_path(base_path, program_name))
}

/// Check whether a config in the form base_path/hyperwm/program_name.{extension} exists.
/// - `base_path`: the path where the config will be searched
/// - `program_name`: name of the program (and config file) to search for
/// - `extension`: extension of the config file
pub fn check_config_exists_extension(base_path: &str, program_name: &str, extension: &str) -> bool {
    path_exists(&full_config_path_extension(
        base_path,
        program_name,
        extension,
    ))
}

/// Constructs a full config path given the basePath and programName.
/// - `base_path`: the path where the config hyperwm/program_name.conf is located
/// - `program_name`: name of the program (and config file)
pub fn full_config_path(base_path: &str, program_name: &str) -> String {
    format!("{base_path}/hyperwm/{program_name}.conf")
}

/// Constructs a full config path given the basePath and programName.
/// - `base_path`: the path where the config hyperwm/program_name.conf is located
/// - `program_name`: name of the program (and config file)
/// - `extension`: extension of the config file
pub fn full_config_path_extension(base_path: &str, program_name: &str, extension: &str) -> String {
    format!("{base_path}/hyperwm/{program_name}.{extension}")
}

/// Retrieves the absolute path of the $HOME env variable.
pub fn get_home() -> Option<String> {
    static HOME_DIR: OnceLock<Option<String>> = OnceLock::new();
    let home_dir = HOME_DIR.get_or_init(|| env_lossy("HOME"));

    match home_dir {
        Some(h) if is_absolute(h) => Some(format!("{h}/.config")),
        _ => None,
    }
}

/// Retrieves a VarList of paths from the $XDG_CONFIG_DIRS env variable.
pub fn get_xdg_config_dirs() -> Option<VarList> {
    static XDG_CONFIG_DIRS: OnceLock<Option<String>> = OnceLock::new();
    let xdg_config_dirs = XDG_CONFIG_DIRS.get_or_init(|| env_lossy("XDG_CONFIG_DIRS"));

    static XDG_CONFIG_DIRS_LIST: OnceLock<Option<VarList>> = OnceLock::new();
    XDG_CONFIG_DIRS_LIST
        .get_or_init(|| {
            xdg_config_dirs
                .as_ref()
                .map(|dirs| VarList::new(dirs, 0, ':', false))
        })
        .clone()
}

/// Retrieves the absolute path of the $XDG_CONFIG_HOME env variable.
pub fn get_xdg_config_home() -> Option<String> {
    static XDG_CONFIG_HOME: OnceLock<Option<String>> = OnceLock::new();
    let xdg_config_home = XDG_CONFIG_HOME.get_or_init(|| env_lossy("XDG_CONFIG_HOME"));

    match xdg_config_home {
        Some(h) if is_absolute(h) => Some(h.clone()),
        _ => None,
    }
}

/// Retrieves a data path for storing persistent data based on appName. appName must
/// be valid to put inside a path.
pub fn get_data_dir(app_name: &str) -> Option<String> {
    if let Some(data_home) = env_lossy("XDG_DATA_HOME")
        && is_absolute(&data_home)
    {
        return Some(join(&data_home, app_name));
    }

    let home_dir = env_lossy("HOME")?;
    if !is_absolute(&home_dir) {
        return None;
    }

    Some(join(&join(&home_dir, ".local/share"), app_name))
}

/// Searches for a config according to the XDG Base Directory specification.
/// Returns a pair of the full path to a config and the base path.
/// Returns `None` in case of a non-existent value.
/// - `program_name`: name of the program (and config file)
pub fn find_config(program_name: &str) -> (Option<String>, Option<String>) {
    find_config_extension(program_name, "conf")
}

/// Searches for a config according to the XDG Base Directory specification.
/// Returns a pair of the full path to a config and the base path.
/// Returns `None` in case of a non-existent value.
/// - `program_name`: name of the program (and config file)
/// - `extension`: extension of the config file
pub fn find_config_extension(
    program_name: &str,
    extension: &str,
) -> (Option<String>, Option<String>) {
    let mut xdg_config_home_exists = false;
    static XDG_CONFIG_HOME: OnceLock<Option<String>> = OnceLock::new();
    let xdg_config_home = XDG_CONFIG_HOME.get_or_init(get_xdg_config_home);
    if let Some(xdg_config_home) = xdg_config_home {
        xdg_config_home_exists = true;
        if check_config_exists_extension(xdg_config_home, program_name, extension) {
            return (
                Some(full_config_path_extension(
                    xdg_config_home,
                    program_name,
                    extension,
                )),
                Some(xdg_config_home.clone()),
            );
        }
    }

    let mut home_exists = false;
    static HOME: OnceLock<Option<String>> = OnceLock::new();
    let home = HOME.get_or_init(get_home);
    if let Some(home) = home {
        home_exists = true;
        if check_config_exists_extension(home, program_name, extension) {
            return (
                Some(full_config_path_extension(home, program_name, extension)),
                Some(home.clone()),
            );
        }
    }

    static XDG_CONFIG_DIRS: OnceLock<Option<VarList>> = OnceLock::new();
    let xdg_config_dirs = XDG_CONFIG_DIRS.get_or_init(get_xdg_config_dirs);
    if let Some(xdg_config_dirs) = xdg_config_dirs {
        for dir in xdg_config_dirs {
            if check_config_exists_extension(dir, program_name, extension) {
                return (
                    Some(full_config_path_extension(dir, program_name, extension)),
                    None,
                );
            }
        }
    }

    if check_config_exists_extension("/etc/xdg", program_name, extension) {
        return (
            Some(full_config_path_extension(
                "/etc/xdg",
                program_name,
                extension,
            )),
            None,
        );
    }

    if xdg_config_home_exists {
        return (None, xdg_config_home.clone());
    } else if home_exists {
        return (None, home.clone());
    }

    (None, None)
}

/// `std::filesystem::path::operator/` for a relative right-hand side.
fn join(base: &str, rel: &str) -> String {
    let mut out = base.to_string();
    if !out.ends_with('/') {
        out.push('/');
    }
    out.push_str(rel);
    out
}

/// `std::filesystem::path::lexically_normal()` on POSIX.
fn lexically_normal(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }

    let absolute = is_absolute(path);
    let comps: Vec<&str> = path.split('/').collect();
    let mut parts: Vec<&str> = Vec::new();
    let mut trailing = false;

    for (idx, comp) in comps.iter().enumerate() {
        let last = idx == comps.len() - 1;
        match *comp {
            "" | "." => {
                if last {
                    trailing = true;
                }
            }
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                    if last {
                        trailing = true;
                    }
                } else if !absolute {
                    parts.push("..");
                }
                // else: ".." at the root is dropped
            }
            c => parts.push(c),
        }
    }

    let mut out = String::new();
    if absolute {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if parts.is_empty() {
        if !absolute {
            out.push('.');
        }
    } else if trailing {
        out.push('/');
    }
    out
}

fn io_message(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.find(" (os error") {
        Some(pos) => text[..pos].to_string(),
        None => text,
    }
}

/// Resolves a path, expanding ~, ., and .. components relative to the given base.
/// If base is empty, the current working directory is used as the base for relative paths.
/// Returns the resolved absolute path, or an error string on failure.
/// - `path`: the path to resolve (may use ~, ., .., or be absolute)
/// - `base`: optional base directory for resolving relative paths (`""` for none)
pub fn resolve_path(path: &str, base: &str) -> Result<String, String> {
    if path.is_empty() {
        return Err("empty path".to_string());
    }

    let mut p = path.to_string();

    // Expand leading ~ to the home directory
    if let Some(after_tilde) = path.strip_prefix('~') {
        let Some(home_dir) = env_lossy("HOME") else {
            return Err("HOME environment variable not set".to_string());
        };

        let mut expanded = home_dir;
        if !after_tilde.is_empty() {
            if !after_tilde.starts_with('/') {
                return Err("invalid path: ~ must be followed by / or end of path".to_string());
            }
            expanded.push_str(after_tilde);
        }
        p = expanded;
    }

    // If still relative, anchor to base (or cwd)
    if !is_absolute(&p) {
        let current_path = || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .map_err(|e| {
                    format!(
                        "failed to get current working directory: {}",
                        io_message(&e)
                    )
                })
        };

        let base_p = if !base.is_empty() {
            if !is_absolute(base) {
                join(&current_path()?, base)
            } else {
                base.to_string()
            }
        } else {
            current_path()?
        };
        p = join(&base_p, &p);
    }

    // Lexically normalise (resolves . and .. without hitting the filesystem)
    Ok(lexically_normal(&p))
}
