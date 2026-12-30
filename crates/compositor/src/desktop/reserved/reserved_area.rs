// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The constructors are `from_corners`, `from_sides` and `from_boxes`; `add_type_area` adds a type with an area.
// HyperWM adds the dynamic type `Shell` (the reserved area the embedded shell sets through hyperwm-embed's `Host::set_reserved_area`; docs/DESKTOP.md, section 4.12) and `dynamic_type`, which reads one type's share back (the shell's snapshot reports the layer and shell shares apart).

use hyperwm_utils::math::{CBox, Vector2D};

use crate::log;

/// The dynamic types of the reserved area.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReservedDynamicType {
    Ls = 0,
    ErrorBar,
    /// HyperWM: the embedded shell's reserved area.
    Shell,
}

/// `RESERVED_DYNAMIC_TYPE_END`.
pub const RESERVED_DYNAMIC_TYPE_END: usize = 3;

/// The data of a dynamic type.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DynamicData {
    top_left: Vector2D,
    bottom_right: Vector2D,
}

/// The reserved area of a monitor.
#[derive(Clone, Copy, Debug)]
pub struct ReservedArea {
    top_left: Vector2D,
    bottom_right: Vector2D,
    initial_top_left: Vector2D,
    initial_bottom_right: Vector2D,
    ok: bool,
    dynamic_reserved: [DynamicData; RESERVED_DYNAMIC_TYPE_END],
}

impl Default for ReservedArea {
    fn default() -> Self {
        Self {
            top_left: Vector2D::default(),
            bottom_right: Vector2D::default(),
            initial_top_left: Vector2D::default(),
            initial_bottom_right: Vector2D::default(),
            ok: true,
            dynamic_reserved: [DynamicData::default(); RESERVED_DYNAMIC_TYPE_END],
        }
    }
}

const ZERO: Vector2D = Vector2D::new(0.0, 0.0);
const NO_MAX: Vector2D = Vector2D::new(-1.0, -1.0);

impl ReservedArea {
    /// Creates the area from its top-left and bottom-right corners.
    pub fn from_corners(tl: &Vector2D, br: &Vector2D) -> Self {
        let mut s = Self {
            initial_top_left: tl.clamp(&ZERO, &NO_MAX),
            initial_bottom_right: br.clamp(&ZERO, &NO_MAX),
            ..Self::default()
        };
        s.calculate();
        s
    }

    /// Creates the area from its sides.
    pub fn from_sides(top: f64, right: f64, bottom: f64, left: f64) -> Self {
        let mx = |a: f64, b: f64| if a < b { b } else { a };
        let mut s = Self {
            initial_top_left: Vector2D::new(mx(left, 0.0), mx(top, 0.0)),
            initial_bottom_right: Vector2D::new(mx(right, 0.0), mx(bottom, 0.0)),
            ..Self::default()
        };
        s.calculate();
        s
    }

    /// Creates the area from a parent box and the child box inside it.
    pub fn from_boxes(parent: &CBox, child: &CBox) -> Self {
        let mut s = Self::default();
        if parent.empty() || child.empty() {
            return s; // empty reserved area
        }

        if !parent.contains_point(&(child.pos() + Vector2D::new(0.0001, 0.0001)))
            || !parent.contains_point(&(child.pos() + child.size() - Vector2D::new(0.0001, 0.0001)))
        {
            log!(
                Err,
                "ReservedArea: attempted to create a reserved area from parent [{:?}, {:?}] and child [{:?}, {:?}] which is invalid",
                parent.pos(),
                parent.size(),
                child.pos(),
                child.size()
            );

            s.ok = false;
            return s;
        }

        s.initial_top_left = child.pos() - parent.pos();
        s.initial_bottom_right = (parent.pos() + parent.size()) - (child.pos() + child.size());

        s.calculate();
        s
    }

    /// The ok.
    pub fn ok(&self) -> bool {
        self.ok
    }

    fn calculate(&mut self) {
        self.bottom_right = self.initial_bottom_right;
        self.top_left = self.initial_top_left;

        for e in &self.dynamic_reserved {
            self.bottom_right += e.bottom_right;
            self.top_left += e.top_left;
        }
    }

    pub fn apply(&self, other: &CBox) -> CBox {
        let mut c = other.copy();
        c.x += self.top_left.x;
        c.y += self.top_left.y;
        c.w -= self.top_left.x + self.bottom_right.x;
        c.h -= self.top_left.y + self.bottom_right.y;
        c
    }

    pub fn applyip(&self, other: &mut CBox) {
        other.x += self.top_left.x;
        other.y += self.top_left.y;
        other.w -= self.top_left.x + self.bottom_right.x;
        other.h -= self.top_left.y + self.bottom_right.y;
    }

    pub fn set_static(&mut self, area: &ReservedArea) {
        self.initial_top_left = area.initial_top_left;
        self.initial_bottom_right = area.initial_bottom_right;
        self.ok = area.ok;
        self.calculate();
    }

    pub fn left(&self) -> f64 {
        self.top_left.x
    }

    pub fn right(&self) -> f64 {
        self.bottom_right.x
    }

    pub fn top(&self) -> f64 {
        self.top_left.y
    }

    pub fn bottom(&self) -> f64 {
        self.bottom_right.y
    }

    pub fn reset_type(&mut self, t: ReservedDynamicType) {
        self.dynamic_reserved[t as usize] = DynamicData::default();
        self.calculate();
    }

    pub fn add_type(
        &mut self,
        t: ReservedDynamicType,
        top_left: &Vector2D,
        bottom_right: &Vector2D,
    ) {
        let r = &mut self.dynamic_reserved[t as usize];
        r.top_left += *top_left;
        r.bottom_right += *bottom_right;
        r.top_left = r.top_left.clamp(&ZERO, &NO_MAX);
        r.bottom_right = r.bottom_right.clamp(&ZERO, &NO_MAX);
        self.calculate();
    }

    pub fn add_type_area(&mut self, t: ReservedDynamicType, area: &ReservedArea) {
        self.add_type(
            t,
            &Vector2D::new(area.left(), area.top()),
            &Vector2D::new(area.right(), area.bottom()),
        );
    }

    /// HyperWM: the share of one dynamic type as `(top left, bottom right)`,
    /// i.e. `(left, top)` and `(right, bottom)`.
    pub fn dynamic_type(&self, t: ReservedDynamicType) -> (Vector2D, Vector2D) {
        let r = &self.dynamic_reserved[t as usize];
        (r.top_left, r.bottom_right)
    }
}

impl PartialEq for ReservedArea {
    fn eq(&self, other: &Self) -> bool {
        other.bottom_right == self.bottom_right && other.top_left == self.top_left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_clamp_and_compare() {
        let a = ReservedArea::from_sides(1.0, 2.0, 3.0, -4.0);
        assert_eq!(
            (a.top(), a.right(), a.bottom(), a.left()),
            (1.0, 2.0, 3.0, 0.0)
        );
        assert_eq!(a, ReservedArea::from_sides(1.0, 2.0, 3.0, 0.0));
        assert_ne!(a, ReservedArea::default());
        let mut b = a;
        b.add_type(
            ReservedDynamicType::Ls,
            &Vector2D::new(1.0, 1.0),
            &Vector2D::new(0.0, 0.0),
        );
        assert_eq!(b.left(), 1.0);
        b.reset_type(ReservedDynamicType::Ls);
        assert_eq!(b, a);
    }
}
