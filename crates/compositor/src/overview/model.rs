// HyperWM: the model adapter of the overview (docs/OVERVIEW.md sections 1, 6 and 12). What
// hyper-shell read through IPC queries (`j/monitors`, `j/workspaces`, `j/clients`, `j/getoption`,
// `j/workspacerules`), read in process from the desktop model. BSD-3-Clause, as the rest of the compositor.
// Follows hyper-shell (Apache-2.0), commit fd0c645: its decoration-options module. See
// LICENSES/Apache-2.0.txt and NOTICE.
//
// The decoration options are what hyper-shell's decoration-options module read with `j/getoption` (Apache-2.0,
// written from its behaviour): `decoration:rounding` and `general:border_size` as integers, the smallest side of
// `general:gaps_out`, -1 while an option cannot be read. HyperWM reads them from its configuration whenever the model
// is built, so a configuration reload is seen at once (the shell's readers and their "read once more" are gone: there
// is no request in flight).
//
// The tiled layouts' window order (docs/OVERVIEW.md section 13.2 item 3) comes from `ITiledAlgorithm::window_order`,
// a HyperWM query on the tiled algorithms (scrolling and monocle answer it; dwindle and master keep no order of their
// own, and their rows order the windows by position).
//
// Owner (fleet Overview 2): unit overview2-glue; docs/OVERVIEW.md section 14. The architect of the fleet Overview 2
// added the signature of `window_order` (section 13.2 item 3).

//! The desktop model as hyperwm-overview reads it.

use std::collections::BTreeMap;

use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::model::{
    Decoration, Model, MonitorInfo, WindowInfo, Workspace, WorkspaceRule,
};
use hyperwm_overview::profile::{Profile, snap};

use crate::config::config_value::ConfigValue;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::GeometricValueType;
use crate::embed::model::{output_id, workspace_id};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
use crate::state::workspace::state::state as workspace_state;

/// The overview's model now: the enabled monitors (name, origin, profile with the work area from the reserved areas
/// and the shell's style or HyperWM's own, active workspace, the shell's overlay flag), the focused monitor, every
/// /// workspace (special ones named `special:...`), every window in the client order (address as bare hex, its
/// workspace, hidden as an inactive group member, floating, fullscreen, focus history rank, geometry, class, title,
/// the logical size of its current buffer), the tiled layouts' window order, the decoration options and the workspace
/// rules.
pub fn snapshot() -> Model {
    let decoration = decoration();
    let monitors: Vec<MonitorInfo> = enabled_monitors()
        .iter()
        .map(|monitor| MonitorInfo {
            name: monitor.name.get(),
            origin: point(monitor.position.get()),
            profile: profile_with(monitor, &decoration),
            active_workspace: workspace_id(&monitor.active_workspace.get()).0,
            shell_overlay_open: crate::embed::host::shell_overlay_open(output_id(monitor)),
            // HyperWM: home (docs/HOME.md section 2.4; hidden-windows).
            home: crate::home::home_manager::is_home(monitor),
        })
        .collect();
    let focused = focus_state().monitor();
    let focused_monitor = focused
        .try_deref()
        .map(|m| m.name.get())
        .filter(|name| monitors.iter().any(|m| &m.name == name));
    Model {
        monitors,
        focused_monitor,
        workspaces: workspaces(),
        windows: windows(),
        window_order: window_order(),
        decoration,
        workspace_rules: workspace_rules(),
    }
}

/// The tiled layouts' own window order by workspace id (docs/OVERVIEW.md section 13.2 item 3): for every workspace whose
/// tiled algorithm keeps an order of its own (`ITiledAlgorithm::window_order`: scrolling's columns left to right and
/// top to bottom within a column, monocle's cycle order), the addresses of its windows in that order; the others are
/// absent (their rows order the windows by position).
pub fn window_order() -> BTreeMap<i64, Vec<String>> {
    workspace_state()
        .workspaces_copy()
        .into_iter()
        .filter(|ws| ws.valid())
        .filter_map(|ws| layout_order(&ws).map(|order| (workspace_id(&ws).0, order)))
        .collect()
}

/// The window order of `ws`'s tiled algorithm (`ITiledAlgorithm::window_order`) as addresses of its mapped windows,
/// `None` when the workspace has no layout space or its algorithm keeps no order of its own.
fn layout_order(ws: &WorkspaceSp) -> Option<Vec<String>> {
    let space = ws.space();
    if !space.valid() {
        return None;
    }
    let algorithm = space.algorithm();
    if !algorithm.valid() {
        return None;
    }
    let tiled = algorithm.tiled_algo();
    if !tiled.valid() {
        return None;
    }
    let targets = tiled.pin().window_order()?;
    Some(
        targets
            .iter()
            .map(|target| target.window())
            .filter(|window| window.valid() && window.mapped())
            // HyperWM: a window in the background has left the overview (docs/BACKGROUND.md section 3.1).
            .filter(|window| !crate::home::hidden_state::window_in_background(window))
            .map(|window| address_of(&window))
            .collect(),
    )
}

