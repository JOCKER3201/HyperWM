// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// `get_current_mode` returns an owned `Option<DrmModeModeInfo>`; a `MODE_ID` blob
// shorter than a mode is `None`.
// EDID parsing uses hyperwm-displayinfo. The PNP vendor table is the system's
// pnp.ids read at run time (`system_pnp_ids`, never bundled); `parse_edid_with`
// takes the table explicitly.
// The TILE blob (`%u:%d:%d:%d:%d:%d:%d:%d`) is read by `scan_tile_blob`, a parser
// of the same conversions.
// The `clear_plane` helper of releasing framebuffer references is a free
// function; the commit queue is resumed in `disconnect` by an explicit call after
// the guarded block (no early return in between).

//! Connectors: connection state, modes, EDID, tiles and CRTC assignment.

use hyperwm_displayinfo::info::Info;
use hyperwm_displayinfo::pnp::{PnpIds, system_pnp_ids};
use hyperwm_drm::{
    DRM_MODE_CONNECTED, DRM_MODE_DISCONNECTED, DRM_MODE_FLAG_DBLSCAN, DRM_MODE_FLAG_INTERLACE,
    DRM_MODE_SUBPIXEL_HORIZONTAL_BGR, DRM_MODE_SUBPIXEL_HORIZONTAL_RGB, DRM_MODE_SUBPIXEL_NONE,
    DRM_MODE_SUBPIXEL_UNKNOWN, DRM_MODE_SUBPIXEL_VERTICAL_BGR, DRM_MODE_SUBPIXEL_VERTICAL_RGB,
    DRM_MODE_TYPE_PREFERRED, DrmModeConnector, DrmModeModeInfo,
    drm_mode_connector_get_possible_crtcs, drm_mode_get_connector_type_name, drm_mode_get_crtc,
    drm_mode_get_encoder,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared, make_shared_cyclic};
use hyperwm_utils::upcast;

use crate::allocator::swapchain::{Swapchain, SwapchainOptions};
use crate::backend::backend::{BackendLogLevel, IBackendImplementation};
use crate::backend::drm::drm::{
    DrmConnector, DrmConnectorCommitData, DrmCrtc, DrmFb, DrmFbList, DrmOutput, DrmPlane, TileInfo,
};
use crate::backend::drm::props::{
    get_drm_connector_colorspace, get_drm_connector_props, get_drm_prop, get_drm_prop_blob,
    introspect_drm_prop_range,
};
use crate::backend_trace;
use crate::output::output::{
    ChromaticityCoords, HdrMetadata, IOutput, OUTPUT_STATE_ENABLED, OutputMode, ParsedEdid,
    ScheduleFrameReason, SubpixelMode, Xy,
};
use crate::utils::shared::borrow_fd;

impl Object for DrmConnector {
    fn destructor(&self) {
        self.disconnect();
    }
}

/// `calculate_refresh`: the refresh rate of a mode in mHz.
pub(crate) fn calculate_refresh(mode: &DrmModeModeInfo) -> i32 {
    let mut refresh = ((mode.clock as i64 * 1_000_000 / mode.htotal as i64
        + mode.vtotal as i64 / 2)
        / mode.vtotal as i64) as i32;

    if mode.flags & DRM_MODE_FLAG_INTERLACE != 0 {
        refresh *= 2;
    }

    if mode.flags & DRM_MODE_FLAG_DBLSCAN != 0 {
        refresh /= 2;
    }

    if mode.vscan > 1 {
        refresh /= mode.vscan as i32;
    }

    refresh
}

