// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The selection is the selection's kind (`SelectionKind`); it is always the window manager's selection of that kind.

use hyperwm_utils::memory::Mut;
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_x11::x11rb::protocol::xproto;

use crate::log;
use crate::protocols::types::data_device::{DataSourceBase, DataSourceType, IDataSource};
use crate::xwayland::xwayland::{G_XWAYLAND, x_atom};
use crate::xwayland::xwm::{SelectionKind, XTransfer};

/// An X selection offered to Wayland clients.
pub struct XDataSource {
    base: DataSourceBase,
    selection: SelectionKind,
    /// The MIME types; this and `mime_atoms` share indices
    mime_types: Mut<Vec<String>>,
    mime_atoms: Mut<Vec<u32>>,
}

impl hyperwm_utils::memory::Object for XDataSource {}
hyperwm_utils::impl_castable!(XDataSource: dyn IDataSource);

impl XDataSource {
    /// Creates a new instance.
    pub fn new(sel: SelectionKind) -> XDataSource {
        let s = XDataSource {
            base: DataSourceBase::default(),
            selection: sel,
            mime_types: Mut::new(Vec::new()),
            mime_atoms: Mut::new(Vec::new()),
        };

        let wm = G_XWAYLAND.pin().wm.pin();
        let window = wm.selection(s.selection).window.get();
        let reply = wm.conn().get_property(
            true, // delete
            window,
            x_atom("_WL_SELECTION"),
            u32::from(xproto::AtomEnum::ANY),
            0,
            4096,
        );

        let Some(reply) = reply else {
            return s;
        };

        if reply.type_ != u32::from(xproto::AtomEnum::ATOM) {
            return s;
        }

        let value = hyperwm_x11::icccm::values32(&reply);
        for atom in value.iter().take(reply.value_len as usize).copied() {
            if atom == x_atom("UTF8_STRING") {
                s.mime_types.push("text/plain;charset=utf-8".to_string());
            } else if atom == x_atom("TEXT") {
                s.mime_types.push("text/plain".to_string());
            } else if atom != x_atom("TARGETS") && atom != x_atom("TIMESTAMP") {
                let type_ = wm.mime_from_atom(atom);

                if type_ == "INVALID" {
                    continue;
                }

                s.mime_types.push(type_);
            } else {
                continue;
            }

            s.mime_atoms.push(atom);
        }

        s
    }
}

impl IDataSource for XDataSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }

    /// `mimes()`.
    fn mimes(&self) -> Vec<String> {
        self.mime_types.get()
    }

    /// `send(mime, fd)`.
    fn send(&self, mime: &str, fd: FileDescriptor) {
        let mut mime_atom: u32 = 0;

        if mime == "text/plain" {
            mime_atom = x_atom("TEXT");
        } else if mime == "text/plain;charset=utf-8" {
            mime_atom = x_atom("UTF8_STRING");
        } else {
            let types = self.mime_types.get();
            for (i, t) in types.iter().enumerate() {
                if t == mime {
                    mime_atom = self.mime_atoms.at(i);
                    break;
                }
            }
        }

        if mime_atom == 0 {
            log!(Err, "[XDataSource] mime atom not found");
            return;
        }

        log!(
            Debug,
            "[XDataSource] send with mime {} to fd {}",
            mime,
            fd.get()
        );

        let wm = G_XWAYLAND.pin().wm.pin();
        let conn = wm.conn();
        let transfer = XTransfer::new(self.selection, wm.connection());
        transfer.incoming_window.set(conn.generate_id());
        let mask = xproto::EventMask::SUBSTRUCTURE_NOTIFY | xproto::EventMask::PROPERTY_CHANGE;
        let (root, root_visual) = wm.screen();
        conn.create_window(
            transfer.incoming_window.get(),
            root,
            0,
            0,
            10,
            10,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            root_visual,
            &xproto::CreateWindowAux::new().event_mask(mask),
        );

        let selection_atom = match self.selection {
            SelectionKind::Clipboard => x_atom("CLIPBOARD"),
            SelectionKind::Primary => x_atom("PRIMARY"),
            SelectionKind::Dnd => x_atom("XdndSelection"),
        };

        conn.convert_selection(
            transfer.incoming_window.get(),
            selection_atom,
            mime_atom,
            x_atom("_WL_SELECTION"),
            0, // XCB_TIME_CURRENT_TIME
        );

        conn.flush();

        // TODO: make `FileDescriptor::set_flags` take SETFL as well
        if fd.is_valid() {
            // SAFETY: the descriptor is open while `fd` owns it.
            let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
            let _ = rustix::fs::fcntl_setfl(
                borrowed,
                rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::NONBLOCK,
            );
        }
        *transfer.wl_fd.borrow_mut() = fd;
        wm.selection(self.selection).transfers.push(transfer);
    }

    /// `accepted(mime)`.
    fn accepted(&self, _mime: &str) {
        log!(Debug, "[XDataSource] accepted is a stub");
    }

    /// `cancelled()`.
    fn cancelled(&self) {
        log!(Debug, "[XDataSource] cancelled is a stub");
    }

    /// `error(code, msg)`.
    fn error(&self, code: u32, msg: &str) {
        log!(
            Debug,
            "[XDataSource] error is a stub: err {}: {}",
            code,
            msg
        );
    }

    /// `type()`.
    fn type_(&self) -> DataSourceType {
        DataSourceType::X11
    }
}
