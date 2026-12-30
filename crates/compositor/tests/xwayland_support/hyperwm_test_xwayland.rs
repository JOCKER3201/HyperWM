// HyperWM test support: the stand-in "Xwayland"
// that the real-Xwayland tests (tests/xwayland_server.rs) put into the
// server's environment. It runs the real Xwayland in a private user and
// mount namespace whose /tmp (and /var/tmp) is the test's private directory,
// because Xwayland writes its compiled keymap there (xkbcomp's output
// directory falls back to /tmp) and the tests must never write the real
// /tmp. Everything else, including the inherited descriptors and the
// arguments, passes through unchanged to the exec. Not part of the product.
//
// Core dumps are disabled (RLIMIT_CORE soft and hard 0) before the exec.
// The server passes -core, and Xwayland aborts at every
// test teardown: dropping the window manager closes its last X client, the
// X server resets (no -noreset), re-runs its screen initialisation and
// connects to Wayland again, but WAYLAND_SOCKET was consumed by the first
// connection and there is no other display ("could not connect to wayland
// server", fatal "Couldn't add screen"). FatalError with -core calls
// abort(), and -core raises the soft limit to the hard one; with the hard
// limit at 0 no core file (memory and environment of the process) is
// written into the test's working directory.
//
// Environment: HYPERWM_TEST_XWAYLAND_TMP (the private directory, required),
// HYPERWM_TEST_XWAYLAND_BINARY (default /usr/bin/Xwayland). Exit code 77
// when the namespaces cannot be created.

use std::ffi::CString;
use std::os::unix::process::CommandExt;
use std::process::Command;

fn fail(what: &str) -> ! {
    eprintln!(
        "hyperwm-test-xwayland: {what}: {}",
        std::io::Error::last_os_error()
    );
    std::process::exit(77);
}

fn write_file(path: &str, content: &str) -> bool {
    std::fs::write(path, content).is_ok()
}

fn bind(source: &CString, target: &str) {
    let target = CString::new(target).expect("path");
    // SAFETY: plain mount(2) with valid NUL-terminated strings.
    let r = unsafe {
        libc::mount(
            source.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            libc::MS_BIND | libc::MS_REC,
            std::ptr::null(),
        )
    };
    if r != 0 {
        fail("bind mount");
    }
}

fn main() {
    let Some(tmp) = std::env::var_os("HYPERWM_TEST_XWAYLAND_TMP") else {
        eprintln!("hyperwm-test-xwayland: HYPERWM_TEST_XWAYLAND_TMP is not set");
        std::process::exit(2);
    };
    let binary = std::env::var_os("HYPERWM_TEST_XWAYLAND_BINARY")
        .unwrap_or_else(|| "/usr/bin/Xwayland".into());

    // no core files: -core can raise the soft limit only up to the hard one
    let no_core = rustix::process::Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    if let Err(e) = rustix::process::setrlimit(rustix::process::Resource::Core, no_core) {
        eprintln!(
            "hyperwm-test-xwayland: core limit: {}",
            std::io::Error::from(e)
        );
        std::process::exit(77);
    }

    let uid = rustix::process::getuid().as_raw();
    let gid = rustix::process::getgid().as_raw();

    // SAFETY: unshare(2) on this single-threaded process.
    if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) } != 0 {
        fail("unshare");
    }
    if !write_file("/proc/self/setgroups", "deny")
        || !write_file("/proc/self/uid_map", &format!("{uid} {uid} 1"))
        || !write_file("/proc/self/gid_map", &format!("{gid} {gid} 1"))
    {
        fail("id maps");
    }

    let root = CString::new("/").expect("path");
    // SAFETY: plain mount(2) making the new namespace's mounts private.
    let r = unsafe {
        libc::mount(
            std::ptr::null(),
            root.as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        )
    };
    if r != 0 {
        fail("private mounts");
    }

    let source = CString::new(tmp.as_encoded_bytes()).expect("path");
    bind(&source, "/tmp");
    if std::path::Path::new("/var/tmp").is_dir() {
        bind(&source, "/var/tmp");
    }

    let err = Command::new(binary)
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("hyperwm-test-xwayland: exec: {err}");
    std::process::exit(77);
}
