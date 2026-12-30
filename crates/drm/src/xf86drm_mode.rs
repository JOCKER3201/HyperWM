// libdrm's mode setting API (xf86drmMode.c / xf86drmMode.h, MIT, see
// LICENSES/libdrm-MIT.txt) on the kernel uapi ioctls.
//
// PORT: C returns heap pointers that the caller frees with drmModeFree*; here
// every function returns an owned struct and the free functions do not exist.
// PORT: a NULL return or a negative errno is `Err(io::Error)`.

use std::io;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};

use rustix::io::Errno;

use crate::ioctl::drm_ioctl;
use crate::uapi::*;
use crate::xf86drm::{buf_ptr, c_str_lossy, errno_error};

/// How often a count-then-fill sequence is repeated when the kernel's counts
/// grow between the two calls (hotplug), before giving up.
const MAX_RETRIES: usize = 16;

fn einval() -> io::Error {
    errno_error(Errno::INVAL)
}

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

/// `drmModeRes`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModeRes {
    pub fbs: Vec<u32>,
    pub crtcs: Vec<u32>,
    pub connectors: Vec<u32>,
    pub encoders: Vec<u32>,
    pub min_width: u32,
    pub max_width: u32,
    pub min_height: u32,
    pub max_height: u32,
}

/// `drmModeGetResources`.
pub fn drm_mode_get_resources(fd: impl AsFd) -> io::Result<DrmModeRes> {
    let fd = fd.as_fd();
    for _ in 0..MAX_RETRIES {
        let mut res = DrmModeCardRes::default();
        // SAFETY: `DrmModeCardRes` is the argument of DRM_IOCTL_MODE_GETRESOURCES;
        // all counts are zero so the kernel only reports them.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut res)? };

        let mut fbs = vec![0u32; res.count_fbs as usize];
        let mut crtcs = vec![0u32; res.count_crtcs as usize];
        let mut connectors = vec![0u32; res.count_connectors as usize];
        let mut encoders = vec![0u32; res.count_encoders as usize];
        res.fb_id_ptr = buf_ptr(&mut fbs);
        res.crtc_id_ptr = buf_ptr(&mut crtcs);
        res.connector_id_ptr = buf_ptr(&mut connectors);
        res.encoder_id_ptr = buf_ptr(&mut encoders);
        let counts = (fbs.len(), crtcs.len(), connectors.len(), encoders.len());
        // SAFETY: every pointer is valid for the count stored next to it.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut res)? };

        // The counts grew between the calls: start over.
        if res.count_fbs as usize > counts.0
            || res.count_crtcs as usize > counts.1
            || res.count_connectors as usize > counts.2
            || res.count_encoders as usize > counts.3
        {
            continue;
        }
        fbs.truncate(res.count_fbs as usize);
        crtcs.truncate(res.count_crtcs as usize);
        connectors.truncate(res.count_connectors as usize);
        encoders.truncate(res.count_encoders as usize);
        return Ok(DrmModeRes {
            fbs,
            crtcs,
            connectors,
            encoders,
            min_width: res.min_width,
            max_width: res.max_width,
            min_height: res.min_height,
            max_height: res.max_height,
        });
    }
    Err(errno_error(Errno::AGAIN))
}

// ---------------------------------------------------------------------------
// CRTCs
// ---------------------------------------------------------------------------

/// `drmModeCrtc`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeCrtcInfo {
    pub crtc_id: u32,
    pub buffer_id: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub mode_valid: bool,
    pub mode: DrmModeModeInfo,
    pub gamma_size: u32,
}

/// `drmModeGetCrtc`.
pub fn drm_mode_get_crtc(fd: impl AsFd, crtc_id: u32) -> io::Result<DrmModeCrtcInfo> {
    let mut crtc = DrmModeCrtc {
        crtc_id,
        ..Default::default()
    };
    // SAFETY: `DrmModeCrtc` is the argument of DRM_IOCTL_MODE_GETCRTC.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETCRTC, &mut crtc)? };
    Ok(DrmModeCrtcInfo {
        crtc_id: crtc.crtc_id,
        x: crtc.x,
        y: crtc.y,
        mode: crtc.mode,
        buffer_id: crtc.fb_id,
        width: crtc.mode.hdisplay as u32,
        height: crtc.mode.vdisplay as u32,
        mode_valid: crtc.mode_valid != 0,
        gamma_size: crtc.gamma_size,
    })
}

/// `drmModeSetCrtc`. A `None` mode disables the CRTC.
pub fn drm_mode_set_crtc(
    fd: impl AsFd,
    crtc_id: u32,
    buffer_id: u32,
    x: u32,
    y: u32,
    connectors: &[u32],
    mode: Option<&DrmModeModeInfo>,
) -> io::Result<()> {
    let mut crtc = DrmModeCrtc {
        count_connectors: connectors.len() as u32,
        set_connectors_ptr: if connectors.is_empty() {
            0
        } else {
            user_ptr(connectors.as_ptr())
        },
        crtc_id,
        fb_id: buffer_id,
        x,
        y,
        mode_valid: mode.is_some() as u32,
        ..Default::default()
    };
    if let Some(mode) = mode {
        crtc.mode = *mode;
    }
    // SAFETY: `DrmModeCrtc` is the argument of DRM_IOCTL_MODE_SETCRTC and
    // `set_connectors_ptr` is valid for `count_connectors` ids (read only).
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_SETCRTC, &mut crtc) }
}

/// `drmModeSetCursor`: sets (or, with handle 0, hides) the legacy cursor.
pub fn drm_mode_set_cursor(
    fd: impl AsFd,
    crtc_id: u32,
    bo_handle: u32,
    width: u32,
    height: u32,
) -> io::Result<()> {
    let mut arg = DrmModeCursor {
        flags: DRM_MODE_CURSOR_BO,
        crtc_id,
        width,
        height,
        handle: bo_handle,
        ..Default::default()
    };
    // SAFETY: `DrmModeCursor` is the argument of DRM_IOCTL_MODE_CURSOR.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CURSOR, &mut arg) }
}

/// `drmModeSetCursor2`: [`drm_mode_set_cursor`] with a hotspot.
pub fn drm_mode_set_cursor2(
    fd: impl AsFd,
    crtc_id: u32,
    bo_handle: u32,
    width: u32,
    height: u32,
    hot_x: i32,
    hot_y: i32,
) -> io::Result<()> {
    let mut arg = DrmModeCursor2 {
        flags: DRM_MODE_CURSOR_BO,
        crtc_id,
        width,
        height,
        handle: bo_handle,
        hot_x,
        hot_y,
        ..Default::default()
    };
    // SAFETY: `DrmModeCursor2` is the argument of DRM_IOCTL_MODE_CURSOR2.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CURSOR2, &mut arg) }
}

