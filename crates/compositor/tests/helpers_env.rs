// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests: the helpers that read the
// process environment: helpers/env, the sd-daemon helpers (the NOTIFY_SOCKET
// datagram), helpers/fs and absolute_path's `~`.
//
// The environment is process-wide, so everything runs in one test function
// of its own binary (no other test thread reads the environment meanwhile).
// Every path is under CARGO_TARGET_TMPDIR; $HOME, $XDG_DATA_HOME and $PATH
// point there before anything reads them.

use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::{Path, PathBuf};

use hyperwm_compositor::helpers::env::env::env_enabled;
use hyperwm_compositor::helpers::fs::fs_utils;
use hyperwm_compositor::helpers::misc_functions::absolute_path;
use hyperwm_compositor::helpers::sd_daemon::{sd_booted, sd_notify};

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("helpers-env")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Sets an environment variable. SAFETY (for the callers): this binary has
/// one test, so no other thread reads the environment.
fn set(name: &str, value: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: see above.
    unsafe { std::env::set_var(name, value) };
}

fn unset(name: &str) {
    // SAFETY: see `set`.
    unsafe { std::env::remove_var(name) };
}

#[test]
fn environment_helpers() {
    let home = tmp("home");
    set("HOME", &home);

    // --- env ---
    unset("HYPERWM_TEST_ENV");
    assert!(!env_enabled("HYPERWM_TEST_ENV"));
    set("HYPERWM_TEST_ENV", "");
    assert!(!env_enabled("HYPERWM_TEST_ENV"));
    set("HYPERWM_TEST_ENV", "0");
    assert!(!env_enabled("HYPERWM_TEST_ENV"));
    set("HYPERWM_TEST_ENV", "1");
    assert!(env_enabled("HYPERWM_TEST_ENV"));
    set("HYPERWM_TEST_ENV", "yes");
    assert!(env_enabled("HYPERWM_TEST_ENV"));
    unset("HYPERWM_TEST_ENV");

    // --- absolute_path with `~` ---
    assert_eq!(
        absolute_path("~/x.conf", "/a/b.conf"),
        format!("{}/x.conf", home.display())
    );

    // --- sd-daemon ---
    let booted = sd_booted();
    assert!(booted == 0 || booted == 1 || booted < 0);

    unset("NOTIFY_SOCKET");
    // SAFETY: no other thread reads the environment (see the file header).
    assert_eq!(unsafe { sd_notify(false, "READY=1") }, 0);

    let sock_dir = tmp("notify");
    let sock_path = sock_dir.join("notify.sock");
    let receiver = UnixDatagram::bind(&sock_path).unwrap();
    receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    set("NOTIFY_SOCKET", &sock_path);
    // SAFETY: as above.
    assert_eq!(unsafe { sd_notify(false, "READY=1") }, 1);
    let mut buf = [0u8; 256];
    let n = receiver.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"READY=1");
    assert!(std::env::var_os("NOTIFY_SOCKET").is_some());

    // Messages are cut at 128 bytes (strnlen(state, 128)).
    let long = "X".repeat(300);
    // SAFETY: as above.
    assert_eq!(unsafe { sd_notify(false, &long) }, 1);
    let n = receiver.recv(&mut buf).unwrap();
    assert_eq!(n, 128);

    // unset_environment removes the variable after sending.
    // SAFETY: as above.
    assert_eq!(unsafe { sd_notify(true, "STOPPING=1") }, 1);
    let n = receiver.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"STOPPING=1");
    assert!(std::env::var_os("NOTIFY_SOCKET").is_none());

    // A socket nobody listens on: connect fails with a negative errno.
    set("NOTIFY_SOCKET", sock_dir.join("missing.sock"));
    // SAFETY: as above.
    assert!(unsafe { sd_notify(false, "READY=1") } < 0);

    // An abstract socket ('@' prefix): the client connects with the whole
    // zero-padded sun_path, so the listener binds the padded name.
    let mut name = format!("hyperwm-helpers-test-{}", std::process::id()).into_bytes();
    let short = name.clone();
    name.resize(107, 0);
    let abstract_receiver =
        UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
    abstract_receiver
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    set(
        "NOTIFY_SOCKET",
        format!("@{}", String::from_utf8(short).unwrap()),
    );
    // SAFETY: as above.
    assert_eq!(unsafe { sd_notify(false, "WATCHDOG=1") }, 1);
    let n = abstract_receiver.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"WATCHDOG=1");
    unset("NOTIFY_SOCKET");

    // --- fs utilities ---
    let data = tmp("data");
    set("XDG_DATA_HOME", &data);
    let dir = fs_utils::get_data_home().expect("data home");
    assert_eq!(PathBuf::from(&dir), data.join("hyperwm"));
    let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    // A second call finds the directory.
    assert_eq!(fs_utils::get_data_home().as_deref(), Some(dir.as_str()));

    // A relative XDG_DATA_HOME falls back to $HOME/.local/share.
    set("XDG_DATA_HOME", "relative/dir");
    assert_eq!(
        fs_utils::get_data_home().map(PathBuf::from),
        Some(home.join(".local").join("share").join("hyperwm"))
    );
    // Neither set: no data home.
    unset("XDG_DATA_HOME");
    unset("HOME");
    assert_eq!(fs_utils::get_data_home(), None);
    set("HOME", &home);

    let file = data.join("file.txt");
    assert!(fs_utils::write_to_file(
        file.to_str().unwrap(),
        "  some text \n"
    ));
    assert_eq!(
        fs_utils::read_file_as_string(file.to_str().unwrap()).as_deref(),
        Some("some text")
    );
    assert!(fs_utils::write_to_file(file.to_str().unwrap(), "x"));
    assert_eq!(
        fs_utils::read_file_as_string(file.to_str().unwrap()).as_deref(),
        Some("x")
    );
    assert_eq!(
        fs_utils::read_file_as_string(data.join("missing").to_str().unwrap()),
        None
    );
    assert!(!fs_utils::write_to_file(
        data.join("no/such/dir/file").to_str().unwrap(),
        "x"
    ));

    let bin = tmp("bin");
    let exe = bin.join("hyperwm-test-tool");
    std::fs::write(&exe, "").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let private = bin.join("hyperwm-test-private");
    std::fs::write(&private, "").unwrap();
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o750)).unwrap();
    std::fs::create_dir(bin.join("hyperwm-test-dir")).unwrap();
    let old_path = std::env::var_os("PATH");
    set("PATH", format!("/nonexistent-dir::{}", bin.display()));
    assert!(fs_utils::executable_exists_in_path("hyperwm-test-tool"));
    // Only "others may execute" counts (the check is `perms::others_exec`).
    assert!(!fs_utils::executable_exists_in_path("hyperwm-test-private"));
    assert!(!fs_utils::executable_exists_in_path("hyperwm-test-dir"));
    assert!(!fs_utils::executable_exists_in_path("hyperwm-test-missing"));
    unset("PATH");
    assert!(!fs_utils::executable_exists_in_path("hyperwm-test-tool"));
    if let Some(p) = old_path {
        set("PATH", p);
    }
}
