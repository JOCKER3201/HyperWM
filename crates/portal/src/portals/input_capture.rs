// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The protocol's `fixed` coordinates are decoded and encoded (wl_fixed_to_double/from_double), as HyperWM's compositor encodes them.
// The barrier checks take the outputs' logical geometry as a slice (`*_in`), so they can be tested without a compositor.

use std::collections::{BTreeSet, HashMap};
use std::os::fd::OwnedFd;

use hypertk_wayland_client::Fixed;
use hyperwm_utils::memory::{Mut, Object, Pinned, Sp, Up, Wp, make_unique};
use zbus::fdo;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::core::dbus_bridge::Bridge;
use crate::core::portal_manager::{G_PORTAL_MANAGER, Output};
use crate::dbus_defines::{
    DbUasv, PortalError, VariantMap, emit_portal_signal, get, register_portal_interface,
    unregister_portal_interface, variant,
};
use crate::log;
use crate::protocols::hyperwm_input_capture_v1 as ic_proto;
use crate::shared::screencopy_shared::logical_output_size;
use crate::shared::session::{
    DbusRequest, DbusSession, create_dbus_request, create_dbus_session, release_request,
    release_session,
};

const INTERFACE_NAME: &str = "org.freedesktop.impl.portal.InputCapture";

/// `ClientStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)] // never used
pub enum ClientStatus {
    /// Is ready to be activated
    Created,
    /// Is ready for receiving inputs
    Enabled,
    /// Currently receiving inputs
    Activated,
    /// Can no longer be activated
    Stopped,
}

/// A pointer barrier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Barrier {
    pub id: u32,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

/// The position and size of an output in logical coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct LogicalOutputGeometry {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub from_xdg_output: bool,
}

/// The logical geometry of an output.
pub fn get_logical_geometry(output: &Output) -> LogicalOutputGeometry {
    if output.logical_position_valid.get() && output.logical_size_valid.get() {
        return LogicalOutputGeometry {
            name: output.name.get(),
            x: output.logical_x.get(),
            y: output.logical_y.get(),
            width: output.logical_width.get(),
            height: output.logical_height.get(),
            scale: output.scale.get(),
            from_xdg_output: true,
        };
    }

    LogicalOutputGeometry {
        name: output.name.get(),
        x: output.x.get(),
        y: output.y.get(),
        width: logical_output_size(output.width.get(), output.scale.get()),
        height: logical_output_size(output.height.get(), output.scale.get()),
        scale: output.scale.get(),
        from_xdg_output: false,
    }
}

fn range_contains(start: i32, end: i32, value: i32) -> bool {
    start <= value && value <= end
}

fn interval_overlaps_inclusive(a1: i32, a2: i32, b1: i32, b2: i32) -> bool {
    a1.max(b1) <= a2.min(b2)
}

/// Whether the vertical barrier lies on the exterior boundary of the
/// outputs `outputs`.
pub fn is_vertical_barrier_on_exterior_boundary_in(
    outputs: &[LogicalOutputGeometry],
    x: i32,
    y1: i32,
    y2: i32,
) -> bool {
    let mut breakpoints: BTreeSet<i32> = [y1, y2 + 1].into_iter().collect();

    for logical in outputs {
        if logical.width <= 0 || logical.height <= 0 {
            return false;
        }

        let top = logical.y;
        let bottom = logical.y + logical.height - 1;
        if !interval_overlaps_inclusive(y1, y2, top, bottom) {
            continue;
        }

        if x == logical.x || x == logical.x + logical.width {
            breakpoints.insert(y1.max(top));
            breakpoints.insert(y2.min(bottom) + 1);
        }
    }

    let points: Vec<i32> = breakpoints.into_iter().collect();
    for i in 0..points.len().saturating_sub(1) {
        let segment_start = points[i];
        let segment_end = points[i + 1] - 1;
        if segment_start > segment_end {
            continue;
        }

        let mut has_left_monitor = false;
        let mut has_right_monitor = false;
        for logical in outputs {
            if logical.width <= 0 || logical.height <= 0 {
                return false;
            }

            let top = logical.y;
            let bottom = logical.y + logical.height - 1;
            if !interval_overlaps_inclusive(segment_start, segment_end, top, bottom) {
                continue;
            }

            if x == logical.x + logical.width && range_contains(top, bottom, segment_start) {
                has_left_monitor = true;
            }

            if x == logical.x && range_contains(top, bottom, segment_start) {
                has_right_monitor = true;
            }
        }

        if has_left_monitor == has_right_monitor {
            return false;
        }
    }

    true
}

