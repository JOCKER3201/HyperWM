// HyperWM (mock-drm).

//! Snapshots of a mock device for test assertions.

use std::collections::BTreeMap;

use hyperwm_drm::{DrmColorCtm, DrmColorLut, DrmModeModeInfo, DrmModeRect, HdrOutputMetadata};
use rustix::io::Errno;

use crate::config::MockPlaneType;

/// One CRTC.
#[derive(Clone, Debug, Default)]
pub struct MockCrtcState {
    pub id: u32,
    pub index: usize,
    /// `ACTIVE`.
    pub active: bool,
    /// Whether a mode is set (`MODE_ID` is not 0).
    pub enabled: bool,
    /// The blob id in `MODE_ID` and the mode it holds.
    pub mode_blob: u32,
    pub mode: Option<DrmModeModeInfo>,
    /// The contents of `GAMMA_LUT`, `DEGAMMA_LUT` and `CTM` (`None` while
    /// the property is 0 or absent).
    pub gamma_lut: Option<Vec<DrmColorLut>>,
    pub degamma_lut: Option<Vec<DrmColorLut>>,
    pub ctm: Option<DrmColorCtm>,
    /// `VRR_ENABLED`.
    pub vrr_enabled: bool,
    /// The legacy gamma ramps (`DRM_IOCTL_MODE_SETGAMMA`): red, green, blue.
    pub legacy_gamma: [Vec<u16>; 3],
    /// The vblank counter and the time of the last vblank (ns).
    pub sequence: u64,
    pub last_vblank_ns: i64,
    /// Whether a non-blocking commit waits for its flip.
    pub flip_pending: bool,
    /// Events queued for the next [`crate::MockDrm::complete_page_flips`].
    pub pending_events: usize,
    /// The legacy cursor (`DRM_IOCTL_MODE_CURSOR`/`CURSOR2`), if shown.
    pub cursor: Option<MockCursorState>,
    /// Every property by name.
    pub props: BTreeMap<String, u64>,
}

/// The legacy cursor of a CRTC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MockCursorState {
    /// The GEM handle (of the file that set it) and its buffer id.
    pub handle: u32,
    pub buffer: u64,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub hot_x: i32,
    pub hot_y: i32,
}

/// One plane.
#[derive(Clone, Debug)]
pub struct MockPlaneState {
    pub id: u32,
    pub index: usize,
    pub type_: MockPlaneType,
    pub possible_crtcs: u32,
    /// `CRTC_ID` and `FB_ID`.
    pub crtc_id: u32,
    pub fb_id: u32,
    /// `SRC_X`, `SRC_Y`, `SRC_W`, `SRC_H` (16.16 fixed point).
    pub src: [u64; 4],
    /// `CRTC_X`, `CRTC_Y`, `CRTC_W`, `CRTC_H`.
    pub crtc_rect: (i32, i32, u32, u32),
    /// `rotation`, when present.
    pub rotation: Option<u64>,
    /// `COLOR_RANGE`, when present.
    pub color_range: Option<u64>,
    /// Whether the last commit gave the plane an `IN_FENCE_FD`, and whether
    /// that fence had signaled when the commit was applied.
    pub in_fence: Option<bool>,
    /// The rectangles of `FB_DAMAGE_CLIPS` (`None` while the property is 0).
    pub damage_clips: Option<Vec<DrmModeRect>>,
    /// `HOTSPOT_X`, `HOTSPOT_Y`, when present.
    pub hotspot: Option<(i32, i32)>,
    /// Every property by name.
    pub props: BTreeMap<String, u64>,
}

impl Default for MockPlaneState {
    fn default() -> Self {
        MockPlaneState {
            id: 0,
            index: 0,
            type_: MockPlaneType::Overlay,
            possible_crtcs: 0,
            crtc_id: 0,
            fb_id: 0,
            src: [0; 4],
            crtc_rect: (0, 0, 0, 0),
            rotation: None,
            color_range: None,
            in_fence: None,
            damage_clips: None,
            hotspot: None,
            props: BTreeMap::new(),
        }
    }
}

