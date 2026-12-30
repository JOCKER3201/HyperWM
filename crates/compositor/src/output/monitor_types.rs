// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.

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
