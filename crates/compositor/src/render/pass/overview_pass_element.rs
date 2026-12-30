// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The pass element that draws HyperWM's window overview (docs/OVERVIEW.md
// sections 5, 12, 13 and 14).
//
// Owner (fleet Picture and tools): unit overview-render; docs/PICTURE.md
// section "The overview's drawing". It is a custom element
// (`PassElementType::Custom`): `draw` turns the scene of
// `overview::render::scene_for` (in the work area, over the wallpaper that
// `background_policy` keeps there) or the card of `overview::render::card_for`
// (above the overlay layer) into rectangle, border, shadow and texture
// elements; window thumbnails are the windows' own surface textures, text
// is laid out and rasterised with hypertk-text, icons are decoded with
// hypertk-image, both cached per output.
//
// How the scene becomes elements, in two steps:
//
// - `compile` (no GPU) walks the primitives with their groups and writes
//   `DrawOp`s in the pixels of a draw target. A group whose transform stays
//   affine draws into its parent's target. A group whose transform is
//   projective relative to its target (a cover turned about its vertical
//   axis, docs/OVERVIEW.md section 13.3) draws into a layer of its own, in
//   its local coordinates at the density its projection needs, so that the
//   rounded clip, the border and the shadow are evaluated in the cover's
//   coordinates and its corners stay round; the layer is then drawn under
//   the cover's matrix as a mesh fine enough that the affine interpolation
//   inside each triangle stays within a quarter of a pixel of the
//   perspective-correct mapping. A rounded clip that the primitives inside it
//   cannot take directly (a primitive that crosses a rounded corner and is
//   not of the clip's own shape) draws them into a layer that is composited
//   through the clip's rounding; a clip with square corners is a scissor.
// - `draw` realises the operations on the renderer: layers are drawn into
//   work buffers at once, everything else becomes a sub-element drawn in the
//   element's place: rectangle pass elements for fills, texture pass elements for
//   text, icons and layers with a rounded clip, and the private
//   `OverviewDrawElement` for what no other element takes as plain data
//   (borders and shadows of free shapes, window surfaces with their UV crop,
//   meshes).
//
// `IPassElement::draw` of custom elements returns
// sub-elements; `OverviewDrawElement`, a leaf of this element, draws in its
// own `draw` and returns none.
// Borders are drawn by the border shader, whose width is a whole number
// of logical pixels (`border_size` times the monitor's scale, as for
// window borders); a scene border's width is rounded to it.
// Rounded corners use the rounding power 2 (circles); a shadow is a
// rounded shadow (`decoration:shadow:render_power`) around the
// shape grown by half its blur, so that its falloff is centred on the edge
// of HyperTK's `Shadow`.

//! The overview's pass element.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::scene::theme::Color;
use hyperwm_overview::scene::{Primitive, RoundedRect, Scene, TextRun, Transform};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, make_unique};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::types::Integer;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::helpers::color::ColorRgba;
use crate::helpers::deformable_mesh::MeshRenderVertex;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::context::RenderContext;
use crate::render::element_renderer::draw_element;
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::clear_pass_element::ClearData;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;
use crate::render::types::{RenderModifData, RenderProjectionType};
use crate::render::vulkan::{BorderRenderData, G_VULKAN, TextureRenderData};
use crate::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;

/// The largest side of a layer in pixels; a cover that would need more is
/// drawn at a lower density.
pub const MAX_LAYER_SIDE: f64 = 4096.0;
/// The finest mesh a projected layer is drawn with (cells per side).
pub const MAX_MESH_CELLS: usize = 64;
/// How far, in target pixels, the affine interpolation inside a mesh cell may
/// stray from the perspective-correct mapping.
pub const MESH_TOLERANCE: f64 = 0.25;
/// The band of a rounded edge's antialiasing in pixels (rounding.glsl's
/// smoothing is about 0.59 px on either side of the arc), kept clear when a
/// primitive is tested to lie inside a rounded clip.
pub const ROUNDING_BAND: f64 = 1.0;
/// The density range of a projected layer, in target pixels per local unit.
pub const DENSITY_RANGE: (f64, f64) = (0.25, 4.0);
/// The rounding power of every rounded corner the overview draws.
pub const ROUNDING_POWER: f32 = 2.0;

// ---------------------------------------------------------------------------
// The draw operations
// ---------------------------------------------------------------------------

/// A rectangle in the pixels of a draw target.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PxRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl PxRect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> PxRect {
        PxRect { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// No area (or not finite).
    pub fn is_empty(&self) -> bool {
        !(self.w > 0.0 && self.h > 0.0 && self.x.is_finite() && self.y.is_finite())
    }

    /// The common part (empty when they do not overlap).
    pub fn intersect(&self, other: &PxRect) -> PxRect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        PxRect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// The smallest rectangle holding both (an empty one holds nothing).
    pub fn union(&self, other: &PxRect) -> PxRect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        PxRect::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn translated(&self, dx: f64, dy: f64) -> PxRect {
        PxRect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// Grown by `value` on every side.
    pub fn expanded(&self, value: f64) -> PxRect {
        PxRect::new(
            self.x - value,
            self.y - value,
            self.w + 2.0 * value,
            self.h + 2.0 * value,
        )
    }

    /// The edges rounded to whole pixels.
    pub fn snapped(&self) -> PxRect {
        let x0 = self.x.round();
        let y0 = self.y.round();
        PxRect::new(
            x0,
            y0,
            (self.right().round() - x0).max(0.0),
            (self.bottom().round() - y0).max(0.0),
        )
    }

    /// Whether `other` lies inside, with `epsilon` of slack.
    pub fn contains_rect(&self, other: &PxRect, epsilon: f64) -> bool {
        other.x >= self.x - epsilon
            && other.y >= self.y - epsilon
            && other.right() <= self.right() + epsilon
            && other.bottom() <= self.bottom() + epsilon
    }

    /// Whether every edge lies within `epsilon` of `other`'s.
    pub fn same_as(&self, other: &PxRect, epsilon: f64) -> bool {
        (self.x - other.x).abs() <= epsilon
            && (self.y - other.y).abs() <= epsilon
            && (self.right() - other.right()).abs() <= epsilon
            && (self.bottom() - other.bottom()).abs() <= epsilon
    }

    pub fn to_cbox(self) -> CBox {
        CBox::new(self.x, self.y, self.w, self.h)
    }
}

/// What a texture operation draws.
#[derive(Clone, Debug, PartialEq)]
pub enum TextureSource {
    /// A surface of a window's picture (its current buffer): the surface's
    /// index among those the resources handed out this frame and the UV
    /// rectangle (u0, v0, u1, v1) of the part shown.
    Surface { surface: usize, uv: [f64; 4] },
    /// An image file decoded to fit `width` x `height` pixels.
    Image {
        path: PathBuf,
        width: u32,
        height: u32,
    },
    /// Text or a symbol, rasterised by the resources under this key.
    Raster(String),
    /// Nothing yet: a primitive's place while a layer's extent is probed.
    Placeholder,
}

/// A raster the resources made: its key and where it goes, in pixels from
/// the item's anchor (a text's origin, a symbol's rectangle).
#[derive(Clone, Debug, PartialEq)]
pub struct RasterInfo {
    pub key: String,
    pub left: f64,
    pub top: f64,
    pub width: u32,
    pub height: u32,
}

/// One surface of a window's picture: where it lies in the picture
/// (logical pixels from the window geometry's top-left) and the UV rectangle
/// of the part inside the geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowPiece {
    pub surface: usize,
    pub rect: Rect,
    pub uv: [f64; 4],
}

/// A window's picture: the size of its geometry (logical pixels) and its
/// surfaces back to front (subsurfaces below the main surface first).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WindowPicture {
    pub size: Size,
    pub pieces: Vec<WindowPiece>,
}

/// What the compilation asks of the world: windows, images, rasters.
pub trait Resources {
    /// The picture of the window with `address`, `None` while it has none.
    fn window(&mut self, address: &str) -> Option<WindowPicture>;

    /// The size `path` decodes to when fitted into `width` x `height`
    /// pixels, `None` when it cannot be decoded.
    fn image(&mut self, path: &Path, width: u32, height: u32) -> Option<(u32, u32)>;

    /// `run` rasterised at `scale` target pixels per logical pixel, placed
    /// from its origin; `None` when nothing is drawn (no glyph, no font).
    fn text(&mut self, run: &TextRun, scale: f64) -> Option<RasterInfo>;

    /// The symbol `name` of `size` logical pixels in `color`, centred in an
    /// item of `item` target pixels, rasterised at `scale`; placed from the
    /// item's top-left.
    fn symbol(
        &mut self,
        name: &str,
        size: f64,
        color: Color,
        item: (f64, f64),
        scale: f64,
    ) -> Option<RasterInfo>;
}

/// How a layer is drawn into its parent target.
#[derive(Clone, Debug, PartialEq)]
pub enum Composite {
    /// The layer as a texture at `rect` with its corners rounded by
    /// `radius` (a rounded clip).
    Rounded {
        rect: PxRect,
        radius: f64,
        clip: Option<PxRect>,
    },
    /// The layer as a mesh: vertices `[x, y, u, v]` with `x, y` relative to
    /// `rect` (0 to 1) and `u, v` the layer's texture coordinates, a
    /// triangle list.
    Mesh {
        rect: PxRect,
        vertices: Vec<[f32; 4]>,
        clip: Option<PxRect>,
    },
}

/// A layer: operations drawn into a transparent buffer of `width` x
/// `height` pixels, then composited.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub width: u32,
    pub height: u32,
    pub ops: Vec<DrawOp>,
    pub composite: Composite,
}

/// One drawing operation in a target's pixels. Colours are straight
/// (not premultiplied) sRGB with the opacity of their groups in their alpha.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    /// A filled rounded rectangle; `blur`: what lies beneath is blurred
    /// first (the dimming layer).
    Fill {
        rect: PxRect,
        radius: f64,
        color: Color,
        blur: bool,
        clip: Option<PxRect>,
    },
    /// A border of `width` inside `rect`'s rounded edge.
    Border {
        rect: PxRect,
        radius: f64,
        width: f64,
        color: Color,
        clip: Option<PxRect>,
    },
    /// A rounded shadow: `rect` is its whole box
    /// `rect` shrunk by `range`, whose corners are rounded by `radius`.
    Shadow {
        rect: PxRect,
        radius: f64,
        range: f64,
        color: Color,
        clip: Option<PxRect>,
    },
    /// A texture stretched into `rect` at `alpha`, its corners rounded by
    /// `radius`.
    Texture {
        source: TextureSource,
        rect: PxRect,
        alpha: f64,
        radius: f64,
        clip: Option<PxRect>,
    },
    /// Operations drawn into a layer first.
    Layer(Box<Layer>),
}

impl DrawOp {
    /// The pixels the operation may touch (inside its scissor).
    pub fn bounds(&self) -> PxRect {
        let (rect, clip) = match self {
            DrawOp::Fill { rect, clip, .. }
            | DrawOp::Border { rect, clip, .. }
            | DrawOp::Shadow { rect, clip, .. }
            | DrawOp::Texture { rect, clip, .. } => (*rect, *clip),
            DrawOp::Layer(layer) => match &layer.composite {
                Composite::Rounded { rect, clip, .. } | Composite::Mesh { rect, clip, .. } => {
                    (*rect, *clip)
                }
            },
        };
        match clip {
            Some(clip) => rect.intersect(&clip),
            None => rect,
        }
    }

    /// The operation's scissor.
    fn clip_mut(&mut self) -> &mut Option<PxRect> {
        match self {
            DrawOp::Fill { clip, .. }
            | DrawOp::Border { clip, .. }
            | DrawOp::Shadow { clip, .. }
            | DrawOp::Texture { clip, .. } => clip,
            DrawOp::Layer(layer) => match &mut layer.composite {
                Composite::Rounded { clip, .. } | Composite::Mesh { clip, .. } => clip,
            },
        }
    }

