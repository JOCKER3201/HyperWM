// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The elapsed time is seconds as `f32`, as hyperwm-utils' `advance_spring` takes it.
// The const and mutable `point` accessors are `point` and `point_mut`.
// The default arguments (`vertices_per_edge = 8`, `grab_point = None`, `displacement_scale = 1.0`, normal texture transform, zero texture origin) are written at the call sites; `Default` builds the 8-vertex mesh.

use hyperwm_utils::animation::advance_spring;
use hyperwm_utils::animation::animation_manager::SpringCurve;
use hyperwm_utils::math::{CBox, Transform, Vector2D, clamp};

/// A vertex of the mesh, as it is rendered.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshRenderVertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
}

/// A point of the mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Point {
    displacement: Vector2D,
    velocity: Vector2D,
}

/// A spring mesh that deforms a window texture.
#[derive(Clone, Debug, PartialEq)]
pub struct DeformableMesh {
    vertices_per_edge: usize,
    points: Vec<Point>,
}

impl Default for DeformableMesh {
    fn default() -> Self {
        Self::new(8)
    }
}

impl DeformableMesh {
    /// Creates a new instance.
    pub fn new(vertices_per_edge: usize) -> Self {
        let mut s = Self {
            vertices_per_edge: 8,
            points: Vec::new(),
        };
        s.set_size(vertices_per_edge);
        s
    }

    /// Sets the size.
    pub fn set_size(&mut self, vertices_per_edge: usize) {
        let vertices_per_edge = vertices_per_edge.clamp(2, 32);
        if self.vertices_per_edge == vertices_per_edge
            && self.points.len() == vertices_per_edge * vertices_per_edge
        {
            return;
        }

        self.vertices_per_edge = vertices_per_edge;
        self.points = vec![Point::default(); self.vertices_per_edge * self.vertices_per_edge];
    }

    /// `size`.
    pub fn size(&self) -> usize {
        self.vertices_per_edge
    }

    /// `reset`.
    pub fn reset(&mut self) {
        for p in &mut self.points {
            p.displacement = Vector2D::default();
            p.velocity = Vector2D::default();
        }
    }

    /// Handles the position update event.
    pub fn on_position_update(
        &mut self,
        previous: &CBox,
        current: &CBox,
        intensity: f32,
        grab_point: Option<Vector2D>,
    ) {
        if previous == current
            || previous.w <= 0.0
            || previous.h <= 0.0
            || current.w <= 0.0
            || current.h <= 0.0
        {
            return;
        }

        let intensity = clamp(intensity, 0.0, 2.0);
        let maxdisplacement = clamp(current.w.min(current.h) * 0.25, 16.0, 160.0);

        let prevleft = previous.x;
        let prevright = previous.x + previous.w;
        let prevtop = previous.y;
        let prevbottom = previous.y + previous.h;

        let currleft = current.x;
        let currright = current.x + current.w;
        let currtop = current.y;
        let currbottom = current.y + current.h;

        let movedelta = current.pos() - previous.pos();
        let leftdelta = currleft - prevleft;
        let rightdelta = currright - prevright;
        let topdelta = currtop - prevtop;
        let bottomdelta = currbottom - prevbottom;

        let grab_point =
            grab_point.map(|g| Vector2D::new(clamp(g.x, 0.0, 1.0), clamp(g.y, 0.0, 1.0)));

        let grabmaxdistance = match grab_point {
            Some(g) => (g.x.max(1.0 - g.x)).hypot(g.y.max(1.0 - g.y)).max(0.001),
            None => 1.0,
        };

        let n = self.vertices_per_edge;
        for y in 0..n {
            let v = if n == 1 {
                0.0
            } else {
                y as f64 / (n - 1) as f64
            };
            for x in 0..n {
                let u = if n == 1 {
                    0.0
                } else {
                    x as f64 / (n - 1) as f64
                };

                let moveweightx = 0.45 + 0.55 * (v * std::f64::consts::PI).sin();
                let moveweighty = 0.45 + 0.55 * (u * std::f64::consts::PI).sin();

                let mut impulse = Vector2D {
                    x: -movedelta.x * moveweightx,
                    y: -movedelta.y * moveweighty,
                };

                impulse.x += -(leftdelta * (1.0 - u) + rightdelta * u);
                impulse.y += -(topdelta * (1.0 - v) + bottomdelta * v);

                if let Some(g) = grab_point {
                    let distance = (u - g.x).hypot(v - g.y);
                    let grabweight = clamp(distance / grabmaxdistance, 0.0, 1.0);

                    impulse *= grabweight;
                }

                self.point_mut(x, y).displacement += impulse * intensity as f64;
            }
        }

        self.clamp_displacement(maxdisplacement);
    }

