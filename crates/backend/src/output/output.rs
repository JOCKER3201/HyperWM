// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `IOutput` is a trait; its data members are `OutputBase` (docs/CONVENTIONS.md,
// section 6).
// Nested types of the output and its state live at module level without their
// prefix (the commit options are `CommitOptions`).
// The flag enums (output state properties, commit capabilities, present flags)
// are `u32` constants named after the enumerator.
// `OutputState::state()` returns a clone of the internal state; time points are
// `SteadyTimePoint`.
// A snapshot's owner is the owner's address, used only for the identity check.
// The present event's `when` is an `Option<Timespec>` by value.

//! Outputs (monitors), their pending state and events.

use hyperwm_drm::{DRM_MODE_CONTENT_TYPE_GRAPHICS, DrmModeModeInfo, HdrOutputMetadata};
use hyperwm_utils::impl_castable;
use hyperwm_utils::math::{Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Castable, Mut, Object, Sp, Wp};
use hyperwm_utils::os::FileDescriptor;
use hyperwm_utils::signal::SignalT;
use rustix::time::Timespec;

use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::IBackendImplementation;
use crate::backend::misc::DrmFormat;
use crate::buffer::buffer::IBuffer;
use crate::utils::shared::{SteadyTimePoint, borrow_fd};

/// The output mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputMode {
    pub pixel_size: Vector2D,
    /// in mHz
    pub refresh_rate: u32,
    pub preferred: bool,
    /// Populated for DRM modes.
    pub mode_info: Option<DrmModeModeInfo>,
}

