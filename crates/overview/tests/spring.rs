// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/spring.rs (tests: `a_new_target_steps_frame_by_frame_as_motion_step_with_the_first_frame_one_60th`,
//   `it_settles_at_the_threshold_on_the_target_and_emits_once`, `jump_animate_offset_and_animated_off`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the shell's `Spring` is `SpringValue`: its props are fields, a binding's new value is `set_target`, the
// frames of a headless window are `tick(now)`, `running` is `running()`, the `settled` signal is the tick's result
// `SpringTick::Settled`. `jump_animate_offset_and_animated_off` loses the binding part (there is no binding: the
// target is a field, and `jump(Some(to))` replaces it). The tests after it are HyperWM's own, expected values from
// the shell's `Spring.qml` code and the `motion::step` function.
//
// Owner (fleet Overview): unit overview-motion; docs/OVERVIEW.md section 12.6.

use std::time::Duration;

use hyperwm_overview::anim::{FIRST_STEP_MS, MAX_STEP_MS, SpringTick, SpringValue};
use hyperwm_overview::motion;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[test]
fn a_new_target_steps_frame_by_frame_as_motion_step_with_the_first_frame_one_60th() {
    // Spring.qml: each frame Motion.step(value, velocity, target, stiffness, dampingRatio, min(64, frameTime)).
    let mut spring = SpringValue::new();
    assert_eq!(spring.stiffness, motion::REFLOW.stiffness);
    assert_eq!(spring.damping_ratio, motion::REFLOW.damping_ratio);
    assert_eq!(spring.threshold, 0.5);
    spring.set_target(100.0);
    assert!(
        spring.running(),
        "a target away from the value starts the frames"
    );
    assert_eq!(spring.value, 0.0);
    // The first tick after the start steps by 16.67 ms (PORT line), whatever the clock's delta.
    assert_eq!(spring.tick(ms(1010)), SpringTick::Moved);
    let first = motion::step(0.0, 0.0, 100.0, 2800.0, 0.8, FIRST_STEP_MS);
    assert_eq!(spring.value, first.value);
    assert_eq!(spring.velocity, first.velocity);
    // Then the frame's own time.
    assert_eq!(spring.tick(ms(1030)), SpringTick::Moved);
    let second = motion::step(first.value, first.velocity, 100.0, 2800.0, 0.8, 20.0);
    assert_eq!(spring.value, second.value);
    // A long frame steps by 64 ms at most.
    let outcome = spring.tick(ms(1230));
    let third = motion::step(second.value, second.velocity, 100.0, 2800.0, 0.8, 64.0);
    if motion::settled(third.value, third.velocity, 100.0, 0.5) {
        assert_eq!(outcome, SpringTick::Settled);
        assert_eq!(spring.value, 100.0);
    } else {
        assert_eq!(outcome, SpringTick::Moved);
        assert_eq!(spring.value, third.value);
    }
}

#[test]
fn it_settles_at_the_threshold_on_the_target_and_emits_once() {
    let mut spring = SpringValue::new();
    let mut settled = 0;
    spring.set_target(10.0);
    // Expected: step the same way until motion::settled holds.
    let (mut value, mut velocity) = (0.0, 0.0);
    let mut t = 1000;
    let mut first = true;
    let mut frames = 0;
    loop {
        t += 16;
        let outcome = spring.tick(ms(t));
        frames += 1;
        let dt = if first { FIRST_STEP_MS } else { 16.0 };
        first = false;
        let next = motion::step(value, velocity, 10.0, 2800.0, 0.8, dt);
        if motion::settled(next.value, next.velocity, 10.0, 0.5) {
            assert_eq!(outcome, SpringTick::Settled);
            settled += 1;
            break;
        }
        assert_eq!(outcome, SpringTick::Moved);
        (value, velocity) = (next.value, next.velocity);
        assert_eq!(spring.value, value);
        assert!(frames < 200, "it settles");
    }
    assert_eq!(spring.value, 10.0);
    assert_eq!(spring.velocity, 0.0);
    assert!(!spring.running());
    assert_eq!(settled, 1);
    assert_eq!(spring.tick(ms(t + 16)), SpringTick::Idle, "emitted once");
    assert_eq!(spring.value, 10.0);
}