/// The monitors the overview has: enabled, and not the compositor's unsafe fallback.
pub fn enabled_monitors() -> Vec<MonitorSp> {
    monitor_state()
        .monitors()
        .into_iter()
        // HyperWM: a kiosk output is no monitor of the desktop (docs/KIOSK.md section 3); `monitors()` leaves it out already, the filter keeps it so if that changes
        .filter(|m| {
            m.valid()
                && m.enabled.get()
                && !m.is_unsafe_fallback.get()
                && !crate::kiosk::kiosk_manager::is_kiosk_output(m)
        })
        .collect()
}

/// The enabled monitor named `name`, if any.
pub fn monitor_by_name(name: &str) -> MonitorSp {
    enabled_monitors()
        .into_iter()
        .find(|m| m.name.get() == name)
        .unwrap_or_default()
}

/// A monitor's profile: its logical size and scale, its work area (the output minus its reserved areas,
/// output-local), and the shell's `OutputStyle` (`crate::embed::host::output_style`), or without a shell HyperWM's own
/// values: one logical pixel per dp, the decoration radius (`decoration:rounding` + `general:border_size` + the
/// smallest `general:gaps_out`; square corners when the rounding is 0), touch first when a touchscreen exists and the
/// device is in tablet mode or lacks a pointer or a keyboard (docs/OVERVIEW.md section 6).
pub fn profile(monitor: &MonitorSp) -> Profile {
    profile_with(monitor, &decoration())
}

/// [`profile`] with the decoration options already read.
fn profile_with(monitor: &MonitorSp, decoration: &Decoration) -> Profile {
    let Some(m) = monitor.try_deref() else {
        return Profile::default();
    };
    let scale = f64::from(m.scale.get());
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let position = m.position.get();
    let size = m.size.get();
    let area = m.logical_box_minus_reserved();
    let work_area = Rect::new(
        area.x - position.x,
        area.y - position.y,
        area.w.max(0.0),
        area.h.max(0.0),
    );
    let (px_per_dp, frame_radius, touch_first) =
        match crate::embed::host::shell_output_style(output_id(monitor)) {
            Some(style) => (style.px_per_dp, style.frame_radius, style.touch_first),
            None => (1.0, own_frame_radius(decoration, scale), own_touch_first()),
        };
    Profile {
        screen: Size::new(size.x, size.y),
        scale,
        px_per_dp,
        work_area,
        frame_radius,
        touch_first,
    }
}

/// HyperWM's own frame radius without a shell: concentric with the windows' corners (the rounding, the border and the
/// smallest outer gap, snapped to device pixels as the shell's `cutout_corner_radius` snaps it), square corners when
/// the windows are not rounded or an option is unknown (there is no frame of its own).
pub fn own_frame_radius(decoration: &Decoration, scale: f64) -> f64 {
    if decoration.rounding <= 0 || decoration.border_size < 0 || decoration.gaps_out < 0 {
        return 0.0;
    }
    let radius = (decoration.rounding + decoration.border_size + decoration.gaps_out) as f64;
    snap(radius, scale)
}

/// HyperWM's own touch first without a shell: a touchscreen exists, and the device is in tablet mode or has no
/// pointer or no keyboard (virtual devices, such as an on-screen keyboard, do not count).
pub fn own_touch_first() -> bool {
    let Some(im) = G_INPUT_MANAGER.try_pin() else {
        return false;
    };
    if im.touches.borrow().is_empty() {
        return false;
    }
    let tablet_mode = G_TABLET_MODE_MANAGER.try_pin().is_some_and(|t| t.active());
    let pointer = im.pointers.borrow().iter().any(|p| !p.is_virtual());
    let keyboard = im.keyboards.borrow().iter().any(|k| !k.is_virtual());
    tablet_mode || !pointer || !keyboard
}

