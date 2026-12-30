// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Output parameters become return values (`bool` + `uint64_t* ret` is
// `Option<u64>`, the blob is a `Vec<u8>`, the enum name a `String`).
// Lookups are `binary_search_by` over the sorted tables (byte-wise `str` ordering
// is `strcmp`'s); the indices are `offset_of!` of the named field divided by
// `size_of::<u32>()`.
// An fd below zero fails every lookup, as libdrm's calls fail with EBADF.

//! Reading KMS object properties into the backend's property tables.

use std::mem::{offset_of, size_of};
use std::os::fd::RawFd;

use hyperwm_drm::{
    DRM_MODE_OBJECT_ANY, DRM_MODE_OBJECT_CONNECTOR, DRM_MODE_OBJECT_CRTC, DRM_MODE_OBJECT_PLANE,
    DRM_MODE_PROP_RANGE, drm_mode_get_property, drm_mode_get_property_blob,
    drm_mode_get_property_type, drm_mode_object_get_properties,
};

use crate::backend::drm::drm::{
    DrmConnectorColorspace, DrmConnectorColorspaceValues, DrmConnectorProps,
    DrmConnectorPropsValues, DrmCrtcProps, DrmCrtcPropsValues, DrmPlaneColorRange,
    DrmPlaneColorRangeValues, DrmPlaneProps, DrmPlanePropsValues,
};
use crate::utils::shared::borrow_fd;

/// `struct prop_info`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PropInfo {
    pub name: &'static str,
    pub index: usize,
}

macro_rules! prop_info {
    ($values:ty, $name:literal, $field:ident) => {
        PropInfo {
            name: $name,
            index: offset_of!($values, $field) / size_of::<u32>(),
        }
    };
}

pub(crate) static CONNECTOR_INFO: [PropInfo; 14] = [
    prop_info!(DrmConnectorPropsValues, "CRTC_ID", crtc_id),
    prop_info!(DrmConnectorPropsValues, "Colorspace", colorspace),
    prop_info!(DrmConnectorPropsValues, "DPMS", dpms),
    prop_info!(DrmConnectorPropsValues, "EDID", edid),
    prop_info!(
        DrmConnectorPropsValues,
        "HDR_OUTPUT_METADATA",
        hdr_output_metadata
    ),
    prop_info!(DrmConnectorPropsValues, "PATH", path),
    prop_info!(DrmConnectorPropsValues, "TILE", tile),
    prop_info!(DrmConnectorPropsValues, "content type", content_type),
    prop_info!(DrmConnectorPropsValues, "link-status", link_status),
    prop_info!(DrmConnectorPropsValues, "max bpc", max_bpc),
    prop_info!(DrmConnectorPropsValues, "non-desktop", non_desktop),
    prop_info!(
        DrmConnectorPropsValues,
        "panel orientation",
        panel_orientation
    ),
    prop_info!(DrmConnectorPropsValues, "subconnector", subconnector),
    prop_info!(DrmConnectorPropsValues, "vrr_capable", vrr_capable),
];

pub(crate) static COLORSPACE_INFO: [PropInfo; 3] = [
    prop_info!(DrmConnectorColorspaceValues, "BT2020_RGB", bt2020_rgb),
    prop_info!(DrmConnectorColorspaceValues, "BT2020_YCC", bt2020_ycc),
    prop_info!(DrmConnectorColorspaceValues, "Default", default),
];

pub(crate) static CRTC_INFO: [PropInfo; 9] = [
    prop_info!(DrmCrtcPropsValues, "ACTIVE", active),
    prop_info!(DrmCrtcPropsValues, "CTM", ctm),
    prop_info!(DrmCrtcPropsValues, "DEGAMMA_LUT", degamma_lut),
    prop_info!(DrmCrtcPropsValues, "DEGAMMA_LUT_SIZE", degamma_lut_size),
    prop_info!(DrmCrtcPropsValues, "GAMMA_LUT", gamma_lut),
    prop_info!(DrmCrtcPropsValues, "GAMMA_LUT_SIZE", gamma_lut_size),
    prop_info!(DrmCrtcPropsValues, "MODE_ID", mode_id),
    prop_info!(DrmCrtcPropsValues, "OUT_FENCE_PTR", out_fence_ptr),
    prop_info!(DrmCrtcPropsValues, "VRR_ENABLED", vrr_enabled),
];

