// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The default picker is HyperTK's `hyperwm-share-picker`; `screencopy:custom_picker_binary` still replaces it.
// `build_format`/`fixate_format` describe the EnumFormat param as a `FormatParam` and `build_buffer` as a `BufferParam`; hyperwm-pipewire-stream writes the SPA PODs.
// Anonymous shared memory is a memfd.
// Random names draw their digits from a time-seeded generator.

use std::os::fd::{AsFd, OwnedFd};

use hypertk_protocols::wayland;
use hypertk_protocols::wlr_foreign_toplevel_management_unstable_v1 as wlr_ftl;
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB2101010,
    DRM_FORMAT_BGR888, DRM_FORMAT_BGRA8888, DRM_FORMAT_BGRA1010102, DRM_FORMAT_BGRX8888,
    DRM_FORMAT_BGRX1010102, DRM_FORMAT_NV12, DRM_FORMAT_RGBA8888, DRM_FORMAT_RGBA1010102,
    DRM_FORMAT_RGBX8888, DRM_FORMAT_RGBX1010102, DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010,
    DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010,
};
use hyperwm_utils::memory::{Sp, Wp};
use hyperwm_utils::os::process::Process;

use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::helpers::environment;
use crate::helpers::misc_functions::send_notification;
use crate::log;
use crate::picker_data::{parse_u32, parse_u64};
use crate::shared::stream_backend::FormatParam;
use crate::shared::toplevel_manager::handle_id;
use crate::shared::workspace_tracker::TrackedWorkspace;

/// The default number of buffers of a stream.
pub const PWR_BUFFERS: u32 = 4;
/// The minimum number of buffers of a stream.
pub const PWR_BUFFERS_MIN: u32 = 2;
/// The alignment of a buffer's data.
pub const PWR_ALIGN: u32 = 16;

/// The picker HyperWM's portal runs unless `screencopy:custom_picker_binary`
/// names another (HyperTK's).
pub const DEFAULT_PICKER: &str = "hyperwm-share-picker";

/// `wl_shm_format` values that differ from their DRM fourcc.
pub const WL_SHM_FORMAT_ARGB8888: u32 = 0;
/// The `wl_shm` format XRGB8888.
pub const WL_SHM_FORMAT_XRGB8888: u32 = 1;

/// `SPA_VIDEO_FORMAT_*` (spa/param/video/raw.h, PipeWire 1.6.12).
pub mod spa_video_format {
    pub const UNKNOWN: u32 = 0;
    pub const RGBX: u32 = 7;
    pub const BGRX: u32 = 8;
    pub const XRGB: u32 = 9;
    pub const XBGR: u32 = 10;
    pub const RGBA: u32 = 11;
    pub const BGRA: u32 = 12;
    pub const ARGB: u32 = 13;
    pub const ABGR: u32 = 14;
    pub const BGR: u32 = 16;
    pub const NV12: u32 = 23;
    pub const XRGB_210LE: u32 = 80;
    pub const XBGR_210LE: u32 = 81;
    pub const RGBX_102LE: u32 = 82;
    pub const BGRX_102LE: u32 = 83;
    pub const ARGB_210LE: u32 = 84;
    pub const ABGR_210LE: u32 = 85;
    pub const RGBA_102LE: u32 = 86;
    pub const BGRA_102LE: u32 = 87;
}

/// What the user picked to share.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum SelectionType {
    #[default]
    Invalid = -1,
    Output = 0,
    Window,
    Geometry,
    Workspace,
}

/// The user's selection: its type and the source it names.
#[derive(Clone, Default)]
pub struct SelectionData {
    pub type_: SelectionType,
    pub output: String,
    pub workspace: String,
    pub window_handle: Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>,
    pub workspace_handle: Wp<TrackedWorkspace>,
    /// for TYPE_GEOMETRY
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub allow_token: bool,

    // for restoring
    pub window_class: String,
}

