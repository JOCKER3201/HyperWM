// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/recents_layout.rs (the tests of the desk model: `side_desk_ids`,
//   `desks_of_a_monitor_by_number`, `windows_stack_from_the_bottom`, `empty_inactive_workspace_is_no_desk`,
//   `new_desks_stand_by_their_numbers`, `dismissed_desks_are_left_out`, `new_workspace_id_is_the_lowest_free_number`,
//   `empty_desks_numbered_as_a_user_expects`, `pending_desks_open_under_the_number_they_show`,
//   `pending_desk_with_its_workspace_on_its_monitor_is_that_desk`, `miniature`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// The cases and their expected values are the shell's; the tests after them (below the marker) are HyperWM's own, with
// expected values worked out from the shell's code (docs/OVERVIEW.md section 12.6).
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12.

use std::collections::HashSet;

use hyperwm_overview::geometry::Rect;
use hyperwm_overview::model::desks::{
    self as recents_layout, Desk, MAX_DESK, PendingDesk, Side, Window, Workspace,
};
use hyperwm_overview::model::ranges::Range;

// QtTest's comparison of two doubles (qFuzzyCompare, relative 1e-12; near zero against an expected zero), as the
// shell's `assert_close`.
#[track_caller]
fn assert_close(actual: f64, expected: f64) {
    let near_zero = |value: f64| value.abs() <= 1e-12;
    let close = if expected.is_infinite() {
        actual.is_infinite() && (expected < 0.0) == (actual < 0.0)
    } else if near_zero(expected) {
        near_zero(actual)
    } else {
        (actual - expected).abs() * 1e12 <= actual.abs().min(expected.abs())
    };
    assert!(close, "left: {actual:?}, right: {expected:?}");
}

fn ws(id: i64, name: &str, monitor: Option<&str>) -> Workspace {
    Workspace {
        id,
        name: Some(name.to_string()),
        monitor: monitor.map(String::from),
    }
}

fn pending_ids(ids: &[i64]) -> Vec<PendingDesk> {
    ids.iter()
        .map(|id| PendingDesk {
            id: *id,
            ..PendingDesk::default()
        })
        .collect()
}

// The add-desk buttons make the next free number past each end of the row, up to 10.
#[test]
fn side_desk_ids() {
    let side = |row: &[i64], workspaces: &[Workspace], pending: &[PendingDesk], side| {
        recents_layout::side_desk_id(row, workspaces, pending, side, None)
    };
    assert_eq!(side(&[4, 3], &[], &[], Side::Left), 2);
    assert_eq!(side(&[4, 3], &[], &[], Side::Right), 5);
    assert_eq!(
        side(&[2, 1], &[], &[], Side::Left),
        0,
        "the row starts at 1"
    );
    assert_eq!(
        side(&[10, 9], &[], &[], Side::Right),
        0,
        "the row ends at 10"
    );
    assert_eq!(side(&[12], &[], &[], Side::Right), 0, "past 10 already");
    // Numbers another monitor's workspaces or a desk not yet opened have are passed over.
    assert_eq!(
        side(
            &[3],
            &[ws(4, "4", None), ws(5, "5", None)],
            &[],
            Side::Right
        ),
        6
    );
    assert_eq!(
        side(&[3], &[ws(2, "2", None)], &pending_ids(&[1]), Side::Left),
        0
    );
    assert_eq!(side(&[9], &[ws(10, "10", None)], &[], Side::Right), 0);
    assert_eq!(
        side(&[3], &[ws(-98, "special:scratch", None)], &[], Side::Right),
        4
    );
    // An empty row: the right button makes the lowest free number, the left one shows nothing.
    assert_eq!(side(&[], &[ws(1, "1", None)], &[], Side::Right), 2);
    assert_eq!(side(&[], &[], &[], Side::Left), 0);
}

fn workspaces() -> Vec<Workspace> {
    vec![
        ws(1, "1", Some("DP-1")),
        ws(2, "2", Some("DP-1")),
        ws(3, "3", Some("HDMI-A-1")),
        ws(4, "mail", Some("DP-1")),
        ws(5, "5", Some("DP-1")),
        ws(-98, "special:scratch", Some("DP-1")),
    ]
}

