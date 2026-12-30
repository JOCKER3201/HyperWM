// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The node data lives in `Sp`; its fields are `Mut` cells, its `children` a `Mut<[Wp; 2]>`.
// Removing a node from the node list compares the `Sp`s (identity).
// `move_to_root`'s references into the parents' children arrays are (node, slot index) pairs.
// The fake node that `predict_size_for_new_target` needs only carries its box; the box is computed directly.
// The guard of `resize_target`'s non-smart branch runs at each exit of that branch (`snap_all`).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::string::stoi::stoi;
use hyperwm_utils::string::var_list2::VarList2;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::{
    ConfigErrorCode, ConfigErrorLevel, ErrorResult, config_error,
};
use crate::desktop::desktop_types::WindowSp;
use crate::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::window::window::{
    INPUT_EXTENTS, RESERVED_EXTENTS, SKIP_FULLSCREEN_PRIORITY, valid_mapped,
};
use crate::helpers::math::direction::Direction;
use crate::helpers::math::math::VECTOR2D_MAX;
use crate::helpers::misc_functions::{get_plus_minus_keyword_result, vec_to_rect_distance_squared};
use crate::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use crate::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use crate::layout::layout_manager::{
    CORNER_NONE, G_LAYOUT_MANAGER, RectCorner, edge_bottom, edge_left, edge_right, edge_top,
};
use crate::layout::space::space::{RecalculateReason, Space};
use crate::layout::target::target::{ITarget, TARGET_UPDATE_NONE};
use crate::macros::sticks;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::state::monitor_layout_controller::monitor_layout_controller;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::workspace::abstract_workspace::WorkspaceType;
use hyperwm_config::shared::types::{Float, Integer};

/// The data of a dwindle node.
pub struct DwindleNodeData {
    /// The parent node.
    pub p_parent: Mut<Wp<DwindleNodeData>>,
    /// Whether this is an inner node (it has children) rather than a leaf holding a target.
    pub is_node: Mut<bool>,
    /// The target of a leaf node.
    pub p_target: Mut<Wp<dyn ITarget>>,
    /// `children`.
    pub children: Mut<[Wp<DwindleNodeData>; 2]>,
    /// `self`.
    pub self_: Mut<Wp<DwindleNodeData>>,
    /// For preserve_split.
    pub split_top: Mut<bool>,
    /// `box`.
    pub box_: Mut<CBox>,
    /// The split ratio: the first child takes `ratio / 2` of the node's box along the split (1.0 is an even split).
    pub split_ratio: Mut<f32>,
    /// `valid`.
    pub valid: Mut<bool>,
    /// Whether the fullscreen checks are skipped for this node.
    pub ignore_fullscreen_checks: Mut<bool>,
}

impl Default for DwindleNodeData {
    fn default() -> Self {
        DwindleNodeData {
            p_parent: Mut::new(Wp::null()),
            is_node: Mut::new(false),
            p_target: Mut::new(Wp::null()),
            children: Mut::new([Wp::null(), Wp::null()]),
            self_: Mut::new(Wp::null()),
            split_top: Mut::new(false),
            box_: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            split_ratio: Mut::new(1.0),
            valid: Mut::new(true),
            ignore_fullscreen_checks: Mut::new(false),
        }
    }
}

impl Object for DwindleNodeData {}
hyperwm_utils::impl_castable!(DwindleNodeData);

impl PartialEq for DwindleNodeData {
    /// For list lookup.
    fn eq(&self, rhs: &DwindleNodeData) -> bool {
        self.p_target.lock() == rhs.p_target.lock()
            && self.box_.get() == rhs.box_.get()
            && self.p_parent.get() == rhs.p_parent.get()
            && self.child(0) == rhs.child(0)
            && self.child(1) == rhs.child(1)
    }
}

impl DwindleNodeData {
    /// `children[i]`.
    pub fn child(&self, i: usize) -> Wp<DwindleNodeData> {
        self.children.borrow()[i].clone()
    }

    /// `children[i] = node`.
    pub fn set_child(&self, i: usize, node: Wp<DwindleNodeData>) {
        let old = std::mem::replace(&mut self.children.borrow_mut()[i], node);
        drop(old);
    }

    /// Recalculates the size and position of a node recursively, with the
    /// horizontal and vertical overrides. `force` is only passed on.
    #[allow(clippy::only_used_in_recursion)]
    pub fn recalc_size_pos_recursive(
        &self,
        force: bool,
        horizontal_override: bool,
        vertical_override: bool,
    ) {
        if self.child(0).valid() {
            thread_local! {
                static PSMARTSPLIT: ConfigValue<Integer> = ConfigValue::new("dwindle:smart_split");
                static PPRESERVESPLIT: ConfigValue<Integer> = ConfigValue::new("dwindle:preserve_split");
                static PFLMULT: ConfigValue<Float> = ConfigValue::new("dwindle:split_width_multiplier");
                static PPRECISEMOUSEMOVE: ConfigValue<Integer> = ConfigValue::new("dwindle:precise_mouse_move");
            }

            let box_ = self.box_.get();

            if PPRESERVESPLIT.with(|v| v.get()) == 0
                && PSMARTSPLIT.with(|v| v.get()) == 0
                && PPRECISEMOUSEMOVE.with(|v| v.get()) == 0
            {
                self.split_top
                    .set(box_.h * f64::from(PFLMULT.with(|v| v.get())) > box_.w);
            }

            if vertical_override {
                self.split_top.set(true);
            } else if horizontal_override {
                self.split_top.set(false);
            }

            let splitside = !self.split_top.get();
            let split_ratio = f64::from(self.split_ratio.get());
            let child0 = self.child(0).pin();
            let child1 = self.child(1).pin();

            if splitside {
                // split left/right
                let firstsize = f64::from((box_.w / 2.0 * split_ratio) as f32);
                child0
                    .box_
                    .set(*CBox::new(box_.x, box_.y, firstsize, box_.h).no_negative_size());
                child1.box_.set(
                    *CBox::new(box_.x + firstsize, box_.y, box_.w - firstsize, box_.h)
                        .no_negative_size(),
                );
            } else {
                // split top/bottom
                let firstsize = f64::from((box_.h / 2.0 * split_ratio) as f32);
                child0
                    .box_
                    .set(*CBox::new(box_.x, box_.y, box_.w, firstsize).no_negative_size());
                child1.box_.set(
                    *CBox::new(box_.x, box_.y + firstsize, box_.w, box_.h - firstsize)
                        .no_negative_size(),
                );
            }

            child0.recalc_size_pos_recursive(force, false, false);
            child1.recalc_size_pos_recursive(force, false, false);
        } else if !self.p_target.expired() {
            self.p_target
                .pin()
                .set_position_global_box(self.box_.get(), TARGET_UPDATE_NONE);
        }
    }
}

