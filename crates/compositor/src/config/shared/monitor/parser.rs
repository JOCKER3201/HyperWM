// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Number parsing uses hyperwm-utils' `stoi`/`stof`, which return `Result`.
// The flag names are compared after lowercasing the key, so a capitalised name such as "Interlace" in the table never matches (kept).

use hyperwm_drm::uapi::{
    DRM_MODE_FLAG_INTERLACE, DRM_MODE_FLAG_NHSYNC, DRM_MODE_FLAG_NVSYNC, DRM_MODE_FLAG_PHSYNC,
    DRM_MODE_FLAG_PVSYNC, DRM_MODE_TYPE_USERDEF, DrmModeModeInfo,
};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::string::numeric::{NumericParseResult, str_to_number};
use hyperwm_utils::string::var_list2::VarList2;
use hyperwm_utils::string::{is_number, stof, stoi};

use super::monitor_rule::{AUTO_OFFSET, AutoDirs, MonitorRule};
use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::helpers::cm_type;
use crate::log;

fn parse_error_str(r: NumericParseResult) -> &'static str {
    match r {
        NumericParseResult::Bad => "bad input",
        NumericParseResult::Garbage => "garbage input",
        NumericParseResult::OutOfRange => "out of range",
        NumericParseResult::Ok => "ok",
    }
}

fn parse_mode_line(modeline: &str, mode: &mut DrmModeModeInfo) -> bool {
    let args = VarList2::new_str(modeline, 0, 's', false, true);

    let keyword = args.get(0).to_lowercase();

    if keyword != "modeline" {
        return false;
    }

    if args.size() < 10 {
        log!(
            Err,
            "modeline parse error: expected at least 9 arguments, got {}",
            args.size() - 1
        );
        return false;
    }

    let mut argno = 1;

    macro_rules! assign_or_fail {
        ($prop:expr, $ty:ty, $conv:expr) => {{
            let arg = args.get(argno);
            argno += 1;
            match str_to_number::<$ty>(arg) {
                Ok(n) => $prop = $conv(n),
                Err(e) => {
                    log!(
                        Err,
                        "modeline parse error: invalid input at \"{}\": {}",
                        arg,
                        parse_error_str(e)
                    );
                    return false;
                }
            }
        }};
    }

    mode.type_ = DRM_MODE_TYPE_USERDEF;

    assign_or_fail!(mode.clock, f32, |n: f32| n as u32);
    assign_or_fail!(mode.hdisplay, i32, |n: i32| n as u16);
    assign_or_fail!(mode.hsync_start, i32, |n: i32| n as u16);
    assign_or_fail!(mode.hsync_end, i32, |n: i32| n as u16);
    assign_or_fail!(mode.htotal, i32, |n: i32| n as u16);
    assign_or_fail!(mode.vdisplay, i32, |n: i32| n as u16);
    assign_or_fail!(mode.vsync_start, i32, |n: i32| n as u16);
    assign_or_fail!(mode.vsync_end, i32, |n: i32| n as u16);
    assign_or_fail!(mode.vtotal, i32, |n: i32| n as u16);

    mode.clock = mode.clock.wrapping_mul(1000);
    mode.vrefresh =
        (mode.clock as f64 * 1000.0 * 1000.0 / mode.htotal as f64 / mode.vtotal as f64) as u32;

    let flagsmap: [(&str, u32); 5] = [
        ("+hsync", DRM_MODE_FLAG_PHSYNC),
        ("-hsync", DRM_MODE_FLAG_NHSYNC),
        ("+vsync", DRM_MODE_FLAG_PVSYNC),
        ("-vsync", DRM_MODE_FLAG_NVSYNC),
        ("Interlace", DRM_MODE_FLAG_INTERLACE),
    ];

    while argno < args.size() {
        let key = args.get(argno).to_lowercase();

        match flagsmap.iter().find(|(k, _)| *k == key) {
            Some((_, flag)) => mode.flags |= flag,
            None => log!(Err, "Invalid flag {} in modeline", key),
        }
        argno += 1;
    }

    let name = format!(
        "{}x{}@{}",
        mode.hdisplay,
        mode.vdisplay,
        mode.vrefresh / 1000
    );
    mode.name = [0; hyperwm_drm::uapi::DRM_DISPLAY_MODE_LEN];
    for (i, b) in name.bytes().take(mode.name.len() - 1).enumerate() {
        mode.name[i] = b;
    }

    true
}

/// The substring at byte offsets `pos` and `count`, clamped to the string.
fn substr(s: &str, pos: usize, count: usize) -> &str {
    let start = pos.min(s.len());
    let end = start.saturating_add(count).min(s.len());
    s.get(start..end).unwrap_or("")
}

