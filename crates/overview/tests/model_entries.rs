// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/desk_tile.rs (the test `labels_name_numeric_desks`: `desk_label`; its last lines,
//   which read a tile's label and chip, belong to the tile's state in tests/desk_tile_state.rs and tests/chrome.rs)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// The tests after the marker are HyperWM's own (docs/OVERVIEW.md section 12.6): `window_list`'s placement and its empty
// list without a monitor, `join`, `current_index`, `recent_window_on`, the hidden windows (hide, prune, "*"), the
// label's edge cases. Expected values from the shell's code: recents_window.rs' `windowList`, `desks`, `currentIndex`,
// `hideWindow`, the prune and `recentWindowOn`, and desk_tile.rs' miniature visibility.
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12.

mod support;

use std::time::Duration;

use hyperwm_overview::geometry::{Point, Size};
use hyperwm_overview::model::desks::{Desk, Window};
use hyperwm_overview::model::entries::{
    DeskEntry, HiddenWindow, HiddenWindows, WindowEntry, current_index, desk_label, empty_desk,
    join, recent_window_on, window_list,
};
use hyperwm_overview::model::{Model, MonitorInfo, WindowInfo};
use hyperwm_overview::time::Time;

#[test]
fn labels_name_numeric_desks() {
    // /^-?\d+$/.test(name) ? qsTr("Desktop %1").arg(name) : name
    assert_eq!(desk_label("3"), "Desktop 3");
    assert_eq!(desk_label("-98"), "Desktop -98");
    assert_eq!(desk_label("work"), "work");
    assert_eq!(desk_label("1a"), "1a");
    assert_eq!(desk_label(""), "");
    assert_eq!(desk_label("-"), "-");
}

// ---- HyperWM's own tests ---------------------------------------------------------------------------------------------

fn ms(value: u64) -> Time {
    Duration::from_millis(value)
}

fn monitor(name: &str, origin: Point) -> MonitorInfo {
    MonitorInfo {
        name: name.to_owned(),
        origin,
        profile: support::profile(),
        active_workspace: 1,
        shell_overlay_open: false,
        home: false,
    }
}

fn model(monitors: Vec<MonitorInfo>, windows: Vec<WindowInfo>) -> Model {
    Model {
        monitors,
        windows,
        ..Model::default()
    }
}

fn info(address: &str, workspace: i64, at: Point, size: Size) -> WindowInfo {
    WindowInfo {
        address: address.to_owned(),
        workspace,
        at,
        size,
        ..WindowInfo::default()
    }
}

fn window(address: &str, workspace: i64, focus_history_id: Option<i64>) -> Window {
    Window {
        address: address.to_owned(),
        workspace,
        focus_history_id,
        ..Window::default()
    }
}

fn entry(address: &str, workspace: i64, focus_history_id: Option<i64>) -> WindowEntry {
    WindowEntry {
        window: window(address, workspace, focus_history_id),
        ..WindowEntry::default()
    }
}

#[test]
fn labels_of_numbers_names_and_odd_text() {
    assert_eq!(desk_label("0"), "Desktop 0");
    assert_eq!(desk_label("-0"), "Desktop -0");
    assert_eq!(desk_label("007"), "Desktop 007");
    assert_eq!(desk_label("10"), "Desktop 10");
    // One leading minus only; nothing else around the digits.
    assert_eq!(desk_label("--3"), "--3");
    assert_eq!(desk_label("+3"), "+3");
    assert_eq!(desk_label("3 "), "3 ");
    assert_eq!(desk_label(" 3"), " 3");
    assert_eq!(desk_label("- 3"), "- 3");
    assert_eq!(desk_label("3.5"), "3.5");
    // `$` in JavaScript matches only at the very end: a trailing newline does not make a number.
    assert_eq!(desk_label("3\n"), "3\n");
    // `\d` is ASCII; the minus is the ASCII hyphen.
    assert_eq!(desk_label("\u{0663}"), "\u{0663}");
    assert_eq!(desk_label("\u{2212}3"), "\u{2212}3");
    assert_eq!(desk_label("special:scratch"), "special:scratch");
}

