// HyperWM: the compositor's own notifications (the
// model of what the compositor's overlay draws), so
// that an embedded shell can show them itself.

//! The compositor's own notifications.

use std::time::Duration;

/// The icon of a notification.
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NotificationIcon {
    /// Warning.
    Warning = 0,
    /// Information.
    Info = 1,
    /// Hint.
    Hint = 2,
    /// Error.
    Error = 3,
    /// Confused.
    Confused = 4,
    /// Success.
    Ok = 5,
    /// No icon.
    #[default]
    None = 6,
}

/// A notification of the compositor (configuration errors, warnings,
/// `hyperctl notify`).
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompositorNotification {
    /// The text.
    pub text: String,
    /// The icon.
    pub icon: NotificationIcon,
    /// How long it is shown.
    pub duration: Duration,
    /// Colour as 0xAARRGGBB (0: the icon's default colour).
    pub color: u32,
    /// Font size in points (0: the default).
    pub font_size: f32,
}

impl CompositorNotification {
    /// A notification of `text` with `icon`, shown for `duration`.
    pub fn new(
        text: impl Into<String>,
        icon: NotificationIcon,
        duration: Duration,
    ) -> CompositorNotification {
        CompositorNotification {
            text: text.into(),
            icon,
            duration,
            color: 0,
            font_size: 0.0,
        }
    }
}
