// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the input suites: flag files and counters written by
//! `exec` binds, key event delivery through the probe, snapshots returned by
//! the probe, and reading the key events a test window reports.

use std::collections::HashMap;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use hyperwm_acceptance::{Abort, Client, Instance, Test, TestResult};

/// Modifier indices understood by the probe's `keybind` command. The index is
/// one-based: index `n` stands for the mask bit `1 << (n - 1)`.
pub const MOD_SHIFT: u32 = 1;
pub const MOD_ALT: u32 = 4;
pub const MOD_META: u32 = 7;

/// Offset between evdev key codes and the codes the probe takes.
pub const XKB_OFFSET: u32 = 8;

/// Evdev key codes used by the suites.
pub mod key {
    pub const KEY_1: u32 = 2;
    pub const KEY_2: u32 = 3;
    pub const KEY_TAB: u32 = 15;
    pub const KEY_Q: u32 = 16;
    pub const KEY_W: u32 = 17;
    pub const KEY_E: u32 = 18;
    pub const KEY_R: u32 = 19;
    pub const KEY_T: u32 = 20;
    pub const KEY_Y: u32 = 21;
    pub const KEY_U: u32 = 22;
    pub const KEY_I: u32 = 23;
    pub const KEY_O: u32 = 24;
    pub const KEY_P: u32 = 25;
    pub const KEY_A: u32 = 30;
    pub const KEY_D: u32 = 32;
    pub const KEY_F: u32 = 33;
    pub const KEY_X: u32 = 45;
    pub const KEY_C: u32 = 46;
    pub const KEY_B: u32 = 48;
    pub const KEY_LEFTALT: u32 = 56;
    pub const KEY_F24: u32 = 194;
    pub const KEY_LEFTMETA: u32 = 125;
    pub const KEY_RETURN: u32 = 28;
    pub const BTN_LEFT: u32 = 0x110;
    pub const BTN_SIDE: u32 = 0x113;
}

/// Pauses the test thread.
pub fn sleep_ms(ms: u64) {
    sleep(Duration::from_millis(ms));
}

// ---------------------------------------------------------------------------
// Flag files and counters
// ---------------------------------------------------------------------------

/// Path of a flag or counter file in the instance's scratch directory.
pub fn scratch_file(t: &Instance, name: &str) -> PathBuf {
    t.scratch_dir().join(name)
}

/// Shell text that creates the flag file `name` in the scratch directory.
pub fn touch_cmd(name: &str) -> String {
    format!("touch \"$HYPERWM_ACCEPTANCE_SCRATCH/{name}\"")
}

/// Shell text that appends one line to the counter file `name`.
pub fn count_cmd(name: &str) -> String {
    format!("echo x >> \"$HYPERWM_ACCEPTANCE_SCRATCH/{name}\"")
}

/// Removes a flag or counter file.
pub fn clear_flag(t: &Instance, name: &str) {
    let _ = std::fs::remove_file(scratch_file(t, name));
}

/// Whether the flag file exists.
pub fn flag_exists(t: &Instance, name: &str) -> bool {
    scratch_file(t, name).exists()
}

/// Returns whether the flag file exists and removes it.
///
/// The check is the removal itself: `unlink` succeeds exactly when the file
/// was there, in one step. Testing for the file first and removing it
/// afterwards loses a flag that the bind's process creates between the two
/// calls: the test sees no file, then deletes the one that just appeared, and
/// the next poll finds nothing either (on a loaded machine the gap between the
/// two calls is wide enough for this to happen).
pub fn check_flag(t: &Instance, name: &str) -> bool {
    let path = scratch_file(t, name);
    match std::fs::remove_file(&path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // Not removable (never expected in the scratch directory): report
        // whether it is there without consuming it.
        Err(_) => path.exists(),
    }
}

/// Polls for the flag file; removes it and returns true once it exists. The
/// flag is written by a process the compositor starts, which can be slow on a
/// loaded machine, so the wait is up to eight times `attempts * interval_ms`; it ends as
/// soon as the flag appears.
pub fn attempt_flag(t: &Instance, name: &str, attempts: u32, interval_ms: u64) -> bool {
    for _ in 0..attempts * 8 {
        if check_flag(t, name) {
            return true;
        }
        sleep_ms(interval_ms);
    }
    false
}

