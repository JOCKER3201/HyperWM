// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Native pointer constraints (`zwp_pointer_constraints_v1`): locks and
//! confinements on a root surface and on a subsurface, persistent and
//! one-shot, across workspace switches, pinning and window rules.
//!
//! The client reports its view of the world with a `report` command: a line
//! of `key=value` fields (counters of constraint and enter/leave events, the
//! surfaces holding pointer and keyboard focus, motion statistics).

use std::time::{Duration, Instant};

use hyperwm_acceptance::{
    Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check, check_eq, require,
    require_eq, subtest, text,
};

use crate::support::{STEP, apply, command, dispatch_ok, set_options, start_client};

const CLIENT: &str = "hyperwm-test-pointer-constraints";
const CLASS: &str = "pointer-constraints";

pub fn suite() -> Suite {
    Suite {
        name: "pointer_constraints",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("native_pointer_constraints_persistent", persistent).needs(Need::Probe),
            TestCase::new("native_pointer_constraints_oneshot", oneshot).needs(Need::Probe),
            TestCase::new(
                "native_pointer_lock_overrides_confine_rule",
                lock_overrides_rule,
            )
            .needs(Need::Probe),
            TestCase::new("confine_rule_without_native_constraint", confine_rule_alone)
                .needs(Need::Probe),
        ],
    }
}

/// The integer value of `key=<n>` in a report, or -1 when absent.
fn count(report: &str, key: &str) -> i64 {
    let prefix = format!("{key}=");
    report
        .split_whitespace()
        .find_map(|field| field.strip_prefix(prefix.as_str()))
        .and_then(|value| value.parse().ok())
        .unwrap_or(-1)
}

/// Whether the report holds every one of `fields` as a whole `key=value` word.
fn matches(report: &str, fields: &[String]) -> bool {
    let words: Vec<&str> = report.split_whitespace().collect();
    fields.iter().all(|field| words.contains(&field.as_str()))
}

