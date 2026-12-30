// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/desktop/rule on real windows and workspaces: window
// rules matching a window's properties, the static and dynamic effects a
// window's rule applicator reads (the initial read of the static rules and the
// recheck), and the workspace match engine on workspaces. The expected values
// come from the rule modules.
//
// Windows are created with a fake window backend (no client, no surface);
// the exec rule test starts a child process it owns (by PID) to give the
// window an environment.

use std::process::{Child, Command, Stdio};

use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::desktop_types::{WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::rule::engine::rule_engine;
use hyperwm_compositor::desktop::rule::match_engine::match_engine::IMatchEngine;
use hyperwm_compositor::desktop::rule::match_engine::workspace_match_engine::WorkspaceMatchEngine;
use hyperwm_compositor::desktop::rule::rule::*;
use hyperwm_compositor::desktop::rule::window_rule::window_rule::WindowRule;
use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::*;
use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
use hyperwm_compositor::desktop::view::window::window::{Window, WindowState};
use hyperwm_compositor::desktop::view::window::window_backend::*;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_compositor::workspace::special_workspace::SpecialWorkspace;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared, make_unique};
use hyperwm_utils::upcast;

/// A window backend without a client: its metadata, traits, type and PID
/// are what the test sets.
struct FakeBackend {
    base: WindowBackendBase,
    type_: BackendType,
    pid: i32,
    metadata: Mut<BackendMetadata>,
    traits: Mut<BackendTraits>,
}

impl Object for FakeBackend {}
hyperwm_utils::impl_castable!(FakeBackend: dyn IWindowBackend);

impl IWindowBackend for FakeBackend {
    fn window_backend_base(&self) -> &WindowBackendBase {
        &self.base
    }
    fn valid(&self) -> bool {
        true
    }
    fn is_mapped(&self) -> bool {
        false
    }
    fn type_(&self) -> BackendType {
        self.type_
    }
    fn pid(&self) -> i32 {
        self.pid
    }
    fn surface(&self) -> Sp<WlSurfaceResource> {
        Sp::null()
    }
    fn parent(&self) -> WindowSp {
        Sp::null()
    }
    fn client_id(&self) -> BackendClientId {
        BackendClientId::default()
    }
    fn initial_commit(&self) -> bool {
        false
    }
    fn geometry(&self) -> ClientGeometry {
        ClientGeometry::default()
    }
    fn geometry_hints(&self, _state: BackendState) -> GeometryHints {
        GeometryHints::default()
    }
    fn metadata(&self) -> BackendMetadata {
        self.metadata.get()
    }
    fn traits(&self) -> BackendTraits {
        self.traits.get()
    }
    fn surface_scale(&self) -> f64 {
        1.0
    }
    fn reported_size(&self) -> Vector2D {
        Vector2D::default()
    }
    fn client_to_logical(&self, box_: &CBox, _preferred_monitor: MonitorSp) -> CBox {
        *box_
    }
    fn logical_to_client(&self, box_: &CBox, _preferred_monitor: MonitorSp) -> CBox {
        *box_
    }
    fn surface_local_to_buffer(&self, local: Vector2D) -> Vector2D {
        local
    }
    fn buffer_to_surface_local(&self, buffer: Vector2D) -> Vector2D {
        buffer
    }
    fn configure(&self, _logical_box: &CBox, _preferred_monitor: MonitorSp, _force: bool) {}
    fn acknowledge_configure(&self, _client_box: &CBox) {}
    fn set_active(&self, _active: bool) {}
    fn set_fullscreen(&self, _fullscreen: bool) {}
    fn set_maximized(&self, _maximized: bool) {}
    fn set_resizing(&self, _resizing: bool) {}
    fn set_suspended(&self, _suspended: bool) -> bool {
        false
    }
    fn set_minimized(&self, _minimized: bool) {}
    fn restack_to_top(&self) {}
    fn close(&self) {}
    fn ping(&self) {}
    fn attach(&self, _window: hyperwm_compositor::desktop::desktop_types::WindowWp) {}
}

struct Fake {
    window: WindowSp,
}

impl Fake {
    fn new(type_: BackendType, pid: i32, metadata: BackendMetadata, traits: BackendTraits) -> Fake {
        let backend = make_unique(FakeBackend {
            base: WindowBackendBase::new(),
            type_,
            pid,
            metadata: Mut::new(metadata.clone()),
            traits: Mut::new(traits),
        });
        let window = Window::create(upcast!(backend, dyn IWindowBackend));
        assert!(window.valid());
        // the backend reports its metadata as a client would
        window.backend().events().metadata_changed.emit(metadata);
        Fake { window }
    }

