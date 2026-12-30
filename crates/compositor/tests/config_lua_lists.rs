// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit tests-on-lua, ported from the dconf manager's tests of
// the same unit config-manager): what the configuration manager makes of
// the values and the list entries that Lua files write (docs/CONFIG.md):
// typed options, the monitor, device and workspace lists, binds, curves,
// animations and gestures, rules, env, exec and permissions, deprecation
// notices, the executor, the property refresher, the shell's dispatchers and
// a thread that ends with the manager set. The files are written to private
// directories (tests/lua_env); every error is `file:line: message` (SPEC
// 3.2), so each failing entry of a list sits on a line of its own and the
// expectations name that line.
//
// Not ported, because compositor-on-lua's tests/config_lua.rs and
// tests/config_lua_commit.rs cover them on files: the first-launch defaults
// (the skeleton rule), change notifications (the watcher and its debounce),
// bad values and unknown keys (config_lua.rs), the read-only database,
// safe mode, an explicit configuration directory and the emergency binds.

mod lua_env;

use std::path::PathBuf;
use std::time::Duration;

use hyperwm_compositor::animation::animation_manager::{
    CompositorAnimationManager, mgr as animation_mgr,
};
use hyperwm_compositor::config::config_manager::{IConfigManager, mgr, set_mgr};
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::shared::animation::animation_tree::animation_tree;
use hyperwm_compositor::config::shared::monitor::monitor_rule::AutoDirs;
use hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::config::supplementary::executor::executor::executor;
use hyperwm_compositor::desktop::rule::engine::rule_engine;
use hyperwm_compositor::desktop::rule::layer_rule::layer_rule::LayerRule;
use hyperwm_compositor::desktop::rule::rule::{
    IRule, RULE_PROP_CLASS, RULE_PROP_FLOATING, RULE_PROP_FULLSCREENSTATE_CLIENT,
    RULE_PROP_NAMESPACE,
};
use hyperwm_compositor::desktop::rule::window_rule::window_rule::WindowRule;
use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::*;
use hyperwm_compositor::input::keys::{MODIFIER_META, MODIFIER_SHIFT};
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybinds_mgr};
use hyperwm_compositor::managers::input::trackpad::gesture_types::TrackpadGestureDirection;
use hyperwm_compositor::managers::input::trackpad::gestures::dispatcher_gesture::DispatcherGesture;
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionManager, DynamicPermissionType,
    G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_config::shared::complex::complex_data_types::{CssGapData, GradientValueData};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Pinned, dynamic_pointer_cast, make_unique, make_unique_cyclic};
use lua_env::{LuaEnv, stop_manager, wait_until};

const TIMEOUT: Duration = Duration::from_secs(10);

/// A Lua main file that is built statement by statement, so that a test
/// knows the line of each statement (the line of its error messages).
struct Source {
    text: String,
    path: PathBuf,
}

impl Source {
    fn new(env: &LuaEnv) -> Source {
        Source {
            text: String::new(),
            path: env.main_file(),
        }
    }

    /// Appends a statement (it may span lines) and returns its first line.
    fn add(&mut self, statement: &str) -> usize {
        let line = self.text.lines().count() + 1;
        self.text.push_str(statement);
        self.text.push('\n');
        line
    }

    fn write(&self, env: &LuaEnv) {
        env.write_main(&self.text);
    }

    /// Whether `errors` has `message` at `line` of this file.
    fn has(&self, errors: &str, line: usize, message: &str) -> bool {
        errors.contains(&format!("{}:{line}: {message}", self.path.display()))
    }
}

/// Starts the manager as the compositor does.
fn start_manager(env: &LuaEnv) -> Pinned<LuaConfigManager> {
    env.start()
}