/// The pseudo-drag flags of the algorithm.
#[allow(dead_code)] // never read
#[derive(Clone, Copy, Debug, Default)]
struct PseudoDragFlags {
    started: bool,
    pseudo: bool,
    x_extent: bool,
    y_extent: bool,
}

/// The dwindle algorithm.
pub struct DwindleAlgorithm {
    mode: ModeAlgorithmBase,
    /// The data of the dwindle nodes.
    dwindle_nodes_data: Mut<Vec<Sp<DwindleNodeData>>>,
    /// The pseudo-drag flags.
    #[allow(dead_code)] // never read
    pseudo_drag_flags: Mut<PseudoDragFlags>,
    /// The focal point override: for window creation while tiling.
    override_focal_point: Mut<Option<Vector2D>>,
    /// The direction override.
    override_direction: Mut<Direction>,
}

impl Object for DwindleAlgorithm {}
hyperwm_utils::impl_castable!(DwindleAlgorithm: dyn ITiledAlgorithm, dyn IModeAlgorithm);

impl Default for DwindleAlgorithm {
    fn default() -> Self {
        DwindleAlgorithm::new()
    }
}

impl DwindleAlgorithm {
    /// Creates the algorithm.
    pub fn new() -> DwindleAlgorithm {
        DwindleAlgorithm {
            mode: ModeAlgorithmBase::new(),
            dwindle_nodes_data: Mut::new(Vec::new()),
            pseudo_drag_flags: Mut::new(PseudoDragFlags::default()),
            override_focal_point: Mut::new(None),
            override_direction: Mut::new(Direction::Default),
        }
    }

    /// Creates the algorithm, with the base set up once the
    /// algorithm is held.
    pub fn create() -> Up<DwindleAlgorithm> {
        let algo = make_unique(DwindleAlgorithm::new());
        algo.mode
            .init(upcast!(algo.downgrade(), dyn IModeAlgorithm));
        algo
    }

    /// The factory the workspace algorithm matcher registers under
    /// "dwindle".
    pub fn create_tiled() -> Up<dyn ITiledAlgorithm> {
        upcast!(DwindleAlgorithm::create(), dyn ITiledAlgorithm)
    }

    /// The space of the parent algorithm; panics when there is none.
    fn parent_space(&self) -> Sp<Space> {
        self.mode.parent.pin().space()
    }

    /// Removes a node from the node list.
    fn erase_node(&self, node: &Sp<DwindleNodeData>) {
        self.dwindle_nodes_data.erase_if(|n| n == node);
    }

