// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// Besides the basic case: the dynamic types (reset, clamping, the shell's
// share HyperWM adds), `set_static`, the comparison and the side
// constructor.

use hyperwm_compositor::desktop::reserved::reserved_area::{
    RESERVED_DYNAMIC_TYPE_END, ReservedArea, ReservedDynamicType,
};
use hyperwm_utils::math::{CBox, Vector2D};

#[test]
fn desktop_reserved_area() {
    let mut a = ReservedArea::from_corners(&Vector2D::new(20.0, 30.0), &Vector2D::new(40.0, 50.0));
    let mut box_ = CBox::new(1000.0, 1000.0, 1000.0, 1000.0);
    a.applyip(&mut box_);

    assert_eq!(box_.x, 1020.0);
    assert_eq!(box_.y, 1030.0);
    assert_eq!(box_.w, 1000.0 - 20.0 - 40.0);
    assert_eq!(box_.h, 1000.0 - 30.0 - 50.0);

    box_ = a.apply(&CBox::new(1000.0, 1000.0, 1000.0, 1000.0));

    assert_eq!(box_.x, 1020.0);
    assert_eq!(box_.y, 1030.0);
    assert_eq!(box_.w, 1000.0 - 20.0 - 40.0);
    assert_eq!(box_.h, 1000.0 - 30.0 - 50.0);

    a.add_type(
        ReservedDynamicType::Ls,
        &Vector2D::new(10.0, 20.0),
        &Vector2D::new(30.0, 40.0),
    );

    box_ = a.apply(&CBox::new(1000.0, 1000.0, 1000.0, 1000.0));

    assert_eq!(box_.x, 1000.0 + 20.0 + 10.0);
    assert_eq!(box_.y, 1000.0 + 30.0 + 20.0);
    assert_eq!(box_.w, 1000.0 - 20.0 - 40.0 - 10.0 - 30.0);
    assert_eq!(box_.h, 1000.0 - 30.0 - 50.0 - 20.0 - 40.0);

    let b = ReservedArea::from_boxes(
        &CBox::new(10.0, 10.0, 1000.0, 1000.0),
        &CBox::new(20.0, 30.0, 900.0, 900.0),
    );

    assert_eq!(b.left(), 20.0 - 10.0);
    assert_eq!(b.top(), 30.0 - 10.0);
    assert_eq!(b.right(), 1010.0 - 920.0);
    assert_eq!(b.bottom(), 1010.0 - 930.0);

    let c = ReservedArea::from_boxes(&CBox::default(), &CBox::new(20.0, 30.0, 900.0, 900.0));

    assert_eq!(c.left(), 0.0);
    assert_eq!(c.top(), 0.0);
    assert_eq!(c.right(), 0.0);
    assert_eq!(c.bottom(), 0.0);

    let d = ReservedArea::from_boxes(&CBox::new(20.0, 30.0, 900.0, 900.0), &CBox::default());

    assert_eq!(d.left(), 0.0);
    assert_eq!(d.top(), 0.0);
    assert_eq!(d.right(), 0.0);
    assert_eq!(d.bottom(), 0.0);

    let e = ReservedArea::from_boxes(
        &CBox::new(20.0, 30.0, 900.0, 900.0),
        &CBox::new(0.0, 0.0, 100.0, 100.0),
    );
    assert!(!e.ok());
}

// HyperWM's own cases.

#[test]
fn corners_and_sides_clamp_negative_values_to_zero() {
    let a = ReservedArea::from_corners(&Vector2D::new(-5.0, 3.0), &Vector2D::new(7.0, -1.0));
    assert_eq!(
        (a.left(), a.top(), a.right(), a.bottom()),
        (0.0, 3.0, 7.0, 0.0)
    );

    let b = ReservedArea::from_sides(-1.0, 2.0, -3.0, 4.0);
    assert_eq!(
        (b.top(), b.right(), b.bottom(), b.left()),
        (0.0, 2.0, 0.0, 4.0)
    );
    assert!(b.ok());
}

