// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM modes compare field by field with the derived comparison of hyperwm-drm's `DrmModeModeInfo` (the struct has no padding).

use hyperwm_drm::uapi::DrmModeModeInfo;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;

use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::helpers::cm_type::CmType;
use crate::helpers::transfer_function::Tf;

/// The different types of auto directions, e.g.
/// auto-left, auto-up.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AutoDirs {
    /// None will be treated as right.
    #[default]
    None = 0,
    Up,
    Down,
    Left,
    Right,
    CenterUp,
    CenterDown,
    CenterLeft,
    CenterRight,
}

/// What differs between two monitor rules.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MonitorRuleComparisonResult {
    /// nothing is different
    FullMatch = 0,
    /// only minor differences not needing a modeset
    SoftMismatch,
    /// needs a modeset
    NoMatch,
}

/// `Vector2D(-INT32_MAX, -INT32_MAX)`: the auto position.
pub const AUTO_OFFSET: Vector2D = Vector2D::new(-(i32::MAX as f64), -(i32::MAX as f64));

/// A monitor rule: the mode, position, scale and the other settings of an output.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorRule {
    pub auto_dir: AutoDirs,
    pub name: String,
    pub resolution: Vector2D,
    pub offset: Vector2D,
    pub scale: f32,
    /// Hz
    pub refresh_rate: f32,
    pub disabled: bool,
    pub transform: wayland::WlOutputTransform,
    pub mirror_of: String,
    pub enable_10bit: bool,
    pub cm_type: CmType,
    pub sdr_eotf: Tf,
    /// SDR to HDR saturation
    pub sdr_saturation: f32,
    /// SDR to HDR brightness
    pub sdr_brightness: f32,
    pub reserved_area: ReservedArea,
    pub icc_file: String,

    /// 0 - auto, 1 - force enable, -1 - force disable
    pub supports_wide_color: i32,
    /// 0 - auto, 1 - force enable, -1 - force disable
    pub supports_hdr: i32,
    /// SDR to HDR minimum luminance
    pub sdr_min_luminance: f32,
    /// SDR to HDR maximum luminance
    pub sdr_max_luminance: i32,

    // Incorrect values will result in reduced luminance range or incorrect tonemapping. Shouldn't damage the HW. Use with care in case of a faulty monitor firmware.
    /// >= 0 overrides EDID
    pub min_luminance: f32,
    /// >= 0 overrides EDID
    pub max_luminance: i32,
    /// >= 0 overrides EDID
    pub max_avg_luminance: i32,

    pub drm_mode: DrmModeModeInfo,
    pub vrr: Option<i32>,

    // The kiosk fields of the `monitors` list (docs/KIOSK.md section 3).
    /// The output is a kiosk output: cut off from the desktop, it shows one program's window.
    pub kiosk: bool,
    /// A program to keep running on the kiosk output (a command line for `/bin/sh -c`; empty: none).
    pub kiosk_exec: String,
    /// Keep showing the kiosk output while the session is locked (docs/KIOSK.md section 5; off by default).
    pub kiosk_over_lock: bool,
}

impl Default for MonitorRule {
    fn default() -> Self {
        Self {
            auto_dir: AutoDirs::None,
            name: String::new(),
            resolution: Vector2D::default(),
            offset: AUTO_OFFSET,
            scale: -1.0,
            refresh_rate: 60.0,
            disabled: false,
            transform: wayland::WlOutputTransform::NORMAL,
            mirror_of: String::new(),
            enable_10bit: false,
            cm_type: CmType::Srgb,
            sdr_eotf: Tf::Default,
            sdr_saturation: 1.0,
            sdr_brightness: 1.0,
            reserved_area: ReservedArea::default(),
            icc_file: String::new(),
            supports_wide_color: 0,
            supports_hdr: 0,
            sdr_min_luminance: 0.2,
            sdr_max_luminance: 80,
            min_luminance: -1.0,
            max_luminance: -1,
            max_avg_luminance: -1,
            drm_mode: DrmModeModeInfo::default(),
            vrr: None,
            kiosk: false,
            kiosk_exec: String::new(),
            kiosk_over_lock: false,
        }
    }
}