    fn wayland(title: &str, app_id: &str) -> Fake {
        Fake::new(
            BackendType::Wayland,
            0,
            BackendMetadata {
                title: title.into(),
                app_id: app_id.into(),
                ..Default::default()
            },
            BackendTraits::default(),
        )
    }
}

fn rule(matches: &[(RuleProperty, &str)]) -> Sp<WindowRule> {
    let r = make_shared(WindowRule::new(""));
    for (p, s) in matches {
        r.register_match(*p, s);
    }
    r
}

fn register(r: &Sp<WindowRule>) {
    rule_engine().register_rule(upcast!(r.clone(), dyn IRule));
}

#[test]
fn class_and_title_match_the_metadata() {
    let w = Fake::wayland("Mozilla Firefox", "firefox").window;
    assert_eq!(w.metadata().title(), "Mozilla Firefox");
    assert!(rule(&[(RULE_PROP_CLASS, "firefox")]).matches(&w, false));
    assert!(
        rule(&[(RULE_PROP_CLASS, "fire.*"), (RULE_PROP_TITLE, ".*Firefox")]).matches(&w, false)
    );
    // every match must pass
    assert!(
        !rule(&[(RULE_PROP_CLASS, "firefox"), (RULE_PROP_TITLE, "Chromium")]).matches(&w, false)
    );
    assert!(!rule(&[(RULE_PROP_CLASS, "kitty")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_CLASS, "negative:kitty")]).matches(&w, false));
    // a rule without matches, or a disabled one, matches nothing
    assert!(!rule(&[]).matches(&w, false));
    let disabled = rule(&[(RULE_PROP_CLASS, "firefox")]);
    disabled.set_enabled(false);
    assert!(!disabled.matches(&w, false));
}

#[test]
fn backend_traits_type_and_tag_match() {
    let w = Fake::new(
        BackendType::X11,
        0,
        BackendMetadata {
            title: "dialog".into(),
            app_id: "app".into(),
            tag: Some("settings".into()),
            ..Default::default()
        },
        BackendTraits {
            modal: true,
            ..Default::default()
        },
    )
    .window;
    assert!(rule(&[(RULE_PROP_XWAYLAND, "1")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_MODAL, "true")]).matches(&w, false));
    assert!(!rule(&[(RULE_PROP_MODAL, "false")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_XDG_TAG, "sett.*")]).matches(&w, false));

    let plain = Fake::wayland("t", "a").window;
    assert!(rule(&[(RULE_PROP_XWAYLAND, "0")]).matches(&plain, false));
    // a window without an xdg tag never matches a tag rule, not even a negative one
    assert!(!rule(&[(RULE_PROP_XDG_TAG, "negative:x")]).matches(&plain, false));
}

#[test]
fn state_and_tags_match() {
    let w = Fake::wayland("t", "a").window;
    assert!(rule(&[(RULE_PROP_PINNED, "0")]).matches(&w, false));
    w.state.set(w.state.get() | WindowState::PINNED);
    assert!(rule(&[(RULE_PROP_PINNED, "1")]).matches(&w, false));

    assert!(!rule(&[(RULE_PROP_TAG, "work")]).matches(&w, false));
    w.rule_applicator
        .tag_keeper
        .borrow_mut()
        .apply_tag("work", false);
    assert!(rule(&[(RULE_PROP_TAG, "work")]).matches(&w, false));
    assert!(!rule(&[(RULE_PROP_TAG, "negative:work")]).matches(&w, false));

    // no group, not fullscreen, not focused, a tiled window
    assert!(rule(&[(RULE_PROP_GROUP, "0")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_FULLSCREEN, "0")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_FULLSCREENSTATE_INTERNAL, "0")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_FULLSCREENSTATE_CLIENT, "0")]).matches(&w, false));
    assert!(!rule(&[(RULE_PROP_FULLSCREENSTATE_CLIENT, "2")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_FOCUS, "0")]).matches(&w, false));
    // the content type matches as a number and as a name
    assert!(rule(&[(RULE_PROP_CONTENT, "0")]).matches(&w, false));
    assert!(rule(&[(RULE_PROP_CONTENT, "none")]).matches(&w, false));
    assert!(!rule(&[(RULE_PROP_CONTENT, "game")]).matches(&w, false));
    // a window on no workspace never matches a workspace rule
    assert!(!rule(&[(RULE_PROP_ON_WORKSPACE, "1")]).matches(&w, false));
}

