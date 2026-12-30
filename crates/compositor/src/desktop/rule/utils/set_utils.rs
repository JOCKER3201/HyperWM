// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.

use std::collections::HashSet;
use std::hash::Hash;

/// Whether two sets have an element in common.
pub fn sets_intersect<T: Eq + Hash>(a: &HashSet<T>, b: &HashSet<T>) -> bool {
    if a.len() > b.len() {
        return sets_intersect(b, a);
    }

    for e in a {
        if b.contains(e) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersection_in_either_order() {
        let a: HashSet<u16> = [1, 2, 3].into();
        let b: HashSet<u16> = [3, 4].into();
        let c: HashSet<u16> = [5].into();
        let empty: HashSet<u16> = HashSet::new();
        assert!(sets_intersect(&a, &b));
        assert!(sets_intersect(&b, &a));
        assert!(!sets_intersect(&a, &c));
        assert!(!sets_intersect(&c, &a));
        assert!(!sets_intersect(&a, &empty));
        assert!(!sets_intersect(&empty, &empty));
    }
}
