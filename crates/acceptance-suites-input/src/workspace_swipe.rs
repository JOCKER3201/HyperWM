// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Workspace swipe: the swipe preview, commit and rollback paths, driven by
//! the probe's synthetic trackpad and touch events, with the workspace state
//! read back through the probe's `workspace_snapshot` command.
//!
//! Each scenario runs against a fixture the probe builds: three numbered
//! workspaces (9901, 9902, 9903) in place of the neighbours of the origin, or
//! the relative selectors `r-1`, `r+0` and a named workspace when the
//! scenario uses relative workspace bounds. A scenario is a closure that
//! returns the first failing assertion as an error, the way a script aborts
//! on its first failed assertion.

use std::time::Duration;

use hyperwm_acceptance::{Instance, InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::*;

/// Name of the wrapping workspace the fixture creates in bounds mode.
const WRAP_NAME: &str = "acceptance-swipe-wrap";
/// The two outputs of the multi-output scenarios.
const OUT_A: &str = "TEST-SWIPE-A";
const OUT_B: &str = "TEST-SWIPE-B";
/// The snapshot fields that must not change on a workspace a swipe left alone.
const BASELINE_KEYS: [&str; 12] = [
    "exists",
    "address",
    "alpha",
    "alpha_goal",
    "offset_x",
    "offset_y",
    "offset_goal_x",
    "offset_goal_y",
    "forced",
    "mapped",
    "active",
    "monitor",
];

/// The suite `workspace_swipe`.
pub fn suite() -> Suite {
    let long = Duration::from_secs(180);
    Suite {
        name: "workspace_swipe",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("workspace_swipe_reversal_cleanup", reversal_cleanup).needs(Need::Probe),
            TestCase::new(
                "workspace_swipe_missing_neighbor_cleanup",
                missing_neighbor_cleanup,
            )
            .needs(Need::Probe)
            .timeout(long),
            TestCase::new("workspace_swipe_cancel_cleanup", cancel_cleanup).needs(Need::Probe),
            TestCase::new(
                "workspace_swipe_invalid_update_cleanup",
                invalid_update_cleanup,
            )
            .needs(Need::Probe),
            TestCase::new("workspace_swipe_invalid_end_cleanup", invalid_end_cleanup)
                .needs(Need::Probe),
            TestCase::new("workspace_swipe_preexisting_force", preexisting_force)
                .needs(Need::Probe)
                .timeout(long),
            TestCase::new(
                "workspace_swipe_commit_rollback_thresholds",
                commit_rollback_thresholds,
            )
            .needs(Need::Probe)
            .timeout(Duration::from_secs(600)),
            TestCase::new("workspace_swipe_speed_thresholds", speed_thresholds)
                .needs(Need::Probe)
                .timeout(long),
            TestCase::new("workspace_swipe_origin_output_focus", origin_output_focus)
                .needs(Need::Probe),
            TestCase::new("workspace_swipe_origin_invalidated", origin_invalidated)
                .needs(Need::Probe)
                .timeout(long),
            TestCase::new(
                "workspace_swipe_origin_output_swapped",
                origin_output_swapped,
            )
            .needs(Need::Probe),
            TestCase::new(
                "workspace_swipe_reentrant_end_ownership",
                reentrant_end_ownership,
            )
            .needs(Need::Probe)
            .timeout(Duration::from_secs(300)),
            TestCase::new(
                "workspace_swipe_origin_output_removed",
                origin_output_removed,
            )
            .needs(Need::Probe),
            TestCase::new("workspace_swipe_forever_session", forever_session).needs(Need::Probe),
            TestCase::new("workspace_swipe_trackpad_ownership", trackpad_ownership)
                .needs(Need::Probe),
            TestCase::new(
                "workspace_swipe_touch_device_identity",
                touch_device_identity,
            )
            .needs(Need::Probe),
            TestCase::new(
                "workspace_swipe_touch_consumed_after_cancel",
                touch_consumed_after_cancel,
            )
            .needs(Need::Probe)
            .timeout(long),
        ],
    }
}

/// The fixture a scenario runs against.
struct Fx<'a> {
    t: &'a Instance,
    forced: bool,
    left: String,
    origin: String,
    right: String,
    /// Snapshots taken right after the fixture was built.
    l: Snap,
    o: Snap,
    r: Snap,
}

type Step = Result<(), String>;