/// Cleans a window class or title for the picker's window list.
pub fn sanitize_name_for_window_list(name: &str) -> String {
    let mut result: Vec<u8> = name
        .bytes()
        .map(|b| match b {
            b'\'' | b'"' | b'$' | b'`' => b' ',
            other => other,
        })
        .collect();
    for i in 1..result.len() {
        if result[i - 1] == b'>' && result[i] == b']' {
            result[i] = b' ';
        }
    }
    String::from_utf8_lossy(&result).into_owned()
}

/// Builds the window list the picker gets.
pub fn build_window_list() -> String {
    let mut result = String::new();
    let pm = G_PORTAL_MANAGER.pin();
    if !pm.portals.screencopy.pin().has_toplevel_capabilities() {
        return result;
    }

    let Some(toplevel) = pm.helpers.toplevel.try_pin() else {
        return result;
    };
    for e in toplevel.toplevels.snapshot() {
        let address = match pm.helpers.toplevel_mapping.try_pin() {
            Some(mapping) => mapping.get_window_for_toplevel(&e.handle),
            None => 0,
        };
        result += &format!(
            "{}[HC>]{}[HT>]{}[HE>]{}[HA>]",
            (handle_id(&e.handle) & 0xFFFF_FFFF) as u32,
            sanitize_name_for_window_list(&e.window_class.get()),
            sanitize_name_for_window_list(&e.window_title.get()),
            address
        );
    }

    result
}

/// The size of an output in logical pixels.
pub fn logical_output_size(size: u32, scale: f64) -> i32 {
    if scale <= 0.0 {
        return size as i32;
    }

    1.max((size as f64 / scale).round() as i32)
}

fn build_output_list() -> String {
    let mut result = String::new();

    for output in G_PORTAL_MANAGER.pin().get_all_outputs() {
        let xdg_geometry = output.logical_position_valid.get() && output.logical_size_valid.get();
        let x = if xdg_geometry {
            output.logical_x.get()
        } else {
            output.x.get()
        };
        let y = if xdg_geometry {
            output.logical_y.get()
        } else {
            output.y.get()
        };
        let width = if xdg_geometry {
            output.logical_width.get()
        } else {
            logical_output_size(output.width.get(), output.scale.get())
        };
        let height = if xdg_geometry {
            output.logical_height.get()
        } else {
            logical_output_size(output.height.get(), output.scale.get())
        };

        let name = output.name.get();
        if name.is_empty() || width <= 0 || height <= 0 {
            continue;
        }

        result += &format!("{}:{}:{}:{}:{}:{};", name.len(), name, x, y, width, height);
    }

    result
}

/// A workspace the picker can choose.
#[derive(Clone)]
pub struct WorkspaceChoice {
    pub handle: Wp<TrackedWorkspace>,
    pub name: String,
}

fn is_legacy_workspace_name(name: &str) -> bool {
    !name.contains('\r') && !name.contains('\n') && !name.contains("[HN>]")
}

fn build_workspace_list(
    workspaces: &mut Vec<WorkspaceChoice>,
    v2_list: &mut String,
    legacy_list: &mut String,
) -> String {
    let mut result = String::new();
    let pm = G_PORTAL_MANAGER.pin();
    if !pm.portals.screencopy.pin().has_workspace_capabilities()
        || !pm.helpers.workspace_tracker.valid()
    {
        return result;
    }

    for ws in pm.helpers.workspace_tracker.pin().workspaces() {
        if ws.removed.get() || !ws.handle.get().valid() {
            continue;
        }

        let mut outputs: Vec<String> = Vec::new();
        for output in ws.outputs() {
            for candidate in pm.get_all_outputs() {
                let name = candidate.name.get();
                if candidate.output != output || name.is_empty() {
                    continue;
                }
                if !outputs.contains(&name) {
                    outputs.push(name);
                }
                break;
            }
        }

        // Lengths are in bytes; names may contain delimiters or newlines.
        let name = ws.name.get();
        result += &format!(
            "{}[HN>]{}:{}[HM>]{}:",
            ws.tracker_id,
            name.len(),
            name,
            outputs.len()
        );
        for output in &outputs {
            result += &format!("{}:{}", output.len(), output);
        }
        result += "[HE>]";
        *v2_list += &format!("{}:{}:{};", name.len(), name, ws.tracker_id);
        workspaces.push(WorkspaceChoice {
            handle: ws.downgrade(),
            name: name.clone(),
        });
        if is_legacy_workspace_name(&name) {
            *legacy_list += &name;
            *legacy_list += "[HN>]";
        }
    }

    result
}