/// `drmModeMoveCursor`.
pub fn drm_mode_move_cursor(fd: impl AsFd, crtc_id: u32, x: i32, y: i32) -> io::Result<()> {
    let mut arg = DrmModeCursor {
        flags: DRM_MODE_CURSOR_MOVE,
        crtc_id,
        x,
        y,
        ..Default::default()
    };
    // SAFETY: `DrmModeCursor` is the argument of DRM_IOCTL_MODE_CURSOR.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CURSOR, &mut arg) }
}

// ---------------------------------------------------------------------------
// Encoders and connectors
// ---------------------------------------------------------------------------

/// `drmModeEncoder`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeEncoder {
    pub encoder_id: u32,
    pub encoder_type: u32,
    pub crtc_id: u32,
    pub possible_crtcs: u32,
    pub possible_clones: u32,
}

/// `drmModeGetEncoder`.
pub fn drm_mode_get_encoder(fd: impl AsFd, encoder_id: u32) -> io::Result<DrmModeEncoder> {
    let mut enc = DrmModeGetEncoder {
        encoder_id,
        ..Default::default()
    };
    // SAFETY: `DrmModeGetEncoder` is the argument of DRM_IOCTL_MODE_GETENCODER.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETENCODER, &mut enc)? };
    Ok(DrmModeEncoder {
        encoder_id: enc.encoder_id,
        encoder_type: enc.encoder_type,
        crtc_id: enc.crtc_id,
        possible_crtcs: enc.possible_crtcs,
        possible_clones: enc.possible_clones,
    })
}

/// `drmModeConnector`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModeConnector {
    pub connector_id: u32,
    /// Encoder currently connected to.
    pub encoder_id: u32,
    pub connector_type: u32,
    pub connector_type_id: u32,
    /// `DRM_MODE_CONNECTED`, `DRM_MODE_DISCONNECTED` or `DRM_MODE_UNKNOWNCONNECTION`.
    pub connection: u32,
    /// Width in millimeters.
    pub mm_width: u32,
    /// Height in millimeters.
    pub mm_height: u32,
    /// `DRM_MODE_SUBPIXEL_*`.
    pub subpixel: u32,
    pub modes: Vec<DrmModeModeInfo>,
    /// Property ids.
    pub props: Vec<u32>,
    /// Property values, parallel to `props`.
    pub prop_values: Vec<u64>,
    /// Possible encoders.
    pub encoders: Vec<u32>,
}