fn windows() -> Vec<Window> {
    let window = |address: &str, workspace, focus_history_id| Window {
        address: address.to_string(),
        workspace,
        focus_history_id: Some(focus_history_id),
        ..Window::default()
    };
    vec![
        window("a", 1, 3),
        window("b", 2, 1),
        window("c", 3, 0),
        window("d", 4, 2),
        window("e", -98, 4),
        Window {
            floating: true,
            ..window("f", 2, 5)
        },
        window("g", 2, 6),
        Window {
            hidden: true,
            ..window("h", 1, 7)
        },
    ]
}

fn ids_of(desks: &[Desk]) -> Vec<i64> {
    desks.iter().map(|desk| desk.id).collect()
}

fn keys_of(desks: &[Desk]) -> Vec<&str> {
    desks.iter().map(|desk| desk.key.as_str()).collect()
}

fn addresses(desk: &Desk) -> Vec<&str> {
    desk.windows
        .iter()
        .map(|window| window.address.as_str())
        .collect()
}

#[test]
fn desks_of_a_monitor_by_number() {
    // Workspace 5 is active and empty; 1, 2 and 4 have windows; 3 is another monitor's, the scratchpad no desk. The
    // highest number first: the row reads from 1 at the left.
    let desks = recents_layout::desks(&workspaces(), &windows(), "DP-1", 5, &[], &[]);
    assert_eq!(ids_of(&desks), [5, 4, 2, 1]);
    assert!(desks[0].current);
    assert_eq!(desks[0].windows.len(), 0);
    assert_eq!(desks[1].name, "mail");
    assert_eq!(addresses(&desks[3]), ["a"]);
}

#[test]
fn windows_stack_from_the_bottom() {
    let desks = recents_layout::desks(&workspaces(), &windows(), "DP-1", 2, &[], &[]);
    let desk = desks.iter().find(|entry| entry.id == 2).unwrap();
    // Tiled under floating, older under newer.
    assert_eq!(addresses(desk), ["g", "b", "f"]);
    assert_close(desk.last_active, 1.0);
}

#[test]
fn empty_inactive_workspace_is_no_desk() {
    let desks = recents_layout::desks(&workspaces(), &windows(), "DP-1", 1, &[], &[]);
    assert_eq!(ids_of(&desks), [4, 2, 1]);
}

#[test]
fn new_desks_stand_by_their_numbers() {
    let pending = [
        PendingDesk {
            key: "new:1".to_string(),
            token: 1,
            id: 6,
            screen: None,
        },
        PendingDesk {
            key: "new:2".to_string(),
            token: 2,
            id: 7,
            screen: None,
        },
    ];
    let desks = recents_layout::desks(&workspaces(), &windows(), "DP-1", 2, &pending, &[]);
    assert_eq!(
        keys_of(&desks),
        [
            "new:2",
            "new:1",
            "workspace:4",
            "workspace:2",
            "workspace:1"
        ]
    );
    assert!(desks[0].pending);
    // Once its workspace is there, a new desk is that workspace's.
    let mut made = workspaces();
    made.push(ws(6, "6", Some("DP-1")));
    let after = recents_layout::desks(&made, &windows(), "DP-1", 6, &pending, &[]);
    assert_eq!(
        keys_of(&after),
        [
            "new:2",
            "workspace:6",
            "workspace:4",
            "workspace:2",
            "workspace:1"
        ]
    );
    // A desk made below the lowest stands at the left end.
    let below = recents_layout::desks(
        &[ws(3, "3", Some("DP-1"))],
        &[],
        "DP-1",
        3,
        &[PendingDesk {
            key: "new:3".to_string(),
            token: 3,
            id: 2,
            screen: None,
        }],
        &[],
    );
    assert_eq!(ids_of(&below), [3, 2]);
}

#[test]
fn dismissed_desks_are_left_out() {
    let desks = recents_layout::desks(
        &workspaces(),
        &windows(),
        "DP-1",
        2,
        &[],
        &["workspace:4".to_string()],
    );
    assert_eq!(ids_of(&desks), [2, 1]);
}

