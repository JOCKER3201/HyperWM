// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The server is an `Sp` (the XDG output's client check reads it through `server.get()`; contract of docs/PICTURE.md section 4.18); the window manager stays unique.
// `X_ATOMS`, a process-global map, is a thread-local table (globals are thread-local, docs/CONVENTIONS.md section 5) read with `x_atom(name)`; its names are hyperwm-x11's `atoms` list.
// The window manager is destroyed before the server.
// The Xwayland binary is looked up in PATH through the server environment (`server::XWaylandEnvironment`, `Xwayland` by default).

use std::cell::RefCell;
use std::collections::HashMap;

use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, make_shared};

use crate::compositor::unset_env;
use crate::desktop::state::window_state::window_state;
use crate::log;
use crate::xwayland::server::{binary_exists, environment};
use crate::xwayland::xwm::Xwm;

/// The Xwayland server, defined in `xwayland::server` (re-exported here).
pub use crate::xwayland::server::XWaylandServer;

/// The Xwayland integration: the server process and the X window manager.
pub struct XWayland {
    pub server: Mut<Sp<XWaylandServer>>,
    pub wm: Mut<Up<Xwm>>,
    enabled: Mut<bool>,
}

impl Object for XWayland {
    fn destructor(&self) {
        // Destruction order: the window manager, then the server.
        self.wm.reset();
        self.server.reset();
    }
}

impl XWayland {
    /// Creates a new instance.
    pub fn new(wants_enabled: bool) -> XWayland {
        let s = XWayland {
            server: Mut::new(Sp::null()),
            wm: Mut::new(Up::null()),
            enabled: Mut::new(false),
        };

        // Disable Xwayland and clean up if the user disabled it.
        if !wants_enabled {
            log!(Debug, "XWayland has been disabled, cleaning up...");
            for w in window_state().windows() {
                if !w.backend().is_x11() {
                    continue;
                }
                w.send_close();
            }
            unset_env("DISPLAY");
            s.enabled.set(false);
            return s;
        }

        if !binary_exists(&environment().binary) {
            // If Xwayland doesn't exist, don't try to start it.
            log!(Debug, "Unable to find XWayland; not starting it.");
            return s;
        }

        log!(Debug, "Starting up the XWayland server");

        s.server.set(make_shared(XWaylandServer::new()));

        if !s.server.pin().create() {
            log!(Err, "XWayland failed to start: it will not work.");
            return s;
        }

        s.enabled.set(true);
        s
    }

    /// An XWayland around an Xwayland that already runs (see
    /// [`XWaylandServer::adopt`]); [`XWayland::start_wm`] then starts the
    /// window manager, as `start_wm` does after the readiness handshake.
    pub fn with_server(server: XWaylandServer) -> XWayland {
        XWayland {
            server: Mut::new(make_shared(server)),
            wm: Mut::new(Up::null()),
            enabled: Mut::new(true),
        }
    }

    /// What happens once Xwayland is ready:
    /// the window manager, then the X cursor.
    pub fn start_wm(&self) {
        if !self.wm.valid() {
            self.wm.set(Xwm::create());
        }
        if crate::pointer::cursor::cursor_manager::mgr().valid() {
            crate::pointer::cursor::cursor_manager::mgr()
                .pin()
                .set_xwayland_cursor();
        }
    }

    /// `enabled()`.
    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }

    /// The readiness handshake failed and the server is gone
    ///.
    pub(crate) fn mark_disabled(&self) {
        self.enabled.set(false);
    }

    /// Sets the cursor.
    pub fn set_cursor(&self, pix_data: &[u8], stride: u32, size: Vector2D, hotspot: Vector2D) {
        if !self.wm.valid() {
            log!(Err, "Couldn't set XCursor: no XWM yet");
            return;
        }

        self.wm.pin().set_cursor(pix_data, stride, size, hotspot);
    }
}

/// After Xwayland was restarted (the window manager's hangup path)
/// the new `DISPLAY` reaches the D-Bus activation environment, with the
/// guards `start_compositor` uses for its own update (a session, no
/// `HYPERWM_NO_SD_VARS`, not run by systemd).
pub(crate) fn export_display_after_restart() {
    let Some(compositor) = crate::compositor::G_COMPOSITOR.try_pin() else {
        return;
    };
    if std::env::var_os("DISPLAY").is_none() {
        return;
    }
    if compositor.backend.valid()
        && compositor.backend.pin().has_session()
        && !crate::helpers::env::env::env_enabled("HYPERWM_NO_SD_VARS")
        && std::env::var_os("MANAGERPID").is_none()
    {
        crate::config::supplementary::executor::executor::executor()
            .pin()
            .spawn("dbus-update-activation-environment --systemd DISPLAY");
    }
}

global!(
    pub static G_XWAYLAND: XWayland
);

thread_local! {
    static X_ATOMS: RefCell<HashMap<String, u32>> = RefCell::new(hyperwm_x11::atoms::uninterned_table());
}

/// `X_ATOMS[name]`: 0 before the window manager interned it (and for a
/// name it never interns, as `operator[]` inserts 0).
pub fn x_atom(name: &str) -> u32 {
    X_ATOMS.with(|a| a.borrow().get(name).copied().unwrap_or(0))
}

/// Replaces `X_ATOMS`' values (the result of interning the atoms).
pub(crate) fn set_x_atoms(table: HashMap<String, u32>) {
    X_ATOMS.with(|a| {
        let mut a = a.borrow_mut();
        for (k, v) in table {
            a.insert(k, v);
        }
    });
}

/// The first name `X_ATOMS` has for `atom`.
pub(crate) fn x_atom_name(atom: u32) -> Option<String> {
    X_ATOMS.with(|a| {
        a.borrow()
            .iter()
            .find(|(_, v)| **v == atom)
            .map(|(k, _)| k.clone())
    })
}
