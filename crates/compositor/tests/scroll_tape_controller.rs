// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the scroll tape controller
// (src/layout/algorithm/tiled/scrolling); the expected values are worked out
// from its formulas (strip starts and sizes along the primary axis, the flipped axis
// of the left and up directions, the camera's centering and reset, the fit
// clamp and its wide-strip fallback).
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.

mod desktop_state_support;

use hyperwm_compositor::config::config_value::{ConfigData, flush_caches, set_populate_hook};
use hyperwm_compositor::layout::algorithm::tiled::scrolling::scroll_tape_controller::{
    ScrollDirection, ScrollInhibitor, ScrollTapeController, StripData, TapeLayoutResult,
};
use hyperwm_utils::math::{CBox, Vector2D};

use desktop_state_support::serve_options;

const USABLE: CBox = CBox::new(0.0, 0.0, 1000.0, 500.0);

/// Options served for the test (the controller reads
/// `scrolling:focus_fit_method`); dropped with the test.
struct Options(
    #[allow(dead_code)]
    std::collections::HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
);

impl Options {
    fn new(overrides: &[(&'static str, ConfigData)]) -> Options {
        Options(serve_options(overrides))
    }
}

impl Drop for Options {
    fn drop(&mut self) {
        set_populate_hook(None);
        flush_caches();
    }
}

fn tape(direction: ScrollDirection, sizes: &[f32]) -> ScrollTapeController {
    let t = ScrollTapeController::new(direction);
    for s in sizes {
        t.add_strip(*s);
    }
    t
}

#[test]
fn directions() {
    let t = ScrollTapeController::default();
    assert_eq!(t.get_direction(), ScrollDirection::Right);
    assert!(t.is_primary_horizontal());
    assert!(!t.is_reversed());

    t.set_direction(ScrollDirection::Left);
    assert!(t.is_primary_horizontal());
    assert!(t.is_reversed());

    t.set_direction(ScrollDirection::Down);
    assert!(!t.is_primary_horizontal());
    assert!(!t.is_reversed());

    t.set_direction(ScrollDirection::Up);
    assert!(!t.is_primary_horizontal());
    assert!(t.is_reversed());
    assert_eq!(t.get_direction(), ScrollDirection::Up);
}

#[test]
fn strip_data_defaults() {
    let s = StripData::default();
    assert_eq!(s.size, 1.0);
    assert!(s.target_sizes.is_empty());
    assert!(s.user_data.is_null());

    let r = TapeLayoutResult::default();
    assert_eq!(r.strip_index, 0);
    assert_eq!(r.target_index, 0);
    assert_eq!(r.box_, CBox::default());

    let i = ScrollInhibitor::default();
    assert!(!i.is_inhibited);
    assert_eq!(i.offset_when_inhibited, 0.0);
}

#[test]
fn add_insert_remove_swap_strips() {
    let t = ScrollTapeController::default();
    assert_eq!(t.strip_count(), 0);
    assert_eq!(t.add_strip(0.5), 0);
    assert_eq!(t.add_strip(0.25), 1);
    assert_eq!(t.strip_count(), 2);
    assert_eq!(t.get_strip(1).size, 0.25);

    // after -1: inserted at the front
    t.insert_strip(-1, 0.1);
    assert_eq!(t.get_strip(0).size, 0.1);
    assert_eq!(t.get_strip(1).size, 0.5);

    // after 0: inserted at index 1
    t.insert_strip(0, 0.2);
    let sizes: Vec<f32> = (0..t.strip_count()).map(|i| t.get_strip(i).size).collect();
    assert_eq!(sizes, vec![0.1, 0.2, 0.5, 0.25]);

    // past the end: appended
    t.insert_strip(17, 0.9);
    assert_eq!(t.strip_count(), 5);
    assert_eq!(t.get_strip(4).size, 0.9);

    // the default size of an inserted strip is the given one; its targets are empty
    assert!(t.get_strip(4).target_sizes.is_empty());

    t.remove_strip(1);
    let sizes: Vec<f32> = (0..t.strip_count()).map(|i| t.get_strip(i).size).collect();
    assert_eq!(sizes, vec![0.1, 0.5, 0.25, 0.9]);

    // out of range: nothing happens
    t.remove_strip(10);
    assert_eq!(t.strip_count(), 4);

    t.swap_strips(0, 3);
    let sizes: Vec<f32> = (0..t.strip_count()).map(|i| t.get_strip(i).size).collect();
    assert_eq!(sizes, vec![0.9, 0.5, 0.25, 0.1]);

    // out of range: nothing happens
    t.swap_strips(0, 4);
    assert_eq!(t.get_strip(0).size, 0.9);

    t.with_strip_mut(2, |s| {
        s.size = 0.75;
        s.target_sizes = vec![0.5, 0.5];
    });
    assert_eq!(t.get_strip(2).size, 0.75);
    assert_eq!(t.get_strip(2).target_sizes, vec![0.5, 0.5]);
}

#[test]
fn offset_and_inhibitor() {
    let t = ScrollTapeController::default();
    assert_eq!(t.get_offset(), 0.0);
    t.set_offset(100.0);
    assert_eq!(t.get_offset(), 100.0);
    t.adjust_offset(-30.0);
    assert_eq!(t.get_offset(), 70.0);

    t.get_scroll_inhibitor().borrow_mut().offset_when_inhibited = 70.0;
    t.get_scroll_inhibitor().borrow_mut().is_inhibited = true;
    t.set_offset(500.0);
    assert_eq!(t.get_offset(), 70.0);
    t.adjust_offset(50.0);
    assert_eq!(t.get_offset(), 70.0);

    // while inhibited the offset snaps back to the inhibited one
    t.get_scroll_inhibitor().borrow_mut().offset_when_inhibited = 10.0;
    t.set_offset(500.0);
    assert_eq!(t.get_offset(), 10.0);

    t.get_scroll_inhibitor().borrow_mut().is_inhibited = false;
    t.set_offset(500.0);
    assert_eq!(t.get_offset(), 500.0);
}

#[test]
fn extents_starts_and_sizes() {
    let t = ScrollTapeController::default();
    assert_eq!(t.calculate_max_extent(&USABLE, false), 0.0);

    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 1.0]);
    assert_eq!(t.calculate_max_extent(&USABLE, false), 2000.0);
    assert_eq!(t.calculate_max_extent(&USABLE, true), 2000.0);
    assert_eq!(t.calculate_strip_start(0, &USABLE, false), 0.0);
    assert_eq!(t.calculate_strip_start(2, &USABLE, false), 1000.0);
    assert_eq!(t.calculate_strip_start(3, &USABLE, false), 0.0);
    assert_eq!(t.calculate_strip_size(2, &USABLE, false), 1000.0);
    assert_eq!(t.calculate_strip_size(1, &USABLE, true), 500.0);
    assert_eq!(t.calculate_strip_size(5, &USABLE, false), 0.0);