fn get_connector(fd: impl AsFd, connector_id: u32, probe: bool) -> io::Result<DrmModeConnector> {
    let fd = fd.as_fd();
    // A non-probing query must pass a non-zero mode count with a buffer:
    // with count_modes == 0 the kernel forces a connector probe.
    let mut dummy = [DrmModeModeInfo::default(); 1];
    let mut conn = DrmModeGetConnector {
        connector_id,
        ..Default::default()
    };
    if !probe {
        conn.count_modes = 1;
        conn.modes_ptr = user_ptr(dummy.as_mut_ptr());
    }
    // SAFETY: `DrmModeGetConnector` is the argument of DRM_IOCTL_MODE_GETCONNECTOR;
    // the (optional) mode buffer holds one mode as `count_modes` says.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETCONNECTOR, &mut conn)? };

    for _ in 0..MAX_RETRIES {
        let mut props = vec![0u32; conn.count_props as usize];
        let mut prop_values = vec![0u64; conn.count_props as usize];
        let mut encoders = vec![0u32; conn.count_encoders as usize];
        let mut modes =
            vec![DrmModeModeInfo::default(); (conn.count_modes as usize).max(usize::from(!probe))];
        conn.props_ptr = buf_ptr(&mut props);
        conn.prop_values_ptr = buf_ptr(&mut prop_values);
        conn.encoders_ptr = buf_ptr(&mut encoders);
        conn.modes_ptr = buf_ptr(&mut modes);
        conn.count_modes = modes.len() as u32;
        let counts = (props.len(), encoders.len(), conn.count_modes as usize);
        // SAFETY: every pointer is valid for the count stored next to it.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETCONNECTOR, &mut conn)? };

        if conn.count_props as usize > counts.0
            || conn.count_encoders as usize > counts.1
            || conn.count_modes as usize > counts.2
        {
            continue;
        }
        props.truncate(conn.count_props as usize);
        prop_values.truncate(conn.count_props as usize);
        encoders.truncate(conn.count_encoders as usize);
        modes.truncate(conn.count_modes as usize);
        return Ok(DrmModeConnector {
            connector_id: conn.connector_id,
            encoder_id: conn.encoder_id,
            connector_type: conn.connector_type,
            connector_type_id: conn.connector_type_id,
            connection: conn.connection,
            mm_width: conn.mm_width,
            mm_height: conn.mm_height,
            subpixel: conn.subpixel,
            modes,
            props,
            prop_values,
            encoders,
        });
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeGetConnector`: forces a probe of the connector.
pub fn drm_mode_get_connector(fd: impl AsFd, connector_id: u32) -> io::Result<DrmModeConnector> {
    get_connector(fd, connector_id, true)
}

/// `drmModeGetConnectorCurrent`: the connector's current state, without a probe.
pub fn drm_mode_get_connector_current(
    fd: impl AsFd,
    connector_id: u32,
) -> io::Result<DrmModeConnector> {
    get_connector(fd, connector_id, false)
}

/// `drmModeConnectorGetPossibleCrtcs`: the union of the `possible_crtcs`
/// masks of the connector's encoders; 0 when an encoder cannot be queried.
pub fn drm_mode_connector_get_possible_crtcs(fd: impl AsFd, connector: &DrmModeConnector) -> u32 {
    let fd = fd.as_fd();
    let mut possible_crtcs = 0;
    for &id in &connector.encoders {
        match drm_mode_get_encoder(fd, id) {
            Ok(encoder) => possible_crtcs |= encoder.possible_crtcs,
            Err(_) => return 0,
        }
    }
    possible_crtcs
}

/// `drmModeGetConnectorTypeName`: the name of a connector type ("DP",
/// "HDMI-A", ...), `None` for an unknown type.
pub fn drm_mode_get_connector_type_name(connector_type: u32) -> Option<&'static str> {
    Some(match connector_type {
        DRM_MODE_CONNECTOR_UNKNOWN => "Unknown",
        DRM_MODE_CONNECTOR_VGA => "VGA",
        DRM_MODE_CONNECTOR_DVII => "DVI-I",
        DRM_MODE_CONNECTOR_DVID => "DVI-D",
        DRM_MODE_CONNECTOR_DVIA => "DVI-A",
        DRM_MODE_CONNECTOR_COMPOSITE => "Composite",
        DRM_MODE_CONNECTOR_SVIDEO => "SVIDEO",
        DRM_MODE_CONNECTOR_LVDS => "LVDS",
        DRM_MODE_CONNECTOR_COMPONENT => "Component",
        DRM_MODE_CONNECTOR_9PIN_DIN => "DIN",
        DRM_MODE_CONNECTOR_DISPLAY_PORT => "DP",
        DRM_MODE_CONNECTOR_HDMIA => "HDMI-A",
        DRM_MODE_CONNECTOR_HDMIB => "HDMI-B",
        DRM_MODE_CONNECTOR_TV => "TV",
        DRM_MODE_CONNECTOR_EDP => "eDP",
        DRM_MODE_CONNECTOR_VIRTUAL => "Virtual",
        DRM_MODE_CONNECTOR_DSI => "DSI",
        DRM_MODE_CONNECTOR_DPI => "DPI",
        DRM_MODE_CONNECTOR_WRITEBACK => "Writeback",
        DRM_MODE_CONNECTOR_SPI => "SPI",
        DRM_MODE_CONNECTOR_USB => "USB",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Planes
// ---------------------------------------------------------------------------

/// `drmModePlaneRes`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModePlaneRes {
    pub planes: Vec<u32>,
}

/// `drmModeGetPlaneResources`.
pub fn drm_mode_get_plane_resources(fd: impl AsFd) -> io::Result<DrmModePlaneRes> {
    let fd = fd.as_fd();
    for _ in 0..MAX_RETRIES {
        let mut res = DrmModeGetPlaneRes::default();
        // SAFETY: `DrmModeGetPlaneRes` is the argument of DRM_IOCTL_MODE_GETPLANERESOURCES.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPLANERESOURCES, &mut res)? };
        let mut planes = vec![0u32; res.count_planes as usize];
        res.plane_id_ptr = buf_ptr(&mut planes);
        let count = planes.len();
        // SAFETY: `plane_id_ptr` is valid for `count_planes` ids.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPLANERESOURCES, &mut res)? };
        if res.count_planes as usize > count {
            continue;
        }
        planes.truncate(res.count_planes as usize);
        return Ok(DrmModePlaneRes { planes });
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModePlane`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModePlane {
    pub formats: Vec<u32>,
    pub plane_id: u32,
    pub crtc_id: u32,
    pub fb_id: u32,
    pub possible_crtcs: u32,
    pub gamma_size: u32,
}

/// `drmModeGetPlane`.
pub fn drm_mode_get_plane(fd: impl AsFd, plane_id: u32) -> io::Result<DrmModePlane> {
    let fd = fd.as_fd();
    let mut plane = DrmModeGetPlane {
        plane_id,
        ..Default::default()
    };
    // SAFETY: `DrmModeGetPlane` is the argument of DRM_IOCTL_MODE_GETPLANE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPLANE, &mut plane)? };
    for _ in 0..MAX_RETRIES {
        let mut formats = vec![0u32; plane.count_format_types as usize];
        plane.format_type_ptr = buf_ptr(&mut formats);
        let count = formats.len();
        // SAFETY: `format_type_ptr` is valid for `count_format_types` formats.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPLANE, &mut plane)? };
        if plane.count_format_types as usize > count {
            continue;
        }
        formats.truncate(plane.count_format_types as usize);
        return Ok(DrmModePlane {
            formats,
            plane_id: plane.plane_id,
            crtc_id: plane.crtc_id,
            fb_id: plane.fb_id,
            possible_crtcs: plane.possible_crtcs,
            gamma_size: plane.gamma_size,
        });
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeSetPlane`. Source coordinates are 16.16 fixed point.
pub fn drm_mode_set_plane(
    fd: impl AsFd,
    plane_id: u32,
    crtc_id: u32,
    fb_id: u32,
    flags: u32,
    crtc_x: i32,
    crtc_y: i32,
    crtc_w: u32,
    crtc_h: u32,
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
) -> io::Result<()> {
    let mut args = DrmModeSetPlane {
        plane_id,
        crtc_id,
        fb_id,
        flags,
        crtc_x,
        crtc_y,
        crtc_w,
        crtc_h,
        src_x,
        src_y,
        src_h,
        src_w,
    };
    // SAFETY: `DrmModeSetPlane` is the argument of DRM_IOCTL_MODE_SETPLANE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_SETPLANE, &mut args) }
}

// ---------------------------------------------------------------------------
// Properties and blobs
// ---------------------------------------------------------------------------

/// `drm_mode_property_enum`, with the name decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModePropertyEnumInfo {
    pub value: u64,
    pub name: String,
}

/// `drmModePropertyRes`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModePropertyRes {
    pub prop_id: u32,
    pub flags: u32,
    pub name: String,
    pub values: Vec<u64>,
    /// Enum entries of an `ENUM` or `BITMASK` property.
    pub enums: Vec<DrmModePropertyEnumInfo>,
    /// Blob ids of a `BLOB` property.
    pub blob_ids: Vec<u32>,
}

/// `drmModeGetProperty`.
pub fn drm_mode_get_property(fd: impl AsFd, property_id: u32) -> io::Result<DrmModePropertyRes> {
    let fd = fd.as_fd();
    let mut prop = DrmModeGetProperty {
        prop_id: property_id,
        ..Default::default()
    };
    // SAFETY: `DrmModeGetProperty` is the argument of DRM_IOCTL_MODE_GETPROPERTY.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPROPERTY, &mut prop)? };

    for _ in 0..MAX_RETRIES {
        let is_enum = prop.flags & (DRM_MODE_PROP_ENUM | DRM_MODE_PROP_BITMASK) != 0;
        let is_blob = prop.flags & DRM_MODE_PROP_BLOB != 0;
        let mut values = vec![0u64; prop.count_values as usize];
        let mut enums = vec![
            DrmModePropertyEnum::default();
            if is_enum {
                prop.count_enum_blobs as usize
            } else {
                0
            }
        ];
        let mut blob_ids = vec![
            0u32;
            if is_blob {
                prop.count_enum_blobs as usize
            } else {
                0
            }
        ];
        prop.values_ptr = buf_ptr(&mut values);
        prop.enum_blob_ptr = if is_enum {
            buf_ptr(&mut enums)
        } else {
            buf_ptr(&mut blob_ids)
        };
        let counts = (values.len(), enums.len().max(blob_ids.len()));
        if !is_enum && !is_blob {
            prop.count_enum_blobs = 0;
        }
        // SAFETY: `values_ptr` and `enum_blob_ptr` are valid for the counts
        // stored next to them (enum entries or u32 blob ids, as the flags say).
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPROPERTY, &mut prop)? };

        if prop.count_values as usize > counts.0
            || (prop.count_enum_blobs as usize > counts.1 && (is_enum || is_blob))
        {
            continue;
        }
        values.truncate(prop.count_values as usize);
        enums.truncate(prop.count_enum_blobs as usize);
        blob_ids.truncate(prop.count_enum_blobs as usize);
        return Ok(DrmModePropertyRes {
            prop_id: prop.prop_id,
            flags: prop.flags,
            name: c_str_lossy(&prop.name),
            values,
            enums: enums
                .iter()
                .map(|e| DrmModePropertyEnumInfo {
                    value: e.value,
                    name: c_str_lossy(&e.name),
                })
                .collect(),
            blob_ids,
        });
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeGetPropertyType`: the property's type bits (`DRM_MODE_PROP_RANGE`,
/// `DRM_MODE_PROP_ENUM`, `DRM_MODE_PROP_OBJECT`, ...).
pub fn drm_mode_get_property_type(prop: &DrmModePropertyRes) -> u32 {
    prop.flags & (DRM_MODE_PROP_LEGACY_TYPE | DRM_MODE_PROP_EXTENDED_TYPE)
}

/// `drmModeObjectProperties`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModeObjectProperties {
    /// Property ids.
    pub props: Vec<u32>,
    /// Property values, parallel to `props`.
    pub prop_values: Vec<u64>,
}

/// `drmModeObjectGetProperties`.
pub fn drm_mode_object_get_properties(
    fd: impl AsFd,
    object_id: u32,
    object_type: u32,
) -> io::Result<DrmModeObjectProperties> {
    let fd = fd.as_fd();
    for _ in 0..MAX_RETRIES {
        let mut args = DrmModeObjGetProperties {
            obj_id: object_id,
            obj_type: object_type,
            ..Default::default()
        };
        // SAFETY: `DrmModeObjGetProperties` is the argument of DRM_IOCTL_MODE_OBJ_GETPROPERTIES.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_OBJ_GETPROPERTIES, &mut args)? };
        let mut props = vec![0u32; args.count_props as usize];
        let mut prop_values = vec![0u64; args.count_props as usize];
        args.props_ptr = buf_ptr(&mut props);
        args.prop_values_ptr = buf_ptr(&mut prop_values);
        let count = props.len();
        // SAFETY: both pointers are valid for `count_props` entries.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_OBJ_GETPROPERTIES, &mut args)? };
        if args.count_props as usize > count {
            continue;
        }
        props.truncate(args.count_props as usize);
        prop_values.truncate(args.count_props as usize);
        return Ok(DrmModeObjectProperties { props, prop_values });
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeObjectSetProperty`.
pub fn drm_mode_object_set_property(
    fd: impl AsFd,
    object_id: u32,
    object_type: u32,
    property_id: u32,
    value: u64,
) -> io::Result<()> {
    let mut args = DrmModeObjSetProperty {
        value,
        prop_id: property_id,
        obj_id: object_id,
        obj_type: object_type,
    };
    // SAFETY: `DrmModeObjSetProperty` is the argument of DRM_IOCTL_MODE_OBJ_SETPROPERTY.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_OBJ_SETPROPERTY, &mut args) }
}

/// `drmModeConnectorSetProperty`.
pub fn drm_mode_connector_set_property(
    fd: impl AsFd,
    connector_id: u32,
    property_id: u32,
    value: u64,
) -> io::Result<()> {
    let mut args = DrmModeConnectorSetProperty {
        value,
        prop_id: property_id,
        connector_id,
    };
    // SAFETY: `DrmModeConnectorSetProperty` is the argument of DRM_IOCTL_MODE_SETPROPERTY.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_SETPROPERTY, &mut args) }
}

/// `drmModePropertyBlobRes`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModePropertyBlobRes {
    pub id: u32,
    pub data: Vec<u8>,
}

impl DrmModePropertyBlobRes {
    /// `length` of libdrm's structure.
    pub fn length(&self) -> u32 {
        self.data.len() as u32
    }
}

/// `drmModeGetPropertyBlob`.
pub fn drm_mode_get_property_blob(
    fd: impl AsFd,
    blob_id: u32,
) -> io::Result<DrmModePropertyBlobRes> {
    let fd = fd.as_fd();
    for _ in 0..MAX_RETRIES {
        let mut blob = DrmModeGetBlob {
            blob_id,
            ..Default::default()
        };
        // SAFETY: `DrmModeGetBlob` is the argument of DRM_IOCTL_MODE_GETPROPBLOB.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPROPBLOB, &mut blob)? };
        let mut data = vec![0u8; blob.length as usize];
        blob.data = buf_ptr(&mut data);
        let length = data.len();
        // SAFETY: `data` is valid for `length` bytes.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETPROPBLOB, &mut blob)? };
        if blob.length as usize > length {
            continue;
        }
        data.truncate(blob.length as usize);
        return Ok(DrmModePropertyBlobRes { id: blob_id, data });
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeCreatePropertyBlob`: creates a blob holding `data`; returns its id.
/// For structures use [`struct_bytes`] / [`slice_bytes`].
pub fn drm_mode_create_property_blob(fd: impl AsFd, data: &[u8]) -> io::Result<u32> {
    if data.is_empty() || data.len() > u32::MAX as usize {
        return Err(einval());
    }
    let mut create = DrmModeCreateBlob {
        data: user_ptr(data.as_ptr()),
        length: data.len() as u32,
        blob_id: 0,
    };
    // SAFETY: `DrmModeCreateBlob` is the argument of DRM_IOCTL_MODE_CREATEPROPBLOB;
    // `data` is valid for `length` bytes (read only).
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CREATEPROPBLOB, &mut create)? };
    Ok(create.blob_id)
}

/// `drmModeDestroyPropertyBlob`.
pub fn drm_mode_destroy_property_blob(fd: impl AsFd, id: u32) -> io::Result<()> {
    let mut destroy = DrmModeDestroyBlob { blob_id: id };
    // SAFETY: `DrmModeDestroyBlob` is the argument of DRM_IOCTL_MODE_DESTROYPROPBLOB.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_DESTROYPROPBLOB, &mut destroy) }
}

// ---------------------------------------------------------------------------
// IN_FORMATS blob iteration
// ---------------------------------------------------------------------------

/// `drmModeFormatModifierIterator`: the state of an `IN_FORMATS` blob
/// iteration (start from `Default::default()`) and the current pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmModeFormatModifierIterator {
    pub fmt_idx: u32,
    pub mod_idx: u32,
    /// The format of the current pair.
    pub fmt: u32,
    /// The modifier of the current pair.
    pub mod_: u64,
}

fn blob_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_ne_bytes(bytes.try_into().ok()?))
}

