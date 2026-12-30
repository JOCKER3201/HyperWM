// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Notes:
// - Every member written after construction is `Mut` (monitors are shared as `MonitorSp`); members whose destructor calls out (frame scheduler, commit coordinator, resources) are `Up`.
// - The monitor state's owner and the commit coordinator's monitor are weak pointers the monitor binds to its own shared handle (`self_`) on first use through `bound_state()` and `commit_coordinator()`: the constructor runs before the monitor is shared. `MonitorStateTracker::add` sets `self_` before `on_connect`, which binds both first.
// - The constructor's animated variables get their update callbacks (damaging the monitor through the renderer) when the monitor connects, the first time a shared `self_` exists.
// - A monitor whose output is null or has no backend exists only in tests of other units (their fake outputs); `on_connect` leaves it untouched (no listeners, no rule, no arrangement), `schedule_frame` does nothing for it, and the methods that read the output answer as a monitor without an output (the contract of docs/DESKTOP.md, section 4.8).
// - Without a compositor (tests that drive a monitor alone) the session counts as active, as a compositor without a session does.
// - The renderer is reached through `try_pin` (none is installed in tests of other units): its calls do nothing without it; where an answer is read (`should_render_monitor`, `should_render_cursor`, `is_nvidia`, `is_mgpu`, `fp16_supported`, `explicit_sync_supported`) the absent renderer's neutral answer is used.
// - The presentation, gamma and data protocol globals are reached through `try_pin` (unset in tests without the protocol manager); the event socket and the error overlay are fleet Picture and tools' and also go through `try_pin`.
// - Damage is added with `add_damage_region` and `add_damage_box`; a frame is scheduled with `schedule_frame()` (unknown client reason) or `schedule_frame_reason(reason)`.
// - `sort_modes` is a stable insertion sort that cannot panic (Rust's slice sort may panic on comparators that are not strict weak orders); equal modes keep their order.
// - Clearing the end callback of an animation is a callback that does nothing, removed after it runs.
// - `same_monitor` compares position, size and name; the monitor lists compare pointers.
// - The block reasons, solitary checks and tearing checks are associated constants of `Monitor` (`Monitor::DS_BLOCK_USER`, ...).
// - The commit coordinator's pending commit is cancelled at the end of the monitor's destructor, where the coordinator can still reach the dying monitor.
// - The screenshare manager is reached through `try_pin`: without one (tests of other units, before startup) the output's DS-blocked and copy-framebuffer queries answer false.

use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::BackendType;
use hyperwm_backend::output::output::{
    CommitResult, IOutput, OUTPUT_PRESENT_HW_CLOCK, OutputMode, OutputPresentationMode,
    PresentEvent, ScheduleFrameReason, StateEvent,
};
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_drm::{
    DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB2101010, DRM_FORMAT_BGRA1010102,
    DRM_FORMAT_BGRX1010102, DRM_FORMAT_INVALID, DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010,
    DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010, DRM_MODE_TYPE_USERDEF, DrmModeModeInfo,
};
use hyperwm_graphics::color::{PcPrimaries, Xy};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{CBox, Mat3x3, Region, Transform, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_unique,
};
use hyperwm_utils::os::FileDescriptor;
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::utils::scope_guard::ScopeGuard;

use crate::animation::animation_manager;
use crate::animation::workspace_animation_controller::{
    self as workspace_animation, AnimationType,
};
use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::config::shared::monitor::monitor_rule::{AUTO_OFFSET, AutoDirs, MonitorRule};
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::desktop::desktop_types::{LayerSurfaceWp, MonitorSp, MonitorWp, WindowWp, WorkspaceSp};
use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::desktop::state::fadeout::FadeoutPlane;
use crate::desktop::state::fading_out_state::fading_out_state;
use crate::desktop::state::focus_state::{
    FOCUS_REASON_TOGGLE_SPECIAL_WORKSPACE, FOCUS_REASON_WORKSPACE_CHANGE, focus_state,
};
use crate::desktop::state::global_window_controller::global_window_controller;
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::layer_surface::LayerFlags;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS, WindowState, valid_mapped,
};
use crate::error_overlay::overlay as error_overlay;
use crate::event::event_bus::bus;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::helpers::cm::color_management::{
    ImageDescription, ImageDescriptionData, NoShader, PImageDescription, PcLuminances,
    PcMasteringLuminances, Primaries, SDR_MAX_LUMINANCE, SDR_MIN_LUMINANCE, TransferFunction,
    VcgtTable16, color_primaries, default_hdr_image_description, default_srgb_image_description,
    get_default_image_description, get_primaries, linear_image_description,
};
use crate::helpers::cm_type::CmType;
use crate::helpers::drm as drm_helpers;
use crate::helpers::math::math::{invert_transform_wl, transform_from_wl};
use crate::helpers::time::time::{SteadyTp, from_timespec, steady_now};
use crate::helpers::time::timer::Timer;
use crate::helpers::transfer_function::{self, Tf};
use crate::i18n::engine::{I18nKeys, i18n_engine};
use crate::ipc::s2::s2::{Event as IpcEvent, sock};
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, RecalculateMonitorReason};
use crate::layout::target::target::TARGET_UPDATE_NONE;
use crate::log;
use crate::macros::{MONITOR_INVALID, delta_less_than, vec_not_in_rect};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::notification::notification_overlay::overlay as notification_overlay;
use crate::output::damage_ring::DamageRing;
use crate::output::monitor_frame_scheduler::{MonitorFrameScheduler, session_inactive};
use crate::output::monitor_resources::MonitorResources;
use crate::output::monitor_zoom_controller::MonitorZoomController;
use crate::output::output_commit_coordinator::{
    Frame, FrameKind, OutputCommitCoordinator, SubmitResult,
};
use crate::pointer::pointer_controller::pointer_controller;
use crate::pointer::pointer_manager;
use crate::protocols::color_management::PROTO_COLOR_MANAGEMENT;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::core::output::proto_outputs;
use crate::protocols::drm_lease::proto_lease;
use crate::protocols::gamma_control::PROTO_GAMMA;
use crate::protocols::presentation_time::PROTO_PRESENTATION;
use crate::protocols::types::content_type::ContentType;
use crate::protocols::types::surface_state::LockReason;
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;
use crate::shared_defs::{Icons, MonitorId};
use crate::state::monitor_layout_controller::monitor_layout_controller;
use crate::state::monitor_state::monitor_state as monitor_state_tracker;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::lifecycle_policy_adapter;
use crate::state::workspace::placement_controller::placement_controller;
use crate::state::workspace::state::state as workspace_state;
use crate::workspace::abstract_workspace::{WorkspaceIdContainer, WorkspaceType};

fn drm_format_to_string(drm_format: u32) -> &'static str {
    match drm_format {
        DRM_FORMAT_XRGB2101010 => "DRM_FORMAT_XRGB2101010",
        DRM_FORMAT_XBGR2101010 => "DRM_FORMAT_XBGR2101010",
        DRM_FORMAT_XRGB8888 => "DRM_FORMAT_XRGB8888",
        DRM_FORMAT_XBGR8888 => "DRM_FORMAT_XBGR8888",
        _ => "Invalid",
    }
}

fn mode_string(pixel_size: &Vector2D, refresh_rate_mhz: f32) -> String {
    format!(
        "{}@{:.2}Hz",
        pixel_size.format_spec(false, true, Some(0)),
        refresh_rate_mhz / 1000.0
    )
}

/// Sorts the modes with a stable insertion sort (see the notes in the header).
fn sort_modes(
    modes: &mut [Sp<OutputMode>],
    less: impl Fn(&Sp<OutputMode>, &Sp<OutputMode>) -> bool,
) {
    for i in 1..modes.len() {
        let mut j = i;
        while j > 0 && less(&modes[j], &modes[j - 1]) {
            modes.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Posts an event on the event socket: the compositor creates the socket at
/// startup; code that runs without one (tests) posts nothing.
fn post_ipc_event(event: &str, data: String) {
    if let Some(socket) = sock().try_pin() {
        socket.post_event(IpcEvent {
            event: event.to_string(),
            data,
        });
    }
}

/// Damages the monitor through the renderer (no renderer installed: no
/// damage).
fn renderer_damage_monitor(monitor: &MonitorSp) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_monitor(monitor);
    }
}

fn renderer_destroy_monitor_resources(monitor: MonitorWp) {
    // The renderer forwards to G_VULKAN when it exists.
    // Called from the destructor, which also runs for monitors a thread-local owns at thread exit (the
    // monitor state in tests): a renderer whose storage is already gone counts as absent.
    if let Some(renderer) = G_RENDERER.try_pin_if_alive() {
        renderer.destroy_monitor_resources(monitor);
    }
}

/// Queues the error.
fn queue_error(err: String) {
    if let Some(overlay) = error_overlay::overlay().try_pin() {
        overlay.queue_error(err);
    }
}

fn fullscreen_fade(ws: &WorkspaceSp) {
    let type_ = if ws.valid() && fullscreen_controller().has_fullscreen_workspace(ws, true) {
        AnimationType::In
    } else {
        AnimationType::Out
    };
    workspace_animation::set_fullscreen_fade_animation(ws, type_);
}

/// Whether the focused window is pinned and on `monitor`:
fn focused_window_pinned_on(monitor: &MonitorWp) -> bool {
    let window = focus_state().window();
    window.valid()
        && (window.state.get().0 & WindowState::PINNED.0) != 0
        && window.monitor.get() == *monitor
}

/// Clears `LAYER_FLAG_ABOVE_FULLSCREEN` of every layer surface on `monitor`.
fn reset_layers_above_fullscreen(monitor: &MonitorWp) {
    for ls in layer_state().layers() {
        if ls.monitor.get() == *monitor {
            ls.flags.with_mut(|f| *f &= !LayerFlags::ABOVE_FULLSCREEN);
        }
    }
}

/// The state transitions of a monitor: its committed state and the pending one.
pub struct MonitorState {
    owner: Mut<Wp<Monitor>>,
}

impl Default for MonitorState {
    fn default() -> Self {
        MonitorState {
            owner: Mut::new(Wp::null()),
        }
    }
}

/// The tearing state of a monitor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonitorTearingState {
    pub can_tear: bool,
    pub next_render_torn: bool,
    pub actively_tearing: bool,
    /// `busy`.
    pub busy: bool,
    pub frame_scheduled_while_busy: bool,
}

/// The events a monitor emits.
#[derive(Default)]
pub struct MonitorEvents {
    /// `commit`.
    pub commit: SignalT<()>,
    /// `destroy`.
    pub destroy: SignalT<()>,
    /// `connect`.
    pub connect: SignalT<()>,
    /// `disconnect`.
    pub disconnect: SignalT<()>,
    pub dpms_changed: SignalT<()>,
    pub mode_changed: SignalT<()>,
    /// `presented`.
    pub presented: SignalT<SteadyTp>,
}

/// The listeners a monitor keeps on its output.
#[derive(Default)]
struct MonitorListeners {
    frame: ListenerHandle,
    destroy: ListenerHandle,
    state: ListenerHandle,
    needs_frame: ListenerHandle,
    presented: ListenerHandle,
    commit: ListenerHandle,
    commit_result: ListenerHandle,
}

/// A monitor: an output with its mode, position in the layout, scale, damage and frame state.
pub struct Monitor {
    /// The logical position ((-1, -1) means unset).
    pub position: Mut<Vector2D>,
    /// The XWayland position (default (-1, -1): unset).
    pub xwayland_position: Mut<Vector2D>,
    pub auto_dir: Mut<AutoDirs>,
    /// The logical size.
    pub size: Mut<Vector2D>,
    pub pixel_size: Mut<Vector2D>,
    pub transformed_size: Mut<Vector2D>,

    pub id: Mut<MonitorId>,
    pub active_workspace: Mut<WorkspaceSp>,
    pub active_special_workspace: Mut<WorkspaceSp>,
    /// Scale set by cfg.
    pub set_scale: Mut<f32>,
    /// Real scale.
    pub scale: Mut<f32>,

    pub name: Mut<String>,
    pub description: Mut<String>,
    pub short_description: Mut<String>,

    pub custom_drm_mode: Mut<DrmModeModeInfo>,

    pub reserved_area: Mut<ReservedArea>,

    pub state: MonitorState,
    pub damage: DamageRing,

    pub output: Mut<Sp<dyn IOutput>>,
    /// The refresh rate (Hz).
    pub refresh_rate: Mut<f32>,
    pub force_full_frames: Mut<i32>,
    pub scheduled_recalc: Mut<bool>,
    pub transform: Mut<wayland::WlOutputTransform>,
    pub xwayland_scale: Mut<f32>,

    pub force_size: Mut<Option<Vector2D>>,
    pub current_mode: Mut<Sp<OutputMode>>,
    pub cursor_swapchain: Mut<Sp<Swapchain>>,
    pub drm_format: Mut<u32>,
    pub prev_drm_format: Mut<u32>,

    pub zoom_controller: MonitorZoomController,

    pub dpms_status: Mut<bool>,
    /// This can be TRUE even if VRR is not active in the case that this display does not support it.
    pub vrr_active: Mut<bool>,
    /// As above, this can be TRUE even if 10 bit failed.
    pub enabled_10bit: Mut<bool>,
    pub cm_type: Mut<CmType>,
    pub sdr_eotf: Mut<Tf>,
    pub sdr_saturation: Mut<f32>,
    pub sdr_brightness: Mut<f32>,
    pub sdr_min_luminance: Mut<f32>,
    pub sdr_max_luminance: Mut<i32>,
    pub created_by_user: Mut<bool>,
    pub is_unsafe_fallback: Mut<bool>,

    pub dpms_retry_timer: Mut<Sp<EventLoopTimer>>,

    /// If we schedule a frame during rendering, reschedule it after.
    pub pending_frame: Mut<bool>,
    pub rendering_active: Mut<bool>,

    pub rats_scheduled: Mut<bool>,
    pub last_presentation_timer: Mut<Timer>,

    pub is_being_leased: Mut<bool>,

    pub active_monitor_rule: Mut<MonitorRule>,

    pub background: Mut<Sp<dyn ITexture>>,

    /// Explicit sync. TODO: remove when the backend uses `FileDescriptor`
    pub in_fence: Mut<FileDescriptor>,

    pub self_: Mut<Wp<Monitor>>,

    pub frame_scheduler: Mut<Up<MonitorFrameScheduler>>,
    /// The commit coordinator (read through [`Monitor::commit_coordinator`]).
    pub commit_coordinator: Up<OutputCommitCoordinator>,

    /// Mirroring.
    pub mirror_of: Mut<Wp<Monitor>>,
    pub mirrors: Mut<Vec<Wp<Monitor>>>,

    pub ctm: Mut<Mat3x3>,
    pub ctm_updated: Mut<bool>,

    /// For tearing.
    pub solitary_client: Mut<WindowWp>,

    /// For direct scanout.
    pub last_scanout: Mut<WindowWp>,
    /// For cleanup logic. `last_scanout` can expire before the DS cleanup if the client crashes or exits while DS is active.
    pub direct_scanout_is_active: Mut<bool>,
    pub scanout_needs_cursor_update: Mut<bool>,

    /// For special fade/blur.
    pub special_fade: Mut<AnimVarUp<f32>>,
    pub special_dim: Mut<AnimVarUp<f32>>,
    pub special_blur: Mut<AnimVarUp<f32>>,

    /// For dpms off anim.
    pub dpms_black_opacity: Mut<AnimVarUp<f32>>,
    pub pending_dpms_animation: Mut<bool>,
    pub pending_dpms_animation_counter: Mut<i32>,

    pub cursor_zoom: Mut<AnimVarUp<f32>>,

    /// For fading in the wallpaper because it doesn't happen instantly (it's loaded async).
    pub background_opacity: Mut<AnimVarUp<f32>>,

    /// For initial zoom anim.
    pub zoom_anim_progress: Mut<AnimVarUp<f32>>,
    pub new_monitor_anim_timer: Mut<Timer>,
    pub zoom_anim_frame_counter: Mut<i32>,

    pub tearing_state: Mut<MonitorTearingState>,

    pub events: MonitorEvents,

    /// The layer surfaces of the four layer-shell
    /// layers (background, bottom, top, overlay).
    pub layer_surface_layers: [Mut<Vec<LayerSurfaceWp>>; 4],

    pub enabled: Mut<bool>,
    pub rendering_init_passed: Mut<bool>,

    pub previous_fs_window: Mut<WindowWp>,
    pub auto_hdr_window: Mut<WindowWp>,
    pub needs_hdr_update: Mut<bool>,
    pub hdr_metadata_from_surface: Mut<bool>,

    pub cached_allocator_drm_dev: Mut<Option<u64>>,
    pub cached_compositor_drm_dev: Mut<Option<u64>>,
    pub cached_allocator_drm_fd: Mut<i32>,
    pub cached_compositor_drm_fd: Mut<i32>,
    pub cached_same_gpu: Mut<Option<bool>>,

    pub image_description: Mut<PImageDescription>,
    /// Sets drm CTM, restore needed.
    pub no_shader_ctm: Mut<bool>,

    pub blur_fb_dirty: Mut<bool>,
    pub blur_fb_should_render: Mut<bool>,

    proj_matrix: Mut<Mat3x3>,
    proj_output_matrix: Mut<Mat3x3>,

    done_scheduled: Mut<bool>,
    vcgt_ramps_set: Mut<bool>,
    mode_retry_count: Mut<i32>,
    mode_retry_timer: Mut<Sp<EventLoopTimer>>,

    resources_: Mut<Up<MonitorResources>>,
    /// Cached should contain one of predefined descriptions for FP16: sRGB primaries with either linear TF by default and in HDR mode or monitor's TF in SDR with render:fp16_sdr_tf = 0
    /// avoids lookup for an id when `from_*` is used
    cached_internal_description: Mut<PImageDescription>,

    listeners: Mut<MonitorListeners>,

    supports_wide_color_: Mut<i32>,
    supports_hdr_: Mut<i32>,
    min_luminance_: Mut<f32>,
    max_luminance_: Mut<i32>,
    max_avg_luminance_: Mut<i32>,
}

impl Object for Monitor {
    fn destructor(&self) {
        self.events.destroy.emit(());
        renderer_destroy_monitor_resources(self.self_.get());

        // The coordinator's own cleanup, while it can still reach this monitor.
        self.commit_coordinator.cancel_pending();
    }
}

hyperwm_utils::impl_castable!(
    Monitor: dyn crate::output::i_monitor_addressable::IMonitorAddressable,
    dyn crate::output::i_monitor_identifiable::IMonitorIdentifiable,
    dyn crate::output::i_monitor_geometry::IMonitorGeometry,
    dyn crate::output::i_monitor_mutable_geometry::IMonitorMutableGeometry,
    dyn crate::output::i_monitor_queryable::IMonitorQueryable,
    dyn crate::output::i_monitor_arrangeable::IMonitorArrangeable
);