/// `sscanf(blob, "%u:%d:%d:%d:%d:%d:%d:%d", ...)` on a C string: the number
/// of conversions made and the eight values (`%u` read as `u32`, the rest as
/// `i32`, with C's wrap-around for out-of-range values).
pub(crate) fn scan_tile_blob(blob: &[u8]) -> (usize, u32, [i32; 7]) {
    let end = blob.iter().position(|&b| b == 0).unwrap_or(blob.len());
    let s = &blob[..end];
    let mut pos = 0usize;
    let mut values = [0i64; 8];
    let mut count = 0usize;

    for (i, value) in values.iter_mut().enumerate() {
        if i > 0 {
            // a literal ':' in the format must match exactly
            if s.get(pos) != Some(&b':') {
                break;
            }
            pos += 1;
        }

        // %d and %u skip leading white space
        while s.get(pos).is_some_and(|c| c.is_ascii_whitespace()) {
            pos += 1;
        }

        let negative = match s.get(pos) {
            Some(b'-') => {
                pos += 1;
                true
            }
            Some(b'+') => {
                pos += 1;
                false
            }
            _ => false,
        };

        let start = pos;
        let mut v: i64 = 0;
        while let Some(c) = s.get(pos).filter(|c| c.is_ascii_digit()) {
            v = v.saturating_mul(10).saturating_add((c - b'0') as i64);
            pos += 1;
        }
        if pos == start {
            break;
        }

        *value = if negative { -v } else { v };
        count += 1;
    }

    let rest = [
        values[1] as i32,
        values[2] as i32,
        values[3] as i32,
        values[4] as i32,
        values[5] as i32,
        values[6] as i32,
        values[7] as i32,
    ];
    (count, values[0] as u32, rest)
}

/// `drmModeModeInfo*` read from a `MODE_ID` blob.
fn mode_info_from_blob(data: &[u8]) -> Option<DrmModeModeInfo> {
    if data.len() < std::mem::size_of::<DrmModeModeInfo>() {
        return None;
    }

    // SAFETY: `DrmModeModeInfo` is `#[repr(C)]` plain data (integers and a
    // byte array), so every bit pattern is a valid value, and the slice holds
    // at least `size_of::<DrmModeModeInfo>()` bytes; the read is unaligned.
    Some(unsafe { std::ptr::read_unaligned(data.as_ptr().cast::<DrmModeModeInfo>()) })
}

/// `clear_plane` of `release_fb_references`.
fn clear_plane(retired: &mut DrmFbList, plane: Sp<DrmPlane>) {
    if !plane.valid() {
        return;
    }

    let same_buffer = plane.front.get() == plane.back.get();
    if plane.front.valid() {
        retired.push(plane.front.take());
    }
    if plane.back.valid() && !same_buffer {
        retired.push(plane.back.take());
    }

    plane.front.reset();
    plane.back.reset();
    plane.last.reset();
    plane.back_set.set(false);
}

