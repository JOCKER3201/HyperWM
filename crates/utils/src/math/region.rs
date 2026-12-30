// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The pixman region is the native `PixmanRegion32` (math/pixman_region.rs).
// Constructors are `new`, `from_pixman`, `from_rect`, `from_box`,
// `from_pixman_box`; method overloads get suffixes (`add_rect`, `add_box`,
// `intersect_rect`, `invert_pixman`, `scale_vec`); copying and assignment are
// `Clone` and `set`.
// double -> int32 conversions truncate (`as i32`, saturating); double -> unsigned
// conversions of the pixman width and height go through i64 (`v as i64 as u32`),
// as x86-64 compilers emit, so a negative width wraps into an invalid rectangle.

use super::box_::CBox;
use super::misc::Transform;
use super::pixman_region::{PixmanBox32, PixmanRegion32};
use super::vector2d::Vector2D;

const MAX_REGION_SIDE: i64 = 10000000;

/// The `f64` -> `u32` conversion as x86-64 compilers emit it (through `i64`).
#[inline]
fn c_uint(v: f64) -> u32 {
    v as i64 as u32
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    region: PixmanRegion32,
}

impl Region {
    /* Create an empty region */
    pub fn new() -> Region {
        Region {
            region: PixmanRegion32::new(),
        }
    }

    /* Create from a reference. Copies, does not own. */
    pub fn from_pixman(r: &PixmanRegion32) -> Region {
        let mut region = PixmanRegion32::new();
        region.copy_from(r);
        Region { region }
    }

    /* Create from a box */
    pub fn from_rect(x: f64, y: f64, w: f64, h: f64) -> Region {
        Region {
            region: PixmanRegion32::new_rect(x as i32, y as i32, c_uint(w), c_uint(h)),
        }
    }

    /* Create from a CBox */
    pub fn from_box(b: &CBox) -> Region {
        Region {
            region: PixmanRegion32::new_rect(b.x as i32, b.y as i32, c_uint(b.w), c_uint(b.h)),
        }
    }

    /* Create from a pixman_box32_t */
    pub fn from_pixman_box(b: &PixmanBox32) -> Region {
        Region {
            region: PixmanRegion32::new_rect(
                b.x1,
                b.y1,
                b.x2.wrapping_sub(b.x1) as u32,
                b.y2.wrapping_sub(b.y1) as u32,
            ),
        }
    }

    pub fn clear(&mut self) -> &mut Region {
        self.region.clear();
        self
    }

    pub fn set(&mut self, other: &Region) -> &mut Region {
        self.region.copy_from(other.pixman());
        self
    }

    pub fn add(&mut self, other: &Region) -> &mut Region {
        self.region.union(other.pixman());
        self
    }

    pub fn add_rect(&mut self, x: f64, y: f64, w: f64, h: f64) -> &mut Region {
        self.region
            .union_rect(x as i32, y as i32, c_uint(w), c_uint(h));
        self
    }

    pub fn add_box(&mut self, other: &CBox) -> &mut Region {
        self.region.union_rect(
            other.x as i32,
            other.y as i32,
            c_uint(other.w),
            c_uint(other.h),
        );
        self
    }

    pub fn subtract(&mut self, other: &Region) -> &mut Region {
        self.region.subtract(other.pixman());
        self
    }

    pub fn intersect(&mut self, other: &Region) -> &mut Region {
        self.region.intersect(other.pixman());
        self
    }

    pub fn intersect_rect(&mut self, x: f64, y: f64, w: f64, h: f64) -> &mut Region {
        self.region
            .intersect_rect(x as i32, y as i32, c_uint(w), c_uint(h));
        self
    }

    pub fn invert_pixman(&mut self, b: &PixmanBox32) -> &mut Region {
        self.region.inverse(b);
        self
    }

    pub fn invert(&mut self, b: &CBox) -> &mut Region {
        let pixman_box = PixmanBox32 {
            x1: b.x as i32,
            y1: b.y as i32,
            x2: (b.w as i32).wrapping_add(b.x as i32),
            y2: (b.h as i32).wrapping_add(b.y as i32),
        };
        self.invert_pixman(&pixman_box)
    }

    pub fn translate(&mut self, vec: &Vector2D) -> &mut Region {
        self.region.translate(vec.x as i32, vec.y as i32);
        self
    }