    /// Adds a target.
    fn add_target(&self, target: Sp<dyn ITarget>) {
        let work_area = self.parent_space().work_area(false);

        let pnode = make_shared(DwindleNodeData::default());
        self.dwindle_nodes_data.push(pnode.clone());
        pnode.self_.set(pnode.downgrade());

        let pmonitor = self.parent_space().workspace().monitor.get();
        let pworkspace = self.parent_space().workspace();

        thread_local! {
            static PUSEACTIVE: ConfigValue<Integer> = ConfigValue::new("dwindle:use_active_for_splits");
            static PDEFAULTSPLIT: ConfigValue<Float> = ConfigValue::new("dwindle:default_split_ratio");
            static PWIDTHMULTIPLIER: ConfigValue<Float> = ConfigValue::new("dwindle:split_width_multiplier");
            static PFORCESPLIT: ConfigValue<Integer> = ConfigValue::new("dwindle:force_split");
            static PERMANENTDIRECTIONOVERRIDE: ConfigValue<Integer> = ConfigValue::new("dwindle:permanent_direction_override");
            static PSMARTSPLIT: ConfigValue<Integer> = ConfigValue::new("dwindle:smart_split");
            static PSPLITBIAS: ConfigValue<Integer> = ConfigValue::new("dwindle:split_bias");
            static PPRECISEMOUSEMOVE: ConfigValue<Integer> = ConfigValue::new("dwindle:precise_mouse_move");
        }
        let puseactive = PUSEACTIVE.with(|v| v.get());

        // Populate the node with our window's data
        pnode.p_target.set(target.downgrade());
        pnode.is_node.set(false);

        let mut openingon: Sp<DwindleNodeData> = Sp::null();

        let override_focal_point = self.override_focal_point.get();
        let mousecoords = override_focal_point
            .unwrap_or_else(|| G_INPUT_MANAGER.pin().get_mouse_coords_internal());
        let active_mon = focus_state().monitor();

        if (pworkspace == active_mon.active_workspace.get()
            || (pworkspace.type_() == WorkspaceType::Special
                && pmonitor.pin().active_special_workspace.valid()))
            && puseactive == 0
        {
            openingon = self.get_node_from_window(view_state().hit_test().window_at(
                mousecoords,
                RESERVED_EXTENTS | INPUT_EXTENTS | SKIP_FULLSCREEN_PRIORITY,
                Sp::null(),
            ));

            if !openingon.valid()
                && monitor_layout_controller().is_point_on_reserved_area(&mousecoords, active_mon)
            {
                openingon = self.get_closest_node(&mousecoords, Sp::null());
            }
        } else if puseactive != 0 || override_focal_point.is_some() {
            let active_window = focus_state().window();

            if let Some(focal) = override_focal_point {
                openingon = self.get_closest_node(&focal, Sp::null());
            } else if active_window.valid()
                && !active_window.is_floating()
                && active_window != target.window()
                && active_window.workspace.get() == pworkspace
                && active_window.mapped()
            {
                openingon = self.get_node_from_window(active_window);
            }

            if !openingon.valid() {
                openingon = self.get_closest_node(&mousecoords, target.clone());
            }
        } else {
            openingon = self.get_first_node();
        }

        // first, check if OPENINGON isn't too big.
        let predsizemax = if openingon.valid() {
            let b = openingon.box_.get();
            Vector2D::new(b.w, b.h)
        } else {
            pmonitor.pin().size.get()
        };
        let maxsize = target.max_size().unwrap_or(VECTOR2D_MAX);
        if maxsize.x < predsizemax.x || maxsize.y < predsizemax.y {
            // we can't continue. make it floating.
            self.erase_node(&pnode);
            self.mode.parent.pin().set_floating(target, true, true);
            return;
        }

        // last fail-safe to avoid duplicate fullscreens
        if (!openingon.valid() || openingon.p_target.lock() == target) && self.get_nodes() > 1 {
            for node in self.dwindle_nodes_data.snapshot() {
                let locked = node.p_target.lock();
                if locked.valid() && locked != target {
                    openingon = node;
                    break;
                }
            }
        }

        // if it's the first, it's easy. Make it maximise-sized.
        if !openingon.valid() || openingon.p_target.lock() == target {
            pnode.box_.set(work_area);
            pnode
                .p_target
                .pin()
                .set_position_global_box(pnode.box_.get(), TARGET_UPDATE_NONE);
            return;
        }

        // get the node under our cursor

        let newparent = make_shared(DwindleNodeData::default());
        self.dwindle_nodes_data.push(newparent.clone());

        // make the parent have the OPENINGON's stats
        newparent.box_.set(openingon.box_.get());
        newparent.p_parent.set(openingon.p_parent.get());
        newparent.is_node.set(true); // it is a node
        newparent.split_ratio.set(hyperwm_utils::math::clamp(
            PDEFAULTSPLIT.with(|v| v.get()),
            0.1,
            1.9,
        ));

        let pwidthmultiplier = f64::from(PWIDTHMULTIPLIER.with(|v| v.get()));

        // if cursor over first child, make it first, etc
        let npbox = newparent.box_.get();
        let sidebyside = npbox.w > npbox.h * pwidthmultiplier;
        newparent.split_top.set(!sidebyside);

        let mut horizontal_override = false;
        let mut vertical_override = false;

        let override_direction = self.override_direction.get();
        // let user select position -> top, right, bottom, left
        if override_direction != Direction::Default {
            // this is horizontal
            if (override_direction as i8) % 2 == 0 {
                vertical_override = true;
            } else {
                horizontal_override = true;
            }

            // 0 -> top and left | 1,2 -> right and bottom
            if (override_direction as i8) % 3 == 0 {
                newparent.set_child(1, openingon.downgrade());
                newparent.set_child(0, pnode.downgrade());
            } else {
                newparent.set_child(0, openingon.downgrade());
                newparent.set_child(1, pnode.downgrade());
            }

            // whether or not the override persists after opening one window
            if PERMANENTDIRECTIONOVERRIDE.with(|v| v.get()) == 0 {
                self.override_direction.set(Direction::Default);
            }
        } else if PSMARTSPLIT.with(|v| v.get()) == 1
            || (PPRECISEMOUSEMOVE.with(|v| v.get()) == 1
                && G_LAYOUT_MANAGER
                    .pin()
                    .drag_controller()
                    .was_dragging_window())
        {
            let parent_center = npbox.pos() + npbox.size() / 2.0;
            let parent_proportions = npbox.h / npbox.w;
            let delta = mousecoords - parent_center;
            let delta_slope = delta.y / delta.x;

            if delta_slope.abs() < parent_proportions {
                if delta.x > 0.0 {
                    // right
                    newparent.split_top.set(false);
                    newparent.set_child(0, openingon.downgrade());
                    newparent.set_child(1, pnode.downgrade());
                } else {
                    // left
                    newparent.split_top.set(false);
                    newparent.set_child(0, pnode.downgrade());
                    newparent.set_child(1, openingon.downgrade());
                }
            } else if delta.y > 0.0 {
                // bottom
                newparent.split_top.set(true);
                newparent.set_child(0, openingon.downgrade());
                newparent.set_child(1, pnode.downgrade());
            } else {
                // top
                newparent.split_top.set(true);
                newparent.set_child(0, pnode.downgrade());
                newparent.set_child(1, openingon.downgrade());
            }
        } else if PFORCESPLIT.with(|v| v.get()) == 0
            || override_focal_point.is_some()
            || G_LAYOUT_MANAGER
                .pin()
                .drag_controller()
                .was_dragging_window()
        {
            if (sidebyside && mousecoords.x < npbox.x + (npbox.w / 2.0))
                || (!sidebyside && mousecoords.y < npbox.y + (npbox.h / 2.0))
            {
                // we are hovering over the first node, make PNODE first.
                newparent.set_child(1, openingon.downgrade());
                newparent.set_child(0, pnode.downgrade());
            } else {
                // we are hovering over the second node, make PNODE second.
                newparent.set_child(0, openingon.downgrade());
                newparent.set_child(1, pnode.downgrade());
            }
        } else if PFORCESPLIT.with(|v| v.get()) == 1 {
            newparent.set_child(1, openingon.downgrade());
            newparent.set_child(0, pnode.downgrade());
        } else {
            newparent.set_child(0, openingon.downgrade());
            newparent.set_child(1, pnode.downgrade());
        }

        // split in favor of a specific window
        if PSPLITBIAS.with(|v| v.get()) != 0 && newparent.child(0) == pnode {
            newparent.split_ratio.set(2.0 - newparent.split_ratio.get());
        }

        // and update the previous parent if it exists
        if let Some(opening_parent) = openingon.p_parent.try_pin() {
            if opening_parent.child(0) == openingon {
                opening_parent.set_child(0, newparent.downgrade());
            } else {
                opening_parent.set_child(1, newparent.downgrade());
            }
        }

        // Update the children
        if !vertical_override && (npbox.w * pwidthmultiplier > npbox.h || horizontal_override) {
            // split left/right -> forced
            openingon.box_.set(CBox::from_pos_size(
                npbox.pos(),
                Vector2D::new(npbox.w / 2.0, npbox.h),
            ));
            pnode.box_.set(CBox::from_pos_size(
                Vector2D::new(npbox.x + npbox.w / 2.0, npbox.y),
                Vector2D::new(npbox.w / 2.0, npbox.h),
            ));
        } else {
            // split top/bottom
            openingon.box_.set(CBox::from_pos_size(
                npbox.pos(),
                Vector2D::new(npbox.w, npbox.h / 2.0),
            ));
            pnode.box_.set(CBox::from_pos_size(
                Vector2D::new(npbox.x, npbox.y + npbox.h / 2.0),
                Vector2D::new(npbox.w, npbox.h / 2.0),
            ));
        }

        openingon.p_parent.set(newparent.downgrade());
        pnode.p_parent.set(newparent.downgrade());

        newparent.recalc_size_pos_recursive(false, horizontal_override, vertical_override);

        self.calculate_workspace();
    }