    /// The operation moved by `(dx, dy)` pixels (a layer's own operations
    /// stay in the layer's pixels).
    pub fn translate(&mut self, dx: f64, dy: f64) {
        if let Some(clip) = self.clip_mut() {
            *clip = clip.translated(dx, dy);
        }
        match self {
            DrawOp::Fill { rect, .. }
            | DrawOp::Border { rect, .. }
            | DrawOp::Shadow { rect, .. }
            | DrawOp::Texture { rect, .. } => *rect = rect.translated(dx, dy),
            DrawOp::Layer(layer) => match &mut layer.composite {
                Composite::Rounded { rect, .. } | Composite::Mesh { rect, .. } => {
                    *rect = rect.translated(dx, dy)
                }
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

/// Whether a transform keeps lines parallel (no perspective row).
fn is_affine(t: &Transform) -> bool {
    // A perspective row this small changes `W` by less than a millionth over 10,000 px (rounding left over from
    // composing an upright cover's matrix): drawn as affine.
    let w = t.m[2][2];
    w > 0.0 && t.m[2][0].abs() + t.m[2][1].abs() <= 1e-10 * w
}

/// The lengths an affine transform gives the unit vectors of x and y.
fn axis_scales(t: &Transform) -> (f64, f64) {
    let w = t.m[2][2];
    (
        t.m[0][0].hypot(t.m[1][0]) / w,
        t.m[0][1].hypot(t.m[1][1]) / w,
    )
}

/// A rectangle mapped by an affine transform: exact for scales and
/// translations, the bounding box otherwise.
fn map_rect(t: &Transform, r: Rect) -> PxRect {
    let m = t.map_rect(r);
    PxRect::new(m.x, m.y, m.width, m.height)
}

/// The largest stretch (the Jacobian's larger singular value) of a
/// projective map at `p`, `None` behind the eye.
fn stretch_at(t: &Transform, p: Point) -> Option<f64> {
    let [x, y, w] = t.map_homogeneous(p);
    if w <= 0.0 || !w.is_finite() {
        return None;
    }
    let (mx, my) = (x / w, y / w);
    let m = t.m;
    // d(X/W)/dx = (m00 - (X/W) m20) / W, and so on.
    let a = (m[0][0] - mx * m[2][0]) / w;
    let b = (m[0][1] - mx * m[2][1]) / w;
    let c = (m[1][0] - my * m[2][0]) / w;
    let d = (m[1][1] - my * m[2][1]) / w;
    let s = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    let root = (s * s - 4.0 * det * det).max(0.0).sqrt();
    Some(((s + root) / 2.0).sqrt())
}

/// The density of a projected layer: the largest stretch of `t` over the
/// corners and the centre of `bounds` (local units), clamped to
/// [`DENSITY_RANGE`]; 1 when no point lies in front of the eye.
pub fn layer_density(t: &Transform, bounds: &PxRect) -> f64 {
    let points = [
        Point::new(bounds.x, bounds.y),
        Point::new(bounds.right(), bounds.y),
        Point::new(bounds.right(), bounds.bottom()),
        Point::new(bounds.x, bounds.bottom()),
        Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0),
    ];
    let stretch = points
        .iter()
        .filter_map(|p| stretch_at(t, *p))
        .fold(None, |acc: Option<f64>, s| {
            Some(acc.map_or(s, |a| a.max(s)))
        });
    match stretch {
        Some(s) if s.is_finite() && s > 0.0 => s.clamp(DENSITY_RANGE.0, DENSITY_RANGE.1),
        _ => 1.0,
    }
}

/// The mesh that draws a layer of `width` x `height` pixels through `map`
/// (layer pixels to target pixels): the coarsest grid of 1, 2, 4, ... up to
/// [`MAX_MESH_CELLS`] cells per side whose cells stray at most
/// [`MESH_TOLERANCE`] from the projective mapping at their centres (where
/// the two triangles of a cell meet, the affine interpolation along the
/// diagonal gives the average of its ends). Cells with a corner behind the
/// eye are left out. Returns the vertices' bounding box in target pixels and
/// the triangle list (`[x, y, u, v]`, positions relative to the box).
pub fn layer_mesh(map: &Transform, width: f64, height: f64) -> Option<(PxRect, Vec<[f32; 4]>)> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let mut cells = 1usize;
    loop {
        let n = cells;
        let point = |i: usize, j: usize| -> Option<Point> {
            let p = map.try_map(Point::new(
                width * i as f64 / n as f64,
                height * j as f64 / n as f64,
            ))?;
            (p.x.abs() < 1e7 && p.y.abs() < 1e7).then_some(p)
        };
        let grid: Vec<Option<Point>> = (0..=n)
            .flat_map(|j| (0..=n).map(move |i| (i, j)))
            .map(|(i, j)| point(i, j))
            .collect();
        let at = |i: usize, j: usize| grid[j * (n + 1) + i];
        let mut error: f64 = 0.0;
        for j in 0..n {
            for i in 0..n {
                let corners = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                let valid = corners.iter().filter(|c| c.is_some()).count();
                if valid == 0 {
                    continue;
                }
                // A cell cut by the eye's plane: finer cells keep more of its visible part.
                let (Some(a), Some(c)) = (corners[0], corners[2]) else {
                    error = f64::INFINITY;
                    continue;
                };
                if valid < 4 {
                    error = f64::INFINITY;
                }
                let centre = map.try_map(Point::new(
                    width * (i as f64 + 0.5) / n as f64,
                    height * (j as f64 + 0.5) / n as f64,
                ));
                if let Some(centre) = centre {
                    let mid = Point::new((a.x + c.x) / 2.0, (a.y + c.y) / 2.0);
                    error = error.max((centre.x - mid.x).hypot(centre.y - mid.y));
                }
            }
        }
        if error > MESH_TOLERANCE && cells < MAX_MESH_CELLS {
            cells *= 2;
            continue;
        }
        let mut triangles: Vec<(Point, f64, f64)> = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                let (Some(p0), Some(p1), Some(p2), Some(p3)) =
                    (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1))
                else {
                    continue;
                };
                let points = [p0, p1, p2, p3];
                for k in [0, 1, 2, 0, 2, 3] {
                    let (a, b) = corners[k];
                    triangles.push((points[k], a as f64 / n as f64, b as f64 / n as f64));
                }
            }
        }
        if triangles.is_empty() {
            return None;
        }
        let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
        let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (p, _, _) in &triangles {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        let bounds = PxRect::new(x0, y0, x1 - x0, y1 - y0);
        if bounds.is_empty() {
            return None;
        }
        let vertices = triangles
            .iter()
            .map(|(p, u, v)| {
                [
                    ((p.x - bounds.x) / bounds.w) as f32,
                    ((p.y - bounds.y) / bounds.h) as f32,
                    *u as f32,
                    *v as f32,
                ]
            })
            .collect();
        return Some((bounds, vertices));
    }
}

/// Whether `r` lies inside the rounded rectangle `clip` (corners of
/// `radius`) with [`ROUNDING_BAND`] to spare at the arcs. A rounded rectangle
/// is convex, so a rectangle lies inside it when its four corners do.
pub fn inside_rounded(r: &PxRect, clip: &PxRect, radius: f64) -> bool {
    if !clip.contains_rect(r, 1e-6) {
        return false;
    }
    if radius <= 0.0 {
        return true;
    }
    let arc = radius - ROUNDING_BAND;
    let corners = [
        (r.x, r.y),
        (r.right(), r.y),
        (r.right(), r.bottom()),
        (r.x, r.bottom()),
    ];
    corners.iter().all(|(x, y)| {
        let dx = (clip.x + radius - x)
            .max(x - (clip.right() - radius))
            .max(0.0);
        let dy = (clip.y + radius - y)
            .max(y - (clip.bottom() - radius))
            .max(0.0);
        dx <= 0.0 || dy <= 0.0 || (arc > 0.0 && dx.hypot(dy) <= arc)
    })
}

/// A radius clamped to half the rectangle's shorter side.
fn clamp_radius(radius: f64, rect: &PxRect) -> f64 {
    radius.clamp(0.0, (rect.w.min(rect.h) / 2.0).max(0.0))
}

/// `ops` clipped to the rounded rectangle `clip` (target pixels, snapped to
/// whole pixels): operations outside it are left out, those inside it stay,
/// a fill or texture of the clip's own rectangle takes its rounding, one
/// that crosses only straight edges gets a scissor; when any operation
/// crosses a rounded corner otherwise, all of them are drawn into a layer of
/// the clip's rectangle composited with its rounding.
pub fn apply_clip(ops: Vec<DrawOp>, clip: PxRect, radius: f64) -> Vec<DrawOp> {
    let clip = clip.snapped();
    if clip.is_empty() {
        return Vec::new();
    }
    let radius = clamp_radius(radius, &clip);
    let mut needs_layer = false;
    let mut out = Vec::with_capacity(ops.len());
    for mut op in ops {
        let bounds = op.bounds();
        if bounds.is_empty() || clip.intersect(&bounds).is_empty() {
            continue;
        }
        if inside_rounded(&bounds, &clip, radius) {
            out.push(op);
            continue;
        }
        let own_shape = match &mut op {
            DrawOp::Fill {
                rect,
                radius: own,
                clip: None,
                blur: false,
                ..
            }
            | DrawOp::Texture {
                rect,
                radius: own,
                clip: None,
                ..
            } if rect.same_as(&clip, 0.5) => {
                *own = own.max(radius);
                true
            }
            _ => false,
        };
        if own_shape {
            out.push(op);
            continue;
        }
        let cut = bounds.intersect(&clip);
        if inside_rounded(&cut, &clip, radius) {
            let scissor = op.clip_mut();
            let narrowed = match *scissor {
                Some(existing) => existing.intersect(&clip),
                None => clip,
            };
            *scissor = Some(narrowed);
            out.push(op);
            continue;
        }
        needs_layer = true;
        out.push(op);
    }
    if !needs_layer {
        return out;
    }
    for op in &mut out {
        op.translate(-clip.x, -clip.y);
    }
    vec![DrawOp::Layer(Box::new(Layer {
        width: clip.w as u32,
        height: clip.h as u32,
        ops: out,
        composite: Composite::Rounded {
            rect: clip,
            radius,
            clip: None,
        },
    }))]
}

// ---------------------------------------------------------------------------
// The compilation
// ---------------------------------------------------------------------------

/// What the compilation needs besides the primitives.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CompileOptions {
    /// The index in the primitives of the fill drawn with the blur beneath
    /// it (the dimming layer while the renderer's blur is on).
    pub blur: Option<usize>,
}

/// Compiles primitives (output-local logical pixels) into operations in the
/// pixels of a target where one logical pixel is `scale` pixels.
pub fn compile(
    primitives: &[Primitive],
    scale: f64,
    options: CompileOptions,
    resources: &mut dyn Resources,
) -> Vec<DrawOp> {
    let mut compiler = Compiler {
        resources,
        options,
        probing: false,
    };
    let mut ops = Vec::new();
    let mut index = 0;
    while index < primitives.len() {
        // Unbalanced pops end nothing at the top (as `flatten`).
        compiler.walk(
            primitives,
            &mut index,
            Transform::scale(scale, scale),
            1.0,
            &mut ops,
        );
    }
    ops
}

struct Compiler<'a> {
    resources: &'a mut dyn Resources,
    options: CompileOptions,
    /// Probing a layer's extent: primitives that would ask the resources
    /// stand in with their rectangles.
    probing: bool,
}

