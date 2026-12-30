// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scrolling layout suite, first half: focus and column movement, window
//! rules, and every fullscreen and maximize behaviour of the scrolling layout
//! (layout-handled and default-handled), including the gesture scale test.
//!
//! The second half of the scrolling tests lives in the sibling crate
//! `hyperwm-acceptance-suites-scrolling-b`; the file-level helpers below are
//! deliberately duplicated there.

use std::time::Duration;

use hyperwm_acceptance::*;

/// The namespace of the bar-like layer surface used by the layer tests.
const LAYER_NAMESPACE: &str = "bar-like-layer";

/// Height in pixels of the test layer surface and of its exclusive zone.
const LAYER_HEIGHT: i64 = 48;

/// The suite of the first 25 scrolling tests.
pub fn suite() -> Suite {
    Suite {
        name: "scrolling_a",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("scroll_focus_cycling", focus_cycling),
            TestCase::new("scroll_focus_wrapping", focus_wrapping),
            TestCase::new("scroll_swapcol_wrapping", swapcol_wrapping),
            TestCase::new("scroll_window_rule", window_rule),
            TestCase::new(
                "scroll_layout_handled_fullscreen",
                layout_handled_fullscreen,
            ),
            TestCase::new("scroll_layout_handled_maximized", layout_handled_maximized),
            TestCase::new(
                "scroll_layout_handled_fsing_grouped_windows",
                layout_handled_fsing_grouped_windows,
            ),
            TestCase::new(
                "scroll_layout_handled_fullscreen_retains_geometry_while_scrolling",
                layout_handled_fullscreen_retains_geometry_while_scrolling,
            ),
            TestCase::new(
                "scroll_layout_handled_floating_window_hiding",
                layout_handled_floating_window_hiding,
            )
            .timeout(Duration::from_secs(120)),
            TestCase::new(
                "scroll_layout_handled_layer_visibility_on_fs",
                layout_handled_layer_visibility_on_fs,
            )
            .timeout(Duration::from_secs(120)),
            TestCase::new(
                "scroll_layout_handled_focus_in_direction_follow_focus_true",
                layout_handled_focus_in_direction_follow_focus_true,
            ),
            TestCase::new(
                "scroll_layout_handled_respect_focus_fit_method_on_unfs",
                layout_handled_respect_focus_fit_method_on_unfs,
            ),
            TestCase::new(
                "scroll_layout_handled_floating_ontop_fullscreen_workspace_focus_retention",
                layout_handled_floating_ontop_fullscreen_workspace_focus_retention,
            ),
            TestCase::new(
                "scroll_layout_handled_only_internal_unfs_restores_col_width",
                layout_handled_only_internal_unfs_restores_col_width,
            ),
            TestCase::new(
                "scroll_default_handled_fullscreen_maximise_dispatchers",
                default_handled_fullscreen_maximise_dispatchers,
            ),
            TestCase::new(
                "scroll_default_handled_fsing_grouped_windows",
                default_handled_fsing_grouped_windows,
            ),
            TestCase::new(
                "scroll_default_handled_fs_focus_under_fs_window",
                default_handled_fs_focus_under_fs_window,
            ),
            TestCase::new(
                "scroll_default_handled_new_window_takes_over_fullscreen",
                default_handled_new_window_takes_over_fullscreen,
            ),
            TestCase::new(
                "scroll_default_handled_exit_window_retains_fullscreen",
                default_handled_exit_window_retains_fullscreen,
            ),
            TestCase::new(
                "scroll_default_handled_fullscreen_pinned_windows",
                default_handled_fullscreen_pinned_windows,
            ),
            TestCase::new(
                "scroll_default_handled_fullscreen_non_interference",
                default_handled_fullscreen_non_interference,
            ),
            TestCase::new(
                "scroll_default_handled_floating_ontop_fullscreen_workspace_focus_retention",
                default_handled_floating_ontop_fullscreen_workspace_focus_retention,
            ),
            TestCase::new(
                "scroll_default_handled_pos_and_size_sync_while_fs",
                default_handled_pos_and_size_sync_while_fs,
            ),
            TestCase::new(
                "scroll_default_handled_layer_visibility_on_fs",
                default_handled_layer_visibility_on_fs,
            )
            .timeout(Duration::from_secs(120)),
            TestCase::new("scroll_negative_scale_gesture", negative_scale_gesture)
                .needs(Need::Probe),
        ],
    }
}

// ---------------------------------------------------------------------------
// File-level helpers
// ---------------------------------------------------------------------------

/// Finds the start of the next `Window <address> -> <title>:` header of a
/// `clients` reply at or after `pos`.
fn next_block_header(clients: &str, mut pos: usize) -> Option<usize> {
    while pos <= clients.len() {
        let found = pos + clients.get(pos..)?.find("Window ")?;
        let line_end = clients[found..].find('\n').map(|i| found + i);
        let arrow = clients[found..].find(" ->").map(|i| found + i);
        if let Some(arrow) = arrow
            && line_end.is_none_or(|end| arrow < end)
        {
            return Some(found);
        }
        pos = line_end? + 1;
    }
    None
}

/// The block of a `clients` reply that describes the window of class `class`.
fn client_block(clients: &str, class: &str) -> Option<String> {
    let target = format!("class: {class}\n");
    let mut start = next_block_header(clients, 0);
    while let Some(block_start) = start {
        let block_end = next_block_header(clients, block_start + 1);
        let block = &clients[block_start..block_end.unwrap_or(clients.len())];
        if block.contains(&target) {
            return Some(block.to_string());
        }
        start = block_end;
    }
    None
}

/// The line of a `layers` reply that describes the layer surface of
/// `namespace`, or an empty string.
fn layer_line(layers: &str, namespace: &str) -> String {
    let Some(pos) = layers.find(&format!("namespace: {namespace}")) else {
        return String::new();
    };
    let start = layers[..pos].rfind('\n').map_or(0, |i| i + 1);
    let end = layers[pos..].find('\n').map_or(layers.len(), |i| pos + i);
    layers[start..end].to_string()
}

/// The value of attribute `name` in a window description.
fn attr(reply: &str, name: &str) -> String {
    text::attribute(reply, name)
}

/// The x coordinate of a window's `at` attribute.
fn x_of(clients: &str, class: &str) -> Option<i64> {
    let block = client_block(clients, class)?;
    attr(&block, "at").split(',').next()?.trim().parse().ok()
}

/// Keeps spawned test windows and layers alive: a client is killed when its
/// handle is dropped.
#[derive(Default)]
struct Windows {
    clients: Vec<Client>,
}

impl Windows {
    /// Spawns a window of class `class` and keeps it.
    fn spawn(&mut self, t: &mut Test<'_>, class: &str) -> TestResult {
        match t.spawn_window(class, &[]) {
            Some(client) => {
                self.clients.push(client);
                Ok(())
            }
            None => Err(t.fail(format!("could not spawn window {class}"))),
        }
    }

    /// Spawns a layer surface of namespace `namespace` on `layer` (top or
    /// overlay), anchored to the top edge with an exclusive zone of its own
    /// height, and waits until it is mapped.
    fn spawn_layer(&mut self, t: &mut Test<'_>, namespace: &str, layer: &str) -> TestResult {
        let size = format!("0x{LAYER_HEIGHT}");
        let zone = LAYER_HEIGHT.to_string();
        let args = [
            "--layer",
            layer,
            "--anchor",
            "top,left,right",
            "--size",
            size.as_str(),
            "--exclusive-zone",
            zone.as_str(),
            "--keyboard",
            "none",
        ];
        match t.spawn_layer(namespace, &args) {
            Some(client) => self.clients.push(client),
            None => return Err(t.fail("layer did not spawn")),
        }
        if !t.wait_until_layers(1) {
            return Err(t.fail("layer did not show up in the layers reply"));
        }
        Ok(())
    }

    /// Spawns the bar-like layer surface of the layer tests.
    fn spawn_bar(&mut self, t: &mut Test<'_>, layer: &str) -> TestResult {
        self.spawn_layer(t, LAYER_NAMESPACE, layer)
    }

    /// Kills every window and layer and waits until they are gone.
    fn kill_everything(&mut self, t: &mut Test<'_>) {
        t.kill_all_layers();
        t.wait_until_layers(0);
        t.kill_all_windows();
        t.wait_until_windows(0);
        self.clients.clear();
    }
}

