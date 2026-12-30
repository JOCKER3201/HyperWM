// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The executor is the one event-loop object used across threads, so
// `ILoopExecutor` requires `Send + Sync` and posted callbacks are
// `Box<dyn FnOnce() + Send>`. The executor state's mutex owns the callbacks, the
// wake function and the active flag (Rust mutexes wrap their data). A callback
// cannot be empty, so `post` has no empty-callback check. A poisoned mutex is
// recovered.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::memory::Asp;

/// The executor state guarded by its mutex.
pub struct ExecutorInner {
    pub callbacks: VecDeque<Box<dyn FnOnce() + Send>>,
    pub wake: Option<Box<dyn Fn() + Send + Sync>>,
    pub active: bool,
}

pub struct ExecutorState {
    mutex: Mutex<ExecutorInner>,
}

impl ExecutorState {
    pub fn new() -> Self {
        Self {
            mutex: Mutex::new(ExecutorInner {
                callbacks: VecDeque::new(),
                wake: None,
                active: true,
            }),
        }
    }

    /// Locks the state (a poisoned lock is taken over).
    pub fn lock(&self) -> MutexGuard<'_, ExecutorInner> {
        self.mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for ExecutorState {
    fn default() -> Self {
        Self::new()
    }
}

/// A thread-safe executor. This will post the fn to be executed on the main loop
/// whenever the loop is free to do so.
pub trait ILoopExecutor: Send + Sync {
    /// Post to the main event loop. This function will be added to the event loop's
    /// idle callbacks, and will be called synchronously once the event loop is drained,
    /// or on the next dispatch if it's empty. Posts made after loop destruction are discarded.
    fn post(&self, f: Box<dyn FnOnce() + Send>);
}

pub struct LoopExecutor {
    state: Asp<ExecutorState>,
}

impl LoopExecutor {
    pub fn new(state: Asp<ExecutorState>) -> Self {
        Self { state }
    }
}

impl ILoopExecutor for LoopExecutor {
    fn post(&self, f: Box<dyn FnOnce() + Send>) {
        let mut inner = self.state.lock();
        if !inner.active || inner.wake.is_none() {
            return;
        }

        inner.callbacks.push_back(f);
        if let Some(wake) = inner.wake.as_ref() {
            wake();
        }
    }
}
