// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// DelegateCgroup of org.hyperde.Memory1, the
// privileged setup that docs/BACKGROUND.md section 7 ("Expected constraints")
// asks for on a session without a systemd user manager. An unprivileged
// session manager can create child cgroups only in a subtree delegated to it
// (Documentation/admin-guide/cgroup-v2.rst, "Delegation"): the directory and
// its cgroup.procs, cgroup.subtree_control, cgroup.freeze and cgroup.kill owned
// by the user, with the memory, cpu and io controllers enabled in the
// parent's cgroup.subtree_control. memory.low protects a cgroup only up to
// what every ancestor's memory.low allows (section 3.6, layer 2), so the helper
// sets it on the ancestors and on the delegated root.
//
// Like ProtectProcesses, the helper acts only for the caller itself: the
// cgroup is named after the caller's user and login session, the files go to
// the caller's user, and the only processes moved into it are the caller and
// its own descendants of the same user that shared its cgroup (a session that
// does not wait for the answer has started its compositor by then, and the
// user could not move it into the delegated cgroup afterwards).
//
// Where the cgroup lies matters to elogind: it tells a process's login
// session by the first component of the process's cgroup path (its sessions
// are top-level cgroups named by their ids, `/3`, `/c2`), and polkit asks
// elogind. A cgroup outside the session's own (`/hyperde/...`) would take the
// compositor, the shell in its process, HyperDE and every app out of their
// session: polkit then refuses the shell's authentication agent ("Passed
// session and the session the caller is in differs") and treats the apps as
// outside an active session. So, when the caller sits in such a session
// cgroup, the delegated cgroup is a child of it (`/3/hyperde`); the other
// processes of the session cgroup (the display manager's session process)
// move to a sibling leaf (`/3/login`), which stays root's, because the
// no-internal-process rule lets the session cgroup pass the controllers on
// only while it holds no process itself. Both stay inside the session's
// cgroup, so no process changes its session. Elsewhere (a caller started
// outside a login session, or a layout that is not elogind's) the cgroup is
// `/hyperde/user-<uid>/session-<id>` as before.

//! Delegating a cgroup subtree to a login session.

use std::collections::HashMap;

use zbus::fdo;
use zbus::zvariant::OwnedValue;

use super::authority::Credentials;
use super::kernel::{string_array, string_value};
use super::protect::{self, ProcInfo};
use super::system::Fs;

/// Where the unified cgroup hierarchy is mounted.
pub const CGROUP_MOUNT: &str = "/sys/fs/cgroup";
/// The helper's own top-level cgroup, for callers outside a login session's
/// cgroup: `/hyperde/user-<uid>/<session>`.
pub const TOP: &str = "hyperde";
/// The controllers HyperDE's background apps need below the delegated cgroup
/// (cpu for napping, io for `io.weight`, memory for `memory.low`, `.high` and
/// `.reclaim`).
pub const CONTROLLERS: [&str; 3] = ["cpu", "io", "memory"];
/// The files the delegatee must own (cgroup-v2.rst, "Model of delegation",
/// plus the freezer and the kill switch HyperDE uses).
pub const DELEGATED_FILES: [&str; 4] = [
    "cgroup.procs",
    "cgroup.subtree_control",
    "cgroup.freeze",
    "cgroup.kill",
];
/// How deep stale session cgroups are searched for empty cgroups to remove.
const PRUNE_DEPTH: usize = 6;
/// The delegated cgroup's name below a login session's own cgroup.
pub const SESSION_CHILD: &str = "hyperde";
/// The leaf below a login session's own cgroup that takes the processes the
/// session cgroup held besides the caller (the display manager's session
/// process); it stays root's.
pub const LOGIN_LEAF: &str = "login";
/// Where elogind (and systemd-logind) keep a record per login session, with
/// the session's user in a `UID=` line.
pub const LOGIN_SESSIONS: &str = "/run/systemd/sessions";
/// How often the session cgroup's processes are moved to the login leaf when
/// new ones keep appearing (a fork between the listing and the move).
const EMPTY_ROUNDS: usize = 3;
/// `errno` of a process that ended between the listing and the move.
const ESRCH: i32 = 3;