impl MonitorRule {
    pub fn compare(&self, other: &MonitorRule) -> MonitorRuleComparisonResult {
        // hard props
        let same_res = self.resolution == other.resolution;
        let same_refresh = self.refresh_rate == other.refresh_rate;
        let same_scale = self.scale == other.scale; // scale is hard due to checks
        let same_bitness = other.enable_10bit == self.enable_10bit;
        let same_drm_modeline = self.drm_mode == other.drm_mode;
        let same_enabled = other.disabled == self.disabled;
        // A kiosk output is a different kind of output (docs/KIOSK.md section 3): the change reconnects it
        let same_kiosk = other.kiosk == self.kiosk;

        if !same_enabled
            || !same_kiosk
            || !same_res
            || !same_refresh
            || !same_scale
            || !same_bitness
            || !same_drm_modeline
        {
            return MonitorRuleComparisonResult::NoMatch;
        }

        // Soft props
        // HyperWM: the SDR transfer function too, so a rule that changes only
        // it is applied (docs/PICTURE.md)
        let same_cm = other.cm_type == self.cm_type
            && other.sdr_eotf == self.sdr_eotf
            && other.sdr_saturation == self.sdr_saturation
            && other.sdr_brightness == self.sdr_brightness
            && other.sdr_min_luminance == self.sdr_min_luminance
            && other.sdr_max_luminance == self.sdr_max_luminance
            && other.supports_wide_color == self.supports_wide_color
            && other.supports_hdr == self.supports_hdr
            && other.min_luminance == self.min_luminance
            && other.max_luminance == self.max_luminance
            && other.max_avg_luminance == self.max_avg_luminance
            && other.icc_file == self.icc_file
            && other.kiosk_exec == self.kiosk_exec
            && other.kiosk_over_lock == self.kiosk_over_lock;
        let same_pos = self.offset == other.offset;
        let same_transform = self.transform == other.transform;
        let same_auto_dir = self.auto_dir == other.auto_dir;
        let same_reserved = self.reserved_area == other.reserved_area;
        let same_mirror = self.mirror_of == other.mirror_of;

        if !same_cm
            || !same_pos
            || !same_transform
            || !same_auto_dir
            || !same_reserved
            || !same_mirror
        {
            return MonitorRuleComparisonResult::SoftMismatch;
        }

        MonitorRuleComparisonResult::FullMatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_hard_and_soft_props() {
        let a = MonitorRule::default();
        let mut b = a.clone();
        assert_eq!(a.compare(&b), MonitorRuleComparisonResult::FullMatch);
        b.offset = Vector2D::new(0.0, 0.0);
        assert_eq!(a.compare(&b), MonitorRuleComparisonResult::SoftMismatch);
        b.mirror_of = "DP-1".into();
        assert_eq!(a.compare(&b), MonitorRuleComparisonResult::SoftMismatch);
        b.scale = 2.0;
        assert_eq!(a.compare(&b), MonitorRuleComparisonResult::NoMatch);
        let mut c = a.clone();
        c.drm_mode.hdisplay = 1;
        assert_eq!(a.compare(&c), MonitorRuleComparisonResult::NoMatch);
        let mut d = a.clone();
        d.icc_file = "x".into();
        assert_eq!(a.compare(&d), MonitorRuleComparisonResult::SoftMismatch);
        // The kiosk fields (docs/KIOSK.md): the program and the lock exception are soft, the kind of output is hard
        let mut e = a.clone();
        e.kiosk_exec = "stats".into();
        assert_eq!(a.compare(&e), MonitorRuleComparisonResult::SoftMismatch);
        let mut f = a.clone();
        f.kiosk_over_lock = true;
        assert_eq!(a.compare(&f), MonitorRuleComparisonResult::SoftMismatch);
        let mut g = a.clone();
        g.kiosk = true;
        assert_eq!(a.compare(&g), MonitorRuleComparisonResult::NoMatch);
    }
}
