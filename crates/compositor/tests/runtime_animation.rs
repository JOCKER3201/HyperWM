// HyperWM tests of src/animation:
// the animation manager (ticks over float, vector and colour variables, the
// bezier curves it owns, the style validation) and the workspace animation
// controller on regular and special workspaces (created without windows, layer
// surfaces or fullscreen state).
// Expected values are worked out from the animation manager's and the workspace
// animation controller's rules.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_compositor::animation::animation_manager::mgr;
use hyperwm_compositor::animation::workspace_animation_controller::{
    AnimationType, override_fullscreen_fade_amount, set_fullscreen_fade_animation,
    set_fullscreen_floating_fade, start_animation,
};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::animation::animation_tree::animation_tree;
use hyperwm_compositor::helpers::animated_variable::{
    AVarDamagePolicy, AnimVarUp, AnimatedVariable,
};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_compositor::workspace::special_workspace::SpecialWorkspace;
use hyperwm_compositor::workspace::workspace::Workspace;
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_graphics::color::Color;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Sp, Up, make_shared, make_shared_cyclic};
use hyperwm_wayland_server::Display;

/// Serves the options the animation code reads.
fn install_options(
    animations_enabled: i64,
    gaps_workspaces: i64,
) -> HashMap<&'static str, ConfigSlotRef> {
    let slots: HashMap<&'static str, ConfigSlotRef> = HashMap::from([
        (
            "animations:enabled",
            ConfigSlot::shared(ConfigData::Int(animations_enabled), false),
        ),
        (
            "general:gaps_workspaces",
            ConfigSlot::shared(ConfigData::Int(gaps_workspaces), false),
        ),
        // the options the monitor's constructor reads (added by outputs)
        (
            "render:cm_sdr_eotf",
            ConfigSlot::shared(ConfigData::String("default".to_string()), false),
        ),
        (
            "cursor:zoom_factor",
            ConfigSlot::shared(ConfigData::Float(1.0), false),
        ),
        // the options a workspace's layout space and algorithm read when the
        // workspace is created (added by layout-core-tiled; defaults of
        // the option table)
        (
            "general:gaps_out",
            ConfigSlot::shared(
                ConfigData::CssGap(
                    hyperwm_config::shared::complex::complex_data_types::CssGapData {
                        top: 20,
                        right: 20,
                        bottom: 20,
                        left: 20,
                    },
                ),
                false,
            ),
        ),
        (
            "general:float_gaps",
            ConfigSlot::shared(
                ConfigData::CssGap(
                    hyperwm_config::shared::complex::complex_data_types::CssGapData {
                        top: 0,
                        right: 0,
                        bottom: 0,
                        left: 0,
                    },
                ),
                false,
            ),
        ),
        (
            "general:layout",
            ConfigSlot::shared(ConfigData::String("dwindle".to_string()), false),
        ),
    ]);
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

/// A fast animation config for the root of the tree: `speed` in deciseconds.
fn speed_up(speed: f32, bezier: &str, style: &str) {
    animation_tree()
        .pin()
        .set_config_for_node("global", true, speed, bezier, style);
}

fn float_var(initial: f32) -> Mut<AnimVarUp<f32>> {
    let pav: Mut<AnimVarUp<f32>> = Mut::new(Up::null());
    mgr().pin().create_animation(
        &initial,
        &pav,
        animation_tree()
            .pin()
            .get_animation_property_config("global"),
        AVarDamagePolicy::None,
    );
    pav
}

/// Ticks until `done` or two seconds passed.
fn tick_until(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !done() && start.elapsed() < Duration::from_secs(2) {
        mgr().pin().tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    done()
}

// the manager

#[test]
fn animation_manager_is_made_on_first_use_with_its_curves() {
    let m = mgr().pin();
    assert!(m.bezier_exists("default"));
    // the constructor adds "linear" from (0,0) to (1,1)
    assert!(m.bezier_exists("linear"));
    let points = m.get_bezier("linear").get_control_points();
    assert_eq!(points.len(), 4);
    assert_eq!(points[0], Vector2D::new(0.0, 0.0));
    assert_eq!(points[3], Vector2D::new(1.0, 1.0));
    // linear really is linear
    let linear = m.get_bezier("linear");
    for x in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        assert!((linear.get_y_for_point(x) - x).abs() < 1e-3, "x = {x}");
    }
    assert!(!m.bezier_exists("nope"));
    assert!(m.spring_exists("default"));

    drop(m);
    // resetting leaves the slot empty: the static is not made again
    mgr().reset();
    assert!(!mgr().valid());
}

