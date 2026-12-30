// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section 7.
//
// Test names are `<suite>_<name>` in snake case; `double_eq`/`float_eq` compare within four units in the last place.
// The clock's epoch is 1000 s here: the cases go below it (`start - 1s`) and a `SteadyTp` is a `Duration`, which cannot be negative. The cases only use differences.
// The compositor is config-only: the option table's defaults are served by `blur_support::Options` (blur enabled, glass refraction 1 are overridden).
// `check_sampling` anchors the clock 10000 s before the capture; the capture's time is the monotonic clock's, so on a machine up for less than 10000 s the anchor is as far back as the clock allows (`span`), and the expected phases follow from the same span (2 * span and 2 * span + 10 instead of 20000 and 20010).
// The period literal 6.283185307179586 is `TAU` as a double.
// The materials' `animation_clock` and `animation_phase` are public, so the tests read them directly.

#[path = "blur_support/mod.rs"]
mod blur_support;

use std::f64::consts::TAU;
use std::time::Duration;

use blur_support::{Options, set_option};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::scene_resources::SceneResources;
use hyperwm_compositor::render::vk::blur::aurora::AuroraBlurMaterial;
use hyperwm_compositor::render::vk::blur::blur_animation_clock::BlurAnimationClock;
use hyperwm_compositor::render::vk::blur::drops::DropsBlurMaterial;
use hyperwm_compositor::render::vk::blur::heat_shimmer::HeatShimmerBlurMaterial;
use hyperwm_compositor::render::vk::blur::material::IVkBlurMaterial;
use hyperwm_utils::memory::{Sp, make_shared};

/// Double equality: equal within four units in the last place.
fn double_eq(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    let to_ordered = |v: f64| {
        let bits = v.to_bits() as i64;
        if bits < 0 { i64::MIN - bits } else { bits }
    };
    (to_ordered(a) as i128 - to_ordered(b) as i128).unsigned_abs() <= 4
}

/// Float equality: equal within four units in the last place.
fn float_eq(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    let to_ordered = |v: f32| {
        let bits = v.to_bits() as i32;
        if bits < 0 { i32::MIN - bits } else { bits }
    };
    (to_ordered(a) as i64 - to_ordered(b) as i64).unsigned_abs() <= 4
}

macro_rules! expect_double_eq {
    ($a:expr, $b:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!(double_eq(a, b), "{} = {a}, expected {b}", stringify!($a));
    }};
}

macro_rules! expect_float_eq {
    ($a:expr, $b:expr) => {{
        let (a, b): (f32, f32) = ($a, $b);
        assert!(float_eq(a, b), "{} = {a}, expected {b}", stringify!($a));
    }};
}