impl Object for OutputMode {}
impl_castable!(OutputMode);

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputPresentationMode {
    #[default]
    Vsync = 0,
    /// likely tearing
    Immediate,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubpixelMode {
    Unknown = 0,
    #[default]
    None,
    HorizontalRgb,
    HorizontalBgr,
    VerticalRgb,
    VerticalBgr,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputColorRange {
    /// leave the driver default
    #[default]
    Auto = 0,
    /// force full range
    Full,
    /// force limited (16-235) range
    Limited,
}

/// The output state properties of the output state.
pub const OUTPUT_STATE_DAMAGE: u32 = 1 << 0;
pub const OUTPUT_STATE_ENABLED: u32 = 1 << 1;
pub const OUTPUT_STATE_ADAPTIVE_SYNC: u32 = 1 << 2;
pub const OUTPUT_STATE_PRESENTATION_MODE: u32 = 1 << 3;
pub const OUTPUT_STATE_GAMMA_LUT: u32 = 1 << 4;
pub const OUTPUT_STATE_MODE: u32 = 1 << 5;
pub const OUTPUT_STATE_FORMAT: u32 = 1 << 6;
pub const OUTPUT_STATE_BUFFER: u32 = 1 << 7;
pub const OUTPUT_STATE_EXPLICIT_IN_FENCE: u32 = 1 << 8;
pub const OUTPUT_STATE_EXPLICIT_OUT_FENCE: u32 = 1 << 9;
pub const OUTPUT_STATE_CTM: u32 = 1 << 10;
pub const OUTPUT_STATE_HDR: u32 = 1 << 11;
pub const OUTPUT_STATE_DEGAMMA_LUT: u32 = 1 << 12;
pub const OUTPUT_STATE_WCG: u32 = 1 << 13;
pub const OUTPUT_STATE_CURSOR_SHAPE: u32 = 1 << 14;
pub const OUTPUT_STATE_CURSOR_POS: u32 = 1 << 15;
pub const OUTPUT_STATE_MAX_BPC: u32 = 1 << 16;

/// The internal state of the output state.
#[derive(Clone)]
pub struct InternalState {
    /// `OUTPUT_STATE_*` bits.
    pub committed: u32,
    pub damage: Region,
    pub enabled: bool,
    pub adaptive_sync: bool,
    pub presentation_mode: OutputPresentationMode,
    /// Gamma lut in the format [r,g,b]+
    pub gamma_lut: Vec<u16>,
    /// Degamma lut in the format [r,g,b]+
    pub degamma_lut: Vec<u16>,
    pub last_mode_size: Vector2D,
    pub mode: Wp<OutputMode>,
    pub custom_mode: Sp<OutputMode>,
    pub drm_format: u32,
    pub buffer: Sp<dyn IBuffer>,
    pub explicit_in_fence: i32,
    pub explicit_out_fence: i32,
    pub ctm: Mat3x3,
    pub wide_color_gamut: bool,
    pub hdr_metadata: HdrOutputMetadata,
    pub content_type: u16,
    pub color_range: OutputColorRange,
    /// max link bits per component. 0 = unset (use the highest the connector allows)
    pub max_bpc: u8,
}

impl Default for InternalState {
    fn default() -> Self {
        Self {
            committed: 0,
            damage: Region::default(),
            enabled: false,
            adaptive_sync: false,
            presentation_mode: OutputPresentationMode::Vsync,
            gamma_lut: Vec::new(),
            degamma_lut: Vec::new(),
            last_mode_size: Vector2D::default(),
            mode: Wp::default(),
            custom_mode: Sp::default(),
            drm_format: hyperwm_drm::DRM_FORMAT_INVALID,
            buffer: Sp::default(),
            explicit_in_fence: -1,
            explicit_out_fence: -1,
            ctm: Mat3x3::identity(),
            wide_color_gamut: false,
            hdr_metadata: HdrOutputMetadata::default(),
            content_type: DRM_MODE_CONTENT_TYPE_GRAPHICS as u16,
            color_range: OutputColorRange::Auto,
            max_bpc: 0,
        }
    }
}

/// The pending output state at `commit_async` time.
pub struct Snapshot {
    pub(crate) owner: usize,
    pub(crate) state: InternalState,
    pub(crate) generations: [u64; 17],
    pub(crate) explicit_in_fence: FileDescriptor,
    pub(crate) error: i32,
}

impl Snapshot {
    pub(crate) fn new(
        owner: &OutputState,
        state: InternalState,
        generations: [u64; 17],
    ) -> Snapshot {
        let mut s = Snapshot {
            owner: owner as *const OutputState as usize,
            state,
            generations,
            explicit_in_fence: FileDescriptor::new(),
            error: 0,
        };
        if (s.state.committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) == 0
            || s.state.explicit_in_fence < 0
        {
            return s;
        }

        // `fcntl(F_DUPFD_CLOEXEC)` through rustix; the fd is borrowed from the caller, who keeps it open.
        let duplicated_fd = match borrow_fd(s.state.explicit_in_fence) {
            Some(fd) => rustix::io::fcntl_dupfd_cloexec(fd, 0),
            None => Err(rustix::io::Errno::BADF),
        };
        let duplicated_fd = match duplicated_fd {
            Ok(fd) => fd,
            Err(e) => {
                s.error = e.raw_os_error();
                s.state.explicit_in_fence = -1;
                return s;
            }
        };

        s.explicit_in_fence = FileDescriptor::from(duplicated_fd);
        s.state.explicit_in_fence = s.explicit_in_fence.get();
        s
    }

    pub fn state(&self) -> &InternalState {
        &self.state
    }

    pub fn needs_reconfig(&self) -> bool {
        (self.state.committed
            & (OUTPUT_STATE_ENABLED
                | OUTPUT_STATE_FORMAT
                | OUTPUT_STATE_MODE
                | OUTPUT_STATE_HDR
                | OUTPUT_STATE_WCG
                | OUTPUT_STATE_MAX_BPC))
            != 0
    }

    pub fn error(&self) -> i32 {
        self.error
    }
}

/// `OutputState`: the pending state of an output.
pub struct OutputState {
    pub(crate) internal_state: Mut<InternalState>,
    pub(crate) property_generations: Mut<[u64; 17]>,
    pub(crate) next_generation: Mut<u64>,
}

impl Object for OutputState {}
impl_castable!(OutputState);

impl Default for OutputState {
    fn default() -> Self {
        Self {
            internal_state: Mut::new(InternalState::default()),
            property_generations: Mut::new([0; 17]),
            next_generation: Mut::new(0),
        }
    }
}

impl OutputState {
    pub fn state(&self) -> InternalState {
        self.internal_state.get()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot::new(
            self,
            self.internal_state.get(),
            self.property_generations.get(),
        )
    }

    pub fn consume(&self, snapshot: &Snapshot) {
        crate::backend_assert!(snapshot.owner == self as *const OutputState as usize);
        if snapshot.owner != self as *const OutputState as usize {
            return;
        }

        let mut properties = snapshot.state.committed;

        while properties != 0 {
            let property = 1u32 << properties.trailing_zeros();
            let index = property.trailing_zeros() as usize;
            properties &= !property;

            if (self.internal_state.borrow().committed & property) == 0
                || self.property_generations.borrow()[index] != snapshot.generations[index]
            {
                continue;
            }

            self.internal_state.borrow_mut().committed &= !property;
            if property == OUTPUT_STATE_DAMAGE {
                self.internal_state.borrow_mut().damage.clear();
            }
        }
    }

    pub fn rearm(&self, snapshot: &Snapshot) {
        crate::backend_assert!(snapshot.owner == self as *const OutputState as usize);
        if snapshot.owner != self as *const OutputState as usize {
            return;
        }

        let mut properties = snapshot.state.committed
            & !(OUTPUT_STATE_EXPLICIT_IN_FENCE | OUTPUT_STATE_EXPLICIT_OUT_FENCE);
        while properties != 0 {
            let property = 1u32 << properties.trailing_zeros();
            let index = property.trailing_zeros() as usize;
            properties &= !property;

            if self.property_generations.borrow()[index] != snapshot.generations[index] {
                continue;
            }

            self.internal_state.borrow_mut().committed |= property;
            if property == OUTPUT_STATE_DAMAGE {
                self.internal_state
                    .borrow_mut()
                    .damage
                    .add(&snapshot.state.damage);
            }
        }
    }

    pub fn needs_reconfig(&self) -> bool {
        (self.internal_state.borrow().committed
            & (OUTPUT_STATE_ENABLED
                | OUTPUT_STATE_FORMAT
                | OUTPUT_STATE_MODE
                | OUTPUT_STATE_HDR
                | OUTPUT_STATE_WCG
                | OUTPUT_STATE_MAX_BPC))
            != 0
    }

    pub fn add_damage(&self, region: &Region) {
        self.internal_state.borrow_mut().damage.add(region);
        self.mark_committed(OUTPUT_STATE_DAMAGE);
    }

    pub fn clear_damage(&self) {
        self.internal_state.borrow_mut().damage.clear();
        self.mark_committed(OUTPUT_STATE_DAMAGE);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.internal_state.borrow_mut().enabled = enabled;
        self.mark_committed(OUTPUT_STATE_ENABLED);
    }

    pub fn set_adaptive_sync(&self, enabled: bool) {
        self.internal_state.borrow_mut().adaptive_sync = enabled;
        self.mark_committed(OUTPUT_STATE_ADAPTIVE_SYNC);
    }

    pub fn set_presentation_mode(&self, mode: OutputPresentationMode) {
        self.internal_state.borrow_mut().presentation_mode = mode;
        self.mark_committed(OUTPUT_STATE_PRESENTATION_MODE);
    }

    pub fn set_gamma_lut(&self, lut: &[u16]) {
        self.internal_state.borrow_mut().gamma_lut = lut.to_vec();
        self.mark_committed(OUTPUT_STATE_GAMMA_LUT);
    }

    pub fn set_de_gamma_lut(&self, lut: &[u16]) {
        self.internal_state.borrow_mut().degamma_lut = lut.to_vec();
        self.mark_committed(OUTPUT_STATE_DEGAMMA_LUT);
    }

    pub fn set_mode(&self, mode: Sp<OutputMode>) {
        self.internal_state.borrow_mut().mode = mode.downgrade();
        let old = std::mem::take(&mut self.internal_state.borrow_mut().custom_mode);
        drop(old);
        self.mark_committed(OUTPUT_STATE_MODE);
    }

    pub fn set_custom_mode(&self, mode: Sp<OutputMode>) {
        self.internal_state.borrow_mut().mode.reset();
        let old = std::mem::replace(&mut self.internal_state.borrow_mut().custom_mode, mode);
        drop(old);
        self.mark_committed(OUTPUT_STATE_MODE);
    }

    pub fn set_format(&self, drm_format: u32) {
        self.internal_state.borrow_mut().drm_format = drm_format;
        self.mark_committed(OUTPUT_STATE_FORMAT);
    }

    pub fn set_buffer(&self, buffer: Sp<dyn IBuffer>) {
        let old = std::mem::replace(&mut self.internal_state.borrow_mut().buffer, buffer);
        drop(old);
        self.mark_committed(OUTPUT_STATE_BUFFER);
    }

    /// -1 removes
    pub fn set_explicit_in_fence(&self, fence_fd: i32) {
        self.internal_state.borrow_mut().explicit_in_fence = fence_fd;
        self.mark_committed(OUTPUT_STATE_EXPLICIT_IN_FENCE);
    }

    pub fn enable_explicit_out_fence_for_next_commit(&self) {
        self.mark_committed(OUTPUT_STATE_EXPLICIT_OUT_FENCE);
    }

    pub fn reset_explicit_fences(&self) {
        // fences are now used, let's reset them to not confuse ourselves later.
        self.internal_state.borrow_mut().explicit_in_fence = -1;
        self.internal_state.borrow_mut().explicit_out_fence = -1;
    }

    pub fn set_ctm(&self, ctm: &Mat3x3) {
        self.internal_state.borrow_mut().ctm = *ctm;
        self.mark_committed(OUTPUT_STATE_CTM);
    }

    pub fn set_wide_color_gamut(&self, wcg: bool) {
        self.internal_state.borrow_mut().wide_color_gamut = wcg;
        self.mark_committed(OUTPUT_STATE_WCG);
    }

    pub fn set_hdr_metadata(&self, metadata: &HdrOutputMetadata) {
        self.internal_state.borrow_mut().hdr_metadata = *metadata;
        self.mark_committed(OUTPUT_STATE_HDR);
    }

    pub fn set_content_type(&self, drm_content_type: u16) {
        self.internal_state.borrow_mut().content_type = drm_content_type;
    }

    pub fn set_color_range(&self, range: OutputColorRange) {
        self.internal_state.borrow_mut().color_range = range;
    }

    pub fn set_max_bpc(&self, max_bpc: u8) {
        self.internal_state.borrow_mut().max_bpc = max_bpc;
        self.mark_committed(OUTPUT_STATE_MAX_BPC);
    }

    pub(crate) fn mark_committed(&self, mut properties: u32) {
        self.internal_state.borrow_mut().committed |= properties;

        while properties != 0 {
            let property = 1u32 << properties.trailing_zeros();
            properties &= !property;
            let generation = self.next_generation.get() + 1;
            self.next_generation.set(generation);
            self.property_generations.borrow_mut()[property.trailing_zeros() as usize] = generation;
        }
    }
}

/// Output commit capability: supports `commit_async`.
pub const OUTPUT_COMMIT_CAPABILITY_QUEUED: u32 = 1 << 0;
/// Supports `target_presentation`.
pub const OUTPUT_COMMIT_CAPABILITY_TIMED: u32 = 1 << 1;
/// Supports queued commits while adaptive sync is active.
pub const OUTPUT_COMMIT_CAPABILITY_VRR: u32 = 1 << 2;
/// Supports queued immediate-presentation commits.
pub const OUTPUT_COMMIT_CAPABILITY_TEARING: u32 = 1 << 3;
/// Supports `late_cursor`.
pub const OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR: u32 = 1 << 4;

/// The output commit status of the output.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputCommitStatus {
    Submitted = 0,
    #[default]
    Failed,
    Cancelled,
}

/// `IOutput::CommitOptions`. `commit_async` snapshots pending state before
/// returning; requesting an option without its capability is rejected with
/// `ENOTSUP`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommitOptions {
    /// Requires TIMED when set: the desired presentation time; `None` requests immediate submission.
    pub target_presentation: Option<SteadyTimePoint>,
    /// Requires LATE_CURSOR when set; the cursor position is the only state allowed to change after `commit_async` returns.
    pub late_cursor: bool,
}