impl Fx<'_> {
    fn probe(&self, command: &str) -> Step {
        probe_ok(self.t, command)
    }

    fn snap(&self, selector: &str) -> Result<Snap, String> {
        snapshot(self.t, &format!("workspace_snapshot {selector}"))
    }

    fn option(&self, option: &str, value: &str) -> Step {
        set_option(self.t, option, value)
    }

    fn dispatch(&self, command: &str) -> Step {
        let reply = self.t.dispatch(command);
        ensure!(reply == "ok", "dispatch {command}: {reply}");
        Ok(())
    }

    fn begin(&self, fingers: u32) -> Step {
        self.probe(&format!("swipe_begin {fingers}"))
    }

    fn update(&self, delta: f64) -> Step {
        self.probe(&format!("swipe_update {delta}"))
    }

    fn end(&self, cancelled: bool) -> Step {
        self.probe(&format!("swipe_end {cancelled}"))
    }

    fn cancel(&self) -> Step {
        self.probe("workspace_swipe_cancel")
    }

    /// The workspace must look exactly like `expected` (a snapshot taken
    /// earlier).
    fn baseline(&self, selector: &str, expected: &Snap) -> Step {
        let actual = self.snap(selector)?;
        for key in BASELINE_KEYS {
            ensure_eq!(
                actual.text(key),
                expected.text(key),
                format!("{selector}.{key}")
            );
        }
        Ok(())
    }

    /// The workspace is the settled active one: no offset, full alpha, the
    /// given forced-rendering state, and no swipe in progress.
    fn neutral(&self, selector: &str, expected_force: bool) -> Step {
        let s = self.snap(selector)?;
        ensure_eq!(s.flag("exists"), true, format!("{selector}.exists"));
        ensure_eq!(s.flag("active"), true, format!("{selector}.active"));
        ensure_eq!(s.flag("mapped"), true, format!("{selector}.mapped"));
        ensure_eq!(
            s.text("monitor"),
            self.o.text("monitor"),
            format!("{selector}.monitor")
        );
        ensure_eq!(s.num("alpha"), 1.0, format!("{selector}.alpha"));
        ensure_eq!(s.num("alpha_goal"), 1.0, format!("{selector}.alpha_goal"));
        ensure_eq!(s.num("offset_x"), 0.0, format!("{selector}.offset_x"));
        ensure_eq!(s.num("offset_y"), 0.0, format!("{selector}.offset_y"));
        ensure_eq!(
            s.num("offset_goal_x"),
            0.0,
            format!("{selector}.offset_goal_x")
        );
        ensure_eq!(
            s.num("offset_goal_y"),
            0.0,
            format!("{selector}.offset_goal_y")
        );
        ensure_eq!(
            s.flag("forced"),
            expected_force,
            format!("{selector}.forced")
        );
        ensure_eq!(s.flag("swiping"), false, "unified gesture finished");
        Ok(())
    }

    /// The workspace is previewed: a swipe through the trackpad is running,
    /// the workspace moves horizontally and is not committed, while the origin
    /// stays active and is moved too.
    fn preview(&self, selector: &str) -> Step {
        let s = self.snap(selector)?;
        ensure_eq!(
            s.flag("swiping"),
            true,
            "unified gesture started through the trackpad"
        );
        ensure_eq!(
            s.flag("forced"),
            true,
            format!("{selector}.forced during preview")
        );
        ensure_eq!(
            s.num("alpha_goal"),
            1.0,
            format!("{selector}.preview alpha goal")
        );
        ensure!(
            s.num("offset_goal_x") != 0.0,
            "{selector}: preview must move horizontally"
        );
        ensure_eq!(
            s.num("offset_goal_y"),
            0.0,
            format!("{selector}.preview offset y")
        );
        ensure_eq!(
            s.flag("active"),
            false,
            format!("{selector}: preview is not committed")
        );
        let active = self.snap(&self.origin)?;
        ensure_eq!(
            active.flag("active"),
            true,
            "origin remains active during preview"
        );
        ensure_eq!(active.flag("forced"), true, "origin forced during preview");
        ensure!(
            active.num("offset_goal_x") != 0.0,
            "origin must move during preview"
        );
        Ok(())
    }

    /// Both neighbours are as the fixture left them and the origin is neutral.
    fn cleaned(&self) -> Step {
        self.baseline(&self.left, &self.l)?;
        self.baseline(&self.right, &self.r)?;
        self.neutral(&self.origin, self.forced)
    }
}

/// Removes everything a scenario added to the configuration and state.
fn cleanup(t: &Instance, outputs: &[String]) {
    t.probe("workspace_swipe_reset");
    let _ = t.config().remove_from_list("gestures", "fingers", "9");
    let _ = t.config().apply();
    remove_outputs(t, outputs);
}

/// Runs a scenario on the plain fixture. `bounds` selects the relative
/// workspace selectors; `forced` makes the fixture force rendering on its
/// workspaces beforehand.
fn run<F>(t: &Instance, bounds: bool, forced: bool, body: F) -> Step
where
    F: FnOnce(&mut Fx) -> Step,
{
    let result = setup(t, bounds, forced).and_then(|mut fx| body(&mut fx));
    cleanup(t, &[]);
    result
}

/// Runs a scenario on the fixture with two extra outputs, the first one
/// focused; the second one carries a peer workspace.
fn run_on_outputs<F>(t: &Instance, body: F) -> Step
where
    F: FnOnce(&mut Fx) -> Step,
{
    let names = [OUT_A.to_string(), OUT_B.to_string()];
    let mut created = Vec::new();
    let result = create_outputs(t, &names, 20000, &mut created).and_then(|()| {
        let reply = t.dispatch(&format!("focusmonitor {OUT_A}"));
        ensure!(reply == "ok", "focusmonitor {OUT_A}: {reply}");
        let mut fx = setup(t, false, false)?;
        fx.probe(&format!("workspace_swipe_peer {OUT_B}"))?;
        body(&mut fx)
    });
    cleanup(t, &created);
    result
}

