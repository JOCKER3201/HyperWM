// Kernel DRM uapi (MIT): structure layouts, ioctl numbers and constants of
//   include/uapi/drm/drm.h
//   include/uapi/drm/drm_mode.h
// of Linux 7.3.4, restated in Rust. See LICENSES/linux-drm-uapi-MIT.txt.
//
// Every structure is `#[repr(C)]` and has no implicit padding (explicit
// padding fields are spelled out) so that its bytes can be handed to the
// kernel, or to a property blob, as they are.

use rustix::ioctl::{Opcode, opcode};

/// The ioctl "type" byte of every DRM ioctl (`DRM_IOCTL_BASE`, 'd').
pub const DRM_IOCTL_BASE: u8 = b'd';

/// `DRM_CLOEXEC` (`O_CLOEXEC`), the flag accepted by the PRIME and lease ioctls.
pub const DRM_CLOEXEC: u32 = rustix::fs::OFlags::CLOEXEC.bits();
/// `DRM_RDWR` (`O_RDWR`).
pub const DRM_RDWR: u32 = rustix::fs::OFlags::RDWR.bits();

pub const DRM_DISPLAY_MODE_LEN: usize = 32;
pub const DRM_PROP_NAME_LEN: usize = 32;

// ---------------------------------------------------------------------------
// drm.h structures
// ---------------------------------------------------------------------------

/// `struct drm_version`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DrmVersion {
    pub version_major: i32,
    pub version_minor: i32,
    pub version_patchlevel: i32,
    pub name_len: usize,
    pub name: *mut u8,
    pub date_len: usize,
    pub date: *mut u8,
    pub desc_len: usize,
    pub desc: *mut u8,
}

impl Default for DrmVersion {
    fn default() -> Self {
        Self {
            version_major: 0,
            version_minor: 0,
            version_patchlevel: 0,
            name_len: 0,
            name: std::ptr::null_mut(),
            date_len: 0,
            date: std::ptr::null_mut(),
            desc_len: 0,
            desc: std::ptr::null_mut(),
        }
    }
}

/// `struct drm_auth` (`drm_magic_t` is `unsigned int`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmAuth {
    pub magic: u32,
}

/// `struct drm_gem_close`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmGemClose {
    pub handle: u32,
    pub pad: u32,
}

/// `struct drm_get_cap`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmGetCap {
    pub capability: u64,
    pub value: u64,
}

/// `struct drm_set_client_cap`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSetClientCap {
    pub capability: u64,
    pub value: u64,
}

/// `struct drm_prime_handle`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmPrimeHandle {
    pub handle: u32,
    pub flags: u32,
    pub fd: i32,
}

/// `struct drm_crtc_get_sequence`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmCrtcGetSequence {
    pub crtc_id: u32,
    pub active: u32,
    pub sequence: u64,
    pub sequence_ns: i64,
}

/// `struct drm_crtc_queue_sequence`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmCrtcQueueSequence {
    pub crtc_id: u32,
    pub flags: u32,
    pub sequence: u64,
    pub user_data: u64,
}

/// `struct drm_event`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmEvent {
    pub type_: u32,
    pub length: u32,
}

/// `struct drm_event_vblank` (also the page flip completion event).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmEventVblank {
    pub base: DrmEvent,
    pub user_data: u64,
    pub tv_sec: u32,
    pub tv_usec: u32,
    pub sequence: u32,
    pub crtc_id: u32,
}

/// `struct drm_event_crtc_sequence`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmEventCrtcSequence {
    pub base: DrmEvent,
    pub user_data: u64,
    pub time_ns: i64,
    pub sequence: u64,
}

pub const DRM_EVENT_VBLANK: u32 = 0x01;
pub const DRM_EVENT_FLIP_COMPLETE: u32 = 0x02;
pub const DRM_EVENT_CRTC_SEQUENCE: u32 = 0x03;

pub const DRM_CRTC_SEQUENCE_RELATIVE: u32 = 0x0000_0001;
pub const DRM_CRTC_SEQUENCE_NEXT_ON_MISS: u32 = 0x0000_0002;

