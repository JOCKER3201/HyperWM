// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The node data lives in `Sp` with `Mut` fields; the node list is a `Mut<Vec<Sp<..>>>` whose iterator positions are indices.
// Removing a node from the node list compares the `Sp`s (identity).
// The guard of `calculate_workspace` runs after `calculate_workspace_body` on every path.
// `f32` arithmetic is kept where the value is stored as a `f32`.
// The renderer's damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests: no damage).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::string::stoi::stof;
use hyperwm_utils::string::var_list2::VarList2;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::actions::config_actions::swap_next;
use crate::config::shared::config_errors::{
    ConfigError, ConfigErrorCode, ConfigErrorLevel, ErrorResult, config_error,
};
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{WindowSp, WorkspaceSp};
use crate::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::valid_mapped;
use crate::helpers::math::direction::Direction;
use crate::helpers::math::math::VECTOR2D_MAX;
use crate::helpers::misc_functions::vec_to_rect_distance_squared;
use crate::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use crate::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use crate::layout::layout_manager::{
    CORNER_NONE, G_LAYOUT_MANAGER, RectCorner, edge_left, edge_top,
};
use crate::layout::space::space::{RecalculateReason, Space};
use crate::layout::target::target::{ITarget, TARGET_UPDATE_NONE};
use crate::macros::sticks;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenMutationContext};
use crate::managers::input::input_manager::{G_INPUT_MANAGER, MouseBindMode};
use crate::pointer::pointer_controller::pointer_controller;
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_config::shared::types::{Float, Integer};

/// The data of a master node.
pub struct MasterNodeData {
    /// Whether the target is in the master area.
    pub is_master: Mut<bool>,
    /// The share of the workspace taken by the master area (0.5 by default).
    pub perc_master: Mut<f32>,
    /// The node's target.
    pub p_target: Mut<Wp<dyn ITarget>>,
    /// `position`.
    pub position: Mut<Vector2D>,
    /// `size`.
    pub size: Mut<Vector2D>,
    /// The share of its area the target takes (1.0 by default).
    pub perc_size: Mut<f32>,
    /// Whether the fullscreen checks are skipped for this node.
    pub ignore_fullscreen_checks: Mut<bool>,
}

impl Default for MasterNodeData {
    fn default() -> Self {
        MasterNodeData {
            is_master: Mut::new(false),
            perc_master: Mut::new(0.5),
            p_target: Mut::new(Wp::null()),
            position: Mut::new(Vector2D::default()),
            size: Mut::new(Vector2D::default()),
            perc_size: Mut::new(1.0),
            ignore_fullscreen_checks: Mut::new(false),
        }
    }
}

impl Object for MasterNodeData {}
hyperwm_utils::impl_castable!(MasterNodeData);

impl PartialEq for MasterNodeData {
    fn eq(&self, rhs: &MasterNodeData) -> bool {
        self.p_target.lock() == rhs.p_target.lock()
    }
}

impl MasterNodeData {
    /// The box of the node (its position and size).
    fn node_box(&self) -> CBox {
        CBox::from_pos_size(self.position.get(), self.size.get())
    }
}

/// The orientation: determines which side of the screen the
/// master area resides.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Orientation {
    #[default]
    Left = 0,
    Top,
    Right,
    Bottom,
    Center,
}

impl Orientation {
    /// The from index.
    fn from_index(i: i32) -> Orientation {
        match i {
            0 => Orientation::Left,
            1 => Orientation::Top,
            2 => Orientation::Right,
            3 => Orientation::Bottom,
            _ => Orientation::Center,
        }
    }
}

/// The workspace data of the master layout.
#[derive(Clone, Default)]
pub struct MasterWorkspaceData {
    /// The orientation set explicitly for the workspace, if any.
    pub explicit_orientation: Option<Orientation>,
    /// Previously focused non-master window when `focusmaster previous` command was issued.
    pub focus_master_prev: Wp<dyn ITarget>,
}

/// Splits the slaves of the center master layout into columns: the slaves
/// alternate left/right columns starting on the fallback side, so an odd
/// count puts the extra slave there: left by default, right when
/// `extra_to_right`. `calculate_workspace` and `resize_target` must both split via
/// this or they disagree for odd counts. Returns (left, right).
fn center_slave_columns(slave_count: i32, extra_to_right: bool) -> (i32, i32) {
    let larger = 1 + (slave_count - 1) / 2; // ceil, holds the odd one
    let smaller = slave_count - larger;
    if extra_to_right {
        (smaller, larger)
    } else {
        (larger, smaller)
    }
}

/// The master algorithm.
pub struct MasterAlgorithm {
    mode: ModeAlgorithmBase,
    /// The data of the master nodes.
    master_nodes_data: Mut<Vec<Sp<MasterNodeData>>>,
    /// The workspace data.
    workspace_data: Mut<MasterWorkspaceData>,
    /// Whether cursor warps are forced.
    force_warps: Mut<bool>,
}

impl Object for MasterAlgorithm {}
hyperwm_utils::impl_castable!(MasterAlgorithm: dyn ITiledAlgorithm, dyn IModeAlgorithm);

impl Default for MasterAlgorithm {
    fn default() -> Self {
        MasterAlgorithm::new()
    }
}

thread_local! {
    static PNEWONACTIVE: ConfigValue<String> = ConfigValue::new("master:new_on_active");
    static PNEWONTOP: ConfigValue<Integer> = ConfigValue::new("master:new_on_top");
    static PNEWSTATUS: ConfigValue<String> = ConfigValue::new("master:new_status");
    static PDROPATCURSOR: ConfigValue<Integer> = ConfigValue::new("master:drop_at_cursor");
    static PSLAVECOUNTCENTER: ConfigValue<Integer> = ConfigValue::new("master:slave_count_for_center_master");
    static PMFACT: ConfigValue<Float> = ConfigValue::new("master:mfact");
    static CMFALLBACK: ConfigValue<String> = ConfigValue::new("master:center_master_fallback");
    static SMALLSPLIT: ConfigValue<Integer> = ConfigValue::new("master:allow_small_split");
    static PSMARTRESIZING: ConfigValue<Integer> = ConfigValue::new("master:smart_resizing");
    static PMONITORFALLBACK: ConfigValue<Integer> = ConfigValue::new("binds:window_direction_monitor_fallback");
    static PIGNORERESERVED: ConfigValue<Integer> = ConfigValue::new("master:center_ignores_reserved");
    static PALWAYSKEEPPOSITION: ConfigValue<Integer> = ConfigValue::new("master:always_keep_position");
    static PORIENT: ConfigValue<String> = ConfigValue::new("master:orientation");
}

impl MasterAlgorithm {
    /// Creates the algorithm.
    pub fn new() -> MasterAlgorithm {
        MasterAlgorithm {
            mode: ModeAlgorithmBase::new(),
            master_nodes_data: Mut::new(Vec::new()),
            workspace_data: Mut::new(MasterWorkspaceData::default()),
            force_warps: Mut::new(false),
        }
    }

    /// Creates the algorithm, with the base set up once the
    /// algorithm is held.
    pub fn create() -> Up<MasterAlgorithm> {
        let algo = make_unique(MasterAlgorithm::new());
        algo.mode
            .init(upcast!(algo.downgrade(), dyn IModeAlgorithm));
        algo
    }

    /// The factory the workspace algorithm matcher registers under
    /// "master".
    pub fn create_tiled() -> Up<dyn ITiledAlgorithm> {
        upcast!(MasterAlgorithm::create(), dyn ITiledAlgorithm)
    }

    /// The space of the parent algorithm; panics when there is none.
    fn parent_space(&self) -> Sp<Space> {
        self.mode.parent.pin().space()
    }

    /// The index of a node in the node list.
    fn index_of(&self, node: &Sp<MasterNodeData>) -> Option<usize> {
        self.master_nodes_data.position(|n| n == node)
    }