/// Writes the swipe settings, the animations the scenario needs and the
/// gesture, and waits for the compositor to take them.
fn configure(t: &Instance, bounds: bool) -> Step {
    let since = t.log_offset();
    let cfg = t.config();
    cfg.set("animations:enabled", "false")?;
    for (option, value) in [
        ("gestures:workspace_swipe_distance", "300"),
        ("gestures:workspace_swipe_cancel_ratio", "0.5"),
        ("gestures:workspace_swipe_min_speed_to_force", "0"),
        ("gestures:workspace_swipe_direction_lock", "false"),
        ("gestures:workspace_swipe_forever", "false"),
        ("gestures:workspace_swipe_invert", "false"),
        ("gestures:workspace_swipe_create_new", "true"),
        (
            "gestures:workspace_swipe_use_r",
            if bounds { "false" } else { "true" },
        ),
    ] {
        cfg.set(option, value)?;
    }
    for leaf in ["workspaces", "workspacesIn", "workspacesOut"] {
        cfg.remove_from_list("animations", "leaf", leaf)?;
        cfg.push_list(
            "animations",
            &[
                ("leaf", leaf),
                ("enabled", "true"),
                ("speed", "1"),
                ("bezier", "default"),
                ("style", "slide"),
            ],
        )?;
    }
    cfg.push_list(
        "gestures",
        &[
            ("fingers", "9"),
            ("direction", "horizontal"),
            ("disable_inhibit", "true"),
            ("action", "workspace"),
        ],
    )?;
    cfg.apply()?;
    settle_config(t, since);
    Ok(())
}

/// Configures the swipe, builds the fixture and checks its starting state.
fn setup(t: &Instance, bounds: bool, forced: bool) -> Result<Fx<'_>, String> {
    probe_ok(t, "alt 0")?;
    retried(|| configure(t, bounds))?;
    // The previous fixture's workspaces vanish with the compositor's own
    // workspace cleanup, so building the next one can need a few attempts.
    let mut last = Ok(());
    let built = t.wait_for(Duration::from_secs(3), || {
        last = probe_ok(t, &format!("workspace_swipe_fixture {bounds} {forced}"));
        last.is_ok()
    });
    if !built {
        return Err(last
            .err()
            .unwrap_or_else(|| "the fixture was not built".to_string()));
    }

    let (left, origin, right) = if bounds {
        (
            "r-1".to_string(),
            "r+0".to_string(),
            format!("name:{WRAP_NAME}"),
        )
    } else {
        ("9901".to_string(), "9902".to_string(), "9903".to_string())
    };
    let snap = |sel: &str| snapshot(t, &format!("workspace_snapshot {sel}"));
    let (l, o, r) = (snap(&left)?, snap(&origin)?, snap(&right)?);
    let fx = Fx {
        t,
        forced,
        left,
        origin,
        right,
        l,
        o,
        r,
    };

    ensure_eq!(fx.l.flag("exists"), true, "left fixture exists");
    ensure_eq!(fx.r.flag("exists"), true, "right fixture exists");
    ensure_eq!(fx.l.flag("mapped"), false, "left fixture inactive");
    ensure_eq!(fx.r.flag("mapped"), false, "right fixture inactive");
    ensure_eq!(fx.l.flag("forced"), forced, "left preexisting force");
    ensure_eq!(fx.r.flag("forced"), forced, "right preexisting force");
    ensure_eq!(fx.l.num("alpha_goal"), 0.25, "left non-neutral baseline");
    ensure_eq!(fx.r.num("alpha_goal"), 0.625, "right non-neutral baseline");
    ensure_eq!(fx.l.num("offset_goal_x"), 31.0, "left offset baseline");
    ensure_eq!(fx.r.num("offset_goal_x"), -29.0, "right offset baseline");
    let origin = fx.origin.clone();
    fx.neutral(&origin, forced)?;
    Ok(fx)
}

/// Records the outcome of a scenario as a fatal check.
fn verdict(t: &mut Test, label: &str, result: Step) -> TestResult {
    require_res!(t, label, result)
}

fn reversal_cleanup(t: &mut Test) -> TestResult {
    let result = run(t, false, false, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        // An untouched neighbour must not be modified either.
        fx.baseline(&fx.right, &fx.r)?;

        // Backend delta: the cumulative position is now +90.
        fx.update(180.0)?;
        fx.preview(&fx.right)?;
        fx.baseline(&fx.left, &fx.l)?;

        fx.update(-180.0)?;
        fx.preview(&fx.left)?;
        fx.baseline(&fx.right, &fx.r)?;
        fx.cancel()?;
        fx.cleaned()?;
        fx.end(false)?;
        fx.cleaned()
    });
    verdict(t, "swipe reversal cleans up", result)
}