/// Sets classic options and applies them.
fn cfg(t: &mut Test<'_>, options: &[(&str, &str)]) -> TestResult {
    for (key, value) in options {
        if let Err(e) = t.config().set(key, value) {
            return Err(t.fail(format!("setting {key}={value} failed: {e}")));
        }
    }
    let _ = t.config().apply();
    Ok(())
}

/// Appends one entry to a list setting and applies it.
fn push_rule(t: &mut Test<'_>, list: &str, fields: &[(&str, &str)]) -> TestResult {
    if let Err(e) = t.config().push_list(list, fields) {
        return Err(t.fail(format!("pushing to list {list} failed: {e}")));
    }
    let _ = t.config().apply();
    Ok(())
}

/// Runs a dispatcher and requires the reply `ok`.
macro_rules! dsp {
    ($t:ident, $($arg:tt)+) => {{
        let reply = $t.dispatch(&format!($($arg)+));
        require_ok!($t, reply);
    }};
}

/// Runs a probe command and requires the reply `ok`.
macro_rules! probe {
    ($t:ident, $($arg:tt)+) => {{
        let reply = $t.probe(&format!($($arg)+));
        require_ok!($t, reply);
    }};
}

/// Checks (without aborting) that the active window description contains all
/// the given texts.
macro_rules! active_has {
    ($t:ident, $($needle:expr),+ $(,)?) => {{
        let reply = $t.request("activewindow");
        $( check_contains!($t, reply.as_str(), $needle); )+
    }};
}

/// Requires that the active window description contains all the given texts.
macro_rules! active_must {
    ($t:ident, $($needle:expr),+ $(,)?) => {{
        let reply = $t.request("activewindow");
        $( require_contains!($t, reply.as_str(), $needle); )+
    }};
}

/// Checks that the block of window `class` in the clients reply contains all
/// the given texts; the window must exist.
macro_rules! member_has {
    ($t:ident, $class:expr, $($needle:expr),+ $(,)?) => {{
        let clients = $t.request("clients");
        let Some(block) = client_block(&clients, $class) else {
            return Err($t.fail(&format!("window {} not found in the clients reply", $class)));
        };
        $( check_contains!($t, block.as_str(), $needle); )+
    }};
}

/// Requires that the block of window `class` in the clients reply contains
/// all the given texts.
macro_rules! member_must {
    ($t:ident, $class:expr, $($needle:expr),+ $(,)?) => {{
        let clients = $t.request("clients");
        let Some(block) = client_block(&clients, $class) else {
            return Err($t.fail(&format!("window {} not found in the clients reply", $class)));
        };
        $( require_contains!($t, block.as_str(), $needle); )+
    }};
}

/// Checks the alpha of the bar-like layer (`a: 1` shown, `a: 0` hidden) and
/// the fullscreen state of the active window.
macro_rules! layer_state {
    ($t:ident, $alpha:literal, $fullscreen:literal) => {{
        let layers = $t.request("layers");
        let line = layer_line(&layers, LAYER_NAMESPACE);
        check_contains!($t, line.as_str(), concat!("a: ", $alpha));
        let active = $t.request("activewindow");
        check_contains!($t, active.as_str(), concat!("fullscreen: ", $fullscreen));
    }};
}

// ---------------------------------------------------------------------------
// Focus and column movement
// ---------------------------------------------------------------------------

