// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/navigation/navigation_window.rs (its tests `the_card_is_hidden_while_the_overview_is_held_back`,
//   `the_card_follows_the_finger_clamped_and_rises_to_the_overview_point`, `the_card_leaves_sideways_or_down`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the shell's card was an item of its navigation window, a layer surface anchored to the bottom of a 720 × 1280
// touch screen (1 px per dp); here the card is `Navigation::card`, in the output's coordinates (the window's height is
// the output's, `band` the room below the work area), and its width is measured by the scene (the tests take a width).
// The handle's tests stay with the shell. The rest of this file is HyperWM's own tests.
//
// Owner (fleet Overview): unit overview-navigation; docs/OVERVIEW.md section 12.6.
// Owner (fleet Overview 2): unit overview2-navigation; docs/OVERVIEW.md section 14.6 (the card stays; its overview
// distance is the selected cover's bottom while the windows' flights follow the finger).

mod support;

use std::time::Duration;

use hypertk_gestures::NavigationOutcome as Outcome;
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::navigation::card::{self, Card, card_x, card_y};
use hyperwm_overview::navigation::{EXIT_MS, Swipe};
use hyperwm_overview::profile::Profile;
use support::{Fixture, SCREEN, client, ms, workspace};

const HEIGHT: f64 = 1280.0;

/// The touch screen's profile: 720 × 1280 at scale 1, 1 px per dp, a work area under a 24 px top band and over a 48 px
/// bottom band.
fn touch_profile() -> Profile {
    Profile {
        screen: Size::new(720.0, HEIGHT),
        scale: 1.0,
        px_per_dp: 1.0,
        work_area: Rect::new(0.0, 24.0, 720.0, HEIGHT - 72.0),
        frame_radius: 0.0,
        touch_first: true,
    }
}

fn fixture() -> Fixture {
    let mut f = Fixture::new();
    let profile = touch_profile();
    f.set_model(|model| {
        model.monitors[0].profile = profile;
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN)];
        let mut window = client("a1", 1, 0.0, 0.0, 0);
        window.at = Point::new(profile.work_area.x, profile.work_area.y);
        window.size = profile.work_area.size();
        window.buffer = Some(window.size);
        model.windows = vec![window];
    });
    f.effects();
    f
}

fn begin(f: &mut Fixture, x: f64, y: f64) -> Duration {
    let base = f.time;
    f.overviews.navigation_begin(SCREEN, Point::new(x, y), base);
    base
}

fn swipe_move(f: &mut Fixture, base: Duration, t: u64, dx: f64, dy: f64) {
    let now = base + ms(t);
    f.time = f.time.max(now);
    f.overviews.navigation_move(Point::new(dx, dy), now);
}

fn swipe_end(f: &mut Fixture, base: Duration, t: u64, dx: f64, dy: f64) {
    let now = base + ms(t);
    f.time = f.time.max(now);
    f.overviews.navigation_end(Point::new(dx, dy), now);
}

fn cancel(f: &mut Fixture) {
    let now = f.time;
    f.overviews.navigation_cancel(now);
}

/// The navigation's clock, a frame every 16 ms for `duration` ms.
fn advance_card(f: &mut Fixture, duration: u64) {
    let end = f.time + ms(duration);
    let mut t = f.time;
    while t < end {
        t = (t + ms(16)).min(end);
        f.overviews.advance_navigation(t);
    }
    f.time = end;
}

fn card(f: &Fixture) -> &Card {
    &f.overviews.navigation.card
}

fn swipe(f: &Fixture) -> &Swipe {
    f.overviews.navigation.swipe.as_ref().expect("a swipe")
}

