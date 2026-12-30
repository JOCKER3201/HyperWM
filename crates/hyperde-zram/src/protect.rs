// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// ProtectProcesses of org.hyperde.Memory1
// (docs/BACKGROUND.md section 3.6, layer 5): the session's compositor, shell
// and session manager get a moderately negative oom_score_adj, which needs
// CAP_SYS_RESOURCE, so a root helper writes it on request. Because a user
// could otherwise shield a memory hog of their own, the helper accepts only
// processes that are the caller itself or its descendants, owned by the
// caller's user and in its login session.

//! Protecting the session's processes against the OOM killer.

use zbus::fdo;

use super::authority::Credentials;
use super::system::Fs;

/// The value the protected processes get: the OOM killer counts a process's
/// score down by this much per mille of the memory, so it takes a process of
/// the same size as another one last, but still takes a runaway one.
pub const PROTECTED_OOM_SCORE_ADJ: i32 = -300;
/// The most processes one request names.
pub const MAX_PIDS: usize = 16;
/// The highest process id Linux allows.
pub const PID_MAX_LIMIT: u32 = 4_194_304;
/// How many parents are followed looking for the caller.
const MAX_DEPTH: usize = 64;

/// What `/proc/<pid>` says about a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcInfo {
    /// The user, when real, effective, saved and filesystem ids agree.
    pub uid: Option<u32>,
    /// The parent.
    pub ppid: u32,
    /// When it started (clock ticks since boot), which tells a process from
    /// a later one with the same id.
    pub start: u64,
}

/// Parses the `Uid:` line of `/proc/<pid>/status`: the user when the four
/// ids are equal.
pub fn parse_uid(status: &str) -> Option<u32> {
    let line = status.lines().find_map(|l| l.strip_prefix("Uid:"))?;
    let ids: Vec<u32> = line
        .split_whitespace()
        .map(|w| w.parse().ok())
        .collect::<Option<_>>()?;
    match ids.as_slice() {
        [a, b, c, d] if a == b && b == c && c == d => Some(*a),
        _ => None,
    }
}

/// Parses `/proc/<pid>/stat`: `(ppid, starttime)`. The command name may
/// contain spaces and parentheses, so the fields are counted after the last
/// closing parenthesis.
pub fn parse_stat(stat: &str) -> Option<(u32, u64)> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // fields[0] is field 3 (state); ppid is field 4, starttime field 22.
    let ppid = fields.get(1)?.parse().ok()?;
    let start = fields.get(19)?.parse().ok()?;
    Some((ppid, start))
}

pub(super) fn info(fs: &dyn Fs, pid: u32) -> Option<ProcInfo> {
    let status = fs.read_to_string(&format!("/proc/{pid}/status")).ok()?;
    let stat = fs.read_to_string(&format!("/proc/{pid}/stat")).ok()?;
    let (ppid, start) = parse_stat(&stat)?;
    Some(ProcInfo {
        uid: parse_uid(&status),
        ppid,
        start,
    })
}

