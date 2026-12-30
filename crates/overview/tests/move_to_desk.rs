// HyperWM: overview2-machine's tests of moving a window to another desk from its menu and of
// closing a cover (docs/OVERVIEW.md sections 13.1 items 5 and 6, 13.2 items 1, 2 and 7, 14.4.4, 14.5): the move
// flight from the cover to the middle of its new row on `carryFlight`'s animations (250 ms, OutCubic beside the
// copy's InCubic fade), the cover leaving its row at once and the row it left selecting its right neighbour (its left
// one when it was the last), the overview staying on that row, the move without following and without a workspace
// focus, "New desktop" through the store with its row springing in, the carried copy as the flight's start, a flight
// under way landing first, the close request (never a kill) with the cover hidden from every row, and the menu closing
// when the overview leaves. Expected values come from those sections, hyper-shell's carry flight
// (crates/hyper-shell/src/recents/recents_window.rs at commit fd0c645: 250 ms, OutCubic and InCubic) and the fixture's
// model. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::anim::Curve;
use hyperwm_overview::covers::{self, CoverPose};
use hyperwm_overview::effects::Action;
use hyperwm_overview::geometry::{Point, Size};
use hyperwm_overview::motion;
use hyperwm_overview::overview::{MenuEntry, MenuLevel, MenuState, Overview, Phase};
use hyperwm_overview::rows;

use support::{Fixture, SCREEN, client, workspace};

/// The view: the fixture's work area.
const VIEW: Size = Size::new(1210.0, 689.0);

/// Every window's face: its own size (see tests/flights.rs).
const FACE: Size = Size::new(605.0, 344.5);

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{what}: {actual} != {expected}"
    );
}

fn close_pose(actual: CoverPose, expected: CoverPose, what: &str) {
    close(actual.centre.x, expected.centre.x, &format!("{what} x"));
    close(actual.centre.y, expected.centre.y, &format!("{what} y"));
    close(actual.scale, expected.scale, &format!("{what} scale"));
    close(actual.turn, expected.turn, &format!("{what} turn"));
}

/// Workspaces 1 to 3 on SCREEN, 2 shown: workspace 2 has `l`, `m` (focused) and `r` left to right, 1 and 3 one window
/// each. Desks by number, the highest first: index 0 is workspace 3, 1 is 2 (running), 2 is 1. The overview opens.
fn opened() -> Fixture {
    let mut f = Fixture::new();
    f.set_model(|model| {
        model.monitors[0].active_workspace = 2;
        model.workspaces = (1..=3).map(|id| workspace(id, SCREEN)).collect();
        model.windows = vec![
            client("a1", 1, 0.0, 0.0, 4),
            client("l", 2, 0.0, 0.0, 2),
            client("m", 2, 300.0, 0.0, 0),
            client("r", 2, 600.0, 0.0, 1),
            client("a3", 3, 0.0, 0.0, 3),
        ];
    });
    f.open();
    f.effects();
    f
}

fn addresses(o: &Overview, index: i64) -> Vec<String> {
    o.row(index)
        .unwrap()
        .covers
        .iter()
        .map(|cover| cover.address.clone())
        .collect()
}

fn desk(o: &Overview, id: i64) -> MenuEntry {
    let desk = o.desks.iter().find(|desk| desk.desk.id == id).unwrap();
    MenuEntry::Desk {
        key: desk.desk.key.clone(),
        label: format!("Desktop {id}"),
    }
}

