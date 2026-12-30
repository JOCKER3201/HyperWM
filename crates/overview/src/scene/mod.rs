// HyperWM: the overview scene, the plain data the renderer's pass element draws
// (docs/OVERVIEW.md section 5). hyper-shell drew the same with HyperTK items (Rectangle, ClippingRectangle, Shadow,
// CaptureView, Text, Icon, Image) in its recents window and the navigation window; the builder (scene::build,
// scene::card) ports those items' geometry, colours and conditions, and scene::chrome their sizes. Part of
// hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// The compositor's pass element (render::pass::overview_pass_element) draws a `Scene` over the output's wallpaper in
// its work area (the renderer keeps only the wallpaper there while the overview shows: docs/OVERVIEW.md section 13.1
// item 1), and the card's primitives over everything on the output, with the renderer's rounded rectangles, borders,
// analytic shadows, textured quads with rounded clips (window buffers, icon files) and glyph runs, all under projective
// group transforms: textures sampled perspective-correctly, rounded-rectangle coverage, borders and shadows evaluated
// in the item's local coordinates.
//
// Owner (fleet Overview): architect (the primitives, written in full); the builder is unit overview-scene's;
// docs/OVERVIEW.md section 12. Fleet Overview 2: the architect wrote the projective `Transform`, its composition,
// inverse and hit-test mapping and the `Clip` form of `Flat`; unit overview2-scene owns this file from there on
// (docs/OVERVIEW.md section 14). The overview draws no wallpaper and no backdrop of its own (section 13.1 item 1).

//! The overview scene: what is drawn, back to front, as plain data.
//!
//! Coordinates are output-local logical pixels, transformed by the groups around a primitive (innermost last); a
//! group's transform is projective ([`Transform`]), so covers turned about their vertical axis keep a true
//! perspective. Opacity multiplies down the groups into every primitive, as Qt Quick's item opacity does (no offscreen
//! layer). A group's clip is a rounded rectangle in the group's coordinates (after its own transform): everything
//! inside the group is clipped to it and to every enclosing clip.

pub mod build;
pub mod card;
pub mod chrome;
pub mod icon;
pub mod text;
pub mod theme;

use std::path::PathBuf;

use crate::geometry::{Point, Rect};
use crate::scene::text::TextStyle;
use crate::scene::theme::Color;

/// A projective transform of the plane: a 3×3 matrix `m` (row-major) that maps a point `(x, y)` to `(X / W, Y / W)` with
/// `[X, Y, W] = m · [x, y, 1]` (docs/OVERVIEW.md section 13.3). Uniform scales and translations (the navigation
/// card's, the rows') are its affine special case, `m[2] = [0, 0, 1]`; the covers' perspective is the general one.
/// A group's transform maps its items' local coordinates to its parent's; groups compose it ([`Transform::then`]).
///
/// The renderer samples textures perspective-correctly and evaluates rounded rectangles, borders and shadows in an
/// item's local coordinates, so that corners stay round under perspective. A point of the local plane whose `W` is 0
/// or less lies behind the eye: it has no image ([`Transform::try_map`]), and a point of the output whose inverse
/// mapping has `W ≤ 0` hits nothing ([`Transform::unmap`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// The matrix, row-major: `m[row][column]`.
    pub m: [[f64; 3]; 3],
}

impl Default for Transform {
    fn default() -> Self {
        Transform::IDENTITY
    }
}

impl Transform {
    /// No change.
    pub const IDENTITY: Transform = Transform {
        m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    };

    /// The transform of a matrix (row-major).
    pub const fn new(m: [[f64; 3]; 3]) -> Transform {
        Transform { m }
    }

    /// A translation: `p' = p + (dx, dy)`.
    pub const fn translate(dx: f64, dy: f64) -> Transform {
        Transform {
            m: [[1.0, 0.0, dx], [0.0, 1.0, dy], [0.0, 0.0, 1.0]],
        }
    }