/// A child of this test with a given environment, ended by its PID.
struct ChildProcess(Child);

impl ChildProcess {
    fn start(token: Option<&str>) -> ChildProcess {
        let mut cmd = Command::new("sleep");
        cmd.arg("30")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        if let Some(t) = token {
            cmd.env("HYPERWM_EXEC_RULE_TOKEN", t);
        }
        ChildProcess(cmd.spawn().expect("sleep"))
    }

    fn pid(&self) -> i32 {
        self.0.id() as i32
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn exec_tokens_match_the_environment_or_the_pid() {
    let with_token = ChildProcess::start(Some("0123abcd"));
    let w = Fake::new(
        BackendType::Wayland,
        with_token.pid(),
        BackendMetadata::default(),
        BackendTraits::default(),
    )
    .window;
    let r = rule(&[(RULE_PROP_EXEC_TOKEN, "0123abcd")]);
    assert!(r.matches(&w, true));
    assert!(!rule(&[(RULE_PROP_EXEC_TOKEN, "ffff")]).matches(&w, true));
    // without the environment lookup the token is not checked
    assert!(rule(&[(RULE_PROP_EXEC_TOKEN, "ffff")]).matches(&w, false));
    // the token in the environment wins over the PID
    let by_pid = rule(&[
        (RULE_PROP_EXEC_TOKEN, "ffff"),
        (RULE_PROP_EXEC_PID, &with_token.pid().to_string()),
    ]);
    assert!(!by_pid.matches(&w, true));

    // without a token, the PID decides
    let without = ChildProcess::start(None);
    let w = Fake::new(
        BackendType::Wayland,
        without.pid(),
        BackendMetadata::default(),
        BackendTraits::default(),
    )
    .window;
    let by_pid = rule(&[
        (RULE_PROP_EXEC_TOKEN, "ffff"),
        (RULE_PROP_EXEC_PID, &without.pid().to_string()),
    ]);
    assert!(by_pid.matches(&w, true));
    assert!(!rule(&[(RULE_PROP_EXEC_TOKEN, "ffff"), (RULE_PROP_EXEC_PID, "1")]).matches(&w, true));
    assert!(!rule(&[(RULE_PROP_EXEC_TOKEN, "ffff")]).matches(&w, true));
}

#[test]
fn static_rules_are_read_from_the_matching_rules() {
    let w = Fake::wayland("Picture-in-Picture", "firefox").window;

    let pip = rule(&[(RULE_PROP_TITLE, "Picture-in-Picture")]);
    pip.add_effect(WINDOW_RULE_EFFECT_FLOAT, "1").unwrap();
    pip.add_effect(WINDOW_RULE_EFFECT_SIZE, "640 360").unwrap();
    pip.add_effect(WINDOW_RULE_EFFECT_PIN, "1").unwrap();
    pip.add_effect(WINDOW_RULE_EFFECT_NO_ANIM, "1").unwrap();
    register(&pip);

    let other = rule(&[(RULE_PROP_CLASS, "kitty")]);
    other.add_effect(WINDOW_RULE_EFFECT_WORKSPACE, "9").unwrap();
    register(&other);

    // a later matching rule overrides an earlier one's static props
    let later = rule(&[(RULE_PROP_CLASS, "firefox")]);
    later.add_effect(WINDOW_RULE_EFFECT_TILE, "1").unwrap();
    later.add_effect(WINDOW_RULE_EFFECT_TAG, "browser").unwrap();
    register(&later);

    let ra = &w.rule_applicator;
    // no content rule: the content prop is always rechecked
    assert!(ra.read_static_rules(false));
    let s = ra.static_.get();
    assert_eq!(s.floating, Some(false));
    assert_eq!(s.size.as_ref().unwrap().to_string(), "640 360");
    assert_eq!(s.pin, Some(true));
    assert_eq!(s.workspace, "");
    // the dynamic effects of the matching rules apply too
    assert!(ra.no_anim().borrow().value());
    assert_eq!(
        ra.no_anim().borrow().get_priority(),
        OverridePriority::WindowRule
    );
    assert!(ra.tag_keeper.borrow().is_tagged("browser", false));

    // a recheck applies the static effects of the rules of the rechecked props
    let tagged = rule(&[(RULE_PROP_TAG, "browser")]);
    tagged
        .add_effect(WINDOW_RULE_EFFECT_MONITOR, "DP-2")
        .unwrap();
    register(&tagged);
    ra.recheck_static_rules();
    assert_eq!(ra.static_.borrow().monitor, "DP-2");

    // reading again starts from empty static props
    rule_engine().unregister_rule(&upcast!(tagged, dyn IRule));
    ra.read_static_rules(false);
    assert_eq!(ra.static_.borrow().monitor, "");
}

#[test]
fn exec_rules_apply_once_and_leave_the_engine() {
    let w = Fake::wayland("t", "a").window;
    let exec = WindowRule::build_from_exec_string("workspace 4 silent;float".into()).unwrap();
    // a rule that matches every window, as an exec rule of this window
    exec.register_match(RULE_PROP_CLASS, ".*");
    exec.mark_as_exec_rule("tok", 0, false);
    register(&exec);

    let ra = &w.rule_applicator;
    // a pre-read keeps the exec rule registered
    ra.read_static_rules(true);
    assert_eq!(ra.static_.borrow().workspace, "4 silent");
    assert_eq!(rule_engine().rules().len(), 1);
    // the real read takes it out of the engine
    ra.read_static_rules(false);
    assert_eq!(ra.static_.borrow().floating, Some(true));
    assert!(rule_engine().rules().is_empty());
    // a recheck still applies it
    ra.static_.borrow_mut().workspace.clear();
    ra.recheck_static_rules();
    assert_eq!(ra.static_.borrow().workspace, "4 silent");
}

#[test]
fn an_unmapped_window_ignores_property_changes() {
    let w = Fake::wayland("t", "a").window;
    let r = rule(&[(RULE_PROP_TITLE, "t")]);
    r.add_effect(WINDOW_RULE_EFFECT_NO_BLUR, "1").unwrap();
    register(&r);
    w.rule_applicator.properties_changed(RULE_PROP_ALL);
    assert!(!w.rule_applicator.no_blur().borrow().has_value());
    rule_engine().update_all_rules();
    assert!(!w.rule_applicator.no_blur().borrow().has_value());
}

/// Serves every option's default (added by layout-core-tiled: a workspace's
/// layout space reads the gaps and the layout when it is created, as
/// the space's work area check and the workspace algorithm matcher do).
fn serve_option_defaults() {
    use hyperwm_compositor::config::config_value::{
        ConfigSlotRef, flush_caches, set_populate_hook,
    };
    use hyperwm_compositor::config::typed_values::from_generic_value;
    use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
    let mut slots: std::collections::HashMap<String, ConfigSlotRef> =
        std::collections::HashMap::new();
    for v in all_config_values() {
        slots.insert(v.name().to_string(), from_generic_value(&v).slot());
    }
    set_populate_hook(Some(std::rc::Rc::new(move |name: &str| {
        slots.get(name).cloned()
    })));
    flush_caches();
}

fn workspaces() -> (MonitorSp, WorkspaceSp, WorkspaceSp, WorkspaceSp) {
    serve_option_defaults();
    let monitor = make_shared(Monitor::new(Sp::null()));
    monitor.size.set(Vector2D::new(1920.0, 1080.0));
    let numbered = RegularWorkspace::create(
        WorkspaceNumberedId::new(3),
        monitor.clone(),
        "3".to_string(),
        true,
    );
    let named = RegularWorkspace::create_named(monitor.clone(), "code".into(), "code".into(), true);
    let special = SpecialWorkspace::create(monitor.clone(), "special:term".to_string(), true);
    (monitor, numbered, named, special)
}

#[test]
fn workspace_engine_matches_static_selectors() {
    let (_monitor, numbered, named, special) = workspaces();
    assert!(WorkspaceMatchEngine::new("3").match_workspace(&numbered));
    assert!(!WorkspaceMatchEngine::new("4").match_workspace(&numbered));
    assert!(!WorkspaceMatchEngine::new("name:3").match_workspace(&numbered));
    assert!(WorkspaceMatchEngine::new("name:code").match_workspace(&named));
    assert!(WorkspaceMatchEngine::new("special:term").match_workspace(&special));
    assert!(!WorkspaceMatchEngine::new("special:term").match_workspace(&numbered));
    assert!(!WorkspaceMatchEngine::new("3").match_workspace(&WorkspaceSp::null()));

    // a window rule matches the window's workspace
    let w = Fake::wayland("t", "a").window;
    w.workspace.set(named.clone());
    assert!(rule(&[(RULE_PROP_ON_WORKSPACE, "name:code")]).matches(&w, false));
    assert!(!rule(&[(RULE_PROP_ON_WORKSPACE, "3")]).matches(&w, false));
}
