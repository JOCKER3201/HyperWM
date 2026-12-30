// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.

use std::collections::HashMap;

use hypertk_protocols::wlr_foreign_toplevel_management_unstable_v1 as wlr_ftl;
use hyperwm_utils::memory::{Mut, Object, Sp};

use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::log;
use crate::protocols::hyperwm_toplevel_mapping_v1 as mapping_proto;

/// Maps toplevel handles to compositor window ids.
pub struct ToplevelMappingManager {
    manager: Sp<mapping_proto::CcHyperwmToplevelMappingManagerV1>,
    pub(crate) addresses: Mut<HashMap<Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>, u64>>,
    handles: Mut<Vec<Sp<mapping_proto::CcHyperwmToplevelWindowMappingHandleV1>>>,
}

impl Object for ToplevelMappingManager {}

impl ToplevelMappingManager {
    /// Creates a new instance.
    pub fn new(mgr: Sp<mapping_proto::CcHyperwmToplevelMappingManagerV1>) -> Self {
        let s = ToplevelMappingManager {
            manager: mgr,
            addresses: Mut::new(HashMap::new()),
            handles: Mut::new(Vec::new()),
        };
        log!(Log, "[toplevel mapping] registered manager");
        s
    }

    /// Asks the compositor for the window id of a toplevel.
    pub(crate) fn fetch_window_for_toplevel(
        &self,
        handle: Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>,
    ) {
        if !handle.valid() {
            return;
        }

        log!(
            Trace,
            "[toplevel mapping] fetching window for toplevel at {:x}",
            handle.addr()
        );
        let Some(proxy) = self.manager.send_get_window_for_toplevel_wlr(&handle) else {
            return;
        };
        let mapping_handle = mapping_proto::CcHyperwmToplevelWindowMappingHandleV1::new(proxy);

        self.handles.push(mapping_handle.clone());

        let h = handle.clone();
        mapping_handle.set_window_address(move |r, address_hi, address| {
            let address = ((address_hi as u64) << 32) | address as u64;
            let pm = G_PORTAL_MANAGER.pin();
            let Some(this) = pm.helpers.toplevel_mapping.try_pin() else {
                return;
            };
            this.addresses.borrow_mut().insert(h.clone(), address);
            log!(
                Trace,
                "[toplevel mapping] mapped toplevel at {:x} to window {}",
                h.addr(),
                address
            );
            let me = r as *const _;
            this.handles.erase_if(|other| std::ptr::eq(&**other, me));
        });

        let h = handle;
        mapping_handle.set_failed(move |r| {
            log!(
                Trace,
                "[toplevel mapping] failed to map toplevel at {:x} to window",
                h.addr()
            );
            let pm = G_PORTAL_MANAGER.pin();
            let Some(this) = pm.helpers.toplevel_mapping.try_pin() else {
                return;
            };
            let me = r as *const _;
            this.handles.erase_if(|other| std::ptr::eq(&**other, me));
        });
    }

    /// The window id of a toplevel, fetched when it is not known.
    pub fn get_window_for_toplevel(
        &self,
        handle: &Sp<wlr_ftl::CcZwlrForeignToplevelHandleV1>,
    ) -> u64 {
        if let Some(address) = self.addresses.borrow().get(handle).copied() {
            return address;
        }

        if handle.valid() {
            log!(
                Trace,
                "[toplevel mapping] did not find window address for toplevel at {:x}",
                handle.addr()
            );
        }

        0
    }
}
