//! The fake libseat backend: device opening, enable and disable events
//! through the seat fd, acknowledgement and the mock GPUs' master.

use std::cell::RefCell;
use std::os::fd::BorrowedFd;
use std::path::Path;
use std::rc::Rc;

use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use hyperwm_seat::{Errno, SeatListener};

fn readable(raw: i32) -> bool {
    // SAFETY: the seat keeps its fd open while the test runs.
    let fd = unsafe { BorrowedFd::borrow_raw(raw) };
    let mut pfd = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let zero = rustix::time::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    rustix::event::poll(&mut pfd, Some(&zero)).unwrap() > 0
}

/// A listener recording the events; it acknowledges disables as the backend does.
fn recording() -> (SeatListener, Rc<RefCell<Vec<&'static str>>>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let (a, b) = (log.clone(), log.clone());
    let listener = SeatListener::new(
        move |_| a.borrow_mut().push("enable"),
        move |seat| {
            b.borrow_mut().push("disable");
            seat.disable_seat().unwrap();
        },
    );
    (listener, log)
}

#[test]
fn opening_the_seat_queues_the_first_enable() {
    let seat = FakeSeat::new("seat0");
    let (listener, log) = recording();
    let libseat = seat.open(listener).unwrap();
    assert_eq!(libseat.seat_name(), "seat0");
    let fd = libseat.get_fd().unwrap();
    assert!(readable(fd));
    assert_eq!(libseat.dispatch(0).unwrap(), 1);
    assert_eq!(*log.borrow(), ["enable"]);
    assert!(!readable(fd));
    assert_eq!(libseat.dispatch(0).unwrap(), 0);
}

#[test]
fn devices_open_through_their_openers() {
    let seat = FakeSeat::new("seat0");
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    seat.add_mock_drm("/dev/dri/card0", &gpu);
    seat.add_device("/dev/input/event3", || {
        Ok(rustix::fs::memfd_create(
            "event3",
            rustix::fs::MemfdFlags::CLOEXEC,
        )?)
    });
    let (listener, _) = recording();
    let libseat = seat.open(listener).unwrap();
    let (id, fd) = libseat.open_device(Path::new("/dev/dri/card0")).unwrap();
    assert_eq!(drm_get_version(&fd).unwrap().name, "i915");
    assert!(drm_is_master(&fd));
    let (id2, _input) = libseat.open_device(Path::new("/dev/input/event3")).unwrap();
    assert_ne!(id, id2);
    let mut open = seat.open_devices();
    open.sort();
    assert_eq!(
        open,
        [
            Path::new("/dev/dri/card0").to_path_buf(),
            Path::new("/dev/input/event3").to_path_buf()
        ]
    );
    assert_eq!(
        libseat.open_device(Path::new("/dev/missing")).err(),
        Some(Errno::NOENT)
    );
    libseat.close_device(id2).unwrap();
    assert_eq!(libseat.close_device(id2).err(), Some(Errno::NOENT));
    assert_eq!(
        seat.open_devices(),
        [Path::new("/dev/dri/card0").to_path_buf()]
    );
}

#[test]
fn vt_switches_drop_and_restore_master() {
    let seat = FakeSeat::new("seat1");
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    seat.add_mock_drm("/dev/dri/card0", &gpu);
    let (listener, log) = recording();
    let libseat = seat.open(listener).unwrap();
    libseat.dispatch(0).unwrap();
    let (_, fd) = libseat.open_device(Path::new("/dev/dri/card0")).unwrap();
    assert!(drm_is_master(&fd));

    seat.queue_active(false);
    assert!(readable(libseat.get_fd().unwrap()));
    libseat.dispatch(0).unwrap();
    assert!(!seat.is_active());
    // The listener acknowledged: the seat revoked master.
    assert!(!drm_is_master(&fd));
    assert!(gpu.snapshot().master_revoked);
    // Devices do not open while the seat is away.
    assert_eq!(
        libseat.open_device(Path::new("/dev/dri/card0")).err(),
        Some(Errno::PERM)
    );

    seat.queue_active(true);
    libseat.dispatch(0).unwrap();
    assert!(seat.is_active());
    assert!(drm_is_master(&fd));
    assert_eq!(*log.borrow(), ["enable", "disable", "enable"]);

    libseat.switch_session(3).unwrap();
    assert_eq!(libseat.switch_session(0).err(), Some(Errno::INVAL));
    assert_eq!(seat.switch_requests(), [3]);
    libseat.close_seat().unwrap();
}