impl Compiler<'_> {
    /// Compiles from `index` up to the `PopGroup` that ends the current group
    /// (which it consumes) or the end.
    fn walk(
        &mut self,
        primitives: &[Primitive],
        index: &mut usize,
        base: Transform,
        opacity: f64,
        out: &mut Vec<DrawOp>,
    ) {
        while *index < primitives.len() {
            let at = *index;
            *index += 1;
            match &primitives[at] {
                Primitive::PopGroup => return,
                Primitive::PushGroup(group) => {
                    let opacity = opacity * group.opacity;
                    let full = base.then(group.transform);
                    if opacity <= 0.0 || !opacity.is_finite() {
                        skip_group(primitives, index);
                    } else if is_affine(&full) {
                        let mut ops = Vec::new();
                        self.walk(primitives, index, full, opacity, &mut ops);
                        if let Some(clip) = group.clip {
                            let (rect, radius) = clip_px(&full, &clip);
                            ops = apply_clip(ops, rect, radius);
                        }
                        out.extend(ops);
                    } else {
                        self.projected(primitives, index, full, opacity, group.clip, out);
                    }
                }
                primitive => self.leaf(at, primitive, &base, opacity, out),
            }
        }
    }

    /// A group whose transform `full` (its local coordinates to target
    /// pixels) is projective: its contents in a layer of their own, drawn as
    /// a mesh.
    fn projected(
        &mut self,
        primitives: &[Primitive],
        index: &mut usize,
        full: Transform,
        opacity: f64,
        clip: Option<RoundedRect>,
        out: &mut Vec<DrawOp>,
    ) {
        let start = *index;
        // The extent in local units, without asking the resources.
        let probing = std::mem::replace(&mut self.probing, true);
        let mut probe = Vec::new();
        let mut end = start;
        self.walk(
            primitives,
            &mut end,
            Transform::IDENTITY,
            opacity,
            &mut probe,
        );
        self.probing = probing;
        *index = end;
        let local = bounds_of(&probe);
        if local.is_empty() {
            return;
        }
        let mut density = layer_density(&full, &local);
        loop {
            let mut ops = Vec::new();
            let mut at = start;
            let base = Transform::scale(density, density);
            self.walk(primitives, &mut at, base, opacity, &mut ops);
            if let Some(clip) = clip {
                let (rect, radius) = clip_px(&base, &clip);
                ops = apply_clip(ops, rect, radius);
            }
            let bounds = bounds_of(&ops);
            if bounds.is_empty() {
                return;
            }
            let (x0, y0) = (bounds.x.floor(), bounds.y.floor());
            let (width, height) = (bounds.right().ceil() - x0, bounds.bottom().ceil() - y0);
            let side = width.max(height);
            if side > MAX_LAYER_SIDE && density > DENSITY_RANGE.0 / 64.0 {
                density *= MAX_LAYER_SIDE / side * 0.999;
                continue;
            }
            for op in &mut ops {
                op.translate(-x0, -y0);
            }
            // Layer pixels to target pixels: back to local units, then the
            // group's projection.
            let map = full
                .then(Transform::scale(1.0 / density, 1.0 / density))
                .then(Transform::translate(x0, y0));
            if let Some((rect, vertices)) = layer_mesh(&map, width, height) {
                out.push(DrawOp::Layer(Box::new(Layer {
                    width: width as u32,
                    height: height as u32,
                    ops,
                    composite: Composite::Mesh {
                        rect,
                        vertices,
                        clip: None,
                    },
                })));
            }
            return;
        }
    }

    fn leaf(
        &mut self,
        index: usize,
        primitive: &Primitive,
        base: &Transform,
        opacity: f64,
        out: &mut Vec<DrawOp>,
    ) {
        let (sx, sy) = axis_scales(base);
        let s = sx.min(sy);
        match primitive {
            Primitive::Fill { shape, color } => {
                let rect = map_rect(base, shape.rect);
                let color = faded(*color, opacity);
                if rect.is_empty() || color.a <= 0.0 {
                    return;
                }
                out.push(DrawOp::Fill {
                    rect,
                    radius: clamp_radius(shape.radius * s, &rect),
                    color,
                    blur: self.options.blur == Some(index),
                    clip: None,
                });
            }
            Primitive::Border {
                shape,
                width,
                color,
            } => {
                let rect = map_rect(base, shape.rect);
                let color = faded(*color, opacity);
                if rect.is_empty() || color.a <= 0.0 || *width <= 0.0 {
                    return;
                }
                out.push(DrawOp::Border {
                    rect,
                    radius: clamp_radius(shape.radius * s, &rect),
                    width: width * s,
                    color,
                    clip: None,
                });
            }
            Primitive::Shadow {
                shape,
                offset,
                blur,
                spread,
                color,
            } => {
                let color = faded(*color, opacity);
                if color.a <= 0.0 {
                    return;
                }
                let moved = Rect::new(
                    shape.rect.x + offset.x - spread,
                    shape.rect.y + offset.y - spread,
                    shape.rect.width + 2.0 * spread,
                    shape.rect.height + 2.0 * spread,
                );
                let radius = (shape.radius + spread).max(0.0);
                if blur * s < 1.0 {
                    // Too little blur for the falloff: the shape itself.
                    let rect = map_rect(base, moved);
                    if !rect.is_empty() {
                        out.push(DrawOp::Fill {
                            rect,
                            radius: clamp_radius(radius * s, &rect),
                            color,
                            blur: false,
                            clip: None,
                        });
                    }
                    return;
                }
                let half = blur / 2.0;
                let whole = Rect::new(
                    moved.x - half,
                    moved.y - half,
                    moved.width + blur,
                    moved.height + blur,
                );
                let rect = map_rect(base, whole);
                if rect.is_empty() {
                    return;
                }
                out.push(DrawOp::Shadow {
                    rect,
                    radius: (radius - half).max(0.0) * s,
                    range: blur * s,
                    color,
                    clip: None,
                });
            }
            Primitive::Window { address, dest } => {
                if self.probing {
                    out.push(placeholder(map_rect(base, *dest)));
                    return;
                }
                let Some(picture) = self.resources.window(address) else {
                    return;
                };
                if picture.size.width <= 0.0 || picture.size.height <= 0.0 {
                    return;
                }
                let kx = dest.width / picture.size.width;
                let ky = dest.height / picture.size.height;
                for piece in picture.pieces {
                    let r = Rect::new(
                        dest.x + piece.rect.x * kx,
                        dest.y + piece.rect.y * ky,
                        piece.rect.width * kx,
                        piece.rect.height * ky,
                    );
                    let rect = map_rect(base, r);
                    if rect.is_empty() {
                        continue;
                    }
                    out.push(DrawOp::Texture {
                        source: TextureSource::Surface {
                            surface: piece.surface,
                            uv: piece.uv,
                        },
                        rect,
                        alpha: opacity,
                        radius: 0.0,
                        clip: None,
                    });
                }
            }
            Primitive::Image { path, dest } => {
                let rect = map_rect(base, *dest);
                if rect.is_empty() {
                    return;
                }
                if self.probing {
                    out.push(placeholder(rect));
                    return;
                }
                let width = rect.w.round().max(1.0) as u32;
                let height = rect.h.round().max(1.0) as u32;
                let Some((fw, fh)) = self.resources.image(path, width, height) else {
                    return;
                };
                let x = (rect.x + (rect.w - f64::from(fw)) / 2.0).round();
                let y = (rect.y + (rect.h - f64::from(fh)) / 2.0).round();
                out.push(DrawOp::Texture {
                    source: TextureSource::Image {
                        path: path.clone(),
                        width,
                        height,
                    },
                    rect: PxRect::new(x, y, f64::from(fw), f64::from(fh)),
                    alpha: opacity,
                    radius: 0.0,
                    clip: None,
                });
            }
            Primitive::Symbol {
                name,
                rect,
                size,
                color,
            } => {
                let r = map_rect(base, *rect);
                if r.is_empty() || color.a <= 0.0 {
                    return;
                }
                if self.probing {
                    out.push(placeholder(r));
                    return;
                }
                let (x, y) = (r.x.round(), r.y.round());
                let Some(info) = self.resources.symbol(name, *size, *color, (r.w, r.h), s) else {
                    return;
                };
                out.push(raster_op(info, x, y, opacity));
            }
            Primitive::Text(run) => {
                let origin = base.map(run.origin);
                if self.probing {
                    out.push(placeholder(PxRect::new(origin.x, origin.y, 0.0, 0.0)));
                    return;
                }
                if run.color.a <= 0.0 {
                    return;
                }
                let Some(info) = self.resources.text(run, s) else {
                    return;
                };
                out.push(raster_op(info, origin.x.round(), origin.y.round(), opacity));
            }
            Primitive::PushGroup(_) | Primitive::PopGroup => {}
        }
    }
}

/// Moves `index` past the `PopGroup` that ends the group it is in.
fn skip_group(primitives: &[Primitive], index: &mut usize) {
    let mut depth = 1usize;
    while *index < primitives.len() {
        match primitives[*index] {
            Primitive::PushGroup(_) => depth += 1,
            Primitive::PopGroup => depth -= 1,
            _ => {}
        }
        *index += 1;
        if depth == 0 {
            return;
        }
    }
}

/// A clip's rectangle and radius in target pixels (affine `t`).
fn clip_px(t: &Transform, clip: &RoundedRect) -> (PxRect, f64) {
    let (sx, sy) = axis_scales(t);
    (map_rect(t, clip.rect), clip.radius * sx.min(sy))
}

/// A colour drawn at `opacity`.
fn faded(color: Color, opacity: f64) -> Color {
    Color {
        a: (f64::from(color.a) * opacity) as f32,
        ..color
    }
}

fn placeholder(rect: PxRect) -> DrawOp {
    DrawOp::Texture {
        source: TextureSource::Placeholder,
        rect,
        alpha: 1.0,
        radius: 0.0,
        clip: None,
    }
}

fn raster_op(info: RasterInfo, x: f64, y: f64, alpha: f64) -> DrawOp {
    DrawOp::Texture {
        rect: PxRect::new(
            x + info.left,
            y + info.top,
            f64::from(info.width),
            f64::from(info.height),
        ),
        source: TextureSource::Raster(info.key),
        alpha,
        radius: 0.0,
        clip: None,
    }
}

/// The union of the operations' bounds (a point-sized placeholder counts as
/// its point).
fn bounds_of(ops: &[DrawOp]) -> PxRect {
    let mut bounds = PxRect::default();
    for op in ops {
        let b = op.bounds();
        let b = if b.w == 0.0 && b.h == 0.0 && b.x.is_finite() {
            PxRect::new(b.x, b.y, 1e-9, 1e-9)
        } else {
            b
        };
        bounds = bounds.union(&b);
    }
    bounds
}

// ---------------------------------------------------------------------------
// The element
// ---------------------------------------------------------------------------

/// What an overview element draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverviewContent {
    /// The overview scene in the output's work area.
    Scene,
    /// The navigation card, over everything on the output.
    Card,
}

/// The overview's pass element: the scene of one output (or its navigation
/// card) drawn in its place in the render pass.
pub struct OverviewPassElement {
    base: PassElementBase,
    /// The output.
    pub monitor: MonitorWp,
    /// Scene or card.
    pub content: OverviewContent,
    /// The primitives (output-local logical pixels).
    pub primitives: Vec<Primitive>,
    /// The work area (output-local logical pixels): nothing of the scene is
    /// drawn outside it; `None` for the card.
    pub work_area: Option<Rect>,
}

impl OverviewPassElement {
    /// The element of `scene` on `monitor`.
    pub fn from_scene(monitor: &MonitorSp, scene: Scene) -> OverviewPassElement {
        OverviewPassElement {
            base: PassElementBase::default(),
            monitor: monitor.downgrade(),
            content: OverviewContent::Scene,
            primitives: scene.primitives,
            work_area: Some(scene.work_area),
        }
    }

    /// The element of the navigation card's primitives on `monitor`.
    pub fn from_card(monitor: &MonitorSp, primitives: Vec<Primitive>) -> OverviewPassElement {
        OverviewPassElement {
            base: PassElementBase::default(),
            monitor: monitor.downgrade(),
            content: OverviewContent::Card,
            primitives,
            work_area: None,
        }
    }

    /// The overview's element for `monitor` while it shows there
    /// (`overview::render::scene_for`; never on a kiosk output, never while
    /// the session is locked).
    pub fn scene_element(monitor: &MonitorSp) -> Option<OverviewPassElement> {
        if crate::kiosk::kiosk_manager::is_kiosk_output(monitor) {
            return None;
        }
        let scene = crate::overview::render::scene_for(monitor)?;
        Some(OverviewPassElement::from_scene(monitor, scene))
    }

    /// The navigation card's element for `monitor` while it shows there
    /// (`overview::render::card_for`). Without a card or a scene on the
    /// output, the output's cached textures are dropped.
    pub fn card_element(monitor: &MonitorSp) -> Option<OverviewPassElement> {
        let card = if crate::kiosk::kiosk_manager::is_kiosk_output(monitor) {
            None
        } else {
            crate::overview::render::card_for(monitor)
        };
        match card {
            Some(primitives) if !primitives.is_empty() => {
                Some(OverviewPassElement::from_card(monitor, primitives))
            }
            _ => {
                if !crate::overview::render::shows_on(monitor) {
                    forget_output(&monitor.name.get());
                }
                None
            }
        }
    }

    /// The element as a pass element.
    pub fn boxed(self) -> Up<dyn IPassElement> {
        upcast!(make_unique(self), dyn IPassElement)
    }

    /// The opacity of the scene's content (its root group), 1 for the card:
    /// below 1 while the overview fades going home or closing.
    pub fn content_opacity(&self) -> f64 {
        match (self.content, self.primitives.first()) {
            (OverviewContent::Scene, Some(Primitive::PushGroup(group))) => group.opacity,
            _ => 1.0,
        }
    }

    /// Whether the desktop shows through the scene (its content fades): the
    /// renderer then draws the workspace below it, as the shell's layer
    /// window let the desktop show through (docs/OVERVIEW.md section 5).
    pub fn desktop_shows_through(&self) -> bool {
        self.content == OverviewContent::Scene && self.content_opacity() < 1.0
    }

    /// The index of the dimming layer: the first primitive inside the content
    /// group when it is a fill of the whole work area (docs/OVERVIEW.md
    /// section 14.4.6), `None` for the card.
    pub fn dimming_index(&self) -> Option<usize> {
        let area = self.work_area?;
        match (self.primitives.first(), self.primitives.get(1)) {
            (Some(Primitive::PushGroup(_)), Some(Primitive::Fill { shape, .. }))
                if shape.rect.x == 0.0
                    && shape.rect.y == 0.0
                    && shape.rect.width == area.width
                    && shape.rect.height == area.height =>
            {
                Some(1)
            }
            _ => None,
        }
    }

    /// Whether the dimming layer blurs what lies beneath it: the renderer's
    /// blur is on (`decoration:blur:enabled`) and the scene has a dimming
    /// layer (docs/OVERVIEW.md section 13.2 item 9).
    pub fn blurs_dimming(&self) -> bool {
        self.dimming_index().is_some() && blur_enabled()
    }

    /// The operations of the element in the pixels of a target where one
    /// logical pixel is `scale` pixels (the output's scale).
    pub fn compile(&self, scale: f64, resources: &mut dyn Resources) -> Vec<DrawOp> {
        let options = CompileOptions {
            blur: if self.blurs_dimming() {
                self.dimming_index()
            } else {
                None
            },
        };
        let ops = compile(&self.primitives, scale, options, resources);
        match self.work_area {
            Some(area) => apply_clip(
                ops,
                PxRect::new(
                    area.x * scale,
                    area.y * scale,
                    area.width * scale,
                    area.height * scale,
                ),
                0.0,
            ),
            None => ops,
        }
    }

