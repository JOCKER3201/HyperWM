// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Special workspace swipe: the open and close preview of a special
//! workspace, commit thresholds, restarts, invalidation by other events and
//! the lifetime of the gesture's references, driven by the probe's
//! `special_swipe_*` commands.
//!
//! Every scenario runs once with animations disabled (state settles
//! synchronously) and once with them enabled.

use std::time::Duration;

use hyperwm_acceptance::{Instance, InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::*;

/// The two outputs of the multi-output scenarios.
const OUT_A: &str = "TEST-SPECIAL-A";
const OUT_B: &str = "TEST-SPECIAL-B";

/// The suite `special_workspace_swipe`.
pub fn suite() -> Suite {
    let long = Duration::from_secs(180);
    Suite {
        name: "special_workspace_swipe",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("special_workspace_swipe_thresholds", thresholds)
                .needs(Need::Probe)
                .timeout(long),
            TestCase::new(
                "special_workspace_swipe_restart_and_destructor",
                restart_and_destructor,
            )
            .needs(Need::Probe)
            .timeout(long),
            TestCase::new(
                "special_workspace_swipe_replacement_invalidation",
                replacement_invalidation,
            )
            .needs(Need::Probe),
            TestCase::new(
                "special_workspace_swipe_move_invalidation",
                move_invalidation,
            )
            .needs(Need::Probe)
            .timeout(long),
            TestCase::new(
                "special_workspace_swipe_move_external_state",
                move_external_state,
            )
            .needs(Need::Probe)
            .timeout(long),
            TestCase::new("special_workspace_swipe_output_removal", output_removal)
                .needs(Need::Probe)
                .timeout(Duration::from_secs(300)),
            TestCase::new("special_workspace_swipe_reentrant_end", reentrant_end)
                .needs(Need::Probe),
            TestCase::new(
                "special_workspace_swipe_empty_workspace_lifetime",
                empty_workspace_lifetime,
            )
            .needs(Need::Probe),
        ],
    }
}

type Step = Result<(), String>;

/// The scenario's view of the special workspace swipe.
struct Fx<'a> {
    t: &'a Instance,
    animations: bool,
}

