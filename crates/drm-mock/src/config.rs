// HyperWM (mock-drm). Mode timings
// follow the VESA Coordinated Video Timings standard (CVT 1.2, reduced
// blanking version 1); property names and enum values are those the kernel
// documents for KMS (include/uapi/drm/drm_mode.h and the KMS property
// documentation).

//! What a mock device looks like: driver, capabilities, CRTCs, planes and
//! connectors.

use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888,
    DRM_FORMAT_ARGB2101010, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_NV12, DRM_FORMAT_RGB565,
    DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010, DRM_FORMAT_XBGR16161616F, DRM_FORMAT_XRGB8888,
    DRM_FORMAT_XRGB2101010, DRM_MODE_CONNECTOR_DISPLAY_PORT, DRM_MODE_CONNECTOR_EDP,
    DRM_MODE_FLAG_NVSYNC, DRM_MODE_FLAG_PHSYNC, DRM_MODE_SUBPIXEL_UNKNOWN, DRM_MODE_TYPE_DRIVER,
    DRM_MODE_TYPE_PREFERRED, DrmModeModeInfo, I915_FORMAT_MOD_X_TILED,
};

use crate::edid::{self, EdidSpec};

/// Capabilities and client caps the device supports.
#[derive(Clone, Debug)]
pub struct MockCaps {
    /// `DRM_CAP_DUMB_BUFFER`.
    pub dumb_buffer: bool,
    /// `DRM_CAP_PRIME` import and export.
    pub prime_import: bool,
    pub prime_export: bool,
    /// `DRM_CLIENT_CAP_ATOMIC` may be set.
    pub atomic: bool,
    /// `DRM_CLIENT_CAP_UNIVERSAL_PLANES` may be set.
    pub universal_planes: bool,
    /// `DRM_CAP_ADDFB2_MODIFIERS`.
    pub addfb2_modifiers: bool,
    /// `DRM_CAP_ASYNC_PAGE_FLIP` and `DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP`.
    pub async_page_flip: bool,
    pub atomic_async_page_flip: bool,
    /// `DRM_CAP_TIMESTAMP_MONOTONIC`.
    pub timestamp_monotonic: bool,
    /// `DRM_CAP_CRTC_IN_VBLANK_EVENT`.
    pub crtc_in_vblank_event: bool,
    /// `DRM_CAP_CURSOR_WIDTH` and `DRM_CAP_CURSOR_HEIGHT`.
    pub cursor_width: u64,
    pub cursor_height: u64,
    /// `DRM_CAP_SYNCOBJ` and `DRM_CAP_SYNCOBJ_TIMELINE`.
    pub syncobj: bool,
    pub syncobj_timeline: bool,
    /// `DRM_CLIENT_CAP_CURSOR_PLANE_HOTSPOT` may be set (a virtualized
    /// driver: its cursor planes are hidden from atomic clients that do not
    /// set the cap).
    pub cursor_plane_hotspot: bool,
    /// `DRM_CAP_PAGE_FLIP_TARGET`.
    pub page_flip_target: bool,
    /// `DRM_CAP_DUMB_PREFERRED_DEPTH` and `DRM_CAP_DUMB_PREFER_SHADOW`.
    pub dumb_preferred_depth: u64,
    pub dumb_prefer_shadow: bool,
    /// Whether `DRM_IOCTL_MODE_CREATE_LEASE` accepts an empty object list
    /// (older kernels answer `EINVAL`).
    pub empty_lease: bool,
}

impl Default for MockCaps {
    /// A modern atomic driver: every capability on, 64x64 cursors, no
    /// cursor hotspots.
    fn default() -> Self {
        MockCaps {
            dumb_buffer: true,
            prime_import: true,
            prime_export: true,
            atomic: true,
            universal_planes: true,
            addfb2_modifiers: true,
            async_page_flip: true,
            atomic_async_page_flip: true,
            timestamp_monotonic: true,
            crtc_in_vblank_event: true,
            cursor_width: 64,
            cursor_height: 64,
            syncobj: true,
            syncobj_timeline: true,
            cursor_plane_hotspot: false,
            page_flip_target: true,
            dumb_preferred_depth: 24,
            dumb_prefer_shadow: false,
            empty_lease: true,
        }
    }
}

/// The type of a plane (`type` property).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockPlaneType {
    Overlay,
    Primary,
    Cursor,
}