#[test]
fn animation_manager_arms_its_timer_on_the_event_loop_manager() {
    let display = Display::create().unwrap();
    let event_loop = display.get_event_loop();
    G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));

    let timer = mgr().pin().animation_timer.get();
    assert!(timer.valid());
    // 500 microseconds
    assert!(timer.armed());
    assert!(timer.left_us() <= 500.0);

    G_EVENT_LOOP_MANAGER.reset();
}

#[test]
fn animation_manager_works_without_an_event_loop_manager() {
    // "null in --verify-config mode"
    assert!(!G_EVENT_LOOP_MANAGER.valid());
    let m = mgr().pin();
    assert!(m.animation_timer.valid());
    drop(m);

    // schedule_tick does nothing then, and does not stay "scheduled"
    use hyperwm_utils::animation::IAnimationManager;
    mgr().pin().schedule_tick();
    mgr().pin().schedule_tick();
}

#[test]
fn animation_manager_schedule_tick_arms_the_timer_for_one_millisecond_once() {
    use hyperwm_utils::animation::IAnimationManager;

    let display = Display::create().unwrap();
    let event_loop = display.get_event_loop();
    G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));

    let timer = mgr().pin().animation_timer.get();
    timer.update_timeout(None);
    assert!(!timer.armed());

    mgr().pin().schedule_tick();
    assert!(timer.armed());
    let left = timer.left_us();
    assert!(left > 0.0 && left <= 1000.0, "{left}");

    // a second call while scheduled does not re-arm
    timer.update_timeout(None);
    mgr().pin().schedule_tick();
    assert!(!timer.armed());

    // on_ticked allows the next one
    mgr().pin().on_ticked();
    mgr().pin().schedule_tick();
    assert!(timer.armed());

    // request_tick schedules too
    timer.update_timeout(None);
    mgr().pin().on_ticked();
    mgr().pin().request_tick();
    assert!(timer.armed());

    // reset_tick_state clears `scheduled`
    timer.update_timeout(None);
    mgr().pin().reset_tick_state();
    mgr().pin().schedule_tick();
    assert!(timer.armed());

    G_EVENT_LOOP_MANAGER.reset();
}

#[test]
fn animation_manager_frame_tick_without_work_returns_before_touching_the_session() {
    // nothing animates and no tick was requested: frame_tick returns right
    // after the tick handler (`G_COMPOSITOR` is not needed, and is not set here)
    mgr().pin().frame_tick();
    assert!(!mgr().pin().should_tick_for_next());
}

// ticks

#[test]
fn animation_manager_tick_without_variables_only_records_the_time() {
    let _slots = install_options(1, 0);
    mgr().pin().tick();
    let first = mgr().pin().last_tick_time_ms.get();
    assert!(first >= 0.0);
    std::thread::sleep(Duration::from_millis(20));
    mgr().pin().tick();
    let second = mgr().pin().last_tick_time_ms.get();
    // `last_tick_time_ms`: milliseconds since the previous tick
    assert!((20.0..2000.0).contains(&second), "{second}");

    set_populate_hook(None);
    flush_caches();
}

