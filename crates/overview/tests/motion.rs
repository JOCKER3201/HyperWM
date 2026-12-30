// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/motion.rs (tests: `springs_settle_at_the_target`,
//   `underdamped_spring_overshoots`, `critical_spring_does_not_overshoot`, `step_is_frame_rate_independent`,
//   `velocity`)
//   crates/hyper-shell-logic/src/test_util.rs (the comparisons, in tests/qt_numbers)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: `motion::step`, `settled` and `SpringState` are hypertk-anim's `spring::step`, `spring::settled` and
// `SpringState`, re-exported (the same functions; the tests below run on them, and `step_is_hypertk_anims_step` checks
// the re-export). The shell's `drawer::Sample` is `motion::Sample`. The tests after `velocity` are HyperWM's own, with
// expected values worked out from the shell's formulas (and, for the springs, from the damped spring's closed form
// solved outside the code), never from running the code under test. The tests of the dismissing drag and of the throws
// (`dismiss_thresholds`, `drag_down_resists`, `carry_outcome`, `carry_close_progress` and their own companions) are
// removed with those gestures (docs/OVERVIEW.md sections 13.2 item 5 and 14).
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14.

mod qt_numbers;

use hyperwm_overview::geometry::Point;
use hyperwm_overview::motion::{self, Sample, Spring, SpringState};
use qt_numbers::{assert_close, assert_fuzzy};

// Recents' motion: Android's springs and finger velocity.

fn run(spring: Spring, from: f64, to: f64, ms: f64) -> SpringState {
    let mut state = SpringState {
        value: from,
        velocity: 0.0,
    };
    let mut t = 0.0;
    while t < ms {
        state = motion::step(
            state.value,
            state.velocity,
            to,
            spring.stiffness,
            spring.damping_ratio,
            16.0,
        );
        t += 16.0;
    }
    state
}

#[test]
fn springs_settle_at_the_target() {
    for spring in [
        motion::DISMISS,
        motion::REFLOW,
        motion::EFFECTS,
        motion::SCROLL,
        Spring {
            stiffness: 200.0,
            damping_ratio: 1.5,
        },
    ] {
        let end = run(spring, 0.0, 100.0, 3000.0);
        assert_fuzzy(end.value, 100.0, 0.01);
        assert!(motion::settled(end.value, end.velocity, 100.0, 0.5));
    }
}

#[test]
fn underdamped_spring_overshoots() {
    let mut state = SpringState {
        value: 0.0,
        velocity: 0.0,
    };
    let mut peak = 0.0_f64;
    let mut t = 0.0;
    while t < 1000.0 {
        state = motion::step(state.value, state.velocity, 100.0, 850.0, 0.65, 4.0);
        peak = peak.max(state.value);
        t += 4.0;
    }
    assert!(peak > 100.0);
}

#[test]
fn critical_spring_does_not_overshoot() {
    let mut state = SpringState {
        value: 0.0,
        velocity: 0.0,
    };
    let mut t = 0.0;
    while t < 1000.0 {
        state = motion::step(state.value, state.velocity, 100.0, 1600.0, 1.0, 4.0);
        assert!(state.value <= 100.0001);
        t += 4.0;
    }
}

#[test]
fn step_is_frame_rate_independent() {
    let coarse = motion::step(0.0, 500.0, 100.0, 850.0, 0.65, 64.0);
    let mut fine = SpringState {
        value: 0.0,
        velocity: 500.0,
    };
    for _ in 0..16 {
        fine = motion::step(fine.value, fine.velocity, 100.0, 850.0, 0.65, 4.0);
    }
    assert_fuzzy(coarse.value, fine.value, 0.001);
    assert_fuzzy(coarse.velocity, fine.velocity, 0.01);
}

#[test]
fn velocity() {
    let sample = |t, x, y| Sample { t, x, y };
    let samples = [
        sample(0.0, 0.0, 0.0),
        sample(10.0, 5.0, -10.0),
        sample(20.0, 10.0, -20.0),
    ];
    let v = motion::velocity(&samples, 80.0);
    assert_fuzzy(v.x, 0.5, 0.0001);
    assert_fuzzy(v.y, -1.0, 0.0001);
    assert_close(motion::velocity(&samples[..1], 80.0).x, 0.0);
}

// ---------------------------------------------------------------------------------------------------------------
// HyperWM's own tests.