    /// The logical rectangle (output-local) the element draws in.
    fn logical_bounds(&self) -> Option<Rect> {
        if let Some(area) = self.work_area {
            return Some(area);
        }
        let mut bounds = PxRect::default();
        for flat in hyperwm_overview::scene::flatten(&self.primitives) {
            if let Some(r) = flat.rect() {
                // A shadow's blur reaches beyond its shape.
                let grow = match flat.primitive {
                    Primitive::Shadow {
                        blur,
                        spread,
                        offset,
                        ..
                    } => blur + spread.abs() + offset.x.abs().max(offset.y.abs()),
                    _ => 0.0,
                };
                bounds = bounds.union(&PxRect::new(r.x, r.y, r.width, r.height).expanded(grow));
            }
        }
        (!bounds.is_empty()).then(|| Rect::new(bounds.x, bounds.y, bounds.w, bounds.h))
    }
}

hyperwm_utils::impl_castable!(OverviewPassElement: dyn IPassElement);
impl Object for OverviewPassElement {}

impl IPassElement for OverviewPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let monitor = self.monitor.lock();
        let Some(m) = monitor.try_deref() else {
            return Vec::new();
        };
        if !G_RENDERER.try_pin().is_some_and(|r| r.has_backend()) {
            return Vec::new();
        }
        // Every primitive is premultiplied over what lies beneath: the blend state a frame keeps on after the first
        // `end()` (which leaves it on), set here for a renderer's first frame as well.
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.blend(true);
        }
        let scale = f64::from(m.scale.get());
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let output = m.name.get();
        with_cache(&output, self.content, |cache| {
            cache.begin_frame();
            let ops = with_fonts(|fonts| {
                let mut resources = LiveResources {
                    cache: &mut *cache,
                    fonts,
                };
                self.compile(scale, &mut resources)
            });
            let elements = Realiser {
                ctx,
                cache: &*cache,
            }
            .elements(ops);
            cache.end_frame();
            elements
        })
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        self.blurs_dimming()
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    fn pass_name(&self) -> &'static str {
        "OverviewPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }

    fn bounding_box(&self, ctx: &RenderContext) -> Option<CBox> {
        let _ = ctx;
        let r = self.logical_bounds()?;
        Some(CBox::new(r.x, r.y, r.width, r.height))
    }

    fn opaque_region(&self, ctx: &RenderContext) -> Region {
        let _ = ctx;
        // The dimming is translucent and nothing else covers the work area.
        Region::default()
    }

    fn disable_simplification(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        // The element draws work buffers of its own in its draw.
        true
    }
}

/// Whether the blur is on
fn blur_enabled() -> bool {
    ConfigValue::<Integer>::new("decoration:blur:enabled").get() != 0
}

// ---------------------------------------------------------------------------
// The live resources and their caches
// ---------------------------------------------------------------------------

/// A raster with its texture.
struct CachedRaster {
    info: Option<RasterInfo>,
    texture: Sp<dyn ITexture>,
    used: bool,
}

/// A decoded image with its texture.
struct CachedImage {
    size: Option<(u32, u32)>,
    texture: Sp<dyn ITexture>,
    used: bool,
}

/// The textures one output's scene (or card) uses: text and symbol rasters
/// and decoded images, kept while frames use them, and the surfaces of the
/// frame being drawn.
#[derive(Default)]
pub struct OutputCache {
    rasters: HashMap<String, CachedRaster>,
    images: HashMap<(PathBuf, u32, u32), CachedImage>,
    surfaces: Vec<(Sp<WlSurfaceResource>, Sp<dyn ITexture>)>,
    shaper: Option<hypertk_text::Shaper>,
    rasterizer: Option<hypertk_text::Rasterizer>,
}

impl OutputCache {
    fn begin_frame(&mut self) {
        self.surfaces.clear();
        for raster in self.rasters.values_mut() {
            raster.used = false;
        }
        for image in self.images.values_mut() {
            image.used = false;
        }
    }

    /// Drops what the frame did not use (cache invalidation: a text, colour,
    /// scale or icon no longer drawn).
    fn end_frame(&mut self) {
        self.rasters.retain(|_, raster| raster.used);
        self.images.retain(|_, image| image.used);
        self.surfaces.clear();
    }

    /// The keys of the cached rasters (tests).
    pub fn raster_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.rasters.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// The cached images: path and the size they were fitted into (tests).
    pub fn image_keys(&self) -> Vec<(PathBuf, u32, u32)> {
        let mut keys: Vec<(PathBuf, u32, u32)> = self.images.keys().cloned().collect();
        keys.sort();
        keys
    }
}

thread_local! {
    /// The caches, per output and content.
    static CACHES: RefCell<HashMap<(String, OverviewContent), OutputCache>> = RefCell::new(HashMap::new());
    /// Fonts that replace the overview manager's (tests).
    static FONT_OVERRIDE: RefCell<Option<crate::overview::text::FontMeasurer>> = const { RefCell::new(None) };
}

fn with_cache<R>(
    output: &str,
    content: OverviewContent,
    f: impl FnOnce(&mut OutputCache) -> R,
) -> R {
    CACHES.with(|caches| {
        let mut caches = caches.borrow_mut();
        let cache = caches.entry((output.to_owned(), content)).or_default();
        f(cache)
    })
}

/// Runs `f` with the cache of `output`'s `content`, if there is one (tests).
pub fn inspect_cache<R>(
    output: &str,
    content: OverviewContent,
    f: impl FnOnce(&OutputCache) -> R,
) -> Option<R> {
    CACHES.with(|caches| caches.borrow().get(&(output.to_owned(), content)).map(f))
}

/// Drops the cached textures of `output` (its overview and card no longer
/// show).
pub fn forget_output(output: &str) {
    CACHES.with(|caches| {
        caches.borrow_mut().retain(|(name, _), _| name != output);
    });
}

/// Drops every cached texture (the overview manager goes, or the renderer is torn down: textures never outlive the
/// device that made them).
pub fn forget_all() {
    CACHES.with(|caches| caches.borrow_mut().clear());
}

/// Replaces the overview manager's fonts with `fonts` (`None`: the
/// manager's again). For tests, which draw text with fonts they choose.
pub fn set_font_override(fonts: Option<crate::overview::text::FontMeasurer>) {
    FONT_OVERRIDE.with(|f| *f.borrow_mut() = fonts);
}

/// Runs `f` with the font database: the override, else the overview
/// manager's measurer's, else none.
fn with_fonts<R>(f: impl FnOnce(Option<&hypertk_text::FontDb>) -> R) -> R {
    FONT_OVERRIDE.with(|over| {
        let over = over.borrow();
        if let Some(fonts) = over.as_ref() {
            return f(Some(fonts.db()));
        }
        match crate::overview::manager::G_OVERVIEW_MANAGER.try_pin() {
            Some(mgr) => f(Some(mgr.text.db())),
            None => f(None),
        }
    })
}

/// The resources of the running compositor: windows from the desktop model,
/// images and rasters through the output's cache.
struct LiveResources<'a> {
    cache: &'a mut OutputCache,
    fonts: Option<&'a hypertk_text::FontDb>,
}

impl Resources for LiveResources<'_> {
    fn window(&mut self, address: &str) -> Option<WindowPicture> {
        let window = crate::overview::model::window_by_address(address);
        if !window.valid() {
            return None;
        }
        let main = window.wl_surface().resource();
        let main_size = main.try_deref()?.current.borrow().size;
        let geometry = window.backend().geometry().box_;
        let geometry = if geometry.w > 0.0 && geometry.h > 0.0 {
            geometry
        } else {
            CBox::new(0.0, 0.0, main_size.x, main_size.y)
        };
        if geometry.w <= 0.0 || geometry.h <= 0.0 {
            return None;
        }
        let mut pieces = Vec::new();
        let surfaces = &mut self.cache.surfaces;
        main.breadthfirst(&mut |surface, offset| {
            let (texture, size) = {
                let current = surface.current.borrow();
                (current.texture.clone(), current.size)
            };
            if !texture.valid() || !texture.ok() || size.x <= 0.0 || size.y <= 0.0 {
                return;
            }
            let rect = CBox::new(offset.x, offset.y, size.x, size.y);
            let cut = rect.intersection(&geometry);
            if cut.w <= 0.0 || cut.h <= 0.0 {
                return;
            }
            let local = CBox::new(cut.x - offset.x, cut.y - offset.y, cut.w, cut.h);
            let uv = surface_uv(&surface, &local);
            surfaces.push((surface, texture));
            pieces.push(WindowPiece {
                surface: surfaces.len() - 1,
                rect: Rect::new(cut.x - geometry.x, cut.y - geometry.y, cut.w, cut.h),
                uv,
            });
        });
        Some(WindowPicture {
            size: Size::new(geometry.w, geometry.h),
            pieces,
        })
    }

    fn image(&mut self, path: &Path, width: u32, height: u32) -> Option<(u32, u32)> {
        let key = (path.to_owned(), width, height);
        if let Some(image) = self.cache.images.get_mut(&key) {
            image.used = true;
            return image.size;
        }
        let decoded = hypertk_image::decode_path(path, Some((width, height)), 1).ok();
        let (size, texture) = match decoded {
            Some(pixmap) if pixmap.width > 0 && pixmap.height > 0 => {
                let bgra = rgba_to_bgra(&pixmap.data);
                let texture = create_texture(pixmap.width, pixmap.height, &bgra);
                if texture.valid() {
                    (Some((pixmap.width, pixmap.height)), texture)
                } else {
                    (None, Sp::null())
                }
            }
            _ => {
                crate::log!(Warn, "overview: cannot decode the icon {}", path.display());
                (None, Sp::null())
            }
        };
        self.cache.images.insert(
            key,
            CachedImage {
                size,
                texture,
                used: true,
            },
        );
        size
    }

    fn text(&mut self, run: &TextRun, scale: f64) -> Option<RasterInfo> {
        let key = text_key(run, scale);
        let fonts = self.fonts;
        self.raster(key, |shaper, rasterizer| {
            let db = fonts?;
            rasterise_text(db, shaper, rasterizer, run, scale)
        })
    }

    fn symbol(
        &mut self,
        name: &str,
        size: f64,
        color: Color,
        item: (f64, f64),
        scale: f64,
    ) -> Option<RasterInfo> {
        let key = format!(
            "symbol\u{1}{name}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
            size.to_bits(),
            color_key(color),
            item.0.to_bits(),
            item.1.to_bits(),
            scale.to_bits()
        );
        let fonts = self.fonts;
        self.raster(key, |shaper, rasterizer| {
            rasterise_symbol(fonts, shaper, rasterizer, name, size, color, item, scale)
        })
    }
}

impl LiveResources<'_> {
    /// The raster under `key`, made by `make` (premultiplied BGRA rows
    /// placed from the anchor) when it is not cached.
    fn raster(
        &mut self,
        key: String,
        make: impl FnOnce(&mut hypertk_text::Shaper, &mut hypertk_text::Rasterizer) -> Option<Raster>,
    ) -> Option<RasterInfo> {
        if let Some(raster) = self.cache.rasters.get_mut(&key) {
            raster.used = true;
            return raster.info.clone();
        }
        let shaper = self
            .cache
            .shaper
            .get_or_insert_with(hypertk_text::Shaper::new);
        let rasterizer = self
            .cache
            .rasterizer
            .get_or_insert_with(hypertk_text::Rasterizer::new);
        let made = make(shaper, rasterizer);
        let (info, texture) = match made {
            Some(raster) if raster.width > 0 && raster.height > 0 => {
                let texture = create_texture(raster.width, raster.height, &raster.pixels);
                if texture.valid() {
                    (
                        Some(RasterInfo {
                            key: key.clone(),
                            left: f64::from(raster.left),
                            top: f64::from(raster.top),
                            width: raster.width,
                            height: raster.height,
                        }),
                        texture,
                    )
                } else {
                    (None, Sp::null())
                }
            }
            _ => (None, Sp::null()),
        };
        self.cache.rasters.insert(
            key,
            CachedRaster {
                info: info.clone(),
                texture,
                used: true,
            },
        );
        info
    }
}

/// The cache key of a text run at a scale.
fn text_key(run: &TextRun, scale: f64) -> String {
    format!(
        "text\u{1}{}\u{1}{}\u{1}{:?}\u{1}{}\u{1}{}\u{1}{}",
        run.text,
        run.style.pixel_size.to_bits(),
        run.style.weight,
        run.max_width.map_or(u64::MAX, f64::to_bits),
        color_key(run.color),
        scale.to_bits()
    )
}

fn color_key(color: Color) -> String {
    format!(
        "{:08x}{:08x}{:08x}{:08x}",
        color.r.to_bits(),
        color.g.to_bits(),
        color.b.to_bits(),
        color.a.to_bits()
    )
}

