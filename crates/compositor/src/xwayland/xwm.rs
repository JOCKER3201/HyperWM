// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The X connection is hyperwm-x11's `XcbConnection` (x11rb's RustConnection over the WM socket, which it owns), shared through an `Rc` with the transfers that destroy their windows; hyperwm-x11's `errors` names requests and errors.
// The three selections (clipboard, primary, DnD) are `Up<XSelection>` with their kind; a transfer's selection is the kind as well.
// The atoms are interned in one round of requests (hyperwm-x11's `atoms::intern_all`).
// Events come with their full 64-bit sequence number, so FocusIn compares sequences without the 16-bit wrap.
// A FocusIn from another client re-sends the focus of the focused window to X.
// `_NET_WM_STATE` read from a window sets the modal flag from the property and, before the window maps, the fullscreen flag from `_NET_WM_STATE_FULLSCREEN` (the initial state).
// The transient flag is whether WM_TRANSIENT_FOR names a window.
// XdndStatus and XdndFinished, which the X target sends to the compositor's DnD window, are handled although that window has no XSurface.
// A WL_SURFACE_ID message records the id so that a wl_surface created later still associates; an object that is not a wl_surface is ignored.
// Wayland to X transfers of 64 KiB or more use ICCCM's INCR protocol (a single property is limited by the server's maximum request length).
// The WM window's `_NET_WM_NAME` is "HyperWM".
// The cursor manager and the event loop are reached through their globals; the window manager's own methods reach the window manager as `self`.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::rc::Rc;

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{EventSource, FdMask};
use hyperwm_x11::XcbConnection;
use hyperwm_x11::icccm;
use hyperwm_x11::x11rb::connection::SequenceNumber;
use hyperwm_x11::x11rb::protocol::xfixes;
use hyperwm_x11::x11rb::protocol::xproto;
use hyperwm_x11::x11rb::protocol::{Event, composite};
use hyperwm_x11::x11rb::x11_utils::{ExtensionInformation, X11Error};

use crate::compositor::G_COMPOSITOR;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::window::window::Window;
use crate::desktop::view::window::window_backend::IWindowBackend;
use crate::desktop::view::window::x11_backend::X11Backend;
use crate::helpers::env::env;
use crate::helpers::string::string_utils::trunc_utf8_in_place;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::{PROTO_COMPOSITOR, WlSurfaceResource};
use crate::protocols::types::data_device::{DataSourceType, IDataOffer, IDataSource};
use crate::protocols::xwayland_shell::{PROTO_XWAYLAND_SHELL, XWaylandSurfaceResource};
use crate::xwayland::dnd::{X11DataDevice, X11DataOffer, XDND_VERSION};
use crate::xwayland::x_data_source::XDataSource;
use crate::xwayland::x_surface::XWaylandSurface;
use crate::xwayland::xwayland::{G_XWAYLAND, XWayland, set_x_atoms, x_atom, x_atom_name};

/// The X connection of the window manager (`CXCBConnection`'s place), over
/// the WM socketpair of `server`.
pub type XConnection = hyperwm_x11::x11rb::rust_connection::RustConnection;

pub const INCR_CHUNK_SIZE: usize = 64 * 1024;

const XCB_CURRENT_TIME: u32 = 0;
const XCB_NONE: u32 = 0;

/// Handles the x11 event event.
fn on_x11_event(fd: i32, mask: FdMask) -> i32 {
    let Some(xwayland) = G_XWAYLAND.try_pin() else {
        return 0;
    };
    let Some(wm) = xwayland.wm.try_pin() else {
        return 0;
    };
    wm.on_event(fd, mask)
}

/// Writes the data source.
fn write_data_source(kind: SelectionKind) -> impl Fn(i32, FdMask) -> i32 {
    move |_fd, _mask| {
        let Some(xwayland) = G_XWAYLAND.try_pin() else {
            return 0;
        };
        let Some(wm) = xwayland.wm.try_pin() else {
            return 0;
        };
        wm.selection(kind).on_write()
    }
}

/// Reads the data source.
fn read_data_source(kind: SelectionKind) -> impl Fn(i32, FdMask) -> i32 {
    move |fd, mask| {
        log!(Debug, "[xwm] read_data_source on fd {}", fd);

        let Some(xwayland) = G_XWAYLAND.try_pin() else {
            return 0;
        };
        let Some(wm) = xwayland.wm.try_pin() else {
            return 0;
        };
        wm.selection(kind).on_read(fd, mask)
    }
}

/// Which of the window manager's selections: the clipboard, the primary
/// selection or the DnD selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectionKind {
    Clipboard,
    Primary,
    Dnd,
}

/// `SXTransfer`.
pub struct XTransfer {
    /// `selection`.
    pub selection: SelectionKind,
    /// `out`.
    pub out: Mut<bool>,

    /// `incremental`.
    pub incremental: Mut<bool>,
    pub flush_on_delete: Mut<bool>,
    pub property_set: Mut<bool>,

    pub wl_fd: Mut<FileDescriptor>,
    pub event_source: Mut<Option<EventSource>>,

    /// `data`.
    pub data: Mut<Vec<u8>>,

    /// `request`.
    pub request: Mut<xproto::SelectionRequestEvent>,

    pub property_start: Mut<usize>,
    pub property_reply: Mut<Option<xproto::GetPropertyReply>>,
    pub incoming_window: Mut<u32>,

    /// An outgoing INCR transfer: the next byte to send, once the
    /// requestor deleted the previous chunk.
    pub incr_offset: Mut<Option<usize>>,

    /// The connection that destroys the incoming window.
    conn: Rc<XcbConnection>,
}

impl Object for XTransfer {
    /// `~SXTransfer()`.
    fn destructor(&self) {
        if let Some(source) = self.event_source.take() {
            source.remove();
        }
        if self.incoming_window.get() != 0 {
            self.conn.destroy_window(self.incoming_window.get());
        }
    }
}

impl XTransfer {
    /// `SXTransfer{selection}`.
    pub fn new(selection: SelectionKind, conn: Rc<XcbConnection>) -> Up<XTransfer> {
        make_unique(XTransfer {
            selection,
            out: Mut::new(true),
            incremental: Mut::new(false),
            flush_on_delete: Mut::new(false),
            property_set: Mut::new(false),
            wl_fd: Mut::new(FileDescriptor::new()),
            event_source: Mut::new(None),
            data: Mut::new(Vec::new()),
            request: Mut::new(xproto::SelectionRequestEvent::default()),
            property_start: Mut::new(0),
            property_reply: Mut::new(None),
            incoming_window: Mut::new(0),
            incr_offset: Mut::new(None),
            conn,
        })
    }

    /// Returns the incoming selection prop.
    pub fn get_incoming_selection_prop(&self, erase: bool) -> bool {
        let reply = self.conn.get_property(
            erase,
            self.incoming_window.get(),
            x_atom("_WL_SELECTION"),
            u32::from(xproto::AtomEnum::ANY),
            0,
            0x1fff_ffff,
        );

        self.property_start.set(0);
        let ok = reply.is_some();
        self.property_reply.set(reply);

        if !ok {
            log!(Err, "[SXTransfer] couldn't get a prop reply");
            return false;
        }

        true
    }
}

/// The listeners of an X selection.
#[derive(Default)]
struct XSelectionListeners {
    set_selection: ListenerHandle,
    keyboard_focus_change: ListenerHandle,
}

/// `SXSelection`.
pub struct XSelection {
    /// Which selection this is.
    pub kind: SelectionKind,
    /// `window`.
    pub window: Mut<u32>,
    /// `owner`.
    pub owner: Mut<u32>,
    /// `timestamp`.
    pub timestamp: Mut<u32>,
    pub data_source: Mut<Sp<XDataSource>>,
    pub notify_on_focus: Mut<bool>,

    /// `listeners`.
    listeners: Mut<XSelectionListeners>,

    /// `transfers`.
    pub transfers: Mut<Vec<Up<XTransfer>>>,
}

impl Object for XSelection {}

impl XSelection {
    fn new(kind: SelectionKind) -> XSelection {
        XSelection {
            kind,
            window: Mut::new(0),
            owner: Mut::new(0),
            timestamp: Mut::new(0),
            data_source: Mut::new(Sp::null()),
            notify_on_focus: Mut::new(false),
            listeners: Mut::new(XSelectionListeners::default()),
            transfers: Mut::new(Vec::new()),
        }
    }

    /// The first transfer matching `pred`, as a weak pointer to work on
    /// without holding the list's borrow.
    fn find_transfer(&self, pred: impl Fn(&XTransfer) -> bool) -> Option<Wp<XTransfer>> {
        self.transfers
            .with(|v| v.iter().find(|t| pred(t)).map(|t| t.downgrade()))
    }

    /// `transfers.erase(it)`.
    fn erase_transfer(&self, transfer: &Wp<XTransfer>) {
        self.transfers.erase_if(|t| t == transfer);
    }

    /// Handles the selection event.
    pub fn on_selection(&self) {
        let is_clipboard = self.kind == SelectionKind::Clipboard;
        let is_primary = self.kind == SelectionKind::Primary;

        let (current_sel, current_prim_sel) = {
            let seat = G_SEAT_MANAGER.pin();
            let sel = seat.selection.borrow();
            (
                sel.current_selection.lock(),
                sel.current_primary_selection.lock(),
            )
        };

        let is_x11_clipboard =
            is_clipboard && current_sel.valid() && current_sel.type_() == DataSourceType::X11;
        let is_x11_primary = is_primary
            && current_prim_sel.valid()
            && current_prim_sel.type_() == DataSourceType::X11;

        if is_x11_clipboard || is_x11_primary {
            return;
        }

        let wm = G_XWAYLAND.pin().wm.pin();
        let conn = wm.conn();

        if is_clipboard && current_sel.valid() {
            conn.set_selection_owner(
                wm.clipboard.window.get(),
                x_atom("CLIPBOARD"),
                XCB_CURRENT_TIME,
            );
            conn.flush();
            wm.clipboard.notify_on_focus.set(true);
        } else if is_primary && current_prim_sel.valid() {
            conn.set_selection_owner(
                wm.primary_selection.window.get(),
                x_atom("PRIMARY"),
                XCB_CURRENT_TIME,
            );
            conn.flush();
            wm.primary_selection.notify_on_focus.set(true);
        }
    }

    /// Handles the keyboard focus event.
    pub fn on_keyboard_focus(&self) {
        if !keyboard_focus_is_xwayland() {
            return;
        }

        let wm = G_XWAYLAND.pin().wm.pin();
        if self.kind == SelectionKind::Clipboard && wm.clipboard.notify_on_focus.get() {
            self.on_selection();
            wm.clipboard.notify_on_focus.set(false);
        } else if self.kind == SelectionKind::Primary && wm.primary_selection.notify_on_focus.get()
        {
            self.on_selection();
            wm.primary_selection.notify_on_focus.set(false);
        }
    }

