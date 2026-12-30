// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::config::shared::monitor::monitor_rule::AutoDirs;
use hyperwm_compositor::config::shared::monitor::parser::MonitorRuleParser;
use hyperwm_compositor::helpers::cm_type::CmType;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;

fn float_eq(a: f32, b: f32) -> bool {
    (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs()).max(1.0)
}

const AUTO_OFFSET: Vector2D = Vector2D::new(-(i32::MAX as f64), -(i32::MAX as f64));

#[test]
fn config_monitor_parser_name() {
    let parser = MonitorRuleParser::new("DP-1");
    assert_eq!(parser.name(), "DP-1");
    assert!(parser.get_error().is_none());
}

#[test]
fn config_monitor_parser_defaults() {
    // when a field's key is absent entirely
    let parser = MonitorRuleParser::new("DP-1");
    assert_eq!(parser.rule_ref().resolution, Vector2D::default()); // preferred
    assert_eq!(parser.rule_ref().offset, AUTO_OFFSET); // auto
    assert!(float_eq(parser.rule_ref().scale, -1.0)); // auto
    assert!(parser.get_error().is_none());
}

#[test]
fn config_monitor_parser_mode_standard() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(parser.parse_mode("1920x1080"));
    assert_eq!(parser.rule_ref().resolution, Vector2D::new(1920.0, 1080.0));

    let mut parser2 = MonitorRuleParser::new("DP-2");
    assert!(parser2.parse_mode("2560x1440@144"));
    assert_eq!(parser2.rule_ref().resolution, Vector2D::new(2560.0, 1440.0));
    assert!(float_eq(parser2.rule_ref().refresh_rate, 144.0));

    let mut parser3 = MonitorRuleParser::new("DP-3");
    assert!(parser3.parse_mode("3840x2160@60.0"));
    assert_eq!(parser3.rule_ref().resolution, Vector2D::new(3840.0, 2160.0));
    assert!(float_eq(parser3.rule_ref().refresh_rate, 60.0));
}

#[test]
fn config_monitor_parser_mode_keywords() {
    let mut p1 = MonitorRuleParser::new("DP-1");
    assert!(p1.parse_mode("preferred"));
    assert_eq!(p1.rule_ref().resolution, Vector2D::default());

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(p2.parse_mode("highrr"));
    assert_eq!(p2.rule_ref().resolution, Vector2D::new(-1.0, -1.0));

    let mut p3 = MonitorRuleParser::new("DP-1");
    assert!(p3.parse_mode("highres"));
    assert_eq!(p3.rule_ref().resolution, Vector2D::new(-1.0, -2.0));

    let mut p4 = MonitorRuleParser::new("DP-1");
    assert!(p4.parse_mode("maxwidth"));
    assert_eq!(p4.rule_ref().resolution, Vector2D::new(-1.0, -3.0));
}

#[test]
fn config_monitor_parser_mode_omitted() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(parser.parse_mode("")); // defaults to "preferred"
    assert_eq!(parser.rule_ref().resolution, Vector2D::default());
    assert!(parser.get_error().is_none());
}

#[test]
fn config_monitor_parser_mode_invalid() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(!parser.parse_mode("notaresolution"));
    assert!(parser.get_error().is_some());
}

#[test]
fn config_monitor_parser_position_explicit() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(parser.parse_position("1920x0", false));
    assert_eq!(parser.rule_ref().offset, Vector2D::new(1920.0, 0.0));

    let mut parser2 = MonitorRuleParser::new("DP-2");
    assert!(parser2.parse_position("0x1080", false));
    assert_eq!(parser2.rule_ref().offset, Vector2D::new(0.0, 1080.0));
}

#[test]
fn config_monitor_parser_position_auto() {
    for (value, dir) in [
        ("auto", AutoDirs::Right),
        ("auto-left", AutoDirs::Left),
        ("auto-up", AutoDirs::Up),
        ("auto-down", AutoDirs::Down),
        ("auto-right", AutoDirs::Right),
    ] {
        let mut p = MonitorRuleParser::new("DP-1");
        assert!(p.parse_position(value, false), "{value}");
        assert_eq!(p.rule_ref().auto_dir, dir, "{value}");
    }
}

#[test]
fn config_monitor_parser_position_omitted() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(parser.parse_position("", false)); // defaults to "auto"
    assert_eq!(parser.rule_ref().offset, AUTO_OFFSET);
    assert_eq!(parser.rule_ref().auto_dir, AutoDirs::Right);
    assert!(parser.get_error().is_none());
}

