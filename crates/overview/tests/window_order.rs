// HyperWM: tests of the order of a desk's windows in its row (docs/OVERVIEW.md section 13.2
// item 3): the layout's own order where it has one (scrolling's columns, monocle's cycle), the windows it does not
// order after them by their positions, otherwise the positions (the centre's x, then its y), ties in the desk's order;
// never the most-recently-used order. Expected orders come from section 13.2 item 3 and the windows' centres worked
// out by hand. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14.

use hyperwm_overview::covers;
use hyperwm_overview::model::desks::Window;
use hyperwm_overview::model::entries::WindowEntry;

/// A window `address` at `(x, y)` of `width × height`, last focused `focus` steps ago.
fn window(address: &str, x: f64, y: f64, width: f64, height: f64, focus: i64) -> WindowEntry {
    WindowEntry {
        window: Window {
            address: address.to_string(),
            workspace: 1,
            hidden: false,
            floating: false,
            fullscreen: false,
            focus_history_id: Some(focus),
        },
        x,
        y,
        width,
        height,
        ..WindowEntry::default()
    }
}

fn addresses(order: &[&str]) -> Vec<String> {
    order.iter().map(|address| address.to_string()).collect()
}

#[test]
fn without_a_layout_order_the_windows_go_by_their_centres_x_then_y() {
    // Centres: a (750, 300), b (150, 300), c (150, 100), d (450, 500).
    let windows = [
        window("a", 600.0, 200.0, 300.0, 200.0, 0),
        window("b", 0.0, 200.0, 300.0, 200.0, 1),
        window("c", 100.0, 50.0, 100.0, 100.0, 2),
        window("d", 400.0, 400.0, 100.0, 200.0, 3),
    ];
    // By x: b and c (150, then by y: c 100 before b 300), d 450, a 750.
    assert_eq!(covers::window_order(&windows, None), vec![2, 1, 3, 0]);
    // An empty layout order orders nothing: the same.
    assert_eq!(covers::window_order(&windows, Some(&[])), vec![2, 1, 3, 0]);
}

#[test]
fn the_centre_counts_not_the_left_edge() {
    // A wide window at x 0 (centre 500) comes after a narrow one at x 300 (centre 350).
    let windows = [
        window("wide", 0.0, 0.0, 1000.0, 500.0, 0),
        window("narrow", 300.0, 0.0, 100.0, 500.0, 1),
    ];
    assert_eq!(covers::window_order(&windows, None), vec![1, 0]);
}

#[test]
fn dwindle_s_tiles_go_left_to_right_and_top_to_bottom_within_a_column() {
    // Dwindle (no order of its own) of 1920 × 1080 with four windows: a left half, b the top right quarter, c and d
    // halves of the bottom right quarter. Centres: a (480, 540), b (1440, 270), c (1200, 810), d (1680, 810).
    let windows = [
        window("a", 0.0, 0.0, 960.0, 1080.0, 3),
        window("b", 960.0, 0.0, 960.0, 540.0, 0),
        window("c", 960.0, 540.0, 480.0, 540.0, 2),
        window("d", 1440.0, 540.0, 480.0, 540.0, 1),
    ];
    // By x: a 480, c 1200, b 1440, d 1680 — whatever the focus history says.
    assert_eq!(covers::window_order(&windows, None), vec![0, 2, 1, 3]);
}

#[test]
fn the_layout_s_own_order_comes_first() {
    // Scrolling's columns left to right, top to bottom within a column, even when the windows' positions say
    // otherwise (a column scrolled out of view to the left of the others, say).
    let windows = [
        window("a", 0.0, 0.0, 500.0, 500.0, 0),
        window("b", 600.0, 0.0, 500.0, 500.0, 1),
        window("c", -900.0, 0.0, 500.0, 500.0, 2),
    ];
    let order = addresses(&["b", "c", "a"]);
    assert_eq!(covers::window_order(&windows, Some(&order)), vec![1, 2, 0]);
}

#[test]
fn monocle_s_cycle_order_orders_windows_that_share_one_place() {
    // Monocle stacks every window on the same place: their centres tie, and its cycle order decides.
    let windows = [
        window("a", 0.0, 0.0, 1920.0, 1080.0, 1),
        window("b", 0.0, 0.0, 1920.0, 1080.0, 0),
        window("c", 0.0, 0.0, 1920.0, 1080.0, 2),
    ];
    let order = addresses(&["c", "a", "b"]);
    assert_eq!(covers::window_order(&windows, Some(&order)), vec![2, 0, 1]);
    // Without it the tie keeps the desk's order.
    assert_eq!(covers::window_order(&windows, None), vec![0, 1, 2]);
}

#[test]
fn windows_the_layout_does_not_order_follow_by_their_positions() {
    // Floating windows of a scrolling desk: the layout orders b and a; f1 (centre 1000, 100) and f2 (centre 200, 900)
    // follow by x: f2, then f1.
    let windows = [
        window("a", 0.0, 0.0, 500.0, 500.0, 0),
        window("f1", 900.0, 50.0, 200.0, 100.0, 1),
        window("b", 600.0, 0.0, 500.0, 500.0, 2),
        window("f2", 100.0, 800.0, 200.0, 200.0, 3),
    ];
    let order = addresses(&["b", "a"]);
    assert_eq!(
        covers::window_order(&windows, Some(&order)),
        vec![2, 0, 3, 1]
    );
}

#[test]
fn unknown_and_repeated_addresses_of_the_layout_order_are_skipped() {
    let windows = [
        window("a", 0.0, 0.0, 100.0, 100.0, 0),
        window("b", 200.0, 0.0, 100.0, 100.0, 1),
        window("c", 400.0, 0.0, 100.0, 100.0, 2),
    ];
    let order = addresses(&["gone", "c", "a", "c", "elsewhere"]);
    // c and a by the layout, b after them.
    assert_eq!(covers::window_order(&windows, Some(&order)), vec![2, 0, 1]);
}

#[test]
fn equal_centres_keep_the_desk_s_order_and_nothing_gives_nothing() {
    // b and c share the centre (150, 150); a lies right of them.
    let windows = [
        window("a", 500.0, 100.0, 100.0, 100.0, 0),
        window("b", 100.0, 100.0, 100.0, 100.0, 1),
        window("c", 50.0, 50.0, 200.0, 200.0, 2),
    ];
    assert_eq!(covers::window_order(&windows, None), vec![1, 2, 0]);
    assert_eq!(covers::window_order(&[], None), Vec::<usize>::new());
    assert_eq!(
        covers::window_order(&[], Some(&addresses(&["a"]))),
        Vec::<usize>::new()
    );
}

#[test]
fn every_window_appears_once() {
    let windows: Vec<WindowEntry> = (0..7)
        .map(|i| {
            window(
                &format!("w{i}"),
                (i * 37 % 5) as f64 * 100.0,
                (i * 11 % 3) as f64 * 100.0,
                100.0,
                100.0,
                i,
            )
        })
        .collect();
    let order = addresses(&["w3", "w5", "w3", "w9"]);
    let mut result = covers::window_order(&windows, Some(&order));
    assert_eq!(&result[..2], &[3, 5]);
    result.sort_unstable();
    assert_eq!(result, (0..7).collect::<Vec<_>>());
}
