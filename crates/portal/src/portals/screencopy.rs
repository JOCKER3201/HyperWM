// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md section "The portal and its stream".
//
// The PipeWire stream is shared/stream_backend.rs (hyperwm-pipewire-stream); buffers are buffer ids and `Rc<Buffer>`; the param_changed POD is hyperwm-pipewire-stream's `NegotiatedFormat`.
// The EnumFormat, Buffers and Meta PODs are hyperwm-pipewire-stream's: the portal hands it FormatParams, the DONT_FIXATE choice arrives as NegotiatedFormat::dont_fixate with its modifier_choices, and build_buffer's blocks, size and stride go to set_buffer_layout.
// The dmabuf allocator is the IDmabufAllocator; with no allocator, dmabuf allocation fails.
// Start's wait for the PipeWire node yields to the loop (10 ms steps) instead of iterating the PipeWire loop; the Wayland waits stay synchronous.
// "NOSESSION" (not a valid D-Bus error name) is org.freedesktop.DBus.Error.Failed with the same message.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use hypertk_protocols::ext_image_copy_capture_v1 as ext_icc;
use hypertk_protocols::{linux_dmabuf_v1, wayland, wlr_screencopy_unstable_v1 as wlr_sc};
use hyperwm_drm::{DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR};
use hyperwm_pipewire_stream::{
    BufferMemory, BufferPlane, DamageRect, FrameMeta, NegotiatedFormat, StreamBuffer, StreamEvents,
    StreamState,
};
use hyperwm_utils::memory::{Mut, Object, Pinned, Sp, Up, Wp, make_unique};
use zbus::fdo;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, StructureBuilder, Value};

use crate::core::dbus_bridge::Bridge;
use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::dbus_defines::{
    DbUasv, VariantMap, get, register_portal_interface, unregister_portal_interface, variant,
};
use crate::helpers::timer::Timer;
use crate::log;
use crate::protocols::hyperwm_toplevel_export_v1 as toplevel_export;
use crate::protocols::hyperwm_workspace_image_capture_source_v1 as ws_source;
use crate::rassert;
use crate::shared::dmabuf_allocator::BufferObject;
use crate::shared::image_copy_capture::ImageCopyCapture;
use crate::shared::screencopy_shared::{
    PWR_BUFFERS, PWR_BUFFERS_MIN, SelectionData, SelectionType, anonymous_shm_open, build_buffer,
    build_format, drm_fourcc_from_shm, fixate_format, get_rand_name, import_wl_shm_buffer,
    prompt_for_screencopy_selection, pw_from_drm_fourcc, pw_strip_alpha, spa_video_format,
    wl_shm_from_drm_fourcc,
};
use crate::shared::session::{
    DbusRequest, DbusSession, create_dbus_request, create_dbus_session, release_request,
    release_session,
};
use crate::shared::stream_backend::{FormatParam, IStream, IStreamFactory};

const MAX_RETRIES: u32 = 10;
const MAX_DMABUF_RETRIES: u32 = 2;

/// `SPA_ID_INVALID`: no id.
pub const SPA_ID_INVALID: u32 = u32::MAX;
/// Nanoseconds per second.
const SPA_NSEC_PER_SEC: u64 = 1_000_000_000;
/// `SPA_DATA_MemFd`: buffer data in a memfd.
const SPA_DATA_MEMFD: u32 = 2;
/// `SPA_DATA_DmaBuf`: buffer data in a dmabuf.
const SPA_DATA_DMABUF: u32 = 3;

/// The cursor modes of the ScreenCast portal (a bit mask).
pub mod cursor_modes {
    pub const HIDDEN: u32 = 1;
    pub const EMBEDDED: u32 = 2;
    pub const METADATA: u32 = 4;
}
use cursor_modes::{EMBEDDED, HIDDEN, METADATA};

/// The source types of the ScreenCast portal (a bit mask).
pub mod source_types {
    pub const MONITOR: u32 = 1;
    pub const WINDOW: u32 = 2;
    pub const VIRTUAL: u32 = 4;
}
use source_types::{MONITOR, VIRTUAL, WINDOW};

/// Where a frame is in its life: queued, ready, failed or waiting for a
/// renegotiation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameStatus {
    #[default]
    None = 0,
    Queued,
    Ready,
    Failed,
    Reneg,
}

/// A PipeWire buffer and the memory behind it.
pub struct Buffer {
    pub is_dmabuf: bool,
    pub w: u32,
    pub h: u32,
    pub fmt: u32,
    pub plane_count: i32,

    pub fd: Vec<OwnedFd>,
    pub size: [u32; 4],
    pub stride: [u32; 4],
    pub offset: [u32; 4],

    pub bo: Option<BufferObject>,

    pub wl_buffer: Sp<wayland::CcWlBuffer>,
    pub pw_buffer: u32,
}

/// `sharingData.frameInfoSHM`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameInfoShm {
    pub w: u32,
    pub h: u32,
    pub size: u32,
    pub stride: u32,
    pub fmt: u32,
}

/// `sharingData.frameInfoDMA`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameInfoDma {
    pub w: u32,
    pub h: u32,
    pub fmt: u32,
}

/// One rectangle of `sharingData.damage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageBox {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The state of what a session shares: the active frame, its callbacks and
/// the counters of its failures.
#[derive(Clone)]
pub struct SharingData {
    pub active: bool,
    pub frame_callback: Sp<wlr_sc::CcZwlrScreencopyFrameV1>,
    pub window_frame_callback: Sp<toplevel_export::CcHyperwmToplevelExportFrameV1>,
    pub icc: Sp<ImageCopyCapture>,
    pub icc_modifiers: Vec<u64>,
    pub icc_constraints_changed: bool,
    pub icc_renegotiating: bool,
    pub icc_buffer_wait_started: Option<Instant>,
    pub started: bool,
    pub frame_timer_pending: bool,
    pub frame_timer_generation: u64,
    pub status: FrameStatus,
    pub tv_sec: u64,
    pub tv_nsec: u32,
    pub tv_timestamp_ns: u64,
    pub node_id: u32,
    pub pipewire_serial: u64,
    pub framerate: u32,
    pub transform: u32,
    pub begun_frame: SystemTime,
    pub copy_retries: u32,
    /// Screencopy and toplevel export frames that failed since the last
    /// ready one (see `on_failed`).
    pub failed_frames: u32,

    pub frame_info_shm: FrameInfoShm,
    pub frame_info_dma: FrameInfoDma,

    pub damage: [DamageBox; 4],
    pub damage_count: u32,
}

impl Default for SharingData {
    fn default() -> Self {
        SharingData {
            active: false,
            frame_callback: Sp::null(),
            window_frame_callback: Sp::null(),
            icc: Sp::null(),
            icc_modifiers: Vec::new(),
            icc_constraints_changed: false,
            icc_renegotiating: false,
            icc_buffer_wait_started: None,
            started: false,
            frame_timer_pending: false,
            frame_timer_generation: 0,
            status: FrameStatus::None,
            tv_sec: 0,
            tv_nsec: 0,
            tv_timestamp_ns: 0,
            node_id: SPA_ID_INVALID,
            pipewire_serial: 0,
            framerate: 60,
            transform: 0,
            begun_frame: SystemTime::now(),
            copy_retries: 0,
            failed_frames: 0,
            frame_info_shm: FrameInfoShm::default(),
            frame_info_dma: FrameInfoDma::default(),
            damage: [DamageBox::default(); 4],
            damage_count: 0,
        }
    }
}

/// A ScreenCast session.
pub struct ScSession {
    pub appid: String,
    pub request_handle: OwnedObjectPath,
    pub session_handle: OwnedObjectPath,
    pub cursor_mode: Mut<u32>,
    pub persist_mode: Mut<u32>,

    pub request: Mut<Up<DbusRequest>>,
    pub session: Mut<Up<DbusSession>>,
    pub selection: Mut<SelectionData>,
    pub self_: Mut<Wp<ScSession>>,

    pub sharing_data: Mut<SharingData>,
}

impl Object for ScSession {}

/// `spa_video_info_raw`, the parts the portal reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoInfo {
    /// `SPA_VIDEO_FORMAT_*`.
    pub format: u32,
    pub modifier: u64,
    pub width: u32,
    pub height: u32,
    pub max_framerate: (u32, u32),
}

/// The PipeWire stream of a session.
pub struct PwStream {
    pub session: Wp<ScSession>,
    pub stream: Mut<Option<Rc<dyn IStream>>>,
    pub stream_state: Mut<bool>,
    pub current_pw_buffer: Mut<Option<Rc<Buffer>>>,
    pub pw_video_info: Mut<VideoInfo>,
    pub seq: Mut<u64>,
    pub is_dma: Mut<bool>,
    pub dma_buf_retries: Mut<u32>,
    pub dma_buf_failed: Mut<bool>,
    pub buffer_retry_pending: Mut<bool>,
    pub buffer_generation: Mut<u64>,

    pub buffers: Mut<Vec<Rc<Buffer>>>,
}

impl Object for PwStream {}

impl PwStream {
    fn new(session: Wp<ScSession>) -> Self {
        PwStream {
            session,
            stream: Mut::new(None),
            stream_state: Mut::new(false),
            current_pw_buffer: Mut::new(None),
            pw_video_info: Mut::new(VideoInfo::default()),
            seq: Mut::new(0),
            is_dma: Mut::new(false),
            dma_buf_retries: Mut::new(0),
            dma_buf_failed: Mut::new(false),
            buffer_retry_pending: Mut::new(false),
            buffer_generation: Mut::new(0),
            buffers: Mut::new(Vec::new()),
        }
    }

    fn update_params(&self, params: &[FormatParam]) {
        if let Some(stream) = self.stream.get() {
            stream.update_params(params);
        }
    }
}

/// The compositor's capture managers.
#[derive(Default)]
pub struct ScreencopyState {
    pub screencopy: Mut<Sp<wlr_sc::CcZwlrScreencopyManagerV1>>,
    pub toplevel: Mut<Sp<toplevel_export::CcHyperwmToplevelExportManagerV1>>,
    pub icc: Mut<Sp<ext_icc::CcExtImageCopyCaptureManagerV1>>,
    pub workspace_source: Mut<Sp<ws_source::CcHyperwmWorkspaceImageCaptureSourceManagerV1>>,
}

/// The ScreenCast portal.
pub struct ScreencopyPortal {
    pub pipewire: Mut<Up<PipewireConnection>>,
    sessions: Mut<Vec<Up<ScSession>>>,
    pub(crate) state: ScreencopyState,
}

