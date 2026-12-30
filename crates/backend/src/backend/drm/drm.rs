// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner across drm_backend.rs, drm_plane.rs,
// drm_connector.rs, drm_output.rs (drm-devices), drm_commit.rs,
// drm_output_commit.rs (drm-commits) and drm_fb.rs, drm_lease.rs, drm_mgpu.rs,
// drm_color.rs (drm-renderer); this file holds the types every DRM unit uses and
// the trait impls, which delegate to the inherent methods in those files. The
// `impl Object` (the destructor) lives in the file that owns the destructor.
// The property unions are `#[repr(C)]` structs of `u32` (`.values`) with
// `props()`/`props_mut()` array views; connection state is `u32`; page-flip ids
// are `usize`; microsecond durations are `Duration`.
// Private members are `pub(crate)`.

//! The DRM/KMS backend's types: buffers in KMS, planes, RTCs, connectors,
//! outputs, leases and the backend itself.

use std::collections::HashMap;
use std::os::fd::RawFd;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_drm::{DRM_MODE_DISCONNECTED, DrmModeModeInfo, HdrOutputMetadata};
use hyperwm_utils::math::{Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Asp, Castable, Mut, Object, Sp, Up, Wp};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::allocator::allocator::IAllocator;
use crate::allocator::drm_dumb::DrmDumbAllocator;
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{
    Backend, BackendGpuDriver, BackendType, IBackendImplementation, IdleFn, PollFd,
};
use crate::backend::drm::async_commit::{DrmAsyncCommitData, DrmCursorPositionMailbox};
use crate::backend::drm::commit_thread::DrmCommitThread;
use crate::backend::drm::renderer::DrmRenderer;
use crate::backend::frame_scheduler::FrameScheduler;
use crate::backend::misc::DrmFormat;
use crate::backend::session::SessionDevice;
use crate::buffer::buffer::IBuffer;
use crate::misc::attachment::IAttachment;
use crate::output::output::{
    CommitOptions, CommitSubmission, IOutput, InternalState, OutputBase, OutputColorRange,
    OutputMode, ScheduleFrameReason,
};
use crate::utils::shared::SteadyTimePoint;

