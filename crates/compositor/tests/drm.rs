// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The regular file is created under CARGO_TARGET_TMPDIR instead of /tmp.

use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;

use hyperwm_compositor::helpers::drm;

#[test]
fn helpers_drm_dev_id_from_fd_character_device() {
    let file = std::fs::File::open("/dev/null").expect("open /dev/null");

    let rdev = file.metadata().expect("fstat").rdev();

    let dev_id = drm::dev_id_from_fd(file.as_raw_fd());
    assert!(dev_id.is_some());
    assert_eq!(dev_id.unwrap(), rdev);
}

#[test]
fn helpers_drm_dev_id_from_fd_rejects_regular_files() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("hyperwm-drm-test-regular");
    let file = std::fs::File::create(&path).expect("create a regular file");

    assert!(drm::dev_id_from_fd(file.as_raw_fd()).is_none());

    drop(file);
    let _ = std::fs::remove_file(&path);
}
