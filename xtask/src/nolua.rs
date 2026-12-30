// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `cargo xtask no-lua-check`: the crates that must stay free of Lua. The root
// helper hyperde-zram reads /etc/hyperde/zram.conf and nothing else, so it
// must not link mlua or HyperTK's Lua settings crates (SPEC decision D4: the
// root helper gets no Lua).

//! `cargo xtask no-lua-check`.

use std::process::{Command, ExitCode};

/// The packages whose dependency tree must hold none of [`FORBIDDEN`].
pub const LUA_FREE: &[&str] = &["hyperde-zram"];

/// Packages that bring a Lua interpreter or the Lua settings layer into a
/// build: mlua with its sys and derive crates and the vendored Lua sources,
/// HyperTK's settings crates, and HyperWM's Lua crate.
pub const FORBIDDEN: &[&str] = &[
    "mlua",
    "mlua-sys",
    "mlua_derive",
    "lua-src",
    "luajit-src",
    "hypertk-luaconf",
    "hypertk-luaedit",
    "hyperwm-lua",
];

/// The forbidden packages that appear in the output of
/// `cargo tree --prefix none --format "{p}"` (one `name version (source)`
/// per line), each once, in the order of first appearance.
pub fn offenders(tree: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in tree.lines() {
        let Some(name) = line.split_whitespace().next() else {
            continue;
        };
        if FORBIDDEN.contains(&name) && !found.iter().any(|f| f == name) {
            found.push(name.to_owned());
        }
    }
    found
}

/// The dependency tree of `package` (every kind of edge, every target and
/// feature), as `cargo tree` prints it.
fn tree_of(package: &str) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "tree",
            "--package",
            package,
            "--prefix",
            "none",
            "--format",
            "{p}",
            "--edges",
            "normal,build,dev",
            "--target",
            "all",
            "--all-features",
        ])
        .output()
        .map_err(|e| format!("cannot run `cargo tree`: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`cargo tree --package {package}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `cargo xtask no-lua-check`: prints the offending packages of every
/// Lua-free crate and exits non-zero if there are any.
pub fn run() -> ExitCode {
    let mut failed = false;
    for package in LUA_FREE {
        match tree_of(package) {
            Ok(tree) => {
                let found = offenders(&tree);
                if found.is_empty() {
                    println!("no-lua-check: {package} links no Lua");
                } else {
                    failed = true;
                    eprintln!(
                        "no-lua-check: {package} links Lua through: {}",
                        found.join(", ")
                    );
                }
            }
            Err(message) => {
                failed = true;
                eprintln!("no-lua-check: {message}");
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAN: &str = "\
hyperde-zram v0.0.1 (/src/crates/hyperde-zram)
hyperde-dbus v0.0.1 (/src/crates/hyperde-dbus)
zbus v5.1.0
rustix v1.1.2
";

    #[test]
    fn a_tree_without_lua_has_no_offenders() {
        assert!(offenders(CLEAN).is_empty());
        assert!(offenders("").is_empty());
    }

    #[test]
    fn mlua_and_the_settings_crates_are_found_once_each() {
        let tree = format!(
            "{CLEAN}mlua v0.12.3\nmlua-sys v0.9.0\nmlua v0.12.3 (*)\nhypertk-luaconf v0.0.1 (/hypertk/crates/luaconf)\n"
        );
        assert_eq!(
            offenders(&tree),
            ["mlua", "mlua-sys", "hypertk-luaconf"].map(String::from)
        );
    }

    #[test]
    fn only_whole_package_names_count() {
        let tree = "mluax v1.0.0\nmy-mlua v1.0.0\nhypertk-luaconf-extra v0.1.0\n";
        assert!(offenders(tree).is_empty());
    }

    #[test]
    fn the_lua_free_crates_are_not_forbidden_themselves() {
        for package in LUA_FREE {
            assert!(!FORBIDDEN.contains(package), "{package}");
        }
    }
}