    /// Calculates the layout of the workspace.
    fn calculate_workspace(&self) {
        let pworkspace = self.parent_space().workspace();
        let pmonitor = pworkspace.monitor.get();

        if !pmonitor.valid() || fullscreen_controller().has_fullscreen_workspace(&pworkspace, true)
        {
            return;
        }

        let topnode = self.get_master_node();

        if topnode.valid() {
            topnode.box_.set(self.parent_space().work_area(false));
            topnode.recalc_size_pos_recursive(false, false, false);
        }
    }

    /// The node of a target.
    fn get_node_from_target(&self, t: &Sp<dyn ITarget>) -> Sp<DwindleNodeData> {
        self.dwindle_nodes_data
            .find(|n| n.p_target.get() == *t)
            .unwrap_or_default()
    }

    /// The node of a window.
    pub fn get_node_from_window(&self, w: WindowSp) -> Sp<DwindleNodeData> {
        if w.valid() {
            self.get_node_from_target(&w.layout_target())
        } else {
            Sp::null()
        }
    }

    /// The number of nodes.
    fn get_nodes(&self) -> i32 {
        self.dwindle_nodes_data.len() as i32
    }

    /// The first node.
    fn get_first_node(&self) -> Sp<DwindleNodeData> {
        if self.dwindle_nodes_data.is_empty() {
            Sp::null()
        } else {
            self.dwindle_nodes_data.at(0)
        }
    }

    /// The node closest to a point, skipping a target.
    fn get_closest_node(&self, point: &Vector2D, skip: Sp<dyn ITarget>) -> Sp<DwindleNodeData> {
        let mut res: Sp<DwindleNodeData> = Sp::null();
        let mut dist_closest: f64 = -1.0;
        for n in self.dwindle_nodes_data.snapshot() {
            if skip.valid() && n.p_target.get() == skip {
                continue;
            }

            let target = n.p_target.lock();
            if target.valid() && valid_mapped(&target.window()) {
                let b = n.box_.get();
                let dist_another =
                    vec_to_rect_distance_squared(point, &b.pos(), &(b.pos() + b.size()));
                if !res.valid() || f64::from(dist_another) < dist_closest {
                    res = n;
                    dist_closest = f64::from(dist_another);
                }
            }
        }
        res
    }

    /// The master node.
    fn get_master_node(&self) -> Sp<DwindleNodeData> {
        self.dwindle_nodes_data
            .find(|n| !n.p_parent.valid())
            .unwrap_or_default()
    }

    /// Toggles the split direction of a node.
    fn toggle_split(&self, x: &Sp<DwindleNodeData>) -> bool {
        if !x.valid() || !x.p_parent.valid() {
            return false;
        }

        if fullscreen_controller().is_fullscreen(&x.p_target.pin().window()) {
            return false;
        }

        let parent = x.p_parent.pin();
        parent.split_top.set(!parent.split_top.get());

        parent.recalc_size_pos_recursive(false, false, false);

        true
    }

