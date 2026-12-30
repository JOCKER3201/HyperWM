// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The test shell's scene and the rule that decides which pointer, touch and
//! tablet input it keeps.
//!
//! The scene is what a real desktop shell commits, without drawing anything
//! (the elements have no image, so they are input catchers):
//!
//! - one [`Kind::Desktop`] element on [`SceneLayer::Desktop`] that covers the
//!   whole output and takes input everywhere (the desktop and its wallpaper);
//! - one [`Kind::Panel`] element on [`SceneLayer::Panel`]: a strip of
//!   [`PANEL_HEIGHT`] logical pixels along the top edge of the output (the
//!   panel).
//!
//! The input rule is the one the embedding contract gives a shell
//! ([`hyperwm_embed::input`], contract 1.7): the shell keeps a pointer, touch
//! or tablet event only over one of its elements whose layer is the one
//! [`Host::input_layer_at`] names for the position, or above it. An element on
//! a lower layer lies under a client's window there, and the event is the
//! window's.

use hyperwm_embed::geometry::{Point, Rect, Size};
use hyperwm_embed::scene::{Element, InputRegion, SceneLayer};
use hyperwm_embed::{ElementId, Host, OutputId};

/// The height of the panel strip, in logical pixels.
pub const PANEL_HEIGHT: f64 = 48.0;

/// Which of the shell's elements an [`Element`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The element that covers the whole output on [`SceneLayer::Desktop`].
    Desktop,
    /// The strip along the top edge of the output on [`SceneLayer::Panel`].
    Panel,
}

impl Kind {
    /// The name the journal uses.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Desktop => "desktop",
            Kind::Panel => "panel",
        }
    }

    /// The scene layer of the element.
    pub fn layer(self) -> SceneLayer {
        match self {
            Kind::Desktop => SceneLayer::Desktop,
            Kind::Panel => SceneLayer::Panel,
        }
    }

    /// The low byte of the element id.
    fn code(self) -> u64 {
        match self {
            Kind::Desktop => 1,
            Kind::Panel => 2,
        }
    }

    /// The kind an element id carries.
    pub fn of(id: ElementId) -> Option<Kind> {
        match id.0 & 0xff {
            1 => Some(Kind::Desktop),
            2 => Some(Kind::Panel),
            _ => None,
        }
    }
}

/// The name of a scene layer as the journal writes it (`none` for no layer).
pub fn layer_name(layer: Option<SceneLayer>) -> String {
    match layer {
        Some(layer) => format!("{layer:?}").to_lowercase(),
        None => "none".to_string(),
    }
}

/// The shell's elements on an output of the given logical size, in
/// output-local coordinates.
pub fn elements(output: OutputId, size: Size) -> Vec<Element> {
    let id = |kind: Kind| ElementId(((output.0 as u64) << 8) | kind.code());
    let desktop = Element::new(
        id(Kind::Desktop),
        SceneLayer::Desktop,
        Rect {
            x: 0.0,
            y: 0.0,
            width: size.width,
            height: size.height,
        },
    );
    let panel = Element::new(
        id(Kind::Panel),
        SceneLayer::Panel,
        Rect {
            x: 0.0,
            y: 0.0,
            width: size.width,
            height: PANEL_HEIGHT.min(size.height),
        },
    );
    vec![desktop, panel]
}

/// Whether the element takes input at `local` (output-local coordinates).
fn takes_input_at(element: &Element, local: Point) -> bool {
    if !element.visible {
        return false;
    }
    match &element.input {
        InputRegion::None => false,
        InputRegion::Full => element.rect.contains(local),
        InputRegion::Rects(rects) => rects.iter().any(|r| r.contains(local)),
        _ => false,
    }
}

/// The element of `elements` that keeps an input event at `local`: the
/// topmost one (highest layer, then highest `z`, then last committed) that
/// takes input there and whose layer is `floor` or above.
pub fn element_at(elements: &[Element], local: Point, floor: SceneLayer) -> Option<Kind> {
    elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.layer >= floor && takes_input_at(e, local))
        .max_by_key(|(index, e)| (e.layer, e.z, *index))
        .and_then(|(_, e)| Kind::of(e.id))
}