// Capabilities (DRM_CAP_*).
pub const DRM_CAP_DUMB_BUFFER: u64 = 0x1;
pub const DRM_CAP_VBLANK_HIGH_CRTC: u64 = 0x2;
pub const DRM_CAP_DUMB_PREFERRED_DEPTH: u64 = 0x3;
pub const DRM_CAP_DUMB_PREFER_SHADOW: u64 = 0x4;
pub const DRM_CAP_PRIME: u64 = 0x5;
pub const DRM_PRIME_CAP_IMPORT: u64 = 0x1;
pub const DRM_PRIME_CAP_EXPORT: u64 = 0x2;
pub const DRM_CAP_TIMESTAMP_MONOTONIC: u64 = 0x6;
pub const DRM_CAP_ASYNC_PAGE_FLIP: u64 = 0x7;
pub const DRM_CAP_CURSOR_WIDTH: u64 = 0x8;
pub const DRM_CAP_CURSOR_HEIGHT: u64 = 0x9;
pub const DRM_CAP_ADDFB2_MODIFIERS: u64 = 0x10;
pub const DRM_CAP_PAGE_FLIP_TARGET: u64 = 0x11;
pub const DRM_CAP_CRTC_IN_VBLANK_EVENT: u64 = 0x12;
pub const DRM_CAP_SYNCOBJ: u64 = 0x13;
pub const DRM_CAP_SYNCOBJ_TIMELINE: u64 = 0x14;
pub const DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP: u64 = 0x15;

// Client capabilities (DRM_CLIENT_CAP_*).
pub const DRM_CLIENT_CAP_STEREO_3D: u64 = 1;
pub const DRM_CLIENT_CAP_UNIVERSAL_PLANES: u64 = 2;
pub const DRM_CLIENT_CAP_ATOMIC: u64 = 3;
pub const DRM_CLIENT_CAP_ASPECT_RATIO: u64 = 4;
pub const DRM_CLIENT_CAP_WRITEBACK_CONNECTORS: u64 = 5;
pub const DRM_CLIENT_CAP_CURSOR_PLANE_HOTSPOT: u64 = 6;
pub const DRM_CLIENT_CAP_PLANE_COLOR_PIPELINE: u64 = 7;

// ---------------------------------------------------------------------------
// drm_mode.h structures
// ---------------------------------------------------------------------------

/// `struct drm_mode_modeinfo` (libdrm: `drmModeModeInfo`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeModeInfo {
    pub clock: u32,
    pub hdisplay: u16,
    pub hsync_start: u16,
    pub hsync_end: u16,
    pub htotal: u16,
    pub hskew: u16,
    pub vdisplay: u16,
    pub vsync_start: u16,
    pub vsync_end: u16,
    pub vtotal: u16,
    pub vscan: u16,
    pub vrefresh: u32,
    pub flags: u32,
    pub type_: u32,
    pub name: [u8; DRM_DISPLAY_MODE_LEN],
}

impl DrmModeModeInfo {
    /// The mode name up to the first NUL byte, decoded lossily.
    pub fn name(&self) -> String {
        let end = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.name.len());
        String::from_utf8_lossy(&self.name[..end]).into_owned()
    }
}

/// `struct drm_mode_card_res`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCardRes {
    pub fb_id_ptr: u64,
    pub crtc_id_ptr: u64,
    pub connector_id_ptr: u64,
    pub encoder_id_ptr: u64,
    pub count_fbs: u32,
    pub count_crtcs: u32,
    pub count_connectors: u32,
    pub count_encoders: u32,
    pub min_width: u32,
    pub max_width: u32,
    pub min_height: u32,
    pub max_height: u32,
}

/// `struct drm_mode_crtc`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCrtc {
    pub set_connectors_ptr: u64,
    pub count_connectors: u32,
    pub crtc_id: u32,
    pub fb_id: u32,
    pub x: u32,
    pub y: u32,
    pub gamma_size: u32,
    pub mode_valid: u32,
    pub mode: DrmModeModeInfo,
}

/// `struct drm_mode_set_plane`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeSetPlane {
    pub plane_id: u32,
    pub crtc_id: u32,
    pub fb_id: u32,
    pub flags: u32,
    pub crtc_x: i32,
    pub crtc_y: i32,
    pub crtc_w: u32,
    pub crtc_h: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_h: u32,
    pub src_w: u32,
}

/// `struct drm_mode_get_plane`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetPlane {
    pub plane_id: u32,
    pub crtc_id: u32,
    pub fb_id: u32,
    pub possible_crtcs: u32,
    pub gamma_size: u32,
    pub count_format_types: u32,
    pub format_type_ptr: u64,
}

/// `struct drm_mode_get_plane_res`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetPlaneRes {
    pub plane_id_ptr: u64,
    pub count_planes: u32,
}

/// `struct drm_mode_get_encoder`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetEncoder {
    pub encoder_id: u32,
    pub encoder_type: u32,
    pub crtc_id: u32,
    pub possible_crtcs: u32,
    pub possible_clones: u32,
}

