// HyperWM: a desk's windows as a horizontal row of covers (docs/OVERVIEW.md sections 13.1
// item 3, 13.2 items 3 and 10, 13.3): the selected window faces the viewer in the middle, the others stand on both
// sides turned towards the middle and overlapping, with a perspective. Written from that description alone; no code
// and no numbers come from KWin's Cover Switch (GPL) or any other compositor. Part of hyperwm-overview, Apache-2.0: see
// LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14. The architect wrote the types, the
// constants of section 13.2 item 10, the definitional functions (`CoverPose::lerp`, `eye`, `face_size`, `place_pose`,
// `pose_transform`) and the signatures; the unit writes the arrangement, the order and their tests.

//! The covers of a row: their faces, poses, perspective, arrangement, drawing order and the windows' order.
//!
//! Coordinates are row-local: the view's (the work area, origin at its top-left), as if the row were the selected
//! row in the middle of the view; `rows::RowPlace::transform` maps them to the view. A cover's face-local coordinates
//! are `(0, 0, face.width, face.height)`.

use crate::geometry::{Point, Rect, Size};
use crate::model::entries::WindowEntry;
use crate::scene::Transform;

/// The selected cover fits into this fraction of the work area's width (docs/OVERVIEW.md section 13.2 item 10).
pub const SELECTED_WIDTH: f64 = 0.5;
/// The selected cover fits into this fraction of the work area's height.
pub const SELECTED_HEIGHT: f64 = 0.55;
/// Side covers are turned by this many degrees about their vertical axis.
pub const SIDE_TURN_DEGREES: f64 = 60.0;
/// Side covers are scaled to this.
pub const SIDE_SCALE: f64 = 0.85;
/// On screen each side cover shows a strip this fraction of the work area's width wide.
pub const STRIP: f64 = 0.06;
/// So many side covers fit on each side; covers past the work area's edge are not drawn.
pub const SIDE_COVERS: usize = 4;
/// The perspective's eye stands in front of the work area's centre at this many times its width.
pub const EYE_DISTANCE: f64 = 1.5;

/// Where a cover is: its centre, its scale and its turn about its vertical axis through its centre. The cover's
/// face, scaled by `scale` about its centre, stands at `centre` in the screen plane and is turned by `turn` there;
/// the perspective of [`Eye`] projects it ([`pose_transform`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverPose {
    /// The face's centre, row-local (for a window at its place on screen: the window's centre).
    pub centre: Point,
    /// The face's scale: 1 for the selected cover, [`SIDE_SCALE`] for side covers, the window's size over its face
    /// for a window at its place on screen.
    pub scale: f64,
    /// The turn about the vertical axis, radians: 0 faces the viewer; positive turns the face's right edge away from
    /// the viewer (a cover left of the middle, facing it), negative its left edge (a cover right of the middle).
    pub turn: f64,
}

impl Default for CoverPose {
    fn default() -> Self {
        CoverPose {
            centre: Point::new(0.0, 0.0),
            scale: 1.0,
            turn: 0.0,
        }
    }
}

impl CoverPose {
    /// `self` towards `to` by `t` (0 `self`, 1 `to`): centre, scale and turn each linearly (the windows' flights
    /// interpolate position, size and turn: docs/OVERVIEW.md section 13.2 item 12).
    pub fn lerp(self, to: CoverPose, t: f64) -> CoverPose {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        CoverPose {
            centre: Point::new(
                mix(self.centre.x, to.centre.x),
                mix(self.centre.y, to.centre.y),
            ),
            scale: mix(self.scale, to.scale),
            turn: mix(self.turn, to.turn),
        }
    }
}

/// The perspective's eye: a point `distance` in front of the screen plane at `(x, y)`, row-local.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eye {
    pub x: f64,
    pub y: f64,
    pub distance: f64,
}

/// The eye of a view: in front of its centre at [`EYE_DISTANCE`] × its width (docs/OVERVIEW.md section 13.2 item 10).
pub fn eye(view: Size) -> Eye {
    Eye {
        x: view.width / 2.0,
        y: view.height / 2.0,
        distance: EYE_DISTANCE * view.width,
    }
}

/// A window's cover face: the window's size fitted into [`SELECTED_WIDTH`] × [`SELECTED_HEIGHT`] of the view, keeping
/// its aspect (a window without size gets the whole box).
pub fn face_size(window: Size, view: Size) -> Size {
    let (box_width, box_height) = (SELECTED_WIDTH * view.width, SELECTED_HEIGHT * view.height);
    if !(window.width > 0.0 && window.height > 0.0) {
        return Size::new(box_width.max(0.0), box_height.max(0.0));
    }
    let scale = (box_width / window.width).min(box_height / window.height);
    Size::new(window.width * scale, window.height * scale)
}