#[test]
fn new_workspace_id_is_the_lowest_free_number() {
    let new_id = |workspaces: &[Workspace], pending: &[i64]| {
        recents_layout::new_workspace_id(workspaces, &pending_ids(pending), None)
    };
    assert_eq!(new_id(&workspaces(), &[]), 6);
    assert_eq!(new_id(&[], &[]), 1);
    // Desks made and not yet opened keep their numbers: 6 and 7 are taken, 8 is next, and a gap is filled first.
    assert_eq!(new_id(&workspaces(), &[6, 7]), 8);
    assert_eq!(new_id(&workspaces(), &[9]), 6);
    // An empty workspace is destroyed once it is left: desks 1 and 3 left, the next is Desktop 2, not 4.
    let gap = [ws(1, "", Some("DP-1")), ws(3, "", Some("DP-1"))];
    assert_eq!(new_id(&gap, &[]), 2);
    assert_eq!(new_id(&gap, &[2]), 4);
    // The scratchpad's negative id takes no number; another monitor's workspace takes its own.
    assert_eq!(
        new_id(
            &[ws(-98, "", Some("DP-1")), ws(1, "", Some("HDMI-A-1"))],
            &[]
        ),
        2
    );
    assert_eq!(
        recents_layout::lowest_free_id(&HashSet::from([1, 2, 4]), None),
        3
    );
    assert_eq!(recents_layout::lowest_free_id(&HashSet::from([2]), None), 1);
}

#[test]
fn empty_desks_numbered_as_a_user_expects() {
    // The numbering the way the overview plays it: desk 1 has a window; a desk is made with the lowest free number,
    // opened, and left behind empty for the next one, which makes the compositor destroy it. The numbers alternate
    // between 2 and 3 and never climb.
    let desk_ws = |id: i64| ws(id, &id.to_string(), Some("DP-1"));
    let mut existing = vec![desk_ws(1), desk_ws(2)];
    let mut seen = Vec::new();
    for _ in 0..8 {
        let id = recents_layout::new_workspace_id(&existing, &[], None);
        seen.push(id);
        existing = vec![desk_ws(1), desk_ws(id)];
    }
    assert_eq!(seen, [3, 2, 3, 2, 3, 2, 3, 2]);
    // Left for desk 1 instead, the empty one is gone and the next desk is 2 again.
    assert_eq!(
        recents_layout::new_workspace_id(&[desk_ws(1)], &[], None),
        2
    );
}

#[test]
fn pending_desks_open_under_the_number_they_show() {
    let entry = |key: &str, token, id, screen: &str| PendingDesk {
        key: key.to_string(),
        token,
        id,
        screen: Some(screen.to_string()),
    };
    let entries = [
        entry("new:1", 1, 3, "DP-1"),
        entry("new:2", 2, 4, "DP-1"),
        entry("new:3", 3, 5, "HDMI-A-1"),
    ];
    let base = vec![ws(1, "1", Some("DP-1")), ws(2, "2", Some("HDMI-A-1"))];
    let ids = |list: &[PendingDesk]| list.iter().map(|entry| entry.id).collect::<Vec<_>>();
    // Nothing in the way: every desk keeps the number it was made with.
    assert_eq!(
        ids(&recents_layout::resolve_pending(&base, &entries, None)),
        [3, 4, 5]
    );
    // The other monitor goes to workspace 3: the first desk takes the lowest free number (1 and 2 are workspaces,
    // 4 and 5 other desks'), the rest stay.
    let mut taken = base.clone();
    taken.push(ws(3, "3", Some("HDMI-A-1")));
    let resolved = recents_layout::resolve_pending(&taken, &entries, None);
    assert_eq!(ids(&resolved), [6, 4, 5]);
    let keys: Vec<&str> = resolved.iter().map(|entry| entry.key.as_str()).collect();
    assert_eq!(keys, ["new:1", "new:2", "new:3"]);
    // The desk shows that number (desks() takes the resolved entries), so it is the one it opens under.
    let own: Vec<PendingDesk> = resolved
        .iter()
        .filter(|entry| entry.screen.as_deref() == Some("DP-1"))
        .cloned()
        .collect();
    let shown = recents_layout::desks(&taken, &[], "DP-1", 1, &own, &[]);
    let mut names: Vec<&str> = shown
        .iter()
        .filter(|desk| desk.pending)
        .map(|desk| desk.name.as_str())
        .collect();
    names.sort();
    assert_eq!(names, ["4", "6"]);
    // Two displaced at once never share a number, nor take a number another desk was made with.
    let mut crowded = taken.clone();
    crowded.push(ws(4, "4", Some("DP-2")));
    crowded.push(ws(5, "5", Some("DP-2")));
    let resolved_ids = ids(&recents_layout::resolve_pending(&crowded, &entries, None));
    assert_eq!(resolved_ids.iter().collect::<HashSet<_>>().len(), 3);
    assert!(
        resolved_ids
            .iter()
            .all(|id| !crowded.iter().any(|ws| ws.id == *id)),
        "{resolved_ids:?}"
    );
    assert_eq!(resolved_ids, [6, 7, 8]);
}

