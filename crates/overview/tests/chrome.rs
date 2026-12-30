// HyperWM: tests of the chrome's geometry (scene::chrome): the decorations and Clear all's size against
// hyper-shell's bindings (crates/hyper-shell/src/recents/recents_window.rs at commit fd0c645: `decorations`,
// `clear_all_size`) and HyperTK's anchors (`centre_of`). Part of hyperwm-overview, Apache-2.0: see
// LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14. The carousel's chrome tests (the tiles'
// corner radius, the add-desk buttons, the dismiss and close buttons' hit areas, the tiles' order and chrome) are
// removed with it (section 14); the chrome of section 13 (the chips and buttons with the shell's sizes from
// crates/hyper-shell/src/recents/desk_tile.rs, the window menu, Clear all's place) gets its tests here, every expected
// value worked out in the comments.

mod support;

use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::overview::{MenuEntry, MenuLevel, Overview};
use hyperwm_overview::profile::Profile;
use hyperwm_overview::scene::Transform;
use hyperwm_overview::scene::chrome::{
    CLEAR_ALL_LABEL, EMPTY_TEXT, MOVE_TO_DESKTOP_LABEL, NEW_DESKTOP_LABEL, RowRef, button_hit_area,
    centred, chip_height, chip_hit_area, chip_text_width, chip_width, clear_all_size, decorations,
    menu_label,
};

use support::fixed;

fn profile() -> Profile {
    Profile {
        screen: Size::new(1280.0, 720.0),
        scale: 1.0,
        px_per_dp: 1.0,
        work_area: Rect::new(40.0, 20.0, 1200.0, 680.0),
        frame_radius: 10.0,
        touch_first: false,
    }
}

#[test]
fn decorations_come_in_over_the_second_half_of_the_progress() {
    assert_eq!(decorations(0.0), 0.0);
    assert_eq!(decorations(0.5), 0.0);
    assert_eq!(decorations(0.75), 0.5);
    assert_eq!(decorations(1.0), 1.0);
    assert_eq!(decorations(1.2), 1.0);
    assert_eq!(decorations(-0.3), 0.0);
}

#[test]
fn clear_all_is_its_label_and_48_dp_wide_and_48_or_40_dp_high() {
    assert_eq!(CLEAR_ALL_LABEL, "Clear all");
    assert_eq!(EMPTY_TEXT, "No recent items");
    // The fixed advance: 9 characters × 0.5 × round(dp×14).
    let p = profile();
    assert_eq!(
        clear_all_size(&support::FixedText, &p),
        Size::new(63.0 + 48.0, 40.0)
    );
    let touch = Profile {
        touch_first: true,
        ..p
    };
    assert_eq!(
        clear_all_size(&support::FixedText, &touch),
        Size::new(63.0 + 48.0, 48.0)
    );
    // 1.3 px per dp: pixel size round(18.2) = 18, dp×48 = 62.4, dp×40 = 52.
    let dense = Profile {
        px_per_dp: 1.3,
        ..p
    };
    let size = clear_all_size(&support::FixedText, &dense);
    assert!((size.width - (81.0 + 62.4)).abs() < 1e-9);
    assert!((size.height - 52.0).abs() < 1e-9);
}

#[test]
fn anchors_centre_as_qt_aligns_them() {
    // HyperTK's observed Qt values (anchors.alignWhenCentered).
    assert_eq!(centred(48.0, 31.0), 8.0);
    assert_eq!(centred(48.0, 30.0), 9.0);
    assert_eq!(centred(56.0, 35.0), 10.0);
    assert_eq!(centred(57.0, 35.0), 11.0);
    assert_eq!(centred(57.0, 34.0), 12.0);
    assert_eq!(centred(10.4, 3.2), 3.0);
    assert_eq!(centred(11.0, 3.6), 4.0);
}