fn take_until<'a>(value: &mut &'a str, separator: char) -> Option<&'a str> {
    let pos = value.find(separator)?;
    let result = &value[..pos];
    *value = &value[pos + 1..];
    Some(result)
}

/// Parses the picker's `[SELECTION]` output.
pub fn parse_picker_selection(output: &str, workspaces: &[WorkspaceChoice]) -> SelectionData {
    let mut data = SelectionData::default();

    let Some(marker) = output.find("[SELECTION]") else {
        return data;
    };

    let mut selection = &output[marker + 11..];
    if let Some(line_end) = selection.find(['\r', '\n']) {
        selection = &selection[..line_end];
    }

    let Some(flags) = take_until(&mut selection, '/') else {
        return data;
    };

    for flag in flags.chars() {
        if flag == 'r' {
            data.allow_token = true;
        } else {
            log!(Log, "[screencopy] unknown flag from share-picker: {}", flag);
        }
    }

    let pm = G_PORTAL_MANAGER.pin();

    if let Some(name) = selection.strip_prefix("screen:") {
        data.output = name.to_owned();
        if data.output.is_empty() || pm.get_output_from_name(&data.output).is_none() {
            return SelectionData::default();
        }

        data.type_ = SelectionType::Output;
        return data;
    }

    if let Some(handle) = selection.strip_prefix("window:") {
        let Some(handle_lo) = parse_u32(handle) else {
            return SelectionData::default();
        };

        let Some(toplevel) = pm.helpers.toplevel.try_pin() else {
            return SelectionData::default();
        };
        let handle = toplevel.handle_from_handle_lower(handle_lo);
        if !handle.valid() {
            return SelectionData::default();
        }

        data.type_ = SelectionType::Window;
        data.window_handle = handle.handle.clone();
        data.window_class = handle.window_class.get();
        return data;
    }

    let workspace_id = selection.starts_with("workspace-id:");
    if workspace_id || selection.starts_with("workspace:") {
        if !pm.portals.screencopy.pin().has_workspace_capabilities()
            || !pm.helpers.workspace_tracker.valid()
        {
            return SelectionData::default();
        }

        let workspace: Sp<TrackedWorkspace> = if workspace_id {
            let id = &selection[13..];
            if id.is_empty() {
                return SelectionData::default();
            }
            let Some(id) = parse_u64(id) else {
                return SelectionData::default();
            };
            if id == 0 {
                return SelectionData::default();
            }

            pm.helpers.workspace_tracker.pin().from_id(id)
        } else {
            pm.helpers
                .workspace_tracker
                .pin()
                .from_name(&selection[10..])
        };

        if !workspace.valid()
            || !workspace.handle.get().valid()
            || !workspaces.iter().any(|ws| {
                ws.handle.lock() == workspace
                    && (workspace_id
                        || (ws.name == workspace.name.get() && is_legacy_workspace_name(&ws.name)))
            })
        {
            return SelectionData::default();
        }

        data.type_ = SelectionType::Workspace;
        data.workspace = workspace.name.get();
        data.workspace_handle = workspace.downgrade();
        return data;
    }

    let Some(rest) = selection.strip_prefix("region:") else {
        return SelectionData::default();
    };
    let mut selection = rest;

    let output = take_until(&mut selection, '@');
    let x = take_until(&mut selection, ',');
    let y = take_until(&mut selection, ',');
    let width = take_until(&mut selection, ',');
    let (Some(output), Some(x), Some(y), Some(width)) = (output, x, y, width) else {
        return SelectionData::default();
    };
    if output.is_empty() || pm.get_output_from_name(output).is_none() {
        return SelectionData::default();
    }

    let (Some(x), Some(y), Some(w), Some(h)) = (
        parse_u32(x),
        parse_u32(y),
        parse_u32(width),
        parse_u32(selection),
    ) else {
        return SelectionData::default();
    };
    if w == 0 || h == 0 {
        return SelectionData::default();
    }
    data.x = x;
    data.y = y;
    data.w = w;
    data.h = h;

    const MAX_REGION_VALUE: u32 = i32::MAX as u32;
    if data.x > MAX_REGION_VALUE
        || data.y > MAX_REGION_VALUE
        || data.w > MAX_REGION_VALUE
        || data.h > MAX_REGION_VALUE
    {
        return SelectionData::default();
    }

    data.type_ = SelectionType::Geometry;
    data.output = output.to_owned();
    data
}