impl Monitor {
    pub const DS_OK: u16 = 0;
    pub const DS_BLOCK_UNKNOWN: u16 = 1 << 0;
    pub const DS_BLOCK_USER: u16 = 1 << 1;
    pub const DS_BLOCK_WINDOWED: u16 = 1 << 2;
    pub const DS_BLOCK_CONTENT: u16 = 1 << 3;
    pub const DS_BLOCK_MIRROR: u16 = 1 << 4;
    pub const DS_BLOCK_RECORD: u16 = 1 << 5;
    pub const DS_BLOCK_SW: u16 = 1 << 6;
    pub const DS_BLOCK_CANDIDATE: u16 = 1 << 7;
    pub const DS_BLOCK_SURFACE: u16 = 1 << 8;
    pub const DS_BLOCK_TRANSFORM: u16 = 1 << 9;
    pub const DS_BLOCK_DMA: u16 = 1 << 10;
    pub const DS_BLOCK_FAILED: u16 = 1 << 11;
    pub const DS_BLOCK_CM: u16 = 1 << 12;
    pub const DS_CHECKS_COUNT: u16 = 14;

    pub const SC_OK: u32 = 0;
    pub const SC_UNKNOWN: u32 = 1 << 0;
    pub const SC_NOTIFICATION: u32 = 1 << 1;
    pub const SC_LOCK: u32 = 1 << 2;
    pub const SC_WORKSPACE: u32 = 1 << 3;
    pub const SC_WINDOWED: u32 = 1 << 4;
    pub const SC_DND: u32 = 1 << 5;
    pub const SC_SPECIAL: u32 = 1 << 6;
    pub const SC_ALPHA: u32 = 1 << 7;
    pub const SC_OFFSET: u32 = 1 << 8;
    pub const SC_CANDIDATE: u32 = 1 << 9;
    pub const SC_OPAQUE: u32 = 1 << 10;
    pub const SC_TRANSFORM: u32 = 1 << 11;
    pub const SC_OVERLAYS: u32 = 1 << 12;
    pub const SC_FLOAT: u32 = 1 << 13;
    pub const SC_WORKSPACES: u32 = 1 << 14;
    pub const SC_SURFACES: u32 = 1 << 15;
    pub const SC_ERRORBAR: u32 = 1 << 16;
    pub const SC_FADEOUT: u32 = 1 << 17;
    pub const SC_CHECKS_COUNT: u32 = 18;

    pub const TC_OK: u8 = 0;
    pub const TC_UNKNOWN: u8 = 1 << 0;
    pub const TC_NOT_TORN: u8 = 1 << 1;
    pub const TC_USER: u8 = 1 << 2;
    pub const TC_ZOOM: u8 = 1 << 3;
    pub const TC_SUPPORT: u8 = 1 << 4;
    pub const TC_CANDIDATE: u8 = 1 << 5;
    pub const TC_WINDOW: u8 = 1 << 6;
    pub const TC_HW_CURSOR: u8 = 1 << 7;
    pub const TC_CHECKS_COUNT: u8 = 8;

