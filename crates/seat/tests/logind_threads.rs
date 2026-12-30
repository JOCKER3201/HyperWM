// HyperWM: checks that closing a
// logind seat ends its signal watcher threads. This file holds one test so no
// other test in the process owns watcher threads.

mod common;

use std::fs;
use std::time::{Duration, Instant};

use common::{MockLogind, MockState};
use hyperwm_seat::SeatListener;
use hyperwm_seat::backend::logind::open_seat_on_connection;

fn watcher_threads() -> usize {
    fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|task| fs::read_to_string(task.unwrap().path().join("comm")).ok())
        .filter(|name| name.trim_end() == "libseat-logind")
        .count()
}

fn wait_for_threads(expected: usize) {
    let start = Instant::now();
    while watcher_threads() != expected {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "expected {expected} watcher threads, found {}",
            watcher_threads()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn logind_watcher_threads_end_when_the_seat_closes() {
    let mut mock = MockLogind::start(MockState::new("threads_a", true));
    let seat = open_seat_on_connection(
        SeatListener::new(|_| {}, |_| {}),
        mock.take_client(),
        Some("31"),
        None,
    )
    .unwrap();
    wait_for_threads(1);

    seat.close_seat().unwrap();
    wait_for_threads(0);

    // Dropping a seat without closing it stops the watchers as well.
    let mut mock = MockLogind::start(MockState::new("threads_b", true));
    let seat = open_seat_on_connection(
        SeatListener::new(|_| {}, |_| {}),
        mock.take_client(),
        Some("31"),
        None,
    )
    .unwrap();
    wait_for_threads(1);
    drop(seat);
    wait_for_threads(0);
}
