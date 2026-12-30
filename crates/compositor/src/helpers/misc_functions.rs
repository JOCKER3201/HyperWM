// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Only Linux is a target: `/proc` is read for process information, and there are no `sysctl` branches.
// `get_backtrace` has no execinfo-based variant (docs/MAP.md section 7).
// `throw_error` logs and panics with the message.
// The shm name of `open_exclusive_shm` is a random v4 UUID generated here from getrandom(2); only the uniqueness of the name matters.
// `string_to_percentage` returns the float parsing failure as an `Err`.
// `binary_name_for_wl_client` takes `Option<&Client>` (a missing client is `None`).
// Strings are indexed as bytes; reading at `len()` gives '\0'.

use std::fs;
use std::sync::OnceLock;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::os::process::Process;
use hyperwm_utils::string::{StoError, VarList, stof, stoll, trim};
use hyperwm_wayland_server::Client;

use crate::log;

/// One frame of a call stack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallstackFrameInfo {
    pub adr: usize,
    pub desc: String,
}

/// The byte at `i`, '\0' at and past the end.
fn at(s: &str, i: usize) -> u8 {
    s.as_bytes().get(i).copied().unwrap_or(0)
}

/// `str.substr(0, str.find_last_of('/'))`.
fn up_to_last_slash(s: &str) -> &str {
    match s.rfind('/') {
        Some(pos) => &s[..pos],
        None => s,
    }
}

/// `value.replace(0, count, with)`.
fn replace_prefix(value: &str, count: usize, with: &str) -> String {
    let count = count.min(value.len());
    let rest = String::from_utf8_lossy(&value.as_bytes()[count..]).into_owned();
    format!("{with}{rest}")
}

pub fn absolute_path(rawpath: &str, current_path: &str) -> String {
    let mut value = rawpath.to_string();

    if at(&value, 0) == b'~' {
        static ENVHOME: OnceLock<String> = OnceLock::new();
        let home = ENVHOME.get_or_init(|| {
            std::env::var_os("HOME")
                .map(|h| h.to_string_lossy().into_owned())
                // A missing $HOME is fatal.
                .expect("absolute_path: $HOME is not set")
        });
        value = replace_prefix(&value, 1, home);
    } else if at(&value, 0) != b'/' {
        let current_dir = up_to_last_slash(current_path).to_string();

        if at(&value, 0) == b'.' {
            if at(&value, 1) == b'.' && at(&value, 2) == b'/' {
                let parent_dir = up_to_last_slash(&current_dir).to_string();
                value = replace_prefix(&value, 2 + current_path.is_empty() as usize, &parent_dir);
            } else if at(&value, 1) == b'/' {
                value = replace_prefix(&value, 1 + current_path.is_empty() as usize, &current_dir);
            } else {
                value = format!("{current_dir}/{value}");
            }
        } else {
            value = format!("{current_dir}/{value}");
        }
    }

    value
}

pub fn escape_json_strings(str: &str) -> String {
    let mut oss = String::with_capacity(str.len());
    for c in str.chars() {
        match c {
            '"' => oss += "\\\"",
            '\\' => oss += "\\\\",
            '\u{8}' => oss += "\\b",
            '\u{c}' => oss += "\\f",
            '\n' => oss += "\\n",
            '\r' => oss += "\\r",
            '\t' => oss += "\\t",
            _ => {
                if ('\x00'..='\x1f').contains(&c) {
                    oss += &format!("\\u{:04x}", c as u32);
                } else {
                    oss.push(c);
                }
            }
        }
    }
    oss
}

/// Returns the plus minus keyword result.
pub fn get_plus_minus_keyword_result(source: &str, relative: f32) -> Option<f32> {
    match stof(source) {
        Ok(v) => Some(relative + v),
        Err(_) => {
            log!(
                Err,
                "Invalid arg \"{}\" in getPlusMinusKeywordResult!",
                source
            );
            None
        }
    }
}

/// Returns whether it is direction.
pub fn is_direction(sv: &str) -> bool {
    matches!(
        sv,
        "l" | "r" | "u" | "d" | "t" | "b" | "left" | "right" | "up" | "down" | "top" | "bottom"
    )
}