#[test]
fn animation_manager_animates_a_float_to_its_goal() {
    let _slots = install_options(1, 0);
    // 100 ms on a linear curve
    speed_up(1.0, "linear", "");

    let pav = float_var(0.0);
    assert_eq!(pav.pin().value(), 0.0);
    assert!(!mgr().pin().should_tick_for_next());

    pav.pin().assign(10.0);
    assert_eq!(pav.pin().goal(), 10.0);
    assert_eq!(pav.pin().begun(), 0.0);
    // connecting the variable makes the manager tick for the next frame
    assert!(mgr().pin().should_tick_for_next());

    // on its way: strictly between begun and goal at some tick, never outside
    let mut seen_between = false;
    let mut last = 0.0f32;
    let finished = tick_until(|| {
        let v = pav.pin().value();
        assert!((0.0..=10.0).contains(&v), "value {v} left the range");
        assert!(
            v >= last - 1e-4,
            "linear animation went backwards: {last} -> {v}"
        );
        last = v;
        if v > 0.0 && v < 10.0 {
            seen_between = true;
        }
        v == 10.0
    });
    assert!(
        finished,
        "the animation did not finish: {}",
        pav.pin().value()
    );
    assert!(seen_between);

    // done: the manager drops it from the active list on the tick that finished it
    mgr().pin().tick();
    assert!(!mgr().pin().should_tick_for_next());

    set_populate_hook(None);
    flush_caches();
}

#[test]
fn animation_manager_animates_a_vector() {
    let _slots = install_options(1, 0);
    speed_up(1.0, "linear", "");

    let pav: Mut<AnimVarUp<Vector2D>> = Mut::new(Up::null());
    mgr().pin().create_animation(
        &Vector2D::new(0.0, 100.0),
        &pav,
        animation_tree()
            .pin()
            .get_animation_property_config("global"),
        AVarDamagePolicy::None,
    );
    pav.pin().assign(Vector2D::new(50.0, 0.0));

    let finished = tick_until(|| {
        let v = pav.pin().value();
        // both coordinates move on the same line, at the same fraction: y == 100 - 2x
        assert!((v.y - (100.0 - 2.0 * v.x)).abs() < 1e-3, "{v:?}");
        v == Vector2D::new(50.0, 0.0)
    });
    assert!(finished);

    set_populate_hook(None);
    flush_caches();
}

#[test]
fn animation_manager_jumps_to_the_goal_when_animations_are_disabled() {
    let slots = install_options(0, 0);
    speed_up(50.0, "default", ""); // five seconds, were it animated

    let pav = float_var(1.0);
    pav.pin().assign(3.0);
    mgr().pin().tick();
    assert_eq!(pav.pin().value(), 3.0);

    // enabled again: a new animation runs for real
    slots["animations:enabled"].set_data(ConfigData::Int(1));
    pav.pin().assign(4.0);
    mgr().pin().tick();
    let v = pav.pin().value();
    assert!((3.0..4.0).contains(&v), "{v}");

    set_populate_hook(None);
    flush_caches();
}

#[test]
fn animation_manager_warps_a_variable_whose_own_animation_is_disabled() {
    let _slots = install_options(1, 0);
    // `enabled` false on the config: a disabled animation warps
    animation_tree()
        .pin()
        .set_config_for_node("global", false, 50.0, "default", "");

    let pav = float_var(1.0);
    pav.pin().assign(9.0);
    mgr().pin().tick();
    assert_eq!(pav.pin().value(), 9.0);

    set_populate_hook(None);
    flush_caches();
}

#[test]
fn animation_manager_lerps_colours_in_oklab() {
    let _slots = install_options(1, 0);
    speed_up(3.0, "linear", ""); // 300 ms

    let from = ColorRgba::new(1.0, 0.0, 0.0, 1.0);
    let to = ColorRgba::new(0.0, 0.0, 1.0, 0.25);

    let pav: Mut<AnimVarUp<ColorRgba>> = Mut::new(Up::null());
    mgr().pin().create_animation(
        &from,
        &pav,
        animation_tree()
            .pin()
            .get_animation_property_config("global"),
        AVarDamagePolicy::None,
    );
    pav.pin().assign(to);

    let lab_from = Color::from_rgb(&from.as_rgb()).as_oklab();
    let lab_to = Color::from_rgb(&to.as_rgb()).as_oklab();

    let mut checked = 0;
    let finished = tick_until(|| {
        let v = pav.pin().value();
        if v == to {
            return true;
        }
        if v != from {
            // `value` lies on the straight line in OkLab: the same fraction on all three
            // axes, and on alpha
            let lab = Color::from_rgb(&v.as_rgb()).as_oklab();
            let t = (lab.l - lab_from.l) / (lab_to.l - lab_from.l);
            assert!((-0.01..=1.01).contains(&t), "t = {t}");
            assert!(
                (lab.a - (lab_from.a + t * (lab_to.a - lab_from.a))).abs() < 2e-3,
                "a"
            );
            assert!(
                (lab.b - (lab_from.b + t * (lab_to.b - lab_from.b))).abs() < 2e-3,
                "b"
            );
            let alpha_t = (1.0 - v.a) / (1.0 - 0.25);
            assert!((alpha_t - t).abs() < 2e-3, "alpha {} vs t {t}", v.a);
            checked += 1;
        }
        false
    });
    assert!(finished);
    assert!(checked > 0, "no intermediate colour was seen");

    set_populate_hook(None);
    flush_caches();
}

