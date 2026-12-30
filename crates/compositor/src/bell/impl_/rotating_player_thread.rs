// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// A rotating player thread. This will execute player() on queue() on another
// thread, to not block the main thread with the playing. Additionally, if
// queue() is called while the thread is busy, it will be ignored.
//
// A mutex and a condition variable guard the members (a `Mutex<State>` and a `Condvar` shared with the thread through an `Arc`); the worker is a `JoinHandle` joined by `stop()` and on drop.
// The player must be `Send + Sync`, since it runs on the worker thread; the type is a plain value with `Drop` (it never calls into the compositor), so `stop()` takes `&self`.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;

/// The members the mutex guards.
#[derive(Default)]
struct State {
    /// The pending data (the queued player argument).
    data_pending: Option<String>,
    /// Whether the worker is playing.
    busy: bool,
    /// Whether the worker has to exit.
    exit: bool,
}

/// What the caller and the worker thread share.
struct Shared {
    /// The player that runs on the worker thread.
    player: Box<dyn Fn(&str) + Send + Sync>,
    /// The condition variable the worker waits on.
    cv: Condvar,
    /// The mutex with the members it guards.
    mtx: Mutex<State>,
}

/// A thread that runs a player for the queued data, ignoring requests while it is busy.
pub struct RotatingPlayerThread {
    shared: Arc<Shared>,
    /// The worker thread.
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl RotatingPlayerThread {
    /// Starts the worker thread with `player`.
    pub fn new(player: impl Fn(&str) + Send + Sync + 'static) -> RotatingPlayerThread {
        let shared = Arc::new(Shared {
            player: Box::new(player),
            cv: Condvar::new(),
            mtx: Mutex::new(State::default()),
        });

        let worker = shared.clone();
        let thread = std::thread::spawn(move || run(&worker));

        RotatingPlayerThread {
            shared,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// Queues `data` for the player; ignored while the worker is busy.
    pub fn queue(&self, data: String) {
        {
            let mut lg = self
                .shared
                .mtx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if lg.exit || lg.busy || lg.data_pending.is_some() {
                return;
            }

            lg.data_pending = Some(data);
        }

        self.shared.cv.notify_one();
    }

    /// Asks the worker to exit and joins it.
    pub fn stop(&self) {
        {
            let mut lg = self
                .shared
                .mtx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            lg.exit = true;
        }

        self.shared.cv.notify_one();

        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(thread) = thread else {
            return;
        };

        let _ = thread.join();
    }
}

impl Drop for RotatingPlayerThread {
    /// Stops the worker (see `stop()`).
    fn drop(&mut self) {
        self.stop();
    }
}

/// The worker loop: waits for queued data, plays it, then waits again.
fn run(shared: &Shared) {
    loop {
        let data;
        {
            let lock = shared.mtx.lock().unwrap_or_else(PoisonError::into_inner);
            let mut lock = shared
                .cv
                .wait_while(lock, |s| !(s.exit || s.data_pending.is_some()))
                .unwrap_or_else(PoisonError::into_inner);

            if lock.exit {
                return;
            }

            data = lock.data_pending.take().unwrap_or_default();
            lock.busy = true;
        }

        (shared.player)(&data);

        let mut lg = shared.mtx.lock().unwrap_or_else(PoisonError::into_inner);
        lg.busy = false;
    }
}
