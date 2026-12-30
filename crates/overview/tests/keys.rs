// HyperWM: tests of the overview's keys (docs/OVERVIEW.md section 13.2 item 7, sections 13.1
// item 4 and 14.4.5): Return, Escape, the Menu key and Shift+F10, Delete, Shift+Up and Shift+Down, Home and End, Tab and
// Shift+Tab, Left, Right, Up and Down, with and without Shift, and that keys count only while Open. Expected values
// come from section 13 and the fixture (tests/support/mod.rs). Part of hyperwm-overview, Apache-2.0: see
// LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::effects::Action;
use hyperwm_overview::input::Modifiers;
use hyperwm_overview::overview::keys::keysyms;
use hyperwm_overview::overview::{MenuLevel, Phase};

use support::input::{open_desks, open_three};
use support::{Fixture, SCREEN};

const SHIFT: Modifiers = Modifiers {
    shift: true,
    ctrl: false,
    alt: false,
    logo: false,
};

#[test]
fn left_right_home_end_tab_and_shift_tab_walk_the_selected_row_s_windows() {
    let mut f = open_three();
    // The row's order is the windows' x: w0, w1, w2; w1 (focused last) is selected.
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    assert!(f.key(keysyms::RIGHT));
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert_eq!(f.overview().rows[1].scroll.target, 2.0);
    // Past the end nothing, but the key is taken.
    assert!(f.key(keysyms::RIGHT));
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert!(f.key(keysyms::LEFT));
    assert!(f.key(keysyms::LEFT));
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    assert!(f.key(keysyms::LEFT));
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    assert!(f.key(keysyms::END));
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert!(f.key(keysyms::HOME));
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    // Tab is Right, Shift+Tab (ISO_Left_Tab, or Tab with Shift) is Left.
    assert!(f.key(keysyms::TAB));
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    assert!(f.key(keysyms::ISO_LEFT_TAB));
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    assert!(f.key(keysyms::TAB));
    assert!(f.key_with(keysyms::TAB, SHIFT));
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    // Shift changes nothing else of these.
    assert!(f.key_with(keysyms::RIGHT, SHIFT));
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    assert!(f.key_with(keysyms::END, SHIFT));
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    // The selection is the overview's own: the desktop did not change.
    assert!(f.actions().is_empty());
}

#[test]
fn up_goes_to_the_desk_above_and_down_to_the_desk_below_and_the_add_desk_row() {
    // Rows: 0 workspace 3, 1 workspace 2 (running), 2 workspace 1; −1 the add-desk row.
    let mut f = open_desks(3, 2);
    assert_eq!(f.selection(), (1, "a2".to_owned()));
    assert!(f.key(keysyms::UP));
    assert_eq!(f.selection(), (2, "a1".to_owned()));
    assert_eq!(f.overview().rows_scroll.target, 2.0);
    assert!(f.key(keysyms::UP), "taken at the top too");
    assert_eq!(f.overview().selected_row(), 2);
    for expected in [1, 0, -1, -1] {
        assert!(f.key(keysyms::DOWN));
        assert_eq!(f.overview().selected_row(), expected);
    }
    assert_eq!(f.overview().rows_scroll.target, -1.0);
    assert_eq!(
        f.overview().selected_window(),
        None,
        "the add-desk row has none"
    );
    assert!(f.actions().is_empty());
}

#[test]
fn return_launches_the_selected_window_and_closes_onto_it() {
    let mut f = open_three();
    f.key(keysyms::RIGHT);
    f.actions();
    assert!(f.key(keysyms::RETURN));
    let o = f.overview();
    assert_eq!(o.phase, Phase::Launching);
    assert!(o.left_home, "the overview leaves by launching");
    assert_eq!(o.launch_window, "w2");
    // The running desk: no workspace to focus; the window gets the keyboard 120 ms after the overview is gone.
    assert!(f.actions().is_empty());
    f.advance(600);
    assert_eq!(f.overview().phase, Phase::Closed);
    f.advance(200);
    assert_eq!(f.actions(), [Action::FocusWindow("w2".to_owned())]);
}