fn missing_neighbor_cleanup(t: &mut Test) -> TestResult {
    for direction in [-1i32, 1] {
        let result = run(t, false, false, |fx| {
            let dir = f64::from(direction);
            let missing = if direction > 0 { "9904" } else { "9900" };
            let untouched = if direction > 0 {
                fx.left.clone()
            } else {
                fx.right.clone()
            };
            // Start at a fixture edge: 9902 exists on one side, the other is
            // not created.
            fx.origin = if direction > 0 {
                fx.right.clone()
            } else {
                fx.left.clone()
            };
            fx.dispatch(&format!("workspace {}", fx.origin))?;
            // The hook ticks disabled animations synchronously.
            fx.o = fx.snap(&fx.origin)?;
            let neighbor = fx.snap("9902")?;
            let untouched_baseline = fx.snap(&untouched)?;
            fx.neutral(&fx.origin, false)?;
            ensure_eq!(
                fx.snap(missing)?.flag("exists"),
                false,
                "destination starts uncreated"
            );
            ensure_eq!(
                neighbor.flag("forced"),
                false,
                "preview baseline is not forced"
            );

            fx.begin(9)?;
            fx.update(-dir * 90.0)?;
            fx.preview("9902")?;
            ensure!(
                fx.snap("9902")?.text("offset_goal_x") != neighbor.text("offset_goal_x"),
                "preview must change the neighbour's offset"
            );

            // Reverse to the cumulative +/-90 toward the missing target.
            fx.update(dir * 180.0)?;
            ensure_eq!(
                fx.snap("9902")?.flag("forced"),
                false,
                "abandoned preview force released before end"
            );
            fx.baseline("9902", &neighbor)?;
            fx.baseline(&untouched, &untouched_baseline)?;
            ensure_eq!(
                fx.snap(missing)?.flag("exists"),
                false,
                "reversal must not create its destination"
            );
            let active = fx.snap(&fx.origin)?;
            ensure_eq!(active.flag("active"), true, "origin remains active");
            ensure_eq!(
                active.flag("swiping"),
                true,
                "a valid uncreated target keeps the swipe active"
            );
            ensure_eq!(
                active.flag("forced"),
                true,
                "origin remains forced during the swipe"
            );
            ensure!(
                active.num("offset_goal_x") * dir < 0.0,
                "origin must move toward the missing target"
            );

            fx.cancel()?;
            fx.end(false)?;
            fx.neutral(&fx.origin, false)?;
            fx.baseline("9902", &neighbor)?;
            fx.baseline(&untouched, &untouched_baseline)?;
            ensure_eq!(
                fx.snap(missing)?.flag("exists"),
                false,
                "a cancelled swipe must not create its destination"
            );
            Ok(())
        });
        verdict(
            t,
            &format!("missing neighbour, direction {direction}"),
            result,
        )?;
    }
    Ok(())
}

fn cancel_cleanup(t: &mut Test) -> TestResult {
    let result = run(t, false, false, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.update(180.0)?;
        fx.preview(&fx.right)?;
        fx.cancel()?;
        fx.cleaned()?;
        // Cancellation is idempotent.
        fx.cancel()?;
        fx.end(true)?;
        fx.cleaned()?;

        // A cancelled session must not poison the next trackpad gesture.
        fx.begin(9)?;
        fx.update(-180.0)?;
        fx.preview(&fx.left)?;
        fx.end(false)?;
        fx.neutral(&fx.left, false)?;
        ensure_eq!(
            fx.snap(&fx.origin)?.flag("forced"),
            false,
            "origin force released after the next commit"
        );
        fx.baseline(&fx.right, &fx.r)
    });
    verdict(t, "cancel cleans up", result)
}

fn invalid_update_cleanup(t: &mut Test) -> TestResult {
    let result = run(t, true, false, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.update(180.0)?;
        fx.preview(&fx.right)?;

        // The typed UINT32_MAX origin has valid neighbours in the `m` form but
        // no real r+1 target.
        fx.option("gestures:workspace_swipe_use_r", "true")?;
        fx.update(10.0)?;
        fx.cleaned()?;
        fx.end(false)?;
        fx.cleaned()
    });
    verdict(t, "an invalid update cleans up", result)
}

fn invalid_end_cleanup(t: &mut Test) -> TestResult {
    let result = run(t, true, false, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.update(180.0)?;
        fx.preview(&fx.right)?;

        fx.option("gestures:workspace_swipe_use_r", "true")?;
        // A direct end isolates its invalid-target branch from the update's
        // abort branch. The probe verifies that r+1 is rejected by the real
        // resolver before calling end().
        fx.probe("workspace_swipe_invalid_end")?;
        fx.cleaned()?;
        fx.end(false)?;
        fx.cleaned()
    });
    verdict(t, "an invalid end cleans up", result)
}