/// One connector.
#[derive(Clone, Debug, Default)]
pub struct MockConnectorState {
    pub id: u32,
    pub index: usize,
    pub connector_type: u32,
    pub connector_type_id: u32,
    /// `"<type name>-<type id>"`, as the kernel names connectors in sysfs.
    pub name: String,
    pub connected: bool,
    /// `CRTC_ID` and the encoder routed with it.
    pub crtc_id: u32,
    pub encoder_id: u32,
    /// The `EDID` blob contents.
    pub edid: Option<Vec<u8>>,
    /// The modes the last probe found.
    pub modes: Vec<DrmModeModeInfo>,
    pub dpms: u64,
    pub link_status: Option<u64>,
    pub max_bpc: Option<u64>,
    pub colorspace: Option<u64>,
    pub hdr_output_metadata: Option<HdrOutputMetadata>,
    pub content_type: Option<u64>,
    pub vrr_capable: Option<bool>,
    pub non_desktop: bool,
    /// Every property by name.
    pub props: BTreeMap<String, u64>,
}

/// One encoder.
#[derive(Clone, Debug, Default)]
pub struct MockEncoderState {
    pub id: u32,
    pub encoder_type: u32,
    pub crtc_id: u32,
    pub possible_crtcs: u32,
}

/// One framebuffer.
#[derive(Clone, Debug, Default)]
pub struct MockFbState {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    /// The modifier (`DRM_FORMAT_MOD_INVALID` for buffers added without
    /// `DRM_MODE_FB_MODIFIERS`).
    pub modifier: u64,
    pub flags: u32,
    pub handles: [u32; 4],
    pub pitches: [u32; 4],
    pub offsets: [u32; 4],
    /// The buffer object of each plane.
    pub buffers: [Option<u64>; 4],
    /// The open file that created it; `None` after `CLOSEFB` or for
    /// framebuffers the device made itself.
    pub owner: Option<u64>,
    /// Whether a plane scans it out.
    pub in_use: bool,
}

/// One property blob.
#[derive(Clone, Debug, Default)]
pub struct MockBlobState {
    pub id: u32,
    pub data: Vec<u8>,
    /// The open file that created it (`None` for blobs of the device).
    pub owner: Option<u64>,
}

/// One lease.
#[derive(Clone, Debug, Default)]
pub struct MockLeaseState {
    pub lessee_id: u32,
    /// The open file of the lessor and of the lessee (`None` once closed).
    pub lessor: u64,
    pub lessee: Option<u64>,
    pub objects: Vec<u32>,
    pub revoked: bool,
}

/// One GEM buffer object.
#[derive(Clone, Debug, Default)]
pub struct MockBufferState {
    pub id: u64,
    pub size: u64,
    /// (width, height, bpp, pitch) of a dumb buffer.
    pub dumb: Option<(u32, u32, u32, u32)>,
    /// Whether it came from `PRIME_FD_TO_HANDLE`.
    pub imported: bool,
    /// The (open file, handle) pairs naming it.
    pub handles: Vec<(u64, u32)>,
}

/// One syncobj handle.
#[derive(Clone, Debug, Default)]
pub struct MockSyncobjState {
    pub file: u64,
    pub handle: u32,
    /// The signaled timeline point (`DRM_IOCTL_SYNCOBJ_QUERY`) and the last
    /// submitted one.
    pub point: u64,
    pub last_submitted: u64,
}

/// The node an open file was opened on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MockNode {
    #[default]
    Primary,
    Render,
    /// A lease fd (`DRM_IOCTL_MODE_CREATE_LEASE`) with its lessee id.
    Lease(u32),
}

/// One open file.
#[derive(Clone, Debug, Default)]
pub struct MockFileState {
    pub id: u64,
    pub node: MockNode,
    pub master: bool,
    pub authenticated: bool,
    pub atomic: bool,
    pub universal_planes: bool,
    pub cursor_plane_hotspot: bool,
    pub gem_handles: Vec<u32>,
    /// Events written to its socket but not yet read, as far as the mock
    /// knows (events that could not be written yet).
    pub backlog: usize,
}

/// The state of a mock device at one moment.
#[derive(Clone, Debug, Default)]
pub struct MockState {
    pub crtcs: Vec<MockCrtcState>,
    pub planes: Vec<MockPlaneState>,
    pub connectors: Vec<MockConnectorState>,
    pub encoders: Vec<MockEncoderState>,
    pub framebuffers: Vec<MockFbState>,
    pub blobs: Vec<MockBlobState>,
    pub leases: Vec<MockLeaseState>,
    pub buffers: Vec<MockBufferState>,
    pub syncobjs: Vec<MockSyncobjState>,
    pub files: Vec<MockFileState>,
    /// The open file that is DRM master.
    pub master: Option<u64>,
    /// Whether master was revoked by [`crate::MockDrm::set_master_revoked`].
    pub master_revoked: bool,
}