    /// Creates a new instance.
    pub fn new(output: Sp<dyn IOutput>) -> Monitor {
        let s = Monitor {
            position: Mut::new(Vector2D::new(-1.0, -1.0)),
            xwayland_position: Mut::new(Vector2D::new(-1.0, -1.0)),
            auto_dir: Mut::new(AutoDirs::None),
            size: Mut::new(Vector2D::new(0.0, 0.0)),
            pixel_size: Mut::new(Vector2D::new(0.0, 0.0)),
            transformed_size: Mut::new(Vector2D::new(0.0, 0.0)),
            id: Mut::new(MONITOR_INVALID),
            active_workspace: Mut::new(Sp::null()),
            active_special_workspace: Mut::new(Sp::null()),
            set_scale: Mut::new(1.0),
            scale: Mut::new(1.0),
            // The name of the output; others' tests pass a null output.
            name: Mut::new(if output.valid() {
                output.output_base().name.get()
            } else {
                String::new()
            }),
            description: Mut::new(String::new()),
            short_description: Mut::new(String::new()),
            custom_drm_mode: Mut::new(DrmModeModeInfo::default()),
            reserved_area: Mut::new(ReservedArea::default()),
            state: MonitorState::default(),
            damage: DamageRing::default(),
            output: Mut::new(output),
            refresh_rate: Mut::new(60.0),
            force_full_frames: Mut::new(0),
            scheduled_recalc: Mut::new(false),
            transform: Mut::new(wayland::WlOutputTransform::NORMAL),
            xwayland_scale: Mut::new(1.0),
            force_size: Mut::new(None),
            current_mode: Mut::new(Sp::null()),
            cursor_swapchain: Mut::new(Sp::null()),
            drm_format: Mut::new(DRM_FORMAT_INVALID),
            prev_drm_format: Mut::new(DRM_FORMAT_INVALID),
            zoom_controller: MonitorZoomController::default(),
            dpms_status: Mut::new(true),
            vrr_active: Mut::new(false),
            enabled_10bit: Mut::new(false),
            cm_type: Mut::new(CmType::Srgb),
            sdr_eotf: Mut::new(Tf::Default),
            sdr_saturation: Mut::new(1.0),
            sdr_brightness: Mut::new(1.0),
            sdr_min_luminance: Mut::new(0.2),
            sdr_max_luminance: Mut::new(80),
            created_by_user: Mut::new(false),
            is_unsafe_fallback: Mut::new(false),
            dpms_retry_timer: Mut::new(Sp::null()),
            pending_frame: Mut::new(false),
            rendering_active: Mut::new(false),
            rats_scheduled: Mut::new(false),
            last_presentation_timer: Mut::new(Timer::default()),
            is_being_leased: Mut::new(false),
            active_monitor_rule: Mut::new(MonitorRule::default()),
            background: Mut::new(Sp::null()),
            in_fence: Mut::new(FileDescriptor::default()),
            self_: Mut::new(Wp::null()),
            frame_scheduler: Mut::new(Up::null()),
            commit_coordinator: make_unique(OutputCommitCoordinator::new(Wp::null())),
            mirror_of: Mut::new(Wp::null()),
            mirrors: Mut::new(Vec::new()),
            ctm: Mut::new(Mat3x3::identity()),
            ctm_updated: Mut::new(false),
            solitary_client: Mut::new(Wp::null()),
            last_scanout: Mut::new(Wp::null()),
            direct_scanout_is_active: Mut::new(false),
            scanout_needs_cursor_update: Mut::new(false),
            special_fade: Mut::new(Up::null()),
            special_dim: Mut::new(Up::null()),
            special_blur: Mut::new(Up::null()),
            dpms_black_opacity: Mut::new(Up::null()),
            pending_dpms_animation: Mut::new(false),
            pending_dpms_animation_counter: Mut::new(0),
            cursor_zoom: Mut::new(Up::null()),
            background_opacity: Mut::new(Up::null()),
            zoom_anim_progress: Mut::new(Up::null()),
            new_monitor_anim_timer: Mut::new(Timer::default()),
            zoom_anim_frame_counter: Mut::new(0),
            tearing_state: Mut::new(MonitorTearingState::default()),
            events: MonitorEvents::default(),
            layer_surface_layers: std::array::from_fn(|_| Mut::new(Vec::new())),
            enabled: Mut::new(false),
            rendering_init_passed: Mut::new(false),
            previous_fs_window: Mut::new(Wp::null()),
            auto_hdr_window: Mut::new(Wp::null()),
            needs_hdr_update: Mut::new(false),
            hdr_metadata_from_surface: Mut::new(false),
            cached_allocator_drm_dev: Mut::new(None),
            cached_compositor_drm_dev: Mut::new(None),
            cached_allocator_drm_fd: Mut::new(-1),
            cached_compositor_drm_fd: Mut::new(-1),
            cached_same_gpu: Mut::new(None),
            // Without a configuration (tests of other units that install no option hook) the image description is
            // the one of `render:cm_sdr_eotf`'s default ("default": sRGB), as the zoom factor below starts at its default.
            image_description: Mut::new(if hyperwm_config::config_value::has_populate_hook() {
                get_default_image_description()
            } else {
                default_srgb_image_description()
            }),
            no_shader_ctm: Mut::new(false),
            blur_fb_dirty: Mut::new(true),
            blur_fb_should_render: Mut::new(false),
            proj_matrix: Mut::new(Mat3x3::identity()),
            proj_output_matrix: Mut::new(Mat3x3::identity()),
            done_scheduled: Mut::new(false),
            vcgt_ramps_set: Mut::new(false),
            mode_retry_count: Mut::new(0),
            mode_retry_timer: Mut::new(Sp::null()),
            resources_: Mut::new(Up::null()),
            cached_internal_description: Mut::new(ImageDescription::from_data(
                &ImageDescriptionData::default(),
            )),
            listeners: Mut::new(MonitorListeners::default()),
            supports_wide_color_: Mut::new(0),
            supports_hdr_: Mut::new(0),
            min_luminance_: Mut::new(-1.0),
            max_luminance_: Mut::new(-1),
            max_avg_luminance_: Mut::new(-1),
        };

        let mgr = animation_manager::mgr().pin();
        let tree = animation_tree().pin();
        mgr.create_animation(
            &0.0f32,
            &s.special_fade,
            tree.get_animation_property_config("specialWorkspaceIn"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &0.0f32,
            &s.special_dim,
            tree.get_animation_property_config("specialWorkspaceIn"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &0.0f32,
            &s.special_blur,
            tree.get_animation_property_config("specialWorkspaceIn"),
            AVarDamagePolicy::None,
        );
        // A configuration without the option (tests of other units) starts the zoom at its default 1.
        let pzoomfactor = ConfigValue::<Float>::new("cursor:zoom_factor");
        let zoom_factor = if pzoomfactor.good() {
            pzoomfactor.get()
        } else {
            1.0
        };
        mgr.create_animation(
            &zoom_factor,
            &s.cursor_zoom,
            tree.get_animation_property_config("zoomFactor"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &0.0f32,
            &s.zoom_anim_progress,
            tree.get_animation_property_config("monitorAdded"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &0.0f32,
            &s.background_opacity,
            tree.get_animation_property_config("monitorAdded"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &0.0f32,
            &s.dpms_black_opacity,
            tree.get_animation_property_config("fadeDpms"),
            AVarDamagePolicy::None,
        );

        s
    }

    /// The update callbacks of the constructor's animated variables (see the
    /// notes in the header).
    fn install_animation_callbacks(&self) {
        for var in [
            &self.special_fade,
            &self.special_dim,
            &self.special_blur,
            &self.cursor_zoom,
            &self.zoom_anim_progress,
            &self.background_opacity,
            &self.dpms_black_opacity,
        ] {
            let this = self.self_.get();
            var.pin().set_update_callback(Rc::new(move |_| {
                renderer_damage_monitor(&this.lock());
            }));
        }
    }

    /// The monitor state with its owner bound to `self_` (see the notes in the
    /// header).
    pub fn bound_state(&self) -> &MonitorState {
        if !self.state.owner.get().valid() {
            self.state.owner.set(self.self_.get());
        }
        &self.state
    }

    /// The commit coordinator with its monitor bound to `self_` (see the notes
    /// in the header).
    pub fn commit_coordinator(&self) -> &OutputCommitCoordinator {
        if !self.commit_coordinator.monitor.get().valid() {
            self.commit_coordinator.monitor.set(self.self_.get());
        }
        &self.commit_coordinator
    }

    /// Whether the output is a real one: not null and with a backend (see
    /// the notes in the header).
    fn has_backed_output(&self) -> bool {
        let output = self.output.get();
        output.valid() && output.get_backend().valid()
    }

    /// Handles the connect event.
    pub fn on_connect(&self, no_rule: bool) {
        // A monitor without a real output (tests of other units) is left as it is.
        if !self.has_backed_output() {
            return;
        }

        bus().events.monitor.pre_added.emit(self.self_.get().lock());
        let _x = ScopeGuard::new(|| monitor_layout_controller().arrange());

        self.install_animation_callbacks();
        self.bound_state();
        self.commit_coordinator();

        self.zoom_anim_progress.pin().set_value_and_warp(0.0);
        self.zoom_anim_frame_counter.set(0);

        G_EVENT_LOOP_MANAGER.pin().do_later(|| {
            let move_workspace = |ws: WorkspaceSp, mon: MonitorSp, no_warp: bool| {
                placement_controller().move_workspace_to_monitor(&ws, &mon, no_warp, true, true);
            };
            placement_controller()
                .ensure_persistent_workspaces_present(Sp::null(), &move_workspace);
            placement_controller().ensure_workspaces_on_assigned_monitors(&move_workspace);
        });

        let output = self.output.get();
        let base = output.output_base();

        let this = self.self_.get();
        let frame = base.events.frame.listen(move |_| {
            let Some(this) = this.try_pin() else { return };
            if let Some(scheduler) = this.frame_scheduler.try_pin() {
                scheduler.on_frame();
            }
        });
        let this = self.self_.get();
        let commit = base.events.commit.listen(move |_| {
            let Some(this) = this.try_pin() else { return };
            if !this.commit_coordinator().should_forward_commit_event() {
                return;
            }

            this.events.commit.emit(());
        });
        let this = self.self_.get();
        let commit_result = base
            .events
            .commit_result
            .listen(move |result: &CommitResult| {
                let Some(this) = this.try_pin() else { return };
                this.commit_coordinator().on_commit_result(result);
            });
        let this = self.self_.get();
        let needs_frame = base.events.needs_frame.listen(move |_| {
            let Some(this) = this.try_pin() else { return };
            this.schedule_frame_reason(ScheduleFrameReason::NeedsFrame);
        });

        let this = self.self_.get();
        let presented = base.events.present.listen(move |event: &PresentEvent| {
            let Some(this) = this.try_pin() else { return };
            this.on_present_event(event);
        });

        let this = self.self_.get();
        let destroy = base.events.destroy.listen(move |_| {
            let Some(this) = this.try_pin() else { return };
            log!(Debug, "Destroy called for monitor {}", this.name.get());

            let old = this.listeners.take();
            drop(old);

            this.on_disconnect(true);

            this.output.set(Sp::null());
            this.rendering_init_passed.set(false);

            monitor_state_tracker().remove(&this.self_.get().lock());
        });

        let this = self.self_.get();
        let state = base.events.state.listen(move |event: &StateEvent| {
            let Some(this) = this.try_pin() else { return };
            this.on_state_event(event);
        });

        {
            let mut listeners = self.listeners.borrow_mut(); // leaf
            listeners.frame = frame;
            listeners.commit = commit;
            listeners.commit_result = commit_result;
            listeners.needs_frame = needs_frame;
            listeners.presented = presented;
            listeners.destroy = destroy;
            listeners.state = state;
        }

        let scheduler = make_unique(MonitorFrameScheduler::new(self.self_.get().lock()));
        scheduler.self_.set(scheduler.downgrade());
        self.frame_scheduler.set(scheduler);

        self.tearing_state.borrow_mut().can_tear = output.get_backend().type_() == BackendType::Drm;

        let mut description = base.description.get();
        // remove comma character from description. This allow monitor specific rules to work on monitor with comma on their description
        description.retain(|c| c != ',');
        self.description.set(description);

        // field is backwards-compatible with the intended usage of the description but excludes the parenthesized DRM node name suffix
        let mut short_description = hyperwm_utils::string::trim(&format!(
            "{} {} {}",
            base.make.get(),
            base.model.get(),
            base.serial.get()
        ))
        .to_string();
        short_description.retain(|c| c != ',');
        self.short_description.set(short_description);

        if output.get_backend().type_() != BackendType::Drm {
            self.created_by_user.set(true); // should be true. WL and Headless backends should be addable / removable
        }

        // get monitor rule that matches
        let monitor_rule = monitor_rule_mgr().pin().get(&self.self_.get().lock());

        if self.enabled.get() && !monitor_rule.disabled {
            self.apply_monitor_rule(monitor_rule.clone());

            base.state.reset_explicit_fences();
            base.state.set_enabled(true);
            self.bound_state().commit();
            return;
        }

        // if it's disabled, disable and ignore
        if monitor_rule.disabled {
            base.state.reset_explicit_fences();
            base.state.set_enabled(false);

            if !self.bound_state().commit() {
                log!(
                    Err,
                    "Couldn't commit disabled state on output {}",
                    self.name.get()
                );
            }

            self.enabled.set(false);

            self.listeners.borrow_mut().frame = ListenerHandle::default();
            return;
        }

        if base.non_desktop.get() {
            log!(Debug, "Not configuring non-desktop output");

            let leases: Vec<_> = proto_lease(|l| l.values().cloned().collect());
            for lease in leases {
                if !lease.valid() || output.get_backend() != lease.get_backend() {
                    continue;
                }

                lease.offer(self.self_.get().lock());
            }

            return;
        }

        self.enabled.set(true);

        base.state.reset_explicit_fences();
        base.state.set_enabled(true);

        // set mode, also applies
        if !no_rule {
            self.apply_monitor_rule(monitor_rule.clone());
        }

        if !self.bound_state().commit() {
            log!(Warn, "state.commit() failed in Monitor::on_connect");
        }

        self.damage.set_size(&self.transformed_size.get());

        log!(
            Debug,
            "Added new monitor with name {} at {} with size {}, pointer {:x}",
            self.name.get(),
            self.position.get().format_spec(true, false, Some(0)),
            self.pixel_size.get().format_spec(true, false, Some(0)),
            output.addr()
        );

        // Arrange monitors before handing workspaces back to this monitor. A freshly created monitor has an unset
        // position (-1, -1) until it's arranged, and moving a workspace to the monitor translates floating windows relative to
        // the target's position. `move_to` deliberately doesn't shift windows when moving away from the unset
        // position, so arranging afterwards would leave returning floating windows outside of the monitor.
        monitor_layout_controller().arrange();

        // A kiosk output has a hidden workspace of its own, not the desktop's (docs/KIOSK.md section 3)
        let kiosk = crate::kiosk::kiosk_manager::is_kiosk_output(&self.self_.get().lock());
        if kiosk {
            if let Some(manager) = crate::kiosk::kiosk_manager::G_KIOSK_MANAGER.try_pin() {
                manager.connect(&self.self_.get().lock());
            }
        } else if !self.is_mirror() {
            lifecycle_policy_adapter::monitor_connected(self.self_.get().lock());
        }

        self.force_full_frames.set(3); // force 3 full frames to make sure there is no blinking due to double-buffering.
        //

        let mirror_of = self.active_monitor_rule.borrow().mirror_of.clone();
        if !mirror_of.is_empty() {
            self.set_mirror(&mirror_of);
        }

        if !kiosk && !focus_state().monitor().valid() {
            // set the last monitor if it isn't set yet
            focus_state().raw_monitor_focus(self.self_.get().lock());
        }

        crate::render::renderer::arrange_layers_for_monitor(self.id.get());
        G_LAYOUT_MANAGER
            .pin()
            .recalculate_monitor(self.self_.get().lock(), RecalculateMonitorReason::Unknown);

        // ensure VRR (will enable if necessary)
        monitor_rule_mgr()
            .pin()
            .ensure_vrr(Some(&self.self_.get().lock()));

        // verify last mon valid
        let mut found = false;
        for m in monitor_state_tracker().monitors() {
            if m == focus_state().monitor() {
                found = true;
                break;
            }
        }

        if !found && !kiosk {
            focus_state().raw_monitor_focus(self.self_.get().lock());
        }

        self.schedule_frame_reason(ScheduleFrameReason::NewMonitor);

        if let Some(gamma) = PROTO_GAMMA.try_pin() {
            gamma.apply_gamma_to_state(self.self_.get().lock());
        }

        self.events.connect.emit(());

        post_ipc_event("monitoradded", self.name.get());
        post_ipc_event(
            "monitoraddedv2",
            format!(
                "{},{},{}",
                self.id.get(),
                self.name.get(),
                self.short_description.get()
            ),
        );
        bus().events.monitor.added.emit(self.self_.get().lock());
    }

    /// The handler of the output's present event.
    fn on_present_event(&self, event: &PresentEvent) {
        let mut flags = event.flags;

        let ts = match event.when {
            Some(when) if when.tv_sec > 2 => {
                // drop this timestamp, it's not valid. Likely drm is cringe. We can't push it further because
                // a) it's wrong, b) our translations aren't 100% accurate and risk underflows
                when
            }
            _ => {
                flags &= !OUTPUT_PRESENT_HW_CLOCK;
                rustix::time::clock_gettime(rustix::time::ClockId::Monotonic)
            }
        };

        if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
            presentation.on_presented(
                self.self_.get().lock(),
                &ts,
                event.refresh as u32,
                event.seq as u64,
                flags,
                event.commit_id,
                event.presented,
            );
        }

        self.commit_coordinator()
            .on_presented(event.commit_id, event.presented);

        if !event.presented {
            self.damage.damage_entire();
            return;
        }

        if self.pending_dpms_animation.get() {
            self.pending_dpms_animation_counter
                .set(self.pending_dpms_animation_counter.get() + 1);
            // we give ourselves 5 frames of a buffer. The first presentation event still doesn't usually say that we actually
            // are scanning out to the CRTC, and it could still be modesetting.
            // this is not ideal (some CRTCs will just eat frames) but it's better than nothing

            self.dpms_black_opacity.pin().set_value_and_warp(1.0);

            if self.pending_dpms_animation_counter.get() == 5 {
                self.dpms_black_opacity.pin().assign(0.0);
                self.pending_dpms_animation.set(false);
            }
        }

        if self.zoom_anim_frame_counter.get() < 5 {
            self.zoom_anim_frame_counter
                .set(self.zoom_anim_frame_counter.get() + 1);

            // we give ourselves 5 frames of a buffer. The first presentation event still doesn't usually say that we actually
            // are scanning out to the CRTC, and it could still be modesetting.
            // this is not ideal (some CRTCs will just eat frames) but it's better than nothing
            self.zoom_anim_progress.pin().set_value_and_warp(0.0);
            if self.zoom_anim_frame_counter.get() == 5 {
                // start the animation for realzies
                self.zoom_anim_progress.pin().assign(1.0);
            }

            // damage the entire display to force a frame immediately
            let self_ = self.self_.get();
            G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                if !self_.valid() {
                    return;
                }

                renderer_damage_monitor(&self_.lock());
            });
        }

        // if the monitor has no pending frames, we wont hit the no damage send frame callback path in rendermonitor
        // this becomes really noticeable in new render scheduling. causing firefox to simply wait for a new frame callback.
        // when nothing is scheduling new frames.
        let mon = self.self_.get().lock();
        let should_render = G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.should_render_monitor(&mon));
        if !self.is_mirror() && !should_render {
            let now = steady_now();
            if let Some(renderer) = G_RENDERER.try_pin() {
                let active = self.active_workspace.get();
                if active.valid() {
                    renderer.send_frame_events_to_workspace(&mon, &active, &now);
                }
                let special = self.active_special_workspace.get();
                if special.valid() {
                    renderer.send_frame_events_to_workspace(&mon, &special, &now);
                }
            }
            // Without a renderer (tests of other units) no surface gets its frame events here.
        }

        self.frame_scheduler.pin().on_presented();

        self.events.presented.emit(from_timespec(&ts));
    }

    /// The handler of the output's state event.
    fn on_state_event(&self, event: &StateEvent) {
        if event.size == Vector2D::default() {
            // an indication to re-set state
            // we can't do much for created-by-user displays I think
            if self.created_by_user.get() {
                return;
            }

            log!(
                Debug,
                "Reapplying monitor rule for {} from a state request",
                self.name.get()
            );
            let cpy = self.active_monitor_rule.get();
            self.apply_monitor_rule(cpy);
            monitor_layout_controller().schedule_recheck();
            return;
        }

        if !self.created_by_user.get() {
            return;
        }

        let size = event.size;

        self.force_size.set(Some(size));

        let mut rule = self.active_monitor_rule.get();

        if size == rule.resolution {
            return;
        }

        rule.resolution = size;

        self.apply_monitor_rule(rule);
        monitor_layout_controller().schedule_recheck();
    }

    /// Handles the disconnect event.
    pub fn on_disconnect(&self, destroy: bool) {
        let _ = destroy;
        // A monitor without a real output that never connected (tests of other units) is left as it is.
        if !self.has_backed_output() && !self.frame_scheduler.valid() {
            return;
        }

        bus()
            .events
            .monitor
            .pre_removed
            .emit(self.self_.get().lock());
        let this = self.self_.get();
        let _x = ScopeGuard::new(move || {
            if G_COMPOSITOR
                .try_pin()
                .is_some_and(|c| c.is_shutting_down.get())
            {
                return;
            }
            let Some(this) = this.try_pin() else { return };
            post_ipc_event("monitorremoved", this.name.get());
            post_ipc_event(
                "monitorremovedv2",
                format!(
                    "{},{},{}",
                    this.id.get(),
                    this.name.get(),
                    this.short_description.get()
                ),
            );
            bus().events.monitor.removed.emit(this.self_.get().lock());
            monitor_layout_controller().schedule_recheck();
        });

        self.frame_scheduler.reset();
        self.commit_coordinator().cancel_pending();
        self.clear_mode_retry();

        if !self.enabled.get()
            || G_COMPOSITOR
                .try_pin()
                .is_some_and(|c| c.is_shutting_down.get())
        {
            return;
        }

        log!(Debug, "on_disconnect called for {}", self.name.get());

        self.events.disconnect.emit(());
        renderer_destroy_monitor_resources(self.self_.get());

        // Cleanup everything. Move windows back, snap cursor, shit.
        let mut backupmon: MonitorSp = Sp::null();
        for m in monitor_state_tracker().monitors() {
            if !m.points_to(self) {
                backupmon = m;
                break;
            }
        }

        // remove mirror
        let mirror_of = self.mirror_of.get();
        if mirror_of.valid() {
            let me = self.self_.get();
            let mirrored = mirror_of.pin();
            let index = mirrored.mirrors.position(|other| *other == me);
            mirrored
                .mirrors
                .remove(index.expect("a mirror is in its mirrored monitor's list"));

            // unlock software for mirrored monitor
            pointer_manager::mgr()
                .pin()
                .unlock_software_for_monitor(mirror_of.lock());
            self.mirror_of.reset();
        }

        if !self.mirrors.is_empty() {
            for m in self.mirrors.snapshot() {
                m.pin().set_mirror("");
            }

            monitor_rule_mgr().pin().schedule_reload();
        }

        {
            let mut listeners = self.listeners.borrow_mut(); // leaf
            let frame = std::mem::take(&mut listeners.frame);
            let presented = std::mem::take(&mut listeners.presented);
            let needs_frame = std::mem::take(&mut listeners.needs_frame);
            let commit = std::mem::take(&mut listeners.commit);
            let commit_result = std::mem::take(&mut listeners.commit_result);
            drop(listeners);
            drop((frame, presented, needs_frame, commit, commit_result));
        }

        for layer in &self.layer_surface_layers {
            for ls in layer.snapshot() {
                let ls = ls.pin();
                if let Some(resource) = ls.layer_surface.get().try_pin() {
                    resource.send_closed();
                }
            }
            layer.clear();
        }

        log!(Debug, "Removed monitor {}!", self.name.get());

        self.enabled.set(false);
        self.rendering_init_passed.set(false);

        // A kiosk output holds none of the desktop's workspaces and the pointer was never on it (docs/KIOSK.md section 3)
        let kiosk = crate::kiosk::kiosk_manager::is_kiosk_output(&self.self_.get().lock());
        if !kiosk {
            lifecycle_policy_adapter::monitor_disconnected(self.self_.get().lock());
        }

        if backupmon.valid() && !kiosk {
            // snap cursor
            pointer_controller().warp_to(
                backupmon.position.get() + backupmon.transformed_size.get() / 2.0,
                true,
            );
        }

        let active = self.active_workspace.get();
        if active.valid() {
            active.set_visible(false);
        }
        self.active_workspace.reset();

        let output = self.output.get();
        if output.valid() {
            let state = &output.output_base().state;
            state.reset_explicit_fences();
            state.set_adaptive_sync(false);
            state.set_enabled(false);

            if !self.bound_state().commit() {
                log!(Warn, "state.commit() failed in Monitor::on_disconnect");
            }
        }

        if focus_state().monitor().downgrade() == self.self_.get() {
            focus_state().raw_monitor_focus(backupmon.clone());
        }

        if let Some(renderer) = G_RENDERER.try_pin()
            && renderer.most_hz_monitor().downgrade() == self.self_.get()
        {
            let mut most_hz = 0i32;
            let mut p_monitor_most_hz: MonitorSp = Sp::null();

            for m in monitor_state_tracker().monitors() {
                if m.refresh_rate.get() > most_hz as f32 && m.downgrade() != self.self_.get() {
                    p_monitor_most_hz = m.clone();
                    most_hz = m.refresh_rate.get() as i32;
                }
            }

            renderer.set_most_hz_monitor(p_monitor_most_hz);
        }
    }

    /// Applies the cm type.
    pub fn apply_cm_type(&self, cm_type: CmType, cm_sdr_eotf: Tf) {
        // SDR presets must not carry EDID HDR metadata, or clients see headroom an SDR transfer function can't encode
        let hdr_preset = cm_type == CmType::Hdr || cm_type == CmType::HdrEdid;
        let old_image_description = self.image_description.get();
        let chosen_sdr_eotf = choose_tf(cm_sdr_eotf);

        let mastering_primaries = self.get_mastering_primaries();
        let mastering_luminances = if hdr_preset {
            self.get_mastering_luminances()
        } else {
            PcMasteringLuminances::default()
        };

        let max_fall = if hdr_preset { self.max_fall() } else { 0.0 };
        let max_cll = if hdr_preset { self.max_cll() } else { 0.0 };

        let named = |name: Primaries| ImageDescriptionData {
            transfer_function: chosen_sdr_eotf,
            primaries_name_set: true,
            primaries_named: name,
            primaries: *get_primaries(name),
            mastering_primaries,
            mastering_luminances,
            max_cll: max_cll as u32,
            max_fall: max_fall as u32,
            ..ImageDescriptionData::default()
        };

        let description = match cm_type {
            CmType::Srgb => {
                // assumes `ImageDescriptionData` defaults to sRGB
                ImageDescription::from_data(&ImageDescriptionData {
                    transfer_function: chosen_sdr_eotf,
                    primaries_named: Primaries::Srgb,
                    primaries: *get_primaries(Primaries::Srgb),
                    ..ImageDescriptionData::default()
                })
            }
            CmType::Wide => ImageDescription::from_data(&named(Primaries::Bt2020)),
            CmType::Dcip3 => ImageDescription::from_data(&named(Primaries::DciP3)),
            CmType::Dp3 => ImageDescription::from_data(&named(Primaries::DisplayP3)),
            CmType::Adobe => ImageDescription::from_data(&named(Primaries::AdobeRgb)),
            CmType::Edid => ImageDescription::from_data(&ImageDescriptionData {
                transfer_function: chosen_sdr_eotf,
                primaries_name_set: false,
                primaries_named: Primaries::Bt2020,
                primaries: mastering_primaries,
                mastering_primaries,
                mastering_luminances,
                max_cll: max_cll as u32,
                max_fall: max_fall as u32,
                ..ImageDescriptionData::default()
            }),
            CmType::Hdr | CmType::HdrEdid => self.get_hdr_image_description(cm_type),
            CmType::Auto => {
                unreachable!("apply_cm_type: CM_AUTO is resolved by apply_monitor_rule_soft")
            }
        };
        self.image_description.set(description);

        if old_image_description != self.image_description.get() {
            if let Some(color_management) = PROTO_COLOR_MANAGEMENT.try_pin() {
                color_management.on_monitor_image_description_changed(self.self_.get());
            }
            self.blur_fb_dirty.set(true);
            // the output's colour transform changed, so everything already composited is stale
            renderer_damage_monitor(&self.self_.get().lock());

            // HyperWM: a gamma ramp on a PQ or HLG output is converted for
            // the output's encoding, so a changed transfer function (HDR
            // switched on or off) converts it again (docs/PICTURE.md).
            let old_tf = old_image_description
                .try_pin()
                .map(|d| d.value().transfer_function);
            let new_tf = self
                .image_description
                .get()
                .try_pin()
                .map(|d| d.value().transfer_function);
            if old_tf != new_tf
                && let Some(gamma) = crate::protocols::gamma_control::PROTO_GAMMA.try_pin()
            {
                gamma.reapply_for_transfer(&self.self_.get().lock());
            }

            // HyperWM: the embedded shell reads the output's colour
            // description (`OutputInfo::color`).
            crate::embed::events::output_color_changed(&self.self_.get().lock());
        }
    }

    /// Applies the monitor rule soft.
    pub fn apply_monitor_rule_soft(&self, monitor_rule: MonitorRule) -> bool {
        self.active_monitor_rule.set(monitor_rule);
        let rule = self.active_monitor_rule.get();
        self.reserved_area
            .borrow_mut()
            .set_static(&rule.reserved_area);
        self.transform.set(rule.transform);
        self.supports_wide_color_.set(rule.supports_wide_color);
        self.supports_hdr_.set(rule.supports_hdr);

        if rule.icc_file.is_empty() {
            // only apply explicit cm settings if we have no icc file

            self.cm_type.set(rule.cm_type);
            let resolved = match self.cm_type.get() {
                CmType::Auto => {
                    if self.enabled_10bit.get() && self.supports_wide_color() {
                        CmType::Wide
                    } else {
                        CmType::Srgb
                    }
                }
                CmType::Edid => {
                    if self.output_chromaticity_coords().is_some() {
                        CmType::Edid
                    } else {
                        CmType::Srgb
                    }
                }
                CmType::Hdr | CmType::HdrEdid => {
                    if self.supports_hdr() {
                        self.cm_type.get()
                    } else {
                        CmType::Srgb
                    }
                }
                other => other,
            };
            self.cm_type.set(resolved);

            self.sdr_eotf.set(rule.sdr_eotf);

            self.sdr_min_luminance.set(rule.sdr_min_luminance);
            self.sdr_max_luminance.set(rule.sdr_max_luminance);

            self.min_luminance_.set(rule.min_luminance);
            self.max_luminance_.set(rule.max_luminance);
            self.max_avg_luminance_.set(rule.max_avg_luminance);

            self.apply_cm_type(self.cm_type.get(), self.sdr_eotf.get());

            self.sdr_saturation.set(rule.sdr_saturation);
            self.sdr_brightness.set(rule.sdr_brightness);
        } else {
            match ImageDescriptionData::from_icc(std::path::Path::new(&rule.icc_file)) {
                Err(err) => {
                    log!(
                        Err,
                        "icc for {} ({}) failed: {}",
                        self.name.get(),
                        rule.icc_file,
                        err
                    );
                    queue_error(format!(
                        "failed to apply icc {} to {}: {}",
                        rule.icc_file,
                        self.name.get(),
                        err
                    ));
                }
                Ok(image) => {
                    self.image_description
                        .set(ImageDescription::from_data(&image));
                    if !self.image_description.get().valid() {
                        // There is no error text to log here.
                        log!(
                            Err,
                            "icc for {} ({}) failed 2: {}",
                            self.name.get(),
                            rule.icc_file,
                            ""
                        );
                        queue_error(format!(
                            "failed to apply icc {} to {}: {}",
                            rule.icc_file,
                            self.name.get(),
                            ""
                        ));
                        self.image_description
                            .set(ImageDescription::from_data(&ImageDescriptionData::default()));
                    }
                }
            }
        }

        let pixel_size = self.pixel_size.get();
        let xfmd = if self.transform.get().0 % 2 == 1 {
            Vector2D::new(pixel_size.y, pixel_size.x)
        } else {
            pixel_size
        };
        self.size.set((xfmd / self.scale.get() as f64).round());
        self.transformed_size.set(xfmd);

        if self.created_by_user.get() {
            let transformed_size = self.transformed_size.get();
            let mut transformed_box = CBox::new(0.0, 0.0, transformed_size.x, transformed_size.y);
            transformed_box.transform(
                transform_from_wl(invert_transform_wl(self.transform.get())),
                transformed_size.x,
                transformed_size.y,
            );

            self.pixel_size
                .set(Vector2D::new(transformed_box.w, transformed_box.h));
        }

        self.update_matrix();

        self.damage.set_size(&self.transformed_size.get());

        let mirror_of = self.active_monitor_rule.borrow().mirror_of.clone();
        self.set_mirror(&mirror_of);

        true
    }

    /// Applies the monitor rule.
    pub fn apply_monitor_rule(&self, monitor_rule: MonitorRule) -> bool {
        let pdisablescalechecks = ConfigValue::<Integer>::new("debug:disable_scale_checks");

        log!(Debug, "Applying monitor rule for {}", self.name.get());

        // A monitor without a real output (tests of other units) has no mode to set.
        if !self.has_backed_output() {
            return false;
        }

        if let Some(force_size) = self.force_size.get() {
            self.active_monitor_rule.borrow_mut().resolution = force_size;
        }

        let rule = monitor_rule.clone();
        let output = self.output.get();
        let base = output.output_base();

        // if it's disabled, disable and ignore
        if rule.disabled {
            base.state.reset_explicit_fences();
            base.state.set_adaptive_sync(false);
            base.state.set_enabled(false);

            self.active_monitor_rule.set(monitor_rule);

            if !self.bound_state().commit() {
                log!(Warn, "state.commit() failed in Monitor::apply_monitor_rule");
            }

            self.events.mode_changed.emit(());

            return true;
        }

        // don't touch VR headsets
        if base.non_desktop.get() {
            return true;
        }

        let auto_scale = rule.scale <= 0.1;

        self.transform.set(rule.transform);

        // accumulate requested modes in reverse order (cause inesrting at front is inefficient)
        let mut requested_modes: Vec<Sp<OutputMode>> = Vec::new();
        let mut requested_str = "unknown".to_string();

        // use the sort function, add best 3 to the requested modes in reverse, since we test in reverse
        let add_best_3_modes =
            |requested_modes: &mut Vec<Sp<OutputMode>>,
             sort_func: &dyn Fn(&Sp<OutputMode>, &Sp<OutputMode>) -> bool| {
                let mut sorted_modes = base.modes.get();
                sort_modes(&mut sorted_modes, sort_func);
                sorted_modes.truncate(3);
                requested_modes.extend(sorted_modes.into_iter().rev());
            };

        // last fallback is always preferred mode
        let preferred = output.preferred_mode();
        if !preferred.valid() {
            log!(Err, "Monitor {} has NO PREFERRED MODE", self.name.get());
        } else {
            requested_modes.push(preferred.clone());
        }

        if rule.resolution == Vector2D::default() {
            requested_str = "preferred".to_string();

            // fallback to first 3 modes if preferred fails/doesn't exist
            requested_modes = base.modes.get();
            requested_modes.truncate(3);
            requested_modes.reverse();

            if preferred.valid() {
                requested_modes.push(preferred.clone());
            }
        } else if rule.resolution == Vector2D::new(-1.0, -1.0) {
            requested_str = "highrr".to_string();

            // sort prioritizing refresh rate 1st and resolution 2nd, then add best 3
            add_best_3_modes(&mut requested_modes, &|a, b| {
                (a.refresh_rate as f64).round() > (b.refresh_rate as f64).round()
                    || (delta_less_than(
                        a.refresh_rate as f32 as f64,
                        b.refresh_rate as f32 as f64,
                        1.0,
                    ) && a.pixel_size.x > b.pixel_size.x
                        && a.pixel_size.y > b.pixel_size.y)
            });
        } else if rule.resolution == Vector2D::new(-1.0, -2.0) {
            requested_str = "highres".to_string();

            // sort prioritizing resolution 1st and refresh rate 2nd, then add best 3
            add_best_3_modes(&mut requested_modes, &|a, b| {
                (a.pixel_size.x > b.pixel_size.x && a.pixel_size.y > b.pixel_size.y)
                    || (delta_less_than(a.pixel_size.x, b.pixel_size.x, 1.0)
                        && delta_less_than(a.pixel_size.y, b.pixel_size.y, 1.0)
                        && (a.refresh_rate as f64).round() > (b.refresh_rate as f64).round())
            });
        } else if rule.resolution == Vector2D::new(-1.0, -3.0) {
            requested_str = "maxwidth".to_string();

            // sort prioritizing widest resolution 1st and refresh rate 2nd, then add best 3
            add_best_3_modes(&mut requested_modes, &|a, b| {
                if a.pixel_size.x > b.pixel_size.x {
                    return true;
                }
                if a.pixel_size.x == b.pixel_size.x
                    && (a.refresh_rate as f64).round() > (b.refresh_rate as f64).round()
                {
                    return true;
                }
                false
            });
        } else if rule.resolution != Vector2D::default() {
            // user requested mode
            requested_str = format!(
                "{}@{:.2}Hz",
                rule.resolution.format_spec(false, true, Some(0)),
                rule.refresh_rate
            );

            // sort by closeness to requested, then add best 3
            let resolution = rule.resolution;
            let refresh_rate = rule.refresh_rate;
            add_best_3_modes(&mut requested_modes, &|a, b| {
                if (a.pixel_size.x - resolution.x).abs() < (b.pixel_size.x - resolution.x).abs() {
                    return true;
                }
                if a.pixel_size.x == b.pixel_size.x
                    && (a.pixel_size.y - resolution.y).abs() < (b.pixel_size.y - resolution.y).abs()
                {
                    return true;
                }
                if a.pixel_size == b.pixel_size
                    && ((a.refresh_rate as f32 / 1000.0) - refresh_rate).abs()
                        < ((b.refresh_rate as f32 / 1000.0) - refresh_rate).abs()
                {
                    return true;
                }
                false
            });

            // if the best mode isn't close to requested, then try requested as custom mode first
            if let Some(best_mode) = requested_modes.last().cloned()
                && (!delta_less_than(best_mode.pixel_size.x, resolution.x, 1.0)
                    || !delta_less_than(best_mode.pixel_size.y, resolution.y, 1.0)
                    || !delta_less_than(
                        (best_mode.refresh_rate as f32 / 1000.0) as f64,
                        refresh_rate as f64,
                        1.0,
                    ))
            {
                requested_modes.push(make_shared(OutputMode {
                    pixel_size: resolution,
                    refresh_rate: (refresh_rate * 1000.0) as u32,
                    ..OutputMode::default()
                }));
            }

            // then if requested is custom, try custom mode first
            if rule.drm_mode.type_ == DRM_MODE_TYPE_USERDEF {
                if output.get_backend().type_() != BackendType::Drm {
                    log!(Err, "Tried to set custom modeline on non-DRM output");
                } else {
                    requested_modes.push(make_shared(OutputMode {
                        pixel_size: Vector2D::new(
                            rule.drm_mode.hdisplay as f64,
                            rule.drm_mode.vdisplay as f64,
                        ),
                        refresh_rate: rule.drm_mode.vrefresh,
                        mode_info: Some(rule.drm_mode),
                        ..OutputMode::default()
                    }));
                }
            }
        }

        let was10b = self.enabled_10bit.get();
        let oldpixelsize = self.pixel_size.get();
        let oldtransformedsize = self.transformed_size.get();
        let mut success = false;

        // Needed in case we are switching from a custom modeline to a standard mode
        self.custom_drm_mode.set(DrmModeModeInfo::default());
        self.current_mode.set(Sp::null());

        let initial_format = if self.drm_format.get() != DRM_FORMAT_INVALID {
            self.drm_format.get()
        } else {
            DRM_FORMAT_XRGB8888
        };
        base.state.set_format(initial_format);
        self.prev_drm_format.set(self.drm_format.get());
        self.drm_format.set(initial_format);
        base.state.reset_explicit_fences();

        if crate::helpers::env::env::is_trace() {
            log!(Trace, "Monitor {} requested modes:", self.name.get());
            if requested_modes.is_empty() {
                log!(Trace, "| None");
            } else {
                for mode in requested_modes.iter().rev() {
                    log!(
                        Trace,
                        "| {}@{:.2}Hz",
                        mode.pixel_size.format_spec(false, true, Some(0)),
                        mode.refresh_rate as f32 / 1000.0
                    );
                }
            }
        }

        for mode in requested_modes.iter().rev() {
            let mode_str = mode_string(&mode.pixel_size, mode.refresh_rate as f32);

            let is_custom = mode
                .mode_info
                .as_ref()
                .is_some_and(|info| info.type_ == DRM_MODE_TYPE_USERDEF);
            if is_custom {
                self.bound_state().apply_custom_mode_with_swapchain(mode);

                if !self.bound_state().test() {
                    log!(
                        Err,
                        "Monitor {}: REJECTED custom mode {}!",
                        self.name.get(),
                        mode_str
                    );
                    continue;
                }

                self.custom_drm_mode
                    .set(mode.mode_info.expect("checked above"));
            } else {
                self.bound_state().apply_mode_with_swapchain(mode);

                if !self.bound_state().test() {
                    log!(
                        Err,
                        "Monitor {}: REJECTED available mode {}!",
                        self.name.get(),
                        mode_str
                    );
                    if mode.preferred {
                        log!(
                            Err,
                            "Monitor {}: REJECTED preferred mode!!!",
                            self.name.get()
                        );
                    }
                    continue;
                }

                self.custom_drm_mode.set(DrmModeModeInfo::default());
            }

            self.refresh_rate.set(mode.refresh_rate as f32 / 1000.0);
            self.size.set(mode.pixel_size);
            self.current_mode.set(mode.clone());

            success = true;

            if mode.preferred {
                log!(
                    Debug,
                    "Monitor {}: requested {}, using preferred mode {}",
                    self.name.get(),
                    requested_str,
                    mode_str
                );
            } else if is_custom {
                log!(
                    Debug,
                    "Monitor {}: requested {}, using custom mode {}",
                    self.name.get(),
                    requested_str,
                    mode_str
                );
            } else {
                log!(
                    Debug,
                    "Monitor {}: requested {}, using available mode {}",
                    self.name.get(),
                    requested_str,
                    mode_str
                );
            }

            break;
        }

        // try requested as custom mode jic it works
        if !success
            && rule.resolution != Vector2D::default()
            && rule.resolution != Vector2D::new(-1.0, -1.0)
            && rule.resolution != Vector2D::new(-1.0, -2.0)
        {
            let refresh_rate = if output.get_backend().type_() == BackendType::Drm {
                rule.refresh_rate * 1000.0
            } else {
                0.0
            };
            let mode = make_shared(OutputMode {
                pixel_size: rule.resolution,
                refresh_rate: refresh_rate as u32,
                ..OutputMode::default()
            });
            let mode_str = mode_string(&mode.pixel_size, mode.refresh_rate as f32);

            self.bound_state().apply_custom_mode_with_swapchain(&mode);

            if self.bound_state().test() {
                log!(
                    Debug,
                    "Monitor {}: requested {}, using custom mode {}",
                    self.name.get(),
                    requested_str,
                    mode_str
                );

                // The refresh rate is only a local here; the monitor's own refresh rate is not changed.
                let _refresh_rate = mode.refresh_rate as f32 / 1000.0;
                self.size.set(mode.pixel_size);
                self.current_mode.set(mode.clone());
                self.custom_drm_mode.set(DrmModeModeInfo::default());

                success = true;
            } else {
                log!(
                    Err,
                    "Monitor {}: REJECTED custom mode {}!",
                    self.name.get(),
                    mode_str
                );
            }
        }

        // try any of the modes if none of the above work
        if !success {
            for mode in base.modes.get() {
                self.bound_state().apply_mode_with_swapchain(&mode);

                if !self.bound_state().test() {
                    continue;
                }

                let vars = [
                    ("name".to_string(), self.name.get()),
                    (
                        "mode".to_string(),
                        mode_string(&mode.pixel_size, mode.refresh_rate as f32),
                    ),
                ]
                .into_iter()
                .collect();
                let error_message = i18n_engine().localize(I18nKeys::NotifMonitorModeFail, &vars);
                log!(Warn, "{}", error_message);
                notification_overlay().pin().add_notification(
                    &error_message,
                    &ColorRgba::from_hex(0xff0000ff),
                    5000.0,
                    Icons::Warning,
                    13.0,
                );

                self.refresh_rate.set(mode.refresh_rate as f32 / 1000.0);
                self.size.set(mode.pixel_size);
                self.current_mode.set(mode.clone());
                self.custom_drm_mode.set(DrmModeModeInfo::default());

                success = true;

                break;
            }
        }

        if !success {
            self.active_monitor_rule.set(monitor_rule);
            log!(
                Err,
                "Monitor {} has NO FALLBACK MODES, and an INVALID one was requested: {}@{:.2}Hz",
                self.name.get(),
                rule.resolution.format_spec(false, true, Some(0)),
                rule.refresh_rate
            );
            self.schedule_mode_retry();
            return true;
        }

        self.clear_mode_retry();

        let old_pixel_size = self.pixel_size.get();

        self.vrr_active.set(
            base.state.state().adaptive_sync // disabled here, will be tested in MonitorRuleManager::ensure_vrr()
                || self.created_by_user.get(), // wayland backend doesn't allow for disabling adaptive_sync
        );

        self.pixel_size.set(self.size.get());

        base.state
            .set_max_bpc(if rule.enable_10bit { 10 } else { 8 });

        const FORMATS_10BIT: [u32; 2] = [DRM_FORMAT_XRGB2101010, DRM_FORMAT_XBGR2101010];
        const FORMATS_8BIT: [u32; 2] = [DRM_FORMAT_XRGB8888, DRM_FORMAT_XBGR8888];

        let set10bit = rule.enable_10bit && self.try_set_format(&FORMATS_10BIT);
        if !set10bit {
            self.try_set_format(&FORMATS_8BIT);
        }

        self.enabled_10bit.set(set10bit);

        if auto_scale {
            self.scale.set(self.get_default_scale());
        } else {
            self.scale.set(rule.scale);
        }

        self.set_scale.set(self.scale.get());

        let pixel_size = self.pixel_size.get();
        let logical_size = pixel_size / self.scale.get() as f64;
        if pdisablescalechecks.get() == 0
            && (logical_size.x != logical_size.x.round()
                || logical_size.y != logical_size.y.round())
        {
            // invalid scale, will produce fractional pixels.
            // find the nearest valid.

            let mut search_scale = (self.scale.get() as f64 * 120.0).round() as f32;
            let mut found = false;

            let scale_zero = search_scale as f64 / 120.0;

            let logical_zero = pixel_size / scale_zero;
            if logical_zero == logical_zero.round() {
                self.scale.set(scale_zero as f32);
            } else {
                for i in 1..90usize {
                    let scale_up = (search_scale as f64 + i as f64) / 120.0;
                    let scale_down = (search_scale as f64 - i as f64) / 120.0;

                    let logical_up = pixel_size / scale_up;
                    let logical_down = pixel_size / scale_down;

                    if logical_up == logical_up.round() {
                        found = true;
                        search_scale = scale_up as f32;
                        break;
                    }
                    if logical_down == logical_down.round() {
                        found = true;
                        search_scale = scale_down as f32;
                        break;
                    }
                }

                if !found {
                    if auto_scale {
                        self.scale.set(scale_zero.round() as f32);
                    } else {
                        log!(
                            Err,
                            "Invalid scale passed to monitor, {} failed to find a clean divisor",
                            self.scale.get()
                        );
                        queue_error(format!(
                            "Invalid scale passed to monitor {}, failed to find a clean divisor",
                            self.name.get()
                        ));
                        self.scale.set(self.get_default_scale());
                    }
                } else {
                    if !auto_scale {
                        log!(
                            Err,
                            "Invalid scale passed to monitor, {} found suggestion {}",
                            self.scale.get(),
                            search_scale
                        );
                        let pdisablenotification =
                            ConfigValue::<Integer>::new("misc:disable_scale_notification");
                        if pdisablenotification.get() == 0 {
                            let vars = [
                                ("name".to_string(), self.name.get()),
                                ("scale".to_string(), format!("{:.2}", self.scale.get())),
                                ("fixed_scale".to_string(), format!("{:.2}", search_scale)),
                            ]
                            .into_iter()
                            .collect();
                            notification_overlay().pin().add_notification(
                                &i18n_engine().localize(I18nKeys::NotifMonitorAutoScale, &vars),
                                &ColorRgba::new(1.0, 0.0, 0.0, 1.0),
                                5000.0,
                                Icons::Warning,
                                13.0,
                            );
                        }
                    }
                    self.scale.set(search_scale);
                }
            }
        }

        output.schedule_frame(ScheduleFrameReason::Unknown);

        if !self.bound_state().commit() {
            log!(Err, "Couldn't commit output named {}", self.name.get());
        }

        let pixel_size = self.pixel_size.get();
        let xfmd = if self.transform.get().0 % 2 == 1 {
            Vector2D::new(pixel_size.y, pixel_size.x)
        } else {
            pixel_size
        };
        self.size.set((xfmd / self.scale.get() as f64).round());
        self.transformed_size.set(xfmd);

        if was10b != self.enabled_10bit.get()
            || oldpixelsize != self.pixel_size.get()
            || oldtransformedsize != self.transformed_size.get()
        {
            self.resources_.reset(); // TODO skip for 10bit change and fp16?

            renderer_destroy_monitor_resources(self.self_.get());
        }

        self.apply_monitor_rule_soft(monitor_rule);

        if old_pixel_size != self.pixel_size.get()
            || oldtransformedsize != self.transformed_size.get()
        {
            self.background.reset();
        }

        self.update_vcgt_ramps();

        log!(
            Debug,
            "Monitor {} data dump: res {}@{:.2}Hz, scale {:.2}, transform {}, pos {}, 10b {}",
            self.name.get(),
            self.pixel_size.get().format_spec(false, true, None),
            self.refresh_rate.get(),
            self.scale.get(),
            self.transform.get().0 as i32,
            self.position.get().format_spec(false, true, None),
            self.enabled_10bit.get() as i32
        );

        self.events.mode_changed.emit(());

        true
    }

    /// Schedules the mode retry.
    fn schedule_mode_retry(&self) {
        const MAX_MODE_RETRIES: i32 = 3;
        const RETRY_DELAY: Duration = Duration::from_secs(1);

        if self.mode_retry_timer.valid() || self.mode_retry_count.get() >= MAX_MODE_RETRIES {
            return;
        }

        self.mode_retry_count.set(self.mode_retry_count.get() + 1);

        log!(
            Warn,
            "Monitor {} failed to find a valid mode, retrying in 1s ({}/{})",
            self.name.get(),
            self.mode_retry_count.get(),
            MAX_MODE_RETRIES
        );

        let self_ = self.self_.get();
        let timer = make_shared(EventLoopTimer::new(
            Some(RETRY_DELAY),
            Rc::new(move |_| {
                let pmonitor = self_.lock();
                if !pmonitor.valid() {
                    return;
                }

                pmonitor.mode_retry_timer.reset();

                if !pmonitor.output.get().valid() || !pmonitor.enabled.get() {
                    return;
                }

                let rule = pmonitor.active_monitor_rule.get();
                pmonitor.apply_monitor_rule(rule);
            }),
        ));
        self.mode_retry_timer.set(timer.clone());
        G_EVENT_LOOP_MANAGER.pin().add_timer(timer);
    }

    /// Clears the mode retry.
    fn clear_mode_retry(&self) {
        self.mode_retry_count.set(0);

        let timer = self.mode_retry_timer.get();
        if !timer.valid() {
            return;
        }

        timer.cancel();
        if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
            event_loop.remove_timer(timer);
        }
        self.mode_retry_timer.reset();
    }