impl MockPlaneType {
    /// The value of the `type` property (`DRM_PLANE_TYPE_*`).
    pub fn value(self) -> u64 {
        match self {
            MockPlaneType::Overlay => hyperwm_drm::DRM_PLANE_TYPE_OVERLAY,
            MockPlaneType::Primary => hyperwm_drm::DRM_PLANE_TYPE_PRIMARY,
            MockPlaneType::Cursor => hyperwm_drm::DRM_PLANE_TYPE_CURSOR,
        }
    }
}

/// One plane.
#[derive(Clone, Debug)]
pub struct MockPlaneConfig {
    pub type_: MockPlaneType,
    /// Bit mask of CRTC indices.
    pub possible_crtcs: u32,
    /// Formats with their modifiers (`IN_FORMATS`); an empty modifier list
    /// leaves the format out of `IN_FORMATS` (it is then usable without
    /// modifiers only).
    pub formats: Vec<(u32, Vec<u64>)>,
    /// Whether the plane has the optional properties.
    pub has_rotation: bool,
    pub has_in_fence_fd: bool,
    pub has_fb_damage_clips: bool,
    pub has_color_range: bool,
    pub has_hotspot: bool,
    /// Whether the plane may be positioned and scaled freely on its CRTC.
    /// `false` is a plane whose driver checks it with
    /// `drm_atomic_helper_check_plane_state(..., DRM_PLANE_NO_SCALING,
    /// DRM_PLANE_NO_SCALING, can_position = false, ...)` (virtio-gpu's and the
    /// simple display pipes' primary planes): a visible plane must cover the
    /// whole mode of its CRTC at 1:1 scale, otherwise the commit fails
    /// (`EINVAL`, or `ERANGE` for a scaled plane).
    pub can_position: bool,
}

impl MockPlaneConfig {
    /// A primary plane for the CRTCs in `possible_crtcs` with the usual
    /// RGB formats (linear and X-tiled; the 16-bit float formats linear only).
    pub fn primary(possible_crtcs: u32) -> MockPlaneConfig {
        let tiled = vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED];
        let linear = vec![DRM_FORMAT_MOD_LINEAR];
        MockPlaneConfig {
            type_: MockPlaneType::Primary,
            possible_crtcs,
            formats: vec![
                (DRM_FORMAT_XRGB8888, tiled.clone()),
                (DRM_FORMAT_ARGB8888, tiled.clone()),
                (DRM_FORMAT_XBGR8888, tiled.clone()),
                (DRM_FORMAT_ABGR8888, tiled.clone()),
                (DRM_FORMAT_XRGB2101010, tiled.clone()),
                (DRM_FORMAT_ARGB2101010, tiled.clone()),
                (DRM_FORMAT_XBGR2101010, tiled.clone()),
                (DRM_FORMAT_ABGR2101010, tiled),
                (DRM_FORMAT_RGB565, linear.clone()),
                (DRM_FORMAT_XBGR16161616F, linear.clone()),
                (DRM_FORMAT_ABGR16161616F, linear),
            ],
            has_rotation: true,
            has_in_fence_fd: true,
            has_fb_damage_clips: true,
            has_color_range: false,
            has_hotspot: false,
            can_position: true,
        }
    }

    /// A cursor plane (ARGB8888, linear) for the CRTCs in `possible_crtcs`.
    pub fn cursor(possible_crtcs: u32) -> MockPlaneConfig {
        MockPlaneConfig {
            type_: MockPlaneType::Cursor,
            possible_crtcs,
            formats: vec![(DRM_FORMAT_ARGB8888, vec![DRM_FORMAT_MOD_LINEAR])],
            has_rotation: false,
            has_in_fence_fd: true,
            has_fb_damage_clips: false,
            has_color_range: false,
            has_hotspot: false,
            can_position: true,
        }
    }

    /// An overlay plane with RGB and NV12 formats (linear) and a
    /// `COLOR_RANGE` property.
    pub fn overlay(possible_crtcs: u32) -> MockPlaneConfig {
        let linear = vec![DRM_FORMAT_MOD_LINEAR];
        MockPlaneConfig {
            type_: MockPlaneType::Overlay,
            possible_crtcs,
            formats: vec![
                (DRM_FORMAT_XRGB8888, linear.clone()),
                (DRM_FORMAT_ARGB8888, linear.clone()),
                (DRM_FORMAT_NV12, linear),
            ],
            has_rotation: true,
            has_in_fence_fd: true,
            has_fb_damage_clips: true,
            has_color_range: true,
            has_hotspot: false,
            can_position: true,
        }
    }
}

