// HyperWM: window effect hooks, as mutter's
// MetaPlugin lets gnome-shell animate windows (the idea only; no mutter code
// is involved). Without a shell taking an effect, the compositor's own
// animations run.

//! Window effects.
//!
//! When a window maps, unmaps, is minimized or fullscreened, or the workspace
//! switches, the compositor asks the shell ([`crate::Shell::window_effect`]).
//! [`EffectDecision::Default`] runs the compositor's animation; with
//! [`EffectDecision::Take`] the shell animates the window itself through
//! [`crate::Host::set_window_transform`] and ends the effect with
//! [`crate::Host::finish_effect`]. A window being unmapped stays drawable
//! until its effect finishes.

use crate::geometry::{Point, Rect};
use crate::ids::{EffectId, WindowId, WorkspaceId};

/// The kind of window effect.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowEffectKind {
    /// The window appears.
    Map,
    /// The window disappears.
    Unmap,
    /// The window is minimized.
    Minimize,
    /// The window is restored from minimized.
    Unminimize,
    /// The window becomes fullscreen.
    Fullscreen,
    /// The window leaves fullscreen.
    Unfullscreen,
    /// The window is maximized.
    Maximize,
    /// The window leaves maximized.
    Unmaximize,
    /// The visible workspace of an output changes.
    WorkspaceSwitch {
        /// Previous workspace.
        from: WorkspaceId,
        /// New workspace.
        to: WorkspaceId,
    },
}

/// A window effect offered to the shell.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct WindowEffect {
    /// The effect.
    pub id: EffectId,
    /// Its kind.
    pub kind: WindowEffectKind,
    /// The windows involved (one, or the windows of both workspaces for a
    /// workspace switch).
    pub windows: Vec<WindowId>,
    /// Geometry before, in global logical coordinates.
    pub from: Rect,
    /// Geometry after.
    pub to: Rect,
}

impl WindowEffect {
    /// An effect of `kind` on `windows`, with empty geometry.
    pub fn new(id: EffectId, kind: WindowEffectKind, windows: Vec<WindowId>) -> WindowEffect {
        WindowEffect {
            id,
            kind,
            windows,
            from: Rect::default(),
            to: Rect::default(),
        }
    }
}

/// The shell's answer to a window effect.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EffectDecision {
    /// The compositor's own animation runs.
    #[default]
    Default,
    /// The shell animates the window itself.
    Take,
}

/// A transform the shell applies to a window while it animates it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowTransform {
    /// Offset from the window's position, in logical pixels.
    pub translate: Point,
    /// Scale around the window's centre (x, y).
    pub scale: (f64, f64),
    /// Opacity, 0.0 to 1.0.
    pub opacity: f32,
    /// Clip in global logical coordinates.
    pub clip: Option<Rect>,
}

impl WindowTransform {
    /// No change: no offset, scale 1, opacity 1, no clip.
    pub fn identity() -> WindowTransform {
        WindowTransform {
            translate: Point::default(),
            scale: (1.0, 1.0),
            opacity: 1.0,
            clip: None,
        }
    }
}

impl Default for WindowTransform {
    fn default() -> Self {
        WindowTransform::identity()
    }
}