/// `struct drm_mode_get_connector`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetConnector {
    pub encoders_ptr: u64,
    pub modes_ptr: u64,
    pub props_ptr: u64,
    pub prop_values_ptr: u64,
    pub count_modes: u32,
    pub count_props: u32,
    pub count_encoders: u32,
    pub encoder_id: u32,
    pub connector_id: u32,
    pub connector_type: u32,
    pub connector_type_id: u32,
    pub connection: u32,
    pub mm_width: u32,
    pub mm_height: u32,
    pub subpixel: u32,
    pub pad: u32,
}

/// `struct drm_mode_property_enum`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModePropertyEnum {
    pub value: u64,
    pub name: [u8; DRM_PROP_NAME_LEN],
}

/// `struct drm_mode_get_property`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetProperty {
    pub values_ptr: u64,
    pub enum_blob_ptr: u64,
    pub prop_id: u32,
    pub flags: u32,
    pub name: [u8; DRM_PROP_NAME_LEN],
    pub count_values: u32,
    pub count_enum_blobs: u32,
}

/// `struct drm_mode_connector_set_property`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeConnectorSetProperty {
    pub value: u64,
    pub prop_id: u32,
    pub connector_id: u32,
}

/// `struct drm_mode_obj_get_properties`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeObjGetProperties {
    pub props_ptr: u64,
    pub prop_values_ptr: u64,
    pub count_props: u32,
    pub obj_id: u32,
    pub obj_type: u32,
}

/// `struct drm_mode_obj_set_property`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeObjSetProperty {
    pub value: u64,
    pub prop_id: u32,
    pub obj_id: u32,
    pub obj_type: u32,
}

/// `struct drm_mode_get_blob`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetBlob {
    pub blob_id: u32,
    pub length: u32,
    pub data: u64,
}

/// `struct drm_mode_fb_cmd`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeFbCmd {
    pub fb_id: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bpp: u32,
    pub depth: u32,
    pub handle: u32,
}

/// `struct drm_mode_fb_cmd2`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeFbCmd2 {
    pub fb_id: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub flags: u32,
    pub handles: [u32; 4],
    pub pitches: [u32; 4],
    pub offsets: [u32; 4],
    pub modifier: [u64; 4],
}

/// `struct drm_mode_cursor`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCursor {
    pub flags: u32,
    pub crtc_id: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub handle: u32,
}

/// `struct drm_mode_cursor2`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCursor2 {
    pub flags: u32,
    pub crtc_id: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub handle: u32,
    pub hot_x: i32,
    pub hot_y: i32,
}

/// `struct drm_color_ctm`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmColorCtm {
    pub matrix: [u64; 9],
}

/// `struct drm_color_lut`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmColorLut {
    pub red: u16,
    pub green: u16,
    pub blue: u16,
    pub reserved: u16,
}

/// A chromaticity coordinate pair of `struct hdr_metadata_infoframe`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrChromaticity {
    pub x: u16,
    pub y: u16,
}

/// `struct hdr_metadata_infoframe`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrMetadataInfoframe {
    pub eotf: u8,
    pub metadata_type: u8,
    pub display_primaries: [HdrChromaticity; 3],
    pub white_point: HdrChromaticity,
    pub max_display_mastering_luminance: u16,
    pub min_display_mastering_luminance: u16,
    pub max_cll: u16,
    pub max_fall: u16,
}

/// `struct hdr_output_metadata`. The union has a single member,
/// `hdmi_metadata_type1`, which is flattened into `hdmi_metadata_type1`; the
/// two trailing bytes C leaves as implicit padding are explicit here.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrOutputMetadata {
    pub metadata_type: u32,
    pub hdmi_metadata_type1: HdrMetadataInfoframe,
    pub pad: u16,
}

/// `struct drm_mode_crtc_page_flip`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCrtcPageFlip {
    pub crtc_id: u32,
    pub fb_id: u32,
    pub flags: u32,
    pub reserved: u32,
    pub user_data: u64,
}

/// `struct drm_mode_crtc_page_flip_target`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCrtcPageFlipTarget {
    pub crtc_id: u32,
    pub fb_id: u32,
    pub flags: u32,
    pub sequence: u32,
    pub user_data: u64,
}

/// `struct drm_mode_create_dumb`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCreateDumb {
    pub height: u32,
    pub width: u32,
    pub bpp: u32,
    pub flags: u32,
    pub handle: u32,
    pub pitch: u32,
    pub size: u64,
}

/// `struct drm_mode_map_dumb`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeMapDumb {
    pub handle: u32,
    pub pad: u32,
    pub offset: u64,
}

/// `struct drm_mode_destroy_dumb`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeDestroyDumb {
    pub handle: u32,
}

