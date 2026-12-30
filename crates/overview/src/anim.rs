// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/spring.rs (`Spring`, as `SpringValue`)
//   crates/hyper-shell/src/recents/recents_window.rs (`curve_interpolator`, as `Curve`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: HyperTK's `PropertyAnimation` (a tween on one value, its start time and start value taken at its first tick, a
// Behavior restarted at the clock's current time when retargeted; hypertk/src/animation.rs) is `Tween`, stepped by its
// owner with the time (`Tween::tick`) instead of a frame clock. The `FrameAnimation` of `Spring` is `SpringValue::tick`,
// with the same first step of one 60 Hz frame and the same 64 ms cap. `motion::step` and `motion::settled` are
// hypertk-anim's `spring::step` and `spring::settled`, the same functions (hypertk-anim's documentation: "results
// equal hyper-shell-rust's motion::step bit for bit"). Signals (`settled`, `finished`) are return values.
//
// Owner (fleet Overview): written in full by the architect; unit overview-motion keeps it (its tests: spring.rs's
// three, and own tests of `Tween` and `Curve`); docs/OVERVIEW.md section 12.

//! Tweens, springs and the easing curves of the overview's animations.

use std::sync::OnceLock;

use hypertk_anim::{Easing, Interpolator, PathInterpolator};

use crate::motion;
use crate::time::{Time, as_ms};
use crate::transition;

/// An easing curve (Qt's curves as HyperTK's `Easing` has them, and the `EMPHASIZED` Bézier spline).
///
/// The settling's curves of `transition::settle` map as the shell's `curve_interpolator` maps them: Emphasized → the
/// `EMPHASIZED` spline (OutCubic if the path were rejected), AccelerateDecelerate → InOutSine, Overshoot → OutBack 1.2,
/// Decelerate → OutQuad; Launch is OutCubic ([`Curve::LAUNCH`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Curve {
    /// `transition::EMPHASIZED` through `PathInterpolator::from_qml_bezier_curve`.
    Emphasized,
    /// `-(cos(πt) − 1)/2`.
    InOutSine,
    /// `(t−1)²((s+1)(t−1) + s) + 1`.
    OutBack {
        /// `s`: 1.2 for the overshooting settle, Qt's default 1.70158 for the navigation card's scale.
        overshoot: f32,
    },
    /// `1 − (1−t)³`.
    OutCubic,
    /// `t³`.
    InCubic,
    /// `1 − (1−t)²`.
    OutQuad,
    /// `t` (HyperTK's and QML's default).
    Linear,
}

impl Curve {
    /// `Launch`: a tile growing into the screen (OutCubic).
    pub const LAUNCH: Curve = Curve::OutCubic;
    /// `Overshoot`: OutBack with overshoot 1.2 (Launcher3's OVERSHOOT_1_2).
    pub const OVERSHOOT: Curve = Curve::OutBack { overshoot: 1.2 };
    /// Qt's `Easing.OutBack` with its default overshoot (1.70158).
    pub const OUT_BACK: Curve = Curve::OutBack { overshoot: 1.70158 };

    /// The curve at `t` (0 to 1; outside, the curve's end values as HyperTK clamps them; NaN is the start, as HyperTK's
    /// `Easing::value` takes it).
    pub fn value(self, t: f64) -> f64 {
        if t.is_nan() {
            return 0.0;
        }
        let t = t as f32;
        let v = match self {
            Curve::Emphasized => emphasized().interpolate(t.clamp(0.0, 1.0)),
            Curve::InOutSine => Easing::InOutSine.value(t),
            Curve::OutBack { overshoot } => Easing::OutBack { overshoot }.value(t),
            Curve::OutCubic => Easing::OutCubic.value(t),
            Curve::InCubic => Easing::InCubic.value(t),
            Curve::OutQuad => Easing::OutQuad.value(t),
            Curve::Linear => Easing::Linear.value(t),
        };
        f64::from(v)
    }
}

impl From<transition::Easing> for Curve {
    fn from(easing: transition::Easing) -> Curve {
        match easing {
            transition::Easing::Emphasized => Curve::Emphasized,
            transition::Easing::AccelerateDecelerate => Curve::InOutSine,
            transition::Easing::Overshoot => Curve::OVERSHOOT,
            transition::Easing::Decelerate => Curve::OutQuad,
        }
    }
}

/// The `EMPHASIZED` spline's interpolator, made once.
fn emphasized() -> &'static Interpolator {
    static EMPHASIZED: OnceLock<Interpolator> = OnceLock::new();
    EMPHASIZED.get_or_init(|| {
        let points: Vec<f32> = transition::EMPHASIZED.iter().map(|&v| v as f32).collect();
        PathInterpolator::from_qml_bezier_curve(&points)
            .map(Interpolator::from)
            .unwrap_or_else(|_| Interpolator::from(Easing::OutCubic))
    })
}