impl Object for ScreencopyPortal {
    fn destructor(&self) {
        unregister_portal_interface::<ScreenCastInterface>();
        // Members are destroyed in this order.
        self.sessions.clear();
        self.pipewire.reset();
    }
}

/// The portal's PipeWire connection: its streams.
pub struct PipewireConnection {
    streams: Mut<Vec<Up<PwStream>>>,
    factory: Rc<dyn IStreamFactory>,
}

impl Object for PipewireConnection {}

/// The ScreenCast portal of the portal manager.
pub fn screencopy() -> Pinned<ScreencopyPortal> {
    G_PORTAL_MANAGER.pin().portals.screencopy.pin()
}

/// The portal's PipeWire connection.
pub fn pipewire() -> Pinned<PipewireConnection> {
    screencopy().pipewire.pin()
}

//
fn get_full_restore_struct(data: &SelectionData, cursor: u32) -> OwnedValue {
    let mut map_data = VariantMap::new();

    match data.type_ {
        SelectionType::Geometry => {
            map_data.insert("output".to_owned(), variant(data.output.clone()));
            map_data.insert(
                "geometry".to_owned(),
                variant((data.x, data.y, data.w, data.h)),
            );
        }
        SelectionType::Output => {
            map_data.insert("output".to_owned(), variant(data.output.clone()));
        }
        SelectionType::Workspace => {
            map_data.insert("workspace".to_owned(), variant(data.workspace.clone()));
        }
        SelectionType::Window => {
            map_data.insert(
                "windowHandle".to_owned(),
                variant(crate::shared::toplevel_manager::handle_id(
                    &data.window_handle,
                )),
            );
            map_data.insert("windowClass".to_owned(), variant(data.window_class.clone()));
        }
        _ => log!(Err, "[screencopy] wonk selection in token saving"),
    }
    let now = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    map_data.insert("timeIssued".to_owned(), variant(now));
    map_data.insert("token".to_owned(), variant("todo"));
    map_data.insert("withCursor".to_owned(), variant(cursor));

    let restore_data = Value::from(map_data);

    let structure = StructureBuilder::new()
        .add_field("hyperwm")
        .add_field(3u32)
        .append_field(Value::Value(Box::new(restore_data)))
        .build()
        .expect("a (suv) structure");
    variant(structure)
}

/// The restore data a client hands back (`restore_data` = `(suv)`).
struct RestoreData {
    exists: bool,
    has_workspace: bool,
    token: String,
    output: String,
    window_handle: u64,
    with_cursor: bool,
    time_issued: u64,
    window_class: String,
    workspace: String,
    geometry: (u32, u32, u32, u32),
}

fn unwrap_variant(value: Value<'static>) -> Value<'static> {
    match value {
        Value::Value(inner) => unwrap_variant(*inner),
        other => other,
    }
}

fn owned(value: Value<'static>) -> fdo::Result<OwnedValue> {
    value
        .try_to_owned()
        .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))
}

/// Parses the restore data (`(suv)`): the issuer, the version and the data.
fn parse_suv(val: &OwnedValue) -> fdo::Result<(String, u32, Value<'static>)> {
    let bad = || fdo::Error::InvalidArgs("restore_data is not (suv)".into());
    let value = unwrap_variant(Value::from(
        val.try_clone()
            .map_err(|e| fdo::Error::InvalidArgs(e.to_string()))?,
    ));
    let Value::Structure(structure) = value else {
        return Err(bad());
    };
    let mut fields = structure.into_fields().into_iter();
    let (Some(Value::Str(issuer)), Some(Value::U32(version)), Some(data), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(bad());
    };
    Ok((issuer.to_string(), version, unwrap_variant(data)))
}

impl ScreencopyPortal {
    /// Handles `CreateSession`.
    pub fn on_create_session(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _opts: VariantMap,
    ) -> fdo::Result<DbUasv> {
        G_PORTAL_MANAGER.pin().helpers.toplevel.pin().activate();

        log!(Log, "[screencopy] New session:");
        log!(Log, "[screencopy]  | {}", request_handle.as_str());
        log!(Log, "[screencopy]  | {}", session_handle.as_str());
        log!(Log, "[screencopy]  | appid: {}", app_id);

        let session = make_unique(ScSession {
            appid: app_id,
            request_handle: request_handle.clone(),
            session_handle: session_handle.clone(),
            cursor_mode: Mut::new(HIDDEN),
            persist_mode: Mut::new(0),
            request: Mut::new(Up::null()),
            session: Mut::new(Up::null()),
            selection: Mut::new(SelectionData::default()),
            self_: Mut::new(Wp::null()),
            sharing_data: Mut::new(SharingData::default()),
        });
        let psession: Wp<ScSession> = session.downgrade();
        self.sessions.push(session);
        let ps = psession.pin();
        ps.self_.set(psession.clone());

        // create objects
        ps.session.set(create_dbus_session(session_handle));
        let weak = psession.clone();
        ps.session.pin().on_destroy.set(Some(Rc::new(move || {
            let Some(s) = weak.try_pin() else { return };
            if s.sharing_data.borrow().active {
                pipewire().destroy_stream(&s);
                log!(Log, "[screencopy] Stream destroyed");
            }
            release_session(&s.session);
            log!(Log, "[screencopy] Session destroyed");

            // deactivate toplevel so it doesn't listen and waste battery
            G_PORTAL_MANAGER.pin().helpers.toplevel.pin().deactivate();

            // A closed session is dropped (with its request object and the toplevel handle of its selection); a later Start on its handle does not share again.
            let me: *const ScSession = &*s;
            screencopy()
                .sessions
                .erase_if(|other| std::ptr::eq(&**other, me));
        })));
        ps.request.set(create_dbus_request(request_handle));
        let weak = psession.clone();
        ps.request.pin().on_destroy.set(Some(Rc::new(move || {
            if let Some(s) = weak.try_pin() {
                release_request(&s.request);
            }
        })));

        Ok((0, HashMap::new()))
    }

