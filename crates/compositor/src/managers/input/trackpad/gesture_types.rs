// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

/// The trackpad gesture direction.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrackpadGestureDirection {
    #[default]
    None = 0,
    Swipe,
    Left,
    Right,
    Up,
    Down,
    Vertical,
    Horizontal,
    Pinch,
    PinchOut,
    PinchIn,
}
