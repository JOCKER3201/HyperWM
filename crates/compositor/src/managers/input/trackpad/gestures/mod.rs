// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of the trackpad gestures, with HyperWM's dispatcher gesture.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// Gestures bind dispatchers through the gesture list of hyperwm.lua (`dispatcher_gesture`).

pub mod close_gesture;
pub mod cursor_zoom_gesture;
pub mod dispatcher_gesture;
pub mod float_gesture;
pub mod fullscreen_gesture;
pub mod i_trackpad_gesture;
pub mod move_gesture;
pub mod resize_gesture;
pub mod scroll_move_gesture;
pub mod special_workspace_gesture;
pub mod workspace_swipe_gesture;