/// Defines a property union: a `#[repr(C)]` struct of `u32` fields
/// (`.values`) that can also be indexed as `props()[i]`.
macro_rules! prop_union {
    ($(#[$meta:meta])* $name:ident, $values:ident, $count:literal, { $($(#[$fmeta:meta])* $field:ident),* $(,)? }) => {
        #[doc = concat!("The named fields of `", stringify!($name), "`.")]
        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $values {
            $($(#[$fmeta])* pub $field: u32,)*
        }

        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $name {
            pub values: $values,
        }

        const _: () = assert!(std::mem::size_of::<$values>() == $count * std::mem::size_of::<u32>());

        impl $name {
            /// The union's `props` array view.
            pub fn props(&self) -> &[u32; $count] {
                // SAFETY: a `#[repr(C)]` struct of `$count` `u32` fields has
                // the size (asserted above), alignment and layout of `[u32; $count]`.
                unsafe { &*(&self.values as *const $values).cast::<[u32; $count]>() }
            }

            /// The union's `props` array view, writable.
            pub fn props_mut(&mut self) -> &mut [u32; $count] {
                // SAFETY: as in `props`.
                unsafe { &mut *(&mut self.values as *mut $values).cast::<[u32; $count]>() }
            }
        }
    };
}

/// The drmfb list.
pub type DrmFbList = Vec<Sp<DrmFb>>;

/// The f idle callback.
pub type FIdleCallback = Rc<dyn Fn()>;

/// `DrmBufferAttachment`: the KMS framebuffer of a buffer.
pub struct DrmBufferAttachment {
    pub fb: Sp<DrmFb>,
}

impl Object for DrmBufferAttachment {}
hyperwm_utils::impl_castable!(DrmBufferAttachment: dyn IAttachment);
impl IAttachment for DrmBufferAttachment {}

/// `DrmBufferUnimportable`: marks a buffer KMS refused.
#[derive(Default)]
pub struct DrmBufferUnimportable;

impl Object for DrmBufferUnimportable {}
hyperwm_utils::impl_castable!(DrmBufferUnimportable: dyn IAttachment);
impl IAttachment for DrmBufferUnimportable {}

/// The events of the DRM lease.
#[derive(Default)]
pub struct DrmLeaseEvents {
    pub destroy: SignalT<()>,
}

/// The DRM lease.
pub struct DrmLease {
    pub lease_fd: Mut<RawFd>,
    pub lessee_id: Mut<u32>,
    pub backend: Mut<Wp<DrmBackend>>,
    pub outputs: Mut<Vec<Wp<DrmOutput>>>,
    pub active: Mut<bool>,
    pub events: DrmLeaseEvents,
}

hyperwm_utils::impl_castable!(DrmLease);

impl DrmLease {
    /// `DrmLease() = default`.
    pub(crate) fn new() -> DrmLease {
        DrmLease {
            lease_fd: Mut::new(-1),
            lessee_id: Mut::new(0),
            backend: Mut::new(Wp::default()),
            outputs: Mut::new(Vec::new()),
            active: Mut::new(true),
            events: DrmLeaseEvents::default(),
        }
    }
}

/// The listeners of the drmfb.
pub struct DrmFbListeners {
    pub destroy_buffer: ListenerHandle,
}

/// A buffer imported into KMS.
pub struct DrmFb {
    pub id: Mut<u32>,
    pub buffer: Mut<Wp<dyn IBuffer>>,
    pub backend: Mut<Wp<DrmBackend>>,
    pub bo_handles: Mut<[u32; 4]>,
    /// true if the original buffer is gone and this has been released.
    pub dead: Mut<bool>,
    pub(crate) dropped: Mut<bool>,
    pub(crate) handles_closed: Mut<bool>,
    pub(crate) listeners: Mut<DrmFbListeners>,
    /// HyperWM: the weak self the buffer's destroy listener captures (`[this]`), also on reimport.
    pub(crate) self_: Mut<Wp<DrmFb>>,
}

hyperwm_utils::impl_castable!(DrmFb);

/// A DRM layer (the CRTC keeps a list of them).
#[derive(Clone, Default)]
pub struct DrmLayer {
    pub front: Sp<DrmFb>,
    pub back: Sp<DrmFb>,
    pub last: Sp<DrmFb>,
    pub backend: Wp<DrmBackend>,
}

prop_union!(
    /// The DRM plane properties of the DRM plane.
    DrmPlaneProps,
    DrmPlanePropsValues,
    18,
    {
        type_,
        /// Not guaranteed to exist
        rotation,
        /// Not guaranteed to exist
        in_formats,
        src_x,
        src_y,
        src_w,
        src_h,
        crtc_x,
        crtc_y,
        crtc_w,
        crtc_h,
        fb_id,
        crtc_id,
        fb_damage_clips,
        hotspot_x,
        hotspot_y,
        in_fence_fd,
        color_range,
    }
);

prop_union!(
    /// `DrmPlane::UDRMPlaneColorRange` (only valid when `color_range != 0`).
    DrmPlaneColorRange,
    DrmPlaneColorRangeValues,
    2,
    {
        full_ycbcr,
        limited_ycbcr,
    }
);

/// The DRM plane.
pub struct DrmPlane {
    pub type_: Mut<u64>,
    pub id: Mut<u32>,
    pub initial_id: Mut<u32>,
    /// currently displaying
    pub front: Mut<Sp<DrmFb>>,
    /// submitted
    pub back: Mut<Sp<DrmFb>>,
    /// keep just in case
    pub last: Mut<Sp<DrmFb>>,
    pub backend: Mut<Wp<DrmBackend>>,
    pub self_: Mut<Wp<DrmPlane>>,
    pub back_set: Mut<bool>,
    pub formats: Mut<Vec<DrmFormat>>,
    pub props: Mut<DrmPlaneProps>,
    pub color_range: Mut<DrmPlaneColorRange>,
}

impl Object for DrmPlane {}
hyperwm_utils::impl_castable!(DrmPlane);

impl Default for DrmPlane {
    fn default() -> Self {
        Self {
            type_: Mut::new(0),
            id: Mut::new(0),
            initial_id: Mut::new(0),
            front: Mut::new(Sp::default()),
            back: Mut::new(Sp::default()),
            last: Mut::new(Sp::default()),
            backend: Mut::new(Wp::default()),
            self_: Mut::new(Wp::default()),
            back_set: Mut::new(false),
            formats: Mut::new(Vec::new()),
            props: Mut::new(DrmPlaneProps::default()),
            color_range: Mut::new(DrmPlaneColorRange::default()),
        }
    }
}

/// The early page-flip state of a CRTC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmCrtcEarlyFlip {
    pub valid: bool,
    pub seq: u32,
    pub sec: u32,
    pub usec: u32,
}

/// The pending flip of the drmcrtc.
#[derive(Clone)]
pub struct DrmCrtcPendingFlip {
    /// `None` when nothing is in flight.
    pub id: Option<usize>,
    pub connector: Wp<DrmConnector>,
    /// PAGE_FLIP_ASYNC
    pub async_: bool,
    pub commit_id: u64,
    pub result_ready: bool,
    pub early: DrmCrtcEarlyFlip,
}

impl Default for DrmCrtcPendingFlip {
    fn default() -> Self {
        Self {
            id: None,
            connector: Wp::default(),
            async_: false,
            commit_id: 0,
            result_ready: true,
            early: DrmCrtcEarlyFlip::default(),
        }
    }
}

/// The legacy of the drmcrtc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmCrtcLegacy {
    pub gamma_size: i32,
}

/// The atomic of the drmcrtc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmCrtcAtomic {
    pub own_mode_id: bool,
    pub mode_id: u32,
    pub gamma_lut: u32,
    pub ctm: u32,
    pub hdr: u32,
    /// true once a real commit has made the kernel CTM match our state.
    pub ctm_state_known: bool,
}

