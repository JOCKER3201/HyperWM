// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scrolling layout acceptance tests, second half: where the scrolling view
//! (the tape's viewport) moves and where it must stay, plus the layout
//! messages `inhibit_scroll`, `fit_into_view` and `fit expand`, mouse clicks
//! on the tape and focus selection across several monitors.
//!
//! Every test runs in a fresh configuration (the base configuration with the
//! scrolling layout selected by the test itself). Windows come from the test
//! window client, which stays alive for as long as the `Client` handle is kept
//! in the test, so every test holds its handles in a local vector.
//!
//! Positions are read from the `at:` and `size:` lines of the `activewindow`
//! reply. A window of the scrolling tape that is hidden to the left of the
//! viewport has a negative x position.

use hyperwm_acceptance::{
    Abort, Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_contains,
    require_contains, require_ne, require_ok,
};

/// The mouse button code of the left button (BTN_LEFT).
const BUTTON_LEFT: u32 = 272;

/// The suite: one fresh compositor with the base configuration.
pub fn suite() -> Suite {
    Suite {
        name: "scrolling_b",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "view_behaviour_dispatch_focus_window_follow_focus_false",
                view_behaviour_dispatch_focus_window_follow_focus_false,
            ),
            TestCase::new(
                "view_behaviour_dispatch_focus_window_follow_focus_true",
                view_behaviour_dispatch_focus_window_follow_focus_true,
            ),
            TestCase::new(
                "view_behaviour_focus_fallback",
                view_behaviour_focus_fallback,
            ),
            TestCase::new(
                "view_behaviour_focus_fallback_with_groups",
                view_behaviour_focus_fallback_with_groups,
            ),
            TestCase::new(
                "view_behaviour_workspace_change",
                view_behaviour_workspace_change,
            ),
            TestCase::new(
                "view_behaviour_special_workspace_change",
                view_behaviour_special_workspace_change,
            ),
            TestCase::new(
                "view_behaviour_special_to_special_workspace_change",
                view_behaviour_special_to_special_workspace_change,
            ),
            TestCase::new(
                "view_behaviour_close_window_in_group",
                view_behaviour_close_window_in_group,
            ),
            TestCase::new(
                "view_behaviour_move_window_into_group_follow_focus_false",
                view_behaviour_move_window_into_group_follow_focus_false,
            ),
            TestCase::new(
                "view_behaviour_move_window_into_group_follow_focus_true",
                view_behaviour_move_window_into_group_follow_focus_true,
            ),
            TestCase::new("view_behaviour_new_layer", view_behaviour_new_layer),
            TestCase::new(
                "view_behaviour_move_focus_follow_focus_false",
                view_behaviour_move_focus_follow_focus_false,
            ),
            TestCase::new(
                "view_behaviour_move_focus_follow_focus_true",
                view_behaviour_move_focus_follow_focus_true,
            ),
            TestCase::new(
                "view_behaviour_move_focus_in_group_follow_focus_false",
                view_behaviour_move_focus_in_group_follow_focus_false,
            ),
            TestCase::new(
                "view_behaviour_move_focus_in_group_follow_focus_true",
                view_behaviour_move_focus_in_group_follow_focus_true,
            ),
            TestCase::new(
                "view_behaviour_scheduled_prop_refresh",
                view_behaviour_scheduled_prop_refresh,
            ),
            TestCase::new("scroll_inhibitor", scroll_inhibitor),
            TestCase::new("layoutmsg_fit_into_view", layoutmsg_fit_into_view),
            TestCase::new("layout_rule_expand", layout_rule_expand),
            TestCase::new("tape_on_click_out_of_window", tape_on_click_out_of_window)
                .needs(Need::Probe),
            TestCase::new("tape_with_mouse_click", tape_with_mouse_click).needs(Need::Probe),
            TestCase::new(
                "follow_focus_boolean_is_refused_and_the_integer_stays",
                follow_focus_boolean_is_refused_and_the_integer_stays,
            )
            .needs(Need::Probe),
            TestCase::new(
                "tape_with_mouse_click_up_down",
                tape_with_mouse_click_up_down,
            )
            .needs(Need::Probe),
            TestCase::new("proper_focus_behaviour", proper_focus_behaviour),
        ],
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Where a window's x position must be for the test to hold.
#[derive(Clone, Copy)]
enum XBound {
    /// Hidden to the left of the viewport (x < 0).
    Negative,
    /// Not pushed to the right of the viewport's left edge (x <= 0).
    NotPositive,
    /// Inside the viewport (x >= 0).
    NotNegative,
}