/// Whether the horizontal barrier lies on the exterior boundary of the
/// outputs `outputs`.
pub fn is_horizontal_barrier_on_exterior_boundary_in(
    outputs: &[LogicalOutputGeometry],
    y: i32,
    x1: i32,
    x2: i32,
) -> bool {
    let mut breakpoints: BTreeSet<i32> = [x1, x2 + 1].into_iter().collect();

    for logical in outputs {
        if logical.width <= 0 || logical.height <= 0 {
            return false;
        }

        let left = logical.x;
        let right = logical.x + logical.width - 1;
        if !interval_overlaps_inclusive(x1, x2, left, right) {
            continue;
        }

        if y == logical.y || y == logical.y + logical.height {
            breakpoints.insert(x1.max(left));
            breakpoints.insert(x2.min(right) + 1);
        }
    }

    let points: Vec<i32> = breakpoints.into_iter().collect();
    for i in 0..points.len().saturating_sub(1) {
        let segment_start = points[i];
        let segment_end = points[i + 1] - 1;
        if segment_start > segment_end {
            continue;
        }

        let mut has_top_monitor = false;
        let mut has_bottom_monitor = false;
        for logical in outputs {
            if logical.width <= 0 || logical.height <= 0 {
                return false;
            }

            let left = logical.x;
            let right = logical.x + logical.width - 1;
            if !interval_overlaps_inclusive(segment_start, segment_end, left, right) {
                continue;
            }

            if y == logical.y + logical.height && range_contains(left, right, segment_start) {
                has_top_monitor = true;
            }

            if y == logical.y && range_contains(left, right, segment_start) {
                has_bottom_monitor = true;
            }
        }

        if has_top_monitor == has_bottom_monitor {
            return false;
        }
    }

    true
}

/// Whether the barrier (x1, y1, x2, y2) is valid over `outputs`.
pub fn is_barrier_valid_in(
    outputs: &[LogicalOutputGeometry],
    mut x1: i32,
    mut y1: i32,
    mut x2: i32,
    mut y2: i32,
) -> bool {
    if x1 != x2 && y1 != y2 {
        //At least one axis should be aligned
        return false;
    }

    if x1 == x2 && y1 == y2 {
        //The barrier should have non-null area
        return false;
    }

    if x1 > x2 {
        std::mem::swap(&mut x1, &mut x2);
    }

    if y1 > y2 {
        std::mem::swap(&mut y1, &mut y2);
    }

    if x1 == x2 {
        return is_vertical_barrier_on_exterior_boundary_in(outputs, x1, y1, y2);
    }

    is_horizontal_barrier_on_exterior_boundary_in(outputs, y1, x1, x2)
}

fn all_logical_geometries() -> Vec<LogicalOutputGeometry> {
    G_PORTAL_MANAGER
        .pin()
        .get_all_outputs()
        .iter()
        .map(|o| get_logical_geometry(o))
        .collect()
}

/// Whether the barrier is valid for the outputs the portal knows.
fn is_barrier_valid(x1: i32, y1: i32, x2: i32, y2: i32) -> bool {
    is_barrier_valid_in(&all_logical_geometries(), x1, y1, x2, y2)
}

