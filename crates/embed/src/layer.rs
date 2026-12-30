// HyperWM: layer-shell clients as the shell sees
// them (zwlr_layer_shell_v1).

//! Layer-shell surfaces of clients.

use crate::geometry::Rect;
use crate::ids::{LayerId, OutputId};

/// The layer of a layer-shell surface (`zwlr_layer_shell_v1.layer`).
#[non_exhaustive]
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LayerLevel {
    /// Background.
    #[default]
    Background = 0,
    /// Bottom.
    Bottom = 1,
    /// Top.
    Top = 2,
    /// Overlay.
    Overlay = 3,
}

/// The anchors of a layer-shell surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Anchors {
    /// Anchored to the top edge.
    pub top: bool,
    /// Anchored to the bottom edge.
    pub bottom: bool,
    /// Anchored to the left edge.
    pub left: bool,
    /// Anchored to the right edge.
    pub right: bool,
}

/// Keyboard interactivity of a layer-shell surface.
#[non_exhaustive]
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardInteractivity {
    /// Never takes the keyboard.
    #[default]
    None = 0,
    /// Takes the keyboard exclusively.
    Exclusive = 1,
    /// Takes the keyboard on demand.
    OnDemand = 2,
}

/// Everything the shell knows about a client's layer-shell surface.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerInfo {
    /// The surface.
    pub id: LayerId,
    /// Namespace the client gave.
    pub namespace: String,
    /// Output.
    pub output: Option<OutputId>,
    /// Layer.
    pub level: LayerLevel,
    /// Position and size in global logical coordinates.
    pub geometry: Rect,
    /// Exclusive zone (-1: ignores others' zones, 0: none).
    pub exclusive_zone: i32,
    /// Anchors.
    pub anchors: Anchors,
    /// Keyboard interactivity.
    pub keyboard_interactivity: KeyboardInteractivity,
    /// Whether it is mapped.
    pub mapped: bool,
    /// The client's process id (0 when unknown).
    pub pid: i32,
}