#[test]
fn animation_manager_create_animation_sets_type_config_and_policy() {
    let pav = float_var(2.5);
    let av = pav.pin();
    assert_eq!(av.value(), 2.5);
    assert_eq!(av.goal(), 2.5);
    assert_eq!(av.type_.get(), 0); // AVARTYPE_FLOAT
    assert_eq!(av.context.borrow().e_damage_policy, AVarDamagePolicy::None);
    assert!(av.get_config().valid());

    let pav_entire: Mut<AnimVarUp<f32>> = Mut::new(Up::null());
    mgr().pin().create_animation(
        &1.0f32,
        &pav_entire,
        animation_tree()
            .pin()
            .get_animation_property_config("global"),
        AVarDamagePolicy::Entire,
    );
    assert_eq!(
        pav_entire.pin().context.borrow().e_damage_policy,
        AVarDamagePolicy::Entire
    );

    let pav_vec: Mut<AnimVarUp<Vector2D>> = Mut::new(Up::null());
    mgr().pin().create_animation(
        &Vector2D::new(1.0, 2.0),
        &pav_vec,
        animation_tree()
            .pin()
            .get_animation_property_config("global"),
        AVarDamagePolicy::Decoration,
    );
    assert_eq!(pav_vec.pin().type_.get(), 1); // AVARTYPE_VECTOR
    assert_eq!(
        pav_vec.pin().context.borrow().e_damage_policy,
        AVarDamagePolicy::Decoration
    );

    let pav_col: Mut<AnimVarUp<ColorRgba>> = Mut::new(Up::null());
    mgr().pin().create_animation(
        &ColorRgba::new(1.0, 1.0, 1.0, 1.0),
        &pav_col,
        animation_tree()
            .pin()
            .get_animation_property_config("global"),
        AVarDamagePolicy::None,
    );
    assert_eq!(pav_col.pin().type_.get(), 2); // AVARTYPE_COLOR
    let _: &Mut<AnimVarUp<ColorRgba>> = &pav_col;
    let _: Option<Sp<AnimatedVariable<f32>>> = None;
}

#[test]
fn animation_manager_create_animation_workspace_records_the_workspace() {
    let monitor = make_shared(Monitor::new(Sp::null()));
    let ws = make_shared_cyclic(|this| {
        RegularWorkspace::new(
            this,
            WorkspaceId::Numbered(WorkspaceNumberedId::new(1)),
            monitor.clone(),
            "1".to_string(),
            "1".to_string(),
            true,
        )
    });

    let pav: Mut<AnimVarUp<f32>> = Mut::new(Up::null());
    mgr().pin().create_animation_workspace(
        &1.0f32,
        &pav,
        animation_tree()
            .pin()
            .get_animation_property_config("workspacesIn"),
        ws.clone(),
        AVarDamagePolicy::Entire,
    );
    let av = pav.pin();
    let ctx = av.context.borrow();
    assert!(ctx.p_workspace == ws);
    assert!(!ctx.p_window.valid());
    assert!(!ctx.p_layer.valid());
    assert_eq!(ctx.e_damage_policy, AVarDamagePolicy::Entire);
}

// style validation