    /// Handles `SelectSources`.
    pub fn on_select_sources(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        log!(Log, "[screencopy] SelectSources:");
        log!(Log, "[screencopy]  | {}", request_handle.as_str());
        log!(Log, "[screencopy]  | {}", session_handle.as_str());
        log!(Log, "[screencopy]  | appid: {}", app_id);

        let psession = self.get_session(&session_handle);
        let (cursor_mode_cfg, max_fps) = {
            let pm = G_PORTAL_MANAGER.pin();
            let config = pm.config.borrow();
            (config.cursor_mode, config.max_fps)
        };

        let Some(psession) = psession else {
            log!(Err, "[screencopy] SelectSources: no session found??");
            return Err(fdo::Error::Failed("No session found".into()));
        };

        if cursor_mode_cfg == HIDDEN as i64 || cursor_mode_cfg == EMBEDDED as i64 {
            psession.cursor_mode.set(cursor_mode_cfg as u32);
            log!(
                Log,
                "[screencopy] default cursor_mode to {}",
                psession.cursor_mode.get()
            );
        }

        let mut restore_data = RestoreData {
            exists: false,
            has_workspace: false,
            token: String::new(),
            output: String::new(),
            window_handle: 0,
            with_cursor: false,
            time_issued: 0,
            window_class: String::new(),
            workspace: String::new(),
            geometry: (0, 0, 0, 0),
        };

        for (key, val) in &options {
            if key == "cursor_mode" {
                let mode = get::<u32>(val)?;
                if mode == METADATA {
                    // the portal spec actually says to kill the session here, but what's the point
                    log!(
                        Log,
                        "[screencopy] unsupported cursor_mode {}, fallback to {}",
                        mode,
                        psession.cursor_mode.get()
                    );
                } else {
                    psession.cursor_mode.set(mode);
                    log!(
                        Log,
                        "[screencopy] option cursor_mode to {}",
                        psession.cursor_mode.get()
                    );
                }
            } else if key == "restore_data" {
                // suv
                // v -> r(susbt) -> v2
                // v -> a(sv) -> v3
                let (issuer, version, data) = parse_suv(val)?;

                if issuer != "hyperwm" {
                    log!(Log, "[screencopy] Restore token from {}, ignoring", issuer);
                    continue;
                }

                log!(
                    Log,
                    "[screencopy] Restore token from {} ver {}",
                    issuer,
                    version
                );

                if version != 2 && version != 3 {
                    log!(Log, "[screencopy] Restore token ver unsupported, skipping");
                    continue;
                }

                if version == 2 {
                    let susbt = get::<(String, u32, String, bool, u64)>(&owned(data)?)?;

                    restore_data.exists = true;

                    restore_data.token = susbt.0;
                    restore_data.window_handle = susbt.1 as u64;
                    restore_data.output = susbt.2;
                    restore_data.with_cursor = susbt.3;
                    restore_data.time_issued = susbt.4;

                    log!(
                        Log,
                        "[screencopy] Restore token v2 {} with data: {} {} {} {}",
                        restore_data.token,
                        restore_data.window_handle,
                        restore_data.output,
                        restore_data.with_cursor,
                        restore_data.time_issued
                    );
                } else {
                    // ver 3
                    let sv = get::<HashMap<String, OwnedValue>>(&owned(data)?)?;

                    restore_data.exists = true;

                    for (tkkey, tkval) in &sv {
                        match tkkey.as_str() {
                            "output" => restore_data.output = get::<String>(tkval)?,
                            "windowHandle" => restore_data.window_handle = get::<u64>(tkval)?,
                            "windowClass" => restore_data.window_class = get::<String>(tkval)?,
                            "workspace" => {
                                restore_data.workspace = get::<String>(tkval)?;
                                restore_data.has_workspace = true;
                            }
                            "withCursor" => {
                                restore_data.with_cursor = get::<u32>(tkval)? == EMBEDDED
                            }
                            "timeIssued" => restore_data.time_issued = get::<u64>(tkval)?,
                            "token" => restore_data.token = get::<String>(tkval)?,
                            "geometry" => {
                                restore_data.geometry = get::<(u32, u32, u32, u32)>(tkval)?
                            }
                            _ => log!(Log, "[screencopy] restore token v3, unknown prop {}", tkkey),
                        }
                    }

                    log!(
                        Log,
                        "[screencopy] Restore token v3 {} with data: {} {} {} {} {}",
                        restore_data.token,
                        restore_data.window_handle,
                        restore_data.window_class,
                        restore_data.output,
                        restore_data.with_cursor,
                        restore_data.time_issued
                    );
                }
            } else if key == "persist_mode" {
                psession.persist_mode.set(get::<u32>(val)?);
                log!(
                    Log,
                    "[screencopy] option persist_mode to {}",
                    psession.persist_mode.get()
                );
            } else {
                log!(Log, "[screencopy] unused option {}", key);
            }
        }

        let pm = G_PORTAL_MANAGER.pin();
        let toplevel = pm.helpers.toplevel.pin();
        let restore_data_valid = restore_data.exists
            && ((!restore_data.output.is_empty() && pm.get_output_from_name(&restore_data.output).is_some()) // output exists
                || (!restore_data.window_class.is_empty() && toplevel.handle_from_class(&restore_data.window_class).valid()) // window exists
                || (restore_data.has_workspace
                    && self.has_workspace_capabilities()
                    && pm.helpers.workspace_tracker.pin().from_name(&restore_data.workspace).valid()));

        let mut sharedata = SelectionData::default();
        if restore_data_valid {
            log!(Log, "[screencopy] restore data valid, not prompting");

            let window = !restore_data.window_class.is_empty();
            let workspace = restore_data.has_workspace;
            let geometry = restore_data.geometry.2 > 0 && restore_data.geometry.3 > 0;
            let handlematch = if window && restore_data.window_handle != 0 {
                toplevel.handle_from_handle_full(restore_data.window_handle)
            } else {
                Sp::null()
            };

            if workspace {
                let ws = if self.has_workspace_capabilities() {
                    pm.helpers
                        .workspace_tracker
                        .pin()
                        .from_name(&restore_data.workspace)
                } else {
                    Sp::null()
                };
                if ws.valid() {
                    sharedata.workspace = restore_data.workspace.clone();
                    sharedata.workspace_handle = ws.downgrade();
                    sharedata.type_ = SelectionType::Workspace;
                }
            } else if window {
                let handle = if handlematch.valid() {
                    handlematch
                } else {
                    toplevel.handle_from_class(&restore_data.window_class)
                };
                if handle.valid() {
                    sharedata.window_class = restore_data.window_class.clone();
                    sharedata.window_handle = handle.handle.clone();
                    sharedata.type_ = SelectionType::Window;
                }
            } else {
                sharedata.output = restore_data.output.clone();
                sharedata.type_ = if geometry {
                    SelectionType::Geometry
                } else {
                    SelectionType::Output
                };

                if geometry {
                    sharedata.x = restore_data.geometry.0;
                    sharedata.y = restore_data.geometry.1;
                    sharedata.w = restore_data.geometry.2;
                    sharedata.h = restore_data.geometry.3;
                }
            }

            sharedata.allow_token = true; // user allowed token before
            psession.cursor_mode.set(if restore_data.with_cursor {
                EMBEDDED
            } else {
                HIDDEN
            });
        }
        drop(toplevel);
        drop(pm);

        if sharedata.type_ == SelectionType::Invalid {
            log!(
                Log,
                "[screencopy] restore data invalid / missing, prompting"
            );

            sharedata = prompt_for_screencopy_selection();
        }

        log!(
            Log,
            "[screencopy] SHAREDATA returned selection {}",
            sharedata.type_ as i32
        );

        if sharedata.type_ == SelectionType::Window && !self.state.toplevel.get().valid() {
            log!(
                Err,
                "[screencopy] Requested type window for no toplevel export protocol!"
            );
            sharedata.type_ = SelectionType::Invalid;
        } else if sharedata.type_ == SelectionType::Workspace {
            let workspace = sharedata.workspace_handle.lock();
            if !self.has_workspace_capabilities()
                || !workspace.valid()
                || workspace.removed.get()
                || !workspace.handle.get().valid()
            {
                sharedata.type_ = SelectionType::Invalid;
            }

            psession.sharing_data.borrow_mut().framerate = if max_fps > 0 {
                max_fps.clamp(1, u32::MAX as i64) as u32
            } else {
                60
            };
        } else if sharedata.type_ == SelectionType::Output
            || sharedata.type_ == SelectionType::Geometry
        {
            let poutput = G_PORTAL_MANAGER
                .pin()
                .get_output_from_name(&sharedata.output);

            if let Some(poutput) = poutput.and_then(|o| o.try_pin()) {
                let refresh = poutput.refresh_rate.get();
                psession.sharing_data.borrow_mut().framerate = if max_fps <= 0 {
                    refresh as u32
                } else {
                    // Clamp the refresh rate to 1..=max_fps.
                    let hi = max_fps as f32;
                    let clamped = if refresh < 1.0 {
                        1.0
                    } else if hi < refresh {
                        hi
                    } else {
                        refresh
                    };
                    clamped as u32
                };
            }
        }

        let invalid = sharedata.type_ == SelectionType::Invalid;
        psession.selection.set(sharedata);

        Ok((if invalid { 1 } else { 0 }, HashMap::new()))
    }

    /// Handles `Start`.
    pub async fn on_start(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        _opts: VariantMap,
    ) -> fdo::Result<DbUasv> {
        log!(Log, "[screencopy] Start:");
        log!(Log, "[screencopy]  | {}", request_handle.as_str());
        log!(Log, "[screencopy]  | {}", session_handle.as_str());
        log!(Log, "[screencopy]  | appid: {}", app_id);
        log!(Log, "[screencopy]  | parent_window: {}", parent_window);

        let Some(psession) = self.get_session(&session_handle) else {
            log!(Err, "[screencopy] Start: no session found??");
            return Err(fdo::Error::Failed("No session found".into()));
        };
        let weak = psession.self_.get();
        drop(psession);

        let active = weak.pin().sharing_data.borrow().active;
        if active || !self.start_sharing(&weak).await {
            return Ok((2, HashMap::new()));
        }

        let psession = weak.pin();
        psession.sharing_data.borrow_mut().started = true;

        let mut options = VariantMap::new();

        let selection = psession.selection.get();
        if selection.allow_token {
            // give them a token :)
            options.insert(
                "restore_data".to_owned(),
                get_full_restore_struct(&selection, psession.cursor_mode.get()),
            );
            options.insert("persist_mode".to_owned(), variant(2u32));

            log!(
                Log,
                "[screencopy] Sent restore token to {}",
                psession.session_handle.as_str()
            );
        }

        let type_ = match selection.type_ {
            SelectionType::Output => MONITOR,
            SelectionType::Window => WINDOW,
            SelectionType::Geometry | SelectionType::Workspace => VIRTUAL,
            _ => 0,
        };
        options.insert("source_type".to_owned(), variant(type_));

        let mut streams: Vec<(u32, HashMap<String, OwnedValue>)> = Vec::new();

        let data = psession.sharing_data.get();
        let mut stream_data = VariantMap::new();
        stream_data.insert("position".to_owned(), variant((0i32, 0i32)));
        stream_data.insert(
            "size".to_owned(),
            variant((data.frame_info_shm.w as i32, data.frame_info_shm.h as i32)),
        );
        stream_data.insert("source_type".to_owned(), variant(type_));

        if selection.type_ == SelectionType::Output && !selection.output.is_empty() {
            stream_data.insert("mapping_id".to_owned(), variant(selection.output.clone()));
        }

        if data.pipewire_serial != 0 {
            stream_data.insert("pipewire-serial".to_owned(), variant(data.pipewire_serial));
        }

        streams.push((data.node_id, stream_data));

        options.insert("streams".to_owned(), variant(streams));

        Ok((0, options))
    }

    /// Starts sharing the session's source.
    async fn start_sharing(&self, weak: &Wp<ScSession>) -> bool {
        let psession = weak.pin();
        if psession.selection.borrow().type_ == SelectionType::Invalid {
            return false;
        }

        psession.sharing_data.borrow_mut().active = true;
        let fail = |s: &ScSession| {
            pipewire().destroy_stream(s);
            false
        };

        if psession.selection.borrow().type_ == SelectionType::Workspace {
            if !psession.init_workspace_capture() {
                return fail(&psession);
            }

            let w = weak.clone();
            let complete = move || {
                let Some(s) = w.try_pin() else { return true };
                let data = s.sharing_data.borrow();
                !data.active || (data.icc.valid() && data.icc.ready())
            };
            if !wait_for_capture_constraints(&complete) || !psession.sharing_data.borrow().active {
                log!(
                    Err,
                    "[screencopy] Couldn't obtain workspace capture constraints"
                );
                return fail(&psession);
            }
        } else {
            self.start_frame_copy(&psession);

            let pm = G_PORTAL_MANAGER.pin();
            if !pm.dispatch() || !pm.roundtrip() {
                return fail(&psession);
            }
        }

        let (dma_fmt, shm_fmt) = {
            let data = psession.sharing_data.borrow();
            (data.frame_info_dma.fmt, data.frame_info_shm.fmt)
        };
        if (dma_fmt == DRM_FORMAT_INVALID && shm_fmt == DRM_FORMAT_INVALID)
            || !pipewire().create_stream(&psession)
        {
            return fail(&psession);
        }
        drop(psession);

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let Some(s) = weak.try_pin() else {
                return false;
            };
            let (active, node_id) = {
                let data = s.sharing_data.borrow();
                (data.active, data.node_id)
            };
            if !active || node_id != SPA_ID_INVALID {
                break;
            }
            if Instant::now() >= deadline {
                log!(Err, "[pipewire] Failed to initialize stream: timed out");
                return fail(&s);
            }
            drop(s);
            hypertk_core::sleep(Duration::from_millis(10)).await;
        }

        let psession = weak.pin();
        if !psession.sharing_data.borrow().active
            || pipewire().stream_from_session(&psession).is_none()
        {
            return fail(&psession);
        }

        log!(Log, "[screencopy] Sharing initialized");

        screencopy().queue_next_share_frame(&psession);