pub(crate) static PLANE_INFO: [PropInfo; 18] = [
    prop_info!(DrmPlanePropsValues, "COLOR_RANGE", color_range),
    prop_info!(DrmPlanePropsValues, "CRTC_H", crtc_h),
    prop_info!(DrmPlanePropsValues, "CRTC_ID", crtc_id),
    prop_info!(DrmPlanePropsValues, "CRTC_W", crtc_w),
    prop_info!(DrmPlanePropsValues, "CRTC_X", crtc_x),
    prop_info!(DrmPlanePropsValues, "CRTC_Y", crtc_y),
    prop_info!(DrmPlanePropsValues, "FB_DAMAGE_CLIPS", fb_damage_clips),
    prop_info!(DrmPlanePropsValues, "FB_ID", fb_id),
    prop_info!(DrmPlanePropsValues, "HOTSPOT_X", hotspot_x),
    prop_info!(DrmPlanePropsValues, "HOTSPOT_Y", hotspot_y),
    prop_info!(DrmPlanePropsValues, "IN_FENCE_FD", in_fence_fd),
    prop_info!(DrmPlanePropsValues, "IN_FORMATS", in_formats),
    prop_info!(DrmPlanePropsValues, "SRC_H", src_h),
    prop_info!(DrmPlanePropsValues, "SRC_W", src_w),
    prop_info!(DrmPlanePropsValues, "SRC_X", src_x),
    prop_info!(DrmPlanePropsValues, "SRC_Y", src_y),
    prop_info!(DrmPlanePropsValues, "rotation", rotation),
    prop_info!(DrmPlanePropsValues, "type", type_),
];

pub(crate) static COLORRANGE_INFO: [PropInfo; 2] = [
    prop_info!(DrmPlaneColorRangeValues, "YCbCr full range", full_ycbcr),
    prop_info!(
        DrmPlaneColorRangeValues,
        "YCbCr limited range",
        limited_ycbcr
    ),
];

/// `bsearch(name, info, ..., comparePropInfo)`.
fn find_prop_info<'a>(info: &'a [PropInfo], name: &str) -> Option<&'a PropInfo> {
    info.binary_search_by(|elem| elem.name.cmp(name))
        .ok()
        .map(|i| &info[i])
}

fn scan_properties(fd: RawFd, id: u32, type_: u32, result: &mut [u32], info: &[PropInfo]) -> bool {
    let Some(fd) = borrow_fd(fd) else {
        return false;
    };

    let Ok(props) = drm_mode_object_get_properties(fd, id, type_) else {
        return false;
    };

    for &prop_id in &props.props {
        let Ok(prop) = drm_mode_get_property(fd, prop_id) else {
            continue;
        };

        if let Some(p) = find_prop_info(info, &prop.name) {
            result[p.index] = prop.prop_id;
        }
    }

    true
}

fn scan_property_enum(fd: RawFd, property_id: u32, result: &mut [u32], info: &[PropInfo]) -> bool {
    let Some(fd) = borrow_fd(fd) else {
        return false;
    };

    let Ok(prop) = drm_mode_get_property(fd, property_id) else {
        return false;
    };

    for e in &prop.enums {
        if let Some(p) = find_prop_info(info, &e.name) {
            // `result` is a `u32`, so the 64-bit enum value is truncated as in C.
            result[p.index] = e.value as u32;
        }
    }

    true
}