#[test]
fn animation_manager_style_valid_in_config_var() {
    let m = mgr().pin();
    let check = |config: &str, style: &str| m.style_valid_in_config_var(config, style);

    // windows
    for style in [
        "slide",
        "slide 20%",
        "slidefade",
        "gnome",
        "gnomed",
        "popin",
        "popin 80%",
        "popin 50",
        "popin",
    ] {
        assert_eq!(check("windowsIn", style), "", "windowsIn {style:?}");
    }
    assert_eq!(check("windows", "bounce"), "unknown style");
    assert_eq!(check("windowsMove", "gnomeX"), "unknown style");
    assert_eq!(check("windows", ""), "unknown style");
    // `substr(find_last_of(' '))` of a style without a space throws: invalid
    assert_eq!(check("windowsIn", "popin%"), "invalid minperc");
    assert_eq!(check("windowsIn", "popin x%"), "invalid minperc");
    assert_eq!(check("windowsIn", "popin 10% "), "invalid minperc");
    assert_eq!(check("windowsIn", "popin  %"), "invalid minperc");

    // workspaces
    for config in [
        "workspaces",
        "workspacesIn",
        "specialWorkspace",
        "specialWorkspaceOut",
    ] {
        for style in [
            "slide",
            "slidevert",
            "fade",
            "slidefade",
            "slidefade 20%",
            "slide top 30%",
            "slidefadevert 10%",
            "slide 5",
        ] {
            assert_eq!(check(config, style), "", "{config} {style:?}");
        }
        assert_eq!(check(config, "popin"), "unknown style", "{config}");
        assert_eq!(check(config, "gnome"), "unknown style", "{config}");
        assert_eq!(check(config, ""), "unknown style", "{config}");
        // with no space the whole style is parsed (`find_last_of(' ') + 1` wraps to 0)
        assert_eq!(check(config, "slide%"), "invalid movePerc", "{config}");
        assert_eq!(check(config, "slide x%"), "invalid movePerc", "{config}");
        assert_eq!(check(config, "slide %"), "invalid movePerc", "{config}");
    }

    // the angle animations
    for config in ["borderangle", "shadowangle", "glowangle"] {
        assert_eq!(check(config, "loop"), "");
        assert_eq!(check(config, "once"), "");
        assert_eq!(check(config, "bounce"), "unknown style");
        assert_eq!(check(config, ""), "unknown style");
    }

    // layers: an empty style is fine
    for config in ["layers", "layersIn", "layersOut"] {
        for style in ["", "fade", "slide", "slide top", "popin", "popin 70%"] {
            assert_eq!(check(config, style), "", "{config} {style:?}");
        }
        assert_eq!(check(config, "popin%"), "invalid minperc");
        assert_eq!(check(config, "bounce"), "unknown style");
        assert_eq!(check(config, "gnome"), "unknown style");
    }

    // everything else has no styles
    for config in [
        "fade",
        "fadeIn",
        "border",
        "global",
        "zoomFactor",
        "monitorAdded",
    ] {
        assert_eq!(check(config, ""), "animation has no styles", "{config}");
        assert_eq!(
            check(config, "slide"),
            "animation has no styles",
            "{config}"
        );
    }
}

// workspace animation controller

struct Fixture {
    _slots: HashMap<&'static str, ConfigSlotRef>,
    monitor: Sp<Monitor>,
}

impl Fixture {
    fn new(gap: i64) -> Fixture {
        let slots = install_options(1, gap);
        let monitor = make_shared(Monitor::new(Sp::null()));
        monitor.size.set(Vector2D::new(1920.0, 1080.0));
        Fixture {
            _slots: slots,
            monitor,
        }
    }

    fn workspace(&self, type_: WorkspaceType) -> Sp<Workspace> {
        match type_ {
            WorkspaceType::Normal => RegularWorkspace::create(
                WorkspaceNumberedId::new(1),
                self.monitor.clone(),
                "1".to_string(),
                true,
            ),
            WorkspaceType::Special => {
                SpecialWorkspace::create(self.monitor.clone(), "special".to_string(), true)
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        set_populate_hook(None);
        flush_caches();
    }
}

fn offset(ws: &Sp<Workspace>) -> (Vector2D, Vector2D) {
    let av = ws.render_offset.pin();
    (av.value(), av.goal())
}

fn alpha(ws: &Sp<Workspace>) -> (f32, f32) {
    let av = ws.alpha.pin();
    (av.value(), av.goal())
}

#[test]
fn workspace_animation_init_creates_both_variables() {
    let f = Fixture::new(0);
    let ws = f.workspace(WorkspaceType::Normal);
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );
    assert_eq!(alpha(&ws), (1.0, 1.0));
    assert_eq!(
        ws.alpha.pin().context.borrow().e_damage_policy,
        AVarDamagePolicy::Entire
    );
    assert!(ws.render_offset.pin().context.borrow().p_workspace == ws);
    assert_eq!(ws.type_(), WorkspaceType::Normal);
}

#[test]
fn workspace_animation_slides_in_from_the_right_by_default() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    // the style is empty: not vertical, not a fade, so the horizontal slide
    start_animation(&ws, AnimationType::In, true, false, None);