/// The commit submission of the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommitSubmission {
    /// 0 means rejected.
    pub id: u64,
    /// Positive errno, 0 on acceptance.
    pub error: i32,
}

/// `IOutput::CommitResult`: every accepted id receives exactly one result
/// after `commit_async` returns, on the backend's dispatch thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommitResult {
    pub id: u64,
    pub status: OutputCommitStatus,
    /// positive errno, 0 when submitted.
    pub error: i32,
    /// backend submission completed after target_presentation (timed, submitted commits only).
    pub missed_target: bool,
}

/// The schedule frame reason of the output.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScheduleFrameReason {
    #[default]
    Unknown = 0,
    NewConnector,
    CursorVisible,
    CursorShape,
    CursorMove,
    ClientUnknown,
    Damage,
    NewMonitor,
    RenderMonitor,
    NeedsFrame,
    Animation,
    AnimationDamage,
}

/// The HDR metadata of the output.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HdrMetadata {
    pub desired_content_max_luminance: f32,
    pub desired_max_frame_average_luminance: f32,
    pub desired_content_min_luminance: f32,
    pub supports_pq: bool,
}

/// The xy of the output.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

/// The chromaticity coords of the output.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChromaticityCoords {
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
}

/// The parsed EDID of the output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedEdid {
    pub make: String,
    pub serial: String,
    pub model: String,
    pub hdr_metadata: Option<HdrMetadata>,
    pub chromaticity_coords: Option<ChromaticityCoords>,
    pub supports_bt2020: bool,
}