/// `struct drm_mode_atomic`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeAtomic {
    pub flags: u32,
    pub count_objs: u32,
    pub objs_ptr: u64,
    pub count_props_ptr: u64,
    pub props_ptr: u64,
    pub prop_values_ptr: u64,
    pub reserved: u64,
    pub user_data: u64,
}

/// `struct drm_format_modifier_blob`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmFormatModifierBlob {
    pub version: u32,
    pub flags: u32,
    pub count_formats: u32,
    pub formats_offset: u32,
    pub count_modifiers: u32,
    pub modifiers_offset: u32,
}

/// `struct drm_format_modifier`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmFormatModifier {
    pub formats: u64,
    pub offset: u32,
    pub pad: u32,
    pub modifier: u64,
}

pub const FORMAT_BLOB_CURRENT: u32 = 1;

/// `struct drm_mode_create_blob`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCreateBlob {
    pub data: u64,
    pub length: u32,
    pub blob_id: u32,
}

/// `struct drm_mode_destroy_blob`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeDestroyBlob {
    pub blob_id: u32,
}

/// `struct drm_mode_create_lease`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCreateLease {
    pub object_ids: u64,
    pub object_count: u32,
    pub flags: u32,
    pub lessee_id: u32,
    pub fd: u32,
}

/// `struct drm_mode_list_lessees`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeListLessees {
    pub count_lessees: u32,
    pub pad: u32,
    pub lessees_ptr: u64,
}

/// `struct drm_mode_get_lease`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeGetLease {
    pub count_objects: u32,
    pub pad: u32,
    pub objects_ptr: u64,
}

/// `struct drm_mode_revoke_lease`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeRevokeLease {
    pub lessee_id: u32,
}

/// `struct drm_mode_rect` (also the layout of `pixman_box32_t`), used for
/// `FB_DAMAGE_CLIPS` blobs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeRect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

/// `struct drm_mode_closefb`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeClosefb {
    pub fb_id: u32,
    pub pad: u32,
}

/// `struct drm_mode_crtc_lut` (legacy gamma: `DRM_IOCTL_MODE_GETGAMMA` and
/// `DRM_IOCTL_MODE_SETGAMMA`); `red`, `green` and `blue` point to
/// `gamma_size` `u16` entries each.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCrtcLut {
    pub crtc_id: u32,
    pub gamma_size: u32,
    pub red: u64,
    pub green: u64,
    pub blue: u64,
}

/// `union drm_wait_vblank` (`DRM_IOCTL_WAIT_VBLANK`). The request
/// (`struct drm_wait_vblank_request`: `type`, `sequence`, `signal`) and the
/// reply (`struct drm_wait_vblank_reply`: `type`, `sequence`, `tval_sec`,
/// `tval_usec`) share their first fields; `tval_sec` overlays the request's
/// `signal`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmWaitVblank {
    pub type_: u32,
    pub sequence: u32,
    pub tval_sec: std::ffi::c_long,
    pub tval_usec: std::ffi::c_long,
}

// `enum drm_vblank_seq_type` and its flags.
pub const DRM_VBLANK_ABSOLUTE: u32 = 0x0000_0000;
pub const DRM_VBLANK_RELATIVE: u32 = 0x0000_0001;
pub const DRM_VBLANK_HIGH_CRTC_MASK: u32 = 0x0000_003e;
pub const DRM_VBLANK_HIGH_CRTC_SHIFT: u32 = 1;
pub const DRM_VBLANK_EVENT: u32 = 0x0400_0000;
pub const DRM_VBLANK_FLIP: u32 = 0x0800_0000;
pub const DRM_VBLANK_NEXTONMISS: u32 = 0x1000_0000;
pub const DRM_VBLANK_SECONDARY: u32 = 0x2000_0000;
pub const DRM_VBLANK_SIGNAL: u32 = 0x4000_0000;
pub const DRM_VBLANK_TYPES_MASK: u32 = DRM_VBLANK_ABSOLUTE | DRM_VBLANK_RELATIVE;
pub const DRM_VBLANK_FLAGS_MASK: u32 =
    DRM_VBLANK_EVENT | DRM_VBLANK_SIGNAL | DRM_VBLANK_SECONDARY | DRM_VBLANK_NEXTONMISS;

// ---------------------------------------------------------------------------
// drm_mode.h constants
// ---------------------------------------------------------------------------