    /// Handles the read event.
    pub fn on_read(&self, fd: i32, _mask: FdMask) -> i32 {
        let Some(transfer) = self.find_transfer(|t| t.wl_fd.borrow().get() == fd) else {
            log!(Err, "[xwm] No transfer found for fd {}", fd);
            return 0;
        };
        let t = transfer.pin();

        let mut chunk = vec![0u8; INCR_CHUNK_SIZE - 1];

        let bytes_read = {
            let wl_fd = t.wl_fd.borrow();
            // SAFETY: the descriptor is open while the transfer owns it.
            let borrowed = unsafe { BorrowedFd::borrow_raw(wl_fd.get()) };
            rustix::io::read(borrowed, &mut chunk)
        };

        let bytes_read = match bytes_read {
            Ok(n) => n,
            Err(e) if e == rustix::io::Errno::INTR || e == rustix::io::Errno::AGAIN => {
                return 1;
            }
            Err(_) => {
                log!(Err, "[xwm] read_data_source died");
                let request = t.request.get();
                G_XWAYLAND
                    .pin()
                    .wm
                    .pin()
                    .selection_send_notify(&request, false);
                drop(t);
                self.erase_transfer(&transfer);
                return 0;
            }
        };

        t.data.borrow_mut().extend_from_slice(&chunk[..bytes_read]);

        if bytes_read == 0 {
            if t.data.borrow().is_empty() {
                log!(Warn, "[xwm] Transfer ended with zero bytes - rejecting");
                let request = t.request.get();
                G_XWAYLAND
                    .pin()
                    .wm
                    .pin()
                    .selection_send_notify(&request, false);
                drop(t);
                self.erase_transfer(&transfer);
                return 0;
            }

            log!(
                Debug,
                "[xwm] Transfer complete, total size: {}",
                t.data.borrow().len()
            );

            let request = t.request.get();
            let wm = G_XWAYLAND.pin().wm.pin();
            let conn = wm.conn();

            if t.data.borrow().len() >= INCR_CHUNK_SIZE {
                // INCR (ICCCM 2.7.2): announce the size, then send the chunks as the requestor deletes them.
                let mask = if wm.window_for_xid(request.requestor).valid() {
                    xproto::EventMask::FOCUS_CHANGE | xproto::EventMask::PROPERTY_CHANGE
                } else {
                    xproto::EventMask::PROPERTY_CHANGE
                };
                conn.change_window_attributes(
                    request.requestor,
                    &xproto::ChangeWindowAttributesAux::new().event_mask(mask),
                );
                let size = t.data.borrow().len() as u32;
                conn.change_property32(
                    request.requestor,
                    request.property,
                    x_atom("INCR"),
                    &[size],
                );
                conn.flush();
                wm.selection_send_notify(&request, true);

                if let Some(source) = t.event_source.take() {
                    source.remove();
                }
                t.wl_fd.borrow_mut().reset();
                t.incr_offset.set(Some(0));
                return 0;
            }

            let data = t.data.get();
            conn.change_property8(request.requestor, request.property, request.target, &data);

            conn.flush();
            wm.selection_send_notify(&request, true);
            drop(t);
            self.erase_transfer(&transfer);
        } else {
            log!(
                Debug,
                "[xwm] Received {} bytes, awaiting more...",
                bytes_read
            );
        }

        1
    }

    /// The requestor deleted the property of an outgoing INCR
    /// transfer: the next chunk, or the zero-length property that ends it.
    fn on_incr_property_deleted(&self, transfer: &Wp<XTransfer>) {
        let t = transfer.pin();
        let Some(offset) = t.incr_offset.get() else {
            return;
        };
        let request = t.request.get();
        let wm = G_XWAYLAND.pin().wm.pin();
        let conn = wm.conn();

        let len = t.data.borrow().len();
        if offset < len {
            let end = (offset + INCR_CHUNK_SIZE).min(len);
            let chunk = t.data.borrow()[offset..end].to_vec();
            conn.change_property8(request.requestor, request.property, request.target, &chunk);
            conn.flush();
            t.incr_offset.set(Some(end));
            return;
        }

        conn.change_property8(request.requestor, request.property, request.target, &[]);
        conn.flush();
        drop(t);
        self.erase_transfer(transfer);
    }

    /// Sends the data.
    pub fn send_data(&self, e: &xproto::SelectionRequestEvent, mut mime: String) -> bool {
        let wm = G_XWAYLAND.pin().wm.pin();
        let selection: Sp<dyn IDataSource> = match self.kind {
            SelectionKind::Clipboard => G_SEAT_MANAGER
                .pin()
                .selection
                .borrow()
                .current_selection
                .lock(),
            SelectionKind::Primary => G_SEAT_MANAGER
                .pin()
                .selection
                .borrow()
                .current_primary_selection
                .lock(),
            SelectionKind::Dnd => match wm.dnd_data_offers.with(|v| v.first().cloned()) {
                Some(offer) => offer.get_source(),
                None => Sp::null(),
            },
        };

        if !selection.valid() {
            log!(Err, "[xwm] send_data: no selection source available");
            return false;
        }

        // Never reflect an imported X11 clipboard back into the same X server.
        if (self.kind == SelectionKind::Clipboard || self.kind == SelectionKind::Primary)
            && selection.type_() == DataSourceType::X11
        {
            return false;
        }

        let mimes = selection.mimes();

        if mimes.is_empty() {
            log!(Err, "[xwm] send_data: selection source has no mimes");
            return false;
        }

        if !mimes.contains(&mime) {
            // try to guess mime, don't just blindly send random-ass shit that the app will have no fucking
            // clue what to do with
            log!(
                Err,
                "[xwm] X client asked for MIME '{}' that this selection doesn't support, guessing.",
                mime
            );

            let mut needle = mime.clone();
            let mut selected_mime = mimes[0].clone();
            if let Some(slash) = mime.find('/') {
                needle = mime[..slash].to_string();
            }

            log!(Trace, "[xwm] X MIME needle '{}'", needle);

            if env::is_trace() {
                let mime_list = mimes
                    .iter()
                    .map(|m| format!("'{m}'"))
                    .collect::<Vec<_>>()
                    .join(", ");

                log!(Trace, "[xwm] X MIME supported: {}", mime_list);
            }

            let mut found = false;

            for m in &mimes {
                if m.starts_with(&needle) {
                    selected_mime = m.clone();
                    log!(Trace, "[xwm] X MIME needle found type '{}'", m);
                    found = true;
                    break;
                }
            }

            if !found {
                for m in &mimes {
                    if m.contains(&needle) {
                        selected_mime = m.clone();
                        log!(Trace, "[xwm] X MIME needle found type '{}'", m);
                        break;
                    }
                }
            }

            log!(
                Err,
                "[xwm] Guessed mime: '{}'. Hopefully we're right enough.",
                selected_mime
            );

            mime = selected_mime;
        }

        let transfer = XTransfer::new(self.kind, wm.connection());
        transfer.request.set(*e);

        let Ok((p0, p1)) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC) else {
            log!(Err, "[xwm] send_data: pipe() failed");
            return false;
        };

        let _ = rustix::fs::fcntl_setfl(&p0, rustix::fs::OFlags::NONBLOCK);
        // Do NOT set O_NONBLOCK on p[1] (wayland clients may block)

        log!(
            Debug,
            "[xwm] sending wayland selection to xwayland with mime {}, target {}, fds {} {}",
            mime,
            e.target,
            p0.as_raw_fd(),
            p1.as_raw_fd()
        );

        let source = G_COMPOSITOR.pin().event_loop().add_fd(
            std::os::fd::AsFd::as_fd(&p0),
            FdMask::READABLE,
            read_data_source(self.kind),
        );
        *transfer.wl_fd.borrow_mut() = FileDescriptor::from(p0);

        drop(wm);
        selection.send(&mime, FileDescriptor::from(p1));

        transfer.event_source.set(source.ok());

        self.transfers.push(transfer);
        true
    }

    /// Handles the write event.
    pub fn on_write(&self) -> i32 {
        let Some(transfer) = self.find_transfer(|t| t.property_reply.borrow().is_some()) else {
            log!(Err, "[xwm] No transfer with property data found");
            return 0;
        };
        let t = transfer.pin();

        let start = t.property_start.get();
        let result = {
            let reply = t.property_reply.borrow();
            let value = &reply.as_ref().expect("property reply").value;
            let remainder = value.len().saturating_sub(start);
            let wl_fd = t.wl_fd.borrow();
            // SAFETY: the descriptor is open while the transfer owns it.
            let borrowed = unsafe { BorrowedFd::borrow_raw(wl_fd.get()) };
            (
                rustix::io::write(borrowed, &value[start.min(value.len())..]),
                remainder,
            )
        };

        let (len, remainder) = match result {
            (Ok(len), remainder) => (len, remainder),
            (Err(rustix::io::Errno::AGAIN), _) => return 1,
            (Err(_), _) => {
                log!(Err, "[xwm] write died in transfer get");
                drop(t);
                self.erase_transfer(&transfer);
                return 0;
            }
        };

        if len < remainder {
            t.property_start.set(start + len);
            log!(Debug, "[xwm] wl client read partially: len {}", len);
        } else {
            log!(
                Debug,
                "[xwm] cb transfer to wl client complete, read {} bytes",
                len
            );
            if !t.incremental.get() {
                drop(t);
                self.erase_transfer(&transfer);
                return 0;
            } else {
                t.property_reply.set(None);
                t.property_start.set(0);
                if let Some(source) = t.event_source.take() {
                    source.remove();
                }
                // The chunk is written in full: deleting it asks the owner for the next one (see `handle_selection_property_notify`).
                t.conn
                    .delete_property(t.incoming_window.get(), x_atom("_WL_SELECTION"));
                t.conn.flush();
                return 0;
            }
        }

        1
    }

    /// Removes the transfer.
    pub fn remove_transfer(&self, window: u32) {
        self.transfers
            .erase_if(|t| t.incoming_window.get() == window);
    }

    /// Drops the outgoing INCR transfers to a requestor window that
    /// is gone; they would wait for its property deletions forever, holding
    /// the whole selection's data.
    fn remove_outgoing_transfers_to(&self, requestor: u32) {
        self.transfers
            .erase_if(|t| t.incr_offset.get().is_some() && t.request.get().requestor == requestor);
    }
}

/// Whether the seat's keyboard focus belongs to the Xwayland client.
fn keyboard_focus_is_xwayland() -> bool {
    let focus = G_SEAT_MANAGER
        .pin()
        .state
        .borrow()
        .keyboard_focus_resource
        .lock();
    if !focus.valid() {
        return false;
    }
    let Some(xwayland) = G_XWAYLAND.try_pin() else {
        return false;
    };
    let server = xwayland.server.get();
    if !server.valid() {
        return false;
    }
    let client = server.xwayland_client.get();
    client.is_some() && focus.client() == client
}

/// Lookups the parent exists.
fn lookup_parent_exists(
    mut xsurf: Sp<XWaylandSurface>,
    prospective_child: &Sp<XWaylandSurface>,
) -> bool {
    let mut visited: Vec<Sp<XWaylandSurface>> = Vec::new();

    while xsurf.parent.valid() {
        if xsurf.parent.get() == *prospective_child {
            return true;
        }
        visited.push(xsurf.clone());

        xsurf = xsurf.parent.get().lock();

        if visited.contains(&xsurf) {
            return false;
        }
    }

    false
}

/// The listeners of the X window manager.
#[derive(Default)]
struct XwmListeners {
    new_wl_surface: ListenerHandle,
    new_x_shell_surface: ListenerHandle,
}

