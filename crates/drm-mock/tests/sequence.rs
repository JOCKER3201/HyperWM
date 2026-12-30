//! Vblank counters and events on the mock device: CRTC_GET_SEQUENCE,
//! CRTC_QUEUE_SEQUENCE and WAIT_VBLANK events, delivered only by
//! `complete_page_flips` (include/uapi/drm/drm.h), several whole events per
//! read as the kernel returns them.

mod common;

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

fn sequence_event(bytes: &[u8]) -> DrmEventCrtcSequence {
    assert_eq!(bytes.len(), std::mem::size_of::<DrmEventCrtcSequence>());
    // SAFETY: the length matches and the structure is plain integers.
    unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) }
}

#[test]
fn vblanks_count_only_on_active_crtcs() {
    let gpu = Gpu::dual();
    gpu.modeset(0, 0);
    assert_eq!(drm_crtc_get_sequence(gpu.fd(), gpu.crtc(0)).unwrap().0, 0);
    gpu.drm.complete_page_flips();
    gpu.drm.complete_page_flips();
    let (seq, ns) = drm_crtc_get_sequence(gpu.fd(), gpu.crtc(0)).unwrap();
    assert_eq!(seq, 2);
    assert_eq!(ns as i64, gpu.drm.snapshot().crtcs[0].last_vblank_ns);
    // The time is CLOCK_MONOTONIC.
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let now_ns = now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64;
    assert!(ns <= now_ns && ns > 0);
    let mut raw = DrmCrtcGetSequence {
        crtc_id: gpu.crtc(1),
        ..Default::default()
    };
    // SAFETY: `DrmCrtcGetSequence` is the argument of DRM_IOCTL_CRTC_GET_SEQUENCE.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_CRTC_GET_SEQUENCE, &mut raw).unwrap() };
    assert_eq!((raw.active, raw.sequence), (0, 0));
    assert_errno(drm_crtc_get_sequence(gpu.fd(), 0xdead), Errno::NOENT);
}

#[test]
fn queued_sequence_events_arrive_at_their_vblank() {
    let gpu = Gpu::single();
    let crtc = gpu.crtc(0);
    // A CRTC that is off has no vblanks to wait for.
    assert_errno(
        drm_crtc_queue_sequence(gpu.fd(), crtc, DRM_CRTC_SEQUENCE_RELATIVE, 1, 0),
        Errno::INVAL,
    );
    gpu.modeset(0, 0);
    assert_eq!(
        drm_crtc_queue_sequence(gpu.fd(), crtc, DRM_CRTC_SEQUENCE_RELATIVE, 2, 0xabc).unwrap(),
        2
    );
    assert_eq!(
        drm_crtc_queue_sequence(gpu.fd(), crtc, 0, 1, 0xdef).unwrap(),
        1
    );
    // NEXT_ON_MISS moves a passed target to the next vblank.
    assert_eq!(
        drm_crtc_queue_sequence(gpu.fd(), crtc, DRM_CRTC_SEQUENCE_NEXT_ON_MISS, 0, 0x123).unwrap(),
        1
    );
    assert_errno(
        drm_crtc_queue_sequence(gpu.fd(), crtc, 0x10, 1, 0),
        Errno::INVAL,
    );
    assert_eq!(gpu.drm.complete_page_flips(), 2);
    let events: Vec<DrmEventCrtcSequence> = read_events(gpu.fd())
        .iter()
        .map(|e| sequence_event(e))
        .collect();
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|e| e.base.type_ == DRM_EVENT_CRTC_SEQUENCE
                && e.base.length == 32
                && e.sequence == 1)
    );
    assert_eq!(events[0].user_data, 0xdef);
    assert_eq!(events[1].user_data, 0x123);
    assert_eq!(
        events[0].time_ns,
        gpu.drm.snapshot().crtcs[0].last_vblank_ns
    );
    assert_eq!(gpu.drm.complete_page_flips(), 1);
    let seen = std::cell::RefCell::new(Vec::new());
    let mut ctx = DrmEventContext {
        sequence_handler: Some(Box::new(|data, _, seq| seen.borrow_mut().push((data, seq)))),
        ..Default::default()
    };
    drm_handle_event(gpu.fd(), &mut ctx).unwrap();
    drop(ctx);
    assert_eq!(seen.into_inner(), vec![(0xabc, 2)]);
}

