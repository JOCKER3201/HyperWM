// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Every test that reads or writes `HOME` takes the process-wide `ENV_LOCK`,
// because Rust runs tests in parallel threads. The data directory is prepared by
// `setup_data_dir()`.

use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

use hyperwm_utils::path::path::{get_data_dir, resolve_path};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn cwd() -> String {
    std::env::current_dir()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

#[test]
fn path_resolve_path_absolute() {
    let _g = lock();
    assert_eq!(resolve_path("/foo/bar/baz", "").unwrap(), "/foo/bar/baz");
    assert_eq!(resolve_path("/foo/./bar/../baz", "").unwrap(), "/foo/baz");
    assert_eq!(resolve_path("/a/b/../../c", "").unwrap(), "/c");
    assert_eq!(resolve_path("/a/b/c/./././../d", "").unwrap(), "/a/b/d");
}

#[test]
fn path_resolve_path_dot() {
    let _g = lock();
    let base = "/some/base";
    assert_eq!(resolve_path("./here", base).unwrap(), "/some/base/here");
    assert_eq!(resolve_path("./a/b/c", base).unwrap(), "/some/base/a/b/c");
    assert_eq!(resolve_path("./here", "").unwrap(), cwd() + "/here");
}

#[test]
fn path_resolve_path_dotdot() {
    let _g = lock();
    let base = "/some/base/dir";
    assert_eq!(resolve_path("../here", base).unwrap(), "/some/base/here");
    assert_eq!(resolve_path("../../here", base).unwrap(), "/some/here");
    assert_eq!(
        resolve_path("../../../../././.here", base).unwrap(),
        "/.here"
    );
    assert_eq!(
        resolve_path("./a/../../b/../c", base).unwrap(),
        "/some/base/c"
    );
}

#[test]
fn path_resolve_path_tilde() {
    let _g = lock();
    let h = home();
    if h.is_empty() {
        eprintln!("HOME not set, skipping ~ tests");
        return;
    }

    assert_eq!(resolve_path("~", "").unwrap(), h);
    assert_eq!(resolve_path("~/", "").unwrap(), h.clone() + "/");
    assert_eq!(
        resolve_path("~/foo/bar", "").unwrap(),
        h.clone() + "/foo/bar"
    );
    assert_eq!(
        resolve_path("~/foo/../bar", "").unwrap(),
        h.clone() + "/bar"
    );
    assert_eq!(resolve_path("~/./foo/./bar", "").unwrap(), h + "/foo/bar");
}

#[test]
fn path_resolve_path_relative_base() {
    let _g = lock();
    assert_eq!(
        resolve_path("file.txt", "subdir").unwrap(),
        cwd() + "/subdir/file.txt"
    );
    assert_eq!(
        resolve_path("../file.txt", "subdir").unwrap(),
        cwd() + "/file.txt"
    );
}

#[test]
fn path_resolve_path_errors() {
    let _g = lock();
    assert!(resolve_path("", "").is_err());

    assert!(resolve_path("~nohome", "").is_err());
}

struct DataDirFixture {
    old_home: Option<OsString>,
    old_data_home: Option<OsString>,
    _guard: MutexGuard<'static, ()>,
}

// SAFETY (all env calls below): serialized by ENV_LOCK, held by the fixture.
fn setup_data_dir() -> DataDirFixture {
    let guard = lock();
    let f = DataDirFixture {
        old_home: std::env::var_os("HOME"),
        old_data_home: std::env::var_os("XDG_DATA_HOME"),
        _guard: guard,
    };

    unsafe {
        std::env::set_var("HOME", "/home/test");
        std::env::remove_var("XDG_DATA_HOME");
    }
    f
}

impl Drop for DataDirFixture {
    fn drop(&mut self) {
        // SAFETY: serialized by ENV_LOCK, held by the fixture.
        unsafe {
            match &self.old_home {
                Some(h) => std::env::set_var("HOME", h),
                None => std::env::remove_var("HOME"),
            }
            match &self.old_data_home {
                Some(h) => std::env::set_var("XDG_DATA_HOME", h),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
        }
    }
}

fn set(name: &str, value: &str) {
    // SAFETY: only called while a fixture holds ENV_LOCK.
    unsafe { std::env::set_var(name, value) };
}

fn unset(name: &str) {
    // SAFETY: only called while a fixture holds ENV_LOCK.
    unsafe { std::env::remove_var(name) };
}

#[test]
fn data_dir_uses_xdg_data_home() {
    let _f = setup_data_dir();
    set("XDG_DATA_HOME", "/custom/data");
    assert_eq!(get_data_dir("example").unwrap(), "/custom/data/example");
    assert_eq!(get_data_dir("hyperwm").unwrap(), "/custom/data/hyperwm");

    set("XDG_DATA_HOME", "/other/data/");
    unset("HOME");
    assert_eq!(get_data_dir("example").unwrap(), "/other/data/example");
}

#[test]
fn data_dir_falls_back_to_home() {
    let _f = setup_data_dir();
    assert_eq!(
        get_data_dir("example").unwrap(),
        "/home/test/.local/share/example"
    );

    for data_home in ["", "relative/data"] {
        set("XDG_DATA_HOME", data_home);
        assert_eq!(
            get_data_dir("example").unwrap(),
            "/home/test/.local/share/example"
        );
    }

    set("HOME", "/home/other/");
    assert_eq!(
        get_data_dir("example").unwrap(),
        "/home/other/.local/share/example"
    );
}

#[test]
fn data_dir_requires_absolute_base() {
    let _f = setup_data_dir();
    unset("HOME");
    assert!(get_data_dir("example").is_none());

    for home_dir in ["", "relative/home"] {
        set("HOME", home_dir);
        assert!(get_data_dir("example").is_none());
    }
}
