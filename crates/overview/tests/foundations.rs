// HyperWM: tests of what the architect wrote in full (the fixture's profile, the time model,
// colours, the scene's transforms); expected values from docs/OVERVIEW.md section 12, the shell's profile code
// (crates/hyper-shell-logic/src/core/profile.rs, density.rs at fd0c645) and Qt's documented `Qt.tint`. Part of
// hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect; unit overview-motion keeps the anim and time parts, unit overview-scene the colour
// and transform parts; docs/OVERVIEW.md section 12.6.

mod support;

use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::js;
use hyperwm_overview::profile;
use hyperwm_overview::scene::Transform;
use hyperwm_overview::scene::theme::{Color, Role, tint};
use hyperwm_overview::time::{Timer, earliest, ms};

#[test]
fn the_fixture_profile_is_the_shells_for_1280_by_720() {
    let p = support::profile();
    // Assumed 24" diagonal: 1 px per dp (never less than one device pixel per dp).
    let ppi = 1280.0_f64.hypot(720.0) / 24.0;
    assert!(ppi / 25.4 * 0.000454 * 477.0 < 1.0);
    assert_eq!(p.px_per_dp, 1.0);
    // Frame 7 px, radius 10 px.
    let px_per_mm = ppi / 25.4;
    let thickness_mm = 2.35 * (24.0_f64 / 7.0).ln();
    assert_eq!(profile::snap(thickness_mm * px_per_mm, 1.0), 7.0);
    assert_eq!(
        profile::snap(3.0_f64.max(thickness_mm * 23.0 / 16.0) * px_per_mm, 1.0),
        10.0
    );
    assert_eq!(p.frame_radius, 10.0);
    // Bands 24/7/7/7 and the dock's 56 on the right: (7, 24, 1280 - 7 - 63, 720 - 24 - 7).
    assert_eq!(p.work_area, Rect::new(7.0, 24.0, 1210.0, 689.0));
    assert_eq!(p.smallest_dp(), 720.0);
    assert!(p.large());
    assert_eq!(p.cutout_radius(), 10.0);
}

#[test]
fn profile_dp_snaps_to_device_pixels_and_dpx_does_not() {
    let mut p = support::profile();
    p.px_per_dp = 1.3;
    p.scale = 1.5;
    // round(10 × 1.3 × 1.5) / 1.5 = round(19.5) / 1.5 = 20 / 1.5.
    assert_eq!(p.dp(10.0), 20.0 / 1.5);
    assert_eq!(p.dpx(10.0), 13.0);
    assert_eq!(
        profile::cutout_radius(50.0, &Rect::new(0.0, 0.0, 40.0, 61.0)),
        20.0
    );
    assert_eq!(
        profile::cutout_radius(-3.0, &Rect::new(0.0, 0.0, 40.0, 61.0)),
        0.0
    );
}

#[test]
fn js_round_and_pixel_size() {
    assert_eq!(js::round(2.5), 3.0);
    assert_eq!(js::round(-2.5), -2.0);
    assert_eq!(js::round(-2.6), -3.0);
    assert_eq!(js::pixel_size(13.5), 14.0);
    assert_eq!(js::pixel_size(13.49), 13.0);
}

#[test]
fn timers_fire_once_per_deadline() {
    let mut once = Timer::one_shot(120);
    assert!(!once.running());
    once.restart(ms(1000.0));
    assert_eq!(once.deadline(), Some(ms(1120.0)));
    assert!(!once.fire(ms(1119.0)));
    assert!(once.fire(ms(1120.0)));
    assert!(!once.running());
    assert!(!once.fire(ms(2000.0)));

    let mut repeating = Timer::repeating(16);
    repeating.ensure_running(ms(0.0));
    repeating.ensure_running(ms(10.0));
    assert_eq!(repeating.deadline(), Some(ms(16.0)));
    assert!(repeating.fire(ms(40.0)));
    assert!(repeating.fire(ms(40.0)));
    assert!(!repeating.fire(ms(40.0)));
    assert_eq!(repeating.deadline(), Some(ms(48.0)));
    repeating.stop();
    assert_eq!(
        earliest([repeating.deadline(), Some(ms(5.0)), None]),
        Some(ms(5.0))
    );
    assert_eq!(ms(-1.0), ms(0.0));
}

