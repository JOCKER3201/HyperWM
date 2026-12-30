// HyperWM (mock-drm): the kernel-side
// state of a mock device (mode objects, properties, buffers, open files,
// leases) and the bookkeeping the kernel's DRM uapi documentation describes
// for it (object lifetimes, master, events per open file). No kernel code is
// translated.

//! The state behind a mock device.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::os::fd::{AsFd, OwnedFd};

use hyperwm_drm::*;
use rustix::io::Errno;

use crate::config::{
    MockConnectorConfig, MockDrmConfig, MockPlaneConfig, MockPlaneType, mode_refresh_mhz,
};
use crate::props::*;
use crate::state::*;
use crate::sync::{self, FenceId, SyncobjId};
use crate::user::{FileKey, monotonic_ns, peer_closed, realtime_ns};

/// The read buffer size libdrm's `drmHandleEvent` uses; event messages are
/// never larger.
pub(crate) const EVENT_READ_SIZE: usize = 1024;

/// Property values of one object, in attachment order.
pub(crate) type Props = Vec<(u32, u64)>;

/// The value of property `id` in `props`.
pub(crate) fn pget(props: &[(u32, u64)], id: u32) -> Option<u64> {
    if id == 0 {
        return None;
    }
    props.iter().find(|(p, _)| *p == id).map(|(_, v)| *v)
}

/// Sets property `id` in `props`; false when the object does not have it.
pub(crate) fn pset(props: &mut [(u32, u64)], id: u32, value: u64) -> bool {
    if id == 0 {
        return false;
    }
    match props.iter_mut().find(|(p, _)| *p == id) {
        Some(entry) => {
            entry.1 = value;
            true
        }
        None => false,
    }
}

/// An event waiting for its vblank.
#[derive(Clone, Debug)]
pub(crate) struct PendingEvent {
    pub file: u64,
    pub user_data: u64,
}

/// A `CRTC_QUEUE_SEQUENCE` or `WAIT_VBLANK` event request.
#[derive(Clone, Debug)]
pub(crate) struct SeqRequest {
    pub file: u64,
    pub crtc: usize,
    pub target: u64,
    pub user_data: u64,
    /// `DRM_EVENT_CRTC_SEQUENCE` (true) or `DRM_EVENT_VBLANK` (false).
    pub sequence_event: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct LegacyCursor {
    pub handle: u32,
    pub bo: u64,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub hot_x: i32,
    pub hot_y: i32,
}

pub(crate) struct Crtc {
    pub id: u32,
    pub index: usize,
    pub props: Props,
    /// The plane `DRM_IOCTL_MODE_GETCRTC` and legacy requests use.
    pub primary: Option<usize>,
    pub seq: u64,
    pub last_vblank_ns: i64,
    /// A non-blocking commit waits for its flip.
    pub busy: bool,
    pub events: Vec<PendingEvent>,
    pub out_fences: Vec<FenceId>,
    pub legacy_gamma: [Vec<u16>; 3],
    pub cursor: Option<LegacyCursor>,
    /// The legacy cursor position (kept while the cursor is hidden).
    pub cursor_pos: (i32, i32),
}

pub(crate) struct Plane {
    pub id: u32,
    pub index: usize,
    pub config: MockPlaneConfig,
    pub props: Props,
    pub rotation: u32,
    pub color_range: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
    pub in_fence: Option<FenceId>,
}

pub(crate) struct Encoder {
    pub id: u32,
    pub encoder_type: u32,
    pub possible_crtcs: u32,
}

pub(crate) struct Connector {
    pub id: u32,
    pub index: usize,
    pub config: MockConnectorConfig,
    pub type_id: u32,
    pub encoder: usize,
    pub props: Props,
    /// What the hardware reports: hotplug state, EDID and modes.
    pub connected: bool,
    pub hw_modes: Vec<DrmModeModeInfo>,
    /// What the last probe found.
    pub probed_modes: Vec<DrmModeModeInfo>,
    pub max_bpc: u32,
    pub vrr_capable: u32,
    pub colorspace: u32,
}

pub(crate) struct Blob {
    pub data: Vec<u8>,
    pub owner: Option<u64>,
    /// Freed once no property refers to it (destroyed by its owner, or a
    /// blob of the device itself).
    pub removable: bool,
}

pub(crate) struct Fb {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub modifier: u64,
    pub flags: u32,
    pub handles: [u32; 4],
    pub pitches: [u32; 4],
    pub offsets: [u32; 4],
    pub bos: [Option<u64>; 4],
    pub owner: Option<u64>,
}

pub(crate) struct Bo {
    pub size: u64,
    /// The memory behind it: a memfd (dumb buffers) or the imported fd.
    pub file: Option<OwnedFd>,
    /// The identity of the imported file.
    pub key: Option<FileKey>,
    pub dumb: Option<(u32, u32, u32, u32)>,
    pub imported: bool,
    pub map_offset: u64,
}

pub(crate) struct File {
    pub id: u64,
    pub key: FileKey,
    pub peer: OwnedFd,
    pub registration: Option<DrmHookRegistration>,
    pub node: MockNode,
    pub was_master: bool,
    pub magic: u32,
    pub authenticated: bool,
    pub atomic: bool,
    pub universal_planes: bool,
    pub aspect_ratio: bool,
    pub cursor_hotspot: bool,
    pub writeback: bool,
    pub stereo: bool,
    pub gem: BTreeMap<u32, u64>,
    pub syncobjs: BTreeMap<u32, SyncobjId>,
    pub backlog: VecDeque<Vec<u8>>,
}

impl File {
    pub fn is_render(&self) -> bool {
        self.node == MockNode::Render
    }

    pub fn lessee(&self) -> Option<u32> {
        match self.node {
            MockNode::Lease(id) => Some(id),
            _ => None,
        }
    }

