// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/transition.rs (its constants, `clamp`, `lerp`, `drag_length`,
//   `swipe_progress`, `max_shift`, `swipe_shift`, `resist_fraction`, `ResistParams`, `Resistance`, `RESIST_PHONE`,
//   `RESIST_LARGE`, `resistance`, `resisted`, `Target`, `Easing`, `Settle`, `settle`, and their tests)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// How the overview comes and goes follows Launcher3's swipe-up handler (AOSP android17-qpr2-release, quickstep
// AbsSwipeUpHandler.java and BaseContainerInterface.java), as the shell's file describes it.
//
// PORT: the live tile's `place` (the running desk shrinking as one tile, its neighbours pushed out) is replaced by the
// windows' flights (`crate::flight`, docs/OVERVIEW.md section 13.2 item 12); the settle, the attach, the drag length,
// the shift and the resistance past the overview point stay and drive the flights.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

//! The transition between the running desk and the overview: the drag length, resistance past the overview point,
//! and the settling after the finger lifts.

use crate::geometry::{Rect, Size};
use crate::js::round;

/// AbsSwipeUpHandler's MAX_SWIPE_DURATION, ms.
pub const MAX_SWIPE_DURATION: f64 = 350.0;
/// RECENTS_ATOMIC_LAUNCHING_DURATION, ms.
pub const ATOMIC_DURATION: f64 = 500.0;
/// RECENTS_ATTACH_DURATION, ms.
pub const ATTACH_DURATION: f64 = 300.0;
/// MIN_PROGRESS_FOR_OVERVIEW.
pub const MIN_PROGRESS_FOR_OVERVIEW: f64 = 0.7;
/// SWIPE_DURATION_MULTIPLIER: `min(1/0.7, 1/0.3)`.
pub const SWIPE_DURATION_MULTIPLIER: f64 =
    (1.0 / MIN_PROGRESS_FOR_OVERVIEW).min(1.0 / (1.0 - MIN_PROGRESS_FOR_OVERVIEW));
/// quickstep_fling_threshold_speed, dp per ms.
pub const FLING_SPEED: f64 = 0.5;
/// QuickstepTransitionManager.RECENTS_LAUNCH_DURATION, ms.
pub const LAUNCH_DURATION: f64 = 336.0;
/// Interpolators.EMPHASIZED as a Qt Bézier spline (control point, control point, end point per segment).
pub const EMPHASIZED: [f64; 12] = [
    0.05, 0.0, 0.133333, 0.06, 0.166666, 0.4, 0.208333, 0.82, 0.25, 1.0, 1.0, 1.0,
];

/// `value` within `[low, high]` (`low.max(high.min(value))`).
pub fn clamp(value: f64, low: f64, high: f64) -> f64 {
    low.max(high.min(value))
}

/// `from + (to − from)·t`.
pub fn lerp(from: f64, to: f64, t: f64) -> f64 {
    from + (to - from) * t
}

/// How far the finger goes up for the running tile to reach its place: `max(1, view_h − tile_bottom +
/// max(0, bottom_inset))`.
pub fn drag_length(view_height: f64, tile_bottom: f64, bottom_inset: f64) -> f64 {
    1.0_f64.max(view_height - tile_bottom + 0.0_f64.max(bottom_inset))
}

/// The progress of a finger up from the bottom edge by `up` pixels (not used by the overview, as in the shell).
pub fn swipe_progress(up: f64, length: f64) -> f64 {
    clamp(up / 1.0_f64.max(length), 0.0, 1.0)
}

/// How far the shift goes past the overview: `max(1, screen_h / max(1, length))`.
pub fn max_shift(screen_height: f64, length: f64) -> f64 {
    1.0_f64.max(screen_height / 1.0_f64.max(length))
}

/// `clamp(up / max(1, L), 0, max(1, M))`.
pub fn swipe_shift(up: f64, length: f64, max: f64) -> f64 {
    clamp(up / 1.0_f64.max(length), 0.0, 1.0_f64.max(max))
}

/// 0 up to the overview point, then `clamp((s − 1)/(M − 1), 0, 1)`.
pub fn resist_fraction(shift: f64, max: f64) -> f64 {
    if shift <= 1.0 || max <= 1.0 {
        0.0
    } else {
        clamp((shift - 1.0) / (max - 1.0), 0.0, 1.0)
    }
}

/// AnimatorControllerWithResistance's parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResistParams {
    pub start_resist: f64,
    pub max_resist: f64,
    pub translation: f64,
    pub stop_at_top: bool,
}

/// A resistance: a scale about the anchor's centre and a vertical translation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resistance {
    pub scale: f64,
    pub translate_y: f64,
}

