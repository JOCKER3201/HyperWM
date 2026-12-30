// HyperWM: the windows' flights (docs/OVERVIEW.md section 13.2 item 12). The bottom-edge
// swipe and the atomic opening move every window of the running desk from its place on screen to its cover, instead of
// shrinking the desk as one tile; position, size and turn are interpolated with the settle curves and springs of
// `transition` (ported from hyper-shell), and the rows above and below come in with the swipe's attach progress. A
// launch flies the launched desk's windows back from their covers to their places. Part of hyperwm-overview,
// Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14. The architect wrote the signatures.

//! The windows' flights between their places on screen and their covers, as pure functions.

use crate::covers::CoverPose;
use crate::geometry::Size;
use crate::transition::clamp;

/// How far past the covers an overshooting settle carries the windows, at most: the progress is clamped to
/// `[0, MAX_PROGRESS]`, as the carousel's live tile passed its place by at most half the way (hyper-shell's
/// `transition::place` clamped its progress to 1.5).
pub const MAX_PROGRESS: f64 = 1.5;

/// The pose of a window of the anchor row at `progress`: its place on screen (`place`, facing the viewer) at 0, its
/// cover (`cover`) at 1, position, size and turn interpolated linearly in between. An overshooting settle
/// (OVERSHOOT_1_2) carries it a little past its cover (up to [`MAX_PROGRESS`]), as the carousel's tiles passed their
/// places; a finger beyond the overview point keeps the progress at 1, and the resistance of
/// `transition::resistance` then applies to the whole row instead (`Overview::update_rows`).
pub fn flight_pose(place: CoverPose, cover: CoverPose, progress: f64) -> CoverPose {
    place.lerp(cover, clamp(progress, 0.0, MAX_PROGRESS))
}

/// How far, in view pixels, a row other than the anchor row is pushed out of the view vertically while the rows are
/// not attached (`attach` 0: out of sight beyond the view's edge on its side, 1: at its place); `side` is +1 for a row
/// above the anchor row, -1 for one below. The result is the row's vertical offset: negative (upwards) for a row
/// above, positive for one below, `(1 − attach)` times the view's height, which takes any row that shows in part at
/// the view's edge out of sight (as the carousel pushed the tiles beside the running one out by the view's width).
pub fn entry_shift(attach: f64, side: f64, view: Size) -> f64 {
    let side = if side > 0.0 {
        1.0
    } else if side < 0.0 {
        -1.0
    } else {
        0.0
    };
    -side * (1.0 - clamp(attach, 0.0, 1.0)) * view.height
}
