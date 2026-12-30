// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The type keeps its `C` prefix because `Box` would shadow std's prelude `Box`
// in every module that imports it; the file is `box_.rs` (`box` is reserved).
// The `width`/`height` aliases of `w`/`h` do not exist; use `w`/`h`.
// Constructors are `new`, `splat`, `from_pos_size`.

use super::misc::{Transform, clamp};
use super::vector2d::Vector2D;

const HALF: f64 = 0.5;
const DOUBLE: f64 = 2.0;
const EPSILON: f64 = 1e-9;

/// @brief Represents the extents of a bounding box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxExtents {
    pub top_left: Vector2D,
    pub bottom_right: Vector2D,
}

impl BoxExtents {
    /// @brief Rounds the coordinates of the extents.
    pub fn round(&self) -> BoxExtents {
        BoxExtents {
            top_left: self.top_left.round(),
            bottom_right: self.bottom_right.round(),
        }
    }

    /// @brief Adjusts the extents to encompass another BoxExtents.
    pub fn add_extents(&mut self, other: &BoxExtents) {
        self.top_left = self.top_left.get_component_max(&other.top_left);
        self.bottom_right = self.bottom_right.get_component_max(&other.bottom_right);
    }
}

/// @brief Scales the extents by a given factor.
impl std::ops::Mul<f64> for BoxExtents {
    type Output = BoxExtents;
    fn mul(self, scale: f64) -> BoxExtents {
        BoxExtents {
            top_left: self.top_left * scale,
            bottom_right: self.bottom_right * scale,
        }
    }
}

/// @brief Represents a 2D bounding box.
#[derive(Clone, Copy, Debug, Default)]
pub struct CBox {
    /// Position of the top-left corner of the box.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Rotation angle of the box in radians (counterclockwise).
    pub rot: f64,
}

#[inline]
fn vec_in_rect(vec: &Vector2D, x1: f64, y1: f64, x2: f64, y2: f64) -> bool {
    vec.x >= x1 && vec.x < x2 && vec.y >= y1 && vec.y < y2
}

// max/min where the first argument wins ties and NaN.
#[inline]
fn cmax(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}
#[inline]
fn cmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

impl CBox {
    /// @brief Constructs a CBox with specified position and dimensions.
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> CBox {
        CBox {
            x,
            y,
            w,
            h,
            rot: 0.0,
        }
    }

    /// @brief Constructs a CBox with uniform dimensions (x, y, width, height).
    pub const fn splat(d: f64) -> CBox {
        CBox {
            x: d,
            y: d,
            w: d,
            h: d,
            rot: 0.0,
        }
    }

    /// @brief Constructs a CBox from a position and size vector.
    pub const fn from_pos_size(pos: Vector2D, size: Vector2D) -> CBox {
        CBox {
            x: pos.x,
            y: pos.y,
            w: size.x,
            h: size.y,
            rot: 0.0,
        }
    }

    pub fn scale(&mut self, scale: f64) -> &mut CBox {
        self.x *= scale;
        self.y *= scale;
        self.w *= scale;
        self.h *= scale;

        self
    }

    pub fn scale_vec(&mut self, scale: &Vector2D) -> &mut CBox {
        self.x *= scale.x;
        self.y *= scale.y;
        self.w *= scale.x;
        self.h *= scale.y;

        self
    }

    pub fn translate(&mut self, vec: &Vector2D) -> &mut CBox {
        self.x += vec.x;
        self.y += vec.y;

        self
    }

    /// @brief Calculates the middle point of the box.
    pub fn middle(&self) -> Vector2D {
        Vector2D::new(self.x + (self.w * HALF), self.y + (self.h * HALF))
    }

    /// @brief Checks if a given point is inside the box.
    pub fn contains_point(&self, vec: &Vector2D) -> bool {
        vec_in_rect(vec, self.x, self.y, self.x + self.w, self.y + self.h)
    }

    /// @brief Checks if the box is empty (zero width or height).
    pub fn empty(&self) -> bool {
        self.w.abs() < EPSILON || self.h.abs() < EPSILON
    }

    pub fn round(&mut self) -> &mut CBox {
        let rounded_x = self.x.round();
        let rounded_y = self.y.round();
        let new_w = self.x + self.w - rounded_x;
        let new_h = self.y + self.h - rounded_y;

        self.x = rounded_x;
        self.y = rounded_y;
        self.w = new_w.round();
        self.h = new_h.round();

        self
    }

    pub fn transform(&mut self, t: Transform, w: f64, h: f64) -> &mut CBox {
        let temp = *self;

        if (t as u32).is_multiple_of(2) {
            self.w = temp.w;
            self.h = temp.h;
        } else {
            self.w = temp.h;
            self.h = temp.w;
        }

        match t {
            Transform::Normal => {
                self.x = temp.x;
                self.y = temp.y;
            }
            Transform::_90 => {
                self.x = h - temp.y - temp.h;
                self.y = temp.x;
            }
            Transform::_180 => {
                self.x = w - temp.x - temp.w;
                self.y = h - temp.y - temp.h;
            }
            Transform::_270 => {
                self.x = temp.y;
                self.y = w - temp.x - temp.w;
            }
            Transform::Flipped => {
                self.x = w - temp.x - temp.w;
                self.y = temp.y;
            }
            Transform::Flipped90 => {
                self.x = temp.y;
                self.y = temp.x;
            }
            Transform::Flipped180 => {
                self.x = temp.x;
                self.y = h - temp.y - temp.h;
            }
            Transform::Flipped270 => {
                self.x = h - temp.y - temp.h;
                self.y = w - temp.x - temp.w;
            }
        }

        self
    }