#[test]
fn the_card_is_hidden_while_the_overview_is_held_back() {
    let mut f = fixture();
    let px = 1.0;
    // A quick swipe up: held back, no card.
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16, 0.0, -40.0 * px);
    swipe_move(&mut f, base, 32, 0.0, -80.0 * px);
    assert!(swipe(&f).held_back);
    assert!(!card(&f).shown);
    // It went home: it leaves without a card, as it came.
    swipe_end(&mut f, base, 48, 0.0, -120.0 * px);
    assert_eq!(swipe(&f).target, Outcome::Home);
    assert!(card(&f).exit_animation.running());
    assert!(!card(&f).shown);
    // A swipe along the edge is not held back: the card shows.
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16, 40.0 * px, 0.0);
    assert!(!swipe(&f).held_back);
    assert!(card(&f).shown);
}

#[test]
fn the_card_follows_the_finger_clamped_and_rises_to_the_overview_point() {
    let mut f = fixture();
    // Along the edge: the card shows (the desk does not follow).
    let base = begin(&mut f, 700.0, 1275.0);
    swipe_move(&mut f, base, 16, 60.0, -10.0);
    assert!(card(&f).shown);
    assert_eq!(card(&f).output, SCREEN);
    // PORT: the window's height (`cardRoom + band`) is gone with the window; the card stands in the output.
    let width = 200.0;
    let margin = 16.0;
    // Clamped at the right: the finger is at 760.
    assert_eq!(card(&f).finger_x, 760.0);
    assert_eq!(
        card_x(720.0, width, card(&f).finger_x, margin),
        margin.max((720.0 - width - margin).min(760.0 - width / 2.0))
    );
    let height = card::HEIGHT_DP;
    assert_eq!(height, 56.0);
    // The band below the work area: 1280 − (24 + 1208) = 48.
    assert_eq!(card(&f).band, 48.0);
    assert_eq!(card(&f).up, 10.0);
    let rise = 10.0_f64.min(card(&f).overview_distance) * 0.6;
    assert_eq!(
        card_y(
            HEIGHT,
            card(&f).band,
            height,
            card::GAP_DP,
            card(&f).up,
            card(&f).overview_distance
        ),
        HEIGHT - 48.0 - height - 24.0 - rise
    );
    assert_eq!(card(&f).reach, 1.0_f64.min(60.0 / 48.0));
    assert_eq!(card_x(720.0, 100.0, -50.0, 16.0), 16.0);
    assert_eq!(
        card_y(200.0, 10.0, 56.0, 24.0, 900.0, 300.0),
        200.0 - 10.0 - 56.0 - 24.0 - 180.0
    );
}

#[test]
fn the_card_leaves_sideways_or_down() {
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16, 60.0, 0.0);
    assert_eq!(card(&f).exit_offset, (0.0, 0.0));
    swipe_end(&mut f, base, 300, 60.0, 0.0);
    assert_eq!(swipe(&f).target, Outcome::Previous);
    // The first tick takes the start, the exit ends 220 ms after it.
    advance_card(&mut f, 16 + EXIT_MS as u64);
    assert_eq!(card(&f).exit, 1.0);
    assert_eq!(card(&f).exit_offset, (96.0, 0.0));
    assert_eq!(card(&f).opacity(), 0.0);
    // Nothing: down.
    let base = begin(&mut f, 360.0, 1275.0);
    assert_eq!(card(&f).exit, 0.0);
    assert_eq!(card(&f).exit_offset, (0.0, 0.0));
    swipe_move(&mut f, base, 16, 20.0, 0.0);
    cancel(&mut f);
    assert_eq!(swipe(&f).target, Outcome::None);
    advance_card(&mut f, 16 + EXIT_MS as u64);
    assert_eq!(card(&f).exit_offset, (0.0, 64.0));
}

// HyperWM's own tests.