#[test]
fn pending_desk_with_its_workspace_on_its_monitor_is_that_desk() {
    let entries = [PendingDesk {
        key: "new:1".to_string(),
        token: 1,
        id: 3,
        screen: Some("DP-1".to_string()),
    }];
    let made = [ws(3, "3", Some("DP-1"))];
    assert_eq!(recents_layout::resolve_pending(&made, &entries, None), []);
}

#[test]
fn miniature() {
    assert_eq!(
        recents_layout::miniature(&Rect::new(100.0, 50.0, 800.0, 600.0), 0.5),
        Rect::new(50.0, 25.0, 400.0, 300.0)
    );
}

// ---- HyperWM's own tests ---------------------------------------------------------------------------------------------

fn range(first: i64, last: i64) -> Range {
    Range { first, last }
}

fn window(address: &str, workspace: i64, focus_history_id: Option<i64>) -> Window {
    Window {
        address: address.to_string(),
        workspace,
        focus_history_id,
        ..Window::default()
    }
}

#[test]
fn the_highest_number_a_button_makes_is_ten() {
    assert_eq!(MAX_DESK, 10);
}

#[test]
fn a_monitors_range_is_used_when_valid_else_one_to_ten() {
    assert_eq!(
        recents_layout::desk_range(Some(&range(11, 20))),
        range(11, 20)
    );
    // One number is a range too (`last >= first`).
    assert_eq!(recents_layout::desk_range(Some(&range(5, 5))), range(5, 5));
    assert_eq!(recents_layout::desk_range(None), range(1, 10));
    // A range that starts at 0 or below, or ends before it starts, is no range.
    assert_eq!(recents_layout::desk_range(Some(&range(0, 5))), range(1, 10));
    assert_eq!(
        recents_layout::desk_range(Some(&range(-3, 5))),
        range(1, 10)
    );
    assert_eq!(recents_layout::desk_range(Some(&range(8, 7))), range(1, 10));
}

#[test]
fn special_workspaces_are_named_special() {
    assert!(ws(-98, "special:scratch", None).is_special());
    assert!(!ws(1, "1", None).is_special());
    assert!(!ws(1, "my special:thing", None).is_special());
    assert!(
        !Workspace::default().is_special(),
        "no name is no special workspace"
    );
}

