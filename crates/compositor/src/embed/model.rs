// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.12): the desktop model as hyperwm-embed's info types. The fields follow
// what hyperctl prints about clients, workspaces, monitors and layers
// (the IPC commands read the same members), and the
// identifiers are those of the embedding contract (`hyperwm_embed::ids`).
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.
//
// Only numbered workspaces have an id (`Workspace::numbered_id`); named and special workspaces have none. The
// contract's `WorkspaceId` is a number for every workspace ("special
// workspaces have negative ids"), so a workspace without a numbered id gets
// a negative id of its own, counted down from `SYNTHETIC_WORKSPACE_ID_BASE`,
// kept for the workspace's life and never reused while the compositor runs.

use std::cell::{Cell, RefCell};

use hyperwm_embed::geometry::{Edges, Point, Rect, Size, Transform};
use hyperwm_embed::layer::{Anchors, KeyboardInteractivity, LayerInfo, LayerLevel};
use hyperwm_embed::output::{Mode, OutputInfo};
use hyperwm_embed::snapshot::FocusInfo;
use hyperwm_embed::window::{FullscreenMode, WindowInfo};
use hyperwm_embed::workspace::WorkspaceInfo;
use hyperwm_embed::{LayerId, OutputId, WindowId, WorkspaceId};
use hyperwm_utils::math::{CBox, Vector2D};

use crate::desktop::desktop_types::{
    LayerSurfaceSp, MonitorSp, WindowSp, WorkspaceSp, WorkspaceWp,
};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::reserved::reserved_area::ReservedDynamicType;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::GeometricValueType;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::{WindowHints, WindowState};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode as CompositorFullscreenMode;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
use crate::state::workspace::state::state as workspace_state;

/// The invalid workspace and monitor id: the id of a
/// workspace or monitor reference that is gone.
pub const INVALID_ID: i64 = -1;

/// The first id given to a workspace without a numbered id; later ones count
/// down from it (far below every numbered id a resolver can produce).
pub const SYNTHETIC_WORKSPACE_ID_BASE: i64 = -(1 << 40);

thread_local! {
    /// Windows whose last `window.minimize` asked for them to be minimized.
    static MINIMIZED: RefCell<Vec<crate::desktop::desktop_types::WindowWp>> = const { RefCell::new(Vec::new()) };
    /// Workspaces without a numbered id and the ids they were given.
    static SYNTHETIC_IDS: RefCell<Vec<(WorkspaceWp, i64)>> = const { RefCell::new(Vec::new()) };
    /// The next synthetic id.
    static NEXT_SYNTHETIC_ID: Cell<i64> = const { Cell::new(SYNTHETIC_WORKSPACE_ID_BASE) };
}

/// A window's id (its address, as hyperctl prints it).
pub fn window_id(window: &WindowSp) -> WindowId {
    WindowId(window.addr() as u64)
}

/// A layer surface's id (its address).
pub fn layer_id(layer: &LayerSurfaceSp) -> LayerId {
    LayerId(layer.addr() as u64)
}

/// A monitor's id; the invalid id for a null monitor.
pub fn output_id(monitor: &MonitorSp) -> OutputId {
    OutputId(monitor.try_deref().map_or(INVALID_ID, |m| m.id.get()))
}

/// A workspace's id: its numbered id, or the negative id of its own a
/// workspace without one gets; `WORKSPACE_INVALID` for a null workspace.
pub fn workspace_id(workspace: &WorkspaceSp) -> WorkspaceId {
    let Some(ws) = workspace.try_deref() else {
        return WorkspaceId(INVALID_ID);
    };
    if let Some(id) = ws.numbered_id() {
        return WorkspaceId(i64::from(id));
    }
    WorkspaceId(synthetic_id(&workspace.downgrade(), true).unwrap_or(INVALID_ID))
}

/// [`workspace_id`] of a workspace reference, also while the workspace is
/// being destroyed (`workspace.removed`), when its synthetic id is released.
pub fn workspace_ref_id(workspace: &WorkspaceWp) -> WorkspaceId {
    let Some(ws) = workspace.try_pin() else {
        // Gone: only a synthetic id can still be found.
        return WorkspaceId(synthetic_id(workspace, false).unwrap_or(INVALID_ID));
    };
    if let Some(id) = ws.numbered_id() {
        return WorkspaceId(i64::from(id));
    }
    drop(ws);
    WorkspaceId(synthetic_id(workspace, true).unwrap_or(INVALID_ID))
}