#[test]
fn jump_animate_offset_and_animated_off() {
    let mut spring = SpringValue::new();
    // jump(None): the value is at the target at once (the shell's binding gave 5).
    spring.set_target(5.0);
    spring.jump(None);
    assert_eq!(spring.value, 5.0);
    // jump(to): the value is there at once and `to` is the target.
    spring.jump(Some(30.0));
    assert_eq!(spring.target, 30.0);
    assert_eq!((spring.value, spring.velocity), (30.0, 0.0));
    assert!(!spring.running());

    // animate(to, v): starts with the velocity given (units per second).
    spring.use_spring(motion::SCROLL);
    assert_eq!(spring.stiffness, 300.0);
    assert_eq!(spring.damping_ratio, 1.0);
    spring.animate(0.0, Some(-500.0));
    assert_eq!(spring.velocity, -500.0);
    assert_eq!(spring.tick(ms(1016)), SpringTick::Moved);
    let step = motion::step(30.0, -500.0, 0.0, 300.0, 1.0, FIRST_STEP_MS);
    assert_eq!(spring.value, step.value);
    spring.jump(None);

    // offset(delta): the value moves and springs back to the target.
    spring.offset(40.0);
    assert_eq!(spring.value, 40.0);
    assert!(spring.running());
    assert_eq!(spring.tick(ms(1032)), SpringTick::Moved);
    let back = motion::step(40.0, 0.0, 0.0, 300.0, 1.0, FIRST_STEP_MS);
    assert_eq!(spring.value, back.value);
    spring.jump(None);
    // A small offset within the threshold does not start it.
    spring.offset(0.2);
    assert!(!spring.running());
    spring.jump(None);

    // animated off: a new target is reached at once.
    spring.animated = false;
    spring.set_target(12.0);
    assert_eq!(spring.value, 12.0);
    assert!(!spring.running());
}

// ---------------------------------------------------------------------------------------------------------------
// HyperWM's own tests.

#[test]
fn the_steps_are_a_sixtieth_and_64_ms() {
    assert_eq!(FIRST_STEP_MS, 1000.0 / 60.0);
    assert_eq!(MAX_STEP_MS, 64.0);
}

#[test]
fn a_spring_with_params_uses_them_and_starts_at_rest_at_zero() {
    let spring = SpringValue::with(motion::DISMISS);
    assert_eq!(spring.stiffness, 850.0);
    assert_eq!(spring.damping_ratio, 0.65);
    assert_eq!(
        (spring.value, spring.target, spring.velocity),
        (0.0, 0.0, 0.0)
    );
    assert!(spring.animated);
    assert!(!spring.running());
    assert!(spring.at_rest());
    assert_eq!(SpringValue::default(), SpringValue::new());
}

#[test]
fn a_tick_at_rest_does_nothing() {
    let mut spring = SpringValue::new();
    assert_eq!(spring.tick(ms(5)), SpringTick::Idle);
    spring.jump(Some(3.0));
    assert_eq!(spring.tick(ms(21)), SpringTick::Idle);
    assert_eq!(spring.value, 3.0);
}

