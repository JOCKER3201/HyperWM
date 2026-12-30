// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The interface of a session or request is registered on the zbus object server at its handle; the `object` flag says whether it is. The vtable's raw pointer is a path looked up on the portal's thread.
// `release_session`/`release_request` drop the struct and leave the bus object registered, which is deliberate.

use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique};
use zbus::fdo;
use zbus::zvariant::OwnedObjectPath;

use crate::core::dbus_bridge::Bridge;
use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::helpers::timer::Timer;
use crate::log;

thread_local! {
    static SESSIONS: Mut<HashMap<String, Wp<DbusSession>>> = Mut::new(HashMap::new());
    static REQUESTS: Mut<HashMap<String, Wp<DbusRequest>>> = Mut::new(HashMap::new());
}

/// A portal session object on the bus.
pub struct DbusSession {
    /// Whether this struct owns the bus object.
    pub object: Mut<bool>,
    pub handle: OwnedObjectPath,
    pub on_destroy: Mut<Option<Rc<dyn Fn()>>>,
}

impl Object for DbusSession {
    fn destructor(&self) {
        if self.object.get() {
            self.object.set(false);
            unregister_session(&self.handle);
        }
    }
}

/// A portal request object on the bus.
pub struct DbusRequest {
    /// Whether this struct owns the bus object.
    pub object: Mut<bool>,
    pub handle: OwnedObjectPath,
    pub on_destroy: Mut<Option<Rc<dyn Fn()>>>,
}

impl Object for DbusRequest {
    fn destructor(&self) {
        if self.object.get() {
            self.object.set(false);
            unregister_request(&self.handle);
        }
    }
}

fn unregister_session(handle: &OwnedObjectPath) {
    if let Some(pm) = G_PORTAL_MANAGER.try_pin_if_alive()
        && let Some(conn) = pm.get_connection()
    {
        let _ = conn
            .object_server()
            .remove::<SessionInterface, _>(handle.as_ref());
    }
}

fn unregister_request(handle: &OwnedObjectPath) {
    if let Some(pm) = G_PORTAL_MANAGER.try_pin_if_alive()
        && let Some(conn) = pm.get_connection()
    {
        let _ = conn
            .object_server()
            .remove::<RequestInterface, _>(handle.as_ref());
    }
}

/// `session.release()`: the struct goes, its bus object stays.
pub fn release_session(slot: &Mut<Up<DbusSession>>) {
    if let Some(session) = slot.try_pin() {
        session.object.set(false);
    }
    slot.reset();
}

/// `request.release()`: the struct goes, its bus object stays.
pub fn release_request(slot: &Mut<Up<DbusRequest>>) {
    if let Some(request) = slot.try_pin() {
        request.object.set(false);
    }
    slot.reset();
}

/// Handles `Request.Close`.
fn on_close_request(req: Option<&DbusRequest>) -> i32 {
    log!(
        Trace,
        "[internal] Close Request {:x}",
        req.map_or(0, |r| r as *const DbusRequest as usize)
    );

    let Some(req) = req else {
        return 0;
    };

    if let Some(f) = req.on_destroy.get() {
        f();
    }
    // object.release(): the bus object stays registered.
    req.object.set(false);

    0
}

/// Handles `Session.Close`.
fn on_close_session(sess: Option<&DbusSession>, weak: Wp<DbusSession>) -> i32 {
    log!(
        Trace,
        "[internal] Close Session {:x}",
        sess.map_or(0, |s| s as *const DbusSession as usize)
    );

    let Some(sess) = sess else {
        return 0;
    };

    let destroy = sess.on_destroy.take();
    G_PORTAL_MANAGER.pin().add_timer(Timer::new(0.0, move || {
        if let Some(sess) = weak.try_pin()
            && sess.object.get()
        {
            sess.object.set(false);
            unregister_session(&sess.handle);
        }
        if let Some(destroy) = destroy.clone() {
            destroy();
        }
    }));

    0
}

/// The `org.freedesktop.impl.portal.Session` object of one session.
pub struct SessionInterface {
    bridge: Bridge,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl SessionInterface {
    /// `Close`.
    #[zbus(name = "Close")]
    async fn close(&self) -> fdo::Result<()> {
        let path = self.path.clone();
        self.bridge
            .call(move || async move {
                let weak = SESSIONS.with(|s| s.borrow().get(&path).cloned().unwrap_or_default());
                let pinned = weak.try_pin();
                on_close_session(pinned.as_deref(), weak.clone());
                Ok(())
            })
            .await
    }
}

/// The `org.freedesktop.impl.portal.Request` object of one request.
pub struct RequestInterface {
    bridge: Bridge,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl RequestInterface {
    /// `Close`.
    #[zbus(name = "Close")]
    async fn close(&self) -> fdo::Result<()> {
        let path = self.path.clone();
        self.bridge
            .call(move || async move {
                let weak = REQUESTS.with(|s| s.borrow().get(&path).cloned().unwrap_or_default());
                let pinned = weak.try_pin();
                on_close_request(pinned.as_deref());
                Ok(())
            })
            .await
    }
}

/// Creates a session object at `handle`.
pub fn create_dbus_session(handle: OwnedObjectPath) -> Up<DbusSession> {
    log!(Trace, "[internal] Create Session {}", handle.as_str());

    let p_session = make_unique(DbusSession {
        object: Mut::new(false),
        handle: handle.clone(),
        on_destroy: Mut::new(None),
    });

    let pm = G_PORTAL_MANAGER.pin();
    if let Some(conn) = pm.get_connection() {
        match conn.object_server().at(
            handle.as_ref(),
            SessionInterface {
                bridge: pm.bridge(),
                path: handle.to_string(),
            },
        ) {
            Ok(true) => p_session.object.set(true),
            Ok(false) => log!(Err, "[internal] Session {} already exists", handle.as_str()),
            Err(e) => log!(
                Err,
                "[internal] Couldn't create session {}: {}",
                handle.as_str(),
                e
            ),
        }
    }
    SESSIONS.with(|s| {
        s.borrow_mut()
            .insert(handle.to_string(), p_session.downgrade())
    });

    p_session
}

/// Creates a request object at `handle`.
pub fn create_dbus_request(handle: OwnedObjectPath) -> Up<DbusRequest> {
    log!(Trace, "[internal] Create Request {}", handle.as_str());

    let p_request = make_unique(DbusRequest {
        object: Mut::new(false),
        handle: handle.clone(),
        on_destroy: Mut::new(None),
    });

    let pm = G_PORTAL_MANAGER.pin();
    if let Some(conn) = pm.get_connection() {
        match conn.object_server().at(
            handle.as_ref(),
            RequestInterface {
                bridge: pm.bridge(),
                path: handle.to_string(),
            },
        ) {
            Ok(true) => p_request.object.set(true),
            Ok(false) => log!(Err, "[internal] Request {} already exists", handle.as_str()),
            Err(e) => log!(
                Err,
                "[internal] Couldn't create request {}: {}",
                handle.as_str(),
                e
            ),
        }
    }
    REQUESTS.with(|s| {
        s.borrow_mut()
            .insert(handle.to_string(), p_request.downgrade())
    });

    p_request
}

/// Forgets every session and request path (the portal's teardown).
pub fn clear_registries() {
    let sessions = SESSIONS.with(|s| s.take());
    let requests = REQUESTS.with(|s| s.take());
    drop(sessions);
    drop(requests);
}
