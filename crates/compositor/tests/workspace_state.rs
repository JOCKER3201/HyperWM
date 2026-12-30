// HyperWM tests of src/workspace and src/state: regular and special
// workspaces, rename and change of id, the workspace state, filters on real
// workspaces, the resolver, placement, the monitor state tracker, the lifecycle
// adapter and the fallback state keeper. Expected values are worked out from
// those modules' rules.
//
// Stage-2 globals (the layout, input, pointer, seat and session lock
// managers) are the contract stubs, set by the fixture as docs/DESKTOP.md
// section 3.1 says; options come from the option table's defaults.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::state::fallback_state::{
    FALLBACK_OUTPUT_NAME, fallback_state, reset_fallback_state,
};
use hyperwm_compositor::state::monitor_layout_controller::monitor_layout_controller;
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::lifecycle_policy_adapter::{
    monitor_connected, monitor_disconnected,
};
use hyperwm_compositor::state::workspace::placement_controller::placement_controller;
use hyperwm_compositor::state::workspace::resolver::resolver;
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_compositor::state::workspace::state_tracker::IStateTracker;
use hyperwm_compositor::state::workspace::target::Target;
use hyperwm_compositor::state::workspace_state::workspace_state;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType, workspace_type_to_string,
};
use hyperwm_compositor::workspace::query::query::selector;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_compositor::workspace::special_workspace::SpecialWorkspace;
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast, make_shared, make_unique};
use hyperwm_wayland_server::Display;

/// Every option of the table with its default; `overrides` replace values.
fn install_options(
    overrides: &[(&'static str, ConfigData)],
) -> Rc<RefCell<HashMap<String, ConfigSlotRef>>> {
    let values = config_values();
    let slots: Rc<RefCell<HashMap<String, ConfigSlotRef>>> = Rc::new(RefCell::new(HashMap::new()));
    for (name, data) in overrides {
        slots
            .borrow_mut()
            .insert(name.to_string(), ConfigSlot::shared(data.clone(), true));
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| {
        if let Some(slot) = served.borrow().get(name) {
            return Some(slot.clone());
        }
        let v = values.iter().find(|v| v.name() == name)?;
        let data = if let Some(b) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
            ConfigData::Bool(b.default_val())
        } else if let Some(i) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
            ConfigData::Int(i.default_val())
        } else if let Some(c) = dynamic_pointer_cast::<ColorValue, _>(v).try_deref() {
            ConfigData::Int(c.default_val())
        } else if let Some(f) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
            ConfigData::Float(f.default_val())
        // Added by layout-core-tiled: the gaps and vectors the layout's spaces
        // and targets read (the space's work area check, the window target's position update).
        } else if let Some(g) =
            dynamic_pointer_cast::<hyperwm_config::values::types::css_gap_value::CssGapValue, _>(v)
                .try_deref()
        {
            ConfigData::CssGap(g.default_val())
        } else if let Some(g) =
            dynamic_pointer_cast::<hyperwm_config::values::types::vec2_value::Vec2Value, _>(v)
                .try_deref()
        {
            ConfigData::Vec2(g.default_val())
        } else {
            ConfigData::String(
                dynamic_pointer_cast::<StringValue, _>(v)
                    .try_deref()?
                    .default_val(),
            )
        };
        let slot = ConfigSlot::shared(data, false);
        served.borrow_mut().insert(name.to_string(), slot.clone());
        Some(slot)
    })));
    flush_caches();
    slots
}