    /// Swaps the split of a node.
    fn swap_split(&self, x: &Sp<DwindleNodeData>) -> bool {
        if fullscreen_controller().is_fullscreen(&x.p_target.pin().window()) || !x.p_parent.valid()
        {
            return false;
        }

        let parent = x.p_parent.pin();
        parent.children.borrow_mut().swap(0, 1);

        parent.recalc_size_pos_recursive(false, false, false);

        true
    }

    /// Rotates the split of a node by an angle (90 degrees by default).
    fn rotate_split(&self, x: &Sp<DwindleNodeData>, angle: i32) {
        if !x.valid() || !x.p_parent.valid() {
            return;
        }

        if fullscreen_controller().is_fullscreen(&x.p_target.pin().window()) {
            return;
        }

        // normalize the angle to multiples of 90 degrees
        let normalized_angle = (((angle / 90) % 4) + 4) % 4; // ensures positive modulo

        let p_parent = x.p_parent.pin();

        let mut should_swap = false;

        match normalized_angle {
            0 => {} // 0 degrees - no change
            1 => {
                if p_parent.split_top.get() {
                    should_swap = true;
                }
                p_parent.split_top.set(!p_parent.split_top.get());
            }
            2 => should_swap = true,
            3 => {
                if !p_parent.split_top.get() {
                    should_swap = true;
                }
                p_parent.split_top.set(!p_parent.split_top.get());
            }
            _ => {} // should never happen
        }

        if should_swap {
            p_parent.children.borrow_mut().swap(0, 1);
        }

        p_parent.recalc_size_pos_recursive(false, false, false);
    }

    /// Moves a node to the root of the tree.
    fn move_to_root(&self, x: &Sp<DwindleNodeData>, stable: bool) -> bool {
        if !x.valid() || !x.p_parent.valid() {
            return false;
        }

        if fullscreen_controller().is_fullscreen(&x.p_target.pin().window()) {
            return false;
        }

        // already at root
        if !x.p_parent.pin().p_parent.valid() {
            return false;
        }

        let x_parent = x.p_parent.lock();
        let node_slot = if x_parent.child(0) == *x { 0 } else { 1 };

        // instead of [getMasterNodeOnWorkspace], we walk back to root since we need
        // to know which children of root is our ancestor
        let mut p_ancestor = x.clone();
        let mut p_root = x.p_parent.lock();
        while p_root.p_parent.valid() {
            p_ancestor = p_root.clone();
            p_root = p_root.p_parent.lock();
        }

        let swap_slot = if p_root.child(0) == p_ancestor { 1 } else { 0 };
        // swap the node and the swapped node
        let p_node_old = x_parent.child(node_slot);
        let p_swap_old = p_root.child(swap_slot);
        x_parent.set_child(node_slot, p_swap_old);
        p_root.set_child(swap_slot, p_node_old);
        // swap the parents of the two nodes
        let p_node = x_parent.child(node_slot).pin();
        let p_swap = p_root.child(swap_slot).pin();
        let p_node_parent = p_node.p_parent.get();
        p_node.p_parent.set(p_swap.p_parent.get());
        p_swap.p_parent.set(p_node_parent);

        // [stable] in that the focused window occupies same side of screen
        if stable {
            p_root.children.borrow_mut().swap(0, 1);
        }

        p_root.recalc_size_pos_recursive(false, false, false);

        true
    }
}

