//! Syncobjs and sync_files on the mock device through hyperwm-drm's
//! drmSyncobj* API: binary and timeline points, waits, queries, transfers,
//! fd export and import (also between devices) and eventfd notification
//! (include/uapi/drm/drm.h: DRM_IOCTL_SYNCOBJ_*).

mod common;

use std::os::fd::{AsFd, OwnedFd};

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

fn now_ns() -> i64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64
}

fn eventfd() -> OwnedFd {
    rustix::event::eventfd(
        0,
        rustix::event::EventfdFlags::CLOEXEC | rustix::event::EventfdFlags::NONBLOCK,
    )
    .unwrap()
}

fn eventfd_count(fd: &OwnedFd) -> u64 {
    let mut buf = [0u8; 8];
    match rustix::io::read(fd, &mut buf) {
        Ok(8) => u64::from_ne_bytes(buf),
        _ => 0,
    }
}

#[test]
fn binary_syncobjs() {
    let gpu = Gpu::single();
    let a = drm_syncobj_create(gpu.fd(), 0).unwrap();
    let b = drm_syncobj_create(gpu.fd(), DRM_SYNCOBJ_CREATE_SIGNALED).unwrap();
    assert_eq!((a, b), (1, 2));
    // Waiting on a syncobj without a fence is EINVAL unless waiting for submission.
    assert_errno(drm_syncobj_wait(gpu.fd(), &[a], 0, 0), Errno::INVAL);
    assert_errno(
        drm_syncobj_wait(gpu.fd(), &[a], 0, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT),
        Errno::TIME,
    );
    assert_eq!(drm_syncobj_wait(gpu.fd(), &[b], 0, 0).unwrap(), 0);
    assert_eq!(
        drm_syncobj_wait(gpu.fd(), &[a, b], 0, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT).unwrap(),
        1
    );
    assert_errno(
        drm_syncobj_wait(
            gpu.fd(),
            &[a, b],
            0,
            DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL | DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
        ),
        Errno::TIME,
    );
    drm_syncobj_signal(gpu.fd(), &[a]).unwrap();
    drm_syncobj_wait(
        gpu.fd(),
        &[a, b],
        now_ns() + 1_000_000,
        DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL,
    )
    .unwrap();
    drm_syncobj_reset(gpu.fd(), &[a, b]).unwrap();
    assert_errno(drm_syncobj_wait(gpu.fd(), &[b], 0, 0), Errno::INVAL);
    // Unknown handles.
    assert_errno(drm_syncobj_signal(gpu.fd(), &[99]), Errno::NOENT);
    drm_syncobj_destroy(gpu.fd(), a).unwrap();
    assert_errno(drm_syncobj_destroy(gpu.fd(), a), Errno::INVAL);
    assert_errno(drm_syncobj_create(gpu.fd(), 0x80), Errno::INVAL);
}

#[test]
fn timeline_points() {
    let gpu = Gpu::single();
    let t = drm_syncobj_create(gpu.fd(), 0).unwrap();
    assert_eq!(drm_syncobj_query(gpu.fd(), &[t]).unwrap(), vec![0]);
    drm_syncobj_timeline_signal(gpu.fd(), &[t], &[3]).unwrap();
    assert_eq!(drm_syncobj_query(gpu.fd(), &[t]).unwrap(), vec![3]);
    assert_eq!(
        drm_syncobj_timeline_wait(gpu.fd(), &[t], &[2], 0, 0).unwrap(),
        0
    );
    // An unsubmitted point.
    assert_errno(
        drm_syncobj_timeline_wait(gpu.fd(), &[t], &[5], 0, 0),
        Errno::INVAL,
    );
    assert_errno(
        drm_syncobj_timeline_wait(
            gpu.fd(),
            &[t],
            &[5],
            0,
            DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
        ),
        Errno::TIME,
    );
    // A pending point from a sync_file: available but not signaled.
    let fence = MockFence::new();
    let file = fence.sync_file().unwrap();
    let staging = drm_syncobj_create(gpu.fd(), 0).unwrap();
    drm_syncobj_import_sync_file(gpu.fd(), staging, &file).unwrap();
    drm_syncobj_transfer(gpu.fd(), t, 5, staging, 0, 0).unwrap();
    assert_eq!(
        drm_syncobj_query2(gpu.fd(), &[t], DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED).unwrap(),
        vec![5]
    );
    assert_eq!(drm_syncobj_query(gpu.fd(), &[t]).unwrap(), vec![3]);
    assert_eq!(
        drm_syncobj_timeline_wait(
            gpu.fd(),
            &[t],
            &[5],
            0,
            DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE
        )
        .unwrap(),
        0
    );
    assert_errno(
        drm_syncobj_timeline_wait(gpu.fd(), &[t], &[5], 0, 0),
        Errno::TIME,
    );
    let state = gpu.drm.snapshot();
    let entry = state.syncobjs.iter().find(|s| s.handle == t).unwrap();
    assert_eq!((entry.point, entry.last_submitted), (3, 5));
    fence.signal();
    assert_eq!(drm_syncobj_query(gpu.fd(), &[t]).unwrap(), vec![5]);
    drm_syncobj_timeline_wait(gpu.fd(), &[t], &[5], 0, 0).unwrap();
    // Point 0 of a timeline call is the binary fence.
    drm_syncobj_timeline_signal(gpu.fd(), &[staging], &[0]).unwrap();
    drm_syncobj_wait(gpu.fd(), &[staging], 0, 0).unwrap();
    assert_errno(
        drm_syncobj_timeline_signal(gpu.fd(), &[t, staging], &[1]),
        Errno::INVAL,
    );
}