/// The globals a stage-1 test needs.
struct Fixture {
    _display: Display,
    _options: Rc<RefCell<HashMap<String, ConfigSlotRef>>>,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture::with_options(&[])
    }

    fn with_options(overrides: &[(&'static str, ConfigData)]) -> Fixture {
        let options = install_options(overrides);
        let display = Display::create().unwrap();
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        hyperwm_compositor::pointer::pointer_manager::mgr().set(
            hyperwm_utils::memory::make_unique_cyclic(
                hyperwm_compositor::pointer::pointer_manager::PointerManager::new,
            ),
        );
        Fixture {
            _display: display,
            _options: options,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        state().clear();
        monitor_state().finish();
        reset_fallback_state();
        reset_monitor_state();
        hyperwm_compositor::pointer::pointer_manager::mgr().reset();
        G_SEAT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

/// A monitor without an output, added to the tracker and connected (`added`).
fn monitor(name: &str, position: Vector2D) -> MonitorSp {
    let m = make_shared(Monitor::new(Sp::null()));
    m.name.set(name.to_string());
    m.position.set(position);
    m.size.set(Vector2D::new(1920.0, 1080.0));
    monitor_state().add(m.clone());
    m.enabled.set(true);
    bus().events.monitor.added.emit(m.clone());
    m
}

/// A workspace rule for `workspace` on `monitor`.
fn rule(workspace: &str, monitor: &str) -> WorkspaceRule {
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = workspace.to_string();
    rule.monitor = monitor.to_string();
    rule
}

fn numbered_target(id: u32) -> Target {
    Target {
        id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(id))),
        address: id.to_string(),
        display_name: id.to_string(),
        type_: WorkspaceType::Normal,
    }
}

fn create(id: u32, monitor: &MonitorSp) -> WorkspaceSp {
    state().create(&numbered_target(id), monitor.clone(), true)
}

fn resolve(input: &str) -> Target {
    resolver().get_workspace_target_from_string(input, None)
}

fn resolve_on(input: &str, monitor: &MonitorSp) -> Target {
    resolver().get_workspace_target_from_string(input, Some(monitor.clone()))
}

// Regular and special workspaces

#[test]
fn regular_workspace_create_numbered() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));

    let ws = RegularWorkspace::create(WorkspaceNumberedId::new(3), m.clone(), String::new(), true);
    assert!(ws.valid());
    assert_eq!(ws.id(), WorkspaceId::Numbered(WorkspaceNumberedId::new(3)));
    assert_eq!(ws.numbered_id(), Some(3));
    assert_eq!(ws.addressable_name(), "3");
    assert_eq!(ws.display_name(), "3");
    assert_eq!(ws.type_(), WorkspaceType::Normal);
    assert!(ws.regular().is_some());
    assert!(ws.special().is_none());
    assert!(ws.monitor.get() == m);
    assert_eq!(ws.monitor_id(), m.id.get());
    assert!(ws.was_created_empty.get());
    assert!(!ws.visible());
    assert!(ws.space().valid());
    assert!(ws.self_.get() == ws);
    // the monitor as the abstract interface
    assert!(ws.monitor() == m);
    assert_eq!(ws.monitor().name(), "DP-1");

    let named = RegularWorkspace::create(
        WorkspaceNumberedId::new(4),
        m.clone(),
        "four".to_string(),
        false,
    );
    assert_eq!(named.display_name(), "four");
    assert_eq!(named.addressable_name(), "4");
    assert!(!named.was_created_empty.get());

    assert!(!RegularWorkspace::create(WorkspaceNumberedId::new(0), m, String::new(), true).valid());
}

#[test]
fn regular_workspace_create_named() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));

    let ws = RegularWorkspace::create_named(m.clone(), "code".to_string(), String::new(), true);
    assert_eq!(ws.id(), WorkspaceId::Special(WorkspaceSpecialId));
    assert_eq!(ws.numbered_id(), None);
    assert_eq!(ws.addressable_name(), "code");
    assert_eq!(ws.display_name(), "code");
    assert_eq!(ws.type_(), WorkspaceType::Normal);
    assert_eq!(selector(&*ws), "name:code");

    let shown =
        RegularWorkspace::create_named(m.clone(), "web".to_string(), "Web".to_string(), true);
    assert_eq!(shown.display_name(), "Web");

    assert!(!RegularWorkspace::create_named(m, String::new(), String::new(), true).valid());
}

#[test]
fn special_workspace_create_normalizes_the_address() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));

    let default = SpecialWorkspace::create(m.clone(), "special".to_string(), true);
    assert_eq!(default.addressable_name(), "special:special");
    assert_eq!(default.display_name(), "special:special");
    assert_eq!(default.type_(), WorkspaceType::Special);
    assert!(default.special().is_some());
    assert!(default.regular().is_none());
    assert_eq!(workspace_type_to_string(default.type_()), "special");

    assert_eq!(
        SpecialWorkspace::create(m.clone(), "term".to_string(), true).addressable_name(),
        "special:term"
    );
    assert_eq!(
        SpecialWorkspace::create(m.clone(), "special:music".to_string(), true).addressable_name(),
        "special:music"
    );
    assert!(!SpecialWorkspace::create(m, "special:".to_string(), true).valid());
}

