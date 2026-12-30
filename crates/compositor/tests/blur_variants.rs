// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::config::supplementary::prop_refresher::prop_refresher::REFRESH_BLUR_FB;
use hyperwm_compositor::config::values::config_values::{
    ColorValue, FloatValue, IValue, IntValue, config_values,
};
use hyperwm_compositor::render::blur::provider::BlurType;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

fn find(name: &str) -> Sp<dyn IValue> {
    config_values()
        .into_iter()
        .find(|v| v.name() == name)
        .unwrap_or_else(|| panic!("{name} missing"))
}

fn float_eq(a: f32, b: f32) -> bool {
    (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs()).max(1.0)
}

fn check_float(name: &str, default: f32, min: f32, max: f32, refresh: bool) {
    let v = find(name);
    let f = dynamic_pointer_cast::<FloatValue, _>(&v);
    assert!(f.valid(), "{name}");
    assert!(f.min.is_some() && f.max.is_some(), "{name}");
    assert!(float_eq(f.default_val(), default), "{name}");
    assert!(float_eq(f.min.unwrap(), min), "{name}");
    assert!(float_eq(f.max.unwrap(), max), "{name}");
    if refresh {
        assert_eq!(f.refresh_bits(), REFRESH_BLUR_FB, "{name}");
    }
}

fn check_color(name: &str, default: i64) {
    let v = find(name);
    let c = dynamic_pointer_cast::<ColorValue, _>(&v);
    assert!(c.valid(), "{name}");
    assert_eq!(c.default_val(), default, "{name}");
    assert_eq!(c.refresh_bits(), REFRESH_BLUR_FB, "{name}");
}

#[test]
fn config_blur_variants_match_renderer_types() {
    let v = find("decoration:blur:variant");
    let int_value = dynamic_pointer_cast::<IntValue, _>(&v);
    assert!(int_value.valid());
    assert!(int_value.min.is_some());
    assert!(int_value.max.is_some());
    assert!(int_value.map.is_some());

    assert_eq!(int_value.default_val(), BlurType::DualKawase as i64);
    assert_eq!(int_value.min.unwrap(), BlurType::DualKawase as i64);
    assert_eq!(int_value.max.unwrap(), BlurType::Haze as i64);

    let map = int_value.map.clone().unwrap();
    let at = |k: &str| map.iter().find(|(n, _)| n == k).map(|(_, v)| *v);
    assert_eq!(map.len(), 11);
    assert_eq!(at("kawase"), Some(BlurType::DualKawase as i64));
    assert_eq!(at("frost"), Some(BlurType::Frost as i64));
    assert_eq!(at("fluted"), None);
    assert_eq!(at("hammered"), None);
    assert_eq!(at("ripple"), Some(BlurType::Ripple as i64));
    assert_eq!(at("drops"), Some(BlurType::Drops as i64));
    assert_eq!(at("water"), Some(BlurType::Water as i64));
    assert_eq!(at("fluid_jar"), Some(BlurType::FluidJar as i64));
    assert_eq!(at("prism"), Some(BlurType::Prism as i64));
    assert_eq!(at("heat_shimmer"), Some(BlurType::HeatShimmer as i64));
    assert_eq!(at("acrylic"), Some(BlurType::Acrylic as i64));
    assert_eq!(at("aurora"), Some(BlurType::Aurora as i64));
    assert_eq!(at("haze"), Some(BlurType::Haze as i64));
    assert_eq!(int_value.refresh_bits(), REFRESH_BLUR_FB);
}

#[test]
fn config_drops_animation_speed_is_bounded() {
    check_float("decoration:blur:drops:speed", 3.0, 0.0, 10.0, false);
}

#[test]
fn config_heat_shimmer_animation_speed_is_bounded() {
    check_float("decoration:blur:heat_shimmer:speed", 1.0, 0.0, 10.0, true);
}

#[test]
fn config_aurora_settings_are_bounded() {
    check_float("decoration:blur:aurora:speed", 1.0, 0.0, 10.0, true);
    check_float("decoration:blur:aurora:intensity", 0.35, 0.0, 1.0, true);
    check_color("decoration:blur:aurora:color1", 0x29F0A0FF);
    check_color("decoration:blur:aurora:color2", 0x7A4DFFFF);
}

#[test]
fn config_haze_settings_are_bounded() {
    check_float("decoration:blur:haze:intensity", 0.35, 0.0, 1.0, true);
    check_float("decoration:blur:haze:iridescence", 0.7, 0.0, 1.0, true);
}

#[test]
fn config_acrylic_settings_are_bounded() {
    check_float("decoration:blur:acrylic:refraction", 24.0, 0.0, 48.0, true);
    check_float("decoration:blur:acrylic:bulb", 48.0, 4.0, 256.0, true);
    check_float("decoration:blur:acrylic:clarity", 0.82, 0.0, 1.0, true);
    check_float("decoration:blur:acrylic:aberration", 0.025, 0.0, 0.25, true);
    check_color("decoration:blur:acrylic:tint", 0x14EEF5FF);
}

#[test]
fn config_water_settings_are_bounded() {
    check_float("decoration:blur:water:strength", 32.0, 0.0, 32.0, true);
    check_float("decoration:blur:water:radius", 20.0, 1.0, 1000.0, true);
    check_float("decoration:blur:water:speed", 0.76, 0.0, 10.0, true);
    check_float("decoration:blur:water:damping", 0.95, 0.0, 1.0, true);
    check_float("decoration:blur:water:duration", 12.0, 0.5, 60.0, true);
}

#[test]
fn config_fluid_jar_settings_are_bounded() {
    check_color("decoration:blur:fluid_jar:color", 0xCC3399FF);
    check_float("decoration:blur:fluid_jar:speed", 3.7, 0.0, 10.0, true);
    check_float("decoration:blur:fluid_jar:fill_amount", 0.5, 0.0, 1.0, true);
    check_float("decoration:blur:fluid_jar:mass", 1.4, 0.1, 10.0, true);
    check_float("decoration:blur:fluid_jar:precision", 2.0, 0.5, 8.0, true);
    check_float("decoration:blur:fluid_jar:turbulence", 1.2, 0.0, 5.0, true);
    check_float("decoration:blur:fluid_jar:distortion", 8.0, 0.0, 10.0, true);
}