#[test]
fn chips_are_as_wide_as_the_shell_s_chip_with_its_widest_label() {
    let p = profile();
    // 24 dp icon + 8 dp + 86 dp of label + 20 dp = 138 dp, at most the room.
    assert_eq!(chip_width(1000.0, &p), 138.0);
    assert_eq!(chip_width(100.0, &p), 100.0);
    assert_eq!(chip_width(-5.0, &p), 0.0);
    assert_eq!(chip_height(&p), 36.0);
    // As high as every X button, touch first too (its larger target is the hit area's job).
    assert_eq!(
        chip_height(&Profile {
            touch_first: true,
            ..p
        }),
        36.0
    );
    // The label from 40 dp to 12 dp before the end, at most 86 dp: 138 − 52 = 86; 100 − 52 = 48.
    assert_eq!(chip_text_width(138.0, &p), 86.0);
    assert_eq!(chip_text_width(100.0, &p), 48.0);
    assert_eq!(chip_text_width(30.0, &p), 0.0);
    // At 2 px per dp everything doubles (whole pixels at scale 1).
    let dense = Profile {
        px_per_dp: 2.0,
        ..p
    };
    assert_eq!(chip_width(1000.0, &dense), 276.0);
    assert_eq!(chip_height(&dense), 72.0);
}

#[test]
fn buttons_take_presses_4_dp_beyond_their_circle_or_up_to_48_dp_touch_first() {
    let p = profile();
    let button = Rect::new(100.0, 50.0, 24.0, 24.0);
    assert_eq!(
        button_hit_area(button, &p),
        Rect::new(96.0, 46.0, 32.0, 32.0)
    );
    // Touch first: (48 − 24) / 2 = 12 dp beyond, a 48 dp target.
    let touch = Profile {
        touch_first: true,
        ..p
    };
    assert_eq!(
        button_hit_area(button, &touch),
        Rect::new(88.0, 38.0, 48.0, 48.0)
    );
}

#[test]
fn chips_take_presses_6_dp_beyond_their_rect_touch_first_only() {
    let p = profile();
    let chip = Rect::new(100.0, 50.0, 138.0, 36.0);
    // A pointer hits the chip's own rect.
    assert_eq!(chip_hit_area(chip, &p), chip);
    // Touch first: (48 − 36) / 2 = 6 dp beyond on every side, a 48 dp high target.
    let touch = Profile {
        touch_first: true,
        ..p
    };
    assert_eq!(
        chip_hit_area(chip, &touch),
        Rect::new(94.0, 44.0, 150.0, 48.0)
    );
}

#[test]
fn the_menu_s_labels_are_its_entries_names() {
    assert_eq!(MOVE_TO_DESKTOP_LABEL, "Move to desktop");
    assert_eq!(NEW_DESKTOP_LABEL, "New desktop");
    assert_eq!(menu_label(&MenuEntry::MoveToDesktop), "Move to desktop");
    assert_eq!(menu_label(&MenuEntry::NewDesktop), "New desktop");
    assert_eq!(
        menu_label(&MenuEntry::Desk {
            key: "workspace:3".to_owned(),
            label: "Desktop 3".to_owned()
        }),
        "Desktop 3"
    );
}

/// One desk "workspace:1" with window `a` (its face `face`, under `transform`) in the middle row (band (100, 50, 1000,
/// 450)), selected; desk "workspace:2" empty above it.
fn overview(face: Size, transform: Transform) -> Overview {
    let desk = fixed::desk("workspace:1", 1, vec![fixed::window("a", 1, 800.0, 400.0)]);
    let band = Rect::new(100.0, 50.0, 1000.0, 450.0);
    let middle = fixed::row(
        0,
        desk,
        vec![fixed::cover("a", 0, face, transform)],
        0.0,
        fixed::place(0.0, Transform::IDENTITY, 0.0, band),
    );
    let above = fixed::row(
        1,
        fixed::desk("workspace:2", 2, Vec::new()),
        Vec::new(),
        0.0,
        fixed::place(1.0, Transform::scale(0.5, 0.5), 0.5, band),
    );
    let mut overview = fixed::overview(vec![middle, above], 0, "a");
    overview.clear_all_size = clear_all_size(&support::FixedText, &overview.profile);
    overview
}