pub fn get_drm_connector_props(fd: RawFd, id: u32, out: &mut DrmConnectorProps) -> bool {
    scan_properties(
        fd,
        id,
        DRM_MODE_OBJECT_CONNECTOR,
        out.props_mut(),
        &CONNECTOR_INFO,
    )
}

pub fn get_drm_connector_colorspace(fd: RawFd, id: u32, out: &mut DrmConnectorColorspace) -> bool {
    scan_property_enum(fd, id, out.props_mut(), &COLORSPACE_INFO)
}

pub fn get_drm_crtc_props(fd: RawFd, id: u32, out: &mut DrmCrtcProps) -> bool {
    scan_properties(fd, id, DRM_MODE_OBJECT_CRTC, out.props_mut(), &CRTC_INFO)
}

pub fn get_drm_plane_props(fd: RawFd, id: u32, out: &mut DrmPlaneProps) -> bool {
    scan_properties(fd, id, DRM_MODE_OBJECT_PLANE, out.props_mut(), &PLANE_INFO)
}

pub fn get_drm_plane_color_range(fd: RawFd, id: u32, out: &mut DrmPlaneColorRange) -> bool {
    scan_property_enum(fd, id, out.props_mut(), &COLORRANGE_INFO)
}

pub fn get_drm_prop(fd: RawFd, obj: u32, prop: u32) -> Option<u64> {
    let fd = borrow_fd(fd)?;
    let props = drm_mode_object_get_properties(fd, obj, DRM_MODE_OBJECT_ANY).ok()?;

    let mut ret = None;

    for (i, &id) in props.props.iter().enumerate() {
        if id == prop {
            ret = Some(props.prop_values[i]);
            break;
        }
    }

    ret
}

pub fn get_drm_prop_blob(fd: RawFd, obj: u32, prop: u32) -> Option<Vec<u8>> {
    let blob_id = get_drm_prop(fd, obj, prop)?;

    // blob ids are 32 bits wide in the uapi; libdrm's `uint32_t blob_id` parameter truncates the same way.
    let blob = drm_mode_get_property_blob(borrow_fd(fd)?, blob_id as u32).ok()?;

    Some(blob.data)
}

pub fn get_drm_prop_enum(fd: RawFd, obj: u32, prop_id: u32) -> Option<String> {
    let value = get_drm_prop(fd, obj, prop_id)?;

    let prop = drm_mode_get_property(borrow_fd(fd)?, prop_id).ok()?;

    let mut str_ = None;
    for e in &prop.enums {
        if e.value == value {
            str_ = Some(e.name.clone());
            break;
        }
    }

    str_
}

/// (min, max)
pub fn introspect_drm_prop_range(fd: RawFd, prop_id: u32) -> Option<(u64, u64)> {
    let prop = drm_mode_get_property(borrow_fd(fd)?, prop_id).ok()?;

    if drm_mode_get_property_type(&prop) != DRM_MODE_PROP_RANGE {
        return None;
    }

    if prop.values.len() != 2 {
        std::process::abort();
    }

    Some((prop.values[0], prop.values[1]))
}

#[cfg(test)]
mod tests {
    //! The property lookup tables. Expected indices are the field order
    //! of the property unions in drm.rs; the names are the kernel's KMS
    //! property names.

    use super::*;

    fn assert_sorted(info: &[PropInfo]) {
        for pair in info.windows(2) {
            assert!(
                pair[0].name < pair[1].name,
                "{} must sort before {} for bsearch",
                pair[0].name,
                pair[1].name
            );
        }
    }

    #[test]
    fn tables_are_sorted_for_bsearch() {
        assert_sorted(&CONNECTOR_INFO);
        assert_sorted(&COLORSPACE_INFO);
        assert_sorted(&CRTC_INFO);
        assert_sorted(&PLANE_INFO);
        assert_sorted(&COLORRANGE_INFO);
    }

