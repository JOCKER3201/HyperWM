// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The entry lists of hyperwm.lua (hyperwm-config schema::lists and luaconf::list_specs): the configuration manager assembles each list from the files of the committed generation (crate::config::manager) and converts every entry to a dictionary (`a{sv}`) of its fields; each entry is checked field by field and the result goes where the setting belongs.
// An entry's source info is the `file:line` of the call that made it.
// A field absent from an entry takes the default of the list layout (crates/config/src/schema/lists.rs) before the checks run on the value; a required field that is absent is reported as a missing field, and the entry is skipped.
// An empty string for `bezier`/`spring` (animations) and `style` counts as absent (the layout's empty value).
// The nesting of submaps is the `submap` and `submap_reset` fields of each bind.
// Binds and gestures run dispatchers in the classic syntax through the dispatcher registry; the dispatcher and its argument are checked with hyperwm-config's `dispatchers::validate`. A dispatcher the embedded shell registers (hyperwm-embed's `Host::register_dispatcher`, which binds and gestures can call) parses its own argument; as the shell registers its dispatchers only once the compositor is up, after the first load, a name that is no built-in is accepted when the compositor embeds a shell and resolved when the bind runs (`check_dispatcher`).
// `exec` entries: `when = "start"` is a command queued once, at the first load; `reload` is run at every load, after the commit (the manager spawns it once the generation is live); `shutdown` is a command queued again at every load.
// Named curves still merge; there are no rule objects to return to a scripting host.
// The runtime layer's operations of a list (crate::config::runtime) follow the files' entries (`effective_entries`); their source info is `<source>:<list>#<id>`. `reapply_list` loads one list again at run time (with the lists that share its state) without a full reload, and applies the list to what already exists: the connected input devices are configured again, the existing workspaces take the workspace rules (layout, gaps, decorations, persistent workspaces), and the emergency binds of the last load stay.

use std::collections::BTreeSet;
use std::rc::Rc;

use hypertk_gvariant::Variant;
use hypertk_luaconf::stage::Identity;
use hyperwm_config::macros::STRVAL_EMPTY;
use hyperwm_config::schema::lists::{ListKey, list_key};
use hyperwm_utils::animation::animation_manager::SpringCurve;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Up, make_shared, make_unique};
use hyperwm_utils::upcast;

use super::manager::{DeviceConfig, LuaConfigManager};
use super::runtime::{RuntimeListOp, canonical_keys};
use super::typed_values::{
    ConfigBool, ConfigCssGap, ConfigExpressionVec2, ConfigFloat, ConfigGradient, ConfigInt,
    ConfigString, ConfigVec2, IConfigValue, ParseError, ParseErrorCode, is_string_variant,
    is_table_variant, table_elements, table_pairs, unwrap_variant, variant_bool, variant_integer,
    variant_number, variant_string, variant_to_integer,
};
use crate::animation::animation_manager::mgr as animation_mgr;
use crate::compositor::G_COMPOSITOR;
use crate::config::config_manager::IConfigManager;
use crate::config::dispatchers::registry::registry as dispatcher_registry;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::config::shared::monitor::parser::MonitorRuleParser;
use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::config::supplementary::executor::executor::{ExecRequest, executor};
use crate::config::supplementary::prop_refresher::prop_refresher::{
    REFRESH_INPUT_DEVICES, REFRESH_MONITOR_STATES, REFRESH_RULES, REFRESH_WINDOW_STATES, refresher,
};
use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::desktop::rule::effect::effect_container::EffectStorage;
use crate::desktop::rule::engine::rule_engine;
use crate::desktop::rule::layer_rule::layer_rule::LayerRule;
use crate::desktop::rule::layer_rule::layer_rule_effect_container::*;
use crate::desktop::rule::rule::{IRule, match_prop_from_string};
use crate::desktop::rule::window_rule::window_rule::WindowRule;
use crate::desktop::rule::window_rule::window_rule_effect_container::*;
use crate::helpers::string::string_utils::cmp_case_insensitive;
use crate::helpers::transfer_function;
use crate::input::keys::MODIFIER_NONE;
use crate::keybinds::bind::*;
use crate::keybinds::manager::ensure_mgr as ensure_keybinds_mgr;
use crate::keybinds::resolver::mod_mask_from_string;
use crate::log;
use crate::managers::input::trackpad::gesture_types::TrackpadGestureDirection;
use crate::managers::input::trackpad::gestures::close_gesture::CloseTrackpadGesture;
use crate::managers::input::trackpad::gestures::cursor_zoom_gesture::CursorZoomTrackpadGesture;
use crate::managers::input::trackpad::gestures::dispatcher_gesture::DispatcherGesture;
use crate::managers::input::trackpad::gestures::float_gesture::FloatTrackpadGesture;
use crate::managers::input::trackpad::gestures::fullscreen_gesture::FullscreenTrackpadGesture;
use crate::managers::input::trackpad::gestures::i_trackpad_gesture::ITrackpadGesture;
use crate::managers::input::trackpad::gestures::move_gesture::MoveTrackpadGesture;
use crate::managers::input::trackpad::gestures::resize_gesture::ResizeTrackpadGesture;
use crate::managers::input::trackpad::gestures::scroll_move_gesture::ScrollMoveTrackpadGesture;
use crate::managers::input::trackpad::gestures::special_workspace_gesture::SpecialWorkspaceGesture;
use crate::managers::input::trackpad::gestures::workspace_swipe_gesture::WorkspaceSwipeGesture;
use crate::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};

type ValueBox = Up<dyn IConfigValue>;

fn boxed<T: IConfigValue + hyperwm_utils::memory::Object + 'static>(v: T) -> ValueBox {
    upcast!(make_unique(v), dyn IConfigValue)
}

// --- descriptor tables ----------------------------------------------------------

/// The description of a window rule effect: its name and value constructor.
pub struct WindowRuleEffectDesc {
    pub name: &'static str,
    pub factory: fn() -> ValueBox,
    pub effect: EffectStorage,
}

macro_rules! wdesc {
    ($name:expr, $factory:expr, $effect:expr) => {
        WindowRuleEffectDesc {
            name: $name,
            factory: $factory,
            effect: $effect,
        }
    };
}

pub static WINDOW_RULE_EFFECT_DESCS: &[WindowRuleEffectDesc] = &[
    wdesc!(
        "float",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_FLOAT
    ),
    wdesc!(
        "tile",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_TILE
    ),
    wdesc!(
        "fullscreen",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_FULLSCREEN
    ),
    wdesc!(
        "maximize",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_MAXIMIZE
    ),
    wdesc!(
        "center",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_CENTER
    ),
    wdesc!(
        "pseudo",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_PSEUDO
    ),
    wdesc!(
        "no_initial_focus",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NOINITIALFOCUS
    ),
    wdesc!(
        "pin",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_PIN
    ),
    wdesc!(
        "fullscreen_state",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_FULLSCREENSTATE
    ),
    wdesc!(
        "move",
        || boxed(ConfigExpressionVec2::default()),
        WINDOW_RULE_EFFECT_MOVE
    ),
    wdesc!(
        "size",
        || boxed(ConfigExpressionVec2::default()),
        WINDOW_RULE_EFFECT_SIZE
    ),
    wdesc!(
        "monitor",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_MONITOR
    ),
    wdesc!(
        "workspace",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_WORKSPACE
    ),
    wdesc!(
        "group",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_GROUP
    ),
    wdesc!(
        "suppress_event",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_SUPPRESSEVENT
    ),
    wdesc!(
        "content",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_CONTENT
    ),
    wdesc!(
        "no_close_for",
        || boxed(ConfigInt::with_default(0)),
        WINDOW_RULE_EFFECT_NOCLOSEFOR
    ),
    wdesc!(
        "scrolling_width",
        || boxed(ConfigFloat::with_default(0.0)),
        WINDOW_RULE_EFFECT_SCROLLING_WIDTH
    ),
    wdesc!(
        "rounding",
        || boxed(ConfigInt::ranged(0, 0, 100)),
        WINDOW_RULE_EFFECT_ROUNDING
    ),
    wdesc!(
        "border_size",
        || boxed(ConfigInt::with_default(0)),
        WINDOW_RULE_EFFECT_BORDER_SIZE
    ),
    wdesc!(
        "rounding_power",
        || boxed(ConfigFloat::ranged(2.0, 1.0, 10.0)),
        WINDOW_RULE_EFFECT_ROUNDING_POWER
    ),
    wdesc!(
        "scroll_mouse",
        || boxed(ConfigFloat::ranged(1.0, 0.01, 10.0)),
        WINDOW_RULE_EFFECT_SCROLL_MOUSE
    ),
    wdesc!(
        "scroll_touchpad",
        || boxed(ConfigFloat::ranged(1.0, 0.01, 10.0)),
        WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD
    ),
    wdesc!(
        "animation",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_ANIMATION
    ),
    wdesc!(
        "idle_inhibit",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_IDLE_INHIBIT
    ),
    wdesc!(
        "opacity",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_OPACITY
    ),
    wdesc!(
        "tag",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_TAG
    ),
    wdesc!(
        "max_size",
        || boxed(ConfigExpressionVec2::default()),
        WINDOW_RULE_EFFECT_MAX_SIZE
    ),
    wdesc!(
        "min_size",
        || boxed(ConfigExpressionVec2::default()),
        WINDOW_RULE_EFFECT_MIN_SIZE
    ),
    wdesc!(
        "border_color",
        || boxed(ConfigGradient::new(
            hyperwm_config::helpers::color::ColorRgba::from_hex(0xFF000000)
        )),
        WINDOW_RULE_EFFECT_BORDER_COLOR
    ),
    wdesc!(
        "persistent_size",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_PERSISTENT_SIZE
    ),
    wdesc!(
        "allows_input",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_ALLOWS_INPUT
    ),
    wdesc!(
        "dim_around",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_DIM_AROUND
    ),
    wdesc!(
        "decorate",
        || boxed(ConfigBool::new(true)),
        WINDOW_RULE_EFFECT_DECORATE
    ),
    wdesc!(
        "focus_on_activate",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_FOCUS_ON_ACTIVATE
    ),
    wdesc!(
        "keep_aspect_ratio",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_KEEP_ASPECT_RATIO
    ),
    wdesc!(
        "nearest_neighbor",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NEAREST_NEIGHBOR
    ),
    wdesc!(
        "no_anim",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_ANIM
    ),
    wdesc!(
        "no_blur",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_BLUR
    ),
    wdesc!(
        "no_dim",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_DIM
    ),
    wdesc!(
        "no_focus",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_FOCUS
    ),
    wdesc!(
        "no_follow_mouse",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_FOLLOW_MOUSE
    ),
    wdesc!(
        "no_max_size",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_MAX_SIZE
    ),
    wdesc!(
        "no_shadow",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_SHADOW
    ),
    wdesc!(
        "no_glow",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_GLOW
    ),
    wdesc!(
        "no_wobble",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_WOBBLE
    ),
    wdesc!(
        "no_shortcuts_inhibit",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_SHORTCUTS_INHIBIT
    ),
    wdesc!(
        "opaque",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_OPAQUE
    ),
    wdesc!(
        "force_rgbx",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_FORCE_RGBX
    ),
    wdesc!(
        "sync_fullscreen",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_SYNC_FULLSCREEN
    ),
    wdesc!(
        "immediate",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_IMMEDIATE
    ),
    wdesc!(
        "xray",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_XRAY
    ),
    wdesc!(
        "render_unfocused",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_RENDER_UNFOCUSED
    ),
    wdesc!(
        "no_screen_share",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_SCREEN_SHARE
    ),
    wdesc!(
        "no_vrr",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_VRR
    ),
    wdesc!(
        "no_auto_hdr",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_AUTO_HDR
    ),
    wdesc!(
        "stay_focused",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_STAY_FOCUSED
    ),
    wdesc!(
        "confine_pointer",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_CONFINE_POINTER
    ),
    wdesc!(
        "no_xdg_drags",
        || boxed(ConfigBool::new(false)),
        WINDOW_RULE_EFFECT_NO_XDG_DRAGS
    ),
    wdesc!(
        "tonemap",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_TONEMAP
    ),
    // Sends an X11 window to a kiosk output (docs/KIOSK.md section 4).
    wdesc!(
        "kiosk",
        || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        WINDOW_RULE_EFFECT_KIOSK
    ),
];