    /// The lowest free handle of a per-file handle table (handles start at 1).
    pub fn free_handle<V>(table: &BTreeMap<u32, V>) -> u32 {
        let mut handle = 1;
        for k in table.keys() {
            if *k != handle {
                break;
            }
            handle += 1;
        }
        handle
    }
}

pub(crate) struct Lease {
    pub lessor: u64,
    pub file: Option<u64>,
    pub objects: BTreeSet<u32>,
    pub revoked: bool,
}

/// A mode object by kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Obj {
    Crtc(usize),
    Plane(usize),
    Connector(usize),
    Encoder(usize),
    Fb(u32),
    Blob(u32),
    Prop(u32),
}

impl Obj {
    pub fn type_(self) -> u32 {
        match self {
            Obj::Crtc(_) => DRM_MODE_OBJECT_CRTC,
            Obj::Plane(_) => DRM_MODE_OBJECT_PLANE,
            Obj::Connector(_) => DRM_MODE_OBJECT_CONNECTOR,
            Obj::Encoder(_) => DRM_MODE_OBJECT_ENCODER,
            Obj::Fb(_) => DRM_MODE_OBJECT_FB,
            Obj::Blob(_) => DRM_MODE_OBJECT_BLOB,
            Obj::Prop(_) => DRM_MODE_OBJECT_PROPERTY,
        }
    }
}

pub(crate) struct Inner {
    pub config: MockDrmConfig,
    pub roots: DrmRoots,
    next_object_id: u32,
    pub props: BTreeMap<u32, PropDef>,
    pub p: StdProps,
    pub crtcs: Vec<Crtc>,
    pub planes: Vec<Plane>,
    pub encoders: Vec<Encoder>,
    pub connectors: Vec<Connector>,
    pub blobs: BTreeMap<u32, Blob>,
    pub fbs: BTreeMap<u32, Fb>,
    pub bos: BTreeMap<u64, Bo>,
    pub next_bo: u64,
    pub next_map_offset: u64,
    pub files: Vec<File>,
    pub next_file: u64,
    pub master: Option<u64>,
    pub revoked_master: Option<u64>,
    pub master_revoked: bool,
    pub leases: BTreeMap<u32, Lease>,
    pub next_lessee: u32,
    pub next_magic: u32,
    pub commits: Vec<MockCommitRecord>,
    pub fail_commits: (usize, Errno),
    pub fail_tests: (usize, Errno),
    pub seq_requests: Vec<SeqRequest>,
}

/// The encoder type that usually drives a connector type.
fn encoder_type_for(connector_type: u32) -> u32 {
    match connector_type {
        DRM_MODE_CONNECTOR_VGA => DRM_MODE_ENCODER_DAC,
        DRM_MODE_CONNECTOR_LVDS => DRM_MODE_ENCODER_LVDS,
        DRM_MODE_CONNECTOR_DSI => DRM_MODE_ENCODER_DSI,
        DRM_MODE_CONNECTOR_DPI => DRM_MODE_ENCODER_DPI,
        DRM_MODE_CONNECTOR_VIRTUAL => DRM_MODE_ENCODER_VIRTUAL,
        DRM_MODE_CONNECTOR_TV | DRM_MODE_CONNECTOR_COMPOSITE | DRM_MODE_CONNECTOR_SVIDEO => {
            DRM_MODE_ENCODER_TVDAC
        }
        _ => DRM_MODE_ENCODER_TMDS,
    }
}

/// The `IN_FORMATS` blob (`struct drm_format_modifier_blob`) of a plane:
/// the formats that have modifiers, then one `struct drm_format_modifier`
/// per modifier and 64-format window.
pub(crate) fn in_formats_blob(formats: &[(u32, Vec<u64>)]) -> Vec<u8> {
    let listed: Vec<&(u32, Vec<u64>)> = formats.iter().filter(|(_, m)| !m.is_empty()).collect();
    let mut modifiers: Vec<u64> = Vec::new();
    for (_, mods) in &listed {
        for m in mods {
            if !modifiers.contains(m) {
                modifiers.push(*m);
            }
        }
    }
    let mut entries: Vec<DrmFormatModifier> = Vec::new();
    for m in &modifiers {
        for window in (0..listed.len()).step_by(64) {
            let mut mask = 0u64;
            for (i, (_, mods)) in listed.iter().enumerate().skip(window).take(64) {
                if mods.contains(m) {
                    mask |= 1u64 << (i - window);
                }
            }
            if mask != 0 {
                entries.push(DrmFormatModifier {
                    formats: mask,
                    offset: window as u32,
                    pad: 0,
                    modifier: *m,
                });
            }
        }
    }
    let header = std::mem::size_of::<DrmFormatModifierBlob>();
    let formats_offset = header;
    let modifiers_offset = (formats_offset + listed.len() * 4).next_multiple_of(8);
    let blob = DrmFormatModifierBlob {
        version: FORMAT_BLOB_CURRENT,
        flags: 0,
        count_formats: listed.len() as u32,
        formats_offset: formats_offset as u32,
        count_modifiers: entries.len() as u32,
        modifiers_offset: modifiers_offset as u32,
    };
    let mut data = struct_bytes(&blob).to_vec();
    for (f, _) in &listed {
        data.extend_from_slice(&f.to_ne_bytes());
    }
    data.resize(modifiers_offset, 0);
    data.extend_from_slice(slice_bytes(&entries));
    data
}