/// What the shell decided for an input position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The lowest layer that takes input there ([`Host::input_layer_at`]).
    pub floor: Option<SceneLayer>,
    /// The element that keeps the event, `None` when the shell passes it on.
    pub element: Option<Kind>,
}

impl Decision {
    /// Whether the shell keeps the event.
    pub fn consumes(&self) -> bool {
        self.element.is_some()
    }
}

/// The shell's committed elements on one output.
#[derive(Clone, Debug)]
pub struct Committed {
    /// The output's logical size when the elements were committed.
    pub size: Size,
    /// The elements, in output-local coordinates.
    pub elements: Vec<Element>,
}

/// Decides what the shell does with an event at the global position
/// `position`, given the elements committed per output (by output id).
pub fn decide(
    host: &dyn Host,
    committed: &std::collections::HashMap<i64, Committed>,
    position: Point,
) -> Decision {
    let floor = host.input_layer_at(position);
    let Some(floor_layer) = floor else {
        // The compositor's own interface takes the input there.
        return Decision {
            floor,
            element: None,
        };
    };
    let element = host
        .outputs()
        .into_iter()
        .filter(|o| o.enabled)
        .find(|o| {
            Rect {
                x: o.position.x,
                y: o.position.y,
                width: o.logical_size.width,
                height: o.logical_size.height,
            }
            .contains(position)
        })
        .and_then(|o| {
            let scene = committed.get(&o.id.0)?;
            let local = Point {
                x: position.x - o.position.x,
                y: position.y - o.position.y,
            };
            element_at(&scene.elements, local, floor_layer)
        });
    Decision { floor, element }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size() -> Size {
        Size {
            width: 1920.0,
            height: 1080.0,
        }
    }

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn scene_has_a_desktop_and_a_panel() {
        let list = elements(OutputId(3), size());
        assert_eq!(list.len(), 2);
        assert_eq!(Kind::of(list[0].id), Some(Kind::Desktop));
        assert_eq!(Kind::of(list[1].id), Some(Kind::Panel));
        assert_ne!(list[0].id, list[1].id);
        assert_eq!(list[0].layer, SceneLayer::Desktop);
        assert_eq!(list[1].layer, SceneLayer::Panel);
        assert_eq!(list[0].input, InputRegion::Full);
        assert_eq!(list[0].rect.width, 1920.0);
        assert_eq!(list[1].rect.height, PANEL_HEIGHT);
    }

    #[test]
    fn element_ids_differ_between_outputs() {
        let a = elements(OutputId(1), size());
        let b = elements(OutputId(2), size());
        assert_ne!(a[0].id, b[0].id);
        assert_ne!(a[1].id, b[1].id);
    }

    #[test]
    fn bare_desktop_is_the_desktops() {
        let list = elements(OutputId(1), size());
        assert_eq!(
            element_at(&list, at(900.0, 600.0), SceneLayer::Desktop),
            Some(Kind::Desktop)
        );
    }

    #[test]
    fn panel_is_above_the_desktop() {
        let list = elements(OutputId(1), size());
        assert_eq!(
            element_at(&list, at(900.0, 10.0), SceneLayer::Desktop),
            Some(Kind::Panel)
        );
    }

    #[test]
    fn a_window_covers_the_desktop_but_not_the_panel() {
        let list = elements(OutputId(1), size());
        // Over a window the desktop lies under it: only the panel and above.
        assert_eq!(element_at(&list, at(900.0, 600.0), SceneLayer::Panel), None);
        assert_eq!(
            element_at(&list, at(900.0, 10.0), SceneLayer::Panel),
            Some(Kind::Panel)
        );
    }

    #[test]
    fn a_fullscreen_window_covers_the_panel_too() {
        let list = elements(OutputId(1), size());
        assert_eq!(element_at(&list, at(900.0, 10.0), SceneLayer::Raised), None);
    }

    #[test]
    fn outside_every_element_nothing_takes_input() {
        let list = elements(OutputId(1), size());
        assert_eq!(
            element_at(&list, at(2000.0, 10.0), SceneLayer::Desktop),
            None
        );
    }

    #[test]
    fn layer_names() {
        assert_eq!(layer_name(Some(SceneLayer::Panel)), "panel");
        assert_eq!(layer_name(None), "none");
    }
}
