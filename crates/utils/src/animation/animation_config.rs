// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Assigning a configuration assigns every `Mut` field of the shared struct.
// `get_full_config` returns a copy of the map (it is behind `Mut`).

use std::collections::HashMap;

use crate::memory::{Mut, Object, Sp, Wp, make_shared};

/// Structure for animation properties.
/// Config properties need to have a static lifetime to allow for config reload.
pub struct AnimationPropertyConfig {
    pub overridden: Mut<bool>,

    pub internal_bezier: Mut<String>,
    pub internal_style: Mut<String>,
    pub internal_speed: Mut<f32>,
    pub internal_enabled: Mut<i32>,

    pub p_values: Mut<Wp<AnimationPropertyConfig>>,
    pub p_parent_animation: Mut<Wp<AnimationPropertyConfig>>,
}

impl Object for AnimationPropertyConfig {}

impl Default for AnimationPropertyConfig {
    fn default() -> Self {
        AnimationPropertyConfig {
            overridden: Mut::new(false),
            internal_bezier: Mut::new(String::new()),
            internal_style: Mut::new(String::new()),
            internal_speed: Mut::new(0.0),
            internal_enabled: Mut::new(-1),
            p_values: Mut::new(Wp::null()),
            p_parent_animation: Mut::new(Wp::null()),
        }
    }
}

impl AnimationPropertyConfig {
    #[allow(clippy::too_many_arguments)]
    fn assign(
        &self,
        overridden: bool,
        internal_bezier: String,
        internal_style: String,
        internal_speed: f32,
        internal_enabled: i32,
        p_values: Wp<AnimationPropertyConfig>,
        p_parent_animation: Wp<AnimationPropertyConfig>,
    ) {
        self.overridden.set(overridden);
        self.internal_bezier.set(internal_bezier);
        self.internal_style.set(internal_style);
        self.internal_speed.set(internal_speed);
        self.internal_enabled.set(internal_enabled);
        self.p_values.set(p_values);
        self.p_parent_animation.set(p_parent_animation);
    }
}

/// A class to manage AnimationPropertyConfig objects in a tree structure.
#[derive(Default)]
pub struct AnimationConfigTree {
    animation_config: Mut<HashMap<String, Sp<AnimationPropertyConfig>>>,
}

impl Object for AnimationConfigTree {}

impl AnimationConfigTree {
    pub fn new() -> AnimationConfigTree {
        AnimationConfigTree::default()
    }

    /// The config named `name`; inserts a null entry when it is missing.
    fn index(&self, name: &str) -> Sp<AnimationPropertyConfig> {
        self.animation_config
            .borrow_mut()
            .entry(name.to_string())
            .or_default()
            .clone()
    }

    /// Add a new animation node inheriting from a parent.
    /// If parent is empty, a root node will be created that references it's own values.
    /// Make sure the parent node has already been created through this interface.
    /// An empty `parent` creates a root node.
    pub fn create_node(&self, node_name: &str, parent: &str) {
        let mut p_config = self.index(node_name);
        if !p_config.valid() {
            p_config = make_shared(AnimationPropertyConfig::default());
        }

        let mut parent_ref: Wp<AnimationPropertyConfig> = Wp::null();
        if !parent.is_empty() && self.animation_config.borrow().contains_key(parent) {
            parent_ref = self.index(parent).downgrade();
        }

        let p_values = if parent_ref.valid() {
            parent_ref.pin().p_values.get()
        } else {
            p_config.downgrade()
        };
        let p_parent_animation = if parent_ref.valid() {
            parent_ref.clone()
        } else {
            p_config.downgrade()
        };
        p_config.assign(
            false,
            String::new(),
            String::new(),
            0.0,
            -1,
            p_values,
            p_parent_animation,
        );

        self.animation_config
            .borrow_mut()
            .insert(node_name.to_string(), p_config);
    }

    /// check if a node name has been created using createNode
    pub fn node_exists(&self, node_name: &str) -> bool {
        self.animation_config.borrow().contains_key(node_name)
    }

    /// Override the values of a node. The root node can also be overriden.
    /// An empty `style` keeps the default style.
    pub fn set_config_for_node(
        &self,
        node_name: &str,
        enabled: i32,
        speed: f32,
        bezier: &str,
        style: &str,
    ) {
        let p_config = self.index(node_name);
        if !p_config.valid() {
            return;
        }

        let parent = p_config.p_parent_animation.get(); // keep the parent!
        p_config.assign(
            true,
            bezier.to_string(),
            style.to_string(),
            speed,
            enabled,
            p_config.downgrade(),
            parent,
        );

        self.set_anim_for_children(p_config);
    }

    /// Panics when the node does not exist (an out-of-range lookup).
    #[track_caller]
    pub fn get_config(&self, name: &str) -> Sp<AnimationPropertyConfig> {
        match self.animation_config.borrow().get(name) {
            Some(c) => c.clone(),
            None => panic!("unordered_map::at: key not found"),
        }
    }

    pub fn get_full_config(&self) -> HashMap<String, Sp<AnimationPropertyConfig>> {
        self.animation_config.get()
    }

    fn set_anim_for_children(&self, panim: Sp<AnimationPropertyConfig>) {
        let entries: Vec<Sp<AnimationPropertyConfig>> =
            self.animation_config.borrow().values().cloned().collect();
        for anim in entries {
            if anim.p_parent_animation.get() == panim && !anim.overridden.get() {
                // if a child isnt overridden, set the values of the parent
                anim.p_values.set(panim.p_values.get());

                self.set_anim_for_children(anim);
            }
        }
    }
}