/// The X window manager: it manages the X11 windows of Xwayland and bridges selections and drag and drop.
pub struct Xwm {
    connection: Rc<XcbConnection>,
    /// The screen (its root and root visual).
    screen: Mut<Option<(u32, u32)>>,

    wm_window: Mut<u32>,

    event_source: Mut<Option<EventSource>>,

    xfixes: Mut<Option<ExtensionInformation>>,
    pub(crate) xres: Mut<Option<ExtensionInformation>>,
    xfixes_major: Mut<u32>,

    visual_id: Mut<u32>,
    colormap: Mut<u32>,
    cursor_xid: Mut<u32>,

    render_format_id: Mut<u32>,

    shell_resources: Mut<Vec<Wp<XWaylandSurfaceResource>>>,
    pub(crate) surfaces: Mut<Vec<Sp<XWaylandSurface>>>,
    /// Ordered by map time
    pub(crate) mapped_surfaces: Mut<Vec<Wp<XWaylandSurface>>>,
    /// Ordered by stacking
    pub(crate) mapped_surfaces_stacking: Mut<Vec<Wp<XWaylandSurface>>>,

    focused_surface: Mut<Wp<XWaylandSurface>>,
    last_focus_seq: Mut<u64>,

    pub(crate) clipboard: Up<XSelection>,
    pub(crate) primary_selection: Up<XSelection>,
    pub(crate) dnd_selection: Up<XSelection>,
    dnd_data_device: Sp<X11DataDevice>,
    pub(crate) dnd_data_offers: Mut<Vec<Sp<X11DataOffer>>>,

    listeners: Mut<XwmListeners>,

    /// `on_event` is running.
    processing_events: Mut<bool>,
    /// A look at the connection's event queue is scheduled.
    drain_scheduled: Mut<bool>,
}

impl Object for Xwm {
    /// `~CXWM()`.
    fn destructor(&self) {
        if let Some(source) = self.event_source.take() {
            source.remove();
        }

        for sr in self.surfaces.snapshot() {
            sr.events.destroy.emit(());
        }
    }
}

impl Xwm {
    /// Creates a new instance.
    pub fn create() -> Up<Xwm> {
        make_unique_cyclic(Xwm::new)
    }

    /// Creates a new instance.
    fn new(this: &Wp<Xwm>) -> Xwm {
        let fd = G_XWAYLAND
            .try_pin()
            .and_then(|x| x.server.get().try_deref().and_then(|s| s.take_xwm_fd()));
        let connection = Rc::new(match fd {
            Some(fd) => XcbConnection::connect_to_fd(fd),
            None => XcbConnection::failed(),
        });

        let s = Xwm {
            connection,
            screen: Mut::new(None),
            wm_window: Mut::new(0),
            event_source: Mut::new(None),
            xfixes: Mut::new(None),
            xres: Mut::new(None),
            xfixes_major: Mut::new(0),
            visual_id: Mut::new(0),
            colormap: Mut::new(0),
            cursor_xid: Mut::new(0),
            render_format_id: Mut::new(0),
            shell_resources: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
            mapped_surfaces: Mut::new(Vec::new()),
            mapped_surfaces_stacking: Mut::new(Vec::new()),
            focused_surface: Mut::new(Wp::default()),
            last_focus_seq: Mut::new(0),
            clipboard: make_unique(XSelection::new(SelectionKind::Clipboard)),
            primary_selection: make_unique(XSelection::new(SelectionKind::Primary)),
            dnd_selection: make_unique(XSelection::new(SelectionKind::Dnd)),
            dnd_data_device: make_shared(X11DataDevice::default()),
            dnd_data_offers: Mut::new(Vec::new()),
            listeners: Mut::new(XwmListeners::default()),
            processing_events: Mut::new(false),
            drain_scheduled: Mut::new(false),
        };

        if s.connection.has_error() {
            log!(
                Err,
                "[xwm] Couldn't start, error {}",
                s.connection.has_error()
            );
            return s;
        }

        s.dnd_data_device.self_.set(s.dnd_data_device.downgrade());

        s.screen.set(
            s.connection
                .first_screen()
                .map(|screen| (screen.root, screen.root_visual)),
        );

        if let Some(fd) = s.connection.fd() {
            let source = G_COMPOSITOR
                .pin()
                .event_loop()
                .add_fd(fd, FdMask::READABLE, on_x11_event);
            s.event_source.set(source.ok());
        }

        s.gather_resources();
        s.get_visual();
        s.get_render_format();

        let (root, _) = s.screen();
        let values = xproto::ChangeWindowAttributesAux::new().event_mask(
            xproto::EventMask::SUBSTRUCTURE_NOTIFY
                | xproto::EventMask::SUBSTRUCTURE_REDIRECT
                | xproto::EventMask::PROPERTY_CHANGE,
        );
        s.conn().change_window_attributes(root, &values);

        s.conn()
            .composite_redirect_subwindows(root, composite::Redirect::MANUAL);

        let supported = [
            x_atom("_NET_WM_STATE"),
            x_atom("_NET_ACTIVE_WINDOW"),
            x_atom("_NET_WM_MOVERESIZE"),
            x_atom("_NET_WM_STATE_FOCUSED"),
            x_atom("_NET_WM_STATE_MODAL"),
            x_atom("_NET_WM_STATE_FULLSCREEN"),
            x_atom("_NET_WM_STATE_MAXIMIZED_VERT"),
            x_atom("_NET_WM_STATE_MAXIMIZED_HORZ"),
            x_atom("_NET_WM_STATE_HIDDEN"),
            x_atom("_NET_CLIENT_LIST"),
            x_atom("_NET_CLIENT_LIST_STACKING"),
            x_atom("_NET_WORKAREA"),
            x_atom("_NET_WM_STATE_DEMANDS_ATTENTION"),
        ];
        s.conn().change_property32(
            root,
            x_atom("_NET_SUPPORTED"),
            u32::from(xproto::AtomEnum::ATOM),
            &supported,
        );

        s.set_active_window(XCB_NONE);
        s.init_selection(this);

        let t = this.clone();
        let new_wl_surface = PROTO_COMPOSITOR
            .pin()
            .events
            .new_surface
            .listen(move |surface| {
                if let Some(this) = t.try_pin() {
                    this.on_new_surface(surface.clone());
                }
            });
        let t = this.clone();
        let new_x_shell_surface =
            PROTO_XWAYLAND_SHELL
                .pin()
                .events
                .new_surface
                .listen(move |surface| {
                    if let Some(this) = t.try_pin() {
                        this.on_new_resource(surface.clone());
                    }
                });
        {
            let mut l = s.listeners.borrow_mut();
            l.new_wl_surface = new_wl_surface;
            l.new_x_shell_surface = new_x_shell_surface;
        }

        s.create_wm_window();

        s.conn().flush();

        // Events the connection queued while it waited for a reply outside `on_event` no longer make the socket readable; after such a wait the queue is drained from an idle callback.
        let t = this.clone();
        s.conn().set_reply_hook(move || {
            if let Some(this) = t.try_pin() {
                this.schedule_drain();
            }
        });
        s.schedule_drain();

        s
    }

    /// Drains the connection's event queue from an idle callback,
    /// unless `on_event` is already running or a drain is scheduled.
    fn schedule_drain(&self) {
        if self.processing_events.get() || self.drain_scheduled.get() {
            return;
        }
        let Some(event_loop_manager) = G_EVENT_LOOP_MANAGER.try_pin() else {
            return;
        };
        self.drain_scheduled.set(true);
        event_loop_manager.do_later(|| {
            let Some(xwayland) = G_XWAYLAND.try_pin() else {
                return;
            };
            let Some(wm) = xwayland.wm.try_pin() else {
                return;
            };
            wm.drain_scheduled.set(false);
            wm.on_event(wm.conn().raw_fd(), FdMask::READABLE);
        });
    }

    pub fn conn(&self) -> &XcbConnection {
        &self.connection
    }

    /// The shared connection (for transfers).
    pub(crate) fn connection(&self) -> Rc<XcbConnection> {
        self.connection.clone()
    }

    /// The screen's root window and root visual (0 without a screen).
    pub fn screen(&self) -> (u32, u32) {
        self.screen.get().unwrap_or((0, 0))
    }

    /// The selection of `kind`.
    pub(crate) fn selection(&self, kind: SelectionKind) -> &XSelection {
        match kind {
            SelectionKind::Clipboard => &self.clipboard,
            SelectionKind::Primary => &self.primary_selection,
            SelectionKind::Dnd => &self.dnd_selection,
        }
    }

    /// The window manager's own window.
    pub fn wm_window(&self) -> u32 {
        self.wm_window.get()
    }

    /// The selection windows (clipboard, primary, DnD).
    pub fn selection_windows(&self) -> (u32, u32, u32) {
        (
            self.clipboard.window.get(),
            self.primary_selection.window.get(),
            self.dnd_selection.window.get(),
        )
    }

    /// The number of selection transfers in progress (clipboard,
    /// primary, DnD), for the tests.
    pub fn transfer_count(&self) -> usize {
        self.clipboard.transfers.len()
            + self.primary_selection.transfers.len()
            + self.dnd_selection.transfers.len()
    }

    /// The surfaces.
    pub fn surfaces(&self) -> Vec<Sp<XWaylandSurface>> {
        self.surfaces.snapshot()
    }

    /// The focused surface.
    pub fn focused_surface(&self) -> Sp<XWaylandSurface> {
        self.focused_surface.get().lock()
    }

    /// The render format of the cursor.
    pub fn render_format(&self) -> u32 {
        self.render_format_id.get()
    }

    pub fn window_for_xid(&self, wid: u32) -> Sp<XWaylandSurface> {
        for s in self.surfaces.snapshot() {
            if s.x_id == wid {
                return s;
            }
        }

        Sp::null()
    }

    /// Handles the create.
    fn handle_create(&self, e: &xproto::CreateNotifyEvent) {
        if self.is_wm_window(e.window) {
            return;
        }

        let xsurf = make_shared_cyclic(|this| {
            XWaylandSurface::new(
                this,
                e.window,
                CBox::new(
                    f64::from(e.x),
                    f64::from(e.y),
                    f64::from(e.width),
                    f64::from(e.height),
                ),
                e.override_redirect,
            )
        });
        self.surfaces.push(xsurf.clone());
        xsurf.self_.set(xsurf.downgrade());
        log!(
            Debug,
            "[xwm] New XSurface at {:x} with xid of {}",
            xsurf.addr(),
            e.window
        );

        let backend = make_unique_cyclic(|this| X11Backend::new(this, xsurf.clone()));
        let window = Window::create(upcast!(backend, dyn IWindowBackend));
        log!(
            Debug,
            "[xwm] New XWayland window at {:x} for surf {:x}",
            window.addr(),
            xsurf.addr()
        );
    }

    /// Handles the destroy.
    fn handle_destroy(&self, e: &xproto::DestroyNotifyEvent) {
        self.remove_transfers_for_window(e.window);
        // The outgoing INCR transfers (see `XSelection::on_read`) end with their requestor window.
        for sel in [
            &*self.clipboard,
            &*self.primary_selection,
            &*self.dnd_selection,
        ] {
            sel.remove_outgoing_transfers_to(e.window);
        }

        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            return;
        }

