// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Shared helpers of the integration tests: private directories under the
// target directory and values from snapshots.

#![allow(dead_code)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use hypertk_luaconf::paths::Locations;
use hypertk_luaconf::value::Value;

/// A fresh, empty directory under CARGO_TARGET_TMPDIR (mode 0755).
pub fn tmp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("hyperde-config-{name}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("remove the old test directory");
    }
    fs::create_dir_all(&dir).expect("create the test directory");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("set the mode");
    fs::canonicalize(&dir).expect("resolve the test directory")
}

/// Writes `bytes` to `path` (mode 0644) and creates the parents (0755).
pub fn write_bytes(path: &Path, bytes: &[u8]) {
    let mut missing = Vec::new();
    let mut current = path.parent().expect("a parent");
    while !current.exists() {
        missing.push(current.to_path_buf());
        current = current.parent().expect("a parent");
    }
    for dir in missing.into_iter().rev() {
        fs::create_dir(&dir).expect("create a directory");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("set the mode");
    }
    fs::write(path, bytes).expect("write a file");
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).expect("set the mode");
}

pub fn write_file(path: &Path, text: &str) {
    write_bytes(path, text.as_bytes());
}

/// Locations with `$CFG = root/cfg`, `$STATE = root/state`,
/// `$DEFAULTS = root/defaults` and the given `HYPERDE_MODE`.
pub fn locations(root: &Path, mode: Option<&str>) -> Locations {
    let mut vars: HashMap<String, OsString> = HashMap::new();
    vars.insert("HYPERDE_CONFIG_DIR".into(), root.join("cfg").into());
    vars.insert("HYPERDE_STATE_DIR".into(), root.join("state").into());
    vars.insert("HYPERDE_DEFAULTS_DIR".into(), root.join("defaults").into());
    if let Some(mode) = mode {
        vars.insert("HYPERDE_MODE".into(), mode.into());
    }
    Locations::from_vars(&move |name: &str| vars.get(name).cloned()).expect("locations")
}

/// The strings of a list value.
pub fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::List(items) => items
            .iter()
            .map(|item| match item {
                Value::Str(s) => s.clone(),
                other => panic!("not a string: {other:?}"),
            })
            .collect(),
        other => panic!("not a list: {other:?}"),
    }
}