#[test]
fn tint_lays_the_tint_over_by_its_alpha() {
    let base = Color::new(1.0, 0.0, 0.0, 1.0);
    let over = Color::new(0.0, 0.0, 1.0, 0.25);
    let t = tint(base, over);
    assert_eq!(t, Color::new(0.75, 0.0, 0.25, 1.0));
    assert_eq!(base.with_alpha(0.5).a, 0.5);
    assert_eq!(
        Color::from_rgb(0x6750A4),
        Color::new(103.0 / 255.0, 80.0 / 255.0, 164.0 / 255.0, 1.0)
    );
    let theme = support::theme();
    assert_ne!(theme.color(Role::Surface), theme.color(Role::Scrim));
    assert_eq!(Role::SurfaceContainerHigh.name(), "surfaceContainerHigh");
}

#[test]
fn transforms_compose_and_scale_about_an_origin() {
    let about = Transform::scale_about(Point::new(100.0, 50.0), 0.5);
    assert_eq!(about.map(Point::new(100.0, 50.0)), Point::new(100.0, 50.0));
    assert_eq!(about.map(Point::new(200.0, 50.0)), Point::new(150.0, 50.0));
    let moved = Transform::translate(10.0, 20.0).then(about);
    assert_eq!(moved.map(Point::new(200.0, 50.0)), Point::new(160.0, 70.0));
    assert_eq!(
        moved.map_rect(Rect::new(100.0, 50.0, 100.0, 40.0)),
        Rect::new(110.0, 70.0, 50.0, 20.0)
    );
}

// Added by overview-motion for the anim, time and profile cases of the foundations; overview-scene keeps the colour
// and transform cases above.

#[test]
fn time_converts_milliseconds_both_ways() {
    use hyperwm_overview::time::as_ms;
    assert_eq!(ms(1500.0), std::time::Duration::from_millis(1500));
    assert_eq!(ms(0.25), std::time::Duration::from_micros(250));
    assert_eq!(ms(f64::NAN), std::time::Duration::ZERO);
    assert_eq!(as_ms(std::time::Duration::from_millis(1234)), 1234.0);
    assert_eq!(as_ms(std::time::Duration::ZERO), 0.0);
    assert_eq!(as_ms(ms(16.5)), 16.5);
}

#[test]
fn a_timer_restarted_while_it_runs_starts_its_interval_over() {
    let mut timer = Timer::one_shot(400);
    assert_eq!(timer.interval(), ms(400.0));
    timer.restart(ms(100.0));
    timer.restart(ms(300.0));
    assert_eq!(timer.deadline(), Some(ms(700.0)));
    assert!(!timer.fire(ms(699.0)));
    assert!(timer.fire(ms(700.0)));
    // `ensure_running` on a stopped one-shot starts it; on a running one it keeps the deadline.
    timer.ensure_running(ms(1000.0));
    timer.ensure_running(ms(1200.0));
    assert_eq!(timer.deadline(), Some(ms(1400.0)));
    timer.stop();
    assert!(!timer.running());
    assert!(!timer.fire(ms(5000.0)));
    assert_eq!(earliest([]), None);
    assert_eq!(earliest([None, None]), None);
}

#[test]
fn a_repeating_timer_ticks_on_its_own_grid() {
    let mut timer = Timer::repeating(16);
    timer.restart(ms(0.0));
    // Late by 5 ms: the tick still counts for the deadline at 16, the next stands at 32, not at 37.
    assert!(timer.fire(ms(21.0)));
    assert_eq!(timer.deadline(), Some(ms(32.0)));
    assert!(!timer.fire(ms(21.0)));
}

#[test]
fn the_curves_start_at_nothing_and_end_at_everything() {
    use hyperwm_overview::anim::Curve;
    for curve in [
        Curve::Emphasized,
        Curve::InOutSine,
        Curve::OVERSHOOT,
        Curve::OutCubic,
        Curve::Linear,
    ] {
        assert_eq!(curve.value(0.0), 0.0);
        assert!((curve.value(1.0) - 1.0).abs() < 1e-6);
    }
}

#[test]
fn a_profile_of_the_fixture_gives_whole_pixel_dps() {
    let p = support::profile();
    // At scale 1 and one pixel per dp, `dp(n)` rounds n to a whole pixel and `dpx(n)` does not.
    assert_eq!(p.dp(16.0), 16.0);
    assert_eq!(p.dp(2.5), 3.0);
    assert_eq!(p.dpx(2.5), 2.5);
    assert_eq!(profile::snap(7.4, 1.0), 7.0);
}