/// The output present flags of the output.
pub const OUTPUT_PRESENT_VSYNC: u32 = 1 << 0;
pub const OUTPUT_PRESENT_HW_CLOCK: u32 = 1 << 1;
pub const OUTPUT_PRESENT_HW_COMPLETION: u32 = 1 << 2;
pub const OUTPUT_PRESENT_ZEROCOPY: u32 = 1 << 3;

/// The state event of the output.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StateEvent {
    /// if {0,0}, means it needs a reconfigure.
    pub size: Vector2D,
}

/// The present event of the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresentEvent {
    pub presented: bool,
    pub when: Option<Timespec>,
    pub seq: u32,
    pub refresh: i32,
    pub flags: u32,
    /// 0 means the presentation is not associated with a queued commit.
    pub commit_id: u64,
}

impl Default for PresentEvent {
    fn default() -> Self {
        Self {
            presented: true,
            when: None,
            seq: 0,
            refresh: 0,
            flags: 0,
            commit_id: 0,
        }
    }
}

/// The events of the output.
#[derive(Default)]
pub struct OutputEvents {
    pub destroy: SignalT<()>,
    pub frame: SignalT<()>,
    pub needs_frame: SignalT<()>,
    pub present: SignalT<PresentEvent>,
    pub commit: SignalT<()>,
    pub state: SignalT<StateEvent>,
    pub commit_result: SignalT<CommitResult>,
}