fn preexisting_force(t: &mut Test) -> TestResult {
    let result = run(t, false, true, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.baseline(&fx.right, &fx.r)?;
        fx.update(180.0)?;
        fx.preview(&fx.right)?;
        fx.baseline(&fx.left, &fx.l)?;
        fx.cancel()?;
        fx.cleaned()?;
        fx.end(false)?;
        fx.cleaned()
    });
    verdict(t, "preexisting force, cancel", result)?;

    for distance in [90.0, 180.0] {
        let result = run(t, false, true, |fx| {
            fx.begin(9)?;
            fx.update(distance)?;
            fx.preview(&fx.right)?;
            fx.end(false)?;
            let landed = if distance < 150.0 {
                fx.origin.clone()
            } else {
                fx.right.clone()
            };
            fx.neutral(&landed, true)?;
            ensure_eq!(
                fx.snap(&fx.left)?.flag("forced"),
                true,
                "preexisting left force survives end"
            );
            ensure_eq!(
                fx.snap(&fx.origin)?.flag("forced"),
                true,
                "preexisting origin force survives end"
            );
            ensure_eq!(
                fx.snap(&fx.right)?.flag("forced"),
                true,
                "preexisting right force survives end"
            );
            fx.baseline(&fx.left, &fx.l)
        });
        verdict(
            t,
            &format!("preexisting force, distance {distance}"),
            result,
        )?;
    }

    let result = run(t, true, true, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.option("gestures:workspace_swipe_use_r", "true")?;
        fx.probe("workspace_swipe_invalid_end")?;
        fx.cleaned()?;
        fx.end(true)
    });
    verdict(t, "preexisting force, invalid end", result)
}

fn commit_rollback_thresholds(t: &mut Test) -> TestResult {
    // Backend cancellation historically still runs the ordinary workspace end policy.
    for cancelled in [false, true] {
        for direction in [-1i32, 1] {
            for distance in [1i32, 149, 150, 300] {
                let result = run(t, false, false, |fx| {
                    let dir = f64::from(direction);
                    let (destination, untouched, untouched_baseline) = if direction < 0 {
                        (fx.left.clone(), fx.right.clone(), fx.r.clone())
                    } else {
                        (fx.right.clone(), fx.left.clone(), fx.l.clone())
                    };
                    fx.begin(9)?;
                    // Cross the trackpad recognition threshold.
                    fx.update(dir * 5.0)?;
                    fx.preview(&destination)?;
                    fx.baseline(&untouched, &untouched_baseline)?;
                    fx.update(dir * f64::from(distance - 5))?;
                    fx.end(cancelled)?;
                    let landed = if distance < 150 {
                        fx.origin.clone()
                    } else {
                        destination
                    };
                    fx.neutral(&landed, false)?;
                    ensure_eq!(
                        fx.snap(&fx.left)?.flag("forced"),
                        false,
                        "left force released"
                    );
                    ensure_eq!(
                        fx.snap(&fx.origin)?.flag("forced"),
                        false,
                        "origin force released"
                    );
                    ensure_eq!(
                        fx.snap(&fx.right)?.flag("forced"),
                        false,
                        "right force released"
                    );
                    Ok(())
                });
                verdict(
                    t,
                    &format!("cancelled={cancelled} direction={direction} distance={distance}"),
                    result,
                )?;
            }
        }
    }
    Ok(())
}

fn speed_thresholds(t: &mut Test) -> TestResult {
    for distance in [29.0, 30.0] {
        let result = run(t, false, false, |fx| {
            fx.option("gestures:workspace_swipe_min_speed_to_force", "30")?;
            fx.begin(9)?;
            fx.update(distance)?;
            fx.preview(&fx.right)?;
            fx.end(false)?;
            let landed = if distance < 30.0 {
                fx.origin.clone()
            } else {
                fx.right.clone()
            };
            fx.neutral(&landed, false)?;
            fx.baseline(&fx.left, &fx.l)
        });
        verdict(t, &format!("speed threshold, distance {distance}"), result)?;
    }

    let result = run(t, false, false, |fx| {
        fx.option("gestures:workspace_swipe_min_speed_to_force", "30")?;
        fx.begin(9)?;
        fx.update(100.0)?;
        fx.preview(&fx.right)?;
        fx.baseline(&fx.left, &fx.l)?;
        // Fast motion still rolls back below the absolute two-pixel floor.
        fx.update(-99.0)?;
        fx.end(false)?;
        fx.neutral(&fx.origin, false)?;
        ensure_eq!(
            fx.snap(&fx.right)?.flag("forced"),
            false,
            "preview force released below the two-pixel floor"
        );
        Ok(())
    });
    verdict(t, "fast motion below the floor", result)
}

fn origin_output_focus(t: &mut Test) -> TestResult {
    let result = run_on_outputs(t, |fx| {
        let peer = fx.snap("9910")?;
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        let token = fx.snap(&fx.origin)?.text("session_id").to_string();
        ensure!(
            token != "0" && !token.is_empty(),
            "the session must have a token"
        );
        fx.dispatch(&format!("focusmonitor {OUT_B}"))?;
        fx.update(-90.0)?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            token.as_str(),
            "a focus change retains the origin session"
        );
        fx.preview(&fx.left)?;
        fx.end(false)?;
        fx.neutral(&fx.left, false)?;
        ensure_eq!(
            fx.snap(&fx.left)?.text("monitor"),
            OUT_A,
            "the commit stays on the origin output"
        );
        fx.baseline("9910", &peer)
    });
    verdict(t, "origin output focus", result)
}

