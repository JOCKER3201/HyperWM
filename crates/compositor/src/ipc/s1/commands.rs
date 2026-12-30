// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
//
// The scripting requests `eval` and `repl` run Lua in the compositor's live Lua state and reply with the result or the error (docs/SCRIPTING.md); what they set goes to the runtime layer above the files. `configsources` and `configfiles` report where the settings come from (crate::config::sources, contract C.1). `plugin` answers as it does for an operation it does not know: HyperWM loads no plugins (hyperwm-embed replaces them), so `plugin list` is empty, `plugin load` is rejected and `plugin unload` finds nothing loaded.
// `dispatch` takes HyperWM's classic syntax (`dispatch NAME ARGUMENT`, docs/SKELETON.md section 4.9): the argument is split at its first space, the dispatcher registry runs it, the reply is `ok` on success and the error text of the dispatcher otherwise.
// `getoption` reads the option's slot of the option table (`IConfigManager::get_config_slot`): the type tags are those of the stored data (an `Int` is also what colors are stored as).
// HyperWM's own requests are registered here beside the built-ins, with handlers their owner units write (docs/PICTURE.md section "IPC"): `kiosk` (`crate::kiosk::ipc::kiosk_request`, unit kiosk; docs/KIOSK.md section 4), `background` and `backgroundfreeze` (`crate::home::background::background_request` and `background_freeze_request`, unit hidden-windows; docs/BACKGROUND.md section 4). The longer name is registered first: the prefix match takes the first command whose name starts the request.
// `monitors` lists a kiosk output with `"kiosk": true` (`kiosk: true` in the text form) and `clients` leaves a kiosk window out (docs/KIOSK.md section 3).
// `monitors` also reports whether an output is home: `"home": true|false` (`home: yes|no` in the text form), right after `dpmsStatus` (docs/HOME.md section 4).
// Floating point numbers are formatted by `fmt_f32`/`fmt_f64` (the shortest round-trip form, fixed or scientific, whichever is shorter); the `animations` map is iterated sorted by name so that the reply is stable.
// `getoption` formats a float with `{:.6}` (the default precision 6).
// The string to integer conversions are `Result`s (`hyperwm_utils::string::stoi`).

use std::collections::BTreeMap;
use std::rc::Rc;

use hyperwm_backend::backend::backend::BackendType;
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::shared::complex::complex_data_type::IComplexConfigValue;
use hyperwm_config::shared::complex::complex_data_types::{CssGapData, GradientValueData};
use hyperwm_utils::animation::animation_config::AnimationPropertyConfig;
use hyperwm_utils::animation::bezier_curve::BezierCurve;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, Up, dynamic_pointer_cast};
use hyperwm_utils::string::{VarList, is_number, stoi, trim};
use hyperwm_xkb::XKB_STATE_LAYOUT_EFFECTIVE;
use hyperwm_xkb::keymap::xkb_keymap_num_layouts;
use hyperwm_xkb::state::xkb_state_layout_index_is_active;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_manager::{init_config_manager, mgr, set_mgr};
use crate::config::config_value::{ConfigData, ConfigValue, flush_caches};
use crate::config::dispatchers::registry::registry as dispatcher_registry;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::config::shared::parser_utils::parser_utils::parse_color;
use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::config::supplementary::jeremy::jeremy::flush_cached_cfg_path;
use crate::debug::log::logger::logger;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use crate::desktop::rule::engine::rule_engine;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::{WindowHints, WindowState};
use crate::desktop::view::window::window_group_membership::GROUP_DENY;
use crate::devices::i_hid::IHID;
use crate::devices::i_keyboard::IKeyboard;
use crate::devices::i_pointer::IPointer;
use crate::error_overlay::overlay::overlay as error_overlay;
use crate::helpers::cm_type;
use crate::helpers::defer::promise::Promise;
use crate::helpers::misc_functions::{device_name_to_internal_string, escape_json_strings};
use crate::helpers::string::string_utils::backend_str;
use crate::hotkeys::manager::mgr as hotkey_mgr;
use crate::ipc::s1::overview_dev::{dev_gate_open, overview_dev_request};
use crate::ipc::s1::s1::{
    Command, CommandMatch, OutputFormat, ReplyMode, Request, Response, Socket1, system_info,
    version,
};
use crate::keybinds::bind::{
    BIND_FLAG_ALLOW_INPUT_CAPTURE, BIND_FLAG_AUTO_CONSUMING, BIND_FLAG_CATCH_ALL, BIND_FLAG_CLICK,
    BIND_FLAG_DEVICE_INCLUSIVE, BIND_FLAG_DONT_INHIBIT, BIND_FLAG_DRAG, BIND_FLAG_IGNORE_MODS,
    BIND_FLAG_LOCKED, BIND_FLAG_LONG_PRESS, BIND_FLAG_MOUSE, BIND_FLAG_NON_CONSUMING,
    BIND_FLAG_RELEASE, BIND_FLAG_REPEAT, BIND_FLAG_SUBMAP_UNIVERSAL, BIND_FLAG_TRANSPARENT, Bind,
    BindFlags,
};
use crate::keybinds::manager::mgr as keybind_mgr;
use crate::layout::supplementary::workspace_algo_matcher::algo_matcher;
use crate::macros::MIN_WINDOW_SIZE;
use crate::managers::input::input_manager::{ClickBehaviorMode, G_INPUT_MANAGER};
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::notification::notification_overlay::overlay as notification_overlay;
use crate::output::monitor::Monitor;
use crate::pointer::cursor::cursor_manager::mgr as cursor_mgr;
use crate::pointer::pointer_manager;
use crate::protocols::global_shortcuts::PROTO_GLOBAL_SHORTCUTS;
use crate::render::decorations::i_window_decoration::IWindowDecoration;
use crate::render::renderer::G_RENDERER;
use crate::render::vulkan::G_VULKAN;
use crate::shared_defs::Icons;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::state::state as workspace_state;
use crate::workspace::abstract_workspace::workspace_type_to_string;
use crate::workspace::regular_workspace::RegularWorkspace;

fn trim_trailing_comma(str: &mut String) {
    if str.ends_with(',') {
        str.pop();
    }
}

