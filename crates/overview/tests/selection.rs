// HyperWM: overview2-machine's tests of the selection (docs/OVERVIEW.md sections 13.1 items 2
// to 4, 13.2 items 1 to 3 and 8, 14.4.4, 14.5): the selected row and every row's selected cover, their following rules
// (the running desk's row with its focused window on opening, the running desk followed while opening, desks kept by
// key and a gone desk's row giving way to the row that takes its index, a gone cover giving way to its right
// neighbour or its left one when it was the last), the rows' and covers' scrolls following the selection, the running
// desk's row in view, `back`, and the rows kept by key. Expected values come from those sections and the fixture's
// model. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::overview::{ADD_ROW_KEY, HIDE_CLOSED_MS, Overview, Phase};

use support::{Fixture, SCREEN, client, workspace};

/// Workspaces 1 to 3 on SCREEN, 2 shown. Workspace 2 has the windows `l` at (0, 0), `m` at (300, 0) (focused) and
/// `r` at (600, 0): their centres' x order them l, m, r. Workspaces 1 and 3 have one window each (`a1`, `a3`).
/// Desks stand by number, the highest first: index 0 is workspace 3, 1 is 2 (running), 2 is 1.
fn desks(f: &mut Fixture) {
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
}

fn addresses(o: &Overview, index: i64) -> Vec<String> {
    o.row(index)
        .unwrap()
        .covers
        .iter()
        .map(|cover| cover.address.clone())
        .collect()
}

fn index_of(o: &Overview, id: i64) -> i64 {
    o.desks.iter().position(|desk| desk.desk.id == id).unwrap() as i64
}

#[test]
fn on_opening_the_running_desk_s_row_is_selected_with_its_focused_window() {
    let mut f = Fixture::new();
    desks(&mut f);
    let o = f.overview();
    assert_eq!(o.current_index, 1);
    assert_eq!(addresses(o, 1), ["l", "m", "r"]);
    f.open();
    let o = f.overview();
    assert_eq!(o.selected_row(), 1);
    assert_eq!(o.selected_cover(1), Some(1), "m, the focused window");
    assert_eq!(o.selected_window().as_deref(), Some("m"));
    // Every row faces its selected cover, and the rows' scroll is the running desk's row.
    assert_eq!(o.row(1).unwrap().scroll.value, 1.0);
    assert_eq!(o.rows_scroll.value, 1.0);
    // A row without covers selects nothing; a row's single window is its selected cover.
    assert_eq!(o.selected_cover(0), Some(0));
    assert_eq!(o.selected_cover(7), None);
    // Settled, the selection keeps the running desk's row by its key.
    assert_eq!(o.selection.row, o.desks[1].desk.key);
    assert!(o.running_row_in_view());
}

#[test]
fn while_opening_the_selection_follows_the_running_desk_and_open_it_stays() {
    let mut f = Fixture::new();
    desks(&mut f);
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    assert!(f.overview().follow_current);
    // The running desk changes while the overview opens: the selection and the rows go with it.
    f.set_model(|model| model.monitors[0].active_workspace = 3);
    let o = f.overview();
    assert_eq!(o.current_index as i64, index_of(o, 3));
    assert_eq!(o.selected_row(), index_of(o, 3));
    assert_eq!(o.rows_scroll.value, index_of(o, 3) as f64);
    f.advance(700);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open);
    let selected = o.selected_row();
    // Open, the running desk changing elsewhere moves neither the selection nor the rows.
    f.set_model(|model| model.monitors[0].active_workspace = 1);
    let o = f.overview();
    assert_eq!(o.selected_row(), selected);
    assert_eq!(o.rows_scroll.value, selected as f64);
    assert!(!o.running_row_in_view());
}