/// Forgets the synthetic id of a workspace that is being removed (after its
/// `WorkspaceRemoved` event was built).
pub fn release_workspace_id(workspace: &WorkspaceWp) {
    SYNTHETIC_IDS.with(|ids| ids.borrow_mut().retain(|(w, _)| w != workspace));
}

/// The synthetic id of `workspace`, allocated when `allocate` is set and it
/// has none yet.
fn synthetic_id(workspace: &WorkspaceWp, allocate: bool) -> Option<i64> {
    if workspace.addr() == 0 {
        return None;
    }
    SYNTHETIC_IDS.with(|ids| {
        let mut ids = ids.borrow_mut();
        if let Some((_, id)) = ids.iter().find(|(w, _)| w == workspace) {
            return Some(*id);
        }
        if !allocate {
            return None;
        }
        // Workspaces that are gone without a removal event seen here (no
        // shell was registered) give their entry up; their ids stay used.
        ids.retain(|(w, _)| !w.expired());
        let id = NEXT_SYNTHETIC_ID.with(|next| {
            let id = next.get();
            next.set(id - 1);
            id
        });
        ids.push((workspace.clone(), id));
        Some(id)
    })
}

/// The window with id `id`, null when there is none.
pub fn find_window(id: WindowId) -> WindowSp {
    window_state()
        .windows()
        .into_iter()
        // HyperWM: the shell does not know a kiosk window (docs/KIOSK.md section 3)
        .find(|w| window_id(w) == id && !crate::kiosk::kiosk_manager::is_kiosk_window(w))
        .unwrap_or_default()
}

/// The layer surface with id `id`, null when there is none.
pub fn find_layer(id: LayerId) -> LayerSurfaceSp {
    layer_state()
        .layers()
        .into_iter()
        // HyperWM: nor a layer surface on a kiosk output
        .find(|l| layer_id(l) == id && !layer_on_kiosk_output(l))
        .unwrap_or_default()
}

/// Whether `layer` is on a kiosk output (the shell does not know it).
pub fn layer_on_kiosk_output(layer: &LayerSurfaceSp) -> bool {
    layer.valid() && crate::kiosk::kiosk_manager::is_kiosk_output(&layer.monitor.get().lock())
}

/// The monitor with id `id` (enabled or not), null when there is none.
pub fn find_monitor(id: OutputId) -> MonitorSp {
    monitor_state()
        .all_monitors()
        .into_iter()
        // HyperWM: the shell does not know a kiosk output (docs/KIOSK.md section 3)
        .find(|m| m.id.get() == id.0 && !crate::kiosk::kiosk_manager::is_kiosk_output(m))
        .unwrap_or_default()
}

/// The workspace with id `id`, null when there is none.
pub fn find_workspace(id: WorkspaceId) -> WorkspaceSp {
    workspace_state()
        .workspaces_copy()
        .into_iter()
        .find(|w| workspace_id(w) == id)
        .unwrap_or_default()
}

/// A point of the compositor as the contract's.
pub fn point(v: Vector2D) -> Point {
    Point { x: v.x, y: v.y }
}

/// A point of the contract as the compositor's.
pub fn vector(p: Point) -> Vector2D {
    Vector2D::new(p.x, p.y)
}

/// A box as the contract's rectangle.
pub fn rect(b: &CBox) -> Rect {
    Rect {
        x: b.x,
        y: b.y,
        width: b.w,
        height: b.h,
    }
}

/// The contract's fullscreen mode for the compositor's.
fn fullscreen_mode(mode: CompositorFullscreenMode) -> FullscreenMode {
    match mode {
        CompositorFullscreenMode::None => FullscreenMode::None,
        CompositorFullscreenMode::Maximized => FullscreenMode::Maximized,
        CompositorFullscreenMode::Fullscreen => FullscreenMode::Fullscreen,
    }
}