    // X = (width + gaps_workspaces) * 100 / 100
    assert_eq!(
        offset(&ws),
        (Vector2D::new(1930.0, 0.0), Vector2D::new(0.0, 0.0))
    );
    assert_eq!(alpha(&ws), (1.0, 1.0));
}

#[test]
fn workspace_animation_slides_in_from_the_left() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);
    start_animation(&ws, AnimationType::In, false, false, None);
    assert_eq!(
        offset(&ws),
        (Vector2D::new(-1930.0, 0.0), Vector2D::new(0.0, 0.0))
    );
}

#[test]
fn workspace_animation_slides_out() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    // out to the left: the goal is -X, the value stays
    start_animation(&ws, AnimationType::Out, true, false, None);
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(-1930.0, 0.0))
    );
    assert_eq!(alpha(&ws), (1.0, 1.0));

    start_animation(&ws, AnimationType::Out, false, false, None);
    assert_eq!(offset(&ws).1, Vector2D::new(1930.0, 0.0));
}

#[test]
fn workspace_animation_vertical_slide() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slidevert".to_string()),
    );
    // Y = (height + gap)
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 1090.0), Vector2D::new(0.0, 0.0))
    );

    start_animation(
        &ws,
        AnimationType::In,
        false,
        false,
        Some("slidevert".to_string()),
    );
    assert_eq!(offset(&ws).0, Vector2D::new(0.0, -1090.0));

    start_animation(
        &ws,
        AnimationType::Out,
        true,
        false,
        Some("slidevert".to_string()),
    );
    assert_eq!(offset(&ws).1, Vector2D::new(0.0, -1090.0));
}

#[test]
fn workspace_animation_style_percentage_scales_the_distance() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slide 50%".to_string()),
    );
    assert_eq!(offset(&ws).0, Vector2D::new(965.0, 0.0));

    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slidevert 25%".to_string()),
    );
    assert_eq!(offset(&ws).0, Vector2D::new(0.0, 272.5));

    // an invalid percentage is logged and ignored: 100
    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slide abc%".to_string()),
    );
    assert_eq!(offset(&ws).0, Vector2D::new(1930.0, 0.0));
}

#[test]
fn workspace_animation_direction_words_override_the_arguments() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);
    let run = |style: &str, left: bool| {
        start_animation(&ws, AnimationType::In, left, false, Some(style.to_string()));
        offset(&ws).0
    };

    // top: left = false, vert = true
    assert_eq!(run("slide top", true), Vector2D::new(0.0, -1090.0));
    // bottom: left = true, vert = true
    assert_eq!(run("slide bottom", false), Vector2D::new(0.0, 1090.0));
    // left: left = false, vert = false
    assert_eq!(run("slide left", true), Vector2D::new(-1930.0, 0.0));
    // right: left = true, vert = false
    assert_eq!(run("slide right", false), Vector2D::new(1930.0, 0.0));
    // with a percentage after the word
    assert_eq!(run("slide top 50%", true), Vector2D::new(0.0, -545.0));
}