#[test]
fn workspace_creation_emits_the_events() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let early = Rc::new(Cell::new(0));
    let late = Rc::new(Cell::new(0));
    let removed = Rc::new(Cell::new(0));
    let e = early.clone();
    let _l1 = bus()
        .events
        .workspace
        .created_early
        .listen(move |_| e.set(e.get() + 1));
    let l = late.clone();
    let _l2 = bus()
        .events
        .workspace
        .created_late
        .listen(move |_| l.set(l.get() + 1));
    let r = removed.clone();
    let _l3 = bus()
        .events
        .workspace
        .removed
        .listen(move |_| r.set(r.get() + 1));

    let ws = create(1, &m);
    assert_eq!(early.get(), 1);
    assert_eq!(late.get(), 0);

    ws.ready();
    ws.ready();
    assert_eq!(late.get(), 1);

    let destroyed = Rc::new(Cell::new(false));
    let d = destroyed.clone();
    let _l4 = ws.events.destroy.listen(move |_| d.set(true));
    drop(ws);
    assert!(destroyed.get());
    assert_eq!(removed.get(), 1);
    // the destroy listener of the state erased the reference
    assert!(state().workspaces().is_empty());
}

#[test]
fn workspace_rename_and_change_id() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = create(1, &m);
    let renamed = Rc::new(Cell::new(0));
    let changed = Rc::new(Cell::new(0));
    let r = renamed.clone();
    let _l1 = ws.events.renamed.listen(move |_| r.set(r.get() + 1));
    let c = changed.clone();
    let _l2 = ws.events.id_changed.listen(move |_| c.set(c.get() + 1));

    // an unrenamed workspace takes the new id as its name
    ws.change_id(WorkspaceNumberedId::new(5));
    assert_eq!(ws.id(), WorkspaceId::Numbered(WorkspaceNumberedId::new(5)));
    assert_eq!(ws.addressable_name(), "5");
    assert_eq!(ws.display_name(), "5");
    assert_eq!(changed.get(), 1);
    assert!(state().query().numbered(WorkspaceNumberedId::new(5)).run() == ws);
    assert!(
        !state()
            .query()
            .numbered(WorkspaceNumberedId::new(1))
            .run()
            .valid()
    );

    ws.rename("mail");
    assert_eq!(ws.display_name(), "mail");
    assert_eq!(ws.addressable_name(), "5");
    assert_eq!(renamed.get(), 1);

    // a renamed workspace keeps its name
    ws.change_id(WorkspaceNumberedId::new(6));
    assert_eq!(ws.display_name(), "mail");
    assert_eq!(ws.addressable_name(), "6");

    // id 0 is invalid
    ws.change_id(WorkspaceNumberedId::new(0));
    assert_eq!(ws.numbered_id(), Some(6));
    assert_eq!(changed.get(), 2);

    // named and special workspaces have no number to change
    let named = state().create_named("code".to_string(), m.clone(), String::new(), true);
    named.change_id(WorkspaceNumberedId::new(9));
    assert_eq!(named.id(), WorkspaceId::Special(WorkspaceSpecialId));

    let special = state().create_special("term".to_string(), m, true);
    special.rename("other");
    assert_eq!(special.display_name(), "special:term");
}

#[test]
fn workspace_visible_not_covered_follows_the_monitor() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = create(1, &m);
    let special = state().create_special("special".to_string(), m.clone(), true);

    assert!(!ws.is_visible_not_covered());
    m.active_workspace.set(ws.clone());
    assert!(ws.is_visible_not_covered());
    m.active_special_workspace.set(special.clone());
    assert!(!ws.is_visible_not_covered());
    assert!(special.is_visible_not_covered());
}

#[test]
fn workspace_without_windows_has_no_candidates() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = create(1, &m);

    assert_eq!(ws.get_window_count(None, None, None), 0);
    assert_eq!(ws.get_window_count(Some(true), Some(false), Some(true)), 0);
    assert_eq!(ws.get_groups(None, None, None), 0);
    assert!(!ws.has_urgent_window());
    assert!(!ws.get_last_focused_window().valid());
    assert!(!ws.get_first_window().valid());
    assert!(!ws.get_focus_candidate().valid());
}

#[test]
fn workspace_matches_static_selectors() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    focus_state().raw_monitor_focus(m.clone());
    let ws = create(3, &m);
    let named = state().create_named("code".to_string(), m.clone(), String::new(), true);
    let special = state().create_special("term".to_string(), m.clone(), true);

    assert!(ws.matches_static_selector("3"));
    assert!(ws.matches_static_selector("r[1-5]"));
    assert!(ws.matches_static_selector("s[false] n[false]"));
    assert!(!ws.matches_static_selector("name:3"));
    assert!(named.matches_static_selector("name:code"));
    assert!(named.matches_static_selector("code"));
    assert!(special.matches_static_selector("special:term"));
    assert!(special.matches_static_selector("s[true]"));
    // the data source: no windows, no fullscreen, the focused monitor
    assert!(ws.matches_static_selector("w[0]"));
    assert!(ws.matches_static_selector("w[tv0]"));
    assert!(!ws.matches_static_selector("w[1-5]"));
    assert!(ws.matches_static_selector("f[-1]"));
    assert!(ws.matches_static_selector("m[current]"));
    assert!(ws.matches_static_selector("m[0]"));
    assert!(!ws.matches_static_selector("m[1]"));
    // an invalid filter matches nothing
    assert!(!ws.matches_static_selector("r[5-1]"));
}