#[test]
fn waits_block_until_a_signal_from_another_thread() {
    let gpu = Gpu::single();
    let t = drm_syncobj_create(gpu.fd(), 0).unwrap();
    let fd = gpu.fd.try_clone().unwrap();
    let signaller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        drm_syncobj_timeline_signal(&fd, &[t], &[1]).unwrap();
    });
    drm_syncobj_timeline_wait(
        gpu.fd(),
        &[t],
        &[1],
        now_ns() + 5_000_000_000,
        DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
    )
    .unwrap();
    signaller.join().unwrap();
}

#[test]
fn sync_file_export_and_import() {
    let gpu = Gpu::single();
    let a = drm_syncobj_create(gpu.fd(), 0).unwrap();
    // Nothing to export without a fence.
    assert_errno(drm_syncobj_export_sync_file(gpu.fd(), a), Errno::INVAL);
    drm_syncobj_signal(gpu.fd(), &[a]).unwrap();
    let file = drm_syncobj_export_sync_file(gpu.fd(), a).unwrap();
    // A signaled fence's sync_file polls readable.
    assert!(readable(&file));
    assert!(MockFence::from_sync_file(&file).unwrap().is_signaled());
    let b = drm_syncobj_create(gpu.fd(), 0).unwrap();
    drm_syncobj_import_sync_file(gpu.fd(), b, &file).unwrap();
    drm_syncobj_wait(gpu.fd(), &[b], 0, 0).unwrap();
    // Exporting a timeline point as a sync_file.
    let fence = MockFence::new();
    let pending = fence.sync_file().unwrap();
    let mut args = DrmSyncobjHandle {
        handle: b,
        flags: DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE
            | DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_TIMELINE,
        fd: std::os::fd::AsRawFd::as_raw_fd(&pending),
        pad: 0,
        point: 4,
    };
    // SAFETY: `DrmSyncobjHandle` is the argument of DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE, &mut args).unwrap() };
    let mut out = DrmSyncobjHandle {
        handle: b,
        flags: DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE
            | DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_TIMELINE,
        fd: -1,
        pad: 0,
        point: 4,
    };
    // SAFETY: as above, DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, &mut out).unwrap() };
    // SAFETY: the device created this fd for us.
    let exported = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(out.fd) };
    assert!(!readable(&exported));
    fence.signal();
    assert!(readable(&exported));
    // An fd that is not a sync_file.
    let not_a_fence = std::fs::File::open(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert_errno(
        drm_syncobj_import_sync_file(gpu.fd(), b, &not_a_fence),
        Errno::INVAL,
    );
}