#[test]
fn options_are_read_with_their_types_and_defaults() {
    let env = LuaEnv::new("lists-options");
    env.write_main(
        r#"
hyperwm.config{
  general = {
    border_size = 4,
    layout = "master",
    gaps_in = { 1, 2, 3, 4 },
    col = { active_border = { colors = { "0xffff0000", "0xff0000ff" }, angle = 45 } },
  },
  decoration = { blur = { enabled = false, variant = "frost" }, active_opacity = 0.75 },
  misc = { background_color = "0xff222222" },
  group = { groupbar = { font_weight_active = 700 } },
}
"#,
    );
    let m = start_manager(&env);
    assert_eq!(m.verify(), "config ok", "{}", m.get_errors());
    assert!(m.config_verif_passed());
    assert!(m.config_loaded());

    assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 4);
    assert!(!ConfigValue::<bool>::new("decoration:blur:enabled").get());
    assert_eq!(
        ConfigValue::<f32>::new("decoration:active_opacity").get(),
        0.75
    );
    let gradient = ConfigValue::<GradientValueData>::new("general:col.active_border").get();
    assert_eq!(gradient.colors.len(), 2);
    assert_eq!(gradient.colors[0].get_as_hex(), 0xffff0000);
    assert!((gradient.angle - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
    assert_eq!(ConfigValue::<String>::new("general:layout").get(), "master");
    assert_eq!(ConfigValue::<i64>::new("decoration:blur:variant").get(), 1);
    assert_eq!(
        ConfigValue::<CssGapData>::new("general:gaps_in").get(),
        CssGapData::from_sides(1, 2, 3, 4)
    );
    assert_eq!(
        ConfigValue::<i64>::new("misc:background_color").get(),
        0xff222222
    );
    assert_eq!(
        ConfigValue::<hyperwm_config::shared::complex::complex_data_types::FontWeightConfigValueData>::new(
            "group:groupbar:font_weight_active"
        )
        .get()
        .value,
        700
    );

    // unset options keep the table's default, not set by the user
    let gaps_out = ConfigValue::<CssGapData>::new("general:gaps_out");
    assert_eq!(gaps_out.get(), CssGapData::from_global(20));
    assert!(!gaps_out.set_by_user());
    assert!(ConfigValue::<i64>::new("general:border_size").set_by_user());

    // get_config_value by both spellings
    let reply = m.get_config_value("general:border_size");
    assert!(reply.value.valid());
    assert!(reply.set_by_user);
    assert_eq!(reply.value.name(), "general:border_size");
    assert!(m.get_config_value("general.border_size").set_by_user);
    assert!(!m.get_config_value("nope:nothing").value.valid());

    // the option table's own values read the manager's storage
    let table = hyperwm_compositor::config::values::config_values::config_values();
    let border = table
        .iter()
        .find(|v| v.name() == "general:border_size")
        .unwrap();
    let border = dynamic_pointer_cast::<
        hyperwm_compositor::config::values::config_values::IntValue,
        _,
    >(border);
    assert_eq!(border.value(), 4);

    // the paths of the configuration are the files'
    let main = env.main_file().to_string_lossy().into_owned();
    assert_eq!(m.get_main_config_path(), main);
    assert!(
        m.get_config_paths().contains(&main),
        "{:?}",
        m.get_config_paths()
    );

    // the dump lists what is set: the user's files, each under its path
    let dump = m.get_config_string();
    assert!(dump.contains(&format!("-- {main}\n")), "{dump}");
    assert!(dump.contains("border_size = 4,"), "{dump}");
    drop(m);
    stop_manager();
}

#[test]
fn a_boolean_written_for_an_integer_option_is_refused_and_the_earlier_value_stays() {
    // The option scrolling:follow_focus was a boolean before it became an
    // integer, and an old dconf database could still hold the boolean under
    // the integer key; the Lua files have no such history. SPEC 3.2: an
    // invalid value skips only that key, with `file:line: error setting ...`;
    // the value an earlier statement gave stays (the acceptance suite
    // scrolling-b checks the behaviour end to end).
    let env = LuaEnv::new("lists-bool-int");
    let mut src = Source::new(&env);
    src.add("hyperwm.config{ scrolling = { follow_focus = 2 } }");
    let boolean = src.add("hyperwm.config{ scrolling = { follow_focus = true } }");
    src.write(&env);
    let m = start_manager(&env);
    let errors = m.get_errors();
    assert!(
        src.has(
            &errors,
            boolean,
            "error setting 'scrolling.follow_focus': not an integer: \"true\""
        ),
        "{errors}"
    );
    assert_eq!(ConfigValue::<i64>::new("scrolling:follow_focus").get(), 2);
    drop(m);
    stop_manager();
}

#[test]
fn monitor_device_and_workspace_lists() {
    let env = LuaEnv::new("lists-a");
    let mut src = Source::new(&env);
    src.add(
        r#"hyperwm.monitor{ output = "DP-1", mode = "1920x1080@144", position = "0x0", scale = "1.5",
  reserved = { 10, 0, 0, 0 }, vrr = 1, cm = "wide" }"#,
    );
    let no_output = src.add(r#"hyperwm.monitor{ mode = "preferred" }"#);
    // the API refuses an entry with an unknown field as a whole; a value out
    // of range is the list loader's error
    let bad_field = src.add(r#"hyperwm.monitor{ output = "HDMI-A-1", color = "blue" }"#);
    let bad_transform = src.add(r#"hyperwm.monitor{ output = "HDMI-A-1", transform = 9 }"#);
    // a later rule for the same output starts from the earlier one
    src.add(r#"hyperwm.monitor{ output = "DP-1", position = "auto-left" }"#);
    src.add(
        r#"hyperwm.device{ name = "my mouse", sensitivity = 0.5, kb_layout = "de",
  region_size = { 10, 20 } }"#,
    );
    let typo = src.add(r#"hyperwm.device{ name = "my mouse", sensitivity_typo = 0.5 }"#);
    src.add(
        r#"hyperwm.workspace_rule{ workspace = "1", monitor = "DP-1", default = true,
  gaps_out = { 5, 5, 5, 5 }, on_created_empty = "kitty",
  layout_opts = { orientation = "left", ratio = 0.5 } }"#,
    );
    src.add(r#"hyperwm.workspace_rule{ workspace = "1", persistent = true }"#);
    let no_workspace = src.add(r#"hyperwm.workspace_rule{ monitor = "DP-2" }"#);
    src.add(r#"hyperwm.config{ input = { sensitivity = -0.25 } }"#);
    src.write(&env);
    let m = start_manager(&env);
    let errors = m.get_errors();

    // monitors
    let rules = monitor_rule_mgr().pin().all();
    // the second DP-1 entry merges into the first; the entry without an
    // output and the one with an unknown field are refused; the rule with a
    // transform out of range keeps its output (the loader drops the field)
    let mut names: Vec<&str> = rules.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["DP-1", "HDMI-A-1"], "{rules:?}");
    let dp1 = rules.iter().find(|r| r.name == "DP-1").unwrap();
    assert_eq!(dp1.resolution, Vector2D::new(1920.0, 1080.0));
    assert_eq!(dp1.refresh_rate, 144.0);
    assert_eq!(dp1.scale, 1.5);
    assert_eq!(dp1.vrr, Some(1));
    assert_eq!(dp1.reserved_area.top(), 10.0);
    assert_eq!(dp1.auto_dir, AutoDirs::Left);
    assert_eq!(
        dp1.cm_type,
        hyperwm_compositor::helpers::cm_type::CmType::Wide
    );
    assert!(
        src.has(
            &errors,
            no_output,
            "hyperwm.monitor: monitors: field 'output' is required"
        ),
        "{errors}"
    );
    assert!(
        src.has(&errors, bad_field, "hyperwm.monitor: unknown field 'color'"),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            bad_transform,
            "monitor: field 'transform': value 9 is more than the maximum of 7"
        ),
        "{errors}"
    );

    // devices
    assert!(m.device_config_exists("my mouse"));
    assert!(m.device_config_exists("my-mouse"));
    assert!(!m.device_config_exists("keyboard"));
    assert_eq!(
        m.get_device_float("my mouse", "sensitivity", "input:sensitivity"),
        0.5
    );
    assert!(m.device_config_explicitly_set("my mouse", "sensitivity"));
    assert_eq!(
        m.get_device_string("my mouse", "kb_layout", "input:kb_layout"),
        "de"
    );
    assert_eq!(
        m.get_device_vec("my mouse", "region_size", "input:tablet:region_size"),
        Vector2D::new(10.0, 20.0)
    );
    // not set on the device: the option
    assert!(!m.device_config_explicitly_set("my mouse", "natural_scroll"));
    assert_eq!(
        m.get_device_float("other", "sensitivity", "input:sensitivity"),
        -0.25
    );
    assert_eq!(
        m.get_device_int("other", "repeat_rate", "input:repeat_rate"),
        25
    );
    assert_eq!(
        m.get_device_string("other", "kb_variant", "input:kb_variant"),
        ""
    );
    assert_eq!(m.get_device_int("other", "repeat_rate", ""), 0);
    assert!(
        src.has(
            &errors,
            typo,
            "hyperwm.device: unknown field 'sensitivity_typo'"
        ),
        "{errors}"
    );

    // workspace rules merge for the same workspace
    let ws = workspace_rule_mgr().pin().get_all_workspace_rules();
    assert_eq!(ws.len(), 1);
    let ws = ws[0].borrow().clone();
    assert_eq!(ws.monitor, "DP-1");
    assert_eq!(ws.is_default, Some(true));
    assert_eq!(ws.is_persistent, Some(true));
    assert_eq!(ws.gaps_out, Some(CssGapData::from_global(5)));
    assert_eq!(ws.on_created_empty_run_cmd.as_deref(), Some("kitty"));
    assert_eq!(
        ws.layoutopts.get("orientation").map(String::as_str),
        Some("left")
    );
    assert_eq!(
        ws.layoutopts.get("ratio").map(String::as_str),
        Some("0.500000")
    );
    assert!(
        src.has(
            &errors,
            no_workspace,
            "hyperwm.workspace_rule: workspace_rules: field 'workspace' is required"
        ),
        "{errors}"
    );
    // on_created_empty is deprecated
    assert!(
        m.deprecation_notices()
            .iter()
            .any(|n| n.starts_with("on_created_empty workspace rule: "))
    );
    drop(m);
    stop_manager();
}

#[test]
fn bind_curve_animation_and_gesture_lists() {
    let env = LuaEnv::new("lists-b");
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    animation_mgr().set(make_unique_cyclic(CompositorAnimationManager::new));
    let mut src = Source::new(&env);

    // binds
    src.add(
        r#"hyperwm.bind{ keys = "SUPER + Q", dispatcher = "exec", arg = "kitty", description = "terminal" }"#,
    );
    src.add(
        r#"hyperwm.bind{ keys = "SUPER + SHIFT + mouse:272", dispatcher = "killactive", mouse = true }"#,
    );
    let catchall =
        src.add(r#"hyperwm.bind{ keys = "catchall", dispatcher = "submap", arg = "reset" }"#);
    src.add(
        r#"hyperwm.bind{ keys = "escape", dispatcher = "submap", arg = "reset", submap = "resize", submap_reset = "reset" }"#,
    );
    let unknown = src.add(r#"hyperwm.bind{ keys = "SUPER + X", dispatcher = "nosuchdispatcher" }"#);
    let click_drag = src.add(
        r#"hyperwm.bind{ keys = "SUPER + C", dispatcher = "killactive", click = true, drag = true }"#,
    );
    let repeated = src.add(r#"hyperwm.bind{ keys = "SUPER + super", dispatcher = "killactive" }"#);
    let no_keys = src.add(r#"hyperwm.bind{ dispatcher = "killactive" }"#);
    src.add(
        r#"hyperwm.bind{ keys = "SUPER + L", dispatcher = "exec", arg = "lock", enabled = false, locked = true }"#,
    );

    // curves and animations
    src.add(r#"hyperwm.curve{ name = "smooth", type = "bezier", points = { { 0.05, 0.9 }, { 0.1, 1.05 } } }"#);
    src.add(
        r#"hyperwm.curve{ name = "bouncy", type = "spring", stiffness = 100.0, damping = 10.0 }"#,
    );
    let weird =
        src.add(r#"hyperwm.curve{ name = "weird", type = "bezier", points = { { 0.1, 0.2 } } }"#);
    // an empty table is no list of points: the API refuses it
    let empty_points = src.add(r#"hyperwm.curve{ name = "empty", type = "bezier", points = {} }"#);
    let limp = src.add(r#"hyperwm.curve{ name = "limp", type = "spring", stiffness = 0.1 }"#);
    let other = src.add(r#"hyperwm.curve{ name = "other", type = "cubic" }"#);
    src.add(
        r#"hyperwm.animation{ leaf = "windows", speed = 3.0, bezier = "smooth", style = "popin 80%" }"#,
    );
    src.add(r#"hyperwm.animation{ leaf = "fade", speed = 2.0, spring = "bouncy" }"#);
    src.add(r#"hyperwm.animation{ leaf = "border", enabled = false }"#);
    let no_leaf =
        src.add(r#"hyperwm.animation{ leaf = "nonexistent", speed = 1.0, bezier = "smooth" }"#);
    let no_bezier =
        src.add(r#"hyperwm.animation{ leaf = "layers", speed = 1.0, bezier = "nope" }"#);
    let no_curve = src.add(r#"hyperwm.animation{ leaf = "workspaces", speed = 1.0 }"#);
    let no_speed = src.add(r#"hyperwm.animation{ leaf = "zoomFactor", bezier = "smooth" }"#);

    // gestures
    src.add(r#"hyperwm.gesture{ fingers = 3, direction = "horizontal", action = "workspace" }"#);
    src.add(
        r#"hyperwm.gesture{ fingers = 4, direction = "up", action = "dispatcher", dispatcher = "exec", arg = "rofi", mods = "SUPER + SHIFT" }"#,
    );
    let shadowed =
        src.add(r#"hyperwm.gesture{ fingers = 3, direction = "left", action = "close" }"#);
    let sideways =
        src.add(r#"hyperwm.gesture{ fingers = 3, direction = "sideways", action = "close" }"#);
    let one_finger =
        src.add(r#"hyperwm.gesture{ fingers = 1, direction = "up", action = "close" }"#);
    let fly = src.add(r#"hyperwm.gesture{ fingers = 2, direction = "pinch", action = "fly" }"#);
    let scale = src.add(
        r#"hyperwm.gesture{ fingers = 2, direction = "down", action = "move", scale = 0.05 }"#,
    );
    src.write(&env);
    let m = start_manager(&env);
    let errors = m.get_errors();

    // binds
    let kb = keybinds_mgr().pin();
    let binds = kb.registry().binds();
    assert_eq!(binds.len(), 4, "{errors}");
    let q = &binds[0];
    // Bind::make keeps the names of the keys, not of the unsided modifiers (they go into the mask)
    assert_eq!(q.key_names(), ["Q"]);
    assert_eq!(
        q.modifier_mask(),
        hyperwm_compositor::input::keys::MODIFIER_META
    );
    assert_eq!(q.metadata().handler, "exec");
    assert_eq!(q.metadata().argument, "kitty");
    assert_eq!(q.metadata().description.as_deref(), Some("terminal"));
    assert!(binds[1].has_flag(BIND_FLAG_MOUSE));
    assert_eq!(binds[2].metadata().submap, "resize");
    assert_eq!(binds[2].metadata().submap_reset, "reset");
    assert!(!binds[3].enabled());
    assert!(binds[3].has_flag(BIND_FLAG_LOCKED));
    assert!(
        src.has(
            &errors,
            catchall,
            "bind: catchall keybinds are only allowed in submaps."
        ),
        "{errors}"
    );
    assert!(src.has(&errors, unknown, "bind: "), "{errors}");
    assert!(
        src.has(&errors, click_drag, "bind: click and drag are exclusive"),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            repeated,
            "bind: failed to parse key string: Repeated key in the key string"
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            no_keys,
            "hyperwm.bind: binds: field 'keys' is required"
        ),
        "{errors}"
    );
    drop(kb);

    // curves and animations
    let am = animation_mgr().pin();
    assert!(am.bezier_exists("smooth"));
    assert!(am.spring_exists("bouncy"));
    assert!(!am.bezier_exists("weird"));
    assert!(!am.bezier_exists("empty"));
    assert!(
        src.has(&errors, empty_points, "hyperwm.curve: field 'points': "),
        "{errors}"
    );
    assert!(!am.spring_exists("limp"));
    drop(am);
    assert!(
        src.has(
            &errors,
            weird,
            "curve(\"weird\"): \"points\" must contain exactly 2 points"
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            limp,
            "curve(\"limp\"): stiffness expects a number >= 0.5"
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            other,
            r#"curve("other"): unknown curve type "cubic", expected "bezier" or "spring""#
        ),
        "{errors}"
    );

    let tree = animation_tree().pin();
    let windows = tree.get_animation_property_config("windowsIn");
    assert_eq!(windows.p_values.pin().internal_bezier.get(), "smooth");
    assert_eq!(windows.p_values.pin().internal_speed.get(), 3.0);
    assert_eq!(windows.p_values.pin().internal_style.get(), "popin 80%");
    assert_eq!(
        tree.get_animation_property_config("fadeIn")
            .p_values
            .pin()
            .internal_bezier
            .get(),
        "spring:bouncy"
    );
    assert_eq!(
        tree.get_animation_property_config("border")
            .internal_enabled
            .get(),
        0
    );
    drop(tree);
    assert!(
        src.has(
            &errors,
            no_leaf,
            "animation: no such animation leaf \"nonexistent\""
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            no_bezier,
            r#"animation("layers"): no such bezier "nope""#
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            no_curve,
            r#"animation("workspaces"): bezier or spring is required"#
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            no_speed,
            r#"animation("zoomFactor"): speed must be greater than 0"#
        ),
        "{errors}"
    );

    // gestures
    let gestures = trackpad_gestures().pin().gestures();
    assert_eq!(gestures.len(), 2, "{errors}");
    assert_eq!(gestures[0].direction, TrackpadGestureDirection::Horizontal);
    assert_eq!(gestures[0].finger_count, 3);
    assert_eq!(gestures[1].mod_mask, MODIFIER_META | MODIFIER_SHIFT);
    let any: &dyn std::any::Any = &*gestures[1].gesture;
    let dispatcher = any
        .downcast_ref::<DispatcherGesture>()
        .expect("dispatcher gesture");
    assert_eq!(
        (dispatcher.dispatcher.as_str(), dispatcher.arg.as_str()),
        ("exec", "rofi")
    );
    assert!(
        src.has(
            &errors,
            shadowed,
            "gesture: Gesture will be overshadowed by a previous gesture. Previous HORIZONTAL shadows new LEFT"
        ),
        "{errors}"
    );
    assert!(
        src.has(&errors, sideways, "gesture: invalid direction \"sideways\""),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            one_finger,
            "gesture: field \"fingers\": value 1 is less than the minimum of 2"
        ),
        "{errors}"
    );
    assert!(
        src.has(&errors, fly, "gesture: unknown action \"fly\""),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            scale,
            "gesture: field \"scale\": value must be between -10 and -0.1 or between 0.1 and 10 - It's currently: 0.05"
        ),
        "{errors}"
    );

    // a reload starts the lists from scratch
    m.reload();
    assert_eq!(keybinds_mgr().pin().registry().size(), 4);
    assert_eq!(trackpad_gestures().pin().gestures().len(), 2);
    drop(m);
    stop_manager();
}

#[test]
fn rule_env_exec_and_permission_lists() {
    let env = LuaEnv::new("lists-c");
    G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));
    let env_name = format!("HYPERWM_CONFIG_TEST_{}", std::process::id());
    let mut src = Source::new(&env);

    src.add(
        r#"hyperwm.window_rule{ name = "pip",
  match = { class = "^(mpv)$", float = true, fullscreen_state_client = 2 },
  float = true, size = "640 360", opacity = "0.9 0.8" }"#,
    );
    src.add(r#"hyperwm.window_rule{ name = "pip", pin = true }"#);
    let bad_rule = src.add(
        r#"hyperwm.window_rule{ match = { colour = "x" }, frobnicate = true, rounding = 400 }"#,
    );
    let bad_color = src.add(r#"hyperwm.window_rule{ border_color = "not a gradient" }"#);
    src.add(
        r#"hyperwm.layer_rule{ match = { namespace = "^(waybar)$" }, blur = true, ignore_alpha = 0.5 }"#,
    );
    // a value of the wrong type is refused by the API with the whole entry
    let bad_order = src.add(
        r#"hyperwm.layer_rule{ match = { namespace = "^(other)$" }, blur = true, order = "x" }"#,
    );
    src.add(&format!(
        r#"hyperwm.env{{ name = "{env_name}", value = "on" }}"#
    ));
    let empty_env = src.add(r#"hyperwm.env{ name = "", value = "x" }"#);
    let only_name = src.add(r#"hyperwm.env{ name = "ONLY_NAME" }"#);
    src.add(r#"hyperwm.exec{ command = "waybar" }"#);
    src.add(r#"hyperwm.exec{ command = "notify-send bye", when = "shutdown" }"#);
    src.add(r#"hyperwm.exec{ command = "kitty", rules = { floating = true, workspace = "2" } }"#);
    let sometimes = src.add(r#"hyperwm.exec{ command = "x", when = "sometimes" }"#);
    let wobble = src.add(r#"hyperwm.exec{ command = "y", rules = { wobble = true } }"#);
    let no_command = src.add(r#"hyperwm.exec{}"#);
    src.add(
        r#"hyperwm.permission{ binary = "/usr/bin/grim", type = "screencopy", mode = "allow" }"#,
    );
    src.add(r#"hyperwm.permission{ binary = "/usr/bin/x", type = "keeb", mode = "deny" }"#);
    // `target` is no field of a permission entry
    let target =
        src.add(r#"hyperwm.permission{ target = "/usr/bin/x", type = "keeb", mode = "deny" }"#);
    let telepathy = src
        .add(r#"hyperwm.permission{ binary = "/usr/bin/y", type = "telepathy", mode = "deny" }"#);
    let no_mode = src.add(r#"hyperwm.permission{ binary = "/usr/bin/y", type = "plugin" }"#);
    src.write(&env);
    let m = start_manager(&env);
    let errors = m.get_errors();

    // window rules: the named rule merges, every rule is registered once
    let rules = rule_engine().rules();
    let window_rules: Vec<_> = rules
        .iter()
        .filter_map(|r| {
            let r = dynamic_pointer_cast::<WindowRule, _>(r);
            r.valid().then_some(r)
        })
        .collect();
    assert_eq!(window_rules.len(), 3, "{errors}");
    let pip = &window_rules[0];
    assert_eq!(pip.name(), "pip");
    // A Lua table has no order: the fields of one entry come sorted by
    // name (float, opacity, size), then the second entry's (pin).
    let effects: Vec<_> = pip.effects().into_iter().map(|e| (e.key, e.raw)).collect();
    assert_eq!(
        effects,
        [
            (WINDOW_RULE_EFFECT_FLOAT, "1".to_string()),
            (WINDOW_RULE_EFFECT_OPACITY, "0.9 0.8".to_string()),
            (WINDOW_RULE_EFFECT_SIZE, "640 360".to_string()),
            (WINDOW_RULE_EFFECT_PIN, "1".to_string()),
        ]
    );
    // the matches: class (a regex), float (a bool), fullscreen_state_client (an int)
    assert_eq!(
        pip.get_properties_mask(),
        RULE_PROP_CLASS | RULE_PROP_FLOATING | RULE_PROP_FULLSCREENSTATE_CLIENT
    );
    assert!(pip.matches_prop_string(RULE_PROP_CLASS, "mpv"));
    assert!(!pip.matches_prop_string(RULE_PROP_CLASS, "mpv2"));
    assert!(pip.matches_prop_bool(RULE_PROP_FLOATING, true));
    assert!(!pip.matches_prop_bool(RULE_PROP_FLOATING, false));
    assert!(
        src.has(
            &errors,
            bad_rule,
            "window rule: unknown match property 'colour'"
        ),
        "{errors}"
    );
    assert!(
        src.has(&errors, bad_rule, "window rule: unknown field 'frobnicate'"),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            bad_rule,
            "window rule: field 'rounding': value 400 is more than the maximum of 100"
        ),
        "{errors}"
    );
    // a legacy border colour string is parsed as the rule's text; this one
    // names no colour, so the rule gets no effect
    assert!(window_rules[2].effects().is_empty());
    assert!(
        src.has(
            &errors,
            bad_color,
            r#"window rule: field 'border_color': border_color rule "not a gradient" has invalid color "not""#
        ),
        "{errors}"
    );

    // layer rules
    let layer: Vec<_> = rules
        .iter()
        .filter_map(|r| {
            let r = dynamic_pointer_cast::<LayerRule, _>(r);
            r.valid().then_some(r)
        })
        .collect();
    assert_eq!(layer.len(), 1);
    assert_eq!(layer[0].get_properties_mask(), RULE_PROP_NAMESPACE);
    let raws: Vec<String> = layer[0].effects().into_iter().map(|e| e.raw).collect();
    assert_eq!(raws, ["1", "0.500000"]);
    assert!(
        src.has(
            &errors,
            bad_order,
            "hyperwm.layer_rule: field \"order\": not an integer: \"x\""
        ),
        "{errors}"
    );

    // env
    assert_eq!(std::env::var(&env_name).as_deref(), Ok("on"));
    assert!(
        src.has(&errors, empty_env, "env: name must not be empty"),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            only_name,
            "env: field 'value' must be a string: missing required field \"value\""
        ),
        "{errors}"
    );

    // exec: start commands wait for the start event, shutdown commands for exit
    let ex = executor().pin();
    assert_eq!(ex.exec_once_queue(), ["waybar", "kitty"]);
    assert_eq!(ex.exec_shutdown_queue(), ["notify-send bye"]);
    drop(ex);
    assert!(
        src.has(
            &errors,
            sometimes,
            "exec: unknown value \"sometimes\" of \"when\""
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            wobble,
            "build_rule_from_table: unknown effect 'wobble'"
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            no_command,
            "exec: field 'command' must be a non-empty string"
        ),
        "{errors}"
    );

    // permissions
    let perms = G_DYNAMIC_PERMISSION_MANAGER.pin().config_rules();
    assert_eq!(perms.len(), 2);
    assert_eq!(perms[0].type_, DynamicPermissionType::Screencopy);
    assert_eq!(perms[0].mode, DynamicPermissionAllowMode::Allow);
    assert_eq!(perms[1].binary_path, "/usr/bin/x");
    assert_eq!(perms[1].type_, DynamicPermissionType::Keyboard);
    assert!(
        src.has(
            &errors,
            target,
            "hyperwm.permission: unknown field 'target'"
        ),
        "{errors}"
    );
    assert!(
        src.has(&errors, telepathy, "permission: unknown permission type"),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            no_mode,
            "permission: expected { binary, type, mode }"
        ),
        "{errors}"
    );

    // a reload: start commands are not queued again, rules are rebuilt
    m.reload();
    assert_eq!(executor().pin().exec_once_queue(), ["waybar", "kitty"]);
    assert_eq!(executor().pin().exec_shutdown_queue(), ["notify-send bye"]);
    assert_eq!(rule_engine().rules().len(), 4);
    // permissions are taken at the first load only
    assert_eq!(G_DYNAMIC_PERMISSION_MANAGER.pin().config_rules().len(), 2);
    drop(m);
    stop_manager();
}

#[test]
fn deprecated_options_are_noticed_only_when_set() {
    let env = LuaEnv::new("lists-deprecated");
    let m = start_manager(&env);
    assert!(m.deprecation_notices().is_empty());
    m.warn_deprecated("thing".into(), "use another".into());
    assert_eq!(m.deprecation_notices(), ["thing: use another"]);
    m.clear_deprecations();

    env.write_main("hyperwm.config{ misc = { layers_hog_keyboard_focus = false } }\n");
    assert!(env.wait_for_watcher_reload(&m));
    assert_eq!(
        m.deprecation_notices(),
        [
            "misc.layers_hog_keyboard_focus: Moved to layers category. Use layers:layers_hog_keyboard_focus instead."
        ]
    );
    drop(m);
    stop_manager();
}

#[test]
fn executor_spawns_with_exec_rules_and_runs_start_and_exit_commands() {
    use hyperwm_compositor::config::supplementary::executor::executor::ExecRequest;
    use hyperwm_compositor::desktop::rule::rule::{RULE_PROP_EXEC_PID, RULE_PROP_EXEC_TOKEN};

    // the executor reads options (misc:initial_workspace_tracking)
    let env = LuaEnv::new("lists-executor");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("executor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let reap = |pid: u64| {
        let mut status = 0;
        // SAFETY: waits for a child this test started, by its PID.
        unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
    };

    // a manager that is never loaded: every option has its default
    let manager = LuaConfigManager::create();
    set_mgr(hyperwm_utils::upcast!(manager, dyn IConfigManager));
    // exec rule tokens come from the token manager
    hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER.set(
        hyperwm_utils::memory::make_unique(
            hyperwm_compositor::managers::token_manager::TokenManager::default(),
        ),
    );

    let ex = executor().pin();
    let pid = ex.spawn_raw("exit 0").expect("spawned");
    assert!(pid > 0);
    reap(pid);

    // exec rules: the rule matches the token the child gets and its PID
    let token_file = dir.join("token");
    let pid = ex
        .spawn(&format!(
            "[float;size 100 100] printf %s \"$HYPERWM_EXEC_RULE_TOKEN\" > {}",
            token_file.display()
        ))
        .expect("spawned");
    reap(pid);
    let token = std::fs::read_to_string(&token_file).unwrap();
    // a token of the token manager (a UUID)
    assert_eq!(token.len(), 36);
    assert!(
        hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER
            .pin()
            .get_token(&token)
            .valid()
    );
    let rules = rule_engine().rules();
    assert_eq!(rules.len(), 1);
    let rule = dynamic_pointer_cast::<WindowRule, _>(&rules[0]);
    assert_eq!(rule.name(), "__exec_rule");
    assert!(rule.is_exec_rule());
    assert_eq!(rule.exec_token(), token);
    let effects: Vec<_> = rule.effects().into_iter().map(|e| (e.key, e.raw)).collect();
    assert_eq!(
        effects,
        [
            (WINDOW_RULE_EFFECT_FLOAT, "1".to_string()),
            (WINDOW_RULE_EFFECT_SIZE, "100 100".to_string())
        ]
    );
    assert_eq!(
        rule.get_properties_mask(),
        RULE_PROP_EXEC_TOKEN | RULE_PROP_EXEC_PID
    );
    assert!(rule.matches_prop_string(RULE_PROP_EXEC_TOKEN, &token));
    assert!(!rule.matches_prop_string(RULE_PROP_EXEC_TOKEN, "another token"));
    // an unclosed rule bracket runs nothing
    assert_eq!(ex.spawn("[float kitty"), None);

    // start commands run once, at the start event; shutdown commands at exit
    let started = dir.join("started");
    let stopped = dir.join("stopped");
    ex.add_exec_once(ExecRequest {
        exec: format!("touch {}", started.display()),
        ..Default::default()
    });
    ex.add_exec_shutdown(ExecRequest {
        exec: format!("touch {}", stopped.display()),
        ..Default::default()
    });
    drop(ex);
    hyperwm_compositor::event::event_bus::bus()
        .events
        .start
        .emit(());
    assert!(executor().pin().first_exec_dispatched());
    assert!(executor().pin().exec_once_queue().is_empty());
    assert!(wait_until(TIMEOUT, || started.exists()));
    hyperwm_compositor::event::event_bus::bus()
        .events
        .exit
        .emit(());
    assert!(wait_until(TIMEOUT, || stopped.exists()));
    assert!(executor().pin().exec_shutdown_queue().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
    hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER.reset();
    stop_manager();
    drop(env);
}

#[test]
fn prop_refresher_collects_flags_until_the_event_loop_runs_them() {
    use hyperwm_compositor::config::supplementary::prop_refresher::prop_refresher::*;
    let r = refresher().pin();
    r.schedule_refresh(REFRESH_LAYOUTS);
    r.schedule_refresh(REFRESH_BLUR_FB);
    // no event loop manager: collected, not scheduled
    assert_eq!(r.props_tripped(), REFRESH_LAYOUTS | REFRESH_BLUR_FB);
    assert!(!r.scheduled());
    assert_eq!(r.execute_scheduled_refresh_immediately(), 1);
}

#[test]
fn a_thread_that_exits_with_the_manager_set_does_not_abort() {
    // A thread that ends with Config::mgr() still set (a test that panics
    // during startup, say) drops the manager during thread-local
    // destruction: the watcher's descriptors and the Lua engine go with the
    // thread, and the process lives on.
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let env = LuaEnv::new("lists-thread-exit");
            env.write_main("hyperwm.config{ general = { border_size = 3 } }\n");
            let m = start_manager(&env);
            assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 3);
            assert!(mgr().is_some());
            drop(m);
            // no stop_manager(): the thread-local destructors drop it
        });
        assert!(handle.join().is_ok());

        // the same with a panic during startup
        let handle = scope.spawn(|| {
            let env = LuaEnv::new("lists-thread-panic");
            let _m = start_manager(&env);
            panic!("a startup failure with the manager set");
        });
        assert!(handle.join().is_err());
    });

    // the process lives on, and a manager starts again
    let env = LuaEnv::new("lists-thread-after");
    env.write_main("hyperwm.config{ general = { border_size = 4 } }\n");
    let m = start_manager(&env);
    assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 4);
    drop(m);
    stop_manager();
}

#[test]
fn binds_and_gestures_reach_shell_dispatchers() {
    use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
    use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
    use hyperwm_compositor::shared_defs::DispatchResult;
    use std::cell::RefCell;
    use std::rc::Rc;

    // hyperwm-embed's Host::register_dispatcher: "a dispatcher ... that key
    // bindings, gestures, hyperctl dispatch and Host::dispatch can call".
    let env = LuaEnv::new("lists-shell");
    keybinds_mgr().set(make_unique(KeybindManager::new()));
    let mut src = Source::new(&env);
    src.add(r#"hyperwm.bind{ keys = "SUPER + A", dispatcher = "shellmenu", arg = "apps, grid" }"#);
    let later = src.add(r#"hyperwm.bind{ keys = "SUPER + B", dispatcher = "shelllater" }"#);
    let spaced = src.add(r#"hyperwm.bind{ keys = "SUPER + C", dispatcher = "shell later" }"#);
    let workspace = src.add(r#"hyperwm.bind{ keys = "SUPER + D", dispatcher = "workspace" }"#);
    src.add(
        r#"hyperwm.gesture{ fingers = 4, direction = "up", action = "dispatcher", dispatcher = "shellmenu" }"#,
    );
    let later_gesture = src.add(
        r#"hyperwm.gesture{ fingers = 3, direction = "down", action = "dispatcher", dispatcher = "shelllater" }"#,
    );
    src.write(&env);

    // a dispatcher the shell registered before the load
    let calls = Rc::new(RefCell::new(Vec::new()));
    let c2 = calls.clone();
    registry()
        .register(
            "shellmenu",
            Rc::new(move |arg: &str| {
                c2.borrow_mut().push(arg.to_string());
                DispatchResult::default()
            }),
            DispatcherOrigin::Shell,
        )
        .unwrap();

    // without an embedded shell, only registered names are accepted
    let m = start_manager(&env);
    let errors = m.get_errors();
    let binds = keybinds_mgr().pin().registry().binds();
    assert_eq!(binds.len(), 1, "{errors}");
    assert_eq!(binds[0].metadata().handler, "shellmenu");
    assert!(binds[0].invoke().success);
    assert_eq!(*calls.borrow(), ["apps, grid"]);
    assert!(
        src.has(
            &errors,
            later,
            r#"bind: Invalid dispatcher, requested "shelllater" does not exist"#
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            spaced,
            r#"bind: Invalid dispatcher, requested "shell later" does not exist"#
        ),
        "{errors}"
    );
    // built-ins keep their argument grammar
    assert!(
        src.has(
            &errors,
            workspace,
            "bind: workspace: 'workspace' is required"
        ),
        "{errors}"
    );
    assert_eq!(trackpad_gestures().pin().gestures().len(), 1, "{errors}");
    assert!(
        src.has(
            &errors,
            later_gesture,
            r#"gesture: Invalid dispatcher, requested "shelllater" does not exist"#
        ),
        "{errors}"
    );

    // with an embedded shell, which registers its dispatchers once the
    // compositor is up, a name that is no built-in is resolved when it runs
    G_COMPOSITOR.set(make_unique(Compositor::new(true)));
    hyperwm_compositor::config::supplementary::jeremy::jeremy::flush_cached_cfg_path();
    let factory: hyperwm_embed::ShellFactory =
        Rc::new(|| -> Box<dyn hyperwm_embed::Shell> { unreachable!("not started") });
    G_COMPOSITOR.pin().embedded_shell.set(Some(factory));
    m.reload();
    let errors = m.get_errors();
    let binds = keybinds_mgr().pin().registry().binds();
    assert_eq!(binds.len(), 2, "{errors}");
    assert_eq!(binds[1].metadata().handler, "shelllater");
    // not registered (yet): the error when the bind runs
    let r = binds[1].invoke();
    assert!(!r.success);
    assert_eq!(
        r.error,
        r#"Invalid dispatcher, requested "shelllater" does not exist"#
    );
    assert!(
        src.has(
            &errors,
            spaced,
            r#"bind: Invalid dispatcher, requested "shell later" does not exist"#
        ),
        "{errors}"
    );
    assert!(
        src.has(
            &errors,
            workspace,
            "bind: workspace: 'workspace' is required"
        ),
        "{errors}"
    );
    assert_eq!(trackpad_gestures().pin().gestures().len(), 2, "{errors}");

    drop(binds);
    drop(m);
    stop_manager();
    registry().unregister_origin(DispatcherOrigin::Shell);
    G_COMPOSITOR.reset();
}