/// What a request did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delegation {
    /// The delegated cgroup below the cgroup mount, with a leading `/`.
    pub path: String,
    /// The helper created it.
    pub created: bool,
    /// The caller was moved into it.
    pub moved: bool,
    /// The controllers the delegated cgroup has for its children.
    pub controllers: Vec<String>,
    /// What could not be done and is not fatal.
    pub warnings: Vec<String>,
}

impl Delegation {
    /// The result dictionary of the D-Bus method (`hyperde_dbus::memory`,
    /// "The delegated cgroup subtree").
    pub fn to_dict(&self) -> HashMap<String, OwnedValue> {
        HashMap::from([
            ("path".to_owned(), string_value(&self.path)),
            ("created".to_owned(), OwnedValue::from(self.created)),
            ("moved".to_owned(), OwnedValue::from(self.moved)),
            ("controllers".to_owned(), string_array(&self.controllers)),
            ("warnings".to_owned(), string_array(&self.warnings)),
        ])
    }
}

/// The components of a cgroup path (`/a/b` gives `a`, `b`; `/` gives none).
/// `None` for a path with an empty, `.` or `..` component, or one that does
/// not start with `/`.
fn components(path: &str) -> Option<Vec<String>> {
    let rest = path.strip_prefix('/')?;
    if rest.is_empty() {
        return Some(Vec::new());
    }
    let parts: Vec<&str> = rest.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains('\0'))
    {
        return None;
    }
    Some(parts.into_iter().map(str::to_owned).collect())
}

/// The cgroup of a process: `0::/path` in `/proc/<pid>/cgroup`, without the
/// ` (deleted)` the kernel appends for a removed one.
fn cgroup_of(fs: &dyn Fs, pid: u32) -> Option<Vec<String>> {
    let text = fs.read_to_string(&format!("/proc/{pid}/cgroup")).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("0::"))?;
    components(
        line.trim()
            .strip_suffix(" (deleted)")
            .unwrap_or(line.trim()),
    )
}

/// The directory of a cgroup in the file system.
fn dir(parts: &[String]) -> String {
    if parts.is_empty() {
        CGROUP_MOUNT.to_owned()
    } else {
        format!("{CGROUP_MOUNT}/{}", parts.join("/"))
    }
}

/// The cgroup path as the result names it.
fn display(parts: &[String]) -> String {
    format!("/{}", parts.join("/"))
}

/// Whether the cgroup is already delegated to `uid`: its directory and its
/// four delegation files are the user's (a session under a systemd user
/// manager, or an earlier call).
fn delegated_to(fs: &dyn Fs, parts: &[String], uid: u32) -> bool {
    if parts.is_empty() {
        return false;
    }
    let base = dir(parts);
    fs.owner(&base).is_ok_and(|o| o == uid)
        && DELEGATED_FILES
            .iter()
            .all(|f| fs.owner(&format!("{base}/{f}")).is_ok_and(|o| o == uid))
}

/// Gives a file to `uid` unless it is theirs already.
fn give(fs: &dyn Fs, path: &str, uid: u32) -> std::io::Result<()> {
    if fs.owner(path).is_ok_and(|o| o == uid) {
        return Ok(());
    }
    fs.chown(path, uid)
}

/// The cgroup this helper makes for the caller: below the helper's top-level
/// cgroup, one per user and per login session. Without an audit session id
/// (4294967295: no `pam_loginuid`) the caller's process names it.
fn layout(fs: &dyn Fs, caller: Credentials) -> Vec<String> {
    let leaf = match protect::session_id(fs, caller.pid) {
        Some(id) => format!("session-{id}"),
        None => format!("pid-{}", caller.pid),
    };
    vec![TOP.to_owned(), format!("user-{}", caller.uid), leaf]
}

/// The caller's login session's own cgroup, when the caller sits in one of
/// elogind's flat layout: the top-level cgroup of the caller's cgroup path,
/// when it is named after the caller's audit session id (elogind names a
/// session so when the login has one) or when the login manager's record of
/// a session by that name gives it to the caller's user.
fn login_session_cgroup(fs: &dyn Fs, caller: Credentials, current: &[String]) -> Option<String> {
    let name = current.first()?;
    if protect::session_id(fs, caller.pid).is_some_and(|id| id.to_string() == *name) {
        return Some(name.clone());
    }
    let record = fs
        .read_to_string(&format!("{LOGIN_SESSIONS}/{name}"))
        .ok()?;
    record
        .lines()
        .filter_map(|l| l.strip_prefix("UID="))
        .any(|uid| uid.trim().parse::<u32>().ok() == Some(caller.uid))
        .then(|| name.clone())
}