// The workspace state

#[test]
fn workspace_state_refuses_duplicates() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));

    let ws = create(1, &m);
    assert!(ws.valid());
    assert!(!create(1, &m).valid());
    assert!(!state().add(ws.clone()));
    assert!(!state().add(Sp::null()));

    let named = state().create_named("1".to_string(), m.clone(), String::new(), true);
    assert!(
        named.valid(),
        "a named workspace may share its address with a numbered one"
    );
    assert!(
        !state()
            .create_named("1".to_string(), m.clone(), String::new(), true)
            .valid()
    );

    let special = state().create_special("special".to_string(), m.clone(), true);
    assert!(special.valid());
    assert!(
        !state()
            .create_special("special:special".to_string(), m.clone(), true)
            .valid()
    );
    assert!(
        !state()
            .create_special("special:".to_string(), m.clone(), true)
            .valid()
    );

    // no monitor, no workspace
    assert!(
        !state()
            .create(&numbered_target(2), Sp::null(), true)
            .valid()
    );
    assert!(!state().create(&Target::default(), m, true).valid());

    assert_eq!(state().workspaces().len(), 3);
    assert_eq!(state().workspace_refs().len(), 3);
    assert!(state().contains(&ws));
    // created workspaces start transparent (the alpha is set and warped to 0)
    assert_eq!(ws.alpha.pin().value(), 0.0);
}

#[test]
fn workspace_state_find_and_query() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = create(2, &m);
    let named = state().create_named("code".to_string(), m.clone(), String::new(), true);
    let special = state().create_special("term".to_string(), m, true);

    assert!(state().find(&numbered_target(2)) == ws);
    assert!(state().find(&resolve("name:code")) == named);
    assert!(state().find(&resolve("special:term")) == special);
    assert!(!state().find(&resolve("special:other")).valid());
    assert!(!state().find(&Target::default()).valid());

    assert!(state().query().input("2").run() == ws);
    assert!(state().query().input("code").run() == named);
    assert!(state().query().input("special:term").run() == special);
    assert!(state().query().address("special:term").run() == special);
    assert!(workspace_state().query().input("name:code").run() == named);
}

#[test]
fn workspace_state_filter_reports_errors() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let _a = create(1, &m);
    let _b = create(2, &m);
    let _c = state().create_special("term".to_string(), m, true);

    let mut error = String::new();
    assert_eq!(state().filter("s[false]", Some(&mut error)).len(), 2);
    assert!(error.is_empty());
    assert_eq!(state().filter("r[2-2]", None).len(), 1);
    assert!(state().filter("x[1]", Some(&mut error)).is_empty());
    assert_eq!(error, "unknown workspace filter statement 'x' at offset 0");
}

#[test]
fn workspace_state_persistent_rules_and_clear() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    focus_state().raw_monitor_focus(m.clone());
    let mut persistent = rule("4", "");
    persistent.is_persistent = Some(true);
    persistent.default_name = Some("music".to_string());
    workspace_rule_mgr().pin().add(persistent);

    // the rule applies when the workspace is created
    let ws = create(4, &m);
    assert!(ws.regular().unwrap().is_persistent());
    assert_eq!(ws.display_name(), "music");
    let weak = ws.downgrade();
    drop(ws);
    assert!(weak.valid(), "a persistent workspace keeps itself");

    // ensure_persistent_workspaces_present with no rules downgrades it
    placement_controller().ensure_persistent_workspaces_present_rules(
        &[],
        Sp::null(),
        &|_, _, _| {},
    );
    assert!(!weak.valid());

    // and creates the workspaces of persistent rules
    placement_controller().ensure_persistent_workspaces_present(Sp::null(), &|_, _, _| {});
    let ws = state().query().numbered(WorkspaceNumberedId::new(4)).run();
    assert!(ws.valid());
    assert!(ws.regular().unwrap().is_persistent());
    assert!(!ws.was_created_empty.get());

    state().clear();
    assert!(!ws.regular().unwrap().is_persistent());
    assert!(state().workspaces().is_empty());
    workspace_rule_mgr().pin().clear();
}

