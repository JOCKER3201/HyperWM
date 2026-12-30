// HyperWM comparator-sort idiom (docs/CONVENTIONS.md section 8).

use std::cmp::Ordering;

/// Sorts `v` with a strict-weak-order "less" comparator (`less(a, b)` is true
/// when `a` sorts before `b`). The sort is stable.
pub fn sort_by_less<T>(v: &mut [T], mut less: impl FnMut(&T, &T) -> bool) {
    v.sort_by(|a, b| {
        if less(a, b) {
            Ordering::Less
        } else if less(b, a) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    });
}