/// Whether an effect takes an expression vector.
fn is_expression_effect(effect: EffectStorage) -> bool {
    matches!(
        effect,
        WINDOW_RULE_EFFECT_MOVE
            | WINDOW_RULE_EFFECT_SIZE
            | WINDOW_RULE_EFFECT_MAX_SIZE
            | WINDOW_RULE_EFFECT_MIN_SIZE
    )
}

/// The description of a layer rule effect: its name and value constructor.
pub struct LayerRuleEffectDesc {
    pub name: &'static str,
    pub factory: fn() -> ValueBox,
    pub effect: EffectStorage,
}

pub static LAYER_RULE_EFFECT_DESCS: &[LayerRuleEffectDesc] = &[
    LayerRuleEffectDesc {
        name: "no_anim",
        factory: || boxed(ConfigBool::new(false)),
        effect: LAYER_RULE_EFFECT_NO_ANIM,
    },
    LayerRuleEffectDesc {
        name: "blur",
        factory: || boxed(ConfigBool::new(false)),
        effect: LAYER_RULE_EFFECT_BLUR,
    },
    LayerRuleEffectDesc {
        name: "blur_popups",
        factory: || boxed(ConfigBool::new(false)),
        effect: LAYER_RULE_EFFECT_BLUR_POPUPS,
    },
    LayerRuleEffectDesc {
        name: "ignore_alpha",
        factory: || boxed(ConfigFloat::ranged(0.0, 0.0, 1.0)),
        effect: LAYER_RULE_EFFECT_IGNORE_ALPHA,
    },
    LayerRuleEffectDesc {
        name: "dim_around",
        factory: || boxed(ConfigBool::new(false)),
        effect: LAYER_RULE_EFFECT_DIM_AROUND,
    },
    LayerRuleEffectDesc {
        name: "xray",
        factory: || boxed(ConfigBool::new(false)),
        effect: LAYER_RULE_EFFECT_XRAY,
    },
    LayerRuleEffectDesc {
        name: "animation",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        effect: LAYER_RULE_EFFECT_ANIMATION,
    },
    LayerRuleEffectDesc {
        name: "order",
        factory: || boxed(ConfigInt::with_default(0)),
        effect: LAYER_RULE_EFFECT_ORDER,
    },
    LayerRuleEffectDesc {
        name: "above_lock",
        factory: || boxed(ConfigInt::ranged(0, 0, 2)),
        effect: LAYER_RULE_EFFECT_ABOVE_LOCK,
    },
    LayerRuleEffectDesc {
        name: "no_screen_share",
        factory: || boxed(ConfigBool::new(false)),
        effect: LAYER_RULE_EFFECT_NO_SCREEN_SHARE,
    },
];

/// The description of a field of a monitor entry.
pub struct MonitorFieldDesc {
    pub name: &'static str,
    pub factory: fn() -> ValueBox,
    pub apply: fn(&dyn IConfigValue, &mut MonitorRuleParser) -> bool,
}

fn gap_to_reserved(v: &dyn IConfigValue) -> ReservedArea {
    match v.data() {
        hyperwm_config::config_value::ConfigData::CssGap(gap) => ReservedArea::from_sides(
            gap.top as f64,
            gap.right as f64,
            gap.bottom as f64,
            gap.left as f64,
        ),
        _ => ReservedArea::default(),
    }
}

fn str_of(v: &dyn IConfigValue) -> String {
    v.as_string()
}

fn bool_of(v: &dyn IConfigValue) -> bool {
    v.as_int() != 0
}

pub static MONITOR_FIELDS: &[MonitorFieldDesc] = &[
    MonitorFieldDesc {
        name: "mode",
        factory: || boxed(ConfigString::with_default("preferred")),
        apply: |v, p| p.parse_mode(&str_of(v)),
    },
    MonitorFieldDesc {
        name: "position",
        factory: || boxed(ConfigString::with_default("auto")),
        apply: |v, p| p.parse_position(&str_of(v), false),
    },
    MonitorFieldDesc {
        name: "scale",
        factory: || boxed(ConfigString::with_default("auto")),
        apply: |v, p| p.parse_scale(&str_of(v)),
    },
    MonitorFieldDesc {
        name: "reserved",
        factory: || boxed(ConfigCssGap::with_default(0)),
        apply: |v, p| p.set_reserved(&gap_to_reserved(v)),
    },
    MonitorFieldDesc {
        name: "reserved_area",
        factory: || boxed(ConfigCssGap::with_default(0)),
        apply: |v, p| p.set_reserved(&gap_to_reserved(v)),
    },
    MonitorFieldDesc {
        name: "disabled",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, p| {
            p.rule().disabled = bool_of(v);
            true
        },
    },
    MonitorFieldDesc {
        name: "transform",
        factory: || boxed(ConfigInt::ranged(0, 0, 7)),
        apply: |v, p| {
            p.rule().transform = hyperwm_protocols::wayland::WlOutputTransform(v.as_int() as u32);
            true
        },
    },
    MonitorFieldDesc {
        name: "mirror",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, p| {
            p.set_mirror(&str_of(v));
            true
        },
    },
    MonitorFieldDesc {
        name: "bitdepth",
        factory: || boxed(ConfigInt::with_default(8)),
        apply: |v, p| {
            p.rule().enable_10bit = v.as_int() == 10;
            true
        },
    },
    MonitorFieldDesc {
        name: "cm",
        factory: || boxed(ConfigString::with_default("srgb")),
        apply: |v, p| p.parse_cm(&str_of(v)),
    },
    MonitorFieldDesc {
        name: "sdr_eotf",
        factory: || boxed(ConfigString::with_default("default")),
        apply: |v, p| {
            p.rule().sdr_eotf = transfer_function::from_string(&str_of(v));
            true
        },
    },
    MonitorFieldDesc {
        name: "sdrbrightness",
        factory: || boxed(ConfigFloat::with_default(1.0)),
        apply: |v, p| {
            p.rule().sdr_brightness = v.as_float();
            true
        },
    },
    MonitorFieldDesc {
        name: "sdrsaturation",
        factory: || boxed(ConfigFloat::with_default(1.0)),
        apply: |v, p| {
            p.rule().sdr_saturation = v.as_float();
            true
        },
    },
    MonitorFieldDesc {
        name: "vrr",
        factory: || boxed(ConfigInt::ranged(-1, -1, 3)),
        apply: |v, p| {
            let vrr = v.as_int() as i32;
            p.rule().vrr = if vrr < 0 { None } else { Some(vrr) };
            true
        },
    },
    MonitorFieldDesc {
        name: "icc",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, p| p.parse_icc(&str_of(v)),
    },
    MonitorFieldDesc {
        name: "supports_wide_color",
        factory: || boxed(ConfigInt::ranged(0, -1, 1)),
        apply: |v, p| {
            p.rule().supports_wide_color = v.as_int() as i32;
            true
        },
    },
    MonitorFieldDesc {
        name: "supports_hdr",
        factory: || boxed(ConfigInt::ranged(0, -1, 1)),
        apply: |v, p| {
            p.rule().supports_hdr = v.as_int() as i32;
            true
        },
    },
    MonitorFieldDesc {
        name: "sdr_min_luminance",
        factory: || boxed(ConfigFloat::with_default(0.2)),
        apply: |v, p| {
            p.rule().sdr_min_luminance = v.as_float();
            true
        },
    },
    MonitorFieldDesc {
        name: "sdr_max_luminance",
        factory: || boxed(ConfigInt::with_default(80)),
        apply: |v, p| {
            p.rule().sdr_max_luminance = v.as_int() as i32;
            true
        },
    },
    MonitorFieldDesc {
        name: "min_luminance",
        factory: || boxed(ConfigFloat::with_default(-1.0)),
        apply: |v, p| {
            p.rule().min_luminance = v.as_float();
            true
        },
    },
    MonitorFieldDesc {
        name: "max_luminance",
        factory: || boxed(ConfigInt::with_default(-1)),
        apply: |v, p| {
            p.rule().max_luminance = v.as_int() as i32;
            true
        },
    },
    MonitorFieldDesc {
        name: "max_avg_luminance",
        factory: || boxed(ConfigInt::with_default(-1)),
        apply: |v, p| {
            p.rule().max_avg_luminance = v.as_int() as i32;
            true
        },
    },
    // The kiosk fields (docs/KIOSK.md section 3).
    MonitorFieldDesc {
        name: "kiosk",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, p| {
            p.rule().kiosk = bool_of(v);
            true
        },
    },
    MonitorFieldDesc {
        name: "kiosk_exec",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, p| {
            p.rule().kiosk_exec = str_of(v);
            true
        },
    },
    MonitorFieldDesc {
        name: "kiosk_over_lock",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, p| {
            p.rule().kiosk_over_lock = bool_of(v);
            true
        },
    },
];