    pub fn transform(&mut self, t: Transform, w: f64, h: f64) -> &mut Region {
        if t == Transform::Normal {
            return self;
        }

        let rects = self.get_rects();

        self.clear();

        for r in &rects {
            let mut xfmd = CBox::new(
                r.x1 as f64,
                r.y1 as f64,
                (r.x2 - r.x1) as f64,
                (r.y2 - r.y1) as f64,
            );
            xfmd.transform(t, w, h);
            self.add_box(&xfmd);
        }

        self
    }

    pub fn expand(&mut self, units: f64) -> &mut Region {
        let rects = self.get_rects();

        self.clear();

        for r in &rects {
            let b = CBox::new(
                r.x1 as f64 - units,
                r.y1 as f64 - units,
                r.x2 as f64 - r.x1 as f64 + (units * 2.0),
                r.y2 as f64 - r.y1 as f64 + (units * 2.0),
            );
            self.add_box(&b);
        }

        self
    }

    pub fn rationalize(&mut self) -> &mut Region {
        self.intersect(&Region::from_box(&CBox::new(
            -MAX_REGION_SIDE as f64,
            -MAX_REGION_SIDE as f64,
            (MAX_REGION_SIDE * 2) as f64,
            (MAX_REGION_SIDE * 2) as f64,
        )));
        self
    }

    pub fn copy(&self) -> Region {
        self.clone()
    }

    pub fn scale(&mut self, scale: f32) -> &mut Region {
        self.scale_vec(&Vector2D::new(scale as f64, scale as f64));
        self
    }

    pub fn scale_vec(&mut self, scale: &Vector2D) -> &mut Region {
        if *scale == Vector2D::new(1.0, 1.0) {
            return self;
        }

        let rects = self.region.rectangles();

        let boxes: Vec<PixmanBox32> = rects
            .iter()
            .map(|r| PixmanBox32 {
                x1: (r.x1 as f64 * scale.x).floor() as i32,
                x2: (r.x2 as f64 * scale.x).ceil() as i32,
                y1: (r.y1 as f64 * scale.y).floor() as i32,
                y2: (r.y2 as f64 * scale.y).ceil() as i32,
            })
            .collect();

        self.region = PixmanRegion32::new_rects(&boxes);
        self
    }

    pub fn get_extents(&self) -> CBox {
        let b = self.region.extents();
        CBox::new(
            b.x1 as f64,
            b.y1 as f64,
            b.x2 as f64 - b.x1 as f64,
            b.y2 as f64 - b.y1 as f64,
        )
    }

    pub fn contains_point(&self, vec: &Vector2D) -> bool {
        self.region
            .contains_point(vec.x as i32, vec.y as i32)
            .is_some()
    }

    pub fn empty(&self) -> bool {
        !self.region.not_empty()
    }

    pub fn closest_point(&self, vec: &Vector2D) -> Vector2D {
        if self.contains_point(vec) {
            return *vec;
        }

        let mut best_dist = f32::MAX as f64;
        let mut leader = *vec;

        for b in &self.get_rects() {
            let x = if vec.x >= b.x2 as f64 {
                (b.x2 - 1) as f64
            } else if vec.x < b.x1 as f64 {
                b.x1 as f64
            } else {
                vec.x
            };

            let y = if vec.y >= b.y2 as f64 {
                (b.y2 - 1) as f64
            } else if vec.y < b.y1 as f64 {
                b.y1 as f64
            } else {
                vec.y
            };

            let distance = x.powi(2) + y.powi(2);
            if distance < best_dist {
                best_dist = distance;
                leader = Vector2D::new(x, y);
            }
        }

        leader
    }

    pub fn get_rects(&self) -> Vec<PixmanBox32> {
        self.region.rectangles().to_vec()
    }

    /// Calls `cb` for every rectangle, in pixman's order.
    pub fn for_each_rect(&self, mut cb: impl FnMut(&PixmanBox32)) {
        for r in self.region.rectangles() {
            cb(r);
        }
    }

    pub fn pixman(&self) -> &PixmanRegion32 {
        &self.region
    }

    pub fn pixman_mut(&mut self) -> &mut PixmanRegion32 {
        &mut self.region
    }
}

impl From<&CBox> for Region {
    fn from(b: &CBox) -> Region {
        Region::from_box(b)
    }
}