/// Where a [`Tween`] is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TweenState {
    Idle,
    /// Started; the next tick takes the start time and the start value.
    Pending,
    Running {
        start: Time,
        from: f64,
    },
}

/// A HyperTK `PropertyAnimation` of one `f64`: `start(to)` animates the owner's value to `to` over `duration_ms` along
/// `curve`, from the value it has at the first tick after the start (or from the fixed [`Tween::with_from`]); the first
/// tick shows the start value. [`Tween::behavior_to`] is a `Behavior`: retargeted while it runs, it restarts at the
/// current time from the current value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tween {
    /// The duration in ms.
    pub duration_ms: f64,
    /// The curve.
    pub curve: Curve,
    from: Option<f64>,
    to: f64,
    state: TweenState,
}

impl Tween {
    /// An idle tween of `duration_ms` along `curve`.
    pub fn new(duration_ms: f64, curve: Curve) -> Tween {
        Tween {
            duration_ms,
            curve,
            from: None,
            to: 0.0,
            state: TweenState::Idle,
        }
    }

    /// The same tween with a fixed start value (`set_from`): every start begins there.
    pub fn with_from(mut self, from: f64) -> Tween {
        self.from = Some(from);
        self
    }

    /// Starts it (over again when it runs: HyperTK's `start` and `restart`) towards `to`.
    pub fn start(&mut self, to: f64) {
        self.to = to;
        self.state = TweenState::Pending;
    }

    /// A Behavior's retarget to `to` at `now` with the value `current`: while it runs it restarts at `now` from
    /// `current` (it moves on the next tick), else it starts at the next tick. No change when `to` is the value
    /// already aimed at while running.
    pub fn behavior_to(&mut self, now: Time, current: f64, to: f64) {
        match self.state {
            TweenState::Running { .. } | TweenState::Pending if self.to == to => {}
            TweenState::Running { .. } => {
                self.to = to;
                self.state = TweenState::Running {
                    start: now,
                    from: current,
                };
            }
            _ => {
                if current == to {
                    return;
                }
                self.to = to;
                self.state = TweenState::Pending;
            }
        }
    }

    /// Stops it where it is.
    pub fn stop(&mut self) {
        self.state = TweenState::Idle;
    }

    /// Stops it and puts the value at its end (`complete()`), if it ran.
    pub fn complete(&mut self, value: &mut f64) {
        if self.running() {
            *value = self.to;
            self.state = TweenState::Idle;
        }
    }

    /// Whether it runs (started and not finished).
    pub fn running(&self) -> bool {
        self.state != TweenState::Idle
    }

    /// The value it goes to.
    pub fn to(&self) -> f64 {
        self.to
    }

    /// One tick at `now`: steps `value`. Returns true on the tick it finishes (its `finished` signal).
    pub fn tick(&mut self, now: Time, value: &mut f64) -> bool {
        let (start, from) = match self.state {
            TweenState::Idle => return false,
            TweenState::Pending => {
                let from = self.from.unwrap_or(*value);
                self.state = TweenState::Running { start: now, from };
                (now, from)
            }
            TweenState::Running { start, from } => (start, from),
        };
        let elapsed = as_ms(now.saturating_sub(start));
        if self.duration_ms <= 0.0 || elapsed >= self.duration_ms {
            *value = self.to;
            self.state = TweenState::Idle;
            return true;
        }
        let t = elapsed / self.duration_ms;
        *value = from + (self.to - from) * self.curve.value(t);
        false
    }
}

/// The step of a spring's first tick after a (re)start, ms (one frame at 60 Hz).
pub const FIRST_STEP_MS: f64 = 1000.0 / 60.0;

/// The longest step of one tick, ms (`Math.min(64, frameTime * 1000)`).
pub const MAX_STEP_MS: f64 = 64.0;

/// What one [`SpringValue::tick`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpringTick {
    /// It was at rest (not running).
    Idle,
    /// It moved and runs on.
    Moved,
    /// It reached its target and stopped (its `settled` signal).
    Settled,
}

