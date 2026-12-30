//! Geometry: boxes, edges, matrices, regions and vectors.
//!
//! `region` wraps a native Rust implementation of the pixman 32-bit region
//! (`pixman_region`).

#[allow(clippy::module_name_repetitions)]
pub mod box_;
pub mod edges;
pub mod mat3x3;
pub mod misc;
pub mod pixman_region;
pub mod region;
pub mod vector2d;

pub use box_::{BoxExtents, CBox};
pub use edges::Edges;
pub use mat3x3::Mat3x3;
pub use misc::{Transform, clamp};
pub use pixman_region::{PixmanBox32, PixmanRegion32};
pub use region::Region;
pub use vector2d::Vector2D;