/// Moves the processes of the cgroup at `from` (its own, not those of its
/// children) into the leaf at `leaf`, so that `from` can pass controllers on.
/// A process that ended meanwhile is fine; one that cannot be moved, or new
/// ones that keep appearing, are a warning (the controllers then stay off
/// below `from`, which the warning of [`prepare_ancestor`] says too).
fn empty_into_leaf(fs: &dyn Fs, from: &[String], leaf: &[String], warnings: &mut Vec<String>) {
    let procs = format!("{}/cgroup.procs", dir(from));
    let target = format!("{}/cgroup.procs", dir(leaf));
    for _ in 0..EMPTY_ROUNDS {
        let pids = words(fs, &procs);
        if pids.is_empty() {
            return;
        }
        for pid in pids {
            if let Err(e) = fs.write(&target, &pid)
                && e.raw_os_error() != Some(ESRCH)
            {
                warnings.push(format!(
                    "cannot move process {pid} from {} to {}: {e}",
                    display(from),
                    display(leaf)
                ));
                return;
            }
        }
    }
    if !words(fs, &procs).is_empty() {
        warnings.push(format!(
            "new processes keep appearing in {}; they stay there",
            display(from)
        ));
    }
}

/// Moves the caller's own descendants that sit in the cgroup at `from` (its
/// own list) into `target`, after the caller. A session that does not wait
/// for the answer has started the compositor and its first services by then,
/// and only the helper can still move them: the user may move a process only
/// between two cgroups whose common ancestor's `cgroup.procs` is the user's,
/// and the caller's former cgroup lies outside the delegated one. Like the
/// caller, only processes of the caller's user by all four ids follow; a
/// process id that went to another process during the move goes to `back`.
/// Returns the processes moved.
fn move_descendants(
    fs: &dyn Fs,
    caller: Credentials,
    from: &[String],
    target: &[String],
    back: &[String],
    warnings: &mut Vec<String>,
) -> Vec<u32> {
    let procs = format!("{}/cgroup.procs", dir(target));
    let mut moved = Vec::new();
    for pid in words(fs, &format!("{}/cgroup.procs", dir(from))) {
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if pid == caller.pid {
            continue;
        }
        let Some(before) = protect::info(fs, pid) else {
            continue;
        };
        if before.uid != Some(caller.uid) || !protect::descends_from(fs, pid, caller.pid) {
            continue;
        }
        if let Err(e) = fs.write(&procs, &pid.to_string()) {
            if e.raw_os_error() != Some(ESRCH) {
                warnings.push(format!(
                    "cannot move process {pid} of the caller from {} to {}: {e}",
                    display(from),
                    display(target)
                ));
            }
            continue;
        }
        let same = protect::info(fs, pid)
            .is_some_and(|p| p.start == before.start && p.uid == Some(caller.uid));
        if same {
            moved.push(pid);
        } else {
            let _ = fs.write(&format!("{}/cgroup.procs", dir(back)), &pid.to_string());
        }
    }
    moved
}

fn is_prefix(prefix: &[String], whole: &[String]) -> bool {
    whole.len() >= prefix.len() && whole[..prefix.len()] == *prefix
}

/// The caller's process, if it is the caller's user's and nothing else.
fn check_caller(fs: &dyn Fs, caller: Credentials) -> fdo::Result<ProcInfo> {
    if caller.uid == 0 {
        return Err(fdo::Error::AccessDenied("root needs no delegation".into()));
    }
    if caller.pid <= 1 || caller.pid > protect::PID_MAX_LIMIT {
        return Err(fdo::Error::InvalidArgs(format!(
            "{} is not a process id",
            caller.pid
        )));
    }
    let Some(process) = protect::info(fs, caller.pid) else {
        return Err(fdo::Error::InvalidArgs(
            "the caller's process does not exist".into(),
        ));
    };
    if process.uid != Some(caller.uid) {
        return Err(fdo::Error::AccessDenied(
            "the caller's process has other real, effective, saved or filesystem user ids".into(),
        ));
    }
    Ok(process)
}