#[test]
fn the_selected_cover_has_its_chip_at_the_top_left_and_its_close_button_at_the_top_right() {
    let overview = overview(Size::new(400.0, 200.0), Transform::translate(405.0, 245.0));
    let chrome = overview
        .cover_chrome()
        .expect("the selected cover's chrome");
    assert_eq!(chrome.row, 0);
    assert_eq!(chrome.address, "a");
    assert_eq!(chrome.transform, Transform::translate(405.0, 245.0));
    // The chip 8 dp from the corner, 138 dp wide (its room 340 − 16 = 324), 36 dp high.
    assert_eq!(chrome.chip, Rect::new(8.0, 8.0, 138.0, 36.0));
    // The close button, 36 dp, 8 dp from the right edge: 400 − 36 − 8 = 356; centred on the 36 dp chip it is at
    // 8 + centred(36, 36) = 8, level with the chip.
    assert_eq!(chrome.close, Rect::new(356.0, 8.0, 36.0, 36.0));
    // Touch first: the chip is still 36 dp high, so nothing moves.
    let mut touch = overview.clone();
    touch.profile.touch_first = true;
    let chrome = touch.cover_chrome().expect("the selected cover's chrome");
    assert_eq!(chrome.chip, Rect::new(8.0, 8.0, 138.0, 36.0));
    assert_eq!(chrome.close, Rect::new(356.0, 8.0, 36.0, 36.0));
}

#[test]
fn a_narrow_face_keeps_its_close_button_but_no_chip() {
    // Face 90 wide: the close button at 90 − 44 = 46, the chip's room 46 − 16 = 30 ≤ 40 dp: no chip.
    let narrow = overview(Size::new(90.0, 200.0), Transform::IDENTITY);
    let chrome = narrow.cover_chrome().expect("the selected cover's chrome");
    assert_eq!(chrome.chip, Rect::default());
    assert_eq!(chrome.close, Rect::new(46.0, 8.0, 36.0, 36.0));
    // Face 120 wide: the close button at 120 − 44 = 76, the room 76 − 16 = 60 > 40: a chip 60 dp wide.
    let small = overview(Size::new(120.0, 200.0), Transform::IDENTITY);
    assert_eq!(
        small
            .cover_chrome()
            .expect("the selected cover's chrome")
            .chip,
        Rect::new(8.0, 8.0, 60.0, 36.0)
    );
}

#[test]
fn no_cover_chrome_without_a_selected_cover_that_shows() {
    let mut overview = overview(Size::new(400.0, 200.0), Transform::IDENTITY);
    overview.rows[0].covers[0].visible = false;
    assert!(overview.cover_chrome().is_none());
    overview.rows[0].covers[0].visible = true;
    overview.rows[0].committed = true;
    assert!(overview.cover_chrome().is_none());
    overview.rows[0].committed = false;
    overview.rows[0].place.visible = false;
    assert!(overview.cover_chrome().is_none());
    overview.rows[0].place.visible = true;
    // The empty row above selected: no cover.
    overview.selection.row = "workspace:2".to_owned();
    assert!(overview.cover_chrome().is_none());
}

#[test]
fn a_row_s_chip_and_dismiss_button_stand_at_its_band_s_top_left() {
    let overview = overview(Size::new(400.0, 200.0), Transform::IDENTITY);
    let chrome = overview.row_chrome(0).expect("row 0");
    assert_eq!(chrome.index, 0);
    assert_eq!(chrome.transform, Transform::IDENTITY);
    assert_eq!(chrome.opacity, 1.0);
    // The chip at (100, 50), 138 dp wide, 36 dp high; the dismiss button, 36 dp like every X button, 8 dp after it,
    // level with it (the chip is as high as the button).
    assert_eq!(chrome.chip, Rect::new(100.0, 50.0, 138.0, 36.0));
    assert_eq!(chrome.dismiss, Rect::new(246.0, 50.0, 36.0, 36.0));
    assert!(chrome.dismiss_enabled);
    // The row above: its transform, lowered by its dim.
    let above = overview.row_chrome(1).expect("row 1");
    assert_eq!(above.transform, Transform::scale(0.5, 0.5));
    assert_eq!(above.opacity, 0.5);
    assert!(above.dismiss_enabled);
    // No such row, and no chrome for the add-desk row (it is no desk).
    assert!(overview.row_chrome(2).is_none());
    assert!(overview.row_chrome(-1).is_none());
    // Taps only while Open with the chrome more than half in.
    let mut closing = overview.clone();
    closing.chrome = 0.5;
    assert!(!closing.row_chrome(0).expect("row 0").dismiss_enabled);
    closing.chrome = 1.0;
    closing.phase = hyperwm_overview::overview::Phase::Closing;
    assert!(!closing.row_chrome(0).expect("row 0").dismiss_enabled);
    // A row sliding out fades with its dismiss offset: 1 + dismiss / (width / 0.975), here half way.
    let mut leaving = overview.clone();
    leaving.rows[1].committed = true;
    leaving.rows[1]
        .dismiss_spring
        .jump(Some(-1210.0 / 0.975 / 2.0));
    let chrome = leaving.row_chrome(1).expect("row 1");
    assert!((chrome.opacity - 0.25).abs() < 1e-12);
    assert!(!chrome.dismiss_enabled);
}