prop_union!(
    /// `SDRMCRTC::UDRMCRTCProps` (none of these are guaranteed to exist).
    DrmCrtcProps,
    DrmCrtcPropsValues,
    9,
    {
        vrr_enabled,
        gamma_lut,
        gamma_lut_size,
        ctm,
        degamma_lut,
        degamma_lut_size,
        active,
        mode_id,
        out_fence_ptr,
    }
);

/// A DRM CRTC.
pub struct DrmCrtc {
    pub id: Mut<u32>,
    pub layers: Mut<Vec<DrmLayer>>,
    /// unused
    pub refresh: Mut<i32>,
    pub pending_flip: Mut<DrmCrtcPendingFlip>,
    pub legacy: Mut<DrmCrtcLegacy>,
    pub atomic: Mut<DrmCrtcAtomic>,
    pub primary: Mut<Sp<DrmPlane>>,
    pub cursor: Mut<Sp<DrmPlane>>,
    pub backend: Mut<Wp<DrmBackend>>,
    pub pending_cursor: Mut<Sp<DrmFb>>,
    pub props: Mut<DrmCrtcProps>,
}

impl Object for DrmCrtc {}
hyperwm_utils::impl_castable!(DrmCrtc);

impl Default for DrmCrtc {
    fn default() -> Self {
        Self {
            id: Mut::new(0),
            layers: Mut::new(Vec::new()),
            refresh: Mut::new(0),
            pending_flip: Mut::new(DrmCrtcPendingFlip::default()),
            legacy: Mut::new(DrmCrtcLegacy::default()),
            atomic: Mut::new(DrmCrtcAtomic::default()),
            primary: Mut::new(Sp::default()),
            cursor: Mut::new(Sp::default()),
            backend: Mut::new(Wp::default()),
            pending_cursor: Mut::new(Sp::default()),
            props: Mut::new(DrmCrtcProps::default()),
        }
    }
}