/// The description of a field of a workspace rule entry.
pub struct WorkspaceRuleFieldDesc {
    pub name: &'static str,
    pub factory: fn() -> ValueBox,
    pub apply: fn(&dyn IConfigValue, &mut WorkspaceRule, &LuaConfigManager),
}

fn gap_of(v: &dyn IConfigValue) -> hyperwm_config::shared::complex::complex_data_types::CssGapData {
    match v.data() {
        hyperwm_config::config_value::ConfigData::CssGap(gap) => gap,
        _ => Default::default(),
    }
}

pub static WORKSPACE_RULE_FIELDS: &[WorkspaceRuleFieldDesc] = &[
    WorkspaceRuleFieldDesc {
        name: "monitor",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, r, _| r.monitor = str_of(v),
    },
    WorkspaceRuleFieldDesc {
        name: "default",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, r, _| r.is_default = Some(bool_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "persistent",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, r, _| r.is_persistent = Some(bool_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "gaps_in",
        factory: || boxed(ConfigCssGap::with_default(5)),
        apply: |v, r, _| r.gaps_in = Some(gap_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "gaps_out",
        factory: || boxed(ConfigCssGap::with_default(20)),
        apply: |v, r, _| r.gaps_out = Some(gap_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "float_gaps",
        factory: || boxed(ConfigCssGap::with_default(0)),
        apply: |v, r, _| r.float_gaps = Some(gap_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "border_size",
        factory: || boxed(ConfigInt::with_default(-1)),
        apply: |v, r, _| r.border_size = Some(v.as_int()),
    },
    WorkspaceRuleFieldDesc {
        name: "no_border",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, r, _| r.no_border = Some(bool_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "no_rounding",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, r, _| r.no_rounding = Some(bool_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "decorate",
        factory: || boxed(ConfigBool::new(true)),
        apply: |v, r, _| r.decorate = Some(bool_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "no_shadow",
        factory: || boxed(ConfigBool::new(false)),
        apply: |v, r, _| r.no_shadow = Some(bool_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "on_created_empty",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, r, mgr| {
            // TODO: Remove this rule later
            mgr.warn_deprecated(
                "on_created_empty workspace rule".into(),
                "on_created_empty is deprecated and will be removed".into(),
            );
            r.on_created_empty_run_cmd = Some(str_of(v));
        },
    },
    WorkspaceRuleFieldDesc {
        name: "default_name",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, r, _| r.default_name = Some(str_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "layout",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, r, _| r.layout = Some(str_of(v)),
    },
    WorkspaceRuleFieldDesc {
        name: "animation",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
        apply: |v, r, _| r.animation_style = Some(str_of(v)),
    },
];

/// The description of a device field.
pub struct FieldDesc {
    pub name: &'static str,
    pub factory: fn() -> ValueBox,
}

pub static DEVICE_FIELDS: &[FieldDesc] = &[
    FieldDesc {
        name: "sensitivity",
        factory: || boxed(ConfigFloat::ranged(0.0, -1.0, 1.0)),
    },
    FieldDesc {
        name: "accel_profile",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "rotation",
        factory: || boxed(ConfigInt::ranged(0, 0, 359)),
    },
    FieldDesc {
        name: "kb_file",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "kb_layout",
        factory: || boxed(ConfigString::with_default("us")),
    },
    FieldDesc {
        name: "kb_variant",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "kb_options",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "kb_rules",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "kb_model",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "repeat_rate",
        factory: || boxed(ConfigInt::ranged(25, 0, 200)),
    },
    FieldDesc {
        name: "repeat_delay",
        factory: || boxed(ConfigInt::ranged(600, 0, 2000)),
    },
    FieldDesc {
        name: "natural_scroll",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "tap_button_map",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "numlock_by_default",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "resolve_binds_by_sym",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "disable_while_typing",
        factory: || boxed(ConfigBool::new(true)),
    },
    FieldDesc {
        name: "clickfinger_behavior",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "middle_button_emulation",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "tap_to_click",
        factory: || boxed(ConfigBool::new(true)),
    },
    FieldDesc {
        name: "tap_and_drag",
        factory: || boxed(ConfigBool::new(true)),
    },
    FieldDesc {
        name: "drag_lock",
        factory: || boxed(ConfigInt::ranged(0, 0, 2)),
    },
    FieldDesc {
        name: "left_handed",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "scroll_method",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "scroll_button",
        factory: || boxed(ConfigInt::ranged(0, 0, 300)),
    },
    FieldDesc {
        name: "scroll_button_lock",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "scroll_points",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "scroll_factor",
        factory: || boxed(ConfigFloat::ranged(1.0, 0.0, 100.0)),
    },
    FieldDesc {
        name: "transform",
        factory: || boxed(ConfigInt::with_default(-1)),
    },
    FieldDesc {
        name: "output",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
    FieldDesc {
        name: "enabled",
        factory: || boxed(ConfigBool::new(true)),
    },
    FieldDesc {
        name: "region_position",
        factory: || {
            boxed(ConfigVec2::new(
                hyperwm_config::shared::types::Vec2 { x: 0.0, y: 0.0 },
                None,
            ))
        },
    },
    FieldDesc {
        name: "absolute_region_position",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "region_size",
        factory: || {
            boxed(ConfigVec2::new(
                hyperwm_config::shared::types::Vec2 { x: 0.0, y: 0.0 },
                None,
            ))
        },
    },
    FieldDesc {
        name: "relative_input",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "active_area_position",
        factory: || {
            boxed(ConfigVec2::new(
                hyperwm_config::shared::types::Vec2 { x: 0.0, y: 0.0 },
                None,
            ))
        },
    },
    FieldDesc {
        name: "active_area_size",
        factory: || {
            boxed(ConfigVec2::new(
                hyperwm_config::shared::types::Vec2 { x: 0.0, y: 0.0 },
                None,
            ))
        },
    },
    FieldDesc {
        name: "flip_x",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "flip_y",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "drag_3fg",
        factory: || boxed(ConfigInt::ranged(0, 0, 2)),
    },
    FieldDesc {
        name: "keybinds",
        factory: || boxed(ConfigBool::new(true)),
    },
    FieldDesc {
        name: "share_states",
        factory: || boxed(ConfigInt::ranged(0, 0, 2)),
    },
    FieldDesc {
        name: "release_pressed_on_close",
        factory: || boxed(ConfigBool::new(false)),
    },
    FieldDesc {
        name: "tags",
        factory: || boxed(ConfigString::with_default(STRVAL_EMPTY)),
    },
];

// --- entries -------------------------------------------------------------------

/// One list entry: its source info and its fields in order.
#[derive(Clone, Debug)]
pub struct ListEntry {
    pub source_info: String,
    pub fields: Vec<(String, Variant)>,
}

impl ListEntry {
    /// The value of a field, looked through `v`.
    pub fn get(&self, name: &str) -> Option<&Variant> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| unwrap_variant(v))
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}

/// The value of a field, or its layout default when absent.
fn field_or_default(key: &ListKey, entry: &ListEntry, name: &str) -> Option<Variant> {
    if let Some(v) = entry.get(name) {
        return Some(v.clone());
    }
    let f = key.field(name)?;
    let default = f.default?;
    let ty = hypertk_gvariant::VariantType::new(f.gvariant_type).ok();
    Variant::parse(default, ty.as_ref()).ok()
}

/// Parses a table field that may take its layout default.
fn parse_field(
    key: &ListKey,
    entry: &ListEntry,
    field: &str,
    parser: &dyn IConfigValue,
) -> ParseError {
    let Some(v) = field_or_default(key, entry, field) else {
        return ParseError::new(
            ParseErrorCode::BadValue,
            format!("missing required field \"{field}\""),
        );
    };

    let mut err = parser.parse(&v);
    if err.error_code != ParseErrorCode::Ok {
        err.message = format!("field \"{field}\": {}", err.message);
    }
    err
}

/// A field that must be present.
pub fn parse_table_field(entry: &ListEntry, field: &str, parser: &dyn IConfigValue) -> ParseError {
    let Some(v) = entry.get(field) else {
        return ParseError::new(
            ParseErrorCode::BadValue,
            format!("missing required field \"{field}\""),
        );
    };

    let mut err = parser.parse(v);
    if err.error_code != ParseErrorCode::Ok {
        err.message = format!("field \"{field}\": {}", err.message);
    }
    err
}

/// The entries the files of the committed generation give a list key (the
/// assembled list, converted by the configuration manager).
pub fn read_entries(mgr: &LuaConfigManager, key: &ListKey) -> Result<Vec<ListEntry>, String> {
    Ok(mgr.file_entries(key.key))
}

/// The plain values of an entry's fields (for the list's identity).
fn entry_values(entry: &ListEntry) -> Vec<(String, hypertk_luaconf::value::Value)> {
    entry
        .fields
        .iter()
        .map(|(k, v)| (k.clone(), variant_to_value(unwrap_variant(v))))
        .collect()
}

/// The identity of an entry of a list key (spec 2.5), `None` when the list
/// gives the entry none.
pub fn entry_identity(key: &ListKey, entry: &ListEntry) -> Option<Identity> {
    let spec = hyperwm_config::luaconf::list_spec(key.key)?;
    (spec.identity)(&entry_values(entry)).ok().flatten()
}

/// Whether an identity has every field of `wanted` with the same value.
pub fn identity_matches(identity: &Identity, wanted: &Identity) -> bool {
    wanted
        .0
        .iter()
        .all(|(k, v)| identity.0.get(k).is_some_and(|x| x == v))
}

/// A GVariant value as a plain Lua value (integers, numbers, strings,
/// booleans, arrays as lists, dictionaries with string keys as maps).
pub fn variant_to_value(v: &Variant) -> hypertk_luaconf::value::Value {
    use hypertk_luaconf::value::Value;
    let v = unwrap_variant(v);
    if let Some(b) = variant_bool(v) {
        return Value::Bool(b);
    }
    if let Some(i) = variant_integer(v) {
        return Value::Int(i);
    }
    if let Some(f) = v.as_f64() {
        return Value::Float(f);
    }
    if let Some(s) = v.as_str() {
        return Value::Str(s.to_string());
    }
    if is_table_variant(v) {
        let pairs = table_pairs(v);
        if !pairs.is_empty() {
            return Value::Map(
                pairs
                    .into_iter()
                    .map(|(k, x)| (k, variant_to_value(x)))
                    .collect(),
            );
        }
        return Value::List(
            table_elements(v)
                .unwrap_or_default()
                .into_iter()
                .map(variant_to_value)
                .collect(),
        );
    }
    Value::Nil
}

/// Loads every list, in the order of the layout.
pub fn load_lists(mgr: &LuaConfigManager) {
    executor().pin().clear_exec_shutdown();

    for (name, f) in [
        (
            "monitors",
            load_monitors as fn(&LuaConfigManager, &ListKey, ListEntry),
        ),
        ("devices", load_device),
        ("binds", load_bind),
        ("curves", load_curve),
        ("animations", load_animation),
        ("gestures", load_gesture),
        ("window-rules", load_window_rule),
        ("layer-rules", load_layer_rule),
        ("workspace-rules", load_workspace_rule),
        ("env", load_env),
        ("exec", load_exec),
        ("permissions", load_permission),
    ] {
        load_list(mgr, name, f);
    }
}

type Loader = fn(&LuaConfigManager, &ListKey, ListEntry);

/// Loads the effective entries of one list.
fn load_list(mgr: &LuaConfigManager, name: &str, f: Loader) {
    let key = list_key(name).expect("every list of the layout");
    match effective_entries(mgr, key) {
        Ok(entries) => {
            for e in entries {
                f(mgr, key, e);
            }
        }
        Err(e) => mgr.add_error(e),
    }
}

/// Whether an entry is a bind of these canonical keys.
fn bind_has_keys(entry: &ListEntry, keys: &[String]) -> bool {
    entry
        .get("keys")
        .and_then(variant_string)
        .is_some_and(|k| canonical_keys(&k) == keys)
}

/// The entries of a list with the runtime layer applied: the files'
/// entries, then the runtime operations in effective order (an added entry
/// is appended; an unbind removes the binds of its keys before it, a remove
/// the entries before it whose identity matches, a reset every entry before
/// it).
pub fn effective_entries(mgr: &LuaConfigManager, key: &ListKey) -> Result<Vec<ListEntry>, String> {
    let ops = mgr.runtime_ops_of(key.key);
    let mut entries = match read_entries(mgr, key) {
        Ok(e) => e,
        Err(e) if ops.is_empty() => return Err(e),
        Err(e) => {
            mgr.add_error(e);
            Vec::new()
        }
    };
    for op in ops {
        match &op.op {
            RuntimeListOp::Add { entry, .. } => entries.push(ListEntry {
                source_info: op.source_info(),
                fields: table_pairs(unwrap_variant(entry))
                    .into_iter()
                    .map(|(k, v)| (k, v.clone()))
                    .collect(),
            }),
            RuntimeListOp::Unbind { keys } => {
                let keys = canonical_keys(keys);
                entries.retain(|e| !bind_has_keys(e, &keys));
            }
            RuntimeListOp::Remove { identity } => {
                entries.retain(|e| {
                    !entry_identity(key, e).is_some_and(|id| identity_matches(&id, identity))
                });
            }
            RuntimeListOp::Reset => entries.clear(),
        }
    }
    Ok(entries)
}

/// Loads one list again at run time, with the lists that share its state:
/// the target state is cleared and the effective entries are loaded
/// (`curves` and `animations` together, `window-rules` and `layer-rules`
/// together, keeping the rules that did not come from the lists). The lists
/// a keyword cannot change (`env`, `exec`, `permissions`) are not
/// re-applied.
pub fn reapply_list(mgr: &LuaConfigManager, list: &str) {
    match list {
        "monitors" => {
            monitor_rule_mgr().pin().clear();
            load_list(mgr, "monitors", load_monitors);
            if !mgr.is_first_launch() {
                let rules = monitor_rule_mgr().pin();
                rules.schedule_reload();
                rules.ensure_monitor_status();
                rules.ensure_vrr(None);
            }
        }
        "devices" => {
            let old = mgr.device_configs.take();
            drop(old);
            load_list(mgr, "devices", load_device);
            // the connected devices take their new configuration (as after
            // a full reload)
            if !mgr.is_first_launch() {
                refresher().pin().schedule_refresh(REFRESH_INPUT_DEVICES);
            }
        }
        "binds" => {
            if let Some(kb) = crate::keybinds::manager::mgr().try_pin() {
                kb.clear_binds();
            }
            load_list(mgr, "binds", load_bind);
            // the emergency binds of the last load stay until a reload
            mgr.restore_emergency_binds();
        }
        "curves" | "animations" => {
            animation_tree().pin().reset();
            load_list(mgr, "curves", load_curve);
            load_list(mgr, "animations", load_animation);
        }
        "gestures" => {
            trackpad_gestures().pin().clear_gestures();
            load_list(mgr, "gestures", load_gesture);
        }
        "window-rules" | "layer-rules" => {
            for rule in mgr.config_rules.take() {
                rule_engine().unregister_rule(&rule);
            }
            let old_window = mgr.named_window_rules.take();
            drop(old_window);
            let old_layer = mgr.named_layer_rules.take();
            drop(old_layer);
            load_list(mgr, "window-rules", load_window_rule);
            load_list(mgr, "layer-rules", load_layer_rule);
            rule_engine().update_all_rules();
        }
        "workspace-rules" => {
            workspace_rule_mgr().pin().clear();
            load_list(mgr, "workspace-rules", load_workspace_rule);
            if !mgr.is_first_launch() {
                workspace_rules_changed();
            }
        }
        _ => {}
    }
}

/// The existing workspaces follow the workspace rules after the rule list
/// was re-applied at run time, as after a full reload: each workspace takes
/// the layout its rule names, every output's workspaces are laid out again
/// with their rule's gaps, the windows take the rule's decorations, and the
/// persistent workspaces of the rules are created.
fn workspace_rules_changed() {
    use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

    // At shutdown nothing is laid out again.
    if G_COMPOSITOR
        .try_pin()
        .is_some_and(|c| c.is_shutting_down.get())
    {
        return;
    }
    crate::layout::supplementary::workspace_algo_matcher::algo_matcher().update_workspace_layouts();
    if let Some(layout) = crate::layout::layout_manager::G_LAYOUT_MANAGER.try_pin() {
        for monitor in crate::state::monitor_state::monitor_state().monitors() {
            if !monitor.valid() {
                continue;
            }
            layout.invalidate_monitor_geometries(monitor.clone());
            if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                renderer.damage_monitor(&monitor);
            }
        }
    }
    crate::state::workspace::placement_controller::placement_controller()
        .ensure_persistent_workspaces_present(
            hyperwm_utils::memory::Sp::null(),
            &|ws, mon, no_warp| {
                crate::state::workspace::placement_controller::placement_controller()
                    .move_workspace_to_monitor(&ws, &mon, no_warp, true, true);
            },
        );
    refresher().pin().schedule_refresh(REFRESH_WINDOW_STATES);
}

/// The type names used in the type error messages.
fn idx_type(v: Option<&Variant>) -> &'static str {
    match v {
        None => "no value",
        Some(v) if variant_string(v).is_some() => "string",
        Some(v) if variant_bool(v).is_some() => "bool",
        Some(v) if is_table_variant(v) => "table",
        Some(v) if variant_number(v).is_some() => "number",
        Some(_) => "?",
    }
}

/// Checks the string.
fn check_string(v: Option<&Variant>) -> Result<String, String> {
    match v.and_then(variant_string) {
        Some(s) => Ok(s),
        None => Err(format!("expected string, got {}", idx_type(v))),
    }
}

/// The message with its source info.
fn config_error(mgr: &LuaConfigManager, entry: &ListEntry, s: String) {
    mgr.add_error(format!("{}: {}", entry.source_info, s));
}

// --- monitor ------------------------------------------------------------------

fn load_monitors(mgr: &LuaConfigManager, _key: &ListKey, entry: ListEntry) {
    let source_info = &entry.source_info;

    let Some(output) = entry.get("output").and_then(variant_string) else {
        mgr.add_error(format!(
            "{source_info}: monitor: 'output' field is required and must be a string"
        ));
        return;
    };

    let mut parser = MonitorRuleParser::new(&output);

    if let Some(existing) = monitor_rule_mgr()
        .pin()
        .all()
        .into_iter()
        .find(|r| r.name == output)
    {
        *parser.rule() = existing;
    }

    for (key, value) in &entry.fields {
        if key == "output" {
            continue;
        }

        let Some(desc) = MONITOR_FIELDS.iter().find(|d| d.name == key) else {
            mgr.add_error(format!("{source_info}: monitor: unknown field '{key}'"));
            continue;
        };

        let val = (desc.factory)();
        let err = val.parse(value);
        if !err.is_ok() {
            mgr.add_error(format!(
                "{source_info}: monitor: field '{key}': {}",
                err.message
            ));
        } else if !(desc.apply)(&*val, &mut parser) {
            mgr.add_error(format!(
                "{source_info}: monitor: error applying field '{key}'"
            ));
        }
    }

    monitor_rule_mgr().pin().add(parser.into_rule());

    refresher().pin().schedule_refresh(REFRESH_MONITOR_STATES);
}

// --- device -------------------------------------------------------------------

fn load_device(mgr: &LuaConfigManager, _key: &ListKey, entry: ListEntry) {
    let source_info = &entry.source_info;

    let Some(dev_name) = entry.get("name").and_then(variant_string) else {
        mgr.add_error(format!(
            "{source_info}: device: 'name' field is required and must be a string"
        ));
        return;
    };
    let dev_name = dev_name.replace(' ', "-");

    for (key, value) in &entry.fields {
        if key == "name" {
            continue;
        }

        let Some(desc) = DEVICE_FIELDS.iter().find(|d| d.name == key) else {
            mgr.add_error(format!("{source_info}: device: unknown field '{key}'"));
            continue;
        };

        let val = (desc.factory)();
        let err = val.parse(value);
        if !err.is_ok() {
            mgr.add_error(format!(
                "{source_info}: device: field '{key}': {}",
                err.message
            ));
        } else {
            mgr.device_configs.with_mut(|d| {
                d.entry(dev_name.clone())
                    .or_insert_with(DeviceConfig::new)
                    .values
                    .insert(key.clone(), val);
            });
        }
    }

    refresher().pin().schedule_refresh(REFRESH_INPUT_DEVICES);
}

// --- bind ----------------------------------------------------------------------

/// Parses the key string.
pub fn parse_key_string(value: &str) -> Result<Vec<String>, String> {
    let list = hyperwm_utils::string::VarList2::new_str(value, 0, '+', true, true);
    let mut keys = Vec::with_capacity(list.size());

    for entry in list.iter() {
        let key = hyperwm_utils::string::trim(entry).to_string();
        if key.is_empty() {
            return Err("Empty key in key list".into());
        }

        keys.push(key);
    }

    if keys.is_empty() {
        return Err("A bind requires a key".into());
    }

    // check duplicates
    for (i, k) in keys.iter().enumerate() {
        for (j, k2) in keys.iter().enumerate() {
            if i == j {
                continue;
            }

            if cmp_case_insensitive(k, k2) {
                return Err("Repeated key in the key string".into());
            }
        }
    }

    Ok(keys)
}

/// Checks the dispatcher of a bind or a gesture action: a built-in with its
/// argument grammar; a dispatcher registered by the embedded shell with any
/// argument (the shell parses it). Any other name is an "Invalid
/// dispatcher" error, except when the compositor embeds a shell: the shell
/// registers its dispatchers once the compositor is up, after the first
/// load, so the name is resolved by the registry when the bind runs.
pub fn check_dispatcher(dispatcher: &str, arg: &str) -> Result<(), String> {
    if hyperwm_config::dispatchers::lookup(dispatcher).is_some() {
        return hyperwm_config::dispatchers::validate(dispatcher, arg);
    }
    // A name the shell can register (Host::register_dispatcher's rule).
    let registrable = !dispatcher.is_empty() && !dispatcher.chars().any(char::is_whitespace);
    if registrable && dispatcher_registry().contains(dispatcher) {
        return Ok(());
    }
    let embeds_shell =
        G_COMPOSITOR.valid() && G_COMPOSITOR.pin().embedded_shell.with(|s| s.is_some());
    if registrable && embeds_shell {
        log!(
            Info,
            "[cfg] dispatcher \"{}\" is not registered yet; it is looked up when it runs (the embedded shell registers its dispatchers once it is up)",
            dispatcher
        );
        return Ok(());
    }
    hyperwm_config::dispatchers::validate(dispatcher, arg)
}

/// A bind that runs a classic dispatcher through the registry.
pub fn make_dispatcher_bind(
    display_keys: &str,
    dispatcher: &str,
    arg: &str,
    flags: BindFlags,
    args: ExtraBindArgs,
    submap: &str,
    submap_reset: &str,
) -> Result<Bind, String> {
    let keys = parse_key_string(display_keys)?;
    let mut args = args;
    args.metadata.display_key = display_keys.to_string();
    args.metadata.handler = dispatcher.to_string();
    args.metadata.argument = arg.to_string();
    args.metadata.submap = submap.to_string();
    args.metadata.submap_reset = submap_reset.to_string();

    let d = dispatcher.to_string();
    let a = arg.to_string();
    let callback: BindCallback = Rc::new(move || {
        let r = dispatcher_registry().dispatch(&d, &a);
        BindResult {
            pass_event: r.pass_event,
            success: r.success,
            error: r.error,
            follow_up: BindFollowUp::None,
        }
    });

    Bind::make(keys, flags, Some(callback), args)
}

fn load_bind(mgr: &LuaConfigManager, key: &ListKey, entry: ListEntry) {
    let display_keys = match check_string(entry.get("keys")) {
        Ok(s) => s,
        Err(e) => return config_error(mgr, &entry, format!("bind: field 'keys': {e}")),
    };

    if let Err(e) = parse_key_string(&display_keys) {
        return config_error(
            mgr,
            &entry,
            format!("bind: failed to parse key string: {e}"),
        );
    }

    let dispatcher = match check_string(entry.get("dispatcher")) {
        Ok(s) => s,
        Err(e) => return config_error(mgr, &entry, format!("bind: dispatcher: {e}")),
    };
    let arg = field_or_default(key, &entry, "arg")
        .and_then(|v| variant_string(&v))
        .unwrap_or_default();

    if let Err(e) = check_dispatcher(&dispatcher, &arg) {
        return config_error(mgr, &entry, format!("bind: {e}"));
    }

    let submap = field_or_default(key, &entry, "submap")
        .and_then(|v| variant_string(&v))
        .unwrap_or_default();
    let submap_reset = field_or_default(key, &entry, "submap_reset")
        .and_then(|v| variant_string(&v))
        .unwrap_or_default();

    if display_keys == "catchall" && submap.is_empty() {
        return config_error(
            mgr,
            &entry,
            "bind: catchall keybinds are only allowed in submaps.".into(),
        );
    }

    // any value but `false` counts as set
    let get_bool = |field: &str| -> bool {
        match field_or_default(key, &entry, field) {
            None => false,
            Some(v) => variant_bool(&v) != Some(false),
        }
    };

    let mut flags: BindFlags = 0;
    let mut args = ExtraBindArgs::default();

    let repeating = get_bool("repeating");
    let locked = get_bool("locked");
    let release = get_bool("release");
    let non_consuming = get_bool("non_consuming");
    let auto_consuming = get_bool("auto_consuming");
    let transparent = get_bool("transparent");
    let ignore_mods = get_bool("ignore_mods");
    let dont_inhibit = get_bool("dont_inhibit");
    let long_press = get_bool("long_press");
    let universal = get_bool("submap_universal");
    let mouse = get_bool("mouse");

    flags |= if repeating { BIND_FLAG_REPEAT } else { 0 };
    flags |= if locked { BIND_FLAG_LOCKED } else { 0 };
    flags |= if release { BIND_FLAG_RELEASE } else { 0 };
    flags |= if non_consuming {
        BIND_FLAG_NON_CONSUMING
    } else {
        0
    };
    flags |= if auto_consuming {
        BIND_FLAG_AUTO_CONSUMING
    } else {
        0
    };
    flags |= if transparent {
        BIND_FLAG_TRANSPARENT
    } else {
        0
    };
    flags |= if ignore_mods {
        BIND_FLAG_IGNORE_MODS
    } else {
        0
    };
    flags |= if dont_inhibit {
        BIND_FLAG_DONT_INHIBIT
    } else {
        0
    };
    flags |= if long_press { BIND_FLAG_LONG_PRESS } else { 0 };
    flags |= if universal {
        BIND_FLAG_SUBMAP_UNIVERSAL
    } else {
        0
    };
    flags |= if mouse { BIND_FLAG_MOUSE } else { 0 };

    match entry.get("description") {
        Some(v) => match variant_string(v) {
            Some(s) if !s.is_empty() => args.metadata.description = Some(s),
            Some(_) => {}
            None => config_error(
                mgr,
                &entry,
                "bind: field 'description' must be a string".into(),
            ),
        },
        None => {
            if let Some(v) = entry.get("desc") {
                match variant_string(v) {
                    Some(s) => args.metadata.description = Some(s),
                    None => config_error(mgr, &entry, "bind: field 'desc' must be a string".into()),
                }
            }
        }
    }

    let mut click = false;
    let mut drag = false;

    if get_bool("click") {
        click = true;
        flags |= BIND_FLAG_RELEASE;
    }

    if get_bool("drag") {
        drag = true;
        flags |= BIND_FLAG_RELEASE;
    }

    if click && drag {
        return config_error(mgr, &entry, "bind: click and drag are exclusive".into());
    }

    if (long_press || (flags & BIND_FLAG_RELEASE) != 0) && repeating {
        return config_error(
            mgr,
            &entry,
            "bind: long_press / release is incompatible with repeat".into(),
        );
    }

    if mouse && (repeating || (flags & BIND_FLAG_RELEASE) != 0 || locked) {
        return config_error(mgr, &entry, "bind: mouse is exclusive".into());
    }

    flags |= if click { BIND_FLAG_CLICK } else { 0 };
    flags |= if drag { BIND_FLAG_DRAG } else { 0 };

    let inclusive = get_bool("device_inclusive");
    let device_list: BTreeSet<String> = field_or_default(key, &entry, "device_list")
        .and_then(|v| {
            table_elements(&v).map(|e| e.into_iter().filter_map(variant_string).collect())
        })
        .unwrap_or_default();
    if entry.has("device_list") || entry.has("device_inclusive") {
        flags |= if inclusive {
            BIND_FLAG_DEVICE_INCLUSIVE
        } else {
            0
        };
        args.devices = device_list;
    }
    flags |= if get_bool("allow_input_capture") {
        BIND_FLAG_ALLOW_INPUT_CAPTURE
    } else {
        0
    };

    if display_keys == "catchall" {
        flags |= BIND_FLAG_CATCH_ALL;
    }

    let bind = match make_dispatcher_bind(
        &display_keys,
        &dispatcher,
        &arg,
        flags,
        args,
        &submap,
        &submap_reset,
    ) {
        Ok(b) => b,
        Err(e) => return config_error(mgr, &entry, format!("bind: failed to create bind: {e}")),
    };

    let enabled = field_or_default(key, &entry, "enabled")
        .and_then(|v| variant_bool(&v))
        .unwrap_or(true);
    bind.set_enabled(enabled);

    // `ensure_keybinds_mgr` creates the keybind manager on first use (the compositor's startup makes the same call).
    ensure_keybinds_mgr().pin().add_bind(bind);
}

// --- curve ----------------------------------------------------------------------

fn load_curve(mgr: &LuaConfigManager, key: &ListKey, entry: ListEntry) {
    let name_parser = ConfigString::with_default("");
    let name_err = parse_table_field(&entry, "name", &name_parser);
    if !name_err.is_ok() {
        return config_error(
            mgr,
            &entry,
            format!("curve: field 'name' must be a string: {}", name_err.message),
        );
    }

    let name = name_parser.parsed();

    let type_parser = ConfigString::with_default("");
    let type_err = parse_table_field(&entry, "type", &type_parser);
    if !type_err.is_ok() {
        return config_error(
            mgr,
            &entry,
            format!("curve(\"{name}\"): {}", type_err.message),
        );
    }

    let curve_type = type_parser.parsed();

    if curve_type == "bezier" {
        let points = field_or_default(key, &entry, "points");
        let Some(points) = points.filter(is_table_variant) else {
            return config_error(
                mgr,
                &entry,
                format!(
                    "curve(\"{name}\"): missing or invalid \"points\" field, expected a table of two points"
                ),
            );
        };
        let points = table_elements(&points).unwrap_or_default();

        if points.len() != 2 {
            return config_error(
                mgr,
                &entry,
                format!(
                    "curve(\"{name}\"): \"points\" must contain exactly 2 points, e.g. {{ {{0, 0}}, {{1, 1}} }}"
                ),
            );
        }

        let mut coords = [0.0f32; 4];
        for (pt, point) in points.iter().enumerate() {
            let pt = pt + 1;
            let comps = table_elements(point).filter(|c| c.len() == 2);
            let Some(comps) = comps else {
                return config_error(
                    mgr,
                    &entry,
                    format!(
                        "curve(\"{name}\"): point {pt} must be a table of 2 numbers, e.g. {{0.25, 0.1}}"
                    ),
                );
            };

            for (comp, v) in comps.iter().enumerate() {
                let coord_parser = ConfigFloat::ranged(0.0, -1.0, 2.0);
                let coord_err = coord_parser.parse(v);
                if !coord_err.is_ok() {
                    return config_error(
                        mgr,
                        &entry,
                        format!(
                            "curve(\"{name}\"): point {pt}[{}]: {}",
                            comp + 1,
                            coord_err.message
                        ),
                    );
                }
                coords[((pt - 1) * 2) + comp] = coord_parser.parsed();
            }
        }

        animation_mgr().pin().add_bezier_with_name(
            name,
            &Vector2D::new(coords[0] as f64, coords[1] as f64),
            &Vector2D::new(coords[2] as f64, coords[3] as f64),
        );
    } else if curve_type == "spring" {
        let mut curve = SpringCurve::default();

        let read = |field: &str, alias: Option<&str>| -> Option<f64> {
            let v = entry
                .get(field)
                .or_else(|| alias.and_then(|a| entry.get(a)))
                .cloned()
                .or_else(|| field_or_default(key, &entry, field));
            v.and_then(|v| variant_number(&v))
        };

        let Some(stiffness) = read("stiffness", None) else {
            return config_error(
                mgr,
                &entry,
                format!("curve(\"{name}\"): stiffness expects a number"),
            );
        };
        curve.stiffness = stiffness as f32;
        if curve.stiffness <= 0.5 {
            return config_error(
                mgr,
                &entry,
                format!("curve(\"{name}\"): stiffness expects a number >= 0.5"),
            );
        }

        // Old typo form, please add a deprecation notice if you ever plan on removing these
        let Some(damping) = read("damping", Some("dampening")) else {
            return config_error(
                mgr,
                &entry,
                format!("curve(\"{name}\"): damping expects a number"),
            );
        };
        curve.damping = damping as f32;
        if curve.damping <= 0.5 {
            return config_error(
                mgr,
                &entry,
                format!("curve(\"{name}\"): damping expects a number >= 0.5"),
            );
        }

        let Some(mass) = read("mass", None) else {
            return config_error(
                mgr,
                &entry,
                format!("curve(\"{name}\"): mass expects a number"),
            );
        };
        curve.mass = mass as f32;
        if curve.mass <= 0.5 {
            return config_error(
                mgr,
                &entry,
                format!("curve(\"{name}\"): mass expects a number >= 0.5"),
            );
        }

        animation_mgr().pin().add_spring_with_name(name, &curve);
    } else {
        config_error(
            mgr,
            &entry,
            format!(
                r#"curve("{name}"): unknown curve type "{curve_type}", expected "bezier" or "spring""#
            ),
        );
    }
}

// --- animation ------------------------------------------------------------------

fn non_empty_field(entry: &ListEntry, name: &str) -> Option<Variant> {
    let v = entry.get(name)?;
    if is_string_variant(v) && variant_string(v).is_some_and(|s| s.is_empty()) {
        return None;
    }
    Some(v.clone())
}

fn load_animation(mgr: &LuaConfigManager, key: &ListKey, entry: ListEntry) {
    let leaf_parser = ConfigString::with_default("");
    let leaf_err = parse_table_field(&entry, "leaf", &leaf_parser);
    if !leaf_err.is_ok() {
        return config_error(mgr, &entry, format!("animation: {}", leaf_err.message));
    }

    let leaf = leaf_parser.parsed();

    if !animation_tree().pin().node_exists(&leaf) {
        return config_error(
            mgr,
            &entry,
            format!("animation: no such animation leaf \"{leaf}\""),
        );
    }

    let enabled_parser = ConfigBool::new(true);
    let enabled_err = parse_field(key, &entry, "enabled", &enabled_parser);
    if !enabled_err.is_ok() {
        return config_error(
            mgr,
            &entry,
            format!("animation(\"{leaf}\"): {}", enabled_err.message),
        );
    }

    let enabled = enabled_parser.parsed();

    if !enabled {
        animation_tree()
            .pin()
            .set_config_for_node(&leaf, false, 1.0, "default", "");
        return;
    }

    let speed_parser = ConfigFloat::ranged(0.0, 0.0, 100.0);
    let speed_err = parse_field(key, &entry, "speed", &speed_parser);
    if !speed_err.is_ok() {
        return config_error(
            mgr,
            &entry,
            format!("animation(\"{leaf}\"): {}", speed_err.message),
        );
    }

    let speed = speed_parser.parsed();

    if speed <= 0.0 {
        return config_error(
            mgr,
            &entry,
            format!("animation(\"{leaf}\"): speed must be greater than 0"),
        );
    }

    let curve_name;

    if let Some(v) = non_empty_field(&entry, "bezier") {
        let bezier_parser = ConfigString::with_default("");
        let bezier_err = bezier_parser.parse(&v);
        if !bezier_err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!(
                    "animation(\"{leaf}\"): field \"bezier\": {}",
                    bezier_err.message
                ),
            );
        }

        let bezier_name = bezier_parser.parsed();

        if !animation_mgr().pin().bezier_exists(&bezier_name) {
            return config_error(
                mgr,
                &entry,
                format!(r#"animation("{leaf}"): no such bezier "{bezier_name}""#),
            );
        }

        curve_name = bezier_name;
    } else if let Some(v) = non_empty_field(&entry, "spring") {
        let spring_parser = ConfigString::with_default("");
        let spring_err = spring_parser.parse(&v);
        if !spring_err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!(
                    "animation(\"{leaf}\"): field \"spring\": {}",
                    spring_err.message
                ),
            );
        }

        let spring_name = spring_parser.parsed();

        if !animation_mgr().pin().spring_exists(&spring_name) {
            return config_error(
                mgr,
                &entry,
                format!(r#"animation("{leaf}"): no such spring "{spring_name}""#),
            );
        }

        curve_name = format!("spring:{spring_name}");
    } else {
        return config_error(
            mgr,
            &entry,
            format!(r#"animation("{leaf}"): bezier or spring is required"#),
        );
    }

    let mut style = String::new();
    if let Some(v) = non_empty_field(&entry, "style") {
        let style_parser = ConfigString::with_default("");
        let style_err = style_parser.parse(&v);
        if !style_err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!(
                    r#"animation("{leaf}"): field "style": {}"#,
                    style_err.message
                ),
            );
        }
        style = style_parser.parsed();
    }

    if !style.is_empty() {
        let err = animation_mgr()
            .pin()
            .style_valid_in_config_var(&leaf, &style);
        if !err.is_empty() {
            return config_error(mgr, &entry, format!("animation(\"{leaf}\"): {err}"));
        }
    }

    animation_tree()
        .pin()
        .set_config_for_node(&leaf, true, speed, &curve_name, &style);
}

// --- gesture --------------------------------------------------------------------

fn load_gesture(mgr: &LuaConfigManager, key: &ListKey, entry: ListEntry) {
    let fingers_parser = ConfigInt::ranged(0, 2, 9);
    let fingers_err = parse_table_field(&entry, "fingers", &fingers_parser);
    if !fingers_err.is_ok() {
        return config_error(mgr, &entry, format!("gesture: {}", fingers_err.message));
    }

    let finger_count = fingers_parser.parsed() as usize;

    let dir_parser = ConfigString::with_default("");
    let dir_err = parse_table_field(&entry, "direction", &dir_parser);
    if !dir_err.is_ok() {
        return config_error(mgr, &entry, format!("gesture: {}", dir_err.message));
    }

    let tg = trackpad_gestures().pin();
    let direction = tg.dir_for_string(&dir_parser.parsed());
    if direction == TrackpadGestureDirection::None {
        return config_error(
            mgr,
            &entry,
            format!("gesture: invalid direction \"{}\"", dir_parser.parsed()),
        );
    }

    let action_string = |name: &str| -> Result<String, ()> {
        let Some(v) = entry.get(name) else {
            return Ok(String::new());
        };
        let p = ConfigString::with_default("");
        let err = p.parse(v);
        if !err.is_ok() {
            config_error(
                mgr,
                &entry,
                format!("gesture: field \"{name}\": {}", err.message),
            );
            return Err(());
        }
        Ok(p.parsed())
    };

    let Ok(zoom_level) = action_string("zoom_level") else {
        return;
    };
    let Ok(workspace_name) = action_string("workspace_name") else {
        return;
    };
    let Ok(mode) = action_string("mode") else {
        return;
    };

    let mut mod_mask = MODIFIER_NONE;
    if let Some(v) = entry.get("mods") {
        let p = ConfigString::with_default("");
        let err = p.parse(v);
        if !err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!("gesture: field \"mods\": {}", err.message),
            );
        }
        mod_mask = mod_mask_from_string(&p.parsed());
    }

    let mut delta_scale = 1.0f32;
    if let Some(v) = entry.get("scale") {
        let p = ConfigFloat::ranged(1.0, -10.0, 10.0);
        let err = p.parse(v);
        if !err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!("gesture: field \"scale\": {}", err.message),
            );
        }
        delta_scale = p.parsed();
        // must be [-10.F, -0.1F] ∪ [0.1F, 10.F]
        // < -10 and >10 checks are made above
        if delta_scale > -0.1 && delta_scale < 0.1 {
            return config_error(
                mgr,
                &entry,
                format!(
                    "gesture: field \"scale\": value must be between -10 and -0.1 or between 0.1 and 10 - It's currently: {delta_scale}"
                ),
            );
        }
    }

    let mut disable_inhibit = false;
    if let Some(v) = entry.get("disable_inhibit") {
        let p = ConfigBool::new(false);
        let err = p.parse(v);
        if !err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!("gesture: field \"disable_inhibit\": {}", err.message),
            );
        }
        disable_inhibit = p.parsed();
    }

    let action_parser = ConfigString::with_default("");
    let action_err = parse_table_field(&entry, "action", &action_parser);
    if !action_err.is_ok() {
        return config_error(mgr, &entry, format!("gesture: {}", action_err.message));
    }

    let action = action_parser.parsed();

    let gesture: Up<dyn ITrackpadGesture> = match action.as_str() {
        "workspace" => upcast!(
            make_unique(WorkspaceSwipeGesture::new()),
            dyn ITrackpadGesture
        ),
        "resize" => upcast!(
            make_unique(ResizeTrackpadGesture::new()),
            dyn ITrackpadGesture
        ),
        "move" => upcast!(
            make_unique(MoveTrackpadGesture::new()),
            dyn ITrackpadGesture
        ),
        "special" => upcast!(
            SpecialWorkspaceGesture::create(&workspace_name),
            dyn ITrackpadGesture
        ),
        "close" => upcast!(
            make_unique(CloseTrackpadGesture::new()),
            dyn ITrackpadGesture
        ),
        "float" => upcast!(
            make_unique(FloatTrackpadGesture::new(&mode)),
            dyn ITrackpadGesture
        ),
        "fullscreen" => upcast!(
            make_unique(FullscreenTrackpadGesture::new(&mode)),
            dyn ITrackpadGesture
        ),
        "cursor_zoom" | "cursorZoom" => {
            upcast!(
                make_unique(CursorZoomTrackpadGesture::new(&zoom_level, &mode)),
                dyn ITrackpadGesture
            )
        }
        "scroll_move" => upcast!(
            make_unique(ScrollMoveTrackpadGesture::new()),
            dyn ITrackpadGesture
        ),
        "dispatcher" => {
            let dispatcher = field_or_default(key, &entry, "dispatcher")
                .and_then(|v| variant_string(&v))
                .unwrap_or_default();
            let arg = field_or_default(key, &entry, "arg")
                .and_then(|v| variant_string(&v))
                .unwrap_or_default();
            if let Err(e) = check_dispatcher(&dispatcher, &arg) {
                return config_error(mgr, &entry, format!("gesture: {e}"));
            }
            upcast!(
                make_unique(DispatcherGesture::new(&dispatcher, &arg)),
                dyn ITrackpadGesture
            )
        }
        "unset" => {
            if let Err(e) = tg.remove_gesture(
                finger_count,
                direction,
                mod_mask,
                delta_scale,
                disable_inhibit,
            ) {
                config_error(mgr, &entry, format!("gesture: {e}"));
            }
            return;
        }
        _ => {
            return config_error(mgr, &entry, format!("gesture: unknown action \"{action}\""));
        }
    };

    if let Err(e) = tg.add_gesture(
        gesture,
        finger_count,
        direction,
        mod_mask,
        delta_scale,
        disable_inhibit,
    ) {
        config_error(mgr, &entry, format!("gesture: {e}"));
    }
}