impl Fx<'_> {
    fn probe(&self, command: &str) -> Step {
        probe_ok(self.t, command)
    }

    fn snapshot(&self) -> Result<Snap, String> {
        snapshot(self.t, "special_swipe_snapshot")
    }

    fn fixture(&self, opened: bool, forced: bool) -> Step {
        self.probe(&format!("special_swipe_fixture {opened} {forced}"))
    }

    fn begin(&self) -> Step {
        self.probe("special_swipe_begin")
    }

    fn update(&self, delta: f64) -> Step {
        self.probe(&format!("special_swipe_update {delta}"))
    }

    fn end(&self, cancelled: bool) -> Step {
        self.probe(&format!("special_swipe_end {cancelled}"))
    }

    fn dispatch(&self, command: &str) -> Step {
        let reply = self.t.dispatch(command);
        ensure!(reply == "ok", "dispatch {command}: {reply}");
        Ok(())
    }

    /// The special workspace is previewed at `distance` of the 150 px swipe.
    fn preview(&self, opened: bool, forced: bool, distance: f64) -> Step {
        let s = self.snapshot()?;
        ensure_eq!(s.flag("exists"), true, "fixture workspace exists");
        ensure_eq!(s.flag("gesture_alive"), true, "gesture object exists");
        ensure_eq!(
            s.flag("session"),
            true,
            "a successful session survives its own activation signals"
        );
        ensure_eq!(
            s.flag("active"),
            true,
            "the preview owns the active special"
        );
        ensure_eq!(s.flag("visible"), true, "the preview is visible");
        ensure_eq!(s.flag("forced"), true, "preview rendering hold");
        ensure_eq!(s.flag("acquired"), !forced, "hold ownership");
        let progress = (distance / 150.0).clamp(0.0, 1.0);
        ensure_near!(
            s.num("alpha"),
            if opened { 1.0 - progress } else { progress },
            "preview alpha"
        );
        ensure_near!(s.num("alpha_goal"), s.num("alpha"), "preview alpha warped");
        Ok(())
    }

    /// The swipe has ended with the workspace opened or closed.
    fn finished(&self, opened: bool, forced: bool) -> Step {
        let s = self.snapshot()?;
        ensure_eq!(s.flag("session"), false, "session ended");
        ensure_eq!(
            s.flag("released"),
            true,
            "session references and the acquired hold released"
        );
        ensure_eq!(
            s.flag("gesture_alive"),
            true,
            "the gesture remains registered after the end"
        );
        ensure_eq!(s.flag("forced"), forced, "a preexisting hold is preserved");
        ensure_eq!(s.flag("active"), opened, "final active special");
        ensure_eq!(s.flag("visible"), opened, "final visibility");
        ensure_near!(
            s.num("alpha_goal"),
            if opened { 1.0 } else { 0.0 },
            "final alpha goal"
        );
        ensure_near!(
            s.num("fade_goal"),
            if opened { 1.0 } else { 0.0 },
            "final monitor fade goal"
        );
        ensure_near!(
            s.num("dim_goal"),
            if opened { 0.4 } else { 0.0 },
            "final monitor dim goal"
        );
        if opened {
            ensure_near!(s.num("offset_goal_x"), 0.0, "open offset x goal");
            ensure_near!(s.num("offset_goal_y"), 0.0, "open offset y goal");
        }
        if !self.animations {
            self.probe("special_swipe_settle")?;
            let s = self.snapshot()?;
            ensure_near!(
                s.num("alpha"),
                s.num("alpha_goal"),
                "disabled animation alpha settled"
            );
            ensure_near!(
                s.num("fade"),
                s.num("fade_goal"),
                "disabled animation fade settled"
            );
            ensure_near!(
                s.num("dim"),
                s.num("dim_goal"),
                "disabled animation dim settled"
            );
            ensure_near!(
                s.num("blur"),
                s.num("blur_goal"),
                "disabled animation blur settled"
            );
            ensure_near!(
                s.num("offset_x"),
                s.num("offset_goal_x"),
                "disabled animation offset x settled"
            );
            ensure_near!(
                s.num("offset_y"),
                s.num("offset_goal_y"),
                "disabled animation offset y settled"
            );
        }
        Ok(())
    }
}

/// Configures the animations the scenario needs and applies the settings.
fn configure(t: &Instance, animations: bool) -> Step {
    retried(|| configure_once(t, animations))
}

fn configure_once(t: &Instance, animations: bool) -> Step {
    let since = t.log_offset();
    let cfg = t.config();
    cfg.set("animations:enabled", &animations.to_string())?;
    cfg.set("decoration:dim_special", "0.4")?;
    for leaf in [
        "specialWorkspace",
        "specialWorkspaceIn",
        "specialWorkspaceOut",
    ] {
        cfg.remove_from_list("animations", "leaf", leaf)?;
        cfg.push_list(
            "animations",
            &[
                ("leaf", leaf),
                ("enabled", "true"),
                ("speed", "1"),
                ("bezier", "default"),
                ("style", "slidefade"),
            ],
        )?;
    }
    cfg.apply()?;
    settle_config(t, since);
    Ok(())
}

/// Runs a scenario on the single-output fixture.
fn run<F>(t: &Instance, animations: bool, body: F) -> Step
where
    F: FnOnce(&Fx) -> Step,
{
    let result = configure(t, animations).and_then(|()| body(&Fx { t, animations }));
    t.probe("special_swipe_reset");
    result
}

/// Runs a scenario with two extra outputs, the first one focused.
fn run_on_outputs<F>(t: &Instance, animations: bool, body: F) -> Step
where
    F: FnOnce(&Fx) -> Step,
{
    let names = [OUT_A.to_string(), OUT_B.to_string()];
    let mut created = Vec::new();
    let result = create_outputs(t, &names, 24000, &mut created).and_then(|()| {
        let reply = t.dispatch(&format!("focusmonitor {OUT_A}"));
        ensure!(reply == "ok", "focusmonitor {OUT_A}: {reply}");
        configure(t, animations)?;
        body(&Fx { t, animations })
    });
    t.probe("special_swipe_reset");
    remove_outputs(t, &created);
    result
}

fn verdict(t: &mut Test, label: &str, result: Step) -> TestResult {
    require_res!(t, label, result)
}