pub const DRM_MODE_TYPE_BUILTIN: u32 = 1 << 0;
pub const DRM_MODE_TYPE_CLOCK_C: u32 = (1 << 1) | DRM_MODE_TYPE_BUILTIN;
pub const DRM_MODE_TYPE_CRTC_C: u32 = (1 << 2) | DRM_MODE_TYPE_BUILTIN;
pub const DRM_MODE_TYPE_PREFERRED: u32 = 1 << 3;
pub const DRM_MODE_TYPE_DEFAULT: u32 = 1 << 4;
pub const DRM_MODE_TYPE_USERDEF: u32 = 1 << 5;
pub const DRM_MODE_TYPE_DRIVER: u32 = 1 << 6;
pub const DRM_MODE_TYPE_ALL: u32 =
    DRM_MODE_TYPE_PREFERRED | DRM_MODE_TYPE_USERDEF | DRM_MODE_TYPE_DRIVER;

pub const DRM_MODE_FLAG_PHSYNC: u32 = 1 << 0;
pub const DRM_MODE_FLAG_NHSYNC: u32 = 1 << 1;
pub const DRM_MODE_FLAG_PVSYNC: u32 = 1 << 2;
pub const DRM_MODE_FLAG_NVSYNC: u32 = 1 << 3;
pub const DRM_MODE_FLAG_INTERLACE: u32 = 1 << 4;
pub const DRM_MODE_FLAG_DBLSCAN: u32 = 1 << 5;
pub const DRM_MODE_FLAG_CSYNC: u32 = 1 << 6;
pub const DRM_MODE_FLAG_PCSYNC: u32 = 1 << 7;
pub const DRM_MODE_FLAG_NCSYNC: u32 = 1 << 8;
pub const DRM_MODE_FLAG_HSKEW: u32 = 1 << 9;
pub const DRM_MODE_FLAG_DBLCLK: u32 = 1 << 12;
pub const DRM_MODE_FLAG_CLKDIV2: u32 = 1 << 13;
pub const DRM_MODE_FLAG_3D_MASK: u32 = 0x1f << 14;

pub const DRM_MODE_CONTENT_TYPE_NO_DATA: u32 = 0;
pub const DRM_MODE_CONTENT_TYPE_GRAPHICS: u32 = 1;
pub const DRM_MODE_CONTENT_TYPE_PHOTO: u32 = 2;
pub const DRM_MODE_CONTENT_TYPE_CINEMA: u32 = 3;
pub const DRM_MODE_CONTENT_TYPE_GAME: u32 = 4;

pub const DRM_MODE_DPMS_ON: u32 = 0;
pub const DRM_MODE_DPMS_STANDBY: u32 = 1;
pub const DRM_MODE_DPMS_SUSPEND: u32 = 2;
pub const DRM_MODE_DPMS_OFF: u32 = 3;

pub const DRM_MODE_LINK_STATUS_GOOD: u32 = 0;
pub const DRM_MODE_LINK_STATUS_BAD: u32 = 1;

// Connection state (libdrm: `drmModeConnection`).
pub const DRM_MODE_CONNECTED: u32 = 1;
pub const DRM_MODE_DISCONNECTED: u32 = 2;
pub const DRM_MODE_UNKNOWNCONNECTION: u32 = 3;

// Subpixel layout (libdrm: `drmModeSubPixel`).
pub const DRM_MODE_SUBPIXEL_UNKNOWN: u32 = 1;
pub const DRM_MODE_SUBPIXEL_HORIZONTAL_RGB: u32 = 2;
pub const DRM_MODE_SUBPIXEL_HORIZONTAL_BGR: u32 = 3;
pub const DRM_MODE_SUBPIXEL_VERTICAL_RGB: u32 = 4;
pub const DRM_MODE_SUBPIXEL_VERTICAL_BGR: u32 = 5;
pub const DRM_MODE_SUBPIXEL_NONE: u32 = 6;

// Connector types.
pub const DRM_MODE_CONNECTOR_UNKNOWN: u32 = 0;
pub const DRM_MODE_CONNECTOR_VGA: u32 = 1;
pub const DRM_MODE_CONNECTOR_DVII: u32 = 2;
pub const DRM_MODE_CONNECTOR_DVID: u32 = 3;
pub const DRM_MODE_CONNECTOR_DVIA: u32 = 4;
pub const DRM_MODE_CONNECTOR_COMPOSITE: u32 = 5;
pub const DRM_MODE_CONNECTOR_SVIDEO: u32 = 6;
pub const DRM_MODE_CONNECTOR_LVDS: u32 = 7;
pub const DRM_MODE_CONNECTOR_COMPONENT: u32 = 8;
pub const DRM_MODE_CONNECTOR_9PIN_DIN: u32 = 9;
pub const DRM_MODE_CONNECTOR_DISPLAY_PORT: u32 = 10;
pub const DRM_MODE_CONNECTOR_HDMIA: u32 = 11;
pub const DRM_MODE_CONNECTOR_HDMIB: u32 = 12;
pub const DRM_MODE_CONNECTOR_TV: u32 = 13;
pub const DRM_MODE_CONNECTOR_EDP: u32 = 14;
pub const DRM_MODE_CONNECTOR_VIRTUAL: u32 = 15;
pub const DRM_MODE_CONNECTOR_DSI: u32 = 16;
pub const DRM_MODE_CONNECTOR_DPI: u32 = 17;
pub const DRM_MODE_CONNECTOR_WRITEBACK: u32 = 18;
pub const DRM_MODE_CONNECTOR_SPI: u32 = 19;
pub const DRM_MODE_CONNECTOR_USB: u32 = 20;