#[test]
fn the_window_flies_to_its_new_row_and_is_moved_there_without_following() {
    let mut f = opened();
    let to = desk(f.overview(), 1);
    let from_key = f.overview().desks[1].desk.key.clone();
    f.call(|o, cx| o.move_to_desk(cx, "m", &to));
    let o = f.overview();
    let flight = o.flight.clone().expect("the flight");
    assert_eq!(flight.address, "m");
    assert_eq!(flight.from, from_key);
    assert_eq!(flight.desk.desk.id, 1);
    assert_eq!(flight.face, FACE);
    // It takes off where its cover was: the selected cover of the middle row, facing the viewer in the middle of the
    // view.
    close_pose(
        flight.from_pose,
        CoverPose {
            centre: Point::new(605.0, 344.5),
            scale: 1.0,
            turn: 0.0,
        },
        "from",
    );
    // It lands in the middle of workspace 1's row (index 2, one above the middle: offset 1), at that row's scale.
    let above = rows::row_place(1.0, VIEW, 1.0);
    let rest = covers::rest_pose(0.0, FACE, VIEW);
    close_pose(
        flight.to_pose,
        CoverPose {
            centre: above.transform.map(rest.centre),
            scale: above.scale,
            turn: 0.0,
        },
        "to",
    );
    // The cover left its row at once: r, its right neighbour, is selected there; the overview stays on that row.
    assert_eq!(addresses(o, 1), ["l", "r"]);
    assert_eq!(o.selected_row(), 1);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert!(o.blocked(), "a flight blocks presses until it lands");
    assert!(o.animating());
    assert!(f.actions().is_empty(), "nothing moves before it lands");
    // Half-way through the 250 ms (the first frame starts it): OutCubic's 0.875 of the way, the copy at
    // 1 − InCubic(0.5) = 0.875.
    f.frame_after(16);
    f.frame_after(125);
    let o = f.overview();
    let fraction = Curve::OutCubic.value(0.5);
    close(fraction, 0.875, "OutCubic(½)");
    close(o.flight_fraction, fraction, "fraction");
    close(o.copy_fade, 1.0 - Curve::InCubic.value(0.5), "copy fade");
    let flight = o.flight.clone().unwrap();
    close_pose(
        flight.pose,
        flight.from_pose.lerp(flight.to_pose, fraction),
        "pose",
    );
    assert_eq!(
        flight.transform,
        covers::pose_transform(&flight.pose, FACE, &covers::eye(VIEW))
    );
    // It lands: the move without following, no workspace focus, no monitor focus (this monitor is focused).
    f.frame_after(125);
    let o = f.overview();
    assert!(o.flight.is_none());
    assert_eq!(o.copy_fade, 1.0);
    assert!(o.moved_windows);
    assert!(o.hidden_windows.hides("m", &from_key));
    assert!(!o.hidden_windows.hides("m", "workspace:1"));
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "m".to_owned(),
            workspace: 1
        }]
    );
    // The desktop moves it: it shows in workspace 1's row, the overview stays on workspace 2's, whose focused
    // workspace did not change.
    f.set_model(|model| {
        model
            .windows
            .iter_mut()
            .find(|window| window.address == "m")
            .unwrap()
            .workspace = 1;
    });
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open);
    assert_eq!(o.active_workspace_id, 2);
    assert_eq!(addresses(o, 2), ["a1", "m"]);
    assert_eq!(addresses(o, 1), ["l", "r"]);
    assert_eq!(o.selected_row(), 1);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
}

#[test]
fn the_last_cover_moved_gives_way_to_its_left_neighbour() {
    let mut f = opened();
    f.call(|o, _| o.select_cover(1, 2));
    let to = desk(f.overview(), 3);
    f.call(|o, cx| o.move_to_desk(cx, "r", &to));
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["l", "m"]);
    assert_eq!(o.selected_window().as_deref(), Some("m"));
    assert_eq!(o.row(1).unwrap().scroll.target, 1.0);
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "r".to_owned(),
            workspace: 3
        }]
    );
}