#[test]
fn window_list_places_windows_in_the_monitors_work_area() {
    // A monitor to the right of the first: its origin is (1280, 100); the fixture's work area starts at (7, 24).
    let monitors = vec![
        monitor("DP-1", Point::new(0.0, 0.0)),
        monitor("DP-2", Point::new(1280.0, 100.0)),
    ];
    let windows = vec![
        info(
            "aa",
            1,
            Point::new(1280.0 + 7.0 + 120.0, 100.0 + 24.0 + 50.0),
            Size::new(640.0, 400.0),
        ),
        info("bb", 2, Point::new(0.0, 0.0), Size::new(10.0, 20.0)),
    ];
    let model = model(monitors, windows);
    let on_second = window_list(&model, model.monitors.get(1));
    assert_eq!(on_second.len(), 2);
    assert_eq!((on_second[0].x, on_second[0].y), (120.0, 50.0));
    assert_eq!((on_second[0].width, on_second[0].height), (640.0, 400.0));
    // A window that is elsewhere is placed all the same, outside the area, on the negative side here.
    assert_eq!((on_second[1].x, on_second[1].y), (-1287.0, -124.0));
    // The same windows on the first monitor.
    let on_first = window_list(&model, model.monitors.first());
    assert_eq!(
        (on_first[0].x, on_first[0].y),
        (1280.0 + 120.0, 100.0 + 50.0)
    );
    assert_eq!((on_first[1].x, on_first[1].y), (-7.0, -24.0));
}

#[test]
fn window_list_is_empty_without_a_monitor() {
    let model = model(
        vec![monitor("DP-1", Point::default())],
        vec![info("aa", 1, Point::default(), Size::new(1.0, 1.0))],
    );
    assert!(window_list(&model, None).is_empty());
    assert_eq!(window_list(&model, model.monitors.first()).len(), 1);
    assert!(window_list(&Model::default(), None).is_empty());
}

#[test]
fn window_list_keeps_the_clients_order_and_what_each_entry_carries() {
    let windows = vec![
        WindowInfo {
            hidden: true,
            floating: true,
            fullscreen: true,
            focus_history_id: Some(4),
            class: "org.example.App".to_owned(),
            title: "Document".to_owned(),
            buffer: Some(Size::new(639.0, 400.0)),
            ..info("c0ffee", 3, Point::new(7.0, 24.0), Size::new(640.0, 400.0))
        },
        WindowInfo {
            focus_history_id: None,
            ..info("abc", -98, Point::new(8.0, 25.0), Size::new(1.0, 2.0))
        },
        info("", 1, Point::default(), Size::default()),
    ];
    let model = model(vec![monitor("DP-1", Point::default())], windows);
    let list = window_list(&model, model.monitors.first());
    assert_eq!(
        list.iter()
            .map(|e| e.window.address.as_str())
            .collect::<Vec<_>>(),
        ["c0ffee", "abc", ""],
        "one entry per client, in the compositor's order, windows without an address included"
    );
    assert_eq!(
        list[0],
        WindowEntry {
            window: Window {
                address: "c0ffee".to_owned(),
                workspace: 3,
                hidden: true,
                floating: true,
                fullscreen: true,
                focus_history_id: Some(4),
            },
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 400.0,
            app_id: "org.example.App".to_owned(),
            title: "Document".to_owned(),
            buffer: Some(Size::new(639.0, 400.0)),
        }
    );
    assert_eq!(list[1].window.workspace, -98);
    assert_eq!(list[1].window.focus_history_id, None);
    assert_eq!(list[1].buffer, None);
    assert_eq!((list[1].x, list[1].y), (1.0, 1.0));
}

fn desk(key: &str, id: i64, current: bool, windows: Vec<Window>) -> Desk {
    Desk {
        key: key.to_owned(),
        id,
        name: id.to_string(),
        pending: false,
        current,
        windows,
        last_active: 0.0,
    }
}

#[test]
fn join_gives_every_desk_the_entries_of_its_windows_in_the_desks_order() {
    let entries = [
        WindowEntry {
            x: 1.0,
            ..entry("a", 1, Some(0))
        },
        WindowEntry {
            x: 2.0,
            ..entry("b", 1, Some(1))
        },
        WindowEntry {
            x: 3.0,
            ..entry("c", 2, Some(2))
        },
    ];
    // The desk stacks b under a: its entries follow that order, not the list's.
    let desks = vec![
        desk("workspace:2", 2, false, vec![window("c", 2, Some(2))]),
        desk(
            "workspace:1",
            1,
            true,
            vec![window("b", 1, Some(1)), window("a", 1, Some(0))],
        ),
    ];
    let joined = join(desks.clone(), &entries);
    assert_eq!(joined.len(), 2);
    assert_eq!(joined[0].desk, desks[0]);
    assert_eq!(joined[1].desk, desks[1]);
    assert_eq!(joined[0].windows, [entries[2].clone()]);
    assert_eq!(joined[1].windows, [entries[1].clone(), entries[0].clone()]);
}