#[test]
fn side_desk_ids_stay_within_a_given_range_and_ignore_foreign_row_ends() {
    let second = range(11, 20);
    let side = |row: &[i64], pending: &[PendingDesk], side| {
        recents_layout::side_desk_id(row, &[], pending, side, Some(&second))
    };
    // A free number in the middle of the range, below the row's lowest.
    assert_eq!(side(&[15, 14], &[], Side::Left), 13);
    // The left button skips taken numbers downwards and stops at the range's first.
    assert_eq!(side(&[13], &pending_ids(&[12]), Side::Left), 11);
    assert_eq!(side(&[13], &pending_ids(&[12, 11]), Side::Left), 0);
    // The right button skips taken numbers upwards and stops at the range's last.
    assert_eq!(side(&[18], &pending_ids(&[19]), Side::Right), 20);
    assert_eq!(side(&[18], &pending_ids(&[19, 20]), Side::Right), 0);
    // Without own desks the range's first is the right button's number; the left one shows nothing.
    assert_eq!(side(&[], &[], Side::Right), 11);
    assert_eq!(
        side(&[1, 2], &[], Side::Left),
        0,
        "desks outside the range are not the row's"
    );
    assert_eq!(side(&[1, 2], &[], Side::Right), 11);
    // Desks with numbers outside the range are `taken` anyway, but never the row's ends.
    assert_eq!(side(&[11, 12, 3], &[], Side::Right), 13);
}

#[test]
fn side_desk_ids_ignore_zero_and_negative_row_numbers() {
    let side = |row: &[i64], side| recents_layout::side_desk_id(row, &[], &[], side, None);
    // 0 and negative ids are no desks of a row (`id > 0`).
    assert_eq!(side(&[0, -5], Side::Left), 0);
    assert_eq!(side(&[0, -5], Side::Right), 1);
    assert_eq!(side(&[-98, 4], Side::Right), 5);
}

#[test]
fn a_window_without_an_address_or_on_another_workspace_is_no_desk_member() {
    let list = [
        window("", 1, Some(0)),
        window("a", 2, Some(0)),
        window("b", 1, Some(1)),
    ];
    let desks = recents_layout::desks(&workspaces(), &list, "DP-1", 1, &[], &[]);
    let one = desks.iter().find(|desk| desk.id == 1).unwrap();
    assert_eq!(addresses(one), ["b"]);
}

#[test]
fn windows_stack_by_layer_then_rank_with_unknown_ranks_at_the_bottom() {
    let list = [
        Window {
            fullscreen: true,
            ..window("full", 1, Some(9))
        },
        Window {
            floating: true,
            ..window("float", 1, Some(0))
        },
        window("tiled new", 1, Some(1)),
        window("tiled old", 1, Some(8)),
        window("unknown", 1, None),
        window("negative", 1, Some(-1)),
    ];
    let desks = recents_layout::desks(&workspaces(), &list, "DP-1", 1, &[], &[]);
    let one = desks.iter().find(|desk| desk.id == 1).unwrap();
    // Layer 0 from the oldest to the newest, unknown ranks last (the oldest) and keeps the list order among themselves,
    // then the floating one, the fullscreen one on top.
    assert_eq!(
        addresses(one),
        [
            "unknown",
            "negative",
            "tiled old",
            "tiled new",
            "float",
            "full"
        ]
    );
    // The most recently used window of the desk: the floating one's rank 0.
    assert_close(one.last_active, 0.0);
}

#[test]
fn a_desk_whose_windows_are_all_unknown_was_never_active() {
    let list = [window("x", 2, None), window("y", 2, Some(-4))];
    let desks = recents_layout::desks(&workspaces(), &list, "DP-1", 1, &[], &[]);
    let two = desks.iter().find(|desk| desk.id == 2).unwrap();
    assert_eq!(two.last_active, f64::INFINITY);
    assert_eq!(addresses(two), ["x", "y"]);
    assert!(!two.current);
}

#[test]
fn desk_names_come_from_the_workspace_else_its_number() {
    let own = [
        Workspace {
            id: 7,
            name: None,
            monitor: Some("DP-1".to_string()),
        },
        ws(8, "work", Some("DP-1")),
    ];
    let desks = recents_layout::desks(&own, &[], "DP-1", 7, &[], &[]);
    assert_eq!(ids_of(&desks), [7]);
    assert_eq!(desks[0].name, "7");
    assert_eq!(desks[0].key, "workspace:7");
    let both = recents_layout::desks(&own, &[window("a", 8, Some(0))], "DP-1", 7, &[], &[]);
    assert_eq!(
        both.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
        ["work", "7"]
    );
}

