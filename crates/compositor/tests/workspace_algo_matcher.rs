// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the workspace algorithm matcher
// (src/layout/supplementary): the names of the built-in algorithms, a runtime
// layout name, registering and unregistering algorithms (name collisions
// included), the algorithm a workspace gets from general:layout, from a
// workspace rule and for an unknown name, and switching the layouts of
// existing workspaces when the option or the registered algorithms change.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Geometries are worked out from the master algorithm on the work area
// 20,20 1880x1040 of the 1920x1080 test monitor with the option defaults of
// the option table (mfact 0.55, new_status slave).

mod layout_support;

use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::WorkspaceSp;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::layout::algorithm::floating::default::default_floating_algorithm::DefaultFloatingAlgorithm;
use hyperwm_compositor::layout::algorithm::floating_algorithm::IFloatingAlgorithm;
use hyperwm_compositor::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use hyperwm_compositor::layout::algorithm::tiled::dwindle::dwindle_algorithm::DwindleAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled::master::master_algorithm::MasterAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled::monocle::monocle_algorithm::MonocleAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use hyperwm_compositor::layout::layout_manager::RectCorner;
use hyperwm_compositor::layout::space::space::RecalculateReason;
use hyperwm_compositor::layout::supplementary::workspace_algo_matcher::{
    DEFAULT_FLOATING_ALGO, DEFAULT_TILED_ALGO, FloatingAlgoFactory, TiledAlgoFactory,
    WorkspaceAlgoMatcher, algo_matcher,
};
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_unique};
use hyperwm_utils::upcast;
use layout_support::*;

thread_local! {
    /// How many targets every [`TestAlgo`] of this thread was given.
    static TEST_ALGO_TARGETS: Cell<usize> = const { Cell::new(0) };
}

/// A tiled algorithm of a test (as a plugin's would be), optionally with a
/// runtime layout name.
struct TestAlgo {
    mode: ModeAlgorithmBase,
    name: Option<String>,
    targets: RefCell<Vec<Wp<dyn ITarget>>>,
}

impl Object for TestAlgo {}
hyperwm_utils::impl_castable!(TestAlgo: dyn ITiledAlgorithm, dyn IModeAlgorithm);

impl TestAlgo {
    fn create(name: Option<&str>) -> Up<dyn ITiledAlgorithm> {
        let algo = make_unique(TestAlgo {
            mode: ModeAlgorithmBase::new(),
            name: name.map(str::to_owned),
            targets: RefCell::new(Vec::new()),
        });
        algo.mode
            .init(upcast!(algo.downgrade(), dyn IModeAlgorithm));
        upcast!(algo, dyn ITiledAlgorithm)
    }

    fn factory(name: Option<&'static str>) -> TiledAlgoFactory {
        Rc::new(move || TestAlgo::create(name))
    }
}

impl IModeAlgorithm for TestAlgo {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }
    fn new_target(&self, target: Sp<dyn ITarget>) {
        TEST_ALGO_TARGETS.with(|c| c.set(c.get() + 1));
        self.targets.borrow_mut().push(target.downgrade());
    }
    fn moved_target(&self, target: Sp<dyn ITarget>, _focal_point: Option<Vector2D>) {
        self.new_target(target);
    }
    fn remove_target(&self, target: Sp<dyn ITarget>) {
        self.targets.borrow_mut().retain(|t| *t != target);
    }
    fn resize_target(&self, _delta: Vector2D, _target: Sp<dyn ITarget>, _corner: RectCorner) {}
    fn recalculate(&self, _reason: RecalculateReason) {}
    fn swap_targets(&self, _a: Sp<dyn ITarget>, _b: Sp<dyn ITarget>) {}
    fn move_target_in_direction(&self, _t: Sp<dyn ITarget>, _dir: Direction, _silent: bool) {}
}

impl ITiledAlgorithm for TestAlgo {
    fn get_next_candidate(&self, _old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        self.targets
            .borrow()
            .first()
            .map(|t| t.lock())
            .unwrap_or_default()
    }
    fn layout_name(&self) -> Option<String> {
        self.name.clone()
    }
}