/// Formats a floating point number: the shortest
/// representation that round-trips, in fixed or scientific notation,
/// whichever is shorter (fixed on a tie), with C's exponent form (`1e-04`).
/// `sci` is Rust's `{:e}` of the value (its shortest round-trip digits).
fn shortest_float(sci: &str, nan: bool, inf: Option<bool>, negative_nan: bool) -> String {
    if nan {
        return if negative_nan { "-nan" } else { "nan" }.to_string();
    }
    if let Some(negative) = inf {
        return if negative { "-inf" } else { "inf" }.to_string();
    }

    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` always has an exponent");
    let exp: i32 = exp.parse().expect("`{:e}` exponent is an integer");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();

    let fixed = if digits == "0" {
        "0".to_string()
    } else if exp >= 0 {
        let int_len = exp as usize + 1;
        if digits.len() <= int_len {
            format!("{digits}{}", "0".repeat(int_len - digits.len()))
        } else {
            format!("{}.{}", &digits[..int_len], &digits[int_len..])
        }
    } else {
        format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
    };

    let mut scientific = digits[..1].to_string();
    if digits.len() > 1 {
        scientific += ".";
        scientific += &digits[1..];
    }
    scientific += &format!(
        "e{}{:02}",
        if exp < 0 { '-' } else { '+' },
        exp.unsigned_abs()
    );

    if scientific.len() < fixed.len() {
        format!("{sign}{scientific}")
    } else {
        format!("{sign}{fixed}")
    }
}

fn fmt_f32(x: f32) -> String {
    shortest_float(
        &format!("{x:e}"),
        x.is_nan(),
        x.is_infinite().then_some(x < 0.0),
        x.is_sign_negative(),
    )
}

fn fmt_f64(x: f64) -> String {
    shortest_float(
        &format!("{x:e}"),
        x.is_nan(),
        x.is_infinite().then_some(x < 0.0),
        x.is_sign_negative(),
    )
}

fn format_to_string(drm_format: u32) -> String {
    use hyperwm_drm::fourcc::{
        DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010, DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010,
    };

    match drm_format {
        DRM_FORMAT_XRGB2101010 => "XRGB2101010",
        DRM_FORMAT_XBGR2101010 => "XBGR2101010",
        DRM_FORMAT_XRGB8888 => "XRGB8888",
        DRM_FORMAT_XBGR8888 => "XBGR8888",
        _ => "Invalid",
    }
    .to_string()
}

fn available_modes_for_output(monitor: &MonitorSp, format: OutputFormat) -> String {
    let mut result = String::new();

    for m in monitor.output.get().output_base().modes.snapshot() {
        let mode = format!(
            "{}x{}@{:.2}Hz",
            m.pixel_size.x as i64,
            m.pixel_size.y as i64,
            m.refresh_rate as f64 / 1000.0
        );
        if format == OutputFormat::Normal {
            result += &format!("{mode} ");
        } else {
            result += &format!("\"{mode}\",");
        }
    }

    trim_trailing_comma(&mut result);

    result
}

const SOLITARY_REASONS_JSON: [&str; Monitor::SC_CHECKS_COUNT as usize] = [
    "\"UNKNOWN\"",
    "\"NOTIFICATION\"",
    "\"LOCK\"",
    "\"WORKSPACE\"",
    "\"WINDOWED\"",
    "\"DND\"",
    "\"SPECIAL\"",
    "\"ALPHA\"",
    "\"OFFSET\"",
    "\"CANDIDATE\"",
    "\"OPAQUE\"",
    "\"TRANSFORM\"",
    "\"OVERLAYS\"",
    "\"FLOAT\"",
    "\"WORKSPACES\"",
    "\"SURFACES\"",
    "\"CONFIGERROR\"",
    "\"FADEOUT\"",
];

const SOLITARY_REASONS_TEXT: [&str; Monitor::SC_CHECKS_COUNT as usize] = [
    "unknown reason",
    "notification",
    "session lock",
    "invalid workspace",
    "windowed mode",
    "dnd active",
    "special workspace",
    "alpha channel",
    "workspace offset",
    "missing candidate",
    "not opaque",
    "surface transformations",
    "other overlays",
    "floating windows",
    "other workspaces",
    "subsurfaces",
    "config error",
    "fadeout in progress",
];

fn get_solitary_blocked_reason(m: &MonitorSp, format: OutputFormat) -> String {
    let reasons = m.is_solitary_blocked(true);
    if reasons == 0 {
        return "null".to_string();
    }

    let mut reason_str = String::new();
    let texts = if format == OutputFormat::Json {
        &SOLITARY_REASONS_JSON
    } else {
        &SOLITARY_REASONS_TEXT
    };

    for (i, text) in texts
        .iter()
        .enumerate()
        .take(Monitor::SC_CHECKS_COUNT as usize)
    {
        if reasons & (1 << i) != 0 {
            if !reason_str.is_empty() {
                reason_str += ",";
            }
            reason_str += text;
        }
    }

    if format == OutputFormat::Json {
        format!("[{reason_str}]")
    } else {
        reason_str
    }
}

// `DS_CHECKS_COUNT` is 14 but 13 reasons are named (bit 13 has no name); the loop stops at the named ones.
const DS_REASONS_JSON: [&str; 13] = [
    "\"UNKNOWN\"",
    "\"USER\"",
    "\"WINDOWED\"",
    "\"CONTENT\"",
    "\"MIRROR\"",
    "\"RECORD\"",
    "\"SW\"",
    "\"CANDIDATE\"",
    "\"SURFACE\"",
    "\"TRANSFORM\"",
    "\"DMA\"",
    "\"FAILED\"",
    "\"CM\"",
];

const DS_REASONS_TEXT: [&str; 13] = [
    "unknown reason",
    "user settings",
    "windowed mode",
    "content type",
    "monitor mirrors",
    "screen record/screenshot",
    "software renders/cursors",
    "missing candidate",
    "invalid surface",
    "surface transformations",
    "invalid buffer",
    "activation failed",
    "color management",
];

fn get_ds_blocked_reason(m: &MonitorSp, format: OutputFormat) -> String {
    let reasons = m.is_ds_blocked(true);
    if reasons == 0 {
        return "null".to_string();
    }

    let mut reason_str = String::new();
    let texts = if format == OutputFormat::Json {
        &DS_REASONS_JSON
    } else {
        &DS_REASONS_TEXT
    };

    for (i, text) in texts.iter().enumerate() {
        if reasons & (1 << i) != 0 {
            if !reason_str.is_empty() {
                reason_str += ",";
            }
            reason_str += text;
        }
    }

    if format == OutputFormat::Json {
        format!("[{reason_str}]")
    } else {
        reason_str
    }
}

const TEARING_REASONS_JSON: [&str; Monitor::TC_CHECKS_COUNT as usize] = [
    "\"UNKNOWN\"",
    "\"NOT_TORN\"",
    "\"USER\"",
    "\"ZOOM\"",
    "\"SUPPORT\"",
    "\"CANDIDATE\"",
    "\"WINDOW\"",
    "\"HW_CURSOR\"",
];

const TEARING_REASONS_TEXT: [&str; Monitor::TC_CHECKS_COUNT as usize] = [
    "unknown reason",
    "next frame is not torn",
    "user settings",
    "zoom",
    "not supported by monitor",
    "missing candidate",
    "window settings",
    "hw cursor",
];

fn get_tearing_blocked_reason(m: &MonitorSp, format: OutputFormat) -> String {
    let reasons = m.is_tearing_blocked(true);
    if reasons == 0
        || (reasons == Monitor::TC_NOT_TORN && m.tearing_state.borrow().actively_tearing)
    {
        return "null".to_string();
    }

    let mut reason_str = String::new();
    let texts = if format == OutputFormat::Json {
        &TEARING_REASONS_JSON
    } else {
        &TEARING_REASONS_TEXT
    };

    for (i, text) in texts.iter().enumerate() {
        if reasons & (1 << i) != 0 {
            if !reason_str.is_empty() {
                reason_str += ",";
            }
            reason_str += text;
        }
    }

    if format == OutputFormat::Json {
        format!("[{reason_str}]")
    } else {
        reason_str
    }
}

fn tf(t: bool) -> &'static str {
    if t { "true" } else { "false" }
}

fn yn(t: bool) -> &'static str {
    if t { "yes" } else { "no" }
}

/// The `"id": N,` line of a workspace object, with the workspace's numbered id.
fn workspace_id_json(workspace: &WorkspaceSp, indent: &str) -> String {
    match workspace.numbered_id() {
        Some(id) => format!("\n{indent}\"id\": {id},"),
        None => String::new(),
    }
}

fn get_monitor_data(m: &MonitorSp, format: OutputFormat) -> String {
    if !m.output.valid() || m.id.get() == -1 {
        return String::new();
    }

    let output = m.output.get();
    let base = output.output_base();
    let active_workspace = m.active_workspace.get();
    let active_special = m.active_special_workspace.get();
    let reserved = m.reserved_area.get();
    let kiosk = crate::kiosk::kiosk_manager::is_kiosk_output(m);
    let state = base.state.state();
    let pixel_size = m.pixel_size.get();
    let position = m.position.get();
    let physical_size = base.physical_size.get();
    let hdr = base.parsed_edid.borrow().hdr_metadata.is_some();
    let chroma = base.parsed_edid.borrow().chromaticity_coords.is_some();
    let bt2020 = base.parsed_edid.borrow().supports_bt2020;
    let focused = m.addr() == focus_state().monitor().addr();
    let home = crate::home::home_manager::is_home(m);
    let mirror_of = {
        let mirror = m.mirror_of.get().lock();
        if mirror.valid() {
            mirror.id.get().to_string()
        } else {
            "none".to_string()
        }
    };
    let backend = backend_str(output.get_backend().type_());

    if format == OutputFormat::Json {
        let ws_address = if active_workspace.valid() {
            active_workspace.addressable_name()
        } else {
            String::new()
        };
        let special_address = if active_special.valid() {
            active_special.addressable_name()
        } else {
            String::new()
        };

        format!(
            r##"{{
    "id": {},
    "name": "{}",
    "description": "{}",
    "make": "{}",
    "model": "{}",
    "serial": "{}",
    "width": {},
    "height": {},
    "physicalWidth": {},
    "physicalHeight": {},
    "refreshRate": {:.5},
    "x": {},
    "y": {},
    "activeWorkspace": {{
        "address": "{}",{}
        "type": "{}",
        "name": "{}"
    }},
    "specialWorkspace": {{
        "address": "{}",{}
        "type": "{}",
        "name": "{}"
    }},
    "reserved": [{}, {}, {}, {}],
    "scale": {},
    "transform": {},
    "focused": {},
    "dpmsStatus": {},
    "home": {},
    "vrr": {},
    "solitary": "{:x}",
    "solitaryBlockedBy": {},
    "activelyTearing": {},
    "tearingBlockedBy": {},
    "directScanoutTo": "{:x}",
    "directScanoutBlockedBy": {},
    "disabled": {},
    "currentFormat": "{}",
    "mirrorOf": "{}",
    "availableModes": [{}],
    "colorManagementPreset": "{}",
    "sdrBrightness": {},
    "sdrSaturation": {},
    "sdrMinLuminance": {},
    "sdrMaxLuminance": {},
    "hardwareCursorsInUse": {},
    "hardwareDetails": {{
        "backend": "{}",
        "hdr": {},
        "chroma": {},
        "bt2020": {},
        "vrrCapable": {}
    }}{}
}},"##,
            m.id.get(),
            escape_json_strings(&m.name.get()),
            escape_json_strings(&m.short_description.get()),
            escape_json_strings(&base.make.get()),
            escape_json_strings(&base.model.get()),
            escape_json_strings(&base.serial.get()),
            pixel_size.x as i32,
            pixel_size.y as i32,
            physical_size.x as i32,
            physical_size.y as i32,
            m.refresh_rate.get(),
            position.x as i32,
            position.y as i32,
            escape_json_strings(&ws_address),
            if active_workspace.valid() {
                workspace_id_json(&active_workspace, "        ")
            } else {
                String::new()
            },
            if active_workspace.valid() {
                workspace_type_to_string(active_workspace.type_())
            } else {
                ""
            },
            if active_workspace.valid() {
                escape_json_strings(&active_workspace.display_name())
            } else {
                String::new()
            },
            escape_json_strings(&special_address),
            if active_special.valid() && active_special.numbered_id().is_some() {
                format!(
                    "\n\t\t\"id\": {},\n",
                    active_special.numbered_id().unwrap_or(0)
                )
            } else {
                String::new()
            },
            if active_special.valid() {
                workspace_type_to_string(active_special.type_())
            } else {
                ""
            },
            if active_special.valid() {
                escape_json_strings(&active_special.display_name())
            } else {
                String::new()
            },
            reserved.left() as i32,
            reserved.top() as i32,
            reserved.right() as i32,
            reserved.bottom() as i32,
            fmt_f32(m.scale.get()),
            m.transform.get().0 as i32,
            tf(focused),
            tf(m.dpms_status.get()),
            tf(home),
            tf(state.adaptive_sync),
            m.solitary_client.get().addr(),
            get_solitary_blocked_reason(m, format),
            tf(m.tearing_state.borrow().actively_tearing),
            get_tearing_blocked_reason(m, format),
            m.last_scanout.get().addr(),
            get_ds_blocked_reason(m, format),
            tf(!m.enabled.get()),
            format_to_string(state.drm_format),
            mirror_of,
            available_modes_for_output(m, format),
            cm_type::to_string(m.cm_type.get()),
            fmt_f32(m.sdr_brightness.get()),
            fmt_f32(m.sdr_saturation.get()),
            fmt_f32(m.sdr_min_luminance.get()),
            m.sdr_max_luminance.get(),
            tf(!m.should_use_software_cursors()),
            backend,
            tf(hdr),
            tf(chroma),
            tf(bt2020),
            tf(base.vrr_capable.get()),
            if kiosk { ",\n    \"kiosk\": true" } else { "" },
        )
    } else {
        format!(
            "Monitor {} (ID {}):\n\t{}x{}@{:.5} at {}x{}\n\tdescription: {}\n\tmake: {}\n\tmodel: {}\n\tphysical size (mm): {}x{}\n\tserial: {}\n\tactive workspace: {} ({})\n\t\
             special workspace: {} ({})\n\treserved: {} {} {} {}\n\tscale: {}\n\ttransform: {}\n\tfocused: {}\n\t\
             dpmsStatus: {}\n\thome: {}\n\tvrr: {}\n\tsolitary: {:x}\n\tsolitaryBlockedBy: {}\n\tactivelyTearing: {}\n\ttearingBlockedBy: {}\n\tdirectScanoutTo: \
             {:x}\n\tdirectScanoutBlockedBy: {}\n\tdisabled: \
             {}\n\tcurrentFormat: {}\n\tmirrorOf: \
             {}\n\tavailableModes: {}\n\tcolorManagementPreset: {}\n\tsdrBrightness: {}\n\tsdrSaturation: {}\n\tsdrMinLuminance: {}\n\tsdrMaxLuminance: \
             {}\n\thardwareCursorsInUse: {}\n\thardwareDetails:\n\t\tbackend: {}\n\t\thdr: {}\n\t\tchroma: {}\n\t\tbt2020: {}\n\t\tvrrCapable: {}\n{}\n",
            m.name.get(),
            m.id.get(),
            pixel_size.x as i32,
            pixel_size.y as i32,
            m.refresh_rate.get(),
            position.x as i32,
            position.y as i32,
            m.short_description.get(),
            base.make.get(),
            base.model.get(),
            physical_size.x as i32,
            physical_size.y as i32,
            base.serial.get(),
            if active_workspace.valid() {
                active_workspace.addressable_name()
            } else {
                String::new()
            },
            if active_workspace.valid() {
                active_workspace.display_name()
            } else {
                String::new()
            },
            if active_special.valid() {
                active_special.addressable_name()
            } else {
                String::new()
            },
            if active_special.valid() {
                active_special.display_name()
            } else {
                String::new()
            },
            reserved.left() as i32,
            reserved.top() as i32,
            reserved.right() as i32,
            reserved.bottom() as i32,
            fmt_f32(m.scale.get()),
            m.transform.get().0 as i32,
            yn(focused),
            i32::from(m.dpms_status.get()),
            yn(home),
            state.adaptive_sync,
            m.solitary_client.get().addr(),
            get_solitary_blocked_reason(m, format),
            m.tearing_state.borrow().actively_tearing,
            get_tearing_blocked_reason(m, format),
            m.last_scanout.get().addr(),
            get_ds_blocked_reason(m, format),
            !m.enabled.get(),
            format_to_string(state.drm_format),
            mirror_of,
            available_modes_for_output(m, format),
            cm_type::to_string(m.cm_type.get()),
            fmt_f32(m.sdr_brightness.get()),
            fmt_f32(m.sdr_saturation.get()),
            fmt_f32(m.sdr_min_luminance.get()),
            m.sdr_max_luminance.get(),
            !m.should_use_software_cursors(),
            backend,
            yn(hdr),
            yn(chroma),
            yn(bt2020),
            yn(base.vrr_capable.get()),
            if kiosk { "\tkiosk: true\n" } else { "" },
        )
    }
}

fn monitors_request(format: OutputFormat, request: String) -> String {
    let vars = VarList::new(&request, 0, ' ', false);
    let mut all_monitors = false;

    if vars.size() > 2 {
        return "too many args".to_string();
    }

    if vars.size() == 2 && vars.get(1) == "all" {
        all_monitors = true;
    }

    // a kiosk output is listed with and without `all` (docs/KIOSK.md section 3), after the desktop's monitors.
    let monitors = if all_monitors {
        monitor_state().all_monitors()
    } else {
        crate::kiosk::kiosk_manager::monitors_with_kiosk()
    };

    let mut result = String::new();
    if format == OutputFormat::Json {
        result += "[";

        for m in &monitors {
            result += &get_monitor_data(m, format);
        }

        trim_trailing_comma(&mut result);

        result += "]";
    } else {
        for m in &monitors {
            if !m.output.valid() || m.id.get() == -1 {
                continue;
            }

            result += &get_monitor_data(m, format);
        }
    }

    result
}

fn get_tags_data(w: &WindowSp, format: OutputFormat) -> String {
    let tags: Vec<String> = w
        .rule_applicator
        .tag_keeper
        .borrow()
        .get_tags()
        .iter()
        .cloned()
        .collect();

    tags.iter().fold(String::new(), |a, b| {
        if format == OutputFormat::Json {
            if a.is_empty() {
                format!("\"{b}\"")
            } else {
                format!("{a}, \"{b}\"")
            }
        } else if a.is_empty() {
            b.clone()
        } else {
            format!("{a}, {b}")
        }
    })
}

fn get_grouped_data(w: &WindowSp, format: OutputFormat) -> String {
    let is_json = format == OutputFormat::Json;
    let group = w.grouping().group();
    if !group.valid() {
        return if is_json { "" } else { "0" }.to_string();
    }

    let mut result = String::new();

    let windows = group.windows();
    for (i, curr) in windows.iter().enumerate() {
        if is_json {
            result += &format!("\"0x{:x}\"", curr.addr());
        } else {
            result += &format!("{:x}", curr.addr());
        }

        if i + 1 != windows.len() {
            result += if is_json { ", " } else { "," };
        }
    }

    result
}

fn get_window_data(w: &WindowSp, format: OutputFormat) -> String {
    let get_focus_history_id = |wnd: &WindowSp| -> i32 {
        let history =
            crate::desktop::history::window_history_tracker::window_tracker().full_history();
        for (i, entry) in history.iter().enumerate() {
            if entry.lock().addr() == wnd.addr() {
                // reverse order for backwards compat
                return (history.len() - i - 1) as i32;
            }
        }
        -1
    };

    let metadata = w.backend().metadata();
    let visible = w.mapped() && w.accepts_input() && w.alpha_non_zero();
    let workspace_address = w.workspace_address();
    let workspace = w.workspace.get();
    let goal_position = w.position(GeometricValueType::Goal);
    let goal_size = w.size(GeometricValueType::Goal);
    let modes =
        crate::managers::fullscreen::fullscreen_controller::controller().get_fullscreen_modes(w);
    let fullscreen_handler = crate::managers::fullscreen::fullscreen_controller::controller()
        .get_fullscreen_handler_name_as_string(w);
    let pinned = w.state.get().0 & WindowState::PINNED.0 != 0;
    let tearing_hint = w.hints.get().0 & WindowHints::TEAR.0 != 0;
    let inhibiting = crate::managers::input::input_manager::G_INPUT_MANAGER
        .pin()
        .is_window_inhibiting(w, false);
    let content_type = crate::protocols::types::content_type::to_string(w.get_content_type());

    if format == OutputFormat::Json {
        format!(
            r##"{{
    "address": "0x{:x}",
    "mapped": {},
    "hidden": {},
    "visible": {},
    "acceptsInput": {},
    "at": [{}, {}],
    "size": [{}, {}],
    "workspace": {{
        "address": "{}",{}
        "type": "{}",
        "name": "{}"
    }},
    "floating": {},
    "monitor": {},
    "class": "{}",
    "title": "{}",
    "initialClass": "{}",
    "initialTitle": "{}",
    "pid": {},
    "xwayland": {},
    "pinned": {},
    "pinFullscreened": {},
    "fullscreen": {},
    "fullscreenClient": {},
    "fullscreenHandler": "{}",
    "allowedOverFullscreen": {},
    "grouped": [{}],
    "tags": [{}],
    "swallowing": "0x{:x}",
    "focusHistoryID": {},
    "inhibitingIdle": {},
    "xdgTag": "{}",
    "xdgDescription": "{}",
    "contentType": "{}",
    "tearingHint": {},
    "stableId": "{:x}"
}},"##,
            w.addr(),
            tf(w.mapped()),
            tf(w.is_hidden()),
            tf(visible),
            tf(w.accepts_input()),
            goal_position.x as i32,
            goal_position.y as i32,
            goal_size.x as i32,
            goal_size.y as i32,
            escape_json_strings(&workspace_address),
            if workspace.valid() {
                workspace_id_json(&workspace, "        ")
            } else {
                String::new()
            },
            if workspace.valid() {
                workspace_type_to_string(workspace.type_())
            } else {
                ""
            },
            if workspace.valid() {
                escape_json_strings(&workspace.display_name())
            } else {
                String::new()
            },
            tf(w.is_floating()),
            w.monitor_id(),
            escape_json_strings(&w.metadata().app_id()),
            escape_json_strings(&w.metadata().title()),
            escape_json_strings(&w.metadata().initial_app_id()),
            escape_json_strings(&w.metadata().initial_title()),
            w.backend().pid(),
            tf(w.backend().is_x11()),
            tf(pinned),
            tf(w.fullscreen_policy().pin_fullscreened()),
            modes.internal as u8,
            modes.client as u8,
            escape_json_strings(&fullscreen_handler),
            tf(w.fullscreen_policy().allowed_over_fullscreen()),
            get_grouped_data(w, format),
            get_tags_data(w, format),
            w.swallowing().swallowee().addr(),
            get_focus_history_id(w),
            tf(inhibiting),
            escape_json_strings(&metadata.tag.clone().unwrap_or_default()),
            escape_json_strings(&metadata.description.clone().unwrap_or_default()),
            escape_json_strings(&content_type),
            tf(tearing_hint),
            w.metadata().stable_id(),
        )
    } else {
        format!(
            "Window {:x} -> {}:\n\tmapped: {}\n\thidden: {}\n\tvisible: {}\n\tacceptsInput: {}\n\tat: {},{}\n\tsize: {},{}\n\tworkspace: {} ({})\n\tfloating: {}\n\tmonitor: \
             {}\n\tclass: {}\n\ttitle: \
             {}\n\tinitialClass: {}\n\tinitialTitle: {}\n\tpid: \
             {}\n\txwayland: {}\n\tpinned: {}\n\tpinFullscreened: \
             {}\n\tfullscreen: {}\n\tfullscreenClient: {}\n\tfullscreenHandler: {}\n\tallowedOverFullscreen: {}\n\tgrouped: {}\n\ttags: {}\n\tswallowing: {:x}\n\tfocusHistoryID: \
             {}\n\tinhibitingIdle: \
             {}\n\txdgTag: \
             {}\n\txdgDescription: {}\n\tcontentType: {}\n\ttearingHint: {}\n\tstableID: {:x}\n\n",
            w.addr(),
            w.metadata().title(),
            i32::from(w.mapped()),
            i32::from(w.is_hidden()),
            i32::from(visible),
            i32::from(w.accepts_input()),
            goal_position.x as i32,
            goal_position.y as i32,
            goal_size.x as i32,
            goal_size.y as i32,
            workspace_address,
            if workspace.valid() {
                workspace.display_name()
            } else {
                String::new()
            },
            i32::from(w.is_floating()),
            w.monitor_id(),
            w.metadata().app_id(),
            w.metadata().title(),
            w.metadata().initial_app_id(),
            w.metadata().initial_title(),
            w.backend().pid(),
            i32::from(w.backend().is_x11()),
            i32::from(pinned),
            i32::from(w.fullscreen_policy().pin_fullscreened()),
            modes.internal as u8,
            modes.client as u8,
            fullscreen_handler,
            i32::from(w.fullscreen_policy().allowed_over_fullscreen()),
            get_grouped_data(w, format),
            get_tags_data(w, format),
            w.swallowing().swallowee().addr(),
            get_focus_history_id(w),
            i32::from(inhibiting),
            metadata.tag.clone().unwrap_or_default(),
            metadata.description.clone().unwrap_or_default(),
            content_type,
            i32::from(tearing_hint),
            w.metadata().stable_id(),
        )
    }
}

fn clients_request(request: &Request) -> String {
    let format = request.format;
    let mut result = String::new();
    // a kiosk window is left out (docs/KIOSK.md section 3).
    let windows: Vec<WindowSp> = window_state()
        .windows()
        .into_iter()
        .filter(|w| !crate::kiosk::kiosk_manager::is_kiosk_window(w))
        .collect();
    if format == OutputFormat::Json {
        result += "[";

        for w in &windows {
            if !w.mapped() && !request.all {
                continue;
            }

            result += &get_window_data(w, format);
        }

        trim_trailing_comma(&mut result);

        result += "]";
    } else {
        for w in &windows {
            if !w.mapped() && !request.all {
                continue;
            }

            result += &get_window_data(w, format);
        }

        if result.is_empty() {
            return "no open windows".to_string();
        }
    }
    result
}

fn get_workspace_data(w: &WorkspaceSp, format: OutputFormat) -> String {
    let plastw = w.get_last_focused_window();
    let pmonitor = w.monitor.get().lock();
    let regular = dynamic_pointer_cast::<RegularWorkspace, _>(w);
    let persistent = regular.valid() && regular.is_persistent();

    let mut layout_name = "unknown".to_string();
    let space = w.space();
    if space.valid() {
        let algorithm = space.algorithm();
        if algorithm.valid() {
            if let Some(tiled_algo) = algorithm.tiled_algo().try_pin() {
                layout_name = algo_matcher().get_name_for_tiled_algo_algo(Some(&*tiled_algo));
            }
        }
    }

    let has_fullscreen = crate::managers::fullscreen::fullscreen_controller::controller()
        .has_fullscreen_workspace(w, true);
    let monitor_name = if pmonitor.valid() {
        pmonitor.name.get()
    } else {
        "?".to_string()
    };
    let monitor_id = if pmonitor.valid() {
        pmonitor.id.get().to_string()
    } else {
        "null".to_string()
    };
    let last_title = if plastw.valid() {
        plastw.metadata().title()
    } else {
        String::new()
    };

    if format == OutputFormat::Json {
        format!(
            r##"{{
    "address": "{}",{}
    "type": "{}",
    "name": "{}",
    "monitor": "{}",
    "monitorID": {},
    "windows": {},
    "hasfullscreen": {},
    "lastwindow": "0x{:x}",
    "lastwindowtitle": "{}",
    "ispersistent": {},
    "tiledLayout": "{}"
}}"##,
            escape_json_strings(&w.addressable_name()),
            workspace_id_json(w, "    "),
            workspace_type_to_string(w.type_()),
            escape_json_strings(&w.display_name()),
            escape_json_strings(&monitor_name),
            escape_json_strings(&monitor_id),
            w.get_window_count(None, None, None),
            tf(has_fullscreen),
            plastw.addr(),
            escape_json_strings(&last_title),
            tf(persistent),
            escape_json_strings(&layout_name),
        )
    } else {
        format!(
            "workspace {} ({}) on monitor {}:\n\tmonitorID: {}\n\twindows: {}\n\thasfullscreen: {}\n\tlastwindow: 0x{:x}\n\tlastwindowtitle: {}\n\tispersistent: \
             {}\n\ttiledLayout: {}\n\n",
            w.addressable_name(),
            w.display_name(),
            monitor_name,
            monitor_id,
            w.get_window_count(None, None, None),
            i32::from(has_fullscreen),
            plastw.addr(),
            last_title,
            i32::from(persistent),
            layout_name,
        )
    }
}

fn get_workspace_rule_data(r: &WorkspaceRule, format: OutputFormat) -> String {
    let bool_to_string = |b: bool| -> String { tf(b).to_string() };
    let gaps = |gap: &CssGapData| -> [i64; 4] { [gap.top, gap.right, gap.bottom, gap.left] };

    if format == OutputFormat::Json {
        let monitor = if r.monitor.is_empty() {
            String::new()
        } else {
            format!(
                ",\n    \"monitor\": \"{}\"",
                escape_json_strings(&r.monitor)
            )
        };
        let enabled = format!(",\n    \"enabled\": {}", bool_to_string(r.is_enabled()));
        let default_ = match r.is_default {
            Some(v) => format!(",\n    \"default\": {}", bool_to_string(v)),
            None => String::new(),
        };
        let persistent = match r.is_persistent {
            Some(v) => format!(",\n    \"persistent\": {}", bool_to_string(v)),
            None => String::new(),
        };
        let gaps_in = match &r.gaps_in {
            Some(g) => {
                let g = gaps(g);
                format!(
                    ",\n    \"gapsIn\": [{}, {}, {}, {}]",
                    g[0], g[1], g[2], g[3]
                )
            }
            None => String::new(),
        };
        let gaps_out = match &r.gaps_out {
            Some(g) => {
                let g = gaps(g);
                format!(
                    ",\n    \"gapsOut\": [{}, {}, {}, {}]",
                    g[0], g[1], g[2], g[3]
                )
            }
            None => String::new(),
        };
        let border_size = match r.border_size {
            Some(v) => format!(",\n    \"borderSize\": {v}"),
            None => String::new(),
        };
        let border = match r.no_border {
            Some(v) => format!(",\n    \"border\": {}", bool_to_string(!v)),
            None => String::new(),
        };
        let rounding = match r.no_rounding {
            Some(v) => format!(",\n    \"rounding\": {}", bool_to_string(!v)),
            None => String::new(),
        };
        let decorate = match r.decorate {
            Some(v) => format!(",\n    \"decorate\": {}", bool_to_string(v)),
            None => String::new(),
        };
        let shadow = match r.no_shadow {
            Some(v) => format!(",\n    \"shadow\": {}", bool_to_string(!v)),
            None => String::new(),
        };
        let default_name = match &r.default_name {
            Some(v) => format!(",\n    \"defaultName\": \"{}\"", escape_json_strings(v)),
            None => String::new(),
        };
        let on_created_empty = match &r.on_created_empty_run_cmd {
            Some(v) => format!(",\n    \"onCreatedEmpty\": \"{}\"", escape_json_strings(v)),
            None => String::new(),
        };

        format!(
            r##"{{
    "workspaceString": "{}"{}{}{}{}{}{}{}{}{}{}{}{}{}
}}"##,
            escape_json_strings(&r.workspace_string),
            enabled,
            monitor,
            default_,
            persistent,
            gaps_in,
            gaps_out,
            border_size,
            border,
            rounding,
            decorate,
            shadow,
            default_name,
            on_created_empty,
        )
    } else {
        let unset = || "<unset>".to_string();
        let monitor = format!(
            "\tmonitor: {}\n",
            if r.monitor.is_empty() {
                unset()
            } else {
                escape_json_strings(&r.monitor)
            }
        );
        let enabled = format!("\tenabled: {}\n", bool_to_string(r.is_enabled()));
        let default_ = format!(
            "\tdefault: {}\n",
            r.is_default.map_or_else(unset, bool_to_string)
        );
        let persistent = format!(
            "\tpersistent: {}\n",
            r.is_persistent.map_or_else(unset, bool_to_string)
        );
        let gaps_in = match &r.gaps_in {
            Some(g) => {
                let g = gaps(g);
                format!("\tgapsIn: {} {} {} {}\n", g[0], g[1], g[2], g[3])
            }
            None => "\tgapsIn: <unset>\n".to_string(),
        };
        let gaps_out = match &r.gaps_out {
            Some(g) => {
                let g = gaps(g);
                format!("\tgapsOut: {} {} {} {}\n", g[0], g[1], g[2], g[3])
            }
            None => "\tgapsOut: <unset>\n".to_string(),
        };
        let border_size = format!(
            "\tborderSize: {}\n",
            r.border_size.map_or_else(unset, |v| v.to_string())
        );
        let border = format!(
            "\tborder: {}\n",
            r.no_border.map_or_else(unset, |v| bool_to_string(!v))
        );
        let rounding = format!(
            "\trounding: {}\n",
            r.no_rounding.map_or_else(unset, |v| bool_to_string(!v))
        );
        let decorate = format!(
            "\tdecorate: {}\n",
            r.decorate.map_or_else(unset, bool_to_string)
        );
        let shadow = format!(
            "\tshadow: {}\n",
            r.no_shadow.map_or_else(unset, |v| bool_to_string(!v))
        );
        let default_name = format!(
            "\tdefaultName: {}\n",
            r.default_name.clone().unwrap_or_else(unset)
        );
        let on_created_empty = format!(
            "\tonCreatedEmpty: {}\n",
            r.on_created_empty_run_cmd.clone().unwrap_or_else(unset)
        );

        format!(
            "Workspace rule {}:\n{}{}{}{}{}{}{}{}{}{}{}{}{}\n",
            escape_json_strings(&r.workspace_string),
            enabled,
            monitor,
            default_,
            persistent,
            gaps_in,
            gaps_out,
            border_size,
            border,
            rounding,
            decorate,
            shadow,
            default_name,
            on_created_empty,
        )
    }
}

fn active_workspace_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let monitor = focus_state().monitor();
    if !monitor.valid() {
        return "unsafe state".to_string();
    }

    let w = monitor.active_workspace.get();

    if !w.valid() {
        return "internal error".to_string();
    }

    get_workspace_data(&w, format)
}

fn workspaces_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut result = String::new();

    if format == OutputFormat::Json {
        result += "[";
        for w in workspace_state().workspaces() {
            result += &get_workspace_data(&w.lock(), format);
            result += ",";
        }

        trim_trailing_comma(&mut result);
        result += "]";
    } else {
        for w in workspace_state().workspaces() {
            result += &get_workspace_data(&w.lock(), format);
        }
    }

    result
}

fn workspace_rules_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut result = String::new();
    let rules = workspace_rule_mgr().pin().get_all_workspace_rules();
    if format == OutputFormat::Json {
        result += "[";
        for r in &rules {
            result += &get_workspace_rule_data(&r.borrow(), format);
            result += ",";
        }

        trim_trailing_comma(&mut result);
        result += "]";
    } else {
        for r in &rules {
            result += &get_workspace_rule_data(&r.borrow(), format);
        }
    }

    result
}

fn active_window_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let pwindow = focus_state().window();

    if !(pwindow.valid() && pwindow.mapped()) {
        return if format == OutputFormat::Json {
            "{}"
        } else {
            "Invalid"
        }
        .to_string();
    }

    let mut result = get_window_data(&pwindow, format);

    if format == OutputFormat::Json {
        result.pop();
    }

    result
}

fn layers_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut result = String::new();

    if format == OutputFormat::Json {
        result += "{\n";

        for mon in monitor_state().monitors() {
            result += &format!(
                r##""{}": {{
    "levels": {{
"##,
                escape_json_strings(&mon.name.get())
            );

            for (layer_level, level) in mon.layer_surface_layers.iter().enumerate() {
                result += &format!(
                    r##"
        "{}": [
"##,
                    layer_level
                );
                let layers = level.snapshot();
                for layer in &layers {
                    let layer = layer.lock();
                    // Don't add the layer prematurely, before it's mapped, cuz some of its values are only correctly resolved when it's mapped
                    if !layer.mapped() {
                        continue;
                    }
                    let geometry = layer.geometry.get();
                    result += &format!(
                        r##"                {{
                    "address": "0x{:x}",
                    "x": {},
                    "y": {},
                    "w": {},
                    "h": {},
                    "alpha": {},
                    "namespace": "{}",
                    "pid": {}
                }},"##,
                        layer.addr(),
                        fmt_f64(geometry.x),
                        fmt_f64(geometry.y),
                        fmt_f64(geometry.w),
                        fmt_f64(geometry.h),
                        fmt_f64((layer.alpha().goal() as f64).clamp(0.0, 1.0)),
                        escape_json_strings(&layer.namespace.get()),
                        layer.get_pid()
                    );
                }

                trim_trailing_comma(&mut result);

                if !layers.is_empty() {
                    result += "\n        ";
                }

                result += "],";
            }

            trim_trailing_comma(&mut result);

            result += "\n    }\n},";
        }

        trim_trailing_comma(&mut result);

        result += "\n}\n";
    } else {
        for mon in monitor_state().monitors() {
            result += &format!("Monitor {}:\n", mon.name.get());
            const LEVEL_NAMES: [&str; 4] = ["background", "bottom", "top", "overlay"];
            for (layer_level, level) in mon.layer_surface_layers.iter().enumerate() {
                result += &format!(
                    "\tLayer level {} ({}):\n",
                    layer_level, LEVEL_NAMES[layer_level]
                );

                for layer in level.snapshot() {
                    let layer = layer.lock();
                    // Don't add the layer prematurely, before it's mapped, cuz some of its values are only correctly resolved when it's mapped
                    if !layer.mapped() {
                        continue;
                    }

                    let geometry = layer.geometry.get();
                    result += &format!(
                        "\t\tLayer {:x}: xywh: {} {} {} {}, a: {}, namespace: {}, pid: {}\n",
                        layer.addr(),
                        fmt_f64(geometry.x),
                        fmt_f64(geometry.y),
                        fmt_f64(geometry.w),
                        fmt_f64(geometry.h),
                        fmt_f64((layer.alpha().goal() as f64).clamp(0.0, 1.0)),
                        layer.namespace.get(),
                        layer.get_pid()
                    );
                }
            }
            result += "\n\n";
        }
    }

    result
}

fn config_errors_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut result = String::new();
    let curr_errors = mgr().map(|m| m.get_errors()).unwrap_or_default();
    let err_lines = VarList::new(&curr_errors, 0, '\n', false);
    if format == OutputFormat::Json {
        result += "[";
        for line in err_lines.iter() {
            result += &format!(
                r##"
	"{}","##,
                escape_json_strings(line)
            );
        }
        trim_trailing_comma(&mut result);
        result += "\n]\n";
    } else {
        for line in err_lines.iter() {
            result += &format!("{line}\n");
        }
    }
    result
}

/// The reply of `configsources` and `configfiles` without a configuration
/// manager (a JSON object with `error` for the `j/` forms).
fn no_config_manager(format: OutputFormat) -> String {
    const MESSAGE: &str = "no configuration manager";
    if format == OutputFormat::Json {
        serde_json::json!({ "error": MESSAGE }).to_string()
    } else {
        MESSAGE.to_string()
    }
}

/// `configsources` (`j/configsources`): where the options and list entries
/// of the committed generation come from (crate::config::sources).
fn config_sources_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let Some(manager) = crate::config::manager::LuaConfigManager::current() else {
        return no_config_manager(format);
    };
    if format == OutputFormat::Json {
        crate::config::sources::sources_json(&manager)
    } else {
        crate::config::sources::sources_text(&manager)
    }
}

/// `configfiles` (`j/configfiles`): the planned files of the committed
/// generation with their statuses, the switches and the errors
/// (crate::config::sources).
fn config_files_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let Some(manager) = crate::config::manager::LuaConfigManager::current() else {
        return no_config_manager(format);
    };
    if format == OutputFormat::Json {
        crate::config::sources::files_json(&manager)
    } else {
        crate::config::sources::files_text(&manager)
    }
}

fn devices_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut result = String::new();
    let input = G_INPUT_MANAGER.pin();

    let get_mod_state = |keyboard: &Sp<dyn IKeyboard>, xkb_mod_name: &str| -> bool {
        let keymap = keyboard.keyboard_base().xkb_keymap.borrow().clone();
        let Some(keymap) = keymap else {
            return false;
        };
        let idx = hyperwm_xkb::keymap::xkb_keymap_mod_get_index(&keymap, xkb_mod_name);

        if idx == hyperwm_xkb::XKB_MOD_INVALID {
            return false;
        }

        (keyboard.keyboard_base().modifiers_state.get().locked & 1u32.wrapping_shl(idx)) > 0
    };

    let default_speed = |m: &Sp<dyn IPointer>| -> f64 {
        let backend_device = m.backend_device();
        if backend_device.valid() {
            let handle = backend_device.get_libinput_handle();
            if handle.valid() {
                return hypertk_libinput::libinput::libinput_device_config_accel_get_default_speed(
                    &handle,
                );
            }
        }
        0.0
    };

    if format == OutputFormat::Json {
        result += "{\n";
        result += "\"mice\": [\n";

        for m in input.pointers.snapshot() {
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "name": "{}",
        "defaultSpeed": {:.5},
        "scrollFactor": {:.2}
    }},"##,
                m.addr(),
                escape_json_strings(&m.hid_base().config_name.get()),
                default_speed(&m),
                m.pointer_base().scroll_factor.get().unwrap_or(-1.0)
            );
        }

        trim_trailing_comma(&mut result);
        result += "\n],\n";

        result += "\"keyboards\": [\n";
        for k in input.keyboards.snapshot() {
            let index_opt = k.get_active_layout_index();
            let ki = index_opt.map_or_else(|| "none".to_string(), |i| i.to_string());
            let km = k.get_active_layout();
            let rules = k.keyboard_base().current_rules.get();
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "name": "{}",
        "rules": "{}",
        "model": "{}",
        "layout": "{}",
        "variant": "{}",
        "options": "{}",
        "active_layout_index": {},
        "active_keymap": "{}",
        "capsLock": {},
        "numLock": {},
        "main": {}
    }},"##,
                k.addr(),
                escape_json_strings(&k.hid_base().config_name.get()),
                escape_json_strings(&rules.rules),
                escape_json_strings(&rules.model),
                escape_json_strings(&rules.layout),
                escape_json_strings(&rules.variant),
                escape_json_strings(&rules.options),
                ki,
                escape_json_strings(&km),
                tf(get_mod_state(&k, hyperwm_xkb::XKB_MOD_NAME_CAPS)),
                tf(get_mod_state(&k, hyperwm_xkb::XKB_MOD_NAME_NUM)),
                tf(k.keyboard_base().active.get())
            );
        }

        trim_trailing_comma(&mut result);
        result += "\n],\n";

        result += "\"tablets\": [\n";

        for d in input.tablet_pads.snapshot() {
            let parent = d.parent.get().lock();
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "type": "tabletPad",
        "belongsTo": {{
            "address": "0x{:x}",
            "name": "{}"
        }}
    }},"##,
                d.addr(),
                parent.addr(),
                escape_json_strings(&if parent.valid() {
                    parent.hid_base().config_name.get()
                } else {
                    String::new()
                })
            );
        }

        for d in input.tablets.snapshot() {
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "name": "{}"
    }},"##,
                d.addr(),
                escape_json_strings(&d.hid_base().config_name.get())
            );
        }

        for d in input.tablet_tools.snapshot() {
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "type": "tabletTool"
    }},"##,
                d.addr()
            );
        }

        trim_trailing_comma(&mut result);
        result += "\n],\n";

        result += "\"touch\": [\n";

        for d in input.touches.snapshot() {
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "name": "{}"
    }},"##,
                d.addr(),
                escape_json_strings(&d.hid_base().config_name.get())
            );
        }

        trim_trailing_comma(&mut result);
        result += "\n],\n";

        result += "\"switches\": [\n";

        for d in input.switches.snapshot() {
            let device = d.p_device.lock();
            result += &format!(
                r##"    {{
        "address": "0x{:x}",
        "name": "{}"
    }},"##,
                d.addr(),
                escape_json_strings(&if device.valid() {
                    device.get_name()
                } else {
                    String::new()
                })
            );
        }

        trim_trailing_comma(&mut result);
        result += "\n]\n";

        result += "}\n";
    } else {
        result += "mice:\n";

        for m in input.pointers.snapshot() {
            result += &format!(
                "\tMouse at {:x}:\n\t\t{}\n\t\t\tdefault speed: {:.5}\n\t\t\tscroll factor: {:.2}\n",
                m.addr(),
                m.hid_base().config_name.get(),
                default_speed(&m),
                m.pointer_base().scroll_factor.get().unwrap_or(-1.0)
            );
        }

        result += "\n\nKeyboards:\n";

        for k in input.keyboards.snapshot() {
            let index_opt = k.get_active_layout_index();
            let ki = index_opt.map_or_else(|| "none".to_string(), |i| i.to_string());
            let km = k.get_active_layout();
            let rules = k.keyboard_base().current_rules.get();
            result += &format!(
                "\tKeyboard at {:x}:\n\t\t{}\n\t\t\trules: r \"{}\", m \"{}\", l \"{}\", v \"{}\", o \"{}\"\n\t\t\tactive layout index: {}\n\t\t\tactive keymap: \
                 {}\n\t\t\tcapsLock: \
                 {}\n\t\t\tnumLock: {}\n\t\t\tmain: {}\n",
                k.addr(),
                k.hid_base().config_name.get(),
                rules.rules,
                rules.model,
                rules.layout,
                rules.variant,
                rules.options,
                ki,
                km,
                yn(get_mod_state(&k, hyperwm_xkb::XKB_MOD_NAME_CAPS)),
                yn(get_mod_state(&k, hyperwm_xkb::XKB_MOD_NAME_NUM)),
                yn(k.keyboard_base().active.get())
            );
        }

        result += "\n\nTablets:\n";

        for d in input.tablet_pads.snapshot() {
            let parent = d.parent.get().lock();
            result += &format!(
                "\tTablet Pad at {:x} (belongs to {:x} -> {})\n",
                d.addr(),
                parent.addr(),
                if parent.valid() {
                    parent.hid_base().config_name.get()
                } else {
                    String::new()
                }
            );
        }

        for d in input.tablets.snapshot() {
            let size = d.backend_device().tablet_base().physical_size.get();
            result += &format!(
                "\tTablet at {:x}:\n\t\t{}\n\t\t\tsize: {}x{}mm\n",
                d.addr(),
                d.hid_base().config_name.get(),
                fmt_f64(size.x),
                fmt_f64(size.y)
            );
        }

        for d in input.tablet_tools.snapshot() {
            result += &format!("\tTablet Tool at {:x}\n", d.addr());
        }

        result += "\n\nTouch:\n";

        for d in input.touches.snapshot() {
            result += &format!(
                "\tTouch Device at {:x}:\n\t\t{}\n",
                d.addr(),
                d.hid_base().config_name.get()
            );
        }

        result += "\n\nSwitches:\n";

        for d in input.switches.snapshot() {
            let device = d.p_device.lock();
            result += &format!(
                "\tSwitch Device at {:x}:\n\t\t{}\n",
                d.addr(),
                if device.valid() {
                    device.get_name()
                } else {
                    String::new()
                }
            );
        }
    }

    result
}

fn animations_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut ret = String::new();

    // the maps are sorted by name so that the reply is stable.
    let configs: BTreeMap<String, Sp<AnimationPropertyConfig>> = animation_tree()
        .pin()
        .get_animation_config()
        .into_iter()
        .collect();
    let beziers: BTreeMap<String, Sp<BezierCurve>> = crate::animation::animation_manager::mgr()
        .pin()
        .get_all_beziers()
        .into_iter()
        .collect();

    if format == OutputFormat::Normal {
        ret += "animations:\n";

        for (name, ac) in &configs {
            ret += &format!(
                "\n\tname: {}\n\t\toverridden: {}\n\t\tbezier: {}\n\t\tenabled: {}\n\t\tspeed: {:.2}\n\t\tstyle: {}\n",
                name,
                i32::from(ac.overridden.get()),
                ac.internal_bezier.get(),
                ac.internal_enabled.get(),
                ac.internal_speed.get(),
                ac.internal_style.get()
            );
        }

        ret += "beziers:\n";

        for (name, bz) in &beziers {
            let control_points = bz.get_control_points();
            ret += &format!(
                "\n\tname: {}\n\t\tX0: {:.2}\n\t\tY0: {:.2}\n\t\tX1: {:.2}\n\t\tY1: {:.2}",
                name,
                control_points[1].x,
                control_points[1].y,
                control_points[2].x,
                control_points[2].y
            );
        }
    } else {
        // json

        ret += "[[";
        for (name, ac) in &configs {
            ret += &format!(
                r##"
{{
    "name": "{}",
    "overridden": {},
    "bezier": "{}",
    "enabled": {},
    "speed": {:.2},
    "style": "{}"
}},"##,
                name,
                tf(ac.overridden.get()),
                escape_json_strings(&ac.internal_bezier.get()),
                tf(ac.internal_enabled.get() != 0),
                ac.internal_speed.get(),
                escape_json_strings(&ac.internal_style.get())
            );
        }

        // `ret[ret.length() - 1] = ']'`
        ret.pop();
        ret.push(']');

        ret += ",\n[";

        for (name, bz) in &beziers {
            let control_points = bz.get_control_points();
            ret += &format!(
                r##"
{{
    "name": "{}",
    "X0": {:.2},
    "Y0": {:.2},
    "X1": {:.2},
    "Y1": {:.2}
}},"##,
                escape_json_strings(name),
                control_points[1].x,
                control_points[1].y,
                control_points[2].x,
                control_points[2].y
            );
        }

        trim_trailing_comma(&mut ret);

        ret += "]]";
    }

    ret
}

fn rollinglog_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut result = String::new();

    if format == OutputFormat::Json {
        result += "[\n\"log\":\"";
        result += &escape_json_strings(&logger().rolling());
        result += "\"]";
    } else {
        result = logger().rolling();
    }

    result
}

fn global_shortcuts_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut ret = String::new();
    let shortcuts = PROTO_GLOBAL_SHORTCUTS
        .try_pin()
        .map(|p| p.get_all_shortcuts())
        .unwrap_or_default();
    let hotkeys = hotkey_mgr()
        .try_pin()
        .map(|m| m.bound())
        .unwrap_or_default();
    if format == OutputFormat::Normal {
        for sh in &shortcuts {
            ret += &format!("{}:{} -> {}\n", sh.appid, sh.id, sh.description);
        }
        for hk in &hotkeys {
            ret += &format!(
                "{}:{} -> {}\n",
                hk.app_id(),
                hk.trigger().label(),
                hk.description()
            );
        }
        if ret.is_empty() {
            ret = "none".to_string();
        }
    } else {
        ret += "[";
        for sh in &shortcuts {
            ret += &format!(
                r##"
{{
    "name": "{}",
    "description": "{}"
}},"##,
                escape_json_strings(&format!("{}:{}", sh.appid, sh.id)),
                escape_json_strings(&sh.description)
            );
        }
        for hk in &hotkeys {
            ret += &format!(
                r##"
{{
    "name": "{}",
    "description": "{}",
    "app_id": "{}",
    "trigger": "{}"
}},"##,
                escape_json_strings(&format!("{}:{}", hk.app_id(), hk.trigger().label())),
                escape_json_strings(&hk.description()),
                escape_json_strings(&hk.app_id()),
                escape_json_strings(&hk.trigger().label())
            );
        }
        trim_trailing_comma(&mut ret);
        ret += "]\n";
    }

    ret
}

fn bind_flag_names(bind: &Bind) -> String {
    const FLAGS: [(BindFlags, &str); 16] = [
        (BIND_FLAG_LOCKED, "locked"),
        (BIND_FLAG_RELEASE, "release"),
        (BIND_FLAG_REPEAT, "repeat"),
        (BIND_FLAG_LONG_PRESS, "long_press"),
        (BIND_FLAG_NON_CONSUMING, "non_consuming"),
        (BIND_FLAG_AUTO_CONSUMING, "auto_consuming"),
        (BIND_FLAG_TRANSPARENT, "transparent"),
        (BIND_FLAG_IGNORE_MODS, "ignore_mods"),
        (BIND_FLAG_DONT_INHIBIT, "dont_inhibit"),
        (BIND_FLAG_CLICK, "click"),
        (BIND_FLAG_DRAG, "drag"),
        (BIND_FLAG_SUBMAP_UNIVERSAL, "submap_universal"),
        (BIND_FLAG_ALLOW_INPUT_CAPTURE, "allow_input_capture"),
        (BIND_FLAG_DEVICE_INCLUSIVE, "device_inclusive"),
        (BIND_FLAG_CATCH_ALL, "catch_all"),
        (BIND_FLAG_MOUSE, "mouse"),
    ];

    let mut result = String::new();
    for (flag, name) in FLAGS {
        if !bind.has_flag(flag) {
            continue;
        }

        if !result.is_empty() {
            result += ", ";
        }
        result += name;
    }

    result
}

fn binds_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut ret = String::new();
    let binds = keybind_mgr().pin().registry().binds();

    // the key of a bind: empty for a catch-all or a keycode bind, else the last key name
    let key_of = |kb: &Bind| -> (String, u32) {
        let keys = kb.keys();
        let key_names = kb.key_names();
        let keycode = keys.last().and_then(|k| k.keycode());
        let key = if kb.has_flag(BIND_FLAG_CATCH_ALL) || keycode.is_some() || key_names.is_empty() {
            String::new()
        } else {
            key_names.last().cloned().unwrap_or_default()
        };
        (key, keycode.unwrap_or(0))
    };

    if format == OutputFormat::Normal {
        for kb in &binds {
            let metadata = kb.metadata();
            let (key, keycode) = key_of(kb);

            ret += &format!(
                "bind\n\tflags: {}\n\tmodmask: {}\n\tsubmap: {}\n\tkey: {}\n\tkeycode: {}\n\tcatchall: {}\n\tdescription: {}\n\tdispatcher: {}\n\targ: {}\n\n",
                bind_flag_names(kb),
                kb.modifier_mask().0 as u32,
                metadata.submap,
                if key.is_empty() {
                    metadata.display_key.clone()
                } else {
                    key
                },
                keycode,
                kb.has_flag(BIND_FLAG_CATCH_ALL),
                metadata.description.clone().unwrap_or_default(),
                metadata.handler,
                metadata.argument
            );
        }
    } else {
        // json
        ret += "[";
        for kb in &binds {
            let metadata = kb.metadata();
            let (key, keycode) = key_of(kb);

            ret += &format!(
                r##"
{{
    "locked": {},
    "mouse": {},
    "release": {},
    "repeat": {},
    "longPress": {},
    "non_consuming": {},
    "auto_consuming": {},
    "has_description": {},
    "modmask": {},
    "submap": "{}",
    "submap_universal": "{}",
    "key": "{}",
    "keycode": {},
    "catch_all": {},
    "description": "{}",
    "allow_input_capture": {},
    "dispatcher": "{}",
    "arg": "{}"
}},"##,
                tf(kb.has_flag(BIND_FLAG_LOCKED)),
                tf(kb.has_flag(BIND_FLAG_MOUSE)),
                tf(kb.has_flag(BIND_FLAG_RELEASE)),
                tf(kb.has_flag(BIND_FLAG_REPEAT)),
                tf(kb.has_flag(BIND_FLAG_LONG_PRESS)),
                tf(kb.has_flag(BIND_FLAG_NON_CONSUMING)),
                tf(kb.has_flag(BIND_FLAG_AUTO_CONSUMING)),
                tf(metadata.description.is_some()),
                kb.modifier_mask().0 as u32,
                escape_json_strings(&metadata.submap),
                tf(kb.has_flag(BIND_FLAG_SUBMAP_UNIVERSAL)),
                escape_json_strings(&key),
                keycode,
                tf(kb.has_flag(BIND_FLAG_CATCH_ALL)),
                escape_json_strings(&metadata.description.clone().unwrap_or_default()),
                tf(kb.has_flag(BIND_FLAG_ALLOW_INPUT_CAPTURE)),
                escape_json_strings(&metadata.handler),
                escape_json_strings(&metadata.argument)
            );
        }
        trim_trailing_comma(&mut ret);
        ret += "]";
    }

    ret
}

fn version_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    version(format)
}

fn status_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    crate::helpers::system_info::get_status(format)
}

fn deprecated_config_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let opts = mgr().map(|m| m.deprecation_notices()).unwrap_or_default();

    let mut ret = String::new();

    if format == OutputFormat::Json {
        ret += "[";
        for o in &opts {
            ret += &format!("\"{}\", ", escape_json_strings(o));
        }
        if !opts.is_empty() {
            ret.pop();
            ret.pop();
        }

        ret += "]";
    } else if !opts.is_empty() {
        for o in &opts {
            ret += &format!("{o}\n");
        }
    } else {
        ret = "all good!".to_string();
    }

    ret
}

fn system_info_request(request: &Request) -> String {
    system_info(request.format, request.include_config)
}

/// The code of an `eval` or `repl` request: everything after the first space.
fn script_code(request: &str) -> &str {
    request.split_once(' ').map_or("", |(_, code)| code)
}

/// Replies to `eval <code>` (unit lua-core; docs/SCRIPTING.md): runs Lua code
/// in the engine's state; the reply is what it printed and returned, `ok`, or
/// `error: <message>`.
fn eval_request(format: OutputFormat, request: String) -> String {
    let _ = format;
    crate::lua::eval(script_code(&request), false)
}

/// Replies to `repl <code>`, one line of hyperctl's interactive mode (unit
/// lua-core): as `eval`; a syntax error is `error: 3 <message>`, and one that
/// ends in `<eof>` makes hyperctl ask for the next line.
fn repl_request(format: OutputFormat, request: String) -> String {
    let _ = format;
    crate::lua::eval(script_code(&request), true)
}

/// Replies to `keyword <name> <value>` (owner: unit keyword): sets a value of the
/// runtime layer above the files (`LuaConfigManager::apply_keyword`); `keyword reset
/// <name> [<selector>]` drops runtime values (`LuaConfigManager::drop_runtime_value`).
/// The reply is `ok` or the error, which `configerrors` lists too.
fn keyword_request(format: OutputFormat, request: String) -> String {
    use crate::config::manager::LuaConfigManager;
    use crate::config::runtime::RuntimeSource;

    let _ = format;
    let rest = request
        .strip_prefix("keyword")
        .unwrap_or(&request)
        .trim_start();
    let (name, value) = match rest.split_once(char::is_whitespace) {
        Some((name, value)) => (name, value.trim()),
        None => (rest, ""),
    };
    let Some(manager) = LuaConfigManager::current() else {
        return "keyword: the configuration is not loaded".to_string();
    };
    if name == "reset" {
        let (target, selector) = match value.split_once(char::is_whitespace) {
            Some((target, selector)) => (target, selector.trim()),
            None => (value, ""),
        };
        return match manager.drop_runtime_value(Some(RuntimeSource::Keyword), target, selector) {
            Ok(_) => "ok".to_string(),
            Err(e) => e,
        };
    }
    match manager.apply_keyword(RuntimeSource::Keyword, name, value) {
        Ok(_) => "ok".to_string(),
        Err(e) => e,
    }
}

fn dispatch_request(format: OutputFormat, in_: String) -> String {
    let _ = format;
    // get rid of the dispatch keyword
    let in_ = match in_.find(' ') {
        Some(idx) => &in_[idx + 1..],
        None => &in_[..],
    };

    // HyperWM's classic syntax: the dispatcher's name, then its argument (docs/SKELETON.md section 4.9).
    let (name, arg) = match in_.split_once(' ') {
        Some((name, arg)) => (name, arg),
        None => (in_, ""),
    };

    let result = dispatcher_registry().dispatch(name, arg);
    if result.success {
        return "ok".to_string();
    }

    result.error
}

fn reload_request(format: OutputFormat, request: String) -> String {
    let _ = format;

    if request.ends_with("full-reset") {
        // perform a full config reset. First, reset config manager and load it anew. Then,
        // flush all config value caches. This will momentarily degrade performance
        // but a config load will be slow enough for this not to matter probably
        set_mgr(Up::null());
        flush_cached_cfg_path();
        init_config_manager();
        flush_caches();
        if let Some(mgr) = mgr() {
            mgr.init();
        }
        flush_caches();

        return "ok".to_string();
    }

    if let Some(mgr) = mgr() {
        mgr.reload();
    }

    "ok".to_string()
}

fn kill_request(format: OutputFormat, request: String) -> String {
    let _ = (format, request);
    G_INPUT_MANAGER
        .pin()
        .set_click_mode(ClickBehaviorMode::Kill);

    "ok".to_string()
}

fn cursor_pos_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let cursorpos = pointer_manager::mgr()
        .pin()
        .untransformed_position()
        .floor();

    if format == OutputFormat::Normal {
        format!("{}, {}", cursorpos.x as i32, cursorpos.y as i32)
    } else {
        format!(
            r##"
{{
    "x": {},
    "y": {}
}}
"##,
            cursorpos.x as i32, cursorpos.y as i32
        )
    }
}

