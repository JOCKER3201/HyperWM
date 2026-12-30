// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Type keys are `std::any::TypeId`; `get_name_for_tiled_algo_algo` takes an algorithm (its concrete `TypeId` through `Castable: Any`), `get_name_for_tiled_algo` takes a `TypeId`.
// The algorithm matcher is a thread-local `Sp`, never dropped at thread exit (docs/CONVENTIONS.md, section 5).
// Looking up a missing name panics.

use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Up, make_shared};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::WorkspaceSp;
use crate::layout::algorithm::algorithm::Algorithm;
use crate::layout::algorithm::floating::default::default_floating_algorithm::DefaultFloatingAlgorithm;
use crate::layout::algorithm::floating_algorithm::IFloatingAlgorithm;
use crate::layout::algorithm::tiled::dwindle::dwindle_algorithm::DwindleAlgorithm;
use crate::layout::algorithm::tiled::master::master_algorithm::MasterAlgorithm;
use crate::layout::algorithm::tiled::monocle::monocle_algorithm::MonocleAlgorithm;
use crate::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingAlgorithm;
use crate::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use crate::state::workspace::state::state as workspace_state;

/// A tiled algorithm factory.
pub type TiledAlgoFactory = Rc<dyn Fn() -> Up<dyn ITiledAlgorithm>>;
/// A floating algorithm factory.
pub type FloatingAlgoFactory = Rc<dyn Fn() -> Up<dyn IFloatingAlgorithm>>;

/// `DEFAULT_FLOATING_ALGO`.
pub const DEFAULT_FLOATING_ALGO: &str = "default";
/// `DEFAULT_TILED_ALGO`.
pub const DEFAULT_TILED_ALGO: &str = "dwindle";

/// Matches workspaces to their layout algorithms.
pub struct WorkspaceAlgoMatcher {
    /// The tiled algorithm factories.
    tiled_algos: Mut<BTreeMap<String, TiledAlgoFactory>>,
    /// The floating algorithm factories.
    floating_algos: Mut<BTreeMap<String, FloatingAlgoFactory>>,
    /// The names of the algorithms by type.
    algo_names: Mut<BTreeMap<TypeId, String>>,
}

impl Object for WorkspaceAlgoMatcher {}
hyperwm_utils::impl_castable!(WorkspaceAlgoMatcher);

impl Default for WorkspaceAlgoMatcher {
    fn default() -> Self {
        WorkspaceAlgoMatcher::new()
    }
}

/// Creates the default floating algorithm as the floating interface.
fn make_default_floating() -> Up<dyn IFloatingAlgorithm> {
    upcast!(DefaultFloatingAlgorithm::create(), dyn IFloatingAlgorithm)
}

impl WorkspaceAlgoMatcher {
    /// Creates the matcher.
    pub fn new() -> WorkspaceAlgoMatcher {
        let mut tiled_algos: BTreeMap<String, TiledAlgoFactory> = BTreeMap::new();
        tiled_algos.insert(
            "dwindle".to_string(),
            Rc::new(DwindleAlgorithm::create_tiled),
        );
        tiled_algos.insert("master".to_string(), Rc::new(MasterAlgorithm::create_tiled));
        tiled_algos.insert(
            "scrolling".to_string(),
            Rc::new(ScrollingAlgorithm::create_tiled),
        );
        tiled_algos.insert(
            "monocle".to_string(),
            Rc::new(MonocleAlgorithm::create_tiled),
        );

        let mut floating_algos: BTreeMap<String, FloatingAlgoFactory> = BTreeMap::new();
        floating_algos.insert("default".to_string(), Rc::new(make_default_floating));

        let mut algo_names: BTreeMap<TypeId, String> = BTreeMap::new();
        algo_names.insert(TypeId::of::<DwindleAlgorithm>(), "dwindle".to_string());
        algo_names.insert(TypeId::of::<MasterAlgorithm>(), "master".to_string());
        algo_names.insert(TypeId::of::<ScrollingAlgorithm>(), "scrolling".to_string());
        algo_names.insert(TypeId::of::<MonocleAlgorithm>(), "monocle".to_string());
        algo_names.insert(
            TypeId::of::<DefaultFloatingAlgorithm>(),
            "default".to_string(),
        );

        WorkspaceAlgoMatcher {
            tiled_algos: Mut::new(tiled_algos),
            floating_algos: Mut::new(floating_algos),
            algo_names: Mut::new(algo_names),
        }
    }

    /// Registers a tiled algorithm: can fail due to name
    /// collisions.
    pub fn register_tiled_algo(
        &self,
        name: &str,
        type_info: TypeId,
        factory: TiledAlgoFactory,
    ) -> bool {
        if self.tiled_algos.borrow().contains_key(name)
            || self.floating_algos.borrow().contains_key(name)
        {
            return false;
        }

        self.tiled_algos
            .borrow_mut()
            .insert(name.to_string(), factory);
        self.algo_names
            .borrow_mut()
            .entry(type_info)
            .or_insert_with(|| name.to_string());

        self.update_workspace_layouts();

        true
    }