fn focus_cycling(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    for class in ["a", "b", "c", "d"] {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:a");
    dsp!(t, "movefocus right");
    active_must!(t, "class: b");

    dsp!(t, "movefocus right");
    active_must!(t, "class: c");

    dsp!(t, "movefocus right");
    active_must!(t, "class: d");

    dsp!(t, "movewindow left");
    active_must!(t, "class: d");

    dsp!(t, "movefocus up");
    active_must!(t, "class: c");
    Ok(())
}

fn focus_wrapping(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    for class in ["a", "b", "c", "d"] {
        w.spawn(t, class)?;
    }

    // wrap_focus on
    cfg(t, &[("scrolling:wrap_focus", "true")])?;
    dsp!(t, "focuswindow class:a");
    dsp!(t, "layoutmsg focus l");
    active_must!(t, "class: d");
    dsp!(t, "layoutmsg focus r");
    active_must!(t, "class: a");

    // wrap_focus off
    cfg(t, &[("scrolling:wrap_focus", "false")])?;
    dsp!(t, "focuswindow class:a");
    dsp!(t, "layoutmsg focus l");
    active_must!(t, "class: a");
    dsp!(t, "focuswindow class:d");
    dsp!(t, "layoutmsg focus r");
    active_must!(t, "class: d");
    Ok(())
}

fn swapcol_wrapping(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    for class in ["a", "b", "c", "d"] {
        w.spawn(t, class)?;
    }

    // wrap_swapcol on
    cfg(t, &[("scrolling:wrap_swapcol", "true")])?;
    dsp!(t, "focuswindow class:a");
    dsp!(t, "layoutmsg swapcol l");
    dsp!(t, "layoutmsg focus l");
    active_must!(t, "class: c");

    t.log("Killing all windows");
    t.kill_all_windows();
    w.clients.clear();
    for class in ["a", "b", "c", "d"] {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:d");
    dsp!(t, "layoutmsg swapcol r");
    dsp!(t, "layoutmsg focus r");
    active_must!(t, "class: b");

    t.log("Killing all windows");
    t.kill_all_windows();
    w.clients.clear();
    for class in ["a", "b", "c", "d"] {
        w.spawn(t, class)?;
    }

    // wrap_swapcol off
    cfg(t, &[("scrolling:wrap_swapcol", "false")])?;
    dsp!(t, "focuswindow class:a");
    dsp!(t, "layoutmsg swapcol l");
    dsp!(t, "layoutmsg focus r");
    active_must!(t, "class: b");

    dsp!(t, "focuswindow class:d");
    dsp!(t, "layoutmsg swapcol r");
    dsp!(t, "layoutmsg focus l");
    active_must!(t, "class: c");
    Ok(())
}

fn window_rule(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    t.log("Testing Scrolling Width");

    // Two entries with the same name merge into one rule.
    push_rule(
        t,
        "window-rules",
        &[("name", "scrolling-width"), ("match", "class=kitty_scroll")],
    )?;
    push_rule(
        t,
        "window-rules",
        &[("name", "scrolling-width"), ("scrolling_width", "0.1")],
    )?;

    let mut w = Windows::default();
    w.spawn(t, "kitty_scroll")?;
    w.spawn(t, "kitty_scroll")?;

    let count = t.window_count();
    require_eq!(t, count, 2);

    // Not the greatest test, but as long as the resolution and the gaps do not
    // change, the width is right; a failure points at equal column sizing.
    active_must!(t, "size: 174,1036");
    Ok(())
}

// ---------------------------------------------------------------------------
// Layout-handled fullscreen
// ---------------------------------------------------------------------------

fn layout_handled_fullscreen(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    t.log("Testing Scrolling FS");

    let mut w = Windows::default();
    for class in ["kitty_scroll_A", "kitty_scroll_B", "kitty_scroll_C"] {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:kitty_scroll_B");
    dsp!(t, "fullscreen");
    active_must!(t, "size: 1920,1080", "class: kitty_scroll_B");

    dsp!(t, "layoutmsg focus l");
    active_must!(t, "class: kitty_scroll_A");

    dsp!(t, "layoutmsg focus r");
    dsp!(t, "layoutmsg focus r");
    active_must!(t, "class: kitty_scroll_C");

    dsp!(t, "layoutmsg focus l");
    active_must!(t, "size: 1920,1080", "class: kitty_scroll_B");
    Ok(())
}

fn layout_handled_maximized(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    t.log("Testing Scrolling Maximize");

    let mut w = Windows::default();
    for class in ["kitty_scroll_A", "kitty_scroll_B", "kitty_scroll_C"] {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:kitty_scroll_B");
    dsp!(t, "fullscreen maximized");
    active_must!(
        t,
        "size: 1866,1036",
        "class: kitty_scroll_B",
        "fullscreen: 1"
    );

    dsp!(t, "layoutmsg focus l");
    active_must!(t, "class: kitty_scroll_A");

    dsp!(t, "layoutmsg focus r");
    dsp!(t, "layoutmsg focus r");
    active_must!(t, "class: kitty_scroll_C");

    dsp!(t, "layoutmsg focus l");
    active_must!(
        t,
        "size: 1866,1036",
        "class: kitty_scroll_B",
        "fullscreen: 1"
    );
    Ok(())
}

/// When a group of windows is fullscreened, all the windows in the group are
/// expected to have the same size; in the scrolling layout's own fullscreen
/// handling this holds even when the view scrolls away from the window.
fn layout_handled_fsing_grouped_windows(t: &mut Test<'_>) -> TestResult {
    cfg(
        t,
        &[
            ("general:layout", "scrolling"),
            ("group:auto_group", "true"),
            ("scrolling:follow_focus", "0"),
            ("scrolling:wrap_swapcol", "false"),
            // Gaps and borders plus a workspace rule that removes them from
            // maximized windows, to make sure maximize works properly.
            ("general:gaps_out", "10"),
            ("general:border_size", "10"),
        ],
    )?;
    push_rule(
        t,
        "workspace-rules",
        &[
            ("workspace", "f[1]"),
            ("gaps_out", "0"),
            ("border_size", "0"),
        ],
    )?;

    // Two grouped windows and one ungrouped window.
    let count = t.window_count();
    require_eq!(t, count, 0);
    let mut w = Windows::default();
    w.spawn(t, "kitten1")?;
    dsp!(t, "togglegroup");

    w.spawn(t, "kitten2")?;

    cfg(t, &[("group:auto_group", "false")])?;

    w.spawn(t, "kitten3")?;

    let count = t.window_count();
    require_eq!(t, count, 3);
    dsp!(t, "focuswindow class:kitten2");

    // Fullscreen
    {
        // Tiled
        dsp!(t, "fullscreen fullscreen set layout_aware=true");
        active_has!(t, "class: kitten2", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten1", "size: 1920,1080", "at: 0,0");

        // Switch to the next window in the group.
        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten2", "size: 1920,1080", "at: 0,0");

        // Go back for the next step.
        dsp!(t, "changegroupactive b");

        // Scroll away.
        dsp!(t, "layoutmsg focus r");

        // Not scrolling onto it because follow_focus is 0.
        dsp!(t, "focuswindow class:kitten2");
        active_has!(t, "class: kitten2", "at: -960,0", "size: 1920,1080");
        // Fullscreen windows are monitor-sized: they disregard borders and
        // outer gaps even when they do not cover the monitor.
        member_has!(
            t,
            "kitten1",
            "at: -960,0",
            "size: 1920,1080",
            "fullscreen: 0"
        );

        // Currently the viewport moves when switching to the next window in
        // the group; scroll inhibition compensates for it.
        dsp!(t, "layoutmsg inhibit_scroll 1");
        // Switch to the next window in the group while scrolled away.
        dsp!(t, "changegroupactive f");
        dsp!(t, "layoutmsg inhibit_scroll 0");
        active_has!(t, "class: kitten1", "at: -960,0", "size: 1920,1080");
        member_has!(
            t,
            "kitten2",
            "at: -960,0",
            "size: 1920,1080",
            "fullscreen: 0"
        );

        // Go back, and re-establish the covering state of the fullscreen
        // group for the next step.
        dsp!(t, "changegroupactive b");
        cfg(t, &[("scrolling:follow_focus", "1")])?;
        dsp!(t, "focuswindow class:kitten2");
        cfg(t, &[("scrolling:follow_focus", "0")])?;
        // Unset fullscreen for the next step.
        dsp!(t, "fullscreen fullscreen unset layout_aware=true");

        // Floating
        dsp!(t, "setfloating");
        dsp!(t, "fullscreen fullscreen set layout_aware=true");
        active_has!(t, "class: kitten2", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten1", "size: 1920,1080", "at: 0,0");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten2", "size: 1920,1080", "at: 0,0");

        dsp!(t, "changegroupactive b");

        // Prepare the next step.
        dsp!(t, "settiled");
        dsp!(t, "fullscreen fullscreen unset layout_aware=true");
        // The window may have been dropped from floating to tiling in the
        // wrong place: make sure it is the leftmost.
        dsp!(t, "focuswindow class:kitten2");
        dsp!(t, "layoutmsg swapcol l");
    }

    // Maximized
    {
        // Tiled
        dsp!(t, "fullscreen maximized set layout_aware=true");
        active_has!(t, "class: kitten2", "at: 5,21", "size: 1910,1059");
        member_has!(t, "kitten1", "size: 1910,1059", "at: 5,21");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 5,21", "size: 1910,1059");
        member_has!(t, "kitten2", "size: 1910,1059", "at: 5,21");

        dsp!(t, "changegroupactive b");

        // Scroll away.
        dsp!(t, "layoutmsg focus r");

        // Not scrolling onto it because follow_focus is 0.
        dsp!(t, "focuswindow class:kitten2");
        active_has!(
            t,
            "class: kitten2",
            "at: -935,41",
            "size: 1870,1019",
            "fullscreen: 1"
        );
        // The gaps and borders workspace rule applies now: it no longer covers.
        member_has!(
            t,
            "kitten1",
            "at: -935,41",
            "size: 1870,1019",
            "fullscreen: 0"
        );

        dsp!(t, "layoutmsg inhibit_scroll 1");
        dsp!(t, "changegroupactive f");
        dsp!(t, "layoutmsg inhibit_scroll 0");
        active_has!(
            t,
            "class: kitten1",
            "at: -935,41",
            "size: 1870,1019",
            "fullscreen: 1"
        );
        member_has!(
            t,
            "kitten2",
            "at: -935,41",
            "size: 1870,1019",
            "fullscreen: 0"
        );

        dsp!(t, "changegroupactive b");
        cfg(t, &[("scrolling:follow_focus", "1")])?;
        dsp!(t, "focuswindow class:kitten2");
        cfg(t, &[("scrolling:follow_focus", "0")])?;
        dsp!(t, "fullscreen maximized unset layout_aware=true");

        // Floating
        dsp!(t, "setfloating");
        dsp!(t, "fullscreen maximized set layout_aware=true");
        active_has!(t, "class: kitten2", "at: 0,21", "size: 1920,1059");
        member_has!(t, "kitten1", "size: 1920,1059", "at: 0,21");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,21", "size: 1920,1059");
        member_has!(t, "kitten2", "size: 1920,1059", "at: 0,21");
    }
    Ok(())
}

fn layout_handled_fullscreen_retains_geometry_while_scrolling(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    for class in ["kitty_scroll_A", "kitty_scroll_B", "kitty_scroll_C"] {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:kitty_scroll_B");

    let regular_size = attr(&t.request("activewindow"), "size");

    dsp!(t, "fullscreenstate 2 0 set");

    let fullscreen_pos = attr(&t.request("activewindow"), "at");

    dsp!(t, "focuswindow class:kitty_scroll_A");

    member_must!(
        t,
        "kitty_scroll_B",
        "fullscreen: 2",
        "fullscreenClient: 0",
        "fullscreenHandler: scrolling",
        "size: 1920,1080"
    );
    {
        let clients = t.request("clients");
        let block = client_block(&clients, "kitty_scroll_B").unwrap_or_default();
        require_ne!(t, attr(&block, "at"), fullscreen_pos);
    }

    dsp!(t, "fullscreenstate 0 0 set,class:kitty_scroll_B");

    member_must!(t, "kitty_scroll_B", "fullscreen: 0");
    {
        let clients = t.request("clients");
        let block = client_block(&clients, "kitty_scroll_B").unwrap_or_default();
        require_eq!(t, attr(&block, "size"), regular_size);
    }

    dsp!(t, "focuswindow class:kitty_scroll_B");
    dsp!(t, "fullscreenstate 1 0 set");

    let maximized_pos = attr(&t.request("activewindow"), "at");
    let maximized_size = attr(&t.request("activewindow"), "size");

    dsp!(t, "focuswindow class:kitty_scroll_C");

    member_must!(
        t,
        "kitty_scroll_B",
        "fullscreen: 1",
        "fullscreenClient: 0",
        "fullscreenHandler: scrolling"
    );
    {
        let clients = t.request("clients");
        let block = client_block(&clients, "kitty_scroll_B").unwrap_or_default();
        require_eq!(t, attr(&block, "size"), maximized_size);
        require_ne!(t, attr(&block, "at"), maximized_pos);
    }

    dsp!(t, "focuswindow class:kitty_scroll_B");
    dsp!(t, "layoutmsg consume");

    member_must!(t, "kitty_scroll_B", "fullscreen: 0", "fullscreenClient: 0");
    Ok(())
}

/// The scrolling layout lets floating fullscreen windows layer over a tiled
/// fullscreen window.
///
/// - A floating window that was open before a tiled window was fullscreened is
///   hidden; one opened after it is shown.
/// - A floating window fullscreened on top of the tiled window hides every
///   floating window that was visible over the tiled one. When it leaves
///   fullscreen, all the floating windows that were on top of the tiled
///   fullscreen window, and the one that was just un-fullscreened, show on top
///   of it again.
/// - Scrolling onto another tiled fullscreen window hides them all; scrolling
///   back does not make them reappear.
///
/// `allowedOverFullscreen` drives the visibility of floating windows; it is
/// not always set for tiled ones and does not affect their visibility.
fn layout_handled_floating_window_hiding(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();

    // Spawn a window and float it.
    w.spawn(t, "under")?;
    dsp!(t, "setfloating class:under");

    // Fullscreen two tiled windows: one fullscreen and one maximized.
    w.spawn(t, "tiledOne")?;
    dsp!(t, "fullscreen fullscreen");

    // under is hidden by now.
    member_must!(
        t,
        "under",
        "class: under",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "visible: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    w.spawn(t, "tiledTwo")?;
    dsp!(t, "fullscreen maximized");

    // Move the view to tiledOne.
    dsp!(t, "focuswindow class:tiledOne");

    // tiledOne is visible; the focus move is tested here too.
    member_must!(
        t,
        "tiledOne",
        "class: tiledOne",
        "floating: 0",
        "visible: 1",
        "acceptsInput: 1",
        "fullscreen: 2",
        "fullscreenClient: 2"
    );

    // under is still hidden.
    member_must!(
        t,
        "under",
        "class: under",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    // From now on, kittens spawn floating with a size of their own.
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "kittens float with certain size"),
            ("match", "class=floating.*"),
            ("float", "true"),
            ("size", "950 500"),
        ],
    )?;

    // Spawn two floating windows.
    w.spawn(t, "floatingOne")?;
    w.spawn(t, "floatingTwo")?;

    // Both are visible.
    member_must!(
        t,
        "floatingOne",
        "class: floatingOne",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    member_must!(
        t,
        "floatingTwo",
        "class: floatingTwo",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    // Maximize one floating window.
    dsp!(t, "focuswindow class:floatingOne");
    dsp!(t, "fullscreen maximized");

    // floatingTwo is now hidden, as is everything else but floatingOne.

    // floatingOne: visible.
    member_must!(
        t,
        "floatingOne",
        "class: floatingOne",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 1",
        "fullscreenClient: 1"
    );
    // floatingTwo: hidden.
    member_must!(
        t,
        "floatingTwo",
        "class: floatingTwo",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    // tiledOne: hidden.
    member_must!(
        t,
        "tiledOne",
        "class: tiledOne",
        "floating: 0",
        "acceptsInput: 0",
        "fullscreen: 2",
        "fullscreenClient: 2"
    );
    // tiledTwo: hidden.
    member_must!(
        t,
        "tiledTwo",
        "class: tiledTwo",
        "floating: 0",
        "acceptsInput: 0",
        "fullscreen: 1",
        "fullscreenClient: 1"
    );
    // under: hidden.
    member_must!(
        t,
        "under",
        "class: under",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    // A floating window spawned now lands on top of floatingOne.
    w.spawn(t, "floatingThree")?;

    // floatingThree: visible and allowed over fullscreen (it was spawned while
    // the floatingOne fullscreen was active).
    member_must!(
        t,
        "floatingThree",
        "class: floatingThree",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    // Leave fullscreen with floatingOne: floatingOne, Two and Three are on top
    // of tiledOne, and tiledTwo is still hidden.
    dsp!(t, "focuswindow class:floatingOne");
    dsp!(t, "fullscreenstate 0 0 set");

    // floatingOne: visible (not fullscreen any more).
    member_must!(
        t,
        "floatingOne",
        "class: floatingOne",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    // floatingTwo: visible.
    member_must!(
        t,
        "floatingTwo",
        "class: floatingTwo",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    // floatingThree: visible.
    member_must!(
        t,
        "floatingThree",
        "class: floatingThree",
        "floating: 1",
        "allowedOverFullscreen: 1",
        "acceptsInput: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    // tiledOne: visible.
    member_must!(
        t,
        "tiledOne",
        "class: tiledOne",
        "floating: 0",
        "acceptsInput: 1",
        "fullscreen: 2",
        "fullscreenClient: 2"
    );
    // tiledTwo: still hidden.
    member_must!(
        t,
        "tiledTwo",
        "class: tiledTwo",
        "floating: 0",
        "acceptsInput: 0",
        "fullscreen: 1",
        "fullscreenClient: 1"
    );
    // under: still hidden.
    member_must!(
        t,
        "under",
        "class: under",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    // Scroll onto tiledTwo: everything but tiledTwo is hidden.
    dsp!(t, "focuswindow class:tiledTwo");

    // tiledTwo: now visible.
    member_must!(
        t,
        "tiledTwo",
        "class: tiledTwo",
        "floating: 0",
        "acceptsInput: 1",
        "fullscreen: 1",
        "fullscreenClient: 1"
    );
    // floatingOne, floatingTwo, floatingThree: hidden.
    for class in ["floatingOne", "floatingTwo", "floatingThree"] {
        let class_line = format!("class: {class}");
        member_must!(
            t,
            class,
            class_line.as_str(),
            "floating: 1",
            "allowedOverFullscreen: 0",
            "acceptsInput: 0",
            "fullscreen: 0",
            "fullscreenClient: 0"
        );
    }
    // tiledOne: hidden.
    member_must!(
        t,
        "tiledOne",
        "class: tiledOne",
        "floating: 0",
        "acceptsInput: 0",
        "fullscreen: 2",
        "fullscreenClient: 2"
    );
    // under: hidden.
    member_must!(
        t,
        "under",
        "class: under",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    // Scroll onto tiledOne: everything but tiledOne is hidden, and the
    // floating windows do not reappear.
    dsp!(t, "focuswindow class:tiledOne");

    // tiledOne: visible.
    member_must!(
        t,
        "tiledOne",
        "class: tiledOne",
        "floating: 0",
        "acceptsInput: 1",
        "fullscreen: 2",
        "fullscreenClient: 2"
    );
    // floatingOne, floatingTwo, floatingThree: hidden (scrolling back does not
    // make them reappear).
    for class in ["floatingOne", "floatingTwo", "floatingThree"] {
        let class_line = format!("class: {class}");
        member_must!(
            t,
            class,
            class_line.as_str(),
            "floating: 1",
            "allowedOverFullscreen: 0",
            "acceptsInput: 0",
            "fullscreen: 0",
            "fullscreenClient: 0"
        );
    }
    // tiledTwo: hidden.
    member_must!(
        t,
        "tiledTwo",
        "class: tiledTwo",
        "floating: 0",
        "acceptsInput: 0",
        "fullscreen: 1",
        "fullscreenClient: 1"
    );
    // under: hidden.
    member_must!(
        t,
        "under",
        "class: under",
        "floating: 1",
        "allowedOverFullscreen: 0",
        "acceptsInput: 0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    Ok(())
}

fn layout_handled_layer_visibility_on_fs(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();

    w.spawn(t, "cat")?;
    w.spawn_bar(t, "top")?;
    // Unlike the default-handled variant, layout_aware stays at its default
    // here, so the scrolling layout handles the fullscreen; only the top layer
    // is tested, for brevity.

    layer_state!(t, "1", "0");

    dsp!(t, "fullscreen maximized set,class:cat");
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset,class:cat");
    layer_state!(t, "1", "0");

    dsp!(t, "fullscreen fullscreen set,class:cat");
    layer_state!(t, "0", "2");

    dsp!(t, "fullscreen fullscreen unset,class:cat");
    layer_state!(t, "1", "0");

    // Scrolling onto fullscreen windows.
    dsp!(t, "fullscreen fullscreen set,class:cat");
    layer_state!(t, "0", "2");

    w.spawn(t, "cat2")?;

    dsp!(t, "fullscreen maximized set,class:cat2");
    layer_state!(t, "1", "1");

    dsp!(t, "layoutmsg focus l");
    layer_state!(t, "0", "2");

    dsp!(t, "layoutmsg focus r");
    layer_state!(t, "1", "1");

    // Floating windows layered on top of tiled windows. From now on, kittens
    // spawn floating with a size of their own.
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "kittens float with certain size"),
            ("match", "class=floating.*"),
            ("float", "true"),
            ("size", "950 500"),
        ],
    )?;

    w.spawn(t, "floating_cat")?;

    // Still on top of the maximized window.
    layer_state!(t, "1", "0");

    // Maximize the floating window.
    dsp!(t, "fullscreen maximized set,class:floating_cat");
    layer_state!(t, "1", "1");

    // Fullscreen the floating window.
    dsp!(t, "fullscreen fullscreen set,class:floating_cat");
    layer_state!(t, "0", "2");

    // Dispel the fullscreen of the floating window.
    dsp!(t, "fullscreen fullscreen unset,class:floating_cat");
    layer_state!(t, "1", "0");

    // Move to the fullscreen window on the left, then maximize and fullscreen
    // another floating window on top of that; the old floating window is
    // hidden by now, so it cannot be used.
    dsp!(t, "focuswindow class:cat");

    w.spawn(t, "floating_cat2")?;
    layer_state!(t, "0", "0");

    dsp!(t, "fullscreen fullscreen set,class:floating_cat2");
    layer_state!(t, "0", "2");

    dsp!(t, "fullscreen maximized set,class:floating_cat2");
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset,class:floating_cat2");
    // The fullscreen tiled window is in effect again.
    layer_state!(t, "0", "0");
    Ok(())
}

/// Scrolling counterpart of the default-handled focus-in-direction test, with
/// `follow_focus` at its default.
///
/// - With `movefocus_cycles_fullscreen` off, directional focus never leaves a
///   fullscreen window.
/// - With it on, the option's usual behaviour does not apply: focus moves in
///   the given direction as if the window were not fullscreen, if
///   `on_focus_under_fullscreen` is 1 or 2; at 0 it stays.
fn layout_handled_focus_in_direction_follow_focus_true(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    for class in ["normal1", "fs", "normal2"] {
        w.spawn(t, class)?;
    }

    // movefocus_cycles_fullscreen off: all directional focus is disallowed
    // from leaving the fullscreen window.
    cfg(t, &[("binds:movefocus_cycles_fullscreen", "false")])?;

    dsp!(t, "focuswindow class:fs");
    dsp!(t, "fullscreen fullscreen set,class:fs");

    // on_focus_under_fullscreen = 0
    cfg(t, &[("misc:on_focus_under_fullscreen", "0")])?;

    active_has!(t, "class: fs", "fullscreen: 2", "fullscreenClient: 2");

    for direction in ["right", "left", "up", "down"] {
        dsp!(t, "movefocus {direction}");
        active_has!(t, "class: fs", "fullscreen: 2", "fullscreenClient: 2");
    }

    // on_focus_under_fullscreen = 1
    cfg(t, &[("misc:on_focus_under_fullscreen", "1")])?;

    for direction in ["left", "right"] {
        dsp!(t, "movefocus {direction}");
        active_has!(t, "class: fs", "fullscreen: 2", "fullscreenClient: 2");
    }

    // on_focus_under_fullscreen = 2
    cfg(t, &[("misc:on_focus_under_fullscreen", "2")])?;

    dsp!(t, "movefocus left");
    active_has!(t, "class: fs", "fullscreen: 2", "fullscreenClient: 2");

    // movefocus_cycles_fullscreen on.
    cfg(t, &[("binds:movefocus_cycles_fullscreen", "true")])?;

    // on_focus_under_fullscreen = 0
    cfg(t, &[("misc:on_focus_under_fullscreen", "0")])?;

    active_has!(t, "class: fs", "fullscreen: 2", "fullscreenClient: 2");

    for direction in ["right", "left", "up", "down"] {
        dsp!(t, "movefocus {direction}");
        active_has!(t, "class: fs", "fullscreen: 2", "fullscreenClient: 2");
    }

    // on_focus_under_fullscreen = 1: does not cycle, but simply switches to
    // that window (the viewport moves when follow_focus is on).
    cfg(t, &[("misc:on_focus_under_fullscreen", "1")])?;

    dsp!(t, "movefocus left");
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply.as_str(), "class: normal1");
        check_contains!(t, reply.as_str(), "fullscreen: 0");
        check_contains!(t, reply.as_str(), "fullscreenClient: 0");
        let at = attr(&reply, "at");
        check_contains!(t, at.as_str(), "27,22");
    }

    dsp!(t, "movefocus right");
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply.as_str(), "class: fs");
        check_contains!(t, reply.as_str(), "fullscreen: 2");
        check_contains!(t, reply.as_str(), "fullscreenClient: 2");
        let at = attr(&reply, "at");
        check_contains!(t, at.as_str(), "0,0");
    }

    // on_focus_under_fullscreen = 2: does not dispel fullscreen, but simply
    // switches to that window (the viewport moves when follow_focus is on).
    cfg(t, &[("misc:on_focus_under_fullscreen", "2")])?;

    dsp!(t, "movefocus left");
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply.as_str(), "class: normal1");
        check_contains!(t, reply.as_str(), "fullscreen: 0");
        check_contains!(t, reply.as_str(), "fullscreenClient: 0");
        let at = attr(&reply, "at");
        check_contains!(t, at.as_str(), "27,22");
    }

    dsp!(t, "movefocus right");
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply.as_str(), "class: fs");
        check_contains!(t, reply.as_str(), "fullscreen: 2");
        check_contains!(t, reply.as_str(), "fullscreenClient: 2");
        let at = attr(&reply, "at");
        check_contains!(t, at.as_str(), "0,0");
    }
    Ok(())
}

fn layout_handled_respect_focus_fit_method_on_unfs(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    w.spawn(t, "kitty_A")?;
    w.spawn(t, "kitty_B")?;

    // Fullscreen, then focus_fit_method 0 (center) and 1 (fit).
    for (method, position) in [("0", "at: 497,22"), ("1", "at: 27,22")] {
        cfg(t, &[("scrolling:focus_fit_method", method)])?;

        dsp!(t, "fullscreen fullscreen set layout_aware=true,active");
        dsp!(t, "fullscreen fullscreen unset layout_aware=true,active");
        active_has!(
            t,
            "class: kitty_B",
            "fullscreen: 0",
            "fullscreenClient: 0",
            position
        );
    }

    // Maximized, then focus_fit_method 0 (center) and 1 (fit).
    for (method, position) in [("0", "at: 497,22"), ("1", "at: 27,22")] {
        cfg(t, &[("scrolling:focus_fit_method", method)])?;

        dsp!(t, "fullscreen maximized set layout_aware=true,active");
        dsp!(t, "fullscreen maximized unset layout_aware=true,active");
        active_has!(
            t,
            "class: kitty_B",
            "fullscreen: 0",
            "fullscreenClient: 0",
            position
        );
    }
    Ok(())
}

/// Runs the floating-over-fullscreen workspace focus retention check once, for
/// fullscreen or maximized and with the given layout awareness.
fn floating_ontop_behaviour(
    t: &mut Test<'_>,
    w: &mut Windows,
    fullscreen: bool,
    layout_aware: bool,
) -> TestResult {
    w.spawn(t, "kitty_tiled")?;

    let mode = if fullscreen {
        "fullscreen"
    } else {
        "maximized"
    };
    dsp!(
        t,
        "fullscreen {mode} set layout_aware={layout_aware},class:kitty_tiled"
    );
    let state = if fullscreen { "2" } else { "1" };
    let fullscreen_line = format!("fullscreen: {state}");
    let client_line = format!("fullscreenClient: {state}");
    active_has!(
        t,
        "class: kitty_tiled",
        "floating: 0",
        fullscreen_line.as_str(),
        client_line.as_str()
    );

    w.spawn(t, "kitty_floated")?;
    active_has!(
        t,
        "class: kitty_floated",
        "floating: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    dsp!(t, "workspace 2");
    dsp!(t, "workspace 1");

    // The focus is expected to stay on the floating window on top of the
    // covering fullscreen window.
    active_has!(
        t,
        "class: kitty_floated",
        "floating: 1",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    Ok(())
}

fn layout_handled_floating_ontop_fullscreen_workspace_focus_retention(
    t: &mut Test<'_>,
) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    dsp!(t, "workspace 1");
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "kitty-floated"),
            ("match", "class=kitty_floated"),
            ("float", "true"),
        ],
    )?;

    let mut w = Windows::default();

    // Fullscreen first.
    floating_ontop_behaviour(t, &mut w, true, true)?;

    t.kill_all_windows();
    t.wait_until_windows(0);
    w.clients.clear();

    // Then maximize.
    floating_ontop_behaviour(t, &mut w, false, true)
}

fn layout_handled_only_internal_unfs_restores_col_width(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    w.spawn(t, "kitty_scroll_A")?;
    w.spawn(t, "kitty_scroll_B")?;

    dsp!(t, "focuswindow class:kitty_scroll_A");

    // A is focused, so this gives A's column 0.8 of the width.
    dsp!(t, "layoutmsg colresize 0.8");

    let regular = t.request("activewindow");
    let regular_pos = attr(&regular, "at");
    let regular_size = attr(&regular, "size");

    // Fullscreen state (2, 2).
    dsp!(t, "fullscreenstate 2 2 set");
    active_must!(
        t,
        "class: kitty_scroll_A",
        "fullscreen: 2",
        "fullscreenClient: 2",
        "size: 1920,1080"
    );

    // Leave the internal fullscreen only and keep the client one: (0, 2).
    dsp!(t, "fullscreenstate 0 -1 set");
    let window = t.request("activewindow");
    require_contains!(t, window.as_str(), "class: kitty_scroll_A");
    require_contains!(t, window.as_str(), "fullscreen: 0");
    require_contains!(t, window.as_str(), "fullscreenClient: 2");
    require_eq!(t, attr(&window, "at"), regular_pos);
    require_eq!(t, attr(&window, "size"), regular_size);
    Ok(())
}

// ---------------------------------------------------------------------------
// Default-handled fullscreen (shared among the layouts that use it)
// ---------------------------------------------------------------------------

fn default_handled_fullscreen_maximise_dispatchers(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    w.spawn(t, "kitty_A")?;
    w.spawn(t, "kitty_B")?;

    dsp!(t, "focuswindow class:kitty_A");
    dsp!(t, "fullscreen fullscreen set");
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2");

    dsp!(t, "fullscreen fullscreen unset");
    active_has!(t, "fullscreen: 0", "fullscreenClient: 0");

    dsp!(t, "fullscreen maximized toggle");
    active_has!(t, "fullscreen: 1", "fullscreenClient: 1");

    dsp!(t, "fullscreen maximized toggle");
    active_has!(t, "fullscreen: 0", "fullscreenClient: 0");

    dsp!(t, "fullscreenstate 2 2 set");
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2");

    // Setting the state again changes nothing.
    dsp!(t, "fullscreenstate 2 2 set");
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2");

    dsp!(t, "fullscreenstate 2 2 toggle");
    active_has!(t, "fullscreen: 0", "fullscreenClient: 0");

    dsp!(t, "fullscreenstate 2 2 toggle");
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2");
    Ok(())
}

/// When a group of windows is fullscreened, all the windows in the group are
/// expected to have the same size.
fn default_handled_fsing_grouped_windows(t: &mut Test<'_>) -> TestResult {
    cfg(
        t,
        &[
            ("general:layout", "scrolling"),
            ("group:auto_group", "true"),
            // Gaps and borders plus a workspace rule that removes them from
            // maximized windows, to make sure maximize works properly.
            ("general:gaps_out", "10"),
            ("general:border_size", "10"),
        ],
    )?;
    push_rule(
        t,
        "workspace-rules",
        &[
            ("workspace", "f[1]"),
            ("gaps_out", "0"),
            ("border_size", "0"),
        ],
    )?;

    let count = t.window_count();
    require_eq!(t, count, 0);
    let mut w = Windows::default();
    w.spawn(t, "kitten1")?;
    dsp!(t, "togglegroup");

    w.spawn(t, "kitten2")?;
    let count = t.window_count();
    require_eq!(t, count, 2);

    // Fullscreen
    {
        // Tiled
        dsp!(t, "fullscreen fullscreen set layout_aware=false");
        active_has!(t, "class: kitten2", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten1", "size: 1920,1080", "at: 0,0");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten2", "size: 1920,1080", "at: 0,0");

        // Go back, and unset fullscreen for the next step.
        dsp!(t, "changegroupactive b");
        dsp!(t, "fullscreen fullscreen unset layout_aware=false");

        // Floating
        dsp!(t, "setfloating");
        dsp!(t, "fullscreen fullscreen set layout_aware=false");
        active_has!(t, "class: kitten2", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten1", "size: 1920,1080", "at: 0,0");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,0", "size: 1920,1080");
        member_has!(t, "kitten2", "size: 1920,1080", "at: 0,0");

        // Prepare the next step.
        dsp!(t, "changegroupactive b");
        dsp!(t, "settiled");
        dsp!(t, "fullscreen fullscreen unset layout_aware=false");
    }

    // Maximized
    {
        // Tiled
        dsp!(t, "fullscreen maximized set layout_aware=false");
        active_has!(t, "class: kitten2", "at: 0,21", "size: 1920,1059");
        member_has!(t, "kitten1", "size: 1920,1059", "at: 0,21");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,21", "size: 1920,1059");
        member_has!(t, "kitten2", "size: 1920,1059", "at: 0,21");

        dsp!(t, "changegroupactive b");
        dsp!(t, "fullscreen maximized unset layout_aware=false");

        // Floating
        dsp!(t, "setfloating");
        dsp!(t, "fullscreen maximized set layout_aware=false");
        active_has!(t, "class: kitten2", "at: 0,21", "size: 1920,1059");
        member_has!(t, "kitten1", "size: 1920,1059", "at: 0,21");

        dsp!(t, "changegroupactive f");
        active_has!(t, "class: kitten1", "at: 0,21", "size: 1920,1059");
        member_has!(t, "kitten2", "size: 1920,1059", "at: 0,21");
    }
    Ok(())
}

fn default_handled_fs_focus_under_fs_window(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();
    for class in ["one", "two", "three"] {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:one");
    dsp!(t, "fullscreen maximized layout_aware=false");
    active_has!(t, "at: 22,22", "size: 1876,1036", "class: one");

    cfg(t, &[("misc:on_focus_under_fullscreen", "1")])?;

    w.spawn(t, "four")?;
    active_has!(
        t,
        "at: 22,22",
        "size: 1876,1036",
        "class: four",
        "fullscreen: 1"
    );

    cfg(t, &[("misc:on_focus_under_fullscreen", "0")])?;

    w.spawn(t, "ignored")?;
    active_has!(
        t,
        "at: 22,22",
        "size: 1876,1036",
        "class: four",
        "fullscreen: 1"
    );

    cfg(t, &[("misc:on_focus_under_fullscreen", "2")])?;

    w.spawn(t, "erstarrwashere")?;
    active_has!(t, "class: erstarrwashere", "fullscreen: 0");
    Ok(())
}

fn default_handled_new_window_takes_over_fullscreen(t: &mut Test<'_>) -> TestResult {
    cfg(
        t,
        &[
            ("general:layout", "scrolling"),
            ("misc:on_focus_under_fullscreen", "0"),
        ],
    )?;
    let mut w = Windows::default();

    w.spawn(t, "kitty_A")?;
    dsp!(t, "fullscreen fullscreen layout_aware=false");
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2", "kitty_A");

    w.spawn(t, "kitty_B")?;
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2", "kitty_A");

    dsp!(t, "focuswindow class:kitty_B");
    // Ignored, as on_focus_under_fullscreen is 0.
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2", "kitty_A");

    cfg(t, &[("misc:on_focus_under_fullscreen", "1")])?;

    w.spawn(t, "kitty_C")?;
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2", "kitty_C");

    cfg(t, &[("misc:on_focus_under_fullscreen", "2")])?;

    w.spawn(t, "kitty_D")?;
    active_has!(t, "fullscreen: 0", "fullscreenClient: 0", "kitty_D");

    cfg(t, &[("misc:on_focus_under_fullscreen", "0")])?;

    t.kill_all_windows();
    w.clients.clear();
    Ok(())
}

fn default_handled_exit_window_retains_fullscreen(t: &mut Test<'_>) -> TestResult {
    cfg(
        t,
        &[
            ("general:layout", "scrolling"),
            ("misc:exit_window_retains_fullscreen", "0"),
        ],
    )?;
    let mut w = Windows::default();

    w.spawn(t, "kitty_A")?;
    w.spawn(t, "kitty_B")?;

    dsp!(t, "fullscreen fullscreen layout_aware=false");
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2");

    dsp!(t, "killwindow active");
    t.wait_until_windows(1);
    active_has!(t, "fullscreen: 0", "fullscreenClient: 0");

    w.spawn(t, "kitty_B")?;
    dsp!(t, "fullscreen fullscreen layout_aware=false");
    cfg(t, &[("misc:exit_window_retains_fullscreen", "1")])?;

    dsp!(t, "killwindow active");
    t.wait_until_windows(1);
    active_has!(t, "fullscreen: 2", "fullscreenClient: 2");

    t.kill_all_windows();
    w.clients.clear();
    Ok(())
}

/// `allow_pin_fullscreen` allows making a pinned window fullscreen at all.
///
/// - When true, a fullscreen pinned window does not behave as pinned while it
///   is fullscreen, and goes back to being pinned afterwards.
/// - When false, fullscreening it is refused outright; the client state can
///   still be set, which decouples internal and client states.
fn default_handled_fullscreen_pinned_windows(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();

    w.spawn(t, "cake")?;

    dsp!(t, "setfloating class:cake");

    // Resize to the expected floating size: 200 x 200.
    dsp!(t, "resizewindowpixel exact 200 200,class:cake");

    // The workspace under test is 1.
    dsp!(t, "workspace 1");

    // Pin the window.
    dsp!(t, "pin class:cake");

    // With the option off, try to fullscreen it: the cake is a lie.
    cfg(t, &[("binds:allow_pin_fullscreen", "false")])?;
    dsp!(t, "focuswindow class:cake");

    // Try fullscreen.
    dsp!(t, "fullscreen fullscreen layout_aware=false");
    active_has!(
        t,
        "class: cake",
        "pinned: 1",
        "pinFullscreened: 0",
        "fullscreen: 0",
        "fullscreenClient: 0",
        "size: 200,200"
    );

    // Try maximized.
    dsp!(t, "fullscreen maximized layout_aware=false");
    active_has!(
        t,
        "class: cake",
        "pinned: 1",
        "pinFullscreened: 0",
        "fullscreen: 0",
        "fullscreenClient: 0",
        "size: 200,200"
    );

    // Move to another workspace: the pinned window follows.
    dsp!(t, "workspace 2");
    {
        let clients = t.request("clients");
        for needle in [
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 0",
            "size: 200,200",
            "workspace: 2",
        ] {
            check_contains!(t, clients.as_str(), needle);
        }
    }

    // Move back to the workspace under test; it follows, as the last step
    // showed.
    dsp!(t, "workspace 1");

    // Syncing the fullscreen state is not supposed to set either mode; when
    // internal and client are decoupled, the client one goes through.
    // Try fullscreen.
    dsp!(t, "fullscreenstate 2 2 set layout_aware=false");
    {
        let clients = t.request("clients");
        for needle in [
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 2",
            "size: 200,200",
            "workspace: 1",
        ] {
            check_contains!(t, clients.as_str(), needle);
        }
    }

    // Try maximized.
    dsp!(t, "fullscreenstate 1 1 set layout_aware=false");
    {
        let clients = t.request("clients");
        for needle in [
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 1",
            "size: 200,200",
            "workspace: 1",
        ] {
            check_contains!(t, clients.as_str(), needle);
        }
    }

    // Reset the fullscreen states for the next step.
    dsp!(t, "fullscreenstate 0 0 set layout_aware=false");

    // With the option on, try to fullscreen it: the cake is real.
    cfg(t, &[("binds:allow_pin_fullscreen", "true")])?;
    dsp!(t, "focuswindow class:cake");

    // Try fullscreen.
    dsp!(t, "fullscreen fullscreen layout_aware=false");
    active_has!(
        t,
        "class: cake",
        "pinned: 0",
        "pinFullscreened: 1",
        "fullscreen: 2",
        "fullscreenClient: 2",
        "at: 0,0",
        "size: 1920,1080"
    );

    // Try maximized.
    dsp!(t, "fullscreen maximized layout_aware=false");
    active_has!(
        t,
        "class: cake",
        "pinned: 0",
        "pinFullscreened: 1",
        "fullscreen: 1",
        "fullscreenClient: 1",
        "at: 2,2",
        "size: 1916,1076"
    );

    // Leave fullscreen and move to another workspace: the window follows.
    dsp!(t, "fullscreenstate 0 0 set layout_aware=false");
    dsp!(t, "workspace 2");
    {
        let clients = t.request("clients");
        for needle in [
            "class: cake",
            // Once the fullscreened pinned window left fullscreen, its pinned
            // state is back.
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 0",
            "size: 200,200",
            "workspace: 2",
        ] {
            check_contains!(t, clients.as_str(), needle);
        }
    }

    // Turn the option off and unpin the window: it can be fullscreened.
    cfg(t, &[("binds:allow_pin_fullscreen", "false")])?;
    dsp!(t, "pin class:cake");

    // Try fullscreen.
    dsp!(t, "fullscreen fullscreen layout_aware=false");
    active_has!(
        t,
        "class: cake",
        "pinned: 0",
        "pinFullscreened: 0",
        "fullscreen: 2",
        "fullscreenClient: 2",
        "at: 0,0",
        "size: 1920,1080"
    );

    // Try maximized.
    dsp!(t, "fullscreen maximized layout_aware=false");
    active_has!(
        t,
        "class: cake",
        "pinned: 0",
        "pinFullscreened: 0",
        "fullscreen: 1",
        "fullscreenClient: 1",
        "at: 2,2",
        "size: 1916,1076"
    );
    Ok(())
}

/// Recorded position and size of a window.
struct Geometry {
    class: &'static str,
    at: String,
    size: String,
}

/// Focuses every window of `classes` in turn and records its geometry.
fn record_geometry(t: &mut Test<'_>, classes: &[&'static str]) -> Result<Vec<Geometry>, Abort> {
    let mut recorded = Vec::new();
    for class in classes {
        dsp!(t, "focuswindow class:{class}");
        let reply = t.request("activewindow");
        recorded.push(Geometry {
            class,
            at: attr(&reply, "at"),
            size: attr(&reply, "size"),
        });
    }
    Ok(recorded)
}

/// Focuses every recorded window in turn and checks that its geometry is
/// unchanged.
fn expect_geometry(t: &mut Test<'_>, recorded: &[Geometry]) -> TestResult {
    for geometry in recorded {
        let class = geometry.class;
        dsp!(t, "focuswindow class:{class}");
        let reply = t.request("activewindow");
        check_eq!(t, attr(&reply, "at"), geometry.at.clone());
        check_eq!(t, attr(&reply, "size"), geometry.size.clone());
    }
    Ok(())
}

/// When a tiled or floating window is fullscreened by the default handler, it
/// must not cause the windows under it to move or resize after it leaves
/// fullscreen; floating position and size must be restored properly as well.
fn default_handled_fullscreen_non_interference(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let classes = ["red", "crimson", "blue", "cyan", "azure", "green"];
    let mut w = Windows::default();
    for class in classes {
        w.spawn(t, class)?;
    }

    dsp!(t, "focuswindow class:red");

    // Tiled first.
    {
        let recorded = record_geometry(t, &classes)?;

        // Fullscreen and un-fullscreen red, then check that all geometry is
        // unchanged.
        dsp!(t, "focuswindow class:red");
        dsp!(t, "fullscreen maximized layout_aware=false");
        dsp!(t, "fullscreen maximized layout_aware=false");

        expect_geometry(t, &recorded)?;
    }

    // Floating.
    {
        // Float red.
        dsp!(t, "setfloating class:red");

        // Record all geometry (red's size is its floating size).
        let recorded = record_geometry(t, &classes)?;

        dsp!(t, "focuswindow class:red");
        dsp!(t, "fullscreen maximized layout_aware=false");
        dsp!(t, "fullscreen maximized layout_aware=false");

        expect_geometry(t, &recorded)?;
    }
    Ok(())
}

fn default_handled_floating_ontop_fullscreen_workspace_focus_retention(
    t: &mut Test<'_>,
) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    dsp!(t, "workspace 1");
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "kitty-floated"),
            ("match", "class=kitty_floated"),
            ("float", "true"),
        ],
    )?;

    let mut w = Windows::default();

    // Fullscreen first.
    floating_ontop_behaviour(t, &mut w, true, false)?;

    t.kill_all_windows();
    t.wait_until_windows(0);
    w.clients.clear();

    // Then maximize.
    floating_ontop_behaviour(t, &mut w, false, false)
}