#[test]
fn the_exit_runs_220_ms_out_cubic_and_shows_the_card_while_it_leaves() {
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16, -60.0, 0.0);
    swipe_end(&mut f, base, 300, -60.0, 0.0);
    assert_eq!(swipe(&f).target, Outcome::Next);
    assert!(card(&f).shown, "it leaves where it went");
    // The first tick takes the start (exit 0), then OutCubic: 1 − (1 − t)³.
    advance_card(&mut f, 16);
    assert_eq!(card(&f).exit, 0.0);
    advance_card(&mut f, 110);
    let t = 110.0 / EXIT_MS;
    assert!(
        (card(&f).exit - (1.0 - (1.0 - t).powi(3))).abs() < 1e-9,
        "{}",
        card(&f).exit
    );
    assert!((card(&f).exit_offset.0 + card(&f).exit * 96.0).abs() < 1e-9);
    assert!((card(&f).opacity() - (1.0 - card(&f).exit)).abs() < 1e-9);
    advance_card(&mut f, 110);
    assert_eq!(card(&f).exit, 1.0);
    assert!(!card(&f).exit_animation.running());
    assert!(!card(&f).shown, "gone once it left");
    assert!(!f.overviews.navigation_animating(SCREEN));
}

#[test]
fn the_scale_springs_to_1_08_for_recents_and_grows_as_it_leaves() {
    let mut f = fixture();
    // No live tile (an overlay of the shell is open): the card shows the swipe up.
    f.set_model(|model| model.monitors[0].shell_overlay_open = true);
    let base = begin(&mut f, 360.0, 1275.0);
    assert_eq!(card(&f).scale, 1.0);
    for i in 1..=10 {
        swipe_move(&mut f, base, i * 16, 0.0, -8.0 * i as f64);
    }
    assert_eq!(swipe(&f).target, Outcome::Recents);
    assert!(card(&f).shown);
    // The Behavior (160 ms OutBack) while active: the first tick takes the start, the overshoot passes 1.08.
    assert!(card(&f).scale_animation.running());
    assert!(f.overviews.navigation_animating(SCREEN));
    advance_card(&mut f, 16);
    assert_eq!(card(&f).scale, 1.0);
    let mut peak: f64 = 1.0;
    for _ in 0..12 {
        advance_card(&mut f, 16);
        peak = peak.max(card(&f).scale);
    }
    assert!(peak > 1.08, "{peak}");
    assert_eq!(card(&f).scale, 1.08);
    // Released: no Behavior, the scale follows the exit at once.
    let end_t = 10 * 16 + 16 + 13 * 16;
    swipe_end(&mut f, base, end_t, 0.0, -80.0);
    assert_eq!(swipe(&f).target, Outcome::Recents);
    advance_card(&mut f, 16);
    assert_eq!(card(&f).scale, 1.08 + card(&f).exit * 0.15);
    advance_card(&mut f, EXIT_MS as u64);
    assert_eq!(card(&f).exit, 1.0);
    assert!((card(&f).scale - 1.23).abs() < 1e-12);
    // The overview opened there: the card no longer shows.
    assert_eq!(f.overviews.shared.recents_screen.as_deref(), Some(SCREEN));
    assert!(!card(&f).shown);
}

#[test]
fn a_new_swipe_resets_the_exit_and_the_scale() {
    let mut f = fixture();
    f.set_model(|model| model.monitors[0].shell_overlay_open = true);
    let base = begin(&mut f, 360.0, 1275.0);
    for i in 1..=10 {
        swipe_move(&mut f, base, i * 16, 0.0, -8.0 * i as f64);
    }
    swipe_end(&mut f, base, 176, 0.0, -80.0);
    advance_card(&mut f, 100);
    assert!(card(&f).exit > 0.0);
    assert!(card(&f).scale > 1.08);
    let now = f.time;
    f.overviews
        .navigation_begin(SCREEN, Point::new(10.0, 1275.0), now);
    assert_eq!(card(&f).exit, 0.0);
    assert!(!card(&f).exit_animation.running());
    assert_eq!(card(&f).scale, 1.0);
    assert!(!card(&f).scale_animation.running());
    assert_eq!(card(&f).target, Outcome::None);
    assert_eq!(card(&f).finger_x, 10.0);
    assert_eq!(card(&f).reach, 0.0);
}

