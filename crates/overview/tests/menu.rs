// HyperWM: tests of the window menu's input (docs/OVERVIEW.md sections 13.1 item 5, 13.2
// items 1, 2 and 7, 14.4.5): opening it by the chip's tap and by keys, its entries ("Move to desktop", the monitor's
// desks other than the window's by their labels with the top row first, "New desktop" while a number is free), its keys
// (Up, Down, Return, Escape closing only the menu, every other key taken), its entries' taps, its closing by a press
// outside it, and the silent move it ends in. Expected values come from section 13 and the fixture
// (tests/support/mod.rs). Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::effects::Action;
use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::input::PointerDevice;
use hyperwm_overview::overview::keys::keysyms;
use hyperwm_overview::overview::{MenuEntry, MenuLevel, Phase};
use hyperwm_overview::scene::chrome::ChromeTarget;

use support::Fixture;
use support::input::{BACKGROUND, CENTRE, open_desks, open_three};

fn desk(key: &str, label: &str) -> MenuEntry {
    MenuEntry::Desk {
        key: key.to_owned(),
        label: label.to_owned(),
    }
}

/// The middle of a face-local rect of the selected cover, in the view (the scene's geometry: where to press).
fn on_cover(
    f: &Fixture,
    pick: impl Fn(&hyperwm_overview::scene::chrome::CoverChrome) -> Rect,
) -> Point {
    let chrome = f.overview().cover_chrome().expect("a selected cover");
    let rect = pick(&chrome);
    chrome.transform.map(Point::new(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    ))
}

/// The middle of the open menu's entry `entry`, in the view.
fn on_entry(f: &Fixture, entry: &MenuEntry) -> Point {
    let menu = f.overview().menu_chrome().expect("the open menu");
    let (_, rect) = menu
        .entries
        .iter()
        .find(|(listed, _)| listed == entry)
        .expect("the entry");
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn the_menu_lists_move_to_desktop_fullscreen_and_kill_then_the_other_desks_top_row_first_and_new_desktop()
 {
    // Rows: 0 workspace 3, 1 workspace 2 (a2, selected), 2 workspace 1.
    let mut f = open_desks(3, 2);
    assert!(f.overview().menu_entries().is_empty(), "closed");
    f.key(keysyms::MENU);
    assert_eq!(
        f.overview().menu_entries(),
        [
            MenuEntry::MoveToDesktop,
            MenuEntry::Fullscreen,
            MenuEntry::Kill
        ]
    );
    assert!(f.key(keysyms::RETURN));
    let o = f.overview();
    assert_eq!(o.menu.level, MenuLevel::Desks);
    assert_eq!(o.menu.focus, 0);
    assert_eq!(
        o.menu_entries(),
        [
            desk("workspace:1", "Desktop 1"),
            desk("workspace:3", "Desktop 3"),
            MenuEntry::NewDesktop
        ]
    );
}

#[test]
fn up_and_down_move_the_menu_s_focus_and_return_moves_the_window_silently() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.key(keysyms::MENU);
    f.key(keysyms::RETURN);
    // Up at the first entry stays; Down twice reaches "New desktop", a third time stays there.
    assert!(f.key(keysyms::UP));
    assert_eq!(f.overview().menu.focus, 0);
    for expected in [1, 2, 2] {
        assert!(f.key(keysyms::DOWN));
        assert_eq!(f.overview().menu.focus, expected);
    }
    assert!(f.key(keysyms::UP));
    assert_eq!(f.overview().menu.focus, 1);
    // Return on "Desktop 3": the menu closes and a2 flies there; the overview stays on row 1.
    assert!(f.key(keysyms::RETURN));
    let o = f.overview();
    assert!(!o.menu.open());
    let flight = o.flight.clone().expect("a flight");
    assert_eq!((flight.address.as_str(), flight.desk.desk.id), ("a2", 3));
    assert_eq!(o.selected_row(), 1);
    f.advance(300);
    // Never following: no workspace focus, the desktop's focused workspace stays.
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a2".to_owned(),
            workspace: 3
        }]
    );
    assert_eq!(f.overview().phase, Phase::Open);
}

#[test]
fn new_desktop_moves_the_window_to_the_next_free_number() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.key(keysyms::MENU);
    f.key(keysyms::RETURN);
    f.key(keysyms::DOWN);
    f.key(keysyms::DOWN);
    assert!(f.key(keysyms::RETURN));
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a2".to_owned(),
            workspace: 4
        }]
    );
}