    // one strip with fullscreen_on_one spans the whole primary axis
    let t = tape(ScrollDirection::Right, &[0.5]);
    assert_eq!(t.calculate_max_extent(&USABLE, true), 1000.0);
    assert_eq!(t.calculate_strip_size(0, &USABLE, true), 1000.0);
    assert_eq!(t.calculate_max_extent(&USABLE, false), 500.0);

    // vertical: the primary axis is the height
    let t = tape(ScrollDirection::Down, &[0.5, 1.0]);
    assert_eq!(t.calculate_max_extent(&USABLE, false), 750.0);
    assert_eq!(t.calculate_strip_start(1, &USABLE, false), 250.0);
    assert_eq!(t.calculate_strip_size(1, &USABLE, false), 500.0);
}

#[test]
fn strip_boxes_in_every_direction() {
    let _o = Options::new(&[]);
    let off = Vector2D::new(10.0, 20.0);

    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
    t.set_offset(300.0);
    assert_eq!(
        t.calculate_strip_box(1, &USABLE, &off, false),
        CBox::new(210.0, 20.0, 500.0, 500.0)
    );
    assert_eq!(
        t.calculate_strip_box(0, &USABLE, &off, false),
        CBox::new(-290.0, 20.0, 500.0, 500.0)
    );
    assert_eq!(
        t.calculate_strip_box(3, &USABLE, &off, false),
        CBox::default()
    );

    t.set_direction(ScrollDirection::Left);
    // flipped: 1000 - 500 - 500 + 300
    assert_eq!(
        t.calculate_strip_box(1, &USABLE, &off, false),
        CBox::new(310.0, 20.0, 500.0, 500.0)
    );
    // flipped: 1000 - 0 - 500 + 300
    assert_eq!(
        t.calculate_strip_box(0, &USABLE, &off, false),
        CBox::new(810.0, 20.0, 500.0, 500.0)
    );

    t.set_direction(ScrollDirection::Down);
    t.set_offset(100.0);
    // strips are 250 high (0.5 of 500); the secondary axis is the full width
    assert_eq!(
        t.calculate_strip_box(1, &USABLE, &off, false),
        CBox::new(10.0, 170.0, 1000.0, 250.0)
    );

    t.set_direction(ScrollDirection::Up);
    // flipped: 500 - 250 - 250 + 100
    assert_eq!(
        t.calculate_strip_box(1, &USABLE, &off, false),
        CBox::new(10.0, 120.0, 1000.0, 250.0)
    );
}

