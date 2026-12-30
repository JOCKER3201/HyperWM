// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `animation_tree()` is the thread-local global slot, filled on the first call; `animation_tree().pin().x()` reaches the tree.
// `get_animation_config` returns a copy of the map (it sits behind `Mut` in hyperwm-utils' tree).

use std::cell::Cell;
use std::collections::HashMap;

use hyperwm_utils::animation::animation_config::{AnimationConfigTree, AnimationPropertyConfig};
use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Object, Sp, make_unique};

/// The tree of animation configurations and the controller that edits it.
pub struct AnimationTreeController {
    animation_tree: AnimationConfigTree,
}

impl Object for AnimationTreeController {}
hyperwm_utils::impl_castable!(AnimationTreeController);

impl Default for AnimationTreeController {
    fn default() -> Self {
        Self::new()
    }
}

impl AnimationTreeController {
    pub fn new() -> Self {
        let s = Self {
            animation_tree: AnimationConfigTree::new(),
        };
        s.reset();
        s
    }

    pub fn reset(&self) {
        let t = &self.animation_tree;
        t.create_node("__internal_fadeCTM", "");
        t.create_node("global", "");

        // global
        t.create_node("windows", "global");
        t.create_node("layers", "global");
        t.create_node("fade", "global");
        t.create_node("border", "global");
        t.create_node("borderangle", "global");
        t.create_node("shadowangle", "global");
        t.create_node("glowangle", "global");
        t.create_node("workspaces", "global");
        t.create_node("zoomFactor", "global");
        t.create_node("monitorAdded", "global");

        // layer
        t.create_node("layersIn", "layers");
        t.create_node("layersOut", "layers");

        // windows
        t.create_node("windowsIn", "windows");
        t.create_node("windowsOut", "windows");
        t.create_node("windowsMove", "windows");

        // fade
        t.create_node("fadeIn", "fade");
        t.create_node("fadeOut", "fade");
        t.create_node("fadeSwitch", "fade");
        t.create_node("fadeShadow", "fade");
        t.create_node("fadeGlow", "fade");
        t.create_node("fadeDim", "fade");
        t.create_node("fadeLayers", "fade");
        t.create_node("fadeLayersIn", "fadeLayers");
        t.create_node("fadeLayersOut", "fadeLayers");
        t.create_node("fadePopups", "fade");
        t.create_node("fadePopupsIn", "fadePopups");
        t.create_node("fadePopupsOut", "fadePopups");
        t.create_node("fadeDpms", "fade");

        // workspaces
        t.create_node("workspacesIn", "workspaces");
        t.create_node("workspacesOut", "workspaces");
        t.create_node("specialWorkspace", "workspaces");
        t.create_node("specialWorkspaceIn", "specialWorkspace");
        t.create_node("specialWorkspaceOut", "specialWorkspace");

        // init the root nodes
        t.set_config_for_node("global", 1, 8.0, "default", "");
        t.set_config_for_node("__internal_fadeCTM", 1, 5.0, "linear", "");
        t.set_config_for_node("borderangle", 0, 1.0, "default", "");
        t.set_config_for_node("shadowangle", 0, 1.0, "default", "");
        t.set_config_for_node("glowangle", 0, 1.0, "default", "");
    }

    pub fn get_animation_config(&self) -> HashMap<String, Sp<AnimationPropertyConfig>> {
        self.animation_tree.get_full_config()
    }

    pub fn get_animation_property_config(&self, name: &str) -> Sp<AnimationPropertyConfig> {
        self.animation_tree.get_config(name)
    }

    /// Sets the animation config of a node (`style` defaults to "").
    pub fn set_config_for_node(
        &self,
        name: &str,
        enabled: bool,
        speed: f32,
        bezier: &str,
        style: &str,
    ) {
        self.animation_tree
            .set_config_for_node(name, enabled as i32, speed, bezier, style);
    }

    pub fn node_exists(&self, name: &str) -> bool {
        self.animation_tree.node_exists(name)
    }
}

global!(static ANIMATION_TREE: AnimationTreeController);

thread_local! {
    static ANIMATION_TREE_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn animation_tree() -> &'static Global<AnimationTreeController> {
    if !ANIMATION_TREE_MADE.with(|m| m.replace(true)) {
        ANIMATION_TREE.set(make_unique(AnimationTreeController::new()));
    }
    &ANIMATION_TREE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_has_the_default_nodes_and_root_values() {
        let tree = animation_tree().pin();
        for n in [
            "global",
            "windowsIn",
            "fadePopupsOut",
            "specialWorkspaceOut",
            "__internal_fadeCTM",
        ] {
            assert!(tree.node_exists(n), "{n}");
        }
        assert!(!tree.node_exists("nope"));
        let g = tree.get_animation_property_config("global");
        assert_eq!(g.internal_speed.get(), 8.0);
        assert_eq!(g.internal_bezier.get(), "default");
        // children inherit the global values
        let w = tree.get_animation_property_config("windowsIn");
        assert_eq!(w.p_values.pin().internal_speed.get(), 8.0);
        tree.set_config_for_node("windows", false, 3.0, "linear", "popin");
        let w = tree.get_animation_property_config("windowsIn");
        assert_eq!(w.p_values.pin().internal_enabled.get(), 0);
        assert_eq!(w.p_values.pin().internal_style.get(), "popin");
        let b = tree.get_animation_property_config("borderangle");
        assert_eq!(b.internal_enabled.get(), 0);
    }
}