    /// `advance`.
    pub fn advance(&mut self, spring: &SpringCurve, elapsed: f32) {
        for p in &mut self.points {
            let mut value_x = 1.0_f32 + p.displacement.x as f32;
            let mut value_y = 1.0_f32 + p.displacement.y as f32;
            let mut vel_x = p.velocity.x as f32;
            let mut vel_y = p.velocity.y as f32;

            advance_spring(&mut value_x, &mut vel_x, spring, elapsed);
            advance_spring(&mut value_y, &mut vel_y, spring, elapsed);

            p.displacement.x = (value_x - 1.0) as f64;
            p.displacement.y = (value_y - 1.0) as f64;
            p.velocity.x = vel_x as f64;
            p.velocity.y = vel_y as f64;
        }
    }

    /// `stable`.
    pub fn stable(&self, position_epsilon: f32, velocity_epsilon: f32) -> bool {
        let pe = position_epsilon as f64;
        let ve = velocity_epsilon as f64;
        for p in &self.points {
            if p.displacement.x.abs() > pe
                || p.displacement.y.abs() > pe
                || p.velocity.x.abs() > ve
                || p.velocity.y.abs() > ve
            {
                return false;
            }
        }

        true
    }

    pub fn transformed_extents(&self, box_: &CBox) -> CBox {
        if self.points.is_empty() {
            return *box_;
        }

        let mut min_x = box_.x;
        let mut min_y = box_.y;
        let mut max_x = box_.x + box_.w;
        let mut max_y = box_.y + box_.h;
        for y in 0..self.vertices_per_edge {
            for x in 0..self.vertices_per_edge {
                let pos = self.rest_point(box_, x, y) + self.point(x, y).displacement;
                min_x = cmin(min_x, pos.x);
                min_y = cmin(min_y, pos.y);
                max_x = cmax(max_x, pos.x);
                max_y = cmax(max_y, pos.y);
            }
        }

        CBox::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }

    pub fn source_box_for_output(&self, box_: &CBox, output_box: &CBox) -> CBox {
        if self.points.is_empty() {
            return output_box.intersection(box_);
        }

        let mut max_displacement = Vector2D::default();
        for point in &self.points {
            max_displacement.x = cmax(max_displacement.x, point.displacement.x.abs());
            max_displacement.y = cmax(max_displacement.y, point.displacement.y.abs());
        }

        let source = CBox::new(
            output_box.x - max_displacement.x,
            output_box.y - max_displacement.y,
            output_box.w + max_displacement.x * 2.0,
            output_box.h + max_displacement.y * 2.0,
        );
        source.intersection(box_)
    }

    pub fn vertices_for_box(
        &self,
        box_: &CBox,
        output_box: &CBox,
        texture_size: &Vector2D,
        displacement_scale: f64,
        texture_transform: Transform,
        texture_origin: &Vector2D,
    ) -> Vec<MeshRenderVertex> {
        let mut vertices = Vec::new();
        if self.vertices_per_edge < 2
            || output_box.w <= 0.0
            || output_box.h <= 0.0
            || texture_size.x <= 0.0
            || texture_size.y <= 0.0
        {
            return vertices;
        }

        vertices.reserve((self.vertices_per_edge - 1) * (self.vertices_per_edge - 1) * 6);

        let make_vertex = |x: usize, y: usize| -> MeshRenderVertex {
            let rest = self.rest_point(box_, x, y);
            let pos = rest + self.point(x, y).displacement * displacement_scale;
            let texturepos = (rest - *texture_origin).transform(texture_transform, texture_size);
            MeshRenderVertex {
                x: ((pos.x - output_box.x) / output_box.w) as f32,
                y: ((pos.y - output_box.y) / output_box.h) as f32,
                u: (texturepos.x / texture_size.x) as f32,
                v: (texturepos.y / texture_size.y) as f32,
            }
        };

        for y in 0..self.vertices_per_edge - 1 {
            for x in 0..self.vertices_per_edge - 1 {
                vertices.push(make_vertex(x, y));
                vertices.push(make_vertex(x, y + 1));
                vertices.push(make_vertex(x + 1, y));
                vertices.push(make_vertex(x + 1, y));
                vertices.push(make_vertex(x, y + 1));
                vertices.push(make_vertex(x + 1, y + 1));
            }
        }

        vertices
    }

    fn point_mut(&mut self, x: usize, y: usize) -> &mut Point {
        &mut self.points[y * self.vertices_per_edge + x]
    }

    fn point(&self, x: usize, y: usize) -> &Point {
        &self.points[y * self.vertices_per_edge + x]
    }

    fn rest_point(&self, box_: &CBox, x: usize, y: usize) -> Vector2D {
        let n = self.vertices_per_edge;
        let u = if n == 1 {
            0.0
        } else {
            x as f64 / (n - 1) as f64
        };
        let v = if n == 1 {
            0.0
        } else {
            y as f64 / (n - 1) as f64
        };
        Vector2D::new(box_.x + box_.w * u, box_.y + box_.h * v)
    }

    fn clamp_displacement(&mut self, max_displacement: f64) {
        let max_displacement = cmax(max_displacement, 0.0);

        for p in &mut self.points {
            let length = p.displacement.x.hypot(p.displacement.y);
            if length <= max_displacement || length <= 0.0 {
                continue;
            }

            p.displacement *= max_displacement / length;
        }
    }
}

// Maximum and minimum where the first argument wins ties and NaN.
fn cmax(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

fn cmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}