/// The audit session id (`/proc/<pid>/sessionid`), when the kernel has one
/// for the process (4294967295 means none).
pub(super) fn session_id(fs: &dyn Fs, pid: u32) -> Option<u32> {
    let id: u32 = fs
        .read_to_string(&format!("/proc/{pid}/sessionid"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    (id != u32::MAX).then_some(id)
}

/// What a validated process is, for the write.
struct Target {
    pid: u32,
    start: u64,
}

/// Validates and protects `pids` on behalf of `caller`. Either every
/// process is accepted or none is changed; a process that ends between the
/// check and the write is reported after the others were done.
pub fn protect(fs: &dyn Fs, caller: Credentials, pids: &[u32]) -> fdo::Result<()> {
    if pids.len() > MAX_PIDS {
        return Err(fdo::Error::InvalidArgs(format!(
            "at most {MAX_PIDS} processes at a time"
        )));
    }
    let mut targets: Vec<Target> = Vec::new();
    for &pid in pids {
        if pid <= 1 || pid > PID_MAX_LIMIT {
            return Err(fdo::Error::InvalidArgs(format!(
                "{pid} is not a process id"
            )));
        }
        if targets.iter().any(|t| t.pid == pid) {
            continue;
        }
        let Some(process) = info(fs, pid) else {
            return Err(fdo::Error::InvalidArgs(format!(
                "process {pid} does not exist"
            )));
        };
        if process.uid != Some(caller.uid) {
            return Err(fdo::Error::AccessDenied(format!(
                "process {pid} does not belong to the caller"
            )));
        }
        if !descends_from(fs, pid, caller.pid) {
            return Err(fdo::Error::AccessDenied(format!(
                "process {pid} is not the caller or one of its descendants"
            )));
        }
        if let (Some(theirs), Some(ours)) = (session_id(fs, pid), session_id(fs, caller.pid))
            && theirs != ours
        {
            return Err(fdo::Error::AccessDenied(format!(
                "process {pid} is not in the caller's login session"
            )));
        }
        targets.push(Target {
            pid,
            start: process.start,
        });
    }
    let mut failed: Vec<String> = Vec::new();
    for target in &targets {
        if let Err(message) = write_adjustment(fs, caller.uid, target) {
            failed.push(format!("process {}: {message}", target.pid));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(fdo::Error::Failed(failed.join("; ")))
    }
}

/// Whether `pid` is `ancestor` or has it among its parents.
pub(super) fn descends_from(fs: &dyn Fs, pid: u32, ancestor: u32) -> bool {
    let mut current = pid;
    for _ in 0..MAX_DEPTH {
        if current == ancestor {
            return true;
        }
        match info(fs, current) {
            Some(p) if p.ppid > 1 => current = p.ppid,
            _ => return false,
        }
    }
    false
}

fn write_adjustment(fs: &dyn Fs, uid: u32, target: &Target) -> Result<(), String> {
    let path = format!("/proc/{}/oom_score_adj", target.pid);
    let current: i32 = fs
        .read_to_string(&path)
        .map_err(|e| format!("reading oom_score_adj: {e}"))?
        .trim()
        .parse()
        .map_err(|_| "unreadable oom_score_adj".to_owned())?;
    if current <= PROTECTED_OOM_SCORE_ADJ {
        // Already protected at least as much; never raised again.
        return Ok(());
    }
    fs.write(&path, &PROTECTED_OOM_SCORE_ADJ.to_string())
        .map_err(|e| format!("writing oom_score_adj: {e}"))?;
    // The process id may have been reused between the check and the write:
    // the same process has the same start time and owner.
    let same = info(fs, target.pid).is_some_and(|p| p.start == target.start && p.uid == Some(uid));
    if !same {
        let _ = fs.write(&path, &current.to_string());
        return Err("the process ended or changed while it was protected".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_needs_four_equal_ids() {
        assert_eq!(
            parse_uid("Name:\tx\nUid:\t1000\t1000\t1000\t1000\n"),
            Some(1000)
        );
        assert_eq!(parse_uid("Uid:\t1000\t0\t1000\t1000\n"), None);
        assert_eq!(parse_uid("Uid:\t1000\t1000\n"), None);
        assert_eq!(parse_uid("Gid:\t1000\t1000\t1000\t1000\n"), None);
    }

    #[test]
    fn stat_is_counted_after_the_last_parenthesis() {
        // pid (comm) state ppid pgrp session tty tpgid flags minflt cminflt
        // majflt cmajflt utime stime cutime cstime priority nice threads
        // itrealvalue starttime ...
        let stat = "42 (a (b) c) S 7 42 42 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1000 10";
        assert_eq!(parse_stat(stat), Some((7, 987_654)));
        assert_eq!(parse_stat("42 (x) S 7"), None);
        assert_eq!(parse_stat("no parenthesis"), None);
    }
}