        log!(
            Trace,
            "[sc] queued frame in {}ms",
            1000.0 / psession.sharing_data.borrow().framerate as f64
        );
        true
    }

    /// Starts the copy of the next frame.
    pub fn start_frame_copy(&self, session: &ScSession) {
        {
            let mut data = session.sharing_data.borrow_mut();
            data.frame_timer_generation += 1;
            data.frame_timer_pending = false;
        }
        session.start_copy();

        log!(Trace, "[screencopy] frame callbacks initialized");
    }

    /// Queues the next frame after the frame interval.
    pub fn queue_next_share_frame(&self, session: &ScSession) {
        {
            let data = session.sharing_data.borrow();
            if !data.active || data.frame_timer_pending {
                return;
            }
        }

        if let Some(stream) = self.pipewire.pin().stream_from_session(session)
            && !stream.stream_state.get()
        {
            return;
        }

        // calculate frame delta and queue next frame
        let (framerate, begun, copy_retries, workspace) = {
            let data = session.sharing_data.borrow();
            (
                data.framerate,
                data.begun_frame,
                data.copy_retries,
                session.selection.borrow().type_ == SelectionType::Workspace,
            )
        };
        let frame_took_ms = SystemTime::now()
            .duration_since(begun)
            .map_or(0.0, |d| d.as_micros() as f64 / 1000.0);
        let ms_til_next_refresh = 1000.0 / framerate as f64 - frame_took_ms;

        log!(
            Trace,
            "[screencopy] set fps {}, frame took {:.2}ms, ms till next refresh {:.2}, estimated actual fps: {:.2}",
            framerate,
            frame_took_ms,
            ms_til_next_refresh,
            (1000.0 / frame_took_ms).clamp(1.0, (framerate as f64).max(1.0))
        );

        let generation = {
            let mut data = session.sharing_data.borrow_mut();
            data.begun_frame = SystemTime::now();
            data.frame_timer_pending = true;
            data.frame_timer_generation += 1;
            data.frame_timer_generation
        };
        let mut delay = (ms_til_next_refresh - 1.0/* safezone */).clamp(6.0, 1000.0);
        if workspace && copy_retries != 0 {
            delay = delay.max(1000.0f64.min(50.0 * copy_retries as f64));
        }
        let session_wp = session.self_.get();
        G_PORTAL_MANAGER
            .pin()
            .add_timer(Timer::new(delay as f32, move || {
                let Some(session) = session_wp.try_pin() else {
                    return;
                };
                {
                    let data = session.sharing_data.borrow();
                    if !data.active || data.frame_timer_generation != generation {
                        return;
                    }
                }
                screencopy().start_frame_copy(&session);
            }));
    }

    /// Whether the compositor can capture toplevels.
    pub fn has_toplevel_capabilities(&self) -> bool {
        self.state.toplevel.get().valid()
    }

    /// Whether the compositor can capture workspaces.
    pub fn has_workspace_capabilities(&self) -> bool {
        self.state.icc.get().valid()
            && self.state.workspace_source.get().valid()
            && G_PORTAL_MANAGER.pin().helpers.workspace_tracker.valid()
    }

    /// The session at `path`.
    fn get_session(&self, path: &OwnedObjectPath) -> Option<Pinned<ScSession>> {
        let sessions: Vec<Wp<ScSession>> = self
            .sessions
            .borrow()
            .iter()
            .map(|s| s.downgrade())
            .collect();
        sessions
            .into_iter()
            .filter_map(|s| s.try_pin())
            .find(|s| s.session_handle == *path)
    }

    /// Creates the portal.
    pub fn create(mgr: Sp<wlr_sc::CcZwlrScreencopyManagerV1>) -> Up<ScreencopyPortal> {
        let portal = make_unique(ScreencopyPortal {
            pipewire: Mut::new(Up::null()),
            sessions: Mut::new(Vec::new()),
            state: ScreencopyState::default(),
        });

        register_portal_interface(ScreenCastInterface {
            bridge: G_PORTAL_MANAGER.pin().bridge(),
        });

        portal.state.screencopy.set(mgr);
        portal.pipewire.set(make_unique(PipewireConnection::new()));

        log!(Log, "[screencopy] init successful");
        portal
    }

    /// Registers the toplevel export manager.
    pub fn append_toplevel_export(
        &self,
        proto: Sp<toplevel_export::CcHyperwmToplevelExportManagerV1>,
    ) {
        self.state.toplevel.set(proto);

        log!(Log, "[screencopy] Registered for toplevel export");
    }

    /// Registers the image copy capture manager.
    pub fn append_icc(&self, proto: Sp<ext_icc::CcExtImageCopyCaptureManagerV1>) {
        self.state.icc.set(proto);

        log!(Log, "[screencopy] Registered for image copy capture");
    }

    /// Registers the workspace image capture source manager.
    pub fn append_workspace_source(
        &self,
        proto: Sp<ws_source::CcHyperwmWorkspaceImageCaptureSourceManagerV1>,
    ) {
        self.state.workspace_source.set(proto);

        log!(Log, "[screencopy] Registered for hyperwm workspace source");
    }
}

/// Waits until the capture constraints are complete.
fn wait_for_capture_constraints(complete: &dyn Fn() -> bool) -> bool {
    let Some(display) = G_PORTAL_MANAGER.pin().wayland_connection.display.get() else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if display.dispatch_pending().is_err() {
            return false;
        }
        if complete() {
            return true;
        }
        if display.prepare_read().is_err() {
            continue;
        }

        let flush = display.flush();
        let would_block = matches!(&flush, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock);
        if flush.is_err() && !would_block {
            display.cancel_read();
            return false;
        }

        let mut flags = rustix::event::PollFlags::IN;
        if would_block {
            flags |= rustix::event::PollFlags::OUT;
        }
        let fd = display.get_fd();
        let mut fds = [rustix::event::PollFd::new(&fd, flags)];
        let timeout = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 100_000_000,
        };
        let ret = rustix::event::poll(&mut fds, Some(&timeout));
        let revents = fds[0].revents();
        match ret {
            Ok(n) if n > 0 && revents.contains(rustix::event::PollFlags::IN) => {
                if let Err(e) = display.read_events()
                    && e.kind() != std::io::ErrorKind::WouldBlock
                {
                    return false;
                }
            }
            _ => display.cancel_read(),
        }

        if matches!(ret, Err(e) if e != rustix::io::Errno::INTR)
            || revents.intersects(
                rustix::event::PollFlags::ERR
                    | rustix::event::PollFlags::HUP
                    | rustix::event::PollFlags::NVAL,
            )
        {
            return false;
        }
    }
    false
}

impl ScSession {
    /// Starts the copy of a frame.
    pub fn start_copy(&self) {
        let selection = self.selection.get();
        let poutput = G_PORTAL_MANAGER
            .pin()
            .get_output_from_name(&selection.output)
            .and_then(|o| o.try_pin());
        let overlay_cursor: i32 = if self.cursor_mode.get() == EMBEDDED {
            1
        } else {
            0
        };

        if !self.sharing_data.borrow().active {
            log!(Trace, "[sc] startFrameCopy: not copying, inactive session");
            return;
        }

        if selection.type_ == SelectionType::Workspace {
            self.start_workspace_copy();
            return;
        }

        if poutput.is_none()
            && (selection.type_ == SelectionType::Geometry
                || selection.type_ == SelectionType::Output)
        {
            log!(Err, "[screencopy] Output {} not found??", selection.output);
            return;
        }

        {
            let data = self.sharing_data.borrow();
            if (data.frame_callback.valid()
                && (selection.type_ == SelectionType::Geometry
                    || selection.type_ == SelectionType::Output))
                || (data.window_frame_callback.valid() && selection.type_ == SelectionType::Window)
            {
                log!(
                    Err,
                    "[screencopy] tried scheduling on already scheduled cb (type {})",
                    selection.type_ as i32
                );
                return;
            }
        }

        let portal = screencopy();
        if selection.type_ == SelectionType::Geometry {
            let poutput = poutput.expect("checked above");
            let Some(proxy) = portal.state.screencopy.get().send_capture_output_region(
                overlay_cursor,
                &poutput.output,
                selection.x as i32,
                selection.y as i32,
                selection.w as i32,
                selection.h as i32,
            ) else {
                return;
            };
            let mut data = self.sharing_data.borrow_mut();
            data.frame_callback = wlr_sc::CcZwlrScreencopyFrameV1::new(proxy);
            data.transform = 0;
        } else if selection.type_ == SelectionType::Output {
            let poutput = poutput.expect("checked above");
            let Some(proxy) = portal
                .state
                .screencopy
                .get()
                .send_capture_output(overlay_cursor, &poutput.output)
            else {
                return;
            };
            let mut data = self.sharing_data.borrow_mut();
            data.frame_callback = wlr_sc::CcZwlrScreencopyFrameV1::new(proxy);

            // The compositor does not send transformed buffers. If the buffer size matches, send normal.
            // This is not perfect (180 may be wrong) but it's the best we can do.
            let size = if data.frame_info_shm.w > 0 {
                (data.frame_info_shm.w as f32, data.frame_info_shm.h as f32)
            } else {
                (data.frame_info_dma.w as f32, data.frame_info_dma.h as f32)
            };
            if size.0 == poutput.height.get() as f32 && size.1 == poutput.width.get() as f32 {
                data.transform = poutput.transform.get();
            } else {
                data.transform = 0;
            }
        } else if selection.type_ == SelectionType::Window {
            if !selection.window_handle.valid() {
                log!(Err, "[screencopy] selected invalid window?");
                return;
            }
            let Some(proxy) = portal
                .state
                .toplevel
                .get()
                .send_capture_toplevel_with_wlr_toplevel_handle(
                    overlay_cursor,
                    &selection.window_handle,
                )
            else {
                return;
            };
            let mut data = self.sharing_data.borrow_mut();
            data.window_frame_callback =
                toplevel_export::CcHyperwmToplevelExportFrameV1::new(proxy);
            data.transform = 0;
        } else {
            log!(
                Err,
                "[screencopy] Unsupported selection {}",
                selection.type_ as i32
            );
            return;
        }
        drop(portal);

        self.sharing_data.borrow_mut().status = FrameStatus::Queued;

        self.init_callbacks();
    }

