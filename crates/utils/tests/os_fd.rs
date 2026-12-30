// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The descriptor is a file under `CARGO_TARGET_TMPDIR` instead of a `shm_open`
// object. The expected flags value after clearing `FD_CLOEXEC` is `0`.

use std::fs::OpenOptions;
use std::os::fd::OwnedFd;

use hyperwm_utils::os::FileDescriptor;

#[test]
fn os_fd() {
    let name = format!("{}/test_filedescriptors", env!("CARGO_TARGET_TMPDIR"));
    let _ = std::fs::remove_file(&name);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&name)
        .unwrap();
    let mut fd = FileDescriptor::from(OwnedFd::from(file));

    assert!(fd.is_valid());
    assert!(fd.is_readable());

    let mut flags = fd.get_flags();
    assert_eq!(fd.get_flags(), libc::FD_CLOEXEC);
    flags &= !libc::FD_CLOEXEC;
    fd.set_flags(flags);
    assert_eq!(fd.get_flags(), 0);

    let mut fd2 = fd.duplicate(libc::F_DUPFD_CLOEXEC);
    assert!(fd.is_valid());
    assert!(fd.is_readable());
    assert!(fd2.is_valid());
    assert!(fd2.is_readable());

    // SAFETY: `take` released the descriptor; fd3 is its only owner.
    let mut fd3 = unsafe { FileDescriptor::from_raw(fd2.take()) };
    assert!(fd.is_valid());
    assert!(fd.is_readable());
    assert!(!fd2.is_valid());
    assert!(!fd2.is_readable());

    // .duplicate default flags is FD_CLOEXEC
    assert_eq!(fd3.get_flags(), libc::FD_CLOEXEC);

    fd.reset();
    fd2.reset();
    fd3.reset();

    assert!(!fd.is_readable());
    assert!(!fd2.is_readable());
    assert!(!fd3.is_readable());

    let _ = std::fs::remove_file(&name);
}