#[test]
fn join_drops_windows_without_an_entry_and_keeps_empty_desks() {
    let entries = [entry("a", 1, Some(0))];
    let desks = vec![
        desk(
            "workspace:1",
            1,
            true,
            vec![window("gone", 1, Some(1)), window("a", 1, Some(0))],
        ),
        desk("workspace:5", 5, false, Vec::new()),
    ];
    let joined = join(desks, &entries);
    assert_eq!(joined.len(), 2);
    assert_eq!(joined[0].windows, [entries[0].clone()]);
    // The desk itself still lists the window; only the entries are dropped.
    assert_eq!(joined[0].desk.windows.len(), 2);
    assert!(joined[1].windows.is_empty());
    assert!(join(Vec::new(), &entries).is_empty());
    assert!(
        join(
            vec![desk("workspace:1", 1, true, vec![window("a", 1, None)])],
            &[]
        )[0]
        .windows
        .is_empty()
    );
}

#[test]
fn join_takes_the_first_entry_of_an_address() {
    let entries = [
        WindowEntry {
            title: "first".to_owned(),
            ..entry("a", 1, Some(0))
        },
        WindowEntry {
            title: "second".to_owned(),
            ..entry("a", 1, Some(0))
        },
    ];
    let joined = join(
        vec![desk("workspace:1", 1, true, vec![window("a", 1, Some(0))])],
        &entries,
    );
    assert_eq!(joined[0].windows.len(), 1);
    assert_eq!(joined[0].windows[0].title, "first");
}

fn desk_entry(id: i64, current: bool) -> DeskEntry {
    DeskEntry {
        desk: desk(&format!("workspace:{id}"), id, current, Vec::new()),
        windows: Vec::new(),
    }
}

#[test]
fn the_current_index_is_the_current_desks_place_else_zero() {
    assert_eq!(
        current_index(&[
            desk_entry(3, false),
            desk_entry(2, true),
            desk_entry(1, false)
        ]),
        1
    );
    assert_eq!(
        current_index(&[desk_entry(3, false), desk_entry(1, false)]),
        0
    );
    assert_eq!(current_index(&[]), 0);
    // The first current one counts.
    assert_eq!(
        current_index(&[
            desk_entry(3, false),
            desk_entry(2, true),
            desk_entry(1, true)
        ]),
        1
    );
    assert_eq!(current_index(&[desk_entry(3, true)]), 0);
}

#[test]
fn the_recent_window_is_the_lowest_focus_rank_on_the_workspace() {
    let entries = [
        entry("old", 1, Some(5)),
        entry("newest", 1, Some(1)),
        entry("elsewhere", 2, Some(0)),
        entry("older", 1, Some(9)),
    ];
    assert_eq!(recent_window_on(&entries, 1), "newest");
    assert_eq!(recent_window_on(&entries, 2), "elsewhere");
    assert_eq!(recent_window_on(&entries, 3), "");
    assert_eq!(recent_window_on(&[], 1), "");
}

#[test]
fn the_recent_window_skips_hidden_and_unknown_ranks_and_the_first_of_a_tie_wins() {
    let hidden = WindowEntry {
        window: Window {
            hidden: true,
            ..window("hidden", 1, Some(0))
        },
        ..WindowEntry::default()
    };
    let entries = [
        hidden,
        entry("unknown", 1, None),
        entry("negative", 1, Some(-1)),
        entry("tie one", 1, Some(3)),
        entry("tie two", 1, Some(3)),
    ];
    assert_eq!(recent_window_on(&entries, 1), "tie one");
    // Only hidden or unranked windows: nothing.
    assert_eq!(recent_window_on(&entries[..3], 1), "");
    // Rank 0, the focused window, counts.
    assert_eq!(
        recent_window_on(&[entry("focused", 4, Some(0))], 4),
        "focused"
    );
}

