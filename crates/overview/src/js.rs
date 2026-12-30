// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/js.rs (`round`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect (written in full); docs/OVERVIEW.md section 12.

//! The JavaScript arithmetic the shell's numbers depend on.

/// `Math.round`: halves go towards positive infinity (-2.5 gives -2, 2.5 gives 3).
pub fn round(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// QML's `int` font sizes: `pixel_size(s) = floor(s + 0.5)` (the shell's `widgets/icon.rs`).
pub fn pixel_size(size: f64) -> f64 {
    (size + 0.5).floor()
}