/// Scrolling-specific: when a window is maximized, adding or removing an
/// overlay top bar changes its position and size, since the work area changed.
fn default_handled_pos_and_size_sync_while_fs(t: &mut Test<'_>) -> TestResult {
    let mut w = Windows::default();
    w.spawn(t, "kot")?;

    // The layer surface reserves exactly its own height, so the maximized
    // window loses that many pixels.
    w.spawn_layer(t, "top-bar", "overlay")?;

    dsp!(t, "fullscreen maximized layout_aware=false,class:kot");
    let with_layer = format!("size: 1876,{}", 1036 - LAYER_HEIGHT);
    active_has!(t, "class: kot", "fullscreen: 1", "fullscreenClient: 1");
    active_must!(t, with_layer.as_str());

    t.kill_all_layers();
    t.wait_until_layers(0);

    active_has!(t, "class: kot", "fullscreen: 1", "fullscreenClient: 1");
    active_must!(t, "size: 1876,1036");
    Ok(())
}

/// Layer visibility on fullscreen for the default-handled fullscreen: the
/// same test the other default-handled layouts run, here in the scrolling
/// layout.
fn default_handled_layer_visibility_on_fs(t: &mut Test<'_>) -> TestResult {
    cfg(t, &[("general:layout", "scrolling")])?;
    let mut w = Windows::default();

    // For default-handled fullscreen.

    // Fullscreen after a layer has been created.
    w.spawn_bar(t, "top")?;

    w.spawn(t, "cat")?;

    layer_state!(t, "1", "0");

    dsp!(t, "fullscreen maximized set layout_aware=false,class:cat");
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset layout_aware=false,class:cat");
    layer_state!(t, "1", "0");

    dsp!(t, "fullscreen fullscreen set layout_aware=false,class:cat");
    layer_state!(t, "0", "2");

    dsp!(
        t,
        "fullscreen fullscreen unset layout_aware=false,class:cat"
    );
    layer_state!(t, "1", "0");

    // Top layer spawned after fullscreen.

    w.kill_everything(t);

    // allow_new_top_layers_over_existing_fullscreen = true
    cfg(
        t,
        &[(
            "layers:allow_new_top_layers_over_existing_fullscreen",
            "true",
        )],
    )?;

    w.spawn(t, "cat")?;

    dsp!(t, "fullscreen maximized set layout_aware=false,class:cat");
    w.spawn_bar(t, "top")?;
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset layout_aware=false,class:cat");
    layer_state!(t, "1", "0");

    w.kill_everything(t);
    w.spawn(t, "cat")?;

    dsp!(t, "fullscreen fullscreen set layout_aware=false,class:cat");
    w.spawn_bar(t, "top")?;
    layer_state!(t, "1", "2");

    dsp!(
        t,
        "fullscreen fullscreen unset layout_aware=false,class:cat"
    );
    layer_state!(t, "1", "0");

    // allow_new_top_layers_over_existing_fullscreen = false

    w.kill_everything(t);

    cfg(
        t,
        &[(
            "layers:allow_new_top_layers_over_existing_fullscreen",
            "false",
        )],
    )?;

    w.spawn(t, "cat")?;

    dsp!(t, "fullscreen maximized set layout_aware=false,class:cat");
    w.spawn_bar(t, "top")?;
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset layout_aware=false,class:cat");
    layer_state!(t, "1", "0");

    w.kill_everything(t);
    w.spawn(t, "cat")?;

    dsp!(t, "fullscreen fullscreen set layout_aware=false,class:cat");
    w.spawn_bar(t, "top")?;
    layer_state!(t, "0", "2");

    dsp!(
        t,
        "fullscreen fullscreen unset layout_aware=false,class:cat"
    );
    layer_state!(t, "1", "0");

    w.kill_everything(t);

    // The overlay layer is always on top, spawned before or after fullscreen;
    // the allow_new_top_layers_over_existing_fullscreen option is only
    // relevant to the top layer, so it is not varied here.

    // Fullscreen after a layer has been created.
    w.spawn_bar(t, "overlay")?;

    w.spawn(t, "cat")?;

    layer_state!(t, "1", "0");

    dsp!(t, "fullscreen maximized set layout_aware=false,class:cat");
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset layout_aware=false,class:cat");
    layer_state!(t, "1", "0");

    dsp!(t, "fullscreen fullscreen set layout_aware=false,class:cat");
    layer_state!(t, "1", "2");

    dsp!(
        t,
        "fullscreen fullscreen unset layout_aware=false,class:cat"
    );
    layer_state!(t, "1", "0");

    // Overlay layer spawned after fullscreen.

    w.kill_everything(t);
    w.spawn(t, "cat")?;

    dsp!(t, "fullscreen maximized set layout_aware=false,class:cat");
    w.spawn_bar(t, "overlay")?;
    layer_state!(t, "1", "1");

    dsp!(t, "fullscreen maximized unset layout_aware=false,class:cat");
    layer_state!(t, "1", "0");

    w.kill_everything(t);
    w.spawn(t, "cat")?;

    dsp!(t, "fullscreen fullscreen set layout_aware=false,class:cat");
    w.spawn_bar(t, "overlay")?;
    layer_state!(t, "1", "2");

    dsp!(
        t,
        "fullscreen fullscreen unset layout_aware=false,class:cat"
    );
    layer_state!(t, "1", "0");
    Ok(())
}