fn thresholds(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run(t, animations, |fx| {
            for opened in [false, true] {
                for cancelled in [false, true] {
                    for forced in [false, true] {
                        for distance in [44.99, 45.0, 150.0] {
                            fx.fixture(opened, forced)?;
                            fx.begin()?;
                            // Deltas accumulate; the first update must not be
                            // treated as a full gesture.
                            fx.update(distance / 2.0)?;
                            fx.update(distance / 2.0)?;
                            fx.preview(opened, forced, distance)?;
                            fx.end(cancelled)?;
                            let committed = distance >= 45.0;
                            let expected_open = if committed { !opened } else { opened };
                            fx.finished(expected_open, forced)?;
                            fx.update(150.0)?;
                            fx.end(!cancelled)?;
                            fx.finished(expected_open, forced)?;
                        }
                    }
                }
            }
            Ok(())
        });
        verdict(t, &format!("thresholds, animations={animations}"), result)?;
    }
    Ok(())
}

fn restart_and_destructor(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run(t, animations, |fx| {
            for opened in [false, true] {
                for forced in [false, true] {
                    for restart in [false, true] {
                        fx.fixture(opened, forced)?;
                        fx.begin()?;
                        // An internal abort must roll back even above the threshold.
                        fx.update(100.0)?;
                        fx.preview(opened, forced, 100.0)?;
                        if restart {
                            fx.begin()?;
                            let s = fx.snapshot()?;
                            ensure_eq!(
                                s.flag("session"),
                                true,
                                "the restart acquired a fresh session"
                            );
                            ensure_eq!(s.flag("forced"), true, "the restart holds rendering");
                            ensure_eq!(
                                s.flag("acquired"),
                                !forced,
                                "the restart did not mistake the old hold for external ownership"
                            );
                            fx.update(100.0)?;
                        }
                        fx.probe("special_swipe_destroy")?;
                        let s = fx.snapshot()?;
                        ensure_eq!(s.flag("gesture_alive"), false, "the gesture destructor ran");
                        ensure_eq!(
                            s.flag("forced"),
                            forced,
                            "the destructor released only its own hold"
                        );
                        ensure_eq!(
                            s.flag("active"),
                            opened,
                            "the destructor rolled back the original visibility"
                        );
                        ensure_eq!(
                            s.flag("visible"),
                            opened,
                            "the destructor restored the workspace visibility"
                        );
                        ensure_near!(
                            s.num("alpha_goal"),
                            if opened { 1.0 } else { 0.0 },
                            "destructor alpha goal"
                        );
                        ensure_near!(
                            s.num("fade_goal"),
                            if opened { 1.0 } else { 0.0 },
                            "destructor fade goal"
                        );
                    }
                }
            }
            Ok(())
        });
        verdict(
            t,
            &format!("restart and destructor, animations={animations}"),
            result,
        )?;
    }
    Ok(())
}

fn replacement_invalidation(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run(t, animations, |fx| {
            for opened in [false, true] {
                for forced in [false, true] {
                    fx.fixture(opened, forced)?;
                    fx.begin()?;
                    fx.update(75.0)?;
                    fx.preview(opened, forced, 75.0)?;
                    // The probe checks the synchronous cleanup before sending
                    // late events and destroying the object.
                    fx.probe("special_swipe_invalidate replace")?;
                    ensure_eq!(
                        fx.snapshot()?.flag("forced"),
                        forced,
                        "a replacement preserves the original external hold"
                    );
                }
            }
            Ok(())
        });
        verdict(
            t,
            &format!("replacement invalidation, animations={animations}"),
            result,
        )?;
    }
    Ok(())
}

fn move_invalidation(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run_on_outputs(t, animations, |fx| {
            for opened in [false, true] {
                for forced in [false, true] {
                    fx.dispatch(&format!("focusmonitor {OUT_A}"))?;
                    fx.fixture(opened, forced)?;
                    fx.begin()?;
                    fx.update(75.0)?;
                    fx.preview(opened, forced, 75.0)?;
                    fx.probe(&format!("special_swipe_invalidate move {OUT_B}"))?;
                    let s = fx.snapshot()?;
                    ensure_eq!(s.flag("active"), true, "the moved special remains active");
                    ensure_near!(
                        s.num("alpha_goal"),
                        1.0,
                        "the moved preview completes alpha IN"
                    );
                    ensure_near!(
                        s.num("offset_goal_x"),
                        0.0,
                        "the moved preview completes offset x IN"
                    );
                    ensure_near!(
                        s.num("offset_goal_y"),
                        0.0,
                        "the moved preview completes offset y IN"
                    );
                }
            }
            Ok(())
        });
        verdict(
            t,
            &format!("move invalidation, animations={animations}"),
            result,
        )?;
    }
    Ok(())
}