#[test]
fn workspace_state_binds_workspaces_to_their_rule_monitor() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    workspace_rule_mgr().pin().add(rule("7", "DP-2"));

    let ws = create(7, &left);
    assert!(ws.monitor.get() == right);
    workspace_rule_mgr().pin().clear();
}

// The resolver

#[test]
fn resolver_shortcuts() {
    let _f = Fixture::new();

    assert_eq!(
        resolve("special"),
        Target {
            id: Some(WorkspaceId::Special(WorkspaceSpecialId)),
            address: "special:special".to_string(),
            display_name: "special:special".to_string(),
            type_: WorkspaceType::Special,
        }
    );
    assert_eq!(resolve("special:x").address, "special:x");
    assert!(!resolve("special:").valid());
    assert_eq!(resolve("name:mail").address, "mail");
    assert_eq!(resolve("name:mail").type_, WorkspaceType::Normal);
    assert!(!resolve("name:").valid());
    assert!(!resolve("name:5").valid());
    assert!(!resolve("").valid());
    assert_eq!(resolve("5"), numbered_target(5));
    assert!(!resolve("0").valid());
    assert!(!resolve("2147483648").valid());
    assert_eq!(resolve("2147483647"), numbered_target(2147483647));
    assert!(!resolve("r[1-3]").valid());
    assert!(!resolve("a]").valid());
    assert_eq!(resolve("amongus").address, "amongus");
    assert_eq!(
        resolve("amongus").id,
        Some(WorkspaceId::Special(WorkspaceSpecialId))
    );
    // relative selectors need a monitor
    assert!(!resolve("+1").valid());
    assert!(!resolve("r+1").valid());
    assert!(!resolve("m+1").valid());
    assert!(!resolve("next").valid());
    assert!(!resolve("prev").valid());
    assert!(!resolve("emptym").valid());
    // a plain empty lookup starts at 1
    assert_eq!(resolve("empty"), numbered_target(1));
}

#[test]
fn resolver_relative_to_the_active_workspace() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    focus_state().raw_monitor_focus(m.clone());
    let ws3 = create(3, &m);
    m.active_workspace.set(ws3.clone());

    assert_eq!(resolve("+1"), numbered_target(4));
    assert_eq!(resolve("-1"), numbered_target(2));
    assert_eq!(resolve("-10"), numbered_target(1));
    assert!(!resolve("+x").valid());
    assert!(!resolve("++1").valid());
    assert_eq!(resolve("next"), numbered_target(4));
    assert_eq!(resolve_on("+2", &m), numbered_target(5));

    // empty: the first workspace without windows, from the start or after the active one
    assert_eq!(resolve("empty"), numbered_target(1));
    assert_eq!(resolve("emptyn"), numbered_target(4));
    // existing workspaces without windows count as empty
    let _ws1 = create(1, &m);
    let _ws2 = create(2, &m);
    assert_eq!(resolve("empty"), numbered_target(1));
}

#[test]
fn resolver_monitor_relative_selectors() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(left.clone());
    let ws1 = create(1, &left);
    let ws2 = create(2, &right);
    let ws3 = create(3, &left);
    let code = state().create_named("code".to_string(), left.clone(), String::new(), true);
    left.active_workspace.set(ws1.clone());
    right.active_workspace.set(ws2.clone());

    // m: the workspaces of the monitor, named ones first, then by number
    assert!(state().find(&resolve("m+1")) == ws3);
    assert!(state().find(&resolve("m+2")) == code);
    assert!(state().find(&resolve("m-1")) == code);
    assert!(state().find(&resolve("m~1")) == code);
    assert!(state().find(&resolve("m~2")) == ws1);
    assert!(state().find(&resolve("m~9")) == ws3);
    // e: every monitor
    assert!(state().find(&resolve("e+1")) == ws2);
    assert!(state().find(&resolve("e~4")) == ws3);

    // r: numbers not taken by other monitors, after named ones
    // workspace 2 belongs to the other monitor, so r+1 from 1 skips it
    assert_eq!(resolve("r+1"), numbered_target(3));
    assert_eq!(resolve("r+2"), numbered_target(4));
    assert!(state().find(&resolve("r~1")) == code);
    assert_eq!(resolve("r~2"), numbered_target(1));
    assert_eq!(resolve("r~3"), numbered_target(3));
    assert!(state().find(&resolve("r-1")) == code);
}

