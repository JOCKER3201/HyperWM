// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/core/profile.rs (`snap`, `cutout_radius`, `LARGE_SCREEN_DP`)
//   crates/hyper-shell-logic/src/core/density.rs (`smallest_dp`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// HyperWM's own tests of `profile::Profile` and its free functions; expected values from the shell's formulas
// (`round(length * scale) / scale`, `min(frameRadius, floor(min(w, h) / 2))`, the smaller side over `pxPerDp`) worked
// out by hand, never from running the code under test.
//
// Owner (fleet Overview): unit overview-motion; docs/OVERVIEW.md section 12.6.

mod qt_numbers;

use hyperwm_overview::geometry::{Rect, Size};
use hyperwm_overview::profile::{self, LARGE_SCREEN_DP, Profile};
use qt_numbers::assert_fuzzy;

fn screen(width: f64, height: f64, px_per_dp: f64) -> Profile {
    Profile {
        screen: Size::new(width, height),
        px_per_dp,
        ..Profile::default()
    }
}

#[test]
fn the_default_profile_is_a_blank_screen_at_one_pixel_per_dp() {
    let p = Profile::default();
    assert_eq!(p.screen, Size::new(0.0, 0.0));
    assert_eq!(p.scale, 1.0);
    assert_eq!(p.px_per_dp, 1.0);
    assert_eq!(p.work_area, Rect::new(0.0, 0.0, 0.0, 0.0));
    assert_eq!(p.frame_radius, 0.0);
    assert!(!p.touch_first);
    assert_eq!(p.smallest_dp(), 0.0);
    assert!(!p.large());
    assert_eq!(p.cutout_radius(), 0.0);
}

#[test]
fn snap_rounds_to_device_pixels_with_javascripts_halves() {
    // `Math.round`: halves go up.
    assert_eq!(profile::snap(2.5, 1.0), 3.0);
    assert_eq!(profile::snap(-2.5, 1.0), -2.0);
    assert_eq!(profile::snap(2.4, 1.0), 2.0);
    // At scale 2 a device pixel is half a logical pixel: round(10.3 * 2) / 2 = 10.5, round(10.2 * 2) / 2 = 10.
    assert_eq!(profile::snap(10.3, 2.0), 10.5);
    assert_eq!(profile::snap(10.2, 2.0), 10.0);
    // round(10 * 1.5) / 1.5 = 15 / 1.5.
    assert_eq!(profile::snap(10.0, 1.5), 10.0);
    assert_eq!(profile::snap(0.0, 1.5), 0.0);
    // At scale 1.5 a pixel is 2/3: round(1 * 1.5) / 1.5 = 2 / 1.5.
    assert_eq!(profile::snap(1.0, 1.5), 2.0 / 1.5);
}

#[test]
fn dp_is_snapped_and_dpx_is_not() {
    let mut p = Profile {
        px_per_dp: 1.3,
        scale: 1.5,
        ..Profile::default()
    };
    // 16 dp: 20.8 logical px = 31.2 device px -> 31 / 1.5.
    assert_eq!(p.dp(16.0), 31.0 / 1.5);
    assert_fuzzy(p.dpx(16.0), 20.8, 1e-12);
    assert_eq!(p.dp(0.0), 0.0);
    // Negative lengths round the way JavaScript does: -7.5 device px -> -7.
    p.px_per_dp = 1.0;
    p.scale = 1.0;
    assert_eq!(p.dp(-7.5), -7.0);
    assert_eq!(p.dpx(-7.5), -7.5);
    // A scale of 0 gives a finite length, not a NaN (the profile guards the division).
    p.scale = 0.0;
    assert!(p.dp(16.0).is_finite());
}

#[test]
fn smallest_dp_is_the_smaller_side_over_the_density() {
    assert_eq!(screen(1280.0, 720.0, 1.0).smallest_dp(), 720.0);
    assert_eq!(screen(720.0, 1280.0, 1.0).smallest_dp(), 720.0);
    assert_eq!(screen(1280.0, 720.0, 2.0).smallest_dp(), 360.0);
    assert_fuzzy(screen(1920.0, 1080.0, 1.5).smallest_dp(), 720.0, 1e-12);
    assert_eq!(screen(360.0, 712.0, 1.0).smallest_dp(), 360.0);
}

#[test]
fn a_screen_is_large_from_600_dp_on() {
    assert_eq!(LARGE_SCREEN_DP, 600.0);
    assert!(screen(1000.0, 600.0, 1.0).large());
    assert!(!screen(1000.0, 599.9, 1.0).large());
    // In dp, not pixels: 1200 x 2000 px at 2 px per dp is 600 x 1000 dp.
    assert!(screen(1200.0, 2000.0, 2.0).large());
    assert!(!screen(1198.0, 2000.0, 2.0).large());
    // The smaller side decides, not the larger.
    assert!(!screen(5000.0, 500.0, 1.0).large());
}

#[test]
fn the_cutout_is_as_round_as_the_frame_asks_and_at_most_half_its_smaller_side() {
    let area = Rect::new(0.0, 0.0, 40.0, 61.0);
    assert_eq!(profile::cutout_radius(50.0, &area), 20.0);
    assert_eq!(profile::cutout_radius(12.0, &area), 12.0);
    assert_eq!(profile::cutout_radius(-3.0, &area), 0.0);
    // Half of 41 is 20.5, floored to 20 (the shell keeps whole pixels).
    assert_eq!(
        profile::cutout_radius(99.0, &Rect::new(0.0, 0.0, 41.0, 300.0)),
        20.0
    );
    assert_eq!(
        profile::cutout_radius(99.0, &Rect::new(0.0, 0.0, 300.0, 41.0)),
        20.0
    );
    // An empty area allows none.
    assert_eq!(
        profile::cutout_radius(10.0, &Rect::new(0.0, 0.0, 0.0, 100.0)),
        0.0
    );
}

#[test]
fn the_profiles_cutout_radius_reads_the_work_area_and_the_frame() {
    let mut p = screen(1280.0, 720.0, 1.0);
    p.work_area = Rect::new(7.0, 24.0, 1210.0, 689.0);
    p.frame_radius = 10.0;
    assert_eq!(p.cutout_radius(), 10.0);
    p.work_area = Rect::new(0.0, 0.0, 15.0, 400.0);
    assert_eq!(p.cutout_radius(), 7.0);
    p.frame_radius = 3.0;
    assert_eq!(p.cutout_radius(), 3.0);
}