fn origin_invalidated(t: &mut Test) -> TestResult {
    for moved in [false, true] {
        let result = run_on_outputs(t, |fx| {
            fx.begin(9)?;
            fx.update(-90.0)?;
            fx.preview(&fx.left)?;
            if moved {
                fx.dispatch(&format!("moveworkspacetomonitor {} {OUT_B}", fx.origin))?;
            } else {
                fx.dispatch(&format!("workspace {}", fx.right))?;
            }
            // No update, end or cancel before these checks: lifecycle signals
            // must abort a paused swipe.
            let origin = fx.snap(&fx.origin)?;
            ensure_eq!(
                origin.text("session_id"),
                "0",
                "origin invalidation cancels immediately"
            );
            ensure_eq!(origin.flag("swiping"), false, "no paused unified session");
            ensure_eq!(origin.flag("forced"), false, "origin force released");
            fx.baseline(&fx.left, &fx.l)?;
            let placement = fx.snap(&fx.origin)?;
            let replacement = fx.snap(&fx.right)?;
            fx.end(false)?;
            fx.baseline(&fx.origin, &placement)?;
            fx.baseline(&fx.right, &replacement)
        });
        verdict(t, &format!("origin invalidated, moved={moved}"), result)?;
    }
    Ok(())
}

fn origin_output_swapped(t: &mut Test) -> TestResult {
    let result = run_on_outputs(t, |fx| {
        let mut peer = fx.snap("9910")?;
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.dispatch(&format!("swapactiveworkspaces {OUT_A} {OUT_B}"))?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            "0",
            "the swap cancels the paused swipe synchronously"
        );
        fx.o.set("monitor", OUT_B);
        // The moved origin must lose its gesture-authored displacement.
        fx.neutral(&fx.origin, false)?;
        fx.baseline(&fx.left, &fx.l)?;
        fx.baseline(&fx.right, &fx.r)?;
        peer.set("monitor", OUT_A);
        fx.baseline("9910", &peer)?;
        fx.end(false)?;
        fx.neutral(&fx.origin, false)?;
        fx.baseline("9910", &peer)
    });
    verdict(t, "origin output swapped", result)
}

fn reentrant_end_ownership(t: &mut Test) -> TestResult {
    for forever in [false, true] {
        for redirect in [false, true] {
            for direction in [-1i32, 1] {
                let result = run(t, false, false, |fx| {
                    fx.option("gestures:workspace_swipe_forever", &forever.to_string())?;
                    // The probe checks the callback's token, exact offsets,
                    // alpha and both force holds immediately after the outer
                    // end or forever update returns, before an animation tick.
                    fx.probe(&format!(
                        "workspace_swipe_reentrant_end_probe {direction} {redirect}"
                    ))?;
                    let replacement = fx.snap(&fx.origin)?;
                    ensure!(
                        replacement.flag("swiping") && replacement.text("session_id") != "0",
                        "the replacement remains live"
                    );
                    fx.cancel()?;
                    ensure_eq!(
                        fx.snap(&fx.origin)?.flag("forced"),
                        false,
                        "replacement origin/neighbour hold released by its own cancel"
                    );
                    ensure_eq!(
                        fx.snap(&fx.left)?.flag("forced"),
                        false,
                        "left hold released by the replacement cancel"
                    );
                    ensure_eq!(
                        fx.snap(&fx.right)?.flag("forced"),
                        false,
                        "right hold released by the replacement cancel"
                    );
                    Ok(())
                });
                verdict(
                    t,
                    &format!("forever={forever} redirect={redirect} direction={direction}"),
                    result,
                )?;
            }
        }
    }
    Ok(())
}

fn origin_output_removed(t: &mut Test) -> TestResult {
    let result = run_on_outputs(t, |fx| {
        fx.begin(9)?;
        fx.update(-90.0)?;
        fx.preview(&fx.left)?;
        fx.probe("workspace_swipe_remove_origin_output")?;
        let origin = fx.snap(&fx.origin)?;
        ensure_eq!(
            origin.text("session_id"),
            "0",
            "output removal cancels without more input"
        );
        ensure_eq!(
            origin.flag("swiping"),
            false,
            "the removed output has no pending swipe"
        );
        for selector in [fx.left.clone(), fx.origin.clone(), fx.right.clone()] {
            let s = fx.snap(&selector)?;
            ensure_eq!(
                s.flag("exists"),
                true,
                "a held fixture survives output migration"
            );
            ensure_eq!(
                s.flag("forced"),
                false,
                "output removal releases the participant force"
            );
            ensure!(
                s.text("monitor") != OUT_A,
                "{selector}: the workspace migrated off the removed output"
            );
        }
        let placement = fx.snap(&fx.origin)?;
        fx.end(false)?;
        fx.baseline(&fx.origin, &placement)
    });
    verdict(t, "origin output removed", result)
}