/// The pose of a window at its place on screen (`window`, row-local), facing the viewer: its centre, its width over
/// its face's (the face keeps the window's aspect), no turn. The windows' flights start and end here.
pub fn place_pose(window: Rect, face: Size) -> CoverPose {
    CoverPose {
        centre: window.center(),
        scale: if face.width > 0.0 {
            window.width / face.width
        } else {
            1.0
        },
        turn: 0.0,
    }
}

/// Face-local to row-local coordinates of a cover at `pose`: the face scaled about its centre, moved to
/// `pose.centre` in the screen plane, turned by `pose.turn` about its vertical axis there (the right edge going away
/// from the viewer for a positive turn), and projected onto the screen plane from `eye`.
///
/// A face point `(u, v)` lies at `a = scale·(u − w/2)`, `b = scale·(v − h/2)` from the centre; turned, it stands at
/// `X = cx + a·cos θ`, `Y = cy + b`, depth `Z = a·sin θ` behind the screen plane; seen from the eye at depth `−D`
/// it projects to `x' = (X + ex·Z/D) / (1 + Z/D)`, `y' = (Y + ey·Z/D) / (1 + Z/D)`. As a matrix on `(u, v, 1)`, with
/// `k = scale·sin θ / D` and `c = scale·cos θ`:
///
/// ```text
/// [ c + ex·k   0       cx − (c + ex·k)·w/2      ]
/// [ ey·k       scale   cy − scale·h/2 − ey·k·w/2 ]
/// [ k          0       1 − k·w/2                 ]
/// ```
///
/// With no turn it is the face scaled by `scale` and centred at `pose.centre`, an affine transform.
pub fn pose_transform(pose: &CoverPose, face: Size, eye: &Eye) -> Transform {
    let (w, h) = (face.width, face.height);
    let s = pose.scale;
    let (sin, cos) = pose.turn.sin_cos();
    let k = if pose.turn == 0.0 || eye.distance <= 0.0 {
        0.0
    } else {
        s * sin / eye.distance
    };
    let c = if pose.turn == 0.0 { s } else { s * cos };
    let (cx, cy) = (pose.centre.x, pose.centre.y);
    let a = c + eye.x * k;
    Transform::new([
        [a, 0.0, cx - a * w / 2.0],
        [eye.y * k, s, cy - s * h / 2.0 - eye.y * k * w / 2.0],
        [k, 0.0, 1.0 - k * w / 2.0],
    ])
}

/// The rest pose of a cover `offset` covers from the middle (its index in the row minus the row's scroll; negative
/// left of the middle), row-local: 0 the selected cover facing the viewer in the middle of the view; ±1 … ±4 the side
/// covers turned by [`SIDE_TURN_DEGREES`] towards the middle and scaled to [`SIDE_SCALE`], each showing a strip
/// [`STRIP`] × the view's width wide; continuous in `offset`, so that a scrolling row slides through it.
///
/// Every cover's centre stands at the view's vertical centre. The selected cover's slot is the box of
/// [`SELECTED_WIDTH`] × the view's width about the view's centre; a side cover `n ≥ 1` places its outer edge (the one
/// turned towards the viewer) on screen at `(SELECTED_WIDTH / 2 + n·STRIP) × width` from the view's centre, so that
/// the outer edges of neighbouring side covers lie a strip apart whatever their faces: the inner covers, drawn later
/// ([`draw_order`]), hide the rest of each. Side covers 1 to 4 stand inside the view (the fourth's outer edge
/// `0.01 × width` from the view's edge), the fifth past it ([`shown`]). Between the middle and the first side place
/// the pose is interpolated linearly ([`CoverPose::lerp`]); beyond the fourth the places go on a strip per cover.
pub fn rest_pose(offset: f64, face: Size, view: Size) -> CoverPose {
    let distance = offset.abs();
    if distance >= 1.0 {
        return side_pose(distance, offset.signum(), face, view);
    }
    let middle = CoverPose {
        centre: Point::new(view.width / 2.0, view.height / 2.0),
        scale: 1.0,
        turn: 0.0,
    };
    middle.lerp(side_pose(1.0, offset.signum(), face, view), distance)
}