/// Waits `ms` and returns true when the flag file never appeared meanwhile.
pub fn flag_stays_absent(t: &Instance, name: &str, ms: u64) -> bool {
    sleep_ms(ms);
    !check_flag(t, name)
}

/// Number of lines in the counter file (0 when it does not exist).
pub fn count(t: &Instance, name: &str) -> usize {
    std::fs::read_to_string(scratch_file(t, name))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}

/// The counters `names` joined by `:`, for example `1:0:0`.
pub fn counts_text(t: &Instance, names: &[&str]) -> String {
    names
        .iter()
        .map(|n| count(t, n).to_string())
        .collect::<Vec<_>>()
        .join(":")
}

/// Waits until the counters read `expected` (up to three seconds), then checks
/// that they stay that way for a further 120 ms, so a late extra trigger is
/// caught. Counters are fed by `exec` binds, which run asynchronously.
pub fn counts_settle(t: &Instance, names: &[&str], expected: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(3000);
    let mut now = counts_text(t, names);
    while now != expected && Instant::now() < deadline {
        sleep_ms(10);
        now = counts_text(t, names);
    }
    if now != expected {
        return Err(format!(
            "counters {names:?}: expected {expected}, got {now}"
        ));
    }
    sleep_ms(120);
    let later = counts_text(t, names);
    if later != expected {
        return Err(format!(
            "counters {names:?}: expected {expected} to stay, got {later} afterwards"
        ));
    }
    Ok(())
}

/// Records the outcome of a `Result`-returning step as a check.
pub fn expect_res_fn(t: &mut Test, label: &str, result: Result<(), String>) {
    match result {
        Ok(()) => t.pass(label),
        Err(e) => t.mark_failed(format!("{label}: {e}")),
    }
}

/// Like [`expect_res`], but a failure ends the test.
pub fn require_res_fn(t: &mut Test, label: &str, result: Result<(), String>) -> TestResult {
    match result {
        Ok(()) => {
            t.pass(label);
            Ok(())
        }
        Err(e) => Err(t.fail(format!("{label}: {e}"))),
    }
}

/// Compares two values and records a pass or a failure.
#[track_caller]
pub fn expect_eq_fn<T: PartialEq + std::fmt::Debug>(
    t: &mut Test,
    label: &str,
    actual: T,
    expected: T,
) {
    let at = std::panic::Location::caller();
    if actual == expected {
        t.pass(format!("{label}: {actual:?}"));
    } else {
        t.mark_failed(format!(
            "{label}: expected {expected:?}, got {actual:?} (at {}:{})",
            at.file(),
            at.line()
        ));
    }
}

/// Like [`expect_eq`], but a failure ends the test.
#[track_caller]
pub fn require_eq_fn<T: PartialEq + std::fmt::Debug>(
    t: &mut Test,
    label: &str,
    actual: T,
    expected: T,
) -> TestResult {
    let at = std::panic::Location::caller();
    if actual == expected {
        t.pass(format!("{label}: {actual:?}"));
        Ok(())
    } else {
        Err(t.fail(format!(
            "{label}: expected {expected:?}, got {actual:?} (at {}:{})",
            at.file(),
            at.line()
        )))
    }
}

/// Records whether `haystack` contains `needle`, logging the haystack on failure.
#[track_caller]
pub fn expect_contains_fn(t: &mut Test, label: &str, haystack: &str, needle: &str) {
    let at = std::panic::Location::caller();
    if haystack.contains(needle) {
        t.pass(format!("{label}: contains {needle:?}"));
    } else {
        t.mark_failed(format!(
            "{label}: should contain {needle:?} (at {}:{}); got:\n{haystack}",
            at.file(),
            at.line()
        ));
    }
}