// Encoder types.
pub const DRM_MODE_ENCODER_NONE: u32 = 0;
pub const DRM_MODE_ENCODER_DAC: u32 = 1;
pub const DRM_MODE_ENCODER_TMDS: u32 = 2;
pub const DRM_MODE_ENCODER_LVDS: u32 = 3;
pub const DRM_MODE_ENCODER_TVDAC: u32 = 4;
pub const DRM_MODE_ENCODER_VIRTUAL: u32 = 5;
pub const DRM_MODE_ENCODER_DSI: u32 = 6;
pub const DRM_MODE_ENCODER_DPMST: u32 = 7;
pub const DRM_MODE_ENCODER_DPI: u32 = 8;

// Property flags.
pub const DRM_MODE_PROP_PENDING: u32 = 1 << 0;
pub const DRM_MODE_PROP_RANGE: u32 = 1 << 1;
pub const DRM_MODE_PROP_IMMUTABLE: u32 = 1 << 2;
pub const DRM_MODE_PROP_ENUM: u32 = 1 << 3;
pub const DRM_MODE_PROP_BLOB: u32 = 1 << 4;
pub const DRM_MODE_PROP_BITMASK: u32 = 1 << 5;
pub const DRM_MODE_PROP_LEGACY_TYPE: u32 =
    DRM_MODE_PROP_RANGE | DRM_MODE_PROP_ENUM | DRM_MODE_PROP_BLOB | DRM_MODE_PROP_BITMASK;
pub const DRM_MODE_PROP_EXTENDED_TYPE: u32 = 0x0000_ffc0;
pub const DRM_MODE_PROP_OBJECT: u32 = 1 << 6;
pub const DRM_MODE_PROP_SIGNED_RANGE: u32 = 2 << 6;
pub const DRM_MODE_PROP_ATOMIC: u32 = 0x8000_0000;

// Plane types (the values of the "type" plane property's enum).
pub const DRM_PLANE_TYPE_OVERLAY: u64 = 0;
pub const DRM_PLANE_TYPE_PRIMARY: u64 = 1;
pub const DRM_PLANE_TYPE_CURSOR: u64 = 2;

// Object types.
pub const DRM_MODE_OBJECT_CRTC: u32 = 0xcccc_cccc;
pub const DRM_MODE_OBJECT_CONNECTOR: u32 = 0xc0c0_c0c0;
pub const DRM_MODE_OBJECT_ENCODER: u32 = 0xe0e0_e0e0;
pub const DRM_MODE_OBJECT_MODE: u32 = 0xdede_dede;
pub const DRM_MODE_OBJECT_PROPERTY: u32 = 0xb0b0_b0b0;
pub const DRM_MODE_OBJECT_FB: u32 = 0xfbfb_fbfb;
pub const DRM_MODE_OBJECT_BLOB: u32 = 0xbbbb_bbbb;
pub const DRM_MODE_OBJECT_PLANE: u32 = 0xeeee_eeee;
pub const DRM_MODE_OBJECT_COLOROP: u32 = 0xfafa_fafa;
pub const DRM_MODE_OBJECT_ANY: u32 = 0;

pub const DRM_MODE_FB_INTERLACED: u32 = 1 << 0;
pub const DRM_MODE_FB_MODIFIERS: u32 = 1 << 1;

pub const DRM_MODE_CURSOR_BO: u32 = 0x01;
pub const DRM_MODE_CURSOR_MOVE: u32 = 0x02;
pub const DRM_MODE_CURSOR_FLAGS: u32 = 0x03;

pub const DRM_MODE_PAGE_FLIP_EVENT: u32 = 0x01;
pub const DRM_MODE_PAGE_FLIP_ASYNC: u32 = 0x02;
pub const DRM_MODE_PAGE_FLIP_TARGET_ABSOLUTE: u32 = 0x4;
pub const DRM_MODE_PAGE_FLIP_TARGET_RELATIVE: u32 = 0x8;
pub const DRM_MODE_PAGE_FLIP_TARGET: u32 =
    DRM_MODE_PAGE_FLIP_TARGET_ABSOLUTE | DRM_MODE_PAGE_FLIP_TARGET_RELATIVE;
