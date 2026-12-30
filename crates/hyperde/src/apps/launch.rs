// Starting an app in a leaf cgroup of its
// own (docs/BACKGROUND.md section 4, `Launch`; section 3.6 layer 5: the child's
// `oom_score_adj` back to 0). The child moves itself into the cgroup before it
// executes the program, so that every process it forks is charged there from
// the start.
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! Spawning into a cgroup.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use rustix::fs::{Mode, OFlags};

/// What to start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spawn {
    /// The program and its arguments.
    pub argv: Vec<String>,
    /// Variables added to HyperDE's environment.
    pub env: Vec<(String, String)>,
    /// The working directory (`None`: HyperDE's).
    pub working_directory: Option<PathBuf>,
    /// The leaf cgroup's `cgroup.procs` (`None`: no cgroup, the child stays
    /// in HyperDE's).
    pub cgroup_procs: Option<PathBuf>,
    /// procfs' root: the child writes 0 to `<proc>/self/oom_score_adj`
    /// (`None`: left as inherited).
    pub reset_oom_score_adj: Option<PathBuf>,
}

/// Writes a decimal number and a newline into a buffer without allocating (the child
/// between fork and exec may only make async-signal-safe calls).
fn format_u32(mut value: u32, buffer: &mut [u8; 11]) -> &[u8] {
    let mut i = buffer.len() - 1;
    buffer[i] = b'\n';
    loop {
        i -= 1;
        buffer[i] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    &buffer[i..]
}

/// Starts the program: a new process group, stdin from /dev/null, stdout
/// and stderr shared with HyperDE (the session's log). Between fork and
/// exec the child writes its own pid to the cgroup's `cgroup.procs`
/// (opened by the parent) and 0 to its `oom_score_adj`; failing either
/// does not stop the start.
pub fn spawn(spec: &Spawn) -> io::Result<Child> {
    let (program, args) = spec
        .argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command line"))?;
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).process_group(0);
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    if let Some(dir) = &spec.working_directory {
        command.current_dir(dir);
    }

    // Opened before the fork: the child only writes.
    let procs: Option<OwnedFd> = match &spec.cgroup_procs {
        Some(path) => Some(rustix::fs::open(
            path,
            OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o644),
        )?),
        None => None,
    };
    let oom_path: Option<CString> = spec
        .reset_oom_score_adj
        .as_ref()
        .and_then(|root| CString::new(root.join("self/oom_score_adj").as_os_str().as_bytes()).ok());

    // SAFETY: the hook runs in the forked child before exec. It only calls
    // getpid, write and open/close through rustix (raw system calls, which
    // are async-signal-safe), formats into a stack buffer and touches no
    // lock or allocator.
    unsafe {
        command.pre_exec(move || {
            if let Some(fd) = &procs {
                let mut buffer = [0u8; 11];
                let pid = rustix::process::getpid().as_raw_nonzero().get() as u32;
                let _ = rustix::io::write(fd.as_fd(), format_u32(pid, &mut buffer));
            }
            if let Some(path) = &oom_path
                && let Ok(fd) = rustix::fs::open(
                    path.as_c_str(),
                    OFlags::WRONLY | OFlags::TRUNC | OFlags::CLOEXEC,
                    Mode::empty(),
                )
            {
                let _ = rustix::io::write(&fd, b"0");
            }
            Ok(())
        });
    }
    command.spawn()
}

/// The environment of an app started with an activation token: the token
/// as `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`.
pub fn activation_env(token: &str) -> Vec<(String, String)> {
    if token.is_empty() {
        return Vec::new();
    }
    vec![
        ("XDG_ACTIVATION_TOKEN".to_owned(), token.to_owned()),
        ("DESKTOP_STARTUP_ID".to_owned(), token.to_owned()),
    ]
}

/// `KEY=VALUE` entries as pairs (entries without `=` or with an empty key
/// are skipped).
pub fn parse_env(entries: &[String]) -> Vec<(String, String)> {
    entries
        .iter()
        .filter_map(|e| {
            let (k, v) = e.split_once('=')?;
            (!k.is_empty()).then(|| (k.to_owned(), v.to_owned()))
        })
        .collect()
}

/// A name usable as a cgroup directory: `[A-Za-z0-9._-]`, other characters
/// as `_`, at most 64 bytes, never starting with a dot.
pub fn cgroup_name(text: &str) -> String {
    let mut name: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if name.is_empty() {
        name.push_str("app");
    }
    if name.starts_with('.') {
        name.replace_range(0..1, "_");
    }
    name
}

/// The base name of a command line's program (the app id of a
/// `LaunchCommand` without one).
pub fn command_app_id(command: &str) -> String {
    let first = command
        .split_whitespace()
        .find(|w| !w.contains('=') && *w != "env" && *w != "exec")
        .unwrap_or("command");
    Path::new(first)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "command".to_owned())
}