/// Like [`expect_contains`], but a failure ends the test.
#[track_caller]
pub fn require_contains_fn(t: &mut Test, label: &str, haystack: &str, needle: &str) -> TestResult {
    let at = std::panic::Location::caller();
    if haystack.contains(needle) {
        t.pass(format!("{label}: contains {needle:?}"));
        Ok(())
    } else {
        Err(t.fail(format!(
            "{label}: should contain {needle:?} (at {}:{}); got:\n{haystack}",
            at.file(),
            at.line()
        )))
    }
}

/// Records whether `haystack` lacks `needle`.
#[track_caller]
pub fn expect_not_contains_fn(t: &mut Test, label: &str, haystack: &str, needle: &str) {
    let at = std::panic::Location::caller();
    if !haystack.contains(needle) {
        t.pass(format!("{label}: does not contain {needle:?}"));
    } else {
        t.mark_failed(format!(
            "{label}: should not contain {needle:?} (at {}:{}); got:\n{haystack}",
            at.file(),
            at.line()
        ));
    }
}

/// Like [`expect_not_contains`], but a failure ends the test.
#[track_caller]
pub fn require_not_contains_fn(
    t: &mut Test,
    label: &str,
    haystack: &str,
    needle: &str,
) -> TestResult {
    let at = std::panic::Location::caller();
    if !haystack.contains(needle) {
        t.pass(format!("{label}: does not contain {needle:?}"));
        Ok(())
    } else {
        Err(t.fail(format!(
            "{label}: should not contain {needle:?} (at {}:{}); got:\n{haystack}",
            at.file(),
            at.line()
        )))
    }
}

/// Requires a probe or request reply to be `ok`.
#[track_caller]
pub fn require_ok_fn(t: &mut Test, label: &str, reply: &str) -> TestResult {
    require_eq_fn(t, label, reply, "ok")
}

/// Records whether a reply is `ok`.
#[track_caller]
pub fn expect_ok_fn(t: &mut Test, label: &str, reply: &str) {
    expect_eq_fn(t, label, reply, "ok");
}

