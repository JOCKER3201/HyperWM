// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Only the refresh flags are here; the refresher itself needs the compositor
// and lives there. The flags are `u16` constants, as the option table
// combines them with `|`.

/// A set of refresh flags.
pub type PropRefreshBits = u16;

pub const REFRESH_LAYOUTS: PropRefreshBits = 1 << 0;
pub const REFRESH_INPUT_DEVICES: PropRefreshBits = 1 << 1;
pub const REFRESH_SCREEN_SHADER: PropRefreshBits = 1 << 2;
pub const REFRESH_BLUR_FB: PropRefreshBits = 1 << 3;
pub const REFRESH_RULES: PropRefreshBits = 1 << 4;
pub const REFRESH_WINDOW_STATES: PropRefreshBits = (1 << 5) | REFRESH_RULES;
pub const REFRESH_MONITOR_STATES: PropRefreshBits = (1 << 6) | REFRESH_LAYOUTS;
pub const REFRESH_CURSOR_ZOOMS: PropRefreshBits = 1 << 7;
pub const REFRESH_CONFIG_WATCHER: PropRefreshBits = 1 << 8;
pub const REFRESH_GRADIENTS_GROUPBAR: PropRefreshBits = 1 << 9;

pub const REFRESH_ALL: PropRefreshBits = PropRefreshBits::MAX;