fn forever_session(t: &mut Test) -> TestResult {
    let result = run(t, false, false, |fx| {
        fx.option("gestures:workspace_swipe_forever", "true")?;
        fx.begin(9)?;
        fx.update(90.0)?;
        fx.preview(&fx.right)?;
        let token = fx.snap(&fx.origin)?.text("session_id").to_string();
        ensure!(token != "0" && !token.is_empty(), "initial session token");
        fx.update(210.0)?;
        ensure_eq!(
            fx.snap(&fx.right)?.flag("active"),
            true,
            "first segment committed"
        );
        ensure_eq!(
            fx.snap(&fx.right)?.text("session_id"),
            token.as_str(),
            "a forever restart preserves the token"
        );
        fx.origin = fx.right.clone();
        fx.update(-90.0)?;
        // The original adapter must still own the restarted segment.
        fx.preview("9902")?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            token.as_str(),
            "the adapter continues the same session"
        );
        fx.end(false)?;
        fx.neutral(&fx.origin, false)?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            "0",
            "the backend end finishes the restarted segment"
        );
        fx.baseline(&fx.left, &fx.l)
    });
    verdict(t, "forever session", result)
}

fn trackpad_ownership(t: &mut Test) -> TestResult {
    let result = run(t, false, false, |fx| {
        fx.probe("workspace_swipe_adapter_probe false")?;
        fx.cleaned()?;
        fx.probe("workspace_swipe_adapter_probe true")?;
        fx.cleaned()
    });
    verdict(t, "trackpad ownership", result)
}

/// Sends a synthetic touch event through the probe (`x` for down and motion).
fn touch(fx: &Fx, action: &str, device: u32, id: u32, x: Option<f64>) -> Step {
    match x {
        Some(x) => fx.probe(&format!("workspace_swipe_touch {action} {device} {id} {x}")),
        None => fx.probe(&format!("workspace_swipe_touch {action} {device} {id}")),
    }
}

fn touch_state(fx: &Fx, device: u32, id: u32) -> Result<Snap, String> {
    snapshot(
        fx.t,
        &format!("workspace_swipe_touch_snapshot {device} {id}"),
    )
}

fn touch_device_identity(t: &mut Test) -> TestResult {
    let result = run(t, false, false, |fx| {
        fx.option("gestures:workspace_swipe_touch", "true")?;
        fx.option("gestures:workspace_swipe_touch_invert", "false")?;
        fx.probe("workspace_swipe_touch_setup")?;
        touch(fx, "down", 0, 0, Some(0.0))?;
        // The edge swipe is recognised once the finger leaves the edge zone
        // past the slop, so the session starts with the first motion.
        touch(fx, "motion", 0, 0, Some(0.3))?;
        fx.preview(&fx.left)?;
        let token = fx.snap(&fx.origin)?.text("session_id").to_string();
        // HyperWM keeps the touchscreen gesture's contact in the gesture
        // router; the probe reports it as the owner (the contact that started
        // the running session) and as consumed while the session runs.
        let state = touch_state(fx, 0, 0)?;
        let owner = state.flag("owner");
        let consumed = state.flag("consumed");
        ensure!(
            token != "0" && owner && consumed,
            "touch ID zero owns a session (session_id {token}, owner {owner}, consumed {consumed})"
        );
        let offset = fx.snap(&fx.origin)?.text("offset_goal_x").to_string();
        touch(fx, "down", 1, 0, Some(0.0))?;
        ensure_eq!(
            touch_state(fx, 1, 0)?.flag("consumed"),
            true,
            "the same ID on a second device is separately consumed"
        );
        // The second device owns nothing: its motion, up and cancel below
        // must leave the session of the first device alone.
        touch(fx, "motion", 1, 0, Some(0.8))?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("offset_goal_x"),
            offset.as_str(),
            "foreign motion cannot drive the owner"
        );
        touch(fx, "up", 1, 0, None)?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            token.as_str(),
            "a foreign up cannot finish the owner"
        );
        ensure_eq!(
            touch_state(fx, 0, 0)?.flag("consumed"),
            true,
            "the owner contact survives a foreign up"
        );
        touch(fx, "down", 1, 0, Some(0.0))?;
        touch(fx, "cancel", 1, 0, None)?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            token.as_str(),
            "a foreign hardware cancel cannot cancel the owner"
        );
        touch(fx, "motion", 0, 0, Some(0.6))?;
        touch(fx, "up", 0, 0, None)?;
        fx.neutral(&fx.left, false)?;
        ensure_eq!(
            touch_state(fx, 0, 0)?.flag("consumed"),
            false,
            "the owner's up releases the consumption"
        );
        Ok(())
    });
    verdict(t, "touch device identity", result)
}

fn touch_consumed_after_cancel(t: &mut Test) -> TestResult {
    let Some(_client) = t.spawn_window("swipe-touch-client", &[]) else {
        return Err(t.fail("could not spawn a window of class swipe-touch-client"));
    };
    for hardware in [false, true] {
        let result = run(t, false, false, |fx| touch_consumed_case(fx, hardware));
        let moved = t.dispatch("movetoworkspacesilent 1,class:swipe-touch-client");
        expect_res!(
            t,
            "the touch client leaves the fixture",
            if moved == "ok" { Ok(()) } else { Err(moved) }
        );
        verdict(
            t,
            &format!("touch consumed after cancel, hardware={hardware}"),
            result,
        )?;
    }
    t.kill_all_windows();
    Ok(())
}