fn dispatch_set_cursor(format: OutputFormat, request: String) -> String {
    let _ = format;
    let vars = VarList::new(&request, 0, ' ', false);

    let sizestr = vars.get(vars.size().wrapping_sub(1));
    let mut theme = String::new();
    for i in 1..vars.size().saturating_sub(1) {
        theme += &format!("{} ", vars.get(i));
    }
    if !theme.is_empty() {
        theme.pop();
    }

    let size = match stoi(&sizestr) {
        Ok(size) => size,
        Err(_) => return "size not int".to_string(),
    };

    if size <= 0 {
        return "size not positive".to_string();
    }

    if !cursor_mgr().pin().change_theme(&theme, size) {
        return "failed to set cursor".to_string();
    }

    "ok".to_string()
}

fn switch_xkb_layout_request(format: OutputFormat, request: String) -> String {
    let _ = format;
    let vars = VarList::new(&request, 0, ' ', false);

    let kb = vars.get(1);
    let cmd = vars.get(2);

    let mut p_keyboard: Sp<dyn IKeyboard> = Sp::null();

    let update_keyboard = |keeb: &Sp<dyn IKeyboard>, cmd: &str| -> Option<String> {
        let keymap = keeb.keyboard_base().xkb_keymap.get()?;
        let state = keeb.keyboard_base().xkb_state.get()?;
        let layouts = xkb_keymap_num_layouts(&keymap);
        let mut active_layout: u32 = 0;
        while active_layout < layouts {
            if xkb_state_layout_index_is_active(&state, active_layout, XKB_STATE_LAYOUT_EFFECTIVE)
                == 1
            {
                break;
            }

            active_layout += 1;
        }

        let modifiers = keeb.keyboard_base().modifiers_state.get();
        if cmd == "next" {
            keeb.update_modifiers(
                modifiers.depressed,
                modifiers.latched,
                modifiers.locked,
                if active_layout > layouts {
                    0
                } else {
                    active_layout + 1
                },
            );
        } else if cmd == "prev" {
            keeb.update_modifiers(
                modifiers.depressed,
                modifiers.latched,
                modifiers.locked,
                if active_layout == 0 {
                    layouts.wrapping_sub(1)
                } else {
                    active_layout - 1
                },
            );
        } else {
            let requested_layout = match stoi(cmd) {
                Ok(requested) => requested,
                Err(_) => return Some("invalid arg 2".to_string()),
            };

            if requested_layout < 0 || requested_layout as u64 > layouts.wrapping_sub(1) as u64 {
                return Some(format!("layout idx out of range of {layouts}"));
            }

            keeb.update_modifiers(
                modifiers.depressed,
                modifiers.latched,
                modifiers.locked,
                requested_layout as u32,
            );
        }

        None
    };

    let input = G_INPUT_MANAGER.pin();
    if kb == "main" || kb == "active" || kb == "current" {
        for k in input.keyboards.snapshot() {
            if !k.keyboard_base().active.get() {
                continue;
            }

            p_keyboard = k;
            break;
        }
    } else if kb == "all" {
        let mut result = String::new();
        for k in input.keyboards.snapshot() {
            if let Some(res) = update_keyboard(&k, &cmd) {
                result += &format!("{res}\n");
            }
        }
        return if result.is_empty() {
            "ok".to_string()
        } else {
            result
        };
    } else {
        let wanted = device_name_to_internal_string(&kb);
        let k = input
            .keyboards
            .find(|other| other.hid_base().config_name.get() == wanted);

        match k {
            Some(k) => p_keyboard = k,
            None => return "device not found".to_string(),
        }
    }

    if !p_keyboard.valid() {
        return "no device".to_string();
    }

    if let Some(result) = update_keyboard(&p_keyboard, &cmd) {
        return result;
    }

    "ok".to_string()
}