// --- rules -------------------------------------------------------------------------

pub fn rule_value_to_string(v: &Variant) -> Result<String, String> {
    if let Some(b) = variant_bool(v) {
        return Ok(if b { "true".into() } else { "false".into() });
    }

    if let Some(i) = variant_integer(v) {
        return Ok(i.to_string());
    }

    if let Some(n) = variant_number(v).filter(|_| !is_string_variant(v)) {
        // Fixed notation with six decimals.
        return Ok(format!("{n:.6}"));
    }

    if let Some(s) = variant_string(v) {
        return Ok(s);
    }

    Err("value must be a string, bool, or number".into())
}

/// Adds the window rule effect.
pub fn add_window_rule_effect(
    v: &Variant,
    desc: &WindowRuleEffectDesc,
    rule: &WindowRule,
) -> Result<(), String> {
    if is_expression_effect(desc.effect) {
        let val = ConfigExpressionVec2::default();
        let err = val.parse(v);
        if !err.is_ok() {
            return Err(err.message);
        }
        return rule.add_effect_expr(desc.effect, &val.parsed());
    }

    let val = (desc.factory)();
    let err = val.parse(v);

    if !err.is_ok() {
        let allow_legacy_string =
            desc.effect == WINDOW_RULE_EFFECT_BORDER_COLOR && variant_string(v).is_some();
        if !allow_legacy_string {
            return Err(err.message);
        }

        return rule.add_effect(desc.effect, &variant_string(v).unwrap_or_default());
    }

    rule.add_effect(desc.effect, &val.to_string())
}