/// One connector (with its encoder).
#[derive(Clone, Debug)]
pub struct MockConnectorConfig {
    /// `DRM_MODE_CONNECTOR_*`.
    pub connector_type: u32,
    pub connected: bool,
    pub edid: Option<Vec<u8>>,
    pub modes: Vec<DrmModeModeInfo>,
    /// Physical size in millimetres.
    pub mm_width: u32,
    pub mm_height: u32,
    /// `DRM_MODE_SUBPIXEL_*`.
    pub subpixel: u32,
    /// Bit mask of CRTC indices its encoder can drive.
    pub possible_crtcs: u32,
    /// Optional properties; `None` leaves the property out. `vrr_capable`
    /// is the value of the immutable `vrr_capable` property, `max_bpc` the
    /// range of `max bpc`.
    pub vrr_capable: Option<bool>,
    pub max_bpc: Option<(u64, u64)>,
    /// Whether the connector has a `Colorspace` property.
    pub colorspace: bool,
    /// Whether the connector has an `HDR_OUTPUT_METADATA` property.
    pub hdr_output_metadata: bool,
    /// Whether the connector has a `content type` property.
    pub content_type: bool,
    /// The value of the immutable `non-desktop` property.
    pub non_desktop: bool,
    /// Whether the connector has a `link-status` property.
    pub link_status: bool,
    /// Whether the connector has a `panel orientation` property ("Normal").
    pub panel_orientation: bool,
    /// The contents of the `TILE` blob (`group:single:h_tiles:v_tiles:h_loc:v_loc:w:h`).
    pub tile: Option<Vec<u8>>,
}

impl MockConnectorConfig {
    /// A connected connector of `connector_type` showing `modes` (the first
    /// is marked preferred), with an EDID describing a monitor of that
    /// size; `link-status`, `content type` and `Colorspace` present.
    pub fn connected(
        connector_type: u32,
        modes: Vec<DrmModeModeInfo>,
        mm: (u32, u32),
    ) -> MockConnectorConfig {
        let mut modes = modes;
        if let Some(first) = modes.first_mut() {
            first.type_ |= DRM_MODE_TYPE_PREFERRED;
        }
        let spec = EdidSpec {
            manufacturer: "HWM".into(),
            product_code: 0x1000 + connector_type as u16,
            serial: 1,
            name: "Mock Monitor".into(),
            serial_string: "MOCK0001".into(),
            width_mm: mm.0,
            height_mm: mm.1,
            timings: modes
                .iter()
                .map(|m| (m.hdisplay as u32, m.vdisplay as u32, mode_refresh_mhz(m)))
                .collect(),
            vrr_range: None,
            hdr: None,
            bt2020: false,
            chromaticity: edid::SRGB_CHROMATICITY,
        };
        MockConnectorConfig {
            connector_type,
            connected: true,
            edid: Some(edid::build(&spec)),
            modes,
            mm_width: mm.0,
            mm_height: mm.1,
            subpixel: DRM_MODE_SUBPIXEL_UNKNOWN,
            possible_crtcs: 1,
            vrr_capable: None,
            max_bpc: None,
            colorspace: true,
            hdr_output_metadata: false,
            content_type: true,
            non_desktop: false,
            link_status: true,
            panel_orientation: false,
            tile: None,
        }
    }

    /// A disconnected connector of `connector_type` (no EDID, no modes).
    pub fn disconnected(connector_type: u32) -> MockConnectorConfig {
        let mut config = MockConnectorConfig::connected(connector_type, Vec::new(), (0, 0));
        config.connected = false;
        config.edid = None;
        config
    }
}