impl IModeAlgorithm for DwindleAlgorithm {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }

    fn new_target(&self, target: Sp<dyn ITarget>) {
        self.add_target(target);
    }

    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        self.override_focal_point.set(focal_point);
        self.add_target(target);
        self.override_focal_point.set(None);
    }

    fn remove_target(&self, target: Sp<dyn ITarget>) {
        if !target.valid() {
            return;
        }

        let pnode = self.get_node_from_target(&target);

        if !pnode.valid() {
            crate::log!(Err, "onWindowRemovedTiling node null?");
            return;
        }

        if fullscreen_controller().is_fullscreen(&target.window()) {
            let window = target.window();
            fullscreen_controller().set_fullscreen_mode_full(
                &window,
                Some(FullscreenMode::None),
                None,
                None,
                crate::managers::fullscreen::fullscreen_types::FullscreenMutationContext::Normal,
            );
        }

        let pparent = pnode.p_parent.lock();

        if !pparent.valid() {
            crate::log!(Debug, "Removing last node (dwindle)");
            self.erase_node(&pnode);
            return;
        }

        let psibling = if pparent.child(0) == pnode {
            pparent.child(1)
        } else {
            pparent.child(0)
        }
        .lock();

        psibling.p_parent.set(pparent.p_parent.get());

        if let Some(grand) = pparent.p_parent.try_pin() {
            if grand.child(0) == pparent {
                grand.set_child(0, psibling.downgrade());
            } else {
                grand.set_child(1, psibling.downgrade());
            }
        }

        pparent.valid.set(false);
        pnode.valid.set(false);

        self.erase_node(&pparent);
        self.erase_node(&pnode);

        self.recalculate(RecalculateReason::Unknown);
    }

    fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        if !valid_mapped(&target.window()) {
            return;
        }

        let pnode = self.get_node_from_target(&target);

        if !pnode.valid() {
            return;
        }

        thread_local! {
            static PANIMATE: ConfigValue<Integer> = ConfigValue::new("misc:animate_manual_resizes");
            static PSMARTRESIZING: ConfigValue<Integer> = ConfigValue::new("dwindle:smart_resizing");
        }
        let force = PANIMATE.with(|v| v.get()) == 0;

        // get some data about our window
        let pmonitor = self.parent_space().workspace().monitor.get();
        let monitor_workarea = pmonitor.pin().logical_box_minus_reserved();
        let box_ = target.position();
        let displayleft = sticks(box_.x, monitor_workarea.x);
        let displayright = sticks(box_.x + box_.w, monitor_workarea.x + monitor_workarea.w);
        let displaytop = sticks(box_.y, monitor_workarea.y);
        let displaybottom = sticks(box_.y + box_.h, monitor_workarea.y + monitor_workarea.h);

        // construct allowed movement
        let mut allowed_movement = delta;
        if displayleft && displayright {
            allowed_movement.x = 0.0;
        }

        if displaybottom && displaytop {
            allowed_movement.y = 0.0;
        }

        let clamp_ratio = |v: f64| -> f32 { hyperwm_utils::math::clamp(v, 0.1, 1.9) as f32 };

        let snap_all = || {
            // snap all windows, don't animate resizes if they are manual
            if target == G_LAYOUT_MANAGER.pin().drag_controller().target() {
                for w in self.dwindle_nodes_data.snapshot() {
                    if w.is_node.get() {
                        continue;
                    }

                    w.p_target.pin().warp_position_size();
                }
            }
        };

        if PSMARTRESIZING.with(|v| v.get()) == 1 {
            // Identify inner and outer nodes for both directions
            let mut pvouter: Sp<DwindleNodeData> = Sp::null();
            let mut pvinner: Sp<DwindleNodeData> = Sp::null();
            let mut phouter: Sp<DwindleNodeData> = Sp::null();
            let mut phinner: Sp<DwindleNodeData> = Sp::null();

            let corner = i32::from(corner);
            let left = edge_left(corner) || displayright;
            let top = edge_top(corner) || displaybottom;
            let right = edge_right(corner) || displayleft;
            let bottom = edge_bottom(corner) || displaytop;
            let none = corner == i32::from(CORNER_NONE);

            let mut pcurrent = pnode.clone();
            while pcurrent.valid() && pcurrent.p_parent.valid() {
                let pparent = pcurrent.p_parent.pin();

                if !pvouter.valid()
                    && pparent.split_top.get()
                    && (none
                        || (top && pparent.child(1) == pcurrent)
                        || (bottom && pparent.child(0) == pcurrent))
                {
                    pvouter = pcurrent.clone();
                } else if !pvouter.valid() && !pvinner.valid() && pparent.split_top.get() {
                    pvinner = pcurrent.clone();
                } else if !phouter.valid()
                    && !pparent.split_top.get()
                    && (none
                        || (left && pparent.child(1) == pcurrent)
                        || (right && pparent.child(0) == pcurrent))
                {
                    phouter = pcurrent.clone();
                } else if !phouter.valid() && !phinner.valid() && !pparent.split_top.get() {
                    phinner = pcurrent.clone();
                }

                if pvouter.valid() && phouter.valid() {
                    break;
                }

                pcurrent = pcurrent.p_parent.lock();
            }

            if phouter.valid() {
                let parent = phouter.p_parent.pin();
                parent.split_ratio.set(clamp_ratio(
                    f64::from(parent.split_ratio.get())
                        + allowed_movement.x * 2.0 / parent.box_.get().w,
                ));

                if phinner.valid() {
                    let original = phinner.box_.get().w;
                    parent.recalc_size_pos_recursive(force, false, false);
                    let inner_parent = phinner.p_parent.pin();
                    if inner_parent.child(0) == phinner {
                        inner_parent.split_ratio.set(clamp_ratio(
                            (original - allowed_movement.x) / inner_parent.box_.get().w * 2.0,
                        ));
                    } else {
                        inner_parent.split_ratio.set(clamp_ratio(
                            2.0 - (original + allowed_movement.x) / inner_parent.box_.get().w * 2.0,
                        ));
                    }
                    inner_parent.recalc_size_pos_recursive(force, false, false);
                } else {
                    parent.recalc_size_pos_recursive(force, false, false);
                }
            }

            if pvouter.valid() {
                let parent = pvouter.p_parent.pin();
                parent.split_ratio.set(clamp_ratio(
                    f64::from(parent.split_ratio.get())
                        + allowed_movement.y * 2.0 / parent.box_.get().h,
                ));

                if pvinner.valid() {
                    let original = pvinner.box_.get().h;
                    parent.recalc_size_pos_recursive(force, false, false);
                    let inner_parent = pvinner.p_parent.pin();
                    if inner_parent.child(0) == pvinner {
                        inner_parent.split_ratio.set(clamp_ratio(
                            (original - allowed_movement.y) / inner_parent.box_.get().h * 2.0,
                        ));
                    } else {
                        inner_parent.split_ratio.set(clamp_ratio(
                            2.0 - (original + allowed_movement.y) / inner_parent.box_.get().h * 2.0,
                        ));
                    }
                    inner_parent.recalc_size_pos_recursive(force, false, false);
                } else {
                    parent.recalc_size_pos_recursive(force, false, false);
                }
            }
        } else {
            // get the correct containers to apply splitratio to
            let pparent = pnode.p_parent.lock();

            if !pparent.valid() {
                return; // the only window on a workspace, ignore
            }

            let parentsidebyside = !pparent.split_top.get();

            // Get the parent's parent
            let mut pparent2 = pparent.p_parent.lock();

            // No parent means we have only 2 windows, and thus one axis of freedom
            if !pparent2.valid() {
                if parentsidebyside {
                    allowed_movement.x *= 2.0 / pparent.box_.get().w;
                    pparent.split_ratio.set(clamp_ratio(
                        f64::from(pparent.split_ratio.get()) + allowed_movement.x,
                    ));
                    pparent.recalc_size_pos_recursive(force, false, false);
                } else {
                    allowed_movement.y *= 2.0 / pparent.box_.get().h;
                    pparent.split_ratio.set(clamp_ratio(
                        f64::from(pparent.split_ratio.get()) + allowed_movement.y,
                    ));
                    pparent.recalc_size_pos_recursive(force, false, false);
                }

                snap_all();
                return;
            }

            // Get first parent with other split
            while pparent2.valid() && pparent2.split_top.get() == !parentsidebyside {
                pparent2 = pparent2.p_parent.lock();
            }

            // no parent, one axis of freedom
            if !pparent2.valid() {
                if parentsidebyside {
                    allowed_movement.x *= 2.0 / pparent.box_.get().w;
                    pparent.split_ratio.set(clamp_ratio(
                        f64::from(pparent.split_ratio.get()) + allowed_movement.x,
                    ));
                    pparent.recalc_size_pos_recursive(force, false, false);
                } else {
                    allowed_movement.y *= 2.0 / pparent.box_.get().h;
                    pparent.split_ratio.set(clamp_ratio(
                        f64::from(pparent.split_ratio.get()) + allowed_movement.y,
                    ));
                    pparent.recalc_size_pos_recursive(force, false, false);
                }

                snap_all();
                return;
            }

            // 2 axes of freedom
            let sidecontainer = if parentsidebyside {
                pparent.clone()
            } else {
                pparent2.clone()
            };
            let topcontainer = if parentsidebyside { pparent2 } else { pparent };

            allowed_movement.x *= 2.0 / sidecontainer.box_.get().w;
            allowed_movement.y *= 2.0 / topcontainer.box_.get().h;

            sidecontainer.split_ratio.set(clamp_ratio(
                f64::from(sidecontainer.split_ratio.get()) + allowed_movement.x,
            ));
            topcontainer.split_ratio.set(clamp_ratio(
                f64::from(topcontainer.split_ratio.get()) + allowed_movement.y,
            ));
            sidecontainer.recalc_size_pos_recursive(force, false, false);
            topcontainer.recalc_size_pos_recursive(force, false, false);

            snap_all();
        }

        // snap all windows, don't animate resizes if they are manual
        snap_all();
    }

    fn recalculate(&self, reason: RecalculateReason) {
        let _ = reason;
        let parent = self.mode.parent.lock();
        if !parent.valid() || !parent.space().valid() {
            return;
        }

        // Avoid further pos recalc if in fullscreen
        if fullscreen_controller().has_fullscreen_workspace(&parent.space().workspace(), true) {
            self.mode
                .default_fullscreen_handler
                .pin()
                .sync_target_size_and_position();
            return;
        }

        self.calculate_workspace();
    }

    fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        let node_a = self.get_node_from_target(&a);
        let node_b = self.get_node_from_target(&b);

        if node_a.valid() {
            node_a.p_target.set(b.downgrade());
        }
        if node_b.valid() {
            node_b.p_target.set(a.downgrade());
        }
    }

    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        thread_local! {
            static PMONITORFALLBACK: ConfigValue<Integer> = ConfigValue::new("binds:window_direction_monitor_fallback");
        }

        let pnode = self.get_node_from_target(&t);
        let original_pos = t.position().middle();

        if !pnode.valid() || !t.window().valid() {
            return;
        }

        let focal_point = self.focal_point_for_dir(t.clone(), dir);

        let pmonitorfocal = monitor_state()
            .query()
            .vec(focal_point.unwrap_or_else(|| t.position().middle()))
            .run();

        if pmonitorfocal != self.parent_space().workspace().monitor.get()
            && PMONITORFALLBACK.with(|v| v.get()) == 0
        {
            return; // noop
        }

        // if we're moving directly toward the most immediate split divider, and
        // our partner in the split is a single window, override the direction to
        // guarantee we spawn on the opposite side of that partner
        if let Some(parent) = pnode.p_parent.try_pin() {
            let split_top = parent.split_top.get();
            if ((dir == Direction::Up) && split_top && (parent.child(1) == pnode) && !parent.child(0).pin().is_node.get()) // moving up and we're on the bottom
                || ((dir == Direction::Down) && split_top && (parent.child(0) == pnode) && !parent.child(1).pin().is_node.get()) // moving down and we're on the top
                || ((dir == Direction::Left) && !split_top && (parent.child(1) == pnode) && !parent.child(0).pin().is_node.get()) // moving left and we're on the right
                || ((dir == Direction::Right) && !split_top && (parent.child(0) == pnode) && !parent.child(1).pin().is_node.get())
            // moving right and we're on the left
            {
                self.override_direction.set(dir);
            }
        }

        t.window().presentation().set_animations_to_move();

        if pmonitorfocal != self.parent_space().workspace().monitor.get() {
            // move with a focal point

            if pmonitorfocal.active_workspace.valid() {
                t.assign_to_space(&pmonitorfocal.active_workspace.get().space(), focal_point);
            }

            return;
        }

        self.remove_target(t.clone());
        self.moved_target(t, focal_point);

        // restore focus to the previous position
        if silent {
            let pnodetofocus = self.get_closest_node(&original_pos, Sp::null());
            if pnodetofocus.valid() && pnodetofocus.p_target.valid() {
                focus_state().full_window_focus(
                    pnodetofocus.p_target.pin().window(),
                    FOCUS_REASON_KEYBIND,
                    Sp::null(),
                    false,
                );
            }
        }
    }

    fn layout_msg(&self, sv: &str) -> ErrorResult {
        let args = VarList2::new_str(sv, 0, ' ', false, true);

        let current_node = self.get_node_from_window(focus_state().window());

        let arg0 = args.get(0);
        if arg0 == "togglesplit" {
            if current_node.valid() && !self.toggle_split(&current_node) {
                return config_error(
                    "can't togglesplit in the current workspace",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::InvalidState,
                );
            }
        } else if arg0 == "swapsplit" {
            if current_node.valid() && !self.swap_split(&current_node) {
                return config_error(
                    "can't swapsplit in the current workspace",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::InvalidState,
                );
            }
        } else if arg0 == "rotatesplit" {
            if current_node.valid() {
                let mut angle = 90;
                if !args.get(1).is_empty() {
                    match stoi(args.get(1)) {
                        Ok(a) => angle = a,
                        Err(_) => {
                            crate::log!(
                                Warn,
                                "Invalid angle argument for rotatesplit: {}",
                                args.get(1)
                            );
                            return config_error(
                                "Invalid angle argument",
                                ConfigErrorLevel::Error,
                                ConfigErrorCode::InvalidArgument,
                            );
                        }
                    }
                }
                self.rotate_split(&current_node, angle);
            }
        } else if arg0 == "movetoroot" {
            let mut node = current_node;
            if !args.get(1).is_empty() {
                let w = view_state().query().selector(args.get(1)).run_window();
                if w.valid() {
                    node = self.get_node_from_window(w);
                }
            }

            let stable = args.get(2).is_empty() || args.get(2) != "unstable";
            if !self.move_to_root(&node, stable) {
                return config_error(
                    "can't movetoroot in the current workspace",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::InvalidState,
                );
            }
        } else if arg0 == "preselect" {
            let direction = args.get(1);

            if direction.is_empty() {
                crate::log!(Err, "Expected direction for preselect");
                return config_error(
                    "No direction for preselect",
                    ConfigErrorLevel::Error,
                    ConfigErrorCode::InvalidArgument,
                );
            }

            match direction.as_bytes()[0] {
                b'u' | b't' => self.override_direction.set(Direction::Up),
                b'd' | b'b' => self.override_direction.set(Direction::Down),
                b'r' => self.override_direction.set(Direction::Right),
                b'l' => self.override_direction.set(Direction::Left),
                _ => {
                    // any other character resets the focus direction
                    // needed for the persistent mode
                    self.override_direction.set(Direction::Default);
                }
            }
        } else if arg0 == "splitratio" {
            let ratio = args.get(1);
            let exact = args.get(2).starts_with("exact");

            if ratio.is_empty() {
                return config_error(
                    "splitratio requires an arg",
                    ConfigErrorLevel::Error,
                    ConfigErrorCode::InvalidArgument,
                );
            }

            let delta = get_plus_minus_keyword_result(ratio, 0.0);

            if !current_node.valid() || !current_node.p_parent.valid() {
                return config_error(
                    "cannot alter split ratio on no / single node",
                    ConfigErrorLevel::Warning,
                    ConfigErrorCode::InvalidState,
                );
            }

            let Some(delta) = delta else {
                return config_error(
                    format!("failed to parse \"{}\" as a delta", ratio),
                    ConfigErrorLevel::Error,
                    ConfigErrorCode::InvalidArgument,
                );
            };

            let parent = current_node.p_parent.pin();
            let new_ratio: f32 = if exact {
                delta
            } else {
                parent.split_ratio.get() + delta
            };
            parent
                .split_ratio
                .set(hyperwm_utils::math::clamp(new_ratio, 0.1, 1.9));

            parent.recalc_size_pos_recursive(false, false, false);
        } else {
            return config_error(
                format!("Unknown dwindle layoutmsg: {}", sv),
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            );
        }

        Ok(())
    }

    fn predict_size_for_new_target(&self) -> Option<Vector2D> {
        // get window candidate
        let mut candidate = focus_state().window();

        if !candidate.valid() || candidate.workspace.get() != self.parent_space().workspace() {
            candidate = self.parent_space().workspace().get_first_window();
        }

        // create a fake node

        if !candidate.valid() {
            return Some(focus_state().monitor().size.get());
        }

        let pnode = self.get_node_from_window(candidate);

        if !pnode.valid() {
            // An empty `Option`.
            return None;
        }

        let box_ = pnode.box_.get();

        thread_local! {
            static PFLMULT: ConfigValue<Float> = ConfigValue::new("dwindle:split_width_multiplier");
        }

        let split_top = box_.h * f64::from(PFLMULT.with(|v| v.get())) > box_.w;

        let splitside = !split_top;

        let node_box = if splitside {
            CBox::from_pos_size(Vector2D::default(), Vector2D::new(box_.w / 2.0, box_.h))
        } else {
            CBox::from_pos_size(Vector2D::default(), Vector2D::new(box_.w, box_.h / 2.0))
        };

        // TODO: make this better and more accurate

        Some(node_box.size())
    }
}

impl ITiledAlgorithm for DwindleAlgorithm {
    fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        let middle = old.position().middle();

        let node = self.get_closest_node(&middle, Sp::null());
        if node.valid() {
            return node.p_target.lock();
        }

        let node = self.get_first_node();
        if node.valid() {
            return node.p_target.lock();
        }

        Sp::null()
    }
}