#[test]
fn the_pure_helpers_are_the_qml_bindings() {
    assert_eq!(card::exit_x(Outcome::Previous), 1.0);
    assert_eq!(card::exit_x(Outcome::Next), -1.0);
    assert_eq!(card::exit_x(Outcome::Recents), 0.0);
    assert_eq!(card::exit_y(Outcome::None), 1.0);
    assert_eq!(card::exit_y(Outcome::Home), 0.0);
    assert_eq!(card::scale_of(Outcome::Recents, 0.0), 1.08);
    assert_eq!(card::scale_of(Outcome::Recents, 1.0), 1.08 + 0.15);
    assert_eq!(card::scale_of(Outcome::Previous, 1.0), 1.0);
    assert_eq!(card::SCALE_MS, 160.0);
    // The default card: hidden, at rest.
    let card = Card::default();
    assert!(!card.shown);
    assert_eq!(card.scale, 1.0);
    assert_eq!(card.opacity(), 0.0);
    // card_x keeps the margin on both sides; card_y stops rising at the overview distance.
    assert_eq!(card_x(720.0, 100.0, 1000.0, 16.0), 720.0 - 100.0 - 16.0);
    assert_eq!(card_x(720.0, 100.0, 360.0, 16.0), 310.0);
    assert_eq!(
        card_y(1280.0, 48.0, 56.0, 24.0, 100.0, 450.0),
        1280.0 - 48.0 - 56.0 - 24.0 - 60.0
    );
    assert_eq!(
        card_y(1280.0, 48.0, 56.0, 24.0, 900.0, 450.0),
        1280.0 - 48.0 - 56.0 - 24.0 - 270.0
    );
}

#[test]
fn the_card_hides_while_the_desk_follows_the_finger_and_where_the_overview_is_open() {
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    for i in 1..=10 {
        swipe_move(&mut f, base, i * 16, 0.0, -8.0 * i as f64);
    }
    assert!(swipe(&f).tile_shown);
    assert!(!card(&f).shown, "the desk itself shows what the swipe does");
    cancel(&mut f);

    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    let base = begin(&mut f, 360.0, 1275.0);
    swipe_move(&mut f, base, 16, 60.0, 0.0);
    assert!(!card(&f).shown, "the open overview shows it");
}

// Added by overview2-navigation (fleet Overview 2, docs/OVERVIEW.md sections 13.2 item 12 and 14.4.7).

#[test]
fn once_the_windows_fly_the_card_rises_to_the_selected_cover_s_bottom() {
    // The fixture's one window fills the work area, 720 × 1208 (view coordinates). Its cover fits into 50 % × 55 % of
    // the view, 360 × 664.4, keeping the aspect: scale min(360 / 720, 664.4 / 1208) = min(0.5, 0.55) = 0.5, so
    // 360 × 604, centred at (360, 604): its bottom at 906. The drag length, from the screen's bottom edge to it:
    // 1208 − 906 + the 48 px below the work area = 350 (the fallback distance is min(450, 0.6 × 1280) = 450).
    let mut f = fixture();
    let base = begin(&mut f, 360.0, 1275.0);
    for i in 1..=10 {
        swipe_move(&mut f, base, i * 16, 0.0, -8.0 * i as f64);
    }
    assert!(swipe(&f).live_tile, "the windows fly with the finger");
    assert!(!card(&f).shown, "the flights show what the swipe does");
    // The finger back below where it went down: the flights no longer follow it (the windows are back in their
    // places), and the card shows with the drag length as its overview distance.
    swipe_move(&mut f, base, 176, 0.0, 2.0);
    assert!(swipe(&f).live_tile);
    assert!(!swipe(&f).tile_shown);
    assert!(card(&f).shown);
    assert!(
        (card(&f).overview_distance - 350.0).abs() < 1e-6,
        "{}",
        card(&f).overview_distance
    );
    // The card would rise at most 0.6 × 350 = 210 above its rest.
    assert!(
        (card_y(HEIGHT, 48.0, 56.0, 24.0, 900.0, card(&f).overview_distance)
            - (HEIGHT - 48.0 - 56.0 - 24.0 - 210.0))
            .abs()
            < 1e-6
    );
    cancel(&mut f);
    assert_eq!(
        card(&f).overview_distance,
        450.0,
        "no flights: the fallback distance"
    );
}
