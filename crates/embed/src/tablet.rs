// HyperWM: tablet mode and orientation, which HyperWM
// takes over from HyperDE's script as mutter does in GNOME
// (docs/ARCHITECTURE.md, section 2).

//! Tablet mode and orientation.

/// The orientation of the built-in panel, from the accelerometer.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// Upright (the panel's normal orientation).
    #[default]
    Normal,
    /// Turned 90 degrees counter-clockwise (left side up).
    LeftUp,
    /// Upside down.
    BottomUp,
    /// Turned 90 degrees clockwise (right side up).
    RightUp,
}

/// Tablet mode, orientation and the rotation lock.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TabletModeState {
    /// Whether the device is in tablet mode.
    pub tablet_mode: bool,
    /// Whether a tablet-mode switch exists.
    pub tablet_mode_switch: bool,
    /// The panel's orientation.
    pub orientation: Orientation,
    /// Whether an accelerometer reports the orientation.
    pub orientation_available: bool,
    /// Whether automatic rotation is locked (the user's setting).
    pub rotation_lock: bool,
}