#[test]
fn dynamic_types_add_up_and_reset_separately() {
    let mut a = ReservedArea::from_sides(10.0, 10.0, 10.0, 10.0);
    a.add_type(
        ReservedDynamicType::Ls,
        &Vector2D::new(1.0, 2.0),
        &Vector2D::new(3.0, 4.0),
    );
    a.add_type(
        ReservedDynamicType::ErrorBar,
        &Vector2D::new(0.0, 25.0),
        &Vector2D::new(0.0, 0.0),
    );
    a.add_type(
        ReservedDynamicType::Shell,
        &Vector2D::new(5.0, 0.0),
        &Vector2D::new(0.0, 6.0),
    );
    assert_eq!(a.left(), 10.0 + 1.0 + 5.0);
    assert_eq!(a.top(), 10.0 + 2.0 + 25.0);
    assert_eq!(a.right(), 10.0 + 3.0);
    assert_eq!(a.bottom(), 10.0 + 4.0 + 6.0);

    // the shares can be read back per type
    assert_eq!(
        a.dynamic_type(ReservedDynamicType::Shell),
        (Vector2D::new(5.0, 0.0), Vector2D::new(0.0, 6.0))
    );
    assert_eq!(
        a.dynamic_type(ReservedDynamicType::Ls),
        (Vector2D::new(1.0, 2.0), Vector2D::new(3.0, 4.0))
    );

    // adding to a type accumulates
    a.add_type(
        ReservedDynamicType::Shell,
        &Vector2D::new(1.0, 1.0),
        &Vector2D::new(1.0, 1.0),
    );
    assert_eq!(
        a.dynamic_type(ReservedDynamicType::Shell),
        (Vector2D::new(6.0, 1.0), Vector2D::new(1.0, 7.0))
    );

    // a negative addition is clamped at zero per type, not overall
    a.add_type(
        ReservedDynamicType::Shell,
        &Vector2D::new(-100.0, -100.0),
        &Vector2D::new(-100.0, -100.0),
    );
    assert_eq!(
        a.dynamic_type(ReservedDynamicType::Shell),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );
    assert_eq!(a.left(), 11.0);

    a.reset_type(ReservedDynamicType::ErrorBar);
    assert_eq!(a.top(), 12.0);
    a.reset_type(ReservedDynamicType::Ls);
    assert_eq!(a, ReservedArea::from_sides(10.0, 10.0, 10.0, 10.0));

    assert_eq!(RESERVED_DYNAMIC_TYPE_END, 3);
}

#[test]
fn add_type_area_takes_the_other_areas_sides() {
    let mut a = ReservedArea::default();
    let other = ReservedArea::from_sides(1.0, 2.0, 3.0, 4.0);
    a.add_type_area(ReservedDynamicType::Shell, &other);
    assert_eq!(
        (a.top(), a.right(), a.bottom(), a.left()),
        (1.0, 2.0, 3.0, 4.0)
    );
    assert_eq!(a, other);
}

#[test]
fn set_static_keeps_the_dynamic_shares_and_copies_ok() {
    let mut a = ReservedArea::from_sides(1.0, 1.0, 1.0, 1.0);
    a.add_type(
        ReservedDynamicType::Ls,
        &Vector2D::new(10.0, 10.0),
        &Vector2D::new(10.0, 10.0),
    );

    let invalid = ReservedArea::from_boxes(
        &CBox::new(20.0, 30.0, 900.0, 900.0),
        &CBox::new(0.0, 0.0, 100.0, 100.0),
    );
    a.set_static(&invalid);
    assert!(!a.ok());
    // the invalid area has no static part; the layer share stays
    assert_eq!(
        (a.left(), a.top(), a.right(), a.bottom()),
        (10.0, 10.0, 10.0, 10.0)
    );

    a.set_static(&ReservedArea::from_sides(2.0, 3.0, 4.0, 5.0));
    assert!(a.ok());
    assert_eq!(
        (a.top(), a.right(), a.bottom(), a.left()),
        (12.0, 13.0, 14.0, 15.0)
    );
}

#[test]
fn comparison_looks_at_the_totals_only() {
    let mut a = ReservedArea::from_sides(0.0, 0.0, 0.0, 0.0);
    a.add_type(
        ReservedDynamicType::Ls,
        &Vector2D::new(4.0, 0.0),
        &Vector2D::new(0.0, 0.0),
    );
    let b = ReservedArea::from_sides(0.0, 0.0, 0.0, 4.0);
    assert_eq!(a, b);
    assert_ne!(a, ReservedArea::default());
}

#[test]
fn child_touching_the_parents_edges_reserves_nothing() {
    let parent = CBox::new(0.0, 0.0, 100.0, 100.0);
    let a = ReservedArea::from_boxes(&parent, &parent);
    assert!(a.ok());
    assert_eq!(
        (a.left(), a.top(), a.right(), a.bottom()),
        (0.0, 0.0, 0.0, 0.0)
    );
}
