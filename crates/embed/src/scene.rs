// HyperWM: the shell's elements in the compositor's
// scene. They replace the layer-shell windows the shell uses as a client;
// their placement relative to windows and layer-shell surfaces follows the
// render order of the compositor's renderer (background and bottom layers,
// windows, top layers, fullscreen windows, overlay layers).

//! The shell's elements in the compositor's scene.
//!
//! The shell owns its order: no layer rules apply to its elements. Per output
//! the shell commits the complete list of its elements ([`SceneCommit`]),
//! which replaces the previous list atomically from the next frame of that
//! output on.
//!
//! Placement, back to front ([`SceneLayer`]):
//!
//! 1. the compositor's background;
//! 2. [`SceneLayer::Desktop`];
//! 3. layer-shell `background` and `bottom` surfaces of clients;
//! 4. tiled and floating windows;
//! 5. layer-shell `top` surfaces, then [`SceneLayer::Panel`];
//! 6. fullscreen windows (which cover the panel as they cover `top` layers);
//! 7. [`SceneLayer::Raised`];
//! 8. layer-shell `overlay` surfaces;
//! 9. [`SceneLayer::Overlay`];
//! 10. the cursor.
//!
//! Inside one layer, elements are drawn by ascending [`Element::z`], and
//! elements with equal `z` in the order of the commit. While the session is
//! locked only elements with [`Element::lock_screen`] set are drawn and
//! receive input; nothing else of the scene (no window, no layer surface) is
//! drawn.

use crate::geometry::{PixelRect, Rect};
use crate::ids::{ElementId, ImageId, OutputId};

/// Where an element sits relative to windows (see the module documentation
/// for the complete order).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SceneLayer {
    /// Under every window and layer-shell surface: the desktop and its
    /// wallpaper.
    #[default]
    Desktop,
    /// Over tiled and floating windows and layer-shell `top` surfaces, under
    /// fullscreen windows: the panel, the dock, the frame.
    Panel,
    /// Over every window, fullscreen ones included, under layer-shell
    /// `overlay` surfaces: the whole shell raised over the windows
    /// (overview, launcher).
    Raised,
    /// Over everything but the cursor: the shade, notifications above
    /// fullscreen content, the lock screen.
    Overlay,
}

/// What an element is to the compositor beyond its drawing (contract 1.3,
/// [`crate::overview`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ElementRole {
    /// An ordinary element.
    #[default]
    Plain,
    /// The desktop's wallpaper on this output: a still image, or the current
    /// frame of a video (the shell updates the image with every frame), on
    /// the [`SceneLayer::Desktop`] layer. It is drawn in the scene like any
    /// element. While HyperWM's overview shows on this output, it is the only
    /// Desktop element kept in the overview's work area: the overview draws
    /// no background of its own, and its dimming and rows lie over the
    /// wallpaper (the rest of the Desktop layer, the clients' `bottom` layer
    /// surfaces and the workspace are not drawn there meanwhile).
    Wallpaper,
    /// Kept for contract 1.3 (the contract changes only by additions); used
    /// by nothing. An element with this role is never drawn and never takes
    /// input; HyperWM's overview shows the [`ElementRole::Wallpaper`]
    /// elements instead of a picture of its own.
    OverviewBackground,
}

/// Which part of an element takes pointer and touch input.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub enum InputRegion {
    /// None: input goes through to what lies below.
    None,
    /// The whole element.
    #[default]
    Full,
    /// These rectangles, in output-local logical coordinates.
    Rects(Vec<Rect>),
}

/// One element of the shell on one output.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// The element, chosen by the shell.
    pub id: ElementId,
    /// Placement relative to windows.
    pub layer: SceneLayer,
    /// Order inside the layer (ascending: back to front).
    pub z: i32,
    /// Where the element is drawn, in output-local logical coordinates.
    pub rect: Rect,
    /// The image drawn into `rect`; `None` draws nothing (an input catcher).
    pub image: Option<ImageId>,
    /// The part of the image to draw, in image pixels; `None` draws all of it.
    pub source: Option<PixelRect>,
    /// Opacity, 0.0 to 1.0, multiplied with the image's alpha.
    pub opacity: f32,
    /// Clip, in output-local logical coordinates.
    pub clip: Option<Rect>,
    /// Whether the compositor blurs what lies behind the element (the compositor's
    /// blur, as for layer surfaces with the blur rule).
    pub blur_behind: bool,
    /// The input region.
    pub input: InputRegion,
    /// Whether the element belongs to the lock screen: drawn and given input
    /// while the session is locked (and only those then).
    pub lock_screen: bool,
    /// Whether the element is drawn at all (a hidden element keeps its image
    /// and takes no input).
    pub visible: bool,
    /// What the element is to the compositor beyond its drawing (contract
    /// 1.3).
    pub role: ElementRole,
}

impl Element {
    /// A visible, plain element with full opacity, a full input region, no
    /// image, no clip and no blur.
    pub fn new(id: ElementId, layer: SceneLayer, rect: Rect) -> Element {
        Element {
            id,
            layer,
            z: 0,
            rect,
            image: None,
            source: None,
            opacity: 1.0,
            clip: None,
            blur_behind: false,
            input: InputRegion::Full,
            lock_screen: false,
            visible: true,
            role: ElementRole::Plain,
        }
    }
}

/// The complete list of the shell's elements on one output.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct SceneCommit {
    /// The output.
    pub output: OutputId,
    /// Every element of the shell on that output (an empty list removes
    /// them all).
    pub elements: Vec<Element>,
}

impl SceneCommit {
    /// A commit of `elements` on `output`.
    pub fn new(output: OutputId, elements: Vec<Element>) -> SceneCommit {
        SceneCommit { output, elements }
    }
}