/// Everything the shell knows about a window.
pub fn window_info(window: &WindowSp) -> WindowInfo {
    let mut info = WindowInfo::default();
    let Some(w) = window.try_deref() else {
        return info;
    };
    info.id = window_id(window);
    let metadata = w.metadata();
    info.app_id = metadata.app_id();
    info.initial_app_id = metadata.initial_app_id();
    info.title = metadata.title();
    info.initial_title = metadata.initial_title();
    info.pid = w.backend().pid();
    info.workspace = workspace_id(&w.workspace.get());
    let monitor = w.monitor.get().lock();
    info.output = monitor.valid().then(|| output_id(&monitor));
    // hyperctl's `at` and `size`: the goals of the real position and size.
    info.geometry = rect(&w.geometric.geometric_box(GeometricValueType::Goal));
    info.mapped = w.mapped();
    info.floating = w.is_floating();
    let modes = fullscreen_controller().get_fullscreen_modes(window);
    info.fullscreen = fullscreen_mode(modes.internal);
    info.client_fullscreen = fullscreen_mode(modes.client);
    info.minimized = is_minimized(window);
    // HyperWM: the background state (contract 1.5, docs/BACKGROUND.md section 4).
    info.background = crate::home::hidden_state::window_in_background(window);
    info.urgent = (w.hints.get() & WindowHints::URGENT).any();
    info.pinned = (w.state.get() & WindowState::PINNED).any();
    info.xwayland = w.backend().is_x11();
    info.focus_history_index = focus_history_index(window);
    let group = w.grouping().group();
    if let Some(group) = group.try_deref() {
        info.group = group
            .windows()
            .iter()
            .filter_map(|m| m.try_pin().map(|m| WindowId(m.addr() as u64)))
            .collect();
    }
    info.tags = w
        .rule_applicator
        .tag_keeper
        .borrow()
        .get_tags()
        .iter()
        .cloned()
        .collect();
    info
}

/// Records a minimize request (`window.minimize`: wlr-foreign-toplevel's
/// set_minimized and unset_minimized).
///
/// The compositor keeps no minimized state; a request only posts the
/// `minimized` IPC event. The embedding reports the last request as
/// `WindowInfo::minimized` until it is undone or the window goes, so that
/// the shell (which owns the minimize policy, as gnome-shell does) knows it.
pub fn set_minimized(window: &WindowSp, minimized: bool) {
    MINIMIZED.with(|list| {
        let mut list = list.borrow_mut();
        list.retain(|w| !w.expired() && *w != window.downgrade());
        if minimized && window.valid() {
            list.push(window.downgrade());
        }
    });
}

/// Whether the last minimize request of `window` asked for it to be
/// minimized.
pub fn is_minimized(window: &WindowSp) -> bool {
    let weak = window.downgrade();
    MINIMIZED.with(|list| list.borrow().contains(&weak))
}

/// The window's place in the focus history (0: the most recently focused).
fn focus_history_index(window: &WindowSp) -> Option<u32> {
    let history = window_tracker().full_history();
    history
        .iter()
        .rev()
        .position(|w| w == window)
        .map(|i| i as u32)
}

/// The mapped windows in stacking order (bottom first), as
/// the window state keeps them.
pub fn mapped_windows() -> Vec<WindowSp> {
    window_state()
        .windows()
        .into_iter()
        .filter(|w| w.mapped() && !crate::kiosk::kiosk_manager::is_kiosk_window(w))
        .collect()
}

/// Everything the shell knows about a workspace.
pub fn workspace_info(workspace: &WorkspaceSp) -> WorkspaceInfo {
    let mut info = WorkspaceInfo::default();
    let Some(ws) = workspace.try_deref() else {
        return info;
    };
    info.id = workspace_id(workspace);
    info.name = ws.display_name();
    let monitor = ws.monitor.get().lock();
    info.output = monitor.valid().then(|| output_id(&monitor));
    info.special = ws.special().is_some();
    info.visible = ws.visible();
    info.windows = u32::try_from(ws.get_window_count(None, None, None)).unwrap_or(0);
    info.has_fullscreen = fullscreen_controller().has_fullscreen_workspace(workspace, false);
    let last = ws.get_last_focused_window();
    info.last_window = last.valid().then(|| window_id(&last));
    info.persistent = ws.regular().is_some_and(|r| r.is_persistent());
    info
}