fn blob_u64(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_ne_bytes(bytes.try_into().ok()?))
}

/// `drmModeFormatModifierBlobIterNext`: advances over the (format, modifier)
/// pairs of an `IN_FORMATS` blob, format by format, and for each format over
/// the modifiers whose bitmask covers it. Returns `false` at the end, and also
/// for a blob whose offsets point outside its data (libdrm would read past
/// the buffer).
pub fn drm_mode_format_modifier_blob_iter_next(
    blob: &DrmModePropertyBlobRes,
    iter: &mut DrmModeFormatModifierIterator,
) -> bool {
    let data = blob.data.as_slice();
    let (Some(count_formats), Some(formats_offset), Some(count_modifiers), Some(modifiers_offset)) = (
        blob_u32(data, 8),
        blob_u32(data, 12),
        blob_u32(data, 16),
        blob_u32(data, 20),
    ) else {
        return false;
    };
    let modifier_size = std::mem::size_of::<DrmFormatModifier>();

    while iter.fmt_idx < count_formats {
        let Some(fmt) = blob_u32(data, formats_offset as usize + iter.fmt_idx as usize * 4) else {
            return false;
        };
        while iter.mod_idx < count_modifiers {
            let base = modifiers_offset as usize + iter.mod_idx as usize * modifier_size;
            let (Some(mask), Some(offset), Some(modifier)) = (
                blob_u64(data, base),
                blob_u32(data, base + 8),
                blob_u64(data, base + 16),
            ) else {
                return false;
            };
            iter.mod_idx += 1;
            // The mask applies to the formats offset..offset + 64.
            let bit = iter.fmt_idx.checked_sub(offset);
            if let Some(bit) = bit
                && bit < 64
                && mask & (1u64 << bit) != 0
            {
                iter.fmt = fmt;
                iter.mod_ = modifier;
                return true;
            }
        }
        iter.mod_idx = 0;
        iter.fmt_idx += 1;
    }
    false
}