#[test]
fn selecting_rows_and_covers_scrolls_to_them_within_their_ends() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    // The add-desk row (workspace 4 free: the right add-desk number) is index -1, below index 0.
    assert_eq!(f.overview().right_desk_id, 4);
    assert_eq!((f.overview().first_row(), f.overview().last_row()), (-1, 2));
    f.call(|o, _| o.select_row(2));
    let o = f.overview();
    assert_eq!(o.selected_row(), 2);
    assert_eq!(o.selection.row, o.desks[2].desk.key);
    assert_eq!(o.rows_scroll.target, 2.0);
    assert!(o.rows_scroll.running());
    f.call(|o, _| o.select_row(9));
    assert_eq!(f.overview().selected_row(), 2, "clamped to the last row");
    f.call(|o, _| o.select_row(-5));
    let o = f.overview();
    assert_eq!(o.selected_row(), -1, "clamped to the add-desk row");
    assert_eq!(o.selection.row, ADD_ROW_KEY);
    assert_eq!(o.rows_scroll.target, -1.0);
    assert_eq!(o.selected_window(), None, "the add-desk row has no window");
    // The covers: the selected one comes to the middle, clamped to the row's covers.
    f.call(|o, _| {
        o.select_row(1);
        o.select_cover(1, 2);
    });
    let o = f.overview();
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert_eq!(o.row(1).unwrap().scroll.target, 2.0);
    f.call(|o, _| o.select_cover(1, 7));
    assert_eq!(f.overview().selected_cover(1), Some(2));
    f.call(|o, _| o.select_cover(9, 0));
    assert_eq!(
        f.overview().selected_cover(1),
        Some(2),
        "no such row: nothing"
    );
    // The springs come to rest on them.
    f.advance(1500);
    let o = f.overview();
    assert_eq!(o.rows_scroll.value, 1.0);
    assert_eq!(o.row(1).unwrap().scroll.value, 2.0);
    assert!(!o.animating());
}

#[test]
fn a_gone_cover_gives_way_to_its_right_neighbour_or_its_left_one_when_it_was_the_last() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    // m (the middle one, selected by focus) goes: r takes its index.
    f.call(|o, cx| o.hide_window(cx, "m", "*", 1000.0));
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["l", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert_eq!(o.selected_cover(1), Some(1));
    assert_eq!(
        o.row(1).unwrap().scroll.target,
        1.0,
        "r slides into the middle"
    );
    // r, now the last, goes: l, its left neighbour.
    f.call(|o, cx| o.hide_window(cx, "r", "*", 1000.0));
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["l"]);
    assert_eq!(o.selected_window().as_deref(), Some("l"));
    assert_eq!(o.row(1).unwrap().scroll.target, 0.0);
    // The last cover goes: the row has none.
    f.call(|o, cx| o.hide_window(cx, "l", "*", 1000.0));
    let o = f.overview();
    assert!(addresses(o, 1).is_empty());
    assert_eq!(o.selected_window(), None);
    // They come back after the hiding (pruned every 500 ms: by 1500 ms). The last cover going dropped the row's
    // selection, so the desk's most recently focused window, m, is selected again.
    f.advance(1600);
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["l", "m", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("m"));
    assert_eq!(o.row(1).unwrap().scroll.target, 1.0);
}

#[test]
fn a_cover_coming_or_going_beside_the_selected_one_keeps_it_in_the_middle() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    f.call(|o, _| o.select_cover(1, 2));
    f.advance(1500);
    assert_eq!(f.overview().row(1).unwrap().scroll.value, 2.0);
    // l (left of r) goes: r stays selected at index 1 now, and the row scrolls there.
    f.call(|o, cx| o.hide_window(cx, "l", "workspace:2", 1000.0));
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["m", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert_eq!(o.row(1).unwrap().scroll.target, 1.0);
    // Hidden from another desk only, a window stays.
    f.call(|o, cx| o.hide_window(cx, "m", "workspace:1", 1000.0));
    assert_eq!(addresses(f.overview(), 1), ["m", "r"]);
    // A new window left of the others: r moves to index 2, the row with it.
    f.set_model(|model| model.windows.push(client("n", 2, -400.0, 0.0, 5)));
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["n", "m", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert_eq!(o.row(1).unwrap().scroll.target, 2.0);
}

#[test]
fn closed_or_moved_windows_leave_their_rows_and_a_refusing_window_comes_back() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    f.call(|o, cx| o.close_cover(cx, "m"));
    assert_eq!(addresses(f.overview(), 1), ["l", "r"]);
    assert_eq!(f.overview().selected_window().as_deref(), Some("r"));
    // The window refuses to close: after HIDE_CLOSED_MS (2500 ms, pruned every 500 ms) its cover is back; the
    // selection stays on r, which it gave way to.
    assert_eq!(HIDE_CLOSED_MS, 2500.0);
    f.advance(2400);
    assert_eq!(addresses(f.overview(), 1), ["l", "r"]);
    f.advance(600);
    let o = f.overview();
    assert_eq!(addresses(o, 1), ["l", "m", "r"]);
    assert_eq!(o.selected_window().as_deref(), Some("r"));
    assert_eq!(o.row(1).unwrap().scroll.target, 2.0);
}