#[test]
fn escape_closes_only_the_menu_and_other_keys_are_taken_and_do_nothing() {
    let mut f = open_three();
    f.key(keysyms::MENU);
    for keysym in [
        keysyms::LEFT,
        keysyms::RIGHT,
        keysyms::DELETE,
        keysyms::TAB,
        0x61,
        keysyms::MENU,
    ] {
        assert!(f.key(keysym), "{keysym:#x} is taken");
    }
    assert!(f.key_with(
        keysyms::UP,
        hyperwm_overview::input::Modifiers {
            shift: true,
            ..Default::default()
        }
    ));
    let o = f.overview();
    assert!(o.menu.open());
    assert_eq!(
        o.selected_window().as_deref(),
        Some("w1"),
        "Left and Right did not move"
    );
    assert!(o.flight.is_none(), "Shift+Up did not move the window");
    assert!(f.actions().is_empty(), "Delete closed nothing");
    // Escape closes the menu alone; the next Escape goes back.
    assert!(f.key(keysyms::ESCAPE));
    assert!(!f.overview().menu.open());
    assert_eq!(f.overview().phase, Phase::Open);
    assert!(f.key(keysyms::ESCAPE));
    assert_eq!(f.overview().phase, Phase::Launching);
}

#[test]
fn the_menu_slides_out_and_back_in_with_its_behavior() {
    let mut f = open_three();
    f.key(keysyms::MENU);
    assert_eq!(f.overview().menu.slide, 0.0);
    assert!(f.overview().anims.menu.running());
    // 200 ms OutCubic: half way in time it is 1 − 0.5³ = 0.875 out.
    f.frame_after(16);
    f.frame_after(100);
    let slide = f.overview().menu.slide;
    assert!(slide > 0.5 && slide < 1.0, "{slide}");
    f.advance(200);
    assert_eq!(f.overview().menu.slide, 1.0);
    f.key(keysyms::ESCAPE);
    f.advance(300);
    assert_eq!(f.overview().menu.slide, 0.0);
}

#[test]
fn the_chip_s_tap_opens_the_menu_and_an_entry_s_tap_chooses_it() {
    let mut f = open_desks(3, 2);
    f.actions();
    let chip = on_cover(&f, |chrome| chrome.chip);
    assert!(matches!(
        f.overview().chrome_at(chip.x, chip.y),
        Some(ChromeTarget::WindowChip { .. })
    ));
    f.tap_at(chip, PointerDevice::Mouse);
    let o = f.overview();
    assert_eq!(o.menu.level, MenuLevel::Main);
    assert_eq!(o.menu.address, "a2");
    assert!(!o.menu.keyboard, "opened by a tap: no keyboard focus");
    // Once it is out, its entries take taps.
    f.advance(250);
    let entry = on_entry(&f, &MenuEntry::MoveToDesktop);
    f.tap_at(entry, PointerDevice::TouchScreen);
    assert_eq!(f.overview().menu.level, MenuLevel::Desks);
    let entry = on_entry(&f, &desk("workspace:1", "Desktop 1"));
    f.tap_at(entry, PointerDevice::TouchScreen);
    assert!(!f.overview().menu.open());
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a2".to_owned(),
            workspace: 1
        }]
    );
    assert_eq!(f.overview().selected_row(), 1);
}

#[test]
fn fullscreen_launches_the_window_and_fullscreens_it_once_it_has_the_keyboard() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.key(keysyms::MENU);
    f.advance(250);
    // Down once: "Fullscreen"; Return: the menu closes and the window's desk is launched.
    assert!(f.key(keysyms::DOWN));
    assert_eq!(
        f.overview().menu_entries()[f.overview().menu.focus],
        MenuEntry::Fullscreen
    );
    assert!(f.key(keysyms::RETURN));
    let o = f.overview();
    assert!(!o.menu.open());
    assert_eq!(o.phase, Phase::Launching);
    assert_eq!(o.launch_window, "a2");
    assert!(o.launch_fullscreen);
    // Once the focus timer fires, the window gets the keyboard and then goes fullscreen, in that order.
    f.advance(1000);
    assert_eq!(f.overview().phase, Phase::Closed);
    assert_eq!(
        f.actions(),
        [
            Action::FocusWindow("a2".to_owned()),
            Action::FullscreenWindow("a2".to_owned())
        ]
    );
    assert!(!f.overview().launch_fullscreen);
    // A later plain launch does not fullscreen.
    f.open();
    f.actions();
    f.call(|o, cx| {
        let row = o.selected_row();
        o.launch(cx, row, "a2")
    });
    f.advance(1000);
    assert_eq!(f.actions(), [Action::FocusWindow("a2".to_owned())]);
}

#[test]
fn kill_closes_the_menu_and_kills_the_window_s_process() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.key(keysyms::MENU);
    f.advance(250);
    let entry = on_entry(&f, &MenuEntry::Kill);
    f.tap_at(entry, PointerDevice::Mouse);
    assert!(!f.overview().menu.open());
    f.advance(300);
    let actions = f.actions();
    assert_eq!(actions, [Action::KillWindow("a2".to_owned())]);
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::CloseWindow(_)))
    );
}