/// The data members of `IOutput`.
pub struct OutputBase {
    pub name: Mut<String>,
    pub description: Mut<String>,
    pub make: Mut<String>,
    pub model: Mut<String>,
    pub serial: Mut<String>,
    pub parsed_edid: Mut<ParsedEdid>,
    pub physical_size: Mut<Vector2D>,
    pub enabled: Mut<bool>,
    pub non_desktop: Mut<bool>,
    pub subpixel: Mut<SubpixelMode>,
    pub vrr_capable: Mut<bool>,
    pub vrr_active: Mut<bool>,
    pub needs_frame: Mut<bool>,
    pub supports_explicit: Mut<bool>,
    pub modes: Mut<Vec<Sp<OutputMode>>>,
    /// Never reassigned.
    pub state: Sp<OutputState>,
    pub swapchain: Mut<Sp<Swapchain>>,
    pub events: OutputEvents,
}

impl Default for OutputBase {
    fn default() -> Self {
        Self {
            name: Mut::new(String::new()),
            description: Mut::new(String::new()),
            make: Mut::new(String::new()),
            model: Mut::new(String::new()),
            serial: Mut::new(String::new()),
            parsed_edid: Mut::new(ParsedEdid::default()),
            physical_size: Mut::new(Vector2D::default()),
            enabled: Mut::new(false),
            non_desktop: Mut::new(false),
            subpixel: Mut::new(SubpixelMode::None),
            vrr_capable: Mut::new(false),
            vrr_active: Mut::new(false),
            needs_frame: Mut::new(false),
            supports_explicit: Mut::new(false),
            modes: Mut::new(Vec::new()),
            state: hyperwm_utils::memory::make_shared(OutputState::default()),
            swapchain: Mut::new(Sp::default()),
            events: OutputEvents::default(),
        }
    }
}

/// `the IOutput destructor()`: emits `destroy`. Concrete outputs call it last in their
/// The destructor body of every output: emits `destroy`.
pub fn output_base_destructor(base: &OutputBase) {
    base.events.destroy.emit(());
}