    /// Schedules a frame with the default reason (unknown client).
    pub fn schedule_frame(&self) {
        self.schedule_frame_reason(ScheduleFrameReason::ClientUnknown);
    }

    /// Schedules the frame reason.
    pub fn schedule_frame_reason(&self, reason: ScheduleFrameReason) {
        if session_inactive() {
            return;
        }

        if !self.enabled.get() {
            return;
        }

        if self.rendering_active.get() {
            self.pending_frame.set(true);
        }

        // A monitor without an output (tests of other units) has nothing to schedule.
        let output = self.output.get();
        if !output.valid() {
            return;
        }
        output.schedule_frame(reason);
    }

    /// Whether the cursor zoom is active (not 1.0) and the pointer is on this
    /// monitor.
    fn cursor_zoomed_here(&self) -> bool {
        self.cursor_zoom.pin().value() != 1.0
            && monitor_state_tracker()
                .query()
                .vec(pointer_manager::mgr().pin().untransformed_position())
                .run()
                .downgrade()
                == self.self_.get()
    }

    /// Adds the region to the damage.
    pub fn add_damage_region(&self, rg: &Region) {
        if self.cursor_zoomed_here() {
            self.damage.damage_entire();
            self.schedule_frame_reason(ScheduleFrameReason::Damage);
        } else if self.damage.damage_region(rg) {
            self.schedule_frame_reason(ScheduleFrameReason::Damage);
        }
    }

    /// Adds the damage box.
    pub fn add_damage_box(&self, box_: &CBox) {
        if self.cursor_zoomed_here() {
            self.damage.damage_entire();
            self.schedule_frame_reason(ScheduleFrameReason::Damage);
            return;
        }

        if self.damage.damage_box(box_) {
            self.schedule_frame_reason(ScheduleFrameReason::Damage);
        }
    }