#[test]
fn a_target_is_not_taken_twice_and_one_within_the_threshold_does_not_start() {
    let mut spring = SpringValue::new();
    spring.set_target(0.0);
    assert!(!spring.running());
    // Within the threshold of the value and at rest: the target changes, nothing moves (Spring.qml's
    // `onTargetChanged` starts the frames only when not at rest).
    spring.set_target(0.3);
    assert_eq!(spring.target, 0.3);
    assert!(!spring.running());
    assert_eq!(spring.value, 0.0);
    // Past it, it runs; a second target while it runs does not restart the frames.
    spring.set_target(50.0);
    assert!(spring.running());
    assert_eq!(spring.tick(ms(100)), SpringTick::Moved);
    let first = motion::step(0.0, 0.0, 50.0, 2800.0, 0.8, FIRST_STEP_MS);
    assert_eq!(spring.value, first.value);
    spring.set_target(80.0);
    assert_eq!(spring.tick(ms(110)), SpringTick::Moved);
    let second = motion::step(first.value, first.velocity, 80.0, 2800.0, 0.8, 10.0);
    assert_eq!(
        spring.value, second.value,
        "the next step is the clock's, not a first frame again"
    );
}

#[test]
fn animate_restarts_the_frames_and_keeps_the_velocity_when_none_is_given() {
    let mut spring = SpringValue::new();
    spring.set_target(100.0);
    assert_eq!(spring.tick(ms(0)), SpringTick::Moved);
    assert_eq!(spring.tick(ms(16)), SpringTick::Moved);
    let (value, velocity) = (spring.value, spring.velocity);
    assert!(velocity > 0.0);
    // `animate(to)` with no velocity keeps the one it has; the next tick is a first frame again.
    spring.animate(40.0, None);
    assert_eq!(spring.velocity, velocity);
    assert_eq!(spring.target, 40.0);
    assert_eq!(spring.tick(ms(400)), SpringTick::Moved);
    let step = motion::step(value, velocity, 40.0, 2800.0, 0.8, FIRST_STEP_MS);
    assert_eq!(spring.value, step.value);
    assert_eq!(spring.velocity, step.velocity);
    // `animate` starts a spring that is at rest, too, even to where it is.
    let mut rest = SpringValue::new();
    rest.animate(0.0, None);
    assert!(rest.running());
    assert_eq!(rest.tick(ms(7)), SpringTick::Settled);
    assert!(!rest.running());
}

#[test]
fn offset_while_running_does_not_restart_the_frames() {
    let mut spring = SpringValue::new();
    spring.set_target(100.0);
    assert_eq!(spring.tick(ms(0)), SpringTick::Moved);
    let before = (spring.value, spring.velocity);
    spring.offset(10.0);
    assert_eq!(spring.value, before.0 + 10.0);
    // The next step is for the time since the last tick, 8 ms.
    assert_eq!(spring.tick(ms(8)), SpringTick::Moved);
    let step = motion::step(before.0 + 10.0, before.1, 100.0, 2800.0, 0.8, 8.0);
    assert_eq!(spring.value, step.value);
}

#[test]
fn a_tick_that_goes_back_in_time_steps_by_nothing() {
    let mut spring = SpringValue::new();
    spring.set_target(100.0);
    assert_eq!(spring.tick(ms(100)), SpringTick::Moved);
    let before = (spring.value, spring.velocity);
    assert_eq!(spring.tick(ms(90)), SpringTick::Moved);
    assert_eq!((spring.value, spring.velocity), before);
}

#[test]
fn the_threshold_decides_when_it_settles() {
    // A critically damped scroll to 100 with a threshold of 10 stops sooner than with 0.5.
    let ticks_until_settled = |threshold: f64| {
        let mut spring = SpringValue::with(motion::SCROLL);
        spring.threshold = threshold;
        spring.set_target(100.0);
        let mut count = 0;
        let mut t = 0;
        loop {
            t += 16;
            count += 1;
            if spring.tick(ms(t)) == SpringTick::Settled {
                return (count, spring.value);
            }
            assert!(count < 1000);
        }
    };
    let (loose, loose_value) = ticks_until_settled(10.0);
    let (tight, tight_value) = ticks_until_settled(0.5);
    assert!(loose < tight, "{loose} < {tight}");
    assert_eq!((loose_value, tight_value), (100.0, 100.0));
}