// ---------------------------------------------------------------------------
// Framebuffers
// ---------------------------------------------------------------------------

/// `drmModeAddFB`: the legacy framebuffer creation.
pub fn drm_mode_add_fb(
    fd: impl AsFd,
    width: u32,
    height: u32,
    depth: u8,
    bpp: u8,
    pitch: u32,
    bo_handle: u32,
) -> io::Result<u32> {
    let mut f = DrmModeFbCmd {
        width,
        height,
        pitch,
        bpp: bpp as u32,
        depth: depth as u32,
        handle: bo_handle,
        ..Default::default()
    };
    // SAFETY: `DrmModeFbCmd` is the argument of DRM_IOCTL_MODE_ADDFB.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_ADDFB, &mut f)? };
    Ok(f.fb_id)
}

/// `drmModeAddFB2WithModifiers`. `modifiers` is `None` for `DRM_FORMAT_MOD_INVALID`
/// semantics of plain `drmModeAddFB2` (the `DRM_MODE_FB_MODIFIERS` flag is not set).
pub fn drm_mode_add_fb2_with_modifiers(
    fd: impl AsFd,
    width: u32,
    height: u32,
    pixel_format: u32,
    bo_handles: &[u32; 4],
    pitches: &[u32; 4],
    offsets: &[u32; 4],
    modifiers: Option<&[u64; 4]>,
    flags: u32,
) -> io::Result<u32> {
    let mut f = DrmModeFbCmd2 {
        width,
        height,
        pixel_format,
        flags,
        handles: *bo_handles,
        pitches: *pitches,
        offsets: *offsets,
        ..Default::default()
    };
    if let Some(modifiers) = modifiers {
        f.modifier = *modifiers;
        f.flags |= DRM_MODE_FB_MODIFIERS;
    }
    // SAFETY: `DrmModeFbCmd2` is the argument of DRM_IOCTL_MODE_ADDFB2.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_ADDFB2, &mut f)? };
    Ok(f.fb_id)
}

/// `drmModeAddFB2`.
pub fn drm_mode_add_fb2(
    fd: impl AsFd,
    width: u32,
    height: u32,
    pixel_format: u32,
    bo_handles: &[u32; 4],
    pitches: &[u32; 4],
    offsets: &[u32; 4],
    flags: u32,
) -> io::Result<u32> {
    drm_mode_add_fb2_with_modifiers(
        fd,
        width,
        height,
        pixel_format,
        bo_handles,
        pitches,
        offsets,
        None,
        flags,
    )
}

/// `drmModeCloseFB`: closes a framebuffer id without removing the
/// framebuffer if other references remain; `EINVAL` on kernels before 6.x
/// (callers fall back to [`drm_mode_rm_fb`]).
pub fn drm_mode_close_fb(fd: impl AsFd, buffer_id: u32) -> io::Result<()> {
    let mut args = DrmModeClosefb {
        fb_id: buffer_id,
        pad: 0,
    };
    // SAFETY: `DrmModeClosefb` is the argument of DRM_IOCTL_MODE_CLOSEFB.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CLOSEFB, &mut args) }
}

/// `drmModeRmFB`.
pub fn drm_mode_rm_fb(fd: impl AsFd, buffer_id: u32) -> io::Result<()> {
    let mut id = buffer_id;
    // SAFETY: the argument of DRM_IOCTL_MODE_RMFB is a `u32`.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_RMFB, &mut id) }
}

/// `drmModePageFlip`: flips a CRTC to a framebuffer; `user_data` comes back in
/// the flip event when `DRM_MODE_PAGE_FLIP_EVENT` is set.
pub fn drm_mode_page_flip(
    fd: impl AsFd,
    crtc_id: u32,
    fb_id: u32,
    flags: u32,
    user_data: u64,
) -> io::Result<()> {
    let mut flip = DrmModeCrtcPageFlip {
        crtc_id,
        fb_id,
        flags,
        reserved: 0,
        user_data,
    };
    // SAFETY: `DrmModeCrtcPageFlip` is the argument of DRM_IOCTL_MODE_PAGE_FLIP.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_PAGE_FLIP, &mut flip) }
}

// ---------------------------------------------------------------------------
// Dumb buffers
// ---------------------------------------------------------------------------