/// A rule of the effects in `table`, null
/// when it has none.
pub fn build_rule_from_table(
    table: &Variant,
) -> Result<hyperwm_utils::memory::Sp<WindowRule>, String> {
    let rule = make_shared(WindowRule::new(""));
    let mut has_rule_effects = false;

    for (key, v) in table_pairs(table) {
        let key = if key == "floating" {
            "float".to_string()
        } else {
            key
        };

        let Some(desc) = WINDOW_RULE_EFFECT_DESCS.iter().find(|d| d.name == key) else {
            let Some(dynamic_effect) = window_effects().get(&key) else {
                return Err(format!("build_rule_from_table: unknown effect '{key}'"));
            };

            let val = rule_value_to_string(v)
                .map_err(|e| format!("build_rule_from_table: effect '{key}': {e}"))?;
            rule.add_effect(dynamic_effect, &val)
                .map_err(|e| format!("build_rule_from_table: effect '{key}': {e}"))?;
            has_rule_effects = true;
            continue;
        };

        add_window_rule_effect(v, desc, &rule)
            .map_err(|e| format!("build_rule_from_table: effect '{key}': {e}"))?;

        has_rule_effects = true;
    }

    if !has_rule_effects {
        return Ok(hyperwm_utils::memory::Sp::null());
    }

    Ok(rule)
}