/// Whether `mode` passes the kernel's basic mode checks (non-zero clock and
/// sizes, ordered sync positions).
pub(crate) fn mode_valid(mode: &DrmModeModeInfo) -> bool {
    mode.clock != 0
        && mode.hdisplay != 0
        && mode.hsync_start >= mode.hdisplay
        && mode.hsync_end >= mode.hsync_start
        && mode.htotal >= mode.hsync_end
        && mode.vdisplay != 0
        && mode.vsync_start >= mode.vdisplay
        && mode.vsync_end >= mode.vsync_start
        && mode.vtotal >= mode.vsync_end
}

/// Reads a plain structure from blob bytes.
pub(crate) fn from_bytes<T: PlainData>(data: &[u8]) -> Option<T> {
    if data.len() < std::mem::size_of::<T>() {
        return None;
    }
    // SAFETY: `PlainData` types are valid for any bit pattern and the slice
    // holds enough bytes; the read is unaligned.
    Some(unsafe { std::ptr::read_unaligned(data.as_ptr().cast::<T>()) })
}

/// Reads an array of plain structures from blob bytes.
pub(crate) fn array_from_bytes<T: PlainData>(data: &[u8]) -> Vec<T> {
    data.chunks_exact(std::mem::size_of::<T>())
        .filter_map(from_bytes::<T>)
        .collect()
}