#[test]
fn rows_are_ordered_back_to_front_with_the_add_desk_row_among_them() {
    let mut overview = overview(Size::new(400.0, 200.0), Transform::IDENTITY);
    assert_eq!(
        overview.row_draw_order(),
        vec![RowRef::Desk(1), RowRef::Desk(0)]
    );
    // With the add-desk row (index −1, one row below the middle at the rows' scroll 0, as the machine keeps it): it
    // and the row above are equally far; the row above comes first (the rows' order), the middle row last.
    overview.right_desk_id = 3;
    let below = hyperwm_overview::rows::row_place(-1.0, Size::new(1210.0, 689.0), 1.0);
    assert!(below.visible);
    overview.add_row = Some(below);
    assert_eq!(
        overview.row_draw_order(),
        vec![RowRef::Desk(1), RowRef::Add, RowRef::Desk(0)]
    );
    let place = overview.add_row_place().expect("the add-desk row");
    assert_eq!(place.offset, -1.0);
    // A row out of the view is left out.
    overview.rows[1].place.visible = false;
    assert_eq!(
        overview.row_draw_order(),
        vec![RowRef::Add, RowRef::Desk(0)]
    );
    // Without desks or without a number for a new desk there is no add-desk row.
    overview.right_desk_id = 0;
    assert!(overview.add_row_place().is_none());
    overview.right_desk_id = 3;
    overview.desks.clear();
    assert!(overview.add_row_place().is_none());
}

#[test]
fn covers_are_ordered_back_to_front_by_their_offsets() {
    let mut overview = overview(Size::new(400.0, 200.0), Transform::IDENTITY);
    let face = Size::new(400.0, 200.0);
    overview.rows[0].covers = vec![
        fixed::cover("a", 0, face, Transform::IDENTITY),
        fixed::cover("b", 0, face, Transform::IDENTITY),
        fixed::cover("c", 0, face, Transform::IDENTITY),
        fixed::cover("d", 0, face, Transform::IDENTITY),
    ];
    // The scroll at 1: offsets −1, 0, 1, 2: the farthest (3) first, then 0 and 2 (equally far, in their order), the
    // middle (1) last.
    overview.rows[0].scroll.jump(Some(1.0));
    assert_eq!(overview.cover_draw_order(0), vec![3, 0, 2, 1]);
    // Covers that are not visible are left out.
    overview.rows[0].covers[3].visible = false;
    assert_eq!(overview.cover_draw_order(0), vec![0, 2, 1]);
    assert!(overview.cover_draw_order(5).is_empty());
}

