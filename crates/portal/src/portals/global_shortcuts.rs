// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// A keybind's session is held as a `Wp`.

use std::collections::HashMap;

use hyperwm_utils::memory::{Mut, Object, Pinned, Sp, Up, Wp, make_unique, make_unique_cyclic};
use zbus::fdo;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::core::dbus_bridge::Bridge;
use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::dbus_defines::{
    DbUasv, VariantMap, emit_portal_signal, get, register_portal_interface,
    unregister_portal_interface, variant,
};
use crate::log;
use crate::protocols::hyperwm_global_shortcuts_v1 as gs_proto;
use crate::shared::session::{
    DbusRequest, DbusSession, create_dbus_request, create_dbus_session, release_request,
    release_session,
};

const INTERFACE_NAME: &str = "org.freedesktop.impl.portal.GlobalShortcuts";

/// A shortcut as the portal passes it: its id and its options (`(sa{sv})`).
pub type DbusShortcut = (String, VariantMap);

/// A shortcut registered with the compositor.
pub struct Keybind {
    pub id: Mut<String>,
    pub description: Mut<String>,
    pub preferred_trigger: Mut<String>,
    pub shortcut: Sp<gs_proto::CcHyperwmGlobalShortcutV1>,
    pub session: Mut<Wp<GsSession>>,
}

impl Object for Keybind {}

impl Keybind {
    /// Creates a new instance.
    pub fn new(this: &Wp<Keybind>, shortcut: Sp<gs_proto::CcHyperwmGlobalShortcutV1>) -> Self {
        let s = Keybind {
            id: Mut::new(String::new()),
            description: Mut::new(String::new()),
            preferred_trigger: Mut::new(String::new()),
            shortcut,
            session: Mut::new(Wp::null()),
        };

        let t = this.clone();
        s.shortcut
            .set_pressed(move |_, tv_sec_hi, tv_sec_lo, _tv_nsec| {
                let Some(this) = t.try_pin() else { return };
                let pm = G_PORTAL_MANAGER.pin();
                pm.portals
                    .global_shortcuts
                    .pin()
                    .on_activated(&this, ((tv_sec_hi as u64) << 32) | tv_sec_lo as u64);
            });
        let t = this.clone();
        s.shortcut
            .set_released(move |_, tv_sec_hi, tv_sec_lo, _tv_nsec| {
                let Some(this) = t.try_pin() else { return };
                let pm = G_PORTAL_MANAGER.pin();
                pm.portals
                    .global_shortcuts
                    .pin()
                    .on_deactivated(&this, ((tv_sec_hi as u64) << 32) | tv_sec_lo as u64);
            });

        s
    }
}

/// A GlobalShortcuts session.
pub struct GsSession {
    pub appid: String,
    pub request_handle: OwnedObjectPath,
    pub session_handle: OwnedObjectPath,
    pub request: Mut<Up<DbusRequest>>,
    pub session: Mut<Up<DbusSession>>,

    pub registered: Mut<bool>,

    pub keybinds: Mut<Vec<Up<Keybind>>>,
}

impl Object for GsSession {}

/// The GlobalShortcuts portal.
pub struct GlobalShortcutsPortal {
    pub sessions: Mut<Vec<Up<GsSession>>>,
    /// The compositor's global shortcuts manager.
    manager: Sp<gs_proto::CcHyperwmGlobalShortcutsManagerV1>,
}

impl Object for GlobalShortcutsPortal {
    fn destructor(&self) {
        unregister_portal_interface::<GlobalShortcutsInterface>();
    }
}

/// The D-Bus interface of the GlobalShortcuts portal.
struct GlobalShortcutsInterface {
    bridge: Bridge,
}

fn portal() -> fdo::Result<Pinned<GlobalShortcutsPortal>> {
    G_PORTAL_MANAGER
        .pin()
        .portals
        .global_shortcuts
        .try_pin()
        .ok_or_else(|| fdo::Error::Failed("the global shortcuts portal is gone".into()))
}

#[zbus::interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl GlobalShortcutsInterface {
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

    #[zbus(name = "BindShortcuts", out_args("response", "results"))]
    async fn bind_shortcuts(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<DbusShortcut>,
        app_id: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                portal()?.on_bind_shortcuts(handle, session_handle, shortcuts, app_id, options)
            })
            .await
    }

    /// `Activated(o session_handle, s shortcut_id, t timestamp, a{sv} options)`.
    #[zbus(signal, name = "Activated")]
    async fn activated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    /// `Deactivated(o session_handle, s shortcut_id, t timestamp, a{sv} options)`.
    #[zbus(signal, name = "Deactivated")]
    async fn deactivated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    /// `ShortcutsChanged(o session_handle, a{sa{sv}} shortcuts)`: declared, never emitted.
    #[zbus(signal, name = "ShortcutsChanged")]
    async fn shortcuts_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: zbus::zvariant::ObjectPath<'_>,
        shortcuts: HashMap<String, HashMap<String, OwnedValue>>,
    ) -> zbus::Result<()>;

    #[zbus(name = "ListShortcuts", out_args("response", "results"))]
    async fn list_shortcuts(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move { portal()?.on_list_shortcuts(handle, session_handle) })
            .await
    }
}

