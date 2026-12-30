// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Written in full by the architect of the fleet Skeleton (the logger calls it
// on every line); owner: runtime.
//
// The followers live in a process-wide `RwLock` in a `LazyLock`; the map is a `HashMap` (iteration order is not observable).

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// The log lines followed by IPC sockets
/// (`hyperctl rollinglog -f`).
#[derive(Default)]
pub struct RollingLogFollow {
    pub socket_to_rolling_log_follow_queue: HashMap<i32, String>,
    pub running: bool,
}

static INSTANCE: LazyLock<RwLock<RollingLogFollow>> =
    LazyLock::new(|| RwLock::new(RollingLogFollow::default()));

fn write() -> RwLockWriteGuard<'static, RollingLogFollow> {
    INSTANCE.write().unwrap_or_else(|e| e.into_inner())
}

fn read() -> RwLockReadGuard<'static, RollingLogFollow> {
    INSTANCE.read().unwrap_or_else(|e| e.into_inner())
}

/// Takes the log.
pub fn take_log(socket: i32) -> String {
    let mut w = write();
    match w.socket_to_rolling_log_follow_queue.get_mut(&socket) {
        Some(queue) => std::mem::take(queue),
        None => String::new(),
    }
}

/// Adds the log.
pub fn add_log(log: &str) {
    let mut w = write();
    w.running = true;
    for queue in w.socket_to_rolling_log_follow_queue.values_mut() {
        queue.push_str(log);
        queue.push('\n');
    }
}

/// Returns whether it is running.
pub fn is_running() -> bool {
    read().running
}

/// Stops the for.
pub fn stop_for(socket: i32) {
    let mut w = write();
    w.socket_to_rolling_log_follow_queue.remove(&socket);
    if w.socket_to_rolling_log_follow_queue.is_empty() {
        w.running = false;
    }
}

/// Starts the for.
pub fn start_for(socket: i32) {
    let mut w = write();
    w.socket_to_rolling_log_follow_queue.insert(
        socket,
        format!("[LOG] Following log to socket: {socket} started\n"),
    );
    w.running = true;
}
