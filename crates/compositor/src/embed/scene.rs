// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.12): the scene the shell commits (`Host::commit_scene`), kept per output
// as data for input routing (`crate::embed::input::shell_element_at`).
// Drawing the elements (the render pass on the shared Vulkan device) is
// fleet Picture and tools' `crate::embed::render`.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.
//
// The stacking order is hyperwm-embed's (`hyperwm_embed::scene`): layers
// back to front (`SceneLayer`'s order), inside a layer by ascending
// `Element::z`, and elements with equal `z` in the order of the commit. The
// topmost element whose input region contains a point takes it.

use std::collections::BTreeMap;

use hyperwm_embed::geometry::{Point, Rect};
use hyperwm_embed::scene::{Element, InputRegion, SceneCommit, SceneLayer};
use hyperwm_embed::{ElementId, OutputId};
use hyperwm_utils::memory::Mut;

/// The scene the shell committed, per output.
#[derive(Default)]
pub struct CommittedScene {
    /// The last commit of each output (an output without elements has no
    /// entry).
    pub outputs: Mut<BTreeMap<OutputId, SceneCommit>>,
}

/// A shell element found at a point, with its output.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneHit {
    /// The output the element is on.
    pub output: OutputId,
    /// The element.
    pub element: Element,
}

impl CommittedScene {
    /// Replaces the elements of the commit's output (an empty list removes
    /// them all).
    pub fn commit(&self, commit: SceneCommit) {
        let output = commit.output;
        let old = if commit.elements.is_empty() {
            self.outputs.borrow_mut().remove(&output)
        } else {
            self.outputs.borrow_mut().insert(output, commit)
        };
        drop(old);
    }

    /// Drops the elements of one output (the output went away).
    pub fn remove_output(&self, output: OutputId) {
        let old = self.outputs.borrow_mut().remove(&output);
        drop(old);
    }

    /// Drops every element (the shell went away).
    pub fn clear(&self) {
        let old = self.outputs.take();
        drop(old);
    }

    /// Whether the shell has no element on any output.
    pub fn is_empty(&self) -> bool {
        self.outputs.borrow().is_empty()
    }

    /// The element `id` and its output; with the same id on several outputs,
    /// the one on the output with the lowest id.
    pub fn element(&self, id: ElementId) -> Option<(OutputId, Element)> {
        self.outputs.borrow().iter().find_map(|(output, commit)| {
            commit
                .elements
                .iter()
                .find(|e| e.id == id)
                .map(|e| (*output, e.clone()))
        })
    }

    /// Whether element `id` exists on some output.
    pub fn contains(&self, id: ElementId) -> bool {
        self.element(id).is_some()
    }

    /// Whether `local` (output-local logical coordinates) on `output` lies
    /// in the input region of element `id` there.
    pub fn element_takes_input_at(&self, id: ElementId, output: OutputId, local: Point) -> bool {
        self.outputs.borrow().get(&output).is_some_and(|commit| {
            commit
                .elements
                .iter()
                .any(|e| e.id == id && takes_input_at(e, local))
        })
    }

    /// The topmost element on `output` at or above `min_layer` whose input
    /// region contains `local` (output-local logical coordinates); with
    /// `lock_screen_only` only lock-screen elements count.
    pub fn element_at(
        &self,
        output: OutputId,
        local: Point,
        min_layer: SceneLayer,
        lock_screen_only: bool,
    ) -> Option<SceneHit> {
        let outputs = self.outputs.borrow();
        let commit = outputs.get(&output)?;
        // Topmost: the highest layer, then the highest z, then the latest in
        // the commit among equal z.
        let mut best: Option<(SceneLayer, i32, usize)> = None;
        for (index, element) in commit.elements.iter().enumerate() {
            if element.layer < min_layer
                || (lock_screen_only && !element.lock_screen)
                || !takes_input_at(element, local)
            {
                continue;
            }
            let key = (element.layer, element.z, index);
            if best.is_none_or(|b| key > b) {
                best = Some(key);
            }
        }
        best.map(|(_, _, index)| SceneHit {
            output,
            element: commit.elements[index].clone(),
        })
    }
}

/// Whether `rect` contains `point` (left and top edges inclusive).
fn rect_contains(rect: &Rect, point: Point) -> bool {
    rect.contains(point)
}