impl GlobalShortcutsPortal {
    /// Gets the session.
    fn get_session(&self, path: &OwnedObjectPath) -> Option<Pinned<GsSession>> {
        let sessions: Vec<Wp<GsSession>> = self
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

    /// Gets the shortcut by id.
    fn get_shortcut_by_id(&self, app_id: &str, shortcut_id: &str) -> Option<Pinned<Keybind>> {
        let sessions: Vec<Wp<GsSession>> = self
            .sessions
            .borrow()
            .iter()
            .map(|s| s.downgrade())
            .collect();
        for s in sessions.into_iter().filter_map(|s| s.try_pin()) {
            if s.appid != app_id {
                continue;
            }

            let keybinds: Vec<Wp<Keybind>> =
                s.keybinds.borrow().iter().map(|k| k.downgrade()).collect();
            for keybind in keybinds.into_iter().filter_map(|k| k.try_pin()) {
                if keybind.id.get() == shortcut_id {
                    return Some(keybind);
                }
            }
        }

        None
    }

    /// Registers the shortcut.
    fn register_shortcut(
        &self,
        session: &GsSession,
        session_wp: Wp<GsSession>,
        shortcut: &DbusShortcut,
    ) -> fdo::Result<Pinned<Keybind>> {
        let id = shortcut.0.clone();
        let data = &shortcut.1;
        let mut description = String::new();

        for (k, v) in data {
            if k == "description" {
                description = get::<String>(v)?;
            } else {
                log!(Log, "[globalshortcuts] unknown shortcut data type {}", k);
            }
        }

        let pshortcut = match self.get_shortcut_by_id(&session.appid, &id) {
            Some(existing) => {
                log!(
                    Warn,
                    "[globalshortcuts] shortcut {} already registered for appid {}",
                    id,
                    session.appid
                );
                existing
            }
            None => {
                let Some(proxy) =
                    self.manager
                        .send_register_shortcut(&id, &session.appid, &description, "")
                else {
                    return Err(fdo::Error::Failed("register_shortcut failed".into()));
                };
                let shortcut = gs_proto::CcHyperwmGlobalShortcutV1::new(proxy);
                let keybind = make_unique_cyclic(|this| Keybind::new(this, shortcut));
                let weak = keybind.downgrade();
                session.keybinds.push(keybind);
                weak.pin()
            }
        };

        pshortcut.id.set(id);
        pshortcut.description.set(description);
        pshortcut.session.set(session_wp);

        Ok(pshortcut)
    }

    /// Handles the create session call.
    pub fn on_create_session(
        &self,
        request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        opts: VariantMap,
    ) -> fdo::Result<DbUasv> {
        log!(Log, "[globalshortcuts] New session:");
        log!(Log, "[globalshortcuts]  | {}", request_handle.as_str());
        log!(Log, "[globalshortcuts]  | {}", session_handle.as_str());
        log!(Log, "[globalshortcuts]  | appid: {}", app_id);

        let session = make_unique(GsSession {
            appid: app_id,
            request_handle: request_handle.clone(),
            session_handle: session_handle.clone(),
            request: Mut::new(Up::null()),
            session: Mut::new(Up::null()),
            registered: Mut::new(false),
            keybinds: Mut::new(Vec::new()),
        });
        let psession = session.downgrade();
        self.sessions.push(session);
        let ps = psession.pin();

        // create objects
        ps.session.set(create_dbus_session(session_handle));
        let weak = psession.clone();
        ps.session
            .pin()
            .on_destroy
            .set(Some(std::rc::Rc::new(move || {
                if let Some(s) = weak.try_pin() {
                    release_session(&s.session);
                }
            })));
        ps.request.set(create_dbus_request(request_handle));
        let weak = psession.clone();
        ps.request
            .pin()
            .on_destroy
            .set(Some(std::rc::Rc::new(move || {
                if let Some(s) = weak.try_pin() {
                    release_request(&s.request);
                }
            })));

        for (k, v) in &opts {
            if k == "shortcuts" {
                ps.registered.set(true);

                let shortcuts = get::<Vec<DbusShortcut>>(v)?;

                for s in &shortcuts {
                    let _ = self.register_shortcut(&ps, psession.clone(), s)?;
                }

                log!(
                    Log,
                    "[globalshortcuts] registered {} shortcuts",
                    shortcuts.len()
                );
            }
        }

        Ok((0, HashMap::new()))
    }

    /// Handles the bind shortcuts call.
    pub fn on_bind_shortcuts(
        &self,
        _request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<DbusShortcut>,
        _app_id: String,
        _opts: VariantMap,
    ) -> fdo::Result<DbUasv> {
        log!(Log, "[globalshortcuts] Bind keys:");
        log!(Log, "[globalshortcuts]  | {}", session_handle.as_str());

        let Some(psession) = self.get_session(&session_handle) else {
            log!(Err, "[globalshortcuts] No session?");
            return Ok((1, HashMap::new()));
        };
        let psession_wp = self
            .sessions
            .borrow()
            .iter()
            .find(|s| s.points_to(&psession))
            .map(|s| s.downgrade())
            .unwrap_or_default();

        let mut shortcuts_to_return: Vec<(String, HashMap<String, OwnedValue>)> = Vec::new();

        psession.registered.set(true);

        for s in &shortcuts {
            let pshortcut = self.register_shortcut(&psession, psession_wp.clone(), s)?;

            let mut shortcut_data = VariantMap::new();
            shortcut_data.insert(
                "description".to_owned(),
                variant(pshortcut.description.get()),
            );
            shortcut_data.insert("trigger_description".to_owned(), variant(""));
            shortcuts_to_return.push((pshortcut.id.get(), shortcut_data));
        }

        log!(
            Log,
            "[globalshortcuts] registered {} shortcuts",
            shortcuts.len()
        );

        let mut data = VariantMap::new();
        data.insert("shortcuts".to_owned(), variant(shortcuts_to_return));

        Ok((0, data))
    }

    /// Handles the list shortcuts call.
    pub fn on_list_shortcuts(
        &self,
        _request_handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
    ) -> fdo::Result<DbUasv> {
        log!(Log, "[globalshortcuts] List keys:");
        log!(Log, "[globalshortcuts]  | {}", session_handle.as_str());

        let Some(psession) = self.get_session(&session_handle) else {
            log!(Err, "[globalshortcuts] No session?");
            return Ok((1, HashMap::new()));
        };

        let mut shortcuts: Vec<(String, HashMap<String, OwnedValue>)> = Vec::new();

        let keybinds: Vec<Wp<Keybind>> = psession
            .keybinds
            .borrow()
            .iter()
            .map(|k| k.downgrade())
            .collect();
        for s in keybinds.into_iter().filter_map(|k| k.try_pin()) {
            let mut opts = VariantMap::new();
            opts.insert("description".to_owned(), variant(s.description.get()));
            opts.insert("trigger_description".to_owned(), variant(""));
            shortcuts.push((s.id.get(), opts));
        }

        let mut data = VariantMap::new();
        data.insert("shortcuts".to_owned(), variant(shortcuts));

        Ok((0, data))
    }

    /// Creates a new instance.
    pub fn create(
        mgr: Sp<gs_proto::CcHyperwmGlobalShortcutsManagerV1>,
    ) -> Up<GlobalShortcutsPortal> {
        let portal = make_unique(GlobalShortcutsPortal {
            sessions: Mut::new(Vec::new()),
            manager: mgr,
        });

        register_portal_interface(GlobalShortcutsInterface {
            bridge: G_PORTAL_MANAGER.pin().bridge(),
        });

        log!(Log, "[globalshortcuts] registered");
        portal
    }

    /// Handles the activated call.
    pub fn on_activated(&self, keybind: &Keybind, time: u64) {
        let Some(psession) = keybind.session.get().try_pin() else {
            return;
        };

        log!(
            Trace,
            "[gs] Session {} called activated on {}",
            psession.session_handle.as_str(),
            keybind.id.get()
        );

        emit_portal_signal(
            INTERFACE_NAME,
            "Activated",
            &(
                psession.session_handle.clone(),
                keybind.id.get(),
                time,
                HashMap::<String, OwnedValue>::new(),
            ),
        );
    }

    /// Handles the deactivated call.
    pub fn on_deactivated(&self, keybind: &Keybind, time: u64) {
        let Some(psession) = keybind.session.get().try_pin() else {
            return;
        };

        log!(
            Trace,
            "[gs] Session {} called deactivated on {}",
            psession.session_handle.as_str(),
            keybind.id.get()
        );

        emit_portal_signal(
            INTERFACE_NAME,
            "Deactivated",
            &(
                psession.session_handle.clone(),
                keybind.id.get(),
                time,
                HashMap::<String, OwnedValue>::new(),
            ),
        );
    }
}