#[test]
fn the_springs_are_launcher3s() {
    assert_eq!(
        (motion::DISMISS.stiffness, motion::DISMISS.damping_ratio),
        (850.0, 0.65)
    );
    assert_eq!(
        (motion::REFLOW.stiffness, motion::REFLOW.damping_ratio),
        (2800.0, 0.8)
    );
    assert_eq!(
        (motion::EFFECTS.stiffness, motion::EFFECTS.damping_ratio),
        (1600.0, 1.0)
    );
    assert_eq!(
        (motion::NEW_DESK.stiffness, motion::NEW_DESK.damping_ratio),
        (380.0, 0.8)
    );
    assert_eq!(
        (motion::SCROLL.stiffness, motion::SCROLL.damping_ratio),
        (300.0, 1.0)
    );
    assert_eq!(motion::NEW_DESK_OFFSCREEN_DP, 40.0);
}

#[test]
fn step_is_hypertk_anims_step() {
    // The re-export is the same function and the same types (hypertk-anim documents it as equal to the shell's
    // `motion::step` bit for bit).
    let ours: SpringState = motion::step(3.0, -40.0, 90.0, 850.0, 0.65, 11.0);
    let theirs: hypertk_anim::spring::SpringState =
        hypertk_anim::spring::step(3.0, -40.0, 90.0, 850.0, 0.65, 11.0);
    assert_eq!(ours, theirs);
    assert_eq!(
        motion::settled(1.0, 2.0, 1.2, 0.5),
        hypertk_anim::spring::settled(1.0, 2.0, 1.2, 0.5)
    );
}

// The three regimes of the damped spring, from 0 to 100 over 16 ms, solved in closed form outside the code
// (x(t) of androidx SpringForce with mass 1).
#[test]
fn step_matches_the_closed_forms_of_the_three_regimes() {
    // Critically damped (k 300, ratio 1): (A + B t) e^(-w t), A = -100, B = -100 w.
    let critical = motion::step(0.0, 0.0, 100.0, 300.0, 1.0, 16.0);
    assert_fuzzy(critical.value, 3.199_131_640_043, 1e-9);
    assert_fuzzy(critical.velocity, 363.819_539_715_9, 1e-7);
    // Underdamped (k 850, ratio 0.65), starting at 500 per second.
    let under = motion::step(0.0, 500.0, 100.0, 850.0, 0.65, 16.0);
    assert_fuzzy(under.value, 14.607_243_996_81, 1e-9);
    assert_fuzzy(under.velocity, 1_220.025_883_038, 1e-7);
    // Overdamped (k 200, ratio 1.5).
    let over = motion::step(0.0, 0.0, 100.0, 200.0, 1.5, 16.0);
    assert_fuzzy(over.value, 2.058_683_614_496, 1e-9);
    assert_fuzzy(over.velocity, 230.339_370_187, 1e-7);
    // The shell's first step of REFLOW: one 60 Hz frame.
    let first = motion::step(0.0, 0.0, 100.0, 2800.0, 0.8, 1000.0 / 60.0);
    assert_fuzzy(first.value, 24.130_452_836_914, 1e-9);
    assert_fuzzy(first.velocity, 2_198.556_978_274, 1e-6);
}

#[test]
fn no_time_or_negative_time_leaves_the_spring_where_it_is() {
    for dt in [0.0, -5.0] {
        let state = motion::step(10.0, 5.0, 20.0, 300.0, 1.0, dt);
        assert_eq!(
            state,
            SpringState {
                value: 10.0,
                velocity: 5.0
            }
        );
    }
}

#[test]
fn settled_needs_both_the_distance_and_the_speed() {
    assert!(motion::settled(100.4, 4.9, 100.0, 0.5));
    assert!(
        !motion::settled(100.5, 0.0, 100.0, 0.5),
        "the threshold itself is not close enough"
    );
    assert!(
        !motion::settled(100.0, 5.0, 100.0, 0.5),
        "ten thresholds per second is not slow enough"
    );
    assert!(motion::settled(99.6, -4.9, 100.0, 0.5));
}