pub const DRM_MODE_PAGE_FLIP_FLAGS: u32 =
    DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_ASYNC | DRM_MODE_PAGE_FLIP_TARGET;

pub const DRM_MODE_ATOMIC_TEST_ONLY: u32 = 0x0100;
pub const DRM_MODE_ATOMIC_NONBLOCK: u32 = 0x0200;
pub const DRM_MODE_ATOMIC_ALLOW_MODESET: u32 = 0x0400;
pub const DRM_MODE_ATOMIC_FLAGS: u32 = DRM_MODE_PAGE_FLIP_EVENT
    | DRM_MODE_PAGE_FLIP_ASYNC
    | DRM_MODE_ATOMIC_TEST_ONLY
    | DRM_MODE_ATOMIC_NONBLOCK
    | DRM_MODE_ATOMIC_ALLOW_MODESET;

// ---------------------------------------------------------------------------
// ioctl numbers
// ---------------------------------------------------------------------------

macro_rules! drm_ioctl_numbers {
    ($($(#[$meta:meta])* $name:ident = $kind:ident($nr:expr $(, $ty:ty)?);)*) => {
        $(
            $(#[$meta])*
            pub const $name: Opcode = drm_ioctl_numbers!(@one $kind, $nr $(, $ty)?);
        )*
    };
    (@one io, $nr:expr) => { opcode::none(DRM_IOCTL_BASE, $nr) };
    (@one ior, $nr:expr, $ty:ty) => { opcode::read::<$ty>(DRM_IOCTL_BASE, $nr) };
    (@one iow, $nr:expr, $ty:ty) => { opcode::write::<$ty>(DRM_IOCTL_BASE, $nr) };
    (@one iowr, $nr:expr, $ty:ty) => { opcode::read_write::<$ty>(DRM_IOCTL_BASE, $nr) };
}

drm_ioctl_numbers! {
    DRM_IOCTL_VERSION = iowr(0x00, DrmVersion);
    DRM_IOCTL_GET_MAGIC = ior(0x02, DrmAuth);
    DRM_IOCTL_GEM_CLOSE = iow(0x09, DrmGemClose);
    DRM_IOCTL_GET_CAP = iowr(0x0c, DrmGetCap);
    DRM_IOCTL_SET_CLIENT_CAP = iow(0x0d, DrmSetClientCap);
    DRM_IOCTL_AUTH_MAGIC = iow(0x11, DrmAuth);
    DRM_IOCTL_SET_MASTER = io(0x1e);
    DRM_IOCTL_DROP_MASTER = io(0x1f);
    DRM_IOCTL_PRIME_HANDLE_TO_FD = iowr(0x2d, DrmPrimeHandle);
    DRM_IOCTL_PRIME_FD_TO_HANDLE = iowr(0x2e, DrmPrimeHandle);
    DRM_IOCTL_CRTC_GET_SEQUENCE = iowr(0x3b, DrmCrtcGetSequence);
    DRM_IOCTL_CRTC_QUEUE_SEQUENCE = iowr(0x3c, DrmCrtcQueueSequence);
    DRM_IOCTL_MODE_GETRESOURCES = iowr(0xA0, DrmModeCardRes);
    DRM_IOCTL_MODE_GETCRTC = iowr(0xA1, DrmModeCrtc);
    DRM_IOCTL_MODE_SETCRTC = iowr(0xA2, DrmModeCrtc);
    DRM_IOCTL_MODE_CURSOR = iowr(0xA3, DrmModeCursor);
    DRM_IOCTL_MODE_GETENCODER = iowr(0xA6, DrmModeGetEncoder);
    DRM_IOCTL_MODE_GETCONNECTOR = iowr(0xA7, DrmModeGetConnector);
    DRM_IOCTL_MODE_GETPROPERTY = iowr(0xAA, DrmModeGetProperty);
    DRM_IOCTL_MODE_SETPROPERTY = iowr(0xAB, DrmModeConnectorSetProperty);
    DRM_IOCTL_MODE_GETPROPBLOB = iowr(0xAC, DrmModeGetBlob);
    DRM_IOCTL_MODE_ADDFB = iowr(0xAE, DrmModeFbCmd);
    DRM_IOCTL_MODE_RMFB = iowr(0xAF, u32);
    DRM_IOCTL_MODE_PAGE_FLIP = iowr(0xB0, DrmModeCrtcPageFlip);
    DRM_IOCTL_MODE_CREATE_DUMB = iowr(0xB2, DrmModeCreateDumb);
    DRM_IOCTL_MODE_MAP_DUMB = iowr(0xB3, DrmModeMapDumb);
    DRM_IOCTL_MODE_DESTROY_DUMB = iowr(0xB4, DrmModeDestroyDumb);
    DRM_IOCTL_MODE_GETPLANERESOURCES = iowr(0xB5, DrmModeGetPlaneRes);
    DRM_IOCTL_MODE_GETPLANE = iowr(0xB6, DrmModeGetPlane);
    DRM_IOCTL_MODE_SETPLANE = iowr(0xB7, DrmModeSetPlane);
    DRM_IOCTL_MODE_ADDFB2 = iowr(0xB8, DrmModeFbCmd2);
    DRM_IOCTL_MODE_OBJ_GETPROPERTIES = iowr(0xB9, DrmModeObjGetProperties);
    DRM_IOCTL_MODE_OBJ_SETPROPERTY = iowr(0xBA, DrmModeObjSetProperty);
    DRM_IOCTL_MODE_CURSOR2 = iowr(0xBB, DrmModeCursor2);
    DRM_IOCTL_MODE_ATOMIC = iowr(0xBC, DrmModeAtomic);
    DRM_IOCTL_MODE_CREATEPROPBLOB = iowr(0xBD, DrmModeCreateBlob);
    DRM_IOCTL_MODE_DESTROYPROPBLOB = iowr(0xBE, DrmModeDestroyBlob);
    DRM_IOCTL_MODE_CREATE_LEASE = iowr(0xC6, DrmModeCreateLease);
    DRM_IOCTL_MODE_LIST_LESSEES = iowr(0xC7, DrmModeListLessees);
    DRM_IOCTL_MODE_GET_LEASE = iowr(0xC8, DrmModeGetLease);
    DRM_IOCTL_MODE_REVOKE_LEASE = iowr(0xC9, DrmModeRevokeLease);
    DRM_IOCTL_MODE_CLOSEFB = iowr(0xD0, DrmModeClosefb);
    DRM_IOCTL_WAIT_VBLANK = iowr(0x3a, DrmWaitVblank);
    DRM_IOCTL_MODE_GETGAMMA = iowr(0xA4, DrmModeCrtcLut);
    DRM_IOCTL_MODE_SETGAMMA = iowr(0xA5, DrmModeCrtcLut);
    DRM_IOCTL_MODE_GETFB = iowr(0xAD, DrmModeFbCmd);
    DRM_IOCTL_MODE_GETFB2 = iowr(0xCE, DrmModeFbCmd2);
}

// ---------------------------------------------------------------------------
// Plain-old-data marker
// ---------------------------------------------------------------------------

/// Marks a `#[repr(C)]` type without padding bytes and without invalid bit
/// patterns, so that it can be viewed as bytes (property blobs) and built from
/// zeroed memory.
///
/// # Safety
///
/// The implementor must be `#[repr(C)]`, contain no padding (implicit or
/// otherwise uninitialised bytes) and no pointers or references.
pub unsafe trait PlainData: Copy + Default {}

macro_rules! plain_data {
    ($($ty:ty),* $(,)?) => { $(unsafe impl PlainData for $ty {})* };
}

plain_data!(
    DrmModeModeInfo,
    DrmColorCtm,
    DrmColorLut,
    HdrOutputMetadata,
    DrmModeRect,
    DrmEvent,
    DrmEventVblank,
    DrmEventCrtcSequence,
    DrmFormatModifier,
    DrmFormatModifierBlob,
    u8,
    u16,
    u32,
    u64,
);

/// The bytes of a [`PlainData`] value.
pub fn struct_bytes<T: PlainData>(value: &T) -> &[u8] {
    // SAFETY: `PlainData` guarantees there are no padding bytes, so all
    // `size_of::<T>()` bytes are initialised.
    unsafe {
        std::slice::from_raw_parts((value as *const T).cast::<u8>(), std::mem::size_of::<T>())
    }
}

/// The bytes of a slice of [`PlainData`] values.
pub fn slice_bytes<T: PlainData>(values: &[T]) -> &[u8] {
    // SAFETY: as in `struct_bytes`; slices are contiguous.
    unsafe {
        std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), std::mem::size_of_val(values))
    }
}

/// Pointer to the `u64` the DRM ioctls take for user pointers.
pub(crate) fn user_ptr<T>(ptr: *const T) -> u64 {
    ptr as usize as u64
}