/// Parses a monitor rule from its classic string form.
#[derive(Clone, Debug, Default)]
pub struct MonitorRuleParser {
    rule: MonitorRule,
    error: String,
}

impl MonitorRuleParser {
    pub fn new(name: &str) -> Self {
        let mut s = Self::default();
        s.rule.name = name.to_string();
        s
    }

    pub fn name(&self) -> &str {
        &self.rule.name
    }

    pub fn rule(&mut self) -> &mut MonitorRule {
        &mut self.rule
    }

    /// The rule, read-only.
    pub fn rule_ref(&self) -> &MonitorRule {
        &self.rule
    }

    /// Takes the rule out of the parser.
    pub fn into_rule(self) -> MonitorRule {
        self.rule
    }

    pub fn get_error(&self) -> Option<String> {
        if self.error.is_empty() {
            return None;
        }
        Some(self.error.clone())
    }

    pub fn parse_mode(&mut self, value: &str) -> bool {
        if value.is_empty() || value.starts_with("pref") {
            self.rule.resolution = Vector2D::default();
        } else if value.starts_with("highrr") {
            self.rule.resolution = Vector2D::new(-1.0, -1.0);
        } else if value.starts_with("highres") {
            self.rule.resolution = Vector2D::new(-1.0, -2.0);
        } else if value.starts_with("maxwidth") {
            self.rule.resolution = Vector2D::new(-1.0, -3.0);
        } else if parse_mode_line(value, &mut self.rule.drm_mode) {
            self.rule.resolution = Vector2D::new(
                self.rule.drm_mode.hdisplay as f64,
                self.rule.drm_mode.vdisplay as f64,
            );
            self.rule.refresh_rate = self.rule.drm_mode.vrefresh as f32 / 1000.0;
        } else if !value.contains('x') {
            self.error += "invalid resolution ";
            self.rule.resolution = Vector2D::default();
            return false;
        } else {
            let x_pos = value.find('x').unwrap_or(value.len());
            let at_pos = value.find('@').unwrap_or(usize::MAX);
            let parsed = (|| -> Result<(i32, i32, Option<f32>), ()> {
                let x = stoi(substr(value, 0, x_pos)).map_err(|_| ())?;
                let y = stoi(substr(value, x_pos + 1, at_pos)).map_err(|_| ())?;
                let refresh = if value.contains('@') {
                    Some(stof(substr(value, at_pos + 1, usize::MAX)).map_err(|_| ())?)
                } else {
                    None
                };
                Ok((x, y, refresh))
            })();

            match parsed {
                Ok((x, y, refresh)) => {
                    self.rule.resolution.x = x as f64;
                    self.rule.resolution.y = y as f64;
                    if let Some(r) = refresh {
                        self.rule.refresh_rate = r;
                    }
                }
                Err(()) => {
                    self.error += "invalid resolution ";
                    self.rule.resolution = Vector2D::default();
                    return false;
                }
            }
        }
        true
    }

    /// Parses a position (`is_first` defaults to false).
    pub fn parse_position(&mut self, value: &str, is_first: bool) -> bool {
        if value.is_empty() || value.starts_with("auto") {
            self.rule.offset = AUTO_OFFSET;
            // If this is the first monitor rule needs to be on the right.
            if value.is_empty() || value == "auto-right" || value == "auto" || is_first {
                self.rule.auto_dir = AutoDirs::Right;
            } else if value == "auto-left" {
                self.rule.auto_dir = AutoDirs::Left;
            } else if value == "auto-up" {
                self.rule.auto_dir = AutoDirs::Up;
            } else if value == "auto-down" {
                self.rule.auto_dir = AutoDirs::Down;
            } else if value == "auto-center-right" {
                self.rule.auto_dir = AutoDirs::CenterRight;
            } else if value == "auto-center-left" {
                self.rule.auto_dir = AutoDirs::CenterLeft;
            } else if value == "auto-center-up" {
                self.rule.auto_dir = AutoDirs::CenterUp;
            } else if value == "auto-center-down" {
                self.rule.auto_dir = AutoDirs::CenterDown;
            } else {
                log!(
                    Warn,
                    "Invalid auto direction. Valid options are 'auto','auto-up', 'auto-down', 'auto-left', 'auto-right','auto-center-up', 'auto-center-down','auto-center-left', and 'auto-center-right'."
                );
                self.error += "invalid auto direction ";
                return false;
            }
        } else if !value.contains('x') {
            self.error += "invalid offset ";
            self.rule.offset = AUTO_OFFSET;
            return false;
        } else {
            let x_pos = value.find('x').unwrap_or(value.len());
            let x = stoi(substr(value, 0, x_pos));
            let y = stoi(substr(value, x_pos + 1, usize::MAX));
            match (x, y) {
                (Ok(x), Ok(y)) => {
                    self.rule.offset.x = x as f64;
                    self.rule.offset.y = y as f64;
                }
                _ => {
                    self.error += "invalid offset ";
                    self.rule.offset = AUTO_OFFSET;
                    return false;
                }
            }
        }
        true
    }

