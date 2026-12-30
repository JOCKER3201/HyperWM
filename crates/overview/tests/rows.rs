// HyperWM: tests of the rows (docs/OVERVIEW.md sections 13.1 item 2, 13.2 items 8 and 9):
// the middle row centred, the rows above and below smaller, dimmed and partly visible, the add-desk row below index 0,
// the band, the drag step, Clear all at the work area's top-right and the dimming. Expected values come from section
// 13.2 and from arithmetic worked out by hand (the derivations stand next to the numbers), never from running the code
// under test. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14.

mod qt_numbers;

use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::rows::{self, RowPlace};
use qt_numbers::assert_fuzzy;

const VIEW: Size = Size::new(1920.0, 1080.0);

// In 1920 × 1080 at one pixel per dp: the covers' box is 0.55 × 1080 = 594 high, from y 243 to 837 (centred); the
// label room is 48 and the gap 24. The band: from the left outer edge of the fourth side cover,
// 960 − (0.25 + 4·0.06)·1920 = 19.2, 1881.6 wide; from 243 − 48 = 195, 594 + 48 = 642 high. The distance between the
// middle row's centre and a neighbour's: 297·(1 + 0.6) + 48 + 24 = 547.2.
const BAND: Rect = Rect::new(19.2, 195.0, 1881.6, 642.0);
const STEP: f64 = 547.2;

/// The row's covers' box in the view: the box (row-local, centred) through the row's transform.
fn box_in_view(place: &RowPlace) -> Rect {
    place
        .transform
        .map_rect(Rect::new(0.0, 243.0, 1920.0, 594.0))
}

#[track_caller]
fn assert_rect(actual: Rect, expected: Rect, delta: f64) {
    assert_fuzzy(actual.x, expected.x, delta);
    assert_fuzzy(actual.y, expected.y, delta);
    assert_fuzzy(actual.width, expected.width, delta);
    assert_fuzzy(actual.height, expected.height, delta);
}

#[test]
fn the_middle_row_is_centred_at_scale_one_and_not_dimmed() {
    let place = rows::row_place(0.0, VIEW, 1.0);
    assert_eq!(place.offset, 0.0);
    assert_eq!((place.scale, place.dim), (1.0, 0.0));
    assert!(place.visible);
    assert!(place.transform.is_affine());
    assert_eq!(
        place.transform.map(Point::new(123.0, 456.0)),
        Point::new(123.0, 456.0)
    );
    assert_rect(place.band, BAND, 1e-9);
    // The covers' box is centred vertically: 243 above it and 1080 − 837 = 243 below.
    let covers = box_in_view(&place);
    assert_fuzzy(covers.y, 243.0, 1e-9);
    assert_fuzzy(1080.0 - (covers.y + covers.height), 243.0, 1e-9);
}

#[test]
fn the_band_is_row_local_and_scales_its_label_room_with_dp() {
    // At two pixels per dp the label room is 96: the band starts at 243 − 96 = 147 and is 690 high.
    let place = rows::row_place(0.0, VIEW, 2.0);
    assert_rect(place.band, Rect::new(19.2, 147.0, 1881.6, 690.0), 1e-9);
    // The band does not depend on the offset: it is row-local.
    assert_eq!(rows::row_place(1.0, VIEW, 2.0).band, place.band);
    assert_eq!(rows::row_place(-2.5, VIEW, 2.0).band, place.band);
}