#[test]
fn workspaces_of_another_monitor_or_without_one_are_no_desks_here() {
    let list = [
        ws(1, "1", Some("DP-1")),
        ws(2, "2", Some("DP-2")),
        ws(3, "3", None),
    ];
    let desks = recents_layout::desks(&list, &[], "DP-1", -1, &[], &[]);
    assert!(
        desks.is_empty(),
        "no active workspace and no windows: nothing"
    );
    let active = recents_layout::desks(&list, &[], "DP-1", 1, &[], &[]);
    assert_eq!(ids_of(&active), [1]);
    assert!(recents_layout::desks(&list, &[], "DP-3", 1, &[], &[]).is_empty());
}

#[test]
fn desks_of_equal_rank_sort_by_number_and_pending_comes_after_the_same_number() {
    // Two real desks with no windows and no activity: one current, the other held by a window of unknown rank. The
    // final order is by number whatever the intermediate one was.
    let list = [ws(2, "2", Some("DP-1")), ws(9, "9", Some("DP-1"))];
    let windows = [window("a", 2, None), window("b", 9, None)];
    let desks = recents_layout::desks(&list, &windows, "DP-1", 9, &[], &[]);
    assert_eq!(ids_of(&desks), [9, 2]);
    // A pending entry with a number that no own workspace has, in the same list as an own workspace of another number:
    // the pending one stands by its number.
    let pending = [PendingDesk {
        key: "new:5".to_string(),
        token: 5,
        id: 4,
        screen: None,
    }];
    let with = recents_layout::desks(&list, &windows, "DP-1", 9, &pending, &[]);
    assert_eq!(keys_of(&with), ["workspace:9", "new:5", "workspace:2"]);
    assert!(with[1].pending);
    assert_eq!(with[1].name, "4");
    assert!(!with[1].current);
    assert!(with[1].windows.is_empty());
    assert_eq!(with[1].last_active, f64::INFINITY);
}

#[test]
fn a_pending_desk_with_a_workspace_of_its_number_on_this_monitor_is_dropped_and_a_dismissed_one_stays_out()
 {
    let list = [ws(2, "2", Some("DP-1"))];
    let pending = [
        PendingDesk {
            key: "new:1".to_string(),
            token: 1,
            id: 2,
            screen: None,
        },
        PendingDesk {
            key: "new:2".to_string(),
            token: 2,
            id: 3,
            screen: None,
        },
    ];
    let desks = recents_layout::desks(&list, &[], "DP-1", 2, &pending, &[]);
    assert_eq!(keys_of(&desks), ["new:2", "workspace:2"]);
    let dismissed = recents_layout::desks(&list, &[], "DP-1", 2, &pending, &["new:2".to_string()]);
    assert_eq!(keys_of(&dismissed), ["workspace:2"]);
    // Even the running desk can be dismissed, as the shell's filter takes every key.
    let all = recents_layout::desks(
        &list,
        &[],
        "DP-1",
        2,
        &pending,
        &["workspace:2".to_string(), "new:2".to_string()],
    );
    assert!(all.is_empty());
}

#[test]
fn the_pending_desks_of_the_same_number_stand_in_reverse_made_order() {
    // The shell reverses the pending list before the stable sort: of two entries with the same number the later one
    // comes first.
    let pending = [
        PendingDesk {
            key: "new:1".to_string(),
            token: 1,
            id: 6,
            screen: None,
        },
        PendingDesk {
            key: "new:2".to_string(),
            token: 2,
            id: 6,
            screen: None,
        },
    ];
    let desks = recents_layout::desks(&[], &[], "DP-1", -1, &pending, &[]);
    assert_eq!(keys_of(&desks), ["new:2", "new:1"]);
}