#[test]
fn new_desktop_makes_a_desk_from_the_desk_model_s_numbers_and_moves_the_window_there() {
    let mut f = opened();
    // The add-desk number: 4, the lowest free one above the monitor's desks.
    assert_eq!(f.overview().right_desk_id, 4);
    let key = f.overview().selection.row.clone();
    f.call(|o, cx| o.move_to_desk(cx, "m", &MenuEntry::NewDesktop));
    let pending = f
        .overviews
        .shared
        .store
        .pending_desks
        .get(SCREEN)
        .cloned()
        .unwrap_or_default();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, 4);
    let o = f.overview();
    // Its row (number 4: index 0) springs in from the right, from beyond the view's edge (1210 + 40 dp).
    assert_eq!(o.desks.len(), 4);
    assert_eq!(o.desks[0].desk.key, pending[0].key);
    assert!(o.desks[0].desk.pending);
    let new = o.row(0).unwrap();
    assert!(new.spawn_spring.running());
    assert_eq!(new.spawn_spring.target, 0.0);
    assert_eq!(
        new.spawn_spring.value,
        1210.0 + motion::NEW_DESK_OFFSCREEN_DP
    );
    // The overview stays on workspace 2's row, now index 2: the rows' scroll moved with it at once.
    assert_eq!(o.selection.row, key);
    assert_eq!(o.selected_row(), 2);
    assert_eq!((o.rows_scroll.value, o.rows_scroll.target), (2.0, 2.0));
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    let flight = o.flight.clone().unwrap();
    assert_eq!(flight.desk.desk.key, pending[0].key);
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "m".to_owned(),
            workspace: 4
        }]
    );
    // The desktop makes workspace 4 with the window: the made desk is dropped, its workspace's row takes its place.
    f.set_model(|model| {
        model.workspaces.push(workspace(4, SCREEN));
        model
            .windows
            .iter_mut()
            .find(|window| window.address == "m")
            .unwrap()
            .workspace = 4;
    });
    let o = f.overview();
    assert!(
        f.overviews
            .shared
            .store
            .pending_desks
            .get(SCREEN)
            .is_none_or(Vec::is_empty)
    );
    assert_eq!(o.desks.len(), 4);
    assert_eq!(o.desks[0].desk.id, 4);
    assert_eq!(addresses(o, 0), ["m"]);
    assert_eq!(o.selected_row(), 2);
    assert_eq!(o.active_workspace_id, 2);
}

#[test]
fn new_desktop_from_another_focused_monitor_focuses_no_monitor() {
    // docs/OVERVIEW.md section 13.1 item 5: the desktop's focused workspace does not change, so no monitor is focused
    // (adapted by the integration: the shell's `focusThisScreen()` first focused this monitor; the glue makes the new
    // number's workspace on the window's monitor, section 14.4.8).
    let mut f = opened();
    f.set_model(|model| {
        let mut other = model.monitors[0].clone();
        other.name = "OTHER-1".to_owned();
        other.origin = Point::new(1280.0, 0.0);
        other.active_workspace = 9;
        model.monitors.push(other);
        model.workspaces.push(workspace(9, "OTHER-1"));
        model.focused_monitor = Some("OTHER-1".to_owned());
    });
    f.effects();
    f.call(|o, cx| o.move_to_desk(cx, "m", &MenuEntry::NewDesktop));
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "m".to_owned(),
            workspace: 4
        }]
    );
}

#[test]
fn nothing_moves_for_the_list_entry_the_own_desk_an_unknown_window_or_no_free_number() {
    let mut f = opened();
    let own = desk(f.overview(), 2);
    let other = desk(f.overview(), 1);
    f.call(|o, cx| {
        o.move_to_desk(cx, "m", &MenuEntry::MoveToDesktop);
        o.move_to_desk(cx, "m", &own);
        o.move_to_desk(cx, "nothing", &other);
        o.move_to_desk(cx, "", &other);
        o.move_to_desk(
            cx,
            "m",
            &MenuEntry::Desk {
                key: "workspace:42".to_owned(),
                label: "Desktop 42".to_owned(),
            },
        );
    });
    assert!(f.overview().flight.is_none());
    assert_eq!(addresses(f.overview(), 1), ["l", "m", "r"]);
    // A rule limits the monitor to 1..=3: no number for a new desk.
    f.set_model(|model| {
        model.workspace_rules = ["1", "3"]
            .iter()
            .map(|ws| hyperwm_overview::model::WorkspaceRule {
                workspace: (*ws).to_owned(),
                monitor: SCREEN.to_owned(),
                enabled: true,
            })
            .collect();
    });
    f.call(|o, cx| o.move_to_desk(cx, "m", &MenuEntry::NewDesktop));
    assert!(f.overview().flight.is_none());
    assert!(
        f.overviews
            .shared
            .store
            .pending_desks
            .get(SCREEN)
            .is_none_or(Vec::is_empty)
    );
    f.advance(300);
    assert!(f.actions().is_empty());
}

#[test]
fn a_second_move_lands_the_first_flight_at_once() {
    let mut f = opened();
    let one = desk(f.overview(), 1);
    let three = desk(f.overview(), 3);
    f.call(|o, cx| o.move_to_desk(cx, "m", &one));
    f.frame_after(16);
    f.call(|o, cx| o.move_to_desk(cx, "l", &three));
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "m".to_owned(),
            workspace: 1
        }]
    );
    let o = f.overview();
    assert_eq!(o.flight.as_ref().unwrap().address, "l");
    assert_eq!(addresses(o, 1), ["r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "l".to_owned(),
            workspace: 3
        }]
    );
}