fn load_window_rule(mgr: &LuaConfigManager, _key: &ListKey, entry: ListEntry) {
    let source_info = entry.source_info.clone();

    let name = entry
        .get("name")
        .and_then(variant_string)
        .unwrap_or_default();
    let enabled = entry.get("enabled").and_then(variant_bool).unwrap_or(true);

    let existing = if name.is_empty() {
        None
    } else {
        mgr.named_window_rules.with(|r| r.get(&name).cloned())
    };
    let rule = match existing {
        Some(r) => r,
        None => {
            let r = make_shared(WindowRule::new(&name));
            if !name.is_empty() {
                mgr.named_window_rules
                    .with_mut(|m| m.insert(name.clone(), r.clone()));
            }
            rule_engine().register_rule(upcast!(r.clone(), dyn IRule));
            mgr.config_rules.push(upcast!(r.clone(), dyn IRule));
            r
        }
    };
    rule.set_enabled(enabled);

    if let Some(m) = entry.get("match").filter(|m| is_table_variant(m)) {
        for (match_key, v) in table_pairs(m) {
            let match_val = if let Some(b) = variant_bool(v) {
                if b {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            } else if variant_number(v).is_some() && !is_string_variant(v) {
                variant_to_integer(v).to_string()
            } else if let Some(s) = variant_string(v) {
                s
            } else {
                mgr.add_error(format!(
                    "{source_info}: window rule: match value for '{match_key}' must be string, bool, or number"
                ));
                continue;
            };
            match match_prop_from_string(&match_key) {
                Some(prop) => rule.register_match(prop, &match_val),
                None => mgr.add_error(format!(
                    "{source_info}: window rule: unknown match property '{match_key}'"
                )),
            }
        }
    }

    for (key, value) in &entry.fields {
        if key == "name" || key == "enabled" || key == "match" {
            continue;
        }
        let value = unwrap_variant(value);

        let Some(desc) = WINDOW_RULE_EFFECT_DESCS.iter().find(|d| d.name == key) else {
            let Some(dynamic_effect) = window_effects().get(key) else {
                mgr.add_error(format!("{source_info}: window rule: unknown field '{key}'"));
                continue;
            };

            match rule_value_to_string(value) {
                Err(e) => mgr.add_error(format!("{source_info}: window rule: field '{key}': {e}")),
                Ok(val) => {
                    if let Err(e) = rule.add_effect(dynamic_effect, &val) {
                        mgr.add_error(format!("{source_info}: window rule: field '{key}': {e}"));
                    }
                }
            }
            continue;
        };

        if let Err(e) = add_window_rule_effect(value, desc, &rule) {
            mgr.add_error(format!("{source_info}: window rule: field '{key}': {e}"));
        }
    }

    refresher().pin().schedule_refresh(REFRESH_WINDOW_STATES);
}

fn load_layer_rule(mgr: &LuaConfigManager, _key: &ListKey, entry: ListEntry) {
    let source_info = entry.source_info.clone();

    let name = entry
        .get("name")
        .and_then(variant_string)
        .unwrap_or_default();
    let enabled = entry.get("enabled").and_then(variant_bool).unwrap_or(true);

    let existing = if name.is_empty() {
        None
    } else {
        mgr.named_layer_rules.with(|r| r.get(&name).cloned())
    };
    let rule = match existing {
        Some(r) => r,
        None => {
            let r = make_shared(LayerRule::new(&name));
            if !name.is_empty() {
                mgr.named_layer_rules
                    .with_mut(|m| m.insert(name.clone(), r.clone()));
            }
            rule_engine().register_rule(upcast!(r.clone(), dyn IRule));
            mgr.config_rules.push(upcast!(r.clone(), dyn IRule));
            r
        }
    };
    rule.set_enabled(enabled);

    if let Some(m) = entry.get("match").filter(|m| is_table_variant(m)) {
        for (match_key, v) in table_pairs(m) {
            let match_val = if let Some(b) = variant_bool(v) {
                if b {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            } else if let Some(s) = variant_string(v) {
                s
            } else {
                mgr.add_error(format!(
                    "{source_info}: layer rule: match value for '{match_key}' must be string or bool"
                ));
                continue;
            };
            match match_prop_from_string(&match_key) {
                Some(prop) => rule.register_match(prop, &match_val),
                None => mgr.add_error(format!(
                    "{source_info}: layer rule: unknown match property '{match_key}'"
                )),
            }
        }
    }

    for (key, value) in &entry.fields {
        if key == "name" || key == "enabled" || key == "match" {
            continue;
        }
        let value = unwrap_variant(value);

        let Some(desc) = LAYER_RULE_EFFECT_DESCS.iter().find(|d| d.name == key) else {
            let Some(dynamic_effect) = layer_effects().get(key) else {
                mgr.add_error(format!("{source_info}: layer rule: unknown field '{key}'"));
                continue;
            };

            match rule_value_to_string(value) {
                Err(e) => mgr.add_error(format!("{source_info}: layer rule: field '{key}': {e}")),
                Ok(val) => {
                    if let Err(e) = rule.add_effect(dynamic_effect, &val) {
                        mgr.add_error(format!("{source_info}: layer rule: field '{key}': {e}"));
                    }
                }
            }
            continue;
        };

        let val = (desc.factory)();
        let err = val.parse(value);
        if !err.is_ok() {
            mgr.add_error(format!(
                "{source_info}: layer rule: field '{key}': {}",
                err.message
            ));
        } else {
            let s = val.to_string();
            if let Err(e) = rule.add_effect(desc.effect, &s) {
                mgr.add_error(format!("{source_info}: layer rule: field '{key}': {e}"));
            }
        }
    }

    refresher().pin().schedule_refresh(REFRESH_RULES);
}

fn load_workspace_rule(mgr: &LuaConfigManager, _key: &ListKey, entry: ListEntry) {
    let source_info = entry.source_info.clone();

    let Some(ws_str) = entry.get("workspace").and_then(variant_string) else {
        mgr.add_error(format!(
            "{source_info}: workspace rule: 'workspace' field is required and must be a string"
        ));
        return;
    };

    let enabled = entry.get("enabled").and_then(variant_bool).unwrap_or(true);

    let mut ws_rule = WorkspaceRule::default();
    ws_rule.workspace_string = ws_str;
    ws_rule.set_enabled(enabled);

    for (key, value) in &entry.fields {
        if key == "workspace" || key == "enabled" {
            continue;
        }
        let value = unwrap_variant(value);

        if key == "layout_opts" {
            if !is_table_variant(value) {
                mgr.add_error(format!(
                    "{source_info}: workspace rule: field 'layout_opts' must be a table"
                ));
                continue;
            }

            for (opt_key, v) in table_pairs(value) {
                let opt_val = if let Some(b) = variant_bool(v) {
                    if b {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }
                } else if let Some(i) = variant_integer(v) {
                    i.to_string()
                } else if let Some(n) = variant_number(v).filter(|_| !is_string_variant(v)) {
                    format!("{n:.6}")
                } else if let Some(s) = variant_string(v) {
                    s
                } else {
                    mgr.add_error(format!(
                        "{source_info}: workspace rule: field 'layout_opts.{opt_key}' must be string, bool, or number"
                    ));
                    continue;
                };

                ws_rule.layoutopts.insert(opt_key, opt_val);
            }
            continue;
        }

        let Some(desc) = WORKSPACE_RULE_FIELDS.iter().find(|d| d.name == key) else {
            mgr.add_error(format!(
                "{source_info}: workspace rule: unknown field '{key}'"
            ));
            continue;
        };

        let val = (desc.factory)();
        let err = val.parse(value);
        if !err.is_ok() {
            mgr.add_error(format!(
                "{source_info}: workspace rule: field '{key}': {}",
                err.message
            ));
        } else {
            (desc.apply)(&*val, &mut ws_rule, mgr);
        }
    }

    workspace_rule_mgr().pin().replace_or_add(ws_rule);

    refresher()
        .pin()
        .schedule_refresh(REFRESH_MONITOR_STATES | REFRESH_WINDOW_STATES);
}

// --- env --------------------------------------------------------------------------

fn load_env(mgr: &LuaConfigManager, key: &ListKey, entry: ListEntry) {
    let name_parser = ConfigString::with_default("");
    let name_err = parse_table_field(&entry, "name", &name_parser);
    if !name_err.is_ok() {
        return config_error(
            mgr,
            &entry,
            format!("env: field 'name' must be a string: {}", name_err.message),
        );
    }

    let name = name_parser.parsed();

    if name.is_empty() {
        return config_error(mgr, &entry, "env: name must not be empty".into());
    }

    let value_parser = ConfigString::with_default("");
    let value_err = parse_table_field(&entry, "value", &value_parser);
    if !value_err.is_ok() {
        return config_error(
            mgr,
            &entry,
            format!("env: field 'value' must be a string: {}", value_err.message),
        );
    }

    let value = value_parser.parsed();

    if name.contains('=') || name.contains('\0') || value.contains('\0') {
        // setenv rejects these names (EINVAL); std's set_var would panic.
        return config_error(mgr, &entry, "env: invalid variable name or value".into());
    }

    if !mgr.is_first_launch() {
        if std::env::var_os(&name).is_some_and(|env| env == value.as_str()) {
            return;
        }
    }

    // SAFETY: the compositor sets its environment from the event loop thread; the threads it runs do not read
    // the environment.
    unsafe {
        std::env::set_var(&name, &value);
    }

    let mut dbus = false;
    if let Some(v) = entry.get("dbus") {
        let p = ConfigBool::new(false);
        let err = p.parse(v);
        if !err.is_ok() {
            return config_error(
                mgr,
                &entry,
                format!("env: field 'dbus' must be a boolean: {}", err.message),
            );
        }

        dbus = p.parsed();
    } else if let Some(v) = field_or_default(key, &entry, "dbus") {
        dbus = variant_bool(&v).unwrap_or(false);
    }

    if dbus {
        let cmd = format!("dbus-update-activation-environment --systemd '{name}'");
        if mgr.is_first_launch() {
            executor().pin().add_exec_once(ExecRequest {
                exec: cmd,
                with_rules: false,
                ..Default::default()
            });
        } else {
            executor().pin().spawn_raw(&cmd);
        }
    }
}

// --- exec ----------------------------------------------------------------------

fn load_exec(mgr: &LuaConfigManager, key: &ListKey, entry: ListEntry) {
    let cmd = entry
        .get("command")
        .and_then(variant_string)
        .unwrap_or_default();

    if cmd.is_empty() {
        return config_error(
            mgr,
            &entry,
            "exec: field 'command' must be a non-empty string".into(),
        );
    }

    let rule = match entry.get("rules") {
        None => hyperwm_utils::memory::Sp::null(),
        Some(t) if !is_table_variant(t) => {
            return config_error(
                mgr,
                &entry,
                "build_rule_from_table: failed to build table for exec rules from field 'rules'"
                    .into(),
            );
        }
        Some(t) => match build_rule_from_table(t) {
            Ok(r) => r,
            Err(e) => return config_error(mgr, &entry, e),
        },
    };

    let when = field_or_default(key, &entry, "when")
        .and_then(|v| variant_string(&v))
        .unwrap_or_else(|| "start".into());

    let request = ExecRequest {
        exec: cmd,
        with_rules: !rule.valid(),
        rule,
    };

    match when.as_str() {
        "start" => {
            if mgr.is_first_launch() {
                executor().pin().add_exec_once(request);
            }
        }
        // run after the commit (spec 3.4): the manager spawns it once the
        // new generation is live
        "reload" => mgr.queue_reload_exec(request),
        "shutdown" => executor().pin().add_exec_shutdown(request),
        other => config_error(
            mgr,
            &entry,
            format!(
                "exec: unknown value \"{other}\" of \"when\", expected \"start\", \"reload\" or \"shutdown\""
            ),
        ),
    }
}

// --- permission ----------------------------------------------------------------------

fn load_permission(mgr: &LuaConfigManager, _key: &ListKey, entry: ListEntry) {
    let b = entry
        .get("binary")
        .and_then(variant_string)
        .or_else(|| entry.get("target").and_then(variant_string));
    let t = entry.get("type").and_then(variant_string);
    let m = entry.get("mode").and_then(variant_string);

    let (Some(binary), Some(type_str), Some(mode_str)) = (b, t, m) else {
        return config_error(
            mgr,
            &entry,
            "permission: expected { binary, type, mode }".into(),
        );
    };

    if binary.is_empty() {
        return config_error(mgr, &entry, "permission: binary must not be empty".into());
    }

    let type_ = match type_str.as_str() {
        "screencopy" => DynamicPermissionType::Screencopy,
        "cursorpos" => DynamicPermissionType::CursorPos,
        "plugin" => DynamicPermissionType::Plugin,
        "keyboard" | "keeb" => DynamicPermissionType::Keyboard,
        "input-capture" => DynamicPermissionType::InputCapture,
        _ => DynamicPermissionType::Unknown,
    };

    let mode = match mode_str.as_str() {
        "ask" => DynamicPermissionAllowMode::Ask,
        "allow" => DynamicPermissionAllowMode::Allow,
        "deny" => DynamicPermissionAllowMode::Deny,
        _ => DynamicPermissionAllowMode::Unknown,
    };

    if type_ == DynamicPermissionType::Unknown {
        return config_error(mgr, &entry, "permission: unknown permission type".into());
    }
    if mode == DynamicPermissionAllowMode::Unknown {
        return config_error(
            mgr,
            &entry,
            "permission: unknown permission allow mode".into(),
        );
    }

    if mgr.is_first_launch() && G_DYNAMIC_PERMISSION_MANAGER.valid() {
        G_DYNAMIC_PERMISSION_MANAGER
            .pin()
            .add_config_permission_rule(&binary, type_, mode);
    }
}