fn touch_consumed_case(fx: &mut Fx, hardware: bool) -> Step {
    fx.dispatch(&format!(
        "movetoworkspacesilent {},class:swipe-touch-client",
        fx.origin
    ))?;
    // Settle the disabled window and workspace animations before hit testing.
    fx.snap(&fx.origin)?;
    fx.option("gestures:workspace_swipe_touch", "true")?;
    fx.option("gestures:workspace_swipe_touch_invert", "false")?;
    fx.probe("workspace_swipe_touch_setup")?;
    // An ordinary client contact is held by the second touch device: a second
    // finger on the device the client contact is on would form a pinch for
    // HyperWM's touchscreen recogniser, not an edge swipe.
    touch(fx, "down", 1, 7, Some(0.5))?;
    ensure_eq!(
        touch_state(fx, 1, 7)?.flag("consumed"),
        false,
        "the central client contact is not consumed"
    );
    ensure_eq!(
        touch_state(fx, 1, 7)?.flag("client_focus"),
        true,
        "client touch focus established"
    );
    let client_events = touch_state(fx, 1, 7)?.num("focus_events");
    ensure!(client_events > 0.0, "the client received touch-down focus");
    touch(fx, "down", 0, 0, Some(0.0))?;
    touch(fx, "motion", 0, 0, Some(0.3))?;
    fx.preview(&fx.left)?;
    let owner_token = fx.snap(&fx.origin)?.text("session_id").to_string();
    // HyperWM takes the touch points of a recognised edge swipe from the
    // client: the seat sends the client a touch cancel and drops the touch
    // focus exactly once, when the swipe begins. The contact the gesture does
    // not consume (the client's) is therefore already ended for the client;
    // the checks below make sure nothing after that moves the counter again.
    ensure_eq!(
        touch_state(fx, 1, 7)?.flag("client_focus"),
        false,
        "the recognised swipe took the touch focus from the client"
    );
    ensure_eq!(
        touch_state(fx, 1, 7)?.flag("consumed"),
        false,
        "the client's own contact is not marked as consumed"
    );
    let focus_events = touch_state(fx, 1, 7)?.num("focus_events");
    ensure_eq!(
        focus_events,
        client_events + 1.0,
        "the swipe start changed the touch focus exactly once"
    );
    // A hardware cancel of a contact the gesture did not consume must not
    // cancel the gesture and must not touch the seat's focus again.
    touch(fx, "cancel", 1, 7, None)?;
    ensure_eq!(
        fx.snap(&fx.origin)?.text("session_id"),
        owner_token.as_str(),
        "an unconsumed cancel leaves the gesture owner alone"
    );
    ensure_eq!(
        touch_state(fx, 1, 7)?.num("focus_events"),
        focus_events,
        "an unconsumed cancel does not change the touch focus again"
    );
    touch(fx, "down", 1, 0, Some(0.0))?;
    if hardware {
        touch(fx, "cancel", 0, 0, None)?;
    } else {
        fx.cancel()?;
    }
    fx.cleaned()?;
    ensure_eq!(
        touch_state(fx, 1, 0)?.flag("consumed"),
        true,
        "the suppressed contact survives the owner's cancellation"
    );
    // A fresh trackpad session must not be driven or ended by old touch events.
    fx.begin(9)?;
    fx.update(-90.0)?;
    let token = fx.snap(&fx.origin)?.text("session_id").to_string();
    let offset = fx.snap(&fx.origin)?.text("offset_goal_x").to_string();
    touch(fx, "motion", 1, 0, Some(0.8))?;
    ensure_eq!(
        fx.snap(&fx.origin)?.text("offset_goal_x"),
        offset.as_str(),
        "consumed motion does not drive the new session"
    );
    touch(fx, "up", 1, 0, None)?;
    ensure_eq!(
        fx.snap(&fx.origin)?.text("session_id"),
        token.as_str(),
        "a consumed up does not end the new session"
    );
    ensure_eq!(
        touch_state(fx, 1, 7)?.num("focus_events"),
        focus_events,
        "gesture termination does not change the touch focus again"
    );
    ensure_eq!(
        touch_state(fx, 1, 0)?.flag("consumed"),
        false,
        "the suppressed up releases the consumption"
    );
    if !hardware {
        touch(fx, "motion", 0, 0, Some(0.8))?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("offset_goal_x"),
            offset.as_str(),
            "stale owner motion does not drive the new session"
        );
        touch(fx, "up", 0, 0, None)?;
        ensure_eq!(
            fx.snap(&fx.origin)?.text("session_id"),
            token.as_str(),
            "a stale owner up does not end the new session"
        );
        ensure_eq!(
            touch_state(fx, 1, 7)?.num("focus_events"),
            focus_events,
            "a stale owner up does not change the touch focus"
        );
    }
    fx.cancel()?;
    fx.end(false)?;
    fx.cleaned()?;
    touch(fx, "up", 1, 7, None)?;
    ensure_eq!(
        touch_state(fx, 1, 7)?.num("focus_events"),
        focus_events,
        "the up of the cancelled client contact reaches no client"
    );
    Ok(())
}