#[test]
fn a_gone_desk_s_row_gives_way_to_the_row_that_takes_its_index() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    // Workspace 3's row (index 0) selected; workspace 3 goes (its window closed, it is not shown): the row that takes
    // index 0, workspace 2's, is selected.
    f.call(|o, _| o.select_row(0));
    f.set_model(|model| {
        model.windows.retain(|window| window.address != "a3");
        model.workspaces.retain(|ws| ws.id != 3);
    });
    let o = f.overview();
    assert_eq!(o.desks.len(), 2);
    assert_eq!(o.selected_row(), 0);
    assert_eq!(o.selection.row, o.desks[0].desk.key);
    assert_eq!(o.desks[0].desk.id, 2);
    // The last row (workspace 1, index 1) selected and gone: clamped to the new last row.
    f.call(|o, _| o.select_row(1));
    f.set_model(|model| {
        model.windows.retain(|window| window.address != "a1");
        model.workspaces.retain(|ws| ws.id != 1);
    });
    let o = f.overview();
    assert_eq!(o.desks.len(), 1);
    assert_eq!(o.selected_row(), 0);
    assert_eq!(o.rows_scroll.target, 0.0);
}

#[test]
fn desks_coming_below_the_selected_row_keep_it_in_the_middle() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    let key = f.overview().selection.row.clone();
    let before = f.overview().rows_scroll.value;
    assert_eq!(before, 1.0);
    // Workspace 5 (a higher number: index 0) appears: the running desk's row moves to index 2, and the rows' scroll
    // with it, at once (nothing moves on screen).
    f.set_model(|model| {
        model.workspaces.push(workspace(5, SCREEN));
        model.windows.push(client("a5", 5, 0.0, 0.0, 6));
    });
    let o = f.overview();
    assert_eq!(o.selection.row, key);
    assert_eq!(o.selected_row(), 2);
    assert_eq!((o.rows_scroll.value, o.rows_scroll.target), (2.0, 2.0));
    assert!(!o.rows_scroll.running());
    // Gone again: back to index 1.
    f.set_model(|model| {
        model.workspaces.retain(|ws| ws.id != 5);
        model.windows.retain(|window| window.address != "a5");
    });
    let o = f.overview();
    assert_eq!(o.selected_row(), 1);
    assert_eq!((o.rows_scroll.value, o.rows_scroll.target), (1.0, 1.0));
}

#[test]
fn the_add_desk_row_selected_and_gone_gives_way_to_index_0() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    f.call(|o, _| o.select_row(-1));
    assert_eq!(f.overview().selected_row(), -1);
    // A rule limits the monitor to 1..=3: no free number, no add-desk row.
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
    let o = f.overview();
    assert_eq!(o.add_desk_side(), None);
    assert_eq!(o.first_row(), 0);
    assert_eq!(o.selected_row(), 0);
    assert_eq!(o.selection.row, o.desks[0].desk.key);
    assert!(o.add_row.is_none());
}

#[test]
fn back_selects_the_running_desk_s_row_first_then_returns_to_it() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    f.call(|o, _| o.select_row(2));
    assert!(!f.overview().running_row_in_view());
    f.call(|o, cx| o.back(cx));
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open, "the first back only selects");
    assert_eq!(o.selected_row(), 1);
    assert!(o.running_row_in_view());
    f.call(|o, cx| o.back(cx));
    assert_eq!(
        f.overview().phase,
        Phase::Launching,
        "the second returns to it"
    );
    f.advance(400);
    assert_eq!(f.overview().phase, Phase::Closed);
}

#[test]
fn rows_are_kept_by_key_with_their_scroll_and_new_rows_face_their_selected_cover() {
    let mut f = Fixture::new();
    desks(&mut f);
    f.open();
    f.call(|o, _| o.select_cover(1, 0));
    f.advance(1500);
    let key = f.overview().row(1).unwrap().key.clone();
    // A desk comes (workspace 4, index 0): workspace 2's row is the same row, at index 2, its scroll kept.
    f.set_model(|model| {
        model.workspaces.push(workspace(4, SCREEN));
        model.windows.push(client("x", 4, 0.0, 0.0, 7));
        model.windows.push(client("y", 4, 900.0, 0.0, 6));
    });
    let o = f.overview();
    let row = o.row(2).unwrap();
    assert_eq!(row.key, key);
    assert_eq!(row.index, 2);
    assert_eq!(row.scroll.value, 0.0);
    assert_eq!(o.selected_window().as_deref(), Some("l"));
    // The new row faces its most recently focused window (y, focus 6 before x's 7) at once.
    let new = o.row(0).unwrap();
    assert_eq!(addresses(o, 0), ["x", "y"]);
    assert_eq!(o.selected_cover(0), Some(1));
    assert_eq!(new.scroll.value, 1.0);
    assert!(!new.scroll.running());
}