/// Runs the picker and returns what the user selected.
pub fn prompt_for_screencopy_selection() -> SelectionData {
    let wayland_display = environment::get_env("WAYLAND_DISPLAY");
    let xcursor_size = environment::get_env("XCURSOR_SIZE");
    let instance_signature = environment::get_env("HYPERWM_INSTANCE_SIGNATURE");

    let (allow_token_by_default, custom_picker) = {
        let pm = G_PORTAL_MANAGER.pin();
        let config = pm.config.borrow();
        (
            config.allow_token_by_default,
            config.custom_picker_binary.clone(),
        )
    };

    let mut workspaces: Vec<WorkspaceChoice> = Vec::new();
    let mut v2_workspaces = String::new();
    let mut legacy_workspaces = String::new();
    let mut args: Vec<String> = Vec::new();
    if allow_token_by_default {
        args.push("--allow-token".to_owned());
    }

    let custom = !custom_picker.is_empty();
    let mut proc = Process::new(
        if custom {
            custom_picker.as_str()
        } else {
            DEFAULT_PICKER
        },
        args,
    );
    environment::apply_to(&mut proc);
    proc.add_env("WAYLAND_DISPLAY", wayland_display.as_deref().unwrap_or(""));
    if custom {
        proc.add_env("QT_QPA_PLATFORM", "wayland");
    }
    proc.add_env("XCURSOR_SIZE", xcursor_size.as_deref().unwrap_or("24"));
    proc.add_env(
        "HYPERWM_INSTANCE_SIGNATURE",
        instance_signature.as_deref().unwrap_or("0"),
    );
    proc.add_env("HYPERWM_WINDOW_SHARING_LIST", &build_window_list());
    proc.add_env("HYPERWM_OUTPUT_SHARING_LIST", &build_output_list());
    let v3 = build_workspace_list(&mut workspaces, &mut v2_workspaces, &mut legacy_workspaces);
    proc.add_env("HYPERWM_WORKSPACE_SHARING_LIST_V3", &v3);
    proc.add_env("HYPERWM_WORKSPACE_SHARING_LIST_V2", &v2_workspaces);
    proc.add_env("HYPERWM_WORKSPACE_SHARING_LIST", &legacy_workspaces);

    if !proc.run_sync() {
        return SelectionData::default();
    }

    let retval = proc.std_out().into_owned();
    let retval_err = proc.std_err().into_owned();

    if !retval.contains("[SELECTION]") {
        const QPA_ERR: &str = "qt.qpa.plugin: Could not find the Qt platform plugin";
        const HT_ERR: &str = "[HYPERWM_PICKER_ERROR]";

        if custom && (retval.contains(QPA_ERR) || retval_err.contains(QPA_ERR)) {
            send_notification(
                "3",
                7000.0,
                "0",
                "[portal] Could not open the picker: qt5-wayland or qt6-wayland doesn't seem to be installed.",
            );
        } else if !custom && (retval.contains(HT_ERR) || retval_err.contains(HT_ERR)) {
            send_notification(
                "3",
                7000.0,
                "0",
                "[portal] Could not open the share picker.",
            );
        }

        return SelectionData::default();
    }

    log!(Log, "[sc] Selection output: {}", retval);
    parse_picker_selection(&retval, &workspaces)
}