fn move_external_state(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run_on_outputs(t, animations, |fx| {
            for opened in [false, true] {
                for forced in [false, true] {
                    for mode in [
                        "alpha",
                        "offset",
                        "both",
                        "animated",
                        "animated-same",
                        "unupdated",
                    ] {
                        fx.dispatch(&format!("focusmonitor {OUT_A}"))?;
                        fx.fixture(opened, forced)?;
                        fx.begin()?;
                        if mode != "unupdated" {
                            fx.update(75.0)?;
                            fx.preview(opened, forced, 75.0)?;
                        }
                        // The destination replacement's callback overrides
                        // state before the gesture's move listener. Unchanged
                        // properties must complete IN independently; external
                        // values, configuration and animations survive.
                        fx.probe(&format!("special_swipe_invalidate move {OUT_B} {mode}"))?;
                        ensure_eq!(
                            fx.snapshot()?.flag("active"),
                            true,
                            "an externally controlled special stays active after the move"
                        );
                        ensure_eq!(
                            fx.snapshot()?.flag("forced"),
                            forced,
                            "the move releases only the gesture hold"
                        );
                    }
                }
            }
            Ok(())
        });
        verdict(
            t,
            &format!("move with external state, animations={animations}"),
            result,
        )?;
    }
    Ok(())
}

fn output_removal(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        for opened in [false, true] {
            for forced in [false, true] {
                let result = run_on_outputs(t, animations, |fx| {
                    fx.fixture(opened, forced)?;
                    fx.begin()?;
                    fx.update(75.0)?;
                    fx.preview(opened, forced, 75.0)?;
                    fx.probe("special_swipe_invalidate remove")
                });
                verdict(
                    t,
                    &format!(
                        "output removal, animations={animations} opened={opened} forced={forced}"
                    ),
                    result,
                )?;
            }
        }
    }
    Ok(())
}

fn reentrant_end(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run(t, animations, |fx| {
            fx.fixture(false, false)?;
            fx.begin()?;
            fx.update(20.0)?;
            fx.preview(false, false, 20.0)?;
            fx.probe("special_swipe_reentrant_end")?;
            fx.preview(false, false, 75.0)?;
            fx.end(false)?;
            fx.finished(true, false)
        });
        verdict(
            t,
            &format!("reentrant end, animations={animations}"),
            result,
        )?;
    }
    Ok(())
}

fn empty_workspace_lifetime(t: &mut Test) -> TestResult {
    for animations in [false, true] {
        let result = run(t, animations, |fx| {
            for opened in [false, true] {
                let distance = if opened { 150.0 } else { 20.0 };
                fx.fixture(opened, false)?;
                fx.begin()?;
                fx.update(distance)?;
                fx.preview(opened, false, distance)?;
                // Remove the fixture's independent strong reference first.
                fx.probe("special_swipe_drop_workspace")?;
                ensure_eq!(
                    fx.snapshot()?.flag("exists"),
                    true,
                    "a live session retains its empty workspace"
                );
                fx.end(false)?;
                let s = fx.snapshot()?;
                ensure_eq!(
                    s.flag("gesture_alive"),
                    true,
                    "the gesture object stays registered"
                );
                ensure_eq!(
                    s.flag("released"),
                    true,
                    "the ended gesture dropped all session references"
                );
                ensure_eq!(
                    s.flag("exists"),
                    false,
                    "the closed empty workspace is released while the gesture stays alive"
                );
                fx.update(150.0)?;
                fx.end(true)?;
                ensure_eq!(
                    fx.snapshot()?.flag("exists"),
                    false,
                    "late events do not recreate the released workspace"
                );
            }
            Ok(())
        });
        verdict(
            t,
            &format!("empty workspace lifetime, animations={animations}"),
            result,
        )?;
    }
    Ok(())
}