    /// A scale about the origin by `sx` and `sy`.
    pub const fn scale(sx: f64, sy: f64) -> Transform {
        Transform {
            m: [[sx, 0.0, 0.0], [0.0, sy, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    /// A uniform scale by `scale` about `origin` (Qt's `transformOrigin`): `p' = p·scale + origin·(1 − scale)`.
    pub fn scale_about(origin: Point, scale: f64) -> Transform {
        Transform {
            m: [
                [scale, 0.0, origin.x - origin.x * scale],
                [0.0, scale, origin.y - origin.y * scale],
                [0.0, 0.0, 1.0],
            ],
        }
    }

    /// The projective transform that takes `rect`'s corners (top-left, top-right, bottom-right, bottom-left) to
    /// `quad`'s, in that order; `None` for an empty rect or a degenerate quad (three of its corners on one line).
    pub fn rect_to_quad(rect: Rect, quad: [Point; 4]) -> Option<Transform> {
        if !(rect.width.is_finite() && rect.height.is_finite())
            || rect.width == 0.0
            || rect.height == 0.0
        {
            return None;
        }
        // The unit square to the quad (Heckbert's square-to-quad), after the rect to the unit square.
        let [p0, p1, p2, p3] = quad;
        let sx = p0.x - p1.x + p2.x - p3.x;
        let sy = p0.y - p1.y + p2.y - p3.y;
        let (dx1, dy1) = (p1.x - p2.x, p1.y - p2.y);
        let (dx2, dy2) = (p3.x - p2.x, p3.y - p2.y);
        let det = dx1 * dy2 - dx2 * dy1;
        let (g, h) = if sx == 0.0 && sy == 0.0 {
            (0.0, 0.0)
        } else {
            if det == 0.0 || !det.is_finite() {
                return None;
            }
            ((sx * dy2 - dx2 * sy) / det, (dx1 * sy - sx * dy1) / det)
        };
        let square = Transform {
            m: [
                [p1.x - p0.x + g * p1.x, p3.x - p0.x + h * p3.x, p0.x],
                [p1.y - p0.y + g * p1.y, p3.y - p0.y + h * p3.y, p0.y],
                [g, h, 1.0],
            ],
        };
        let to_unit = Transform::scale(1.0 / rect.width, 1.0 / rect.height)
            .then(Transform::translate(-rect.x, -rect.y));
        let transform = square.then(to_unit);
        transform.inverse().map(|_| transform)
    }

    /// `self` after `inner`: a point is first mapped by `inner`, then by `self` (the matrix product `self · inner`).
    pub fn then(self, inner: Transform) -> Transform {
        let (a, b) = (self.m, inner.m);
        let mut m = [[0.0; 3]; 3];
        for (row, out) in m.iter_mut().enumerate() {
            for (column, cell) in out.iter_mut().enumerate() {
                *cell =
                    a[row][0] * b[0][column] + a[row][1] * b[1][column] + a[row][2] * b[2][column];
            }
        }
        Transform { m }
    }

    /// `m · [x, y, 1]`: the point's homogeneous image `[X, Y, W]`.
    pub fn map_homogeneous(self, p: Point) -> [f64; 3] {
        let m = self.m;
        [
            m[0][0] * p.x + m[0][1] * p.y + m[0][2],
            m[1][0] * p.x + m[1][1] * p.y + m[1][2],
            m[2][0] * p.x + m[2][1] * p.y + m[2][2],
        ]
    }

    /// The point mapped: `(X / W, Y / W)`, whatever the sign of `W` (an affine transform's `W` is 1).
    pub fn map(self, p: Point) -> Point {
        let [x, y, w] = self.map_homogeneous(p);
        if w == 1.0 {
            Point::new(x, y)
        } else {
            Point::new(x / w, y / w)
        }
    }

    /// The point mapped, `None` where it lies behind the eye (`W ≤ 0`) or the image is not finite.
    pub fn try_map(self, p: Point) -> Option<Point> {
        let [x, y, w] = self.map_homogeneous(p);
        if w <= 0.0 || !w.is_finite() {
            return None;
        }
        let point = if w == 1.0 {
            Point::new(x, y)
        } else {
            Point::new(x / w, y / w)
        };
        (point.x.is_finite() && point.y.is_finite()).then_some(point)
    }

    /// The images of `r`'s corners: top-left, top-right, bottom-right, bottom-left.
    pub fn map_quad(self, r: Rect) -> [Point; 4] {
        [
            self.map(Point::new(r.x, r.y)),
            self.map(Point::new(r.x + r.width, r.y)),
            self.map(Point::new(r.x + r.width, r.y + r.height)),
            self.map(Point::new(r.x, r.y + r.height)),
        ]
    }

    /// The rectangle mapped: exact for a transform that keeps the axes (scales and translations), else the bounding
    /// box of its corners' images.
    pub fn map_rect(self, r: Rect) -> Rect {
        let m = self.m;
        if m[0][1] == 0.0 && m[1][0] == 0.0 && m[2][0] == 0.0 && m[2][1] == 0.0 {
            let origin = self.map(Point::new(r.x, r.y));
            let (width, height) = if m[2][2] == 1.0 {
                (r.width * m[0][0], r.height * m[1][1])
            } else {
                (r.width * m[0][0] / m[2][2], r.height * m[1][1] / m[2][2])
            };
            let (x, width) = if width < 0.0 {
                (origin.x + width, -width)
            } else {
                (origin.x, width)
            };
            let (y, height) = if height < 0.0 {
                (origin.y + height, -height)
            } else {
                (origin.y, height)
            };
            return Rect::new(x, y, width, height);
        }
        let quad = self.map_quad(r);
        let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
        let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in quad {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// The inverse transform, `None` when the matrix is singular (or not finite).
    pub fn inverse(self) -> Option<Transform> {
        let m = self.m;
        let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
        let c01 = m[1][2] * m[2][0] - m[1][0] * m[2][2];
        let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
        let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let inv = [
            [
                c00 / det,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) / det,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) / det,
            ],
            [
                c01 / det,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) / det,
                (m[0][2] * m[1][0] - m[0][0] * m[1][2]) / det,
            ],
            [
                c02 / det,
                (m[0][1] * m[2][0] - m[0][0] * m[2][1]) / det,
                (m[0][0] * m[1][1] - m[0][1] * m[1][0]) / det,
            ],
        ];
        inv.iter()
            .flatten()
            .all(|v| v.is_finite())
            .then_some(Transform { m: inv })
    }

    /// The point of the local plane whose image is `p` (hit testing): `None` when the transform is singular or the
    /// inverse mapping has `W ≤ 0` (the point would lie behind the eye; docs/OVERVIEW.md section 13.3).
    pub fn unmap(self, p: Point) -> Option<Point> {
        self.inverse()?.try_map(p)
    }

    /// Whether the transform is affine (`m[2] = [0, 0, 1]`): no perspective.
    pub fn is_affine(self) -> bool {
        self.m[2] == [0.0, 0.0, 1.0]
    }

    /// `Some(s)` for a uniform scale by `s > 0` and a translation (the only transforms the carousel and the card
    /// make), else `None`.
    pub fn uniform_scale(self) -> Option<f64> {
        let m = self.m;
        (self.is_affine()
            && m[0][1] == 0.0
            && m[1][0] == 0.0
            && m[0][0] == m[1][1]
            && m[0][0] > 0.0)
            .then_some(m[0][0])
    }

    /// The image of the origin's x: the translation of an affine transform.
    pub fn dx(self) -> f64 {
        self.map(Point::new(0.0, 0.0)).x
    }

    /// The image of the origin's y: the translation of an affine transform.
    pub fn dy(self) -> f64 {
        self.map(Point::new(0.0, 0.0)).y
    }
}

/// A rectangle with round corners of one radius (clamped by the renderer to half the shorter side).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RoundedRect {
    pub rect: Rect,
    pub radius: f64,
}

impl RoundedRect {
    pub fn new(rect: Rect, radius: f64) -> RoundedRect {
        RoundedRect { rect, radius }
    }
}

/// A group: a transform, an opacity and an optional rounded clip for everything up to its `PopGroup`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    pub transform: Transform,
    pub opacity: f64,
    pub clip: Option<RoundedRect>,
}

impl Default for Group {
    fn default() -> Self {
        Group {
            transform: Transform::IDENTITY,
            opacity: 1.0,
            clip: None,
        }
    }
}

/// A text run: one line, left-aligned at `origin` (the text item's top-left), elided at its end when wider than
/// `max_width`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub origin: Point,
    pub max_width: Option<f64>,
    pub style: TextStyle,
    pub color: Color,
}