#[test]
fn the_menu_hangs_below_the_window_chip_and_stays_inside_the_view() {
    let mut overview = overview(Size::new(400.0, 200.0), Transform::translate(405.0, 245.0));
    overview.menu.address = "a".to_owned();
    overview.menu.row = "workspace:1".to_owned();
    overview.menu.level = MenuLevel::Main;
    overview.menu.slide = 1.0;
    // The chip's bottom-left (8, 44) in the view: (413, 289); 4 dp below it; 224 dp wide; 8 + 3 × 40 + 8 = 136 high.
    let menu = overview.menu_chrome().expect("the menu");
    assert_eq!(menu.panel, Rect::new(413.0, 293.0, 224.0, 136.0));
    assert_eq!(
        menu.entries,
        vec![
            (
                MenuEntry::MoveToDesktop,
                Rect::new(413.0, 301.0, 224.0, 40.0)
            ),
            (MenuEntry::Fullscreen, Rect::new(413.0, 341.0, 224.0, 40.0)),
            (MenuEntry::Kill, Rect::new(413.0, 381.0, 224.0, 40.0)),
        ]
    );
    // The desks' list: the other desk, its label; then two entries 40 dp apart.
    overview.menu.level = MenuLevel::Desks;
    overview.right_desk_id = 3;
    let menu = overview.menu_chrome().expect("the menu");
    assert_eq!(menu.panel, Rect::new(413.0, 293.0, 224.0, 96.0));
    assert_eq!(
        menu.entries,
        vec![
            (
                MenuEntry::Desk {
                    key: "workspace:2".to_owned(),
                    label: "Desktop 2".to_owned()
                },
                Rect::new(413.0, 301.0, 224.0, 40.0)
            ),
            (MenuEntry::NewDesktop, Rect::new(413.0, 341.0, 224.0, 40.0)),
        ]
    );
    // Touch first: 48 dp entries.
    overview.profile.touch_first = true;
    let menu = overview.menu_chrome().expect("the menu");
    // The chip is 36 dp high then, as before: its bottom at 245 + 8 + 36 = 289, the panel 4 dp below at 293,
    // 8 + 2 × 48 + 8 = 112 high.
    assert_eq!(menu.panel, Rect::new(413.0, 293.0, 224.0, 112.0));
    overview.profile.touch_first = false;
    // Near the view's right and bottom edges it is pushed back inside: the cover at (1100, 640) puts the chip's corner
    // at (1108, 684); the panel moves to 1210 − 224 = 986 across and 689 − 96 = 593 down.
    overview.rows[0].covers[0].transform = Transform::translate(1100.0, 640.0);
    let menu = overview.menu_chrome().expect("the menu");
    assert_eq!(menu.panel, Rect::new(986.0, 593.0, 224.0, 96.0));
    // The slide cuts the panel from the top; the entries keep their places.
    overview.menu.slide = 0.25;
    let menu = overview.menu_chrome().expect("the menu");
    assert_eq!(menu.panel, Rect::new(986.0, 593.0, 224.0, 24.0));
    assert_eq!(menu.entries[1].1, Rect::new(986.0, 641.0, 224.0, 40.0));
    // Slid in, closed, or of a window that is not the selected one: none.
    overview.menu.slide = 0.0;
    assert!(overview.menu_chrome().is_none());
    overview.menu.slide = 1.0;
    overview.menu.address = "b".to_owned();
    assert!(overview.menu_chrome().is_none());
    overview.menu.address = "a".to_owned();
    overview.menu.level = MenuLevel::Closed;
    assert!(overview.menu_chrome().is_none());
}

#[test]
fn clear_all_is_at_the_top_right_and_the_menu_corner_follows_a_turned_chip() {
    let overview = overview(Size::new(400.0, 200.0), Transform::IDENTITY);
    // 12 dp from the top and right edges of the 1210-wide view: (1210 − 12 − 111, 12, 111, 40).
    assert_eq!(
        overview.clear_all_rect(),
        Rect::new(1087.0, 12.0, 111.0, 40.0)
    );
    // Under a perspective the menu's corner is the chip's bottom-left mapped: with W = 0.0004·u + 0.92 (the hit tests'
    // turned cover), (8, 44) goes to (308 / 0.9232, (0.96 + 44 + 176) / 0.9232).
    let mut turned = overview.clone();
    turned.rows[0].covers[0].transform =
        Transform::new([[1.0, 0.0, 300.0], [0.12, 1.0, 176.0], [0.0004, 0.0, 0.92]]);
    turned.menu.address = "a".to_owned();
    turned.menu.row = "workspace:1".to_owned();
    turned.menu.level = MenuLevel::Main;
    turned.menu.slide = 1.0;
    let menu = turned.menu_chrome().expect("the menu");
    let corner = Point::new(308.0 / 0.9232, (0.96 + 44.0 + 176.0) / 0.9232);
    assert!((menu.panel.x - corner.x).abs() < 1e-9);
    assert!((menu.panel.y - (corner.y + 4.0)).abs() < 1e-9);
}