impl Inner {
    pub fn new(config: MockDrmConfig) -> Inner {
        let mut inner = Inner {
            config: config.clone(),
            roots: DrmRoots::default(),
            next_object_id: 1,
            props: BTreeMap::new(),
            p: StdProps::default(),
            crtcs: Vec::new(),
            planes: Vec::new(),
            encoders: Vec::new(),
            connectors: Vec::new(),
            blobs: BTreeMap::new(),
            fbs: BTreeMap::new(),
            bos: BTreeMap::new(),
            next_bo: 1,
            next_map_offset: 0x1_0000_0000,
            files: Vec::new(),
            next_file: 1,
            master: None,
            revoked_master: None,
            master_revoked: false,
            leases: BTreeMap::new(),
            next_lessee: 1,
            next_magic: 1,
            commits: Vec::new(),
            fail_commits: (0, Errno::INVAL),
            fail_tests: (0, Errno::INVAL),
            seq_requests: Vec::new(),
        };
        inner.create_std_props();
        for plane in &config.planes {
            inner.create_plane(plane.clone());
        }
        for index in 0..config.crtcs {
            inner.create_crtc(index);
        }
        for connector in &config.connectors {
            inner.create_connector(connector.clone());
        }
        inner
    }

    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_object_id;
        self.next_object_id += 1;
        id
    }

    pub fn add_prop(&mut self, name: &str, kind: PropKind, immutable: bool, atomic: bool) -> u32 {
        let id = self.alloc_id();
        self.props.insert(
            id,
            PropDef {
                id,
                name: name.to_string(),
                kind,
                immutable,
                atomic,
            },
        );
        id
    }

    fn create_std_props(&mut self) {
        let c = self.config.clone();
        let mut p = StdProps {
            edid: self.add_prop("EDID", PropKind::Blob, true, false),
            dpms: self.add_prop("DPMS", dpms_kind(), false, false),
            tile: self.add_prop("TILE", PropKind::Blob, true, false),
            link_status: self.add_prop("link-status", link_status_kind(), false, false),
            non_desktop: self.add_prop("non-desktop", boolean(), true, false),
            plane_type: self.add_prop("type", plane_type_kind(), true, false),
            src_x: self.add_prop("SRC_X", range(0, u32::MAX as u64), false, true),
            src_y: self.add_prop("SRC_Y", range(0, u32::MAX as u64), false, true),
            src_w: self.add_prop("SRC_W", range(0, u32::MAX as u64), false, true),
            src_h: self.add_prop("SRC_H", range(0, u32::MAX as u64), false, true),
            crtc_x: self.add_prop(
                "CRTC_X",
                signed_range(i32::MIN as i64, i32::MAX as i64),
                false,
                true,
            ),
            crtc_y: self.add_prop(
                "CRTC_Y",
                signed_range(i32::MIN as i64, i32::MAX as i64),
                false,
                true,
            ),
            crtc_w: self.add_prop("CRTC_W", range(0, i32::MAX as u64), false, true),
            crtc_h: self.add_prop("CRTC_H", range(0, i32::MAX as u64), false, true),
            fb_id: self.add_prop("FB_ID", PropKind::Object(DRM_MODE_OBJECT_FB), false, true),
            in_fence_fd: self.add_prop(
                "IN_FENCE_FD",
                signed_range(-1, i32::MAX as i64),
                false,
                true,
            ),
            out_fence_ptr: self.add_prop("OUT_FENCE_PTR", range(0, u64::MAX), false, true),
            crtc_id: self.add_prop(
                "CRTC_ID",
                PropKind::Object(DRM_MODE_OBJECT_CRTC),
                false,
                true,
            ),
            active: self.add_prop("ACTIVE", boolean(), false, true),
            mode_id: self.add_prop("MODE_ID", PropKind::Blob, false, true),
            vrr_enabled: self.add_prop("VRR_ENABLED", boolean(), false, false),
            fb_damage_clips: self.add_prop("FB_DAMAGE_CLIPS", PropKind::Blob, false, true),
            hdr_output_metadata: self.add_prop("HDR_OUTPUT_METADATA", PropKind::Blob, false, false),
            content_type: self.add_prop("content type", content_type_kind(), false, false),
            panel_orientation: self.add_prop(
                "panel orientation",
                panel_orientation_kind(),
                true,
                false,
            ),
            ..StdProps::default()
        };
        if c.degamma_size > 0 {
            p.degamma_lut = self.add_prop("DEGAMMA_LUT", PropKind::Blob, false, false);
            p.degamma_lut_size =
                self.add_prop("DEGAMMA_LUT_SIZE", range(0, u32::MAX as u64), true, false);
        }
        if c.ctm {
            p.ctm = self.add_prop("CTM", PropKind::Blob, false, false);
        }
        if c.gamma_size > 0 {
            p.gamma_lut = self.add_prop("GAMMA_LUT", PropKind::Blob, false, false);
            p.gamma_lut_size =
                self.add_prop("GAMMA_LUT_SIZE", range(0, u32::MAX as u64), true, false);
        }
        if c.caps.addfb2_modifiers {
            p.in_formats = self.add_prop("IN_FORMATS", PropKind::Blob, true, false);
        }
        self.p = p;
    }

    pub fn add_blob(&mut self, data: Vec<u8>, owner: Option<u64>) -> u32 {
        let id = self.alloc_id();
        let removable = owner.is_none();
        self.blobs.insert(
            id,
            Blob {
                data,
                owner,
                removable,
            },
        );
        id
    }

    fn create_plane(&mut self, config: MockPlaneConfig) {
        let id = self.alloc_id();
        let index = self.planes.len();
        let p = self.p.clone();
        let mut props: Props = vec![
            (p.plane_type, config.type_.value()),
            (p.fb_id, 0),
            (p.in_fence_fd, -1i64 as u64),
            (p.crtc_id, 0),
            (p.crtc_x, 0),
            (p.crtc_y, 0),
            (p.crtc_w, 0),
            (p.crtc_h, 0),
            (p.src_x, 0),
            (p.src_y, 0),
            (p.src_w, 0),
            (p.src_h, 0),
        ];
        if !config.has_in_fence_fd {
            props.retain(|(prop, _)| *prop != p.in_fence_fd);
        }
        if p.in_formats != 0 && config.formats.iter().any(|(_, m)| !m.is_empty()) {
            let blob = self.add_blob(in_formats_blob(&config.formats), None);
            props.push((p.in_formats, blob as u64));
        }
        if config.has_fb_damage_clips {
            props.push((p.fb_damage_clips, 0));
        }
        let mut plane = Plane {
            id,
            index,
            config: config.clone(),
            props,
            rotation: 0,
            color_range: 0,
            hotspot_x: 0,
            hotspot_y: 0,
            in_fence: None,
        };
        if config.has_rotation {
            plane.rotation = self.add_prop("rotation", rotation_kind(), false, false);
            plane.props.push((plane.rotation, ROTATE_0));
        }
        if config.has_color_range {
            plane.color_range = self.add_prop("COLOR_RANGE", color_range_kind(), false, false);
            plane.props.push((plane.color_range, 0));
        }
        if config.has_hotspot {
            plane.hotspot_x = self.add_prop(
                "HOTSPOT_X",
                signed_range(i32::MIN as i64, i32::MAX as i64),
                false,
                true,
            );
            plane.hotspot_y = self.add_prop(
                "HOTSPOT_Y",
                signed_range(i32::MIN as i64, i32::MAX as i64),
                false,
                true,
            );
            plane.props.push((plane.hotspot_x, 0));
            plane.props.push((plane.hotspot_y, 0));
        }
        self.planes.push(plane);
    }

    fn create_crtc(&mut self, index: usize) {
        let id = self.alloc_id();
        let p = self.p.clone();
        let c = &self.config;
        let mut props: Props = vec![
            (p.active, 0),
            (p.mode_id, 0),
            (p.out_fence_ptr, 0),
            (p.vrr_enabled, 0),
        ];
        if p.degamma_lut != 0 {
            props.push((p.degamma_lut, 0));
            props.push((p.degamma_lut_size, c.degamma_size as u64));
        }
        if p.ctm != 0 {
            props.push((p.ctm, 0));
        }
        if p.gamma_lut != 0 {
            props.push((p.gamma_lut, 0));
            props.push((p.gamma_lut_size, c.gamma_size as u64));
        }
        let size = c.gamma_size as usize;
        let ramp: Vec<u16> = (0..size)
            .map(|i| {
                if size > 1 {
                    (i * 0xffff / (size - 1)) as u16
                } else {
                    0
                }
            })
            .collect();
        let bit = 1u32 << index;
        let primary = self.planes.iter().position(|pl| {
            pl.config.type_ == MockPlaneType::Primary && pl.config.possible_crtcs & bit != 0
        });
        self.crtcs.push(Crtc {
            id,
            index,
            props,
            primary,
            seq: 0,
            last_vblank_ns: 0,
            busy: false,
            events: Vec::new(),
            out_fences: Vec::new(),
            legacy_gamma: [ramp.clone(), ramp.clone(), ramp],
            cursor: None,
            cursor_pos: (0, 0),
        });
    }

    fn create_connector(&mut self, config: MockConnectorConfig) {
        let encoder_id = self.alloc_id();
        let encoder = self.encoders.len();
        self.encoders.push(Encoder {
            id: encoder_id,
            encoder_type: encoder_type_for(config.connector_type),
            possible_crtcs: config.possible_crtcs,
        });
        let id = self.alloc_id();
        let index = self.connectors.len();
        let type_id = self
            .connectors
            .iter()
            .filter(|c| c.config.connector_type == config.connector_type)
            .count() as u32
            + 1;
        let p = self.p.clone();
        let edid_blob = match (&config.edid, config.connected) {
            (Some(edid), true) => self.add_blob(edid.clone(), None),
            _ => 0,
        };
        let mut props: Props = vec![
            (p.edid, edid_blob as u64),
            (p.dpms, DRM_MODE_DPMS_OFF as u64),
        ];
        if config.link_status {
            props.push((p.link_status, DRM_MODE_LINK_STATUS_GOOD as u64));
        }
        props.push((p.non_desktop, u64::from(config.non_desktop)));
        if let Some(tile) = &config.tile {
            let blob = self.add_blob(tile.clone(), None);
            props.push((p.tile, blob as u64));
        }
        props.push((p.crtc_id, 0));
        let mut connector = Connector {
            id,
            index,
            config: config.clone(),
            type_id,
            encoder,
            props,
            connected: config.connected,
            hw_modes: if config.connected {
                config.modes.clone()
            } else {
                Vec::new()
            },
            probed_modes: if config.connected {
                config.modes.clone()
            } else {
                Vec::new()
            },
            max_bpc: 0,
            vrr_capable: 0,
            colorspace: 0,
        };
        if let Some(vrr) = config.vrr_capable {
            connector.vrr_capable = self.add_prop("vrr_capable", boolean(), true, false);
            connector
                .props
                .push((connector.vrr_capable, u64::from(vrr)));
        }
        if let Some((min, max)) = config.max_bpc {
            connector.max_bpc = self.add_prop("max bpc", range(min, max), false, false);
            connector.props.push((connector.max_bpc, max));
        }
        if config.colorspace {
            connector.colorspace = self.add_prop("Colorspace", colorspace_kind(), false, false);
            connector.props.push((connector.colorspace, 0));
        }
        if config.hdr_output_metadata {
            connector.props.push((p.hdr_output_metadata, 0));
        }
        if config.content_type {
            connector
                .props
                .push((p.content_type, DRM_MODE_CONTENT_TYPE_NO_DATA as u64));
        }
        if config.panel_orientation {
            connector.props.push((p.panel_orientation, 0));
        }
        self.connectors.push(connector);
    }

    // -----------------------------------------------------------------------
    // Lookups
    // -----------------------------------------------------------------------

    pub fn object(&self, id: u32) -> Option<Obj> {
        if id == 0 {
            return None;
        }
        if let Some(i) = self.crtcs.iter().position(|c| c.id == id) {
            return Some(Obj::Crtc(i));
        }
        if let Some(i) = self.planes.iter().position(|c| c.id == id) {
            return Some(Obj::Plane(i));
        }
        if let Some(i) = self.connectors.iter().position(|c| c.id == id) {
            return Some(Obj::Connector(i));
        }
        if let Some(i) = self.encoders.iter().position(|c| c.id == id) {
            return Some(Obj::Encoder(i));
        }
        if self.fbs.contains_key(&id) {
            return Some(Obj::Fb(id));
        }
        if self.blobs.contains_key(&id) {
            return Some(Obj::Blob(id));
        }
        if self.props.contains_key(&id) {
            return Some(Obj::Prop(id));
        }
        None
    }

    pub fn file_index_by_key(&self, key: FileKey) -> Option<usize> {
        self.files.iter().position(|f| f.key == key)
    }

    pub fn file_index(&self, id: u64) -> Option<usize> {
        self.files.iter().position(|f| f.id == id)
    }

    /// Whether the file may see `obj` (lessees see only their CRTCs,
    /// connectors and planes).
    pub fn holds(&self, file: &File, obj: Obj) -> bool {
        let Some(lessee) = file.lessee() else {
            return true;
        };
        let id = match obj {
            Obj::Crtc(i) => self.crtcs[i].id,
            Obj::Plane(i) => self.planes[i].id,
            Obj::Connector(i) => self.connectors[i].id,
            _ => return true,
        };
        self.leases
            .get(&lessee)
            .is_some_and(|l| !l.revoked && l.objects.contains(&id))
    }

    /// A CRTC mask in the file's view: lessees number only their CRTCs.
    pub fn filter_crtcs(&self, file: &File, mask: u32) -> u32 {
        if file.lessee().is_none() {
            return mask;
        }
        let mut out = 0;
        let mut count_out = 0;
        for (i, crtc) in self.crtcs.iter().enumerate() {
            if self.holds(file, Obj::Crtc(i)) {
                if mask & (1 << crtc.index) != 0 {
                    out |= 1 << count_out;
                }
                count_out += 1;
            }
        }
        out
    }

    /// Whether the file is the current DRM master (a lessee: while its lease
    /// stands and its lessor is master).
    pub fn is_master(&self, file: &File) -> bool {
        match file.node {
            MockNode::Primary => self.master == Some(file.id),
            MockNode::Render => false,
            MockNode::Lease(id) => self
                .leases
                .get(&id)
                .is_some_and(|l| !l.revoked && self.master == Some(l.lessor)),
        }
    }

    pub fn crtc_index(&self, id: u32) -> Option<usize> {
        self.crtcs.iter().position(|c| c.id == id)
    }

    pub fn prop_name(&self, id: u32) -> String {
        self.props
            .get(&id)
            .map(|p| p.name.clone())
            .unwrap_or_default()
    }

    /// The property values of a CRTC, plane or connector.
    pub fn obj_props(&self, obj: Obj) -> Option<&Props> {
        match obj {
            Obj::Crtc(i) => Some(&self.crtcs[i].props),
            Obj::Plane(i) => Some(&self.planes[i].props),
            Obj::Connector(i) => Some(&self.connectors[i].props),
            _ => None,
        }
    }

    /// The mode in a `MODE_ID` blob.
    pub fn blob_mode(&self, blob: u64) -> Option<DrmModeModeInfo> {
        let blob = self.blobs.get(&(blob as u32))?;
        from_bytes::<DrmModeModeInfo>(&blob.data)
    }

    // -----------------------------------------------------------------------
    // Lifetimes
    // -----------------------------------------------------------------------

    /// Every blob id a property refers to.
    fn referenced_blobs(&self) -> BTreeSet<u32> {
        let blob_props: BTreeSet<u32> = self
            .props
            .values()
            .filter(|p| p.kind == PropKind::Blob)
            .map(|p| p.id)
            .collect();
        let mut out = BTreeSet::new();
        let all = self
            .crtcs
            .iter()
            .map(|c| &c.props)
            .chain(self.planes.iter().map(|p| &p.props))
            .chain(self.connectors.iter().map(|c| &c.props));
        for props in all {
            for (p, v) in props {
                if *v != 0 && blob_props.contains(p) {
                    out.insert(*v as u32);
                }
            }
        }
        out
    }

    /// Frees blobs, framebuffers and buffer objects nothing refers to any more.
    pub fn collect_garbage(&mut self) {
        let used = self.referenced_blobs();
        self.blobs.retain(|id, b| !b.removable || used.contains(id));
        let scanned: BTreeSet<u32> = self
            .planes
            .iter()
            .filter_map(|p| pget(&p.props, self.p.fb_id))
            .map(|v| v as u32)
            .collect();
        self.fbs
            .retain(|id, fb| fb.owner.is_some() || scanned.contains(id));
        let mut used_bos: BTreeSet<u64> = BTreeSet::new();
        for f in &self.files {
            used_bos.extend(f.gem.values().copied());
        }
        for fb in self.fbs.values() {
            used_bos.extend(fb.bos.iter().flatten().copied());
        }
        for c in &self.crtcs {
            if let Some(cursor) = &c.cursor {
                used_bos.insert(cursor.bo);
            }
        }
        self.bos.retain(|id, _| used_bos.contains(id));
    }

    /// Reaps the open files whose client end is closed.
    pub fn reap(&mut self) {
        let closed: Vec<u64> = self
            .files
            .iter()
            .filter(|f| peer_closed(f.peer.as_fd()))
            .map(|f| f.id)
            .collect();
        for id in closed {
            self.close_file(id);
        }
    }

    /// What the kernel does when the last fd of an open file is closed.
    pub fn close_file(&mut self, id: u64) {
        let Some(index) = self.file_index(id) else {
            return;
        };
        let mut file = self.files.remove(index);
        drop(file.registration.take());
        if self.master == Some(id) {
            self.master = None;
        }
        if self.revoked_master == Some(id) {
            self.revoked_master = None;
        }
        if let Some(lessee) = file.lessee() {
            self.leases.remove(&lessee);
        }
        for lease in self.leases.values_mut() {
            if lease.lessor == id {
                lease.revoked = true;
            }
        }
        let owned: Vec<u32> = self
            .fbs
            .iter()
            .filter(|(_, fb)| fb.owner == Some(id))
            .map(|(id, _)| *id)
            .collect();
        for fb in owned {
            self.remove_fb(fb, true);
        }
        for blob in self.blobs.values_mut() {
            if blob.owner == Some(id) {
                blob.owner = None;
                blob.removable = true;
            }
        }
        for handle in file.syncobjs.values() {
            sync::syncobj_unref(*handle);
        }
        // A legacy cursor stays: its framebuffer belongs to the device.
        for crtc in &mut self.crtcs {
            crtc.events.retain(|e| e.file != id);
        }
        self.seq_requests.retain(|r| r.file != id);
        self.collect_garbage();
    }

    /// Removes framebuffer `fb_id` (`RMFB`, or the owner's close): planes
    /// that scan it out are disabled, and with a primary plane its CRTC and
    /// connectors. With `disable` false (`CLOSEFB`) scanout continues and
    /// the framebuffer lives on until no plane uses it.
    pub fn remove_fb(&mut self, fb_id: u32, disable: bool) {
        if !disable {
            if let Some(fb) = self.fbs.get_mut(&fb_id) {
                fb.owner = None;
            }
            self.collect_garbage();
            return;
        }
        let p = self.p.clone();
        let users: Vec<usize> = self
            .planes
            .iter()
            .enumerate()
            .filter(|(_, pl)| pget(&pl.props, p.fb_id) == Some(fb_id as u64))
            .map(|(i, _)| i)
            .collect();
        for plane in users {
            let crtc_id = pget(&self.planes[plane].props, p.crtc_id).unwrap_or(0) as u32;
            let props = &mut self.planes[plane].props;
            pset(props, p.fb_id, 0);
            pset(props, p.crtc_id, 0);
            if let Some(ci) = self.crtc_index(crtc_id)
                && self.crtcs[ci].primary == Some(plane)
            {
                pset(&mut self.crtcs[ci].props, p.active, 0);
                pset(&mut self.crtcs[ci].props, p.mode_id, 0);
                for c in &mut self.connectors {
                    if pget(&c.props, p.crtc_id) == Some(crtc_id as u64) {
                        pset(&mut c.props, p.crtc_id, 0);
                    }
                }
            }
        }
        self.fbs.remove(&fb_id);
        self.collect_garbage();
    }

    // -----------------------------------------------------------------------
    // Events
    // -----------------------------------------------------------------------

    fn event_time(&self) -> i64 {
        if self.config.caps.timestamp_monotonic {
            monotonic_ns()
        } else {
            realtime_ns()
        }
    }

    fn queue(&mut self, file: u64, bytes: Vec<u8>) -> bool {
        match self.file_index(file) {
            Some(i) => {
                self.files[i].backlog.push_back(bytes);
                true
            }
            None => false,
        }
    }

    /// Writes queued events to the sockets. Each message holds as many whole
    /// events as fit in [`EVENT_READ_SIZE`] bytes, so one read with libdrm's
    /// buffer returns them all, and no event is ever split.
    pub fn flush_events(&mut self) {
        for file in &mut self.files {
            while !file.backlog.is_empty() {
                let mut message = Vec::new();
                let mut count = 0;
                for event in &file.backlog {
                    if !message.is_empty() && message.len() + event.len() > EVENT_READ_SIZE {
                        break;
                    }
                    message.extend_from_slice(event);
                    count += 1;
                }
                if crate::user::send_packet(&file.peer, &message).is_err() {
                    break;
                }
                file.backlog.drain(..count);
            }
        }
    }

    fn vblank_event(
        type_: u32,
        user_data: u64,
        time_ns: i64,
        sequence: u64,
        crtc_id: u32,
    ) -> Vec<u8> {
        let event = DrmEventVblank {
            base: DrmEvent {
                type_,
                length: std::mem::size_of::<DrmEventVblank>() as u32,
            },
            user_data,
            tv_sec: (time_ns / 1_000_000_000) as u32,
            tv_usec: ((time_ns % 1_000_000_000) / 1000) as u32,
            sequence: sequence as u32,
            crtc_id,
        };
        struct_bytes(&event).to_vec()
    }

    /// One vblank on every active CRTC: completes pending flips (events,
    /// out-fences), then due sequence and vblank events.
    pub fn complete_page_flips(&mut self) -> usize {
        self.reap();
        let now = self.event_time();
        let p = self.p.clone();
        let crtc_in_event = self.config.caps.crtc_in_vblank_event;
        let mut count = 0;
        for ci in 0..self.crtcs.len() {
            let active = pget(&self.crtcs[ci].props, p.active) == Some(1);
            if active {
                self.crtcs[ci].seq += 1;
                self.crtcs[ci].last_vblank_ns = now;
            }
            let crtc = &mut self.crtcs[ci];
            let events = std::mem::take(&mut crtc.events);
            let fences = std::mem::take(&mut crtc.out_fences);
            crtc.busy = false;
            let (seq, id) = (crtc.seq, crtc.id);
            for event in events {
                let bytes = Inner::vblank_event(
                    DRM_EVENT_FLIP_COMPLETE,
                    event.user_data,
                    now,
                    seq,
                    if crtc_in_event { id } else { 0 },
                );
                if self.queue(event.file, bytes) {
                    count += 1;
                }
            }
            for fence in fences {
                sync::signal_fence(fence);
            }
        }
        let requests = std::mem::take(&mut self.seq_requests);
        for request in requests {
            let crtc = &self.crtcs[request.crtc];
            let active = pget(&crtc.props, p.active) == Some(1);
            if !active || crtc.seq < request.target {
                self.seq_requests.push(request);
                continue;
            }
            let bytes = if request.sequence_event {
                let event = DrmEventCrtcSequence {
                    base: DrmEvent {
                        type_: DRM_EVENT_CRTC_SEQUENCE,
                        length: std::mem::size_of::<DrmEventCrtcSequence>() as u32,
                    },
                    user_data: request.user_data,
                    time_ns: crtc.last_vblank_ns,
                    sequence: crtc.seq,
                };
                struct_bytes(&event).to_vec()
            } else {
                Inner::vblank_event(
                    DRM_EVENT_VBLANK,
                    request.user_data,
                    crtc.last_vblank_ns,
                    crtc.seq,
                    if crtc_in_event { crtc.id } else { 0 },
                )
            };
            if self.queue(request.file, bytes) {
                count += 1;
            }
        }
        self.flush_events();
        count
    }

    // -----------------------------------------------------------------------
    // Snapshot
    // -----------------------------------------------------------------------

    fn named(&self, props: &Props) -> BTreeMap<String, u64> {
        props
            .iter()
            .map(|(p, v)| (self.prop_name(*p), *v))
            .collect()
    }

    pub(crate) fn blob_data(&self, id: Option<u64>) -> Option<Vec<u8>> {
        let id = id.filter(|v| *v != 0)?;
        self.blobs.get(&(id as u32)).map(|b| b.data.clone())
    }

    pub fn snapshot(&self) -> MockState {
        let p = &self.p;
        let crtcs = self
            .crtcs
            .iter()
            .map(|c| {
                let mode_blob = pget(&c.props, p.mode_id).unwrap_or(0) as u32;
                MockCrtcState {
                    id: c.id,
                    index: c.index,
                    active: pget(&c.props, p.active) == Some(1),
                    enabled: mode_blob != 0,
                    mode_blob,
                    mode: self.blob_mode(mode_blob as u64),
                    gamma_lut: self
                        .blob_data(pget(&c.props, p.gamma_lut))
                        .map(|d| array_from_bytes(&d)),
                    degamma_lut: self
                        .blob_data(pget(&c.props, p.degamma_lut))
                        .map(|d| array_from_bytes(&d)),
                    ctm: self
                        .blob_data(pget(&c.props, p.ctm))
                        .and_then(|d| from_bytes(&d)),
                    vrr_enabled: pget(&c.props, p.vrr_enabled) == Some(1),
                    legacy_gamma: c.legacy_gamma.clone(),
                    sequence: c.seq,
                    last_vblank_ns: c.last_vblank_ns,
                    flip_pending: c.busy,
                    pending_events: c.events.len(),
                    cursor: c.cursor.as_ref().map(|k| MockCursorState {
                        handle: k.handle,
                        buffer: k.bo,
                        width: k.width,
                        height: k.height,
                        x: k.x,
                        y: k.y,
                        hot_x: k.hot_x,
                        hot_y: k.hot_y,
                    }),
                    props: self.named(&c.props),
                }
            })
            .collect();
        let planes = self
            .planes
            .iter()
            .map(|pl| {
                let g = |id: u32| pget(&pl.props, id).unwrap_or(0);
                MockPlaneState {
                    id: pl.id,
                    index: pl.index,
                    type_: pl.config.type_,
                    possible_crtcs: pl.config.possible_crtcs,
                    crtc_id: g(p.crtc_id) as u32,
                    fb_id: g(p.fb_id) as u32,
                    src: [g(p.src_x), g(p.src_y), g(p.src_w), g(p.src_h)],
                    crtc_rect: (
                        g(p.crtc_x) as i64 as i32,
                        g(p.crtc_y) as i64 as i32,
                        g(p.crtc_w) as u32,
                        g(p.crtc_h) as u32,
                    ),
                    rotation: pget(&pl.props, pl.rotation),
                    color_range: pget(&pl.props, pl.color_range),
                    in_fence: pl.in_fence.map(sync::fence_signaled),
                    damage_clips: self
                        .blob_data(pget(&pl.props, p.fb_damage_clips))
                        .map(|d| array_from_bytes(&d)),
                    hotspot: pget(&pl.props, pl.hotspot_x)
                        .map(|x| (x as i64 as i32, g(pl.hotspot_y) as i64 as i32)),
                    props: self.named(&pl.props),
                }
            })
            .collect();
        let connectors = self
            .connectors
            .iter()
            .map(|c| {
                let crtc_id = pget(&c.props, p.crtc_id).unwrap_or(0) as u32;
                MockConnectorState {
                    id: c.id,
                    index: c.index,
                    connector_type: c.config.connector_type,
                    connector_type_id: c.type_id,
                    name: format!(
                        "{}-{}",
                        drm_mode_get_connector_type_name(c.config.connector_type)
                            .unwrap_or("Unknown"),
                        c.type_id
                    ),
                    connected: c.connected,
                    crtc_id,
                    encoder_id: if crtc_id != 0 {
                        self.encoders[c.encoder].id
                    } else {
                        0
                    },
                    edid: self.blob_data(pget(&c.props, p.edid)),
                    modes: c.probed_modes.clone(),
                    dpms: pget(&c.props, p.dpms).unwrap_or(0),
                    link_status: pget(&c.props, p.link_status),
                    max_bpc: pget(&c.props, c.max_bpc),
                    colorspace: pget(&c.props, c.colorspace),
                    hdr_output_metadata: self
                        .blob_data(pget(&c.props, p.hdr_output_metadata))
                        .and_then(|d| from_bytes(&d)),
                    content_type: pget(&c.props, p.content_type),
                    vrr_capable: pget(&c.props, c.vrr_capable).map(|v| v == 1),
                    non_desktop: pget(&c.props, p.non_desktop) == Some(1),
                    props: self.named(&c.props),
                }
            })
            .collect();
        let encoders = self
            .encoders
            .iter()
            .enumerate()
            .map(|(i, e)| MockEncoderState {
                id: e.id,
                encoder_type: e.encoder_type,
                crtc_id: self
                    .connectors
                    .iter()
                    .find(|c| c.encoder == i)
                    .and_then(|c| pget(&c.props, p.crtc_id))
                    .unwrap_or(0) as u32,
                possible_crtcs: e.possible_crtcs,
            })
            .collect();
        let scanned: BTreeSet<u32> = self
            .planes
            .iter()
            .filter_map(|pl| pget(&pl.props, p.fb_id))
            .map(|v| v as u32)
            .collect();
        let framebuffers = self
            .fbs
            .iter()
            .map(|(id, fb)| MockFbState {
                id: *id,
                width: fb.width,
                height: fb.height,
                format: fb.format,
                modifier: fb.modifier,
                flags: fb.flags,
                handles: fb.handles,
                pitches: fb.pitches,
                offsets: fb.offsets,
                buffers: fb.bos,
                owner: fb.owner,
                in_use: scanned.contains(id),
            })
            .collect();
        let blobs = self
            .blobs
            .iter()
            .map(|(id, b)| MockBlobState {
                id: *id,
                data: b.data.clone(),
                owner: b.owner,
            })
            .collect();
        let leases = self
            .leases
            .iter()
            .map(|(id, l)| MockLeaseState {
                lessee_id: *id,
                lessor: l.lessor,
                lessee: l.file,
                objects: l.objects.iter().copied().collect(),
                revoked: l.revoked,
            })
            .collect();
        let buffers = self
            .bos
            .iter()
            .map(|(id, bo)| MockBufferState {
                id: *id,
                size: bo.size,
                dumb: bo.dumb,
                imported: bo.imported,
                handles: self
                    .files
                    .iter()
                    .flat_map(|f| {
                        f.gem
                            .iter()
                            .filter(|(_, b)| **b == *id)
                            .map(|(h, _)| (f.id, *h))
                    })
                    .collect(),
            })
            .collect();
        let syncobjs = self
            .files
            .iter()
            .flat_map(|f| {
                f.syncobjs.iter().map(|(h, id)| MockSyncobjState {
                    file: f.id,
                    handle: *h,
                    point: sync::syncobj_query(*id, 0),
                    last_submitted: sync::syncobj_query(
                        *id,
                        DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED,
                    ),
                })
            })
            .collect();
        let files = self
            .files
            .iter()
            .map(|f| MockFileState {
                id: f.id,
                node: f.node,
                master: self.is_master(f),
                authenticated: f.authenticated || self.is_master(f),
                atomic: f.atomic,
                universal_planes: f.universal_planes,
                cursor_plane_hotspot: f.cursor_hotspot,
                gem_handles: f.gem.keys().copied().collect(),
                backlog: f.backlog.len(),
            })
            .collect();
        MockState {
            crtcs,
            planes,
            connectors,
            encoders,
            framebuffers,
            blobs,
            leases,
            buffers,
            syncobjs,
            files,
            master: self.master,
            master_revoked: self.master_revoked,
        }
    }

    /// The refresh of the mode on CRTC `index`, in mHz (0 when off).
    pub fn crtc_refresh_mhz(&self, index: usize) -> u32 {
        let blob = pget(&self.crtcs[index].props, self.p.mode_id).unwrap_or(0);
        self.blob_mode(blob)
            .map(|m| mode_refresh_mhz(&m))
            .unwrap_or(0)
    }
}