/// The workspaces, in the workspace state's order.
pub fn workspaces() -> Vec<WorkspaceSp> {
    workspace_state()
        .workspaces_copy()
        .into_iter()
        .filter(|w| w.valid())
        .collect()
}

/// A monitor's transform as the contract's.
fn transform(monitor: &MonitorSp) -> Transform {
    Transform::from_wl(monitor.transform.get().0).unwrap_or_default()
}

/// The reserved share of one dynamic type as edges.
fn reserved_edges(monitor: &MonitorSp, t: ReservedDynamicType) -> Edges {
    let (top_left, bottom_right) = monitor.reserved_area.borrow().dynamic_type(t);
    Edges {
        top: top_left.y.round() as i32,
        right: bottom_right.x.round() as i32,
        bottom: bottom_right.y.round() as i32,
        left: top_left.x.round() as i32,
    }
}

/// Everything the shell knows about an output.
pub fn output_info(monitor: &MonitorSp) -> OutputInfo {
    let mut info = OutputInfo::default();
    let Some(m) = monitor.try_deref() else {
        return info;
    };
    info.id = output_id(monitor);
    info.name = m.name.get();
    info.description = m.description.get();
    let output = m.output.get();
    if let Some(output) = output.try_deref() {
        let base = output.output_base();
        info.make = base.make.get();
        info.model = base.model.get();
        info.serial = base.serial.get();
        let physical = base.physical_size.get();
        info.physical_size_mm = (physical.x.round() as i32, physical.y.round() as i32);
        info.modes = base
            .modes
            .borrow()
            .iter()
            .filter_map(|mode| mode.try_deref().map(mode_info))
            .collect();
        info.hdr_capable = base.parsed_edid.borrow().hdr_metadata.is_some();
        info.wide_color_capable = base.parsed_edid.borrow().supports_bt2020;
    }
    info.enabled = m.enabled.get();
    if info.enabled {
        let pixel = m.pixel_size.get();
        let mut mode = Mode::default();
        mode.width = pixel.x.round() as i32;
        mode.height = pixel.y.round() as i32;
        mode.refresh_mhz = (m.refresh_rate.get() * 1000.0).round().max(0.0) as u32;
        let current = m.current_mode.get();
        mode.preferred = current.try_deref().is_some_and(|c| c.preferred);
        info.mode = Some(mode);
    }
    info.position = point(m.position.get());
    let size = m.size.get();
    info.logical_size = Size {
        width: size.x,
        height: size.y,
    };
    info.scale = f64::from(m.scale.get());
    info.transform = transform(monitor);
    info.vrr = m.vrr_active.get();
    info.power_on = m.dpms_status.get();
    // The colour description the renderer renders for (the monitor's image
    // description) and the HDR metadata it drives the output with
    // (the renderer's fullscreen settings).
    info.color = output_color_description(&m.image_description.get());
    info.hdr = if output.valid() {
        output_hdr_metadata(&output.output_base().state.state().hdr_metadata)
    } else {
        None
    };
    // The gamma ramp's size and the CTM, through the gamma and CTM control
    // protocols' paths `Host::set_gamma` and `Host::set_ctm` use.
    if crate::protocols::gamma_control::PROTO_GAMMA.valid() && output.valid() {
        info.gamma_size = u32::try_from(output.get_gamma_size()).unwrap_or(0);
    }
    info.ctm_supported = crate::protocols::ctm_control::PROTO_CTM.valid() && output.valid();
    info.layer_reserved = reserved_edges(monitor, ReservedDynamicType::Ls);
    info.shell_reserved = reserved_edges(monitor, ReservedDynamicType::Shell);
    let active = m.active_workspace.get();
    info.active_workspace = active.valid().then(|| workspace_id(&active));
    let special = m.active_special_workspace.get();
    info.active_special_workspace = special.valid().then(|| workspace_id(&special));
    info.focused = focus_state().monitor() == *monitor;
    let mirror = m.mirror_of.get().lock();
    info.mirror_of = mirror.valid().then(|| output_id(&mirror));
    // HyperWM's home (contract 1.4, docs/HOME.md): the windows of its workspace go or went under the desktop.
    info.home = crate::home::home_manager::is_home(monitor);
    info
}