#[test]
fn a_carried_window_flies_from_the_carried_copy() {
    let mut f = opened();
    let to = desk(f.overview(), 1);
    f.call(|o, cx| {
        o.pointer.carried = "m".to_owned();
        o.pointer.carried_size = Size::new(302.5, 172.25);
        o.pointer.position = Point::new(400.0, 300.0);
        o.pointer.grip = Point::new(10.0, 20.0);
        o.shrink = 0.55;
        o.move_to_desk(cx, "m", &to);
    });
    // The copy's top-left (400 − 10, 300 − 20) = (390, 280), its centre half its size on: (541.25, 366.125); its
    // scale the copy's width over the face's, shrunk: 302.5 × 0.55 / 605 = 0.275.
    close_pose(
        f.overview().flight.clone().unwrap().from_pose,
        CoverPose {
            centre: Point::new(541.25, 366.125),
            scale: 0.275,
            turn: 0.0,
        },
        "from the copy",
    );
}

#[test]
fn closing_a_cover_asks_the_window_to_close_and_its_row_selects_the_neighbour() {
    let mut f = opened();
    f.call(|o, cx| o.close_cover(cx, "m"));
    assert_eq!(f.actions(), [Action::CloseWindow("m".to_owned())]);
    let o = f.overview();
    assert!(o.hidden_windows.hides("m", "workspace:2"));
    assert!(
        o.hidden_windows.hides("m", "workspace:1"),
        "hidden from every row"
    );
    assert_eq!(addresses(o, 1), ["l", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert_eq!(o.phase, Phase::Open);
    // The window goes: nothing else happens.
    f.set_model(|model| model.windows.retain(|window| window.address != "m"));
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["l", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    // A window without a cover is not closed from here.
    f.call(|o, cx| {
        o.close_cover(cx, "nothing");
        o.close_cover(cx, "");
    });
    assert!(f.actions().is_empty());
}

fn open_menu(o: &mut Overview, address: &str) {
    let row = o.desks[1].desk.key.clone();
    o.menu = MenuState {
        address: address.to_owned(),
        row,
        level: MenuLevel::Desks,
        focus: 1,
        keyboard: true,
        slide: 1.0,
    };
}

#[test]
fn launching_fading_out_resetting_moving_and_closing_close_the_menu() {
    // A launch.
    let mut f = opened();
    f.call(|o, cx| {
        open_menu(o, "m");
        o.launch(cx, 1, "m");
    });
    let menu = f.overview().menu.clone();
    assert!(!menu.open());
    assert_eq!(
        (menu.address.as_str(), menu.focus, menu.keyboard),
        ("", 0, false)
    );
    // Its slide goes back in by its Behavior (200 ms).
    assert_eq!(menu.slide, 1.0);
    f.advance(250);
    assert_eq!(f.overview().menu.slide, 0.0);
    // Fading out.
    let mut f = opened();
    f.call(|o, cx| {
        open_menu(o, "m");
        o.fade_out(cx);
    });
    assert!(!f.overview().menu.open());
    // `reset_state`.
    let mut f = opened();
    f.call(|o, cx| {
        open_menu(o, "m");
        o.reset_state(cx);
    });
    assert_eq!(f.overview().menu, MenuState::default());
    // Its window moved or closed.
    let mut f = opened();
    let to = desk(f.overview(), 1);
    f.call(|o, cx| {
        open_menu(o, "m");
        o.move_to_desk(cx, "m", &to);
    });
    assert!(!f.overview().menu.open());
    let mut f = opened();
    f.call(|o, cx| {
        open_menu(o, "r");
        o.close_cover(cx, "m");
    });
    assert!(f.overview().menu.open(), "another window's menu stays");
    f.call(|o, cx| o.close_cover(cx, "r"));
    assert!(!f.overview().menu.open());
}

#[test]
fn leaving_while_a_window_flies_lands_it_first() {
    let mut f = opened();
    let to = desk(f.overview(), 3);
    f.call(|o, cx| {
        o.move_to_desk(cx, "m", &to);
        o.fade_out(cx);
    });
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "m".to_owned(),
            workspace: 3
        }]
    );
    assert!(f.overview().flight.is_none());
    assert_eq!(f.overview().phase, Phase::Closing);
}