#[test]
fn workspace_animation_slidefade() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    // in, horizontal, from the right: alpha 0 -> 1 and the offset starts a monitor width away
    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slidefade".to_string()),
    );
    assert_eq!(alpha(&ws), (0.0, 1.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(1920.0, 0.0), Vector2D::new(0.0, 0.0))
    );

    // the gap is not part of slidefade
    start_animation(
        &ws,
        AnimationType::In,
        false,
        false,
        Some("slidefade 20%".to_string()),
    );
    assert_eq!(alpha(&ws), (0.0, 1.0));
    // `size.x * (move_perc / 100.F)`: the float 0.2 widened to double
    let o = offset(&ws).0;
    assert!((o.x + 384.0).abs() < 1e-3 && o.y == 0.0, "{o:?}");

    // in, vertical
    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slidefadevert".to_string()),
    );
    assert_eq!(alpha(&ws), (0.0, 1.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 1080.0), Vector2D::new(0.0, 0.0))
    );

    // out, horizontal, to the left: alpha 1 -> 0, the offset animates to -width
    start_animation(
        &ws,
        AnimationType::Out,
        true,
        false,
        Some("slidefade".to_string()),
    );
    assert_eq!(alpha(&ws), (1.0, 0.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(-1920.0, 0.0))
    );

    // out, vertical, to the bottom (left = false)
    start_animation(
        &ws,
        AnimationType::Out,
        false,
        false,
        Some("slidefadevert".to_string()),
    );
    assert_eq!(alpha(&ws), (1.0, 0.0));
    assert_eq!(offset(&ws).1, Vector2D::new(0.0, 1080.0));
}

#[test]
fn workspace_animation_fade() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("fade".to_string()),
    );
    assert_eq!(alpha(&ws), (0.0, 1.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );

    start_animation(
        &ws,
        AnimationType::Out,
        true,
        false,
        Some("fade".to_string()),
    );
    assert_eq!(alpha(&ws), (1.0, 0.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );
}

#[test]
fn workspace_animation_special_workspaces_fade_in_and_out() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Special);

    start_animation(&ws, AnimationType::In, true, false, None);
    assert_eq!(alpha(&ws), (0.0, 1.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(1930.0, 0.0), Vector2D::new(0.0, 0.0))
    );

    start_animation(&ws, AnimationType::Out, true, false, None);
    assert_eq!(alpha(&ws), (1.0, 0.0));
    assert_eq!(offset(&ws).1, Vector2D::new(-1930.0, 0.0));
}

#[test]
fn workspace_animation_instant_warps_to_the_goal() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);

    start_animation(
        &ws,
        AnimationType::In,
        true,
        true,
        Some("slidefade".to_string()),
    );
    assert_eq!(alpha(&ws), (1.0, 1.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );

    start_animation(&ws, AnimationType::Out, true, true, None);
    assert_eq!(
        offset(&ws),
        (Vector2D::new(-1930.0, 0.0), Vector2D::new(-1930.0, 0.0))
    );
}

#[test]
fn workspace_animation_picks_the_config_by_type_and_direction() {
    let f = Fixture::new(0);
    let tree = animation_tree();

    let ws = f.workspace(WorkspaceType::Normal);
    start_animation(&ws, AnimationType::In, true, false, None);
    assert!(
        ws.alpha.pin().get_config() == tree.pin().get_animation_property_config("workspacesIn")
    );
    assert!(
        ws.render_offset.pin().get_config()
            == tree.pin().get_animation_property_config("workspacesIn")
    );
    start_animation(&ws, AnimationType::Out, true, false, None);
    assert!(
        ws.alpha.pin().get_config() == tree.pin().get_animation_property_config("workspacesOut")
    );
    assert!(
        ws.render_offset.pin().get_config()
            == tree.pin().get_animation_property_config("workspacesOut")
    );

    let special = f.workspace(WorkspaceType::Special);
    start_animation(&special, AnimationType::In, true, false, None);
    assert!(
        special.alpha.pin().get_config()
            == tree
                .pin()
                .get_animation_property_config("specialWorkspaceIn")
    );
    start_animation(&special, AnimationType::Out, true, false, None);
    assert!(
        special.alpha.pin().get_config()
            == tree
                .pin()
                .get_animation_property_config("specialWorkspaceOut")
    );

    // instant leaves the config alone
    let ws = f.workspace(WorkspaceType::Normal);
    let before = ws.alpha.pin().get_config();
    start_animation(&ws, AnimationType::Out, true, true, None);
    assert!(ws.alpha.pin().get_config() == before);
}

