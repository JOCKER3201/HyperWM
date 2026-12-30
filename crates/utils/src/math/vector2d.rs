// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The format spec ('j', 'X', precision) is `Display` (honoring `{:.N}`) plus
// `format_spec`, which takes the same three options.
// The comparison operators are component-wise "all" comparisons, not an order,
// so they are the methods `lt`/`gt` instead of `PartialOrd`.

use std::fmt;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

use super::misc::{Transform, clamp};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vector2D {
    pub x: f64,
    pub y: f64,
}

impl Vector2D {
    pub const fn new(xx: f64, yy: f64) -> Vector2D {
        Vector2D { x: xx, y: yy }
    }

    /// The `Vector2D(int, int)` constructor.
    pub const fn from_i32(xx: i32, yy: i32) -> Vector2D {
        Vector2D {
            x: xx as f64,
            y: yy as f64,
        }
    }

    // returns the scale
    pub fn normalize(&mut self) -> f64 {
        // get max abs
        let max = if self.x.abs() > self.y.abs() {
            self.x.abs()
        } else {
            self.y.abs()
        };

        self.x /= max;
        self.y /= max;

        max
    }

    /// Whether both components are greater.
    pub fn gt(&self, a: &Vector2D) -> bool {
        self.x > a.x && self.y > a.y
    }

    /// Whether both components are smaller.
    pub fn lt(&self, a: &Vector2D) -> bool {
        self.x < a.x && self.y < a.y
    }

    pub fn distance(&self, other: &Vector2D) -> f64 {
        self.distance_sq(other).sqrt()
    }

    pub fn distance_sq(&self, other: &Vector2D) -> f64 {
        ((self.x - other.x) * (self.x - other.x)) + ((self.y - other.y) * (self.y - other.y))
    }

    pub fn size(&self) -> f64 {
        ((self.x * self.x) + (self.y * self.y)).sqrt()
    }

    /// The usual `max` is `Vector2D{-1, -1}` (no upper bound).
    pub fn clamp(&self, min: &Vector2D, max: &Vector2D) -> Vector2D {
        Vector2D::new(
            clamp(
                self.x,
                min.x,
                if max.x < min.x { f64::INFINITY } else { max.x },
            ),
            clamp(
                self.y,
                min.y,
                if max.y < min.y { f64::INFINITY } else { max.y },
            ),
        )
    }

    pub fn floor(&self) -> Vector2D {
        Vector2D::new(self.x.floor(), self.y.floor())
    }

    pub fn round(&self) -> Vector2D {
        Vector2D::new(self.x.round(), self.y.round())
    }

    pub fn get_component_max(&self, other: &Vector2D) -> Vector2D {
        // std::max(a, b) = a < b ? b : a
        let mx = |a: f64, b: f64| if a < b { b } else { a };
        Vector2D::new(mx(self.x, other.x), mx(self.y, other.y))
    }

    pub fn transform(&self, transform: Transform, monitor_size: &Vector2D) -> Vector2D {
        let (x, y) = (self.x, self.y);
        match transform {
            Transform::Normal => *self,
            Transform::_90 => Vector2D::new(y, monitor_size.y - x),
            Transform::_180 => Vector2D::new(monitor_size.x - x, monitor_size.y - y),
            Transform::_270 => Vector2D::new(monitor_size.x - y, x),
            Transform::Flipped => Vector2D::new(monitor_size.x - x, y),
            Transform::Flipped90 => Vector2D::new(y, x),
            Transform::Flipped180 => Vector2D::new(x, monitor_size.y - y),
            Transform::Flipped270 => Vector2D::new(monitor_size.x - y, monitor_size.y - x),
        }
    }

    /// The format options: `json` ('j') gives `[x, y]`, `x_form`
    /// ('X') gives `{x}X{y}`, otherwise `[Vector2D: x: x, y: y]`; `precision`
    /// is the number of decimals (the number spec).
    pub fn format_spec(&self, json: bool, x_form: bool, precision: Option<usize>) -> String {
        let num = |v: f64| match precision {
            Some(p) => format!("{v:.p$}"),
            None => format!("{v}"),
        };
        if json {
            format!("[{}, {}]", num(self.x), num(self.y))
        } else if x_form {
            format!("{}x{}", num(self.x), num(self.y))
        } else {
            format!("[Vector2D: x: {}, y: {}]", num(self.x), num(self.y))
        }
    }
}

impl fmt::Display for Vector2D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_spec(false, false, f.precision()))
    }
}

impl Add for Vector2D {
    type Output = Vector2D;
    fn add(self, a: Vector2D) -> Vector2D {
        Vector2D::new(self.x + a.x, self.y + a.y)
    }
}

impl Sub for Vector2D {
    type Output = Vector2D;
    fn sub(self, a: Vector2D) -> Vector2D {
        Vector2D::new(self.x - a.x, self.y - a.y)
    }
}

impl Neg for Vector2D {
    type Output = Vector2D;
    fn neg(self) -> Vector2D {
        Vector2D::new(-self.x, -self.y)
    }
}

impl Mul<f64> for Vector2D {
    type Output = Vector2D;
    fn mul(self, a: f64) -> Vector2D {
        Vector2D::new(self.x * a, self.y * a)
    }
}

impl Div<f64> for Vector2D {
    type Output = Vector2D;
    fn div(self, a: f64) -> Vector2D {
        Vector2D::new(self.x / a, self.y / a)
    }
}

impl Mul for Vector2D {
    type Output = Vector2D;
    fn mul(self, a: Vector2D) -> Vector2D {
        Vector2D::new(self.x * a.x, self.y * a.y)
    }
}

impl Div for Vector2D {
    type Output = Vector2D;
    fn div(self, a: Vector2D) -> Vector2D {
        Vector2D::new(self.x / a.x, self.y / a.y)
    }
}

impl AddAssign for Vector2D {
    fn add_assign(&mut self, a: Vector2D) {
        self.x += a.x;
        self.y += a.y;
    }
}

impl SubAssign for Vector2D {
    fn sub_assign(&mut self, a: Vector2D) {
        self.x -= a.x;
        self.y -= a.y;
    }
}

impl MulAssign for Vector2D {
    fn mul_assign(&mut self, a: Vector2D) {
        self.x *= a.x;
        self.y *= a.y;
    }
}

impl DivAssign for Vector2D {
    fn div_assign(&mut self, a: Vector2D) {
        self.x /= a.x;
        self.y /= a.y;
    }
}

impl MulAssign<f64> for Vector2D {
    fn mul_assign(&mut self, a: f64) {
        self.x *= a;
        self.y *= a;
    }
}

impl DivAssign<f64> for Vector2D {
    fn div_assign(&mut self, a: f64) {
        self.x /= a;
        self.y /= a;
    }
}