#[test]
fn return_on_another_desk_focuses_its_workspace_and_kp_enter_does_the_same() {
    let mut f = open_desks(3, 2);
    f.key(keysyms::DOWN);
    f.actions();
    assert!(f.key(keysyms::KP_ENTER));
    assert_eq!(f.overview().phase, Phase::Launching);
    assert_eq!(f.actions(), [Action::FocusWorkspace(3)]);
}

#[test]
fn return_on_the_add_desk_row_adds_a_desk_and_on_an_empty_row_launches_its_desk() {
    let mut f = open_desks(2, 2);
    f.key(keysyms::DOWN);
    assert_eq!(f.overview().selected_row(), -1);
    assert!(f.key(keysyms::RETURN));
    assert!(f.overview().anims.add_fade.running());
    // The add fade makes the desk (number 3, the next above 2) and its row is selected (index 0, the highest number).
    f.advance(300);
    let o = f.overview();
    assert_eq!(o.desks[0].desk.id, 3);
    assert!(o.desks[0].desk.pending);
    assert_eq!(o.selected_row(), 0);
    assert_eq!(o.phase, Phase::Open);
    // Return on it (no windows): its desk launches on this screen.
    f.actions();
    assert!(f.key(keysyms::RETURN));
    assert_eq!(f.overview().phase, Phase::Launching);
    assert_eq!(f.actions(), [Action::FocusWorkspace(3)]);
}

#[test]
fn escape_selects_the_running_desk_first_then_returns_to_it() {
    let mut f = open_desks(3, 2);
    f.key(keysyms::UP);
    f.actions();
    assert!(f.key(keysyms::ESCAPE));
    assert_eq!(f.overview().phase, Phase::Open);
    assert_eq!(f.overview().selected_row(), 1);
    f.settle();
    assert!(f.key(keysyms::ESCAPE));
    assert_eq!(f.overview().phase, Phase::Launching);
    assert!(!f.overview().left_home, "going back is no launch");
    assert!(f.actions().is_empty());
}

#[test]
fn delete_closes_the_selected_window_with_a_request() {
    let mut f = open_three();
    f.actions();
    assert!(f.key(keysyms::DELETE));
    assert_eq!(f.actions(), [Action::CloseWindow("w1".to_owned())]);
    // Its cover leaves the row: its right neighbour is selected.
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert_eq!(f.overview().phase, Phase::Open);
    // Delete with Shift does the same.
    assert!(f.key_with(keysyms::DELETE, SHIFT));
    assert_eq!(f.actions(), [Action::CloseWindow("w2".to_owned())]);
    // On the add-desk row Delete has nothing to close.
    let mut g = open_desks(2, 2);
    g.key(keysyms::DOWN);
    g.actions();
    assert!(g.key(keysyms::DELETE));
    assert!(g.actions().is_empty());
}

#[test]
fn shift_up_and_shift_down_move_the_selected_window_silently() {
    let mut f = open_desks(3, 2);
    f.actions();
    // Shift+Up: a2 flies to the row above (workspace 1); the overview stays on row 1.
    assert!(f.key_with(keysyms::UP, SHIFT));
    let flight = f.overview().flight.clone().expect("a flight");
    assert_eq!((flight.address.as_str(), flight.desk.desk.id), ("a2", 1));
    assert_eq!(f.overview().selected_row(), 1);
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a2".to_owned(),
            workspace: 1
        }]
    );
    // Shift+Down from row 0 (the lowest desk, workspace 3): "New desktop" (workspace 4).
    let mut g = open_desks(3, 3);
    assert_eq!(g.overview().selected_row(), 0);
    g.actions();
    assert!(g.key_with(keysyms::DOWN, SHIFT));
    g.advance(300);
    assert_eq!(
        g.actions(),
        [Action::MoveWindow {
            address: "a3".to_owned(),
            workspace: 4
        }]
    );
    // Shift+Up from the top row does nothing.
    let mut h = open_desks(3, 1);
    assert_eq!(h.overview().selected_row(), 2);
    h.actions();
    assert!(h.key_with(keysyms::UP, SHIFT));
    assert!(h.overview().flight.is_none());
    h.advance(300);
    assert!(h.actions().is_empty());
}

