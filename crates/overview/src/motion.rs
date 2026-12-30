// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/motion.rs (the springs' parameters, `step`, `settled`, `velocity`,
//   `CarryOutcome`, `carry_outcome`, and their tests)
//   crates/hyper-shell-logic/src/core/drawer.rs (`Sample`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Springs as Android describes them (androidx SpringForce, used by Launcher3's overview), as the shell's file says.
//
// PORT: `step`, `settled` and `SpringState` are hypertk-anim's `spring::step`, `spring::settled` and `SpringState`,
// the same functions (re-exported; hypertk-anim documents them as equal to this file's bit for bit). The gestures
// docs/OVERVIEW.md section 13.2 item 5 drops are gone: the desk-dismissing drag (`dismiss_commits`, `dismiss_drag`) and
// the throw to close (`carry_close_progress`, `CarryOutcome::Close`); the sideways throw to the next desk
// (`CarryOutcome::Throw`) goes with the carousel, the rows standing vertically. A carried window is dropped on another
// row or goes back. `SCROLL_INDEX_THRESHOLD` is HyperWM's: the scroll springs run in index units.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14. The architect adapted the carry outcome
// to the dropped gestures.

//! The springs, the finger's velocity, and where a carried window goes.

pub use hypertk_anim::spring::{SpringState, settled, step};

use crate::geometry::Point;

/// A spring's stiffness and damping ratio (mass 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub stiffness: f64,
    pub damping_ratio: f64,
}

/// A dismissed tile flying off (Launcher3's task dismiss spring).
pub const DISMISS: Spring = Spring {
    stiffness: 850.0,
    damping_ratio: 0.65,
};
/// Tiles moving to new places (the default of every `SpringValue`).
pub const REFLOW: Spring = Spring {
    stiffness: 2800.0,
    damping_ratio: 0.8,
};
/// Defined by the shell, unused there.
pub const EFFECTS: Spring = Spring {
    stiffness: 1600.0,
    damping_ratio: 1.0,
};
/// A new desk springing in.
pub const NEW_DESK: Spring = Spring {
    stiffness: 380.0,
    damping_ratio: 0.8,
};
/// How far beyond the view's edge a new desk starts, dp.
pub const NEW_DESK_OFFSCREEN_DP: f64 = 40.0;
/// The row scrolling to a snap: the rows' and the covers' scroll springs (docs/OVERVIEW.md section 14).
pub const SCROLL: Spring = Spring {
    stiffness: 300.0,
    damping_ratio: 1.0,
};
/// The rest threshold of the rows' and the covers' scroll springs, which run in index units (rows, covers): about half
/// a pixel over a step of a few hundred pixels, as the carousel's scroller stopped within 0.5 px.
pub const SCROLL_INDEX_THRESHOLD: f64 = 0.001;

/// A finger's sample: time (ms) and position.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    pub t: f64,
    pub x: f64,
    pub y: f64,
}

/// The finger's velocity in px/ms over the last `window` ms, from the second-to-last sample back (`motion::velocity`).
pub fn velocity(samples: &[Sample], window: f64) -> Point {
    if samples.len() < 2 {
        return Point::new(0.0, 0.0);
    }
    let last = samples[samples.len() - 1];
    let mut first = samples[samples.len() - 2];
    let mut i = samples.len() as isize - 3;
    while i >= 0 && last.t - samples[i as usize].t <= window {
        first = samples[i as usize];
        i -= 1;
    }
    let dt = last.t - first.t;
    if dt <= 0.0 {
        return Point::new(0.0, 0.0);
    }
    Point::new((last.x - first.x) / dt, (last.y - first.y) / dt)
}

/// What letting go of a carried window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarryOutcome {
    /// To the row under it (silently: docs/OVERVIEW.md section 13.2 item 5).
    Move,
    /// Back to its row.
    Back,
}

/// The outcome of letting go (`motion::carry_outcome`, as section 13.2 item 5 leaves it): over another row Move, else
/// Back.
pub fn carry_outcome(over_row: Option<i64>) -> CarryOutcome {
    if over_row.is_some() {
        CarryOutcome::Move
    } else {
        CarryOutcome::Back
    }
}
