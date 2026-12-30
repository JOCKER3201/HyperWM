// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Written in full by the architect of the fleet Skeleton (the dispatcher
// registry, the event bus and the notification model use these types);
// owner: compositor-init.

/// The icons of notifications.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Icons {
    #[default]
    Warning = 0,
    Info,
    Hint,
    Error,
    Confused,
    Ok,
    None,
}

/// The stages of rendering a frame.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderStage {
    /// Before binding the gl context
    #[default]
    Pre = 0,
    /// Just when the rendering begins, nothing has been rendered yet. Damage, current render data in opengl valid.
    Begin,
    /// After background layer, but before bottom and overlay layers
    PostWallpaper,
    /// Pre windows, post bottom and overlay layers
    PreWindows,
    /// Post windows, pre top/overlay layers, etc
    PostWindows,
    /// Last moment to render with the gl context
    LastMoment,
    /// After rendering is finished, gl context not available anymore
    Post,
    /// After rendering a mirror
    PostMirror,
    /// Before rendering a window (any pass) Note some windows (e.g. tiled) may have 2 passes (main & popup)
    PreWindow,
    /// After rendering a window (any pass)
    PostWindow,
}

/// The kinds of input events.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputType {
    #[default]
    Axis = 0,
    Button,
    DragStart,
    DragEnd,
    Motion,
}

/// The result of a dispatcher: whether the event passes on, success, release request and error text.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DispatchResult {
    pub pass_event: bool,
    pub success: bool,
    pub request_release: bool,
    pub error: String,
}

impl Default for DispatchResult {
    fn default() -> Self {
        DispatchResult {
            pass_event: false,
            success: true,
            request_release: false,
            error: String::new(),
        }
    }
}

pub type WindowId = i64;
pub type MonitorId = i64;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_result_defaults() {
        // The default result: pass_event = false, success = true, request_release = false
        let r = DispatchResult::default();
        assert!(!r.pass_event);
        assert!(r.success);
        assert!(!r.request_release);
        assert!(r.error.is_empty());
    }

    #[test]
    fn enum_values_have_their_documented_discriminants() {
        assert_eq!(Icons::Warning as u8, 0);
        assert_eq!(Icons::None as u8, 6);
        assert_eq!(Icons::default(), Icons::Warning);
        assert_eq!(RenderStage::Pre as u8, 0);
        assert_eq!(RenderStage::PostWindow as u8, 9);
        assert_eq!(InputType::Axis as u8, 0);
        assert_eq!(InputType::Motion as u8, 4);
    }
}