/// The multi-GPU of the DRM output.
#[derive(Clone, Default)]
pub struct DrmOutputMgpu {
    pub swapchain: Sp<Swapchain>,
    pub cursor_swapchain: Sp<Swapchain>,
}

/// The DRM output.
pub struct DrmOutput {
    pub output: OutputBase,
    pub self_: Mut<Wp<DrmOutput>>,
    pub lease: Mut<Wp<DrmLease>>,
    pub cursor_visible: Mut<bool>,
    /// without hotspot
    pub cursor_pos: Mut<Vector2D>,
    pub cursor_hotspot: Mut<Vector2D>,
    /// actual enabled state. Should be synced with the output state's `enabled` after a new frame
    pub enabled_state: Mut<bool>,
    pub(crate) backend: Mut<Wp<DrmBackend>>,
    pub(crate) connector: Mut<Sp<DrmConnector>>,
    pub(crate) frame_idle: Mut<Sp<IdleFn>>,
    pub(crate) frame_ready_listener: Mut<ListenerHandle>,
    pub(crate) reschedule_listener: Mut<ListenerHandle>,
    pub(crate) mgpu: Mut<DrmOutputMgpu>,
    pub(crate) last_commit_no_buffer: Mut<bool>,
    pub(crate) async_owner_id: Mut<u64>,
    pub(crate) pending_async_commit: Mut<u64>,
    pub(crate) async_commit_event_pending: Mut<bool>,
    pub(crate) cursor_mailbox: Mut<Asp<DrmCursorPositionMailbox>>,
    /// HyperWM: the errno of the last queued commit the kernel refused, 0 after one went through
    /// (the refusal is logged once per streak).
    pub(crate) last_async_error: Mut<i32>,
}

/// The atomic of the DRM connector commit data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmConnectorCommitDataAtomic {
    pub gamma_lut: u32,
    pub degamma_lut: u32,
    pub fb_damage: u32,
    pub mode_blob: u32,
    pub ctm_blob: u32,
    pub hdr_blob: u32,
    pub blobbed: bool,
    pub gammad: bool,
    pub degammad: bool,
    pub ctmd: bool,
    /// true if the hdr blob needs updating or clearing
    pub hdrd: bool,
    /// Staged connector property values for this commit; on a successful
    /// non-test commit they are copied into `DrmConnector::atomic` so later
    /// page flips can skip re-emitting unchanged values (some displays,
    /// notably Samsung TVs, renegotiate the AVI infoframe whenever
    /// connector state appears in a commit, see the AVI infoframe issue).
    pub max_bpc: u64,
    pub colorspace: u64,
    pub content_type: u16,
    pub crtc_id: u32,
    /// true if max_bpc was actually added to the atomic request; only then
    /// may a failure be attributed to max_bpc (amdgpu eDP workaround).
    pub max_bpc_emitted: bool,
}

/// The DRM connector commit data.
#[derive(Clone, Default)]
pub struct DrmConnectorCommitData {
    pub main_fb: Sp<DrmFb>,
    pub cursor_fb: Sp<DrmFb>,
    pub output_state: InternalState,
    pub cursor_pos: Vector2D,
    pub cursor_hotspot: Vector2D,
    pub cursor_visible: bool,
    pub modeset: bool,
    pub blocking: bool,
    pub flags: u32,
    pub test: bool,
    pub enabled: bool,
    pub committed: u32,
    pub primary_fb_changed: bool,
    pub cursor_fb_changed: bool,
    pub retired_fbs: DrmFbList,
    pub damage: Region,
    pub mode_info: DrmModeModeInfo,
    pub ctm: Option<Mat3x3>,
    pub hdr_metadata: Option<HdrOutputMetadata>,
    pub atomic: DrmConnectorCommitDataAtomic,
}

