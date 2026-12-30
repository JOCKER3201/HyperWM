// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The log of the running test: the harness's checks and messages and the
// stderr of the test's clients collect here; the group writes it to
// <suite>/<test>.log when the test ends.

//! The shared test log.

use std::sync::{Arc, Mutex};
use std::time::Instant;

/// A log shared between the test thread, the instance and the clients'
/// stderr readers.
#[derive(Clone)]
pub struct LogSink {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    lines: Vec<String>,
    start: Instant,
}

impl Default for LogSink {
    fn default() -> Self {
        LogSink {
            inner: Arc::new(Mutex::new(Inner {
                lines: Vec::new(),
                start: Instant::now(),
            })),
        }
    }
}

impl LogSink {
    /// Appends a line with the time since the log was last cleared.
    pub fn line(&self, text: impl AsRef<str>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let t = inner.start.elapsed().as_secs_f64();
        for l in text.as_ref().lines() {
            inner.lines.push(format!("[{t:8.3}] {l}"));
        }
        if text.as_ref().is_empty() {
            inner.lines.push(format!("[{t:8.3}]"));
        }
    }

    /// Takes every line and restarts the clock.
    pub fn take(&self) -> Vec<String> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.start = Instant::now();
        std::mem::take(&mut inner.lines)
    }
}
