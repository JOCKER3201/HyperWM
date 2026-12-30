// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use crate::math::Vector2D;
use crate::memory::{Mut, Object};

pub const BAKEDPOINTS: i32 = 255;
pub const INVBAKEDPOINTS: f32 = 1.0 / BAKEDPOINTS as f32;

/// An implementation of a cubic bezier curve.
pub struct BezierCurve {
    /* this INCLUDES the 0,0 and 1,1 points. */
    points: Mut<Vec<Vector2D>>,

    points_baked: Mut<[Vector2D; BAKEDPOINTS as usize]>,
}

impl Object for BezierCurve {}

impl Default for BezierCurve {
    fn default() -> Self {
        BezierCurve::new()
    }
}

impl BezierCurve {
    pub fn new() -> BezierCurve {
        BezierCurve {
            points: Mut::new(Vec::new()),
            points_baked: Mut::new([Vector2D::default(); BAKEDPOINTS as usize]),
        }
    }

    /// Calculates a cubic bezier curve based on 2 control points (EXCLUDES the 0,0 and 1,1 points).
    pub fn setup(&self, p_vec: &[Vector2D; 2]) {
        self.setup4(&[
            Vector2D::new(0.0, 0.0), // Start point
            p_vec[0],
            p_vec[1],                // Control points
            Vector2D::new(1.0, 1.0), // End point
        ]);
    }

    /// Calculates a cubic bezier curve based on 4 control points.
    pub fn setup4(&self, p_vec: &[Vector2D; 4]) {
        self.points
            .set(vec![p_vec[0], p_vec[1], p_vec[2], p_vec[3]]);

        // Pre-bake curve
        //
        // We start baking at t=(i+1)/n not at t=0
        // That means the first baked x can be > 0 if curve itself starts at x>0
        let mut baked = [Vector2D::default(); BAKEDPOINTS as usize];
        for (i, point) in baked.iter_mut().enumerate() {
            // When i=0 -> t=1/255
            let t = (i as i32 + 1) as f32 * INVBAKEDPOINTS;
            *point = Vector2D::new(
                f64::from(self.get_x_for_t(t)),
                f64::from(self.get_y_for_t(t)),
            );
        }
        self.points_baked.set(baked);
    }

    // `(1 - t) * (1 - t) * (1 - t) * points[0].x` is evaluated with f32 factors
    // until the first f64 operand (the point coordinate) and then in f64,
    // returning an f32; the helpers below keep that precision.
    pub fn get_x_for_t(&self, t: f32) -> f32 {
        let t2 = t * t;
        let t3 = t2 * t;
        let p = self.points.borrow(); // leaf

        (f64::from((1.0 - t) * (1.0 - t) * (1.0 - t)) * p[0].x
            + f64::from(3.0 * t * (1.0 - t) * (1.0 - t)) * p[1].x
            + f64::from(3.0 * t2 * (1.0 - t)) * p[2].x
            + f64::from(t3) * p[3].x) as f32
    }

    pub fn get_y_for_t(&self, t: f32) -> f32 {
        let t2 = t * t;
        let t3 = t2 * t;
        let p = self.points.borrow(); // leaf

        (f64::from((1.0 - t) * (1.0 - t) * (1.0 - t)) * p[0].y
            + f64::from(3.0 * t * (1.0 - t) * (1.0 - t)) * p[1].y
            + f64::from(3.0 * t2 * (1.0 - t)) * p[2].y
            + f64::from(t3) * p[3].y) as f32
    }

    // Todo: this probably can be done better and faster
    pub fn get_y_for_point(&self, x: f32) -> f32 {
        if x >= 1.0 {
            return 1.0;
        }
        if x <= 0.0 {
            return 0.0;
        }

        let baked = self.points_baked.borrow(); // leaf

        let mut index: i32 = 0;
        let mut below = true;
        let mut step = (BAKEDPOINTS + 1) / 2;
        while step > 0 {
            if below {
                index += step;
            } else {
                index -= step;
            }

            // Clamp to avoid index walking off
            index = index.clamp(0, BAKEDPOINTS - 1);

            below = baked[index as usize].x < f64::from(x);
            step /= 2;
        }

        let mut lower_index = index - (!below || index == BAKEDPOINTS - 1) as i32;

        // Clamp final indices
        lower_index = lower_index.clamp(0, BAKEDPOINTS - 2);

        // In the name of performance I shall make a hack
        let lowerpoint = baked[lower_index as usize];
        let upperpoint = baked[lower_index as usize + 1];

        let dx = (upperpoint.x - lowerpoint.x) as f32;
        // If two baked points have almost the same x
        //  just return the lower one
        if dx <= 1e-6 {
            return lowerpoint.y as f32;
        }

        let percindelta = (f64::from(x) - lowerpoint.x) / f64::from(dx);

        // Can sometimes happen for VERY small x
        if percindelta.is_nan() || percindelta.is_infinite() {
            return lowerpoint.y as f32;
        }

        (lowerpoint.y + ((upperpoint.y - lowerpoint.y) * percindelta)) as f32
    }

    /* this INCLUDES the 0,0 and 1,1 points. */
    pub fn get_control_points(&self) -> Vec<Vector2D> {
        self.points.get()
    }
}