#[test]
fn the_rows_above_and_below_are_smaller_dimmed_and_partly_visible() {
    // The row above (offset 1): scale 0.6, dim 0.5, its centre 547.2 above 540, at −7.2. Its covers' box is
    // 0.6·594 = 356.4 high: from −7.2 − 178.2 = −185.4 to 171 = 243 − 48 − 24 (the gap above the middle row's band):
    // 171 of its 356.4 show.
    let above = rows::row_place(1.0, VIEW, 1.0);
    assert_eq!(above.offset, 1.0);
    assert_fuzzy(above.scale, 0.6, 1e-12);
    assert_fuzzy(above.dim, 0.5, 1e-12);
    assert!(above.visible);
    assert_eq!(above.transform.uniform_scale(), Some(above.scale));
    assert_rect(
        box_in_view(&above),
        Rect::new(960.0 - 0.6 * 960.0, -185.4, 0.6 * 1920.0, 356.4),
        1e-9,
    );
    // Its band: x 960 + 0.6·(19.2 − 960) = 395.52, y −7.2 + 0.6·(195 − 540) = −214.2, 0.6 × (1881.6 × 642).
    assert_rect(
        above.transform.map_rect(above.band),
        Rect::new(395.52, -214.2, 1128.96, 385.2),
        1e-9,
    );

    // The row below (offset −1): its centre at 540 + 547.2 = 1087.2, its box from 909 to 1265.4 (171 show), its label
    // room 0.6·48 = 28.8 above that: the band starts at 880.2, 43.2 below the middle row's box (24 + 0.4·48).
    let below = rows::row_place(-1.0, VIEW, 1.0);
    assert_fuzzy(below.scale, 0.6, 1e-12);
    assert_fuzzy(below.dim, 0.5, 1e-12);
    assert!(below.visible);
    assert_rect(
        box_in_view(&below),
        Rect::new(384.0, 909.0, 1152.0, 356.4),
        1e-9,
    );
    assert_fuzzy(below.transform.map_rect(below.band).y, 880.2, 1e-9);
}

#[test]
fn rows_two_away_are_out_of_view() {
    // Offset 2: a neighbour's height further, 0.6·(594 + 48 + 24) = 399.6: the centre at 540 − 946.8 = −406.8, the box's
    // bottom at −406.8 + 178.2 = −228.6. Offset −2: the centre at 1486.8, the band's top at 1486.8 − 178.2 − 28.8 =
    // 1279.8.
    let above = rows::row_place(2.0, VIEW, 1.0);
    assert_fuzzy(above.scale, 0.6, 1e-12);
    assert_fuzzy(above.dim, 0.5, 1e-12);
    assert_fuzzy(
        box_in_view(&above).y + box_in_view(&above).height,
        -228.6,
        1e-9,
    );
    assert!(!above.visible);
    let below = rows::row_place(-2.0, VIEW, 1.0);
    assert_fuzzy(below.transform.map_rect(below.band).y, 1279.8, 1e-9);
    assert!(!below.visible);
    // Rows further away stay out, and an empty view shows none.
    assert!(!rows::row_place(5.0, VIEW, 1.0).visible);
    assert!(!rows::row_place(-5.0, VIEW, 1.0).visible);
    assert!(!rows::row_place(0.0, Size::new(0.0, 0.0), 1.0).visible);
}

#[test]
fn the_add_desk_row_index_minus_one_stands_below_index_zero() {
    // With the rows' scroll at 0, index −1 has offset −1 (below the middle row) and index 1 offset 1 (above).
    let scroll = 0.0;
    let add_desk = rows::row_place(-1.0 - scroll, VIEW, 1.0);
    let middle = rows::row_place(0.0 - scroll, VIEW, 1.0);
    let above = rows::row_place(1.0 - scroll, VIEW, 1.0);
    let centre_y = |place: &RowPlace| place.transform.map(Point::new(960.0, 540.0)).y;
    assert!(centre_y(&add_desk) > centre_y(&middle));
    assert!(centre_y(&above) < centre_y(&middle));
    assert_fuzzy(centre_y(&add_desk) - centre_y(&middle), STEP, 1e-9);
}