#[test]
fn wait_vblank_events() {
    let gpu = Gpu::dual();
    gpu.modeset(1, 1);
    // The second CRTC through _DRM_VBLANK_SECONDARY, then the high-CRTC field.
    let mut vbl = DrmWaitVblank {
        type_: DRM_VBLANK_RELATIVE | DRM_VBLANK_EVENT | DRM_VBLANK_SECONDARY,
        sequence: 1,
        tval_sec: 55,
        tval_usec: 0,
    };
    drm_wait_vblank(gpu.fd(), &mut vbl).unwrap();
    assert_eq!(vbl.sequence, 1);
    let mut vbl = DrmWaitVblank {
        type_: DRM_VBLANK_RELATIVE | DRM_VBLANK_EVENT | (1 << DRM_VBLANK_HIGH_CRTC_SHIFT),
        sequence: 2,
        tval_sec: 66,
        tval_usec: 0,
    };
    drm_wait_vblank(gpu.fd(), &mut vbl).unwrap();
    gpu.drm.complete_page_flips();
    let events = read_events(gpu.fd());
    assert_eq!(events.len(), 1);
    let event = vblank_event(&events[0]);
    assert_eq!(
        (
            event.base.type_,
            event.user_data,
            event.sequence,
            event.crtc_id
        ),
        (DRM_EVENT_VBLANK, 55, 1, gpu.crtc(1))
    );
    gpu.drm.complete_page_flips();
    assert_eq!(vblank_event(&read_events(gpu.fd())[0]).user_data, 66);
    // A query of the current count needs no waiting.
    let mut vbl = DrmWaitVblank {
        type_: DRM_VBLANK_RELATIVE | DRM_VBLANK_SECONDARY,
        sequence: 0,
        tval_sec: 0,
        tval_usec: 0,
    };
    drm_wait_vblank(gpu.fd(), &mut vbl).unwrap();
    assert_eq!(vbl.sequence, 2);
    // Waiting for a future vblank without an event cannot be served.
    let mut vbl = DrmWaitVblank {
        type_: DRM_VBLANK_RELATIVE | DRM_VBLANK_SECONDARY,
        sequence: 1,
        tval_sec: 0,
        tval_usec: 0,
    };
    assert_errno(drm_wait_vblank(gpu.fd(), &mut vbl), Errno::BUSY);
    // The first CRTC is off; signals are not supported.
    let mut vbl = DrmWaitVblank {
        type_: DRM_VBLANK_RELATIVE | DRM_VBLANK_EVENT,
        sequence: 1,
        tval_sec: 0,
        tval_usec: 0,
    };
    assert_errno(drm_wait_vblank(gpu.fd(), &mut vbl), Errno::INVAL);
    let mut vbl = DrmWaitVblank {
        type_: DRM_VBLANK_RELATIVE | DRM_VBLANK_SIGNAL | DRM_VBLANK_SECONDARY,
        sequence: 1,
        tval_sec: 0,
        tval_usec: 0,
    };
    assert_errno(drm_wait_vblank(gpu.fd(), &mut vbl), Errno::INVAL);
}

#[test]
fn each_read_returns_whole_events() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let crtc = gpu.crtc(0);
    for i in 0..40 {
        drm_crtc_queue_sequence(gpu.fd(), crtc, DRM_CRTC_SEQUENCE_RELATIVE, 1, i).unwrap();
    }
    assert_eq!(gpu.drm.complete_page_flips(), 40);
    // 40 events of 32 bytes exceed one 1024-byte read: the first read gets
    // 32 whole events, the second the remaining 8.
    let messages = read_messages(gpu.fd());
    assert_eq!(
        messages.iter().map(|m| m.len()).collect::<Vec<_>>(),
        vec![1024, 256]
    );
    let events: Vec<Vec<u8>> = messages.concat().chunks(32).map(|c| c.to_vec()).collect();
    let data: Vec<u64> = events.iter().map(|e| sequence_event(e).user_data).collect();
    assert_eq!(data, (0..40).collect::<Vec<u64>>());
    // Events of another open file stay with it.
    let other = gpu.drm.open_primary().unwrap();
    drm_crtc_queue_sequence(&other, crtc, DRM_CRTC_SEQUENCE_RELATIVE, 1, 9).unwrap();
    gpu.drm.complete_page_flips();
    assert!(read_events(gpu.fd()).is_empty());
    assert_eq!(read_events(&other).len(), 1);
}

#[test]
fn events_of_a_closed_file_are_dropped() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let other = gpu.drm.open_primary().unwrap();
    drm_crtc_queue_sequence(&other, gpu.crtc(0), DRM_CRTC_SEQUENCE_RELATIVE, 1, 1).unwrap();
    drop(other);
    assert_eq!(gpu.drm.complete_page_flips(), 0);
}

#[test]
fn realtime_timestamps_without_the_monotonic_cap() {
    let mut config = MockDrmConfig::single_output();
    config.caps.timestamp_monotonic = false;
    let gpu = Gpu::new(config);
    gpu.modeset(0, 0);
    gpu.drm.complete_page_flips();
    let ns = gpu.drm.snapshot().crtcs[0].last_vblank_ns;
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Realtime);
    // Within a minute of the wall clock.
    assert!((now.tv_sec as i64 - ns / 1_000_000_000).abs() < 60);
}