/// Whether an element takes pointer and touch input at `local`: it is
/// visible, its input region contains the point and its clip (when it has
/// one) does too.
pub fn takes_input_at(element: &Element, local: Point) -> bool {
    // An `OverviewBackground` element is never drawn and never takes input
    // (contract 1.3; nothing uses the role since docs/OVERVIEW.md section
    // 13.1 item 1).
    if !element.visible || element.role == hyperwm_embed::scene::ElementRole::OverviewBackground {
        return false;
    }
    if let Some(clip) = &element.clip
        && !rect_contains(clip, local)
    {
        return false;
    }
    match &element.input {
        InputRegion::None => false,
        InputRegion::Full => rect_contains(&element.rect, local),
        InputRegion::Rects(rects) => rects.iter().any(|r| rect_contains(r, local)),
        // A region kind of a later contract revision: no input until this
        // side knows it.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(id: u64, layer: SceneLayer, rect: Rect) -> Element {
        Element::new(ElementId(id), layer, rect)
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn topmost_by_layer_then_z_then_commit_order() {
        let scene = CommittedScene::default();
        let mut raised = element(3, SceneLayer::Raised, rect(0.0, 0.0, 100.0, 100.0));
        raised.z = -5;
        let mut panel_high = element(2, SceneLayer::Panel, rect(0.0, 0.0, 100.0, 100.0));
        panel_high.z = 10;
        let desktop = element(1, SceneLayer::Desktop, rect(0.0, 0.0, 100.0, 100.0));
        let first = element(4, SceneLayer::Overlay, rect(50.0, 50.0, 10.0, 10.0));
        let second = element(5, SceneLayer::Overlay, rect(50.0, 50.0, 10.0, 10.0));
        scene.commit(SceneCommit::new(
            OutputId(1),
            vec![raised, panel_high, desktop, first, second],
        ));

        // The layer beats z; equal layer and z: the later element.
        let hit = scene
            .element_at(OutputId(1), pt(55.0, 55.0), SceneLayer::Desktop, false)
            .unwrap();
        assert_eq!(hit.element.id, ElementId(5));
        let hit = scene
            .element_at(OutputId(1), pt(10.0, 10.0), SceneLayer::Desktop, false)
            .unwrap();
        assert_eq!(hit.element.id, ElementId(3));
        // Below the minimum layer nothing counts.
        assert!(
            scene
                .element_at(OutputId(1), pt(10.0, 10.0), SceneLayer::Overlay, false)
                .is_none()
        );
        let hit = scene
            .element_at(OutputId(1), pt(10.0, 10.0), SceneLayer::Panel, false)
            .unwrap();
        assert_eq!(hit.element.id, ElementId(3));
        // Another output has nothing.
        assert!(
            scene
                .element_at(OutputId(2), pt(10.0, 10.0), SceneLayer::Desktop, false)
                .is_none()
        );
    }

    #[test]
    fn input_regions_visibility_and_clip() {
        let scene = CommittedScene::default();
        let mut none = element(1, SceneLayer::Overlay, rect(0.0, 0.0, 100.0, 100.0));
        none.input = InputRegion::None;
        let mut rects = element(2, SceneLayer::Raised, rect(0.0, 0.0, 100.0, 100.0));
        rects.input = InputRegion::Rects(vec![
            rect(0.0, 0.0, 10.0, 10.0),
            rect(200.0, 0.0, 10.0, 10.0),
        ]);
        let mut hidden = element(3, SceneLayer::Panel, rect(0.0, 0.0, 100.0, 100.0));
        hidden.visible = false;
        let mut clipped = element(4, SceneLayer::Desktop, rect(0.0, 0.0, 100.0, 100.0));
        clipped.clip = Some(rect(0.0, 0.0, 50.0, 50.0));
        scene.commit(SceneCommit::new(
            OutputId(0),
            vec![none, rects, hidden, clipped],
        ));

        let at = |x, y| {
            scene
                .element_at(OutputId(0), pt(x, y), SceneLayer::Desktop, false)
                .map(|h| h.element.id.0)
        };
        // InputRegion::None passes through; the rectangles of element 2
        // take input, also outside its drawn rect.
        assert_eq!(at(5.0, 5.0), Some(2));
        assert_eq!(at(205.0, 5.0), Some(2));
        // The hidden element takes nothing; the clipped one only in its clip.
        assert_eq!(at(20.0, 20.0), Some(4));
        assert_eq!(at(70.0, 70.0), None);
        // The right and bottom edges are outside.
        assert_eq!(at(50.0, 20.0), None);
    }

    #[test]
    fn the_overview_background_never_takes_input() {
        // Contract 1.3: an `OverviewBackground` element never takes input
        // (nor is it drawn); the wallpaper is an ordinary element for input.
        let scene = CommittedScene::default();
        let mut background = element(1, SceneLayer::Raised, rect(0.0, 0.0, 100.0, 100.0));
        background.role = hyperwm_embed::scene::ElementRole::OverviewBackground;
        let mut wallpaper = element(2, SceneLayer::Desktop, rect(0.0, 0.0, 100.0, 100.0));
        wallpaper.role = hyperwm_embed::scene::ElementRole::Wallpaper;
        scene.commit(SceneCommit::new(OutputId(0), vec![background, wallpaper]));
        let hit = scene
            .element_at(OutputId(0), pt(10.0, 10.0), SceneLayer::Desktop, false)
            .map(|h| h.element.id.0);
        assert_eq!(hit, Some(2));
        assert!(
            scene
                .element_at(OutputId(0), pt(10.0, 10.0), SceneLayer::Raised, false)
                .is_none()
        );
    }

    #[test]
    fn lock_screen_only_and_replacement() {
        let scene = CommittedScene::default();
        let panel = element(1, SceneLayer::Panel, rect(0.0, 0.0, 100.0, 100.0));
        let mut lock = element(2, SceneLayer::Overlay, rect(0.0, 0.0, 50.0, 50.0));
        lock.lock_screen = true;
        scene.commit(SceneCommit::new(OutputId(0), vec![panel, lock]));

        let hit = scene.element_at(OutputId(0), pt(70.0, 70.0), SceneLayer::Desktop, true);
        assert!(hit.is_none());
        let hit = scene
            .element_at(OutputId(0), pt(10.0, 10.0), SceneLayer::Desktop, true)
            .unwrap();
        assert_eq!(hit.element.id, ElementId(2));
        assert!(scene.contains(ElementId(1)));
        assert!(scene.element_takes_input_at(ElementId(1), OutputId(0), pt(70.0, 70.0)));
        assert!(!scene.element_takes_input_at(ElementId(2), OutputId(0), pt(70.0, 70.0)));

        // A new commit replaces the list; an empty one removes it.
        scene.commit(SceneCommit::new(
            OutputId(0),
            vec![element(7, SceneLayer::Desktop, rect(0.0, 0.0, 1.0, 1.0))],
        ));
        assert!(!scene.contains(ElementId(1)));
        assert_eq!(
            scene.element(ElementId(7)).map(|(o, _)| o),
            Some(OutputId(0))
        );
        scene.commit(SceneCommit::new(OutputId(0), Vec::new()));
        assert!(scene.is_empty());
    }
}