/// A whole device.
#[derive(Clone, Debug)]
pub struct MockDrmConfig {
    /// The driver name `DRM_IOCTL_VERSION` reports (`i915`, `amdgpu`,
    /// `nvidia-drm`, `evdi`, ... to exercise driver detection).
    pub driver: String,
    pub driver_version: (i32, i32, i32),
    /// The date and description `DRM_IOCTL_VERSION` reports.
    pub driver_date: String,
    pub driver_desc: String,
    /// Minor of the primary node (`cardN` is minor N).
    pub primary_minor: u32,
    /// Minor of the render node (`renderD128` is minor 128), if any.
    pub render_minor: Option<u32>,
    pub caps: MockCaps,
    /// Number of CRTCs (each with `ACTIVE`, `MODE_ID`, `OUT_FENCE_PTR`,
    /// `VRR_ENABLED`, and the colour management properties below).
    pub crtcs: usize,
    /// Legacy gamma size of each CRTC, also its `GAMMA_LUT_SIZE`; 0 leaves
    /// out `GAMMA_LUT` and `GAMMA_LUT_SIZE`.
    pub gamma_size: u32,
    /// `DEGAMMA_LUT_SIZE` of each CRTC; 0 leaves out `DEGAMMA_LUT` and
    /// `DEGAMMA_LUT_SIZE`.
    pub degamma_size: u32,
    /// Whether each CRTC has a `CTM` property.
    pub ctm: bool,
    pub planes: Vec<MockPlaneConfig>,
    pub connectors: Vec<MockConnectorConfig>,
    /// `max_width`/`max_height` of `DRM_IOCTL_MODE_GETRESOURCES`, the
    /// largest framebuffer the device accepts.
    pub max_width: u32,
    pub max_height: u32,
    /// The row alignment in bytes of dumb buffers (`pitch` is a multiple).
    pub dumb_pitch_alignment: u32,
}

impl Default for MockDrmConfig {
    /// An `i915` device with card0 and renderD128, default caps, no CRTCs,
    /// planes or connectors.
    fn default() -> Self {
        MockDrmConfig {
            driver: "i915".into(),
            driver_version: (1, 6, 0),
            driver_date: "20230929".into(),
            driver_desc: "Intel Graphics".into(),
            primary_minor: 0,
            render_minor: Some(128),
            caps: MockCaps::default(),
            crtcs: 0,
            gamma_size: 1024,
            degamma_size: 1024,
            ctm: true,
            planes: Vec::new(),
            connectors: Vec::new(),
            max_width: 16384,
            max_height: 16384,
            dumb_pitch_alignment: 64,
        }
    }
}

impl MockDrmConfig {
    /// One CRTC with a primary and a cursor plane, and one connected 1920x1080@60 eDP panel.
    pub fn single_output() -> MockDrmConfig {
        let mut edp = MockConnectorConfig::connected(
            DRM_MODE_CONNECTOR_EDP,
            vec![cvt_rb_mode(1920, 1080, 60)],
            (344, 194),
        );
        edp.max_bpc = Some((6, 10));
        edp.panel_orientation = true;
        MockDrmConfig {
            crtcs: 1,
            planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
            connectors: vec![edp],
            ..MockDrmConfig::default()
        }
    }

    /// Two CRTCs, two connected outputs (eDP 1920x1080@60, DP 2560x1440@144 with VRR and HDR).
    pub fn dual_output() -> MockDrmConfig {
        let mut edp = MockConnectorConfig::connected(
            DRM_MODE_CONNECTOR_EDP,
            vec![cvt_rb_mode(1920, 1080, 60)],
            (344, 194),
        );
        edp.max_bpc = Some((6, 10));
        edp.panel_orientation = true;
        edp.possible_crtcs = 0b11;

        let dp_modes = vec![
            cvt_rb_mode(2560, 1440, 144),
            cvt_rb_mode(2560, 1440, 60),
            cvt_rb_mode(1920, 1080, 60),
        ];
        let mut dp =
            MockConnectorConfig::connected(DRM_MODE_CONNECTOR_DISPLAY_PORT, dp_modes, (597, 336));
        dp.possible_crtcs = 0b11;
        dp.vrr_capable = Some(true);
        dp.max_bpc = Some((8, 12));
        dp.hdr_output_metadata = true;
        let spec = EdidSpec {
            manufacturer: "HWM".into(),
            product_code: 0x2710,
            serial: 2,
            name: "Mock HDR DP".into(),
            serial_string: "MOCK0002".into(),
            width_mm: 597,
            height_mm: 336,
            timings: dp
                .modes
                .iter()
                .map(|m| (m.hdisplay as u32, m.vdisplay as u32, mode_refresh_mhz(m)))
                .collect(),
            vrr_range: Some((48, 144)),
            hdr: Some((600.0, 400.0, 0.05)),
            bt2020: true,
            chromaticity: edid::BT2020_CHROMATICITY,
        };
        dp.edid = Some(edid::build(&spec));

        MockDrmConfig {
            crtcs: 2,
            planes: vec![
                MockPlaneConfig::primary(0b01),
                MockPlaneConfig::cursor(0b01),
                MockPlaneConfig::primary(0b10),
                MockPlaneConfig::cursor(0b10),
                MockPlaneConfig::overlay(0b11),
            ],
            connectors: vec![edp, dp],
            ..MockDrmConfig::default()
        }
    }
}

