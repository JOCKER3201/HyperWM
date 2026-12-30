// HyperWM: geometric value types of the embedding
// interface.

//! Geometric value types.
//!
//! These small types are complete: they are exhaustive and never get new
//! fields, so both sides build them with struct literals.

/// A point (or a vector) in logical coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

/// A size in logical coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

/// A rectangle in logical coordinates (top-left corner and size).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Rect {
    /// Whether `point` lies inside (left and top edges inclusive).
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x
            && point.y >= self.y
            && point.x < self.x + self.width
            && point.y < self.y + self.height
    }
}

/// A rectangle in buffer pixels (damage, image regions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixelRect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
}

/// Distances from the four edges of an output, in logical pixels: reserved
/// areas (exclusive zones) that windows keep clear of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Edges {
    /// From the top edge.
    pub top: i32,
    /// From the right edge.
    pub right: i32,
    /// From the bottom edge.
    pub bottom: i32,
    /// From the left edge.
    pub left: i32,
}

/// An output or buffer transform, with the values of `wl_output.transform`.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Transform {
    /// No transform.
    #[default]
    Normal = 0,
    /// 90 degrees counter-clockwise.
    Rotate90 = 1,
    /// 180 degrees.
    Rotate180 = 2,
    /// 270 degrees counter-clockwise.
    Rotate270 = 3,
    /// Flipped around the vertical axis.
    Flipped = 4,
    /// Flipped, then 90 degrees.
    Flipped90 = 5,
    /// Flipped, then 180 degrees.
    Flipped180 = 6,
    /// Flipped, then 270 degrees.
    Flipped270 = 7,
}

impl Transform {
    /// The transform for a `wl_output.transform` value (`None` above 7).
    pub fn from_wl(value: u32) -> Option<Transform> {
        Some(match value {
            0 => Transform::Normal,
            1 => Transform::Rotate90,
            2 => Transform::Rotate180,
            3 => Transform::Rotate270,
            4 => Transform::Flipped,
            5 => Transform::Flipped90,
            6 => Transform::Flipped180,
            7 => Transform::Flipped270,
            _ => return None,
        })
    }
}