    /// Returns whether it should skip schedule frame on mouse event.
    pub fn should_skip_schedule_frame_on_mouse_event(&self) -> bool {
        let pnobreak = ConfigValue::<Integer>::new("cursor:no_break_fs_vrr");
        let pminrr = ConfigValue::<Integer>::new("cursor:min_refresh_rate");

        // A monitor without an output (tests of other units) has no adaptive sync to keep.
        let output = self.output.get();
        if !output.valid() {
            return false;
        }

        // skip scheduling extra frames for fullsreen apps with vrr
        let fullscreen_window =
            fullscreen_controller().get_fullscreen_window_monitor(&self.self_.get().lock(), true);
        let should_render_cursor = G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.should_render_cursor());
        let no_break = fullscreen_window.valid()
            && (pnobreak.get() == 1
                || (pnobreak.get() == 2
                    && fullscreen_window.get_content_type() == ContentType::Game));
        let should_skip =
            (!should_render_cursor || no_break) && output.output_base().state.state().adaptive_sync;

        // keep requested minimum refresh rate
        if should_skip
            && pminrr.get() != 0
            && self.last_presentation_timer.get().get_millis() > 1000.0 / pminrr.get() as f32
        {
            // damage whole screen because some previous cursor box damages were skipped
            self.damage.damage_entire();
            return false;
        }