#[test]
fn a_range_makes_the_new_number_stay_inside_it_and_a_full_range_falls_back_to_one() {
    let second = range(11, 13);
    let own = |ids: &[i64]| -> Vec<Workspace> {
        ids.iter()
            .map(|id| ws(*id, &id.to_string(), Some("DP-2")))
            .collect()
    };
    assert_eq!(
        recents_layout::new_workspace_id(&own(&[]), &[], Some(&second)),
        11
    );
    assert_eq!(
        recents_layout::new_workspace_id(&own(&[11, 13]), &[], Some(&second)),
        12
    );
    assert_eq!(
        recents_layout::new_workspace_id(&own(&[11]), &pending_ids(&[12, 13]), Some(&second)),
        1
    );
    // The fallback is the lowest from 1, not the range's end plus one.
    assert_eq!(
        recents_layout::new_workspace_id(&own(&[11, 12, 13, 1, 2]), &[], Some(&second)),
        3
    );
    assert_eq!(
        recents_layout::lowest_free_id(&HashSet::from([11, 12]), Some(&second)),
        13
    );
    assert_eq!(recents_layout::lowest_free_id(&HashSet::new(), None), 1);
}

#[test]
fn displaced_pending_desks_fill_the_lowest_free_numbers_of_their_monitors_ranges_in_order() {
    let entry = |token: i64, id, screen: &str| PendingDesk {
        key: format!("new:{token}"),
        token,
        id,
        screen: Some(screen.to_string()),
    };
    // Workspaces 3 and 12 of other monitors take two numbers the desks were made with.
    let taken = [
        ws(3, "3", Some("DP-9")),
        ws(12, "12", Some("DP-9")),
        ws(1, "1", Some("DP-1")),
    ];
    let entries = [
        entry(1, 3, "DP-1"),
        entry(2, 12, "DP-2"),
        entry(3, 4, "DP-1"),
        entry(4, 3, "DP-2"),
    ];
    let range_of = |screen: Option<&str>| match screen {
        Some("DP-1") => Some(range(1, 10)),
        Some("DP-2") => Some(range(11, 20)),
        _ => None,
    };
    let resolved = recents_layout::resolve_pending(&taken, &entries, Some(&range_of));
    // new:3 keeps 4 (free); new:1 (3 is taken) gets the lowest free of 1..=10 (1 is a workspace, 2 free); new:2 gets the
    // lowest free of 11..=20 (11); new:4 (3 taken, 2 now taken too) the next free of 11..=20 (12 is a workspace: 13).
    assert_eq!(
        resolved
            .iter()
            .map(|e| (e.key.as_str(), e.id))
            .collect::<Vec<_>>(),
        [("new:1", 2), ("new:2", 11), ("new:3", 4), ("new:4", 13)]
    );
    // The screens and tokens are kept.
    assert_eq!(resolved[3].screen.as_deref(), Some("DP-2"));
    assert_eq!(resolved[3].token, 4);
}

#[test]
fn an_entry_without_a_known_range_takes_the_lowest_free_number_from_one() {
    let entries = [PendingDesk {
        key: "new:1".to_string(),
        token: 1,
        id: 2,
        screen: Some("DP-1".to_string()),
    }];
    let taken = [ws(2, "2", Some("DP-2")), ws(1, "1", Some("DP-2"))];
    let range_of = |_: Option<&str>| None;
    let resolved = recents_layout::resolve_pending(&taken, &entries, Some(&range_of));
    assert_eq!(resolved[0].id, 3);
    // An entry without a screen never matches a workspace's monitor `Some(_)`; it keeps its number if free.
    let free = [PendingDesk {
        key: "new:2".to_string(),
        token: 2,
        id: 5,
        screen: None,
    }];
    assert_eq!(
        recents_layout::resolve_pending(&taken, &free, None)[0].id,
        5
    );
    // A workspace without a monitor and an entry without a screen are the same place (`None == None`).
    let nowhere = [ws(5, "5", None)];
    assert!(recents_layout::resolve_pending(&nowhere, &free, None).is_empty());
}

#[test]
fn a_miniature_scales_every_component() {
    assert_eq!(
        recents_layout::miniature(&Rect::new(-10.0, 4.0, 0.0, 300.0), 0.25),
        Rect::new(-2.5, 1.0, 0.0, 75.0)
    );
    assert_eq!(
        recents_layout::miniature(&Rect::new(1.0, 2.0, 3.0, 4.0), 0.0),
        Rect::new(0.0, 0.0, 0.0, 0.0)
    );
}