    pub fn add_extents(&mut self, e: &BoxExtents) -> &mut CBox {
        self.x -= e.top_left.x;
        self.y -= e.top_left.y;
        self.w += e.top_left.x + e.bottom_right.x;
        self.h += e.top_left.y + e.bottom_right.y;

        self
    }

    pub fn scale_from_center(&mut self, scale: f64) -> &mut CBox {
        let (old_w, old_h) = (self.w, self.h);

        self.w *= scale;
        self.h *= scale;

        self.x -= (self.w - old_w) * HALF;
        self.y -= (self.h - old_h) * HALF;

        self
    }

    pub fn expand(&mut self, value: f64) -> &mut CBox {
        self.x -= value;
        self.y -= value;
        self.w += value * DOUBLE;
        self.h += value * DOUBLE;

        if self.w <= EPSILON || self.h <= EPSILON {
            self.w = 0.0;
            self.h = 0.0;
        }

        self
    }

    pub fn no_negative_size(&mut self) -> &mut CBox {
        self.w = clamp(self.w, 0.0, f64::INFINITY);
        self.h = clamp(self.h, 0.0, f64::INFINITY);

        self
    }

    pub fn intersection(&self, other: &CBox) -> CBox {
        let new_x = cmax(self.x, other.x);
        let new_y = cmax(self.y, other.y);
        let new_bottom = cmin(self.y + self.h, other.y + other.h);
        let new_right = cmin(self.x + self.w, other.x + other.w);
        let mut new_w = new_right - new_x;
        let mut new_h = new_bottom - new_y;

        if new_w <= EPSILON || new_h <= EPSILON {
            new_w = 0.0;
            new_h = 0.0;
        }

        CBox::new(new_x, new_y, new_w, new_h)
    }

    pub fn overlaps(&self, other: &CBox) -> bool {
        (other.x + other.w > self.x)
            && (self.x + self.w > other.x)
            && (other.y + other.h > self.y)
            && (self.y + self.h > other.y)
    }

    pub fn inside(&self, bound: &CBox) -> bool {
        bound.x < self.x
            && bound.y < self.y
            && self.x + self.w < bound.x + bound.w
            && self.y + self.h < bound.y + bound.h
    }

    pub fn copy(&self) -> CBox {
        *self
    }

    /// @brief Retrieves the position of the top-left corner of the box.
    pub fn pos(&self) -> Vector2D {
        Vector2D::new(self.x, self.y)
    }

    /// @brief Retrieves the size (width and height) of the box.
    pub fn size(&self) -> Vector2D {
        Vector2D::new(self.w, self.h)
    }

    /// @brief Retrieves the size of the box offset by its position.
    pub fn extent(&self) -> Vector2D {
        self.pos() + self.size()
    }

    /// @brief Finds the closest point within the box to a given vector.
    pub fn closest_point(&self, vec: &Vector2D) -> Vector2D {
        if self.contains_point(vec) {
            return *vec;
        }

        let mut nv = *vec;
        let max_point = Vector2D::new(self.x + self.w - EPSILON, self.y + self.h - EPSILON);

        if self.x < max_point.x {
            nv.x = clamp(nv.x, self.x, max_point.x);
        } else {
            nv.x = self.x;
        }
        if self.y < max_point.y {
            nv.y = clamp(nv.y, self.y, max_point.y);
        } else {
            nv.y = self.y;
        }

        if (nv.x - self.x).abs() < EPSILON {
            nv.x = self.x;
        } else if (nv.x - (max_point.x)).abs() < EPSILON {
            nv.x = max_point.x;
        }

        if (nv.y - self.y).abs() < EPSILON {
            nv.y = self.y;
        } else if (nv.y - (max_point.y)).abs() < EPSILON {
            nv.y = max_point.y;
        }

        nv
    }

    /// @brief Computes the extents of the box relative to another box (this is the big box).
    pub fn extents_from(&self, small: &CBox) -> BoxExtents {
        BoxExtents {
            top_left: Vector2D::new(small.x - self.x, small.y - self.y),
            bottom_right: Vector2D::new(
                self.w - small.w - (small.x - self.x),
                self.h - small.h - (small.y - self.y),
            ),
        }
    }
}

/// @brief Checks equality between two CBox objects (rotation is ignored).
impl PartialEq for CBox {
    fn eq(&self, rhs: &CBox) -> bool {
        self.x == rhs.x && self.y == rhs.y && self.w == rhs.w && self.h == rhs.h
    }
}