/// An InputCapture session.
pub struct IcSession {
    pub request_handle: OwnedObjectPath,
    pub session_handle: OwnedObjectPath,
    pub session_id: String,
    pub capabilities: u32,
    pub eis_fd: Mut<Option<OwnedFd>>,
    pub dead: Mut<bool>,
    pub barrier_id_map: Mut<HashMap<u32, u32>>,

    //
    pub request: Mut<Up<DbusRequest>>,
    pub session: Mut<Up<DbusSession>>,
    pub whandle: Mut<Sp<ic_proto::CcHyperwmInputCaptureV1>>,
}

impl Object for IcSession {}

impl IcSession {
    /// Creates a new instance.
    fn create(
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        session_id: String,
        capabilities: u32,
        whandle: Sp<ic_proto::CcHyperwmInputCaptureV1>,
    ) -> Sp<IcSession> {
        let session = hyperwm_utils::memory::make_shared(IcSession {
            request_handle: request_handle.clone(),
            session_handle: session_handle.clone(),
            session_id,
            capabilities,
            eis_fd: Mut::new(None),
            dead: Mut::new(false),
            barrier_id_map: Mut::new(HashMap::new()),
            request: Mut::new(Up::null()),
            session: Mut::new(Up::null()),
            whandle: Mut::new(whandle.clone()),
        });
        // The constructor body needs a shared `this`.
        let this: Wp<IcSession> = session.downgrade();

        session
            .session
            .set(create_dbus_session(session_handle.clone()));
        let t = this.clone();
        session
            .session
            .pin()
            .on_destroy
            .set(Some(std::rc::Rc::new(move || {
                let Some(this) = t.try_pin() else { return };
                let whandle = this.whandle.get();
                if whandle.valid() {
                    whandle.send_disable();
                }
                log!(
                    Log,
                    "[input-capture] Session {} destroyed",
                    this.session_handle.as_str()
                );
                release_session(&this.session);
                this.whandle.reset();
                this.dead.set(true);
            })));

        session.request.set(create_dbus_request(request_handle));
        let t = this.clone();
        session
            .request
            .pin()
            .on_destroy
            .set(Some(std::rc::Rc::new(move || {
                if let Some(this) = t.try_pin() {
                    release_request(&this.request);
                }
            })));

        let handle = session_handle.clone();
        whandle.set_activated(move |_, activation_id, x, y, border_id| {
            G_PORTAL_MANAGER.pin().portals.input_capture.pin().activate(
                &handle,
                activation_id,
                x.to_f64(),
                y.to_f64(),
                border_id,
            );
        });
        let handle = session_handle.clone();
        whandle.set_deactivated(move |_, activation_id| {
            G_PORTAL_MANAGER
                .pin()
                .portals
                .input_capture
                .pin()
                .deactivate(&handle, activation_id);
        });
        let handle = session_handle;
        whandle.set_disabled(move |_| {
            G_PORTAL_MANAGER
                .pin()
                .portals
                .input_capture
                .pin()
                .disable(&handle);
        });
        let t = this;
        whandle.set_eis_fd(move |_, fd| {
            if let Some(this) = t.try_pin() {
                this.eis_fd.set(Some(fd));
            }
        });

        session
    }
}

/// The InputCapture portal.
pub struct InputCapturePortal {
    /// The compositor's input capture manager.
    manager: Sp<ic_proto::CcHyperwmInputCaptureManagerV1>,
    sessions: Mut<HashMap<String, Sp<IcSession>>>,
    //
    session_counter: Mut<u32>,
    last_zone_set: Mut<u32>,
    barrier_id_counter: Mut<u32>,
}

impl Object for InputCapturePortal {
    fn destructor(&self) {
        unregister_portal_interface::<InputCaptureInterface>();
    }
}

/// The D-Bus interface of the InputCapture portal.
struct InputCaptureInterface {
    bridge: Bridge,
}

fn portal() -> fdo::Result<Pinned<InputCapturePortal>> {
    G_PORTAL_MANAGER
        .pin()
        .portals
        .input_capture
        .try_pin()
        .ok_or_else(|| fdo::Error::Failed("the input capture portal is gone".into()))
}

