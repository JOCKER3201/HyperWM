// HyperWM: home with the windows under the desktop
// (docs/HOME.md) and the background state of apps whose windows left the
// overview (docs/BACKGROUND.md, HyperWM's part). BSD-3-Clause, as the rest of
// the compositor.
//
// Owner (fleet Picture and tools): unit hidden-windows; docs/PICTURE.md
// section "Hidden windows" (shared module list, targeted edits only).
//
//! Hidden windows: home and the background.
//!
//! - [`hidden_state`] is the per-window hidden state with its two reasons,
//!   which drawing, input, focus, frame callbacks and the overview read;
//! - [`home_manager`] is the per-output home state, the `home` dispatcher
//!   and the close and open animations;
//! - [`background`] is the background state switch HyperDE sets, the IPC
//!   requests and events, and freezing;
//! - [`launch`] sends `exec` through HyperDE's `Launch` when HyperDE runs.

pub mod background;
pub mod hidden_state;
pub mod home_manager;
pub mod launch;