pub fn clean_cmd_for_workspace(in_workspace_name: &str, dirty_cmd: &str) -> Option<String> {
    let mut cmd = trim(dirty_cmd).to_string();

    if !cmd.is_empty() {
        let workspace_rule = format!("workspace {in_workspace_name}");

        let rules = if cmd.starts_with('[') {
            // The last ']' closes the rule list.
            let closing_bracket_idx = cmd.rfind(']');
            let tmp_rules = match closing_bracket_idx {
                Some(idx) => cmd.get(1..idx).unwrap_or("").to_string(),
                None => cmd.get(1..).unwrap_or("").to_string(),
            };
            cmd = match closing_bracket_idx {
                Some(idx) => cmd[idx + 1..].to_string(),
                None => cmd.clone(),
            };

            let mut rules_list = VarList::new(&tmp_rules, 0, ';', false);

            let mut had_workspace_rule = false;
            rules_list.map(|rule| {
                if rule.starts_with("workspace") {
                    *rule = workspace_rule.clone();
                    had_workspace_rule = true;
                }
            });

            if !had_workspace_rule {
                rules_list.append(workspace_rule);
            }

            format!("[{}]", rules_list.join(";", 0, 0))
        } else {
            format!("[{workspace_rule}]")
        };

        return Some(format!("{rules} {cmd}"));
    }

    None
}

pub fn vec_to_rect_distance_squared(vec: &Vector2D, p1: &Vector2D, p2: &Vector2D) -> f32 {
    let dx = 0.0_f64.max(p1.x - vec.x).max(vec.x - p2.x) as f32;
    let dy = 0.0_f64.max(p1.y - vec.y).max(vec.y - p2.y) as f32;
    dx * dx + dy * dy
}

/// Executes a shell command and gets the output.
pub fn exec_and_get(cmd: &str) -> String {
    let mut proc = Process::new("/bin/sh", ["-c", cmd]);

    if !proc.run_sync() {
        return "error".to_string();
    }

    proc.std_out().into_owned()
}

/// Returns the ppid of.
pub fn get_ppid_of(pid: i64) -> i64 {
    let dir = format!("/proc/{pid}/status");

    let Ok(data) = fs::read(&dir) else {
        return 0;
    };
    let data = String::from_utf8_lossy(&data);

    let mut pidstr = String::new();

    for line in data.split_inclusive('\n') {
        if line.contains("PPid:") {
            pidstr = line.to_string();
            if let Some(tabpos) = pidstr.rfind('\t') {
                pidstr = pidstr[tabpos..].to_string();
            }
            break;
        }
    }

    stoll(&pidstr).unwrap_or(0)
}

pub fn normalize_angle_rad(ang: f64) -> f64 {
    let mut ang = ang;
    if ang > std::f64::consts::PI * 2.0 {
        while ang > std::f64::consts::PI * 2.0 {
            ang -= std::f64::consts::PI * 2.0;
        }
        return ang;
    }

    if ang < 0.0 {
        while ang < 0.0 {
            ang += std::f64::consts::PI * 2.0;
        }
        return ang;
    }

    ang
}

/// Returns the backtrace.
pub fn get_backtrace() -> Vec<CallstackFrameInfo> {
    vec![CallstackFrameInfo {
        adr: 0,
        desc: "configuration does not support execinfo.h".to_string(),
    }]
}

pub fn throw_error(err: &str) -> ! {
    log!(Crit, "Critical error thrown: {}", err);
    panic!("{err}");
}

/// A random v4 UUID in its lower-case text form.
fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    let mut filled = 0;
    while filled < bytes.len() {
        // SAFETY: the buffer is valid for `len - filled` writable bytes.
        let r = unsafe {
            libc::getrandom(
                bytes[filled..].as_mut_ptr().cast::<libc::c_void>(),
                bytes.len() - filled,
                0,
            )
        };
        if r <= 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // No entropy source: fall back to the clock and the pid, still unique per call.
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            bytes = (t ^ ((std::process::id() as u128) << 64)).to_le_bytes();
            break;
        }
        filled += r as usize;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        hex[0..4].concat(),
        hex[4..6].concat(),
        hex[6..8].concat(),
        hex[8..10].concat(),
        hex[10..16].concat()
    )
}

fn shm_open(name: &str, oflag: i32, mode: libc::mode_t) -> FileDescriptor {
    let Ok(cname) = std::ffi::CString::new(name) else {
        return FileDescriptor::new();
    };
    // SAFETY: `cname` is a valid NUL-terminated string for the call.
    let fd = unsafe { libc::shm_open(cname.as_ptr(), oflag, mode) };
    if fd < 0 {
        return FileDescriptor::new();
    }
    // SAFETY: shm_open returned a new descriptor that only we own.
    unsafe { FileDescriptor::from_raw(fd) }
}

fn shm_unlink(name: &str) {
    if let Ok(cname) = std::ffi::CString::new(name) {
        // SAFETY: `cname` is a valid NUL-terminated string for the call.
        unsafe { libc::shm_unlink(cname.as_ptr()) };
    }
}