    /// Sets the callbacks of the capture frame objects.
    pub fn init_callbacks(&self) {
        let (frame_callback, window_frame_callback) = {
            let data = self.sharing_data.borrow();
            (
                data.frame_callback.clone(),
                data.window_frame_callback.clone(),
            )
        };
        let self_ = self.self_.get();
        if frame_callback.valid() {
            let s = self_.clone();
            frame_callback.set_buffer(move |_, format, width, height, stride| {
                log!(Trace, "[sc] wlrOnBuffer for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_buffer(format.0, width, height, stride);
            });
            let s = self_.clone();
            frame_callback.set_ready(move |_, tv_sec_hi, tv_sec_lo, tv_nsec| {
                log!(Trace, "[sc] wlrOnReady for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_ready(tv_sec_hi, tv_sec_lo, tv_nsec);
                this.sharing_data.borrow_mut().frame_callback.reset();
            });
            let s = self_.clone();
            frame_callback.set_failed(move |_| {
                log!(Trace, "[sc] wlrOnFailed for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_failed(false);
            });
            let s = self_.clone();
            frame_callback.set_damage(move |_, x, y, width, height| {
                log!(Trace, "[sc] wlrOnDamage for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                if this.on_damage(x, y, width, height) {
                    log!(Trace, "[sc] wlr damage: {} {} {} {}", x, y, width, height);
                }
            });
            let s = self_.clone();
            frame_callback.set_linux_dmabuf(move |_, format, width, height| {
                log!(Trace, "[sc] wlrOnDmabuf for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.sharing_data.borrow_mut().frame_info_dma = FrameInfoDma {
                    w: width,
                    h: height,
                    fmt: format,
                };
            });
            let s = self_.clone();
            frame_callback.set_buffer_done(move |_| {
                log!(Trace, "[sc] wlrOnBufferDone for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_buffer_done(false);
            });
        } else if window_frame_callback.valid() {
            let s = self_.clone();
            window_frame_callback.set_buffer(move |_, format, width, height, stride| {
                log!(Trace, "[sc] toplevelOnBuffer for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_buffer(format.0, width, height, stride);
            });
            let s = self_.clone();
            window_frame_callback.set_ready(move |_, tv_sec_hi, tv_sec_lo, tv_nsec| {
                log!(Trace, "[sc] toplevelOnReady for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_ready(tv_sec_hi, tv_sec_lo, tv_nsec);
                this.sharing_data.borrow_mut().window_frame_callback.reset();
            });
            let s = self_.clone();
            window_frame_callback.set_failed(move |_| {
                log!(Trace, "[sc] toplevelOnFailed for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_failed(true);
            });
            let s = self_.clone();
            window_frame_callback.set_damage(move |_, x, y, width, height| {
                log!(Trace, "[sc] toplevelOnDamage for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                if this.on_damage(x, y, width, height) {
                    log!(
                        Trace,
                        "[sc] toplevel damage: {} {} {} {}",
                        x,
                        y,
                        width,
                        height
                    );
                }
            });
            let s = self_.clone();
            window_frame_callback.set_linux_dmabuf(move |_, format, width, height| {
                log!(Trace, "[sc] toplevelOnDmabuf for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.sharing_data.borrow_mut().frame_info_dma = FrameInfoDma {
                    w: width,
                    h: height,
                    fmt: format,
                };
            });
            let s = self_;
            window_frame_callback.set_buffer_done(move |_| {
                log!(Trace, "[sc] toplevelOnBufferDone for {:x}", s.addr());
                let Some(this) = s.try_pin() else { return };
                this.on_buffer_done(true);
            });
        } else {
            log!(Err, "[sc] initCallbacks: no suitable callback");
        }
    }

    /// The `buffer` event of both frame kinds.
    fn on_buffer(&self, format: u32, width: u32, height: u32, stride: u32) {
        let fmt = drm_fourcc_from_shm(format);
        self.sharing_data.borrow_mut().frame_info_shm = FrameInfoShm {
            w: width,
            h: height,
            fmt,
            size: stride.wrapping_mul(height),
            stride,
        };

        // todo: done if ver < 3
    }

    /// The `ready` event of both frame kinds (before the callback's reset).
    fn on_ready(&self, tv_sec_hi: u32, tv_sec_lo: u32, tv_nsec: u32) {
        {
            let mut data = self.sharing_data.borrow_mut();
            data.status = FrameStatus::Ready;
            data.failed_frames = 0;

            data.tv_sec = ((tv_sec_hi as u64) << 32) + tv_sec_lo as u64;
            data.tv_nsec = tv_nsec;
            data.tv_timestamp_ns = data
                .tv_sec
                .wrapping_mul(SPA_NSEC_PER_SEC)
                .wrapping_add(data.tv_nsec as u64);

            log!(
                Trace,
                "[sc] frame timestamp sec: {} nsec: {} combined: {}ns",
                data.tv_sec,
                data.tv_nsec,
                data.tv_timestamp_ns
            );
        }

        let pw = pipewire();
        pw.enqueue(self);

        if pw.stream_from_session(self).is_some() {
            screencopy().queue_next_share_frame(self);
        }
    }

    /// The `failed` event of both frame kinds (`window`: the toplevel export
    /// frame).
    fn on_failed(&self, window: bool) {
        // A failed frame (the source's size changed between the frame's `buffer` event and the copy, or its capture stopped) is dropped and the next one is queued, the PipeWire buffer kept for it, until MAX_RETRIES frames failed in a row (the workspace path's retry rule); then the session stays failed. Keeping the failed frame object would leave a frame scheduled for the next frame timer, which would never queue another.
        let (_expired, failed_frames) = {
            let mut data = self.sharing_data.borrow_mut();
            data.status = FrameStatus::Failed;
            data.failed_frames += 1;
            let expired = if window {
                (Sp::null(), std::mem::take(&mut data.window_frame_callback))
            } else {
                (std::mem::take(&mut data.frame_callback), Sp::null())
            };
            (expired, data.failed_frames)
        };

        if failed_frames > MAX_RETRIES {
            log!(
                Err,
                "[sc] Frame failed after {} retries, not capturing any more",
                MAX_RETRIES
            );
            return;
        }

        log!(
            Log,
            "[sc] Frame failed, retrying ({}/{})",
            failed_frames,
            MAX_RETRIES
        );
        if pipewire().stream_from_session(self).is_some() {
            screencopy().queue_next_share_frame(self);
        }
    }

    /// The `damage` event of both frame kinds; false when it overflowed.
    fn on_damage(&self, x: u32, y: u32, width: u32, height: u32) -> bool {
        let mut data = self.sharing_data.borrow_mut();
        if data.damage_count > 3 {
            data.damage[0] = DamageBox {
                x: 0,
                y: 0,
                w: data.frame_info_dma.w,
                h: data.frame_info_dma.h,
            };
            return false;
        }

        let index = data.damage_count as usize;
        data.damage[index] = DamageBox {
            x,
            y,
            w: width,
            h: height,
        };
        data.damage_count += 1;
        true
    }

    /// The `buffer_done` event of both frame kinds (`window`: the toplevel
    /// export frame).
    fn on_buffer_done(&self, window: bool) {
        let name = if window { "toplevel" } else { "wlr" };
        let reset_callback = |this: &ScSession| {
            let mut data = this.sharing_data.borrow_mut();
            if window {
                data.window_frame_callback.reset();
            } else {
                data.frame_callback.reset();
            }
        };
        let pw = pipewire();
        let Some(pstream) = pw.stream_from_session(self) else {
            log!(Trace, "[sc] {}OnBufferDone: no stream", name);
            self.sharing_data.borrow_mut().status = FrameStatus::None;
            reset_callback(self);
            return;
        };

        let info = pstream.pw_video_info.get();
        let (shm, dma) = {
            let data = self.sharing_data.borrow();
            (data.frame_info_shm, data.frame_info_dma)
        };
        log!(
            Trace,
            "[sc] pw format {} size {}x{}",
            info.format,
            info.width,
            info.height
        );
        log!(
            Trace,
            "[sc] {} format {} size {}x{}",
            name,
            shm.fmt,
            shm.w,
            shm.h
        );
        log!(
            Trace,
            "[sc] {} format dma {} size {}x{}",
            name,
            dma.fmt,
            dma.w,
            dma.h
        );

        let fmt = if pstream.is_dma.get() {
            dma.fmt
        } else {
            shm.fmt
        };
        let pw_fmt = pw_from_drm_fourcc(fmt);
        if (info.format != pw_fmt && info.format != pw_strip_alpha(pw_fmt))
            || (info.width != dma.w || info.height != dma.h)
        {
            log!(Log, "[sc] Incompatible formats, renegotiate stream");
            let _expired = {
                let mut data = self.sharing_data.borrow_mut();
                data.status = FrameStatus::None;
                if window {
                    std::mem::take(&mut data.window_frame_callback)
                } else {
                    Sp::null()
                }
            };
            let _expired_wlr = if window {
                Sp::null()
            } else {
                std::mem::take(&mut self.sharing_data.borrow_mut().frame_callback)
            };
            pw.update_stream_param(&pstream);
            let has_callback = {
                let data = self.sharing_data.borrow();
                if window {
                    data.window_frame_callback.valid()
                } else {
                    data.frame_callback.valid()
                }
            };
            if !has_callback {
                screencopy().queue_next_share_frame(self);
            }
            return;
        }

        if pstream.current_pw_buffer.borrow().is_none() {
            log!(
                Trace,
                "[sc] {}OnBufferDone: dequeue, no current buffer",
                name
            );
            pw.dequeue(self);
        }

        let Some(buffer) = pstream.current_pw_buffer.get() else {
            log!(Log, "[screencopy/pipewire] Out of buffers");
            let retries = {
                let mut data = self.sharing_data.borrow_mut();
                data.status = FrameStatus::None;
                // Renegotiating cannot produce a buffer and breaks the session:
                // pw_stream_update_params() re-enters STREAMING synchronously, so
                // pwStreamStateChange() calls startFrameCopy() and installs a new frame
                // callback. The reset() below then destroys it, leaving the session with
                // no callback and nothing queued.
                let r = data.copy_retries;
                data.copy_retries += 1;
                r
            };
            if retries < MAX_RETRIES {
                log!(
                    Log,
                    "[sc] Retrying screencopy ({}/{})",
                    self.sharing_data.borrow().copy_retries,
                    MAX_RETRIES
                );
            }
            screencopy().queue_next_share_frame(self);
            reset_callback(self);
            return;
        };

        {
            let data = self.sharing_data.borrow();
            if window {
                let cb = data.window_frame_callback.clone();
                drop(data);
                cb.send_copy(&buffer.wl_buffer, 0);
            } else {
                let cb = data.frame_callback.clone();
                drop(data);
                cb.send_copy_with_damage(&buffer.wl_buffer);
            }
        }
        self.sharing_data.borrow_mut().copy_retries = 0;

        log!(Trace, "[sc] {} frame copied", name);
    }
}

/// The D-Bus interface of the ScreenCast portal.
struct ScreenCastInterface {
    bridge: Bridge,
}

fn portal() -> fdo::Result<Pinned<ScreencopyPortal>> {
    G_PORTAL_MANAGER
        .pin()
        .portals
        .screencopy
        .try_pin()
        .ok_or_else(|| fdo::Error::Failed("the screencast portal is gone".into()))
}

#[zbus::interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCastInterface {
    #[zbus(name = "CreateSession", out_args("response", "results"))]
    async fn create_session(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                portal()?.on_create_session(handle, session_handle, app_id, options)
            })
            .await
    }

    #[zbus(name = "SelectSources", out_args("response", "results"))]
    async fn select_sources(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                portal()?.on_select_sources(handle, session_handle, app_id, options)
            })
            .await
    }

    #[zbus(name = "Start", out_args("response", "results"))]
    async fn start(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                let portal = portal()?;
                portal
                    .on_start(handle, session_handle, app_id, parent_window, options)
                    .await
            })
            .await
    }