/// One drawing primitive.
#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    /// Starts a group (balanced by `PopGroup`).
    PushGroup(Group),
    /// Ends the innermost group.
    PopGroup,
    /// A filled rounded rectangle (a Qt Quick `Rectangle`'s colour).
    Fill { shape: RoundedRect, color: Color },
    /// A border of `width` inside the rounded rectangle's edge (a Qt Quick `Rectangle`'s border), the inside
    /// transparent.
    Border {
        shape: RoundedRect,
        width: f64,
        color: Color,
    },
    /// An analytic rounded shadow (HyperTK's `Shadow`): the shape moved by `offset`, grown by `spread`, blurred by
    /// `blur`.
    Shadow {
        shape: RoundedRect,
        offset: Point,
        blur: f64,
        spread: f64,
        color: Color,
    },
    /// A window's current buffer (with its buffer transform applied, upright) stretched into `dest`, sampled
    /// perspective-correctly under a projective group transform (a cover).
    Window { address: String, dest: Rect },
    /// An image file (an app icon), decoded by the renderer, fitted into `dest`.
    Image { path: PathBuf, dest: Rect },
    /// A Material Symbols Rounded glyph of `size` (pixel size `round(size)`, opsz `clamp(size, 20, 48)`, wght 400, not
    /// filled), centred in `rect`; without the font the renderer draws a plain shape.
    Symbol {
        name: &'static str,
        rect: Rect,
        size: f64,
        color: Color,
    },
    /// Text.
    Text(TextRun),
}