/// A plain boolean check that records a pass or a failure.
#[track_caller]
pub fn expect_that_fn(t: &mut Test, cond: bool, label: &str) {
    let at = std::panic::Location::caller();
    if cond {
        t.pass(label);
    } else {
        t.mark_failed(format!("{label} (at {}:{})", at.file(), at.line()));
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Runs a configuration write again when it failed with a timeout (a slow
/// machine); the write of the Lua files itself does not time out.
pub fn retried<T>(mut write: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut result = write();
    for _ in 0..2 {
        match &result {
            Err(e) if e.contains("Timeout was reached") => {
                sleep_ms(300);
                result = write();
            }
            _ => break,
        }
    }
    result
}

/// Waits until the compositor has processed the configuration written since
/// the log position `since` (taken before the write): every change of a file
/// makes the compositor reload on its own, a moment after the write, and a
/// reload that lands in the middle of a key sequence would disturb it. The
/// wait ends when reloads were logged and none followed for 80 ms (or after
/// 600 ms), then two round trips make sure the last reload is finished.
pub fn settle_config(t: &Instance, since: u64) {
    settle_config_within(t, since, Duration::from_millis(600));
}

/// Like [`settle_config`], for a write that is known to change a value (so a
/// change notification is certain): waits up to `limit` (scaled by the
/// timeout scale) for the notification's reload, so a loaded machine that
/// delivers the notification late does not leave it to arrive in the middle of
/// the keys a test sends next.
pub fn settle_config_within(t: &Instance, since: u64, limit: Duration) {
    let limit = hyperwm_acceptance::env::scaled(limit);
    let marker = "changed, reloading";
    let start = Instant::now();
    let mut seen = 0;
    let mut last_change = Instant::now();
    loop {
        let now = t.log_since(since).matches(marker).count();
        if now != seen {
            seen = now;
            last_change = Instant::now();
        }
        let quiet = last_change.elapsed() >= Duration::from_millis(80);
        if (seen > 0 && quiet) || start.elapsed() >= limit {
            break;
        }
        sleep_ms(10);
    }
    t.sync(2);
}

/// Sets a classic option and applies the configuration.
pub fn set_option(t: &Instance, option: &str, value: &str) -> Result<(), String> {
    retried(|| {
        let since = t.log_offset();
        t.config().set(option, value)?;
        t.config().apply()?;
        settle_config(t, since);
        Ok(())
    })
}

/// Appends a bind that runs `exec <command>`; `extra` carries flag fields such
/// as `("release", "true")`.
pub fn add_exec_bind(
    t: &Instance,
    keys: &str,
    command: &str,
    extra: &[(&str, &str)],
) -> Result<(), String> {
    add_bind(t, keys, "exec", command, extra)
}

/// Appends a bind with any dispatcher.
pub fn add_bind(
    t: &Instance,
    keys: &str,
    dispatcher: &str,
    arg: &str,
    extra: &[(&str, &str)],
) -> Result<(), String> {
    let mut fields: Vec<(&str, &str)> =
        vec![("keys", keys), ("dispatcher", dispatcher), ("arg", arg)];
    fields.extend_from_slice(extra);
    let since = t.log_offset();
    t.config().push_list("binds", &fields)?;
    t.config().apply()?;
    // The compositor also reloads when its watcher sees the file change,
    // which on a loaded machine can be after the reload request returned. A
    // reload in the middle of a key chord drops the chord, so wait for that
    // reload (a new list entry always changes the list) before keys are sent.
    settle_config_within(t, since, Duration::from_secs(3));
    Ok(())
}

/// Removes every bind whose key string is exactly `keys`.
pub fn remove_bind(t: &Instance, keys: &str) -> Result<usize, String> {
    retried(|| {
        let since = t.log_offset();
        let removed = t.config().remove_from_list("binds", "keys", keys)?;
        t.config().apply()?;
        if removed > 0 {
            settle_config_within(t, since, Duration::from_secs(3));
        }
        Ok(removed)
    })
}

// ---------------------------------------------------------------------------
// Extra outputs
// ---------------------------------------------------------------------------

/// Creates headless outputs with monitor rules that place them side by side
/// from `base_x` on (far from the base outputs), and waits until each is
/// listed. Names are pushed to `created` as soon as their output exists, so
/// the caller can remove them even when a later step fails.
pub fn create_outputs(
    t: &Instance,
    names: &[String],
    base_x: usize,
    created: &mut Vec<String>,
) -> Result<(), String> {
    for (i, name) in names.iter().enumerate() {
        let x = base_x + i * 1920;
        let since = t.log_offset();
        t.config().push_list(
            "monitors",
            &[
                ("output", name),
                ("mode", "1920x1080@60"),
                ("position", &format!("{x}x0")),
                ("scale", "1"),
            ],
        )?;
        t.config().apply()?;
        settle_config(t, since);
        let reply = t.request(&format!("output create headless {name}"));
        if reply != "ok" {
            return Err(format!("output create headless {name}: {reply}"));
        }
        created.push(name.clone());
        let marker = format!("Monitor {name} (ID ");
        let ready = t.wait_for(Duration::from_secs(1), || {
            t.request("monitors").contains(&marker)
        });
        if !ready {
            return Err(format!("timed out creating the output {name}"));
        }
    }
    Ok(())
}

/// Removes outputs made by [`create_outputs`] and their monitor rules. The
/// outputs go first: without its rule an output falls under the base
/// configuration's catch-all rule, which disables it, and a disabled output
/// can no longer be removed by name.
pub fn remove_outputs(t: &Instance, created: &[String]) {
    for name in created {
        let reply = t.request(&format!("output remove {name}"));
        t.log_sink().line(format!("output remove {name}: {reply}"));
    }
    for name in created {
        let _ = t.config().remove_from_list("monitors", "output", name);
    }
    let _ = t.config().apply();
}

// ---------------------------------------------------------------------------
// Probe
// ---------------------------------------------------------------------------

/// Runs a probe command; any reply but `ok` is the error.
pub fn probe_ok(t: &Instance, command: &str) -> Result<(), String> {
    let reply = t.probe(command);
    if reply == "ok" {
        Ok(())
    } else {
        Err(format!("probe {command}: {reply}"))
    }
}

/// Sends a key event through the first test keyboard. `key` is the xkb code
/// (evdev code plus 8); `modifier` is a one-based modifier index or 0.
pub fn keybind(t: &Instance, press: bool, modifier: u32, key: u32) -> String {
    t.probe(&format!("keybind {} {modifier} {key}", u8::from(press)))
}

/// Sends a key event with a modifier mask built from one-based indices.
pub fn keybind_mask(t: &Instance, press: bool, mods: &[u32], key: u32) -> String {
    let mask = mods.iter().fold(0u32, |m, i| m | (1 << (i - 1)));
    t.probe(&format!("keybind_modmask {} {mask} {key}", u8::from(press)))
}

/// Emits a scroll event of `delta` through the test mouse.
pub fn scroll(t: &Instance, delta: i32) -> String {
    t.probe(&format!("scroll {delta}"))
}

/// Emits a button event through the test mouse.
pub fn click(t: &Instance, button: u32, pressed: bool) -> String {
    t.probe(&format!("click {button} {}", u8::from(pressed)))
}

/// A snapshot the probe returns as `key=value` lines.
#[derive(Debug, Default, Clone)]
pub struct Snap(HashMap<String, String>);

impl Snap {
    /// Parses a reply of `key=value` lines.
    pub fn parse(reply: &str) -> Snap {
        let mut map = HashMap::new();
        for line in reply.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        Snap(map)
    }

    /// Replaces the value of `key`.
    pub fn set(&mut self, key: &str, value: &str) {
        self.0.insert(key.to_string(), value.to_string());
    }

    /// The raw text of `key`, empty when missing.
    pub fn text(&self, key: &str) -> &str {
        self.0.get(key).map(String::as_str).unwrap_or("")
    }

    /// A boolean field; missing fields read as false.
    pub fn flag(&self, key: &str) -> bool {
        self.text(key) == "true"
    }

    /// A numeric field; missing or malformed fields read as NaN.
    pub fn num(&self, key: &str) -> f64 {
        self.text(key).parse().unwrap_or(f64::NAN)
    }
}

/// Runs a probe command that answers with a snapshot.
pub fn snapshot(t: &Instance, command: &str) -> Result<Snap, String> {
    let reply = t.probe(command);
    if reply.contains('=') || reply.is_empty() {
        Ok(Snap::parse(&reply))
    } else {
        Err(format!("probe {command}: {reply}"))
    }
}

/// The macros below evaluate their arguments before borrowing the test
/// mutably, so a probe call can be written in argument position.
#[macro_export]
macro_rules! expect_ok {
    ($t:expr, $label:expr, $reply:expr $(,)?) => {{
        let reply = $reply;
        $crate::util::expect_ok_fn($t, $label, &reply)
    }};
}

#[macro_export]
macro_rules! require_ok {
    ($t:expr, $label:expr, $reply:expr $(,)?) => {{
        let reply = $reply;
        $crate::util::require_ok_fn($t, $label, &reply)
    }};
}

#[macro_export]
macro_rules! expect_res {
    ($t:expr, $label:expr, $result:expr $(,)?) => {{
        let result = $result;
        $crate::util::expect_res_fn($t, $label, result)
    }};
}

#[macro_export]
macro_rules! require_res {
    ($t:expr, $label:expr, $result:expr $(,)?) => {{
        let result = $result;
        $crate::util::require_res_fn($t, $label, result)
    }};
}

#[macro_export]
macro_rules! expect_that {
    ($t:expr, $cond:expr, $label:expr $(,)?) => {{
        let cond = $cond;
        $crate::util::expect_that_fn($t, cond, $label)
    }};
}

#[macro_export]
macro_rules! expect_eq {
    ($t:expr, $label:expr, $actual:expr, $expected:expr $(,)?) => {{
        let (actual, expected) = ($actual, $expected);
        $crate::util::expect_eq_fn($t, $label, actual, expected)
    }};
}

#[macro_export]
macro_rules! require_eq {
    ($t:expr, $label:expr, $actual:expr, $expected:expr $(,)?) => {{
        let (actual, expected) = ($actual, $expected);
        $crate::util::require_eq_fn($t, $label, actual, expected)
    }};
}

#[macro_export]
macro_rules! expect_contains {
    ($t:expr, $label:expr, $hay:expr, $needle:expr $(,)?) => {{
        let (hay, needle) = ($hay, $needle);
        $crate::util::expect_contains_fn($t, $label, &hay, &needle)
    }};
}

#[macro_export]
macro_rules! require_contains {
    ($t:expr, $label:expr, $hay:expr, $needle:expr $(,)?) => {{
        let (hay, needle) = ($hay, $needle);
        $crate::util::require_contains_fn($t, $label, &hay, &needle)
    }};
}

#[macro_export]
macro_rules! expect_not_contains {
    ($t:expr, $label:expr, $hay:expr, $needle:expr $(,)?) => {{
        let (hay, needle) = ($hay, $needle);
        $crate::util::expect_not_contains_fn($t, $label, &hay, &needle)
    }};
}

#[macro_export]
macro_rules! require_not_contains {
    ($t:expr, $label:expr, $hay:expr, $needle:expr $(,)?) => {{
        let (hay, needle) = ($hay, $needle);
        $crate::util::require_not_contains_fn($t, $label, &hay, &needle)
    }};
}

/// Early-return assertion for the script-style tests: yields `Err(message)`.
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $($arg:tt)+) => {
        let held: bool = $cond;
        if !held {
            return Err(format!($($arg)+));
        }
    };
}

/// Equality assertion for the script-style tests.
#[macro_export]
macro_rules! ensure_eq {
    ($actual:expr, $expected:expr, $label:expr) => {{
        match (&$actual, &$expected) {
            (a, e) => {
                if a != e {
                    return Err(format!("{}: expected {:?}, got {:?}", $label, e, a));
                }
            }
        }
    }};
}

/// Numeric closeness assertion for the script-style tests.
#[macro_export]
macro_rules! ensure_near {
    ($actual:expr, $expected:expr, $label:expr) => {{
        let (a, e) = ($actual as f64, $expected as f64);
        // A NaN difference counts as not close.
        let close = (a - e).abs() < 0.0001;
        if !close {
            return Err(format!("{}: expected {}, got {}", $label, e, a));
        }
    }};
}

// ---------------------------------------------------------------------------
// Test window events
// ---------------------------------------------------------------------------

/// Collects the event lines a test window prints.
#[derive(Debug, Default)]
pub struct Events {
    pub lines: Vec<String>,
}

impl Events {
    /// Reads every line that arrives until the window has been quiet for
    /// `quiet_ms`.
    pub fn pump(&mut self, client: &mut Client, quiet_ms: u64) {
        while let Some(line) = client.next_line(Duration::from_millis(quiet_ms)) {
            self.lines.push(line);
        }
    }

    /// Number of `key <evdev code> <state>` lines.
    pub fn key_count(&self, evdev: u32, state: &str) -> usize {
        let want = format!("key {evdev} {state}");
        self.lines.iter().filter(|l| **l == want).count()
    }

    /// Number of presses of the key.
    pub fn presses(&self, evdev: u32) -> usize {
        self.key_count(evdev, "pressed")
    }

    /// Forgets everything read so far.
    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

/// Spawns a test window, gives it keyboard focus and waits until it has it.
pub fn spawn_focused(t: &mut Test, class: &str) -> Result<Client, Abort> {
    // Windows left over from binds that spawn one would take the focus back.
    t.kill_all_windows();
    let Some(mut window) = t.spawn_window(class, &[]) else {
        return Err(t.fail(format!("could not spawn a window of class {class}")));
    };
    let reply = t.dispatch(&format!("focuswindow class:{class}"));
    if reply != "ok" {
        return Err(t.fail(format!("focuswindow class:{class}: {reply}")));
    }
    if window
        .wait_line("keyboard-enter", Duration::from_secs(5))
        .is_none()
    {
        return Err(t.fail(format!("window {class} never received keyboard focus")));
    }
    Ok(window)
}