#[test]
fn resolver_skips_workspaces_bound_to_other_monitors() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let _right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(left.clone());
    // the test monitors have no output, so the rule names the monitor by id
    // (a name in a config string only matches monitors with an output)
    workspace_rule_mgr().pin().add(rule("1", "1"));

    assert_eq!(resolve("empty"), numbered_target(1));
    assert_eq!(resolve("emptym"), numbered_target(2));
    workspace_rule_mgr().pin().clear();
}

// Placement

#[test]
fn placement_moves_an_inactive_workspace() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(left.clone());
    let active = create(1, &left);
    let moving = create(2, &left);
    left.active_workspace.set(active.clone());
    let moved = Rc::new(RefCell::new(Vec::new()));
    let mv = moved.clone();
    let _l = bus()
        .events
        .workspace
        .move_to_monitor
        .listen(move |(ws, m)| mv.borrow_mut().push((ws.addressable_name(), m.name.get())));
    let changed = Rc::new(Cell::new(0));
    let c = changed.clone();
    let _l2 = moving
        .events
        .monitor_changed
        .listen(move |_| c.set(c.get() + 1));

    placement_controller().move_workspace_to_monitor(&moving, &right, false, true, true);

    assert!(moving.monitor.get() == right);
    assert_eq!(changed.get(), 1);
    assert!(left.active_workspace.get() == active);
    assert_eq!(*moved.borrow(), vec![("2".to_string(), "DP-2".to_string())]);

    // moving to the monitor it is on does nothing
    placement_controller().move_workspace_to_monitor(&moving, &right, false, true, true);
    assert_eq!(changed.get(), 1);
    // nor does a null workspace or monitor
    placement_controller().move_workspace_to_monitor(&Sp::null(), &right, false, true, true);
    placement_controller().move_workspace_to_monitor(&moving, &Sp::null(), false, true, true);
    assert_eq!(moved.borrow().len(), 1);
}

#[test]
fn placement_moves_the_active_workspace_and_plugs_the_gap() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(left.clone());
    let active = create(1, &left);
    let right_ws = create(2, &right);
    left.active_workspace.set(active.clone());
    right.active_workspace.set(right_ws.clone());
    let active_changed = Rc::new(Cell::new(0));
    let a = active_changed.clone();
    let _l = active
        .events
        .active_changed
        .listen(move |_| a.set(a.get() + 1));
    // the old monitor's change_workspace (outputs) is what holds the new
    // workspace; the test holds the created ones instead
    let created: Rc<RefCell<Vec<WorkspaceSp>>> = Rc::new(RefCell::new(Vec::new()));
    let c = created.clone();
    let _l2 = bus()
        .events
        .workspace
        .created_early
        .listen(move |ws| c.borrow_mut().push(ws.lock()));

    placement_controller().move_workspace_to_monitor(&active, &right, true, true, true);

    // the old monitor got a new workspace (3: 1 and 2 exist)
    let gap = state().query().numbered(WorkspaceNumberedId::new(3)).run();
    assert!(gap.valid());
    assert!(gap.monitor.get() == left);
    // the moved workspace became the active one of the focused new monitor
    assert!(active.monitor.get() == right);
    assert!(right.active_workspace.get() == active);
    assert!(active.visible());
    assert!(!right_ws.visible());
    assert!(focus_state().monitor() == right);
    // twice: the old monitor's change of workspace to the gap emits it for the workspace it leaves, then
    // the move of the workspace to the monitor emits it for the newly active one (the placement controller; updated by outputs)
    assert_eq!(active_changed.get(), 2);
}

#[test]
fn placement_swaps_active_workspaces() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(left.clone());
    let a = create(1, &left);
    let b = create(2, &right);
    left.active_workspace.set(a.clone());
    right.active_workspace.set(b.clone());
    let active = Rc::new(RefCell::new(Vec::new()));
    let ac = active.clone();
    let _l = bus()
        .events
        .workspace
        .active
        .listen(move |ws| ac.borrow_mut().push(ws.addressable_name()));

    placement_controller().swap_active_workspaces(&left, &right);

    assert!(left.active_workspace.get() == b);
    assert!(right.active_workspace.get() == a);
    assert!(a.monitor.get() == right);
    assert!(b.monitor.get() == left);
    assert_eq!(*active.borrow(), vec!["2".to_string()]);
}