// ---------------------------------------------------------------------------
// Scroll viewport tests
// ---------------------------------------------------------------------------

/// The x coordinate of window negative_scale_a, which follows the viewport.
fn view_x(t: &Test<'_>) -> Option<i64> {
    x_of(&t.request("clients"), "negative_scale_a")
}

fn negative_scale_gesture(t: &mut Test<'_>) -> TestResult {
    cfg(
        t,
        &[
            ("general:layout", "scrolling"),
            ("scrolling:follow_focus", "0"),
            ("gestures:scrolling:move_snap_to_grid", "false"),
            ("gestures:scrolling:move_snap_cursor", "false"),
        ],
    )?;

    // Move away from the tape boundary before testing the negative scale.
    for (fingers, scale) in [("6", "-2"), ("7", "2"), ("8", "-1"), ("9", "1")] {
        push_rule(
            t,
            "gestures",
            &[
                ("fingers", fingers),
                ("direction", "left"),
                ("action", "scroll_move"),
                ("scale", scale),
            ],
        )?;
    }

    let mut w = Windows::default();
    for class in [
        "negative_scale_a",
        "negative_scale_b",
        "negative_scale_c",
        "negative_scale_d",
    ] {
        w.spawn(t, class)?;
    }

    let Some(pos) = view_x(t) else {
        return Err(t.fail("could not read the position of negative_scale_a"));
    };

    probe!(t, "gesture left 7");
    let Some(pos_plus_2) = view_x(t) else {
        return Err(t.fail("could not read the position of negative_scale_a"));
    };

    // Test a negative delta when moving the viewport in scrolling via a
    // gesture.
    probe!(t, "gesture left 8");
    let Some(pos_plus_1) = view_x(t) else {
        return Err(t.fail("could not read the position of negative_scale_a"));
    };

    if pos_plus_1 <= pos_plus_2 {
        return Err(t.fail(format!(
            "Expected a negative gesture scale to move the scrolling view right, from x={pos_plus_2} to x={pos_plus_1}"
        )));
    }

    // Return to the same tape position before comparing scale -2.
    probe!(t, "gesture left 9");
    let Some(pos_plus_2_again) = view_x(t) else {
        return Err(t.fail("could not read the position of negative_scale_a"));
    };

    if pos_plus_2_again != pos_plus_2 {
        return Err(t.fail(format!(
            "Expected scale 1 to reset the scrolling view from x={pos_plus_1} to x={pos_plus_2}, got x={pos_plus_2_again}"
        )));
    }

    probe!(t, "gesture left 6");
    let Some(pos_again) = view_x(t) else {
        return Err(t.fail("could not read the position of negative_scale_a"));
    };

    if pos_again != pos {
        return Err(t.fail(format!(
            "Expected scale -2 to return the scrolling view from x={pos_plus_2} to x={pos}, got x={pos_again}"
        )));
    }
    Ok(())
}