#[test]
fn a_hidden_window_is_hidden_until_now_plus_ms() {
    let mut hidden = HiddenWindows::default();
    assert!(hidden.is_empty());
    hidden.hide("aa", "workspace:1", ms(10_000), 1000.0);
    assert!(!hidden.is_empty());
    assert_eq!(
        hidden.0["aa"],
        HiddenWindow {
            key: "workspace:1".to_owned(),
            until: ms(11_000),
        }
    );
    // The same address again replaces the entry (its key and its time).
    hidden.hide("aa", "*", ms(10_500), 2500.0);
    assert_eq!(hidden.0.len(), 1);
    assert_eq!(
        hidden.0["aa"],
        HiddenWindow {
            key: "*".to_owned(),
            until: ms(13_000),
        }
    );
}

#[test]
fn prune_keeps_the_entries_that_end_after_now() {
    let mut hidden = HiddenWindows::default();
    hidden.hide("a", "workspace:1", ms(0), 1000.0);
    hidden.hide("b", "workspace:1", ms(0), 2500.0);
    hidden.hide("c", "*", ms(0), 1500.0);
    hidden.prune(ms(999));
    assert_eq!(hidden.0.len(), 3);
    // `until > now`: at the deadline itself the entry is gone.
    hidden.prune(ms(1000));
    assert_eq!(hidden.0.keys().collect::<Vec<_>>(), ["b", "c"]);
    hidden.prune(ms(1499));
    assert_eq!(hidden.0.len(), 2);
    hidden.prune(ms(1500));
    assert_eq!(hidden.0.keys().collect::<Vec<_>>(), ["b"]);
    hidden.prune(ms(2500));
    assert!(hidden.is_empty());
    // Pruning nothing is fine.
    hidden.prune(ms(9999));
    assert!(hidden.is_empty());
}

#[test]
fn a_window_is_hidden_on_its_desk_or_everywhere_with_a_star() {
    let mut hidden = HiddenWindows::default();
    hidden.hide("left", "workspace:1", ms(0), 1000.0);
    hidden.hide("closed", "*", ms(0), 2500.0);
    // Hidden from the desk it left, as the shell shows it elsewhere.
    assert!(hidden.hides("left", "workspace:1"));
    assert!(
        !hidden.hides("left", "workspace:9"),
        "hidden from another desk only"
    );
    assert!(!hidden.hides("left", "new:1"));
    // "*" hides it everywhere.
    assert!(hidden.hides("closed", "workspace:1"));
    assert!(hidden.hides("closed", "workspace:9"));
    assert!(hidden.hides("closed", "new:4"));
    // A window that was never hidden, or whose entry ran out.
    assert!(!hidden.hides("other", "workspace:1"));
    hidden.prune(ms(5000));
    assert!(!hidden.hides("closed", "workspace:1"));
    assert!(!hidden.hides("left", "workspace:1"));
}

#[test]
fn hiding_takes_no_account_of_an_expired_entry_until_it_is_pruned() {
    // `hides` reads the map as it is: the prune (every 500 ms) removes what ran out.
    let mut hidden = HiddenWindows::default();
    hidden.hide("a", "*", ms(0), 100.0);
    assert!(hidden.hides("a", "workspace:1"));
    hidden.prune(ms(100));
    assert!(!hidden.hides("a", "workspace:1"));
}

#[test]
fn a_negative_or_nan_duration_hides_for_no_time() {
    let mut hidden = HiddenWindows::default();
    hidden.hide("a", "*", ms(500), -10.0);
    hidden.hide("b", "*", ms(500), f64::NAN);
    assert_eq!(hidden.0["a"].until, ms(500));
    assert_eq!(hidden.0["b"].until, ms(500));
    hidden.prune(ms(500));
    assert!(hidden.is_empty());
}

#[test]
fn an_empty_desk_has_its_number_for_a_name_and_no_windows() {
    let empty = empty_desk("workspace:4", 4);
    assert_eq!(empty.desk.key, "workspace:4");
    assert_eq!(empty.desk.id, 4);
    assert_eq!(empty.desk.name, "4");
    assert!(!empty.desk.pending && !empty.desk.current);
    assert!(empty.desk.windows.is_empty() && empty.windows.is_empty());
    assert_eq!(desk_label(&empty.desk.name), "Desktop 4");
}