#[test]
fn placement_ensures_workspaces_on_assigned_monitors() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(left.clone());
    let ws = create(5, &left);
    // by id: the test monitors have no output (see above)
    workspace_rule_mgr().pin().add(rule("5", "1"));

    let calls = Rc::new(RefCell::new(Vec::new()));
    let c = calls.clone();
    placement_controller().ensure_workspaces_on_assigned_monitors(&move |w, m, no_warp| {
        c.borrow_mut()
            .push((w.addressable_name(), m.name.get(), no_warp));
    });

    assert_eq!(
        *calls.borrow(),
        vec![("5".to_string(), "DP-2".to_string(), true)]
    );
    assert!(
        ws.monitor.get() == left,
        "the callback moves, not the controller"
    );
    let _ = right;
    workspace_rule_mgr().pin().clear();
}

// The monitor state tracker

#[test]
fn monitor_state_assigns_and_reuses_ids() {
    let _f = Fixture::new();
    let new_mon = Rc::new(Cell::new(0));
    let n = new_mon.clone();
    let _l = bus()
        .events
        .monitor
        .new_mon
        .listen(move |_| n.set(n.get() + 1));

    let a = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let b = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    assert_eq!(a.id.get(), 0);
    assert_eq!(b.id.get(), 1);
    assert_eq!(new_mon.get(), 2);
    assert!(a.self_.get() == a);
    assert_eq!(monitor_state().all_monitors().len(), 2);
    assert_eq!(monitor_state().monitors().len(), 2);
    assert!(monitor_state().contains(&a));

    // a removed monitor's id goes back to its name
    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _l2 = bus()
        .events
        .monitor
        .destroy_mon
        .listen(move |_| d.set(d.get() + 1));
    monitor_state().remove(&a);
    assert_eq!(destroyed.get(), 1);
    assert!(!monitor_state().contains(&a));
    assert_eq!(monitor_state().monitors().len(), 1);
    let c = monitor("HDMI-A-1", Vector2D::new(0.0, 0.0));
    assert_eq!(c.id.get(), 0, "the smallest free id");
    let a2 = monitor("DP-1", Vector2D::new(0.0, 0.0));
    assert_eq!(a2.id.get(), 2, "DP-1's id 0 is taken by HDMI-A-1");

    monitor_state().remove(&c);
    let a3 = make_shared(Monitor::new(Sp::null()));
    a3.name.set("HDMI-A-1".to_string());
    monitor_state().add(a3.clone());
    assert_eq!(a3.id.get(), 0, "HDMI-A-1 gets its id back");

    // a disabled monitor is never in monitors()
    assert!(!monitor_state().monitors().contains(&a3));
}

#[test]
fn monitor_state_follows_the_monitor_events() {
    let _f = Fixture::new();
    let a = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let b = monitor("DP-2", Vector2D::new(1920.0, 0.0));

    bus().events.monitor.removed.emit(a.clone());
    assert_eq!(monitor_state().monitors(), vec![b.clone()]);
    assert_eq!(monitor_state().all_monitors().len(), 2);

    // adding twice keeps one entry
    bus().events.monitor.added.emit(b.clone());
    assert_eq!(monitor_state().monitors().len(), 1);

    // the layout change syncs: enabled, non-mirror real monitors
    a.mirror_of.set(b.downgrade());
    bus().events.monitor.layout_changed.emit(());
    assert_eq!(monitor_state().monitors(), vec![b.clone()]);
    a.mirror_of.reset();
    monitor_state().sync_active_monitors();
    assert_eq!(monitor_state().monitors(), vec![a.clone(), b.clone()]);

    monitor_state().finish();
    assert!(monitor_state().monitors().is_empty());
    assert!(monitor_state().all_monitors().is_empty());
}

#[test]
fn monitor_state_queries_its_monitors() {
    let _f = Fixture::new();
    let a = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let b = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    b.description.set("Acme Display 27".to_string());
    let disabled = make_shared(Monitor::new(Sp::null()));
    disabled.name.set("HDMI-A-1".to_string());
    monitor_state().add(disabled.clone());

    assert!(monitor_state().query().name("DP-2").run() == b);
    assert!(monitor_state().query().id(0).run() == a);
    assert!(monitor_state().query().description("Acme").run() == b);
    assert!(
        monitor_state()
            .query()
            .vec(Vector2D::new(2000.0, 10.0))
            .run()
            == b
    );
    assert!(
        monitor_state()
            .query()
            .vec(Vector2D::new(-50.0, 10.0))
            .run()
            == a
    );
    assert!(
        monitor_state()
            .query()
            .relative_to(a.clone())
            .config_string("r")
            .run()
            == b
    );
    assert!(
        monitor_state()
            .query()
            .relative_to(a.clone())
            .in_direction(hyperwm_compositor::helpers::math::direction::Direction::Right)
            .run()
            == b
    );
    assert!(monitor_state().query().selector("DP-1").run() == a);
    assert!(!monitor_state().query().name("HDMI-A-1").run().valid());
    assert!(
        monitor_state()
            .query()
            .name("HDMI-A-1")
            .include_disabled(true)
            .run()
            == disabled
    );
    assert!(
        monitor_state()
            .query()
            .relative_to(a)
            .config_string("current")
            .run()
            .valid()
    );
}