/// The tile info of the DRM connector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileInfo {
    pub group_id: u32,
    pub is_single_monitor: bool,
    pub num_h_tile: i32,
    pub num_v_tile: i32,
    pub tile_h_loc: i32,
    pub tile_v_loc: i32,
    pub tile_h_size: i32,
    pub tile_v_size: i32,
}

/// `DrmConnector::atomic`: the last connector state committed to the kernel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmConnectorAtomic {
    pub vrr_enabled: bool,
    pub max_bpc: u64,
    pub colorspace: u64,
    pub content_type: u16,
    pub crtc_id: u32,
    pub props_cached: bool,
    pub color_range: OutputColorRange,
}

prop_union!(
    /// The DRM connector properties of the DRM connector.
    DrmConnectorProps,
    DrmConnectorPropsValues,
    14,
    {
        edid,
        dpms,
        /// not guaranteed to exist
        link_status,
        path,
        /// not guaranteed to exist
        vrr_capable,
        /// not guaranteed to exist
        subconnector,
        non_desktop,
        /// not guaranteed to exist
        panel_orientation,
        /// not guaranteed to exist
        content_type,
        /// not guaranteed to exist
        max_bpc,
        /// `Colorspace`, not guaranteed to exist
        colorspace,
        /// not guaranteed to exist
        hdr_output_metadata,
        /// not guaranteed to exist
        tile,
        crtc_id,
    }
);

prop_union!(
    /// The DRM connector colorspace of the DRM connector.
    DrmConnectorColorspace,
    DrmConnectorColorspaceValues,
    3,
    {
        default,
        bt2020_rgb,
        bt2020_ycc,
    }
);

/// The DRM connector.
pub struct DrmConnector {
    pub output: Mut<Sp<DrmOutput>>,
    pub backend: Mut<Wp<DrmBackend>>,
    pub self_: Mut<Wp<DrmConnector>>,
    pub sz_name: Mut<String>,
    pub status: Mut<u32>,
    pub id: Mut<u32>,
    pub max_bpc_bounds: Mut<[u64; 2]>,
    pub crtc: Mut<Sp<DrmCrtc>>,
    pub refresh: Mut<i32>,
    pub possible_crtcs: Mut<u32>,
    pub make: Mut<String>,
    pub serial: Mut<String>,
    pub model: Mut<String>,
    pub can_do_vrr: Mut<bool>,
    pub tile_info: Mut<TileInfo>,
    pub tiling_redundant: Mut<bool>,
    pub max_mode: Mut<Vector2D>,
    pub cursor_enabled: Mut<bool>,
    pub cursor_pos: Mut<Vector2D>,
    pub cursor_size: Mut<Vector2D>,
    pub cursor_hotspot: Mut<Vector2D>,
    pub sched: FrameScheduler,
    /// the current state is invalid and won't commit, don't try to modeset.
    pub commit_tainted: Mut<bool>,
    /// set when an atomic commit with max_bpc fails; skips max_bpc on later commits.
    pub max_bpc_failed: Mut<bool>,
    pub fallback_mode: Mut<Sp<OutputMode>>,
    pub atomic: Mut<DrmConnectorAtomic>,
    pub props: Mut<DrmConnectorProps>,
    pub colorspace: Mut<DrmConnectorColorspace>,
}

hyperwm_utils::impl_castable!(DrmConnector);