#[test]
fn target_boxes() {
    let _o = Options::new(&[]);
    let off = Vector2D::new(10.0, 20.0);

    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
    t.set_offset(300.0);
    t.with_strip_mut(1, |s| s.target_sizes = vec![0.25, 0.75]);
    assert_eq!(
        t.calculate_target_box(1, 0, &USABLE, &off, false),
        CBox::new(210.0, 20.0, 500.0, 125.0)
    );
    assert_eq!(
        t.calculate_target_box(1, 1, &USABLE, &off, false),
        CBox::new(210.0, 145.0, 500.0, 375.0)
    );
    // no such target or strip
    assert_eq!(
        t.calculate_target_box(1, 2, &USABLE, &off, false),
        CBox::default()
    );
    assert_eq!(
        t.calculate_target_box(0, 0, &USABLE, &off, false),
        CBox::default()
    );
    assert_eq!(
        t.calculate_target_box(9, 0, &USABLE, &off, false),
        CBox::default()
    );

    t.set_direction(ScrollDirection::Down);
    t.set_offset(100.0);
    t.with_strip_mut(1, |s| s.target_sizes = vec![0.5, 0.5]);
    assert_eq!(
        t.calculate_target_box(1, 1, &USABLE, &off, false),
        CBox::new(510.0, 170.0, 500.0, 250.0)
    );
    assert_eq!(
        t.calculate_target_box(1, 0, &USABLE, &off, false),
        CBox::new(10.0, 170.0, 500.0, 250.0)
    );
}

#[test]
fn camera_centers_content_that_fits() {
    let _o = Options::new(&[]);

    let t = tape(ScrollDirection::Right, &[0.5]);
    assert_eq!(t.calculate_camera_offset(&USABLE, false), -250.0);
    assert_eq!(t.get_offset(), -250.0);
    // the strip box is centered on the usable area
    assert_eq!(
        t.calculate_strip_box(0, &USABLE, &Vector2D::default(), false),
        CBox::new(250.0, 0.0, 500.0, 500.0)
    );

    // with fullscreen_on_one the single strip fills the primary axis: no centering
    let t = tape(ScrollDirection::Right, &[0.5]);
    assert_eq!(t.calculate_camera_offset(&USABLE, true), 0.0);
    assert_eq!(
        t.calculate_strip_box(0, &USABLE, &Vector2D::default(), true),
        CBox::new(0.0, 0.0, 1000.0, 500.0)
    );

    // std::round, half away from zero: (333.0000043 - 1000) / 2 = -333.4999...
    let t = tape(ScrollDirection::Right, &[0.333]);
    assert_eq!(t.calculate_camera_offset(&USABLE, false), -333.0);
}