impl DrmConnector {
    pub fn get_current_crtc(&self, connector: &DrmModeConnector) -> Sp<DrmCrtc> {
        let backend = self.backend.pin();
        let fd = backend.gpu.pin().fd.get();
        let props = self.props.get();

        let crtc_id: u32 = if props.values.crtc_id != 0 {
            backend_trace!(backend.backend.pin().log(
                BackendLogLevel::Trace,
                "drm: Using crtc_id for finding crtc"
            ));
            let Some(value) = get_drm_prop(fd, self.id.get(), props.values.crtc_id) else {
                backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "drm: Failed to get CRTC_ID");
                return Sp::null();
            };
            value as u32
        } else if connector.encoder_id != 0 {
            backend_trace!(backend.backend.pin().log(
                BackendLogLevel::Trace,
                "drm: Using encoder_id for finding crtc"
            ));
            let Some(encoder) =
                borrow_fd(fd).and_then(|fd| drm_mode_get_encoder(fd, connector.encoder_id).ok())
            else {
                backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "drm: drmModeGetEncoder failed");
                return Sp::null();
            };
            encoder.crtc_id
        } else {
            backend.backend.pin().log(
                BackendLogLevel::Error,
                "drm: Connector has neither crtc_id nor encoder_id",
            );
            return Sp::null();
        };

        if crtc_id == 0 {
            backend
                .backend
                .pin()
                .log(BackendLogLevel::Error, "drm: getCurrentCRTC: No CRTC 0");
            return Sp::null();
        }

        let it = backend.crtcs.find(|e| e.id.get() == crtc_id);

        match it {
            None => {
                backend.backend.pin().log(
                    BackendLogLevel::Error,
                    &format!("drm: Failed to find a CRTC with ID {}", crtc_id),
                );
                Sp::null()
            }
            Some(crtc) => crtc,
        }
    }

    pub fn init(&self, connector: &DrmModeConnector) -> bool {
        let backend = self.backend.pin();
        let fd = backend.gpu.pin().fd.get();

        let mut props = self.props.get();
        if !get_drm_connector_props(fd, self.id.get(), &mut props) {
            return false;
        }
        self.props.set(props);
        if props.values.colorspace != 0 {
            let mut colorspace = self.colorspace.get();
            get_drm_connector_colorspace(fd, props.values.colorspace, &mut colorspace);
            self.colorspace.set(colorspace);
        }

        let name = drm_mode_get_connector_type_name(connector.connector_type).unwrap_or("ERROR");

        self.sz_name
            .set(format!("{}-{}", name, connector.connector_type_id));
        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!("drm: Connector gets name {}", self.sz_name.get()),
        );

        self.possible_crtcs.set(
            borrow_fd(fd).map_or(0, |fd| drm_mode_connector_get_possible_crtcs(fd, connector)),
        );
        if self.possible_crtcs.get() == 0 {
            backend
                .backend
                .pin()
                .log(BackendLogLevel::Error, "drm: No CRTCs possible");
        }

        self.set_crtc(self.get_current_crtc(connector));

        true
    }

    pub fn parse_tile_info(&self) {
        self.tile_info.set(TileInfo::default());

        let props = self.props.get();
        if props.values.tile == 0 {
            return;
        }

        let backend = self.backend.pin();
        let fd = backend.gpu.pin().fd.get();
        let Some(blob_data) = get_drm_prop_blob(fd, self.id.get(), props.values.tile) else {
            return;
        };
        if blob_data.is_empty() {
            return;
        }

        // TILE blob is a text string: "group_id:is_single_monitor:num_h:num_v:h_loc:v_loc:h_size:v_size"
        let (
            count,
            group_id,
            [
                is_single_monitor,
                num_h,
                num_v,
                h_loc,
                v_loc,
                h_size,
                v_size,
            ],
        ) = scan_tile_blob(&blob_data);
        if count == 8 && group_id != 0 {
            self.tile_info.set(TileInfo {
                group_id,
                is_single_monitor: is_single_monitor != 0,
                num_h_tile: num_h,
                num_v_tile: num_v,
                tile_h_loc: h_loc,
                tile_v_loc: v_loc,
                tile_h_size: h_size,
                tile_v_size: v_size,
            });

            backend.backend.pin().log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Connector {} tile info: group={} tiles={}x{} pos=({},{}) size={}x{}",
                    self.sz_name.get(),
                    group_id,
                    num_h,
                    num_v,
                    h_loc,
                    v_loc,
                    h_size,
                    v_size
                ),
            );
        }
    }

    pub fn release_fb_buffer(&self, fb: Sp<DrmFb>) {
        if !fb.valid() {
            return;
        }

        let buf = fb.buffer.lock();
        if buf.valid() {
            buf.backend_unpin();
        }
    }

    pub fn release_fb_references(&self, deferred: Option<&mut DrmFbList>) {
        let mut retired = DrmFbList::new();

        let crtc = self.crtc.get();
        if crtc.valid() {
            clear_plane(&mut retired, crtc.primary.get());
            clear_plane(&mut retired, crtc.cursor.get());
            crtc.pending_cursor.reset();
        }

        if let Some(deferred) = deferred {
            deferred.append(&mut retired);
            return;
        }

        for fb in retired {
            self.release_fb_buffer(fb);
        }
    }

    pub fn get_current_mode(&self) -> Option<DrmModeModeInfo> {
        let crtc = self.crtc.get();
        if !crtc.valid() {
            return None;
        }

        let backend = self.backend.pin();
        let fd = backend.gpu.pin().fd.get();

        let crtc_props = crtc.props.get();
        if crtc_props.values.mode_id != 0 {
            return get_drm_prop_blob(fd, crtc.id.get(), crtc_props.values.mode_id)
                .and_then(|data| mode_info_from_blob(&data));
        }

        let drm_crtc = borrow_fd(fd).and_then(|fd| drm_mode_get_crtc(fd, crtc.id.get()).ok())?;
        if !drm_crtc.mode_valid {
            return None;
        }

        Some(drm_crtc.mode)
    }

    pub fn parse_edid(&self, data: Vec<u8>) -> ParsedEdid {
        self.parse_edid_with(data, system_pnp_ids())
    }

    /// Parses an EDID with an explicit PNP vendor table.
    pub fn parse_edid_with(&self, data: Vec<u8>, pnp_ids: &PnpIds) -> ParsedEdid {
        let backend = self.backend.pin();
        let info = Info::parse_edid(&data);
        let mut parsed = ParsedEdid::default();
        let Ok(info) = info else {
            backend
                .backend
                .pin()
                .log(BackendLogLevel::Error, "drm: failed to parse edid");
            return parsed;
        };

        let edid = info.get_edid();
        let ven_product = edid.get_vendor_product();
        let pnp_id = ven_product.manufacturer;
        match pnp_ids.lookup(&pnp_id) {
            Some(name) => self.make.set(name.to_string()),
            None => self.make.set(String::from_utf8_lossy(&pnp_id).into_owned()),
        }

        let mod_ = info.get_model();
        let ser = info.get_serial();

        self.model.set(mod_.unwrap_or_default());
        self.serial.set(ser.unwrap_or_default());

        parsed.make = self.make.get();
        parsed.model = self.model.get();
        parsed.serial = self.serial.get();

        let chromaticity = edid.get_chromaticity_coords();
        let coords = ChromaticityCoords {
            red: Xy {
                x: chromaticity.red_x as f64,
                y: chromaticity.red_y as f64,
            },
            green: Xy {
                x: chromaticity.green_x as f64,
                y: chromaticity.green_y as f64,
            },
            blue: Xy {
                x: chromaticity.blue_x as f64,
                y: chromaticity.blue_y as f64,
            },
            white: Xy {
                x: chromaticity.white_x as f64,
                y: chromaticity.white_y as f64,
            },
        };
        parsed.chromaticity_coords = Some(coords);
        backend_trace!(backend.backend.pin().log(
            BackendLogLevel::Trace,
            // white.y is printed twice (the last value is white.y, not white.x)
            &format!(
                "EDID: chromaticity coords {},{} {},{} {},{} {},{}",
                coords.red.x,
                coords.red.y,
                coords.green.x,
                coords.green.y,
                coords.blue.x,
                coords.blue.y,
                coords.white.y,
                coords.white.y
            ),
        ));

        let hdr_static_metadata = info.get_hdr_static_metadata();
        if hdr_static_metadata.pq || hdr_static_metadata.hlg {
            backend_trace!(backend.backend.pin().log(
                BackendLogLevel::Trace,
                &format!(
                    "EDID: found HDR pq={} hlg={}",
                    hdr_static_metadata.pq, hdr_static_metadata.hlg
                ),
            ));
            parsed.hdr_metadata = Some(HdrMetadata {
                desired_content_max_luminance: hdr_static_metadata.desired_content_max_luminance,
                desired_max_frame_average_luminance: hdr_static_metadata
                    .desired_content_max_frame_avg_luminance,
                desired_content_min_luminance: hdr_static_metadata.desired_content_min_luminance,
                supports_pq: hdr_static_metadata.pq,
            });
        }

        let ssc = info.get_supported_signal_colorimetry();
        backend_trace!(backend.backend.pin().log(
            BackendLogLevel::Trace,
            &format!("EDID: found colorimetry bt2020_rgb={}", ssc.bt2020_rgb)
        ));
        parsed.supports_bt2020 = ssc.bt2020_rgb;

        backend_trace!(
            backend
                .backend
                .pin()
                .log(BackendLogLevel::Trace, "EDID: parsed")
        );

        parsed
    }

    pub fn recheck_crtc_props(&self) {
        let crtc = self.crtc.get();
        let output = self.output.get();
        if !crtc.valid() || !output.valid() {
            return;
        }

        let backend = self.backend.pin();
        let fd = backend.gpu.pin().fd.get();
        let props = self.props.get();
        let crtc_props = crtc.props.get();

        self.can_do_vrr.set(
            props.values.vrr_capable != 0
                && crtc_props.values.vrr_enabled != 0
                && get_drm_prop(fd, self.id.get(), props.values.vrr_capable)
                    .is_some_and(|prop| prop != 0),
        );
        output.output.vrr_capable.set(self.can_do_vrr.get());

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: connector {} crtc is {} of vrr: props.vrr_capable -> {}, crtc->props.vrr_enabled -> {}",
                self.sz_name.get(),
                if self.can_do_vrr.get() { "capable" } else { "incapable" },
                props.values.vrr_capable,
                crtc_props.values.vrr_enabled
            ),
        );

        output.output.supports_explicit.set(
            backend.drm_props.get().supports_timelines
                && crtc_props.values.out_fence_ptr != 0
                && crtc.primary.pin().props.get().values.in_fence_fd != 0,
        );

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: Explicit sync {}",
                if output.output.supports_explicit.get() {
                    "supported"
                } else {
                    "unsupported"
                }
            ),
        );

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: connector {} crtc {} CTM",
                self.sz_name.get(),
                if crtc_props.values.ctm != 0 {
                    "supports"
                } else {
                    "doesn't support"
                }
            ),
        );

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: connector {} crtc {} HDR ({})",
                self.sz_name.get(),
                if props.values.hdr_output_metadata != 0 {
                    "supports"
                } else {
                    "doesn't support"
                },
                props.values.hdr_output_metadata
            ),
        );

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: connector {} crtc {} Colorspace ({})",
                self.sz_name.get(),
                if props.values.colorspace != 0 {
                    "supports"
                } else {
                    "doesn't support"
                },
                props.values.colorspace
            ),
        );
    }

    pub fn connect(&self, connector: &DrmModeConnector) {
        let backend = self.backend.pin();
        if self.output.valid() {
            backend.backend.pin().log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Not connecting connector {} because it's already connected",
                    self.sz_name.get()
                ),
            );
            return;
        }

        // max_bpc-less retry is per-sink and must not persist across hotplugs.
        self.max_bpc_failed.set(false);

        let crtc = self.crtc.get();
        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: Connecting connector {}, {}",
                self.sz_name.get(),
                if crtc.valid() {
                    format!("CRTC ID {}", crtc.id.get())
                } else {
                    "no CRTC".to_string()
                }
            ),
        );

        let sz_name = self.sz_name.get();
        let backend_wp = self.backend.get();
        let self_sp = self.self_.lock();
        let output = make_shared_cyclic(|this| DrmOutput::new(this, &sz_name, backend_wp, self_sp));
        self.output.set(output.clone());
        output.self_.set(output.downgrade());
        output.connector.set(self.self_.lock());

        backend
            .backend
            .pin()
            .log(BackendLogLevel::Debug, "drm: Dumping detected modes:");

        let current_mode_info = self.get_current_mode();

        for (i, drm_mode) in connector.modes.iter().enumerate() {
            if drm_mode.flags & DRM_MODE_FLAG_INTERLACE != 0 {
                backend.backend.pin().log(
                    BackendLogLevel::Debug,
                    &format!("drm: Skipping mode {} because it's interlaced", i),
                );
                continue;
            }

            let output_mode = make_shared(OutputMode {
                pixel_size: Vector2D::new(drm_mode.hdisplay as f64, drm_mode.vdisplay as f64),
                refresh_rate: calculate_refresh(drm_mode) as u32,
                preferred: drm_mode.type_ & DRM_MODE_TYPE_PREFERRED != 0,
                mode_info: Some(*drm_mode),
            });

            if i == 1 {
                self.fallback_mode.set(output_mode.clone());
            }

            output.output.modes.push(output_mode.clone());

            if let Some(current) = &current_mode_info
                && drm_mode != current
            {
                output.output.state.set_mode(output_mode.clone());

                //uint64_t modeID = 0;
                // getDRMProp(backend->gpu->fd, crtc->id, crtc->props.mode_id, &modeID);
            }

            backend.backend.pin().log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Mode {}: {}x{}@{:.2}Hz {}",
                    i,
                    output_mode.pixel_size.x as i32,
                    output_mode.pixel_size.y as i32,
                    output_mode.refresh_rate as f64 / 1000.0,
                    if output_mode.preferred {
                        " (preferred)"
                    } else {
                        ""
                    }
                ),
            );
        }

        if current_mode_info.is_none() && self.fallback_mode.valid() {
            output.output.state.set_mode(self.fallback_mode.get());
        }

        output.output.physical_size.set(Vector2D::new(
            connector.mm_width as f64,
            connector.mm_height as f64,
        ));

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: Physical size {} (mm)",
                output.output.physical_size.get()
            ),
        );

        output.output.subpixel.set(match connector.subpixel {
            DRM_MODE_SUBPIXEL_NONE => SubpixelMode::None,
            DRM_MODE_SUBPIXEL_UNKNOWN => SubpixelMode::Unknown,
            DRM_MODE_SUBPIXEL_HORIZONTAL_RGB => SubpixelMode::HorizontalRgb,
            DRM_MODE_SUBPIXEL_HORIZONTAL_BGR => SubpixelMode::HorizontalBgr,
            DRM_MODE_SUBPIXEL_VERTICAL_RGB => SubpixelMode::VerticalRgb,
            DRM_MODE_SUBPIXEL_VERTICAL_BGR => SubpixelMode::VerticalBgr,
            _ => SubpixelMode::Unknown,
        });

        let fd = backend.gpu.pin().fd.get();
        let props = self.props.get();
        if let Some(prop) = get_drm_prop(fd, self.id.get(), props.values.non_desktop) {
            if prop == 1 {
                backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Debug, "drm: Non-desktop connector");
            }
            output.output.non_desktop.set(prop != 0);
        }

        self.max_bpc_bounds.set([0, 0]);

        if props.values.max_bpc != 0 {
            match introspect_drm_prop_range(fd, props.values.max_bpc) {
                Some((min, max)) => self.max_bpc_bounds.set([min, max]),
                None => backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "drm: Failed to check max_bpc"),
            }
        }

        let edid = get_drm_prop_blob(fd, self.id.get(), props.values.edid).unwrap_or_default();
        let parsed_edid = self.parse_edid(edid);

        // TODO: subconnectors

        output.output.make.set(parsed_edid.make.clone());
        output.output.model.set(parsed_edid.model.clone());
        output.output.serial.set(parsed_edid.serial.clone());
        output.output.parsed_edid.set(parsed_edid);
        output.output.description.set(format!(
            "{} {} {} ({})",
            self.make.get(),
            self.model.get(),
            self.serial.get(),
            self.sz_name.get()
        ));
        output.output.needs_frame.set(true);

        backend.backend.pin().log(
            BackendLogLevel::Debug,
            &format!("drm: Description {}", output.output.description.get()),
        );

        self.status.set(DRM_MODE_CONNECTED);

        self.recheck_crtc_props();

        // invalidate any stale state
        self.invalidate_frame();

        if !backend.backend.pin().ready.get() {
            return;
        }

        if !backend.update_secondary_renderer_state(None) {
            backend.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "drm: Failed to update renderer state for {} on connect",
                    self.sz_name.get()
                ),
            );
            return;
        }

        let primary_backend = if backend.primary.valid() {
            backend.primary.get()
        } else {
            self.backend.get()
        };
        let output = self.output.get();
        output.output.swapchain.set(Swapchain::create(
            backend.backend.pin().primary_allocator.get(),
            upcast!(primary_backend.lock(), dyn IBackendImplementation),
        ));
        output
            .output
            .swapchain
            .pin()
            .reconfigure(&SwapchainOptions {
                length: 0,
                scanout: true,
                multigpu: backend.primary.valid(),
                scanout_output: upcast!(output.downgrade(), dyn IOutput),
                ..SwapchainOptions::default()
            }); // mark the swapchain for scanout
        output.output.needs_frame.set(true);
        backend
            .backend
            .pin()
            .events
            .new_output
            .emit(upcast!(output.clone(), dyn IOutput));
        output.schedule_frame(ScheduleFrameReason::NewConnector);
    }

    pub fn disconnect(&self) {
        let output = self.output.get();
        if !output.valid() {
            if let Some(backend) = self.backend.try_pin()
                && let Some(bk) = backend.backend.try_pin()
            {
                bk.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Not disconnecting connector {} because it's already disconnected",
                        self.sz_name.get()
                    ),
                );
            }
            return;
        }

        let backend = self.backend.pin();
        backend.cancel_async_output(&output, false);
        self.invalidate_frame();

        // normal output commits reject disconnected connectors, so disable KMS
        // directly before releasing the output and its framebuffer references.
        let crtc = self.crtc.get();
        let session = backend.backend.pin().session.get();
        if crtc.valid() && session.valid() && session.active.get() && output.enabled_state.get() {
            let queue_key = crtc.id.get() as u64;
            if backend.pause_commit_queue(queue_key) {
                let mut data = DrmConnectorCommitData {
                    modeset: true,
                    blocking: true,
                    committed: OUTPUT_STATE_ENABLED,
                    ..DrmConnectorCommitData::default()
                };

                if backend.impl_.pin().commit(self.self_.lock(), &mut data) {
                    output.enabled_state.set(false);
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!(
                            "drm: Disabled KMS output {} before disconnect",
                            self.sz_name.get()
                        ),
                    );
                } else {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!(
                            "drm: Failed to disable KMS output {} before disconnect",
                            self.sz_name.get()
                        ),
                    );
                }

                // ScopeGuard resume
                backend.resume_commit_queue(queue_key);
            } else {
                backend.log(
                    BackendLogLevel::Error,
                    &format!(
                        "drm: Failed to pause commit queue for disconnect of {}",
                        self.sz_name.get()
                    ),
                );
            }
        }

        self.status.set(DRM_MODE_DISCONNECTED);
        self.release_fb_references(None);

        output.output.events.destroy.emit(());
        drop(output);
        self.output.reset();
    }

    pub fn set_crtc(&self, new_crtc: Sp<DrmCrtc>) {
        if self.crtc.get() == new_crtc {
            return;
        }

        let output = self.output.get();
        if output.valid() {
            self.backend.pin().cancel_async_output(&output, true);
        }
        self.invalidate_frame();

        self.crtc.set(new_crtc);
    }
}

