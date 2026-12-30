// HyperWM: seatd 0.9.3 (MIT) has no
// test for libseat/backend/logind.c; these tests run it against a mock
// org.freedesktop.login1 peer on a socketpair (tests/common/mod.rs).
// See LICENSES/seatd-MIT.txt.

mod common;

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::{MockLogind, MockState};
use hyperwm_seat::backend::logind::open_seat_on_connection;
use hyperwm_seat::{Errno, Libseat, SeatListener};

type Events = Rc<RefCell<Vec<&'static str>>>;

fn listener(events: &Events) -> SeatListener {
    let (on, off) = (events.clone(), events.clone());
    SeatListener::new(
        move |_| on.borrow_mut().push("enable"),
        move |_| off.borrow_mut().push("disable"),
    )
}

fn open(name: &str, active: bool) -> (MockLogind, Libseat, Events) {
    let mut mock = MockLogind::start(MockState::new(name, active));
    let events = Events::default();
    let seat = open_seat_on_connection(
        listener(&events),
        mock.take_client(),
        Some("31"),
        Some("wayland"),
    )
    .unwrap();
    (mock, seat, events)
}

/// Dispatches until `done` holds or two seconds pass.
fn dispatch_until(seat: &Libseat, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "timed out waiting for an event"
        );
        seat.dispatch(100).unwrap();
    }
}

#[test]
fn logind_open_takes_control_and_reports_the_initial_state() {
    let (mock, seat, events) = open("dev_a", true);

    assert_eq!(seat.seat_name(), "seat0");
    assert_eq!(
        mock.state.calls(),
        [
            "GetSession 31",
            "GetSession 31",
            "GetSeat seat0",
            "Get Active",
            "TakeControl false",
            "SetType wayland"
        ]
    );

    // The fd is readable right away so a poll loop makes the first dispatch.
    assert!(seat.get_fd().unwrap() >= 0);
    assert!(events.borrow().is_empty());
    assert_eq!(seat.dispatch(1000).unwrap(), 0);
    assert_eq!(*events.borrow(), ["enable"]);

    // Nothing is pending afterwards.
    assert_eq!(seat.dispatch(0).unwrap(), 0);
    assert_eq!(*events.borrow(), ["enable"]);
}

#[test]
fn logind_inactive_session_starts_disabled() {
    let (_mock, seat, events) = open("dev_b", false);

    seat.dispatch(0).unwrap();
    assert_eq!(*events.borrow(), ["disable"]);
}

#[test]
fn logind_session_found_by_pid_and_then_by_user_display() {
    let mut mock = MockLogind::start(MockState::new("dev_c", true));
    let seat =
        open_seat_on_connection(listener(&Events::default()), mock.take_client(), None, None)
            .unwrap();
    assert_eq!(seat.seat_name(), "seat0");
    assert_eq!(&mock.state.calls()[..1], ["GetSessionByPID true"]);
    assert!(!mock.state.calls().iter().any(|c| c.starts_with("GetUser")));
    assert!(!mock.state.calls().iter().any(|c| c.starts_with("SetType")));

    let mut mock = MockLogind::start(MockState::new("dev_c2", true));
    mock.state.no_session_for_pid.store(true, Ordering::SeqCst);
    let seat =
        open_seat_on_connection(listener(&Events::default()), mock.take_client(), None, None)
            .unwrap();
    assert_eq!(seat.seat_name(), "seat0");
    assert_eq!(
        &mock.state.calls()[..2],
        ["GetSessionByPID true", "GetUser true"]
    );
}

#[test]
fn logind_unknown_session_and_failed_take_control_fail_the_open() {
    let mut mock = MockLogind::start(MockState::new("dev_d", true));
    let err = open_seat_on_connection(
        listener(&Events::default()),
        mock.take_client(),
        Some("99"),
        None,
    )
    .err();
    assert_eq!(err, Some(Errno::ACCESS)); // org.freedesktop.DBus.Error.Failed

    let mut mock = MockLogind::start(MockState::new("dev_d2", true));
    mock.state.fail_take_control.store(true, Ordering::SeqCst);
    let err = open_seat_on_connection(
        listener(&Events::default()),
        mock.take_client(),
        Some("31"),
        None,
    )
    .err();
    assert_eq!(err, Some(Errno::ACCESS));
}

#[test]
fn logind_open_and_close_device() {
    let (mock, seat, _events) = open("dev_e", true);

    // A device node: only its numbers are used, nothing is opened.
    let (id, fd) = seat.open_device(Path::new("/dev/null")).unwrap();
    use std::os::fd::AsRawFd;
    assert_eq!(id, fd.as_raw_fd());
    let mut contents = String::new();
    fs::File::from(fd.try_clone().unwrap())
        .read_to_string(&mut contents)
        .unwrap();
    assert_eq!(contents, "device contents");

    seat.close_device(id).unwrap();
    let calls = mock.state.calls();
    assert!(calls.contains(&"TakeDevice 1 3".to_string()));
    assert_eq!(calls.last().unwrap(), "ReleaseDevice 1 3");

    assert_eq!(seat.close_device(-1), Err(Errno::INVAL));
    assert_eq!(seat.close_device(1 << 20), Err(Errno::BADF));
    // The id is forgotten once released.
    assert_eq!(seat.close_device(id), Err(Errno::BADF));
    assert_eq!(
        seat.open_device(Path::new("/nonexistent/device")).err(),
        Some(Errno::NOENT)
    );
}