/// Polls `report` until it holds every one of `fields` (at most [`STEP`]) and
/// returns the last report.
fn wait_report(client: &mut Client, fields: &[String]) -> String {
    let deadline = Instant::now() + STEP;
    loop {
        let report = command(client, "report").unwrap_or_default();
        if matches(&report, fields) || Instant::now() >= deadline {
            return report;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn report(client: &mut Client) -> String {
    command(client, "report").unwrap_or_default()
}

fn words<const N: usize>(fields: [&str; N]) -> Vec<String> {
    fields.iter().map(|field| field.to_string()).collect()
}

fn move_cursor(t: &mut Test, x: i64, y: i64) -> TestResult {
    dispatch_ok(t, &format!("movecursor {x} {y}"))
}

/// One constraint lifecycle. Afterwards the instance is reset (windows
/// closed, configuration back to the base), so that the next lifecycle of the
/// same test starts clean.
fn lifecycle(t: &mut Test, kind: &str, target: &str, persistent: bool, rule: bool) -> TestResult {
    t.log(format!(
        "constraint lifecycle: {kind} on {target}, persistent={persistent}, rule={rule}"
    ));
    let result = lifecycle_inner(t, kind, target, persistent, rule);
    if let Err(error) = t.reset() {
        t.log(format!("cleanup after {kind}/{target} failed: {error}"));
    }
    result
}

fn lifecycle_inner(
    t: &mut Test,
    kind: &str,
    target: &str,
    persistent: bool,
    rule: bool,
) -> TestResult {
    set_options(
        t,
        &[
            ("input:follow_mouse", "1"),
            ("cursor:warp_on_change_workspace", "0"),
        ],
    )?;
    if let Err(error) = t.config().push_list(
        "window-rules",
        &[
            ("name", "constraint-rule"),
            ("match", "class=^pointer-constraints$"),
            ("float", "true"),
            ("size", "320 240"),
            ("confine_pointer", if rule { "true" } else { "false" }),
        ],
    ) {
        return Err(t.fail(format!("cannot add the window rule: {error}")));
    }
    apply(t)?;
    dispatch_ok(t, "focusmonitor HEADLESS-2")?;
    dispatch_ok(t, "workspace name:native_constraints")?;

    let mut client = start_client(t, CLIENT, true)?;
    let first = wait_report(&mut client, &words(["keyboard=root"]));
    require!(
        t,
        first.contains("keyboard=root"),
        "no keyboard focus: {first}"
    );
    let active_window = t.request("activewindow");
    require!(
        t,
        active_window.contains(&format!("class: {CLASS}\n")),
        "wrong active window: {active_window}"
    );

    let at = text::attribute(&active_window, "at");
    let Some((x, y)) = at
        .split_once(',')
        .and_then(|(x, y)| Some((x.trim().parse::<i64>().ok()?, y.trim().parse::<i64>().ok()?)))
    else {
        return Err(t.fail(format!("cannot parse the window position '{at}'")));
    };
    move_cursor(t, x + 20, y + 20)?;
    let before = wait_report(&mut client, &words(["pointer=root", "keyboard=root"]));
    require!(
        t,
        matches(
            &before,
            &words(["pointer=root", "keyboard=root", "active=0"])
        ),
        "unexpected initial state: {before}"
    );
    let keyboard_enters = count(&before, "keyboard_enters");
    let keyboard_leaves = count(&before, "keyboard_leaves");
    let target_enters = count(&before, &format!("{target}_enters"));
    let activated = if kind == "lock" { "locked" } else { "confined" };
    let deactivated = if kind == "lock" {
        "unlocked"
    } else {
        "unconfined"
    };
    let target_pointer = format!("pointer={target}");

    let lifetime = if persistent { "persistent" } else { "oneshot" };
    let reply = command(&mut client, &format!("{kind} {target} {lifetime}")).unwrap_or_default();
    require_eq!(t, reply, "ok");
    if target == "child" {
        let state = report(&mut client);
        require!(
            t,
            matches(
                &state,
                &words(["active=0", "pointer=root", "keyboard=root"])
            ),
            "constraint active too early: {state}"
        );
        // The constraint activates when the pointer enters the child, at its
        // local (20,20): inside the narrow confinement region.
        move_cursor(t, x + 100, y + 80)?;
    }
    let active = wait_report(
        &mut client,
        &[
            "active=1".to_string(),
            target_pointer.clone(),
            format!("{activated}=1"),
        ],
    );
    require!(
        t,
        matches(
            &active,
            &[
                "active=1".to_string(),
                target_pointer.clone(),
                "keyboard=root".to_string()
            ]
        ),
        "constraint did not activate: {active}"
    );
    check_eq!(t, count(&active, activated), 1);
    check_eq!(t, count(&active, deactivated), 0);
    check_eq!(t, count(&active, "keyboard_enters"), keyboard_enters);
    check_eq!(t, count(&active, "keyboard_leaves"), keyboard_leaves);
    check_eq!(
        t,
        count(&active, &format!("{target}_enters")),
        target_enters + i64::from(target == "child")
    );
    check!(
        t,
        matches(
            &active,
            &words(["locked_motions=0", "outside_motions=0", "bad_activations=0"])
        ),
        "bad motion counters: {active}"
    );
    if kind == "confine" {
        check!(
            t,
            count(&active, "confined_motions") > 0,
            "no confined motion: {active}"
        );
        // Once active, an attempted motion to the child-local (60,60) is clamped.
        move_cursor(t, x + 140, y + 120)?;
        let clamped = report(&mut client);
        check!(
            t,
            matches(
                &clamped,
                &words([
                    "active=1",
                    "pointer=child",
                    "keyboard=root",
                    "outside_motions=0",
                    "bad_activations=0"
                ])
            ),
            "unexpected clamped state: {clamped}"
        );
        check!(
            t,
            count(&clamped, "confined_motions") > count(&active, "confined_motions"),
            "no motion after the clamped move: {clamped}"
        );
        let motion_x = count(&clamped, "motion_x");
        let motion_y = count(&clamped, "motion_y");
        check!(
            t,
            (10..42).contains(&motion_x),
            "motion_x {motion_x} outside the region"
        );
        check!(
            t,
            (10..42).contains(&motion_y),
            "motion_y {motion_y} outside the region"
        );
    }

    // Refocusing the same window must neither churn the seat focus nor use up
    // a one-shot constraint.
    let reply = t.probe(&format!("window_soft_focus {CLASS}"));
    require_eq!(t, reply, "ok");
    let refocused = report(&mut client);
    check!(
        t,
        matches(
            &refocused,
            &[
                "active=1".to_string(),
                target_pointer.clone(),
                "keyboard=root".to_string(),
                "locked_motions=0".to_string(),
                "outside_motions=0".to_string(),
                "bad_activations=0".to_string(),
            ]
        ),
        "state changed on soft focus: {refocused}"
    );
    for field in [
        activated,
        deactivated,
        "root_enters",
        "child_enters",
        "keyboard_enters",
        "keyboard_leaves",
    ] {
        check_eq!(t, count(&refocused, field), count(&active, field));
    }

    if kind == "lock" {
        // Pinning and switching workspaces must not disturb a lock.
        dispatch_ok(t, &format!("pin enable,class:{CLASS}"))?;
        dispatch_ok(t, "workspace name:native_constraints_pinned")?;
        dispatch_ok(t, "workspace name:native_constraints")?;
        dispatch_ok(t, &format!("pin disable,class:{CLASS}"))?;
        let pinned = report(&mut client);
        check!(
            t,
            matches(
                &pinned,
                &[
                    "active=1".to_string(),
                    target_pointer.clone(),
                    "keyboard=root".to_string(),
                    "locked_motions=0".to_string(),
                ]
            ),
            "state changed by pinning: {pinned}"
        );
        for field in [
            activated,
            deactivated,
            "root_enters",
            "child_enters",
            "keyboard_enters",
            "keyboard_leaves",
        ] {
            check_eq!(t, count(&pinned, field), count(&active, field));
        }
    }

    if rule {
        // The rule confines the pointer to the window, but a native lock must
        // still pin the pointer inside that window.
        let locked_position = t.request("cursorpos");
        move_cursor(t, x + 40, y + 40)?;
        let position = t.request("cursorpos");
        check_eq!(t, position, locked_position);
        let state = report(&mut client);
        check!(
            t,
            matches(
                &state,
                &[
                    "active=1".to_string(),
                    "locked=1".to_string(),
                    target_pointer.clone(),
                    "keyboard=root".to_string(),
                ]
            ),
            "lock lost under the rule: {state}"
        );
    }

    // An empty workspace takes pointer and keyboard focus away: the
    // constraint is deactivated.
    dispatch_ok(t, "workspace name:native_constraints_empty")?;
    let windows = t.request("activeworkspace");
    require_eq!(t, text::attribute(&windows, "windows"), "0");
    let inactive = wait_report(
        &mut client,
        &[
            "active=0".to_string(),
            "pointer=none".to_string(),
            "keyboard=none".to_string(),
            format!("{deactivated}=1"),
        ],
    );
    require!(
        t,
        matches(
            &inactive,
            &words(["active=0", "pointer=none", "keyboard=none"])
        ),
        "constraint still active: {inactive}"
    );
    check_eq!(t, count(&inactive, activated), 1);
    check_eq!(t, count(&inactive, deactivated), 1);
    check_eq!(t, count(&inactive, "keyboard_leaves"), keyboard_leaves + 1);

    // Observe the restoration only: moving the pointer or refocusing the
    // window explicitly would hide a regression.
    dispatch_ok(t, "workspace name:native_constraints")?;
    let expected_active = i64::from(persistent);
    let restored = wait_report(
        &mut client,
        &[
            "keyboard=root".to_string(),
            target_pointer.clone(),
            format!("active={expected_active}"),
            format!("{activated}={}", if persistent { 2 } else { 1 }),
        ],
    );
    require!(
        t,
        matches(
            &restored,
            &["keyboard=root".to_string(), target_pointer.clone()]
        ),
        "focus not restored: {restored}"
    );
    check_eq!(t, count(&restored, "active"), expected_active);
    check_eq!(
        t,
        count(&restored, activated),
        if persistent { 2 } else { 1 }
    );
    check_eq!(t, count(&restored, deactivated), 1);
    check_eq!(
        t,
        count(&restored, &format!("{target}_enters")),
        count(&active, &format!("{target}_enters")) + 1
    );
    check_eq!(t, count(&restored, "keyboard_enters"), keyboard_enters + 1);
    check_eq!(t, count(&restored, "keyboard_leaves"), keyboard_leaves + 1);
    check!(
        t,
        matches(
            &restored,
            &words(["locked_motions=0", "outside_motions=0", "bad_activations=0"])
        ),
        "bad motion counters after restore: {restored}"
    );

    // Also catch a delayed reactivation of a spent one-shot constraint and
    // duplicate activation events of a persistent one.
    std::thread::sleep(Duration::from_millis(250));
    let settled = report(&mut client);
    check!(
        t,
        matches(
            &settled,
            &[
                target_pointer.clone(),
                "keyboard=root".to_string(),
                "locked_motions=0".to_string(),
                "outside_motions=0".to_string(),
                "bad_activations=0".to_string(),
            ]
        ),
        "state changed after settling: {settled}"
    );
    for field in [
        activated,
        deactivated,
        "active",
        "root_enters",
        "child_enters",
        "keyboard_enters",
        "keyboard_leaves",
    ] {
        check_eq!(t, count(&settled, field), count(&restored, field));
    }

    if rule {
        let reply = command(&mut client, "destroy").unwrap_or_default();
        require_eq!(t, reply, "ok");
        // Destroying the native lock must reveal the rule without a focus
        // cycle: motion inside the window is free, an attempted escape is
        // clamped to the window edge. A leftover lock fails the first check,
        // a missing rule the second.
        move_cursor(t, x + 40, y + 40)?;
        let freed = report(&mut client);
        check!(
            t,
            matches(
                &freed,
                &words([
                    "active=0",
                    "pointer=root",
                    "keyboard=root",
                    "motion_x=40",
                    "motion_y=40"
                ])
            ),
            "pointer not free after destroying the lock: {freed}"
        );
        check!(
            t,
            count(&freed, "motions") > count(&restored, "motions"),
            "no motion after destroying the lock: {freed}"
        );
        move_cursor(t, x + 400, y + 20)?;
        let fallback = report(&mut client);
        check!(
            t,
            matches(
                &fallback,
                &words([
                    "active=0",
                    "pointer=root",
                    "keyboard=root",
                    "motion_y=20",
                    "locked_motions=0",
                    "bad_activations=0"
                ])
            ),
            "rule did not confine the pointer: {fallback}"
        );
        check!(
            t,
            (319..=320).contains(&count(&fallback, "motion_x")),
            "motion_x not at the window edge: {fallback}"
        );
        if t.just_failed() {
            // Diagnostic only, logged for the failure analysis: does the rule
            // take hold after the window is refocused?
            move_cursor(t, x + 40, y + 40)?;
            let refocus = t.probe(&format!("window_soft_focus {CLASS}"));
            move_cursor(t, x + 400, y + 20)?;
            let after = report(&mut client);
            t.log(format!(
                "diagnostic: refocus answered '{refocus}'; after moving out again: {after}"
            ));
        }
        for field in [activated, deactivated, "keyboard_enters", "keyboard_leaves"] {
            check_eq!(t, count(&fallback, field), count(&restored, field));
        }
        check_eq!(
            t,
            count(&fallback, "root_enters"),
            count(&freed, "root_enters")
        );
        check_eq!(
            t,
            count(&fallback, "child_enters"),
            count(&freed, "child_enters")
        );
    }
    Ok(())
}

fn persistent(t: &mut Test) -> TestResult {
    subtest!(t, "lock_root", lifecycle(t, "lock", "root", true, false));
    subtest!(t, "lock_child", lifecycle(t, "lock", "child", true, false));
    subtest!(
        t,
        "confine_child",
        lifecycle(t, "confine", "child", true, false)
    );
    Ok(())
}

fn oneshot(t: &mut Test) -> TestResult {
    subtest!(t, "lock_child", lifecycle(t, "lock", "child", false, false));
    subtest!(
        t,
        "confine_child",
        lifecycle(t, "confine", "child", false, false)
    );
    Ok(())
}

/// A native lock under a `confine_pointer` rule, then the client destroys the
/// lock: the rule must take hold again without a focus cycle.
///
/// Known failure (suspected compositor bug, kept as a failing test on
/// purpose): the constraint controller refreshes while the destroyed lock is
/// still reachable from its surface and still active, so the rule is judged
/// shadowed by a native constraint and is not re-armed; nothing refreshes
/// afterwards. The failure log shows that a soft refocus of the window makes
/// the rule take hold (see the diagnostic line written by the lifecycle).
fn lock_overrides_rule(t: &mut Test) -> TestResult {
    subtest!(t, "lock_root", lifecycle(t, "lock", "root", true, true));
    subtest!(t, "lock_child", lifecycle(t, "lock", "child", true, true));
    Ok(())
}

/// The `confine_pointer` window rule on its own, without any native
/// constraint: motion inside the window is free, an attempt to leave it is
/// clamped to the window edge. This is the baseline for the tests above that
/// combine the rule with native constraints.
fn confine_rule_alone(t: &mut Test) -> TestResult {
    set_options(t, &[("input:follow_mouse", "1")])?;
    if let Err(error) = t.config().push_list(
        "window-rules",
        &[
            ("name", "constraint-rule"),
            ("match", "class=^pointer-constraints$"),
            ("float", "true"),
            ("size", "320 240"),
            ("confine_pointer", "true"),
        ],
    ) {
        return Err(t.fail(format!("cannot add the window rule: {error}")));
    }
    apply(t)?;
    dispatch_ok(t, "workspace name:rule_only")?;

    let mut client = start_client(t, CLIENT, true)?;
    let first = wait_report(&mut client, &words(["keyboard=root"]));
    require!(
        t,
        first.contains("keyboard=root"),
        "no keyboard focus: {first}"
    );
    let active_window = t.request("activewindow");
    let at = text::attribute(&active_window, "at");
    let Some((x, y)) = at
        .split_once(',')
        .and_then(|(x, y)| Some((x.trim().parse::<i64>().ok()?, y.trim().parse::<i64>().ok()?)))
    else {
        return Err(t.fail(format!("cannot parse the window position '{at}'")));
    };

    move_cursor(t, x + 40, y + 40)?;
    let inside = wait_report(
        &mut client,
        &words(["pointer=root", "motion_x=40", "motion_y=40"]),
    );
    require!(
        t,
        matches(
            &inside,
            &words(["pointer=root", "motion_x=40", "motion_y=40"])
        ),
        "the pointer did not move inside the window: {inside}"
    );

    move_cursor(t, x + 400, y + 20)?;
    let clamped = report(&mut client);
    check!(
        t,
        matches(&clamped, &words(["pointer=root", "motion_y=20"]))
            && (319..=320).contains(&count(&clamped, "motion_x")),
        "the rule did not clamp the pointer to the window edge: {clamped}"
    );
    Ok(())
}
