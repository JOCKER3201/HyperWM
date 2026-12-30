// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The stand-in "Xwayland" of the acceptance harness: the compositor runs it
// as its Xwayland binary when a group asks for the real X server
// (HYPERWM_ACCEPTANCE_XWAYLAND=1, see hyperwm_acceptance_launch). It runs
// the real Xwayland in private namespaces so that the X server never
// touches the host:
//
// - a user namespace (the caller's uid and gid mapped to themselves) that
//   owns the other namespaces;
// - a mount namespace whose /tmp and /var/tmp are the private directory
//   named by HYPERWM_ACCEPTANCE_XWAYLAND_TMP (Xwayland writes its compiled
//   keymap there, and any socket it might create under /tmp/.X11-unix lands
//   there too), and whose /dev/dri is an empty tmpfs (no GPU node can be
//   opened);
// - a network namespace, so that no abstract socket the server might create
//   is visible in the host's network namespace (the compositor passes the
//   listening sockets, which are path sockets in the runtime directory, as
//   inherited descriptors; they keep working).
//
// Glamor is switched off (XWAYLAND_NO_GLAMOR=1) and DISPLAY is removed
// from the server's environment. Core dumps are disabled
// (RLIMIT_CORE soft and hard 0): the compositor passes -core, and Xwayland
// aborts when its Wayland connection goes away at teardown. The inherited
// descriptors and the arguments pass through unchanged to the exec of
// /usr/bin/Xwayland (or HYPERWM_ACCEPTANCE_XWAYLAND_BINARY).
//
// Exit code 2 when the private directory is not set, 77 when the namespaces
// cannot be set up.

use std::ffi::CString;
use std::os::unix::process::CommandExt;
use std::process::Command;

const PREFIX: &str = "hyperwm-acceptance-xwayland";

fn fail(what: &str) -> ! {
    eprintln!("{PREFIX}: {what}: {}", std::io::Error::last_os_error());
    std::process::exit(77);
}

fn c_path(path: &str) -> CString {
    CString::new(path).unwrap_or_else(|_| {
        eprintln!("{PREFIX}: path with a NUL byte: {path:?}");
        std::process::exit(2);
    })
}

/// mount(2) with plain C strings; `None` passes a null pointer.
fn mount(
    source: Option<&str>,
    target: &str,
    fstype: Option<&str>,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> bool {
    let source = source.map(c_path);
    let target = c_path(target);
    let fstype = fstype.map(c_path);
    let data = data.map(c_path);
    let ptr = |s: &Option<CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
    // SAFETY: every pointer is either null or a valid NUL-terminated string
    // that outlives the call.
    let r = unsafe {
        libc::mount(
            ptr(&source),
            target.as_ptr(),
            ptr(&fstype),
            flags,
            ptr(&data).cast(),
        )
    };
    r == 0
}

fn main() {
    let Some(tmp) = std::env::var("HYPERWM_ACCEPTANCE_XWAYLAND_TMP")
        .ok()
        .filter(|v| !v.is_empty())
    else {
        eprintln!("{PREFIX}: HYPERWM_ACCEPTANCE_XWAYLAND_TMP is not set");
        std::process::exit(2);
    };
    if !std::path::Path::new(&tmp).is_dir() {
        eprintln!("{PREFIX}: {tmp} is not a directory");
        std::process::exit(2);
    }
    let binary = std::env::var_os("HYPERWM_ACCEPTANCE_XWAYLAND_BINARY")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/bin/Xwayland".into());

    // no core files: -core can raise the soft limit only up to the hard one
    let no_core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: setrlimit(2) with a valid struct.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &no_core) } != 0 {
        fail("core limit");
    }

    // SAFETY: getuid(2) and getgid(2) cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };

    // SAFETY: unshare(2) on this single-threaded process.
    if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWNET) } != 0 {
        fail("unshare");
    }
    if std::fs::write("/proc/self/setgroups", "deny").is_err()
        || std::fs::write("/proc/self/uid_map", format!("{uid} {uid} 1")).is_err()
        || std::fs::write("/proc/self/gid_map", format!("{gid} {gid} 1")).is_err()
    {
        fail("id maps");
    }

    // nothing mounted here propagates back to the host
    if !mount(None, "/", None, libc::MS_REC | libc::MS_PRIVATE, None) {
        fail("private mounts");
    }
    if !mount(Some(&tmp), "/tmp", None, libc::MS_BIND | libc::MS_REC, None) {
        fail("bind mount of /tmp");
    }
    if std::path::Path::new("/var/tmp").is_dir()
        && !mount(
            Some(&tmp),
            "/var/tmp",
            None,
            libc::MS_BIND | libc::MS_REC,
            None,
        )
    {
        fail("bind mount of /var/tmp");
    }
    if std::path::Path::new("/dev/dri").is_dir() {
        if !mount(
            Some("none"),
            "/dev/dri",
            Some("tmpfs"),
            libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            Some("mode=0755,size=16k"),
        ) {
            fail("empty /dev/dri");
        }
        let empty = std::fs::read_dir("/dev/dri").is_ok_and(|mut d| d.next().is_none());
        if !empty {
            eprintln!("{PREFIX}: /dev/dri is still populated");
            std::process::exit(77);
        }
    }

    // DISPLAY is the compositor's (the launcher sets it to the socket path);
    // the X server takes its display from its arguments, and a long DISPLAY
    // would break the naming of the listening descriptors (Xtrans accepts
    // at most 14 bytes there): the server starts without it
    let err = Command::new(binary)
        .args(std::env::args_os().skip(1))
        .env("XWAYLAND_NO_GLAMOR", "1")
        .env_remove("DISPLAY")
        .exec();
    eprintln!("{PREFIX}: exec: {err}");
    std::process::exit(77);
}