#[test]
fn camera_resets_negative_offset_unless_centering() {
    // focus_fit_method 1 (fit, the default): a negative offset is reset once the content overflows
    {
        let _o = Options::new(&[]);
        let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
        t.set_offset(-100.0);
        assert_eq!(t.calculate_camera_offset(&USABLE, false), 0.0);
    }

    // focus_fit_method 0 (center): kept
    {
        let _o = Options::new(&[("scrolling:focus_fit_method", ConfigData::Int(0))]);
        let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
        t.set_offset(-100.0);
        assert_eq!(t.calculate_camera_offset(&USABLE, false), -100.0);
    }

    // a positive offset is kept either way
    let _o = Options::new(&[]);
    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
    t.set_offset(123.0);
    assert_eq!(t.calculate_camera_offset(&USABLE, false), 123.0);
}

#[test]
fn camera_translation() {
    let _o = Options::new(&[]);

    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
    t.set_offset(300.0);
    assert_eq!(
        t.get_camera_translation(&USABLE, false),
        Vector2D::new(-300.0, 0.0)
    );

    t.set_direction(ScrollDirection::Left);
    assert_eq!(
        t.get_camera_translation(&USABLE, false),
        Vector2D::new(300.0, 0.0)
    );

    t.set_direction(ScrollDirection::Down);
    assert_eq!(
        t.get_camera_translation(&USABLE, false),
        Vector2D::new(0.0, -300.0)
    );

    t.set_direction(ScrollDirection::Up);
    assert_eq!(
        t.get_camera_translation(&USABLE, false),
        Vector2D::new(0.0, 300.0)
    );
}

#[test]
fn center_and_fit_strips() {
    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);

    t.center_strip(1, &USABLE, false);
    assert_eq!(t.get_offset(), 250.0);

    // out of range: unchanged
    t.center_strip(3, &USABLE, false);
    assert_eq!(t.get_offset(), 250.0);

    t.set_offset(0.0);
    // lo = 1000 - 1000 + 500, hi = 1000
    t.fit_strip(2, &USABLE, false);
    assert_eq!(t.get_offset(), 500.0);
    // already visible: unchanged
    t.fit_strip(1, &USABLE, false);
    assert_eq!(t.get_offset(), 500.0);
    // lo = -500, hi = 0
    t.fit_strip(0, &USABLE, false);
    assert_eq!(t.get_offset(), 0.0);
    t.fit_strip(7, &USABLE, false);
    assert_eq!(t.get_offset(), 0.0);

    // a strip wider than the viewport is centered instead
    let t = tape(ScrollDirection::Right, &[2.0]);
    t.fit_strip(0, &USABLE, false);
    assert_eq!(t.get_offset(), 500.0);
}

#[test]
fn strip_visibility() {
    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
    t.set_offset(250.0);

    assert!(t.is_strip_visible(0, &USABLE, false, false));
    assert!(!t.is_strip_visible(0, &USABLE, false, true));
    assert!(t.is_strip_visible(1, &USABLE, false, true));
    assert!(t.is_strip_visible(2, &USABLE, false, false));
    assert!(!t.is_strip_visible(2, &USABLE, false, true));
    assert!(!t.is_strip_visible(3, &USABLE, false, false));

    t.set_offset(1500.0);
    assert!(!t.is_strip_visible(2, &USABLE, false, false));
}

#[test]
fn strip_at_center() {
    let t = ScrollTapeController::default();
    assert_eq!(t.get_strip_at_center(&USABLE, false), 0);

    let t = tape(ScrollDirection::Right, &[0.5, 0.5, 0.5]);
    // view center 500: the first strip ends at 500 >= 498
    assert_eq!(t.get_strip_at_center(&USABLE, false), 0);
    t.set_offset(250.0);
    assert_eq!(t.get_strip_at_center(&USABLE, false), 1);
    t.set_offset(5000.0);
    assert_eq!(t.get_strip_at_center(&USABLE, false), 2);
}