fn unknown_format(format: u32) -> ! {
    log!(Err, "[screencopy] Unknown format {}", format);
    std::process::abort();
}

/// The `wl_shm` format of a DRM fourcc.
pub fn wl_shm_from_drm_fourcc(format: u32) -> u32 {
    match format {
        DRM_FORMAT_ARGB8888 => WL_SHM_FORMAT_ARGB8888,
        DRM_FORMAT_XRGB8888 => WL_SHM_FORMAT_XRGB8888,
        DRM_FORMAT_RGBA8888
        | DRM_FORMAT_RGBX8888
        | DRM_FORMAT_ABGR8888
        | DRM_FORMAT_XBGR8888
        | DRM_FORMAT_BGRA8888
        | DRM_FORMAT_BGRX8888
        | DRM_FORMAT_NV12
        | DRM_FORMAT_XRGB2101010
        | DRM_FORMAT_XBGR2101010
        | DRM_FORMAT_RGBX1010102
        | DRM_FORMAT_BGRX1010102
        | DRM_FORMAT_ARGB2101010
        | DRM_FORMAT_ABGR2101010
        | DRM_FORMAT_RGBA1010102
        | DRM_FORMAT_BGRA1010102 => format,
        _ => unknown_format(format),
    }
}

/// The DRM fourcc of a `wl_shm` format.
pub fn drm_fourcc_from_shm(format: u32) -> u32 {
    match format {
        WL_SHM_FORMAT_ARGB8888 => DRM_FORMAT_ARGB8888,
        WL_SHM_FORMAT_XRGB8888 => DRM_FORMAT_XRGB8888,
        DRM_FORMAT_RGBA8888
        | DRM_FORMAT_RGBX8888
        | DRM_FORMAT_ABGR8888
        | DRM_FORMAT_XBGR8888
        | DRM_FORMAT_BGRA8888
        | DRM_FORMAT_BGRX8888
        | DRM_FORMAT_NV12
        | DRM_FORMAT_XRGB2101010
        | DRM_FORMAT_XBGR2101010
        | DRM_FORMAT_RGBX1010102
        | DRM_FORMAT_BGRX1010102
        | DRM_FORMAT_ARGB2101010
        | DRM_FORMAT_ABGR2101010
        | DRM_FORMAT_RGBA1010102
        | DRM_FORMAT_BGRA1010102
        | DRM_FORMAT_BGR888 => format,
        _ => unknown_format(format),
    }
}

/// The SPA video format of a DRM fourcc.
pub fn pw_from_drm_fourcc(format: u32) -> u32 {
    use spa_video_format as spa;
    match format {
        DRM_FORMAT_ARGB8888 => spa::BGRA,
        DRM_FORMAT_XRGB8888 => spa::BGRX,
        DRM_FORMAT_RGBA8888 => spa::ABGR,
        DRM_FORMAT_RGBX8888 => spa::XBGR,
        DRM_FORMAT_ABGR8888 => spa::RGBA,
        DRM_FORMAT_XBGR8888 => spa::RGBX,
        DRM_FORMAT_BGRA8888 => spa::ARGB,
        DRM_FORMAT_BGRX8888 => spa::XRGB,
        DRM_FORMAT_NV12 => spa::NV12,
        DRM_FORMAT_XRGB2101010 => spa::XRGB_210LE,
        DRM_FORMAT_XBGR2101010 => spa::XBGR_210LE,
        DRM_FORMAT_RGBX1010102 => spa::RGBX_102LE,
        DRM_FORMAT_BGRX1010102 => spa::BGRX_102LE,
        DRM_FORMAT_ARGB2101010 => spa::ARGB_210LE,
        DRM_FORMAT_ABGR2101010 => spa::ABGR_210LE,
        DRM_FORMAT_RGBA1010102 => spa::RGBA_102LE,
        DRM_FORMAT_BGRA1010102 => spa::BGRA_102LE,
        DRM_FORMAT_BGR888 => spa::BGR,
        _ => unknown_format(format),
    }
}