        xsurf.events.destroy.emit(());
        self.surfaces.erase_if(|other| *other == xsurf);
    }

    /// Handles the configure request.
    fn handle_configure_request(&self, e: &xproto::ConfigureRequestEvent) {
        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            return;
        }

        let mask = u16::from(e.value_mask);
        let geometry_mask = u16::from(
            xproto::ConfigWindow::X
                | xproto::ConfigWindow::Y
                | xproto::ConfigWindow::WIDTH
                | xproto::ConfigWindow::HEIGHT,
        );
        if mask & geometry_mask == 0 {
            return;
        }

        let g = xsurf.geometry.get();
        let has = |bit: xproto::ConfigWindow| mask & u16::from(bit) != 0;
        xsurf.events.configure_request.emit(CBox::new(
            if has(xproto::ConfigWindow::X) {
                f64::from(e.x)
            } else {
                g.x
            },
            if has(xproto::ConfigWindow::Y) {
                f64::from(e.y)
            } else {
                g.y
            },
            if has(xproto::ConfigWindow::WIDTH) {
                f64::from(e.width)
            } else {
                g.w
            },
            if has(xproto::ConfigWindow::HEIGHT) {
                f64::from(e.height)
            } else {
                g.h
            },
        ));
    }

    /// Handles the configure notify.
    fn handle_configure_notify(&self, e: &xproto::ConfigureNotifyEvent) {
        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            return;
        }

        let new = CBox::new(
            f64::from(e.x),
            f64::from(e.y),
            f64::from(e.width),
            f64::from(e.height),
        );
        if xsurf.geometry.get() == new {
            return;
        }

        xsurf.geometry.set(new);
        self.update_override_redirect(&xsurf, e.override_redirect);
        xsurf.events.set_geometry.emit(());
    }

    /// Handles the map request.
    fn handle_map_request(&self, e: &xproto::MapRequestEvent) {
        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            return;
        }

        self.conn().map_window(e.window);

        xsurf.restack_to_top();

        let size = xsurf.geometry.get().size();
        let hints = xsurf.size_hints.get();
        let small = size.lt(&Vector2D::new(2.0, 2.0))
            || hints.is_some_and(|h| {
                size.lt(&Vector2D::new(
                    f64::from(h.min_width),
                    f64::from(h.min_height),
                ))
            });
        let has_hints = hints.is_some_and(|h| {
            Vector2D::new(f64::from(h.base_width), f64::from(h.base_height))
                .gt(&Vector2D::new(5.0, 5.0))
        });
        let desired_size = match hints {
            Some(h) if has_hints => {
                Vector2D::new(f64::from(h.base_width), f64::from(h.base_height))
            }
            _ => Vector2D::new(800.0, 800.0),
        };

        // if it's too small, configure it.
        if small && !xsurf.override_redirect.get() {
            // default to 800 x 800
            let pos = xsurf.geometry.get().pos();
            xsurf.configure(&CBox::new(pos.x, pos.y, desired_size.x, desired_size.y));
        }

        let g = xsurf.geometry.get();
        log!(
            Debug,
            "[xwm] Mapping window {} in X (geometry {}x{} at {}x{}))",
            e.window,
            g.w,
            g.h,
            g.x,
            g.y
        );

        // read data again. Some apps for some reason fail to send WINDOW_TYPE
        // this shouldn't happen but does, I prolly fucked up somewhere, this is a band-aid
        self.read_window_data(&xsurf);

        xsurf.consider_map();
    }

    /// Handles the map notify.
    fn handle_map_notify(&self, e: &xproto::MapNotifyEvent) {
        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            return;
        }

        self.update_override_redirect(&xsurf, e.override_redirect);

        if xsurf.override_redirect.get() {
            return;
        }

        xsurf.set_withdrawn(false);
        self.send_state(xsurf.clone());
        self.conn().flush();

        xsurf.consider_map();
    }

    /// Handles the unmap notify.
    fn handle_unmap_notify(&self, e: &xproto::UnmapNotifyEvent) {
        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            return;
        }

        xsurf.unmap();
        self.dissociate(&xsurf);

        if xsurf.override_redirect.get() {
            return;
        }

        xsurf.set_withdrawn(true);
        self.send_state(xsurf.clone());
        self.conn().flush();
    }

    /// Returns the atom name.
    pub fn get_atom_name(&self, atom: u32) -> String {
        if let Some(name) = x_atom_name(atom) {
            return name;
        }

        // Get the name of the atom
        self.conn()
            .get_atom_name(atom)
            .unwrap_or_else(|| "Unknown".to_string())
    }

    /// Reads the prop.
    pub(crate) fn read_prop(
        &self,
        xsurf: &Sp<XWaylandSurface>,
        atom: u32,
        reply: &xproto::GetPropertyReply,
    ) {
        let mut prop_name = String::new();
        if env::is_trace() {
            prop_name = self.get_atom_name(atom);
        }

        let value = &reply.value;
        let value_len = value.len();

        let handle_wm_class = || {
            let mut appid = String::from_utf8_lossy(value).into_owned();
            if appid.bytes().filter(|b| *b == 0).count() == 2 {
                let first = appid.find('\0').expect("a NUL");
                appid = appid[first + 1..].to_string();
            }

            if !appid.is_empty() {
                appid.pop();
            }
            trunc_utf8_in_place(&mut appid, 512);
            xsurf.state.borrow_mut().appid = appid;
            xsurf.events.metadata_changed.emit(());
        };

        let handle_wm_name = || {
            let is_net = atom == x_atom("_NET_WM_NAME");
            let cached_name = if is_net {
                &xsurf.net_wm_name
            } else {
                &xsurf.wm_name
            };

            if reply.type_ == XCB_NONE {
                cached_name.set(None);
            } else if reply.type_ == x_atom("UTF8_STRING")
                || reply.type_ == x_atom("TEXT")
                || reply.type_ == u32::from(xproto::AtomEnum::STRING)
            {
                let mut name = String::from_utf8_lossy(value).into_owned();
                trunc_utf8_in_place(&mut name, 512);
                cached_name.set(Some(name));
            } else {
                return;
            }

            let title = xsurf
                .net_wm_name
                .get()
                .unwrap_or_else(|| xsurf.wm_name.get().unwrap_or_default());
            xsurf.state.borrow_mut().title = title;
            xsurf.events.metadata_changed.emit(());
        };

        let handle_window_type = || {
            let atoms = icccm::values32(reply);
            xsurf
                .atoms
                .set(atoms.into_iter().take(reply.value_len as usize).collect());
        };

        let handle_wm_state = || {
            let atoms = icccm::values32(reply);
            let atoms: Vec<u32> = atoms.into_iter().take(reply.value_len as usize).collect();
            // The modal state follows the property.
            xsurf
                .modal
                .set(atoms.contains(&x_atom("_NET_WM_STATE_MODAL")));
            // The state a client sets before it maps is its initial fullscreen state.
            if !xsurf.mapped.get() {
                xsurf
                    .fullscreen
                    .set(atoms.contains(&x_atom("_NET_WM_STATE_FULLSCREEN")));
            }
        };

        let handle_wm_hints = || {
            if reply.type_ == XCB_NONE || reply.value_len == 0 {
                xsurf.hints.set(None);
                return;
            }

            // Xorg's WM_HINTS can be longer than ICCCM's nine fields; such a
            // value is ignored.
            if reply.value_len > icccm::NUM_WM_HINTS_ELEMENTS {
                return;
            }

            let Some(mut hints) = icccm::wm_hints_from_reply(reply) else {
                return;
            };

            if hints.flags & icccm::wm_hint::INPUT == 0 {
                hints.input = 1;
            }
            xsurf.hints.set(Some(hints));
        };

        let handle_wm_role = || {
            if value_len == 0 {
                xsurf.role.set(String::new());
            } else {
                let role = String::from_utf8_lossy(value).into_owned();
                let end = role.find('\0').unwrap_or(role.len());
                xsurf.role.set(role[..end].to_string());
            }
        };

        let handle_transient_for = || {
            if reply.type_ != u32::from(xproto::AtomEnum::WINDOW) {
                return;
            }
            let xid = icccm::values32(reply).first().copied();
            // Whether a window is named.
            xsurf.transient.set(xid.is_some_and(|x| x != XCB_NONE));
            let Some(xid) = xid else {
                return;
            };

            let newxsurf = self.window_for_xid(xid);
            if newxsurf.valid() && !lookup_parent_exists(xsurf.clone(), &newxsurf) {
                xsurf.parent.set(newxsurf.downgrade());
                newxsurf.children.push(xsurf.downgrade());
            } else {
                log!(
                    Debug,
                    "[xwm] Denying transient because it would create a loop"
                );
            }
        };

        let handle_size_hints = || {
            if reply.type_ == XCB_NONE || reply.value_len == 0 {
                xsurf.size_hints.set(None);
                return;
            }

            if reply.type_ != x_atom("WM_SIZE_HINTS") {
                return;
            }

            let Some(mut size_hints) = icccm::wm_size_hints_from_reply(reply) else {
                return;
            };

            let flags = size_hints.flags;
            let hasmin = flags & icccm::size_hint::P_MIN_SIZE != 0;
            let hasbase = flags & icccm::size_hint::BASE_SIZE != 0;

            if !hasmin && !hasbase {
                size_hints.min_width = -1;
                size_hints.min_height = -1;
                size_hints.base_width = -1;
                size_hints.base_height = -1;
            } else if !hasbase {
                size_hints.base_width = size_hints.min_width;
                size_hints.base_height = size_hints.min_height;
            } else if !hasmin {
                size_hints.min_width = size_hints.base_width;
                size_hints.min_height = size_hints.base_height;
            }

            if flags & icccm::size_hint::P_MAX_SIZE == 0 {
                size_hints.max_width = -1;
                size_hints.max_height = -1;
            }

            xsurf.size_hints.set(Some(size_hints));
        };

        let handle_wm_protocols = || {
            if reply.type_ != u32::from(xproto::AtomEnum::ATOM) {
                return;
            }
            let atoms = icccm::values32(reply);
            xsurf
                .protocols
                .set(atoms.into_iter().take(reply.value_len as usize).collect());
        };

        if atom == u32::from(xproto::AtomEnum::WM_CLASS) {
            handle_wm_class();
        } else if atom == u32::from(xproto::AtomEnum::WM_NAME) || atom == x_atom("_NET_WM_NAME") {
            handle_wm_name();
        } else if atom == x_atom("_NET_WM_WINDOW_TYPE") {
            handle_window_type();
        } else if atom == x_atom("_NET_WM_STATE") {
            handle_wm_state();
        } else if atom == x_atom("WM_HINTS") {
            handle_wm_hints();
        } else if atom == x_atom("WM_WINDOW_ROLE") {
            handle_wm_role();
        } else if atom == u32::from(xproto::AtomEnum::WM_TRANSIENT_FOR) {
            handle_transient_for();
        } else if atom == x_atom("WM_NORMAL_HINTS") {
            handle_size_hints();
        } else if atom == x_atom("WM_PROTOCOLS") {
            handle_wm_protocols();
        } else {
            log!(Trace, "[xwm] Unhandled prop {} -> {}", atom, prop_name);
            return;
        }

        log!(Trace, "[xwm] Handled prop {} -> {}", atom, prop_name);
    }

    /// Handles the property notify.
    fn handle_property_notify(&self, e: &xproto::PropertyNotifyEvent) {
        let xsurf = self.window_for_xid(e.window);

        if !xsurf.valid() {
            self.remove_transfers_for_window(e.window);
            return;
        }

        let reply = self.conn().get_property(
            false,
            xsurf.x_id,
            e.atom,
            u32::from(xproto::AtomEnum::ANY),
            0,
            2048,
        );

        let Some(reply) = reply else {
            log!(
                Err,
                "[xwm] Failed to read property notify cookie for window {}",
                e.window
            );
            self.remove_transfers_for_window(e.window);
            return;
        };

        self.read_prop(&xsurf, e.atom, &reply);
    }

    /// Handles the client message.
    fn handle_client_message(&self, e: &xproto::ClientMessageEvent) {
        let xsurf = self.window_for_xid(e.window);

        let is_dnd_reply = e.type_ == x_atom("XdndStatus") || e.type_ == x_atom("XdndFinished");
        // The DnD window's XdndStatus/XdndFinished go on without an XSurface.
        if !xsurf.valid() && !(is_dnd_reply && e.window == self.dnd_selection.window.get()) {
            return;
        }

        let prop_name = self.get_atom_name(e.type_);
        let data32 = e.data.as_data32();

        if e.type_ == x_atom("WM_PROTOCOLS") {
            if data32[1] == xsurf.last_ping_seq.get() && data32[0] == x_atom("_NET_WM_PING") {
                xsurf.events.pong.emit(());
                return;
            }
        } else if e.type_ == x_atom("WL_SURFACE_ID") {
            if xsurf.surface.valid() {
                log!(Warn, "[xwm] Re-assignment of WL_SURFACE_ID");
                self.dissociate(&xsurf);
            }

            let id = data32[0];
            // Kept for a wl_surface created later (`on_new_surface`).
            xsurf.wl_id.set(u64::from(id));
            let client = G_XWAYLAND.try_pin().and_then(|x| {
                x.server
                    .get()
                    .try_deref()
                    .and_then(|s| s.xwayland_client.get())
            });
            let resource = client.and_then(|c| c.get_object(id));
            if let Some(resource) = resource
                && resource.interface().name == "wl_surface"
            {
                let surf = WlSurfaceResource::from_resource(&resource);
                self.associate(&xsurf, surf);
            }
        } else if e.type_ == x_atom("WL_SURFACE_SERIAL") {
            if xsurf.wl_serial.get() != 0 {
                log!(Warn, "[xwm] Re-assignment of WL_SURFACE_SERIAL");
                self.dissociate(&xsurf);
            }

            let serial_low = data32[0];
            let serial_high = data32[1];
            xsurf
                .wl_serial
                .set((u64::from(serial_high) << 32) | u64::from(serial_low));

            log!(
                Debug,
                "[xwm] surface {:x} requests serial {:x}",
                xsurf.addr(),
                xsurf.wl_serial.get()
            );

            for res in self.shell_resources.snapshot() {
                let Some(res) = res.try_pin() else {
                    continue;
                };

                if res.serial.get() != xsurf.wl_serial.get() || xsurf.wl_serial.get() == 0 {
                    continue;
                }

                self.associate(&xsurf, res.surface.get().lock());
                break;
            }
        } else if e.type_ == x_atom("_NET_WM_STATE") {
            if e.format == 32 {
                let action = data32[0];
                let mut demands_attention = false;
                for i in 0..2 {
                    let prop = data32[1 + i];

                    let update_state = |action: u32, current: bool| -> bool {
                        match action {
                            0 => false,    /* remove */
                            1 => true,     /* add */
                            2 => !current, /* toggle */
                            _ => false,
                        }
                    };

                    if prop == x_atom("_NET_WM_STATE_FULLSCREEN") {
                        xsurf.state.borrow_mut().requests_fullscreen =
                            Some(update_state(action, xsurf.fullscreen.get()));
                    }
                    if prop == x_atom("_NET_WM_STATE_HIDDEN") {
                        xsurf.state.borrow_mut().requests_minimize =
                            Some(update_state(action, xsurf.minimized.get()));
                    }
                    if prop == x_atom("_NET_WM_STATE_MAXIMIZED_VERT")
                        || prop == x_atom("_NET_WM_STATE_MAXIMIZED_HORZ")
                    {
                        xsurf.state.borrow_mut().requests_maximize =
                            Some(update_state(action, xsurf.maximized.get()));
                    }
                    if prop == x_atom("_NET_WM_STATE_DEMANDS_ATTENTION")
                        && update_state(action, false)
                    {
                        demands_attention = true;
                    }
                }

                if demands_attention {
                    xsurf.events.activate.emit(());
                }

                xsurf.events.state_changed.emit(());
            }
        } else if e.type_ == x_atom("WM_CHANGE_STATE") {
            let state = data32[0];
            if state == icccm::wm_state::ICONIC || state == icccm::wm_state::WITHDRAWN {
                xsurf.state.borrow_mut().requests_minimize = Some(true);
            } else if state == icccm::wm_state::NORMAL {
                xsurf.state.borrow_mut().requests_minimize = Some(false);
            }
            xsurf.events.state_changed.emit(());
        } else if e.type_ == x_atom("_NET_ACTIVE_WINDOW") {
            xsurf.events.activate.emit(());
        } else if e.type_ == x_atom("XdndStatus") {
            let first = self.dnd_data_offers.with(|v| v.first().cloned());
            let Some(offer) = first.filter(|o| o.get_source().valid()) else {
                log!(Trace, "[xwm] Rejecting XdndStatus message: nothing to get");
                return;
            };

            let accepted = data32[1] & 1 != 0;

            if accepted {
                offer.get_source().accepted("");
            }

            log!(Debug, "[xwm] XdndStatus: accepted: {}", accepted);
        } else if e.type_ == x_atom("XdndFinished") {
            let first = self.dnd_data_offers.with(|v| v.first().cloned());
            let Some(offer) = first.filter(|o| o.get_source().valid()) else {
                log!(
                    Trace,
                    "[xwm] Rejecting XdndFinished message: nothing to get"
                );
                return;
            };

            offer.get_source().send_dnd_finished();

            log!(Debug, "[xwm] XdndFinished");
        } else {
            log!(
                Trace,
                "[xwm] Unhandled message prop {} -> {}",
                e.type_,
                prop_name
            );
            return;
        }

        log!(
            Trace,
            "[xwm] Handled message prop {} -> {}",
            e.type_,
            prop_name
        );
    }

    /// Handles the focus in.
    fn handle_focus_in(&self, e: &xproto::FocusInEvent, sequence: SequenceNumber) {
        if e.mode == xproto::NotifyMode::GRAB
            || e.mode == xproto::NotifyMode::UNGRAB
            || e.detail == xproto::NotifyDetail::POINTER
        {
            return;
        }

        let xsurf = self.window_for_xid(e.event);

        if !xsurf.valid() {
            return;
        }

        let focused = self.focused_surface.get().lock();
        if focused.valid()
            && focused.pid.get() == xsurf.pid.get()
            && sequence.wrapping_sub(self.last_focus_seq.get()) <= 255
        {
            self.focus_window(xsurf);
        } else {
            // Re-send the focused window's focus.
            self.send_focus_window(focused);
        }
    }

    /// Handles the focus out.
    fn handle_focus_out(&self, e: &xproto::FocusOutEvent) {
        log!(
            Trace,
            "[xwm] focusOut mode={}, detail={}, event={}",
            u8::from(e.mode),
            u8::from(e.detail),
            e.event
        );

        let xsurf = self.window_for_xid(e.event);

        if !xsurf.valid() {
            return;
        }

        log!(
            Trace,
            "[xwm] focusOut for {} {} {} surface {}",
            if xsurf.mapped.get() {
                "mapped"
            } else {
                "unmapped"
            },
            if xsurf.fullscreen.get() {
                "fullscreen"
            } else {
                "windowed"
            },
            if self.focused_surface.get() == xsurf {
                "focused"
            } else {
                "unfocused"
            },
            xsurf.state.borrow().title
        );

        // do something?
    }

    /// Sends the wm message.
    pub(crate) fn send_wm_message(
        &self,
        surf: &Sp<XWaylandSurface>,
        data: [u32; 5],
        mask: xproto::EventMask,
    ) {
        let event = xproto::ClientMessageEvent::new(32, surf.x_id, x_atom("WM_PROTOCOLS"), data);

        self.conn()
            .send_event(false, surf.x_id, mask, (&event).into());
        self.conn().flush();
    }

    /// Focuses the window.
    fn focus_window(&self, surf: Sp<XWaylandSurface>) {
        if self.focused_surface.get() == surf {
            return;
        }

        self.focused_surface.set(surf.downgrade());

        // send state to all toplevel surfaces, sometimes we might lose some
        // that could still stick with the focused atom
        for s in self.mapped_surfaces.snapshot() {
            let Some(s) = s.try_pin() else {
                continue;
            };
            if s.override_redirect.get() {
                continue;
            }

            self.send_state(s.self_.lock());
        }

        self.send_focus_window(surf);
    }

    /// The X side of focusing a window: SetInputFocus and WM_TAKE_FOCUS.
    fn send_focus_window(&self, surf: Sp<XWaylandSurface>) {
        if !surf.valid() {
            self.conn().set_input_focus_checked(
                xproto::InputFocus::POINTER_ROOT,
                XCB_NONE,
                XCB_CURRENT_TIME,
            );
            return;
        }

        if surf.override_redirect.get() {
            return;
        }

        let msg = [x_atom("WM_TAKE_FOCUS"), XCB_CURRENT_TIME, 0, 0, 0];

        if surf.hints.get().is_some_and(|h| h.input == 0) {
            self.send_wm_message(&surf, msg, xproto::EventMask::NO_EVENT);
        } else {
            self.send_wm_message(&surf, msg, xproto::EventMask::SUBSTRUCTURE_REDIRECT);

            if let Some(seq) = self.conn().set_input_focus(
                xproto::InputFocus::POINTER_ROOT,
                surf.x_id,
                XCB_CURRENT_TIME,
            ) {
                self.last_focus_seq.set(seq);
            }
        }
    }

    /// Handles the error.
    fn handle_error(&self, e: &X11Error) {
        let names = hyperwm_x11::errors::names_for_error(e);

        log!(
            Err,
            "[xwm] xcb error: {} ({}), code {} ({}), seq {}, val {}",
            names.major,
            names.minor.as_deref().unwrap_or("no minor"),
            names.error,
            names.extension.as_deref().unwrap_or("no extension"),
            e.sequence,
            e.bad_value
        );
    }

    pub(crate) fn selection_send_notify(&self, e: &xproto::SelectionRequestEvent, success: bool) {
        let selection_notify = xproto::SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if success { e.property } else { XCB_NONE },
        };

        self.conn().send_event(
            false,
            e.requestor,
            xproto::EventMask::NO_EVENT,
            (&selection_notify).into(),
        );
        self.conn().flush();
    }

    pub fn mime_to_atom(&self, mime: &str) -> u32 {
        if mime == "text/plain;charset=utf-8" {
            return x_atom("UTF8_STRING");
        }
        if mime == "text/plain" {
            return x_atom("TEXT");
        }

        self.conn()
            .intern_atom(false, mime.as_bytes())
            .unwrap_or(XCB_NONE)
    }

    pub fn mime_from_atom(&self, atom: u32) -> String {
        if atom == x_atom("UTF8_STRING") {
            return "text/plain;charset=utf-8".to_string();
        }
        if atom == x_atom("TEXT") {
            return "text/plain".to_string();
        }

        self.conn()
            .get_atom_name(atom)
            .unwrap_or_else(|| "INVALID".to_string())
    }

    /// Handles the selection notify.
    fn handle_selection_notify(&self, e: &xproto::SelectionNotifyEvent) {
        log!(
            Trace,
            "[xwm] Selection notify for {} prop {} target {}",
            e.selection,
            e.property,
            e.target
        );

        let Some(sel) = self.get_selection(e.selection) else {
            log!(
                Warn,
                "[xwm] Ignoring selection notify for unknown selection {}",
                e.selection
            );
            return;
        };

        if e.property == XCB_NONE {
            if let Some(t) = sel.find_transfer(|t| t.property_reply.borrow().is_none()) {
                log!(Trace, "[xwm] converting selection failed");
                sel.erase_transfer(&t);
            }
        } else if e.target == x_atom("TARGETS") {
            if !self.focused_surface.valid() {
                log!(
                    Trace,
                    "[xwm] denying access to write to clipboard because no X client is in focus"
                );
                return;
            }

            self.set_clipboard_to_wayland(sel);
        } else if !sel.transfers.is_empty() {
            self.get_transfer_data(sel);
        }
    }

    /// Handles the selection property notify.
    fn handle_selection_property_notify(&self, e: &xproto::PropertyNotifyEvent) -> bool {
        for sel in [
            &*self.clipboard,
            &*self.primary_selection,
            &*self.dnd_selection,
        ] {
            // An outgoing INCR transfer waits for its requestor to delete the property.
            if e.state == xproto::Property::DELETE
                && let Some(t) = sel.find_transfer(|t| {
                    let r = t.request.get();
                    t.incr_offset.get().is_some() && r.requestor == e.window && r.property == e.atom
                })
            {
                sel.on_incr_property_deleted(&t);
                return true;
            }

            let Some(transfer) = sel.find_transfer(|t| t.incoming_window.get() == e.window) else {
                continue;
            };

            if e.state == xproto::Property::NEW_VALUE {
                let t = transfer.pin();
                if !t.incremental.get() {
                    drop(t);
                    self.get_transfer_data(sel);
                    return true;
                }

                // ICCCM 2.7.2: the chunk is read without deleting it and deleted by `on_write` once the Wayland client took all of it, so the owner never overwrites a chunk that is still being written (a chunk larger than the pipe is written in several steps). A PropertyNotify while a chunk is still being written changes nothing.
                if t.property_reply.borrow().is_some() {
                    return true;
                }

                if !t.get_incoming_selection_prop(false)
                    || t.property_reply
                        .borrow()
                        .as_ref()
                        .is_none_or(|r| r.value.is_empty())
                {
                    drop(t);
                    sel.erase_transfer(&transfer);
                    return true;
                }

                drop(t);
                let result = sel.on_write();

                if let Some(t) = transfer.try_pin()
                    && result == 1
                    && t.event_source.borrow().is_none()
                {
                    let fd = t.wl_fd.borrow().get();
                    // SAFETY: the descriptor is open while the transfer owns it.
                    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
                    let source = G_COMPOSITOR.pin().event_loop().add_fd(
                        borrowed,
                        FdMask::WRITABLE,
                        write_data_source(sel.kind),
                    );
                    t.event_source.set(source.ok());
                }
            } else if e.state == xproto::Property::DELETE {
                self.get_transfer_data(sel);
            }
            return true;
        }

        false
    }

    /// Returns the selection.
    fn get_selection(&self, atom: u32) -> Option<&XSelection> {
        if atom == x_atom("CLIPBOARD") {
            Some(&self.clipboard)
        } else if atom == x_atom("PRIMARY") {
            Some(&self.primary_selection)
        } else if atom == x_atom("XdndSelection") {
            Some(&self.dnd_selection)
        } else {
            None
        }
    }

    /// Handles the selection request.
    fn handle_selection_request(&self, e: &xproto::SelectionRequestEvent) {
        log!(
            Trace,
            "[xwm] Selection request for {} prop {} target {} time {} requestor {} selection {}",
            e.selection,
            e.property,
            e.target,
            e.time,
            e.requestor,
            e.selection
        );

        let Some(sel) = self.get_selection(e.selection) else {
            log!(Err, "[xwm] No selection");
            self.selection_send_notify(e, false);
            return;
        };

        if e.selection == x_atom("CLIPBOARD_MANAGER") {
            self.selection_send_notify(e, true);
            return;
        }

        if sel.window.get() != e.owner && e.time != XCB_CURRENT_TIME && e.time < sel.timestamp.get()
        {
            log!(
                Err,
                "[xwm] outdated selection request. Time {} < {}",
                e.time,
                sel.timestamp.get()
            );
            self.selection_send_notify(e, false);
            return;
        }

        if !keyboard_focus_is_xwayland() {
            log!(
                Trace,
                "[xwm] Ignoring clipboard access: xwayland not in focus"
            );
            self.selection_send_notify(e, false);
            return;
        }

        if e.target == x_atom("TARGETS") {
            // send mime types
            let mut mimes: Vec<String> = Vec::new();
            let current_selection = G_SEAT_MANAGER
                .pin()
                .selection
                .borrow()
                .current_selection
                .lock();
            if sel.kind == SelectionKind::Clipboard && current_selection.valid() {
                mimes = current_selection.mimes();
            } else if sel.kind == SelectionKind::Dnd
                && let Some(offer) = self.dnd_data_offers.with(|v| v.first().cloned())
                && offer.source.valid()
            {
                mimes = offer.source.get().lock().mimes();
            }

            if mimes.is_empty() {
                log!(Warn, "[xwm] WARNING: No mimes in TARGETS?");
            }

            let mut atoms: Vec<u32> = Vec::with_capacity(mimes.len() + 2);
            atoms.push(x_atom("TIMESTAMP"));
            atoms.push(x_atom("TARGETS"));

            for m in &mimes {
                atoms.push(self.mime_to_atom(m));
            }

            self.conn().change_property32(
                e.requestor,
                e.property,
                u32::from(xproto::AtomEnum::ATOM),
                &atoms,
            );
            self.selection_send_notify(e, true);
        } else if e.target == x_atom("TIMESTAMP") {
            self.conn().change_property32(
                e.requestor,
                e.property,
                u32::from(xproto::AtomEnum::INTEGER),
                &[sel.timestamp.get()],
            );
            self.selection_send_notify(e, true);
        } else if e.target == x_atom("DELETE") {
            self.selection_send_notify(e, true);
        } else {
            let mime = self.mime_from_atom(e.target);

            if mime == "INVALID" {
                log!(
                    Debug,
                    "[xwm] Ignoring clipboard access: invalid mime atom {}",
                    e.target
                );
                self.selection_send_notify(e, false);
                return;
            }

            if !sel.send_data(e, mime) {
                log!(Debug, "[xwm] Failed to send selection :(");
                self.selection_send_notify(e, false);
            }
        }
    }

    /// Handles the selection xfixes notify.
    fn handle_selection_xfixes_notify(&self, e: &xfixes::SelectionNotifyEvent) -> bool {
        log!(Trace, "[xwm] Selection xfixes notify for {}", e.selection);

        // IMPORTANT: mind the seat manager below
        let Some(sel) = self.get_selection(e.selection) else {
            log!(
                Warn,
                "[xwm] Ignoring XFixes notify for unknown selection {}",
                e.selection
            );
            return true;
        };

        if sel.kind == SelectionKind::Dnd {
            return true;
        }

        if e.owner == XCB_NONE {
            if sel.owner.get() != sel.window.get() {
                if sel.kind == SelectionKind::Clipboard {
                    G_SEAT_MANAGER.pin().set_current_selection(Sp::null());
                } else if sel.kind == SelectionKind::Primary {
                    G_SEAT_MANAGER
                        .pin()
                        .set_current_primary_selection(Sp::null());
                }
            }

            sel.owner.set(0);
            return true;
        }

        sel.owner.set(e.owner);

        if sel.owner.get() == sel.window.get() {
            sel.timestamp.set(e.timestamp);
            return true;
        }

        if sel.kind == SelectionKind::Clipboard {
            self.conn().convert_selection(
                sel.window.get(),
                x_atom("CLIPBOARD"),
                x_atom("TARGETS"),
                x_atom("_WL_SELECTION"),
                e.timestamp,
            );
        } else if sel.kind == SelectionKind::Primary {
            self.conn().convert_selection(
                sel.window.get(),
                x_atom("PRIMARY"),
                x_atom("TARGETS"),
                x_atom("_WL_SELECTION"),
                e.timestamp,
            );
        }
        self.conn().flush();

        true
    }

    /// Handles the selection event.
    fn handle_selection_event(&self, e: &Event) -> bool {
        match e {
            Event::SelectionNotify(e) => {
                self.handle_selection_notify(e);
                return true;
            }
            Event::PropertyNotify(e) => {
                return self.handle_selection_property_notify(e);
            }
            Event::SelectionRequest(e) => {
                self.handle_selection_request(e);
                return true;
            }
            _ => {}
        }

        if let Event::XfixesSelectionNotify(e) = e {
            return self.handle_selection_xfixes_notify(e);
        }

        false
    }

    /// Handles the event event.
    pub fn on_event(&self, _fd: i32, mask: FdMask) -> i32 {
        if mask.contains(FdMask::HANGUP) || mask.contains(FdMask::ERROR) {
            log!(Err, "XWayland has yeeten the xwm off?!");
            log!(Crit, "XWayland has yeeten the xwm off?!");
            // Attempt to create fresh instance
            G_EVENT_LOOP_MANAGER.pin().do_later(|| {
                let Some(xwayland) = G_XWAYLAND.try_pin() else {
                    return;
                };
                xwayland.wm.reset();
                xwayland.server.reset();
                drop(xwayland);
                G_XWAYLAND.set(make_unique(XWayland::new(true)));
                // The new DISPLAY reaches the D-Bus activation environment again.
                crate::xwayland::xwayland::export_display_after_restart();
            });
            return 0;
        }

        let mut processed_event_count = 0;
        let was_processing = self.processing_events.replace(true);
        while let Some((event, sequence)) = self.conn().poll_for_event() {
            processed_event_count += 1;

            if self.handle_selection_event(&event) {
                continue;
            }

            match &event {
                Event::CreateNotify(e) => self.handle_create(e),
                Event::DestroyNotify(e) => self.handle_destroy(e),
                Event::ConfigureRequest(e) => self.handle_configure_request(e),
                Event::ConfigureNotify(e) => self.handle_configure_notify(e),
                Event::MapRequest(e) => self.handle_map_request(e),
                Event::MapNotify(e) => self.handle_map_notify(e),
                Event::UnmapNotify(e) => self.handle_unmap_notify(e),
                Event::PropertyNotify(e) => self.handle_property_notify(e),
                Event::ClientMessage(e) => self.handle_client_message(e),
                Event::FocusIn(e) => self.handle_focus_in(e, sequence),
                Event::FocusOut(e) => self.handle_focus_out(e),
                Event::Error(e) => self.handle_error(e),
                other => {
                    log!(Trace, "[xwm] unhandled event {}", event_name(other));
                }
            }
        }

        self.processing_events.set(was_processing);

        if processed_event_count != 0 {
            self.conn().flush();
        }

        processed_event_count
    }

    /// Gathers the resources.
    fn gather_resources(&self) {
        self.conn()
            .prefetch_extension_information(xfixes::X11_EXTENSION_NAME);
        self.conn()
            .prefetch_extension_information(composite::X11_EXTENSION_NAME);
        self.conn()
            .prefetch_extension_information(hyperwm_x11::x11rb::protocol::res::X11_EXTENSION_NAME);

        let table = hyperwm_x11::atoms::intern_all(self.conn(), |name| {
            log!(Err, "[xwm] Atom failed: {}", name);
        });
        set_x_atoms(table);

        self.xfixes.set(
            self.conn()
                .extension_information(xfixes::X11_EXTENSION_NAME),
        );

        if self.xfixes.get().is_none() {
            log!(Warn, "XFixes not available");
        }

        // XCB_XFIXES_MAJOR_VERSION, XCB_XFIXES_MINOR_VERSION
        if let Some((major, minor)) = self.conn().xfixes_query_version(6, 0) {
            log!(Debug, "xfixes version: {}.{}", major, minor);
            self.xfixes_major.set(major);
        }

        let xres_reply1 = self
            .conn()
            .extension_information(hyperwm_x11::x11rb::protocol::res::X11_EXTENSION_NAME);
        let Some(xres_reply1) = xres_reply1 else {
            return;
        };

        // XCB_RES_MAJOR_VERSION, XCB_RES_MINOR_VERSION
        let Some((server_major, server_minor)) = self.conn().res_query_version(1, 2) else {
            return;
        };

        log!(Debug, "xres version: {}.{}", server_major, server_minor);
        if server_major > 1 || (server_major == 1 && server_minor >= 2) {
            self.xres.set(Some(xres_reply1));
        }
    }

    /// Returns the visual.
    fn get_visual(&self) {
        let visualtype = self.conn().first_screen().and_then(|screen| {
            screen
                .allowed_depths
                .iter()
                .find(|d| d.depth == 32)
                .and_then(|d| d.visuals.first().map(|v| v.visual_id))
        });

        let Some(visual_id) = visualtype else {
            log!(Debug, "xwm: No 32-bit visualtype");
            return;
        };

        self.visual_id.set(visual_id);
        self.colormap.set(self.conn().generate_id());
        let (root, _) = self.screen();
        self.conn().create_colormap(
            xproto::ColormapAlloc::NONE,
            self.colormap.get(),
            root,
            self.visual_id.get(),
        );
    }

    /// Returns the render format.
    fn get_render_format(&self) {
        let Some(reply) = self.conn().render_query_pict_formats() else {
            log!(Debug, "xwm: No xcb_render_query_pict_formats_reply_t reply");
            return;
        };

        let Some(format) = reply.formats.iter().find(|f| f.depth == 32) else {
            log!(Debug, "xwm: No 32-bit render format");
            return;
        };

        self.render_format_id.set(format.id);
    }

    /// Sets the active window.
    fn set_active_window(&self, window: u32) {
        let (root, _) = self.screen();
        self.conn().change_property32(
            root,
            x_atom("_NET_ACTIVE_WINDOW"),
            x_atom("WINDOW"),
            &[window],
        );
    }

    /// Creates the wm window.
    fn create_wm_window(&self) {
        let wm_name = "HyperWM";
        let (root, root_visual) = self.screen();
        self.wm_window.set(self.conn().generate_id());
        self.conn().create_window(
            self.wm_window.get(),
            root,
            0,
            0,
            10,
            10,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            root_visual,
            &xproto::CreateWindowAux::new(),
        );
        self.conn().change_property8(
            self.wm_window.get(),
            x_atom("_NET_WM_NAME"),
            x_atom("UTF8_STRING"),
            wm_name.as_bytes(),
        );
        self.conn().change_property32(
            root,
            x_atom("_NET_SUPPORTING_WM_CHECK"),
            u32::from(xproto::AtomEnum::WINDOW),
            &[self.wm_window.get()],
        );
        self.conn().change_property32(
            self.wm_window.get(),
            x_atom("_NET_SUPPORTING_WM_CHECK"),
            u32::from(xproto::AtomEnum::WINDOW),
            &[self.wm_window.get()],
        );
        self.conn()
            .set_selection_owner(self.wm_window.get(), x_atom("WM_S0"), XCB_CURRENT_TIME);
        self.conn().set_selection_owner(
            self.wm_window.get(),
            x_atom("_NET_WM_CM_S0"),
            XCB_CURRENT_TIME,
        );
    }

    /// Activates the surface.
    pub(crate) fn activate_surface(&self, surf: Sp<XWaylandSurface>, activate: bool) {
        if (self.focused_surface.get() == surf && activate)
            || (surf.valid() && surf.override_redirect.get())
        {
            return;
        }

        let focused_window = focus_state().window();
        if !surf.valid()
            || (!activate && focused_window.valid() && !focused_window.backend().is_x11())
        {
            self.set_active_window(XCB_NONE);
            self.focus_window(Sp::null());
        } else {
            self.set_active_window(if surf.valid() { surf.x_id } else { XCB_NONE });
            self.focus_window(surf);
        }

        self.conn().flush();
    }

    /// Sends the state.
    pub(crate) fn send_state(&self, surf: Sp<XWaylandSurface>) {
        let focused = self.focused_surface.get() == surf;
        log!(
            Trace,
            "[xwm] sendState for {} {} {} surface {}",
            if surf.mapped.get() {
                "mapped"
            } else {
                "unmapped"
            },
            if surf.fullscreen.get() {
                "fullscreen"
            } else {
                "windowed"
            },
            if focused { "focused" } else { "unfocused" },
            surf.state.borrow().title
        );
        if surf.fullscreen.get() && surf.mapped.get() && focused {
            surf.set_withdrawn(false); // resend normal state
        }

        if surf.withdrawn.get() {
            self.conn()
                .delete_property(surf.x_id, x_atom("_NET_WM_STATE"));
            return;
        }

        let mut props: Vec<u32> = Vec::with_capacity(6); // props below
        if surf.modal.get() {
            props.push(x_atom("_NET_WM_STATE_MODAL"));
        }
        if surf.fullscreen.get() {
            props.push(x_atom("_NET_WM_STATE_FULLSCREEN"));
        }
        if surf.maximized.get() {
            props.push(x_atom("_NET_WM_STATE_MAXIMIZED_VERT"));
            props.push(x_atom("_NET_WM_STATE_MAXIMIZED_HORZ"));
        }
        if surf.minimized.get() {
            props.push(x_atom("_NET_WM_STATE_HIDDEN"));
        }
        if focused {
            props.push(x_atom("_NET_WM_STATE_FOCUSED"));
        }

        self.conn().change_property32(
            surf.x_id,
            x_atom("_NET_WM_STATE"),
            u32::from(xproto::AtomEnum::ATOM),
            &props,
        );
    }

    /// Handles the new surface event.
    fn on_new_surface(&self, surf: Sp<WlSurfaceResource>) {
        let client = G_XWAYLAND.try_pin().and_then(|x| {
            x.server
                .get()
                .try_deref()
                .and_then(|s| s.xwayland_client.get())
        });
        if client.is_none() || surf.client() != client {
            return;
        }

        log!(Debug, "[xwm] New XWayland surface at {:x}", surf.addr());

        let wlid = u64::from(surf.id());

        for sr in self.surfaces.snapshot() {
            if sr.surface.valid() || sr.wl_id.get() != wlid {
                continue;
            }

            self.associate(&sr, surf);
            return;
        }

        log!(
            Warn,
            "[xwm] Xwm::on_new_surface: no matching XWayland surface"
        );
    }

    /// Handles the new resource event.
    fn on_new_resource(&self, resource: Sp<XWaylandSurfaceResource>) {
        log!(
            Debug,
            "[xwm] New XWayland resource at {:x}",
            resource.addr()
        );

        self.shell_resources.erase_if(|e| e.expired());
        self.shell_resources.push(resource.downgrade());

        for surf in self.surfaces.snapshot() {
            if surf.resource.valid() || surf.wl_serial.get() != resource.serial.get() {
                continue;
            }

            self.associate(&surf, resource.surface.get().lock());
            break;
        }
    }

    /// Reads the window data.
    pub(crate) fn read_window_data(&self, surf: &Sp<XWaylandSurface>) {
        let interesting_props: [u32; 9] = [
            u32::from(xproto::AtomEnum::WM_CLASS),
            u32::from(xproto::AtomEnum::WM_NAME),
            u32::from(xproto::AtomEnum::WM_TRANSIENT_FOR),
            x_atom("WM_HINTS"),
            x_atom("_NET_WM_STATE"),
            x_atom("_NET_WM_NAME"),
            x_atom("_NET_WM_WINDOW_TYPE"),
            x_atom("WM_NORMAL_HINTS"),
            x_atom("WM_PROTOCOLS"),
        ];

        for prop in interesting_props {
            let reply = self.conn().get_property(
                false,
                surf.x_id,
                prop,
                u32::from(xproto::AtomEnum::ANY),
                0,
                2048,
            );
            let Some(reply) = reply else {
                log!(Err, "[xwm] Failed to get window property");
                continue;
            };
            self.read_prop(surf, prop, &reply);
        }
    }

    pub fn window_for_wayland(&self, surf: &Sp<WlSurfaceResource>) -> Sp<XWaylandSurface> {
        for s in self.surfaces.snapshot() {
            if s.surface.get() == *surf {
                return s;
            }
        }

        Sp::null()
    }

    fn associate(&self, surf: &Sp<XWaylandSurface>, wl_surf: Sp<WlSurfaceResource>) {
        if surf.surface.valid() {
            return;
        }

        let existing = self.surfaces.any(|e| e.surface.get() == wl_surf);

        if existing {
            log!(
                Warn,
                "[xwm] associate() called but surface is already associated to {:x}, ignoring...",
                surf.addr()
            );
            return;
        }

        surf.surface.set(wl_surf.downgrade());
        surf.ensure_listeners();

        self.read_window_data(surf);

        surf.events.resource_change.emit(());
    }

    /// `dissociate(surf)`.
    fn dissociate(&self, surf: &Sp<XWaylandSurface>) {
        if !surf.surface.valid() {
            return;
        }

        if surf.mapped.get() {
            surf.unmap();
        }

        surf.surface.reset();
        surf.events.resource_change.emit(());

        log!(Debug, "Dissociate for {:x}", surf.addr());
    }

    /// Updates the client list.
    pub(crate) fn update_client_list(&self) {
        let (root, _) = self.screen();

        let windows: Vec<u32> = self
            .mapped_surfaces
            .snapshot()
            .iter()
            .filter_map(|s| s.try_pin().map(|s| s.x_id))
            .collect();

        self.conn().change_property32(
            root,
            x_atom("_NET_CLIENT_LIST"),
            u32::from(xproto::AtomEnum::WINDOW),
            &windows,
        );

        let windows: Vec<u32> = self
            .mapped_surfaces_stacking
            .snapshot()
            .iter()
            .filter_map(|s| s.try_pin().map(|s| s.x_id))
            .collect();

        self.conn().change_property32(
            root,
            x_atom("_NET_CLIENT_LIST_STACKING"),
            u32::from(xproto::AtomEnum::WINDOW),
            &windows,
        );
    }

    /// Updates the work area.
    pub fn update_work_area(&self, x: i32, y: i32, w: i32, h: i32) {
        let (root, _) = self.screen();
        if self.conn().raw().is_none() || root == 0 {
            return;
        }
        let connection = self.conn();

        if w <= 0 || h <= 0 {
            connection.delete_property(root, x_atom("_NET_WORKAREA"));
            connection.flush();
            return;
        }

        let values = [x as u32, y as u32, w as u32, h as u32];
        connection.change_property32(
            root,
            x_atom("_NET_WORKAREA"),
            u32::from(xproto::AtomEnum::CARDINAL),
            &values,
        );
        connection.flush();
    }

    /// Returns whether it is wm window.
    fn is_wm_window(&self, w: u32) -> bool {
        w == self.wm_window.get()
            || w == self.clipboard.window.get()
            || w == self.dnd_selection.window.get()
    }

    /// Updates the override redirect.
    fn update_override_redirect(&self, surf: &Sp<XWaylandSurface>, override_redirect: bool) {
        if !surf.valid() || surf.override_redirect.get() == override_redirect {
            return;
        }

        surf.override_redirect.set(override_redirect);
    }

    /// Inits the selection.
    fn init_selection(&self, this: &Wp<Xwm>) {
        let window_mask =
            xproto::EventMask::SUBSTRUCTURE_NOTIFY | xproto::EventMask::PROPERTY_CHANGE;
        let xfixes_mask = xfixes::SelectionEventMask::SET_SELECTION_OWNER
            | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
            | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE;

        let (root, root_visual) = self.screen();
        let create_selection_window = |window: &Mut<u32>, atom_name: &str, input_only: bool| {
            window.set(self.conn().generate_id());
            let width: u16 = if input_only { 8192 } else { 10 };
            let height: u16 = if input_only { 8192 } else { 10 };

            self.conn().create_window(
                window.get(),
                root,
                0,
                0,
                width,
                height,
                0,
                if input_only {
                    xproto::WindowClass::INPUT_ONLY
                } else {
                    xproto::WindowClass::INPUT_OUTPUT
                },
                root_visual,
                &xproto::CreateWindowAux::new().event_mask(window_mask),
            );

            if !input_only {
                self.conn()
                    .set_selection_owner(window.get(), x_atom(atom_name), XCB_CURRENT_TIME);
                self.conn().xfixes_select_selection_input(
                    window.get(),
                    x_atom(atom_name),
                    xfixes_mask,
                );
            }

            window.get()
        };

        create_selection_window(&self.clipboard.window, "CLIPBOARD_MANAGER", false);
        create_selection_window(&self.clipboard.window, "CLIPBOARD", false);
        let t = this.clone();
        let set_selection = G_SEAT_MANAGER.pin().events.set_selection.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.clipboard.on_selection();
            }
        });
        let t = this.clone();
        let keyboard_focus_change =
            G_SEAT_MANAGER
                .pin()
                .events
                .keyboard_focus_change
                .listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.clipboard.on_keyboard_focus();
                    }
                });
        {
            let mut l = self.clipboard.listeners.borrow_mut();
            l.set_selection = set_selection;
            l.keyboard_focus_change = keyboard_focus_change;
        }

        create_selection_window(&self.primary_selection.window, "PRIMARY", false);
        let t = this.clone();
        let set_selection = G_SEAT_MANAGER
            .pin()
            .events
            .set_primary_selection
            .listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.primary_selection.on_selection();
                }
            });
        let t = this.clone();
        let keyboard_focus_change =
            G_SEAT_MANAGER
                .pin()
                .events
                .keyboard_focus_change
                .listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.primary_selection.on_keyboard_focus();
                    }
                });
        {
            let mut l = self.primary_selection.listeners.borrow_mut();
            l.set_selection = set_selection;
            l.keyboard_focus_change = keyboard_focus_change;
        }

        create_selection_window(&self.dnd_selection.window, "XdndAware", true);
        let xdnd_version = XDND_VERSION;
        self.conn().change_property32(
            self.dnd_selection.window.get(),
            x_atom("XdndAware"),
            u32::from(xproto::AtomEnum::ATOM),
            &[xdnd_version],
        );
    }

    /// Sets the clipboard to wayland.
    fn set_clipboard_to_wayland(&self, sel: &XSelection) {
        let source = make_shared(XDataSource::new(sel.kind));
        if source.mimes().is_empty() {
            log!(Err, "[xwm] can't set selection: no MIMEs");
            return;
        }

        sel.data_source.set(source.clone());

        log!(
            Debug,
            "[xwm] X selection at {:x} takes {}",
            source.addr(),
            if sel.kind == SelectionKind::Clipboard {
                "clipboard"
            } else {
                "primary selection"
            }
        );

        if sel.kind == SelectionKind::Clipboard {
            G_SEAT_MANAGER
                .pin()
                .set_current_selection(upcast!(source, dyn IDataSource));
        } else if sel.kind == SelectionKind::Primary {
            G_SEAT_MANAGER
                .pin()
                .set_current_primary_selection(upcast!(source, dyn IDataSource));
        }
    }

    /// Returns the transfer data.
    fn get_transfer_data(&self, sel: &XSelection) {
        log!(Debug, "[xwm] get_transfer_data");

        let Some(transfer) = sel.find_transfer(|t| t.property_reply.borrow().is_none()) else {
            log!(Err, "[xwm] No pending transfer found");
            return;
        };

        let t = transfer.pin();
        // An incremental transfer reads its chunks only on their own PropertyNotify (`handle_selection_property_notify`); reading here (a SelectionNotify, or the DELETE of our own read) with delete=true took a chunk the owner had already sent, and that chunk's PropertyNotify then found no property and ended the transfer early.
        if t.incremental.get() {
            log!(
                Debug,
                "[xwm] get_transfer_data: incremental transfer waits for its next chunk"
            );
            return;
        }
        if t.incoming_window.get() == 0 {
            log!(Err, "[xwm] Invalid transfer state");
            drop(t);
            sel.erase_transfer(&transfer);
            return;
        }

        if !t.get_incoming_selection_prop(true) {
            log!(Err, "[xwm] Failed to get property data");
            drop(t);
            sel.erase_transfer(&transfer);
            return;
        }

        if t.property_reply.borrow().is_none() {
            log!(Err, "[xwm] No property reply");
            drop(t);
            sel.erase_transfer(&transfer);
            return;
        }

        let is_incr = t
            .property_reply
            .borrow()
            .as_ref()
            .is_some_and(|r| r.type_ == x_atom("INCR"));
        if is_incr {
            t.incremental.set(true);
            t.property_start.set(0);
            t.property_reply.set(None);
            return;
        }

        // Store the window ID before `on_write()` - the transfer may be erased during the call
        let target_window = t.incoming_window.get();
        drop(t);
        let write_result = sel.on_write();

        if write_result != 1 {
            return;
        }

        // Re-find the transfer by window ID (safe after potential vector modification)
        let Some(updated) = sel.find_transfer(|t| t.incoming_window.get() == target_window) else {
            return;
        };
        let updated = updated.pin();

        if updated.event_source.borrow().is_some() || updated.wl_fd.borrow().get() == -1 {
            return;
        }

        let fd = updated.wl_fd.borrow().get();
        // SAFETY: the descriptor is open while the transfer owns it.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
        let source = G_COMPOSITOR.pin().event_loop().add_fd(
            borrowed,
            FdMask::WRITABLE,
            write_data_source(sel.kind),
        );
        updated.event_source.set(source.ok());
    }

    /// Sets the cursor.
    pub(crate) fn set_cursor(
        &self,
        pix_data: &[u8],
        stride: u32,
        size: Vector2D,
        hotspot: Vector2D,
    ) {
        if self.render_format_id.get() == 0 {
            log!(Err, "[xwm] can't set cursor: no render format");
            return;
        }

        if self.cursor_xid.get() != 0 {
            self.conn().free_cursor(self.cursor_xid.get());
        }

        const CURSOR_DEPTH: u8 = 32;

        let (root, _) = self.screen();
        let (width, height) = (size.x as u16, size.y as u16);

        let pix = self.conn().generate_id();
        self.conn()
            .create_pixmap(CURSOR_DEPTH, pix, root, width, height);

        let pic = self.conn().generate_id();
        self.conn()
            .render_create_picture(pic, pix, self.render_format_id.get());

        let gc = self.conn().generate_id();
        self.conn().create_gc(gc, pix);

        let length = (stride as usize * height as usize).min(pix_data.len());
        self.conn().put_image(
            xproto::ImageFormat::Z_PIXMAP,
            pix,
            gc,
            width,
            height,
            0,
            0,
            0,
            CURSOR_DEPTH,
            &pix_data[..length],
        );
        self.conn().free_gc(gc);

        self.cursor_xid.set(self.conn().generate_id());
        self.conn().render_create_cursor(
            self.cursor_xid.get(),
            pic,
            hotspot.x as u16,
            hotspot.y as u16,
        );
        self.conn().free_pixmap(pix);
        self.conn().render_free_picture(pic);

        let values = xproto::ChangeWindowAttributesAux::new().cursor(self.cursor_xid.get());
        self.conn().change_window_attributes(root, &values);
        self.conn().flush();
    }

    /// Returns the data device.
    pub fn get_data_device(&self) -> Sp<X11DataDevice> {
        self.dnd_data_device.clone()
    }

    /// Creates the x11 data offer.
    pub fn create_x11_data_offer(
        &self,
        surf: Sp<WlSurfaceResource>,
        source: Sp<dyn IDataSource>,
    ) -> Sp<dyn IDataOffer> {
        let xsurf = self.window_for_wayland(&surf);

        if !xsurf.valid() {
            log!(
                Err,
                "[xwm] No xwayland surface for destination in createX11DataOffer"
            );
            return Sp::null();
        }

        // invalidate old
        self.dnd_data_offers.clear();

        let offer = make_shared(X11DataOffer::default());
        self.dnd_data_offers.push(offer.clone());
        offer.self_.set(offer.downgrade());
        offer.xwayland_surface.set(xsurf.downgrade());
        offer.source.set(source.downgrade());

        upcast!(offer, dyn IDataOffer)
    }

    /// Removes the transfers for window.
    fn remove_transfers_for_window(&self, window: u32) {
        self.clipboard.remove_transfer(window);
        self.primary_selection.remove_transfer(window);
        self.dnd_selection.remove_transfer(window);
    }
}

/// The response type of an unhandled event for the trace log.
fn event_name(e: &Event) -> u8 {
    e.response_type() & 0x7f
}