/// The decoration options as the shell read them: `decoration:rounding`, `general:border_size` (integers, -1 when
/// negative or not there) and the smallest side of `general:gaps_out` (-1 when not there).
pub fn decoration() -> Decoration {
    thread_local! {
        static PROUNDING: ConfigValue<i64> = ConfigValue::new("decoration:rounding");
        static PBORDERSIZE: ConfigValue<i64> = ConfigValue::new("general:border_size");
        static PGAPSOUT: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_out");
    }
    // Read as a non-negative integer, else -1.
    let integer = |value: Option<i64>| value.filter(|v| *v >= 0).unwrap_or(-1);
    let rounding = integer(PROUNDING.with(|v| v.good().then(|| v.get())));
    let border_size = integer(PBORDERSIZE.with(|v| v.good().then(|| v.get())));
    let gaps_out = PGAPSOUT
        .with(|v| v.good().then(|| v.get()))
        .map(|gaps| gaps.top.min(gaps.right).min(gaps.bottom).min(gaps.left))
        .filter(|gap| *gap >= 0)
        .unwrap_or(-1);
    Decoration {
        rounding,
        border_size,
        gaps_out,
    }
}

/// Every workspace (`j/workspaces`): its id (numbered, or the id the embedding gives a named or special one), its name
/// (special ones as `special:<name>`) and its monitor.
pub fn workspaces() -> Vec<Workspace> {
    workspace_state()
        .workspaces_copy()
        .into_iter()
        .filter(|ws| ws.valid())
        .map(|ws| Workspace {
            id: workspace_id(&ws).0,
            name: Some(workspace_name(&ws)),
            monitor: {
                let monitor = ws.monitor.get().lock();
                monitor.try_deref().map(|m| m.name.get())
            },
        })
        .collect()
}

/// A workspace's name as `j/workspaces` names it: special workspaces start with `special:`.
fn workspace_name(ws: &WorkspaceSp) -> String {
    let name = ws.display_name();
    if ws.special().is_some() && !name.starts_with("special:") {
        format!("special:{name}")
    } else {
        name
    }
}

/// Every mapped client window in the compositor's window order (as `j/clients` lists them).
pub fn windows() -> Vec<WindowInfo> {
    let history = window_tracker().full_history();
    window_state()
        .windows()
        .into_iter()
        .filter(|w| w.valid() && w.mapped())
        // HyperWM: a window in the background has left the overview (docs/BACKGROUND.md section 3.1); one under the
        // desktop for home stays in it (docs/HOME.md section 2.4).
        .filter(|w| !crate::home::hidden_state::window_in_background(w))
        .map(|window| {
            let geometry = window.geometric.geometric_box(GeometricValueType::Goal);
            let metadata = window.metadata();
            // The focus history index: 0 for the most recently focused window.
            let focus_history_id = history
                .iter()
                .rev()
                .position(|w| *w == window)
                .map(|i| i as i64);
            WindowInfo {
                address: address_of(&window),
                workspace: workspace_id(&window.workspace.get()).0,
                hidden: window.is_hidden(),
                floating: window.is_floating(),
                fullscreen: fullscreen().is_fullscreen(&window),
                focus_history_id,
                at: Point::new(geometry.x, geometry.y),
                size: Size::new(geometry.w, geometry.h),
                class: metadata.app_id(),
                title: metadata.title(),
                buffer: buffer_size(&window),
            }
        })
        .collect()
}

/// The logical size of the window's current buffer, `None` while it has none.
pub fn buffer_size(window: &WindowSp) -> Option<Size> {
    let surface = window.wl_surface().resource();
    let surface = surface.try_deref()?;
    let current = surface.current.borrow();
    if !current.buffer.valid() && !current.texture.valid() {
        return None;
    }
    Some(Size::new(current.size.x, current.size.y))
}

/// The workspace rules as configured (the configured `workspace_rules` list and HyperWM's own rules in front of it), the
/// fields the shell read with `j/workspacerules`.
pub fn workspace_rules() -> Vec<WorkspaceRule> {
    workspace_rule_mgr()
        .pin()
        .get_all_workspace_rules()
        .iter()
        .map(|rule| {
            let rule = rule.borrow();
            WorkspaceRule {
                workspace: rule.workspace_string.clone(),
                monitor: rule.monitor.clone(),
                enabled: rule.is_enabled(),
            }
        })
        .collect()
}

/// The window's address as the overview names it (the hexadecimal address without `0x`).
pub fn address_of(window: &WindowSp) -> String {
    format!("{:x}", window.addr())
}

/// The window with `address`, if it still exists (null otherwise).
pub fn window_by_address(address: &str) -> WindowSp {
    let address = address.trim_start_matches("0x");
    let Ok(addr) = usize::from_str_radix(address, 16) else {
        return WindowSp::default();
    };
    window_state()
        .windows()
        .into_iter()
        .find(|w| w.valid() && w.addr() == addr)
        .unwrap_or_default()
}

fn point(v: hyperwm_utils::math::Vector2D) -> Point {
    Point::new(v.x, v.y)
}
