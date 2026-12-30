// HyperWM (mock-drm): KMS properties as
// the uapi (include/uapi/drm/drm_mode.h: DRM_MODE_PROP_*) and the kernel's KMS
// property documentation describe them: names, types, ranges and enum
// values. No kernel code is translated.

//! Property objects of the mock device.

use hyperwm_drm::*;

/// The type of a property and its allowed values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PropKind {
    Range {
        min: u64,
        max: u64,
    },
    SignedRange {
        min: i64,
        max: i64,
    },
    /// (value, name) pairs.
    Enum(Vec<(u64, String)>),
    /// (bit number, name) pairs.
    Bitmask(Vec<(u64, String)>),
    Blob,
    /// The object type (`DRM_MODE_OBJECT_*`) the value refers to.
    Object(u32),
}

/// One property object.
#[derive(Clone, Debug)]
pub(crate) struct PropDef {
    pub id: u32,
    pub name: String,
    pub kind: PropKind,
    pub immutable: bool,
    /// Only atomic clients see it (`DRM_MODE_PROP_ATOMIC`).
    pub atomic: bool,
}

impl PropDef {
    /// The `flags` `DRM_IOCTL_MODE_GETPROPERTY` reports.
    pub fn flags(&self) -> u32 {
        let mut flags = match self.kind {
            PropKind::Range { .. } => DRM_MODE_PROP_RANGE,
            PropKind::SignedRange { .. } => DRM_MODE_PROP_SIGNED_RANGE,
            PropKind::Enum(_) => DRM_MODE_PROP_ENUM,
            PropKind::Bitmask(_) => DRM_MODE_PROP_BITMASK,
            PropKind::Blob => DRM_MODE_PROP_BLOB,
            PropKind::Object(_) => DRM_MODE_PROP_OBJECT,
        };
        if self.immutable {
            flags |= DRM_MODE_PROP_IMMUTABLE;
        }
        if self.atomic {
            flags |= DRM_MODE_PROP_ATOMIC;
        }
        flags
    }

    /// The `values` array of `DRM_IOCTL_MODE_GETPROPERTY`.
    pub fn values(&self) -> Vec<u64> {
        match &self.kind {
            PropKind::Range { min, max } => vec![*min, *max],
            PropKind::SignedRange { min, max } => vec![*min as u64, *max as u64],
            PropKind::Enum(e) | PropKind::Bitmask(e) => e.iter().map(|(v, _)| *v).collect(),
            PropKind::Blob => Vec::new(),
            PropKind::Object(t) => vec![*t as u64],
        }
    }