        should_skip
    }

    /// Returns whether it is mirror.
    pub fn is_mirror(&self) -> bool {
        self.mirror_of.get().valid()
    }

    pub fn matches_static_selector(&self, selector: &str) -> bool {
        if let Some(desc) = selector.strip_prefix("desc:") {
            // match by description
            let descriptionselector = hyperwm_utils::string::trim(desc);

            return self
                .description
                .with(|d| d.starts_with(descriptionselector))
                || self
                    .short_description
                    .with(|d| d.starts_with(descriptionselector));
        }
        // match by selector
        self.name.with(|n| n == selector)
    }

    pub fn explicit_position(&self) -> Option<Vector2D> {
        let offset = self.active_monitor_rule.borrow().offset;
        if offset == AUTO_OFFSET {
            return None;
        }

        Some(offset)
    }

    pub fn auto_direction(&self) -> AutoDirs {
        self.active_monitor_rule.borrow().auto_dir
    }

    /// Sets the xwayland position.
    pub fn set_xwayland_position(&self, pos: Vector2D) {
        self.xwayland_position.set(pos);
    }

    /// Sets the xwayland scale.
    pub fn set_xwayland_scale(&self, scale: f32) {
        self.xwayland_scale.set(scale);
    }

    /// Sets the mirror.
    pub fn set_mirror(&self, mirror_of: &str) {
        let pmirrormon = monitor_state_tracker()
            .query()
            .relative_to(focus_state().monitor())
            .config_string(mirror_of)
            .run();

        if pmirrormon.downgrade() == self.mirror_of.get() {
            return;
        }

        if pmirrormon.valid() && pmirrormon.is_mirror() {
            log!(Err, "Cannot mirror a mirror!");
            return;
        }

        if pmirrormon.downgrade() == self.self_.get() {
            log!(Err, "Cannot mirror self!");
            return;
        }

        if !pmirrormon.valid() {
            // disable mirroring

            let current = self.mirror_of.get();
            if current.valid() {
                let me = self.self_.get();
                let mirrored = current.pin();
                let index = mirrored.mirrors.position(|other| *other == me);
                mirrored
                    .mirrors
                    .remove(index.expect("a mirror is in its mirrored monitor's list"));

                // unlock software for mirrored monitor
                pointer_manager::mgr()
                    .pin()
                    .unlock_software_for_monitor(current.lock());
            }

            self.mirror_of.reset();

            lifecycle_policy_adapter::monitor_connected(self.self_.get().lock());
        } else {
            let mut backupmon: MonitorSp = Sp::null();
            for m in monitor_state_tracker().monitors() {
                if !m.points_to(self) {
                    backupmon = m;
                    break;
                }
            }

            // move all the WS
            let mut wsp_to_move: Vec<WorkspaceSp> = Vec::new();
            for w in workspace_state().workspaces() {
                let Some(ws) = w.try_pin() else { continue };
                if ws.monitor.get() == self.self_.get() || !ws.monitor.get().valid() {
                    wsp_to_move.push(w.lock());
                }
            }

            for w in &wsp_to_move {
                placement_controller().move_workspace_to_monitor(w, &backupmon, false, true, true);
                workspace_animation::start_animation(w, AnimationType::In, true, true, None);
            }

            self.active_workspace.reset();

            self.position.set(pmirrormon.position.get());

            self.mirror_of.set(pmirrormon.downgrade());

            pmirrormon.mirrors.push(self.self_.get());

            focus_state().raw_monitor_focus(monitor_state_tracker().monitors()[0].clone());

            // Software lock mirrored monitor
            pointer_manager::mgr()
                .pin()
                .lock_software_for_monitor(pmirrormon.clone());
        }

        self.events.mode_changed.emit(());
        bus().events.monitor.layout_changed.emit(());
    }

    /// Returns the default scale.
    pub fn get_default_scale(&self) -> f32 {
        let output = self.output.get();
        if !output.valid() {
            return 1.0;
        }

        const MMPERINCH: f64 = 25.4;

        let pixel_size = self.pixel_size.get();
        let physical_size = output.output_base().physical_size.get();
        let diagonalpx = (pixel_size.x.powi(2) + pixel_size.y.powi(2)).sqrt();
        let diagonalin =
            ((physical_size.x / MMPERINCH).powi(2) + (physical_size.y / MMPERINCH).powi(2)).sqrt();

        let ppi = diagonalpx / diagonalin;

        if ppi > 200.0
        /* High PPI, 2x*/
        {
            return 2.0;
        } else if ppi > 140.0
        /* Medium PPI, 1.5x*/
        {
            return 1.5;
        }
        1.0
    }

    /// Changes the monitor's active workspace (`internal`, `no_mouse_move` and
    /// `no_focus` default to false).
    pub fn change_workspace(
        &self,
        p_workspace: WorkspaceSp,
        internal: bool,
        no_mouse_move: bool,
        no_focus: bool,
    ) {
        if !p_workspace.valid() {
            return;
        }

        if p_workspace.type_() == WorkspaceType::Special {
            if self.active_special_workspace.get() != p_workspace {
                log!(
                    Debug,
                    "changeworkspace on special, togglespecialworkspace to {}",
                    p_workspace.addressable_name()
                );
                self.set_special_workspace(p_workspace, no_focus);
            }
            return;
        }

        if p_workspace == self.active_workspace.get() {
            return;
        }

        let _constraint_guard = G_INPUT_MANAGER.pin().pointer_constraints().suspend();

        if !internal {
            G_INPUT_MANAGER.pin().empty_focus_cursor_set.set(false);
            G_INPUT_MANAGER.pin().release_all_mouse_buttons();
        }

        let poldworkspace = self.active_workspace.get();
        self.active_workspace.set(p_workspace.clone());

        if poldworkspace.valid() {
            poldworkspace.set_visible(false);
            poldworkspace.events.active_changed.emit(());
        }

        p_workspace.set_visible(true);

        if !internal {
            let new_id = p_workspace.numbered_id();
            let old_id = if poldworkspace.valid() {
                poldworkspace.numbered_id()
            } else {
                None
            };
            let animtoleft = match (new_id, old_id) {
                (Some(new_id), Some(old_id)) => {
                    should_wraparound(new_id, old_id) ^ (new_id > old_id)
                }
                _ => false,
            };
            let animstyle = p_workspace.animation_style.get();
            if poldworkspace.valid() {
                workspace_animation::start_animation(
                    &poldworkspace,
                    AnimationType::Out,
                    animtoleft,
                    false,
                    animstyle.clone(),
                );
            }
            workspace_animation::start_animation(
                &p_workspace,
                AnimationType::In,
                animtoleft,
                false,
                animstyle,
            );

            // move pinned windows
            for w in window_state().windows() {
                if w.workspace.get() == poldworkspace
                    && (w.state.get().0 & WindowState::PINNED.0) != 0
                {
                    w.layout_target()
                        .assign_to_space(&p_workspace.space(), None);
                }
            }

            if !no_focus
                && !focus_state()
                    .monitor()
                    .active_special_workspace
                    .get()
                    .valid()
                && !focused_window_pinned_on(&self.self_.get())
            {
                let pfollowmouse = ConfigValue::<Integer>::new("input:follow_mouse");

                let mut p_window = p_workspace.get_last_focused_window();

                if !p_window.valid() {
                    if pfollowmouse.get() == 1 {
                        p_window = view_state().hit_test().window_at(
                            G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
                            RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                            Sp::null(),
                        );
                    }

                    if !p_window.valid() {
                        p_window = p_workspace.get_focus_candidate();
                    }
                }

                focus_state().full_window_focus(
                    p_window,
                    FOCUS_REASON_WORKSPACE_CHANGE,
                    Sp::null(),
                    false,
                );
            }

            if !no_mouse_move {
                G_INPUT_MANAGER.pin().simulate_mouse_movement();
            }

            G_LAYOUT_MANAGER.pin().recalculate_monitor(
                self.self_.get().lock(),
                RecalculateMonitorReason::WorkspaceChange,
            );

            if !no_focus {
                post_ipc_event("workspace", p_workspace.addressable_name());
                post_ipc_event(
                    "workspacev2",
                    format!(
                        "{},{}",
                        p_workspace.addressable_name(),
                        p_workspace.display_name()
                    ),
                );
                bus().events.workspace.active.emit(p_workspace.clone());
            }
        }

        // Reset layer surfaces state on workspace change
        reset_layers_above_fullscreen(&self.self_.get());

        p_workspace.events.active_changed.emit(());

        renderer_damage_monitor(&self.self_.get().lock());

        fullscreen_fade(&p_workspace);

        monitor_rule_mgr()
            .pin()
            .ensure_vrr(Some(&self.self_.get().lock()));

        global_window_controller().update_suspended_states();

        let special = self.active_special_workspace.get();
        if special.valid() {
            fullscreen_fade(&special);
        }
    }

    /// Sets the special workspace visual state.
    fn set_special_workspace_visual_state(&self, active: bool) {
        let pdimspecial = ConfigValue::<Float>::new("decoration:dim_special");
        let pblurspecial = ConfigValue::<Integer>::new("decoration:blur:special");
        let pblur = ConfigValue::<Integer>::new("decoration:blur:enabled");

        let anim = if active {
            "specialWorkspaceIn"
        } else {
            "specialWorkspaceOut"
        };

        let tree = animation_tree().pin();
        let special_fade = self.special_fade.pin();
        special_fade.set_config(tree.get_animation_property_config(anim));
        special_fade.assign(if active { 1.0 } else { 0.0 });
        let special_dim = self.special_dim.pin();
        special_dim.set_config(tree.get_animation_property_config(anim));
        special_dim.assign(if active { pdimspecial.get() } else { 0.0 });
        let special_blur = self.special_blur.pin();
        special_blur.set_config(tree.get_animation_property_config(anim));
        special_blur.assign(if active && pblurspecial.get() != 0 && pblur.get() != 0 {
            1.0
        } else {
            0.0
        });
    }

    /// Sets the special workspace.
    pub fn set_special_workspace(&self, p_workspace: WorkspaceSp, no_focus: bool) {
        if self.active_special_workspace.get() == p_workspace {
            return;
        }

        // Opening a special workspace while the output is home ends home (docs/HOME.md section 6, proposed).
        if p_workspace.valid() {
            crate::home::home_manager::special_workspace_opened(&self.self_.get().lock());
        }

        let poldspecial = self.active_special_workspace.get();

        self.set_special_workspace_visual_state(p_workspace.valid());

        renderer_damage_monitor(&self.self_.get().lock());

        let _constraint_guard = G_INPUT_MANAGER.pin().pointer_constraints().suspend();

        let me = self.self_.get();

        if !p_workspace.valid() {
            // remove special if exists
            let active_special = self.active_special_workspace.get();
            if active_special.valid() {
                active_special.set_visible(false);
                workspace_animation::start_animation(
                    &active_special,
                    AnimationType::Out,
                    false,
                    false,
                    active_special.animation_style.get(),
                );
                post_ipc_event("activespecial", format!(",{}", self.name.get()));
                post_ipc_event("activespecialv2", format!(",,{}", self.name.get()));

                // Reset layer surface state when closing special workspace
                reset_layers_above_fullscreen(&me);
            }
            self.active_special_workspace.reset();

            if poldspecial.valid() {
                poldspecial.events.active_changed.emit(());
            }

            G_LAYOUT_MANAGER
                .pin()
                .recalculate_monitor(me.lock(), RecalculateMonitorReason::ToggleSpecialWorkspace);

            if !(no_focus && focus_state().monitor().downgrade() != me)
                && !focused_window_pinned_on(&me)
            {
                let plast = self.active_workspace.get().get_last_focused_window();
                if plast.valid() {
                    focus_state().full_window_focus(
                        plast,
                        FOCUS_REASON_TOGGLE_SPECIAL_WORKSPACE,
                        Sp::null(),
                        false,
                    );
                } else {
                    G_INPUT_MANAGER.pin().refocus(None);
                }
            }

            fullscreen_fade(&self.active_workspace.get());

            monitor_rule_mgr().pin().ensure_vrr(Some(&me.lock()));

            global_window_controller().update_suspended_states();

            bus()
                .events
                .workspace
                .special_active
                .emit((Sp::null(), me.lock()));

            return;
        }

        let active_special = self.active_special_workspace.get();
        if active_special.valid() {
            active_special.set_visible(false);
            workspace_animation::start_animation(
                &active_special,
                AnimationType::Out,
                false,
                false,
                p_workspace.animation_style.get(),
            );
        }

        let mut was_active = false;
        //close if open elsewhere
        let pmonitor = p_workspace.monitor.get().lock();

        if pmonitor.valid() && pmonitor.active_special_workspace.get() == p_workspace {
            pmonitor.set_special_workspace_visual_state(false);
            pmonitor.active_special_workspace.reset();
            G_LAYOUT_MANAGER.pin().recalculate_monitor(
                pmonitor.clone(),
                RecalculateMonitorReason::ToggleSpecialWorkspace,
            );
            renderer_damage_monitor(&pmonitor);
            if no_focus
                && (focus_state().monitor() == pmonitor
                    && !focused_window_pinned_on(&pmonitor.downgrade()))
            {
                // leave focus behind
                let plast = pmonitor.active_workspace.get().get_last_focused_window();
                if plast.valid() {
                    focus_state().full_window_focus(
                        plast,
                        FOCUS_REASON_TOGGLE_SPECIAL_WORKSPACE,
                        Sp::null(),
                        false,
                    );
                } else {
                    G_INPUT_MANAGER.pin().refocus(None);
                }
            }
            post_ipc_event("activespecial", format!(",{}", pmonitor.name.get()));
            post_ipc_event("activespecialv2", format!(",,{}", pmonitor.name.get()));

            // Reset layer surfaces state on the old monitor when special workspace is stolen
            reset_layers_above_fullscreen(&pmonitor.downgrade());

            let pactiveworkspace = pmonitor.active_workspace.get();
            fullscreen_fade(&pactiveworkspace);

            was_active = true;
        }

        // open special
        p_workspace.monitor.set(me.clone());
        self.active_special_workspace.set(p_workspace.clone());
        p_workspace.set_visible(true);

        // Reset layer surface state when opening special workspace
        reset_layers_above_fullscreen(&me);

        if poldspecial.valid() {
            poldspecial.events.active_changed.emit(());
        }

        if pmonitor.downgrade() != me {
            p_workspace.events.monitor_changed.emit(());
        }

        if !was_active {
            p_workspace.events.active_changed.emit(());
        }

        if !was_active {
            workspace_animation::start_animation(
                &p_workspace,
                AnimationType::In,
                true,
                false,
                p_workspace.animation_style.get(),
            );
        }

        for w in window_state().windows() {
            if w.workspace.get() == p_workspace {
                w.monitor.set(me.clone());
                w.update_surface_scale_transform_details(false);
                w.presentation().set_animations_to_move();

                let middle = w.middle();
                let position = self.position.get();
                let size = self.size.get();
                if w.is_floating()
                    && vec_not_in_rect(
                        middle,
                        position.x,
                        position.y,
                        position.x + size.x,
                        position.y + size.y,
                    )
                    && !w.backend().traits().override_redirect
                {
                    // if it's floating and the middle isn't on the current mon, move it to the center
                    let pmonfrommiddle = monitor_state_tracker().query().vec(middle).run();
                    let mut pos = w.position(GeometricValueType::Goal);
                    let from_position = pmonfrommiddle.position.get();
                    let from_size = pmonfrommiddle.size.get();
                    if vec_not_in_rect(
                        middle,
                        from_position.x,
                        from_position.y,
                        from_position.x + from_size.x,
                        from_position.y + from_size.y,
                    ) {
                        // not on any monitor, center
                        pos = self.middle() - w.size(GeometricValueType::Goal) / 2.0;
                    } else {
                        pos = pos - from_position + position;
                    }

                    let target = w.layout_target();
                    target.set_position_global_box(
                        CBox::from_pos_size(pos, target.position().size()),
                        TARGET_UPDATE_NONE,
                    );
                }
            }
        }

        G_LAYOUT_MANAGER
            .pin()
            .recalculate_monitor(me.lock(), RecalculateMonitorReason::ToggleSpecialWorkspace);

        if !no_focus
            || (focus_state().monitor().downgrade() == me && !focused_window_pinned_on(&me))
        {
            // focus the workspace we just moved
            let plast = p_workspace.get_last_focused_window();
            if plast.valid() {
                focus_state().full_window_focus(
                    plast,
                    FOCUS_REASON_TOGGLE_SPECIAL_WORKSPACE,
                    Sp::null(),
                    false,
                );
            } else {
                G_INPUT_MANAGER.pin().refocus(None);
            }
        }

        post_ipc_event(
            "activespecial",
            format!("{},{}", p_workspace.addressable_name(), self.name.get()),
        );
        post_ipc_event(
            "activespecialv2",
            format!(
                "{},{},{}",
                p_workspace.addressable_name(),
                p_workspace.display_name(),
                self.name.get()
            ),
        );

        renderer_damage_monitor(&me.lock());

        fullscreen_fade(&p_workspace);

        monitor_rule_mgr().pin().ensure_vrr(Some(&me.lock()));

        global_window_controller().update_suspended_states();

        bus()
            .events
            .workspace
            .special_active
            .emit((p_workspace, me.lock()));
    }

    /// Returns the current workspace.
    pub fn get_current_workspace(&self) -> WorkspaceSp {
        let monitor = self.self_.get().lock();
        if !monitor.valid() {
            return Sp::null();
        }

        // Check special workspace first as it renders on top of regular workspaces
        let special = monitor.active_special_workspace.get();
        if special.valid() {
            return special;
        }

        monitor.active_workspace.get()
    }

    /// Moves the to.
    pub fn move_to(&self, pos: Vector2D) {
        if self.position.get() == pos {
            return;
        }

        let old_position = self.position.get();

        self.position.set(pos);

        if old_position == Vector2D::new(-1.0, -1.0) {
            return;
        }

        let delta = pos - old_position;

        for w in window_state().windows() {
            if !valid_mapped(&w) || !w.is_floating() || w.monitor.get() != self.self_.get() {
                continue;
            }

            let target = w.layout_target();
            let mut box_ = target.position();
            box_.translate(&delta);
            target.set_position_global_box(box_, TARGET_UPDATE_NONE);
        }
    }

    /// `middle()`.
    pub fn middle(&self) -> Vector2D {
        self.position.get() + self.size.get() / 2.0
    }

    /// Returns the transform matrix.
    pub fn get_transform_matrix(&self) -> Mat3x3 {
        self.proj_matrix.get()
    }

    /// Returns the scale matrix.
    pub fn get_scale_matrix(&self) -> Mat3x3 {
        self.proj_output_matrix.get()
    }

    /// Updates the matrix.
    fn update_matrix(&self) {
        let mut proj = Mat3x3::identity();
        if self.transform.get() != wayland::WlOutputTransform::NORMAL {
            proj.translate(&(self.pixel_size.get() / 2.0))
                .transform(transform_from_wl(self.transform.get()))
                .translate(&(-self.transformed_size.get() / 2.0));
        }
        self.proj_matrix.set(proj);

        self.proj_output_matrix.set(Mat3x3::output_projection(
            &self.pixel_size.get(),
            Transform::Normal,
        ));
    }

    pub fn logical_box(&self) -> CBox {
        CBox::from_pos_size(self.position.get(), self.size.get())
    }

    pub fn logical_box_minus_reserved(&self) -> CBox {
        self.reserved_area.borrow().apply(&self.logical_box())
    }

    /// Schedules the done.
    pub fn schedule_done(&self) {
        if self.done_scheduled.get() {
            return;
        }

        self.done_scheduled.set(true);

        let m = self.self_.get();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let Some(m) = m.try_pin() else {
                // if M is gone, we got destroyed, doesn't matter.
                return;
            };

            let name = m.name.get();
            let Some(output) = proto_outputs(|o| o.get(&name).cloned()) else {
                return;
            };

            output.send_done();
            m.done_scheduled.set(false);
        });
    }

    /// Sets the ctm.
    pub fn set_ctm(&self, ctm: &Mat3x3) {
        self.ctm.set(*ctm);
        self.ctm_updated.set(true);
        self.schedule_frame_reason(ScheduleFrameReason::NeedsFrame);
    }

    /// Returns whether it is solitary blocked.
    pub fn is_solitary_blocked(&self, full: bool) -> u32 {
        let mut reasons: u32 = 0;

        let pworkspace = self.active_workspace.get();
        if !pworkspace.valid() {
            reasons |= Self::SC_WORKSPACE;
            return reasons;
        }

        let me = self.self_.get();

        // Monitor considers only FSMODE_FULLSCREEN as FS
        // A fullscreen window hidden under the desktop or in the background gets no direct scanout and no tearing (docs/HOME.md section 2.2).
        if fullscreen_controller()
            .get_fullscreen_modes_monitor(&me.lock(), true)
            .internal
            != FullscreenMode::Fullscreen
            || crate::home::hidden_state::window_out_of_reach(
                &fullscreen_controller().get_fullscreen_window_monitor(&me.lock(), true),
            )
        {
            reasons |= Self::SC_WINDOWED;
            if !full {
                return reasons;
            }
        }

        if self.active_special_workspace.get().valid() {
            reasons |= Self::SC_SPECIAL;
            if !full {
                return reasons;
            }
        }

        if notification_overlay().pin().has_any() {
            reasons |= Self::SC_NOTIFICATION;
            if !full {
                return reasons;
            }
        }

        if error_overlay::overlay()
            .try_pin()
            .is_some_and(|o| o.active())
            && focus_state().monitor().downgrade() == me
        {
            reasons |= Self::SC_ERRORBAR;
            if !full {
                return reasons;
            }
        }

        if G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked())
        {
            reasons |= Self::SC_LOCK;
            if !full {
                return reasons;
            }
        }

        if PROTO_DATA.try_pin().is_some_and(|d| d.dnd_active()) {
            reasons |= Self::SC_DND;
            if !full {
                return reasons;
            }
        }

        if pworkspace.alpha.pin().value() != 1.0 {
            reasons |= Self::SC_ALPHA;
            if !full {
                return reasons;
            }
        }

        if pworkspace.render_offset.pin().value() != Vector2D::default() {
            reasons |= Self::SC_OFFSET;
            if !full {
                return reasons;
            }
        }

        let pcandidate = fullscreen_controller().get_fullscreen_window_monitor(&me.lock(), true);

        if !pcandidate.valid() {
            reasons |= Self::SC_CANDIDATE;
            return reasons;
        }

        if !pcandidate.presentation().opaque() {
            reasons |= Self::SC_OPAQUE;
            if !full {
                return reasons;
            }
        }

        if pcandidate.size(GeometricValueType::Current) != self.size.get()
            || pcandidate.position(GeometricValueType::Current) != self.position.get()
            || pcandidate
                .geometric
                .position_animation()
                .pin()
                .is_being_animated()
            || pcandidate
                .geometric
                .size_animation()
                .pin()
                .is_being_animated()
        {
            reasons |= Self::SC_TRANSFORM;
            if !full {
                return reasons;
            }
        }

        // ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY
        for overlayls in self.layer_surface_layers[3].snapshot() {
            let Some(overlayls) = overlayls.try_pin() else {
                continue;
            };
            if overlayls
                .alpha()
                .get(crate::desktop::view::layer_surface::LayerAlpha::Fade as u8)
                .pin()
                .goal()
                != 0.0
            {
                reasons |= Self::SC_OVERLAYS;
                if !full {
                    return reasons;
                }
            }
        }

        for fadeout in fading_out_state().fadeouts() {
            if !fadeout.valid()
                || fadeout.monitor() != me
                || fadeout.plane() < FadeoutPlane::WindowOverFullscreen
            {
                continue;
            }

            reasons |= Self::SC_FADEOUT;
            if !full {
                return reasons;
            }
        }

        for w in window_state().windows() {
            if w == pcandidate || !w.mapped() || !w.accepts_input() || !w.alpha_non_zero() {
                continue;
            }

            if w.workspace.get() == pcandidate.workspace.get()
                && w.is_floating()
                && w.is_allowed_over_fullscreen()
                && w.presentation().visible_on_monitor(&me.lock())
            {
                reasons |= Self::SC_FLOAT;
                if !full {
                    return reasons;
                }
            }
        }

        for ws in workspace_state().workspaces() {
            let Some(ws) = ws.try_pin() else { continue };
            if ws.alpha.pin().value() <= 0.0
                || ws.type_() != WorkspaceType::Special
                || ws.monitor.get() != me
            {
                continue;
            }

            reasons |= Self::SC_WORKSPACES;
            if !full {
                return reasons;
            }
        }

        // check if it did not open any subsurfaces or shit
        if !pcandidate.get_solitary_resource().valid() {
            reasons |= Self::SC_SURFACES;
        }

        reasons
    }

    pub fn recheck_solitary(&self) {
        self.solitary_client.reset(); // reset it, if we find one it will be set.

        let pworkspace = self.active_workspace.get();
        if !pworkspace.valid() {
            return;
        }

        if self.is_solitary_blocked(false) != 0 {
            return;
        }

        self.solitary_client.set(
            fullscreen_controller()
                .get_fullscreen_window_monitor(&self.self_.get().lock(), true)
                .downgrade(),
        );
    }

    /// Returns whether it is tearing blocked.
    pub fn is_tearing_blocked(&self, full: bool) -> u8 {
        let mut reasons: u8 = 0;

        let ptearingenabled = ConfigValue::<Integer>::new("general:allow_tearing");

        if !self.tearing_state.borrow().next_render_torn {
            reasons |= Self::TC_NOT_TORN;
            if !full {
                return reasons;
            }
        }

        if ptearingenabled.get() == 0 {
            reasons |= Self::TC_USER;
            if !full {
                log!(
                    Warn,
                    "Tearing commit requested but the master switch general:allow_tearing is off, ignoring"
                );
                return reasons;
            }
        }

        let pointer_here = self.self_.get()
            == monitor_state_tracker()
                .query()
                .vec(pointer_manager::mgr().pin().untransformed_position())
                .run()
                .downgrade();
        if MonitorZoomController::zoom_factor(
            self.cursor_zoom.pin().value(),
            self.zoom_anim_progress.pin().value(),
            pointer_here,
        ) != 1.0
        {
            reasons |= Self::TC_ZOOM;
            if !full {
                log!(
                    Warn,
                    "Tearing commit requested but scale factor is not 1, ignoring"
                );
                return reasons;
            }
        }

        if !self.tearing_state.borrow().can_tear {
            reasons |= Self::TC_SUPPORT;
            if !full {
                log!(
                    Warn,
                    "Tearing commit requested but monitor doesn't support it, ignoring"
                );
                return reasons;
            }
        }

        // TODO: remove this when kernel allows tearing + hw cursor updated
        if pointer_manager::mgr()
            .pin()
            .has_visible_hw_cursor(self.self_.get().lock())
        {
            reasons |= Self::TC_HW_CURSOR;
        }

        if self.solitary_client.get().expired() {
            reasons |= Self::TC_CANDIDATE;
            return reasons;
        }

        if !self.solitary_client.get().pin().can_be_torn() {
            reasons |= Self::TC_WINDOW;
        }

        reasons
    }

    /// Updates the surface scale transform details.
    pub fn update_surface_scale_transform_details(&self) {
        for w in window_state().windows() {
            if w.monitor.get() == self.self_.get() {
                w.update_surface_scale_transform_details(false);
            }
        }

        for lsl in &self.layer_surface_layers {
            for ls in lsl.snapshot() {
                ls.pin().update_surface_scale_transform_details();
            }
        }
    }

    /// Updates the tearing.
    pub fn update_tearing(&self) -> bool {
        let actively_tearing = self.is_tearing_blocked(false) == 0;
        let mut state = self.tearing_state.borrow_mut(); // leaf
        state.actively_tearing = actively_tearing;
        state.next_render_torn = false;
        state.actively_tearing
    }

    /// Returns whether it is ds blocked.
    pub fn is_ds_blocked(&self, full: bool) -> u16 {
        let mut reasons: u16 = 0;
        let pdirectscanout = ConfigValue::<Integer>::new("render:direct_scanout");
        let pnonshader = ConfigValue::<Integer>::new("render:non_shader_cm");
        let pworkspace = self.active_workspace.get();
        let me = self.self_.get();

        // Fast reject for the hot render path; full=true callers still collect
        // the remaining blockers for hyperctl/debug output below.
        if !self.can_attempt_direct_scanout_fast() {
            reasons |= Self::DS_BLOCK_CANDIDATE;
            if !full {
                return reasons;
            }
        }

        if pdirectscanout.get() == 0 {
            reasons |= Self::DS_BLOCK_USER;
            if !full {
                return reasons;
            }
        }

        if pdirectscanout.get() == 2 {
            let fswindow = fullscreen_controller().get_fullscreen_window_monitor(&me.lock(), true);

            if !pworkspace.valid()
                || !fswindow.valid()
                || fullscreen_controller()
                    .get_fullscreen_modes(&fswindow)
                    .internal
                    != FullscreenMode::Fullscreen
            {
                reasons |= Self::DS_BLOCK_WINDOWED;
                if !full {
                    return reasons;
                }
            } else if fswindow.get_content_type() != ContentType::Game {
                reasons |= Self::DS_BLOCK_CONTENT;
                if !full {
                    return reasons;
                }
            }
        }

        if !self.mirrors.is_empty() || self.is_mirror() {
            reasons |= Self::DS_BLOCK_MIRROR;
            if !full {
                return reasons;
            }
        }

        if crate::managers::screenshare::screenshare_manager::mgr()
            .try_pin()
            .is_some_and(|m| m.is_output_ds_blocked(&me.lock()))
        {
            reasons |= Self::DS_BLOCK_RECORD;
            if !full {
                return reasons;
            }
        }

        if pointer_manager::mgr().pin().software_locked_for(me.lock()) {
            reasons |= Self::DS_BLOCK_SW;
            if !full {
                return reasons;
            }
        }

        let pcandidate = self.solitary_client.get().lock();
        if !pcandidate.valid() {
            reasons |= Self::DS_BLOCK_CANDIDATE;
            return reasons;
        }

        if pcandidate.effects().blocks_direct_scanout() {
            reasons |= Self::DS_BLOCK_TRANSFORM;
            if !full {
                return reasons;
            }
        }

        let psurface = pcandidate.get_solitary_resource();
        if !psurface.valid() {
            reasons |= Self::DS_BLOCK_SURFACE;
            return reasons;
        }
        let (texture, buffer, buffer_size, transform) = psurface.current.with(|c| {
            (
                c.texture.clone(),
                c.buffer.buffer.clone(),
                c.buffer_size,
                c.transform,
            )
        });
        if !texture.valid() || !buffer.valid() {
            reasons |= Self::DS_BLOCK_SURFACE;
            return reasons;
        }

        if buffer_size != self.pixel_size.get() || transform != self.transform.get() {
            reasons |= Self::DS_BLOCK_TRANSFORM;
            if !full {
                return reasons;
            }
        }

        // we can't scanout shm buffers.
        let params = buffer.dmabuf();
        if !params.success || !texture.is_dma()
        /* dmabuf */
        {
            reasons |= Self::DS_BLOCK_DMA;
            if !full {
                return reasons;
            }
        }

        let surface_is_hdr = surface_cm_is_hdr(&psurface);
        let surface_is_sc_rgb = surface_is_hdr && surface_cm_is_windows_sc_rgb(&psurface);

        if surface_is_sc_rgb {
            reasons |= Self::DS_BLOCK_CM; // block scRGB
        } else if surface_is_hdr && {
            let surface = surface_cm_image_description(&psurface);
            surface.transfer_function != TransferFunction::St2084Pq
                || hdr_surface_needs_cm(&surface, &self.image_description.get())
        } {
            // HyperWM: block HDR surfaces that need colour management on this
            // output, whatever render:non_shader_cm says: HLG (it has no
            // infoframe, so the panel would decode its signal as SDR) and PQ
            // in another transfer function or other primaries than the
            // output's (scanned out, its pixels would skip the conversion;
            // docs/PICTURE.md)
            reasons |= Self::DS_BLOCK_CM;
        } else if pnonshader.get() != NoShader::Ignore as Integer {
            if !surface_is_hdr && self.needs_cm() && !self.can_no_shader_cm(true) {
                reasons |= Self::DS_BLOCK_CM; // block SDR that needs CM while non-shader CM isn't available
            } else if surface_is_hdr && !self.in_hdr() {
                reasons |= Self::DS_BLOCK_CM; // block HDR while monitor isn't in HDR mode
            }
        }

        reasons
    }

    pub fn attempt_direct_scanout(&self) -> bool {
        let psame = ConfigValue::<Integer>::new("debug:ds_handle_same_buffer");
        let psamefifo = ConfigValue::<Integer>::new("debug:ds_handle_same_buffer_fifo");

        let blocked_reason = self.is_ds_blocked(false);
        if blocked_reason != 0 {
            return false;
        }

        let me = self.self_.get();
        let output = self.output.get();
        let state = output.output_base().state.clone();

        let pcandidate = self.solitary_client.get().lock();
        let psurface = pcandidate.get_solitary_resource();
        let pbuffer = psurface.current.with(|c| c.buffer.buffer.clone());

        // #TODO this entire bit needs figuring out, vrr goes down the drain without it
        if pbuffer == state.state().buffer && psame.get() != 0 {
            psurface.present_feedback(&steady_now(), me.lock(), false);
            if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
                presentation.tag_queued(
                    me.lock(),
                    0,
                    self.tearing_state.borrow().actively_tearing,
                    self.vrr_active.get(),
                );
            }

            if self.scanout_needs_cursor_update.get() {
                if !self.bound_state().test() {
                    log!(
                        Trace,
                        "attempt_direct_scanout: failed basic test on cursor update"
                    );
                    return false;
                }

                if !output.commit() {
                    log!(
                        Trace,
                        "attempt_direct_scanout: failed to commit cursor update"
                    );
                    self.last_scanout.reset();
                    return false;
                }

                self.scanout_needs_cursor_update.set(false);
            }

            //#TODO this entire bit is bootleg deluxe, above bit is to not make vrr go down the drain, returning early here means fifo gets forever locked.
            if psurface.fifo.get().valid()
                && !self.tearing_state.borrow().actively_tearing
                && psamefifo.get() != 0
            {
                psurface.state_queue.unlock_first(LockReason::FIFO);
            }

            return true;
        }

        let params = pbuffer.dmabuf();

        log!(
            Trace,
            "attempt_direct_scanout: surface {:x} passed, will attempt, buffer {:x} fmt: {} -> {} (mod {})",
            psurface.addr(),
            pbuffer.addr(),
            self.drm_format.get(),
            params.format,
            params.modifier
        );

        // FIXME: make sure the buffer actually follows the available scanout dmabuf formats
        // and comes from the appropriate device. This may implode on multi-gpu!!

        // entering into scanout, so save monitor format
        if self.last_scanout.get().expired() {
            self.prev_drm_format.set(self.drm_format.get());
        }

        let previous_format = self.drm_format.get();
        let previous_buffer = state.state().buffer;
        let previous_presentation_mode = state.state().presentation_mode;
        // Rollback: restores the format, the buffer and the
        // presentation mode unless the scanout was committed; called at each
        // return before the commit.
        let rollback_state = || {
            self.drm_format.set(previous_format);
            state.set_format(previous_format);
            state.set_buffer(previous_buffer.clone());
            state.set_presentation_mode(previous_presentation_mode);
            state.reset_explicit_fences();
        };

        let needs_test = !self.last_scanout.get().valid() || self.drm_format.get() != params.format; // do not retest while it's active
        if self.drm_format.get() != params.format {
            state.set_format(params.format);
            self.drm_format.set(params.format);
        }

        let backend_buffer: Sp<dyn hyperwm_backend::buffer::buffer::IBuffer> =
            dynamic_pointer_cast::<dyn hyperwm_backend::buffer::buffer::IBuffer, _>(&pbuffer);
        state.set_buffer(backend_buffer);
        log!(Trace, "attempt_direct_scanout: setting presentation mode");
        state.set_presentation_mode(if self.tearing_state.borrow().actively_tearing {
            OutputPresentationMode::Immediate
        } else {
            OutputPresentationMode::Vsync
        });

        if needs_test && !self.bound_state().test() {
            log!(Trace, "attempt_direct_scanout: failed basic test");
            rollback_state();
            return false;
        }

        psurface.present_feedback(&steady_now(), me.lock(), false);

        let damage_transaction = self.damage.begin_transaction();
        let mut scanout_damage = damage_transaction.get_buffer_damage(1);
        // the ring is in transformed space, the fb we hand to KMS is in pixel space
        let transformed_size = self.transformed_size.get();
        scanout_damage.transform(
            transform_from_wl(invert_transform_wl(self.transform.get())),
            transformed_size.x,
            transformed_size.y,
        );
        // expand to not miss pixels from rounding, being a bit over is safe, going below is stale pixels.
        scanout_damage
            .expand(1.0)
            .intersect(&Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                self.pixel_size.get(),
            )));
        state.add_damage(&scanout_damage);

        // multigpu needs a fence to trigger fence syncing blits and also committing with the recreated dgpu fence
        let explicit_sync = G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.explicit_sync_supported());
        if explicit_sync && self.is_multi_gpu() {
            let sync = G_RENDERER
                .try_pin()
                .map(|renderer| renderer.create_sync_fd_manager())
                .unwrap_or_else(Up::null);

            if sync.valid() && sync.is_valid() {
                self.in_fence.set(sync.take_fd());
                state.set_explicit_in_fence(self.in_fence.with(|f| f.get()));
            } else {
                self.in_fence.set(FileDescriptor::default());
                state.reset_explicit_fences(); // good luck.
            }
        } else {
            state.reset_explicit_fences();
        }

        // no need to do explicit sync here as surface current can only ever be ready to read

        let frame = Frame {
            kind: FrameKind::DirectScanout,
            damage: Some(damage_transaction),
            scanout_candidate: pcandidate.downgrade(),
            rollback_swapchain: false,
            tearing: self.tearing_state.borrow().actively_tearing,
            vrr: self.vrr_active.get(),
            previous_format: Some(previous_format),
            ..Frame::default()
        };

        let result = self.commit_coordinator().submit(frame);
        if result == SubmitResult::Failed {
            log!(Trace, "attempt_direct_scanout: failed to scanout surface");
            self.last_scanout.reset();
            rollback_state();
            return false;
        }

        // The scanout is committed: the rollback does nothing from here on.

        self.scanout_needs_cursor_update.set(false);

        if !pbuffer.buffer_base().locked_by_backend.get()
            || pbuffer
                .compositor_buffer_base()
                .compositor_events
                .borrow()
                .backend_release
                .valid()
        {
            return true;
        }

        // lock buffer while DRM/KMS is using it, then release it when page flip happens since DRM/KMS should be done by then
        // btw the buffer's sync releaser will take care of signaling the release point, so we don't do that here
        pbuffer.lock();
        let wb = pbuffer.downgrade();
        pbuffer.on_backend_release(Box::new(move || {
            if let Some(wb) = wb.try_pin() {
                wb.unlock();
            }
        }));

        true
    }

    /// Handles the ds leave.
    pub fn handle_ds_leave(&self) {
        log!(Debug, "Left a direct scanout.");
        self.last_scanout.reset();
        self.previous_fs_window.reset(); // recalc fs settings
        self.direct_scanout_is_active.set(false);

        // reset DRM format, but only if needed since it might modeset
        let state = self.output.get().output_base().state.clone();
        if state.state().drm_format != self.prev_drm_format.get() {
            state.set_format(self.prev_drm_format.get());
        }

        self.drm_format.set(self.prev_drm_format.get());
        self.blur_fb_dirty.set(true);
        self.damage.damage_entire();
    }

    /// Returns whether it can attempt direct scanout fast.
    pub fn can_attempt_direct_scanout_fast(&self) -> bool {
        !self.solitary_client.get().expired()
            || !self.last_scanout.get().expired()
            || self.direct_scanout_is_active.get()
    }

    /// Returns whether it is multi gpu.
    pub fn is_multi_gpu(&self) -> bool {
        let output = self.output.get();
        let Some(compositor) = G_COMPOSITOR.try_pin() else {
            return false;
        };
        if !output.valid() {
            return false;
        }

        let backend = output.get_backend();
        let preferredallocator = if backend.valid() {
            backend.preferred_allocator()
        } else {
            Sp::null()
        };
        let allocator_fd = if preferredallocator.valid() {
            preferredallocator.drm_fd()
        } else {
            -1
        };
        let compositor_fd = compositor.drm.borrow().fd;

        if allocator_fd < 0 || compositor_fd < 0 {
            self.cached_allocator_drm_dev.set(None);
            self.cached_compositor_drm_dev.set(None);
            self.cached_allocator_drm_fd.set(allocator_fd);
            self.cached_compositor_drm_fd.set(compositor_fd);
            self.cached_same_gpu.set(Some(true));
            return false;
        }

        let allocator_dev = drm_helpers::dev_id_from_fd(allocator_fd);
        let compositor_dev = drm_helpers::dev_id_from_fd(compositor_fd);

        // The backend can reopen DRM nodes for refcounting, so raw fd numbers are not a stable cache key.
        let use_device_id_cache = allocator_dev.is_some() && compositor_dev.is_some();
        let cache_stale = self.cached_same_gpu.get().is_none()
            || if use_device_id_cache {
                self.cached_allocator_drm_dev.get() != allocator_dev
                    || self.cached_compositor_drm_dev.get() != compositor_dev
            } else {
                self.cached_allocator_drm_fd.get() != allocator_fd
                    || self.cached_compositor_drm_fd.get() != compositor_fd
            };

        if cache_stale {
            self.cached_allocator_drm_dev.set(allocator_dev);
            self.cached_compositor_drm_dev.set(compositor_dev);
            self.cached_allocator_drm_fd.set(allocator_fd);
            self.cached_compositor_drm_fd.set(compositor_fd);
            self.cached_same_gpu
                .set(Some(drm_helpers::same_gpu(allocator_fd, compositor_fd)));
        }

        !self.cached_same_gpu.get().unwrap_or(true)
    }

    /// Returns whether it should use software cursors.
    pub fn should_use_software_cursors(&self) -> bool {
        let pnohw = ConfigValue::<Integer>::new("cursor:no_hardware_cursors");
        let pinvisible = ConfigValue::<Integer>::new("cursor:invisible");

        if self.tearing_state.borrow().actively_tearing {
            return true;
        }

        if pinvisible.get() != 0 {
            return true;
        }

        match pnohw.get() {
            0 => return false,
            1 => return true,
            2 => {
                let (nvidia, mgpu) = G_RENDERER.try_pin().map_or((false, false), |renderer| {
                    (renderer.is_nvidia(), renderer.is_mgpu())
                });
                return nvidia
                    && (mgpu || monitor_layout_controller().is_vrr_active_on_any_monitor());
            }
            _ => {}
        }

        true
    }

    /// Sets the dpms.
    pub fn set_dpms(&self, on: bool) {
        // Don't trigger animation if the target state is the same
        if self.dpms_status.get() == on {
            return;
        }

        self.dpms_status.set(on);
        self.events.dpms_changed.emit(());
        // The kiosk outputs turn off and on with the desktop's (docs/KIOSK.md section 5)
        if !crate::kiosk::kiosk_manager::is_kiosk_output(&self.self_.get().lock()) {
            crate::kiosk::kiosk_manager::follow_desktop_power();
        }

        let opacity = self.dpms_black_opacity.pin();
        if on {
            // enable the monitor. Wait for the frame to be presented, then begin animation
            opacity.set_callback_on_end(Rc::new(|_| {}), true);
            opacity.set_value_and_warp(1.0);
            self.pending_dpms_animation.set(true);
            self.pending_dpms_animation_counter.set(0);
            drop(opacity);
            self.commit_dpms_state(true);
        } else {
            // disable the monitor. Begin the animation, then do dpms on its end.
            opacity.set_callback_on_end(Rc::new(|_| {}), true);
            opacity.set_value_and_warp(0.0);
            opacity.assign(1.0);
            let self_ = self.self_.get();
            opacity.set_callback_on_end(
                Rc::new(move |_| {
                    let Some(this) = self_.try_pin() else {
                        return;
                    };

                    // commit DPMS to disable the monitor, it's fully black now
                    this.commit_dpms_state(false);
                }),
                true,
            );
        }
    }

    /// Commits the dpms state.
    fn commit_dpms_state(&self, state: bool) {
        // A monitor without an output (tests of other units) has nothing to commit.
        let output = self.output.get();
        if !output.valid() {
            return;
        }

        output.output_base().state.reset_explicit_fences();
        output.output_base().state.set_enabled(state);

        if !self.bound_state().commit() {
            log!(
                Err,
                "Couldn't commit output {} for DPMS = {}, will retry.",
                self.name.get(),
                state
            );

            // retry in 2 frames. This could happen when the DRM backend rejects our commit
            // because disable + enable were sent almost instantly

            let self_ = self.self_.get();
            let timer = make_shared(EventLoopTimer::new(
                Some(Duration::from_millis(
                    (2000 / self.refresh_rate.get() as i32) as u64,
                )),
                Rc::new(move |_| {
                    let Some(this) = self_.try_pin() else {
                        return;
                    };

                    let output = this.output.get();
                    output.output_base().state.reset_explicit_fences();
                    output
                        .output_base()
                        .state
                        .set_enabled(this.dpms_status.get());

                    if !this.bound_state().commit() {
                        log!(
                            Err,
                            "Couldn't retry committing output {} for DPMS = {}",
                            this.name.get(),
                            this.dpms_status.get()
                        );
                        return;
                    }

                    this.dpms_retry_timer.reset();
                }),
            ));
            self.dpms_retry_timer.set(timer.clone());
            G_EVENT_LOOP_MANAGER.pin().add_timer(timer);

            return;
        }

        if state {
            renderer_damage_monitor(&self.self_.get().lock());
        }
    }

    pub fn debug_last_presentation(&self, message: &str) {
        let millis = self.last_presentation_timer.get().get_millis();
        log!(
            Trace,
            "{} (last presentation {} - {} fps)",
            message,
            millis,
            if millis > 0.0 { 1000.0 / millis } else { 0.0 }
        );
    }

    /// Handles the cursor moved on monitor event.
    pub fn on_cursor_moved_on_monitor(&self) {
        let should_render_cursor = G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.should_render_cursor());
        if !self.tearing_state.borrow().actively_tearing
            || !self.solitary_client.get().valid()
            || !should_render_cursor
        {
            return;
        }

        // submit a frame immediately. This will only update the cursor pos.
        // Set the buffer from the output state, add empty damage, set the
        // immediate presentation mode and commit; log an error if that fails.

        // FIXME: try to do the above. We currently can't just render because drm is a fucking bitch
        // and throws a "nO pRoP cAn Be ChAnGeD dUrInG AsYnC fLiP" on crtc_x
        // this will throw too but fix it if we use sw cursors

        self.tearing_state.borrow_mut().frame_scheduled_while_busy = true;
    }

    /// The output's parsed EDID (a monitor without an output has an empty one).
    fn parsed_edid(&self) -> hyperwm_backend::output::output::ParsedEdid {
        let output = self.output.get();
        if output.valid() {
            output.output_base().parsed_edid.get()
        } else {
            Default::default()
        }
    }

    fn output_chromaticity_coords(
        &self,
    ) -> Option<hyperwm_backend::output::output::ChromaticityCoords> {
        self.parsed_edid().chromaticity_coords
    }

    pub fn supports_wide_color(&self) -> bool {
        match self.supports_wide_color_.get() {
            -1 => false,
            1 => true,
            _ => self.parsed_edid().supports_bt2020,
        }
    }

    pub fn supports_hdr(&self) -> bool {
        if !self.supports_wide_color() {
            return false;
        }

        match self.supports_hdr_.get() {
            -1 => false,
            1 => true,
            _ => self
                .parsed_edid()
                .hdr_metadata
                .is_some_and(|m| m.supports_pq),
        }
    }

    pub fn min_luminance(&self, default_value: f32) -> f32 {
        if self.min_luminance_.get() >= 0.0 {
            self.min_luminance_.get()
        } else {
            self.parsed_edid()
                .hdr_metadata
                .map_or(default_value, |m| m.desired_content_min_luminance)
        }
    }

    pub fn max_luminance(&self, default_value: i32) -> i32 {
        if self.max_luminance_.get() >= 0 {
            self.max_luminance_.get()
        } else {
            self.parsed_edid()
                .hdr_metadata
                .map_or(default_value, |m| m.desired_content_max_luminance as i32)
        }
    }

    pub fn max_avg_luminance(&self, default_value: i32) -> i32 {
        if self.max_avg_luminance_.get() >= 0 {
            self.max_avg_luminance_.get()
        } else {
            self.parsed_edid().hdr_metadata.map_or(default_value, |m| {
                m.desired_max_frame_average_luminance as i32
            })
        }
    }

    pub fn max_fall(&self) -> f32 {
        if self.max_avg_luminance_.get() >= 0 {
            self.max_avg_luminance_.get() as f32
        } else {
            self.parsed_edid()
                .hdr_metadata
                .map_or(0.0, |m| m.desired_max_frame_average_luminance)
        }
    }

    pub fn max_cll(&self) -> f32 {
        if self.max_luminance_.get() >= 0 {
            self.max_luminance_.get() as f32
        } else {
            self.parsed_edid()
                .hdr_metadata
                .map_or(0.0, |m| m.desired_content_max_luminance)
        }
    }

    /// Returns whether it wants wide color.
    pub fn wants_wide_color(&self) -> bool {
        self.supports_wide_color()
            && (self.wants_hdr()
                || self.image_description.get().pin().value().primaries_named == Primaries::Bt2020)
    }

    /// Returns whether it wants hdr.
    pub fn wants_hdr(&self) -> bool {
        self.supports_hdr() && self.in_hdr()
    }

    pub fn in_hdr(&self) -> bool {
        // A monitor without an output (tests of other units) is never in HDR.
        let output = self.output.get();
        output.valid()
            && output
                .output_base()
                .state
                .state()
                .hdr_metadata
                .hdmi_metadata_type1
                .eotf
                == 2
    }

    /// Returns the fs image description.
    pub fn get_fs_image_description(&self) -> Option<PImageDescription> {
        let fs_window =
            fullscreen_controller().get_fullscreen_window_monitor(&self.self_.get().lock(), true);

        if !fs_window.valid() {
            return None;
        }

        let root_surf = fs_window.wl_surface().resource();
        let surf = root_surf.find_with_cm();
        Some(if surf.valid() {
            ImageDescription::from_data(&surface_cm_image_description(&surf))
        } else {
            get_default_image_description()
        })
    }

    /// the HDR description auto HDR would switch to, offered to the
    /// fullscreen surface so it can trigger the switch.
    pub fn get_auto_hdr_image_description(
        &self,
        surface: Sp<WlSurfaceResource>,
    ) -> Option<PImageDescription> {
        let pautohdr = ConfigValue::<Integer>::new("render:cm_auto_hdr");

        if pautohdr.get() == 0
            || !self.supports_hdr()
            || !self.active_monitor_rule.borrow().icc_file.is_empty()
            || self.cm_type.get() == CmType::Hdr
            || self.cm_type.get() == CmType::HdrEdid
        {
            return None;
        }

        let fs_window =
            fullscreen_controller().get_fullscreen_window_monitor(&self.self_.get().lock(), true);
        if !fs_window.valid()
            || fs_window.wl_surface().resource() != surface
            || fs_window
                .rule_applicator
                .no_auto_hdr()
                .borrow()
                .value_or_default()
        {
            return None;
        }

        Some(self.get_hdr_image_description(if pautohdr.get() == 2 {
            CmType::HdrEdid
        } else {
            CmType::Hdr
        }))
    }

    /// Returns the mastering primaries.
    pub fn get_mastering_primaries(&self) -> PcPrimaries {
        match self.output_chromaticity_coords() {
            Some(coords) => PcPrimaries {
                red: Xy {
                    x: coords.red.x,
                    y: coords.red.y,
                },
                green: Xy {
                    x: coords.green.x,
                    y: coords.green.y,
                },
                blue: Xy {
                    x: coords.blue.x,
                    y: coords.blue.y,
                },
                white: Xy {
                    x: coords.white.x,
                    y: coords.white.y,
                },
            },
            None => PcPrimaries::default(),
        }
    }

    /// Returns the mastering luminances.
    pub fn get_mastering_luminances(&self) -> PcMasteringLuminances {
        let hdr = self.parsed_edid().hdr_metadata;
        PcMasteringLuminances {
            min: if self.min_luminance_.get() >= 0.0 {
                self.min_luminance_.get()
            } else {
                hdr.map_or(0.0, |m| m.desired_content_min_luminance)
            },
            max: if self.max_luminance_.get() >= 0 {
                self.max_luminance_.get() as u32
            } else {
                hdr.map_or(0.0, |m| m.desired_content_max_luminance) as u32
            },
        }
    }

    /// Returns the hdr image description.
    pub fn get_hdr_image_description(&self, cm_type: CmType) -> PImageDescription {
        let mastering_primaries = self.get_mastering_primaries();
        let default_hdr = default_hdr_image_description();
        let default_hdr = default_hdr.pin();
        let default_hdr = default_hdr.value();
        let edid_primaries = cm_type == CmType::HdrEdid;
        let primaries = if edid_primaries && self.output_chromaticity_coords().is_some() {
            mastering_primaries
        } else {
            *get_primaries(Primaries::Bt2020)
        };

        ImageDescription::from_data(&ImageDescriptionData {
            transfer_function: TransferFunction::St2084Pq,
            primaries_name_set: !edid_primaries,
            primaries_named: Primaries::Bt2020,
            primaries,
            mastering_primaries,
            luminances: PcLuminances {
                min: if self.min_luminance(0.0) >= 0.0 {
                    self.min_luminance(0.0)
                } else {
                    default_hdr.get_tf_min_luminance(-1.0)
                },
                max: if self.max_luminance(80) > 0 {
                    self.max_luminance(80) as u32
                } else {
                    default_hdr.get_tf_max_luminance(-1) as u32
                },
                reference: default_hdr.get_tf_ref_luminance(-1) as u32,
            },
            mastering_luminances: self.get_mastering_luminances(),
            max_cll: self.max_cll() as u32,
            max_fall: self.max_fall() as u32,
            ..ImageDescriptionData::default()
        })
    }

    /// Returns the preferred read format.
    pub fn get_preferred_read_format(&self) -> u32 {
        let pforce8bit = ConfigValue::<Integer>::new("misc:screencopy_force_8b");

        // A monitor without an output (tests of other units) has no format.
        let output = self.output.get();
        if !output.valid() {
            return DRM_FORMAT_INVALID;
        }

        let mut mon_fmt = output.output_base().state.state().drm_format;

        if pforce8bit.get() != 0
            && (mon_fmt == DRM_FORMAT_BGRA1010102
                || mon_fmt == DRM_FORMAT_ARGB2101010
                || mon_fmt == DRM_FORMAT_XRGB2101010
                || mon_fmt == DRM_FORMAT_BGRX1010102
                || mon_fmt == DRM_FORMAT_XBGR2101010)
        {
            mon_fmt = DRM_FORMAT_XRGB8888;
        }

        mon_fmt
    }

    /// Returns whether it needs cm.
    pub fn needs_cm(&self) -> bool {
        let src_desc = self.get_fs_image_description();
        src_desc.is_some_and(|d| d != self.image_description.get())
    }

    /// Can do CM without shader
    /// (with `for_ds_mode` check the output image description, else the work
    /// buffer image description). TODO support more drm properties
    pub fn can_no_shader_cm(&self, for_ds_mode: bool) -> bool {
        let pnonshader = ConfigValue::<Integer>::new("render:non_shader_cm");
        if pnonshader.get() == NoShader::Disable as Integer {
            return false;
        }

        let Some(src_desc) = self.get_fs_image_description() else {
            return false;
        };

        let dst_desc = if for_ds_mode {
            self.image_description.get()
        } else {
            self.resources().pin().image_description.get()
        };
        if src_desc == dst_desc {
            return true; // no CM needed
        }

        let src_desc_pin = src_desc.pin();
        let src_desc_value = src_desc_pin.value();

        let output_desc = self.image_description.get();
        if output_desc.pin().value().icc.present {
            return false;
        }

        log!(
            Trace,
            "CM: can no shder compares src={} to output={}",
            src_desc_value,
            output_desc.pin().value()
        );

        let dst_pin = dst_desc.pin();
        let dst_value = dst_pin.value();

        // only primaries differ
        is_compatible_tf(
            src_desc_value.transfer_function,
            dst_value.transfer_function,
        ) && src_desc_value.transfer_function_power == dst_value.transfer_function_power
            && src_desc_value.get_tf_min_luminance(-1.0) == dst_value.get_tf_min_luminance(-1.0)
            && src_desc_value.get_tf_max_luminance(-1) == dst_value.get_tf_max_luminance(-1)
            && (!self.in_hdr() || src_desc_value.luminances == dst_value.luminances)
        // The mastering luminances, maxCLL and maxFALL are not compared: shaders do not use them yet.
    }

    pub fn does_no_shader_cm(&self) -> bool {
        self.no_shader_ctm.get()
    }

    /// Updates the vcgt ramps.
    fn update_vcgt_ramps(&self) {
        let output = self.output.get();
        let gamma_size = output.get_gamma_size();

        if gamma_size <= 10 {
            log!(
                Debug,
                "Monitor::update_vcgt_ramps: skipping, no gamma ramp for output"
            );
            return;
        }

        let description = self.image_description.get();
        let vcgt = description.pin().value().icc.vcgt.clone();
        let Some(vcgt) = vcgt else {
            if self.vcgt_ramps_set.get() {
                output.output_base().state.set_gamma_lut(&[]);
            }

            self.vcgt_ramps_set.set(false);
            return;
        };

        // build table
        let table = resample_interleaved_to_kms(&vcgt, gamma_size);

        output.output_base().state.set_gamma_lut(&table);

        self.vcgt_ramps_set.set(true);
    }

    pub fn gamma_ramps_in_use(&self) -> bool {
        self.vcgt_ramps_set.get()
    }

    /// Returns whether it needs a copy fb.
    pub fn needs_a_copy_fb(&self) -> bool {
        !self.mirrors.is_empty()
            || crate::managers::screenshare::screenshare_manager::mgr()
                .try_pin()
                .is_some_and(|m| m.output_needs_copy_fb(&self.self_.get().lock()))
    }

    /// Whether the frame also writes an unmodified sRGB copy (the mirror
    /// attachment) that mirrors and captures read.
    ///
    /// HyperWM: on a PQ or HLG output the copy is made whenever a mirror or
    /// a capture needs one, with or without SDR modifications (upstream
    /// only with them). Without it a capture converts the whole HDR frame
    /// back to sRGB through the tonemapper, which dims and greys SDR
    /// content; the copy holds SDR content exactly (docs/PICTURE.md).
    /// `render:keep_unmodified_copy` auto (2) still keeps it in every frame
    /// only with SDR modifications, as upstream does.
    pub fn needs_unmodified_copy(&self) -> bool {
        let pkeep = ConfigValue::<Integer>::new("render:keep_unmodified_copy");
        if pkeep.get() == 1 {
            return true;
        }

        // TODO handle some FP16 cases
        let tf = self.image_description.get().pin().value().transfer_function;
        if tf != TransferFunction::St2084Pq && tf != TransferFunction::Hlg {
            return false;
        }

        let sdr_brightness = self.sdr_brightness.get();
        let sdr_saturation = self.sdr_saturation.get();
        let has_mods = self.sdr_min_luminance.get() != SDR_MIN_LUMINANCE
            || self.sdr_max_luminance.get() as f32 != SDR_MAX_LUMINANCE
            || (sdr_brightness > 0.0 && sdr_brightness != 1.0)
            || (sdr_saturation > 0.0 && sdr_saturation != 1.0);

        (has_mods && pkeep.get() == 2) || self.needs_a_copy_fb()
    }

    pub fn use_fp16(&self) -> bool {
        let pfp16 = ConfigValue::<Integer>::new("render:use_fp16");

        let is_srgb = || {
            let description = self.image_description.get();
            let description = description.pin();
            let value = description.value();
            if value.transfer_function != TransferFunction::Srgb
                && value.transfer_function != TransferFunction::Gamma22
            {
                return false;
            }

            if value.primaries_named != Primaries::Srgb {
                return false;
            }

            true
        };

        // Auto: use FP16 if the monitor is not sRGB or is 10 bit
        let fp16_supported = G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.fp16_supported());
        fp16_supported
            && (pfp16.get() == 1 || (pfp16.get() == 2 && (!is_srgb() || self.enabled_10bit.get())))
    }

    pub fn work_buffer_image_description(&self) -> PImageDescription {
        let pfp16tf = ConfigValue::<Integer>::new("render:fp16_sdr_tf");

        let description = self.image_description.get();
        if !self.use_fp16() && !description.pin().value().icc.present {
            return description;
        }

        let description_pin = description.pin();
        let value = description_pin.value();

        let is_hdr_like_tf = value.transfer_function == TransferFunction::St2084Pq
            || value.transfer_function == TransferFunction::Hlg
            || value.transfer_function == TransferFunction::ExtLinear;

        let cached = self.cached_internal_description.get();
        let (cached_tf, cached_luminances) = {
            let cached = cached.pin();
            (cached.value().transfer_function, cached.value().luminances)
        };

        // HDR
        if is_hdr_like_tf || pfp16tf.get() != 0 {
            let linear = linear_image_description();
            if cached_tf != linear.pin().value().transfer_function
                || cached_luminances != value.luminances
            {
                self.cached_internal_description
                    .set(linear.pin().with(&value.luminances));
            }
            return self.cached_internal_description.get();
        }

        // SDR
        if cached_tf != choose_tf(self.sdr_eotf.get()) {
            self.cached_internal_description
                .set(ImageDescription::from_data(&ImageDescriptionData {
                    transfer_function: choose_tf(self.sdr_eotf.get()),
                    primaries_name_set: true,
                    // render:keep_unmodified_copy and other conditions that trigger MRT for screen sharing expect a work buffer with sRGB primaries
                    primaries_named: Primaries::Srgb,
                    primaries: color_primaries::BT709,
                    ..ImageDescriptionData::default()
                }));
        }

        self.cached_internal_description.get()
    }

    /// `resources()`.
    pub fn resources(&self) -> Wp<MonitorResources> {
        // A monitor without an output (tests of other units) uses its own format.
        let output = self.output.get();
        let drm_format = if self.use_fp16() {
            DRM_FORMAT_ABGR16161616F
        } else if output.valid() {
            output.output_base().state.state().drm_format
        } else {
            self.drm_format.get()
        };
        let desc = self.work_buffer_image_description();

        let stale = self.resources_.with(|r| {
            !r.valid() || r.drm_format != drm_format || r.size != self.transformed_size.get()
        });
        if stale {
            let resources = make_unique(MonitorResources::new(
                self.self_.get(),
                drm_format,
                self.transformed_size.get(),
                desc.clone(),
            ));
            let old = self.resources_.replace(resources);
            drop(old);
        }

        let resources = self.resources_.with(|r| r.downgrade());
        if resources.pin().image_description.get() != desc {
            resources.pin().set_image_description(desc);
        }

        resources
    }

    /// Tries to set format.
    fn try_set_format(&self, formats: &[u32]) -> bool {
        let state = self.output.get().output_base().state.clone();
        for &fmt in formats {
            state.set_format(fmt);
            self.prev_drm_format.set(self.drm_format.get());
            self.drm_format.set(fmt);

            let fmt_name = drm_format_to_string(fmt);
            if !self.bound_state().test() {
                log!(
                    Err,
                    "output {} failed basic test on format {}",
                    self.name.get(),
                    fmt_name
                );
            } else {
                log!(
                    Debug,
                    "output {} succeeded basic test on format {}",
                    self.name.get(),
                    fmt_name
                );
                return true;
            }
        }
        false
    }

    /// Whether the monitors have the same position, size and name.
    pub fn same_monitor(&self, rhs: &Monitor) -> bool {
        self.position.get() == rhs.position.get()
            && self.size.get() == rhs.size.get()
            && self.name.get() == rhs.name.get()
    }
}