/// The contract's colour description of a monitor's image description
/// (render-core: the description the renderer renders for); embed-render
/// describes window textures with it too.
pub(crate) fn output_color_description(
    desc: &crate::helpers::cm::color_management::PImageDescription,
) -> hyperwm_embed::color::ColorDescription {
    use crate::helpers::cm::color_management::{Primaries as P, TransferFunction as T};
    use hyperwm_embed::color::{
        Chromaticities, ColorDescription, Luminances, MasteringDisplay, Primaries, TransferFunction,
    };

    let mut out = ColorDescription::srgb();
    let Some(desc) = desc.try_pin() else {
        return out;
    };
    let v = desc.value();
    let chroma = |p: &hyperwm_graphics::color::PcPrimaries| Chromaticities {
        red: (p.red.x, p.red.y),
        green: (p.green.x, p.green.y),
        blue: (p.blue.x, p.blue.y),
        white: (p.white.x, p.white.y),
    };
    out.primaries = if v.primaries_name_set {
        match v.primaries_named {
            P::Srgb => Primaries::Srgb,
            P::PalM => Primaries::PalM,
            P::Pal => Primaries::Pal,
            P::Ntsc => Primaries::Ntsc,
            P::GenericFilm => Primaries::GenericFilm,
            P::Bt2020 => Primaries::Bt2020,
            P::Cie1931Xyz => Primaries::CieXyz,
            P::DciP3 => Primaries::DciP3,
            P::DisplayP3 => Primaries::DisplayP3,
            P::AdobeRgb => Primaries::AdobeRgb,
        }
    } else {
        Primaries::Custom(chroma(&v.primaries))
    };
    out.transfer = match v.transfer_function {
        // The internal linear function is reported as the extended linear one (values may exceed 1.0).
        T::Linear | T::ExtLinear => TransferFunction::ExtLinear,
        T::Bt1886 => TransferFunction::Bt1886,
        T::Gamma22 => TransferFunction::Gamma22,
        T::Gamma28 => TransferFunction::Gamma28,
        T::St240 => TransferFunction::St240,
        T::Log100 => TransferFunction::Log100,
        T::Log316 => TransferFunction::Log316,
        T::Xvycc => TransferFunction::Xvycc,
        T::Srgb => TransferFunction::Srgb,
        T::ExtSrgb => TransferFunction::ExtSrgb,
        T::St2084Pq => TransferFunction::St2084Pq,
        T::St428 => TransferFunction::St428,
        T::Hlg => TransferFunction::Hlg,
    };
    out.luminances = Luminances {
        min: f64::from(v.luminances.min),
        max: f64::from(v.luminances.max),
        reference: f64::from(v.luminances.reference),
    };
    out.mastering = (v.mastering_luminances.max > 0).then(|| MasteringDisplay {
        primaries: chroma(&v.mastering_primaries),
        min_luminance: f64::from(v.mastering_luminances.min),
        max_luminance: f64::from(v.mastering_luminances.max),
    });
    out.max_cll = (v.max_cll > 0).then_some(f64::from(v.max_cll));
    out.max_fall = (v.max_fall > 0).then_some(f64::from(v.max_fall));
    out
}

