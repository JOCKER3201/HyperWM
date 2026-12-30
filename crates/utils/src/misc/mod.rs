//! Release assertions and the HyperWM comparator-sort idiom of docs/CONVENTIONS.md section 8.

pub mod release_assert;
pub mod sort;

pub use sort::sort_by_less;