#[test]
fn config_monitor_parser_position_auto_center() {
    for (value, dir) in [
        ("auto-center-right", AutoDirs::CenterRight),
        ("auto-center-left", AutoDirs::CenterLeft),
        ("auto-center-up", AutoDirs::CenterUp),
        ("auto-center-down", AutoDirs::CenterDown),
    ] {
        let mut p = MonitorRuleParser::new("DP-1");
        assert!(p.parse_position(value, false), "{value}");
        assert_eq!(p.rule_ref().auto_dir, dir, "{value}");
    }
}

#[test]
fn config_monitor_parser_scale_valid() {
    for (value, scale) in [("1.5", 1.5), ("2", 2.0), ("auto", -1.0), ("0.25", 0.25)] {
        let mut p = MonitorRuleParser::new("DP-1");
        assert!(p.parse_scale(value), "{value}");
        assert!(float_eq(p.rule_ref().scale, scale), "{value}");
    }
}

#[test]
fn config_monitor_parser_scale_omitted() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(parser.parse_scale("")); // defaults to "auto"
    assert!(float_eq(parser.rule_ref().scale, -1.0));
    assert!(parser.get_error().is_none());
}

#[test]
fn config_monitor_parser_scale_invalid() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(!parser.parse_scale("notanumber"));
    assert!(parser.get_error().is_some());
}

#[test]
fn config_monitor_parser_transform_valid() {
    for i in 0..=7u32 {
        let mut parser = MonitorRuleParser::new("DP-1");
        assert!(parser.parse_transform(&i.to_string()));
        assert_eq!(parser.rule_ref().transform, wayland::WlOutputTransform(i));
    }
}

#[test]
fn config_monitor_parser_transform_invalid() {
    let mut p1 = MonitorRuleParser::new("DP-1");
    assert!(!p1.parse_transform("8"));

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(!p2.parse_transform("-1"));

    let mut p3 = MonitorRuleParser::new("DP-1");
    assert!(!p3.parse_transform("abc"));
}

#[test]
fn config_monitor_parser_bitdepth() {
    let mut p1 = MonitorRuleParser::new("DP-1");
    assert!(p1.parse_bitdepth("10"));
    assert!(p1.rule_ref().enable_10bit);

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(p2.parse_bitdepth("8"));
    assert!(!p2.rule_ref().enable_10bit);
}

#[test]
fn config_monitor_parser_cm() {
    let mut p1 = MonitorRuleParser::new("DP-1");
    assert!(p1.parse_cm("srgb"));
    assert_eq!(p1.rule_ref().cm_type, CmType::Srgb);

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(p2.parse_cm("wide"));
    assert_eq!(p2.rule_ref().cm_type, CmType::Wide);

    let mut p3 = MonitorRuleParser::new("DP-1");
    assert!(!p3.parse_cm("invalid"));
    assert!(p3.get_error().is_some());
}

#[test]
fn config_monitor_parser_vrr() {
    let mut p1 = MonitorRuleParser::new("DP-1");
    assert!(p1.parse_vrr("1"));
    assert_eq!(p1.rule_ref().vrr, Some(1));

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(p2.parse_vrr("0"));
    assert_eq!(p2.rule_ref().vrr, Some(0));

    let mut p3 = MonitorRuleParser::new("DP-1");
    assert!(!p3.parse_vrr("abc"));
    assert!(p3.get_error().is_some());

    // -1 clears the per-monitor override so the monitor follows misc:vrr again
    let mut p4 = MonitorRuleParser::new("DP-1");
    assert!(p4.parse_vrr("-1"));
    assert!(p4.rule_ref().vrr.is_none());
}

#[test]
fn config_monitor_parser_sdr_brightness() {
    let mut parser = MonitorRuleParser::new("DP-1");
    assert!(parser.parse_sdr_brightness("1.5"));
    assert!(float_eq(parser.rule_ref().sdr_brightness, 1.5));

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(!p2.parse_sdr_brightness("notanumber"));
    assert!(p2.get_error().is_some());
}

#[test]
fn config_monitor_parser_icc() {
    let mut p1 = MonitorRuleParser::new("DP-1");
    assert!(p1.parse_icc("/path/to/profile.icc"));
    assert_eq!(p1.rule_ref().icc_file, "/path/to/profile.icc");

    let mut p2 = MonitorRuleParser::new("DP-1");
    assert!(!p2.parse_icc(""));
    assert!(p2.get_error().is_some());
}

#[test]
fn config_monitor_parser_set_disabled() {
    let mut parser = MonitorRuleParser::new("DP-1");
    parser.set_disabled();
    assert!(parser.rule_ref().disabled);
}

#[test]
fn config_monitor_parser_set_mirror() {
    let mut parser = MonitorRuleParser::new("DP-1");
    parser.set_mirror("HDMI-A-1");
    assert_eq!(parser.rule_ref().mirror_of, "HDMI-A-1");
}