/// A texture of premultiplied BGRA rows (DRM_FORMAT_ARGB8888), null without
/// a renderer.
fn create_texture(width: u32, height: u32, bgra: &[u8]) -> Sp<dyn ITexture> {
    match G_RENDERER.try_pin() {
        Some(renderer) => renderer.create_texture_argb(width as i32, height as i32, bgra),
        None => Sp::null(),
    }
}

/// RGBA rows to BGRA rows.
fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for pixel in out.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    out
}

/// The UV rectangle of the part `local` (surface-local logical pixels) of a
/// surface's current buffer, with its viewport source, scale and transform
/// applied as `calculate_uv_for_surface` applies them.
fn surface_uv(surface: &Sp<WlSurfaceResource>, local: &CBox) -> [f64; 4] {
    use crate::helpers::math::math::{invert_transform_wl, transform_from_wl};
    let current = surface.current.borrow();
    let size = current.size;
    let buffer_size = current.buffer_size;
    if buffer_size.x <= 0.0 || buffer_size.y <= 0.0 || size.x <= 0.0 || size.y <= 0.0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    // The part in the coordinates of the transformed, unscaled buffer.
    let mut source = if current.viewport.has_source {
        let vs = current.viewport.source;
        CBox::new(
            vs.x + local.x * vs.w / size.x,
            vs.y + local.y * vs.h / size.y,
            local.w * vs.w / size.x,
            local.h * vs.h / size.y,
        )
    } else {
        let trc = if current.transform.0 % 2 == 1 {
            Vector2D::new(buffer_size.y, buffer_size.x)
        } else {
            buffer_size
        };
        // Without a viewport the surface is the buffer scaled down.
        let kx = trc.x / f64::from(current.scale.max(1)) / size.x;
        let ky = trc.y / f64::from(current.scale.max(1)) / size.y;
        CBox::new(local.x * kx, local.y * ky, local.w * kx, local.h * ky)
    };
    let trc = if current.transform.0 % 2 == 1 {
        Vector2D::new(buffer_size.y, buffer_size.x)
    } else {
        buffer_size
    };
    source.scale(f64::from(current.scale.max(1)));
    source.transform(
        transform_from_wl(invert_transform_wl(current.transform)),
        trc.x,
        trc.y,
    );
    let uv = [
        source.x / buffer_size.x,
        source.y / buffer_size.y,
        (source.x + source.w) / buffer_size.x,
        (source.y + source.h) / buffer_size.y,
    ];
    if uv.iter().all(|v| v.is_finite()) {
        uv
    } else {
        [0.0, 0.0, 1.0, 1.0]
    }
}

// ---------------------------------------------------------------------------
// Rasters
// ---------------------------------------------------------------------------

/// A raster: premultiplied BGRA rows placed at `(left, top)` pixels from its
/// anchor.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Raster {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A canvas of premultiplied RGBA floats that glyph images are composited
/// into.
struct Canvas {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    fn new(left: i32, top: i32, right: i32, bottom: i32) -> Option<Canvas> {
        let width = u32::try_from(right.checked_sub(left)?).ok()?;
        let height = u32::try_from(bottom.checked_sub(top)?).ok()?;
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return None;
        }
        Some(Canvas {
            left,
            top,
            width,
            height,
            pixels: vec![[0.0; 4]; width as usize * height as usize],
        })
    }

    /// Composites a coverage image of `color` (straight) at `(x, y)`.
    fn coverage(&mut self, x: i32, y: i32, width: u32, height: u32, data: &[u8], color: Color) {
        self.blit(x, y, width, height, |i| {
            let c = f32::from(data[i]) / 255.0 * color.a;
            [color.r * c, color.g * c, color.b * c, c]
        });
    }

    /// Composites premultiplied RGBA bytes at `(x, y)`, at `alpha`.
    fn rgba(&mut self, x: i32, y: i32, width: u32, height: u32, data: &[u8], alpha: f32) {
        self.blit(x, y, width, height, |i| {
            let p = &data[i * 4..i * 4 + 4];
            [
                f32::from(p[0]) / 255.0 * alpha,
                f32::from(p[1]) / 255.0 * alpha,
                f32::from(p[2]) / 255.0 * alpha,
                f32::from(p[3]) / 255.0 * alpha,
            ]
        });
    }

    fn blit(&mut self, x: i32, y: i32, width: u32, height: u32, src: impl Fn(usize) -> [f32; 4]) {
        for row in 0..height as i32 {
            let cy = y + row - self.top;
            if cy < 0 || cy >= self.height as i32 {
                continue;
            }
            for col in 0..width as i32 {
                let cx = x + col - self.left;
                if cx < 0 || cx >= self.width as i32 {
                    continue;
                }
                let s = src((row * width as i32 + col) as usize);
                let d = &mut self.pixels[cy as usize * self.width as usize + cx as usize];
                let keep = 1.0 - s[3];
                for (dk, sk) in d.iter_mut().zip(s) {
                    *dk = sk + *dk * keep;
                }
            }
        }
    }

    fn into_raster(self) -> Raster {
        let mut pixels = Vec::with_capacity(self.pixels.len() * 4);
        for p in &self.pixels {
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            pixels.extend_from_slice(&[byte(p[2]), byte(p[1]), byte(p[0]), byte(p[3])]);
        }
        Raster {
            left: self.left,
            top: self.top,
            width: self.width,
            height: self.height,
            pixels,
        }
    }
}

/// A glyph image placed in pixels from an anchor.
struct PlacedGlyph {
    x: i32,
    y: i32,
    image: hypertk_text::GlyphImage,
}

/// Composites placed glyphs of `color` into a raster.
fn glyphs_to_raster(glyphs: Vec<PlacedGlyph>, color: Color) -> Option<Raster> {
    if glyphs.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for g in &glyphs {
        x0 = x0.min(g.x);
        y0 = y0.min(g.y);
        x1 = x1.max(g.x + g.image.width as i32);
        y1 = y1.max(g.y + g.image.height as i32);
    }
    let mut canvas = Canvas::new(x0, y0, x1, y1)?;
    for g in &glyphs {
        match g.image.format {
            hypertk_text::GlyphFormat::Alpha8 => canvas.coverage(
                g.x,
                g.y,
                g.image.width,
                g.image.height,
                &g.image.data,
                color,
            ),
            hypertk_text::GlyphFormat::Rgba8Premultiplied => canvas.rgba(
                g.x,
                g.y,
                g.image.width,
                g.image.height,
                &g.image.data,
                color.a,
            ),
        }
    }
    Some(canvas.into_raster())
}

/// A text run laid out and rasterised at `scale` pixels per logical pixel
/// with the measurer's style (Google Sans Flex, else sans-serif; wght 400),
/// on one line elided at its end beyond its maximum width; placed from its
/// origin (the text item's top-left).
pub fn rasterise_text(
    db: &hypertk_text::FontDb,
    shaper: &mut hypertk_text::Shaper,
    rasterizer: &mut hypertk_text::Rasterizer,
    run: &TextRun,
    scale: f64,
) -> Option<Raster> {
    let mut style = crate::overview::text::FontMeasurer::text_style(&run.style);
    style.size = (run.style.pixel_size * scale) as f32;
    let paragraph = hypertk_text::ParagraphStyle {
        max_width: run.max_width.map(|w| (w * scale) as f32),
        wrap: hypertk_text::Wrap::NoWrap,
        elide: hypertk_text::Elide::End,
        max_lines: Some(1),
        ..hypertk_text::ParagraphStyle::default()
    };
    let layout = hypertk_text::layout(
        db,
        shaper,
        &hypertk_text::RichText::plain(&run.text),
        &style,
        &paragraph,
    );
    let mut glyphs = Vec::new();
    for glyph_run in &layout.runs {
        for glyph in &glyph_run.glyphs {
            let x = glyph_run.origin.x + glyph.x;
            let y = glyph_run.origin.y + glyph.y;
            let (key, pixel) = hypertk_text::GlyphKey::new(&glyph_run.font, glyph.id, x);
            if let Some(image) = rasterizer.rasterize(db, &key, &glyph_run.font.variations) {
                glyphs.push(PlacedGlyph {
                    x: pixel + image.left,
                    y: y.round() as i32 + image.top,
                    image,
                });
            }
        }
    }
    glyphs_to_raster(glyphs, run.color)
}

/// The face of Material Symbols Rounded, if the database has it (the shell
/// installs it as "DCommon Material Symbols Rounded"; a system package names
/// it "Material Symbols Rounded").
fn icon_face(db: &hypertk_text::FontDb) -> Option<hypertk_text::FaceId> {
    db.faces()
        .iter()
        .find(|face| {
            face.families
                .iter()
                .any(|family| family.contains(crate::overview::text::ICON_FAMILY))
        })
        .map(|face| face.id)
}

/// A symbol rasterised: the Material Symbols Rounded glyph of `name` (pixel
/// size `round(size)`, opsz `clamp(size, 20, 48)`, wght 400, not filled)
/// centred in an item of `item` pixels as a centred Qt `Text`; without the
/// font, or when the font has no ligature for the name, a plain shape.
#[allow(clippy::too_many_arguments)]
pub fn rasterise_symbol(
    db: Option<&hypertk_text::FontDb>,
    shaper: &mut hypertk_text::Shaper,
    rasterizer: &mut hypertk_text::Rasterizer,
    name: &str,
    size: f64,
    color: Color,
    item: (f64, f64),
    scale: f64,
) -> Option<Raster> {
    let pixel_size = size.round() * scale;
    if pixel_size <= 0.0 {
        return None;
    }
    if let Some(db) = db
        && let Some(face) = icon_face(db)
    {
        let tag = |t: &[u8; 4], value: f32| hypertk_text::Variation {
            tag: hypertk_text::Tag::new(t),
            value,
        };
        let font = hypertk_text::Font {
            face,
            size: pixel_size as f32,
            variations: vec![
                tag(b"FILL", 0.0),
                tag(
                    b"opsz",
                    hyperwm_overview::scene::icon::symbol_opsz(size) as f32,
                ),
                tag(b"wght", 400.0),
            ],
            features: Vec::new(),
        };
        let glyph_run = shaper.shape(db, &font, name, hypertk_text::Direction::Ltr, None, None);
        if let [glyph] = glyph_run.glyphs.as_slice()
            && glyph.id != 0
        {
            let metrics = glyph_run.metrics;
            let pen = (item.0 - f64::from(glyph_run.advance)) / 2.0;
            let line = f64::from(metrics.ascent + metrics.descent);
            let baseline = ((item.1 - line) / 2.0 + f64::from(metrics.ascent)).round();
            let (key, pixel) = hypertk_text::GlyphKey::new(&font, glyph.id, pen as f32);
            let image = rasterizer.rasterize(db, &key, &font.variations)?;
            return glyphs_to_raster(
                vec![PlacedGlyph {
                    x: pixel + image.left,
                    y: baseline as i32 + image.top,
                    image,
                }],
                color,
            );
        }
    }
    symbol_shape(name, pixel_size, color, item)
}

/// The plain shape of a symbol without its font: Material's 24-unit grid
/// scaled to `pixel_size` and centred in the item.
pub fn symbol_shape(name: &str, pixel_size: f64, color: Color, item: (f64, f64)) -> Option<Raster> {
    use hypertk_core::geom::Point as P;
    use hypertk_text::PathCommand as C;
    use hyperwm_overview::scene::icon::symbols;

    let side = pixel_size.ceil().max(1.0) as u32;
    let unit = pixel_size / 24.0;
    let mut path: Vec<C> = Vec::new();
    let mut polygon = |points: &[(f64, f64)]| {
        for (i, (x, y)) in points.iter().enumerate() {
            let p = P::new((x * unit) as f32, (y * unit) as f32);
            path.push(if i == 0 { C::MoveTo(p) } else { C::LineTo(p) });
        }
        path.push(C::Close);
    };
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let hole = |x0: f64, y0: f64, x1: f64, y1: f64| vec![(x0, y0), (x0, y1), (x1, y1), (x1, y0)];
    // A bar of `thickness` from `a` to `b`.
    let bar = |a: (f64, f64), b: (f64, f64), thickness: f64| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx.hypot(dy).max(1e-9);
        let (nx, ny) = (
            -dy / length * thickness / 2.0,
            dx / length * thickness / 2.0,
        );
        vec![
            (a.0 + nx, a.1 + ny),
            (b.0 + nx, b.1 + ny),
            (b.0 - nx, b.1 - ny),
            (a.0 - nx, a.1 - ny),
        ]
    };
    match name {
        n if n == symbols::ADD => {
            polygon(&rect(11.0, 5.0, 13.0, 19.0));
            polygon(&rect(5.0, 11.0, 19.0, 13.0));
        }
        n if n == symbols::CLOSE => {
            polygon(&bar((6.0, 6.0), (18.0, 18.0), 2.0));
            polygon(&bar((18.0, 6.0), (6.0, 18.0), 2.0));
        }
        n if n == symbols::DESKTOP_WINDOWS => {
            polygon(&rect(2.0, 3.0, 22.0, 17.0));
            polygon(&hole(4.0, 5.0, 20.0, 15.0));
            polygon(&rect(11.0, 17.0, 13.0, 19.0));
            polygon(&rect(8.0, 19.0, 16.0, 21.0));
        }
        n if n == symbols::GRID_VIEW => {
            for (x, y) in [(3.0, 3.0), (13.0, 3.0), (3.0, 13.0), (13.0, 13.0)] {
                polygon(&rect(x, y, x + 8.0, y + 8.0));
            }
        }
        n if n == symbols::ARROW_FORWARD => {
            polygon(&rect(4.0, 11.0, 14.0, 13.0));
            polygon(&[
                (12.0, 4.0),
                (20.0, 12.0),
                (12.0, 20.0),
                (10.6, 18.6),
                (17.2, 12.0),
                (10.6, 5.4),
            ]);
        }
        n if n == symbols::ARROW_BACK => {
            polygon(&rect(10.0, 11.0, 20.0, 13.0));
            polygon(&[
                (12.0, 4.0),
                (13.4, 5.4),
                (6.8, 12.0),
                (13.4, 18.6),
                (12.0, 20.0),
                (4.0, 12.0),
            ]);
        }
        n if n == symbols::EXPAND_LESS => {
            polygon(&[
                (12.0, 8.0),
                (18.0, 14.0),
                (16.6, 15.4),
                (12.0, 10.8),
                (7.4, 15.4),
                (6.0, 14.0),
            ]);
        }
        _ => {
            let points: Vec<(f64, f64)> = (0..32)
                .map(|i| {
                    let a = f64::from(i) * std::f64::consts::TAU / 32.0;
                    (12.0 + 8.0 * a.cos(), 12.0 + 8.0 * a.sin())
                })
                .collect();
            polygon(&points);
        }
    }
    let coverage = hypertk_text::fill_path(&path, P::new(0.0, 0.0), side, side);
    let left = ((item.0 - pixel_size) / 2.0).round() as i32;
    let top = ((item.1 - pixel_size) / 2.0).round() as i32;
    let mut canvas = Canvas::new(left, top, left + side as i32, top + side as i32)?;
    canvas.coverage(left, top, side, side, &coverage, color);
    Some(canvas.into_raster())
}