fn ftruncate_retry(fd: &FileDescriptor, len: usize) -> bool {
    loop {
        // SAFETY: `fd` is an open descriptor owned by the caller for the call.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
        match rustix::fs::ftruncate(borrowed, len as u64) {
            Ok(()) => return true,
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return false,
        }
    }
}

/// Opens the exclusive shm.
fn open_exclusive_shm() -> (FileDescriptor, String) {
    // Only absolute paths can be shared across different shm_open() calls
    let name = format!("/{}", random_uuid());

    for _ in 0..69 {
        let fd = shm_open(&name, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600);
        if fd.is_valid() {
            return (fd, name);
        }
    }

    (FileDescriptor::new(), String::new())
}

/// Allocates the shm file.
pub fn allocate_shm_file(len: usize) -> FileDescriptor {
    let (fd, name) = open_exclusive_shm();
    if !fd.is_valid() {
        return FileDescriptor::new();
    }

    shm_unlink(&name);

    if !ftruncate_retry(&fd, len) {
        return FileDescriptor::new();
    }

    fd
}

/// A read-write and a read-only descriptor of one
/// shared memory file.
pub fn allocate_shm_file_pair(
    size: usize,
    rw_fd_ptr: &mut FileDescriptor,
    ro_fd_ptr: &mut FileDescriptor,
) -> bool {
    let (fd, name) = open_exclusive_shm();
    if !fd.is_valid() {
        return false;
    }

    // CLOEXEC is guaranteed to be set by shm_open
    let ro_fd = shm_open(&name, libc::O_RDONLY, 0);
    if !ro_fd.is_valid() {
        shm_unlink(&name);
        return false;
    }

    shm_unlink(&name);

    // Make sure the file cannot be re-opened in read-write mode (e.g. via
    // "/proc/self/fd/" on Linux)
    // SAFETY: `fd` is open for the call.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
    if rustix::fs::fchmod(borrowed, rustix::fs::Mode::empty()).is_err() {
        return false;
    }

    if !ftruncate_retry(&fd, size) {
        return false;
    }

    *rw_fd_ptr = fd;
    *ro_fd_ptr = ro_fd;
    true
}

pub fn string_to_percentage(value: &str, rel: f32) -> Result<f32, StoError> {
    if let Some(number) = value.strip_suffix('%') {
        Ok((stof(number)? * rel) / 100.0)
    } else {
        stof(value)
    }
}

// Checks if Nvidia driver major version is at least given version.
// Useful for explicit_sync_kms and ctm_animation as they only work
// past certain driver versions.
/// Returns whether it is nvidia driver version at least.
pub fn is_nvidia_driver_version_at_least(threshold: i32) -> bool {
    static DRIVER_MAJOR: OnceLock<i32> = OnceLock::new();

    let driver_major = *DRIVER_MAJOR.get_or_init(|| {
        let mut driver_major = 0;
        if let Ok(driver_info) = fs::read("/sys/module/nvidia_drm/version") {
            let driver_info = String::from_utf8_lossy(&driver_info);
            if let Some(first_dot) = driver_info.find('.') {
                // Default to 0 if parsing fails
                driver_major = hyperwm_utils::string::stoi(&driver_info[..first_dot]).unwrap_or(0);
            }

            log!(Debug, "Parsed NVIDIA major version: {}", driver_major);
        }
        driver_major
    });

    driver_major >= threshold
}

pub fn binary_name_for_wl_client(client: Option<&Client>) -> Result<String, String> {
    let Some(client) = client else {
        return Err("client unknown".to_string());
    };

    let (pid, _, _) = client.get_credentials();

    binary_name_for_pid(pid)
}

pub fn binary_name_for_pid(pid: i32) -> Result<String, String> {
    if pid <= 0 {
        return Err("No pid for client".to_string());
    }

    let path = format!("/proc/{}/exe", pid as u64);

    match fs::canonicalize(&path) {
        Ok(full_path) => Ok(full_path.to_string_lossy().into_owned()),
        Err(_) => Err("canonical failed".to_string()),
    }
}

pub fn device_name_to_internal_string(input: &str) -> String {
    let bytes: Vec<u8> = input
        .bytes()
        .map(|ch| match ch {
            b' ' | b'\n' | b',' => b'-',
            _ => ch.to_ascii_lowercase(),
        })
        .collect();
    // ASCII-only changes keep valid UTF-8 valid.
    String::from_utf8(bytes).unwrap_or_default()
}

/// Whether the string is a truthy value ("1", or starting with "true", "yes" or "on").
pub fn truthy(str: &str) -> bool {
    if str == "1" {
        return true;
    }

    let lower = str.to_ascii_lowercase();
    ["true", "yes", "on"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}