/// The refresh rate of `mode` in mHz, from its clock and totals.
pub fn mode_refresh_mhz(mode: &DrmModeModeInfo) -> u32 {
    let total = mode.htotal as u64 * mode.vtotal as u64;
    if total == 0 {
        return 0;
    }
    ((mode.clock as u64 * 1_000_000 + total / 2) / total) as u32
}

/// The vertical sync width CVT assigns to an aspect ratio (CVT 1.2,
/// table 3-2): 4:3 -> 4, 16:9 -> 5, 16:10 -> 6, 5:4 and 15:9 -> 7, others 10.
fn cvt_vsync_width(h: u32, v: u32) -> u32 {
    if v * 4 == h * 3 {
        4
    } else if v * 16 == h * 9 {
        5
    } else if v * 16 == h * 10 {
        6
    } else if v * 5 == h * 4 || v * 15 == h * 9 {
        7
    } else {
        10
    }
}

/// A mode with CVT reduced blanking (version 1) timings for `h`x`v` at
/// `refresh_hz`, as the VESA CVT 1.2 formula computes them: 160 pixels of
/// horizontal blanking (48 front porch, 32 sync), at least 460 us of vertical
/// blanking (3 lines front porch, the aspect's sync width, at least 6 lines
/// back porch), the pixel clock rounded down to 0.25 MHz, +hsync -vsync.
/// The mode is named `"{h}x{v}"` and typed `DRM_MODE_TYPE_DRIVER`.
pub fn cvt_rb_mode(h: u32, v: u32, refresh_hz: u32) -> DrmModeModeInfo {
    const RB_H_BLANK: u32 = 160;
    const RB_H_SYNC: u32 = 32;
    const RB_MIN_V_BLANK_US: f64 = 460.0;
    const RB_V_FPORCH: u32 = 3;
    const MIN_V_BPORCH: u32 = 6;
    const CLOCK_STEP_MHZ: f64 = 0.25;

    let h_pixels = h / 8 * 8;
    let v_sync = cvt_vsync_width(h, v);
    let h_period_est = (1_000_000.0 / refresh_hz as f64 - RB_MIN_V_BLANK_US) / v as f64;
    let vbi_lines = (RB_MIN_V_BLANK_US / h_period_est).floor() as u32 + 1;
    let act_vbi_lines = vbi_lines.max(RB_V_FPORCH + v_sync + MIN_V_BPORCH);
    let total_v = act_vbi_lines + v;
    let total_h = h_pixels + RB_H_BLANK;
    let clock_mhz = CLOCK_STEP_MHZ
        * ((refresh_hz as f64 * total_v as f64 * total_h as f64 / 1_000_000.0) / CLOCK_STEP_MHZ)
            .floor();
    let clock_khz = (clock_mhz * 1000.0).round() as u32;

    let hsync_start = h_pixels + RB_H_BLANK / 2 - RB_H_SYNC;
    let vsync_start = v + RB_V_FPORCH;
    let mut mode = DrmModeModeInfo {
        clock: clock_khz,
        hdisplay: h_pixels as u16,
        hsync_start: hsync_start as u16,
        hsync_end: (hsync_start + RB_H_SYNC) as u16,
        htotal: total_h as u16,
        hskew: 0,
        vdisplay: v as u16,
        vsync_start: vsync_start as u16,
        vsync_end: (vsync_start + v_sync) as u16,
        vtotal: total_v as u16,
        vscan: 0,
        vrefresh: 0,
        flags: DRM_MODE_FLAG_PHSYNC | DRM_MODE_FLAG_NVSYNC,
        type_: DRM_MODE_TYPE_DRIVER,
        name: [0; 32],
    };
    mode.vrefresh = (mode_refresh_mhz(&mode) + 500) / 1000;
    let name = format!("{h_pixels}x{v}");
    let len = name.len().min(31);
    mode.name[..len].copy_from_slice(&name.as_bytes()[..len]);
    mode
}