#[test]
fn workspace_animation_takes_the_style_from_the_config() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);
    animation_tree()
        .pin()
        .set_config_for_node("workspaces", true, 5.0, "default", "slidevert 50%");

    start_animation(&ws, AnimationType::In, true, false, None);
    // the style of "workspaces_in" is inherited: vertical half a screen (+gap)
    assert_eq!(offset(&ws).0, Vector2D::new(0.0, 545.0));

    // an explicit style wins over the config's
    start_animation(
        &ws,
        AnimationType::In,
        true,
        false,
        Some("slide".to_string()),
    );
    assert_eq!(offset(&ws).0, Vector2D::new(1930.0, 0.0));
}

#[test]
fn workspace_animation_without_a_monitor_only_sets_the_config() {
    let f = Fixture::new(10);
    let ws = f.workspace(WorkspaceType::Normal);
    ws.monitor.set(hyperwm_utils::memory::Wp::null());

    start_animation(&ws, AnimationType::In, true, false, None);
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );
    assert_eq!(alpha(&ws), (1.0, 1.0));
    assert!(
        ws.alpha.pin().get_config()
            == animation_tree()
                .pin()
                .get_animation_property_config("workspacesIn")
    );

    // and a dead monitor too
    let ws2 = f.workspace(WorkspaceType::Normal);
    drop(f);
    start_animation(&ws2, AnimationType::In, true, false, None);
    assert_eq!(offset(&ws2).0, Vector2D::new(0.0, 0.0));
}

#[test]
fn workspace_animation_ignores_a_null_workspace() {
    let _f = Fixture::new(0);
    let null: Sp<Workspace> = Sp::null();
    start_animation(&null, AnimationType::In, true, false, None);
    set_fullscreen_fade_animation(&null, AnimationType::In);
    override_fullscreen_fade_amount(&null, 0.5, &Sp::null());
    set_fullscreen_floating_fade(&Sp::null(), 0.5);
}

#[test]
fn workspace_animation_fullscreen_fade_without_windows_does_nothing() {
    let f = Fixture::new(0);
    let ws = f.workspace(WorkspaceType::Normal);
    f.monitor.active_workspace.set(ws.clone());

    // the workspace is the monitor's active one; no window or layer surface exists to fade
    set_fullscreen_fade_animation(&ws, AnimationType::In);
    set_fullscreen_fade_animation(&ws, AnimationType::Out);
    override_fullscreen_fade_amount(&ws, 0.25, &Sp::null());

    assert_eq!(alpha(&ws), (1.0, 1.0));
    assert_eq!(
        offset(&ws),
        (Vector2D::new(0.0, 0.0), Vector2D::new(0.0, 0.0))
    );
}

// The view animation controller

#[test]
fn view_animation_controller_contexts_default_to_zero_movements() {
    use hyperwm_compositor::animation::controller::view_animation_controller::{
        AnimatedMovement, IViewAnimationController, ViewAnimationContext,
    };

    let ctx = ViewAnimationContext::default();
    assert_eq!(ctx.pos.from, Vector2D::new(0.0, 0.0));
    assert_eq!(ctx.pos.to, Vector2D::new(0.0, 0.0));
    assert_eq!(ctx.size, AnimatedMovement::default());
    assert_eq!(ctx.alpha.from, 0.0);
    assert_eq!(ctx.alpha.to, 0.0);

    // a controller implements the two virtuals
    struct Fade;
    hyperwm_utils::impl_castable!(Fade: dyn IViewAnimationController);
    impl IViewAnimationController for Fade {
        fn animate_in(&self) -> ViewAnimationContext {
            ViewAnimationContext {
                alpha: AnimatedMovement { from: 0.0, to: 1.0 },
                ..Default::default()
            }
        }
        fn animate_out(&self) -> ViewAnimationContext {
            ViewAnimationContext {
                alpha: AnimatedMovement { from: 1.0, to: 0.0 },
                ..Default::default()
            }
        }
    }
    let c: &dyn IViewAnimationController = &Fade;
    assert_eq!(
        c.animate_in().alpha,
        AnimatedMovement { from: 0.0, to: 1.0 }
    );
    assert_eq!(
        c.animate_out().alpha,
        AnimatedMovement { from: 1.0, to: 0.0 }
    );
}