#[test]
fn the_place_is_continuous_in_the_offset_and_rows_never_overlap() {
    let epsilon = 1e-9;
    for at in [-2.0, -1.0, 0.0, 1.0, 2.0] {
        let before = rows::row_place(at - epsilon, VIEW, 1.0);
        let after = rows::row_place(at + epsilon, VIEW, 1.0);
        for (a, b) in before
            .transform
            .m
            .iter()
            .flatten()
            .zip(after.transform.m.iter().flatten())
        {
            assert_fuzzy(*a, *b, 1e-5);
        }
        assert_fuzzy(before.dim, after.dim, 1e-6);
        assert_fuzzy(before.scale, after.scale, 1e-6);
    }
    // Half way: scale 1 − 0.4·0.5 = 0.8, dim 0.25, the centre 0.5·547.2 = 273.6 above the middle.
    let half = rows::row_place(0.5, VIEW, 1.0);
    assert_fuzzy(half.scale, 0.8, 1e-12);
    assert_fuzzy(half.dim, 0.25, 1e-12);
    assert_fuzzy(
        half.transform.map(Point::new(960.0, 540.0)).y,
        540.0 - 273.6,
        1e-9,
    );
    // Two neighbouring rows, at o and o − 1, keep at least the gap between the upper one's covers and the lower one's
    // band while they scroll: their scales add up to 1.6 for o in [0, 1], so the room between them is
    // 547.2 − 0.8·594 − s(o − 1)·48 = 24 + (1 − s(o − 1))·48 ≥ 24.
    for i in 0..=20 {
        let o = i as f64 / 20.0;
        let upper = rows::row_place(o, VIEW, 1.0);
        let lower = rows::row_place(o - 1.0, VIEW, 1.0);
        let upper_bottom = {
            let covers = box_in_view(&upper);
            covers.y + covers.height
        };
        let lower_top = lower.transform.map_rect(lower.band).y;
        let expected = 24.0 + (1.0 - lower.scale) * 48.0;
        assert_fuzzy(lower_top - upper_bottom, expected, 1e-9);
        assert!(lower_top - upper_bottom >= 24.0 - 1e-9, "{o}");
    }
}

#[test]
fn a_drag_of_the_distance_between_two_rows_moves_them_by_one() {
    assert_fuzzy(rows::row_step(VIEW, 1.0), STEP, 1e-9);
    // At two pixels per dp: 475.2 + 2·72 = 619.2.
    assert_fuzzy(rows::row_step(VIEW, 2.0), 619.2, 1e-9);
    // An empty view still steps by one pixel.
    assert_eq!(rows::row_step(Size::new(0.0, 0.0), 0.0), 1.0);
}

#[test]
fn clear_all_stands_at_the_work_area_s_top_right_corner() {
    // 12 dp from the top and the right: 1920 − 12 − 120 = 1788.
    assert_eq!(
        rows::clear_all_rect(VIEW, Size::new(120.0, 40.0), 1.0),
        Rect::new(1788.0, 12.0, 120.0, 40.0)
    );
    // At two pixels per dp the margin is 24: 1920 − 24 − 120 = 1776.
    assert_eq!(
        rows::clear_all_rect(VIEW, Size::new(120.0, 40.0), 2.0),
        Rect::new(1776.0, 24.0, 120.0, 40.0)
    );
    assert_eq!(rows::CLEAR_ALL_MARGIN_DP, 12.0);
}

#[test]
fn the_dimming_comes_in_with_the_progress_to_40_percent() {
    assert_eq!(rows::DIM_OPACITY, 0.4);
    assert_eq!(rows::dimming(0.0), 0.0);
    assert_fuzzy(rows::dimming(0.5), 0.2, 1e-12);
    assert_eq!(rows::dimming(1.0), 0.4);
    // Past the overview point it stays; below the desk it is gone; a progress that is not a number dims nothing.
    assert_eq!(rows::dimming(1.4), 0.4);
    assert_eq!(rows::dimming(-0.3), 0.0);
    assert_eq!(rows::dimming(f64::NAN), 0.0);
}

#[test]
fn the_row_constants() {
    assert_eq!(rows::NEIGHBOUR_SCALE, 0.6);
    assert_eq!(rows::NEIGHBOUR_DIM, 0.5);
    assert_eq!(rows::LABEL_ROOM_DP, 48.0);
    assert_eq!(rows::ROW_GAP_DP, 24.0);
}