/// The result of [`drm_mode_create_dumb_buffer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmDumbBuffer {
    pub handle: u32,
    pub pitch: u32,
    pub size: u64,
}

/// `drmModeCreateDumbBuffer`.
pub fn drm_mode_create_dumb_buffer(
    fd: impl AsFd,
    width: u32,
    height: u32,
    bpp: u32,
    flags: u32,
) -> io::Result<DrmDumbBuffer> {
    let mut create = DrmModeCreateDumb {
        width,
        height,
        bpp,
        flags,
        ..Default::default()
    };
    // SAFETY: `DrmModeCreateDumb` is the argument of DRM_IOCTL_MODE_CREATE_DUMB.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CREATE_DUMB, &mut create)? };
    Ok(DrmDumbBuffer {
        handle: create.handle,
        pitch: create.pitch,
        size: create.size,
    })
}

/// `drmModeMapDumbBuffer`: the offset to pass to `mmap` on the DRM fd.
pub fn drm_mode_map_dumb_buffer(fd: impl AsFd, handle: u32) -> io::Result<u64> {
    let mut map = DrmModeMapDumb {
        handle,
        ..Default::default()
    };
    // SAFETY: `DrmModeMapDumb` is the argument of DRM_IOCTL_MODE_MAP_DUMB.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &mut map)? };
    Ok(map.offset)
}

/// `drmModeDestroyDumbBuffer`.
pub fn drm_mode_destroy_dumb_buffer(fd: impl AsFd, handle: u32) -> io::Result<()> {
    let mut destroy = DrmModeDestroyDumb { handle };
    // SAFETY: `DrmModeDestroyDumb` is the argument of DRM_IOCTL_MODE_DESTROY_DUMB.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_DESTROY_DUMB, &mut destroy) }
}

// ---------------------------------------------------------------------------
// Atomic
// ---------------------------------------------------------------------------

/// `drmModeAtomicReq`: a list of (object, property, value) triples.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmModeAtomicReq {
    items: Vec<AtomicItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AtomicItem {
    object_id: u32,
    property_id: u32,
    value: u64,
}

impl DrmModeAtomicReq {
    /// The number of property changes in the request (libdrm's cursor).
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The property changes in insertion order.
    pub fn items(&self) -> impl Iterator<Item = (u32, u32, u64)> + '_ {
        self.items
            .iter()
            .map(|i| (i.object_id, i.property_id, i.value))
    }
}

/// `drmModeAtomicAlloc`.
pub fn drm_mode_atomic_alloc() -> DrmModeAtomicReq {
    DrmModeAtomicReq::default()
}

/// `drmModeAtomicAddProperty`: returns the number of items in the request
/// after the addition (`drmModeAtomicAddProperty`'s cursor).
pub fn drm_mode_atomic_add_property(
    req: &mut DrmModeAtomicReq,
    object_id: u32,
    property_id: u32,
    value: u64,
) -> io::Result<usize> {
    if u32::try_from(req.items.len() + 1).is_err() {
        return Err(einval());
    }
    req.items.push(AtomicItem {
        object_id,
        property_id,
        value,
    });
    Ok(req.items.len())
}

/// `drmModeAtomicGetCursor`.
pub fn drm_mode_atomic_get_cursor(req: &DrmModeAtomicReq) -> usize {
    req.items.len()
}

/// `drmModeAtomicSetCursor`: drops the items added after `cursor`.
pub fn drm_mode_atomic_set_cursor(req: &mut DrmModeAtomicReq, cursor: usize) {
    req.items.truncate(cursor);
}

/// `drmModeAtomicFree` exists only to document that dropping the request
/// frees it.
pub fn drm_mode_atomic_free(req: DrmModeAtomicReq) {
    drop(req);
}

/// The arrays of a `drm_mode_atomic` commit: objects sorted by id with their
/// property counts, and the properties and values grouped by object.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AtomicArrays {
    pub objs: Vec<u32>,
    pub count_props: Vec<u32>,
    pub props: Vec<u32>,
    pub values: Vec<u64>,
}

/// Groups a request the way libdrm's `drmModeAtomicCommit` does: sorted by
/// object id, then property id (`sort_req_list`); equal pairs keep their
/// insertion order (the sort is stable, libdrm breaks ties on the cursor).
pub(crate) fn atomic_arrays(req: &DrmModeAtomicReq) -> AtomicArrays {
    let mut items = req.items.clone();
    items.sort_by_key(|i| (i.object_id, i.property_id));
    let mut out = AtomicArrays::default();
    for item in &items {
        if out.objs.last() != Some(&item.object_id) {
            out.objs.push(item.object_id);
            out.count_props.push(0);
        }
        *out.count_props
            .last_mut()
            .expect("an object was just pushed") += 1;
        out.props.push(item.property_id);
        out.values.push(item.value);
    }
    out
}

/// `drmModeAtomicCommit`: `flags` are `DRM_MODE_ATOMIC_*` and
/// `DRM_MODE_PAGE_FLIP_*`; `user_data` comes back in the flip event.
pub fn drm_mode_atomic_commit(
    fd: impl AsFd,
    req: &DrmModeAtomicReq,
    flags: u32,
    user_data: u64,
) -> io::Result<()> {
    // libdrm: an empty request succeeds without asking the kernel.
    if req.is_empty() {
        return Ok(());
    }
    let mut arrays = atomic_arrays(req);
    let mut atomic = DrmModeAtomic {
        flags,
        count_objs: arrays.objs.len() as u32,
        objs_ptr: buf_ptr(&mut arrays.objs),
        count_props_ptr: buf_ptr(&mut arrays.count_props),
        props_ptr: buf_ptr(&mut arrays.props),
        prop_values_ptr: buf_ptr(&mut arrays.values),
        reserved: 0,
        user_data,
    };
    // SAFETY: `DrmModeAtomic` is the argument of DRM_IOCTL_MODE_ATOMIC and the
    // four arrays are valid for the counts the structure describes.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_ATOMIC, &mut atomic) }
}

// ---------------------------------------------------------------------------
// Leases
// ---------------------------------------------------------------------------

/// `drmModeCreateLease`: returns the lessee's DRM fd and its lessee id.
pub fn drm_mode_create_lease(
    fd: impl AsFd,
    objects: &[u32],
    flags: u32,
) -> io::Result<(OwnedFd, u32)> {
    let mut create = DrmModeCreateLease {
        object_ids: if objects.is_empty() {
            0
        } else {
            user_ptr(objects.as_ptr())
        },
        object_count: objects.len() as u32,
        flags,
        lessee_id: 0,
        fd: 0,
    };
    // SAFETY: `DrmModeCreateLease` is the argument of DRM_IOCTL_MODE_CREATE_LEASE;
    // `object_ids` is valid for `object_count` ids (read only).
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CREATE_LEASE, &mut create)? };
    // SAFETY: on success the kernel installed a new fd that we own.
    Ok((
        unsafe { OwnedFd::from_raw_fd(create.fd as i32) },
        create.lessee_id,
    ))
}