#[test]
fn syncobj_fds_share_the_object_between_devices() {
    let a = Gpu::single();
    let b = Gpu::new(MockDrmConfig {
        primary_minor: 1,
        render_minor: Some(129),
        ..MockDrmConfig::single_output()
    });
    let h = drm_syncobj_create(a.fd(), 0).unwrap();
    let fd = drm_syncobj_handle_to_fd(a.fd(), h).unwrap();
    let h_b = drm_syncobj_fd_to_handle(b.fd(), &fd).unwrap();
    drm_syncobj_timeline_signal(b.fd(), &[h_b], &[7]).unwrap();
    assert_eq!(drm_syncobj_query(a.fd(), &[h]).unwrap(), vec![7]);
    // The object outlives the exporting handle.
    drm_syncobj_destroy(a.fd(), h).unwrap();
    drop(fd);
    assert_eq!(drm_syncobj_query(b.fd(), &[h_b]).unwrap(), vec![7]);
    let sync_file = MockFence::new().sync_file().unwrap();
    assert_errno(drm_syncobj_fd_to_handle(b.fd(), &sync_file), Errno::INVAL);
}

#[test]
fn eventfds_fire_when_points_signal() {
    let gpu = Gpu::single();
    let t = drm_syncobj_create(gpu.fd(), 0).unwrap();
    let signaled = eventfd();
    let available = eventfd();
    drm_syncobj_eventfd(gpu.fd(), t, 2, &signaled, 0).unwrap();
    drm_syncobj_eventfd(
        gpu.fd(),
        t,
        2,
        &available,
        DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE,
    )
    .unwrap();
    assert_eq!(eventfd_count(&signaled), 0);
    let fence = MockFence::new();
    let staging = drm_syncobj_create(gpu.fd(), 0).unwrap();
    drm_syncobj_import_sync_file(gpu.fd(), staging, fence.sync_file().unwrap()).unwrap();
    drm_syncobj_transfer(gpu.fd(), t, 2, staging, 0, 0).unwrap();
    assert_eq!(eventfd_count(&available), 1);
    assert_eq!(eventfd_count(&signaled), 0);
    fence.signal();
    assert_eq!(eventfd_count(&signaled), 1);
    // A point that has already signaled fires at once.
    let late = eventfd();
    drm_syncobj_eventfd(gpu.fd(), t, 1, &late, 0).unwrap();
    assert_eq!(eventfd_count(&late), 1);
    assert_errno(
        drm_syncobj_eventfd(gpu.fd(), t, 1, &late, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL),
        Errno::INVAL,
    );
}

#[test]
fn out_fences_import_into_syncobjs() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let crtc = gpu.crtc(0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let mut fence_fd: i32 = -1;
    let mut req = gpu.one(gpu.primary(0), "FB_ID", fb as u64);
    drm_mode_atomic_add_property(
        &mut req,
        crtc,
        gpu.prop(crtc, "OUT_FENCE_PTR"),
        &mut fence_fd as *mut i32 as u64,
    )
    .unwrap();
    drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_NONBLOCK, 0).unwrap();
    // SAFETY: the device created this fd for us.
    let fence = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fence_fd) };
    let s = drm_syncobj_create(gpu.fd(), 0).unwrap();
    drm_syncobj_import_sync_file(gpu.fd(), s, fence.as_fd()).unwrap();
    let notify = eventfd();
    drm_syncobj_eventfd(gpu.fd(), s, 0, &notify, 0).unwrap();
    assert_errno(drm_syncobj_wait(gpu.fd(), &[s], 0, 0), Errno::TIME);
    gpu.drm.complete_page_flips();
    drm_syncobj_wait(gpu.fd(), &[s], 0, 0).unwrap();
    assert_eq!(eventfd_count(&notify), 1);
}

#[test]
fn syncobjs_follow_the_caps() {
    let mut config = MockDrmConfig::single_output();
    config.caps.syncobj_timeline = false;
    let gpu = Gpu::new(config);
    let s = drm_syncobj_create(gpu.fd(), 0).unwrap();
    assert_errno(
        drm_syncobj_timeline_signal(gpu.fd(), &[s], &[1]),
        Errno::OPNOTSUPP,
    );
    assert_errno(drm_syncobj_query(gpu.fd(), &[s]), Errno::OPNOTSUPP);
    let mut config = MockDrmConfig::single_output();
    config.caps.syncobj = false;
    let gpu = Gpu::new(config);
    assert_errno(drm_syncobj_create(gpu.fd(), 0), Errno::OPNOTSUPP);
}

#[test]
fn closing_a_file_drops_its_syncobj_handles() {
    let gpu = Gpu::single();
    let render = gpu.drm.open_render().unwrap();
    drm_syncobj_create(&render, 0).unwrap();
    assert_eq!(gpu.drm.snapshot().syncobjs.len(), 1);
    drop(render);
    assert!(gpu.drm.snapshot().syncobjs.is_empty());
}