// ---------------------------------------------------------------------------
// Realising the operations
// ---------------------------------------------------------------------------

/// Turns operations into pass elements, drawing layers into work buffers on
/// the way.
struct Realiser<'a> {
    ctx: &'a RenderContext,
    cache: &'a OutputCache,
}

fn rgba_color(color: Color) -> ColorRgba {
    ColorRgba::new(color.r, color.g, color.b, color.a)
}

fn element<T>(element: T) -> Up<dyn IPassElement>
where
    T: IPassElement + Object + hyperwm_utils::memory::Castable + 'static,
{
    upcast!(make_unique(element), dyn IPassElement)
}

fn clip_box(clip: Option<PxRect>) -> CBox {
    clip.map(PxRect::to_cbox).unwrap_or_default()
}

impl Realiser<'_> {
    /// The pass elements of `ops`, in order.
    fn elements(&self, ops: Vec<DrawOp>) -> Vec<Up<dyn IPassElement>> {
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            if let Some(e) = self.element(op) {
                out.push(e);
            }
        }
        out
    }

    fn element(&self, op: DrawOp) -> Option<Up<dyn IPassElement>> {
        match op {
            DrawOp::Fill {
                rect,
                radius,
                color,
                blur,
                clip,
            } => Some(element(RectPassElement::new(RectData {
                box_: rect.to_cbox(),
                color: rgba_color(color),
                round: radius.round() as i32,
                rounding_power: ROUNDING_POWER,
                blur,
                blur_a: 1.0,
                clip_box: clip_box(clip),
                ..RectData::default()
            }))),
            DrawOp::Border {
                rect,
                radius,
                width,
                color,
                clip,
            } => {
                let scale = self.monitor_scale();
                let border_size = (width / scale).round().max(1.0) as i32;
                let thick = (f64::from(border_size) * scale).round();
                let inner = rect.expanded(-thick);
                if inner.w <= 0.0 || inner.h <= 0.0 {
                    return None;
                }
                Some(OverviewDrawElement::boxed(
                    DrawKind::Border {
                        rect: inner.to_cbox(),
                        color: rgba_color(color),
                        round: (radius - thick).max(0.0).round() as i32,
                        outer_round: radius.round() as i32,
                        border_size,
                    },
                    clip,
                ))
            }
            DrawOp::Shadow {
                rect,
                radius,
                range,
                color,
                clip,
            } => {
                if rect.w <= 0.0 || rect.h <= 0.0 {
                    return None;
                }
                Some(OverviewDrawElement::boxed(
                    DrawKind::Shadow {
                        rect: rect.to_cbox(),
                        round: radius.round() as i32,
                        range: range.round().max(1.0) as i32,
                        color: rgba_color(color),
                    },
                    clip,
                ))
            }
            DrawOp::Texture {
                source,
                rect,
                alpha,
                radius,
                clip,
            } => self.texture(source, rect, alpha, radius, clip),
            DrawOp::Layer(layer) => self.layer(*layer),
        }
    }

    fn monitor_scale(&self) -> f64 {
        let monitor = self.ctx.data.borrow().monitor.lock();
        monitor
            .try_deref()
            .map(|m| f64::from(m.scale.get()))
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0)
    }

    fn texture(
        &self,
        source: TextureSource,
        rect: PxRect,
        alpha: f64,
        radius: f64,
        clip: Option<PxRect>,
    ) -> Option<Up<dyn IPassElement>> {
        let data = |tex: Sp<dyn ITexture>| TexRenderData {
            tex,
            box_: rect.to_cbox(),
            a: alpha as f32,
            round: radius.round() as i32,
            rounding_power: ROUNDING_POWER,
            clip_box: clip_box(clip),
            ..TexRenderData::default()
        };
        match source {
            TextureSource::Surface { surface, uv } => {
                let (resource, texture) = self.cache.surfaces.get(surface)?.clone();
                let mut tex = data(texture);
                tex.surface = resource.clone();
                tex.allow_custom_uv = true;
                Some(OverviewDrawElement::boxed(
                    DrawKind::Surface {
                        surface: resource,
                        data: tex,
                        uv,
                    },
                    None,
                ))
            }
            TextureSource::Image {
                path,
                width,
                height,
            } => {
                let image = self.cache.images.get(&(path, width, height))?;
                image
                    .texture
                    .valid()
                    .then(|| element(TexPassElement::new(data(image.texture.clone()))))
            }
            TextureSource::Raster(key) => {
                let raster = self.cache.rasters.get(&key)?;
                raster
                    .texture
                    .valid()
                    .then(|| element(TexPassElement::new(data(raster.texture.clone()))))
            }
            TextureSource::Placeholder => None,
        }
    }

    /// Draws `layer`'s operations into a work buffer now and returns the
    /// element that composites it.
    fn layer(&self, layer: Layer) -> Option<Up<dyn IPassElement>> {
        if layer.width == 0 || layer.height == 0 {
            return None;
        }
        let fb = self.render_layer(&layer)?;
        let texture = fb.get_texture();
        if !texture.valid() {
            return None;
        }
        match layer.composite {
            Composite::Rounded { rect, radius, clip } => Some(OverviewDrawElement::boxed(
                DrawKind::Composite {
                    fb,
                    data: TexRenderData {
                        tex: texture,
                        box_: rect.to_cbox(),
                        a: 1.0,
                        round: radius.round() as i32,
                        rounding_power: ROUNDING_POWER,
                        clip_box: clip_box(clip),
                        ..TexRenderData::default()
                    },
                },
                None,
            )),
            Composite::Mesh {
                rect,
                vertices,
                clip,
            } => Some(OverviewDrawElement::boxed(
                DrawKind::Mesh {
                    fb,
                    rect: rect.to_cbox(),
                    vertices: vertices
                        .iter()
                        .map(|v| MeshRenderVertex {
                            x: v[0],
                            y: v[1],
                            u: v[2],
                            v: v[3],
                        })
                        .collect(),
                },
                clip,
            )),
        }
    }

    /// A work buffer of the layer's size with its operations drawn on a
    /// transparent clear (as the transformed window's canvas is prepared).
    fn render_layer(&self, layer: &Layer) -> Option<Sp<dyn IFramebuffer>> {
        let ctx = self.ctx;
        let renderer = G_RENDERER.try_pin()?;
        let vkimpl = G_VULKAN.try_pin()?;
        let size = Vector2D::new(f64::from(layer.width), f64::from(layer.height));
        let fb = renderer.get_work_buffer(ctx, Some(size));
        if !fb.valid() {
            crate::log!(
                Err,
                "overview: no work buffer of {}x{}",
                layer.width,
                layer.height
            );
            return None;
        }
        let canvas = Region::from_rect(0.0, 0.0, size.x, size.y);
        {
            let _bindings = vkimpl.binding_guard();
            let _state = ctx.save_draw_state();
            renderer.bind_fb(ctx, fb.clone());
            {
                let mut d = ctx.data.borrow_mut(); // leaf
                d.surface = hyperwm_utils::memory::Wp::null();
                d.clip_box = CBox::default();
                d.damage = canvas.clone();
                d.transform_damage = false;
                d.fb_size = size;
                d.render_modif = RenderModifData::default();
                d.no_simplify = true;
            }
            renderer.set_projection_type(ctx, RenderProjectionType::Export);
            renderer.draw_clear(
                ctx,
                &ClearData {
                    color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                },
                &Region::default(),
            );
            let er = renderer.element_renderer();
            let er = er.try_pin()?;
            for op in layer.ops.iter().cloned() {
                if let Some(e) = self.element(op) {
                    draw_element(&*er, ctx, e.downgrade(), &canvas);
                }
            }
        }
        Some(fb)
    }
}

/// What the private leaf element draws.
enum DrawKind {
    /// A border of `border_size` logical pixels outside the inner `rect`.
    Border {
        rect: CBox,
        color: ColorRgba,
        round: i32,
        outer_round: i32,
        border_size: i32,
    },
    /// A rounded shadow.
    Shadow {
        rect: CBox,
        round: i32,
        range: i32,
        color: ColorRgba,
    },
    /// A window surface with the UV rectangle of the part shown.
    Surface {
        surface: Sp<WlSurfaceResource>,
        data: TexRenderData,
        uv: [f64; 4],
    },
    /// A layer composited as a texture (kept alive with its work buffer).
    Composite {
        fb: Sp<dyn IFramebuffer>,
        data: TexRenderData,
    },
    /// A layer drawn as a mesh.
    Mesh {
        fb: Sp<dyn IFramebuffer>,
        rect: CBox,
        vertices: Vec<MeshRenderVertex>,
    },
}

/// The overview's leaf element for what no other element takes as plain
/// data; it draws in its `draw` (with its scissor) and returns no
/// sub-elements.
struct OverviewDrawElement {
    base: PassElementBase,
    kind: DrawKind,
    clip: CBox,
}

impl OverviewDrawElement {
    fn boxed(kind: DrawKind, clip: Option<PxRect>) -> Up<dyn IPassElement> {
        element(OverviewDrawElement {
            base: PassElementBase::default(),
            kind,
            clip: clip_box(clip),
        })
    }
}

hyperwm_utils::impl_castable!(OverviewDrawElement: dyn IPassElement);
impl Object for OverviewDrawElement {}

impl IPassElement for OverviewDrawElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let (Some(renderer), Some(vkimpl)) = (G_RENDERER.try_pin(), G_VULKAN.try_pin()) else {
            return Vec::new();
        };
        let damage = ctx.data.borrow().damage.clone();
        if damage.empty() {
            return Vec::new();
        }
        vkimpl.blend(true);
        let previous = ctx.data.borrow().clip_box;
        if !self.clip.empty() {
            ctx.data.borrow_mut().clip_box = self.clip;
        }
        match &self.kind {
            DrawKind::Border {
                rect,
                color,
                round,
                outer_round,
                border_size,
            } => vkimpl.render_border(
                ctx,
                rect,
                &GradientValueData::from_color(*color),
                BorderRenderData {
                    round: *round,
                    rounding_power: ROUNDING_POWER,
                    border_size: *border_size,
                    a: 1.0,
                    outer_round: *outer_round,
                },
            ),
            DrawKind::Shadow {
                rect,
                round,
                range,
                color,
            } => vkimpl.render_rounded_shadow(
                ctx,
                rect,
                *round,
                ROUNDING_POWER,
                *range,
                &GradientValueData::from_color(*color),
                1.0,
                &WindowRenderPresentation::default(),
            ),
            DrawKind::Surface { surface, data, uv } => {
                // Async (dmabuf) buffers are released once the frame that
                // samples them is done, as preDrawSurface tracks them.
                let buffer = surface.current.borrow().buffer.clone();
                if buffer.buffer.valid() && !buffer.buffer.is_synchronous() {
                    let mut uses = ctx.used_async_buffers.borrow_mut(); // leaf
                    crate::render::surface_buffer_use::add_surface_buffer_use(
                        &mut uses,
                        surface.downgrade(),
                        &buffer,
                    );
                }
                {
                    let mut d = ctx.data.borrow_mut(); // leaf
                    d.primary_surface_uv_top_left = Vector2D::new(uv[0], uv[1]);
                    d.primary_surface_uv_bottom_right = Vector2D::new(uv[2], uv[3]);
                }
                let e = element(TexPassElement::new(data.clone()));
                if let Some(er) = renderer.element_renderer().try_pin() {
                    draw_element(&*er, ctx, e.downgrade(), &damage);
                }
                let mut d = ctx.data.borrow_mut(); // leaf
                d.primary_surface_uv_top_left = Vector2D::new(-1.0, -1.0);
                d.primary_surface_uv_bottom_right = Vector2D::new(-1.0, -1.0);
            }
            DrawKind::Composite { fb, data } => {
                let _ = fb;
                let e = element(TexPassElement::new(data.clone()));
                if let Some(er) = renderer.element_renderer().try_pin() {
                    draw_element(&*er, ctx, e.downgrade(), &damage);
                }
            }
            DrawKind::Mesh { fb, rect, vertices } => {
                let texture = fb.get_texture();
                if texture.valid() && texture.ok() {
                    vkimpl.render_texture_mesh(
                        ctx,
                        texture,
                        rect,
                        vertices,
                        TextureRenderData {
                            damage: Some(damage.clone()),
                            ..TextureRenderData::default()
                        },
                    );
                }
            }
        }
        ctx.data.borrow_mut().clip_box = previous;
        Vec::new()
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    fn pass_name(&self) -> &'static str {
        "OverviewDrawElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
}