#[cfg(test)]
mod tests {
    //! The free helpers of the connector code. Expected refresh rates follow
    //! `calculate_refresh` on CEA-861 timings worked out by hand; the TILE
    //! strings follow the kernel's format ("%d:%d:%d:%d:%d:%d:%d:%d").

    use hyperwm_drm::struct_bytes;

    use super::*;

    fn mode(clock: u32, htotal: u16, vtotal: u16, flags: u32, vscan: u16) -> DrmModeModeInfo {
        DrmModeModeInfo {
            clock,
            htotal,
            vtotal,
            flags,
            vscan,
            ..DrmModeModeInfo::default()
        }
    }

    #[test]
    fn calculate_refresh_in_millihertz() {
        // 1080p60 (VIC 16): (148500 * 10^6 / 2200 + 562) / 1125 = 60000
        assert_eq!(calculate_refresh(&mode(148_500, 2200, 1125, 0, 0)), 60000);
        // 1080i60 (VIC 5): 30000 fields per 1000 s doubled
        assert_eq!(
            calculate_refresh(&mode(74_250, 2200, 1125, DRM_MODE_FLAG_INTERLACE, 0)),
            60000
        );
        // 640x480 (VIC 1): (25175 * 10^6 / 800 + 262) / 525 = 59940
        assert_eq!(calculate_refresh(&mode(25_175, 800, 525, 0, 0)), 59940);
        // doublescan halves, vscan divides
        assert_eq!(
            calculate_refresh(&mode(25_175, 800, 525, DRM_MODE_FLAG_DBLSCAN, 0)),
            29970
        );
        assert_eq!(calculate_refresh(&mode(25_175, 800, 525, 0, 2)), 29970);
        assert_eq!(calculate_refresh(&mode(25_175, 800, 525, 0, 1)), 59940);
    }

