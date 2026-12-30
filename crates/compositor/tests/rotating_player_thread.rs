// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// Promises and futures with timeouts are `std::sync::mpsc` channels with
// `recv_timeout`; an asynchronous task is a spawned thread whose end is a
// channel message; a thread's identity is `std::thread::current().id()`.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use hyperwm_compositor::bell::impl_::rotating_player_thread::RotatingPlayerThread;

const ONE_SECOND: Duration = Duration::from_secs(1);
const MS_200: Duration = Duration::from_millis(200);

#[test]
fn rotating_player_thread_executes_queued_data_on_worker_thread() {
    let (tx, rx) = channel::<(ThreadId, String)>();
    let tx = Mutex::new(tx);
    let caller_thread = std::thread::current().id();

    let player = RotatingPlayerThread::new(move |data: &str| {
        let _ = tx
            .lock()
            .unwrap()
            .send((std::thread::current().id(), data.to_string()));
    });
    player.queue("sound".to_string());

    let (thread, data) = rx.recv_timeout(ONE_SECOND).expect("ready");
    assert_ne!(thread, caller_thread);
    assert_eq!(data, "sound");
}

#[test]
fn rotating_player_thread_ignores_queued_data_while_busy_without_blocking() {
    let (callback_started_tx, callback_started) = channel::<()>();
    let (release_callback_tx, release_callback) = channel::<()>();
    let (callback_finished_tx, callback_finished) = channel::<()>();
    let (next_data_tx, next_data) = channel::<String>();
    let invocation_count = Arc::new(AtomicI32::new(0));

    let callback_started_tx = Mutex::new(callback_started_tx);
    let release_callback = Mutex::new(release_callback);
    let callback_finished_tx = Mutex::new(callback_finished_tx);
    let next_data_tx = Mutex::new(next_data_tx);
    let count = invocation_count.clone();

    let player = Arc::new(RotatingPlayerThread::new(move |data: &str| {
        if count.fetch_add(1, Ordering::SeqCst) + 1 == 1 {
            let _ = callback_started_tx.lock().unwrap().send(());
            let _ = release_callback.lock().unwrap().recv();
            let _ = callback_finished_tx.lock().unwrap().send(());
            return;
        }

        let _ = next_data_tx.lock().unwrap().send(data.to_string());
    }));

    player.queue("playing".to_string());
    callback_started
        .recv_timeout(ONE_SECOND)
        .expect("callback started");

    let (busy_done_tx, busy_done) = channel::<()>();
    let p = player.clone();
    let busy_queue = std::thread::spawn(move || {
        p.queue("ignored".to_string());
        let _ = busy_done_tx.send(());
    });
    let busy_queue_status = busy_done.recv_timeout(MS_200);

    release_callback_tx.send(()).unwrap();
    busy_queue.join().unwrap();

    assert!(busy_queue_status.is_ok());
    callback_finished
        .recv_timeout(ONE_SECOND)
        .expect("callback finished");
    assert_eq!(
        next_data.recv_timeout(MS_200),
        Err(RecvTimeoutError::Timeout)
    );

    player.queue("accepted".to_string());
    assert_eq!(
        next_data.recv_timeout(ONE_SECOND).expect("ready"),
        "accepted"
    );
    assert_eq!(invocation_count.load(Ordering::SeqCst), 2);
}

#[test]
fn rotating_player_thread_destruction_waits_for_active_callback() {
    let (callback_started_tx, callback_started) = channel::<()>();
    let (release_callback_tx, release_callback) = channel::<()>();
    let callback_started_tx = Mutex::new(callback_started_tx);
    let release_callback = Mutex::new(release_callback);

    let player = Box::new(RotatingPlayerThread::new(move |_: &str| {
        let _ = callback_started_tx.lock().unwrap().send(());
        let _ = release_callback.lock().unwrap().recv();
    }));

    player.queue("sound".to_string());
    callback_started
        .recv_timeout(ONE_SECOND)
        .expect("callback started");

    let (destroyed_tx, destroyed) = channel::<()>();
    let destroy = std::thread::spawn(move || {
        drop(player);
        let _ = destroyed_tx.send(());
    });
    let destroy_status = destroyed.recv_timeout(MS_200);

    release_callback_tx.send(()).unwrap();

    assert_eq!(destroy_status, Err(RecvTimeoutError::Timeout));
    assert!(destroyed.recv_timeout(ONE_SECOND).is_ok());
    destroy.join().unwrap();
}

#[test]
fn rotating_player_thread_repeated_idle_destruction_is_safe() {
    for _ in 0..256 {
        let _player = RotatingPlayerThread::new(|_: &str| {});
    }
}

// HyperWM's own cases.

#[test]
fn stop_is_idempotent_and_queue_after_stop_is_ignored() {
    let (tx, rx) = channel::<String>();
    let tx = Mutex::new(tx);
    let player = RotatingPlayerThread::new(move |data: &str| {
        let _ = tx.lock().unwrap().send(data.to_string());
    });
    player.stop();
    player.stop();
    player.queue("late".to_string());
    assert!(rx.recv_timeout(MS_200).is_err());
}