    /// Registers a floating algorithm: can fail due to name
    /// collisions.
    pub fn register_floating_algo(
        &self,
        name: &str,
        type_info: TypeId,
        factory: FloatingAlgoFactory,
    ) -> bool {
        if self.tiled_algos.borrow().contains_key(name)
            || self.floating_algos.borrow().contains_key(name)
        {
            return false;
        }

        self.floating_algos
            .borrow_mut()
            .insert(name.to_string(), factory);
        self.algo_names
            .borrow_mut()
            .entry(type_info)
            .or_insert_with(|| name.to_string());

        self.update_workspace_layouts();

        true
    }

    /// Unregisters an algorithm: fails if the algo isn't registered.
    pub fn unregister_algo(&self, name: &str) -> bool {
        if !self.tiled_algos.borrow().contains_key(name)
            && !self.floating_algos.borrow().contains_key(name)
        {
            return false;
        }

        self.algo_names.borrow_mut().retain(|_, v| v != name);

        if self.floating_algos.borrow().contains_key(name) {
            let old = self.floating_algos.borrow_mut().remove(name);
            drop(old);
        } else {
            let old = self.tiled_algos.borrow_mut().remove(name);
            drop(old);
        }

        // this is needed here to avoid situations where a plugin unloads and we still have an `Up`
        // to a plugin layout
        self.update_workspace_layouts();

        true
    }

    /// The tiled algorithm for a name.
    fn algo_for_name_tiled(&self, s: &str) -> Up<dyn ITiledAlgorithm> {
        let factory = {
            let algos = self.tiled_algos.borrow();
            match algos.get(s) {
                Some(f) => f.clone(),
                None => algos.get(DEFAULT_TILED_ALGO).expect("map::at").clone(),
            }
        };
        factory()
    }

    /// The floating algorithm for a name.
    #[allow(dead_code)] // currently unused
    fn algo_for_name_float(&self, s: &str) -> Up<dyn IFloatingAlgorithm> {
        let factory = {
            let algos = self.floating_algos.borrow();
            match algos.get(s) {
                Some(f) => f.clone(),
                None => algos.get(DEFAULT_FLOATING_ALGO).expect("map::at").clone(),
            }
        };
        factory()
    }

    /// The tiled algorithm name for a workspace.
    fn tiled_algo_for_workspace(&self, w: &WorkspaceSp) -> String {
        thread_local! {
            static PLAYOUT: ConfigValue<String> = ConfigValue::new("general:layout");
        }

        let rule = workspace_rule_mgr().pin().get_workspace_rule_for(w);
        match rule {
            Some(rule) if rule.layout.is_some() => rule.layout.unwrap(),
            _ => PLAYOUT.with(|v| v.get()),
        }
    }

    /// Creates the algorithm for a workspace.
    pub fn create_algorithm_for_workspace(&self, w: WorkspaceSp) -> Sp<Algorithm> {
        Algorithm::create(
            self.algo_for_name_tiled(&self.tiled_algo_for_workspace(&w)),
            make_default_floating(),
            w.space(),
        )
    }

    /// Updates the layouts of the workspaces.
    pub fn update_workspace_layouts(&self) {
        let workspaces = workspace_state().workspaces_copy();

        // TODO: make this ID-based, string comparison is slow
        for workspace in workspaces {
            // Workspaces can briefly outlive usable layout state while monitor
            // changes move or destroy them.
            if !workspace.valid() || !workspace.monitor.valid() || !workspace.space().valid() {
                continue;
            }

            let space = workspace.space();
            let algorithm = space.algorithm();
            if !algorithm.valid() {
                continue;
            }

            let tiled_algo = algorithm.tiled_algo();

            let Some(tiled) = tiled_algo.try_pin() else {
                continue;
            };

            let layout_to_use = self.tiled_algo_for_workspace(&workspace);

            let current_layout = self.get_name_for_tiled_algo_algo(Some(&*tiled));
            drop(tiled);

            if current_layout == layout_to_use
                && self.tiled_algos.borrow().contains_key(&layout_to_use)
            {
                continue;
            }

            // needs a switchup
            algorithm.update_tiled_algo(self.algo_for_name_tiled(&layout_to_use));
        }
    }

    /// Whether a tiled algorithm of that name is registered (HyperWM: the
    /// embedded shell's output overrides check their layout with it).
    pub fn has_tiled_algo(&self, name: &str) -> bool {
        self.tiled_algos.borrow().contains_key(name)
    }

    /// The name of a tiled algorithm.
    pub fn get_name_for_tiled_algo_algo(&self, algo: Option<&dyn ITiledAlgorithm>) -> String {
        let Some(algo) = algo else {
            return "unknown".to_string();
        };

        if let Some(name) = algo.layout_name() {
            return name;
        }

        let any: &dyn Any = algo;
        self.get_name_for_tiled_algo(any.type_id())
    }

    /// The name of a tiled algorithm type.
    pub fn get_name_for_tiled_algo(&self, type_: TypeId) -> String {
        self.algo_names
            .borrow()
            .get(&type_)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string())
    }
}

thread_local! {
    static MATCHER: ManuallyDrop<Sp<WorkspaceAlgoMatcher>> = ManuallyDrop::new(make_shared(WorkspaceAlgoMatcher::new()));
}

/// The algorithm matcher.
pub fn algo_matcher() -> Sp<WorkspaceAlgoMatcher> {
    MATCHER.with(|m| Sp::clone(m))
}