/// Every window address a list of primitives draws (tests and callers that
/// need the windows a scene shows).
pub fn windows_drawn(primitives: &[Primitive]) -> HashSet<String> {
    primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Window { address, .. } => Some(address.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! The compilation without a GPU: the scene becomes the expected
    //! operations. Expected values come from docs/OVERVIEW.md, the scene's
    //! conventions (crates/overview/src/scene/mod.rs) and the derivations
    //! written next to them.

    use super::*;
    use hyperwm_overview::scene::Group;
    use hyperwm_overview::scene::text::{FontWeight, TextStyle};

    /// Resources with fixed answers: every window a picture of one surface
    /// of 100 x 50 logical pixels, images fitted keeping a square aspect,
    /// rasters of 10 x 8 pixels at (-1, -2).
    #[derive(Default)]
    struct Fixed {
        windows: Vec<String>,
        texts: Vec<(String, f64)>,
        symbols: Vec<(String, f64)>,
    }

    impl Resources for Fixed {
        fn window(&mut self, address: &str) -> Option<WindowPicture> {
            self.windows.push(address.to_owned());
            (address != "none").then(|| WindowPicture {
                size: Size::new(100.0, 50.0),
                pieces: vec![WindowPiece {
                    surface: 0,
                    rect: Rect::new(0.0, 0.0, 100.0, 50.0),
                    uv: [0.0, 0.0, 1.0, 1.0],
                }],
            })
        }

        fn image(&mut self, _path: &Path, width: u32, height: u32) -> Option<(u32, u32)> {
            let side = width.min(height);
            Some((side, side))
        }

        fn text(&mut self, run: &TextRun, scale: f64) -> Option<RasterInfo> {
            self.texts.push((run.text.clone(), scale));
            Some(RasterInfo {
                key: format!("t:{}", run.text),
                left: -1.0,
                top: -2.0,
                width: 10,
                height: 8,
            })
        }

        fn symbol(
            &mut self,
            name: &str,
            _size: f64,
            _color: Color,
            _item: (f64, f64),
            scale: f64,
        ) -> Option<RasterInfo> {
            self.symbols.push((name.to_owned(), scale));
            Some(RasterInfo {
                key: format!("s:{name}"),
                left: 0.0,
                top: 0.0,
                width: 12,
                height: 12,
            })
        }
    }

    fn red() -> Color {
        Color::new(1.0, 0.0, 0.0, 1.0)
    }

    fn fill(x: f64, y: f64, w: f64, h: f64, radius: f64) -> Primitive {
        Primitive::Fill {
            shape: RoundedRect::new(Rect::new(x, y, w, h), radius),
            color: red(),
        }
    }

    fn push(transform: Transform, opacity: f64, clip: Option<RoundedRect>) -> Primitive {
        Primitive::PushGroup(Group {
            transform,
            opacity,
            clip,
        })
    }

    #[test]
    fn fills_map_to_pixels_with_the_output_scale_and_group_opacity() {
        let prims = vec![
            push(Transform::translate(10.0, 20.0), 0.5, None),
            fill(0.0, 0.0, 30.0, 40.0, 4.0),
            Primitive::PopGroup,
        ];
        let ops = compile(
            &prims,
            2.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        // (10, 20, 30, 40) logical at scale 2: (20, 40, 60, 80) px; radius 4 · 2 = 8; alpha 1 · 0.5.
        assert_eq!(
            ops,
            vec![DrawOp::Fill {
                rect: PxRect::new(20.0, 40.0, 60.0, 80.0),
                radius: 8.0,
                color: Color::new(1.0, 0.0, 0.0, 0.5),
                blur: false,
                clip: None,
            }]
        );
    }

    #[test]
    fn invisible_groups_and_colours_are_left_out() {
        let prims = vec![
            push(Transform::IDENTITY, 0.0, None),
            fill(0.0, 0.0, 10.0, 10.0, 0.0),
            push(Transform::IDENTITY, 1.0, None),
            fill(0.0, 0.0, 10.0, 10.0, 0.0),
            Primitive::PopGroup,
            Primitive::PopGroup,
            Primitive::Fill {
                shape: RoundedRect::new(Rect::new(0.0, 0.0, 5.0, 5.0), 0.0),
                color: Color::TRANSPARENT,
            },
            fill(1.0, 1.0, 2.0, 2.0, 9.0),
        ];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        // Only the last fill: its radius clamps to half its shorter side, 2 / 2 = 1.
        assert_eq!(
            ops,
            vec![DrawOp::Fill {
                rect: PxRect::new(1.0, 1.0, 2.0, 2.0),
                radius: 1.0,
                color: red(),
                blur: false,
                clip: None,
            }]
        );
    }

    #[test]
    fn the_blurred_fill_is_the_one_named_by_index() {
        let prims = vec![
            push(Transform::IDENTITY, 1.0, None),
            fill(0.0, 0.0, 100.0, 50.0, 0.0),
            fill(0.0, 0.0, 10.0, 10.0, 0.0),
            Primitive::PopGroup,
        ];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions { blur: Some(1) },
            &mut Fixed::default(),
        );
        let blurs: Vec<bool> = ops
            .iter()
            .map(|op| matches!(op, DrawOp::Fill { blur: true, .. }))
            .collect();
        assert_eq!(blurs, vec![true, false]);
    }

    #[test]
    fn shadows_grow_by_half_their_blur_with_the_blur_as_range() {
        let prims = vec![Primitive::Shadow {
            shape: RoundedRect::new(Rect::new(10.0, 10.0, 40.0, 20.0), 6.0),
            offset: Point::new(0.0, 6.0),
            blur: 16.0,
            spread: 0.0,
            color: Color::new(0.0, 0.0, 0.0, 0.3),
        }];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        // The shape moved 6 down: (10, 16, 40, 20); grown by 16 / 2 = 8: (2, 8, 56, 36); the solid inside is
        // the box shrunk by the range 16, whose corners take 6 - 8 < 0 → 0.
        assert_eq!(
            ops,
            vec![DrawOp::Shadow {
                rect: PxRect::new(2.0, 8.0, 56.0, 36.0),
                radius: 0.0,
                range: 16.0,
                color: Color::new(0.0, 0.0, 0.0, 0.3),
                clip: None,
            }]
        );
    }

    #[test]
    fn a_shadow_without_blur_is_its_shape() {
        let prims = vec![Primitive::Shadow {
            shape: RoundedRect::new(Rect::new(0.0, 0.0, 40.0, 20.0), 4.0),
            offset: Point::new(2.0, 3.0),
            blur: 0.0,
            spread: 1.0,
            color: Color::new(0.0, 0.0, 0.0, 0.5),
        }];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        // Moved by (2, 3), grown by the spread 1: (1, 2, 42, 22), radius 4 + 1.
        assert_eq!(
            ops,
            vec![DrawOp::Fill {
                rect: PxRect::new(1.0, 2.0, 42.0, 22.0),
                radius: 5.0,
                color: Color::new(0.0, 0.0, 0.0, 0.5),
                blur: false,
                clip: None,
            }]
        );
    }

    #[test]
    fn a_window_takes_its_clips_rounding_when_it_fills_the_clip() {
        // An upright cover: a group with a translation and a rounded clip of the face, the window's buffer in it.
        let face = Rect::new(0.0, 0.0, 200.0, 100.0);
        let prims = vec![
            push(Transform::translate(50.0, 60.0), 1.0, None),
            push(Transform::IDENTITY, 1.0, Some(RoundedRect::new(face, 12.0))),
            Primitive::Window {
                address: "a".into(),
                dest: face,
            },
            Primitive::PopGroup,
            Primitive::PopGroup,
        ];
        let mut res = Fixed::default();
        let ops = compile(&prims, 1.0, CompileOptions::default(), &mut res);
        assert_eq!(res.windows, vec!["a".to_owned()]);
        // The window's single surface fills the face (100 x 50 scaled by 2), so the clip is its own rounding.
        assert_eq!(
            ops,
            vec![DrawOp::Texture {
                source: TextureSource::Surface {
                    surface: 0,
                    uv: [0.0, 0.0, 1.0, 1.0]
                },
                rect: PxRect::new(50.0, 60.0, 200.0, 100.0),
                alpha: 1.0,
                radius: 12.0,
                clip: None,
            }]
        );
    }

    #[test]
    fn content_crossing_a_rounded_corner_goes_through_a_layer() {
        // A menu: a panel with a rounded clip, an entry's hover fill at its top touching both rounded corners.
        let panel = Rect::new(10.0, 10.0, 100.0, 60.0);
        let prims = vec![
            push(Transform::IDENTITY, 1.0, Some(RoundedRect::new(panel, 8.0))),
            fill(10.0, 10.0, 100.0, 60.0, 8.0),
            fill(10.0, 10.0, 100.0, 20.0, 0.0),
            Primitive::PopGroup,
        ];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        let [DrawOp::Layer(layer)] = ops.as_slice() else {
            panic!("one layer: {ops:?}");
        };
        assert_eq!((layer.width, layer.height), (100, 60));
        assert_eq!(
            layer.composite,
            Composite::Rounded {
                rect: PxRect::new(10.0, 10.0, 100.0, 60.0),
                radius: 8.0,
                clip: None,
            }
        );
        // Inside the layer the operations are moved by the clip's origin.
        assert_eq!(
            layer.ops.iter().map(DrawOp::bounds).collect::<Vec<_>>(),
            vec![
                PxRect::new(0.0, 0.0, 100.0, 60.0),
                PxRect::new(0.0, 0.0, 100.0, 20.0)
            ]
        );
    }

    #[test]
    fn content_inside_a_rounded_clip_needs_no_layer_and_edges_take_a_scissor() {
        // A panel 48 high with corners of 16: its right edge is straight for y from 16 to 32.
        let chip = Rect::new(0.0, 0.0, 138.0, 48.0);
        let prims = vec![
            push(Transform::IDENTITY, 1.0, Some(RoundedRect::new(chip, 16.0))),
            // An icon well inside: 8 from the start, centred (6 from the top), 20 square.
            Primitive::Symbol {
                name: "desktop_windows",
                rect: Rect::new(8.0, 6.0, 20.0, 20.0),
                size: 20.0,
                color: red(),
            },
            // A fill crossing the right straight edge only (x from 100 to 150, y from 20 to 28).
            fill(100.0, 20.0, 50.0, 8.0, 0.0),
            Primitive::PopGroup,
        ];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        assert_eq!(ops.len(), 2, "{ops:?}");
        // The icon's corner (8, 6) is 8 and 10 from the arc's centre (16, 16): its distance 12.8 < 16 - 1.
        assert!(matches!(&ops[0], DrawOp::Texture { clip: None, .. }));
        assert_eq!(
            ops[1],
            DrawOp::Fill {
                rect: PxRect::new(100.0, 20.0, 50.0, 8.0),
                radius: 0.0,
                color: red(),
                blur: false,
                clip: Some(PxRect::new(0.0, 0.0, 138.0, 48.0)),
            }
        );
    }

    #[test]
    fn primitives_outside_a_clip_are_left_out() {
        let prims = vec![
            push(
                Transform::IDENTITY,
                1.0,
                Some(RoundedRect::new(Rect::new(0.0, 0.0, 10.0, 10.0), 0.0)),
            ),
            fill(20.0, 20.0, 5.0, 5.0, 0.0),
            Primitive::PopGroup,
        ];
        assert!(
            compile(
                &prims,
                1.0,
                CompileOptions::default(),
                &mut Fixed::default()
            )
            .is_empty()
        );
    }

    /// A cover's transform: the face (200 x 100) turned by 60° about its vertical axis, seen from an eye 1.5 · 1000
    /// in front of the work area's centre (docs/OVERVIEW.md section 13.2 item 10), as a rect-to-quad map.
    fn turned_cover() -> Transform {
        let (w, h) = (200.0, 100.0);
        let eye = 1500.0_f64;
        let angle = 60.0_f64.to_radians();
        // The face centred at (500, 300), its left edge at the depth 0 and its right edge turned away by
        // w · sin(60°); a point at depth z is drawn at centre + (p - centre) · eye / (eye + z).
        let project = |x: f64, y: f64, z: f64| {
            let k = eye / (eye + z);
            Point::new(500.0 + (x - 500.0) * k, 300.0 + (y - 300.0) * k)
        };
        let left = 500.0 - w * angle.cos() / 2.0;
        let right = 500.0 + w * angle.cos() / 2.0;
        let depth = w * angle.sin();
        let quad = [
            project(left, 300.0 - h / 2.0, 0.0),
            project(right, 300.0 - h / 2.0, depth),
            project(right, 300.0 + h / 2.0, depth),
            project(left, 300.0 + h / 2.0, 0.0),
        ];
        Transform::rect_to_quad(Rect::new(0.0, 0.0, w, h), quad).expect("a cover")
    }

    #[test]
    fn a_turned_cover_draws_into_a_layer_shown_as_a_mesh() {
        let face = Rect::new(0.0, 0.0, 200.0, 100.0);
        let cover = turned_cover();
        let prims = vec![
            push(cover, 1.0, None),
            push(Transform::IDENTITY, 1.0, Some(RoundedRect::new(face, 10.0))),
            Primitive::Window {
                address: "a".into(),
                dest: face,
            },
            Primitive::PopGroup,
            Primitive::PopGroup,
        ];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        let [DrawOp::Layer(layer)] = ops.as_slice() else {
            panic!("one layer: {ops:?}");
        };
        // The layer holds the face in its own coordinates at the density of its most stretched point: the left
        // edge at depth 0 keeps its height (1 px per unit vertically), so the density is at least 1 and the layer at
        // least 200 x 100; the window takes the clip's rounding there (radius 10 · density).
        let [DrawOp::Texture { rect, radius, .. }] = layer.ops.as_slice() else {
            panic!("the window in the layer: {:?}", layer.ops);
        };
        let density = rect.w / 200.0;
        assert!(density >= 1.0 - 1e-9, "density {density}");
        assert!((rect.h / 100.0 - density).abs() < 1e-9);
        assert!((radius - 10.0 * density).abs() < 0.5, "radius {radius}");
        let Composite::Mesh { rect, vertices, .. } = &layer.composite else {
            panic!("a mesh");
        };
        // The mesh's box is the cover's quad's bounding box, and its corners map the layer's corners there.
        let quad = cover.map_quad(face);
        let x0 = quad.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let y0 = quad.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        assert!(
            (rect.x - x0).abs() < 1e-6 && (rect.y - y0).abs() < 1e-6,
            "{rect:?} vs {quad:?}"
        );
        assert_eq!(vertices.len() % 3, 0);
        assert!(vertices.len() > 6, "a perspective needs more than one cell");
        // Every vertex lies on the projective image of its texture coordinate: (u, v) of the layer (its pixels
        // u · width, v · height, back to local units by the density; the layer starts at the face's origin)
        // through the cover's map lands at (x, y) of the box.
        for v in vertices {
            let local = Point::new(
                f64::from(v[2]) * f64::from(layer.width) / density,
                f64::from(v[3]) * f64::from(layer.height) / density,
            );
            let p = cover.map(local);
            let x = rect.x + f64::from(v[0]) * rect.w;
            let y = rect.y + f64::from(v[1]) * rect.h;
            assert!((p.x - x).abs() < 1e-3 && (p.y - y).abs() < 1e-3, "{v:?}");
        }
    }

    #[test]
    fn the_mesh_is_fine_enough_for_a_quarter_pixel() {
        let cover = turned_cover();
        let (rect, vertices) = layer_mesh(&cover, 200.0, 100.0).expect("a mesh");
        // Check the projective mapping at the centroid of every triangle against the affine interpolation of its
        // vertices (the error of a triangle is largest inside it, bounded by the cell's centre error).
        for tri in vertices.chunks(3) {
            let u = tri.iter().map(|v| f64::from(v[2])).sum::<f64>() / 3.0;
            let v = tri.iter().map(|v| f64::from(v[3])).sum::<f64>() / 3.0;
            let x = rect.x + tri.iter().map(|v| f64::from(v[0])).sum::<f64>() / 3.0 * rect.w;
            let y = rect.y + tri.iter().map(|v| f64::from(v[1])).sum::<f64>() / 3.0 * rect.h;
            let p = cover.map(Point::new(u * 200.0, v * 100.0));
            assert!((p.x - x).hypot(p.y - y) <= MESH_TOLERANCE, "{tri:?}");
        }
        // An affine map needs one cell: two triangles.
        let (_, affine) = layer_mesh(&Transform::scale(2.0, 3.0), 10.0, 10.0).expect("a mesh");
        assert_eq!(affine.len(), 6);
    }

    #[test]
    fn a_mesh_leaves_out_what_lies_behind_the_eye() {
        // W = 1 - x / 50: the right part of a 100 px wide layer lies behind the eye.
        let behind = Transform::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.02, 0.0, 1.0]]);
        let (rect, vertices) = layer_mesh(&behind, 100.0, 10.0).expect("the visible part");
        for v in &vertices {
            assert!(f64::from(v[2]) * 100.0 < 50.0, "{v:?}");
        }
        assert!(rect.w.is_finite());
        // Nothing in front: no mesh.
        let none = Transform::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]);
        assert!(layer_mesh(&none, 10.0, 10.0).is_none());
    }

    #[test]
    fn density_is_the_largest_stretch() {
        // A uniform scale by 3: its stretch everywhere.
        let bounds = PxRect::new(0.0, 0.0, 10.0, 10.0);
        assert!((layer_density(&Transform::scale(3.0, 3.0), &bounds) - 3.0).abs() < 1e-12);
        // Clamped to the range.
        assert_eq!(
            layer_density(&Transform::scale(100.0, 100.0), &bounds),
            DENSITY_RANGE.1
        );
        assert_eq!(
            layer_density(&Transform::scale(0.001, 0.001), &bounds),
            DENSITY_RANGE.0
        );
        // A non-uniform scale: the larger axis.
        assert!((layer_density(&Transform::scale(2.0, 0.5), &bounds) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn text_and_symbols_are_rasterised_at_the_target_density() {
        let style = TextStyle {
            pixel_size: 14.0,
            weight: FontWeight::Normal,
        };
        let prims = vec![
            push(Transform::scale_about(Point::new(0.0, 0.0), 0.5), 1.0, None),
            Primitive::Text(TextRun {
                text: "Desktop 1".into(),
                origin: Point::new(20.3, 40.0),
                max_width: None,
                style,
                color: red(),
            }),
            Primitive::Symbol {
                name: "close",
                rect: Rect::new(10.0, 10.0, 18.0, 18.0),
                size: 18.0,
                color: red(),
            },
            Primitive::PopGroup,
        ];
        let mut res = Fixed::default();
        let ops = compile(&prims, 2.0, CompileOptions::default(), &mut res);
        // Output scale 2 under a group scale 0.5: one pixel per logical unit.
        assert_eq!(res.texts, vec![("Desktop 1".to_owned(), 1.0)]);
        assert_eq!(res.symbols, vec![("close".to_owned(), 1.0)]);
        // The text's origin (20.3, 40) · 0.5 · 2 = (20.3, 40), rounded to (20, 40), plus the raster's (-1, -2).
        assert_eq!(ops[0].bounds(), PxRect::new(19.0, 38.0, 10.0, 8.0));
        assert_eq!(ops[1].bounds(), PxRect::new(10.0, 10.0, 12.0, 12.0));
    }

    #[test]
    fn images_are_fitted_and_centred_in_their_place() {
        let prims = vec![Primitive::Image {
            path: PathBuf::from("icon.svg"),
            dest: Rect::new(0.0, 0.0, 40.0, 20.0),
        }];
        let ops = compile(
            &prims,
            1.0,
            CompileOptions::default(),
            &mut Fixed::default(),
        );
        // Fitted to 20 x 20 (the fixed resources keep a square), centred: x = (40 - 20) / 2.
        assert_eq!(
            ops,
            vec![DrawOp::Texture {
                source: TextureSource::Image {
                    path: PathBuf::from("icon.svg"),
                    width: 40,
                    height: 20
                },
                rect: PxRect::new(10.0, 0.0, 20.0, 20.0),
                alpha: 1.0,
                radius: 0.0,
                clip: None,
            }]
        );
    }

    #[test]
    fn windows_without_a_picture_draw_nothing() {
        let prims = vec![Primitive::Window {
            address: "none".into(),
            dest: Rect::new(0.0, 0.0, 10.0, 10.0),
        }];
        assert!(
            compile(
                &prims,
                1.0,
                CompileOptions::default(),
                &mut Fixed::default()
            )
            .is_empty()
        );
    }

    #[test]
    fn inside_rounded_keeps_the_arcs_band_clear() {
        let clip = PxRect::new(0.0, 0.0, 100.0, 100.0);
        // A pixel at the corner square's far corner lies outside the arc.
        assert!(!inside_rounded(
            &PxRect::new(0.0, 0.0, 1.0, 1.0),
            &clip,
            20.0
        ));
        // The arc's centre (20, 20): a point 18 away (inside 20 - 1) is inside, one 19.5 away is not.
        let at = |d: f64| {
            let p = 20.0 - d / std::f64::consts::SQRT_2;
            PxRect::new(p, p, 1.0, 1.0)
        };
        assert!(inside_rounded(&at(18.0), &clip, 20.0));
        assert!(!inside_rounded(&at(19.5), &clip, 20.0));
        // Square corners: containment alone.
        assert!(inside_rounded(
            &PxRect::new(0.0, 0.0, 100.0, 100.0),
            &clip,
            0.0
        ));
    }

    #[test]
    fn element_reads_its_content_opacity_and_dimming() {
        let monitor = MonitorSp::default();
        let scene = Scene {
            output: "X".into(),
            work_area: Rect::new(0.0, 30.0, 300.0, 200.0),
            primitives: vec![
                push(Transform::translate(0.0, 30.0), 0.5, None),
                fill(0.0, 0.0, 300.0, 200.0, 10.0),
                Primitive::PopGroup,
            ],
        };
        let element = OverviewPassElement::from_scene(&monitor, scene);
        assert_eq!(element.content_opacity(), 0.5);
        assert!(element.desktop_shows_through());
        assert_eq!(element.dimming_index(), Some(1));
        let card = OverviewPassElement::from_card(&monitor, vec![fill(0.0, 0.0, 10.0, 10.0, 0.0)]);
        assert_eq!(card.content_opacity(), 1.0);
        assert!(!card.desktop_shows_through());
        assert_eq!(card.dimming_index(), None);
    }

    #[test]
    fn the_scene_is_clipped_to_its_work_area() {
        let monitor = MonitorSp::default();
        let scene = Scene {
            output: "X".into(),
            work_area: Rect::new(0.0, 30.0, 300.0, 200.0),
            primitives: vec![
                push(Transform::translate(0.0, 30.0), 1.0, None),
                // Crosses the work area's bottom edge (y from 30 + 180 to 30 + 240).
                fill(10.0, 180.0, 20.0, 60.0, 0.0),
                // Wholly outside: below the work area.
                fill(10.0, 250.0, 20.0, 20.0, 0.0),
                Primitive::PopGroup,
            ],
        };
        let element = OverviewPassElement::from_scene(&monitor, scene);
        let ops = element.compile(1.0, &mut Fixed::default());
        assert_eq!(ops.len(), 1);
        assert!(matches!(
            ops[0],
            DrawOp::Fill {
                clip: Some(PxRect {
                    x: 0.0,
                    y: 30.0,
                    w: 300.0,
                    h: 200.0
                }),
                ..
            }
        ));
    }

    #[test]
    fn fallback_symbols_are_drawn_in_their_item() {
        // "add" without the font at 24 px: the vertical bar covers x from 11 to 13 fully, so the pixel (11.5,
        // 6.5) is opaque and the pixel (2.5, 2.5) is clear.
        let raster = symbol_shape("add", 24.0, Color::new(1.0, 1.0, 1.0, 1.0), (24.0, 24.0))
            .expect("a raster");
        assert_eq!(
            (raster.left, raster.top, raster.width, raster.height),
            (0, 0, 24, 24)
        );
        let px = |x: usize, y: usize| raster.pixels[(y * 24 + x) * 4 + 3];
        assert_eq!(px(11, 6), 255);
        assert_eq!(px(2, 2), 0);
        // Centred in a larger item: (40 - 24) / 2 = 8.
        let raster = symbol_shape("close", 24.0, Color::new(1.0, 1.0, 1.0, 1.0), (40.0, 40.0))
            .expect("a raster");
        assert_eq!((raster.left, raster.top), (8, 8));
    }
}