/// The output interface.
pub trait IOutput: Castable {
    /// The embedded data members.
    fn output_base(&self) -> &OutputBase;

    fn commit(&self) -> bool;
    fn test(&self) -> bool;
    fn get_backend(&self) -> Sp<dyn IBackendImplementation>;
    fn get_render_formats(&self) -> Vec<DrmFormat>;

    fn preferred_mode(&self) -> Sp<OutputMode> {
        i_output_preferred_mode_base(self)
    }

    fn set_cursor(&self, buffer: Sp<dyn IBuffer>, hotspot: &Vector2D) -> bool {
        i_output_set_cursor_base(self, buffer, hotspot)
    }

    /// includes the hotspot
    fn move_cursor(&self, coord: &Vector2D, skip_schedule: bool) {
        i_output_move_cursor_base(self, coord, skip_schedule)
    }

    /// moving the cursor will make it visible again without this util
    fn set_cursor_visible(&self, visible: bool) {
        i_output_set_cursor_visible_base(self, visible)
    }

    fn has_cursor_plane(&self) -> bool {
        i_output_has_cursor_plane_base(self)
    }

    /// -1, -1 means no set size, 0, 0 means error
    fn cursor_plane_size(&self) -> Vector2D {
        i_output_cursor_plane_size_base(self)
    }

    fn next_vblank(&self) -> Option<SteadyTimePoint> {
        i_output_next_vblank_base(self)
    }

    fn schedule_frame(&self, reason: ScheduleFrameReason) {
        i_output_schedule_frame_base(self, reason)
    }

    fn get_gamma_size(&self) -> usize {
        i_output_get_gamma_size_base(self)
    }

    fn get_de_gamma_size(&self) -> usize {
        i_output_get_de_gamma_size_base(self)
    }

    /// not all backends allow this!!!
    fn destroy(&self) -> bool {
        i_output_destroy_base(self)
    }

    fn pending_page_flip(&self) -> bool;
    fn pending_idle_frame(&self) -> bool;

    fn commit_capabilities(&self) -> u32 {
        i_output_commit_capabilities_base(self)
    }

    fn commit_async(&self, options: &CommitOptions) -> CommitSubmission {
        i_output_commit_async_base(self, options)
    }
}

pub fn i_output_preferred_mode_base(this: &(impl IOutput + ?Sized)) -> Sp<OutputMode> {
    let modes = this.output_base().modes.snapshot();
    for m in modes {
        if m.preferred {
            return m;
        }
    }

    Sp::null()
}

pub fn i_output_set_cursor_base(
    _this: &(impl IOutput + ?Sized),
    _buffer: Sp<dyn IBuffer>,
    _hotspot: &Vector2D,
) -> bool {
    false
}

pub fn i_output_move_cursor_base(
    _this: &(impl IOutput + ?Sized),
    _coord: &Vector2D,
    _skip_schedule: bool,
) {
    // empty
}

pub fn i_output_set_cursor_visible_base(_this: &(impl IOutput + ?Sized), _visible: bool) {
    // empty
}

pub fn i_output_has_cursor_plane_base(_this: &(impl IOutput + ?Sized)) -> bool {
    false
}

pub fn i_output_cursor_plane_size_base(_this: &(impl IOutput + ?Sized)) -> Vector2D {
    Vector2D::default() // error
}

pub fn i_output_next_vblank_base(_this: &(impl IOutput + ?Sized)) -> Option<SteadyTimePoint> {
    None
}

pub fn i_output_schedule_frame_base(_this: &(impl IOutput + ?Sized), _reason: ScheduleFrameReason) {
    // empty
}

pub fn i_output_get_gamma_size_base(_this: &(impl IOutput + ?Sized)) -> usize {
    0
}

pub fn i_output_get_de_gamma_size_base(_this: &(impl IOutput + ?Sized)) -> usize {
    0
}

pub fn i_output_destroy_base(_this: &(impl IOutput + ?Sized)) -> bool {
    false
}

pub fn i_output_commit_capabilities_base(_this: &(impl IOutput + ?Sized)) -> u32 {
    0
}

pub fn i_output_commit_async_base(
    _this: &(impl IOutput + ?Sized),
    _options: &CommitOptions,
) -> CommitSubmission {
    CommitSubmission {
        error: rustix::io::Errno::NOTSUP.raw_os_error(),
        ..Default::default()
    }
}
