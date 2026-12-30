// HyperWM: the tests of the chrome's hit areas through the inverse of each item's projective
// transform (Overview::chrome_at, chrome_targets_at, chrome_visible; docs/OVERVIEW.md sections 13.2 items 1 and 8,
// 13.3). The states are set by hand (support::fixed), the transforms are matrices worked out in the comments, and the
// points are computed from those matrices by hand. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt
// and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::geometry::{Rect, Size};
use hyperwm_overview::overview::{MenuEntry, MenuLevel, Overview, Phase};
use hyperwm_overview::scene::Transform;
use hyperwm_overview::scene::chrome::{ChromeTarget, clear_all_size};

use support::fixed;

/// A selected cover turned away on its right (as one that scrolls out to the right side), face 400 × 200, worked out
/// from `covers::pose_transform`'s matrix by hand: the eye in front of (500, 300) at 1500, the pose's centre (500, 300),
/// scale 1, a turn whose sine is 0.6 and cosine 0.8. Then k = 0.6/1500 = 0.0004, c = 0.8, a = c + 500·k = 1,
/// m = [[1, 0, 500 − 200], [300·k, 1, 300 − 100 − 300·k·200], [k, 0, 1 − k·200]]
///   = [[1, 0, 300], [0.12, 1, 176], [0.0004, 0, 0.92]].
/// A face point (u, v) goes to ((u + 300)/W, (0.12·u + v + 176)/W) with W = 0.0004·u + 0.92; the centre (200, 100)
/// stays at (500, 300); the left edge is 200/0.92 high on screen, the right one 200/1.08.
const TURNED: Transform =
    Transform::new([[1.0, 0.0, 300.0], [0.12, 1.0, 176.0], [0.0004, 0.0, 0.92]]);

fn face() -> Size {
    Size::new(400.0, 200.0)
}

/// The image of face point (u, v) under [`TURNED`], by the formula of its comment.
fn turned(u: f64, v: f64) -> (f64, f64) {
    let w = 0.0004 * u + 0.92;
    ((u + 300.0) / w, (0.12 * u + v + 176.0) / w)
}

/// One desk "workspace:1" with windows `a` (800 × 400, the selected one) and `b`, `a`'s cover under `transform`, `b`'s
/// to its left, both visible; its row in the middle with the band (100, 50, 1000, 450) and no transform.
fn turned_overview(transform: Transform) -> Overview {
    let desk = fixed::desk(
        "workspace:1",
        1,
        vec![
            fixed::window("a", 1, 800.0, 400.0),
            fixed::window("b", 1, 800.0, 400.0),
        ],
    );
    let covers = vec![
        fixed::cover("b", 1, face(), Transform::translate(-300.0, 200.0)),
        fixed::cover("a", 0, face(), transform),
    ];
    let place = fixed::place(
        0.0,
        Transform::IDENTITY,
        0.0,
        Rect::new(100.0, 50.0, 1000.0, 450.0),
    );
    let row = fixed::row(0, desk, covers, 1.0, place);
    let mut overview = fixed::overview(vec![row], 0, "a");
    overview.clear_all_size = clear_all_size(&support::FixedText, &overview.profile);
    overview
}

fn close_a() -> ChromeTarget {
    ChromeTarget::CloseWindow {
        row: 0,
        address: "a".to_owned(),
    }
}

fn chip_a() -> ChromeTarget {
    ChromeTarget::WindowChip {
        row: 0,
        address: "a".to_owned(),
    }
}

#[test]
fn the_close_button_of_a_turned_cover_is_hit_through_the_inverse() {
    let overview = turned_overview(TURNED);
    // The close button, face-local: 36 dp at 400 − 36 − 8 = 356 across, 8 down; its hit area 4 dp beyond: x 352 to
    // 396, y 4 to 48. A point on it (376, 26):
    let (x, y) = turned(376.0, 26.0);
    assert_eq!(overview.chrome_at(x, y), Some(close_a()));
    // Within the hit area's corner (353, 5), beyond it (397, 26) and (376, 49).
    let (x, y) = turned(353.0, 5.0);
    assert_eq!(overview.chrome_at(x, y), Some(close_a()));
    let (x, y) = turned(397.0, 26.0);
    assert_eq!(overview.chrome_at(x, y), None);
    let (x, y) = turned(376.0, 49.0);
    assert_eq!(overview.chrome_at(x, y), None);
    // The same point read without the perspective, (376 + 300, 0.12·376 + 26 + 176) = (676, 247.12), is the face point
    // where (u + 300)/(0.0004·u + 0.92) = 676: u = 321.92/0.7296 ≈ 441, beyond the face: no button.
    assert_eq!(overview.chrome_at(676.0, 247.12), None);
}