/// The contract's HDR metadata of the output's `hdr_output_metadata`
/// (render-core: what the renderer's fullscreen settings set; none for SDR, EOTF 0).
fn output_hdr_metadata(
    meta: &hyperwm_drm::uapi::HdrOutputMetadata,
) -> Option<hyperwm_embed::color::HdrMetadata> {
    use hyperwm_embed::color::{Chromaticities, HdrMetadata, MasteringDisplay, TransferFunction};

    let info = &meta.hdmi_metadata_type1;
    let transfer = match info.eotf {
        2 => TransferFunction::St2084Pq,
        3 => TransferFunction::Hlg,
        _ => return None,
    };
    // Chromaticities are in units of 0.00002 (16 bit).
    let c = |p: &hyperwm_drm::uapi::HdrChromaticity| {
        (f64::from(p.x) / 50000.0, f64::from(p.y) / 50000.0)
    };
    let mut out = HdrMetadata::default();
    out.transfer = transfer;
    out.mastering = MasteringDisplay {
        primaries: Chromaticities {
            red: c(&info.display_primaries[0]),
            green: c(&info.display_primaries[1]),
            blue: c(&info.display_primaries[2]),
            white: c(&info.white_point),
        },
        // the minimum is sent in units of 0.0001 cd/m²
        min_luminance: f64::from(info.min_display_mastering_luminance) / 10000.0,
        max_luminance: f64::from(info.max_display_mastering_luminance),
    };
    out.max_cll = f64::from(info.max_cll);
    out.max_fall = f64::from(info.max_fall);
    Some(out)
}

/// A backend mode as the contract's.
fn mode_info(mode: &hyperwm_backend::output::output::OutputMode) -> Mode {
    let mut info = Mode::default();
    info.width = mode.pixel_size.x.round() as i32;
    info.height = mode.pixel_size.y.round() as i32;
    info.refresh_mhz = mode.refresh_rate;
    info.preferred = mode.preferred;
    info
}

/// Every monitor, enabled or not.
pub fn monitors() -> Vec<MonitorSp> {
    monitor_state()
        .all_monitors()
        .into_iter()
        // HyperWM: a kiosk output is left out (docs/KIOSK.md section 3)
        .filter(|m| !crate::kiosk::kiosk_manager::is_kiosk_output(m))
        .collect()
}

/// Everything the shell knows about a client's layer surface.
pub fn layer_info(layer: &LayerSurfaceSp) -> LayerInfo {
    let mut info = LayerInfo::default();
    let Some(ls) = layer.try_deref() else {
        return info;
    };
    info.id = layer_id(layer);
    info.namespace = ls.namespace.get();
    let monitor = ls.monitor.get().lock();
    info.output = monitor.valid().then(|| output_id(&monitor));
    info.level = match ls.layer.get() {
        0 => LayerLevel::Background,
        1 => LayerLevel::Bottom,
        2 => LayerLevel::Top,
        _ => LayerLevel::Overlay,
    };
    info.geometry = rect(&ls.geometry.get());
    info.keyboard_interactivity = match ls.keyboard_interactivity.get() {
        1 => KeyboardInteractivity::Exclusive,
        2 => KeyboardInteractivity::OnDemand,
        _ => KeyboardInteractivity::None,
    };
    let resource = ls.layer_surface.get().lock();
    if let Some(resource) = resource.try_deref() {
        let current = resource.current.borrow();
        info.exclusive_zone = current.exclusive;
        // zwlr_layer_surface_v1.anchor: top 1, bottom 2, left 4, right 8.
        let anchor = current.anchor;
        info.anchors = Anchors {
            top: anchor & 1 != 0,
            bottom: anchor & 2 != 0,
            left: anchor & 4 != 0,
            right: anchor & 8 != 0,
        };
    }
    info.mapped = ls.mapped();
    info.pid = ls.get_pid();
    info
}

/// The clients' layer surfaces.
pub fn layers() -> Vec<LayerSurfaceSp> {
    layer_state()
        .layers()
        .into_iter()
        .filter(|l| l.valid() && !layer_on_kiosk_output(l))
        .collect()
}

/// Focus: the focused window, output and workspace, the shell element with
/// the keyboard focus and the focus history (most recent first).
pub fn focus_info() -> FocusInfo {
    let mut info = FocusInfo::default();
    let focus = focus_state();
    let window = focus.window();
    info.window = window.valid().then(|| window_id(&window));
    let monitor = focus.monitor();
    if monitor.valid() {
        info.output = Some(output_id(&monitor));
        let workspace = monitor.active_workspace.get();
        info.workspace = workspace.valid().then(|| workspace_id(&workspace));
    }
    info.element = crate::embed::input::shell_keyboard_focus();
    info.history = window_tracker()
        .full_history()
        .iter()
        .rev()
        .filter_map(|w| w.try_pin().map(|w| WindowId(w.addr() as u64)))
        .collect();
    info
}
