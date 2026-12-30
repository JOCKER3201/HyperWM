// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// A handle's "resource pointer" (the identity the picker and restore tokens carry) is the address of its wrapper's control block, `Sp::addr()`.

use hypertk_protocols::wlr_foreign_toplevel_management_unstable_v1 as wlr_ftl;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};

use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::log;

/// The identity of a foreign toplevel handle (the address of its proxy).
pub fn handle_id(handle: &Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>) -> u64 {
    handle.addr() as u64
}

/// A toplevel the compositor lists, with its class, title and window id.
pub struct ToplevelHandle {
    pub window_class: Mut<String>,
    pub window_title: Mut<String>,
    pub handle: Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>,
}

impl Object for ToplevelHandle {}

impl ToplevelHandle {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ToplevelHandle>,
        handle: Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>,
    ) -> Self {
        let s = ToplevelHandle {
            window_class: Mut::new(String::new()),
            window_title: Mut::new(String::new()),
            handle,
        };

        let t = this.clone();
        s.handle.set_title(move |_, title| {
            let Some(this) = t.try_pin() else { return };
            this.window_title.set(title.to_owned());

            log!(
                Trace,
                "[toplevel] toplevel at {:x} set title to {}",
                t.addr(),
                this.window_title.get()
            );
        });
        let t = this.clone();
        s.handle.set_app_id(move |_, class| {
            let Some(this) = t.try_pin() else { return };
            this.window_class.set(class.to_owned());

            log!(
                Trace,
                "[toplevel] toplevel at {:x} set class to {}",
                t.addr(),
                this.window_class.get()
            );
        });
        let t = this.clone();
        s.handle.set_closed(move |_| {
            log!(Trace, "[toplevel] toplevel at {:x} closed", t.addr());
            let Some(this) = t.try_pin() else { return };

            let pm = G_PORTAL_MANAGER.pin();
            if let Some(mapping) = pm.helpers.toplevel_mapping.try_pin() {
                mapping.addresses.borrow_mut().remove(&this.handle);
            }
            // frees `this`
            if let Some(toplevel) = pm.helpers.toplevel.try_pin() {
                let me = t.clone();
                toplevel.toplevels.erase_if(|e| *e == me);
            }
        });

        s
    }
}

/// The list of the compositor's toplevels.
pub struct ToplevelManager {
    pub toplevels: Mut<Vec<Sp<ToplevelHandle>>>,
    manager: Mut<Sp<wlr_ftl::CcZwlrForeignToplevelManagerV1>>,
    activate_locks: Mut<i64>,
    /// The global's name.
    name: u32,
    version: u32,
}

impl Object for ToplevelManager {}

impl ToplevelManager {
    /// Creates a new instance.
    pub fn new(name: u32, version: u32) -> Self {
        ToplevelManager {
            toplevels: Mut::new(Vec::new()),
            manager: Mut::new(Sp::null()),
            activate_locks: Mut::new(0),
            name,
            version,
        }
    }

    /// Starts watching the toplevels.
    pub fn activate(&self) {
        self.activate_locks.set(self.activate_locks.get() + 1);

        log!(
            Log,
            "[toplevel] (activate) locks: {}",
            self.activate_locks.get()
        );

        if self.manager.get().valid() || self.activate_locks.get() < 1 {
            return;
        }

        let pm = G_PORTAL_MANAGER.pin();
        let registry = pm.wayland_connection.registry.get();
        let Some(proxy) = registry.send_bind(
            self.name,
            &wlr_ftl::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
            self.version
                .min(wlr_ftl::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE.version),
        ) else {
            log!(Err, "[toplevel] Couldn't bind the foreign toplevel manager");
            return;
        };
        let manager = wlr_ftl::CcZwlrForeignToplevelManagerV1::new(proxy);
        self.manager.set(manager.clone());

        manager.set_toplevel(|_, new_handle| {
            log!(Trace, "[toplevel] New toplevel at {}", new_handle.id());

            let pm = G_PORTAL_MANAGER.pin();
            let Some(toplevel) = pm.helpers.toplevel.try_pin() else {
                return;
            };
            let proxy = wlr_ftl::CcZwlrForeignToplevelHandleV1::new(new_handle.clone());
            let handle = make_shared_cyclic(|this| ToplevelHandle::new(this, proxy));
            toplevel.toplevels.push(handle.clone());
            if let Some(mapping) = pm.helpers.toplevel_mapping.try_pin() {
                mapping.fetch_window_for_toplevel(handle.handle.clone());
            }
        });
        manager.set_finished(|_| {
            let pm = G_PORTAL_MANAGER.pin();
            if let Some(toplevel) = pm.helpers.toplevel.try_pin() {
                toplevel.toplevels.clear();
            }
            if let Some(mapping) = pm.helpers.toplevel_mapping.try_pin() {
                let old = std::mem::take(&mut *mapping.addresses.borrow_mut());
                drop(old);
            }
        });

        pm.roundtrip();

        log!(
            Log,
            "[toplevel] Activated, bound to {:x}, toplevels: {}",
            manager.addr(),
            self.toplevels.len()
        );
    }

    /// Stops watching the toplevels.
    pub fn deactivate(&self) {
        self.activate_locks.set(self.activate_locks.get() - 1);

        log!(
            Log,
            "[toplevel] (deactivate) locks: {}",
            self.activate_locks.get()
        );

        if !self.manager.get().valid() || self.activate_locks.get() > 0 {
            return;
        }

        self.manager.reset();
        self.toplevels.clear();
        if let Some(mapping) = G_PORTAL_MANAGER.pin().helpers.toplevel_mapping.try_pin() {
            let old = std::mem::take(&mut *mapping.addresses.borrow_mut());
            drop(old);
        }

        log!(Log, "[toplevel] unbound manager");
    }

    /// The handle of the toplevel with this window class.
    pub fn handle_from_class(&self, window_class: &str) -> Sp<ToplevelHandle> {
        for tl in self.toplevels.snapshot() {
            if tl.window_class.get() == window_class {
                return tl;
            }
        }

        Sp::null()
    }

    /// The handle of the toplevel whose id has these low 32 bits.
    pub fn handle_from_handle_lower(&self, handle: u32) -> Sp<ToplevelHandle> {
        for tl in self.toplevels.snapshot() {
            if (handle_id(&tl.handle) & 0xFFFF_FFFF) as u32 == handle {
                return tl;
            }
        }

        Sp::null()
    }

    /// The handle of the toplevel with this full handle value.
    pub fn handle_from_handle_full(&self, handle: u64) -> Sp<ToplevelHandle> {
        for tl in self.toplevels.snapshot() {
            if handle_id(&tl.handle) == handle {
                return tl;
            }
        }

        Sp::null()
    }
}