fn dispatch_seterror(format: OutputFormat, request: String) -> String {
    let _ = format;
    let vars = VarList::new(&request, 0, ' ', false);

    let mut error_message = String::new();

    if vars.size() < 3 {
        error_overlay().pin().destroy();

        if vars.size() == 2 && !vars.get(1).contains("dis") {
            return "var 1 not color or disable".to_string();
        }

        return "ok".to_string();
    }

    let color = ColorRgba::from_hex(parse_color(&vars.get(1)).unwrap_or(0) as u64);

    for i in 2..vars.size() {
        error_message += &(vars.get(i) + " ");
    }

    if error_message.is_empty() {
        error_overlay().pin().destroy();
    } else {
        error_message.pop(); // pop last space
        error_overlay().pin().queue_create(error_message, &color);
    }

    "ok".to_string()
}

/// What a window property's value of this type prints as.
trait GetpropValue {
    fn text(&self) -> String;
}

impl GetpropValue for bool {
    fn text(&self) -> String {
        tf(*self).to_string()
    }
}

impl GetpropValue for i32 {
    fn text(&self) -> String {
        self.to_string()
    }
}

impl GetpropValue for i64 {
    fn text(&self) -> String {
        self.to_string()
    }
}

impl GetpropValue for f32 {
    fn text(&self) -> String {
        fmt_f32(*self)
    }
}