    #[zbus(property, name = "AvailableSourceTypes")]
    fn available_source_types(&self) -> u32 {
        VIRTUAL | MONITOR | WINDOW
    }

    #[zbus(property, name = "AvailableCursorModes")]
    fn available_cursor_modes(&self) -> u32 {
        HIDDEN | EMBEDDED
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        6
    }
}

impl PipewireConnection {
    /// Whether the connection to PipeWire is usable.
    pub fn good(&self) -> bool {
        self.factory.good()
    }

    /// Creates the portal.
    pub fn new() -> Self {
        let factory = G_PORTAL_MANAGER.pin().create_stream_factory();
        PipewireConnection {
            streams: Mut::new(Vec::new()),
            factory,
        }
    }

    /// Drops the frame callbacks of a session.
    pub fn remove_session_frame_callbacks(&self, session: &ScSession) {
        log!(Trace, "[pipewire] removeSessionFrameCallbacks called");

        let (frame, window, icc) = {
            let mut data = session.sharing_data.borrow_mut();
            (
                std::mem::take(&mut data.frame_callback),
                std::mem::take(&mut data.window_frame_callback),
                data.icc.clone(),
            )
        };
        drop(frame);
        drop(window);
        if icc.valid() {
            icc.cancel_frame();
        }
        let mut data = session.sharing_data.borrow_mut();
        data.frame_timer_generation += 1;
        data.frame_timer_pending = false;

        data.status = FrameStatus::None;
    }

    /// The stream of a session.
    pub fn stream_from_session(&self, session: &ScSession) -> Option<Pinned<PwStream>> {
        let streams: Vec<Wp<PwStream>> = self
            .streams
            .borrow()
            .iter()
            .map(|s| s.downgrade())
            .collect();
        streams.into_iter().filter_map(|s| s.try_pin()).find(|s| {
            s.session
                .try_pin()
                .is_some_and(|p| std::ptr::eq(&*p, session))
        })
    }

    /// Creates the stream of a session.
    pub fn create_stream(&self, session: &ScSession) -> bool {
        let pstream = make_unique(PwStream::new(session.self_.get()));
        let weak = pstream.downgrade();
        self.streams.push(pstream);

        let name = get_rand_name("hyperwm-portal-streaming-");

        log!(Trace, "[pw] New stream name {}", name);

        let params = self.build_formats_for(&weak.pin());

        let events = stream_events(weak.clone());

        let stream = if params.is_empty() {
            None
        } else {
            self.factory
                .create_stream(&name, &params, (PWR_BUFFERS, PWR_BUFFERS_MIN, 32), events)
        };
        let Some(stream) = stream else {
            log!(Err, "[pipewire] refused to create stream");
            return false;
        };
        if let Some(s) = weak.try_pin() {
            s.stream.set(Some(stream.clone()));
        }
        if self.stream_from_session(session).is_none() {
            return false;
        }

        let mut data = session.sharing_data.borrow_mut();
        data.node_id = stream.node_id().unwrap_or(SPA_ID_INVALID);
        data.pipewire_serial = stream.serial();

        log!(
            Trace,
            "[pw] Stream got nodeid {} serial {}",
            data.node_id,
            data.pipewire_serial
        );
        true
    }

    /// Destroys the stream of a session.
    pub fn destroy_stream(&self, session: &ScSession) {
        // Disconnecting the stream can cause reentrance to this function.
        if !session.sharing_data.borrow().active {
            return;
        }
        session.sharing_data.borrow_mut().active = false;
        self.remove_session_frame_callbacks(session);
        let icc = session.sharing_data.borrow().icc.clone();
        if icc.valid() {
            icc.stop();
        }
        drop(icc);
        let old_icc = std::mem::take(&mut session.sharing_data.borrow_mut().icc);
        drop(old_icc);
        session.sharing_data.borrow_mut().node_id = SPA_ID_INVALID;

        let Some(pstream) = self.stream_from_session(session) else {
            return;
        };

        let Some(stream) = pstream.stream.get() else {
            let me = &*pstream as *const PwStream;
            drop(pstream);
            self.streams.erase_if(|other| std::ptr::eq(&**other, me));
            return;
        };

        let buffers = pstream.buffers.snapshot();
        for b in buffers {
            pw_stream_remove_buffer(&pstream, b.pw_buffer);
        }

        stream.disconnect();

        let me = &*pstream as *const PwStream;
        drop(pstream);
        self.streams.erase_if(|other| std::ptr::eq(&**other, me));
    }

    /// Builds the formats a stream offers.
    pub fn build_formats_for(&self, stream: &PwStream) -> Vec<FormatParam> {
        let mut params: Vec<FormatParam> = Vec::new();

        let force_shm_cfg = G_PORTAL_MANAGER.pin().config.borrow().force_shm;
        let force_shm = force_shm_cfg || stream.dma_buf_failed.get();

        let Some(session) = stream.session.try_pin() else {
            return params;
        };
        let data = session.sharing_data.get();

        if session.selection.borrow().type_ == SelectionType::Workspace {
            if !force_shm
                && data.frame_info_dma.fmt != DRM_FORMAT_INVALID
                && !data.icc_modifiers.is_empty()
            {
                params.push(build_format(
                    data.frame_info_dma.fmt,
                    data.frame_info_dma.w,
                    data.frame_info_dma.h,
                    data.framerate,
                    &data.icc_modifiers,
                ));
            }
            if data.frame_info_shm.fmt != DRM_FORMAT_INVALID {
                params.push(build_format(
                    data.frame_info_shm.fmt,
                    data.frame_info_shm.w,
                    data.frame_info_shm.h,
                    data.framerate,
                    &[],
                ));
            }
            return params;
        }

        let modifiers = if force_shm {
            None
        } else {
            build_modifierlist(data.frame_info_dma.fmt)
        };
        match modifiers {
            Some(modifiers) if !modifiers.is_empty() => {
                log!(Log, "[pw] Building modifiers for dma");

                params.push(build_format(
                    data.frame_info_dma.fmt,
                    data.frame_info_dma.w,
                    data.frame_info_dma.h,
                    data.framerate,
                    &modifiers,
                ));
                params.push(build_format(
                    data.frame_info_shm.fmt,
                    data.frame_info_shm.w,
                    data.frame_info_shm.h,
                    data.framerate,
                    &[],
                ));
            }
            _ => {
                if stream.dma_buf_failed.get() {
                    log!(Warn, "[pw] DMA-BUF allocation failed, falling back to SHM");
                } else if force_shm {
                    log!(Log, "[pw] DMA-BUF disabled (force_shm), using SHM only");
                } else {
                    log!(Log, "[pw] Building modifiers for shm");
                }

                params.push(build_format(
                    data.frame_info_shm.fmt,
                    data.frame_info_shm.w,
                    data.frame_info_shm.h,
                    data.framerate,
                    &[],
                ));
            }
        }

        params
    }

    /// Always true: the modifier list needs no per-stream work.
    pub fn build_mod_list_for(&self, _stream: &PwStream, _drm_fmt: u32) -> bool {
        true
    }

    /// Queues the session's current buffer to PipeWire.
    pub fn enqueue(&self, session: &ScSession) {
        let Some(pstream) = self.stream_from_session(session) else {
            log!(Err, "[pw] Attempted enqueue on invalid session??");
            return;
        };

        log!(
            Trace,
            "[pw] enqueue on {:x}",
            &*pstream as *const PwStream as usize
        );

        let Some(buffer) = pstream.current_pw_buffer.get() else {
            log!(Err, "[pipewire] no buffer in enqueue");
            return;
        };

        let data = session.sharing_data.get();
        let corrupt = data.status != FrameStatus::Ready;
        if corrupt {
            log!(Trace, "[pw] buffer corrupt");
        }

        log!(Trace, "[pw] Enqueue data:");

        let seq = pstream.seq.get();
        pstream.seq.set(seq.wrapping_add(1));
        let meta = FrameMeta {
            pts: data.tv_timestamp_ns as i64,
            seq,
            corrupted: corrupt,
            transform: data.transform,
            damage: data.damage[..(data.damage_count as usize).min(4)]
                .iter()
                .map(|d| DamageRect {
                    x: d.x as i32,
                    y: d.y as i32,
                    width: d.w,
                    height: d.h,
                })
                .collect(),
        };
        log!(Trace, "[pw]  | seq {}", meta.seq);
        log!(Trace, "[pw]  | pts {}", meta.pts);
        log!(Trace, "[pw]  | meta transform {}", meta.transform);
        log!(
            Trace,
            "[pw]  | size {}x{}",
            data.frame_info_dma.w,
            data.frame_info_dma.h
        );
        log!(Trace, "[pw] --------------------------------- End enqueue");

        if let Some(stream) = pstream.stream.get() {
            stream.queue_buffer(buffer.pw_buffer, &meta);
        }

        pstream.current_pw_buffer.set(None);
    }

    /// Takes a free buffer from PipeWire.
    pub fn dequeue(&self, session: &ScSession) {
        let Some(pstream) = self.stream_from_session(session) else {
            log!(Err, "[pw] Attempted dequeue on invalid session??");
            return;
        };

        log!(
            Trace,
            "[pw] dequeue on {:x}",
            &*pstream as *const PwStream as usize
        );

        let Some(stream) = pstream.stream.get() else {
            pstream.current_pw_buffer.set(None);
            return;
        };
        let Some(pwbuf) = stream.dequeue_buffer() else {
            log!(Trace, "[pw] dequeue failed");
            pstream.current_pw_buffer.set(None);
            return;
        };

        let pbuf = pstream.buffers.find(|b| b.pw_buffer == pwbuf);

        pstream.current_pw_buffer.set(pbuf.clone());
        if pbuf.is_none() {
            stream.queue_buffer(pwbuf, &FrameMeta::default());
            retry_workspace_buffer_allocation(&pstream);
        }
    }