/// A floating algorithm factory (the default floating algorithm).
fn floating_factory() -> FloatingAlgoFactory {
    Rc::new(|| upcast!(DefaultFloatingAlgorithm::create(), dyn IFloatingAlgorithm))
}

/// The name of the tiled algorithm `ws` runs.
fn layout_of(ws: &WorkspaceSp) -> String {
    let tiled = ws.space().algorithm().tiled_algo();
    let tiled = tiled.pin();
    algo_matcher().get_name_for_tiled_algo_algo(Some(&*tiled))
}

#[test]
fn built_in_algorithms_have_their_names() {
    // the algorithms' constructors read options and listen to the event bus
    let _d = LayoutDesktop::new("dwindle", &[]);
    let m = WorkspaceAlgoMatcher::new();
    assert_eq!(DEFAULT_TILED_ALGO, "dwindle");
    assert_eq!(DEFAULT_FLOATING_ALGO, "default");
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<DwindleAlgorithm>()),
        "dwindle"
    );
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<MasterAlgorithm>()),
        "master"
    );
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<ScrollingAlgorithm>()),
        "scrolling"
    );
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<MonocleAlgorithm>()),
        "monocle"
    );
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<DefaultFloatingAlgorithm>()),
        "default"
    );
    assert_eq!(m.get_name_for_tiled_algo(TypeId::of::<u8>()), "unknown");

    // an algorithm's name comes from its concrete type
    assert_eq!(m.get_name_for_tiled_algo_algo(None), "unknown");
    for (algo, name) in [
        (DwindleAlgorithm::create_tiled(), "dwindle"),
        (MasterAlgorithm::create_tiled(), "master"),
        (MonocleAlgorithm::create_tiled(), "monocle"),
        (ScrollingAlgorithm::create_tiled(), "scrolling"),
    ] {
        assert_eq!(m.get_name_for_tiled_algo_algo(Some(&*algo)), name);
    }
    // an unregistered type without a runtime name is unknown
    assert_eq!(
        m.get_name_for_tiled_algo_algo(Some(&*TestAlgo::create(None))),
        "unknown"
    );
}

#[test]
fn a_runtime_layout_name_wins_over_the_type() {
    let m = WorkspaceAlgoMatcher::new();
    assert_eq!(
        m.get_name_for_tiled_algo_algo(Some(&*TestAlgo::create(Some("adapter")))),
        "adapter"
    );
}

#[test]
fn registering_refuses_names_in_use() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let m = algo_matcher();
    for name in ["dwindle", "master", "scrolling", "monocle", "default"] {
        assert!(
            !m.register_tiled_algo(name, TypeId::of::<TestAlgo>(), TestAlgo::factory(None)),
            "{name}"
        );
        assert!(
            !m.register_floating_algo(name, TypeId::of::<TestAlgo>(), floating_factory()),
            "{name}"
        );
    }
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<TestAlgo>()),
        "unknown"
    );

    assert!(m.register_tiled_algo("custom", TypeId::of::<TestAlgo>(), TestAlgo::factory(None)));
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<TestAlgo>()),
        "custom"
    );
    assert!(!m.register_tiled_algo("custom", TypeId::of::<TestAlgo>(), TestAlgo::factory(None)));
    assert!(!m.register_floating_algo("custom", TypeId::of::<TestAlgo>(), floating_factory()));
    // the workspace keeps its layout
    assert_eq!(layout_of(&d.workspace), "dwindle");

    assert!(m.unregister_algo("custom"));
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<TestAlgo>()),
        "unknown"
    );
    assert!(!m.unregister_algo("custom"));
    assert!(!m.unregister_algo("never-registered"));

    // a floating algorithm under a new name: its type keeps the first name
    // given to it (std::map::emplace does not replace)
    assert!(m.register_floating_algo(
        "fancy",
        TypeId::of::<DefaultFloatingAlgorithm>(),
        floating_factory()
    ));
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<DefaultFloatingAlgorithm>()),
        "default"
    );
    assert!(m.unregister_algo("fancy"));
    // unregistering drops only the names equal to the unregistered one
    assert_eq!(
        m.get_name_for_tiled_algo(TypeId::of::<DefaultFloatingAlgorithm>()),
        "default"
    );
}