/// What one output's overview draws instead of its workspace.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    /// The output's name.
    pub output: String,
    /// The work area (output-local): where the scene replaces the workspace; nothing is drawn outside it.
    pub work_area: Rect,
    /// The primitives, back to front.
    pub primitives: Vec<Primitive>,
}

/// A group's clip with the groups around it resolved: the rounded rectangle in its group's coordinates and the
/// transform from there to the output's (a clip is evaluated in its own coordinates, so that its corners stay round
/// under perspective).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clip {
    pub shape: RoundedRect,
    pub transform: Transform,
}

impl Clip {
    /// The clip in the output's coordinates when its transform is a uniform scale and a translation (the rect mapped,
    /// the radius scaled), else `None`.
    pub fn output_rect(&self) -> Option<RoundedRect> {
        let scale = self.transform.uniform_scale()?;
        Some(RoundedRect::new(
            self.transform.map_rect(self.shape.rect),
            self.shape.radius * scale,
        ))
    }
}

/// A primitive with the groups around it resolved: the transform from its coordinates to the output's, the opacity it
/// is drawn with, and every clip it is drawn in (outermost first, each with its own transform). Added by unit
/// overview-scene for the tests and the pass element; the clips' form is the architect's of the fleet Overview 2
/// (docs/OVERVIEW.md section 14).
#[derive(Debug, Clone, PartialEq)]
pub struct Flat<'a> {
    pub primitive: &'a Primitive,
    pub transform: Transform,
    pub opacity: f64,
    pub clips: Vec<Clip>,
}

impl Flat<'_> {
    /// A rect of the primitive's coordinates in the output's (the bounding box of its image under perspective).
    pub fn map_rect(&self, rect: Rect) -> Rect {
        self.transform.map_rect(rect)
    }

    /// The rect the primitive covers in the output's coordinates, if it has one (a text run: its origin with no
    /// size).
    pub fn rect(&self) -> Option<Rect> {
        let rect = match self.primitive {
            Primitive::Fill { shape, .. }
            | Primitive::Border { shape, .. }
            | Primitive::Shadow { shape, .. } => shape.rect,
            Primitive::Window { dest, .. } | Primitive::Image { dest, .. } => *dest,
            Primitive::Symbol { rect, .. } => *rect,
            Primitive::Text(run) => Rect::new(run.origin.x, run.origin.y, 0.0, 0.0),
            Primitive::PushGroup(_) | Primitive::PopGroup => return None,
        };
        Some(self.map_rect(rect))
    }
}

impl Scene {
    /// Every drawing primitive, back to front, with its groups resolved (the `PushGroup`s and `PopGroup`s left out).
    /// Unbalanced groups end at the end of the list.
    pub fn flatten(&self) -> Vec<Flat<'_>> {
        flatten(&self.primitives)
    }
}

/// [`Scene::flatten`] of any list of primitives (the navigation card's).
pub fn flatten(primitives: &[Primitive]) -> Vec<Flat<'_>> {
    let mut stack: Vec<(Transform, f64, Vec<Clip>)> = vec![(Transform::IDENTITY, 1.0, Vec::new())];
    let mut out = Vec::new();
    for primitive in primitives {
        match primitive {
            Primitive::PushGroup(group) => {
                let (transform, opacity, clips) = stack.last().cloned().unwrap_or_default();
                let transform = transform.then(group.transform);
                let mut clips = clips;
                if let Some(shape) = group.clip {
                    clips.push(Clip { shape, transform });
                }
                stack.push((transform, opacity * group.opacity, clips));
            }
            Primitive::PopGroup => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            _ => {
                let (transform, opacity, clips) = stack.last().cloned().unwrap_or_default();
                out.push(Flat {
                    primitive,
                    transform,
                    opacity,
                    clips,
                });
            }
        }
    }
    out
}
