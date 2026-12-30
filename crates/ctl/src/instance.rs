// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// Instances that started in the same second keep the order the directory lists them in (the sort is stable).
// The pid of the lock file is converted to a `pid_t` with `as i32` before it reaches `kill`, so a pid of 0 or a negative one is passed on as it is.

//! Instance discovery: the directories below the runtime directory that
//! hold a `hyperwm.lock` of a running instance.

use std::path::Path;

use crate::environment::Environment;

/// One running instance, as its lock file and directory name describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceData {
    /// The directory name, the instance signature.
    pub id: String,
    /// The start time in the name (`<hash>_<time>_<random>`).
    pub time: u64,
    /// The compositor's pid (first line of the lock file).
    pub pid: u64,
    /// The Wayland socket (second line of the lock file).
    pub wl_socket: String,
}

/// The whole string as a decimal number that fits in 64 bits (no sign, no
/// space and no prefix are accepted).
fn to_u64(text: &[u8]) -> Option<u64> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(text).ok()?.parse().ok()
}

/// The next line without its newline, `None` at the end of the data.
fn get_line<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    if data.is_empty() {
        return None;
    }
    match data.iter().position(|&b| b == b'\n') {
        Some(end) => {
            let line = &data[..end];
            *data = &data[end + 1..];
            Some(line)
        }
        None => {
            let line = *data;
            *data = &[];
            Some(line)
        }
    }
}

/// The instance in the directory `directory`, `None` when it
/// is no instance directory (no lock file, a name without the two
/// underscores around a number, a lock file of another shape).
pub fn parse_instance(directory: &Path) -> Option<InstanceData> {
    if !directory.is_dir() {
        return None;
    }

    let content = std::fs::read(directory.join("hyperwm.lock")).ok()?;

    let id = directory.file_name()?.to_string_lossy().into_owned();

    let bytes = id.as_bytes();
    let first = bytes.iter().position(|&b| b == b'_')?;
    let last = bytes.iter().rposition(|&b| b == b'_')?;
    if last <= first {
        return None;
    }

    let time = to_u64(&bytes[first + 1..last])?;

    let mut rest = content.as_slice();

    let pid = to_u64(get_line(&mut rest)?)?;
    let wl_socket = String::from_utf8_lossy(get_line(&mut rest)?).into_owned();

    // More lines than expected.
    if get_line(&mut rest).is_some_and(|line| !line.is_empty()) {
        return None;
    }

    Some(InstanceData {
        id,
        time,
        pid,
        wl_socket,
    })
}

/// Whether no process has this pid (`kill(pid, 0)` fails with `ESRCH`).
fn process_is_gone(pid: u64) -> bool {
    // SAFETY: signal 0 only checks whether the process exists.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// The running instances, the oldest first.
pub fn instances(env: &Environment) -> Vec<InstanceData> {
    let runtime_dir = std::path::PathBuf::from(env.runtime_dir());

    let Ok(entries) = std::fs::read_dir(&runtime_dir) else {
        return Vec::new();
    };

    let mut result: Vec<InstanceData> = entries
        .flatten()
        .filter_map(|entry| parse_instance(&entry.path()))
        .collect();

    result.retain(|instance| !process_is_gone(instance.pid));

    result.sort_by_key(|instance| instance.time);

    result
}

/// What `hyperctl instances` prints, without the newline of the log call: the
/// text or JSON list of the running instances.
pub fn instances_text(instances: &[InstanceData], json: bool) -> String {
    let mut result = String::new();

    if !json {
        for el in instances {
            result += &format!(
                "instance {}:\n\ttime: {}\n\tpid: {}\n\twl socket: {}\n\n",
                el.id, el.time, el.pid, el.wl_socket
            );
        }
    } else {
        result.push('[');
        for el in instances {
            result += &format!(
                "\n{{\n    \"instance\": \"{}\",\n    \"time\": {},\n    \"pid\": {},\n    \"wl_socket\": \"{}\"\n}},",
                el.id, el.time, el.pid, el.wl_socket
            );
        }
        // Drop the last comma, or the bracket without instances.
        result.pop();
        result += "\n]";
    }

    result
}