#[test]
fn workspaces_get_the_layout_of_the_option() {
    let d = LayoutDesktop::new("master", &[]);
    assert_eq!(layout_of(&d.workspace), "master");
    drop(d);

    let d = LayoutDesktop::new("monocle", &[]);
    assert_eq!(layout_of(&d.workspace), "monocle");
    drop(d);

    // an unknown name falls back to dwindle
    let d = LayoutDesktop::new("no-such-layout", &[]);
    assert_eq!(layout_of(&d.workspace), "dwindle");
    // every workspace gets the default floating algorithm
    let floating = d.algorithm().floating_algo();
    let floating = floating.pin();
    let any: &dyn std::any::Any = &*floating;
    assert_eq!(any.type_id(), TypeId::of::<DefaultFloatingAlgorithm>());
}

#[test]
fn a_workspace_rule_picks_the_layout() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "2".to_string();
    rule.layout = Some("monocle".to_string());
    workspace_rule_mgr().pin().add(rule);

    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        d.monitor.clone(),
        String::new(),
        true,
    );
    assert_eq!(layout_of(&ws2), "monocle");
    let ws3 = RegularWorkspace::create(
        WorkspaceNumberedId::new(3),
        d.monitor.clone(),
        String::new(),
        true,
    );
    assert_eq!(layout_of(&ws3), "dwindle");
    assert!(ws2.space().algorithm().space() == ws2.space());
    workspace_rule_mgr().pin().clear();
    drop((ws2, ws3));
}

#[test]
fn updating_switches_the_workspaces_whose_layout_changed() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    let before = d.algorithm().tiled_algo();

    // nothing changed: the same algorithm stays
    algo_matcher().update_workspace_layouts();
    assert!(d.algorithm().tiled_algo() == before);

    d.set("general:layout", ConfigData::String("master".into()));
    algo_matcher().update_workspace_layouts();
    assert!(!before.valid());
    assert_eq!(layout_of(&d.workspace), "master");
    assert_eq!(d.algorithm().tiled_targets(), 2);
    assert_box(target_box(&w1), bx(20.0, 20.0, 1034.0, 1040.0));
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 1040.0));

    // a workspace rule wins over the option on the next update
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "1".to_string();
    rule.layout = Some("monocle".to_string());
    workspace_rule_mgr().pin().add(rule);
    algo_matcher().update_workspace_layouts();
    assert_eq!(layout_of(&d.workspace), "monocle");
    workspace_rule_mgr().pin().clear();
}

#[test]
fn registered_layouts_are_picked_up_and_dropped() {
    let d = LayoutDesktop::new("custom", &[]);
    // not registered yet: dwindle
    assert_eq!(layout_of(&d.workspace), "dwindle");
    let _w1 = d.open("one");
    let _w2 = d.open("two");

    TEST_ALGO_TARGETS.with(|c| c.set(0));
    let m = algo_matcher();
    assert!(m.register_tiled_algo(
        "custom",
        TypeId::of::<TestAlgo>(),
        TestAlgo::factory(Some("custom"))
    ));
    // registering updated the workspace: its targets moved into the new algorithm
    assert_eq!(layout_of(&d.workspace), "custom");
    assert_eq!(TEST_ALGO_TARGETS.with(Cell::get), 2);
    assert_eq!(d.algorithm().tiled_targets(), 2);

    // registered and current: kept
    let current = d.algorithm().tiled_algo();
    m.update_workspace_layouts();
    assert!(d.algorithm().tiled_algo() == current);

    // unregistered: the workspace goes back to the default
    assert!(m.unregister_algo("custom"));
    assert!(!current.valid());
    assert_eq!(layout_of(&d.workspace), "dwindle");
    assert_eq!(d.algorithm().tiled_targets(), 2);
}