#[test]
fn shift_down_from_the_lowest_desk_does_nothing_without_an_add_desk_row() {
    // Desks 1 and 2 with a range of 1 to 2 on this monitor: no number for a new desk, no add-desk row.
    let mut f = Fixture::new();
    f.populate(2, 2);
    f.set_model(|model| {
        model.workspace_rules = vec![
            hyperwm_overview::model::WorkspaceRule {
                workspace: "1".to_owned(),
                monitor: SCREEN.to_owned(),
                enabled: true,
            },
            hyperwm_overview::model::WorkspaceRule {
                workspace: "2".to_owned(),
                monitor: SCREEN.to_owned(),
                enabled: true,
            },
        ];
    });
    f.open();
    assert_eq!(f.overview().first_row(), 0);
    f.actions();
    assert!(f.key_with(keysyms::DOWN, SHIFT));
    assert!(f.overview().flight.is_none());
    assert!(f.key(keysyms::DOWN));
    assert_eq!(
        f.overview().selected_row(),
        0,
        "no add-desk row to go down to"
    );
}

#[test]
fn the_menu_key_and_shift_f10_open_the_selected_window_s_menu() {
    for (keysym, modifiers) in [(keysyms::MENU, Modifiers::default()), (keysyms::F10, SHIFT)] {
        let mut f = open_three();
        assert!(f.key_with(keysym, modifiers));
        let o = f.overview();
        assert_eq!(o.menu.level, MenuLevel::Main);
        assert_eq!(o.menu.address, "w1");
        assert!(o.menu.keyboard, "opened by a key: its focus shows");
        assert_eq!(o.menu.focus, 0);
    }
    // F10 alone is no key of the overview's.
    let mut f = open_three();
    assert!(!f.key(keysyms::F10));
    assert!(!f.overview().menu.open());
    // The add-desk row has no window and no menu.
    let mut g = open_desks(2, 2);
    g.key(keysyms::DOWN);
    assert!(g.key(keysyms::MENU));
    assert!(!g.overview().menu.open());
}

#[test]
fn keys_count_only_while_open_and_escape_is_always_taken() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    for keysym in [keysyms::LEFT, keysyms::RETURN, keysyms::UP, keysyms::DELETE] {
        assert!(!f.key(keysym));
    }
    assert!(f.key(keysyms::ESCAPE));
    // While opening, likewise.
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    assert_eq!(f.overview().phase, Phase::Opening);
    assert!(!f.key(keysyms::RETURN));
    assert!(f.key(keysyms::ESCAPE));
    assert_eq!(f.overview().phase, Phase::Opening, "nothing done");
    // Keys the overview does not know are not taken.
    f.advance(700);
    assert!(!f.key(0x61));
    assert!(!f.key(keysyms::SPACE));
    assert!(!f.key(keysyms::BACKSPACE));
}

#[test]
fn the_entry_point_takes_keys_with_their_modifiers() {
    let mut f = open_desks(3, 2);
    let now = f.time;
    assert!(
        f.overviews
            .key(SCREEN, keysyms::UP, Modifiers::default(), now)
    );
    assert_eq!(f.overview().selected_row(), 2);
    f.actions();
    assert!(f.overviews.key(SCREEN, keysyms::DOWN, SHIFT, now));
    assert!(
        f.overview().flight.is_some(),
        "Shift+Down moves a1 to the row below"
    );
    assert!(
        !f.overviews
            .key("NOWHERE", keysyms::UP, Modifiers::default(), now)
    );
}