#[test]
fn logind_switch_session() {
    let (mock, seat, _events) = open("dev_f", true);

    seat.switch_session(4).unwrap();
    assert_eq!(mock.state.calls().last().unwrap(), "SwitchTo 4");
    assert_eq!(seat.switch_session(-1), Err(Errno::INVAL));
}

#[test]
fn logind_pause_device_disables_the_seat_and_completes_the_pause() {
    let (mock, seat, events) = open("dev_g", true);
    seat.dispatch(0).unwrap();

    mock.pause_device(226, 0, "pause");
    dispatch_until(&seat, || events.borrow().len() == 2);
    assert_eq!(*events.borrow(), ["enable", "disable"]);
    assert_eq!(
        mock.state.calls().last().unwrap(),
        "PauseDeviceComplete 226 0"
    );
}

#[test]
fn logind_force_and_gone_pauses_are_not_acknowledged() {
    let (mock, seat, events) = open("dev_h", true);
    seat.dispatch(0).unwrap();

    mock.pause_device(226, 0, "force");
    mock.pause_device(226, 1, "gone");
    // Both signals are consumed (the count is of handled events) without any reaction.
    let mut handled = 0;
    let start = Instant::now();
    while handled < 2 {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "timed out waiting for the signals"
        );
        handled += seat.dispatch(100).unwrap();
    }
    assert_eq!(handled, 2);
    assert_eq!(*events.borrow(), ["enable"]);
    assert!(
        !mock
            .state
            .calls()
            .iter()
            .any(|c| c.starts_with("PauseDeviceComplete"))
    );
}

#[test]
fn logind_active_property_changes_toggle_the_seat() {
    let (mock, seat, events) = open("dev_i", true);
    seat.dispatch(0).unwrap();

    mock.active_changed(false);
    dispatch_until(&seat, || events.borrow().len() == 2);
    mock.active_changed(true);
    dispatch_until(&seat, || events.borrow().len() == 3);
    assert_eq!(*events.borrow(), ["enable", "disable", "enable"]);

    // Setting the same state again is not reported twice.
    mock.active_changed(true);
    std::thread::sleep(Duration::from_millis(100));
    seat.dispatch(0).unwrap();
    assert_eq!(events.borrow().len(), 3);
}

#[test]
fn logind_signals_are_handled_in_bus_order() {
    let (mock, seat, events) = open("dev_o", true);
    seat.dispatch(0).unwrap();

    // A pause followed by a quick switch back: the session ends up active. The
    // PauseDevice and PropertiesChanged signals must not be reordered.
    mock.pause_device(226, 0, "pause");
    mock.active_changed(false);
    mock.active_changed(true);
    dispatch_until(&seat, || events.borrow().len() == 3);
    assert_eq!(*events.borrow(), ["enable", "disable", "enable"]);
}

#[test]
fn logind_invalidated_active_property_is_fetched() {
    let (mock, seat, events) = open("dev_j", true);
    seat.dispatch(0).unwrap();

    mock.active_invalidated(false);
    dispatch_until(&seat, || events.borrow().len() == 2);
    assert_eq!(*events.borrow(), ["enable", "disable"]);
}

#[test]
fn logind_changes_of_other_interfaces_are_ignored() {
    let (mock, seat, events) = open("dev_k", true);
    seat.dispatch(0).unwrap();

    mock.other_interface_changed();
    mock.active_changed(false);
    dispatch_until(&seat, || events.borrow().len() == 2);
    assert_eq!(*events.borrow(), ["enable", "disable"]);
}

#[test]
fn logind_close_seat_releases_control() {
    let (mock, seat, _events) = open("dev_l", true);

    seat.close_seat().unwrap();
    assert_eq!(mock.state.calls().last().unwrap(), "ReleaseControl");
}

#[test]
fn logind_disable_seat_is_a_noop() {
    let (mock, seat, _events) = open("dev_m", true);
    let before = mock.state.calls().len();

    seat.disable_seat().unwrap();
    assert_eq!(mock.state.calls().len(), before);
}

#[test]
fn logind_lost_connection_is_reported_by_dispatch() {
    let (mock, seat, _events) = open("dev_n", true);
    seat.dispatch(0).unwrap();

    drop(mock);
    let start = Instant::now();
    loop {
        match seat.dispatch(100) {
            Err(e) => {
                assert_eq!(e, Errno::CONNRESET);
                break;
            }
            Ok(_) => assert!(
                start.elapsed() < Duration::from_secs(2),
                "the lost connection was never reported"
            ),
        }
    }
}