#[test]
fn the_window_chip_of_a_turned_cover_is_hit_through_the_inverse() {
    let overview = turned_overview(TURNED);
    // The chip, face-local: (8, 8), as wide as the shell's chip with its widest label (24 + 8 + 86 + 20 = 138 dp) in
    // its room (340 − 16 = 324), 36 dp high: x 8 to 146, y 8 to 44.
    let (x, y) = turned(20.0, 20.0);
    assert_eq!(overview.chrome_at(x, y), Some(chip_a()));
    let (x, y) = turned(145.0, 43.0);
    assert_eq!(overview.chrome_at(x, y), Some(chip_a()));
    let (x, y) = turned(147.0, 20.0);
    assert_eq!(overview.chrome_at(x, y), None);
    let (x, y) = turned(20.0, 45.0);
    assert_eq!(overview.chrome_at(x, y), None);
}

#[test]
fn nothing_is_hit_where_the_inverse_mapping_lies_behind_the_eye() {
    // −I is the identity of the projective plane with W = −1: every face point lies behind the eye. An inverse that
    // divided without looking at W would find the close button at (376, 26).
    let behind = Transform::new([[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]);
    let overview = turned_overview(behind);
    assert_eq!(overview.chrome_at(376.0, 26.0), None);
    assert_eq!(overview.chrome_at(20.0, 20.0), None);
    // In front of the eye the same points hit.
    let overview = turned_overview(Transform::IDENTITY);
    assert_eq!(overview.chrome_at(376.0, 26.0), Some(close_a()));
    assert_eq!(overview.chrome_at(20.0, 20.0), Some(chip_a()));
    // A singular transform hits nothing.
    let overview = turned_overview(Transform::scale(0.0, 1.0));
    assert_eq!(overview.chrome_at(0.0, 26.0), None);
}

#[test]
fn side_covers_have_no_buttons() {
    let mut overview = turned_overview(Transform::IDENTITY);
    // b's cover is translated by (−300, 200): its own corner buttons would be at (64, 214) and (−292, 208).
    assert_eq!(overview.chrome_at(64.0 + 12.0, 214.0 + 12.0), None);
    // Selecting b moves the buttons to it.
    overview
        .selection
        .covers
        .insert("workspace:1".to_owned(), "b".to_owned());
    assert_eq!(
        overview.chrome_at(76.0, 226.0),
        Some(ChromeTarget::CloseWindow {
            row: 0,
            address: "b".to_owned()
        })
    );
    assert_eq!(overview.chrome_at(376.0, 26.0), None);
}

#[test]
fn the_selected_cover_s_buttons_take_taps_only_while_open_with_the_chrome_in() {
    let mut overview = turned_overview(Transform::IDENTITY);
    assert!(overview.chrome_visible(&close_a()));
    assert!(overview.chrome_visible(&chip_a()));
    overview.chrome = 0.5;
    assert!(!overview.chrome_visible(&close_a()));
    assert_eq!(overview.chrome_at(376.0, 26.0), None);
    overview.chrome = 1.0;
    overview.phase = Phase::Launching;
    assert!(!overview.chrome_visible(&close_a()));
    assert_eq!(overview.chrome_at(376.0, 26.0), None);
    overview.phase = Phase::Open;
    // Hidden (carried, flying away): no buttons.
    overview.rows[0].covers[1].visible = false;
    assert_eq!(overview.chrome_at(376.0, 26.0), None);
    assert!(!overview.chrome_visible(&close_a()));
    // A target of another window never shows.
    overview.rows[0].covers[1].visible = true;
    assert!(!overview.chrome_visible(&ChromeTarget::CloseWindow {
        row: 0,
        address: "b".to_owned()
    }));
}

#[test]
fn a_row_s_dismiss_button_is_hit_through_the_row_s_transform() {
    // Two rows: desk 0 in the middle as above, desk 1 above it under translate(100, 10) · scale(0.5) with the band
    // (100, 50, 1000, 450).
    let mut overview = turned_overview(Transform::IDENTITY);
    let desk = fixed::desk("workspace:2", 2, Vec::new());
    let above = fixed::place(
        1.0,
        Transform::translate(100.0, 10.0).then(Transform::scale(0.5, 0.5)),
        0.5,
        Rect::new(100.0, 50.0, 1000.0, 450.0),
    );
    overview
        .rows
        .push(fixed::row(1, desk.clone(), Vec::new(), 0.0, above));
    overview.desks.push(desk);
    // Its chip at the band's top-left (100, 50), 138 dp wide; the dismiss button 8 dp after it: (246, 50 + 6), 24 dp;
    // its hit area 4 dp beyond: x 242 to 274, y 52 to 84. Row-local (258, 68) is in the view at
    // (100 + 258·0.5, 10 + 68·0.5) = (229, 44).
    assert_eq!(
        overview.chrome_at(229.0, 44.0),
        Some(ChromeTarget::Dismiss(1))
    );
    // Row-local (240, 68), before the hit area: (220, 44).
    assert_eq!(overview.chrome_at(220.0, 44.0), None);
    // Row-local (273, 83), in its corner: (236.5, 51.5).
    assert_eq!(
        overview.chrome_at(236.5, 51.5),
        Some(ChromeTarget::Dismiss(1))
    );
    // The middle row's own dismiss button, without a transform: (246, 56) to (270, 80).
    assert_eq!(
        overview.chrome_at(258.0, 68.0),
        Some(ChromeTarget::Dismiss(0))
    );
    // A committed row takes nothing.
    overview.rows[1].committed = true;
    assert_eq!(overview.chrome_at(229.0, 44.0), None);
    assert!(!overview.chrome_visible(&ChromeTarget::Dismiss(1)));
    assert!(overview.chrome_visible(&ChromeTarget::Dismiss(0)));
    assert!(!overview.chrome_visible(&ChromeTarget::Dismiss(7)));
    // A row out of view takes nothing.
    overview.rows[0].place.visible = false;
    assert_eq!(overview.chrome_at(258.0, 68.0), None);
}

#[test]
fn clear_all_takes_presses_past_half_its_opacity() {
    let mut overview = turned_overview(Transform::translate(0.0, 300.0));
    // Clear all, (63 + 48) × 40 with the fixed advance, 12 dp from the view's top and right edges: x 1210 − 12 − 111 =
    // 1087 to 1198, y 12 to 52.
    assert_eq!(
        overview.chrome_at(1090.0, 15.0),
        Some(ChromeTarget::ClearAll)
    );
    assert_eq!(
        overview.chrome_at(1197.0, 51.0),
        Some(ChromeTarget::ClearAll)
    );
    assert_eq!(overview.chrome_at(1199.0, 30.0), None);
    assert_eq!(overview.chrome_at(1086.0, 30.0), None);
    overview.chrome = 0.5;
    assert_eq!(overview.chrome_at(1090.0, 15.0), None);
    overview.chrome = 0.6;
    assert_eq!(
        overview.chrome_at(1090.0, 15.0),
        Some(ChromeTarget::ClearAll)
    );
    overview.desks.clear();
    assert!(!overview.chrome_visible(&ChromeTarget::ClearAll));
}

#[test]
fn the_topmost_button_comes_first() {
    // The selected cover moved under Clear all: its close button at (340, 12) of the 400-wide face, under
    // translate(730, 0) at (1070, 12) to (1118, 60), over Clear all (1087 to 1198, 12 to 52).
    let overview = turned_overview(Transform::translate(730.0, 0.0));
    assert_eq!(
        overview.chrome_targets_at(1100.0, 20.0),
        vec![close_a(), ChromeTarget::ClearAll]
    );
    assert_eq!(overview.chrome_at(1100.0, 20.0), Some(close_a()));
}

#[test]
fn the_menu_s_entries_are_hit_inside_its_slide() {
    let mut overview = turned_overview(Transform::translate(455.0, 150.0));
    overview.menu.address = "a".to_owned();
    overview.menu.row = "workspace:1".to_owned();
    overview.menu.level = MenuLevel::Main;
    overview.menu.slide = 1.0;
    // The chip's bottom-left (8, 44) is at (463, 194) in the view; the panel 4 dp below: (463, 198), 224 dp wide, 8 dp
    // above its three entries, each 40 dp high: "Move to desktop" (463, 206) to (687, 246), "Fullscreen" to y 286, "Kill" to
    // y 326, the panel to 198 + 8 + 120 + 8 = 334.
    assert_eq!(
        overview.chrome_at(500.0, 230.0),
        Some(ChromeTarget::Menu(MenuEntry::MoveToDesktop))
    );
    assert_eq!(
        overview.chrome_at(686.0, 245.0),
        Some(ChromeTarget::Menu(MenuEntry::MoveToDesktop))
    );
    assert_eq!(
        overview.chrome_at(500.0, 266.0),
        Some(ChromeTarget::Menu(MenuEntry::Fullscreen))
    );
    assert_eq!(
        overview.chrome_at(500.0, 300.0),
        Some(ChromeTarget::Menu(MenuEntry::Kill))
    );
    // The padding above the first entry and below the last is no entry, and the cover's face beside it no button.
    assert_eq!(overview.chrome_at(500.0, 200.0), None);
    assert_eq!(overview.chrome_at(500.0, 330.0), None);
    assert_eq!(overview.chrome_at(688.0, 230.0), None);
    // Half slid out the panel ends at 198 + 68 = 266 and the entries take no taps yet (past half the slide only).
    overview.menu.slide = 0.5;
    assert_eq!(overview.chrome_at(500.0, 220.0), None);
    assert_eq!(overview.chrome_at(500.0, 230.0), None);
    overview.menu.slide = 0.75;
    // 198 + 102 = 300: inside the slide at 230 and 299 (the "Kill" entry), beyond it at 301.
    assert_eq!(
        overview.chrome_at(500.0, 230.0),
        Some(ChromeTarget::Menu(MenuEntry::MoveToDesktop))
    );
    assert_eq!(
        overview.chrome_at(500.0, 299.0),
        Some(ChromeTarget::Menu(MenuEntry::Kill))
    );
    assert_eq!(overview.chrome_at(500.0, 301.0), None);
    // The menu lies over the chip: a point inside both is the menu's.
    overview.menu.slide = 1.0;
    let chip = overview
        .cover_chrome()
        .expect("the selected cover's chrome")
        .chip;
    assert_eq!(chip, Rect::new(8.0, 8.0, 138.0, 36.0));
    // Closed: nothing of it.
    overview.menu.level = MenuLevel::Closed;
    assert_eq!(overview.chrome_at(500.0, 230.0), None);
    assert!(!overview.chrome_visible(&ChromeTarget::Menu(MenuEntry::MoveToDesktop)));
}

/// Two rows whose covers and bands lie over one another at (300, 200): row 0 (workspace 2, the running desk and the
/// anchor) one row above the middle (offset 1), row 1 (workspace 1, selected) in the middle (offset 0). Both covers are
/// the face 400 × 200 moved to (100, 100): x 100 to 500, y 100 to 300; both bands (50, 50, 600, 400) without a
/// transform.
fn stacked_rows(phase: Phase) -> Overview {
    let band = Rect::new(50.0, 50.0, 600.0, 400.0);
    let top = fixed::row(
        0,
        fixed::desk("workspace:2", 2, vec![fixed::window("t", 2, 800.0, 400.0)]),
        vec![fixed::cover(
            "t",
            0,
            face(),
            Transform::translate(100.0, 100.0),
        )],
        0.0,
        fixed::place(1.0, Transform::IDENTITY, 0.5, band),
    );
    let middle = fixed::row(
        1,
        fixed::desk("workspace:1", 1, vec![fixed::window("m", 1, 800.0, 400.0)]),
        vec![fixed::cover(
            "m",
            0,
            face(),
            Transform::translate(100.0, 100.0),
        )],
        0.0,
        fixed::place(0.0, Transform::IDENTITY, 0.0, band),
    );
    let mut overview = fixed::overview(vec![top, middle], 1, "m");
    overview.phase = phase;
    overview
}

#[test]
fn rows_and_covers_are_hit_front_to_back_as_the_scene_draws_them() {
    // Review fix (docs/OVERVIEW.md section 13.3: covers in depth order, every hit test through the inverse; 14.4.6: the
    // anchor row is drawn last while its windows fly): the hit tests walk the scene's drawing order backwards.
    // Open, the middle row is drawn over the one above: its cover and band take the point.
    let open = stacked_rows(Phase::Open);
    assert!(!open.windows_fly());
    assert_eq!(open.cover_at(300.0, 200.0), Some((1, 0)));
    assert_eq!(open.row_at(300.0, 200.0), Some(1));
    // While the anchor row's windows fly back (a launch of the row above), the anchor is drawn over everything: its
    // cover and band take the point, as they are seen.
    let launching = stacked_rows(Phase::Launching);
    assert!(launching.windows_fly());
    assert_eq!(launching.anchor_index(), 0);
    assert_eq!(
        launching.row_draw_order().last(),
        Some(&hyperwm_overview::scene::chrome::RowRef::Desk(0))
    );
    assert_eq!(launching.cover_at(300.0, 200.0), Some((0, 0)));
    assert_eq!(launching.row_at(300.0, 200.0), Some(0));
    // Beside the covers (x 550, right of their 500) only the two bands lie: no cover is hit, and the band drawn on top
    // takes the point (the anchor's while it flies, the middle row's once open).
    assert_eq!(launching.cover_at(550.0, 200.0), None);
    assert_eq!(launching.row_at(550.0, 200.0), Some(0));
    assert_eq!(open.cover_at(550.0, 200.0), None);
    assert_eq!(open.row_at(550.0, 200.0), Some(1));
}