fn s(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// `Time::steady_tp start{}` (see the header).
const START: Duration = Duration::from_secs(1000);

#[test]
fn blur_animation_clock_starts_stopped_and_integrates_previous_speed() {
    let start = START;
    let mut clock = BlurAnimationClock::new(start);
    expect_double_eq!(clock.sample(start + s(10)), 0.0);
    expect_double_eq!(clock.update(start + s(10), 2.0), 0.0);
    expect_double_eq!(clock.sample(start + s(13)), 6.0);
    expect_double_eq!(clock.update(start + s(13), 0.5), 6.0);
    expect_double_eq!(clock.update(start + s(17), 3.0), 8.0);
    expect_double_eq!(clock.sample(start + s(19)), 14.0);
}

#[test]
fn blur_animation_clock_zero_speed_pauses_without_losing_accumulated_time() {
    let start = START;
    let mut clock = BlurAnimationClock::new(start);
    clock.update(start, 2.0);
    expect_double_eq!(clock.update(start + s(3), 0.0), 6.0);
    expect_double_eq!(clock.sample(start + s(100)), 6.0);
    expect_double_eq!(clock.update(start + s(100), 0.5), 6.0);
    expect_double_eq!(clock.sample(start + s(104)), 8.0);
}

#[test]
fn blur_animation_clock_repeated_and_out_of_order_capture_samples_do_not_affect_live_updates() {
    let start = START;
    let mut clock = BlurAnimationClock::new(start);
    let mut live_only = BlurAnimationClock::new(start);
    clock.update(start, 2.0);
    live_only.update(start, 2.0);
    for _ in 0..3 {
        expect_double_eq!(clock.sample(start + s(10)), 20.0);
        expect_double_eq!(clock.sample(start + s(2)), 4.0);
        expect_double_eq!(clock.sample(start - s(1)), 0.0);
    }
    expect_double_eq!(
        clock.update(start + s(5), 3.0),
        live_only.update(start + s(5), 3.0)
    );
    expect_double_eq!(clock.sample(start + s(10)), 25.0);
    expect_double_eq!(
        clock.update(start + s(12), 0.0),
        live_only.update(start + s(12), 0.0)
    );
}

#[test]
fn blur_animation_clock_capture_before_config_hook_anchor_clamps_without_changing_speed_or_anchor()
{
    let start = START;
    let mut clock = BlurAnimationClock::new(start);
    clock.update(start, 2.0);
    let capture = start + s(3);
    expect_double_eq!(clock.update(capture + ms(1), 4.0), 6.002);
    for _ in 0..3 {
        expect_double_eq!(clock.sample(capture), 6.002);
    }
    expect_double_eq!(clock.update(capture + ms(1001), 1.0), 10.002);
    expect_double_eq!(clock.sample(capture + ms(2001)), 11.002);
}

/// The materials `check_sampling` drives (the accessor's `clock` and `phase`).
trait AnimatedMaterial: IVkBlurMaterial {
    fn clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock>;
    fn phase(&self, ctx: &RenderContext) -> f32;
}

impl AnimatedMaterial for DropsBlurMaterial {
    fn clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock> {
        self.animation_clock()
    }
    fn phase(&self, ctx: &RenderContext) -> f32 {
        self.animation_phase(ctx)
    }
}

impl AnimatedMaterial for HeatShimmerBlurMaterial {
    fn clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock> {
        self.animation_clock()
    }
    fn phase(&self, ctx: &RenderContext) -> f32 {
        self.animation_phase(ctx)
    }
}

impl AnimatedMaterial for AuroraBlurMaterial {
    fn clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock> {
        self.animation_clock()
    }
    fn phase(&self, ctx: &RenderContext) -> f32 {
        self.animation_phase(ctx)
    }
}

/// The animation material fixture's setup.
fn fixture() -> Options {
    Options::new(&[
        ("decoration:blur:enabled", ConfigData::Bool(true)),
        ("decoration:blur:glass:refraction", ConfigData::Float(1.0)),
    ])
}

/// `check_sampling(material, speedOption, base_speed, period, zeroResetsPhase,
/// minimum_phase = 0.F)`.
fn check_sampling(
    material: &impl AnimatedMaterial,
    speed_option: &str,
    base_speed: f64,
    period: f64,
    zero_resets_phase: bool,
    minimum_phase: f32,
) {
    let capture = RenderContext::new();
    assert!(capture.begin(make_shared(SceneResources::new_isolated(Sp::null(), None))));
    let now = capture.effect_time();

    let span = now.as_secs().saturating_sub(1).min(10000);
    let anchor = now - s(span);
    *material.clock() = BlurAnimationClock::new(anchor);
    material.clock().update(anchor, 2.0);
    let mut live_only = *material.clock();

    // The configured speed deliberately differs from the live anchor's speed.
    set_option(speed_option, ConfigData::Float(3.0));
    let expected = ((((2 * span) as f64 * base_speed) % period) as f32).max(minimum_phase);
    for _ in 0..3 {
        assert!(material.is_animated(&capture), "{speed_option}");
        expect_float_eq!(material.phase(&capture), expected);
    }
    set_option(speed_option, ConfigData::Float(0.0));
    assert!(!material.is_animated(&capture), "{speed_option}");
    expect_float_eq!(
        material.phase(&capture),
        if zero_resets_phase { 0.0 } else { expected }
    );
    set_option(speed_option, ConfigData::Float(3.0));
    expect_float_eq!(material.phase(&capture), expected);
    expect_double_eq!(
        material.clock().update(now + s(5), 3.0),
        live_only.update(now + s(5), 3.0)
    );
    expect_double_eq!(
        material.clock().sample(now + s(10)),
        live_only.sample(now + s(10))
    );

    // The live/config anchor has moved beyond the capture's fixed timestamp.
    let anchored_phase =
        ((((2 * span + 10) as f64) * base_speed % period) as f32).max(minimum_phase);
    assert!(material.is_animated(&capture), "{speed_option}");
    expect_float_eq!(material.phase(&capture), anchored_phase);
    expect_double_eq!(
        material.clock().update(now + s(6), 1.0),
        live_only.update(now + s(6), 1.0)
    );

    // Retain Drops' positive minimum phase at the initial anchor.
    *material.clock() = BlurAnimationClock::new(now);
    expect_float_eq!(material.phase(&capture), minimum_phase);
    set_option(speed_option, ConfigData::Float(0.0));
    expect_float_eq!(material.phase(&capture), 0.0);
}

#[test]
fn blur_animation_material_test_drops_preserves_period_zero_speed_and_minimum_phase_without_mutation()
 {
    let _options = fixture();
    let material = DropsBlurMaterial::new();
    check_sampling(
        &material,
        "decoration:blur:drops:speed",
        0.055,
        256.0,
        true,
        0.00002,
    );
}

#[test]
fn blur_animation_material_test_heat_shimmer_preserves_period_and_zero_speed_without_mutation() {
    let _options = fixture();
    let material = HeatShimmerBlurMaterial::new();
    check_sampling(
        &material,
        "decoration:blur:heat_shimmer:speed",
        0.8,
        TAU,
        true,
        0.0,
    );
}

#[test]
fn blur_animation_material_test_aurora_preserves_period_and_paused_phase_without_mutation() {
    let _options = fixture();
    let material = AuroraBlurMaterial::new();
    check_sampling(
        &material,
        "decoration:blur:aurora:speed",
        0.22,
        TAU,
        false,
        0.0,
    );
}