#[test]
fn a_press_outside_the_open_menu_only_closes_it() {
    let mut f = open_desks(3, 2);
    f.key(keysyms::MENU);
    f.advance(250);
    f.actions();
    // On the background (which would go back to the desk): the menu closes, nothing else.
    f.tap_at(BACKGROUND, PointerDevice::Mouse);
    assert!(!f.overview().menu.open());
    assert_eq!(f.overview().phase, Phase::Open);
    // On the selected cover (which would launch it) by a finger, likewise; its lift and moves do nothing.
    f.key(keysyms::MENU);
    f.advance(250);
    f.press_at(CENTRE, PointerDevice::TouchScreen);
    assert!(!f.overview().menu.open());
    f.move_at(Point::new(CENTRE.x, CENTRE.y + 200.0), 50);
    f.release_at(Point::new(CENTRE.x, CENTRE.y + 200.0), 100);
    assert_eq!(f.overview().phase, Phase::Open);
    assert_eq!(f.overview().selected_row(), 1, "the drag scrolled nothing");
    // On the chip: it closes (the chip is outside the menu) and does not open again.
    f.key(keysyms::MENU);
    f.advance(250);
    let chip = on_cover(&f, |chrome| chrome.chip);
    f.tap_at(chip, PointerDevice::Mouse);
    assert!(!f.overview().menu.open());
    assert!(f.actions().is_empty());
}

#[test]
fn only_the_selected_window_has_a_menu() {
    let mut f = open_three();
    f.call(|o, cx| o.open_menu(cx, "w2", false));
    assert!(!f.overview().menu.open(), "w2 is a side cover");
    f.call(|o, cx| o.open_menu(cx, "w1", false));
    assert!(f.overview().menu.open());
    // Not while the overview is not Open.
    let mut g = Fixture::new();
    g.populate(2, 1);
    g.call(|o, cx| o.open_menu(cx, "a1", true));
    assert!(!g.overview().menu.open());
}

#[test]
fn an_entry_the_open_list_does_not_hold_does_nothing() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.key(keysyms::MENU);
    // The main list has no desks.
    f.call(|o, cx| o.activate_menu_entry(cx, &desk("workspace:1", "Desktop 1")));
    assert!(f.overview().menu.open());
    assert!(f.overview().flight.is_none());
    f.key(keysyms::RETURN);
    // The window's own desk is not listed.
    f.call(|o, cx| o.activate_menu_entry(cx, &desk("workspace:2", "Desktop 2")));
    assert!(f.overview().flight.is_none());
    // Nor anything while closed.
    f.key(keysyms::ESCAPE);
    f.call(|o, cx| o.activate_menu_entry(cx, &MenuEntry::NewDesktop));
    assert!(f.overview().flight.is_none());
    assert!(f.actions().is_empty());
}

#[test]
fn a_wheel_step_or_a_launch_closes_the_menu() {
    let mut f = open_desks(3, 2);
    f.key(keysyms::MENU);
    f.wheel(120.0, 0.0);
    assert_eq!(f.overview().selected_row(), 2);
    assert!(!f.overview().menu.open());
    // A launch (the dispatcher's toggle returns to the desk) closes it too.
    f.key(keysyms::MENU);
    assert!(f.overview().menu.open());
    let now = f.time;
    f.overviews.toggle(Some(support::SCREEN), now);
    assert_ne!(f.overview().phase, Phase::Open);
    assert!(!f.overview().menu.open());
}

#[test]
fn the_menu_closes_when_its_window_is_no_longer_the_selected_one() {
    // Review fix (docs/OVERVIEW.md section 13.2 item 1: the menu shows only on the selected window, and section 13.2
    // item 7: Escape closes the menu, the other keys act in the overview again): a window that closes by itself while
    // its menu is open takes the menu with it; the next window is selected (its right neighbour, w2) and Left walks the
    // row again instead of being taken by a menu that is not drawn.
    let mut f = open_three();
    f.key(keysyms::MENU);
    assert!(f.overview().menu.open());
    assert_eq!(f.overview().menu.address, "w1");
    f.set_model(|model| model.windows.retain(|window| window.address != "w1"));
    let o = f.overview();
    assert!(!o.menu.open(), "the menu of a gone window closes");
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert!(f.key(keysyms::LEFT));
    assert_eq!(f.selection(), (1, "w0".to_owned()));

    // The same when the menu's desk goes: Up selects the row above (workspace 1, a1) and the Menu key opens a1's menu;
    // workspace 1 then goes, the row that takes its index (clamped to the top row, workspace 2's) is selected and the
    // menu closes. Escape is the overview's again: the running desk's row is selected, so it returns to the desk.
    let mut g = open_desks(3, 2);
    g.key(keysyms::UP);
    assert_eq!(g.selection(), (2, "a1".to_owned()));
    g.key(keysyms::MENU);
    g.key(keysyms::RETURN);
    assert_eq!(g.overview().menu.level, MenuLevel::Desks);
    g.set_model(|model| {
        model.workspaces.retain(|workspace| workspace.id != 1);
        model.windows.retain(|window| window.workspace != 1);
    });
    assert_eq!(g.selection(), (1, "a2".to_owned()));
    assert!(!g.overview().menu.open());
    assert!(g.overview().menu_chrome().is_none());
    assert!(g.key(keysyms::ESCAPE));
    assert_eq!(g.overview().phase, Phase::Launching);
}
