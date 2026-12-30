// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The fixture holds a process-wide mutex because the tests change
// `XDG_RUNTIME_DIR`. The runtime directory is under `CARGO_TARGET_TMPDIR`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use hyperwm_utils::os::{ProcLock, ProcLockFlags, ProcLockObtainingError};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Fixture {
    runtime_dir: PathBuf,
    old_runtime_dir: Option<OsString>,
    _guard: MutexGuard<'static, ()>,
}

fn setup() -> Fixture {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");

    let runtime_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("hyperwm-proclock-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&runtime_dir);
    std::fs::create_dir_all(&runtime_dir).unwrap();
    // SAFETY: serialized by ENV_LOCK; no other thread of this test binary touches the environment.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir) };

    Fixture {
        runtime_dir,
        old_runtime_dir,
        _guard: guard,
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: serialized by ENV_LOCK (held by this fixture).
        unsafe {
            match &self.old_runtime_dir {
                Some(old) => std::env::set_var("XDG_RUNTIME_DIR", old),
                None => std::env::remove_var("XDG_RUNTIME_DIR"),
            }
        }

        let _ = std::fs::remove_dir_all(&self.runtime_dir);
    }
}

fn props(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn proc_lock_exclusive_properties() {
    let _f = setup();

    let mut first = ProcLock::new("instance".to_string(), props(&[("display", "one")]));
    assert!(first.obtain(ProcLockFlags::Exclusive).is_ok());

    let mut matching = ProcLock::new("instance".to_string(), props(&[("display", "one")]));
    let matching_result = matching.obtain(ProcLockFlags::Exclusive);
    assert_eq!(matching_result, Err(ProcLockObtainingError::AlreadyRunning));

    let mut different = ProcLock::new("instance".to_string(), props(&[("display", "two")]));
    assert!(different.obtain(ProcLockFlags::Exclusive).is_ok());
}

#[test]
fn proc_lock_obtain_only_once() {
    let _f = setup();

    let mut lock = ProcLock::new("instance".to_string(), props(&[]));
    assert!(lock.obtain(ProcLockFlags::NoFlags).is_ok());

    let second_result = lock.obtain(ProcLockFlags::NoFlags);
    assert_eq!(second_result, Err(ProcLockObtainingError::AlreadyTaken));
    assert_eq!(lock.enumerate().len(), 1);
}

#[test]
fn proc_lock_child_does_not_release_parent_lock() {
    let _f = setup();

    let mut parent = ProcLock::new("instance".to_string(), props(&[]));
    assert!(parent.obtain(ProcLockFlags::Exclusive).is_ok());

    // SAFETY: the child only drops the lock (an unlink that is skipped for a
    // foreign pid) and calls _exit.
    let child = unsafe { libc::fork() };
    assert_ne!(child, -1);

    if child == 0 {
        drop(parent);
        // SAFETY: leaves the forked child without running the test harness.
        unsafe { libc::_exit(0) };
    }

    let mut status = 0;
    // SAFETY: waitpid on our own child.
    assert_eq!(unsafe { libc::waitpid(child, &mut status, 0) }, child);
    assert!(libc::WIFEXITED(status));
    assert_eq!(libc::WEXITSTATUS(status), 0);

    let mut contender = ProcLock::new("instance".to_string(), props(&[]));
    let contender_result = contender.obtain(ProcLockFlags::Exclusive);
    assert_eq!(
        contender_result,
        Err(ProcLockObtainingError::AlreadyRunning)
    );
}

#[test]
fn proc_lock_runtime_directory_is_not_cached() {
    let f = setup();

    let mut first = ProcLock::new("first".to_string(), props(&[]));
    assert!(first.obtain(ProcLockFlags::NoFlags).is_ok());

    let second_runtime_dir = f.runtime_dir.join("second");
    std::fs::create_dir_all(&second_runtime_dir).unwrap();
    // SAFETY: serialized by ENV_LOCK (held by the fixture).
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &second_runtime_dir) };

    let mut second = ProcLock::new("second".to_string(), props(&[]));
    assert!(second.obtain(ProcLockFlags::NoFlags).is_ok());
    assert!(second_runtime_dir.join(".hyperwm-locks").exists());
}
