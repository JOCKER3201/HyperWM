// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `$PATH` is split on every call of `executable_exists_in_path` and not cached, so that tests that set their own `PATH` see it.
// File contents are read as bytes and decoded lossily (docs/CONVENTIONS.md section 8).

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use hyperwm_utils::string::{VarList2, trim};

use crate::log;

/// The path to the HyperWM directory in the data home (created when missing).
pub fn get_data_home() -> Option<String> {
    let xdgdata = std::env::var_os("XDG_DATA_HOME");
    let mut base_path = PathBuf::new();

    if let Some(xdgdata) = xdgdata.filter(|v| !v.is_empty()) {
        base_path = PathBuf::from(xdgdata);
        if !base_path.is_absolute() {
            log!(
                Warn,
                "fs_utils::get_data_home: $XDG_DATA_HOME is relative ('{}'), falling back to $HOME",
                base_path.display()
            );
            base_path.clear();
        }
    }

    if base_path.as_os_str().is_empty() {
        let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
        let Some(home) = home else {
            log!(
                Err,
                "fs_utils::get_data_home: can't get data home: neither $XDG_DATA_HOME nor $HOME is set"
            );
            return None;
        };

        base_path = PathBuf::from(home).join(".local").join("share");
    }

    let data_dir = base_path.join("hyperwm");

    let existed = data_dir.exists();
    let created = match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o777)
        .create(&data_dir)
    {
        Ok(()) => !existed,
        Err(e) => {
            log!(
                Err,
                "fs_utils::get_data_home: failed to create data directory '{}': {}",
                data_dir.display(),
                e
            );
            return None;
        }
    };

    if !data_dir.is_dir() {
        log!(
            Err,
            "fs_utils::get_data_home: path '{}' exists, but is not a directory",
            data_dir.display()
        );
        return None;
    }

    if created {
        log!(
            Debug,
            "fs_utils::get_data_home: created new HyperWM data directory: {}",
            data_dir.display()
        );
        if let Err(e) = fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o700)) {
            log!(
                Warn,
                "fs_utils::get_data_home: couldn't set perms on '{}': {}. Proceeding anyways.",
                data_dir.display(),
                e
            );
        }
    }

    Some(data_dir.to_string_lossy().into_owned())
}

/// The file's contents, trimmed.
pub fn read_file_as_string(path: &str) -> Option<String> {
    if !Path::new(path).exists() {
        return None;
    }

    let data = fs::read(path).ok()?;

    Some(trim(&String::from_utf8_lossy(&data)).to_string())
}

/// Writes the content to the file, overwriting it if it exists.
pub fn write_to_file(path: &str, content: &str) -> bool {
    if fs::write(path, content).is_err() {
        log!(
            Err,
            "fs_utils::write_to_file: couldn't open the file for writing."
        );
        return false;
    }

    true
}

/// Whether an executable named `exe` exists in `$PATH`.
pub fn executable_exists_in_path(exe: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };

    let paths = VarList2::new(path.to_string_lossy().into_owned(), 0, ':', true, false);

    paths.iter().any(|dir| {
        let mut full_path = PathBuf::from(dir);
        full_path.push(exe);

        let Ok(status) = fs::metadata(&full_path) else {
            return false;
        };
        if !status.is_file() {
            return false;
        }

        (status.permissions().mode() & 0o001) != 0
    })
}