impl XBound {
    fn holds(self, x: i64) -> bool {
        match self {
            XBound::Negative => x < 0,
            XBound::NotPositive => x <= 0,
            XBound::NotNegative => x >= 0,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            XBound::Negative => "< 0",
            XBound::NotPositive => "<= 0",
            XBound::NotNegative => ">= 0",
        }
    }
}

/// The value of the line `<name>: <value>` of a request reply.
fn attribute(reply: &str, name: &str) -> Option<String> {
    let key = format!("{name}: ");
    reply
        .lines()
        .find_map(|line| line.trim_start().strip_prefix(key.as_str()))
        .map(|value| value.trim_end().to_string())
}

/// The first number of a `a,b` attribute (the x position or the width).
fn first_number(attribute: &str) -> Option<i64> {
    attribute.split(',').next()?.trim().parse().ok()
}

/// The x position of the focused window.
fn active_x(t: &mut Test) -> Result<i64, Abort> {
    let reply = t.request("activewindow");
    match attribute(&reply, "at").as_deref().and_then(first_number) {
        Some(x) => Ok(x),
        None => Err(t.fail(format!(
            "the active window reply has no usable position: {reply}"
        ))),
    }
}

/// The width of the focused window.
fn active_width(t: &mut Test) -> Result<i64, Abort> {
    let reply = t.request("activewindow");
    match attribute(&reply, "size").as_deref().and_then(first_number) {
        Some(width) => Ok(width),
        None => Err(t.fail(format!(
            "the active window reply has no usable size: {reply}"
        ))),
    }
}

/// Fails unless the focused window (named `what` in the message) has its x
/// position inside `bound`.
fn require_active_x(t: &mut Test, what: &str, bound: XBound) -> TestResult {
    let x = active_x(t)?;
    if bound.holds(x) {
        return Ok(());
    }
    Err(t.fail(format!(
        "expected the x position of the window {what} to be {}, got {x}",
        bound.describe()
    )))
}

/// Runs a dispatcher and requires the reply `ok`.
fn dispatch_ok(t: &mut Test, argument: &str) -> TestResult {
    let reply = t.dispatch(argument);
    require_ok!(t, reply);
    Ok(())
}

/// Runs a probe command and requires the reply `ok`.
fn probe_ok(t: &mut Test, argument: &str) -> TestResult {
    let reply = t.probe(argument);
    require_ok!(t, reply);
    Ok(())
}

/// Runs a request and requires the reply `ok`.
fn request_ok(t: &mut Test, request: &str) -> TestResult {
    let reply = t.request(request);
    require_ok!(t, reply);
    Ok(())
}

/// Sets classic options and applies them. Each entry is (option, value).
fn configure(t: &mut Test, options: &[(&str, &str)]) -> TestResult {
    for (option, value) in options {
        if let Err(error) = t.config().set(option, value) {
            return Err(t.fail(format!("setting {option} = {value} failed: {error}")));
        }
    }
    if let Err(error) = t.config().apply() {
        return Err(t.fail(format!("applying the configuration failed: {error}")));
    }
    Ok(())
}

/// Selects the scrolling layout.
fn use_scrolling(t: &mut Test) -> TestResult {
    configure(t, &[("general:layout", "scrolling")])
}

/// Opens a test window and keeps its client alive in `keep`.
fn spawn_window(t: &mut Test, keep: &mut Vec<Client>, class: &str) -> TestResult {
    match t.spawn_window(class, &[]) {
        Some(client) => {
            keep.push(client);
            Ok(())
        }
        None => Err(t.fail(format!("could not spawn a window with class: {class}"))),
    }
}

/// Opens a test layer surface and keeps its client alive in `keep`.
fn spawn_layer(t: &mut Test, keep: &mut Vec<Client>, namespace: &str) -> TestResult {
    match t.spawn_layer(namespace, &[]) {
        Some(client) => {
            keep.push(client);
            Ok(())
        }
        None => Err(t.fail(format!(
            "could not spawn a layer surface with namespace: {namespace}"
        ))),
    }
}