fn dispatch_get_prop(format: OutputFormat, request: String) -> String {
    let vars = VarList::new(&request, 0, ' ', false);

    if vars.size() < 3 {
        return "not enough args".to_string();
    }

    let winregex = vars.get(1);
    let prop = vars.get(2);

    let pwindow = view_state().query().selector(&winregex).run_window();

    if !pwindow.valid() {
        return "window not found".to_string();
    }

    let formnorm = format == OutputFormat::Normal;
    let rules = &pwindow.rule_applicator;

    let size_to_string = |max: bool| -> String {
        let size_value = if max {
            rules
                .max_size()
                .borrow()
                .to_optional()
                .unwrap_or(Vector2D::new(f64::INFINITY, f64::INFINITY))
        } else {
            rules
                .min_size()
                .borrow()
                .to_optional()
                .unwrap_or(Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE))
        };

        if formnorm {
            format!("{} {}", fmt_f64(size_value.x), fmt_f64(size_value.y))
        } else {
            // a double is formatted as `%f`
            let x_size_string = if size_value.x != f64::INFINITY {
                format!("{:.6}", size_value.x)
            } else {
                "null".to_string()
            };
            let y_size_string = if size_value.y != f64::INFINITY {
                format!("{:.6}", size_value.y)
            } else {
                "null".to_string()
            };
            format!(r#"{{"{prop}": [{x_size_string},{y_size_string}]}}"#)
        }
    };

    let border_color_to_string = |active: bool| -> String {
        thread_local! {
            static PACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.active_border");
            static PINACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.inactive_border");
            static PNOGROUPACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.nogroup_border_active");
            static PNOGROUPINACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.nogroup_border");
            static PGROUPACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_active");
            static PGROUPINACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_inactive");
            static PGROUPACTIVELOCKEDCOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_locked_active");
            static PGROUPINACTIVELOCKEDCOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_locked_inactive");
        }

        let group = pwindow.grouping().group();
        let group_locked = group.valid() && group.locked();
        let denied = pwindow.grouping().rules() & GROUP_DENY != 0;

        let border_color_string = if active {
            let color = if !group.valid() {
                if !denied {
                    PACTIVECOL.with(|c| c.get())
                } else {
                    PNOGROUPACTIVECOL.with(|c| c.get())
                }
            } else if group_locked {
                PGROUPACTIVELOCKEDCOL.with(|c| c.get())
            } else {
                PGROUPACTIVECOL.with(|c| c.get())
            };
            rules
                .active_border_color()
                .borrow()
                .to_optional()
                .unwrap_or(color)
                .to_string()
        } else {
            let color = if !group.valid() {
                if !denied {
                    PINACTIVECOL.with(|c| c.get())
                } else {
                    PNOGROUPINACTIVECOL.with(|c| c.get())
                }
            } else if group_locked {
                PGROUPINACTIVELOCKEDCOL.with(|c| c.get())
            } else {
                PGROUPINACTIVECOL.with(|c| c.get())
            };
            rules
                .inactive_border_color()
                .borrow()
                .to_optional()
                .unwrap_or(color)
                .to_string()
        };

        if formnorm {
            border_color_string
        } else {
            format!(r#"{{"{prop}": "{border_color_string}"}}"#)
        }
    };

    macro_rules! window_prop {
        ($accessor:ident) => {{
            let value = rules.$accessor().borrow().value_or_default().text();
            if formnorm {
                value
            } else {
                format!(r#"{{"{prop}": {value}}}"#)
            }
        }};
    }

    macro_rules! alpha_prop {
        ($accessor:ident, $get_alpha:expr) => {{
            let value = rules.$accessor().borrow().value_or_default();
            let text = if $get_alpha {
                fmt_f32(value.alpha)
            } else {
                tf(value.overridden).to_string()
            };
            if formnorm {
                text
            } else {
                format!(r#"{{"{prop}": {text}}}"#)
            }
        }};
    }

    match prop.as_str() {
        "animation" => {
            let animation_style = rules.animation_style().borrow().clone();
            if formnorm {
                animation_style.value_or("(unset)".to_string())
            } else {
                format!(
                    r#"{{"{prop}": "{}"}}"#,
                    animation_style.value_or(String::new())
                )
            }
        }
        "max_size" => size_to_string(true),
        "min_size" => size_to_string(false),
        "opacity" => alpha_prop!(alpha, true),
        "opacity_inactive" => alpha_prop!(alpha_inactive, true),
        "opacity_fullscreen" => alpha_prop!(alpha_fullscreen, true),
        "opacity_override" => alpha_prop!(alpha, false),
        "opacity_inactive_override" => alpha_prop!(alpha_inactive, false),
        "opacity_fullscreen_override" => alpha_prop!(alpha_fullscreen, false),
        "active_border_color" => border_color_to_string(true),
        "inactive_border_color" => border_color_to_string(false),
        "allows_input" => window_prop!(allows_input),
        "decorate" => window_prop!(decorate),
        "focus_on_activate" => window_prop!(focus_on_activate),
        "keep_aspect_ratio" => window_prop!(keep_aspect_ratio),
        "nearest_neighbor" => window_prop!(nearest_neighbor),
        "no_anim" => window_prop!(no_anim),
        "no_blur" => window_prop!(no_blur),
        "no_dim" => window_prop!(no_dim),
        "no_focus" => window_prop!(no_focus),
        "no_max_size" => window_prop!(no_max_size),
        "no_shadow" => window_prop!(no_shadow),
        "no_glow" => window_prop!(no_glow),
        "no_wobble" => window_prop!(no_wobble),
        "no_shortcuts_inhibit" => window_prop!(no_shortcuts_inhibit),
        "opaque" => window_prop!(opaque),
        "dim_around" => window_prop!(dim_around),
        "force_rgbx" => window_prop!(rgbx),
        "sync_fullscreen" => window_prop!(sync_fullscreen),
        "immediate" => window_prop!(tearing),
        "xray" => window_prop!(xray),
        "render_unfocused" => window_prop!(render_unfocused),
        "no_follow_mouse" => window_prop!(no_follow_mouse),
        "no_screen_share" => window_prop!(no_screen_share),
        "no_vrr" => window_prop!(no_vrr),
        "no_auto_hdr" => window_prop!(no_auto_hdr),
        "persistent_size" => window_prop!(persistent_size),
        "stay_focused" => window_prop!(stay_focused),
        "idle_inhibit" => window_prop!(idle_inhibit_mode),
        "border_size" => window_prop!(border_size),
        "rounding" => window_prop!(rounding),
        "rounding_power" => window_prop!(rounding_power),
        "scroll_mouse" => window_prop!(scroll_mouse),
        "scroll_touchpad" => window_prop!(scroll_touchpad),
        _ => "prop not found".to_string(),
    }
}

fn dispatch_get_option(format: OutputFormat, request: String) -> String {
    let mut request = request;
    let mut curitem = String::new();

    let mut next_item = || {
        match request.find(' ') {
            Some(idx) => {
                curitem = request[..idx].to_string();
                request = request[idx + 1..].to_string();
            }
            None => {
                curitem = request.clone();
                request = String::new();
            }
        }

        curitem = trim(&curitem).to_string();
    };

    next_item();
    next_item();

    let Some(slot) = mgr().and_then(|m| m.get_config_slot(&curitem)) else {
        return "no such option".to_string();
    };

    let data = slot.data();
    let set = slot.set_by_user();

    if format == OutputFormat::Normal {
        match data {
            ConfigData::Int(v) => format!("int: {v}\nset: {set}"),
            ConfigData::Bool(v) => format!("bool: {v}\nset: {set}"),
            ConfigData::Float(v) => format!("float: {v:.6}\nset: {set}"),
            ConfigData::Vec2(v) => {
                format!("vec2: [{}, {}]\nset: {set}", fmt_f32(v.x), fmt_f32(v.y))
            }
            ConfigData::String(v) => format!("str: {v}\nset: {set}"),
            ConfigData::CssGap(v) => format!("css gap data: {}\nset: {set}", v.to_string()),
            ConfigData::Gradient(v) => format!("gradient data: {}\nset: {set}", v.to_string()),
            ConfigData::FontWeight(v) => {
                format!("font weight data: {}\nset: {set}", v.to_string())
            }
        }
    } else {
        match data {
            ConfigData::Int(v) => {
                format!(r#"{{"option": "{curitem}", "int": {v}, "set": {set} }}"#)
            }
            ConfigData::Bool(v) => {
                format!(r#"{{"option": "{curitem}", "bool": {v}, "set": {set} }}"#)
            }
            ConfigData::Float(v) => {
                format!(r#"{{"option": "{curitem}", "float": {v:.6}, "set": {set} }}"#)
            }
            ConfigData::Vec2(v) => format!(
                r#"{{"option": "{curitem}", "vec2": [{},{}], "set": {set} }}"#,
                fmt_f32(v.x),
                fmt_f32(v.y)
            ),
            ConfigData::String(v) => {
                format!(r#"{{"option": "{curitem}", "str": "{v}", "set": {set} }}"#)
            }
            ConfigData::CssGap(v) => format!(
                r#"{{"option": "{curitem}", "css": "{}", "set": {set} }}"#,
                v.to_string()
            ),
            ConfigData::Gradient(v) => format!(
                r#"{{"option": "{curitem}", "gradient": "{}", "set": {set} }}"#,
                v.to_string()
            ),
            ConfigData::FontWeight(v) => format!(
                r#"{{"option": "{curitem}", "font_weight": "{}", "set": {set} }}"#,
                v.to_string()
            ),
        }
    }
}

fn decoration_request(format: OutputFormat, request: String) -> String {
    let vars = VarList::new(&request, 0, ' ', false);
    let pwindow = view_state().query().selector(&vars.get(1)).run_window();

    if !pwindow.valid() {
        return "none".to_string();
    }

    let mut result = String::new();
    let decorations = pwindow.presentation().decorations();
    if format == OutputFormat::Json {
        result += "[";
        for wd in &decorations {
            let (name, priority) = decoration_name_and_priority(wd);
            result +=
                &format!("{{\n\"decorationName\": \"{name}\",\n\"priority\": {priority}\n}},");
        }

        trim_trailing_comma(&mut result);
        result += "]";
    } else {
        result = "Decoration\tPriority\n".to_string();
        for wd in &decorations {
            let (name, priority) = decoration_name_and_priority(wd);
            result += &format!("{name}\t{priority}\n");
        }
    }

    result
}

/// The display name and the priority of a window decoration.
fn decoration_name_and_priority(wd: &Sp<dyn IWindowDecoration>) -> (String, u32) {
    (wd.get_display_name(), wd.get_positioning_info().priority)
}

fn dispatch_output(format: OutputFormat, request: String) -> String {
    let _ = format;
    let vars = VarList::new(&request, 0, ' ', false);

    if vars.size() < 2 {
        return "not enough args".to_string();
    }

    let mode = vars.get(1);

    let mut added = false;

    if !vars.get(3).is_empty() {
        for m in monitor_state().all_monitors() {
            if m.name.get() == vars.get(3) {
                return "Name already taken".to_string();
            }
        }
    }

    if mode == "create" || mode == "add" {
        if monitor_state().query().name(&vars.get(3)).run().valid() {
            return "A real monitor already uses that name.".to_string();
        }

        // without a backend no implementation replies.
        let backend = G_COMPOSITOR.pin().backend.get();
        let implementations = if backend.valid() {
            backend.get_implementations()
        } else {
            Vec::new()
        };
        for impl_ in implementations.into_iter().rev() {
            let type_ = impl_.type_();

            if type_ == BackendType::Headless
                && (vars.get(2) == "headless" || vars.get(2) == "auto")
            {
                added = true;
                impl_.create_output(&vars.get(3));
                break;
            }

            if type_ == BackendType::Wayland && (vars.get(2) == "wayland" || vars.get(2) == "auto")
            {
                added = true;
                impl_.create_output(&vars.get(3));
                break;
            }
        }

        if !added {
            return "no backend replied to the request".to_string();
        }
    } else if mode == "destroy" || mode == "remove" {
        let pmonitor = monitor_state().query().name(&vars.get(2)).run();

        if !pmonitor.valid() {
            return "output not found".to_string();
        }

        if !pmonitor.created_by_user.get() {
            return "cannot remove a real display. Use the monitor keyword.".to_string();
        }

        pmonitor.output.get().destroy();
    }

    "ok".to_string()
}

/// Handles the `plugin` request: HyperWM loads no plugins.
fn dispatch_plugin(request: &Request) -> Response {
    let vars = VarList::new(&request.command, 0, ' ', false);

    if vars.size() < 2 {
        return Response::text("not enough args");
    }

    let operation = vars.get(1);

    if operation == "load" {
        if vars.size() < 3 {
            return Response::text("not enough args");
        }

        // the plugin system does not exist: the promise of a load is rejected with the reason.
        let promise = Promise::<String>::make(|resolver| {
            resolver.reject("plugins are not supported: the shell is linked into the compositor (hyperwm-embed)");
        });

        return Response::promise(promise, ReplyMode::Close);
    } else if operation == "unload" {
        if vars.size() < 3 {
            return Response::text("not enough args");
        }

        return Response::text("plugin not loaded");
    } else if operation == "list" {
        if request.format == OutputFormat::Json {
            return Response::text("[]");
        }

        return Response::text("no plugins loaded");
    }

    Response::text("unknown opt")
}

fn dispatch_notify(format: OutputFormat, request: String) -> String {
    let _ = format;
    let vars = VarList::new(&request, 0, ' ', false);

    if vars.size() < 5 {
        return "not enough args".to_string();
    }

    let icon_arg = vars.get(1);

    if !is_number(&icon_arg, false) {
        return "invalid arg 1".to_string();
    }

    let mut icon = match stoi(&icon_arg) {
        Ok(icon) => icon,
        Err(_) => return "invalid arg 1".to_string(),
    };

    // `ICON_NONE`
    if !(0..=6).contains(&icon) {
        icon = 6;
    }

    let time_arg = vars.get(2);
    let time = match stoi(&time_arg) {
        Ok(time) => time,
        Err(_) => return "invalid arg 2".to_string(),
    };

    let color_result = match parse_color(&vars.get(3)) {
        Ok(color) => color,
        Err(_) => return "invalid arg 3".to_string(),
    };
    let color = ColorRgba::from_hex(color_result as u64);

    let mut msgidx = 4;
    let mut fontsize = 13.0f32;
    let arg = vars.get(msgidx);
    if arg.len() > 9 && arg.starts_with("fontsize:") {
        let fontsize_arg = &arg[9..];

        if !is_number(fontsize_arg, true) {
            return "invalid fontsize kwarg".to_string();
        }

        match stoi(fontsize_arg) {
            Ok(size) => fontsize = size as f32,
            Err(_) => return "invalid fontsize karg".to_string(),
        }

        msgidx += 1;
    }

    if vars.size() <= msgidx {
        return "not enough args".to_string();
    }

    let message = vars.join(" ", msgidx, 0);

    notification_overlay().pin().add_notification(
        &message,
        &color,
        time as f32,
        icon_from_int(icon),
        fontsize,
    );

    "ok".to_string()
}

/// The icon for the integers 0 to 6.
fn icon_from_int(icon: i32) -> Icons {
    match icon {
        0 => Icons::Warning,
        1 => Icons::Info,
        2 => Icons::Hint,
        3 => Icons::Error,
        4 => Icons::Confused,
        5 => Icons::Ok,
        _ => Icons::None,
    }
}

fn dispatch_dismiss_notify(format: OutputFormat, request: String) -> String {
    let _ = format;
    let vars = VarList::new(&request, 0, ' ', false);

    let mut amount = -1;

    if vars.size() > 1 {
        let amount_arg = vars.get(1);
        if !is_number(&amount_arg, false) {
            return "invalid arg 1".to_string();
        }

        amount = match stoi(&amount_arg) {
            Ok(amount) => amount,
            Err(_) => return "invalid arg 1".to_string(),
        };
    }

    notification_overlay().pin().dismiss_notifications(amount);

    "ok".to_string()
}

fn get_is_locked(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut locked_str = tf(G_SESSION_LOCK_MANAGER.pin().is_session_locked()).to_string();
    if format == OutputFormat::Json {
        locked_str = format!(
            r##"
{{
    "locked": {locked_str}
}}
"##
        );
    }
    locked_str
}

fn get_descriptions(format: OutputFormat, request: String) -> String {
    let _ = (format, request);
    hyperwm_config::values::config_values::get_as_json()
}

fn submap_request(format: OutputFormat, request: String) -> String {
    let _ = request;
    let mut submap = keybind_mgr().pin().current_submap();
    if submap.is_empty() {
        submap = "default".to_string();
    }

    if format == OutputFormat::Json {
        format!("\"{}\"\n", escape_json_strings(&submap))
    } else {
        format!("{submap}\n")
    }
}

fn reload_shaders(format: OutputFormat, request: String) -> String {
    let vars = VarList::new(&request, 0, ' ', false);

    if vars.size() > 2 {
        return "too many args".to_string();
    }

    let path = if vars.size() == 2 {
        vars.get(1)
    } else {
        String::new()
    };
    let ok = G_VULKAN.valid()
        && G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.reload_shaders(&path));

    if ok {
        if format == OutputFormat::Json {
            "{\"ok\": true}"
        } else {
            "ok"
        }
    } else if format == OutputFormat::Json {
        "{\"ok\": false}"
    } else {
        "error"
    }
    .to_string()
}

fn legacy_command(
    name: &str,
    match_: CommandMatch,
    handler: fn(OutputFormat, String) -> String,
) -> Command {
    Command {
        name: name.to_string(),
        match_,
        handler: Rc::new(move |request: &Request| {
            Response::text(handler(request.format, request.command.clone()))
        }),
    }
}

/// Registers the built-in requests and HyperWM's own requests
/// (see the note at the top of the file).
pub fn register_builtin_commands(socket: &Socket1) {
    use CommandMatch::{Exact, Prefix};

    socket.register_command(legacy_command("workspaces", Exact, workspaces_request));
    socket.register_command(legacy_command(
        "workspacerules",
        Exact,
        workspace_rules_request,
    ));
    socket.register_command(legacy_command(
        "activeworkspace",
        Exact,
        active_workspace_request,
    ));
    socket.register_command(Command {
        name: "clients".to_string(),
        match_: Exact,
        handler: Rc::new(|request: &Request| Response::text(clients_request(request))),
    });
    socket.register_command(legacy_command("kill", Exact, kill_request));
    socket.register_command(legacy_command("activewindow", Exact, active_window_request));
    socket.register_command(legacy_command("layers", Exact, layers_request));
    socket.register_command(legacy_command("version", Exact, version_request));
    socket.register_command(legacy_command("devices", Exact, devices_request));
    socket.register_command(legacy_command("cursorpos", Exact, cursor_pos_request));
    socket.register_command(legacy_command("binds", Exact, binds_request));
    socket.register_command(legacy_command(
        "globalshortcuts",
        Exact,
        global_shortcuts_request,
    ));
    socket.register_command(Command {
        name: "systeminfo".to_string(),
        match_: Exact,
        handler: Rc::new(|request: &Request| Response::text(system_info_request(request))),
    });
    socket.register_command(legacy_command("animations", Exact, animations_request));
    socket.register_command(Command {
        name: "rollinglog".to_string(),
        match_: Exact,
        handler: Rc::new(|request: &Request| {
            Response::text_with_mode(
                rollinglog_request(request.format, request.command.clone()),
                if request.follow {
                    ReplyMode::Follow
                } else {
                    ReplyMode::Close
                },
            )
        }),
    });
    socket.register_command(legacy_command("configerrors", Exact, config_errors_request));
    socket.register_command(legacy_command(
        "configsources",
        Exact,
        config_sources_request,
    ));
    socket.register_command(legacy_command("configfiles", Exact, config_files_request));
    socket.register_command(legacy_command("locked", Exact, get_is_locked));
    socket.register_command(legacy_command("descriptions", Exact, get_descriptions));
    socket.register_command(legacy_command("submap", Exact, submap_request));
    socket.register_command(legacy_command("status", Exact, status_request));
    socket.register_command(legacy_command(
        "deprecated-config",
        Exact,
        deprecated_config_request,
    ));

    socket.register_command(legacy_command("reloadshaders", Prefix, reload_shaders));
    socket.register_command(legacy_command("monitors", Prefix, monitors_request));
    socket.register_command(legacy_command("reload", Prefix, reload_request));
    socket.register_command(Command {
        name: "plugin".to_string(),
        match_: Prefix,
        handler: Rc::new(dispatch_plugin),
    });
    socket.register_command(legacy_command("notify", Prefix, dispatch_notify));
    socket.register_command(legacy_command(
        "dismissnotify",
        Prefix,
        dispatch_dismiss_notify,
    ));
    socket.register_command(legacy_command("getprop", Prefix, dispatch_get_prop));
    socket.register_command(legacy_command("seterror", Prefix, dispatch_seterror));
    socket.register_command(legacy_command(
        "switchxkblayout",
        Prefix,
        switch_xkb_layout_request,
    ));
    socket.register_command(legacy_command("output", Prefix, dispatch_output));
    socket.register_command(legacy_command("dispatch", Prefix, dispatch_request));
    socket.register_command(legacy_command("keyword", Prefix, keyword_request));
    socket.register_command(legacy_command("setcursor", Prefix, dispatch_set_cursor));
    socket.register_command(legacy_command("getoption", Prefix, dispatch_get_option));
    socket.register_command(legacy_command("decorations", Prefix, decoration_request));
    socket.register_command(legacy_command("eval", Prefix, eval_request));
    socket.register_command(legacy_command("repl", Prefix, repl_request));

    // HyperWM's own requests (see the note at the top of the file).
    socket.register_command(Command {
        name: "kiosk".to_string(),
        match_: Prefix,
        handler: Rc::new(crate::kiosk::ipc::kiosk_request),
    });
    socket.register_command(Command {
        name: "backgroundfreeze".to_string(),
        match_: Prefix,
        handler: Rc::new(crate::home::background::background_freeze_request),
    });
    socket.register_command(Command {
        name: "background".to_string(),
        match_: Prefix,
        handler: Rc::new(crate::home::background::background_request),
    });

    // the overview's dev functions (docs/OVERVIEW.md section 12.5; `overview_dev.rs`) are a request only where the dev gate is open.
    if dev_gate_open() {
        socket.register_command(Command {
            name: "overviewdev".to_string(),
            match_: Prefix,
            handler: Rc::new(overview_dev_request),
        });
    }
}

pub fn refresh_state() {
    monitor_rule_mgr().pin().schedule_reload();
    algo_matcher().update_workspace_layouts();

    {
        let input = G_INPUT_MANAGER.pin();
        input.set_keyboard_layout();
        input.set_pointer_configs();
        // `set_touch_device_configs` takes a device here; the call without one configures every touch device.
        for touch in input.touches.snapshot() {
            input.set_touch_device_configs(touch);
        }
        input.set_tablet_configs();
    }

    // the renderer is read with `try_pin()`: a compositor without a renderer (tests) has nothing to reload.
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.reload_screen_shader.set(true);
    }

    for monitor in monitor_state().monitors() {
        if monitor.valid() {
            monitor.blur_fb_dirty.set(true);
        }
    }

    for window in window_state().windows() {
        let workspace = window.workspace.get();
        if !window.mapped() || !workspace.valid() || !workspace.visible() {
            continue;
        }

        rule_engine().update_all_rules();
    }

    for workspace in workspace_state().workspaces() {
        let workspace = workspace.lock();
        if !workspace.valid() {
            continue;
        }

        workspace.update_windows();
        workspace.update_window_data();
        workspace.update_window_decos();
    }

    if let Some(renderer) = G_RENDERER.try_pin() {
        for monitor in monitor_state().monitors() {
            renderer.damage_monitor(&monitor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The expected strings are the shortest round-trip form of the number, scientific where it is shorter.
    #[test]
    fn shortest_form_of_a_float() {
        assert_eq!(fmt_f32(1.0), "1");
        assert_eq!(fmt_f32(0.5), "0.5");
        assert_eq!(fmt_f32(-2.25), "-2.25");
        assert_eq!(fmt_f32(0.0), "0");
        assert_eq!(fmt_f32(16_777_216.0), "16777216");
        assert_eq!(fmt_f32(1e7), "1e+07");
        assert_eq!(fmt_f32(1e-5), "1e-05");
        assert_eq!(fmt_f32(3.4e38), "3.4e+38");
        assert_eq!(fmt_f32(f32::INFINITY), "inf");
        assert_eq!(fmt_f32(f32::NEG_INFINITY), "-inf");
        assert_eq!(fmt_f32(f32::NAN), "nan");
    }

    #[test]
    fn shortest_form_of_a_double() {
        assert_eq!(fmt_f64(1.0), "1");
        assert_eq!(fmt_f64(0.0001), "1e-04");
        assert_eq!(fmt_f64(0.00001), "1e-05");
        assert_eq!(fmt_f64(1e16), "1e+16");
        assert_eq!(fmt_f64(100_000.0), "1e+05");
        assert_eq!(fmt_f64(123_456_789.0), "123456789");
        assert_eq!(fmt_f64(1e15), "1e+15");
        assert_eq!(fmt_f64(760.0), "760");
        assert_eq!(fmt_f64(f64::INFINITY), "inf");
    }

    #[test]
    fn trailing_comma_is_trimmed_once() {
        let mut s = "a,b,".to_string();
        trim_trailing_comma(&mut s);
        assert_eq!(s, "a,b");
        trim_trailing_comma(&mut s);
        assert_eq!(s, "a,b");
        let mut empty = String::new();
        trim_trailing_comma(&mut empty);
        assert_eq!(empty, "");
    }

    #[test]
    fn drm_formats_have_their_fourcc_names() {
        use hyperwm_drm::fourcc::{DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB2101010};
        assert_eq!(format_to_string(DRM_FORMAT_XRGB2101010), "XRGB2101010");
        assert_eq!(format_to_string(DRM_FORMAT_ARGB8888), "Invalid");
        assert_eq!(format_to_string(0), "Invalid");
    }
}