/// On a phone.
pub const RESIST_PHONE: ResistParams = ResistParams {
    start_resist: 0.75,
    max_resist: 0.5,
    translation: 1.0,
    stop_at_top: false,
};

/// On a large screen.
pub const RESIST_LARGE: ResistParams = ResistParams {
    start_resist: 1.0,
    max_resist: 0.7,
    translation: 1.0,
    stop_at_top: true,
};

/// The resistance at `fraction` (`transition::resistance`).
pub fn resistance(
    fraction: f64,
    anchor: &Rect,
    view: &Size,
    length: f64,
    large: bool,
) -> Resistance {
    let t = clamp(fraction, 0.0, 1.0);
    if t <= 0.0 || anchor.height <= 0.0 {
        return Resistance {
            scale: 1.0,
            translate_y: 0.0,
        };
    }
    let params = if large { RESIST_LARGE } else { RESIST_PHONE };
    let centre_y = anchor.y + anchor.height / 2.0;
    let end_top = centre_y - anchor.height * params.max_resist / 2.0;
    // The scale's rate on the way in, per pixel of finger: from the full view down to the overview's tile.
    let rate = (view.height / anchor.height - 1.0) / 1.0_f64.max(length);
    // What the scale would come to at the top of the screen without resistance.
    let end_scale = 1.0 - rate * (anchor.y + anchor.height);
    let progress_of = |scale: f64| {
        if end_scale == 1.0 {
            0.0
        } else {
            (scale - 1.0) / (end_scale - 1.0)
        }
    };
    let start_resist = progress_of(params.start_resist);
    let max_resist = progress_of(params.max_resist);
    let stop_resist = if params.stop_at_top && end_top > 0.0 {
        1.0 - anchor.y / end_top
    } else {
        1.0
    };
    let resisted = if t <= start_resist {
        t
    } else if t >= stop_resist {
        max_resist
    } else {
        let r = (t - start_resist) / (stop_resist - start_resist);
        start_resist + (1.0 - (1.0 - r) * (1.0 - r)) * (max_resist - start_resist)
    };
    Resistance {
        scale: 1.0 + (end_scale - 1.0) * resisted.min(max_resist),
        translate_y: -end_top * params.translation * t,
    }
}

/// `rect` scaled about the anchor's centre, then moved by `translate_y`.
pub fn resisted(rect: &Rect, anchor: &Rect, effect: &Resistance) -> Rect {
    if effect.scale == 1.0 && effect.translate_y == 0.0 {
        return *rect;
    }
    let cx = anchor.x + anchor.width / 2.0;
    let cy = anchor.y + anchor.height / 2.0;
    Rect {
        x: cx + (rect.x - cx) * effect.scale,
        y: cy + (rect.y - cy) * effect.scale + effect.translate_y,
        width: rect.width * effect.scale,
        height: rect.height * effect.scale,
    }
}

/// How a swipe ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// To the overview.
    Recents,
    /// Back to the screen (the previous desk).
    Previous,
    /// Back to the screen (nothing).
    None,
}

/// The curve of the settling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Emphasized,
    AccelerateDecelerate,
    /// OVERSHOOT_1_2, to the carousel.
    Overshoot,
    Decelerate,
}

/// The settling: the progress it goes to, its duration in ms and its curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settle {
    pub to: f64,
    pub duration: f64,
    pub easing: Easing,
}

/// The animation that settles the overview after the finger lifts (`transition::settle`).
pub fn settle(
    target: Target,
    current: f64,
    velocity: f64,
    length: f64,
    large: bool,
    atomic: bool,
    dp: Option<f64>,
) -> Settle {
    let to = if target == Target::Recents { 1.0 } else { 0.0 };
    if atomic && to == 1.0 {
        return Settle {
            to: 1.0,
            duration: ATOMIC_DURATION,
            easing: Easing::Emphasized,
        };
    }
    let mut duration = MAX_SWIPE_DURATION;
    // `dp ?? 1`
    let fling = velocity.abs() > FLING_SPEED * dp.unwrap_or(1.0);
    if !fling {
        duration = MAX_SWIPE_DURATION
            .min(round((to - current) * MAX_SWIPE_DURATION * SWIPE_DURATION_MULTIPLIER).abs());
    } else if length > 0.0 {
        // The page's snap velocity roughly matches the fling's: twice the time the fling would take to cover the
        // distance left.
        let base = round(((to - current) * length / velocity).abs());
        duration = MAX_SWIPE_DURATION.min(2.0 * base);
    }
    let easing = if to == 1.0 {
        if large {
            Easing::AccelerateDecelerate
        } else {
            Easing::Overshoot
        }
    } else {
        Easing::Decelerate
    };
    Settle {
        to,
        duration: 0.0_f64.max(duration),
        easing,
    }
}
