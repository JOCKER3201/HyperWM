// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// The property tables and the format list are filled in locals and stored at the
// points where the writes become visible.

//! Planes: properties and formats.

use hyperwm_drm::{
    DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_PLANE_TYPE_CURSOR, DRM_PLANE_TYPE_PRIMARY,
    DrmModeFormatModifierIterator, DrmModePlane, drm_mode_format_modifier_blob_iter_next,
    drm_mode_get_property_blob,
};

use crate::backend::backend::BackendLogLevel;
use crate::backend::drm::drm::DrmPlane;
use crate::backend::drm::props::{get_drm_plane_color_range, get_drm_plane_props, get_drm_prop};
use crate::backend::misc::DrmFormat;
use crate::backend_trace;
use crate::utils::format_utils::{drm_modifier_to_name, fourcc_to_name};
use crate::utils::shared::borrow_fd;

impl DrmPlane {
    /// `DrmPlane::init`: reads the plane's properties and `IN_FORMATS`.
    pub fn init(&self, plane: &DrmModePlane) -> bool {
        self.id.set(plane.plane_id);

        let backend = self.backend.pin();
        let fd = backend.gpu.pin().fd.get();
        let id = self.id.get();

        let mut props = self.props.get();
        if !get_drm_plane_props(fd, id, &mut props) {
            return false;
        }
        self.props.set(props);

        if props.values.color_range != 0 {
            let mut color_range = self.color_range.get();
            get_drm_plane_color_range(fd, props.values.color_range, &mut color_range);
            self.color_range.set(color_range);
        }

        match get_drm_prop(fd, id, props.values.type_) {
            Some(type_) => self.type_.set(type_),
            None => return false,
        }

        self.initial_id.set(id);

        let type_ = self.type_.get();

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!("drm: Plane {} has type {}", id, type_ as i32),
        );

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!("drm: Plane {} has {} formats", id, plane.formats.len()),
        );

        for &format in &plane.formats {
            if type_ != DRM_PLANE_TYPE_CURSOR {
                self.formats.push(DrmFormat {
                    drm_format: format,
                    modifiers: vec![DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_INVALID],
                });
            } else {
                self.formats.push(DrmFormat {
                    drm_format: format,
                    modifiers: vec![DRM_FORMAT_MOD_LINEAR],
                });
            }

            backend_trace!(backend.backend.pin().log(
                BackendLogLevel::Trace,
                &format!("drm: | Format {}", fourcc_to_name(format))
            ));
        }

        if props.values.in_formats != 0 && backend.drm_props.get().supports_add_fb2_modifiers {
            backend
                .backend
                .pin()
                .log(BackendLogLevel::Debug, "drm: Plane: checking for modifiers");

            let Some(blob_id) = get_drm_prop(fd, id, props.values.in_formats) else {
                backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "drm: Plane: No blob id");
                return false;
            };

            // blob ids are 32 bits wide in the uapi (libdrm's `uint32_t blob_id`).
            let Some(blob) =
                borrow_fd(fd).and_then(|fd| drm_mode_get_property_blob(fd, blob_id as u32).ok())
            else {
                backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "drm: Plane: No property");
                return false;
            };

            let mut iter = DrmModeFormatModifierIterator::default();
            while drm_mode_format_modifier_blob_iter_next(&blob, &mut iter) {
                let it = self.formats.position(|e| e.drm_format == iter.fmt);

                backend_trace!(backend.backend.pin().log(
                    BackendLogLevel::Trace,
                    &format!(
                        "drm: | Modifier 0x{:x} : {} with format {}",
                        iter.mod_,
                        drm_modifier_to_name(iter.mod_),
                        fourcc_to_name(iter.fmt)
                    ),
                ));

                match it {
                    None => self.formats.push(DrmFormat {
                        drm_format: iter.fmt,
                        modifiers: vec![iter.mod_],
                    }),
                    Some(i) => self.formats.borrow_mut()[i].modifiers.push(iter.mod_),
                }
            }
        }

        let crtcs = backend.crtcs.snapshot();
        for (i, crtc) in crtcs.iter().enumerate() {
            // `1 << i` on a 32-bit int; initResources refuses more than 32 RTCs, so the shift stays in range.
            let crtc_bit: u32 = 1 << i;
            if plane.possible_crtcs & crtc_bit == 0 {
                continue;
            }

            if type_ == DRM_PLANE_TYPE_PRIMARY && !crtc.primary.valid() {
                crtc.primary.set(self.self_.lock());
                break;
            }

            if type_ == DRM_PLANE_TYPE_CURSOR && !crtc.cursor.valid() {
                crtc.cursor.set(self.self_.lock());
                break;
            }
        }

        true
    }
}