    #[test]
    fn connector_indices_follow_the_union() {
        // DrmConnectorProps: edid, dpms, link_status, path, vrr_capable, subconnector, non_desktop,
        // panel_orientation, content_type, max_bpc, Colorspace, hdr_output_metadata, tile, crtc_id
        let expected = [
            ("EDID", 0),
            ("DPMS", 1),
            ("link-status", 2),
            ("PATH", 3),
            ("vrr_capable", 4),
            ("subconnector", 5),
            ("non-desktop", 6),
            ("panel orientation", 7),
            ("content type", 8),
            ("max bpc", 9),
            ("Colorspace", 10),
            ("HDR_OUTPUT_METADATA", 11),
            ("TILE", 12),
            ("CRTC_ID", 13),
        ];
        for (name, index) in expected {
            assert_eq!(
                find_prop_info(&CONNECTOR_INFO, name).map(|p| p.index),
                Some(index),
                "{name}"
            );
        }
        assert!(find_prop_info(&CONNECTOR_INFO, "crtc_id").is_none());
    }

    #[test]
    fn crtc_plane_and_enum_indices_follow_the_unions() {
        let crtc = [
            ("VRR_ENABLED", 0),
            ("GAMMA_LUT", 1),
            ("GAMMA_LUT_SIZE", 2),
            ("CTM", 3),
            ("DEGAMMA_LUT", 4),
            ("DEGAMMA_LUT_SIZE", 5),
            ("ACTIVE", 6),
            ("MODE_ID", 7),
            ("OUT_FENCE_PTR", 8),
        ];
        for (name, index) in crtc {
            assert_eq!(
                find_prop_info(&CRTC_INFO, name).map(|p| p.index),
                Some(index),
                "{name}"
            );
        }

        let plane = [
            ("type", 0),
            ("rotation", 1),
            ("IN_FORMATS", 2),
            ("SRC_X", 3),
            ("SRC_Y", 4),
            ("SRC_W", 5),
            ("SRC_H", 6),
            ("CRTC_X", 7),
            ("CRTC_Y", 8),
            ("CRTC_W", 9),
            ("CRTC_H", 10),
            ("FB_ID", 11),
            ("CRTC_ID", 12),
            ("FB_DAMAGE_CLIPS", 13),
            ("HOTSPOT_X", 14),
            ("HOTSPOT_Y", 15),
            ("IN_FENCE_FD", 16),
            ("COLOR_RANGE", 17),
        ];
        for (name, index) in plane {
            assert_eq!(
                find_prop_info(&PLANE_INFO, name).map(|p| p.index),
                Some(index),
                "{name}"
            );
        }

        assert_eq!(
            find_prop_info(&COLORSPACE_INFO, "Default").map(|p| p.index),
            Some(0)
        );
        assert_eq!(
            find_prop_info(&COLORSPACE_INFO, "BT2020_RGB").map(|p| p.index),
            Some(1)
        );
        assert_eq!(
            find_prop_info(&COLORSPACE_INFO, "BT2020_YCC").map(|p| p.index),
            Some(2)
        );
        assert_eq!(
            find_prop_info(&COLORRANGE_INFO, "YCbCr full range").map(|p| p.index),
            Some(0)
        );
        assert_eq!(
            find_prop_info(&COLORRANGE_INFO, "YCbCr limited range").map(|p| p.index),
            Some(1)
        );
    }

    #[test]
    fn negative_fd_fails_every_lookup() {
        let mut props = DrmConnectorProps::default();
        assert!(!get_drm_connector_props(-1, 1, &mut props));
        assert_eq!(props, DrmConnectorProps::default());
        assert_eq!(get_drm_prop(-1, 1, 2), None);
        assert_eq!(get_drm_prop_blob(-1, 1, 2), None);
        assert_eq!(get_drm_prop_enum(-1, 1, 2), None);
        assert_eq!(introspect_drm_prop_range(-1, 2), None);
    }
}