#[test]
fn monitor_layout_controller_reports_points_and_areas() {
    let _f = Fixture::new();
    let a = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let _b = monitor("DP-2", Vector2D::new(1920.0, 0.0));

    let controller = monitor_layout_controller();
    assert!(controller.is_point_on_any_monitor(&Vector2D::new(10.0, 10.0)));
    assert!(controller.is_point_on_any_monitor(&Vector2D::new(3000.0, 10.0)));
    assert!(!controller.is_point_on_any_monitor(&Vector2D::new(4000.0, 10.0)));
    assert!(!controller.is_point_on_reserved_area(&Vector2D::new(100.0, 100.0), a.clone()));
    assert!(!controller.is_point_on_reserved_area(&Vector2D::new(100.0, 100.0), Sp::null()));
    assert!(!controller.is_vrr_active_on_any_monitor());
    a.vrr_active.set(true);
    assert!(controller.is_vrr_active_on_any_monitor());
    // two monitors: no unified X11 work area
    assert!(controller.calculate_unified_x11_work_area().is_none());
    monitor_state().remove(&a);
    let box_ = controller.calculate_unified_x11_work_area().unwrap();
    assert_eq!(
        box_.x, -1.0,
        "logical box minus reserved, translated by -position, then by the XWayland position"
    );
}

// The lifecycle adapter

#[test]
fn lifecycle_adapter_creates_and_activates_a_default_workspace() {
    let _f = Fixture::new();
    let m = monitor("DP-1", Vector2D::new(0.0, 0.0));
    // the monitor's change_workspace (outputs) is what holds an activated
    // workspace; the test holds the created ones instead
    let created: Rc<RefCell<Vec<WorkspaceSp>>> = Rc::new(RefCell::new(Vec::new()));
    let c = created.clone();
    let _l = bus()
        .events
        .workspace
        .created_early
        .listen(move |ws| c.borrow_mut().push(ws.lock()));

    monitor_connected(m.clone());

    let ws = state().query().numbered(WorkspaceNumberedId::new(1)).run();
    assert!(ws.valid());
    assert!(ws.monitor.get() == m);
    assert!(ws.visible());

    // a second monitor gets the next free number
    let n = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    monitor_connected(n.clone());
    let ws2 = state().query().numbered(WorkspaceNumberedId::new(2)).run();
    assert!(ws2.valid());
    assert!(ws2.monitor.get() == n);

    // a null monitor does nothing
    monitor_connected(Sp::null());
    monitor_disconnected(Sp::null());
}

#[test]
fn lifecycle_adapter_moves_workspaces_off_a_disconnected_monitor() {
    let _f = Fixture::new();
    let left = monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = monitor("DP-2", Vector2D::new(1920.0, 0.0));
    focus_state().raw_monitor_focus(right.clone());
    let ws1 = create(1, &left);
    let ws2 = create(2, &right);
    left.active_workspace.set(ws1.clone());
    right.active_workspace.set(ws2.clone());

    bus().events.monitor.removed.emit(left.clone());
    monitor_disconnected(left.clone());

    assert!(ws1.monitor.get() == right);

    // when it comes back, its workspace returns
    bus().events.monitor.added.emit(left.clone());
    monitor_connected(left.clone());
    assert!(ws1.monitor.get() == left);
}

// The fallback state keeper

#[test]
fn fallback_state_marks_the_fallback_monitor() {
    let _f = Fixture::new();
    let keeper = fallback_state();
    assert!(!keeper.fallback_output().valid());

    let fallback = make_shared(Monitor::new(Sp::null()));
    fallback.name.set(FALLBACK_OUTPUT_NAME.to_string());
    monitor_state().add(fallback.clone());

    assert!(keeper.fallback_output() == fallback);
    assert!(fallback.is_unsafe_fallback.get());

    // other monitors are not the fallback
    let real = monitor("DP-1", Vector2D::new(0.0, 0.0));
    assert!(!real.is_unsafe_fallback.get());
    assert!(keeper.fallback_output() == fallback);
}
