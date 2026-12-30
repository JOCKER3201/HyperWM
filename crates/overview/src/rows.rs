// HyperWM: desks as rows stacked vertically (docs/OVERVIEW.md sections 13.1 item 2, 13.2
// items 8 and 9): the selected desk's row centred vertically, the rows above and below partly visible, smaller and
// dimmed, the empty add-desk row after the last, Clear all at the work area's top-right, the dimming layer. Written
// from that description alone. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14. The architect wrote the types, the
// constant of section 13.2 item 9 and the signatures; the unit writes the geometry and its tests.

//! The rows: where each row stands, how big and how dimmed it is, its band, Clear all's place and the dimming.
//!
//! A row's index is its desk's index in `Overview::desks`: a higher index is a lower desk number and stands above
//! (wheel up and the Up key go to it: docs/OVERVIEW.md section 13.2 item 4); the add-desk row is index -1, below index
//! 0. The rows' scroll is the fractional row index in the middle of the view; a row's `offset` is its index minus that.

use crate::covers::{SELECTED_HEIGHT, SELECTED_WIDTH, SIDE_COVERS, STRIP};
use crate::geometry::{Point, Rect, Size};
use crate::scene::Transform;

/// The dimming layer between the wallpaper and the rows: the theme's scrim colour at about this opacity once the
/// overview is in (docs/OVERVIEW.md section 13.2 item 9; tuned by eye; blur only once the renderer has it).
pub const DIM_OPACITY: f64 = 0.4;

/// The rows above and below the middle one are scaled to this (HyperWM's starting value, tuned by eye once the
/// renderer draws them).
pub const NEIGHBOUR_SCALE: f64 = 0.6;
/// The rows above and below the middle one are dimmed by this: the scene draws them at `1 − NEIGHBOUR_DIM` of their
/// opacity.
pub const NEIGHBOUR_DIM: f64 = 0.5;
/// The room above a row's covers for its label chip, dp: the shell's desk chip is 36 dp high
/// (`icon_app_chip_view.xml` collapsed), with 12 dp between it and the covers.
pub const LABEL_ROOM_DP: f64 = 48.0;
/// The gap between the middle row's band and the row above's covers, dp (scaled with the rows).
pub const ROW_GAP_DP: f64 = 24.0;
/// Clear all's distance from the work area's top and right edges, dp (the shell's `CLEAR_ALL_MARGIN_DP`).
pub const CLEAR_ALL_MARGIN_DP: f64 = 12.0;

/// Where a row is drawn and what of it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowPlace {
    /// `index − rows scroll`: 0 in the middle, positive above, negative below.
    pub offset: f64,
    /// Row-local to view coordinates: a uniform scale about the view's centre and a vertical shift (affine).
    pub transform: Transform,
    /// Its scale: 1 in the middle, smaller above and below.
    pub scale: f64,
    /// How dimmed it is, 0 to 1 (0 in the middle): the scene lowers its opacity by it.
    pub dim: f64,
    /// The row's band, row-local: the selected cover's box across the work area's width with room above it for the
    /// label chip; its top-left corner holds the label chip and the dismiss button, an empty desk's icon stands in its
    /// middle.
    pub band: Rect,
    /// Some of it is inside the view.
    pub visible: bool,
}

impl Default for RowPlace {
    /// The row in the middle of an empty view: no transform, nothing shown.
    fn default() -> Self {
        RowPlace {
            offset: 0.0,
            transform: Transform::IDENTITY,
            scale: 1.0,
            dim: 0.0,
            band: Rect::default(),
            visible: false,
        }
    }
}