impl Default for DrmConnector {
    fn default() -> Self {
        Self {
            output: Mut::new(Sp::default()),
            backend: Mut::new(Wp::default()),
            self_: Mut::new(Wp::default()),
            sz_name: Mut::new(String::new()),
            status: Mut::new(DRM_MODE_DISCONNECTED),
            id: Mut::new(0),
            max_bpc_bounds: Mut::new([0, 0]),
            crtc: Mut::new(Sp::default()),
            refresh: Mut::new(0),
            possible_crtcs: Mut::new(0),
            make: Mut::new(String::new()),
            serial: Mut::new(String::new()),
            model: Mut::new(String::new()),
            can_do_vrr: Mut::new(false),
            tile_info: Mut::new(TileInfo::default()),
            tiling_redundant: Mut::new(false),
            max_mode: Mut::new(Vector2D::default()),
            cursor_enabled: Mut::new(false),
            cursor_pos: Mut::new(Vector2D::default()),
            cursor_size: Mut::new(Vector2D::default()),
            cursor_hotspot: Mut::new(Vector2D::default()),
            sched: FrameScheduler::default(),
            commit_tainted: Mut::new(false),
            max_bpc_failed: Mut::new(false),
            fallback_mode: Mut::new(Sp::default()),
            atomic: Mut::new(DrmConnectorAtomic::default()),
            props: Mut::new(DrmConnectorProps::default()),
            colorspace: Mut::new(DrmConnectorColorspace::default()),
        }
    }
}

/// `IDRMImplementation`: atomic or legacy modesetting.
pub trait IDrmImplementation: Castable {
    fn commit(&self, connector: Sp<DrmConnector>, data: &mut DrmConnectorCommitData) -> bool;
    fn reset(&self) -> bool;
    /// Moving a cursor is almost instant on most hardware, so no commit is waited for.
    fn move_cursor(&self, connector: Sp<DrmConnector>, skip_schedule: bool) -> bool;
}

/// The renderer state of the DRM backend.
#[derive(Clone, Default)]
pub struct DrmRendererState {
    pub allocator: Sp<dyn IAllocator>,
    /// may be null if creation fails
    pub renderer: Sp<DrmRenderer>,
}

/// The drm properties of the DRM backend.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrmBackendProps {
    pub cursor_size: Vector2D,
    pub supports_async_commit: bool,
    pub supports_add_fb2_modifiers: bool,
    pub supports_timelines: bool,
}

/// The listeners of the DRM backend.
#[derive(Default)]
pub struct DrmBackendListeners {
    pub session_activate: ListenerHandle,
    pub gpu_change: ListenerHandle,
    pub gpu_remove: ListenerHandle,
}

/// The DRM backend.
pub struct DrmBackend {
    pub self_: Mut<Wp<DrmBackend>>,
    pub idle_callbacks: Mut<Vec<FIdleCallback>>,
    pub gpu_name: Mut<String>,

    pub(crate) gpu: Mut<Sp<SessionDevice>>,
    pub(crate) impl_: Mut<Sp<dyn IDrmImplementation>>,
    pub(crate) primary: Mut<Wp<DrmBackend>>,
    pub(crate) renderer_state: Mut<DrmRendererState>,
    pub(crate) renderer_required: Mut<bool>,
    pub(crate) driver: Mut<BackendGpuDriver>,
    pub(crate) backend: Mut<Wp<Backend>>,
    pub(crate) crtcs: Mut<Vec<Sp<DrmCrtc>>>,
    pub(crate) planes: Mut<Vec<Sp<DrmPlane>>>,
    pub(crate) connectors: Mut<Vec<Sp<DrmConnector>>>,
    #[allow(dead_code)] // never read (the format grabbing fills the plane formats).
    pub(crate) formats: Mut<Vec<DrmFormat>>,
    pub(crate) gl_formats: Mut<Vec<DrmFormat>>,
    pub(crate) last_page_flip_id: Mut<usize>,
    pub(crate) last_async_owner_id: Mut<u64>,
    pub(crate) pending_async_commit_events: Mut<usize>,
    pub(crate) commit_thread: Mut<Up<DrmCommitThread>>,
    /// HyperWM: the main-thread part of each queued commit (`DrmAsyncCommitData` without what crosses to the
    /// commit thread), by commit id until its result returns (drm-commits; docs/FOUNDATION.md 4.7).
    pub(crate) async_commits: Mut<HashMap<u64, DrmAsyncCommitData>>,
    pub(crate) commit_lead_time: Mut<Duration>,
    pub(crate) dumb_allocator: Mut<Sp<DrmDumbAllocator>>,
    pub(crate) cpu_copy_fallback: Mut<bool>,
    pub(crate) atomic: Mut<bool>,
    pub(crate) drm_props: Mut<DrmBackendProps>,
    pub(crate) listeners: Mut<DrmBackendListeners>,
}