/// The shell's `Spring` element (`Spring.qml`): a value that moves to its target on an Android spring. Set the target
/// with [`SpringValue::set_target`] (the binding's new value) to animate (with `animated` off, to be there at once),
/// [`SpringValue::jump`] to be at the target at once. `velocity` is in units per second. Each tick steps it with
/// `spring::step(value, velocity, target, stiffness, damping_ratio, dt)`, `dt` one 60 Hz frame on the first tick after
/// a (re)start and `min(64, frame ms)` after, until `spring::settled(.., threshold)`; then it is the target, the
/// velocity 0, and the tick returns [`SpringTick::Settled`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringValue {
    /// `value`.
    pub value: f64,
    /// `target`.
    pub target: f64,
    /// `velocity`, units per second.
    pub velocity: f64,
    /// `stiffness` (default `REFLOW`'s).
    pub stiffness: f64,
    /// `dampingRatio` (default `REFLOW`'s).
    pub damping_ratio: f64,
    /// `threshold`: close enough to stop, in the value's units (default 0.5).
    pub threshold: f64,
    /// `animated`: off, a new target is reached at once (default true).
    pub animated: bool,
    running: bool,
    last_tick: Option<Time>,
}

impl Default for SpringValue {
    fn default() -> Self {
        SpringValue::new()
    }
}

impl SpringValue {
    /// At 0, `REFLOW`'s spring.
    pub fn new() -> SpringValue {
        SpringValue {
            value: 0.0,
            target: 0.0,
            velocity: 0.0,
            stiffness: motion::REFLOW.stiffness,
            damping_ratio: motion::REFLOW.damping_ratio,
            threshold: 0.5,
            animated: true,
            running: false,
            last_tick: None,
        }
    }

    /// At 0 with `params`.
    pub fn with(params: motion::Spring) -> SpringValue {
        let mut spring = SpringValue::new();
        spring.use_spring(params);
        spring
    }

    /// `running`.
    pub fn running(&self) -> bool {
        self.running
    }

    /// The binding of `target` gives `target` (`onTargetChanged` when it changed): with `animated` off it jumps there,
    /// else it starts moving unless it is at rest there.
    pub fn set_target(&mut self, target: f64) {
        if self.target == target {
            return;
        }
        self.target = target;
        if !self.animated {
            self.jump(None);
        } else if !self.at_rest() {
            self.start();
        }
    }

    /// `jump(to)`: at the target at once, or at `to` (which then is the target, replacing a binding).
    pub fn jump(&mut self, to: Option<f64>) {
        if let Some(to) = to {
            self.target = to;
        }
        self.stop_frames();
        self.value = self.target;
        self.velocity = 0.0;
    }

    /// `animate(to, v)`: to `to`, starting with velocity `v` (units per second) when given; the frames start over.
    pub fn animate(&mut self, to: f64, velocity: Option<f64>) {
        if let Some(velocity) = velocity {
            self.velocity = velocity;
        }
        self.target = to;
        self.restart_frames();
    }

    /// `offset(delta)`: moves the value by `delta` and lets it spring back to the target from there.
    pub fn offset(&mut self, delta: f64) {
        self.value += delta;
        if !self.at_rest() {
            self.start();
        }
    }

    /// `use(spring)`: its stiffness and damping ratio.
    pub fn use_spring(&mut self, params: motion::Spring) {
        self.stiffness = params.stiffness;
        self.damping_ratio = params.damping_ratio;
    }

    /// `Motion.settled(value, velocity, target, threshold)` now.
    pub fn at_rest(&self) -> bool {
        hypertk_anim::spring::settled(self.value, self.velocity, self.target, self.threshold)
    }

    /// One frame at `now`.
    pub fn tick(&mut self, now: Time) -> SpringTick {
        if !self.running {
            return SpringTick::Idle;
        }
        let dt = match self.last_tick {
            None => FIRST_STEP_MS,
            Some(last) => MAX_STEP_MS.min(as_ms(now.saturating_sub(last))),
        };
        self.last_tick = Some(now);
        let next = hypertk_anim::spring::step(
            self.value,
            self.velocity,
            self.target,
            self.stiffness,
            self.damping_ratio,
            dt,
        );
        if hypertk_anim::spring::settled(next.value, next.velocity, self.target, self.threshold) {
            self.value = self.target;
            self.velocity = 0.0;
            self.stop_frames();
            SpringTick::Settled
        } else {
            self.value = next.value;
            self.velocity = next.velocity;
            SpringTick::Moved
        }
    }

    /// Qt's `frames.start()`: nothing while it runs.
    fn start(&mut self) {
        if !self.running {
            self.restart_frames();
        }
    }

    /// `frames.restart()`: the next tick is a first tick.
    fn restart_frames(&mut self) {
        self.running = true;
        self.last_tick = None;
    }

    fn stop_frames(&mut self) {
        self.running = false;
        self.last_tick = None;
    }
}