    /// Creates a buffer for a stream (a dmabuf or shared memory).
    pub fn create_buffer(&self, stream: &PwStream, dmabuf: bool) -> Option<Buffer> {
        log!(
            Trace,
            "[pw] createBuffer: type {}",
            if dmabuf { "dma" } else { "shm" }
        );

        let session = stream.session.try_pin()?;
        let data = session.sharing_data.get();
        let pm = G_PORTAL_MANAGER.pin();

        if dmabuf {
            let (w, h, fmt) = (
                data.frame_info_dma.w,
                data.frame_info_dma.h,
                data.frame_info_dma.fmt,
            );

            let gbm = pm.wayland_connection.gbm_device.get();
            let modifier = stream.pw_video_info.get().modifier;
            let bo = gbm.and_then(|gbm| {
                if modifier != DRM_FORMAT_MOD_INVALID {
                    gbm.create(w, h, fmt, Some(&[modifier]))
                } else {
                    gbm.create(w, h, fmt, None)
                }
            });

            let Some(bo) = bo else {
                log!(Err, "[pw] Couldn't create a drm buffer");
                return None;
            };

            let plane_count = bo.planes.len() as i32;

            let linux_dmabuf = pm.wayland_connection.linux_dmabuf.get();
            let Some(params_proxy) = (if linux_dmabuf.valid() {
                linux_dmabuf.send_create_params()
            } else {
                None
            }) else {
                log!(Err, "[pw] zwp_linux_dmabuf_v1_create_params failed");
                return None;
            };
            let params = linux_dmabuf_v1::CcZwpLinuxBufferParamsV1::new(params_proxy);

            let mut fds = Vec::new();
            let mut size = [0u32; 4];
            let mut stride = [0u32; 4];
            let mut offset = [0u32; 4];
            let modifier = bo.modifier;
            for (plane, p) in bo.planes.iter().enumerate().take(4) {
                size[plane] = 0;
                stride[plane] = p.stride;
                offset[plane] = p.offset;
                let Ok(fd) = p.fd.try_clone() else {
                    log!(Err, "[pw] gbm_bo_get_fd_for_plane failed");
                    return None;
                };

                params.send_add(
                    std::os::fd::AsFd::as_fd(&fd),
                    plane as u32,
                    offset[plane],
                    stride[plane],
                    (modifier >> 32) as u32,
                    (modifier & 0xffff_ffff) as u32,
                );
                fds.push(fd);
            }

            let wl_buffer = params
                .send_create_immed(
                    w as i32,
                    h as i32,
                    fmt,
                    linux_dmabuf_v1::ZwpLinuxBufferParamsV1Flags(0),
                )
                .map(wayland::CcWlBuffer::new);
            drop(params);

            let Some(wl_buffer) = wl_buffer else {
                log!(Err, "[pw] zwp_linux_buffer_params_v1_create_immed failed");
                return None;
            };

            Some(Buffer {
                is_dmabuf: true,
                w,
                h,
                fmt,
                plane_count,
                fd: fds,
                size,
                stride,
                offset,
                bo: Some(bo),
                wl_buffer,
                pw_buffer: 0,
            })
        } else {
            let shm = data.frame_info_shm;

            let Some(fd) = anonymous_shm_open() else {
                log!(Err, "[screencopy] anonymous_shm_open failed");
                return None;
            };

            if rustix::fs::ftruncate(&fd, shm.size as u64).is_err() {
                log!(Err, "[screencopy] ftruncate failed");
                return None;
            }

            let wl_buffer = import_wl_shm_buffer(
                Some(&fd),
                wl_shm_from_drm_fourcc(shm.fmt),
                shm.w as i32,
                shm.h as i32,
                shm.stride as i32,
            );
            if !wl_buffer.valid() {
                log!(Err, "[screencopy] import_wl_shm_buffer failed");
                return None;
            }

            Some(Buffer {
                is_dmabuf: false,
                w: shm.w,
                h: shm.h,
                fmt: shm.fmt,
                plane_count: 1,
                fd: vec![fd],
                size: [shm.size, 0, 0, 0],
                stride: [shm.stride, 0, 0, 0],
                offset: [0; 4],
                bo: None,
                wl_buffer,
                pw_buffer: 0,
            })
        }
    }

    /// Updates the stream's params after a change.
    pub fn update_stream_param(&self, stream: &PwStream) {
        log!(Trace, "[pw] update stream params");

        let params = self.build_formats_for(stream);

        if !params.is_empty() {
            stream.update_params(&params);
        } else if let Some(session) = stream.session.try_pin()
            && session.selection.borrow().type_ == SelectionType::Workspace
        {
            log!(
                Err,
                "[workspace] No supported PipeWire buffer format remains"
            );
            let weak = session.self_.get();
            G_PORTAL_MANAGER.pin().add_timer(Timer::new(0.0, move || {
                if let Some(session) = weak.try_pin()
                    && session.sharing_data.borrow().active
                {
                    session.stop_workspace_capture();
                }
            }));
        }
    }
}

impl Default for PipewireConnection {
    fn default() -> Self {
        Self::new()
    }
}

// --------------- Pipewire Stream Handlers --------------- //

fn stream_events(weak: Wp<PwStream>) -> StreamEvents {
    let w = weak.clone();
    let state_changed = Rc::new(move |state: StreamState, error: Option<&str>| {
        if let Some(stream) = w.try_pin() {
            pw_stream_state_change(&stream, state, error);
        }
    });
    let w = weak.clone();
    let format_changed = Rc::new(move |format: &NegotiatedFormat| {
        if let Some(stream) = w.try_pin() {
            pw_stream_param_changed(&stream, format);
        }
    });
    let w = weak.clone();
    let add_buffer = Rc::new(move |buffer: &mut StreamBuffer| {
        if let Some(stream) = w.try_pin() {
            pw_stream_add_buffer(&stream, buffer);
        }
    });
    let w = weak;
    let remove_buffer = Rc::new(move |buffer: &StreamBuffer| {
        if let Some(stream) = w.try_pin() {
            pw_stream_remove_buffer(&stream, buffer.id);
        }
    });
    StreamEvents {
        state_changed: Some(state_changed),
        format_changed: Some(format_changed),
        add_buffer: Some(add_buffer),
        remove_buffer: Some(remove_buffer),
    }
}

fn state_name(state: StreamState) -> &'static str {
    match state {
        StreamState::Error => "error",
        StreamState::Unconnected => "unconnected",
        StreamState::Connecting => "connecting",
        StreamState::Paused => "paused",
        StreamState::Streaming => "streaming",
    }
}

/// Handles a state change of a PipeWire stream.
pub fn pw_stream_state_change(pstream: &PwStream, state: StreamState, error: Option<&str>) {
    let Some(session) = pstream.session.try_pin() else {
        return;
    };
    if let Some(stream) = pstream.stream.get() {
        let mut data = session.sharing_data.borrow_mut();
        data.node_id = stream.node_id().unwrap_or(SPA_ID_INVALID);
        data.pipewire_serial = stream.serial();
    }

    log!(
        Trace,
        "[pw] pwStreamStateChange on {:x} to {}, node id {} serial {}",
        pstream as *const PwStream as usize,
        state_name(state),
        session.sharing_data.borrow().node_id,
        session.sharing_data.borrow().pipewire_serial
    );

    let workspace = session.selection.borrow().type_ == SelectionType::Workspace;
    let portal = screencopy();
    let pw = portal.pipewire.pin();
    match state {
        StreamState::Streaming => {
            pstream.stream_state.set(true);
            if workspace {
                portal.queue_next_share_frame(&session);
            } else if session.sharing_data.borrow().status == FrameStatus::None {
                portal.start_frame_copy(&session);
            } else {
                pw.remove_session_frame_callbacks(&session);
                portal.start_frame_copy(&session);
            }
        }
        _ => {
            pstream.stream_state.set(false);
            session.sharing_data.borrow_mut().icc_buffer_wait_started = None;
            pw.remove_session_frame_callbacks(&session);
        }
    }

    if state == StreamState::Error && workspace {
        log!(
            Err,
            "[workspace] PipeWire stream failed: {}",
            error.unwrap_or("unknown error")
        );
        let weak = session.self_.get();
        G_PORTAL_MANAGER.pin().add_timer(Timer::new(0.0, move || {
            if let Some(session) = weak.try_pin()
                && session.sharing_data.borrow().active
            {
                session.stop_workspace_capture();
            }
        }));
    } else if state == StreamState::Unconnected {
        pw.remove_session_frame_callbacks(&session);
        if workspace {
            let weak = session.self_.get();
            G_PORTAL_MANAGER.pin().add_timer(Timer::new(0.0, move || {
                if let Some(session) = weak.try_pin()
                    && session.sharing_data.borrow().active
                {
                    session.stop_workspace_capture();
                }
            }));
        } else {
            pw.destroy_stream(&session);
        }
    }
}

/// SPA's format of a fourcc, `UNKNOWN` for fourccs the portal does not know.
fn spa_format_of(drm_format: u32) -> u32 {
    use hyperwm_drm::*;
    match drm_format {
        DRM_FORMAT_ARGB8888
        | DRM_FORMAT_XRGB8888
        | DRM_FORMAT_RGBA8888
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
        | DRM_FORMAT_BGR888 => pw_from_drm_fourcc(drm_format),
        _ => spa_video_format::UNKNOWN,
    }
}