    #[test]
    fn tile_blob_conversions() {
        assert_eq!(
            scan_tile_blob(b"1:1:2:1:0:0:1920:2160\0"),
            (8, 1, [1, 2, 1, 0, 0, 1920, 2160])
        );
        // no terminating NUL, and white space before numbers
        assert_eq!(
            scan_tile_blob(b" 7: 0:2:2:1:1:1280:720"),
            (8, 7, [0, 2, 2, 1, 1, 1280, 720])
        );
        // stops at the first mismatch, and at the NUL
        assert_eq!(scan_tile_blob(b"5:1:2"), (3, 5, [1, 2, 0, 0, 0, 0, 0]));
        assert_eq!(
            scan_tile_blob(b"5:1\0:2:1:0:0:1:1"),
            (2, 5, [1, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(scan_tile_blob(b"5;1:2:1:0:0:1:1"), (1, 5, [0; 7]));
        assert_eq!(scan_tile_blob(b""), (0, 0, [0; 7]));
        assert_eq!(scan_tile_blob(b"x"), (0, 0, [0; 7]));
        // %u takes a sign and wraps, %d keeps it
        assert_eq!(scan_tile_blob(b"-1:-2:+3:1:0:0:1:1").1, u32::MAX);
        assert_eq!(scan_tile_blob(b"-1:-2:+3:1:0:0:1:1").2[..2], [-2, 3]);
    }

    #[test]
    fn mode_info_from_mode_id_blobs() {
        let mut info = mode(148_500, 2200, 1125, 0, 0);
        info.hdisplay = 1920;
        info.vdisplay = 1080;
        info.name[..9].copy_from_slice(b"1920x1080");
        let bytes = struct_bytes(&info).to_vec();
        assert_eq!(mode_info_from_blob(&bytes), Some(info));
        assert_eq!(mode_info_from_blob(&bytes[..bytes.len() - 1]), None);
        assert_eq!(mode_info_from_blob(&[]), None);
    }
}