    /// Removes a node from the node list.
    fn erase_node(&self, node: &Sp<MasterNodeData>) {
        self.master_nodes_data.erase_if(|n| n == node);
    }

    /// Adds a target; `first_map` marks the first mapping of the window.
    fn add_target(&self, target: Sp<dyn ITarget>, first_map: bool) {
        let pnewonactive = PNEWONACTIVE.with(|v| v.get());
        let pnewontop = PNEWONTOP.with(|v| v.get());
        let pnewstatus = PNEWSTATUS.with(|v| v.get());
        let pdropatcursor = PDROPATCURSOR.with(|v| v.get());
        let pslavecountcenter = PSLAVECOUNTCENTER.with(|v| v.get());

        let pworkspace = self.parent_space().workspace();
        let pmonitor = pworkspace.monitor.get();

        let mut drag_onto_master = false;

        let dragmove = G_LAYOUT_MANAGER.pin().drag_controller().mode() == MouseBindMode::Move;

        let centered = self.get_dynamic_orientation() == Orientation::Center
            && i64::from(self.get_nodes_no() - self.get_masters_no()) >= pslavecountcenter;
        let centercursordrop = pdropatcursor != 0 && dragmove && centered;

        if G_LAYOUT_MANAGER
            .pin()
            .drag_controller()
            .was_dragging_window()
            && (self.get_nodes_no() > 1 || pdropatcursor == 0)
            && !centercursordrop
        {
            let n = self.get_closest_node(&G_INPUT_MANAGER.pin().get_mouse_coords_internal());
            if n.valid() && n.is_master.get() {
                drag_onto_master = true;
            }
        }

        let bnewbeforeactive = pnewonactive == "before";
        let bnewismaster = drag_onto_master || (!dragmove && pnewstatus == "master");

        let pnode = (|| -> Sp<MasterNodeData> {
            if pnewonactive != "none" && !bnewismaster {
                let p_last_node = self.get_node_from_window(focus_state().window());
                if p_last_node.valid()
                    && !(p_last_node.is_master.get()
                        && (self.get_masters_no() == 1 || pnewstatus == "slave"))
                {
                    let mut it = self
                        .index_of(&p_last_node)
                        .unwrap_or(self.master_nodes_data.len());
                    if !bnewbeforeactive {
                        it += 1;
                    }
                    let node = make_shared(MasterNodeData::default());
                    self.master_nodes_data
                        .with_mut(|v| v.insert(it, node.clone()));
                    return node;
                }
            }
            let node = make_shared(MasterNodeData::default());
            if pnewontop != 0 {
                self.master_nodes_data
                    .with_mut(|v| v.insert(0, node.clone()));
            } else {
                self.master_nodes_data.push(node.clone());
            }
            node
        })();

        pnode.p_target.set(target.downgrade());

        let windowsonworkspace = self.get_nodes_no();
        let mut last_split_percent: f32 = PMFACT.with(|v| v.get());

        let focused = focus_state().window();
        let openingon = if self.is_window_tiled(&focused) && focused.workspace.get() == pworkspace {
            self.get_node_from_window(focused)
        } else {
            self.get_master_node()
        };

        let mousecoords = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
        let orientation = self.get_dynamic_orientation();
        let nodeit = self.index_of(&pnode);

        let mut force_drop_as_master = false;
        // if dragging window to move, drop it at the cursor position instead of bottom/top of stack
        if pdropatcursor != 0 && dragmove {
            if centered {
                let pmaster = self.get_master_node();
                if pmaster.valid() {
                    let mbox = pmaster.node_box();
                    if mousecoords.x >= mbox.x && mousecoords.x <= mbox.x + mbox.w {
                        force_drop_as_master = true;
                    } else {
                        let dropright = mousecoords.x > mbox.middle().x;
                        let firstsideright = CMFALLBACK.with(|v| v.get()) == "right";

                        self.erase_node(&pnode);
                        let v = self.master_nodes_data.snapshot();

                        let mut slot: i32 = 0;
                        let mut slaves_no: i32 = 0;
                        for nd in &v {
                            if nd.is_master.get() {
                                continue;
                            }
                            let nd_right = (slaves_no % 2 == 0) == firstsideright;
                            if nd_right == dropright && mousecoords.y > nd.node_box().middle().y {
                                slot += 1;
                            }
                            slaves_no += 1;
                        }

                        let targetfirstside = dropright == firstsideright;
                        let totalslaves = slaves_no + 1;
                        let targetcap = if targetfirstside {
                            (totalslaves + 1) / 2
                        } else {
                            totalslaves / 2
                        };
                        if targetcap > 0 {
                            slot = slot.min(targetcap - 1);
                        }
                        let insertslavepos = if targetcap == 0 {
                            0
                        } else if targetfirstside {
                            2 * slot
                        } else {
                            2 * slot + 1
                        };

                        let mut insert_index = v.len();
                        let mut counted = 0;
                        for (i, nd) in v.iter().enumerate() {
                            if counted == insertslavepos {
                                insert_index = i;
                                break;
                            }
                            if !nd.is_master.get() {
                                counted += 1;
                            }
                        }

                        self.master_nodes_data
                            .with_mut(|v| v.insert(insert_index, pnode.clone()));
                    }
                }
            } else if windowsonworkspace > 2 {
                let v = self.master_nodes_data.snapshot();

                let src_index = nodeit.expect("the new node is in the list");

                for (i, nd) in v.iter().enumerate() {
                    let box_ = nd.node_box();
                    if !box_.contains_point(&mousecoords) {
                        continue;
                    }

                    let mut insert_index = i;

                    match orientation {
                        Orientation::Left | Orientation::Right => {
                            if mousecoords.y > box_.middle().y {
                                insert_index += 1; // insert after
                            }
                        }
                        Orientation::Top | Orientation::Bottom => {
                            if mousecoords.x > box_.middle().x {
                                insert_index += 1; // insert after
                            }
                        }
                        Orientation::Center => {}
                    }

                    if insert_index > src_index {
                        insert_index -= 1;
                    }

                    if insert_index == src_index {
                        break;
                    }

                    self.master_nodes_data.with_mut(|v| {
                        let node = v.remove(src_index);
                        v.insert(insert_index, node);
                    });

                    break;
                }
            } else if windowsonworkspace == 2 {
                // when dropping as the second tiled window in the workspace,
                // make it the master only if the cursor is on the master side of the screen
                for nd in self.master_nodes_data.snapshot() {
                    if nd.is_master.get() {
                        let middle = nd.node_box().middle();
                        match orientation {
                            Orientation::Left | Orientation::Center => {
                                if mousecoords.x < middle.x {
                                    force_drop_as_master = true;
                                }
                            }
                            Orientation::Right => {
                                if mousecoords.x > middle.x {
                                    force_drop_as_master = true;
                                }
                            }
                            Orientation::Top => {
                                if mousecoords.y < middle.y {
                                    force_drop_as_master = true;
                                }
                            }
                            Orientation::Bottom => {
                                if mousecoords.y > middle.y {
                                    force_drop_as_master = true;
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }

        if bnewismaster
            || windowsonworkspace == 1
            || (windowsonworkspace > 2
                && !first_map
                && openingon.valid()
                && openingon.is_master.get())
            || force_drop_as_master
            || (pnewstatus == "inherit"
                && openingon.valid()
                && openingon.is_master.get()
                && G_LAYOUT_MANAGER.pin().drag_controller().mode() != MouseBindMode::Move)
        {
            let nodes = self.master_nodes_data.snapshot();
            if bnewbeforeactive {
                for nd in nodes.iter().rev() {
                    if nd.is_master.get() {
                        nd.is_master.set(false);
                        last_split_percent = nd.perc_master.get();
                        break;
                    }
                }
            } else {
                for nd in nodes.iter() {
                    if nd.is_master.get() {
                        nd.is_master.set(false);
                        last_split_percent = nd.perc_master.get();
                        break;
                    }
                }
            }

            pnode.is_master.set(true);
            pnode.perc_master.set(last_split_percent);

            // first, check if it isn't too big.
            let maxsize = target.max_size().unwrap_or(VECTOR2D_MAX);
            let mon_size = pmonitor.pin().size.get();
            if maxsize.x < mon_size.x * f64::from(last_split_percent) || maxsize.y < mon_size.y {
                // we can't continue. make it floating.
                self.mode.parent.pin().set_floating(target, true, true);
                self.erase_node(&pnode);
                return;
            }
        } else {
            pnode.is_master.set(false);
            pnode.perc_master.set(last_split_percent);

            // first, check if it isn't too big.
            let maxsize = target.max_size().unwrap_or(VECTOR2D_MAX);
            let mon_size = pmonitor.pin().size.get();
            if maxsize.x < mon_size.x * f64::from(1.0 - last_split_percent)
                || maxsize.y < mon_size.y * f64::from(1.0_f32 / (windowsonworkspace - 1) as f32)
            {
                // we can't continue. make it floating.
                self.mode.parent.pin().set_floating(target, true, false);
                self.erase_node(&pnode);
                return;
            }
        }

        // recalc
        self.calculate_workspace();
    }

    /// Builds the orientation cycle from the variables.
    fn build_orientation_cycle_vector_from_vars(
        &self,
        cycle: &mut Vec<Orientation>,
        vars: &VarList2,
    ) {
        for i in 1..vars.size() {
            match vars.get(i) {
                "top" => cycle.push(Orientation::Top),
                "right" => cycle.push(Orientation::Right),
                "bottom" => cycle.push(Orientation::Bottom),
                "left" => cycle.push(Orientation::Left),
                "center" => cycle.push(Orientation::Center),
                _ => {}
            }
        }
    }

    /// The build orientation cycle vector from e operation.
    fn build_orientation_cycle_vector_from_e_operation(&self, cycle: &mut Vec<Orientation>) {
        for i in 0..=(Orientation::Center as i32) {
            cycle.push(Orientation::from_index(i));
        }
    }

    /// The default orientation.
    fn default_orientation(&self) -> Orientation {
        let workspacerule = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(&self.parent_space().workspace());
        let orientation_string = match &workspacerule {
            Some(rule) if rule.layoutopts.contains_key("orientation") => {
                rule.layoutopts["orientation"].clone()
            }
            _ => PORIENT.with(|v| v.get()),
        };

        let mut orientation = Orientation::Left;
        // override if workspace rule is set
        if !orientation_string.is_empty() {
            orientation = match orientation_string.as_str() {
                "top" => Orientation::Top,
                "right" => Orientation::Right,
                "bottom" => Orientation::Bottom,
                "center" => Orientation::Center,
                _ => Orientation::Left,
            };
        }

        orientation
    }

    /// Runs the orientation cycle.
    fn run_orientation_cycle(&self, vars: Option<&VarList2>, next: i32) {
        let mut cycle: Vec<Orientation> = Vec::new();
        if let Some(vars) = vars {
            self.build_orientation_cycle_vector_from_vars(&mut cycle, vars);
        }

        if cycle.is_empty() {
            self.build_orientation_cycle_vector_from_e_operation(&mut cycle);
        }

        let pwindow = focus_state().window();

        if !pwindow.valid() {
            return;
        }

        set_fullscreen_none(&pwindow);

        let mut next_or_prev: i32 = 0;
        let current = self.get_dynamic_orientation();
        for (i, c) in cycle.iter().enumerate() {
            if current == *c {
                next_or_prev = i as i32 + next;
                break;
            }
        }

        let len = cycle.len() as i32;
        if next_or_prev >= len {
            next_or_prev %= len;
        } else if next_or_prev < 0 {
            next_or_prev = len + (next_or_prev % len);
        }

        self.workspace_data.borrow_mut().explicit_orientation = Some(cycle[next_or_prev as usize]);
        self.calculate_workspace();
    }

    /// The orientation as the workspace data currently has it.
    fn get_dynamic_orientation(&self) -> Orientation {
        let explicit = self.workspace_data.borrow().explicit_orientation;
        explicit.unwrap_or_else(|| self.default_orientation())
    }

    /// The number of nodes.
    fn get_nodes_no(&self) -> i32 {
        self.master_nodes_data.len() as i32
    }

    /// The node of a window.
    fn get_node_from_window(&self, x: WindowSp) -> Sp<MasterNodeData> {
        if x.valid() {
            self.get_node_from_target(x.layout_target())
        } else {
            Sp::null()
        }
    }

    /// The node of a target.
    pub fn get_node_from_target(&self, x: Sp<dyn ITarget>) -> Sp<MasterNodeData> {
        self.master_nodes_data
            .find(|n| n.p_target.get() == x)
            .unwrap_or_default()
    }

    /// The master node.
    fn get_master_node(&self) -> Sp<MasterNodeData> {
        self.master_nodes_data
            .find(|n| n.is_master.get())
            .unwrap_or_default()
    }

    /// Calculates the layout of the workspace.
    fn calculate_workspace(&self) {
        let pmasternode = self.get_master_node();

        if !pmasternode.valid() {
            return;
        }

        self.calculate_workspace_body(&pmasternode);

        // the scope guard
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_monitor(&self.parent_space().workspace().monitor.lock());
        }

        if !self.force_warps.get() {
            return;
        }

        for n in self.master_nodes_data.snapshot() {
            n.p_target.pin().warp_position_size();
        }
    }

    /// The body of `calculate_workspace` after the guard.
    fn calculate_workspace_body(&self, pmasternode: &Sp<MasterNodeData>) {
        let mut orientation = self.get_dynamic_orientation();
        let mut center_master_window = false;
        let slavecountforcenter = PSLAVECOUNTCENTER.with(|v| v.get());
        let cmfallback = CMFALLBACK.with(|v| v.get());
        let pignorereserved = PIGNORERESERVED.with(|v| v.get()) != 0;
        let psmartresizing = PSMARTRESIZING.with(|v| v.get()) != 0;

        let masters = self.get_masters_no();
        let windows = self.get_nodes_no();
        let stackwindows = windows - masters;
        let workarea = self.parent_space().work_area(false);
        let pmonitor = self.parent_space().workspace().monitor.lock();
        let reserved_left = if pmonitor.valid() {
            pmonitor.reserved_area.borrow().left()
        } else {
            0.0
        };
        let reserved_right = if pmonitor.valid() {
            pmonitor.reserved_area.borrow().right()
        } else {
            0.0
        };
        let unreserved_width = workarea.w + reserved_left + reserved_right;

        if orientation == Orientation::Center {
            if i64::from(stackwindows) >= slavecountforcenter {
                center_master_window = true;
            } else {
                orientation = match cmfallback.as_str() {
                    "left" => Orientation::Left,
                    "right" => Orientation::Right,
                    "top" => Orientation::Top,
                    "bottom" => Orientation::Bottom,
                    _ => Orientation::Left,
                };
            }
        }

        let total_size: f32 =
            if orientation == Orientation::Top || orientation == Orientation::Bottom {
                workarea.w as f32
            } else {
                workarea.h as f32
            };
        let master_average_size: f32 = total_size / masters as f32;
        let slave_average_size: f32 = total_size / stackwindows as f32;
        let mut master_accumulated_size: f32 = 0.0;
        let mut slave_accumulated_size: f32 = 0.0;

        let nodes = self.master_nodes_data.snapshot();

        if psmartresizing {
            // check the total width and height so that later
            // if larger/smaller than screen size them down/up
            for nd in &nodes {
                if nd.is_master.get() {
                    master_accumulated_size += total_size / masters as f32 * nd.perc_size.get();
                } else {
                    slave_accumulated_size += total_size / stackwindows as f32 * nd.perc_size.get();
                }
            }
        }

        let set_node = |nd: &Sp<MasterNodeData>, position: Vector2D, size: Vector2D| {
            nd.size.set(size);
            nd.position.set(position);
            nd.p_target
                .pin()
                .set_position_global_box(CBox::from_pos_size(position, size), TARGET_UPDATE_NONE);
        };

        // compute placement of master window(s)
        if windows == 1 && !center_master_window {
            if PALWAYSKEEPPOSITION.with(|v| v.get()) != 0 {
                let width: f32 = (workarea.w * f64::from(pmasternode.perc_master.get())) as f32;
                let mut next_x: f32 = 0.0;

                if orientation == Orientation::Right {
                    next_x = (workarea.w - f64::from(width)) as f32;
                } else if orientation == Orientation::Center {
                    next_x = ((workarea.w - f64::from(width)) / 2.0) as f32;
                }

                set_node(
                    pmasternode,
                    workarea.pos() + Vector2D::new(f64::from(next_x), 0.0),
                    Vector2D::new(f64::from(width), workarea.h),
                );
            } else {
                set_node(pmasternode, workarea.pos(), workarea.size());
            }

            return;
        } else if orientation == Orientation::Top || orientation == Orientation::Bottom {
            let height: f32 = if stackwindows != 0 {
                (workarea.h * f64::from(pmasternode.perc_master.get())) as f32
            } else {
                workarea.h as f32
            };
            let mut width_left: f32 = workarea.w as f32;
            let mut masters_left = masters;
            let mut next_x: f32 = 0.0;
            let mut next_y: f32 = 0.0;

            if orientation == Orientation::Bottom {
                next_y = (workarea.h - f64::from(height)) as f32;
            }

            for nd in &nodes {
                if !nd.is_master.get() {
                    continue;
                }

                let mut width: f32 = if masters_left > 1 {
                    width_left / masters_left as f32 * nd.perc_size.get()
                } else {
                    width_left
                };
                if width > width_left * 0.9 && masters_left > 1 {
                    width = width_left * 0.9;
                }

                if psmartresizing {
                    nd.perc_size.set(
                        (f64::from(nd.perc_size.get())
                            * (workarea.w / f64::from(master_accumulated_size)))
                            as f32,
                    );
                    width = master_average_size * nd.perc_size.get();
                }

                set_node(
                    nd,
                    workarea.pos() + Vector2D::new(f64::from(next_x), f64::from(next_y)),
                    Vector2D::new(f64::from(width), f64::from(height)),
                );

                masters_left -= 1;
                width_left -= width;
                next_x += width;
            }
        } else {
            // orientation left, right or center
            let total_width: f32 = if pignorereserved && center_master_window {
                unreserved_width as f32
            } else {
                workarea.w as f32
            };
            let mut width: f32 = total_width;
            let mut height_left: f32 = workarea.h as f32;
            let mut masters_left = masters;
            let mut next_x: f32 = 0.0;
            let next_y_start: f32 = 0.0;
            let mut next_y: f32 = next_y_start;

            if stackwindows > 0 || center_master_window {
                width *= pmasternode.perc_master.get();
            }

            if orientation == Orientation::Right {
                next_x = (workarea.w - f64::from(width)) as f32;
            } else if center_master_window {
                next_x += (total_width - width) / 2.0;
            }

            for nd in &nodes {
                if !nd.is_master.get() {
                    continue;
                }

                let mut height: f32 = if masters_left > 1 {
                    height_left / masters_left as f32 * nd.perc_size.get()
                } else {
                    height_left
                };
                if height > height_left * 0.9 && masters_left > 1 {
                    height = height_left * 0.9;
                }

                if psmartresizing {
                    nd.perc_size.set(
                        (f64::from(nd.perc_size.get())
                            * (workarea.h / f64::from(master_accumulated_size)))
                            as f32,
                    );
                    height = master_average_size * nd.perc_size.get();
                }

                let base = if pignorereserved && center_master_window {
                    workarea.pos() - Vector2D::new(reserved_left, 0.0)
                } else {
                    workarea.pos()
                };
                set_node(
                    nd,
                    base + Vector2D::new(f64::from(next_x), f64::from(next_y)),
                    Vector2D::new(f64::from(width), f64::from(height)),
                );

                masters_left -= 1;
                height_left -= height;
                next_y += height;
            }
        }

        if stackwindows == 0 {
            return;
        }

        // compute placement of slave window(s)
        let mut slaves_left = stackwindows;
        let master_size = pmasternode.size.get();
        if orientation == Orientation::Top || orientation == Orientation::Bottom {
            let height: f32 = (workarea.h - master_size.y) as f32;
            let mut width_left: f32 = workarea.w as f32;
            let mut next_x: f32 = 0.0;
            let mut next_y: f32 = 0.0;

            if orientation == Orientation::Top {
                next_y = master_size.y as f32;
            }

            for nd in &nodes {
                if nd.is_master.get() {
                    continue;
                }

                let mut width: f32 = if slaves_left > 1 {
                    width_left / slaves_left as f32 * nd.perc_size.get()
                } else {
                    width_left
                };
                if width > width_left * 0.9 && slaves_left > 1 {
                    width = width_left * 0.9;
                }

                if psmartresizing {
                    nd.perc_size.set(
                        (f64::from(nd.perc_size.get())
                            * (workarea.w / f64::from(slave_accumulated_size)))
                            as f32,
                    );
                    width = slave_average_size * nd.perc_size.get();
                }

                set_node(
                    nd,
                    workarea.pos() + Vector2D::new(f64::from(next_x), f64::from(next_y)),
                    Vector2D::new(f64::from(width), f64::from(height)),
                );

                slaves_left -= 1;
                width_left -= width;
                next_x += width;
            }
        } else if orientation == Orientation::Left || orientation == Orientation::Right {
            let width: f32 = (workarea.w - master_size.x) as f32;
            let mut height_left: f32 = workarea.h as f32;
            let mut next_y: f32 = 0.0;
            let mut next_x: f32 = 0.0;

            if orientation == Orientation::Left {
                next_x = master_size.x as f32;
            }

            for nd in &nodes {
                if nd.is_master.get() {
                    continue;
                }

                let mut height: f32 = if slaves_left > 1 {
                    height_left / slaves_left as f32 * nd.perc_size.get()
                } else {
                    height_left
                };
                if height > height_left * 0.9 && slaves_left > 1 {
                    height = height_left * 0.9;
                }

                if psmartresizing {
                    nd.perc_size.set(
                        (f64::from(nd.perc_size.get())
                            * (workarea.h / f64::from(slave_accumulated_size)))
                            as f32,
                    );
                    height = slave_average_size * nd.perc_size.get();
                }

                set_node(
                    nd,
                    workarea.pos() + Vector2D::new(f64::from(next_x), f64::from(next_y)),
                    Vector2D::new(f64::from(width), f64::from(height)),
                );

                slaves_left -= 1;
                height_left -= height;
                next_y += height;
            }
        } else {
            // slaves for centered master window(s)
            let width: f32 = (((if pignorereserved {
                unreserved_width
            } else {
                workarea.w
            }) - master_size.x)
                / 2.0) as f32;
            let mut height_left: f32;
            let mut height_left_l: f32 = workarea.h as f32;
            let mut height_left_r: f32 = workarea.h as f32;
            let mut next_x: f32;
            let mut next_y: f32;
            let mut next_y_l: f32 = 0.0;
            let mut next_y_r: f32 = 0.0;
            let mut on_right = cmfallback == "right";
            let (mut slaves_left_l, mut slaves_left_r) =
                center_slave_columns(slaves_left, on_right);

            let slave_average_height_l: f32 = (workarea.h / f64::from(slaves_left_l)) as f32;
            let slave_average_height_r: f32 = (workarea.h / f64::from(slaves_left_r)) as f32;
            let mut slave_accumulated_height_l: f32 = 0.0;
            let mut slave_accumulated_height_r: f32 = 0.0;

            if psmartresizing {
                for nd in &nodes {
                    if nd.is_master.get() {
                        continue;
                    }

                    if on_right {
                        slave_accumulated_height_r += slave_average_height_r * nd.perc_size.get();
                    } else {
                        slave_accumulated_height_l += slave_average_height_l * nd.perc_size.get();
                    }

                    on_right = !on_right;
                }

                on_right = cmfallback == "right";
            }

            for nd in &nodes {
                if nd.is_master.get() {
                    continue;
                }

                if on_right {
                    next_x = (f64::from(width) + master_size.x
                        - if pignorereserved { reserved_left } else { 0.0 })
                        as f32;
                    next_y = next_y_r;
                    height_left = height_left_r;
                    slaves_left = slaves_left_r;
                } else {
                    next_x = 0.0;
                    next_y = next_y_l;
                    height_left = height_left_l;
                    slaves_left = slaves_left_l;
                }

                let mut height: f32 = if slaves_left > 1 {
                    height_left / slaves_left as f32 * nd.perc_size.get()
                } else {
                    height_left
                };
                if height > height_left * 0.9 && slaves_left > 1 {
                    height = height_left * 0.9;
                }

                if psmartresizing {
                    if on_right {
                        nd.perc_size.set(
                            (f64::from(nd.perc_size.get())
                                * (workarea.h / f64::from(slave_accumulated_height_r)))
                                as f32,
                        );
                        height = slave_average_height_r * nd.perc_size.get();
                    } else {
                        nd.perc_size.set(
                            (f64::from(nd.perc_size.get())
                                * (workarea.h / f64::from(slave_accumulated_height_l)))
                                as f32,
                        );
                        height = slave_average_height_l * nd.perc_size.get();
                    }
                }

                let w = if pignorereserved {
                    f64::from(width)
                        - if on_right {
                            reserved_right
                        } else {
                            reserved_left
                        }
                } else {
                    f64::from(width)
                };
                set_node(
                    nd,
                    workarea.pos() + Vector2D::new(f64::from(next_x), f64::from(next_y)),
                    Vector2D::new(w, f64::from(height)),
                );

                if on_right {
                    height_left_r -= height;
                    next_y_r += height;
                    slaves_left_r -= 1;
                } else {
                    height_left_l -= height;
                    next_y_l += height;
                    slaves_left_l -= 1;
                }

                on_right = !on_right;
            }
        }
    }

    /// The next target after `t`, forward or backward, optionally looping.
    fn get_next_target(&self, t: Sp<dyn ITarget>, next: bool, loop_: bool) -> Sp<dyn ITarget> {
        if !t.valid() || t.floating() {
            return Sp::null();
        }

        let pnode = self.get_node_from_target(t);
        if !pnode.valid() {
            return Sp::null();
        }

        let mut nodes = self.master_nodes_data.snapshot();
        if !next {
            nodes.reverse();
        }

        let nodeit = nodes
            .iter()
            .position(|n| *n == pnode)
            .unwrap_or(nodes.len());

        let ismaster = pnode.is_master.get();

        let mut candidate = nodes[nodeit..]
            .iter()
            .position(|other| *other != pnode && ismaster == other.is_master.get())
            .map(|i| i + nodeit);
        if candidate.is_none() {
            candidate = nodes
                .iter()
                .position(|other| *other != pnode && ismaster != other.is_master.get());
        }

        if let Some(c) = candidate
            && !loop_
        {
            if nodes[c].is_master.get() && next {
                return Sp::null();
            }
            if !nodes[c].is_master.get() && ismaster && !next {
                return Sp::null();
            }
        }

        match candidate {
            None => Sp::null(),
            Some(c) => nodes[c].p_target.lock(),
        }
    }

    /// The number of masters.
    fn get_masters_no(&self) -> i32 {
        self.master_nodes_data
            .with(|v| v.iter().filter(|n| n.is_master.get()).count()) as i32
    }

    /// Whether the window is tiled.
    fn is_window_tiled(&self, x: &WindowSp) -> bool {
        x.valid() && !x.layout_target().floating()
    }

    /// The node closest to a point.
    fn get_closest_node(&self, point: &Vector2D) -> Sp<MasterNodeData> {
        let mut res: Sp<MasterNodeData> = Sp::null();
        let mut dist_closest: f64 = -1.0;
        for n in self.master_nodes_data.snapshot() {
            let target = n.p_target.lock();
            if target.valid() && valid_mapped(&target.window()) {
                let dist_another = vec_to_rect_distance_squared(
                    point,
                    &n.position.get(),
                    &(n.position.get() + n.size.get()),
                );
                if !res.valid() || f64::from(dist_another) < dist_closest {
                    res = n;
                    dist_closest = f64::from(dist_another);
                }
            }
        }
        res
    }
}

/// Sets the fullscreen mode of the window to none.
fn set_fullscreen_none(window: &WindowSp) {
    fullscreen_controller().set_fullscreen_mode_full(
        window,
        Some(FullscreenMode::None),
        None,
        None,
        FullscreenMutationContext::Normal,
    );
}

impl IModeAlgorithm for MasterAlgorithm {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }

    fn new_target(&self, target: Sp<dyn ITarget>) {
        self.add_target(target, true);
    }

    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        let _ = focal_point;
        self.add_target(target, false);
    }

    fn remove_target(&self, target: Sp<dyn ITarget>) {
        let mastersleft = self.get_masters_no();
        let smallsplit = SMALLSPLIT.with(|v| v.get());

        let pnode = self.get_node_from_target(target.clone());

        if !pnode.valid() || !target.valid() {
            return;
        }

        if fullscreen_controller().is_fullscreen(&target.window()) {
            set_fullscreen_none(&target.window());
        }

        if pnode.is_master.get() && (mastersleft <= 1 || smallsplit == 1) {
            // find a new master from top of the list
            for nd in self.master_nodes_data.snapshot() {
                if !nd.is_master.get() {
                    nd.is_master.set(true);
                    nd.perc_master.set(pnode.perc_master.get());
                    break;
                }
            }
        }

        self.erase_node(&pnode);

        if self.get_masters_no() == self.get_nodes_no() && mastersleft > 1 {
            if let Some(nd) = self.master_nodes_data.snapshot().last() {
                nd.is_master.set(false);
            }
        }
        // BUGFIX: correct bug where closing one master in a stack of 2 would leave
        // the screen half bare, and make it difficult to select remaining window
        if self.get_nodes_no() == 1 {
            for nd in self.master_nodes_data.snapshot() {
                if !nd.is_master.get() {
                    nd.is_master.set(true);
                    break;
                }
            }
        }

        self.calculate_workspace();
    }

    fn resize_target(&self, delta_in: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        let pnode = self.get_node_from_target(target);

        if !pnode.valid() {
            return;
        }

        let pmonitor = self.parent_space().workspace().monitor.lock();
        let slavecountforcenter = PSLAVECOUNTCENTER.with(|v| v.get());
        let psmartresizing = PSMARTRESIZING.with(|v| v.get()) != 0;

        let workarea = pmonitor.logical_box_minus_reserved();
        let npos = pnode.position.get();
        let nsize = pnode.size.get();
        let displaybottom = sticks(npos.y + nsize.y, workarea.y + workarea.h);
        let displayright = sticks(npos.x + nsize.x, workarea.x + workarea.w);
        let displaytop = sticks(npos.y, workarea.y);
        let displayleft = sticks(npos.x, workarea.x);

        let left = edge_left(i32::from(corner));
        let top = edge_top(i32::from(corner));
        let none = corner == CORNER_NONE;

        let masters = self.get_masters_no();
        let windows = self.get_nodes_no();
        let stackwindows = windows - masters;

        let orientation = self.get_dynamic_orientation();
        let centered =
            orientation == Orientation::Center && (i64::from(stackwindows) >= slavecountforcenter);
        let mut delta: f64;

        if self.get_nodes_no() == 1 && !centered {
            return;
        }

        self.force_warps.set(true);

        let mon_size = pmonitor.size.get();
        match orientation {
            Orientation::Left => delta = delta_in.x / mon_size.x,
            Orientation::Right => delta = -delta_in.x / mon_size.x,
            Orientation::Bottom => delta = -delta_in.y / mon_size.y,
            Orientation::Top => delta = delta_in.y / mon_size.y,
            Orientation::Center => {
                delta = delta_in.x / mon_size.x;
                if i64::from(stackwindows) >= slavecountforcenter {
                    if !none || !pnode.is_master.get() {
                        delta *= 2.0;
                    }
                    if (!pnode.is_master.get() && displayleft)
                        || (pnode.is_master.get() && left && psmartresizing)
                    {
                        delta = -delta;
                    }
                }
            }
        }

        for n in self.master_nodes_data.snapshot() {
            if n.is_master.get() {
                n.perc_master.set(hyperwm_utils::math::clamp(
                    f64::from(n.perc_master.get()) + delta,
                    0.05,
                    0.95,
                ) as f32);
            }
        }

        // check the up/down resize
        let is_stack_vertical = orientation == Orientation::Left
            || orientation == Orientation::Right
            || orientation == Orientation::Center;

        let resizedelta = if is_stack_vertical {
            delta_in.y
        } else {
            delta_in.x
        };

        let mut nodes_in_same_column = if pnode.is_master.get() {
            masters
        } else {
            stackwindows
        };
        if orientation == Orientation::Center && !pnode.is_master.get() {
            let extratoright = CMFALLBACK.with(|v| v.get()) == "right";

            // slaves alternate columns from the fallback side, so even slave index == fallback side
            let nodes = self.master_nodes_data.snapshot();
            let nodeit = nodes
                .iter()
                .position(|n| *n == pnode)
                .unwrap_or(nodes.len());
            let slaveindex = nodes[..nodeit]
                .iter()
                .filter(|n| !n.is_master.get())
                .count() as i32;
            let onleft = (slaveindex % 2 == 0) != extratoright;

            let (slavesleft, slavesright) = center_slave_columns(stackwindows, extratoright);
            nodes_in_same_column = if onleft { slavesleft } else { slavesright };
        }

        let size = if is_stack_vertical {
            workarea.h / f64::from(nodes_in_same_column)
        } else {
            workarea.w / f64::from(nodes_in_same_column)
        };

        if resizedelta != 0.0 && nodes_in_same_column > 1 {
            if !psmartresizing {
                pnode.perc_size.set(hyperwm_utils::math::clamp(
                    f64::from(pnode.perc_size.get()) + resizedelta / size,
                    0.05,
                    1.95,
                ) as f32);
            } else {
                let nodes = self.master_nodes_data.snapshot();
                let nodeit = nodes
                    .iter()
                    .position(|n| *n == pnode)
                    .unwrap_or(nodes.len());

                let total_size: f32 = if is_stack_vertical {
                    workarea.h as f32
                } else {
                    workarea.w as f32
                };
                let min_size: f32 =
                    (f64::from(total_size / nodes_in_same_column as f32) * 0.2) as f32;
                let resize_prev_nodes = if is_stack_vertical {
                    (top || displaybottom) && !displaytop
                } else {
                    (left || displayright) && !displayleft
                };

                let mut nodes_left: i32 = 0;
                let mut size_left: f32 = 0.0;
                let mut node_count: i32 = 0;
                // check the sizes of all the nodes to be resized for later calculation
                let pnode_is_master = pnode.is_master.get();
                let mut check_nodes_left = |it: &Sp<MasterNodeData>| {
                    if it.is_master.get() != pnode_is_master {
                        return;
                    }
                    node_count += 1;
                    if !it.is_master.get()
                        && orientation == Orientation::Center
                        && node_count % 2 == 1
                    {
                        return;
                    }
                    let s = it.size.get();
                    size_left =
                        (f64::from(size_left) + if is_stack_vertical { s.y } else { s.x }) as f32;
                    nodes_left += 1;
                };
                let mut resize_diff: f32;
                // the nodes before PNODE in reverse order, or the nodes after it
                let others: Vec<Sp<MasterNodeData>> = if resize_prev_nodes {
                    nodes[..nodeit].iter().rev().cloned().collect()
                } else {
                    nodes.iter().skip(nodeit + 1).cloned().collect()
                };
                for it in &others {
                    check_nodes_left(it);
                }
                if resize_prev_nodes {
                    resize_diff = (-resizedelta) as f32;
                } else {
                    resize_diff = resizedelta as f32;
                }

                let ns = pnode.size.get();
                let node_size: f32 = if is_stack_vertical {
                    ns.y as f32
                } else {
                    ns.x as f32
                };
                let max_size_increase: f32 = size_left - nodes_left as f32 * min_size;
                let max_size_decrease: f32 = min_size - node_size;

                // leaves enough room for the other nodes
                resize_diff =
                    hyperwm_utils::math::clamp(resize_diff, max_size_decrease, max_size_increase);
                pnode
                    .perc_size
                    .set((f64::from(pnode.perc_size.get()) + f64::from(resize_diff) / size) as f32);

                // resize the other nodes
                node_count = 0;
                for it in &others {
                    if it.is_master.get() != pnode_is_master {
                        continue;
                    }
                    node_count += 1;
                    // if center orientation, only resize when on the same side
                    if !it.is_master.get()
                        && orientation == Orientation::Center
                        && node_count % 2 == 1
                    {
                        continue;
                    }
                    let s = it.size.get();
                    let sz: f32 = if is_stack_vertical {
                        s.y as f32
                    } else {
                        s.x as f32
                    };
                    let resize_delta_for_each: f32 = if max_size_increase != 0.0 {
                        resize_diff * (sz - min_size) / max_size_increase
                    } else {
                        resize_diff / nodes_left as f32
                    };
                    it.perc_size.set(
                        (f64::from(it.perc_size.get()) - f64::from(resize_delta_for_each) / size)
                            as f32,
                    );
                }
            }
        }

        self.recalculate(RecalculateReason::Unknown);

        self.force_warps.set(false);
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
        let node_a = self.get_node_from_target(a.clone());
        let node_b = self.get_node_from_target(b.clone());

        if node_a.valid() {
            node_a.p_target.set(b.downgrade());
        }
        if node_b.valid() {
            node_b.p_target.set(a.downgrade());
        }
    }

    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        let pwindow2 = window_state().query().in_direction(&t.window(), dir);

        if !t.window().valid() {
            return;
        }

        let target_ws: WorkspaceSp =
            if !pwindow2.valid() && t.space().valid() && t.space().workspace().valid() {
                // try to find a monitor in dir
                let pmonindir = monitor_state()
                    .query()
                    .relative_to(t.space().workspace().monitor.lock())
                    .in_direction(dir)
                    .run();
                if pmonindir.valid() {
                    pmonindir.active_workspace.get()
                } else {
                    Sp::null()
                }
            } else {
                pwindow2.workspace.get()
            };

        if !target_ws.valid() {
            return;
        }

        t.window().presentation().set_animations_to_move();

        if t.window().workspace.get() != target_ws {
            if PMONITORFALLBACK.with(|v| v.get()) == 0 {
                return; // noop
            }

            t.assign_to_space(&target_ws.space(), self.focal_point_for_dir(t.clone(), dir));
        } else if pwindow2.valid() {
            // if same monitor, switch windows
            G_LAYOUT_MANAGER
                .pin()
                .switch_targets(t, pwindow2.layout_target(), true);
            if silent {
                focus_state().full_window_focus(pwindow2, FOCUS_REASON_KEYBIND, Sp::null(), false);
            }

            self.recalculate(RecalculateReason::Unknown);
        }
    }

    fn layout_msg(&self, sv: &str) -> ErrorResult {
        let switch_to_window = |target: Sp<dyn ITarget>| {
            if !target.valid() || !valid_mapped(&target.window()) {
                return;
            }

            focus_state().full_window_focus(
                target.window(),
                FOCUS_REASON_KEYBIND,
                Sp::null(),
                false,
            );
            pointer_controller().warp_to(target.position().middle(), false);

            G_INPUT_MANAGER
                .pin()
                .forced_focus
                .set(target.window().downgrade());
            G_INPUT_MANAGER.pin().simulate_mouse_movement();
            G_INPUT_MANAGER.pin().forced_focus.reset();
        };

        let vars = VarList2::new_str(sv, 0, 's', false, true);

        let invalid_arg = |msg: &str| -> ErrorResult {
            config_error(
                msg,
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            )
        };
        let no_target = |msg: &str| -> ErrorResult {
            config_error(msg, ConfigErrorLevel::Warning, ConfigErrorCode::NoTarget)
        };
        let state_err = |msg: &str| -> ErrorResult {
            config_error(
                msg,
                ConfigErrorLevel::Warning,
                ConfigErrorCode::InvalidState,
            )
        };

        if vars.size() < 1 || vars.get(0).is_empty() {
            crate::log!(Err, "layoutmsg called without params");
            return invalid_arg("layoutmsg without params");
        }

        let command = vars.get(0);

        // swapwithmaster <master | child | auto> <ignoremaster>
        // first message argument can have the following values:
        // * master - keep the focus at the new master
        // * child - keep the focus at the new child
        // * auto (default) - swap the focus (keep the focus of the previously selected window)
        // * ignoremaster - ignore if master is focused

        let pwindow = focus_state().window();

        if command == "swapwithmaster" {
            if !pwindow.valid() {
                return no_target("No focused window");
            }

            if !self.is_window_tiled(&pwindow) {
                return state_err("focused window isn't tiled");
            }

            let pmaster = self.get_master_node();

            if !pmaster.valid() {
                return state_err("no master node");
            }

            let newchild = pmaster.p_target.lock();
            if !newchild.valid() {
                return state_err("master target expired");
            }

            let ignore_if_master = vars.size() >= 2 && vars.iter().any(|e| e == "ignoremaster");

            if newchild != pwindow.layout_target() {
                let newmaster = pwindow.layout_target();
                let new_focus_to_child = vars.size() >= 2 && vars.get(1) == "child";
                G_LAYOUT_MANAGER
                    .pin()
                    .switch_targets(newmaster.clone(), newchild.clone(), true);
                let newfocus = if new_focus_to_child {
                    newchild
                } else {
                    newmaster
                };
                switch_to_window(newfocus);
            } else if !ignore_if_master {
                for n in self.master_nodes_data.snapshot() {
                    if !n.is_master.get() {
                        let newmaster = n.p_target.lock();
                        G_LAYOUT_MANAGER.pin().switch_targets(
                            newmaster.clone(),
                            newchild.clone(),
                            true,
                        );
                        let new_focus_to_master = vars.size() >= 2 && vars.get(1) == "master";
                        let newfocus = if new_focus_to_master {
                            newmaster
                        } else {
                            newchild
                        };
                        switch_to_window(newfocus);
                        break;
                    }
                }
            }

            return Ok(());
        }
        // focusmaster <master | previous | auto>
        // first message argument can have the following values:
        // * master - keep the focus at the new master, even if it was focused before
        // * previous - focus window which was previously switched from using `focusmaster previous` command, otherwise fallback to `auto`
        // * auto (default) - swap the focus with the first child, if the current focus was master, otherwise focus master
        else if command == "focusmaster" {
            if !pwindow.valid() {
                return no_target("no focused window");
            }

            let pmaster = self.get_master_node();

            if !pmaster.valid() {
                return state_err("no master");
            }

            let arg = vars.get(1); // returns empty string if out of bounds

            let target = pmaster.p_target.lock();
            if !target.valid() {
                return state_err("master target expired");
            }

            if target != pwindow.layout_target() {
                switch_to_window(target);
                // save previously focused window (only for `previous` mode)
                if arg == "previous" {
                    self.workspace_data.borrow_mut().focus_master_prev =
                        pwindow.layout_target().downgrade();
                }
                return Ok(());
            }

            let focus_auto = || {
                // focus first non-master window
                for n in self.master_nodes_data.snapshot() {
                    if !n.is_master.get() {
                        switch_to_window(n.p_target.lock());
                        break;
                    }
                }
            };

            if arg == "master" {
                return Ok(());
            }
            // switch to previously saved window
            else if arg == "previous" {
                let prevwindow = self.workspace_data.borrow().focus_master_prev.lock();
                let valid = prevwindow.valid()
                    && self.get_node_from_window(prevwindow.window()).valid()
                    && (pwindow != prevwindow.window());
                if valid {
                    switch_to_window(prevwindow);
                } else {
                    focus_auto();
                }
            } else {
                focus_auto();
            }
        } else if command == "cyclenext" {
            if !pwindow.valid() {
                return no_target("no window");
            }

            let noloop = vars.size() >= 2 && vars.get(1) == "noloop";
            let pnextwindow = self.get_next_target(pwindow.layout_target(), true, !noloop);
            switch_to_window(pnextwindow);
        } else if command == "cycleprev" {
            if !pwindow.valid() {
                return no_target("no window");
            }

            let noloop = vars.size() >= 2 && vars.get(1) == "noloop";
            let pprevwindow = self.get_next_target(pwindow.layout_target(), false, !noloop);
            switch_to_window(pprevwindow);
        } else if command == "swapnext" {
            if !valid_mapped(&pwindow) {
                return no_target("no window");
            }

            if pwindow.layout_target().floating() {
                let _ = swap_next(true, None);
                return Ok(());
            }

            let noloop = vars.size() >= 2 && vars.get(1) == "noloop";
            let pwindowtoswapwith = self.get_next_target(pwindow.layout_target(), true, !noloop);

            if pwindowtoswapwith.valid() {
                set_fullscreen_none(&pwindow);
                G_LAYOUT_MANAGER.pin().switch_targets(
                    pwindow.layout_target(),
                    pwindowtoswapwith,
                    true,
                );
                switch_to_window(pwindow.layout_target());
            }
        } else if command == "swapprev" {
            if !valid_mapped(&pwindow) {
                return no_target("no window");
            }

            if pwindow.layout_target().floating() {
                let _ = swap_next(false, None);
                return Ok(());
            }

            let noloop = vars.size() >= 2 && vars.get(1) == "noloop";
            let pwindowtoswapwith = self.get_next_target(pwindow.layout_target(), false, !noloop);

            if pwindowtoswapwith.valid() {
                set_fullscreen_none(&pwindow);
                G_LAYOUT_MANAGER.pin().switch_targets(
                    pwindow.layout_target(),
                    pwindowtoswapwith,
                    true,
                );
                switch_to_window(pwindow.layout_target());
            }
        } else if command == "addmaster" {
            if !valid_mapped(&pwindow) {
                return no_target("no window");
            }

            if pwindow.layout_target().floating() {
                return state_err("window is floating");
            }

            let pnode = self.get_node_from_target(pwindow.layout_target());

            let windows = self.get_nodes_no();
            let masters = self.get_masters_no();

            if masters + 2 > windows && SMALLSPLIT.with(|v| v.get()) == 0 {
                return state_err("nothing to do");
            }

            set_fullscreen_none(&pwindow);

            if !pnode.valid() || pnode.is_master.get() {
                // first non-master node
                for n in self.master_nodes_data.snapshot() {
                    if !n.is_master.get() {
                        n.is_master.set(true);
                        break;
                    }
                }
            } else {
                pnode.is_master.set(true);
            }

            self.calculate_workspace();
        } else if command == "removemaster" {
            if !valid_mapped(&pwindow) {
                return no_target("no window");
            }

            if pwindow.layout_target().floating() {
                return state_err("window isnt tiled");
            }

            let pnode = self.get_node_from_target(pwindow.layout_target());

            let windows = self.get_nodes_no();
            let masters = self.get_masters_no();

            if windows < 2 || masters < 2 {
                return state_err("nothing to do");
            }

            set_fullscreen_none(&pwindow);

            if !pnode.valid() || !pnode.is_master.get() {
                // first non-master node
                for nd in self.master_nodes_data.snapshot().iter().rev() {
                    if nd.is_master.get() {
                        nd.is_master.set(false);
                        break;
                    }
                }
            } else {
                pnode.is_master.set(false);
            }

            self.calculate_workspace();
        } else if command == "orientationleft"
            || command == "orientationright"
            || command == "orientationtop"
            || command == "orientationbottom"
            || command == "orientationcenter"
        {
            if !pwindow.valid() {
                return no_target("no window");
            }

            set_fullscreen_none(&pwindow);

            let orientation = match command {
                "orientationleft" => Orientation::Left,
                "orientationright" => Orientation::Right,
                "orientationtop" => Orientation::Top,
                "orientationbottom" => Orientation::Bottom,
                _ => Orientation::Center,
            };
            self.workspace_data.borrow_mut().explicit_orientation = Some(orientation);

            self.calculate_workspace();
        } else if command == "orientationnext" {
            self.run_orientation_cycle(None, 1);
        } else if command == "orientationprev" {
            self.run_orientation_cycle(None, -1);
        } else if command == "orientationcycle" {
            self.run_orientation_cycle(Some(&vars), 1);
        } else if command == "mfact" {
            if !pwindow.valid() {
                return no_target("no window");
            }

            let exact = vars.get(1) == "exact";

            let ratio: f32 = match stof(if exact { vars.get(2) } else { vars.get(1) }) {
                Ok(r) => r,
                Err(_) => return invalid_arg("bad ratio"),
            };

            let pmaster = self.get_master_node();
            if !pmaster.valid() {
                return state_err("no master node");
            }

            let new_ratio: f32 = if exact {
                ratio
            } else {
                pmaster.perc_master.get() + ratio
            };
            pmaster
                .perc_master
                .set(hyperwm_utils::math::clamp(new_ratio, 0.05, 0.95));

            self.recalculate(RecalculateReason::Unknown);
        } else if command == "rollnext" {
            let pnode = self.get_node_from_window(pwindow.clone());

            if !pnode.valid() {
                return no_target("window couldnt be found");
            }

            let oldmaster = if pnode.is_master.get() {
                pnode.clone()
            } else {
                self.get_master_node()
            };
            if !oldmaster.valid() {
                return state_err("no old master");
            }

            let mut new_focus: Sp<dyn ITarget> = Sp::null();

            for nd in self.master_nodes_data.snapshot() {
                if !nd.is_master.get() {
                    let new_master = nd;
                    new_master.is_master.set(true);
                    new_focus = new_master.p_target.lock();

                    let old_master_it = self
                        .index_of(&oldmaster)
                        .unwrap_or(self.master_nodes_data.len());
                    let new_master_it = self
                        .index_of(&new_master)
                        .unwrap_or(self.master_nodes_data.len());

                    self.master_nodes_data.with_mut(|v| {
                        if new_master_it < old_master_it {
                            v[new_master_it..old_master_it].rotate_left(1);
                        } else if new_master_it > old_master_it {
                            v[old_master_it..=new_master_it].rotate_right(1);
                        }
                    });

                    oldmaster.is_master.set(false);

                    if let Some(old_master_it) = self.index_of(&oldmaster) {
                        self.master_nodes_data
                            .with_mut(|v| v[old_master_it..].rotate_left(1));
                    }

                    break;
                }
            }

            self.calculate_workspace();
            if new_focus.valid() {
                switch_to_window(new_focus);
            }
        } else if command == "rollprev" {
            let pnode = self.get_node_from_window(pwindow.clone());

            if !pnode.valid() {
                return no_target("window couldnt be found");
            }

            let oldmaster = if pnode.is_master.get() {
                pnode.clone()
            } else {
                self.get_master_node()
            };
            if !oldmaster.valid() {
                return state_err("no old master");
            }

            let mut new_focus: Sp<dyn ITarget> = Sp::null();

            for nd in self.master_nodes_data.snapshot().iter().rev() {
                if !nd.is_master.get() {
                    let new_master = nd.clone();
                    new_master.is_master.set(true);
                    new_focus = new_master.p_target.lock();

                    let old_master_it = self
                        .index_of(&oldmaster)
                        .unwrap_or(self.master_nodes_data.len());
                    let new_master_it = self
                        .index_of(&new_master)
                        .unwrap_or(self.master_nodes_data.len());

                    self.master_nodes_data.with_mut(|v| {
                        if new_master_it < old_master_it {
                            v[new_master_it..old_master_it].rotate_left(1);
                        } else if new_master_it > old_master_it {
                            v[old_master_it..=new_master_it].rotate_right(1);
                        }
                    });

                    oldmaster.is_master.set(false);

                    if let Some(old_master_it) = self.index_of(&oldmaster)
                        && old_master_it != 0
                    {
                        self.master_nodes_data
                            .with_mut(|v| v[..=old_master_it].rotate_right(1));
                    }

                    break;
                }
            }

            self.calculate_workspace();
            if new_focus.valid() {
                switch_to_window(new_focus);
            }
        } else {
            return Err(ConfigError::new(
                format!("Unknown master layoutmsg: {}", sv),
                ConfigErrorLevel::Error,
                ConfigErrorCode::InvalidArgument,
            ));
        }

        Ok(())
    }

    fn predict_size_for_new_target(&self) -> Option<Vector2D> {
        let pnewstatus = PNEWSTATUS.with(|v| v.get());

        let monitor = self.parent_space().workspace().monitor.lock();

        if !monitor.valid() {
            return None;
        }

        let nodes = self.get_nodes_no();

        if nodes <= 0 {
            return Some(focus_state().monitor().size.get());
        }

        let master = self.get_master_node();
        if !master.valid() {
            // wtf
            return None;
        }

        let mon_size = monitor.size.get();
        if pnewstatus == "master" {
            Some(master.size.get())
        } else {
            let slaves = nodes - self.get_masters_no();

            // TODO: make this better
            if slaves == 0 {
                Some(Vector2D::new(mon_size.x / 2.0, mon_size.y))
            } else {
                Some(Vector2D::new(
                    mon_size.x - master.size.get().x,
                    mon_size.y / f64::from(slaves + 1),
                ))
            }
        }
    }
}

impl ITiledAlgorithm for MasterAlgorithm {
    fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        let focus_master = ConfigValue::<bool>::new("master:focus_master_on_close");
        let middle = old.position().middle();

        let node = self.get_master_node();
        if focus_master.get() && node.valid() {
            return node.p_target.lock();
        }

        let node = self.get_closest_node(&middle);
        if node.valid() {
            return node.p_target.lock();
        }

        let node = self.get_master_node();
        if node.valid() {
            return node.p_target.lock();
        }

        Sp::null()
    }
}