/// Handles the format the PipeWire consumer chose.
pub fn pw_stream_param_changed(pstream: &PwStream, format: &NegotiatedFormat) {
    log!(
        Trace,
        "[pw] pwStreamParamChanged on {:x}",
        pstream as *const PwStream as usize
    );

    pstream
        .buffer_generation
        .set(pstream.buffer_generation.get() + 1);
    pstream.buffer_retry_pending.set(false);

    let Some(session) = pstream.session.try_pin() else {
        return;
    };

    pstream.pw_video_info.set(VideoInfo {
        format: spa_format_of(format.drm_format),
        modifier: format.modifier.unwrap_or(DRM_FORMAT_MOD_INVALID),
        width: format.width,
        height: format.height,
        max_framerate: format.max_framerate,
    });
    let info = pstream.pw_video_info.get();
    log!(
        Trace,
        "[pw] Framerate: {}/{}",
        info.max_framerate.0,
        info.max_framerate.1
    );
    if info.max_framerate.0 != 0 && info.max_framerate.1 != 0 {
        session.sharing_data.borrow_mut().framerate =
            1u32.max(info.max_framerate.0 / info.max_framerate.1);
    }

    let mut data_type = 1u32 << SPA_DATA_MEMFD;
    pstream.is_dma.set(false);

    let workspace = session.selection.borrow().type_ == SelectionType::Workspace;
    let pw = pipewire();

    if format.modifier.is_some() {
        log!(Trace, "[pipewire] pw requested dmabuf");
        pstream.is_dma.set(true);
        data_type = 1 << SPA_DATA_DMABUF;

        let data = session.sharing_data.get();
        rassert!(
            workspace || info.format == spa_format_of(data.frame_info_dma.fmt),
            "invalid format in dma pw param change"
        );
        if workspace
            && (data.frame_info_dma.fmt == DRM_FORMAT_INVALID
                || info.format != spa_format_of(data.frame_info_dma.fmt))
        {
            return;
        }

        if format.dont_fixate {
            log!(Trace, "[pw] don't fixate");

            pstream
                .dma_buf_retries
                .set(pstream.dma_buf_retries.get() + 1);
            if pstream.dma_buf_retries.get() > MAX_DMABUF_RETRIES {
                log!(
                    Err,
                    "[pw] DMA-BUF fixation failed after {} attempts, falling back to SHM",
                    pstream.dma_buf_retries.get() - 1
                );
                pstream.dma_buf_failed.set(true);
                pw.update_stream_param(pstream);
                return;
            }

            let modifiers: Vec<u64> = format.modifier_choices.clone();
            if modifiers.is_empty() {
                // invalid, required at least default + fallback
                log!(Err, "[pw] DMA-BUF failed, invalid choice for modifiers");
                pstream.dma_buf_failed.set(true);
                pw.update_stream_param(pstream);
                return;
            }

            let gbm = G_PORTAL_MANAGER.pin().wayland_connection.gbm_device.get();
            let (w, h, fmt) = (
                data.frame_info_dma.w,
                data.frame_info_dma.h,
                data.frame_info_dma.fmt,
            );
            let accept = |m: u64| !workspace || data.icc_modifiers.contains(&m);

            let mut fixated: Option<u64> = None;
            if let Some(gbm) = gbm.as_ref() {
                if let Some(bo) = gbm.create(w, h, fmt, Some(&modifiers))
                    && accept(bo.modifier)
                {
                    fixated = Some(bo.modifier);
                }

                if fixated.is_none() {
                    log!(
                        Trace,
                        "[pw] unable to allocate a dmabuf with modifiers. Falling back to the old api"
                    );
                    for &m in &modifiers {
                        let bo = match m {
                            DRM_FORMAT_MOD_INVALID => gbm.create(w, h, fmt, None),
                            DRM_FORMAT_MOD_LINEAR => {
                                gbm.create(w, h, fmt, Some(&[DRM_FORMAT_MOD_LINEAR]))
                            }
                            _ => continue,
                        };
                        if let Some(bo) = bo
                            && accept(bo.modifier)
                        {
                            fixated = Some(bo.modifier);
                            break;
                        }
                    }
                }
            }

            let Some(modifier) = fixated else {
                log!(Err, "[pw] failed to alloc dma");
                pstream.dma_buf_failed.set(true);
                pw.update_stream_param(pstream);
                return;
            };

            // fixate_format
            let framerate = session.sharing_data.borrow().framerate;
            let mut params = vec![fixate_format(fmt, w, h, framerate, modifier)];
            params.extend(pw.build_formats_for(pstream));

            pstream.update_params(&params);

            log!(Trace, "[pw] Format fixated:");
            log!(Trace, "[pw]  | buffer_type {}", "DMA (No fixate)");
            log!(Trace, "[pw]  | format: {}", info.format);
            log!(Trace, "[pw]  | modifier: {}", modifier);
            log!(Trace, "[pw]  | size: {}x{}", info.width, info.height);
            log!(Trace, "[pw]  | framerate {}", framerate);

            return;
        }
    }

    let framerate = session.sharing_data.borrow().framerate;
    log!(Trace, "[pw] Format renegotiated:");
    log!(
        Trace,
        "[pw]  | buffer_type {}",
        if pstream.is_dma.get() { "DMA" } else { "SHM" }
    );
    log!(Trace, "[pw]  | format: {}", info.format);
    log!(Trace, "[pw]  | modifier: {}", info.modifier);
    log!(Trace, "[pw]  | size: {}x{}", info.width, info.height);
    log!(Trace, "[pw]  | framerate {}", framerate);

    let data = session.sharing_data.get();
    let mut blocks = 1u32;
    let mut size = data.frame_info_shm.size;
    let mut stride = data.frame_info_shm.stride;

    if data_type == (1 << SPA_DATA_DMABUF) {
        // Unused for dma buf, set to 0 to exclude them from the buffer
        size = 0;
        stride = 0;

        if info.modifier != DRM_FORMAT_MOD_INVALID {
            let planes = G_PORTAL_MANAGER
                .pin()
                .wayland_connection
                .gbm_device
                .get()
                .map_or(0, |gbm| {
                    gbm.plane_count(data.frame_info_dma.fmt, info.modifier)
                });
            if planes > 0 {
                blocks = planes as u32;
            } else {
                log!(
                    Warn,
                    "[pw] gbm doesn't know the plane count of fmt {} mod {}, assuming 1",
                    data.frame_info_dma.fmt,
                    info.modifier
                );
            }
        }
    }

    log!(Trace, "[pw]  | blocks {}", blocks);

    // The Buffers param; the Meta params (Header, VideoTransform,
    // VideoDamage of 1 to 4 regions) are hyperwm-pipewire-stream's.
    let buffer = build_buffer(blocks, size, stride, data_type);
    if let Some(stream) = pstream.stream.get() {
        stream.set_buffer_layout(buffer.blocks, buffer.size, buffer.stride);
    }
}

/// Retries the allocation of a workspace buffer.
fn retry_workspace_buffer_allocation(stream: &PwStream) {
    let Some(session) = stream.session.try_pin() else {
        return;
    };
    if session.selection.borrow().type_ != SelectionType::Workspace
        || stream.buffer_retry_pending.get()
    {
        return;
    }

    stream.buffer_retry_pending.set(true);
    let weak = session.self_.get();
    let generation = stream.buffer_generation.get();
    G_PORTAL_MANAGER.pin().add_timer(Timer::new(0.0, move || {
        let Some(session) = weak.try_pin() else {
            return;
        };
        if !session.sharing_data.borrow().active {
            return;
        }
        let pipewire = pipewire();
        let Some(stream) = pipewire.stream_from_session(&session) else {
            return;
        };
        if stream.buffer_generation.get() != generation {
            return;
        }
        stream.buffer_retry_pending.set(false);
        if !stream.is_dma.get() || stream.dma_buf_failed.get() {
            drop(stream);
            session.stop_workspace_capture();
            return;
        }
        log!(Warn, "[workspace] DMA-BUF allocation failed, trying SHM");
        stream.dma_buf_failed.set(true);
        drop(stream);
        pipewire.remove_session_frame_callbacks(&session);
        session.update_workspace_constraints();
    }));
}

/// Handles a buffer PipeWire added to a stream.
pub fn pw_stream_add_buffer(pstream: &PwStream, buffer: &mut StreamBuffer) {
    log!(
        Trace,
        "[pw] pwStreamAddBuffer with {} on {:x}",
        buffer.id,
        pstream as *const PwStream as usize
    );

    let dmabuf = match buffer.memory {
        BufferMemory::MemFd => {
            log!(
                Warn,
                "[pipewire] Asked for a wl_shm buffer which is legacy."
            );
            false
        }
        BufferMemory::DmaBuf => true,
    };

    let Some(mut new_buffer) = pipewire().create_buffer(pstream, dmabuf) else {
        log!(Err, "[pw] createBuffer failed in addbuffer");
        retry_workspace_buffer_allocation(pstream);
        return;
    };

    new_buffer.pw_buffer = buffer.id;

    log!(Trace, "[pw] buffer planes {}", new_buffer.plane_count);

    buffer.planes.clear();
    for plane in 0..(new_buffer.plane_count as usize).min(new_buffer.fd.len()) {
        let Ok(fd) = new_buffer.fd[plane].try_clone() else {
            log!(Err, "[pw] couldn't duplicate the plane's fd");
            break;
        };
        buffer.planes.push(BufferPlane {
            fd,
            offset: new_buffer.offset[plane],
            stride: new_buffer.stride[plane],
            size: new_buffer.size[plane],
        });
    }

    pstream.buffers.push(Rc::new(new_buffer));
}

/// Handles a buffer PipeWire removed from a stream.
pub fn pw_stream_remove_buffer(pstream: &PwStream, buffer_id: u32) {
    log!(
        Trace,
        "[pw] pwStreamRemoveBuffer with {} on {:x}",
        buffer_id,
        pstream as *const PwStream as usize
    );

    let Some(pbuffer) = pstream.buffers.find(|b| b.pw_buffer == buffer_id) else {
        return;
    };

    let current_is_it = pstream
        .current_pw_buffer
        .borrow()
        .as_ref()
        .is_some_and(|c| Rc::ptr_eq(c, &pbuffer));
    if current_is_it {
        if let Some(session) = pstream.session.try_pin() {
            if session.sharing_data.borrow().icc.valid() {
                pipewire().remove_session_frame_callbacks(&session);
            }
            pstream.current_pw_buffer.set(None);
            if session.selection.borrow().type_ == SelectionType::Workspace {
                screencopy().queue_next_share_frame(&session);
            }
        } else {
            pstream.current_pw_buffer.set(None);
        }
    }

    // The bo, the wl_buffer and the planes' fds go with the buffer.
    pstream
        .buffers
        .erase_if(|other| Rc::ptr_eq(other, &pbuffer));
}

/// `wlr_query_dmabuf_modifiers` + `build_modifierlist`: the compositor's
/// modifiers of `drm_format` the allocator can use; `None` without any
/// dmabuf feedback.
fn build_modifierlist(drm_format: u32) -> Option<Vec<u64>> {
    let pm = G_PORTAL_MANAGER.pin();
    let mods = pm.dmabuf_mods.snapshot();
    if mods.is_empty() {
        return None;
    }

    let gbm = pm.wayland_connection.gbm_device.get();
    let modifiers: Vec<u64> = mods
        .iter()
        .filter(|m| {
            m.fourcc == drm_format
                && (m.modifier == DRM_FORMAT_MOD_INVALID
                    || gbm
                        .as_ref()
                        .is_some_and(|gbm| gbm.plane_count(m.fourcc, m.modifier) > 0))
        })
        .map(|m| m.modifier)
        .collect();

    if modifiers.is_empty() {
        log!(Err, "[pw] build_modifierlist: no mods");
    } else {
        log!(Trace, "[pw] build_modifierlist: count {}", modifiers.len());
    }
    Some(modifiers)
}