/// Waits until exactly `count` windows are mapped.
fn require_windows(t: &mut Test, count: usize) -> TestResult {
    if t.wait_until_windows(count) {
        return Ok(());
    }
    let actual = t.window_count();
    Err(t.fail(format!(
        "the window count did not become {count} (it is {actual})"
    )))
}

/// Kills every window and drops the clients that owned them.
fn kill_windows(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    if !t.kill_all_windows() {
        return Err(t.fail("could not kill all windows"));
    }
    keep.clear();
    require_windows(t, 0)
}

// ---------------------------------------------------------------------------
// Focus dispatchers and the view
// ---------------------------------------------------------------------------

/// focuswindow does not move the scrolling view when follow_focus is 0.
fn view_behaviour_dispatch_focus_window_follow_focus_false(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;
    dispatch_ok(t, "focuswindow class:a")?;

    // The view stayed on b, so a is to the left of the viewport.
    require_active_x(t, "a", XBound::Negative)
}

/// focuswindow moves the scrolling view when follow_focus is 1.
fn view_behaviour_dispatch_focus_window_follow_focus_true(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;
    dispatch_ok(t, "focuswindow class:a")?;

    // The view followed the focus, so a is inside the viewport.
    require_active_x(t, "a", XBound::NotNegative)
}

/// Focus falling back from a killed floating window to a tiled window does
/// not move the scrolling view, whatever follow_focus is.
fn view_behaviour_focus_fallback(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;
    spawn_window(t, &mut keep, "c")?;

    // c floats; the view has shifted to fit b.
    dispatch_ok(t, "setfloating class:c")?;

    // Establish the focus history.
    dispatch_ok(t, "focuswindow class:c")?;
    dispatch_ok(t, "focuswindow class:a")?;
    dispatch_ok(t, "focuswindow class:c")?;

    // Kill the floating window: focus falls back to the tiled window a.
    dispatch_ok(t, "killwindow class:c")?;
    require_windows(t, 2)?;

    require_active_x(t, "a", XBound::Negative)
}

