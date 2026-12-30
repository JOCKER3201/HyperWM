// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Temporary directories live under CARGO_TARGET_TMPDIR. Errors are `io::Error`s
// compared by errno. The sync callbacks return `io::Result<()>`. Forking a
// multithreaded test harness is unsafe, so the FIFO read runs on a helper thread
// with a 5 second timeout, and the file-size limit test re-runs this test binary
// as a child process (`partial_write_child`) that applies the limit to itself.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::CString;
use std::fs;
use std::io::Read;
use std::os::fd::RawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use hyperwm_utils::state::{KvStateFile, KvStateFileAccess, TimePoint, make_kv_state_file_backend};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "kvstate-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create test directory");
        TestDir { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn directory_entries(directory: &Path) -> BTreeSet<String> {
    fs::read_dir(directory)
        .expect("read_dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|name| name.to_string()).collect()
}

fn fstat(fd: RawFd) -> libc::stat {
    // SAFETY: `stat` is plain old data and fstat fills it.
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid out-pointer.
    assert_eq!(unsafe { libc::fstat(fd, &mut status) }, 0);
    status
}

fn stat_path(path: &Path) -> libc::stat {
    let c_path = CString::new(path.to_str().expect("utf-8 path")).expect("no NUL");
    // SAFETY: `stat` is plain old data and stat fills it.
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid C string and out-pointer.
    assert_eq!(unsafe { libc::stat(c_path.as_ptr(), &mut status) }, 0);
    status
}

fn fsync(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: fsync takes any descriptor value.
    if unsafe { libc::fsync(fd) } < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn mode_bits(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o7777
}

#[test]
fn missing_read_does_not_create_files() {
    let dir = TestDir::new();
    let path = dir.join("state");
    let backend = make_kv_state_file_backend(path.clone(), None);
    let result = backend.pin().read().expect("read");
    assert!(result.is_none());

    {
        let state = KvStateFile::create(&path);
        assert!(state.good());
        assert_eq!(state.size(), 0);
    }
    assert!(!path.exists());
    assert!(directory_entries(&dir.path).is_empty());
}

#[test]
fn missing_parent_is_not_created() {
    let dir = TestDir::new();
    let backend = make_kv_state_file_backend(dir.join("missing").join("state"), None);
    let loaded = backend.pin().read().expect("read");
    assert!(loaded.is_none());

    let saved = backend.pin().write(b"contents");
    assert_eq!(saved.expect_err("write").raw_os_error(), Some(libc::ENOENT));
    assert!(directory_entries(&dir.path).is_empty());
}

#[test]
fn empty_file_is_not_missing() {
    let dir = TestDir::new();
    let path = dir.join("state");
    let backend = make_kv_state_file_backend(path.clone(), None);
    backend.pin().write(b"").expect("write");
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);

    let result = backend.pin().read().expect("read");
    assert_eq!(result, Some(Vec::new()));
}

#[test]
fn core_round_trip() {
    let dir = TestDir::new();
    let path = dir.join("state");
    let modified: TimePoint;
    {
        let state = KvStateFile::create(&path);
        assert!(state.good());
        let props = [("workspace", "2"), ("title", "initial")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert!(state.insert("window", props));
        let entry = state.get("window").expect("window");
        assert!(entry.set("title", "updated\nwith spaces"));
        modified = entry.last_modified();
        assert!(state.good());
    }

    let loaded = KvStateFile::create(&path);
    assert!(loaded.good());
    assert_eq!(loaded.size(), 1);
    let entry = loaded.get("window").expect("window");
    assert_eq!(entry.get("workspace").as_deref(), Some("2"));
    assert_eq!(entry.get("title").as_deref(), Some("updated\nwith spaces"));
    assert_eq!(entry.last_modified(), modified);
    assert_eq!(directory_entries(&dir.path), names(&["state"]));
}

#[test]
fn replacement_is_atomic_and_private() {
    let dir = TestDir::new();
    let path = dir.join("state");
    let backend = make_kv_state_file_backend(path.clone(), None);
    backend.pin().write(b"original").expect("write");

    assert_eq!(mode_bits(&path), 0o600);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");
    let mut original = fs::File::open(&path).expect("open original");

    backend.pin().write(b"replacement").expect("write");
    assert_eq!(mode_bits(&path), 0o600);
    let mut old_contents = String::new();
    original
        .read_to_string(&mut old_contents)
        .expect("read old inode");
    assert_eq!(old_contents, "original");

    let result = backend.pin().read().expect("read");
    assert_eq!(result, Some(b"replacement".to_vec()));
    assert_eq!(directory_entries(&dir.path), names(&["state"]));
}

#[test]
fn synchronizes_flushed_file_before_rename_and_parent_afterwards() {
    let dir = TestDir::new();
    let path = dir.join("state");
    let reader = Rc::new(make_kv_state_file_backend(path.clone(), None));
    reader.pin().write(b"original").expect("write");
    let parent_status = stat_path(&dir.path);

    let syncs = Rc::new(Cell::new(0));
    let (s, r, directory) = (syncs.clone(), reader.clone(), dir.path.clone());
    let backend = make_kv_state_file_backend(
        path,
        Some(Rc::new(move |fd| {
            s.set(s.get() + 1);
            let status = fstat(fd);
            let visible = r.pin().read().expect("read");
            if s.get() == 1 {
                assert_eq!(status.st_mode & libc::S_IFMT, libc::S_IFREG);
                assert_eq!(status.st_mode & 0o777, 0o600);
                assert_eq!(visible, Some(b"original".to_vec()));

                let mut temporaries = 0;
                for entry in fs::read_dir(&directory).expect("read_dir") {
                    let entry = entry.expect("entry");
                    if !entry.file_type().expect("type").is_dir() {
                        continue;
                    }
                    temporaries += 1;
                    assert_eq!(
                        entry.metadata().unwrap().permissions().mode() & 0o777,
                        0o700
                    );
                    let temporary = entry.path().join("state");
                    let temporary_status = stat_path(&temporary);
                    assert_eq!(status.st_dev, temporary_status.st_dev);
                    assert_eq!(status.st_ino, temporary_status.st_ino);
                    assert_eq!(
                        fs::read(&temporary).expect("read temporary"),
                        b"replacement"
                    );
                }
                assert_eq!(temporaries, 1);
            } else {
                assert_eq!(s.get(), 2);
                assert_eq!(status.st_mode & libc::S_IFMT, libc::S_IFDIR);
                assert_eq!(status.st_dev, parent_status.st_dev);
                assert_eq!(status.st_ino, parent_status.st_ino);
                assert_eq!(visible, Some(b"replacement".to_vec()));
            }
            fsync(fd)
        })),
    );

    backend.pin().write(b"replacement").expect("write");
    assert_eq!(syncs.get(), 2);
    assert_eq!(directory_entries(&dir.path), names(&["state"]));
}

#[test]
fn interrupted_file_and_directory_sync_are_retried() {
    let dir = TestDir::new();
    let syncs = Rc::new(Cell::new(0));
    let s = syncs.clone();
    let backend = make_kv_state_file_backend(
        dir.join("state"),
        Some(Rc::new(move |fd| {
            s.set(s.get() + 1);
            if s.get() % 2 == 1 {
                return Err(std::io::Error::from_raw_os_error(libc::EINTR));
            }
            fsync(fd)
        })),
    );

    backend.pin().write(b"contents").expect("write");
    assert_eq!(syncs.get(), 4);
    assert_eq!(
        backend.pin().read().expect("read"),
        Some(b"contents".to_vec())
    );
}

fn reports_sync_error_and_cleans_temporary_for_creation_and_replacement(fail_directory: bool) {
    let dir = TestDir::new();
    let path = dir.join("state");
    let reader = make_kv_state_file_backend(path.clone(), None);
    for existing in [false, true] {
        if existing {
            reader.pin().write(b"original").expect("write");
        }

        let syncs = Rc::new(Cell::new(0));
        let s = syncs.clone();
        let backend = make_kv_state_file_backend(
            path.clone(),
            Some(Rc::new(move |fd| {
                s.set(s.get() + 1);
                let status = fstat(fd);
                if ((status.st_mode & libc::S_IFMT) == libc::S_IFDIR) == fail_directory {
                    return Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
                }
                fsync(fd)
            })),
        );

        let result = backend.pin().write(b"replacement");
        assert_eq!(
            result.expect_err("sync failure").raw_os_error(),
            Some(libc::ENOSPC)
        );
        assert_eq!(syncs.get(), if fail_directory { 2 } else { 1 });
        let visible = reader.pin().read().expect("read");
        if fail_directory {
            assert_eq!(visible, Some(b"replacement".to_vec()));
        } else if existing {
            assert_eq!(visible, Some(b"original".to_vec()));
        } else {
            assert!(visible.is_none());
        }
        let expected = if existing || fail_directory {
            names(&["state"])
        } else {
            BTreeSet::new()
        };
        assert_eq!(directory_entries(&dir.path), expected);
    }
}

#[test]
fn reports_sync_error_and_cleans_temporary_for_creation_and_replacement_file() {
    reports_sync_error_and_cleans_temporary_for_creation_and_replacement(false);
}

#[test]
fn reports_sync_error_and_cleans_temporary_for_creation_and_replacement_directory() {
    reports_sync_error_and_cleans_temporary_for_creation_and_replacement(true);
}

fn failed_save_preserves_memory_and_rejects_later_mutations(fail_directory: bool) {
    let dir = TestDir::new();
    let path = dir.join("state");
    {
        let original = KvStateFile::create(&path);
        let data = [("value".to_string(), "original".to_string())]
            .into_iter()
            .collect();
        assert!(original.insert("entry", data));
    }

    let syncs = Rc::new(Cell::new(0));
    let s = syncs.clone();
    let backend = make_kv_state_file_backend(
        path.clone(),
        Some(Rc::new(move |fd| {
            s.set(s.get() + 1);
            let status = fstat(fd);
            if ((status.st_mode & libc::S_IFMT) == libc::S_IFDIR) == fail_directory {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            fsync(fd)
        })),
    );
    let state = KvStateFileAccess::create(backend, Rc::new(TimePoint::default));
    assert!(state.good());
    let entry = state.get("entry").expect("entry");
    let modified = entry.last_modified();

    assert!(!entry.set("value", "replacement"));
    assert!(!state.good());
    assert_eq!(state.size(), 1);
    assert_eq!(state.get("entry").as_ref(), Some(&entry));
    assert_eq!(entry.get("value").as_deref(), Some("original"));
    assert_eq!(entry.last_modified(), modified);
    assert!(!entry.set("value", "later"));
    assert!(!state.insert("later", Default::default()));
    assert!(!state.remove("entry"));
    assert_eq!(state.prune_old(0), 0);
    assert_eq!(syncs.get(), if fail_directory { 2 } else { 1 });

    let loaded = KvStateFile::create(&path);
    assert!(loaded.good());
    let persisted = loaded.get("entry").expect("persisted");
    assert_eq!(
        persisted.get("value").as_deref(),
        Some(if fail_directory {
            "replacement"
        } else {
            "original"
        })
    );
    assert_eq!(
        persisted.last_modified(),
        if fail_directory {
            modified.plus_millis(1)
        } else {
            modified
        }
    );
    assert_eq!(directory_entries(&dir.path), names(&["state"]));
}

#[test]
fn failed_save_preserves_memory_and_rejects_later_mutations_file() {
    failed_save_preserves_memory_and_rejects_later_mutations(false);
}

#[test]
fn failed_save_preserves_memory_and_rejects_later_mutations_directory() {
    failed_save_preserves_memory_and_rejects_later_mutations(true);
}

#[test]
fn binary_payload_spans_read_and_write_buffers() {
    let dir = TestDir::new();
    let contents: Vec<u8> = (0..256 * 1024).map(|i| (i % 256) as u8).collect();

    let backend = make_kv_state_file_backend(dir.join("state"), None);
    backend.pin().write(&contents).expect("write");
    assert_eq!(backend.pin().read().expect("read"), Some(contents));
}

#[test]
fn relative_filename() {
    let dir = TestDir::new();
    let previous = std::env::current_dir().expect("cwd");
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }
    let _restore = Restore(previous);
    let directory_a = dir.join("a");
    let directory_b = dir.join("b");
    fs::create_dir(&directory_a).unwrap();
    fs::create_dir(&directory_b).unwrap();
    {
        let existing = KvStateFile::create(directory_b.join("state"));
        assert!(existing.good());
        let data = [("value".to_string(), "untouched".to_string())]
            .into_iter()
            .collect();
        assert!(existing.insert("sentinel", data));
    }
    let other = make_kv_state_file_backend(directory_b.join("state"), None);
    let original = other.pin().read().expect("read");
    assert!(original.is_some());

    std::env::set_current_dir(&directory_a).expect("chdir a");
    let backend = make_kv_state_file_backend(PathBuf::from("state"), None);
    let missing = backend.pin().read().expect("read");
    assert!(missing.is_none());
    let state = KvStateFile::create("state");
    assert!(state.good());

    std::env::set_current_dir(&directory_b).expect("chdir b");
    let data = [("value".to_string(), "saved in A".to_string())]
        .into_iter()
        .collect();
    assert!(state.insert("relative", data));
    let loaded = KvStateFile::create(directory_a.join("state"));
    assert!(loaded.good());
    assert_eq!(loaded.size(), 1);
    let entry = loaded.get("relative").expect("relative");
    assert_eq!(entry.get("value").as_deref(), Some("saved in A"));

    let saved = make_kv_state_file_backend(directory_a.join("state"), None)
        .pin()
        .read()
        .expect("read");
    let result = backend.pin().read().expect("read");
    assert!(saved.is_some());
    assert_eq!(result, saved);
    let unchanged = other.pin().read().expect("read");
    assert_eq!(unchanged, original);
    assert_eq!(directory_entries(&directory_a), names(&["state"]));
    assert_eq!(directory_entries(&directory_b), names(&["state"]));
}

#[test]
fn directory_read_fails() {
    let dir = TestDir::new();
    let backend = make_kv_state_file_backend(dir.path.clone(), None);
    let result = backend.pin().read();
    assert_eq!(result.expect_err("read").raw_os_error(), Some(libc::EISDIR));

    let state = KvStateFile::create(&dir.path);
    assert!(!state.good());
    assert_eq!(state.size(), 0);
    assert!(directory_entries(&dir.path).is_empty());
}

#[test]
fn fifo_read_fails_without_blocking() {
    let dir = TestDir::new();
    let path = dir.join("fifo");
    let c_path = CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: valid C string.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

    // Bound a blocking-open regression to a helper thread instead of hanging the test runner.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let code = make_kv_state_file_backend(path, None)
            .pin()
            .read()
            .err()
            .and_then(|error| error.raw_os_error());
        let _ = sender.send(code);
    });
    let code = receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("read must not block");
    assert_eq!(code, Some(libc::EOPNOTSUPP));
}

#[test]
fn non_directory_parent_fails_and_preserves_data() {
    let dir = TestDir::new();
    let original = make_kv_state_file_backend(dir.join("state"), None);
    original.pin().write(b"original").expect("write");
    let backend = make_kv_state_file_backend(dir.join("state").join("child"), None);
    let loaded = backend.pin().read();
    assert_eq!(
        loaded.expect_err("read").raw_os_error(),
        Some(libc::ENOTDIR)
    );

    let saved = backend.pin().write(b"replacement");
    assert_eq!(
        saved.expect_err("write").raw_os_error(),
        Some(libc::ENOTDIR)
    );
    assert_eq!(
        original.pin().read().expect("read"),
        Some(b"original".to_vec())
    );
    assert_eq!(directory_entries(&dir.path), names(&["state"]));
}

#[test]
fn failed_rename_cleans_temporary_and_preserves_data() {
    let dir = TestDir::new();
    let destination = dir.join("destination");
    fs::create_dir(&destination).unwrap();
    let original = make_kv_state_file_backend(destination.join("state"), None);
    original.pin().write(b"original").expect("write");

    let backend = make_kv_state_file_backend(destination.clone(), None);
    let result = backend.pin().write(b"replacement");
    assert!(result.is_err());
    assert!(destination.is_dir());
    assert_eq!(directory_entries(&dir.path), names(&["destination"]));
    assert_eq!(directory_entries(&destination), names(&["state"]));
    assert_eq!(
        original.pin().read().expect("read"),
        Some(b"original".to_vec())
    );
}

const CHILD_PATH_VARIABLE: &str = "HYPERWM_KV_STATE_CHILD_PATH";

/// Runs inside the child process of `partial_write_failure_cleans_temporary_and_preserves_data`;
/// does nothing in a normal test run.
#[test]
fn partial_write_child() {
    let Some(path) = std::env::var_os(CHILD_PATH_VARIABLE) else {
        return;
    };

    // SAFETY: ignoring a signal and lowering a resource limit of this child process.
    unsafe {
        assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
        // Allow a prefix to be written before the stream reports a write failure.
        let limit = libc::rlimit {
            rlim_cur: 1024,
            rlim_max: 1024,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }
    let backend = make_kv_state_file_backend(PathBuf::from(path), None);
    let result = backend.pin().write(&vec![b'x'; 256 * 1024]);
    assert_eq!(
        result.expect_err("write must fail").raw_os_error(),
        Some(libc::EIO)
    );
}

#[test]
fn partial_write_failure_cleans_temporary_and_preserves_data() {
    let dir = TestDir::new();
    let path = dir.join("state");
    {
        let state = KvStateFile::create(&path);
        assert!(state.good());
        let data = [("value".to_string(), "preserved".to_string())]
            .into_iter()
            .collect();
        assert!(state.insert("original", data));
    }
    let backend = make_kv_state_file_backend(path.clone(), None);
    let original = backend.pin().read().expect("read");
    assert!(original.is_some());

    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["partial_write_child", "--exact", "--test-threads=1"])
        .env(CHILD_PATH_VARIABLE, &path)
        .output()
        .expect("spawn child");
    assert!(
        status.status.success(),
        "child failed: {}",
        String::from_utf8_lossy(&status.stdout)
    );

    assert_eq!(backend.pin().read().expect("read"), original);
    assert_eq!(directory_entries(&dir.path), names(&["state"]));
}