/// The place of a row `offset` rows from the middle (docs/OVERVIEW.md section 13.2 item 8): in the middle centred
/// vertically at scale 1, the rows above and below partly visible, smaller and dimmed; continuous in `offset`.
///
/// Row-local, the covers' box (`SELECTED_HEIGHT × height` high) is centred in the view, and the band spans it with
/// [`LABEL_ROOM_DP`] above it, horizontally from the outermost side cover's outer edge on the left to the one on the
/// right (`(SELECTED_WIDTH / 2 + SIDE_COVERS·STRIP) × width` from the centre). A row's transform scales it about the
/// view's centre by `1 − (1 − NEIGHBOUR_SCALE)·min(|offset|, 1)` and moves its centre up by `offset ×` [`row_step`]
/// for `|offset| ≤ 1`, then by a neighbour's height (`NEIGHBOUR_SCALE × (box + label room + gap)`) per further row.
/// The row above the middle one ends [`ROW_GAP_DP`] above the middle row's band, which leaves its covers' lower
/// `box top − label room − gap` showing; the row below shows as much of its covers' upper part, its label above them.
pub fn row_place(offset: f64, view: Size, dp: f64) -> RowPlace {
    let distance = offset.abs();
    let near = distance.min(1.0);
    let scale = 1.0 - (1.0 - NEIGHBOUR_SCALE) * near;
    let (box_height, label, gap) = (
        SELECTED_HEIGHT * view.height,
        LABEL_ROOM_DP * dp,
        ROW_GAP_DP * dp,
    );
    let rise = if distance <= 1.0 {
        offset * row_distance(view, dp)
    } else {
        offset.signum()
            * (row_distance(view, dp)
                + (distance - 1.0) * NEIGHBOUR_SCALE * (box_height + label + gap))
    };
    let centre = Point::new(view.width / 2.0, view.height / 2.0);
    let transform = Transform::translate(0.0, -rise).then(Transform::scale_about(centre, scale));
    let side = view.width / 2.0 - (SELECTED_WIDTH / 2.0 + SIDE_COVERS as f64 * STRIP) * view.width;
    let band = Rect::new(
        side,
        (view.height - box_height) / 2.0 - label,
        view.width - 2.0 * side,
        box_height + label,
    );
    let image = transform.map_rect(band);
    let visible = image.width > 0.0
        && image.height > 0.0
        && image.y < view.height
        && image.y + image.height > 0.0
        && image.x < view.width
        && image.x + image.width > 0.0;
    RowPlace {
        offset,
        transform,
        scale,
        dim: NEIGHBOUR_DIM * near,
        band,
        visible,
    }
}

/// The distance between the middle row's centre and a neighbour's: half the covers' box at scale 1 and half at
/// [`NEIGHBOUR_SCALE`], the neighbour's label room (the row below's stands between the two) and the gap:
/// `box/2·(1 + NEIGHBOUR_SCALE) + label room + gap`.
fn row_distance(view: Size, dp: f64) -> f64 {
    SELECTED_HEIGHT * view.height / 2.0 * (1.0 + NEIGHBOUR_SCALE)
        + (LABEL_ROOM_DP + ROW_GAP_DP) * dp
}

/// How far a vertical drag moves the rows per row, view pixels (a drag of this length scrolls one row): the distance
/// between the middle row's centre and a neighbour's (`row_place`), so that the middle row follows the finger to a
/// neighbour's place; at least one pixel.
pub fn row_step(view: Size, dp: f64) -> f64 {
    row_distance(view, dp).max(1.0)
}

/// Clear all of `size` at the work area's top-right corner (docs/OVERVIEW.md section 13.2 item 8), view coordinates;
/// it does not scroll. [`CLEAR_ALL_MARGIN_DP`] from the top and the right edge.
pub fn clear_all_rect(view: Size, size: Size, dp: f64) -> Rect {
    let margin = CLEAR_ALL_MARGIN_DP * dp;
    Rect::new(
        view.width - margin - size.width,
        margin,
        size.width,
        size.height,
    )
}

/// The dimming layer's opacity at `progress` of the transition: [`DIM_OPACITY`] once the overview is in, coming and
/// going with the windows' flights: linear in the progress between the desk (0) and the overview (1), held at
/// [`DIM_OPACITY`] past the overview point, and 0 for a progress that is not a number.
pub fn dimming(progress: f64) -> f64 {
    if progress.is_nan() {
        return 0.0;
    }
    DIM_OPACITY * progress.clamp(0.0, 1.0)
}
