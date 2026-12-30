// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/recents_layout.rs (`SIGNIFICANT_MOVE`, `FLING_DP_PER_MS`, `snap_target` and
//   its tests: PagedView's snap, which the rows and the covers keep)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// The snap follows Launcher3's PagedView (AOSP android17-qpr2-release, quickstep), as the shell's file describes it.
//
// PORT: the carousel's layout (`layout`, `Layout`, `Buttons`, `Sides`, `page_spacing`, its constants, `bezier`,
// `curve_scale`, `scroll_to_show`, `fully_visible`, `Key`, `Shown`, `neighbour`, `nearest_toward`) is replaced by the
// rows (`crate::rows`) and the covers (`crate::covers`) of docs/OVERVIEW.md section 13; `wheel_step` was never ported
// (GNOME's behaviour; section 1 item 6). `snap_index` is HyperWM's own: the snap in index units for the rows and the
// covers.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14.

//! Where scrolling settles after a drag: PagedView's snap, in pixels and in the rows' and covers' index units.

use std::cmp::Ordering;

/// PagedView's SIGNIFICANT_MOVE_THRESHOLD.
pub const SIGNIFICANT_MOVE: f64 = 0.4;
/// fling_threshold_velocity (500 dp/s), dp per ms.
pub const FLING_DP_PER_MS: f64 = 0.5;

/// `Math.sign`: -1, 0 or 1; zero and NaN stay as they are.
fn sign(value: f64) -> f64 {
    if value.is_nan() || value == 0.0 {
        value
    } else {
        value.signum()
    }
}

/// The sign of `a - b` as a JavaScript comparator takes it: a difference that is 0 or NaN (two infinities) is a tie.
fn difference(a: f64, b: f64) -> Ordering {
    let difference = a - b;
    if difference > 0.0 {
        Ordering::Greater
    } else if difference < 0.0 {
        Ordering::Less
    } else {
        Ordering::Equal
    }
}

/// Where scrolling settles after a drag released at `current`, begun at `start`, with `velocity` (px/ms, positive
/// towards later tiles): PagedView's snap.
pub fn snap_target(
    snaps: &[f64],
    start: f64,
    current: f64,
    velocity: f64,
    page_size: f64,
    dp: f64,
) -> f64 {
    if snaps.is_empty() {
        return 0.0;
    }
    let nearest = |value: f64| {
        snaps.iter().copied().fold(snaps[0], |best, s| {
            if (s - value).abs() < (best - value).abs() {
                s
            } else {
                best
            }
        })
    };
    let fling = velocity.abs() > FLING_DP_PER_MS * dp;
    let moved = current - start;
    let mut target = nearest(if fling {
        current + velocity * 150.0
    } else {
        current
    });
    let direction = if fling {
        sign(velocity)
    } else if moved.abs() > SIGNIFICANT_MOVE * page_size {
        sign(moved)
    } else {
        0.0
    };
    if direction != 0.0 {
        let from = nearest(start);
        if (target - from) * direction <= 0.0 {
            let mut onward: Vec<f64> = snaps
                .iter()
                .copied()
                .filter(|s| (s - from) * direction > 0.5)
                .collect();
            onward.sort_by(|a, b| difference((a - b) * direction, 0.0));
            if let Some(first) = onward.first() {
                target = *first;
            }
        }
    }
    target
}

/// The index where a drag along the rows or the covers settles (HyperWM's own, on [`snap_target`]): the scroll in
/// index units (`start` when the press began, `current` now), `velocity` in index units per ms towards higher
/// indices, the indices `first..=last`, `step` view pixels per index (`rows::row_step`, `covers::cover_step`), `dp`
/// pixels per dp; a whole index within `[first, last]`.
///
/// The indices are snaps `step` pixels apart, the scrolls and the velocity are taken to pixels by `step`, and the
/// page is one step: a fling is faster than half a dp per ms in pixels, a slow drag goes on past 40 % of a step. A
/// step below one pixel (or not a number) counts as one pixel; `last < first` settles at `first`.
pub fn snap_index(
    start: f64,
    current: f64,
    velocity: f64,
    first: i64,
    last: i64,
    step: f64,
    dp: f64,
) -> f64 {
    if last <= first {
        return first as f64;
    }
    // `f64::max` takes 1 for a step that is not a number.
    let step = step.max(1.0);
    let snaps: Vec<f64> = (first..=last).map(|index| index as f64 * step).collect();
    let target = snap_target(
        &snaps,
        start * step,
        current * step,
        velocity * step,
        step,
        dp,
    );
    (target / step).round().clamp(first as f64, last as f64)
}
