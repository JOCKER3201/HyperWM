// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Process helpers: /proc scans for the run marker and for descendants,
// signals, and the pre-exec setup of every child the harness starts.

//! Process helpers on /proc.

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

/// The variable that marks every process of one run; the sweep finds left
/// over processes by it.
pub const RUN_MARKER: &str = "HYPERWM_ACCEPTANCE_RUN";

/// Every pid in /proc.
pub fn all_pids() -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .collect()
}

/// The real uid of `pid` (from /proc/<pid>/status), if readable.
pub fn uid_of(pid: i32) -> Option<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// The parent pid and state letter of `pid` (from /proc/<pid>/stat).
pub fn stat_of(pid: i32) -> Option<(i32, char)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // the command name is in parentheses and may contain spaces
    let rest = &stat[stat.rfind(')')? + 2..];
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid = fields.next()?.parse().ok()?;
    Some((ppid, state))
}

/// The start time of `pid` in clock ticks since boot (field 22 of
/// /proc/<pid>/stat); together with the pid it identifies a process even
/// when pids are reused.
pub fn starttime_of(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 2..];
    // `rest` starts at field 3 (the state), so field 22 is index 19
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// The parent pid of `pid`.
pub fn ppid_of(pid: i32) -> Option<i32> {
    stat_of(pid).map(|(ppid, _)| ppid)
}

/// Whether `pid` exists and is not a zombie.
pub fn alive(pid: i32) -> bool {
    matches!(stat_of(pid), Some((_, state)) if state != 'Z' && state != 'X')
}

/// The environment of `pid` as `NAME=value` entries (empty when unreadable).
pub fn environ_of(pid: i32) -> Vec<String> {
    let Ok(data) = std::fs::read(format!("/proc/{pid}/environ")) else {
        return Vec::new();
    };
    data.split(|&b| b == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf8_lossy(e).into_owned())
        .collect()
}

/// Whether the environment of `pid` carries `HYPERWM_ACCEPTANCE_RUN=<run>`.
pub fn carries_run(pid: i32, run: &str) -> bool {
    let wanted = format!("{RUN_MARKER}={run}");
    environ_of(pid).contains(&wanted)
}

/// The command line of `pid`, arguments joined by spaces.
pub fn cmdline_of(pid: i32) -> String {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|d| {
            d.split(|&b| b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// Every live process whose ancestry reaches `root` (not `root` itself).
pub fn descendants(root: i32) -> Vec<i32> {
    let parents: Vec<(i32, i32)> = all_pids()
        .into_iter()
        .filter_map(|p| ppid_of(p).map(|pp| (p, pp)))
        .collect();
    let mut out = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for (pid, pp) in &parents {
            if *pp == parent && *pid != root && !out.contains(pid) {
                out.push(*pid);
                frontier.push(*pid);
            }
        }
    }
    out
}

/// Whether `ancestor` is `pid` or one of its ancestors.
pub fn has_ancestor(pid: i32, ancestor: i32) -> bool {
    let mut current = pid;
    for _ in 0..64 {
        if current == ancestor {
            return true;
        }
        match ppid_of(current) {
            Some(pp) if pp > 0 && pp != current => current = pp,
            _ => return false,
        }
    }
    false
}

/// Sends `signal` to `pid`; false when it failed.
pub fn signal(pid: i32, signal: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: kill(2) with a positive pid.
    unsafe { libc::kill(pid, signal) == 0 }
}

/// Sends `signal` to the process group `pgid`.
pub fn signal_group(pgid: i32, signal: i32) -> bool {
    if pgid <= 1 {
        return false;
    }
    // SAFETY: killpg(2) with a group id above 1.
    unsafe { libc::killpg(pgid, signal) == 0 }
}

/// Waits until `pid` is gone or a zombie, polling every 20 ms.
pub fn wait_gone(pid: i32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

/// Reaps any terminated child without blocking.
pub fn reap_children() {
    loop {
        let mut status = 0;
        // SAFETY: waitpid with WNOHANG on any child.
        let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
        if pid <= 0 {
            break;
        }
    }
}

/// SIGKILLs every live process of this uid that carries the run marker
/// `run`, except this process and its ancestors; returns the (pid, command
/// line) of each process killed.
pub fn sweep_run(run: &str) -> Vec<(i32, String)> {
    let me = std::process::id() as i32;
    // SAFETY: getuid(2) cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut killed = Vec::new();
    for pid in all_pids() {
        if pid == me || has_ancestor(me, pid) {
            continue;
        }
        if uid_of(pid) != Some(uid) || !alive(pid) || !carries_run(pid, run) {
            continue;
        }
        let cmd = cmdline_of(pid);
        if signal(pid, libc::SIGKILL) {
            killed.push((pid, cmd));
        }
    }
    for (pid, _) in &killed {
        wait_gone(*pid, Duration::from_secs(2));
    }
    reap_children();
    killed
}

/// The run ids carried by live processes of this uid (for `sweep
/// --all-own`), with their pids.
pub fn own_runs() -> Vec<(i32, String)> {
    // SAFETY: getuid(2) cannot fail.
    let uid = unsafe { libc::getuid() };
    let prefix = format!("{RUN_MARKER}=");
    let me = std::process::id() as i32;
    let mut out = Vec::new();
    for pid in all_pids() {
        if pid == me || uid_of(pid) != Some(uid) || !alive(pid) {
            continue;
        }
        if let Some(e) = environ_of(pid).iter().find(|e| e.starts_with(&prefix)) {
            out.push((pid, e[prefix.len()..].to_string()));
        }
    }
    out
}

/// Whether `pid` has an ancestor that is a runner (`hyperwm-acceptance`,
/// whatever its version): the run `pid` belongs to is still driven then.
pub fn has_runner_ancestor(pid: i32) -> bool {
    let mut current = pid;
    for _ in 0..64 {
        match ppid_of(current) {
            Some(pp) if pp > 1 && pp != current => current = pp,
            _ => return false,
        }
        let is_runner = std::fs::read(format!("/proc/{current}/cmdline"))
            .ok()
            .and_then(|d| d.split(|&b| b == 0).next().map(<[u8]>::to_vec))
            .and_then(|a| String::from_utf8(a).ok())
            .is_some_and(|a| a.rsplit('/').next() == Some("hyperwm-acceptance"));
        if is_runner {
            return true;
        }
    }
    false
}

/// Makes a command's child receive `SIGKILL` when the thread that started
/// it ends, and optionally start a process group of its own.
pub fn child_setup(command: &mut Command, new_group: bool) {
    // SAFETY: the closure runs between fork and exec and calls only
    // async-signal-safe functions (prctl, setpgid, getppid, _exit).
    unsafe {
        command.pre_exec(move || {
            let parent = libc::getppid();
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGKILL as libc::c_ulong,
                0,
                0,
                0,
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            // the parent may have died between fork and prctl
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            if new_group && libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Makes this process the reaper of its orphaned descendants.
pub fn become_subreaper() -> bool {
    // SAFETY: prctl with an integer argument.
    unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1 as libc::c_ulong, 0, 0, 0) == 0 }
}

/// SIGKILLs every descendant of this process, waits for them and reaps
/// them; returns how many there were.
pub fn kill_descendants() -> usize {
    let me = std::process::id() as i32;
    let list = descendants(me);
    for pid in &list {
        signal(*pid, libc::SIGKILL);
    }
    for pid in &list {
        wait_gone(*pid, Duration::from_secs(2));
    }
    reap_children();
    list.len()
}