#[zbus::interface(name = "org.freedesktop.impl.portal.InputCapture")]
impl InputCaptureInterface {
    #[zbus(name = "CreateSession", out_args("response", "results"))]
    async fn create_session(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                Ok(portal()?.on_create_session(
                    handle,
                    session_handle,
                    app_id,
                    parent_window,
                    options,
                ))
            })
            .await
    }

    #[zbus(name = "GetZones", out_args("response", "results"))]
    async fn get_zones(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                Ok(portal()?.on_get_zones(handle, session_handle, app_id, options))
            })
            .await
    }

    #[zbus(name = "SetPointerBarriers", out_args("response", "results"))]
    async fn set_pointer_barriers(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
        barriers: Vec<VariantMap>,
        zone_set: u32,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                Ok(portal()?.on_set_pointer_barriers(
                    handle,
                    session_handle,
                    app_id,
                    options,
                    barriers,
                    zone_set,
                ))
            })
            .await
    }

    #[zbus(name = "Enable", out_args("response", "results"))]
    async fn enable(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move { Ok(portal()?.on_enable(session_handle, app_id, options)) })
            .await
    }

    #[zbus(name = "Disable", out_args("response", "results"))]
    async fn disable(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move { Ok(portal()?.on_disable(session_handle, app_id, options)) })
            .await
    }

    #[zbus(name = "Release", out_args("response", "results"))]
    async fn release(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move { Ok(portal()?.on_release(session_handle, app_id, options)) })
            .await
    }

    #[zbus(name = "ConnectToEIS")]
    async fn connect_to_eis(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: VariantMap,
    ) -> Result<zbus::zvariant::OwnedFd, PortalError> {
        self.bridge
            .call(move || async move {
                let portal = portal().map_err(PortalError::from)?;
                portal.on_connect_to_eis(session_handle, app_id, options)
            })
            .await
    }

    #[zbus(property, name = "SupportedCapabilities")]
    fn supported_capabilities(&self) -> u32 {
        1 | 2
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    #[zbus(signal, name = "Activated")]
    async fn activated_signal(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    #[zbus(signal, name = "Disabled")]
    async fn disabled_signal(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    #[zbus(signal, name = "Deactivated")]
    async fn deactivated_signal(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    #[zbus(signal, name = "ZonesChanged")]
    async fn zones_changed_signal(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;
}

impl InputCapturePortal {
    /// Creates a new instance.
    pub fn create(mgr: Sp<ic_proto::CcHyperwmInputCaptureManagerV1>) -> Up<InputCapturePortal> {
        log!(Log, "[input-capture] initializing input capture portal");

        let portal = make_unique(InputCapturePortal {
            manager: mgr,
            sessions: Mut::new(HashMap::new()),
            session_counter: Mut::new(0),
            last_zone_set: Mut::new(1),
            barrier_id_counter: Mut::new(1),
        });

        register_portal_interface(InputCaptureInterface {
            bridge: G_PORTAL_MANAGER.pin().bridge(),
        });

        log!(Log, "[input-capture] init successful");
        portal
    }

    fn session(&self, handle: &OwnedObjectPath) -> Option<Sp<IcSession>> {
        self.sessions.borrow().get(handle.as_str()).cloned()
    }

    /// Handles the create session call.
    pub fn on_create_session(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        options: VariantMap,
    ) -> DbUasv {
        log!(Log, "[input-capture] New session:");

        let mut capabilities = 0u32;
        if let Some(v) = options.get("capabilities") {
            match get::<u32>(v) {
                Ok(c) => capabilities = c,
                Err(e) => {
                    log!(Warn, "[input-capture] Invalid capabilities option: {}", e);
                    return (1, HashMap::new());
                }
            }
        }

        log!(Log, "[input-capture]  | {}", request_handle.as_str());
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);
        log!(Log, "[input-capture]  | parent_window: {}", parent_window);
        log!(Log, "[input-capture]  | capabilities : {}", capabilities);

        let counter = self.session_counter.get();
        self.session_counter.set(counter.wrapping_add(1));
        let session_id = format!("input-capture-{counter}");
        log!(Log, "[input-capture]  | sessionId : {}", session_id);

        let Some(proxy) = self.manager.send_create_session(&session_id) else {
            return (1, HashMap::new());
        };
        let session = IcSession::create(
            request_handle,
            session_handle.clone(),
            session_id.clone(),
            capabilities,
            ic_proto::CcHyperwmInputCaptureV1::new(proxy),
        );

        // emplace: an existing key keeps its session.
        self.sessions
            .borrow_mut()
            .entry(session_handle.to_string())
            .or_insert(session);

        let mut results = VariantMap::new();
        results.insert("capabilities".to_owned(), variant(3u32));
        results.insert("session_id".to_owned(), variant(session_id));
        (0, results)
    }

    /// Handles the get zones call.
    pub fn on_get_zones(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _opts: VariantMap,
    ) -> DbUasv {
        log!(Log, "[input-capture] New GetZones request:");
        log!(Log, "[input-capture]  | {}", request_handle.as_str());
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);

        if !self.session_valid(&session_handle) {
            return (1, HashMap::new());
        }

        let mut zones: Vec<(u32, u32, i32, i32)> = Vec::new();
        for (zone_id, logical) in all_logical_geometries().into_iter().enumerate() {
            zones.push((
                logical.width as u32,
                logical.height as u32,
                logical.x,
                logical.y,
            ));
            log!(
                Log,
                "[input-capture]  | zone {} output {} pos {}x{} size {}x{} scale {} source {}",
                zone_id,
                logical.name,
                logical.x,
                logical.y,
                logical.width,
                logical.height,
                logical.scale,
                if logical.from_xdg_output {
                    "xdg-output"
                } else {
                    "wl_output-fallback"
                }
            );
        }

        let mut results = VariantMap::new();
        results.insert("zones".to_owned(), variant(zones));
        results.insert("zone_set".to_owned(), variant(self.last_zone_set.get()));
        log!(
            Log,
            "[input-capture]  | zoneSet: {}",
            self.last_zone_set.get()
        );
        (0, results)
    }

    /// Handles the set pointer barriers call.
    pub fn on_set_pointer_barriers(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _opts: VariantMap,
        barriers: Vec<VariantMap>,
        zone_set: u32,
    ) -> DbUasv {
        log!(Log, "[input-capture] New SetPointerBarriers request:");

        log!(Log, "[input-capture]  | {}", request_handle.as_str());
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);

        if !self.session_valid(&session_handle) {
            return (1, HashMap::new());
        }

        log!(Log, "[input-capture]  | zoneSet: {}", zone_set);

        let mut failed_barriers: Vec<u32> = Vec::new();
        if zone_set != self.last_zone_set.get() {
            for b in &barriers {
                let Some(id) = b.get("barrier_id") else {
                    continue;
                };

                match get::<u32>(id) {
                    Ok(id) => failed_barriers.push(id),
                    Err(e) => log!(
                        Warn,
                        "[input-capture] invalid barrier_id in stale zone set request: {}",
                        e
                    ),
                }
            }

            log!(
                Warn,
                "[input-capture] Invalid zone set {}, current {}, discarding {} barriers",
                zone_set,
                self.last_zone_set.get(),
                failed_barriers.len()
            );

            let mut results = VariantMap::new();
            results.insert("failed_barriers".to_owned(), variant(failed_barriers));
            return (0, results);
        }

        let Some(session) = self.session(&session_handle) else {
            return (1, HashMap::new());
        };
        session.barrier_id_map.borrow_mut().clear();
        let whandle = session.whandle.get();
        whandle.send_clear_barriers();

        for b in &barriers {
            let (Some(barrier_id), Some(position)) = (b.get("barrier_id"), b.get("position"))
            else {
                log!(
                    Warn,
                    "[input-capture] barrier missing barrier_id or position"
                );
                continue;
            };

            let mut id = 0u32;
            let parsed = get::<u32>(barrier_id).and_then(|i| {
                id = i;
                get::<(i32, i32, i32, i32)>(position)
            });
            let (x1, y1, x2, y2) = match parsed {
                Ok(p) => p,
                Err(e) => {
                    log!(Warn, "[input-capture] invalid barrier payload: {}", e);
                    failed_barriers.push(id);
                    continue;
                }
            };

            log!(
                Log,
                "[input-capture]  | barrier request {} [{}, {}] [{}, {}] zoneSet {}",
                id,
                x1,
                y1,
                x2,
                y2,
                zone_set
            );
            let valid = is_barrier_valid(x1, y1, x2, y2);
            if id == 0 {
                log!(Log, "[input-capture]  | barrier: 0 invalid (skipping)");
                failed_barriers.push(id);
                continue;
            }

            if !valid {
                log!(
                    Log,
                    "[input-capture]  | barrier: {} [{}, {}] [{}, {}] valid: false",
                    id,
                    x1,
                    y1,
                    x2,
                    y2
                );
                failed_barriers.push(id);
                continue;
            }

            // Clients may reuse barrier_id values in one request. Use a unique internal
            // ID per barrier and map activation callbacks back to the client ID.
            let mut internal_id = self.barrier_id_counter.get();
            self.barrier_id_counter.set(internal_id.wrapping_add(1));
            if internal_id == 0 {
                internal_id = self.barrier_id_counter.get();
                self.barrier_id_counter.set(internal_id.wrapping_add(1));
            }

            session.barrier_id_map.borrow_mut().insert(internal_id, id);

            let ux1 = x1 as u32;
            let uy1 = y1 as u32;
            let ux2 = x2 as u32;
            let uy2 = y2 as u32;
            log!(
                Log,
                "[input-capture]  | forwarding barrier {} as logical coords [{}, {}] [{}, {}] internal {}",
                id,
                ux1,
                uy1,
                ux2,
                uy2,
                internal_id
            );
            whandle.send_add_barrier(zone_set, internal_id, ux1, uy1, ux2, uy2);
        }

        let mut results = VariantMap::new();
        results.insert("failed_barriers".to_owned(), variant(failed_barriers));
        (0, results)
    }

    /// Handles the disable call.
    pub fn on_disable(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        _opts: VariantMap,
    ) -> DbUasv {
        log!(Log, "[input-capture] New Disable request:");
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);

        if !self.session_valid(&session_handle) {
            return (1, HashMap::new());
        }

        if let Some(session) = self.session(&session_handle) {
            session.whandle.get().send_disable();
        }
        (0, HashMap::new())
    }

    /// Handles the enable call.
    pub fn on_enable(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        _opts: VariantMap,
    ) -> DbUasv {
        log!(Log, "[input-capture] New Enable request:");
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);

        if !self.session_valid(&session_handle) {
            log!(
                Warn,
                "[input-capture] Unknown session handle: {}",
                session_handle.as_str()
            );
            return (1, HashMap::new());
        }

        if let Some(session) = self.session(&session_handle) {
            session.whandle.get().send_enable();
        }
        (0, HashMap::new())
    }

    /// Handles the release call.
    pub fn on_release(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        opts: VariantMap,
    ) -> DbUasv {
        log!(Log, "[input-capture] New Release request:");
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);

        if !self.session_valid(&session_handle) {
            return (1, HashMap::new());
        }

        let Some(activation) = opts.get("activation_id") else {
            log!(Warn, "[input-capture] Release missing activation_id");
            return (1, HashMap::new());
        };

        let activation_id = match get::<u32>(activation) {
            Ok(id) => id,
            Err(e) => {
                log!(Warn, "[input-capture] invalid activation_id: {}", e);
                return (1, HashMap::new());
            }
        };
        log!(Log, "[input-capture]  | activationId: {}", activation_id);

        let mut x = -1.0f64;
        let mut y = -1.0f64;
        if let Some(position) = opts.get("cursor_position") {
            match get::<(f64, f64)>(position) {
                Ok((px, py)) => {
                    log!(Log, "[input-capture]  | cursorPosition: {} {}", px, py);
                    x = px;
                    y = py;
                }
                Err(e) => log!(Warn, "[input-capture] invalid cursor_position: {}", e),
            }
        }
        if let Some(session) = self.session(&session_handle) {
            //TODO: send pointer position for warping
            session.whandle.get().send_release(
                activation_id,
                Fixed::from_f64(x),
                Fixed::from_f64(y),
            );
        }

        (0, HashMap::new())
    }

    /// Handles the `ConnectToEIS` call.
    pub fn on_connect_to_eis(
        &self,
        session_handle: OwnedObjectPath,
        app_id: String,
        _opts: VariantMap,
    ) -> Result<zbus::zvariant::OwnedFd, PortalError> {
        log!(Log, "[input-capture] New ConnectToEIS request:");
        log!(Log, "[input-capture]  | {}", session_handle.as_str());
        log!(Log, "[input-capture]  | appid: {}", app_id);

        if !self.session_valid(&session_handle) {
            return Err(PortalError::Failed("No input-capture session found".into()));
        }

        let Some(session) = self.session(&session_handle) else {
            return Err(PortalError::Failed("No input-capture session found".into()));
        };
        for _ in 0..3 {
            if session.eis_fd.borrow().is_some() {
                break;
            }
            if !G_PORTAL_MANAGER.pin().roundtrip() {
                break;
            }
        }

        let fd = session
            .eis_fd
            .borrow()
            .as_ref()
            .and_then(|fd| fd.try_clone().ok());
        match fd {
            Some(fd) => Ok(zbus::zvariant::OwnedFd::from(fd)),
            None => Err(PortalError::Failed("EIS fd is not ready".into())),
        }
    }

    /// Whether the session handle names a live session.
    fn session_valid(&self, session_handle: &OwnedObjectPath) -> bool {
        match self.session(session_handle) {
            None => {
                log!(
                    Warn,
                    "[input-capture] Unknown session handle: {}",
                    session_handle.as_str()
                );
                false
            }
            Some(session) => !session.dead.get(),
        }
    }

    /// Removes the session.
    #[allow(dead_code)] // never called
    fn remove_session(&self, session_handle: &OwnedObjectPath) {
        let removed = self.sessions.borrow_mut().remove(session_handle.as_str());
        drop(removed);
    }

    /// Emits `ZonesChanged` for the sessions after the outputs changed.
    pub fn zones_changed(&self) {
        if self.sessions.borrow().is_empty() {
            return;
        }

        log!(
            Log,
            "[input-capture] Monitor layout has changed, notifing clients"
        );
        self.last_zone_set
            .set(self.last_zone_set.get().wrapping_add(1));

        let sessions: Vec<Sp<IcSession>> = self.sessions.borrow().values().cloned().collect();
        for value in sessions {
            if !self.session_valid(&value.session_handle) {
                continue;
            }

            let mut options = VariantMap::new();
            options.insert(
                "zone_set".to_owned(),
                variant(self.last_zone_set.get().wrapping_sub(1)),
            );
            emit_portal_signal(
                INTERFACE_NAME,
                "ZonesChanged",
                &(value.session_handle.clone(), options),
            );
        }
    }

    /// Activates a session: the pointer goes to the application.
    pub fn activate(
        &self,
        session_handle: &OwnedObjectPath,
        activation_id: u32,
        x: f64,
        y: f64,
        border_id: u32,
    ) {
        log!(
            Log,
            "[input-capture] activate, activationId {}, barrierId {}, x {}, y {}",
            activation_id,
            border_id,
            x,
            y
        );
        if !self.session_valid(session_handle) {
            return;
        }

        let Some(session) = self.session(session_handle) else {
            return;
        };
        let mapped = session.barrier_id_map.borrow().get(&border_id).copied();
        let client_barrier_id = mapped.unwrap_or(border_id);

        log!(
            Log,
            "[input-capture]  | activation mapping: internal barrier {} -> client barrier {}, mapped: {}, activationId {}, x {}, y {}",
            border_id,
            client_barrier_id,
            mapped.is_some(),
            activation_id,
            x,
            y
        );

        let mut results = VariantMap::new();
        results.insert("activation_id".to_owned(), variant(activation_id));
        results.insert("cursor_position".to_owned(), variant((x, y)));
        results.insert("barrier_id".to_owned(), variant(client_barrier_id));

        emit_portal_signal(
            INTERFACE_NAME,
            "Activated",
            &(session_handle.clone(), results),
        );
    }

    /// Deactivates a session: the pointer returns to the compositor.
    pub fn deactivate(&self, session_handle: &OwnedObjectPath, activation_id: u32) {
        let mut options = VariantMap::new();
        options.insert("activation_id".to_owned(), variant(activation_id));
        emit_portal_signal(
            INTERFACE_NAME,
            "Deactivated",
            &(session_handle.clone(), options),
        );
    }

    /// Disables a session (and emits `Disabled`).
    pub fn disable(&self, session_handle: &OwnedObjectPath) {
        let options = VariantMap::new();
        emit_portal_signal(
            INTERFACE_NAME,
            "Disabled",
            &(session_handle.clone(), options),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(x: i32, y: i32, w: i32, h: i32) -> LogicalOutputGeometry {
        LogicalOutputGeometry {
            name: String::new(),
            x,
            y,
            width: w,
            height: h,
            scale: 1.0,
            from_xdg_output: true,
        }
    }

    #[test]
    fn barriers_must_be_axis_aligned_lines() {
        let outputs = [out(0, 0, 1920, 1080)];
        assert!(!is_barrier_valid_in(&outputs, 0, 0, 10, 10));
        assert!(!is_barrier_valid_in(&outputs, 5, 5, 5, 5));
    }

    #[test]
    fn single_output_edges_are_exterior() {
        let outputs = [out(0, 0, 1920, 1080)];
        // Left edge, right edge, top edge, bottom edge (coordinates are inclusive).
        assert!(is_barrier_valid_in(&outputs, 0, 0, 0, 1079));
        assert!(is_barrier_valid_in(&outputs, 1920, 0, 1920, 1079));
        assert!(is_barrier_valid_in(&outputs, 0, 0, 1919, 0));
        assert!(is_barrier_valid_in(&outputs, 0, 1080, 1919, 1080));
        // Endpoints may come in either order.
        assert!(is_barrier_valid_in(&outputs, 0, 1079, 0, 0));
        // Inside the output.
        assert!(!is_barrier_valid_in(&outputs, 100, 0, 100, 1079));
    }

    #[test]
    fn the_seam_between_two_outputs_is_interior() {
        let outputs = [out(0, 0, 1920, 1080), out(1920, 0, 1920, 1080)];
        assert!(!is_barrier_valid_in(&outputs, 1920, 0, 1920, 1079));
        assert!(is_barrier_valid_in(&outputs, 3840, 0, 3840, 1079));
    }

    #[test]
    fn a_partly_open_seam_is_exterior_only_where_one_side_has_an_output() {
        // A taller output on the left: x = 1920 between y 1080 and 1439 has
        // an output only on its left.
        let outputs = [out(0, 0, 1920, 1440), out(1920, 0, 1920, 1080)];
        assert!(is_barrier_valid_in(&outputs, 1920, 1080, 1920, 1439));
        assert!(!is_barrier_valid_in(&outputs, 1920, 0, 1920, 1439));
    }

    #[test]
    fn empty_outputs_make_every_barrier_invalid() {
        let outputs = [out(0, 0, 0, 1080)];
        assert!(!is_barrier_valid_in(&outputs, 0, 0, 0, 100));
    }
}