/// The pose of a side cover `n ≥ 1` places from the middle on `side` (-1 left, 1 right): turned towards the middle,
/// scaled to [`SIDE_SCALE`], its outer edge projected to `view.width / 2 + side·(SELECTED_WIDTH / 2 + n·STRIP)·width`.
///
/// The outer edge lies `half = SIDE_SCALE·face.width / 2` from the centre along the face; turned by 60° towards the
/// middle it stands `side·half·cos 60°` beside the centre in the screen plane and `z = −half·sin 60°` in front of it
/// (towards the eye) on both sides. With `r = z / D` (`D` the eye's distance), the projection
/// `x' = (X + ex·r) / (1 + r)` ([`pose_transform`]) solved for the centre `cx` of `X = cx + side·half·cos 60°` gives
/// `cx = x'·(1 + r) − ex·r − side·half·cos 60°`.
fn side_pose(n: f64, side: f64, face: Size, view: Size) -> CoverPose {
    let eye = eye(view);
    let angle = SIDE_TURN_DEGREES.to_radians();
    let half = SIDE_SCALE * face.width / 2.0;
    let r = if eye.distance > 0.0 {
        -half * angle.sin() / eye.distance
    } else {
        0.0
    };
    let edge = view.width / 2.0 + side * (SELECTED_WIDTH / 2.0 + n * STRIP) * view.width;
    CoverPose {
        centre: Point::new(
            edge * (1.0 + r) - eye.x * r - side * half * angle.cos(),
            view.height / 2.0,
        ),
        scale: SIDE_SCALE,
        // Left of the middle (side -1) the right edge goes away from the viewer: a positive turn.
        turn: -side * angle,
    }
}

/// Whether a cover at `offset` is drawn: none past the work area's edge (docs/OVERVIEW.md section 13.2 item 10). A
/// cover is drawn while the image of its face at its rest pose lies within the view's width (half a pixel of
/// rounding allowed): the selected cover and side covers 1 to 4 always, the fifth and further never, a cover sliding
/// out of the view from the moment its outer edge crosses the view's edge. An empty view or face shows nothing.
pub fn shown(offset: f64, face: Size, view: Size) -> bool {
    if !(view.width > 0.0 && view.height > 0.0 && face.width > 0.0 && face.height > 0.0) {
        return false;
    }
    let transform = pose_transform(&rest_pose(offset, face, view), face, &eye(view));
    let corners = [
        Point::new(0.0, 0.0),
        Point::new(face.width, 0.0),
        Point::new(face.width, face.height),
        Point::new(0.0, face.height),
    ];
    corners.iter().all(|corner| {
        transform
            .try_map(*corner)
            .is_some_and(|p| p.x >= -0.5 && p.x <= view.width + 0.5)
    })
}

/// The covers' drawing order for their offsets: back to front, the outermost first, the middle one last
/// (docs/OVERVIEW.md section 13.3), as indices into `offsets`. Covers equally far from the middle (one on each side,
/// which never overlap) keep their order in `offsets`.
pub fn draw_order(offsets: &[f64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..offsets.len()).collect();
    order.sort_by(|&a, &b| offsets[b].abs().total_cmp(&offsets[a].abs()));
    order
}

/// How far a horizontal drag moves the covers per cover, view pixels (a drag of this length scrolls one cover): half
/// the selected cover's box, `SELECTED_WIDTH / 2 × width`, the way from the middle of the box to its edge; at least
/// one pixel, so that an empty view divides by something.
pub fn cover_step(view: Size) -> f64 {
    (SELECTED_WIDTH / 2.0 * view.width).max(1.0)
}

/// The windows of a desk in their row's order (docs/OVERVIEW.md section 13.2 item 3), as indices into `windows`: the
/// layout's own order where it has one (`layout_order`, addresses: scrolling's columns left to right and top to
/// bottom within a column, monocle's cycle order), the windows it does not order after them; otherwise the windows'
/// positions, the centre's x, then its y. Never the most-recently-used order.
///
/// Addresses of `layout_order` that name no window of `windows` are skipped, and an address named twice counts at
/// its first place. The windows the layout does not order (floating ones, say) follow by their positions. Windows
/// whose centres are equal keep their order in `windows`.
pub fn window_order(windows: &[WindowEntry], layout_order: Option<&[String]>) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::with_capacity(windows.len());
    if let Some(layout_order) = layout_order {
        for address in layout_order {
            if let Some(index) = windows
                .iter()
                .position(|entry| entry.window.address == *address)
                && !order.contains(&index)
            {
                order.push(index);
            }
        }
    }
    let mut rest: Vec<usize> = (0..windows.len())
        .filter(|index| !order.contains(index))
        .collect();
    let centre = |index: usize| {
        let entry = &windows[index];
        (entry.x + entry.width / 2.0, entry.y + entry.height / 2.0)
    };
    rest.sort_by(|&a, &b| {
        let (ax, ay) = centre(a);
        let (bx, by) = centre(b);
        ax.total_cmp(&bx).then(ay.total_cmp(&by))
    });
    order.extend(rest);
    order
}