#[test]
fn velocity_is_measured_back_over_the_window_from_the_second_to_last_sample() {
    let sample = |t, x, y| Sample { t, x, y };
    let samples = [
        sample(0.0, 0.0, 0.0),
        sample(50.0, 100.0, 0.0),
        sample(100.0, 100.0, 10.0),
        sample(150.0, 130.0, 10.0),
    ];
    // Window 80: the samples within 80 ms of the last are t = 100 (50 ms back); t = 50 is 100 ms back.
    let v = motion::velocity(&samples, 80.0);
    assert_fuzzy(v.x, 30.0 / 50.0, 1e-12);
    assert_fuzzy(v.y, 0.0, 1e-12);
    // Window 100 takes t = 50 in (exactly 100 ms back counts), not t = 0.
    let v = motion::velocity(&samples, 100.0);
    assert_fuzzy(v.x, 30.0 / 100.0, 1e-12);
    assert_fuzzy(v.y, 10.0 / 100.0, 1e-12);
    // A window shorter than the last gap still uses the second to last sample.
    let v = motion::velocity(&samples, 5.0);
    assert_fuzzy(v.x, 30.0 / 50.0, 1e-12);
    // A window as long as the whole gesture takes the first sample.
    let v = motion::velocity(&samples, 1000.0);
    assert_fuzzy(v.x, 130.0 / 150.0, 1e-12);
    assert_fuzzy(v.y, 10.0 / 150.0, 1e-12);
}

#[test]
fn velocity_of_no_time_or_no_samples_is_zero() {
    let sample = |t, x, y| Sample { t, x, y };
    assert_eq!(motion::velocity(&[], 80.0), Point::new(0.0, 0.0));
    // Two samples at the same time, and one that goes back in time.
    assert_eq!(
        motion::velocity(&[sample(10.0, 0.0, 0.0), sample(10.0, 5.0, 5.0)], 80.0),
        Point::new(0.0, 0.0)
    );
    assert_eq!(
        motion::velocity(&[sample(10.0, 0.0, 0.0), sample(5.0, 5.0, 5.0)], 80.0),
        Point::new(0.0, 0.0)
    );
    // Two samples are enough.
    let v = motion::velocity(&[sample(0.0, 0.0, 0.0), sample(4.0, 2.0, -6.0)], 80.0);
    assert_eq!(v, Point::new(0.5, -1.5));
}

// The scrolls of the rows and the covers, and where a carried window goes (docs/OVERVIEW.md sections 13.2 item 5 and
// 14.4.1).

#[test]
fn a_carried_window_moves_to_the_row_under_it_or_goes_back() {
    assert_eq!(motion::carry_outcome(Some(2)), motion::CarryOutcome::Move);
    // The add-desk row (index −1) is a row too: "New desktop".
    assert_eq!(motion::carry_outcome(Some(-1)), motion::CarryOutcome::Move);
    assert_eq!(motion::carry_outcome(Some(0)), motion::CarryOutcome::Move);
    assert_eq!(motion::carry_outcome(None), motion::CarryOutcome::Back);
}

#[test]
fn the_scrolls_rest_within_about_half_a_pixel_in_index_units() {
    assert_eq!(motion::SCROLL_INDEX_THRESHOLD, 0.001);
    // A covers' step of 480 px (a 1920 px wide work area) and a rows' step of 547.2 px (1920 × 1080 at 1 px per dp)
    // turn the threshold into 0.48 px and 0.5472 px: about half a pixel.
    assert_fuzzy(motion::SCROLL_INDEX_THRESHOLD * 480.0, 0.48, 1e-12);
    assert_fuzzy(motion::SCROLL_INDEX_THRESHOLD * 547.2, 0.5472, 1e-12);
    // A scroll by one index with the scroll spring settles at the target within that threshold, as a scroll by 100 px
    // does within 0.5 px (the spring's motion scales with the distance).
    let end = run(motion::SCROLL, 0.0, 1.0, 3000.0);
    assert_fuzzy(end.value, 1.0, motion::SCROLL_INDEX_THRESHOLD);
    assert!(motion::settled(
        end.value,
        end.velocity,
        1.0,
        motion::SCROLL_INDEX_THRESHOLD
    ));
    // Linearity: the same steps over 100 units are the index steps times 100.
    let pixels = run(motion::SCROLL, 0.0, 100.0, 160.0);
    let index = run(motion::SCROLL, 0.0, 1.0, 160.0);
    assert_fuzzy(pixels.value, index.value * 100.0, 1e-9);
    assert_fuzzy(pixels.velocity, index.velocity * 100.0, 1e-7);
}