/// Reads a control file's words.
fn words(fs: &dyn Fs, path: &str) -> Vec<String> {
    fs.read_to_string(path)
        .map(|t| t.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Enables `+cpu +io +memory` for the children of the cgroup at `parts`
/// (one write each, so that a missing controller does not stop the others)
/// and sets `memory.low` to `max` where `protect` says so.
fn prepare_ancestor(fs: &dyn Fs, parts: &[String], protect: bool, warnings: &mut Vec<String>) {
    let base = dir(parts);
    let available = words(fs, &format!("{base}/cgroup.controllers"));
    let enabled = words(fs, &format!("{base}/cgroup.subtree_control"));
    for controller in CONTROLLERS {
        if enabled.iter().any(|c| c == controller) {
            continue;
        }
        if !available.iter().any(|c| c == controller) {
            warnings.push(format!(
                "the controller {controller} is not available in {}",
                display(parts)
            ));
            continue;
        }
        if let Err(e) = fs.write(
            &format!("{base}/cgroup.subtree_control"),
            &format!("+{controller}"),
        ) {
            warnings.push(format!(
                "cannot enable {controller} below {}: {e}",
                display(parts)
            ));
        }
    }
    if protect {
        set_memory_low_max(fs, parts, warnings);
    }
}

/// `memory.low` of the cgroup at `parts` to `max`: its children's finite
/// values then count in full (a leaf's `memory.low` counts only up to what
/// every ancestor's allows). A value another program raised is not lowered.
fn set_memory_low_max(fs: &dyn Fs, parts: &[String], warnings: &mut Vec<String>) {
    let path = format!("{}/memory.low", dir(parts));
    match fs.read_to_string(&path) {
        Ok(text) if text.trim() == "max" => {}
        Ok(_) => {
            if let Err(e) = fs.write(&path, "max") {
                warnings.push(format!("cannot set memory.low of {}: {e}", display(parts)));
            }
        }
        Err(e) => warnings.push(format!(
            "memory.low of {} is not available ({e}); a hierarchy mounted with memory_recursiveprot needs none",
            display(parts)
        )),
    }
}

/// Removes the cgroups below `parts` that hold no process, children first.
/// Only called for a subtree `cgroup.events` reports as unpopulated, so a
/// live session's cgroups are never taken apart.
fn remove_empty(fs: &dyn Fs, parts: &[String], depth: usize) {
    let base = dir(parts);
    if depth > 0
        && let Ok(names) = fs.read_dir(&base)
    {
        for name in names {
            let mut child = parts.to_vec();
            child.push(name);
            if fs.is_dir(&dir(&child)) {
                remove_empty(fs, &child, depth - 1);
            }
        }
    }
    let _ = fs.remove_dir(&base);
}

/// Removes the cgroups of earlier login sessions of the same user that
/// ended (no process left in them or below): one per login would pile up.
fn prune(fs: &dyn Fs, user: &[String], keep: &str) {
    let Ok(names) = fs.read_dir(&dir(user)) else {
        return;
    };
    for name in names {
        if name == keep || !(name.starts_with("session-") || name.starts_with("pid-")) {
            continue;
        }
        let mut stale = user.to_vec();
        stale.push(name);
        if !fs.is_dir(&dir(&stale)) {
            continue;
        }
        let populated = fs
            .read_to_string(&format!("{}/cgroup.events", dir(&stale)))
            .map(|t| {
                t.lines()
                    .any(|l| l.split_whitespace().eq(["populated", "0"]))
            })
            .unwrap_or(false);
        if populated {
            remove_empty(fs, &stale, PRUNE_DEPTH);
        }
    }
}

/// Delegates a cgroup subtree to `caller`'s login session and moves the
/// caller into it. See the module documentation and
/// `hyperde_dbus::memory` ("The delegated cgroup subtree").
///
/// The caller's cgroup is the delegated one when it is delegated to the
/// caller's user already (a systemd user manager's, or an earlier call's);
/// otherwise it is `/<session>/hyperde` below the caller's login session's
/// own cgroup (elogind's layout), or `/hyperde/user-<uid>/session-<id>`
/// elsewhere, made here. The caller's descendants of its own user that sat
/// in its cgroup move with it; others the caller started elsewhere stay
/// where they were started.
pub fn delegate(fs: &dyn Fs, caller: Credentials) -> fdo::Result<Delegation> {
    let started = check_caller(fs, caller)?;
    let Some(current) = cgroup_of(fs, caller.pid) else {
        return Err(fdo::Error::Failed(
            "the caller has no cgroup v2 membership (the unified hierarchy is not mounted)".into(),
        ));
    };
    // Below the login session's own cgroup when there is one, so that no
    // process leaves its session (module documentation).
    let session = login_session_cgroup(fs, caller, &current);
    let wanted = match &session {
        Some(name) => vec![name.clone(), SESSION_CHILD.to_owned()],
        None => layout(fs, caller),
    };
    // Where the delegated cgroup is: the caller's own when it is the one an
    // earlier call made (or below it, once the apps' setup made leaves), a
    // cgroup delegated to the user before, or a new one.
    let target = if is_prefix(&wanted, &current) {
        wanted.clone()
    } else if delegated_to(fs, &current, caller.uid) {
        current.clone()
    } else {
        wanted.clone()
    };
    // The leaf for the rest of the session cgroup, when the delegated cgroup
    // is made below it.
    let login_leaf = session
        .as_ref()
        .filter(|_| target == wanted)
        .map(|name| vec![name.clone(), LOGIN_LEAF.to_owned()]);
    let mut result = Delegation {
        path: display(&target),
        ..Delegation::default()
    };

    // The cgroups on the way, root first: each needs the controllers from
    // its own parent before it can pass them on.
    for depth in 1..=target.len() {
        let path = dir(&target[..depth]);
        if fs.is_dir(&path) {
            continue;
        }
        fs.create_dir(&path).map_err(|e| {
            fdo::Error::Failed(format!(
                "cannot create the cgroup {}: {e}",
                display(&target[..depth])
            ))
        })?;
        if depth == target.len() {
            result.created = true;
        }
    }
    if let Some(leaf) = &login_leaf {
        fs.create_dir(&dir(leaf)).map_err(|e| {
            fdo::Error::Failed(format!("cannot create the cgroup {}: {e}", display(leaf)))
        })?;
    }

    // The caller goes in before the user gets the cgroup. Its process id may
    // have gone to another process between the check and the move, and the
    // check after the move sends such a process back; until then it must not
    // sit in a cgroup whose cgroup.kill and cgroup.freeze its user already
    // holds (with a cgroup this call made, it does not; a cgroup an earlier
    // call delegated is the user's already, and only the check after the move
    // is left for it). Moving a process out of the delegated cgroup into its
    // parent's own would break the no-internal-process rule; the caller is
    // moved only when it is not inside the delegated cgroup.
    //
    // Below a login session's cgroup the caller moves first and the rest of
    // the session cgroup goes to the login leaf, since the session cgroup
    // can pass the controllers on only once it holds no process itself;
    // elsewhere the ancestors get the controllers first and the caller moves
    // after them.
    //
    // The caller's own descendants in its former cgroup follow it (see
    // `move_descendants`): a session that did not wait for the answer
    // started the compositor meanwhile, and it must not end up in the
    // root-owned login leaf or outside the delegated cgroup for good.
    let moved_back_to = login_leaf.clone().unwrap_or_else(|| current.clone());
    let mut descendants = Vec::new();
    if let Some(leaf) = &login_leaf {
        if !is_prefix(&target, &current) {
            move_caller(fs, caller, &started, &current, &target)?;
            result.moved = true;
            descendants =
                move_descendants(fs, caller, &current, &target, leaf, &mut result.warnings);
        }
        empty_into_leaf(fs, &target[..1], leaf, &mut result.warnings);
    }
    for depth in 0..target.len() {
        // The root cgroup has no memory.low; the others are protected.
        prepare_ancestor(fs, &target[..depth], depth > 0, &mut result.warnings);
    }
    set_memory_low_max(fs, &target, &mut result.warnings);
    if login_leaf.is_none() && !is_prefix(&target, &current) {
        move_caller(fs, caller, &started, &current, &target)?;
        result.moved = true;
        descendants = move_descendants(
            fs,
            caller,
            &current,
            &target,
            &current,
            &mut result.warnings,
        );
    }

    // The delegatee's files. cgroup.freeze and cgroup.kill come with newer
    // kernels (5.2, 5.14): without them the user manager still works, but
    // freezing and cgroup.kill do not, which is the caller's to know.
    let base = dir(&target);
    if let Err(error) = give_delegated(fs, &target, caller.uid, &mut result.warnings) {
        if result.moved {
            // Not left in a cgroup it cannot use (and, below a session
            // cgroup that passes controllers on now, not back in it); nor
            // are its descendants.
            let back = format!("{}/cgroup.procs", dir(&moved_back_to));
            let _ = fs.write(&back, &caller.pid.to_string());
            for pid in &descendants {
                let _ = fs.write(&back, &pid.to_string());
            }
        }
        return Err(error);
    }
    result.controllers = words(fs, &format!("{base}/cgroup.controllers"))
        .into_iter()
        .filter(|c| CONTROLLERS.contains(&c.as_str()))
        .collect();
    let user = [TOP.to_owned(), format!("user-{}", caller.uid)];
    if login_leaf.is_some() {
        // The empty cgroups an earlier helper made outside the sessions.
        prune(fs, &user, "");
    } else if target == wanted {
        prune(fs, &target[..2], &target[2]);
    }
    Ok(result)
}

/// Gives the cgroup at `target` and its four delegation files to `uid`; a
/// kernel without cgroup.freeze or cgroup.kill is a warning.
fn give_delegated(
    fs: &dyn Fs,
    target: &[String],
    uid: u32,
    warnings: &mut Vec<String>,
) -> fdo::Result<()> {
    let base = dir(target);
    give(fs, &base, uid).map_err(|e| {
        fdo::Error::Failed(format!(
            "cannot give {} to the caller's user: {e}",
            display(target)
        ))
    })?;
    for file in DELEGATED_FILES {
        let path = format!("{base}/{file}");
        match give(fs, &path, uid) {
            Ok(()) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && matches!(file, "cgroup.freeze" | "cgroup.kill") =>
            {
                warnings.push(format!(
                    "the kernel has no {file}; the freezer and the kill switch do not work"
                ));
            }
            Err(e) => {
                return Err(fdo::Error::Failed(format!(
                    "cannot give {file} of {} to the caller's user: {e}",
                    display(target)
                )));
            }
        }
    }
    Ok(())
}

/// Moves the caller into `target`. The process id may have been reused
/// between the check and the write: the same process has the same start time
/// and user; when it is not, it goes back where it was.
/// `back` is where a process that changed goes: where it was, unless that
/// cannot take a process any more.
fn move_caller(
    fs: &dyn Fs,
    caller: Credentials,
    started: &ProcInfo,
    back: &[String],
    target: &[String],
) -> fdo::Result<()> {
    let same = |fs: &dyn Fs| {
        protect::info(fs, caller.pid)
            .is_some_and(|p| p.start == started.start && p.uid == Some(caller.uid))
    };
    if !same(fs) {
        return Err(fdo::Error::InvalidArgs(
            "the caller's process ended or changed".into(),
        ));
    }
    let procs = format!("{}/cgroup.procs", dir(target));
    fs.write(&procs, &caller.pid.to_string()).map_err(|e| {
        fdo::Error::Failed(format!(
            "cannot move the caller into {}: {e}",
            display(target)
        ))
    })?;
    if !same(fs) {
        let _ = fs.write(
            &format!("{}/cgroup.procs", dir(back)),
            &caller.pid.to_string(),
        );
        return Err(fdo::Error::Failed(
            "the process ended or changed while it was moved".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(path: &str) -> Vec<String> {
        components(path).unwrap()
    }

    #[test]
    fn paths_are_split_and_dangerous_ones_refused() {
        assert_eq!(parts("/"), Vec::<String>::new());
        assert_eq!(parts("/a/b-1"), ["a", "b-1"]);
        for bad in ["a/b", "/a//b", "/a/../b", "/a/./b", "/a/", ""] {
            assert_eq!(components(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_prefix_is_a_whole_leading_run_of_components() {
        assert!(is_prefix(&parts("/a/b"), &parts("/a/b/c")));
        assert!(is_prefix(&parts("/a/b"), &parts("/a/b")));
        assert!(!is_prefix(&parts("/a/b"), &parts("/a")));
        assert!(!is_prefix(&parts("/a/b"), &parts("/a/bc")));
    }

    #[test]
    fn directories_and_names() {
        assert_eq!(dir(&[]), "/sys/fs/cgroup");
        assert_eq!(
            dir(&parts("/hyperde/user-7")),
            "/sys/fs/cgroup/hyperde/user-7"
        );
        assert_eq!(display(&parts("/hyperde/user-7")), "/hyperde/user-7");
    }
}