hyperwm_utils::impl_castable!(DrmBackend: dyn IBackendImplementation);

impl IBackendImplementation for DrmBackend {
    fn type_(&self) -> BackendType {
        DrmBackend::type_(self)
    }

    fn start(&self) -> bool {
        DrmBackend::start(self)
    }

    fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        DrmBackend::poll_fds(self)
    }

    fn drm_fd(&self) -> RawFd {
        DrmBackend::drm_fd(self)
    }

    fn dispatch_events(&self) -> bool {
        DrmBackend::dispatch_events(self)
    }

    fn capabilities(&self) -> u32 {
        DrmBackend::capabilities(self)
    }

    fn on_ready(&self) {
        DrmBackend::on_ready(self)
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        DrmBackend::get_render_formats(self)
    }

    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        DrmBackend::get_cursor_formats(self)
    }

    fn create_output(&self, name: &str) -> bool {
        DrmBackend::create_output(self, name)
    }

    fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        DrmBackend::preferred_allocator(self)
    }

    fn get_renderable_formats(&self) -> Vec<DrmFormat> {
        DrmBackend::get_renderable_formats(self)
    }

    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        DrmBackend::get_allocators(self)
    }

    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        DrmBackend::get_primary(self)
    }

    fn drm_render_node_fd(&self) -> RawFd {
        DrmBackend::drm_render_node_fd(self)
    }

    fn gpu_driver(&self) -> BackendGpuDriver {
        DrmBackend::gpu_driver(self)
    }
}

hyperwm_utils::impl_castable!(DrmOutput: dyn IOutput);

impl IOutput for DrmOutput {
    fn output_base(&self) -> &OutputBase {
        &self.output
    }

    fn commit(&self) -> bool {
        DrmOutput::commit(self)
    }

    fn test(&self) -> bool {
        DrmOutput::test(self)
    }

    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        DrmOutput::get_backend(self)
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        DrmOutput::get_render_formats(self)
    }

    fn set_cursor(&self, buffer: Sp<dyn IBuffer>, hotspot: &Vector2D) -> bool {
        DrmOutput::set_cursor(self, buffer, hotspot)
    }

    fn move_cursor(&self, coord: &Vector2D, skip_schedule: bool) {
        DrmOutput::move_cursor(self, coord, skip_schedule)
    }

    fn set_cursor_visible(&self, visible: bool) {
        DrmOutput::set_cursor_visible(self, visible)
    }

    fn has_cursor_plane(&self) -> bool {
        DrmOutput::has_cursor_plane(self)
    }

    fn cursor_plane_size(&self) -> Vector2D {
        DrmOutput::cursor_plane_size(self)
    }

    fn next_vblank(&self) -> Option<SteadyTimePoint> {
        DrmOutput::next_vblank(self)
    }

    fn schedule_frame(&self, reason: ScheduleFrameReason) {
        DrmOutput::schedule_frame(self, reason)
    }

    fn get_gamma_size(&self) -> usize {
        DrmOutput::get_gamma_size(self)
    }

    fn get_de_gamma_size(&self) -> usize {
        DrmOutput::get_de_gamma_size(self)
    }

    fn pending_page_flip(&self) -> bool {
        DrmOutput::pending_page_flip(self)
    }

    fn pending_idle_frame(&self) -> bool {
        DrmOutput::pending_idle_frame(self)
    }

    fn commit_capabilities(&self) -> u32 {
        DrmOutput::commit_capabilities(self)
    }

    fn commit_async(&self, options: &CommitOptions) -> CommitSubmission {
        DrmOutput::commit_async(self, options)
    }
}