    pub fn parse_scale(&mut self, value: &str) -> bool {
        if value.is_empty() || value.starts_with("auto") {
            self.rule.scale = -1.0;
        } else if !is_number(value, true) {
            self.error += "invalid scale ";
            return false;
        } else {
            self.rule.scale = stof(value).unwrap_or(0.0);

            if self.rule.scale < 0.25 {
                self.error += "invalid scale ";
                self.rule.scale = 1.0;
                return false;
            }
        }
        true
    }

    pub fn parse_transform(&mut self, value: &str) -> bool {
        if !is_number(value, false) {
            self.error += "invalid transform ";
            return false;
        }

        let tsf = stoi(value).unwrap_or(-1);
        if tsf.clamp(0, 7) != tsf {
            log!(Err, "Invalid transform {} in monitor", tsf);
            self.error += "invalid transform ";
            return false;
        }
        self.rule.transform = wayland::WlOutputTransform(tsf as u32);
        true
    }

    pub fn parse_bitdepth(&mut self, value: &str) -> bool {
        self.rule.enable_10bit = value == "10";
        true
    }

    pub fn parse_cm(&mut self, value: &str) -> bool {
        let Some(parsed_cm) = cm_type::from_string(value) else {
            self.error += "invalid cm ";
            return false;
        };
        self.rule.cm_type = parsed_cm;
        true
    }

    pub fn parse_sdr_brightness(&mut self, value: &str) -> bool {
        match stof(value) {
            Ok(v) => self.rule.sdr_brightness = v,
            Err(_) => {
                self.error += "invalid sdrbrightness ";
                return false;
            }
        }
        true
    }

    pub fn parse_sdr_saturation(&mut self, value: &str) -> bool {
        match stof(value) {
            Ok(v) => self.rule.sdr_saturation = v,
            Err(_) => {
                self.error += "invalid sdrsaturation ";
                return false;
            }
        }
        true
    }

    pub fn parse_vrr(&mut self, value: &str) -> bool {
        if !is_number(value, false) {
            self.error += "invalid vrr ";
            return false;
        }

        let vrr = stoi(value).unwrap_or(-1);
        self.rule.vrr = if vrr < 0 { None } else { Some(vrr) };
        true
    }

    pub fn parse_icc(&mut self, val: &str) -> bool {
        if val.is_empty() {
            self.error += "invalid icc ";
            return false;
        }
        self.rule.icc_file = val.to_string();
        true
    }

    pub fn set_disabled(&mut self) {
        self.rule.disabled = true;
    }

    pub fn set_mirror(&mut self, value: &str) {
        self.rule.mirror_of = value.to_string();
    }

    pub fn set_reserved(&mut self, value: &ReservedArea) -> bool {
        self.rule.reserved_area = *value;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modeline_parses_timings_and_flags() {
        let mut p = MonitorRuleParser::new("DP-1");
        assert!(
            p.parse_mode("modeline 173.00 1920 2048 2248 2576 1080 1083 1088 1120 -hsync +vsync")
        );
        let m = p.rule_ref().drm_mode;
        assert_eq!(m.clock, 173000);
        assert_eq!(
            (m.hdisplay, m.vdisplay, m.htotal, m.vtotal),
            (1920, 1080, 2576, 1120)
        );
        assert_eq!(m.flags, DRM_MODE_FLAG_NHSYNC | DRM_MODE_FLAG_PVSYNC);
        assert_eq!(m.type_, DRM_MODE_TYPE_USERDEF);
        // 173000 * 1e6 / 2576 / 1120 = 59962.8..., truncated (mHz)
        assert_eq!(m.vrefresh, 59962);
        assert_eq!(m.name(), "1920x1080@59");
        assert_eq!(p.rule_ref().resolution, Vector2D::new(1920.0, 1080.0));
        assert!((p.rule_ref().refresh_rate - 59.962).abs() < 1e-4);

        let mut short = MonitorRuleParser::new("DP-1");
        assert!(!short.parse_mode("modeline 1 2 3"));
        assert!(short.get_error().is_some());
    }

    #[test]
    fn position_with_is_first_is_right() {
        let mut p = MonitorRuleParser::new("DP-1");
        assert!(p.parse_position("auto-left", true));
        assert_eq!(p.rule_ref().auto_dir, AutoDirs::Right);
        let mut q = MonitorRuleParser::new("DP-1");
        assert!(!q.parse_position("auto-sideways", false));
        assert!(!q.parse_position("12", false));
        assert_eq!(
            q.get_error().unwrap(),
            "invalid auto direction invalid offset "
        );
    }
}