    /// The enum entries of `DRM_IOCTL_MODE_GETPROPERTY`.
    pub fn enums(&self) -> Vec<DrmModePropertyEnum> {
        match &self.kind {
            PropKind::Enum(e) | PropKind::Bitmask(e) => e
                .iter()
                .map(|(v, name)| {
                    let mut entry = DrmModePropertyEnum {
                        value: *v,
                        name: [0; DRM_PROP_NAME_LEN],
                    };
                    let len = name.len().min(DRM_PROP_NAME_LEN - 1);
                    entry.name[..len].copy_from_slice(&name.as_bytes()[..len]);
                    entry
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether `value` is allowed by the property's type (blob and object
    /// references are checked by the device).
    pub fn value_in_range(&self, value: u64) -> bool {
        match &self.kind {
            PropKind::Range { min, max } => value >= *min && value <= *max,
            PropKind::SignedRange { min, max } => {
                let v = value as i64;
                v >= *min && v <= *max
            }
            PropKind::Enum(e) => e.iter().any(|(v, _)| *v == value),
            PropKind::Bitmask(e) => {
                let valid = e.iter().fold(0u64, |acc, (bit, _)| acc | (1u64 << bit));
                value & !valid == 0
            }
            PropKind::Blob | PropKind::Object(_) => true,
        }
    }
}

fn entries(list: &[(u64, &str)]) -> Vec<(u64, String)> {
    list.iter().map(|(v, n)| (*v, (*n).to_string())).collect()
}

pub(crate) fn range(min: u64, max: u64) -> PropKind {
    PropKind::Range { min, max }
}

pub(crate) fn signed_range(min: i64, max: i64) -> PropKind {
    PropKind::SignedRange { min, max }
}

pub(crate) fn boolean() -> PropKind {
    PropKind::Range { min: 0, max: 1 }
}

pub(crate) fn plane_type_kind() -> PropKind {
    PropKind::Enum(entries(&[(0, "Overlay"), (1, "Primary"), (2, "Cursor")]))
}

pub(crate) fn dpms_kind() -> PropKind {
    PropKind::Enum(entries(&[
        (0, "On"),
        (1, "Standby"),
        (2, "Suspend"),
        (3, "Off"),
    ]))
}

pub(crate) fn link_status_kind() -> PropKind {
    PropKind::Enum(entries(&[(0, "Good"), (1, "Bad")]))
}

pub(crate) fn content_type_kind() -> PropKind {
    PropKind::Enum(entries(&[
        (0, "No Data"),
        (1, "Graphics"),
        (2, "Photo"),
        (3, "Cinema"),
        (4, "Game"),
    ]))
}

pub(crate) fn panel_orientation_kind() -> PropKind {
    PropKind::Enum(entries(&[
        (0, "Normal"),
        (1, "Upside Down"),
        (2, "Left Side Up"),
        (3, "Right Side Up"),
    ]))
}

/// `Colorspace` with the values of `enum drm_colorspace` a DisplayPort or
/// HDMI connector offers in common.
pub(crate) fn colorspace_kind() -> PropKind {
    PropKind::Enum(entries(&[
        (0, "Default"),
        (2, "BT709_YCC"),
        (7, "opRGB"),
        (9, "BT2020_RGB"),
        (10, "BT2020_YCC"),
        (11, "DCI-P3_RGB_D65"),
    ]))
}

pub(crate) fn rotation_kind() -> PropKind {
    PropKind::Bitmask(entries(&[
        (0, "rotate-0"),
        (1, "rotate-90"),
        (2, "rotate-180"),
        (3, "rotate-270"),
        (4, "reflect-x"),
        (5, "reflect-y"),
    ]))
}

pub(crate) fn color_range_kind() -> PropKind {
    PropKind::Enum(entries(&[
        (0, "YCbCr limited range"),
        (1, "YCbCr full range"),
    ]))
}

/// `DRM_MODE_ROTATE_0`.
pub(crate) const ROTATE_0: u64 = 1;
/// `DRM_MODE_ROTATE_MASK`.
pub(crate) const ROTATE_MASK: u64 = 0xf;

/// The ids of the device-wide properties (each object type shares them).
#[derive(Clone, Debug, Default)]
pub(crate) struct StdProps {
    // Planes.
    pub plane_type: u32,
    pub fb_id: u32,
    pub crtc_id: u32,
    pub crtc_x: u32,
    pub crtc_y: u32,
    pub crtc_w: u32,
    pub crtc_h: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub in_fence_fd: u32,
    pub in_formats: u32,
    pub fb_damage_clips: u32,
    // CRTCs.
    pub active: u32,
    pub mode_id: u32,
    pub out_fence_ptr: u32,
    pub vrr_enabled: u32,
    pub gamma_lut: u32,
    pub gamma_lut_size: u32,
    pub degamma_lut: u32,
    pub degamma_lut_size: u32,
    pub ctm: u32,
    // Connectors.
    pub edid: u32,
    pub dpms: u32,
    pub link_status: u32,
    pub non_desktop: u32,
    pub tile: u32,
    pub hdr_output_metadata: u32,
    pub content_type: u32,
    pub panel_orientation: u32,
}