fn choose_tf(tf: Tf) -> TransferFunction {
    let sdr_eotf = transfer_function::from_config(false);

    match tf {
        Tf::Gamma22 | Tf::ForcedGamma22 => TransferFunction::Gamma22,
        Tf::Default | Tf::Srgb => TransferFunction::Srgb,

        // use global setting
        Tf::Auto => match sdr_eotf {
            Tf::Auto => TransferFunction::Gamma22,
            other => choose_tf(other),
        },
    }
}

/// Returns whether it should wraparound.
fn should_wraparound(id1: WorkspaceIdContainer, id2: WorkspaceIdContainer) -> bool {
    let pworkspacewraparound = ConfigValue::<Integer>::new("animations:workspace_wraparound");

    if pworkspacewraparound.get() == 0 {
        return false;
    }

    let mut lowest_id = i64::MAX;
    let mut highest_id = i64::MIN;

    for w in workspace_state().workspaces() {
        let Some(w) = w.try_pin() else { continue };
        let Some(id) = w.numbered_id() else {
            continue;
        };
        lowest_id = lowest_id.min(id as i64);
        highest_id = highest_id.max(id as i64);
    }

    id1.min(id2) as i64 == lowest_id && id1.max(id2) as i64 == highest_id
}

/// Returns whether it is compatible tf.
fn is_compatible_tf(source_tf: TransferFunction, target_tf: TransferFunction) -> bool {
    let pnonshader = ConfigValue::<Integer>::new("render:non_shader_cm");
    let sdr_eotf = transfer_function::from_config(false);
    source_tf == target_tf // same
        || (sdr_eotf == Tf::ForcedGamma22 && source_tf == TransferFunction::Srgb // forced source gamma22 to output gamma22
            && target_tf == TransferFunction::Gamma22)
        || (pnonshader.get() == NoShader::Ondemand as Integer // FIXME incorrect but good enough for DS
            && (source_tf == TransferFunction::Gamma22 || source_tf == TransferFunction::Srgb)
            && (target_tf == TransferFunction::Gamma22 || target_tf == TransferFunction::Srgb))
}

