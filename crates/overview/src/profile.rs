// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/core/profile.rs (`snap`, `cutout_radius`, `LARGE_SCREEN_DP`, `large_screen`)
//   crates/hyper-shell-logic/src/core/density.rs (`smallest_dp`)
//   crates/hyper-shell/src/core/screen_profile.rs (`dp`, `px_per_dp`, `frame_radius`, `cutout_radius`, `work_area`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the screen profile's inputs come from the compositor (docs/OVERVIEW.md section 6): `px_per_dp`, the frame
// radius and touch first are the shell's `OutputStyle`, or HyperWM's own values without a shell; the work area is the
// output minus its reserved areas. The shell measures density itself; HyperWM takes it from the style.
//
// Owner (fleet Overview): written in full by the architect; unit overview-motion keeps it (with tests);
// docs/OVERVIEW.md section 12.

//! The screen profile: an output's density and the sizes the overview derives from it.

use crate::geometry::{Rect, Size};
use crate::js::round;

/// A screen is large from this smallest width in dp on (`LARGE_SCREEN_DP`, Android's sw600dp).
pub const LARGE_SCREEN_DP: f64 = 600.0;

/// Rounds a length to whole device pixels so that edges stay sharp (`profile::snap`).
pub fn snap(length: f64, scale: f64) -> f64 {
    round(length * scale) / scale
}

/// The cutout's corners are as round as the frame asks, never more than half of the cutout's smaller side
/// (`profile::cutout_radius`).
pub fn cutout_radius(frame_radius: f64, area: &Rect) -> f64 {
    0.0_f64.max(frame_radius.min((area.width.min(area.height) / 2.0).floor()))
}

/// One output as the overview measures it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Profile {
    /// The output's logical size (the screen).
    pub screen: Size,
    /// The device scale (device pixels per logical pixel), for snapping.
    pub scale: f64,
    /// Logical pixels per dp (`pxPerDp`).
    pub px_per_dp: f64,
    /// The work area, output-local logical: the room windows get (the output minus the reserved areas).
    pub work_area: Rect,
    /// The frame's inner corner radius around the work area, logical pixels (`frameRadius`).
    pub frame_radius: f64,
    /// Touch first (`touchFirst`): the pointer-only controls are hidden, chips and Clear all are taller.
    pub touch_first: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            screen: Size::new(0.0, 0.0),
            scale: 1.0,
            px_per_dp: 1.0,
            work_area: Rect::new(0.0, 0.0, 0.0, 0.0),
            frame_radius: 0.0,
            touch_first: false,
        }
    }
}

impl Profile {
    /// `dp(N)` of DeskTile and the screen profile: `round(N·pxPerDp·scale)/scale`, whole device pixels.
    pub fn dp(&self, value: f64) -> f64 {
        snap(value * self.px_per_dp, self.scale.max(f64::MIN_POSITIVE))
    }

    /// `dp×N` of RecentsWindow: `N·pxPerDp`, unrounded.
    pub fn dpx(&self, value: f64) -> f64 {
        value * self.px_per_dp
    }

    /// The smaller side in dp (`metrics.smallest_dp`).
    pub fn smallest_dp(&self) -> f64 {
        let px = self.px_per_dp.max(f64::MIN_POSITIVE);
        (self.screen.width / px).min(self.screen.height / px)
    }

    /// `largeScreen`: the smallest width is at least 600 dp.
    pub fn large(&self) -> bool {
        self.smallest_dp() >= LARGE_SCREEN_DP
    }

    /// `cutoutRadius`: the frame radius, at most half of the work area's smaller side.
    pub fn cutout_radius(&self) -> f64 {
        cutout_radius(self.frame_radius, &self.work_area)
    }
}