/// A time-seeded linear congruential generator (`srand(time(NULL))`, `rand()`).
fn time_seeded_digits(count: usize) -> String {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    let mut out = String::with_capacity(count);
    for _ in 0..count {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        out.push(char::from(b'0' + ((state >> 33) % 10) as u8));
    }
    out
}

/// A name made of `prefix` and six random digits.
pub fn get_rand_name(prefix: &str) -> String {
    format!("{prefix}{}", time_seeded_digits(6))
}

/// The SPA video format without its alpha channel.
pub fn pw_strip_alpha(format: u32) -> u32 {
    use spa_video_format as spa;
    match format {
        spa::BGRA => spa::BGRX,
        spa::ABGR => spa::XBGR,
        spa::RGBA => spa::RGBX,
        spa::ARGB => spa::XRGB,
        spa::ARGB_210LE => spa::XRGB_210LE,
        spa::ABGR_210LE => spa::XBGR_210LE,
        spa::RGBA_102LE => spa::RGBX_102LE,
        spa::BGRA_102LE => spa::BGRX_102LE,
        _ => spa::UNKNOWN,
    }
}

/// The `Buffers` param (`build_buffer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferParam {
    /// `buffers`: (default, minimum, maximum).
    pub buffers: (u32, u32, u32),
    pub blocks: u32,
    /// 0: not in the param.
    pub size: u32,
    /// 0: not in the param.
    pub stride: u32,
    pub align: u32,
    /// `1 << SPA_DATA_*`.
    pub data_type: u32,
}

/// Builds the `Buffers` param.
pub fn build_buffer(blocks: u32, size: u32, stride: u32, datatype: u32) -> BufferParam {
    assert!(blocks > 0);
    assert!(datatype > 0);
    BufferParam {
        buffers: (PWR_BUFFERS, PWR_BUFFERS_MIN, 32),
        blocks,
        size,
        stride,
        align: PWR_ALIGN,
        data_type: datatype,
    }
}

/// An
/// EnumFormat with one fixated modifier.
pub fn fixate_format(
    drm_format: u32,
    width: u32,
    height: u32,
    framerate: u32,
    modifier: u64,
) -> FormatParam {
    FormatParam {
        drm_format,
        spa_format: pw_from_drm_fourcc(drm_format),
        modifiers: vec![modifier],
        fixated: true,
        width,
        height,
        framerate,
    }
}

/// Builds the `EnumFormat` param.
pub fn build_format(
    drm_format: u32,
    width: u32,
    height: u32,
    framerate: u32,
    modifiers: &[u64],
) -> FormatParam {
    FormatParam {
        drm_format,
        spa_format: pw_from_drm_fourcc(drm_format),
        modifiers: modifiers.to_vec(),
        fixated: false,
        width,
        height,
        framerate,
    }
}

/// Opens an anonymous shared memory file.
pub fn anonymous_shm_open() -> Option<OwnedFd> {
    rustix::fs::memfd_create("hyperwm-portal-shm", rustix::fs::MemfdFlags::CLOEXEC).ok()
}