/// Same as the focus fallback test, with the tiled window a being a group.
fn view_behaviour_focus_fallback_with_groups(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    // To set up the windows without view shifts, and so that only a is grouped.
    configure(
        t,
        &[
            ("scrolling:follow_focus", "0"),
            ("group:auto_group", "false"),
        ],
    )?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;

    // A group of one window is enough for this test.
    dispatch_ok(t, "togglegroup class:a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;

    spawn_window(t, &mut keep, "b")?;
    spawn_window(t, &mut keep, "c")?;

    // c floats; the view has shifted to fit b.
    dispatch_ok(t, "setfloating class:c")?;

    dispatch_ok(t, "focuswindow class:c")?;
    dispatch_ok(t, "focuswindow class:a")?;
    dispatch_ok(t, "focuswindow class:c")?;

    dispatch_ok(t, "killwindow class:c")?;
    require_windows(t, 2)?;

    require_active_x(t, "a", XBound::Negative)
}

/// Changing to a scrolling workspace does not pull its focused window into
/// view, whatever follow_focus is.
fn view_behaviour_workspace_change(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    // No view shifts while the windows are set up.
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    dispatch_ok(t, "workspace 1")?;

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    // Does not move the view with follow_focus 0.
    dispatch_ok(t, "focuswindow class:a")?;

    // Away to workspace 2 and back.
    dispatch_ok(t, "workspace 2")?;
    dispatch_ok(t, "workspace 1")?;

    // The view did not move: a is still to the left of the viewport.
    require_active_x(t, "a", XBound::NotPositive)
}

/// Changing from a normal workspace to a special scrolling workspace does not
/// pull its focused window into view, whatever follow_focus is.
fn view_behaviour_special_workspace_change(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    // The test runs in this special workspace.
    dispatch_ok(t, "togglespecialworkspace scroll_S")?;

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    // Does not move the view with follow_focus 0.
    dispatch_ok(t, "focuswindow class:a")?;

    // Away to workspace 2 and back to the special workspace.
    dispatch_ok(t, "workspace 2")?;
    dispatch_ok(t, "togglespecialworkspace scroll_S")?;

    // Focus again, which does not move the view with follow_focus 0.
    dispatch_ok(t, "focuswindow class:a")?;

    require_active_x(t, "a", XBound::NotPositive)
}

/// Changing between two special scrolling workspaces does not pull the focused
/// window into view either.
fn view_behaviour_special_to_special_workspace_change(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    dispatch_ok(t, "togglespecialworkspace scroll_S")?;

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    dispatch_ok(t, "focuswindow class:a")?;

    // To the special workspace scroll_F and back to scroll_S.
    dispatch_ok(t, "togglespecialworkspace scroll_F")?;
    dispatch_ok(t, "togglespecialworkspace scroll_S")?;

    dispatch_ok(t, "focuswindow class:a")?;

    require_active_x(t, "a", XBound::NotPositive)
}

// ---------------------------------------------------------------------------
// Groups and the view
// ---------------------------------------------------------------------------

/// Closing a window inside a group of several windows does not shift the view
/// to the group, whatever follow_focus is.
fn view_behaviour_close_window_in_group(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    // No view shifts while setting up; two windows are grouped, the third not.
    configure(
        t,
        &[
            ("scrolling:follow_focus", "0"),
            ("group:auto_group", "false"),
        ],
    )?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    dispatch_ok(t, "togglegroup class:a")?;

    spawn_window(t, &mut keep, "b")?;
    dispatch_ok(t, "moveintogroup l")?;

    spawn_window(t, &mut keep, "c")?;

    // Focus the group; this does not move the view with follow_focus 0.
    dispatch_ok(t, "focuswindow class:b")?;

    // Killing b must not change the position of the group.
    dispatch_ok(t, "killwindow class:b")?;
    require_windows(t, 2)?;

    require_active_x(t, "a", XBound::NotPositive)
}

/// Moving a window into a group does not move the view when follow_focus is 0.
fn view_behaviour_move_window_into_group_follow_focus_false(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(
        t,
        &[
            ("scrolling:follow_focus", "0"),
            ("group:auto_group", "false"),
        ],
    )?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    dispatch_ok(t, "togglegroup class:a")?;

    spawn_window(t, &mut keep, "b")?;
    spawn_window(t, &mut keep, "c")?;

    dispatch_ok(t, "focuswindow class:b")?;

    // Into the group of a.
    dispatch_ok(t, "moveintogroup l")?;

    // b keeps the focus and, as the view did not move, is left of the viewport.
    require_active_x(t, "b", XBound::NotPositive)
}

/// Moving a window into a group moves the view to the group when follow_focus
/// is 1.
fn view_behaviour_move_window_into_group_follow_focus_true(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("group:auto_group", "false")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    dispatch_ok(t, "togglegroup class:a")?;

    spawn_window(t, &mut keep, "b")?;
    spawn_window(t, &mut keep, "c")?;

    dispatch_ok(t, "focuswindow class:b")?;
    dispatch_ok(t, "moveintogroup l")?;

    // b keeps the focus and the view moved to its group.
    require_active_x(t, "b", XBound::NotNegative)
}

/// A program that opens a layer surface does not move the view to the window
/// that was focused at that time, whatever follow_focus is.
fn view_behaviour_new_layer(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    // Does not move the view with follow_focus 0.
    dispatch_ok(t, "focuswindow class:a")?;

    spawn_layer(t, &mut keep, "myLayer")?;

    require_active_x(t, "a", XBound::NotPositive)
}

// ---------------------------------------------------------------------------
// Directional focus and the view
// ---------------------------------------------------------------------------

/// movefocus does not move the view when follow_focus is 0.
fn view_behaviour_move_focus_follow_focus_false(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    dispatch_ok(t, "movefocus l")?;

    require_active_x(t, "a", XBound::NotPositive)
}

/// movefocus moves the view when follow_focus is 1.
fn view_behaviour_move_focus_follow_focus_true(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    dispatch_ok(t, "movefocus l")?;

    require_active_x(t, "a", XBound::NotNegative)
}

/// Sets up the group tests: a is a group, b joins it, c is a separate column,
/// and focus is on b. Focus then moves from b to a within the group.
fn grouped_move_focus_scenario(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    spawn_window(t, keep, "a")?;

    dispatch_ok(t, "togglegroup class:a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;

    spawn_window(t, keep, "b")?;
    spawn_window(t, keep, "c")?;

    dispatch_ok(t, "focuswindow class:b")?;

    // Into the group of a.
    dispatch_ok(t, "moveintogroup l")?;

    // From b to a, both in the group.
    dispatch_ok(t, "movefocus l")
}

/// movefocus between the members of a group does not move the view when
/// follow_focus is 0.
fn view_behaviour_move_focus_in_group_follow_focus_false(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    // movefocus has to cycle through the tabs of a group first.
    configure(
        t,
        &[
            ("binds:movefocus_cycles_groupfirst", "true"),
            ("group:auto_group", "false"),
            ("scrolling:follow_focus", "0"),
        ],
    )?;
    let mut keep = Vec::new();

    grouped_move_focus_scenario(t, &mut keep)?;

    require_active_x(t, "a", XBound::NotPositive)
}

/// movefocus between the members of a group moves the view when follow_focus
/// is 1.
fn view_behaviour_move_focus_in_group_follow_focus_true(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(
        t,
        &[
            ("binds:movefocus_cycles_groupfirst", "true"),
            ("group:auto_group", "false"),
        ],
    )?;
    let mut keep = Vec::new();

    grouped_move_focus_scenario(t, &mut keep)?;

    require_active_x(t, "a", XBound::NotNegative)
}

// ---------------------------------------------------------------------------
// Inhibiting the tape and fitting columns
// ---------------------------------------------------------------------------

/// A configuration change that refreshes window properties while the tape is
/// inhibited does not move the viewport.
///
/// The properties of a window are refreshed on a deferred event of the
/// compositor. When the probe offers the request `refresh_properties_now`
/// (it runs the pending refresh at once, like an immediate flush of the
/// scheduled refresh), the test requests it inside the inhibited section.
/// Without that request the test lets the compositor handle its own requests
/// (`apply()` and the following `sync`), which also runs the refresh before
/// the inhibition is lifted. Either way the refresh is observed through the
/// window's new size while the tape is still inhibited.
fn view_behaviour_scheduled_prop_refresh(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    // follow_focus is 0: the viewport does not move.
    dispatch_ok(t, "focuswindow class:a")?;

    let workspace = t.request_json("activeworkspace");
    let name = match workspace.get("name").and_then(|name| name.as_str()) {
        Some(name) => name.to_string(),
        None => {
            return Err(t.fail(format!(
                "the active workspace reply has no name: {workspace}"
            )));
        }
    };

    // Adding a workspace rule refreshes the properties of the workspace's
    // windows.
    let size_before = attribute(&t.request("activewindow"), "size").unwrap_or_default();
    dispatch_ok(t, "layoutmsg inhibit_scroll true")?;
    if let Err(error) = t.config().push_list(
        "workspace-rules",
        &[("workspace", name.as_str()), ("gaps_in", "0")],
    ) {
        return Err(t.fail(format!("adding the workspace rule failed: {error}")));
    }
    if let Err(error) = t.config().apply() {
        return Err(t.fail(format!("applying the configuration failed: {error}")));
    }

    // Run the scheduled refresh now, inside the inhibited section, when the
    // probe can do it; a probe without the request leaves it to the sync.
    let flushed = t.probe("refresh_properties_now");
    if flushed.as_str() == "ok" {
        t.log("scheduled property refresh executed through the probe");
    } else if flushed.starts_with("unknown probe command") {
        t.log("probe has no refresh_properties_now: the refresh runs on the event loop");
    } else {
        return Err(t.fail(format!("refresh_properties_now failed: {flushed}")));
    }
    t.sync(3);

    // The refresh has run by now, still inside the inhibited section: the
    // rule removed the inner gaps, which widens the window.
    let size_during = attribute(&t.request("activewindow"), "size").unwrap_or_default();
    require_ne!(t, size_during.as_str(), size_before.as_str());
    dispatch_ok(t, "layoutmsg inhibit_scroll false")?;

    // The workspace rule is set.
    let rules = t.request("workspacerules");
    require_contains!(t, rules.as_str(), "gapsIn: 0 0 0 0");

    // The viewport did not move: the left corner of a is left of the viewport.
    require_active_x(t, "a", XBound::NotPositive)
}

/// The scroll inhibitor keeps the view in place while focus changes.
fn scroll_inhibitor(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;
    // The focus is on b.

    dispatch_ok(t, "layoutmsg inhibit_scroll 1")?;

    // Without the inhibitor this would move the view regardless of follow_focus.
    dispatch_ok(t, "layoutmsg focus l")?;

    // The focus moves anyway (the inhibitor only keeps the view in place), so
    // it is on a now, and a is still to the left of the viewport.
    require_active_x(t, "a", XBound::Negative)
}

/// `layoutmsg fit_into_view` brings the focused column completely into view.
fn layoutmsg_fit_into_view(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(t, &[("scrolling:follow_focus", "0")])?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "b")?;

    // The column of a is off screen to the left.
    dispatch_ok(t, "focuswindow class:a")?;

    dispatch_ok(t, "layoutmsg fit_into_view")?;

    // a is at the corner of the screen plus the gaps and the border.
    let reply = t.request("activewindow");
    let position = attribute(&reply, "at").unwrap_or_default();
    require_contains!(t, position.as_str(), "27,22");
    Ok(())
}

/// `layoutmsg fit expand` widens the focused column over the free space
/// between its neighbours.
fn layout_rule_expand(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(
        t,
        &[
            ("general:gaps_in", "0"),
            ("general:border_size", "0"),
            ("general:gaps_out", "0"),
            ("scrolling:column_width", "0.5"),
            ("scrolling:fullscreen_on_one_column", "true"),
        ],
    )?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "a")?;

    // With one column the window takes the whole width.
    let single_width = active_width(t)?;

    spawn_window(t, &mut keep, "b")?;
    spawn_window(t, &mut keep, "c")?;

    dispatch_ok(t, "resizewindowpixel exact 100 500,class:a")?;
    dispatch_ok(t, "resizewindowpixel exact 100 500,class:c")?;

    dispatch_ok(t, "focuswindow class:b")?;

    dispatch_ok(t, "layoutmsg fit expand")?;

    let width_after = active_width(t)?;
    if width_after < single_width - 200 {
        return Err(t.fail(format!(
            "expected the width of window b to take up all remaining space {}, got {width_after}",
            single_width - 200
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Mouse clicks on the tape
// ---------------------------------------------------------------------------

/// A click in the gap beside a window, in the direction of a hidden window,
/// does not move the tape.
fn tape_on_click_out_of_window(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(
        t,
        &[
            ("general:gaps_out", "100"),
            ("scrolling:follow_min_visible", "1.0"),
            ("scrolling:column_width", "0.6"),
            ("input:follow_mouse", "1"),
        ],
    )?;
    let mut keep = Vec::new();

    // A is at a negative x position.
    spawn_window(t, &mut keep, "A")?;
    spawn_window(t, &mut keep, "B")?;

    // Soft focus on A, then the cursor into the gap zone.
    probe_ok(t, "window_soft_focus A")?;
    dispatch_ok(t, "movecursor 0 20")?;

    probe_ok(t, &format!("click {BUTTON_LEFT} 1"))?;
    probe_ok(t, &format!("click {BUTTON_LEFT} 0"))?;

    let active = t.request("activewindow");
    require_contains!(t, active.as_str(), "class: A");

    require_active_x(t, "A", XBound::Negative)
}

/// Sets up the click tests: A at 0.8 width and B right of it, focus moved
/// back to A with the view on A.
///
/// The tape reads [A (0.8) | (0.2) ] B (0.3).
fn click_environment(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    spawn_window(t, keep, "A")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, keep, "B")?;
    dispatch_ok(t, "layoutmsg focus l")
}

/// One round of the click tests: the focus moves to B under the cursor
/// without moving the viewport, then a full click moves the viewport to B when
/// `click_moves_viewport` is set and leaves it alone otherwise.
fn click_round(t: &mut Test, click_moves_viewport: bool) -> TestResult {
    {
        let active = t.request("activewindow");
        check_contains!(t, active.as_str(), "class: A");
        check_contains!(t, active.as_str(), "at: 27,22");
    }

    // Focus moves, the viewport does not.
    dispatch_ok(t, "movecursor 1600 540")?;
    probe_ok(t, "window_soft_focus B")?;
    {
        let active = t.request("activewindow");
        check_contains!(t, active.as_str(), "class: B");
        check_contains!(t, active.as_str(), "at: 1531,22");
    }

    // A full click.
    probe_ok(t, &format!("click {BUTTON_LEFT} 1"))?;
    probe_ok(t, &format!("click {BUTTON_LEFT} 0"))?;
    {
        let active = t.request("activewindow");
        check_contains!(t, active.as_str(), "class: B");
        let expected = if click_moves_viewport {
            "at: 967,22"
        } else {
            "at: 1531,22"
        };
        check_contains!(t, active.as_str(), expected);
    }
    Ok(())
}

/// follow_focus 1: a full click moves the viewport; follow_focus 2: it does
/// not.
fn tape_with_mouse_click(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    let mut keep = Vec::new();

    // A click moves the viewport.
    configure(t, &[("scrolling:follow_focus", "1")])?;
    click_environment(t, &mut keep)?;
    click_round(t, true)?;

    kill_windows(t, &mut keep)?;

    // A click is not special.
    configure(t, &[("scrolling:follow_focus", "2")])?;
    click_environment(t, &mut keep)?;
    click_round(t, false)
}

/// A boolean written for the integer option `scrolling.follow_focus` (the
/// form the option had before it became an integer, which an old dconf
/// database could still hold under the integer key) is refused: SPEC 3.2 skips
/// only that key and reports `file:line: error setting ...`, so the value the
/// file gave before stays, and the viewport behaves exactly like it did.
///
/// The classic form of the harness converts a value by the option's type, so
/// the boolean is written as a Lua statement of its own. The option is first
/// set to 2 (a click does not move the viewport; the clicks are checked there)
/// and then the boolean follows: a compositor that took the boolean as 1
/// would report the option as 1 (and move the viewport on a click). The
/// clicks are not repeated after the boolean: the reported error shows the
/// error bar, which moves every window down.
fn follow_focus_boolean_is_refused_and_the_integer_stays(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    let mut keep = Vec::new();

    // follow_focus = 1: a click moves the viewport.
    configure(t, &[("scrolling:follow_focus", "1")])?;
    click_environment(t, &mut keep)?;
    click_round(t, true)?;

    kill_windows(t, &mut keep)?;

    // follow_focus = 2: a click is not special.
    configure(t, &[("scrolling:follow_focus", "2")])?;
    click_environment(t, &mut keep)?;
    click_round(t, false)?;

    kill_windows(t, &mut keep)?;

    // The boolean is refused with an error that names the option, and the
    // value 2 stays.
    if let Err(error) = t
        .config()
        .add_lua("hyperwm.config{ scrolling = { follow_focus = true } }")
    {
        return Err(t.fail(format!(
            "writing a boolean to scrolling.follow_focus failed: {error}"
        )));
    }
    if let Err(error) = t.config().apply() {
        return Err(t.fail(format!("applying the configuration failed: {error}")));
    }
    let errors = t.request("configerrors");
    check_contains!(t, errors.as_str(), "error setting 'scrolling.follow_focus'");
    check_contains!(t, errors.as_str(), "not an integer");
    let option = t.request("getoption scrolling:follow_focus");
    check_contains!(t, option.as_str(), "int: 2");
    Ok(())
}

/// With follow_focus 1 and follow_mouse 2, pressing the button moves the focus
/// but not the viewport; releasing it moves the viewport.
fn tape_with_mouse_click_up_down(t: &mut Test) -> TestResult {
    use_scrolling(t)?;
    configure(
        t,
        &[("scrolling:follow_focus", "1"), ("input:follow_mouse", "2")],
    )?;
    let mut keep = Vec::new();

    spawn_window(t, &mut keep, "wee")?;
    dispatch_ok(t, "layoutmsg colresize 0.8")?;
    spawn_window(t, &mut keep, "woo")?;

    // The cursor over wee.
    dispatch_ok(t, "movecursor 100 100")?;

    {
        // The focus did not move (follow_mouse 2 needs a click).
        let active = t.request("activewindow");
        require_contains!(t, active.as_str(), "class: woo");

        // The viewport did not move: woo is still in view.
        require_active_x(t, "woo", XBound::NotNegative)?;
    }

    dispatch_ok(t, "movecursor 100 100")?;
    probe_ok(t, &format!("click {BUTTON_LEFT} 1"))?;

    {
        // The focus moved to wee on the button press.
        let active = t.request("activewindow");
        require_contains!(t, active.as_str(), "class: wee");

        // The viewport did not move: wee is still hidden on the left.
        require_active_x(t, "wee", XBound::Negative)?;
    }

    dispatch_ok(t, "movecursor 100 100")?;
    probe_ok(t, &format!("click {BUTTON_LEFT} 0"))?;

    {
        let active = t.request("activewindow");
        require_contains!(t, active.as_str(), "class: wee");

        // The viewport moved: wee is in view now. Together with the previous
        // block this shows that only the full click moves the viewport.
        require_active_x(t, "wee", XBound::NotNegative)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Focus across monitors
// ---------------------------------------------------------------------------

/// The monitor that this test adds next to the instance's own output.
const EXTRA_OUTPUT: &str = "HEADLESS-3";

/// The focus walk of the monitor test: windows on two monitors, then
/// directional and monitor focus changes with the expected class after each
/// step.
fn focus_walk(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    dispatch_ok(t, "focusmonitor HEADLESS-2")?;

    spawn_window(t, keep, "a")?;
    require_windows(t, 1)?;

    dispatch_ok(t, &format!("focusmonitor {EXTRA_OUTPUT}"))?;

    spawn_window(t, keep, "b")?;
    dispatch_ok(t, "focuswindow class:b")?;
    spawn_window(t, keep, "c")?;
    dispatch_ok(t, "focuswindow class:c")?;
    spawn_window(t, keep, "d")?;
    dispatch_ok(t, "focuswindow class:d")?;

    require_windows(t, 4)?;

    let expect_active = |t: &mut Test, class: &str| {
        let active = t.request("activewindow");
        check_contains!(t, active.as_str(), &format!("class: {class}"));
    };

    expect_active(t, "d");

    for (direction, class) in [
        ("l", "c"),
        ("l", "b"),
        ("l", "a"),
        ("r", "b"),
        ("r", "c"),
        ("r", "d"),
        ("l", "c"),
    ] {
        dispatch_ok(t, &format!("movefocus {direction}"))?;
        expect_active(t, class);
    }

    // Now the monitors hold
    //   HEADLESS-2: a
    //   HEADLESS-3: b | c d |   (b is off screen)

    dispatch_ok(t, "focusmonitor HEADLESS-2")?;
    expect_active(t, "a");

    dispatch_ok(t, &format!("focusmonitor {EXTRA_OUTPUT}"))?;
    expect_active(t, "c");

    // The history says a is more recent than b, but moving left must still
    // focus b.
    dispatch_ok(t, "movefocus l")?;
    expect_active(t, "b");

    if !t.kill_all_windows() {
        return Err(t.fail("could not kill all windows"));
    }
    keep.clear();
    require_windows(t, 0)
}

/// Focus history does not override the workspace preference when moving focus
/// in a direction, with both focus_preferred_method values.
fn proper_focus_behaviour(t: &mut Test) -> TestResult {
    use_scrolling(t)?;

    if t.request("monitors all").contains(EXTRA_OUTPUT) {
        request_ok(t, &format!("output remove {EXTRA_OUTPUT}"))?;
    }
    request_ok(t, &format!("output create headless {EXTRA_OUTPUT}"))?;

    let result = proper_focus_behaviour_on_two_monitors(t);

    // The extra output goes away whatever happened.
    if t.request("monitors all").contains(EXTRA_OUTPUT) {
        let reply = t.request(&format!("output remove {EXTRA_OUTPUT}"));
        if reply != "ok" {
            t.log(format!("removing {EXTRA_OUTPUT} answered: {reply}"));
        }
    }
    result
}

fn proper_focus_behaviour_on_two_monitors(t: &mut Test) -> TestResult {
    let mut keep = Vec::new();

    // History mode, the default.
    configure(t, &[("binds:focus_preferred_method", "0")])?;
    focus_walk(t, &mut keep)?;

    // Length mode.
    configure(t, &[("binds:focus_preferred_method", "1")])?;
    focus_walk(t, &mut keep)
}
