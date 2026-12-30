// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The module is `os::file`. A file that is not valid UTF-8 is read lossily.

use std::io::Read;
use std::path::Path;

pub fn read_file_as_string(path: &str) -> Result<String, String> {
    if !Path::new(path).try_exists().unwrap_or(false) {
        return Err("File not found".to_string());
    }

    let Ok(mut file) = std::fs::File::open(path) else {
        return Err("Failed to open file".to_string());
    };

    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}