/// Wraps a shared memory file in a `wl_shm` buffer.
pub fn import_wl_shm_buffer(
    fd: Option<&OwnedFd>,
    fmt: u32,
    width: i32,
    height: i32,
    stride: i32,
) -> Sp<wayland::CcWlBuffer> {
    let size = stride * height;

    let Some(fd) = fd else {
        return Sp::null();
    };

    let pm = G_PORTAL_MANAGER.pin();
    let shm = pm.wayland_connection.shm.get();
    if !shm.valid() {
        return Sp::null();
    }
    let Some(pool_proxy) = shm.send_create_pool(fd.as_fd(), size) else {
        return Sp::null();
    };
    let pool = wayland::CcWlShmPool::new(pool_proxy);
    let Some(buffer_proxy) =
        pool.send_create_buffer(0, width, height, stride, wayland::WlShmFormat(fmt))
    else {
        return Sp::null();
    };
    wayland::CcWlBuffer::new(buffer_proxy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_names_lose_quotes_and_markers() {
        assert_eq!(sanitize_name_for_window_list("a'b\"c$d`e"), "a b c d e");
        assert_eq!(sanitize_name_for_window_list("x[HE>]y"), "x[HE> y");
        assert_eq!(sanitize_name_for_window_list("]>]"), "]> ");
    }

    #[test]
    fn logical_sizes_round_and_stay_positive() {
        assert_eq!(logical_output_size(2560, 1.25), 2048);
        assert_eq!(logical_output_size(1920, 0.0), 1920);
        assert_eq!(logical_output_size(1, 4.0), 1);
        assert_eq!(logical_output_size(3, 2.0), 2);
    }

    #[test]
    fn spa_formats_follow_the_drm_table() {
        use spa_video_format as spa;
        assert_eq!(pw_from_drm_fourcc(DRM_FORMAT_ARGB8888), spa::BGRA);
        assert_eq!(pw_from_drm_fourcc(DRM_FORMAT_XRGB8888), spa::BGRX);
        assert_eq!(pw_from_drm_fourcc(DRM_FORMAT_ABGR8888), spa::RGBA);
        assert_eq!(pw_from_drm_fourcc(DRM_FORMAT_BGR888), spa::BGR);
        assert_eq!(pw_from_drm_fourcc(DRM_FORMAT_BGRA1010102), spa::BGRA_102LE);
        assert_eq!(pw_strip_alpha(spa::BGRA), spa::BGRX);
        assert_eq!(pw_strip_alpha(spa::ARGB_210LE), spa::XRGB_210LE);
        assert_eq!(pw_strip_alpha(spa::BGRX), spa::UNKNOWN);
        assert_eq!(pw_strip_alpha(spa::NV12), spa::UNKNOWN);
    }

    #[test]
    fn shm_and_drm_formats_map_both_ways() {
        assert_eq!(wl_shm_from_drm_fourcc(DRM_FORMAT_ARGB8888), 0);
        assert_eq!(wl_shm_from_drm_fourcc(DRM_FORMAT_XRGB8888), 1);
        assert_eq!(
            wl_shm_from_drm_fourcc(DRM_FORMAT_ABGR2101010),
            DRM_FORMAT_ABGR2101010
        );
        assert_eq!(drm_fourcc_from_shm(0), DRM_FORMAT_ARGB8888);
        assert_eq!(drm_fourcc_from_shm(1), DRM_FORMAT_XRGB8888);
        assert_eq!(drm_fourcc_from_shm(DRM_FORMAT_BGR888), DRM_FORMAT_BGR888);
    }

    #[test]
    fn random_names_have_six_digits() {
        let name = get_rand_name("hyperwm-portal-streaming-");
        assert!(name.starts_with("hyperwm-portal-streaming-"));
        let digits = &name["hyperwm-portal-streaming-".len()..];
        assert_eq!(digits.len(), 6);
        assert!(digits.bytes().all(|b| b.is_ascii_digit()));
    }

    #[test]
    fn buffer_param_has_the_default_layout() {
        let p = build_buffer(1, 4096, 64, 1 << 2);
        assert_eq!(p.buffers, (4, 2, 32));
        assert_eq!(p.align, 16);
        assert_eq!(p.blocks, 1);
    }

    #[test]
    fn format_params_carry_their_modifiers() {
        let p = build_format(DRM_FORMAT_XRGB8888, 10, 20, 60, &[0, 1]);
        assert_eq!(p.spa_format, spa_video_format::BGRX);
        assert_eq!(p.modifiers, [0, 1]);
        assert!(!p.fixated);
        let f = fixate_format(DRM_FORMAT_XRGB8888, 10, 20, 60, 1);
        assert!(f.fixated);
        assert_eq!(f.modifiers, [1]);
    }

    #[test]
    fn anonymous_shm_is_a_fresh_file() {
        let fd = anonymous_shm_open().unwrap();
        assert_eq!(rustix::fs::fstat(&fd).unwrap().st_size, 0);
    }
}