/// `drmModeListLessees`: the ids of the lessees of this master.
pub fn drm_mode_list_lessees(fd: impl AsFd) -> io::Result<Vec<u32>> {
    let fd = fd.as_fd();
    for _ in 0..MAX_RETRIES {
        let mut list = DrmModeListLessees::default();
        // SAFETY: `DrmModeListLessees` is the argument of DRM_IOCTL_MODE_LIST_LESSEES.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_LIST_LESSEES, &mut list)? };
        let mut lessees = vec![0u32; list.count_lessees as usize];
        list.lessees_ptr = buf_ptr(&mut lessees);
        let count = lessees.len();
        // SAFETY: `lessees_ptr` is valid for `count_lessees` ids.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_LIST_LESSEES, &mut list)? };
        if list.count_lessees as usize > count {
            continue;
        }
        lessees.truncate(list.count_lessees as usize);
        return Ok(lessees);
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeGetLease`: the objects leased to this (lessee) fd.
pub fn drm_mode_get_lease(fd: impl AsFd) -> io::Result<Vec<u32>> {
    let fd = fd.as_fd();
    for _ in 0..MAX_RETRIES {
        let mut get = DrmModeGetLease::default();
        // SAFETY: `DrmModeGetLease` is the argument of DRM_IOCTL_MODE_GET_LEASE.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GET_LEASE, &mut get)? };
        let mut objects = vec![0u32; get.count_objects as usize];
        get.objects_ptr = buf_ptr(&mut objects);
        let count = objects.len();
        // SAFETY: `objects_ptr` is valid for `count_objects` ids.
        unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GET_LEASE, &mut get)? };
        if get.count_objects as usize > count {
            continue;
        }
        objects.truncate(get.count_objects as usize);
        return Ok(objects);
    }
    Err(errno_error(Errno::AGAIN))
}

/// `drmModeRevokeLease`.
pub fn drm_mode_revoke_lease(fd: impl AsFd, lessee_id: u32) -> io::Result<()> {
    let mut revoke = DrmModeRevokeLease { lessee_id };
    // SAFETY: `DrmModeRevokeLease` is the argument of DRM_IOCTL_MODE_REVOKE_LEASE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_REVOKE_LEASE, &mut revoke) }
}

// ---------------------------------------------------------------------------
// Legacy gamma
// ---------------------------------------------------------------------------

/// `drmModeCrtcSetGamma`: sets the legacy gamma ramps of a CRTC; the three
/// slices hold `gamma_size` entries each.
pub fn drm_mode_crtc_set_gamma(
    fd: impl AsFd,
    crtc_id: u32,
    red: &[u16],
    green: &[u16],
    blue: &[u16],
) -> io::Result<()> {
    if red.len() != green.len() || red.len() != blue.len() {
        return Err(errno_error(Errno::INVAL));
    }
    let mut lut = DrmModeCrtcLut {
        crtc_id,
        gamma_size: red.len() as u32,
        red: user_ptr(red.as_ptr()),
        green: user_ptr(green.as_ptr()),
        blue: user_ptr(blue.as_ptr()),
    };
    // SAFETY: `DrmModeCrtcLut` is the argument of DRM_IOCTL_MODE_SETGAMMA; each
    // ramp holds `gamma_size` entries (read only).
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_SETGAMMA, &mut lut) }
}

/// `drmModeCrtcGetGamma`: reads the legacy gamma ramps of a CRTC into the
/// three slices, which hold the CRTC's `gamma_size` entries each.
pub fn drm_mode_crtc_get_gamma(
    fd: impl AsFd,
    crtc_id: u32,
    red: &mut [u16],
    green: &mut [u16],
    blue: &mut [u16],
) -> io::Result<()> {
    if red.len() != green.len() || red.len() != blue.len() {
        return Err(errno_error(Errno::INVAL));
    }
    let mut lut = DrmModeCrtcLut {
        crtc_id,
        gamma_size: red.len() as u32,
        red: user_ptr(red.as_mut_ptr()),
        green: user_ptr(green.as_mut_ptr()),
        blue: user_ptr(blue.as_mut_ptr()),
    };
    // SAFETY: `DrmModeCrtcLut` is the argument of DRM_IOCTL_MODE_GETGAMMA; each
    // ramp is writable for `gamma_size` entries.
    unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETGAMMA, &mut lut) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fourcc::{
        DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED,
    };

    /// Builds an IN_FORMATS blob: `formats` and `(mask, offset, modifier)` entries.
    fn in_formats_blob(formats: &[u32], modifiers: &[(u64, u32, u64)]) -> DrmModePropertyBlobRes {
        let header = std::mem::size_of::<DrmFormatModifierBlob>();
        let formats_offset = header;
        let modifiers_offset = (formats_offset + formats.len() * 4).next_multiple_of(8);
        let mut data = Vec::new();
        for v in [
            FORMAT_BLOB_CURRENT,
            0,
            formats.len() as u32,
            formats_offset as u32,
            modifiers.len() as u32,
            modifiers_offset as u32,
        ] {
            data.extend_from_slice(&v.to_ne_bytes());
        }
        for f in formats {
            data.extend_from_slice(&f.to_ne_bytes());
        }
        data.resize(modifiers_offset, 0);
        for (mask, offset, modifier) in modifiers {
            data.extend_from_slice(&mask.to_ne_bytes());
            data.extend_from_slice(&offset.to_ne_bytes());
            data.extend_from_slice(&0u32.to_ne_bytes());
            data.extend_from_slice(&modifier.to_ne_bytes());
        }
        DrmModePropertyBlobRes { id: 1, data }
    }

    fn collect(blob: &DrmModePropertyBlobRes) -> Vec<(u32, u64)> {
        let mut iter = DrmModeFormatModifierIterator::default();
        let mut out = Vec::new();
        while drm_mode_format_modifier_blob_iter_next(blob, &mut iter) {
            out.push((iter.fmt, iter.mod_));
        }
        out
    }

    #[test]
    fn in_formats_blob_iteration_pairs_formats_with_covering_modifiers() {
        let blob = in_formats_blob(
            &[DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888],
            &[
                (0b11, 0, DRM_FORMAT_MOD_LINEAR),
                (0b01, 0, I915_FORMAT_MOD_X_TILED),
            ],
        );
        assert_eq!(
            collect(&blob),
            vec![
                (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
                (DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED),
                (DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR),
            ]
        );
    }

    #[test]
    fn in_formats_blob_mask_offset_selects_the_format_window() {
        // The first modifier entry's mask starts at format index 1, so bit 1 is index 2.
        let blob = in_formats_blob(&[10, 11, 12], &[(0b10, 1, 0xaa), (0b1, 0, 0xbb)]);
        assert_eq!(collect(&blob), vec![(10, 0xbb), (12, 0xaa)]);
    }

    #[test]
    fn in_formats_blob_empty_and_truncated_blobs_end_the_iteration() {
        assert_eq!(collect(&in_formats_blob(&[], &[])), vec![]);
        assert_eq!(collect(&DrmModePropertyBlobRes::default()), vec![]);
        let mut blob = in_formats_blob(&[1, 2], &[(0b11, 0, 7)]);
        blob.data.truncate(blob.data.len() - 4);
        // The only modifier entry is cut off: nothing can be read from it.
        assert_eq!(collect(&blob), vec![]);
    }

    #[test]
    fn atomic_request_groups_properties_by_sorted_object() {
        let mut req = drm_mode_atomic_alloc();
        assert!(req.is_empty());
        assert_eq!(
            drm_mode_atomic_add_property(&mut req, 30, 1, 100).unwrap(),
            1
        );
        assert_eq!(
            drm_mode_atomic_add_property(&mut req, 20, 2, 200).unwrap(),
            2
        );
        assert_eq!(
            drm_mode_atomic_add_property(&mut req, 30, 3, 300).unwrap(),
            3
        );
        assert_eq!(
            drm_mode_atomic_add_property(&mut req, 20, 4, 400).unwrap(),
            4
        );
        assert_eq!(req.len(), 4);
        let arrays = atomic_arrays(&req);
        assert_eq!(arrays.objs, vec![20, 30]);
        assert_eq!(arrays.count_props, vec![2, 2]);
        assert_eq!(arrays.props, vec![2, 4, 1, 3]);
        assert_eq!(arrays.values, vec![200, 400, 100, 300]);

        // Within an object the properties are sorted by id; the same property
        // set twice keeps its insertion order (the later value wins in the kernel).
        let mut same_object = drm_mode_atomic_alloc();
        drm_mode_atomic_add_property(&mut same_object, 7, 9, 1).unwrap();
        drm_mode_atomic_add_property(&mut same_object, 7, 3, 2).unwrap();
        drm_mode_atomic_add_property(&mut same_object, 7, 9, 3).unwrap();
        let arrays = atomic_arrays(&same_object);
        assert_eq!(arrays.props, vec![3, 9, 9]);
        assert_eq!(arrays.values, vec![2, 1, 3]);

        let cursor = drm_mode_atomic_get_cursor(&req);
        drm_mode_atomic_add_property(&mut req, 5, 9, 9).unwrap();
        drm_mode_atomic_set_cursor(&mut req, cursor);
        assert_eq!(req.len(), 4);
        assert_eq!(
            atomic_arrays(&drm_mode_atomic_alloc()),
            AtomicArrays::default()
        );
    }

    #[test]
    fn an_empty_atomic_commit_succeeds_without_touching_the_device() {
        // A regular file is no DRM device: any ioctl on it would fail.
        let file = std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        assert!(drm_mode_atomic_commit(&file, &drm_mode_atomic_alloc(), 0, 0).is_ok());
    }

    #[test]
    fn connector_type_names() {
        assert_eq!(
            drm_mode_get_connector_type_name(DRM_MODE_CONNECTOR_DISPLAY_PORT),
            Some("DP")
        );
        assert_eq!(
            drm_mode_get_connector_type_name(DRM_MODE_CONNECTOR_HDMIA),
            Some("HDMI-A")
        );
        assert_eq!(
            drm_mode_get_connector_type_name(DRM_MODE_CONNECTOR_EDP),
            Some("eDP")
        );
        assert_eq!(
            drm_mode_get_connector_type_name(DRM_MODE_CONNECTOR_DVII),
            Some("DVI-I")
        );
        assert_eq!(
            drm_mode_get_connector_type_name(DRM_MODE_CONNECTOR_UNKNOWN),
            Some("Unknown")
        );
        assert_eq!(
            drm_mode_get_connector_type_name(DRM_MODE_CONNECTOR_USB),
            Some("USB")
        );
        assert_eq!(drm_mode_get_connector_type_name(9999), None);
    }

    #[test]
    fn property_type_masks_flags() {
        let mut prop = DrmModePropertyRes {
            flags: DRM_MODE_PROP_RANGE | DRM_MODE_PROP_IMMUTABLE,
            ..Default::default()
        };
        assert_eq!(drm_mode_get_property_type(&prop), DRM_MODE_PROP_RANGE);
        prop.flags = DRM_MODE_PROP_ATOMIC | DRM_MODE_PROP_OBJECT;
        assert_eq!(drm_mode_get_property_type(&prop), DRM_MODE_PROP_OBJECT);
        prop.flags = DRM_MODE_PROP_SIGNED_RANGE;
        assert_eq!(
            drm_mode_get_property_type(&prop),
            DRM_MODE_PROP_SIGNED_RANGE
        );
    }

    #[test]
    fn plain_data_bytes_are_the_struct_bytes() {
        let lut = [
            DrmColorLut {
                red: 1,
                green: 2,
                blue: 3,
                reserved: 0,
            },
            DrmColorLut {
                red: 4,
                green: 5,
                blue: 6,
                reserved: 0,
            },
        ];
        let bytes = slice_bytes(&lut);
        assert_eq!(bytes.len(), 16);
        assert_eq!(&bytes[..8], struct_bytes(&lut[0]));
        assert_eq!(u16::from_ne_bytes([bytes[8], bytes[9]]), 4);
        assert_eq!(struct_bytes(&HdrOutputMetadata::default()).len(), 32);
    }

    #[test]
    fn mode_info_name_stops_at_nul() {
        let mut mode = DrmModeModeInfo::default();
        mode.name[..8].copy_from_slice(b"1920x108");
        mode.name[8] = b'0';
        assert_eq!(mode.name(), "1920x1080");
        mode.name[4] = 0;
        assert_eq!(mode.name(), "1920");
    }

    #[test]
    fn empty_property_blobs_are_rejected_before_the_kernel_is_asked() {
        let file = std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        assert!(drm_mode_create_property_blob(&file, &[]).is_err());
    }
}