#[test]
fn geometry_rects_contain_their_top_left_edges_only() {
    let rect = Rect::new(10.0, 20.0, 30.0, 40.0);
    assert!(rect.contains(10.0, 20.0));
    assert!(rect.contains(39.999, 59.999));
    assert!(!rect.contains(40.0, 30.0));
    assert!(!rect.contains(20.0, 60.0));
    assert!(!rect.contains(9.999, 30.0));
    assert_eq!(rect.center(), Point::new(25.0, 40.0));
    assert_eq!(
        rect.translated(-10.0, 5.0),
        Rect::new(0.0, 25.0, 30.0, 40.0)
    );
    assert_eq!(
        rect.size(),
        hyperwm_overview::geometry::Size::new(30.0, 40.0)
    );
    assert_eq!(
        Point::new(1.0, 2.0) + Point::new(3.0, 4.0),
        Point::new(4.0, 6.0)
    );
    assert_eq!(
        Point::new(1.0, 2.0) - Point::new(3.0, 5.0),
        Point::new(-2.0, -3.0)
    );
    assert_eq!(Rect::default(), Rect::new(0.0, 0.0, 0.0, 0.0));
}

#[test]
fn js_round_keeps_what_is_not_a_finite_number() {
    assert!(js::round(f64::NAN).is_nan());
    assert_eq!(js::round(f64::INFINITY), f64::INFINITY);
    assert_eq!(js::round(f64::NEG_INFINITY), f64::NEG_INFINITY);
    assert_eq!(js::round(0.49999999999999994), 0.0);
    assert_eq!(js::round(-0.4), 0.0);
    assert_eq!(js::round(1.5), 2.0);
    assert_eq!(js::round(-1.5), -1.0);
    assert_eq!(js::round(7.0), 7.0);
    assert_eq!(js::pixel_size(12.0), 12.0);
    assert_eq!(js::pixel_size(0.5), 1.0);
}

// Added by overview-scene for the colour and transform cases it keeps.
#[test]
fn colours_combine_as_qt_does() {
    // An opaque tint replaces the base; a transparent one leaves it.
    let base = Color::new(0.2, 0.4, 0.6, 1.0);
    assert_eq!(
        tint(base, Color::new(1.0, 0.0, 0.0, 1.0)),
        Color::new(1.0, 0.0, 0.0, 1.0)
    );
    assert_eq!(tint(base, Color::TRANSPARENT), base);
    // Material Color Utilities' ARGB integers keep their alpha.
    assert_eq!(
        Color::from_argb(0x80ff_0000),
        Color::new(1.0, 0.0, 0.0, 128.0 / 255.0)
    );
    assert_eq!(Color::from_rgb(0x12ff_ffff).a, 1.0);
    assert_eq!(Role::ALL.len(), 17);
    assert_eq!(Role::OnSecondaryContainer.name(), "onSecondaryContainer");
}

#[test]
fn groups_resolve_into_transforms_opacities_and_clips() {
    use hyperwm_overview::scene::{Group, Primitive, RoundedRect, flatten};
    let fill = Primitive::Fill {
        shape: RoundedRect::new(Rect::new(0.0, 0.0, 10.0, 10.0), 2.0),
        color: Color::new(1.0, 1.0, 1.0, 1.0),
    };
    let primitives = vec![
        Primitive::PushGroup(Group {
            transform: Transform::translate(100.0, 50.0),
            opacity: 0.5,
            clip: Some(RoundedRect::new(Rect::new(0.0, 0.0, 40.0, 40.0), 4.0)),
        }),
        Primitive::PushGroup(Group {
            transform: Transform::scale_about(Point::new(20.0, 20.0), 0.5),
            opacity: 0.5,
            clip: None,
        }),
        fill.clone(),
        Primitive::PopGroup,
        fill.clone(),
        Primitive::PopGroup,
        fill,
    ];
    let flats = flatten(&primitives);
    assert_eq!(flats.len(), 3);
    assert_eq!(flats[0].rect(), Some(Rect::new(110.0, 60.0, 5.0, 5.0)));
    assert_eq!(flats[0].opacity, 0.25);
    // Adapted by the architect of the fleet Overview 2: a clip keeps its own coordinates and transform (projective
    // groups, docs/OVERVIEW.md section 13.3); under a translation it is the same rounded rect in the output.
    assert_eq!(
        flats[0]
            .clips
            .iter()
            .map(|clip| clip.output_rect())
            .collect::<Vec<_>>(),
        [Some(RoundedRect::new(
            Rect::new(100.0, 50.0, 40.0, 40.0),
            4.0
        ))]
    );
    assert_eq!(flats[1].rect(), Some(Rect::new(100.0, 50.0, 10.0, 10.0)));
    assert_eq!(flats[1].opacity, 0.5);
    assert_eq!(flats[2].rect(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
    assert!(flats[2].clips.is_empty());
    assert_eq!(
        Transform::IDENTITY.then(Transform::translate(3.0, 4.0)),
        Transform::translate(3.0, 4.0)
    );
}
