// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The Nix environment checks are kept, although the systems HyperWM targets never build with Nix: `should_use_nix_gl` asks `hyperwm --version-json` whether the build has the flag "nix", and HyperWM's build never has it, so without `--force-nixgl` the answer is no. `--no-nixgl` and `--force-nixgl` keep working for scripts that pass them.
// The version JSON is read with serde_json (permissive, in the workspace through xtask); a version string without a "flags" array has no flags.
// The files and directories the checks look at (`/etc/os-release`, `/run/opengl-driver`, `$PATH`) and the compositor they ask for its version are the fields of `NixEnvironment`, so that the tests point them at a private tree and at the fake compositor.
// An `/etc/os-release` without a NAME line means "not NixOS".
// The version string comes from the `hyperwm` of the PATH (`DEFAULT_COMPOSITOR`), whatever `--path` says.

//! Running a compositor built with Nix outside NixOS: nixGL.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use hyperwm_utils::os::Process;
use hyperwm_utils::string::VarList2;

use crate::core::state::{DEFAULT_COMPOSITOR, State};
use crate::helpers::logger::StartLogger;

/// What the checks read from the system.
#[derive(Clone, Debug)]
pub struct NixEnvironment {
    /// `/etc/os-release`.
    pub os_release: PathBuf,
    /// `/run/opengl-driver`.
    pub opengl_driver: PathBuf,
    /// `$PATH` (`None` when unset).
    pub path: Option<String>,
    /// The program asked for `--version-json` (`DEFAULT_COMPOSITOR`).
    pub compositor: String,
}

impl NixEnvironment {
    /// The system's own.
    pub fn system() -> Self {
        Self {
            os_release: PathBuf::from("/etc/os-release"),
            opengl_driver: PathBuf::from("/run/opengl-driver"),
            path: std::env::var("PATH").ok(),
            compositor: DEFAULT_COMPOSITOR.to_string(),
        }
    }
}

/// The value of the first line that starts with
/// `sv` and has an `=`, without its quotes.
pub fn from_os_release(content: &str, sv: &str) -> Option<String> {
    let vars = VarList2::new_str(content, 0, '\n', true, true);

    for v in &vars {
        if v.starts_with(sv) && v.contains('=') {
            // found
            let value = hyperwm_utils::string::trim(&v[v.find('=').unwrap_or(0) + 1..]);

            let bytes = value.as_bytes();
            // A value wrapped in double quotes loses them.
            if let (Some(first), Some(last)) = (bytes.first(), bytes.last())
                && first == last
                && *last == b'"'
            {
                // Cut both quotes; a lone quote leaves nothing.
                return Some(
                    value
                        .get(1..value.len().saturating_sub(1))
                        .unwrap_or("")
                        .to_string(),
                );
            }

            return Some(value.to_string());
        }
    }

    None
}

/// Whether a regular file named `exe` in a directory
/// of `$PATH` that others may execute exists.
pub fn executable_exists_in_path(exe: &str, path: Option<&str>) -> bool {
    let Some(path) = path else {
        return false;
    };

    let paths = VarList2::new_str(path, 0, ':', true, true);

    for dir in &paths {
        let candidate = Path::new(dir).join(exe);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if metadata.permissions().mode() & 0o001 != 0 {
            return true;
        }
    }

    false
}

/// Whether nixGL is needed, judged against `environment`.
pub fn should_use_nix_gl_in(
    state: &State,
    log: &StartLogger,
    environment: &NixEnvironment,
) -> bool {
    if state.force_nix_gl {
        return true;
    }

    if state.no_nix_gl {
        return false;
    }

    // check if the installed compositor is nix'd
    let mut proc = Process::new(environment.compositor.as_str(), ["--version-json"]);
    if !proc.run_sync() {
        log.err("failed to obtain hyperwm version string");
        return false;
    }

    let Ok(json) = serde_json::from_slice::<serde_json::Value>(proc.std_out_bytes()) else {
        log.err("failed to obtain hyperwm version string (bad json)");
        return false;
    };

    let is_nix = json
        .get("flags")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|flags| flags.iter().any(|flag| flag.as_str() == Some("nix")));

    if is_nix {
        let name = std::fs::read_to_string(&environment.os_release)
            .ok()
            .and_then(|content| from_os_release(&content, "NAME"));

        // HyperWM is nix: recommend nixGL iff !NIX && !NIX-OPENGL

        if name.as_deref() == Some("NixOS") {
            return false;
        }

        if environment.opengl_driver.exists() {
            return false;
        }

        // we are not on nix / no nix opengl driver
        return true;
    }

    false
}

/// Whether nixGL is needed, judged against the system.
pub fn should_use_nix_gl(state: &State, log: &StartLogger) -> bool {
    should_use_nix_gl_in(state, log, &NixEnvironment::system())
}

/// Whether the Nix environment is usable, judged against `environment`: the
/// error is the text to log.
pub fn nix_environment_ok_in(
    state: &State,
    log: &StartLogger,
    environment: &NixEnvironment,
) -> Result<(), String> {
    if !should_use_nix_gl_in(state, log, environment) {
        return Ok(());
    }

    if !executable_exists_in_path("nixGL", environment.path.as_deref()) {
        return Err(
            "HyperWM was installed using Nix, but you're not on NixOS. This requires nixGL to be installed as well.\nYou can install nixGL by running \"nix profile install github:guibou/nixGL --impure\" in your terminal."
                .to_string(),
        );
    }

    Ok(())
}

/// Whether the Nix environment is usable, judged against the system.
pub fn nix_environment_ok(state: &State, log: &StartLogger) -> Result<(), String> {
    nix_environment_ok_in(state, log, &NixEnvironment::system())
}