impl MockState {
    pub fn crtc(&self, id: u32) -> Option<&MockCrtcState> {
        self.crtcs.iter().find(|c| c.id == id)
    }

    pub fn plane(&self, id: u32) -> Option<&MockPlaneState> {
        self.planes.iter().find(|p| p.id == id)
    }

    pub fn connector(&self, id: u32) -> Option<&MockConnectorState> {
        self.connectors.iter().find(|c| c.id == id)
    }

    pub fn framebuffer(&self, id: u32) -> Option<&MockFbState> {
        self.framebuffers.iter().find(|f| f.id == id)
    }

    pub fn blob(&self, id: u32) -> Option<&MockBlobState> {
        self.blobs.iter().find(|b| b.id == id)
    }

    /// The primary plane of the CRTC at `crtc_index` (the first primary
    /// plane that can drive it).
    pub fn primary_plane(&self, crtc_index: usize) -> Option<&MockPlaneState> {
        self.planes.iter().find(|p| {
            p.type_ == MockPlaneType::Primary && p.possible_crtcs & (1 << crtc_index) != 0
        })
    }

    /// The cursor plane of the CRTC at `crtc_index`.
    pub fn cursor_plane(&self, crtc_index: usize) -> Option<&MockPlaneState> {
        self.planes
            .iter()
            .find(|p| p.type_ == MockPlaneType::Cursor && p.possible_crtcs & (1 << crtc_index) != 0)
    }
}

/// What kind of request a commit was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MockCommitKind {
    /// `DRM_IOCTL_MODE_ATOMIC`.
    #[default]
    Atomic,
    /// `DRM_IOCTL_MODE_SETCRTC`.
    SetCrtc,
    /// `DRM_IOCTL_MODE_PAGE_FLIP`.
    PageFlip,
    /// `DRM_IOCTL_MODE_SETPLANE`.
    SetPlane,
    /// `DRM_IOCTL_MODE_CURSOR` / `CURSOR2`.
    Cursor,
    /// `DRM_IOCTL_MODE_SETPROPERTY` / `OBJ_SETPROPERTY`.
    SetProperty,
    /// `DRM_IOCTL_MODE_SETGAMMA`.
    SetGamma,
}

/// One property value of a commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MockPropValue {
    pub object_id: u32,
    pub property_id: u32,
    /// The property's name (empty for an unknown property id).
    pub name: String,
    pub value: u64,
}

/// One commit as the device received it.
#[derive(Clone, Debug, Default)]
pub struct MockCommitRecord {
    pub kind: MockCommitKind,
    /// The open file that issued it.
    pub file: u64,
    /// `DRM_MODE_ATOMIC_*` / `DRM_MODE_PAGE_FLIP_*` / `DRM_MODE_CURSOR_*` flags.
    pub flags: u32,
    /// The (object, property, value) triples of an atomic commit, in
    /// request order; for legacy requests the property values they map to.
    pub props: Vec<MockPropValue>,
    /// The user data of an atomic commit or page flip.
    pub user_data: u64,
    /// The CRTC, framebuffer and plane of a legacy request.
    pub crtc_id: u32,
    pub fb_id: u32,
    pub plane_id: u32,
    /// `SETCRTC`: the connectors and the mode (when `mode_valid`), x and y.
    pub connectors: Vec<u32>,
    pub mode: Option<DrmModeModeInfo>,
    /// Cursor: position, size, handle and hotspot; page flip: the target
    /// sequence.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub handle: u32,
    pub hot_x: i32,
    pub hot_y: i32,
    pub sequence: u32,
    /// The error the device returned, `None` on success.
    pub error: Option<Errno>,
}

impl MockCommitRecord {
    /// Whether the device accepted the request.
    pub fn succeeded(&self) -> bool {
        self.error.is_none()
    }

    /// Whether it was an atomic `TEST_ONLY` commit.
    pub fn is_test_only(&self) -> bool {
        self.kind == MockCommitKind::Atomic
            && self.flags & hyperwm_drm::DRM_MODE_ATOMIC_TEST_ONLY != 0
    }

    /// The last value the commit gave property `name` of `object_id`.
    pub fn value(&self, object_id: u32, name: &str) -> Option<u64> {
        self.props
            .iter()
            .rev()
            .find(|p| p.object_id == object_id && p.name == name)
            .map(|p| p.value)
    }

    /// Whether the commit set property `name` on any object.
    pub fn sets(&self, name: &str) -> bool {
        self.props.iter().any(|p| p.name == name)
    }
}