pub fn resample_interleaved_to_kms(t: &VcgtTable16, gamma_size: usize) -> Vec<u16> {
    let entries = t.entries as usize;

    if gamma_size == 0 || entries == 0 {
        return Vec::new();
    }

    if t.ch[0].len() < entries || t.ch[1].len() < entries || t.ch[2].len() < entries {
        return Vec::new();
    }

    let mut out = vec![0u16; gamma_size * 3];

    // No resampling is needed when the VCGT already matches the KMS LUT size.
    if gamma_size == entries {
        for i in 0..gamma_size {
            let dst_index = i * 3;

            out[dst_index] = t.ch[0][i];
            out[dst_index + 1] = t.ch[1][i];
            out[dst_index + 2] = t.ch[2][i];
        }

        return out;
    }

    let sample = |c: usize, x: f32| -> u16 {
        let max_x = (t.entries - 1) as f32;
        let x = x.clamp(0.0, max_x);

        let i0 = x.floor() as usize;
        let i1 = (i0 + 1).min((t.entries - 1) as usize);
        let f = x - i0 as f32;

        let v0 = t.ch[c][i0] as f32;
        let v1 = t.ch[c][i1] as f32;
        let v = v0 + ((v1 - v0) * f);

        let vi = (v.round() as i64).clamp(0, 65535);

        vi as u16
    };

    for i in 0..gamma_size {
        let x = i as f32 * (t.entries - 1) as f32 / (gamma_size - 1) as f32;

        out[i * 3] = sample(0, x);
        out[i * 3 + 1] = sample(1, x);
        out[i * 3 + 2] = sample(2, x);
    }

    out
}

fn surface_cm_is_hdr(surface: &Sp<WlSurfaceResource>) -> bool {
    surface
        .color_management
        .get()
        .try_pin()
        .is_some_and(|cm| cm.is_hdr())
}

fn surface_cm_is_windows_sc_rgb(surface: &Sp<WlSurfaceResource>) -> bool {
    surface
        .color_management
        .get()
        .try_pin()
        .is_some_and(|cm| cm.is_windows_sc_rgb())
}

fn surface_cm_image_description(surface: &Sp<WlSurfaceResource>) -> ImageDescriptionData {
    surface.color_management.get().pin().image_description()
}

/// HyperWM: whether a PQ surface described by `surface` needs colour
/// management on an output described by `output`, so that it cannot be
/// scanned out directly: another transfer function, or other primaries.
pub fn hdr_surface_needs_cm(surface: &ImageDescriptionData, output: &PImageDescription) -> bool {
    let Some(output) = output.try_pin() else {
        return true;
    };
    let output = output.value();
    surface.icc.present
        || output.icc.present
        || surface.transfer_function != output.transfer_function
        || surface.get_primaries() != output.get_primaries()
}

impl MonitorState {
    /// The owner, null before the monitor binds it.
    fn owner(&self) -> Sp<Monitor> {
        self.owner.get().lock()
    }

    /// Ensures the buffer present.
    fn ensure_buffer_present(&self, owner: &Monitor) {
        let output = owner.output.get();
        let state = output.output_base().state.state();
        if !state.enabled {
            log!(
                Trace,
                "MonitorState::ensure_buffer_present: Ignoring, monitor is not enabled"
            );
            return;
        }

        if state.buffer.valid() {
            let params = state.buffer.dmabuf();
            if params.success && params.format == owner.drm_format.get() {
                return;
            }
        }

        // this is required for modesetting being possible and might be missing in case of first tests in the renderer
        // where we test modes and buffers
        log!(
            Debug,
            "MonitorState::ensure_buffer_present: no buffer or mismatched format, attaching one from the swapchain for modeset being possible"
        );
        let swapchain = output.output_base().swapchain.get();
        output.output_base().state.set_buffer(swapchain.next(None));
        swapchain.rollback(); // restore the counter, don't advance the swapchain
    }

    /// `commit()`.
    pub fn commit(&self) -> bool {
        // No owner bound (a monitor that never connected) is a monitor without an output.
        let owner = self.owner();
        if !owner.valid() {
            return false;
        }

        if owner.commit_coordinator().defer_state_commit() {
            return true;
        }

        if !self.update_swapchain() {
            return false;
        }

        bus()
            .events
            .monitor
            .pre_commit
            .emit(owner.self_.get().lock());

        self.ensure_buffer_present(&owner);

        owner.output.get().commit()
    }

    /// `test()`.
    pub fn test(&self) -> bool {
        let owner = self.owner();
        if !owner.valid() {
            return false;
        }

        if !self.update_swapchain() {
            return false;
        }

        self.ensure_buffer_present(&owner);

        owner.output.get().test()
    }

    /// Updates the swapchain.
    pub fn update_swapchain(&self) -> bool {
        let owner = self.owner();
        if !owner.valid() {
            return false;
        }
        let output = owner.output.get();
        if !output.valid() {
            return false;
        }

        let swapchain = output.output_base().swapchain.get();
        let options = swapchain.current_options();
        let state = output.output_base().state.state();
        let mode_size = if state.mode.valid() {
            state.mode.try_pin().map(|m| m.pixel_size)
        } else if state.custom_mode.valid() {
            Some(state.custom_mode.pixel_size)
        } else {
            None
        };
        let Some(mode_size) = mode_size else {
            log!(Warn, "update_swapchain: No mode?");
            return true;
        };

        if options.format == owner.drm_format.get()
            && options.scanout
            && options.length == 3
            && options.size == mode_size
        {
            return true;
        }

        let mut options = options;
        options.format = owner.drm_format.get();
        options.scanout = true;
        options.length = 3;
        options.size = mode_size;
        swapchain.reconfigure(&options)
    }

    /// Applies the mode with swapchain.
    pub fn apply_mode_with_swapchain(&self, mode: &Sp<OutputMode>) {
        let owner = self.owner();
        owner
            .output
            .get()
            .output_base()
            .state
            .set_mode(mode.clone());
        self.update_swapchain();
    }

    /// Applies the custom mode with swapchain.
    pub fn apply_custom_mode_with_swapchain(&self, mode: &Sp<OutputMode>) {
        let owner = self.owner();
        owner
            .output
            .get()
            .output_base()
            .state
            .set_custom_mode(mode.clone());
        self.update_swapchain();
    }
}

// The monitor interfaces (IMonitorQueryable, IMonitorArrangeable and their
// bases); written first by workspaces for the monitor state.

impl crate::output::i_monitor_addressable::IMonitorAddressable for Monitor {
    fn name(&self) -> String {
        self.name.get()
    }

    fn description(&self) -> String {
        self.description.get()
    }

    fn short_description(&self) -> String {
        self.short_description.get()
    }

    fn matches_static_selector(&self, selector: &str) -> bool {
        Monitor::matches_static_selector(self, selector)
    }
}

impl crate::output::i_monitor_identifiable::IMonitorIdentifiable for Monitor {
    fn id(&self) -> MonitorId {
        self.id.get()
    }
}

impl crate::output::i_monitor_geometry::IMonitorGeometry for Monitor {
    fn position(&self) -> Vector2D {
        self.position.get()
    }

    fn size(&self) -> Vector2D {
        self.size.get()
    }

    fn pixel_size(&self) -> Vector2D {
        self.pixel_size.get()
    }

    fn transformed_size(&self) -> Vector2D {
        self.transformed_size.get()
    }

    fn scale(&self) -> f32 {
        self.scale.get()
    }

    fn transform(&self) -> Transform {
        transform_from_wl(self.transform.get())
    }

    fn logical_box(&self) -> CBox {
        Monitor::logical_box(self)
    }

    fn logical_box_minus_reserved(&self) -> CBox {
        Monitor::logical_box_minus_reserved(self)
    }

    fn middle(&self) -> Vector2D {
        Monitor::middle(self)
    }
}

impl crate::output::i_monitor_mutable_geometry::IMonitorMutableGeometry for Monitor {
    fn move_to(&self, pos: &Vector2D) {
        Monitor::move_to(self, *pos)
    }
}

impl crate::output::i_monitor_queryable::IMonitorQueryable for Monitor {
    fn enabled(&self) -> bool {
        self.enabled.get()
    }

    fn has_output(&self) -> bool {
        self.output.get().valid()
    }

    fn output(&self) -> Sp<dyn IOutput> {
        self.output.get()
    }
}

impl crate::output::i_monitor_arrangeable::IMonitorArrangeable for Monitor {
    fn explicit_position(&self) -> Option<Vector2D> {
        Monitor::explicit_position(self)
    }

    fn auto_direction(&self) -> AutoDirs {
        Monitor::auto_direction(self)
    }

    fn xwayland_position(&self) -> Vector2D {
        self.xwayland_position.get()
    }

    fn xwayland_scale(&self) -> f32 {
        self.xwayland_scale.get()
    }

    fn set_xwayland_position(&self, pos: &Vector2D) {
        Monitor::set_xwayland_position(self, *pos)
    }

    fn set_xwayland_scale(&self, scale: f32) {
        Monitor::set_xwayland_scale(self, scale)
    }
}
