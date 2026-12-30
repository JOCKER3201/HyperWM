// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The connection wraps x11rb's RustConnection over the window manager's socket,
// which it owns.
// The requests the window manager sends are methods with libxcb's semantics: a
// void request is sent unchecked (its error arrives as an event, as an unchecked
// xcb request), a request with a reply returns `None` when the reply is an error
// or the connection failed (as `xcb_*_reply` returns NULL), and nothing is sent
// once the connection has failed (as libxcb ignores requests on a connection in
// error).

//! The window manager's X connection.

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use x11rb::connection::{Connection, RequestConnection, SequenceNumber};
use x11rb::cookie::{Cookie, VoidCookie};
use x11rb::errors::ConnectionError;
use x11rb::protocol::Event;
use x11rb::protocol::composite;
use x11rb::protocol::render;
use x11rb::protocol::res;
use x11rb::protocol::xfixes;
use x11rb::protocol::xproto;
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::x11_utils::{ExtensionInformation, TryParse};

/// The connection type of [`XcbConnection`].
pub type XConnection = RustConnection<DefaultStream>;

/// The X connection of the window manager.
pub struct XcbConnection {
    conn: Option<XConnection>,
    error: Cell<bool>,
    /// Called after every wait for a reply (see [`XcbConnection::set_reply_hook`]).
    reply_hook: RefCell<Option<Rc<dyn Fn()>>>,
}

impl XcbConnection {
    /// Connects like `xcb_connect_to_fd(fd, NULL)` without
    /// authentication on an already connected socket (the server's end of
    /// the WM socketpair). The setup handshake runs here.
    pub fn connect_to_fd(fd: OwnedFd) -> XcbConnection {
        let conn = DefaultStream::from_unix_stream(UnixStream::from(fd))
            .ok()
            .and_then(|(stream, _)| RustConnection::connect_to_stream(stream, 0).ok());
        let error = conn.is_none();
        XcbConnection {
            conn,
            error: Cell::new(error),
            reply_hook: RefCell::new(None),
        }
    }

    /// A connection that never connected (no WM socket): every request is
    /// dropped, as on a libxcb connection in error.
    pub fn failed() -> XcbConnection {
        XcbConnection {
            conn: None,
            error: Cell::new(true),
            reply_hook: RefCell::new(None),
        }
    }

    /// `hasError()`: the setup failed or the connection broke.
    pub fn has_error(&self) -> bool {
        self.error.get()
    }

    /// The connection, unless it failed.
    pub fn raw(&self) -> Option<&XConnection> {
        if self.error.get() {
            return None;
        }
        self.conn.as_ref()
    }

    /// The socket's descriptor (the window manager watches it in the event
    /// loop), while the connection exists.
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.conn.as_ref().map(|c| c.stream().as_fd())
    }

    /// The socket's descriptor number, or -1.
    pub fn raw_fd(&self) -> RawFd {
        self.conn.as_ref().map_or(-1, |c| c.stream().as_raw_fd())
    }

    /// `xcb_get_setup`.
    pub fn setup(&self) -> Option<&xproto::Setup> {
        self.conn.as_ref().map(|c| c.setup())
    }

    /// The first screen of the setup (`xcb_setup_roots_iterator(...).data`).
    pub fn first_screen(&self) -> Option<&xproto::Screen> {
        self.setup().and_then(|s| s.roots.first())
    }

    fn fail<T>(&self, r: Result<T, ConnectionError>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(_) => {
                self.error.set(true);
                None
            }
        }
    }

    /// Sends a void request unchecked.
    fn void<'c>(
        &'c self,
        f: impl FnOnce(&'c XConnection) -> Result<VoidCookie<'c, XConnection>, ConnectionError>,
    ) -> Option<SequenceNumber> {
        let conn = self.raw()?;
        let cookie = self.fail(f(conn))?;
        let seq = cookie.sequence_number();
        // dropping the cookie sends the error, if any, to the event queue
        drop(cookie);
        Some(seq)
    }

    /// Sets the function called after every wait for a reply. While it waits,
    /// the connection reads and queues the events that arrive, which then no
    /// longer make the socket readable; the window manager uses the hook to
    /// look at that queue again.
    pub fn set_reply_hook(&self, hook: impl Fn() + 'static) {
        *self.reply_hook.borrow_mut() = Some(Rc::new(hook));
    }

    /// Waits for the reply of `cookie` (`xcb_*_reply(conn, cookie, NULL)`).
    pub fn reply<R: TryParse>(&self, cookie: Option<Cookie<'_, XConnection, R>>) -> Option<R> {
        let cookie = cookie?;
        let reply = cookie.reply();
        let hook = self.reply_hook.borrow().clone();
        if let Some(hook) = hook {
            hook();
        }
        match reply {
            Ok(r) => Some(r),
            Err(x11rb::errors::ReplyError::ConnectionError(_)) => {
                self.error.set(true);
                None
            }
            Err(x11rb::errors::ReplyError::X11Error(_)) => None,
        }
    }

    /// `xcb_generate_id`; `u32::MAX` (libxcb's -1) on failure.
    pub fn generate_id(&self) -> u32 {
        let Some(conn) = self.raw() else {
            return u32::MAX;
        };
        conn.generate_id().unwrap_or(u32::MAX)
    }

    /// `xcb_flush`.
    pub fn flush(&self) {
        if let Some(conn) = self.raw() {
            let r = conn.flush();
            self.fail(r);
        }
    }

    /// `xcb_poll_for_event`, with the event's full sequence number.
    pub fn poll_for_event(&self) -> Option<(Event, SequenceNumber)> {
        let conn = self.raw()?;
        let r = conn.poll_for_event_with_sequence();
        self.fail(r).flatten()
    }

    /// `xcb_prefetch_extension_data`.
    pub fn prefetch_extension_information(&self, name: &'static str) {
        if let Some(conn) = self.raw() {
            let r = conn.prefetch_extension_information(name);
            self.fail(r);
        }
    }

    /// `xcb_get_extension_data`: `None` when absent.
    pub fn extension_information(&self, name: &'static str) -> Option<ExtensionInformation> {
        let conn = self.raw()?;
        let r = conn.extension_information(name);
        self.fail(r).flatten()
    }

    /// The largest request in bytes the server accepts.
    pub fn maximum_request_bytes(&self) -> usize {
        self.raw().map_or(0, |c| c.maximum_request_bytes())
    }

    // Core protocol requests.

    /// `xcb_intern_atom` (the cookie).
    pub fn intern_atom_cookie(
        &self,
        only_if_exists: bool,
        name: &[u8],
    ) -> Option<Cookie<'_, XConnection, xproto::InternAtomReply>> {
        let conn = self.raw()?;
        self.fail(xproto::intern_atom(conn, only_if_exists, name))
    }

    /// `xcb_intern_atom_reply(...)->atom`.
    pub fn intern_atom_reply(
        &self,
        cookie: Cookie<'_, XConnection, xproto::InternAtomReply>,
    ) -> Option<u32> {
        self.reply(Some(cookie)).map(|r| r.atom)
    }

    /// `xcb_intern_atom` with its reply.
    pub fn intern_atom(&self, only_if_exists: bool, name: &[u8]) -> Option<u32> {
        let cookie = self.intern_atom_cookie(only_if_exists, name)?;
        self.intern_atom_reply(cookie)
    }

    /// `xcb_get_atom_name` with its reply (the name, lossily decoded).
    pub fn get_atom_name(&self, atom: u32) -> Option<String> {
        let conn = self.raw()?;
        let cookie = self.fail(xproto::get_atom_name(conn, atom));
        self.reply(cookie)
            .map(|r| String::from_utf8_lossy(&r.name).into_owned())
    }

    /// `xcb_get_property` (the cookie).
    pub fn get_property_cookie(
        &self,
        delete: bool,
        window: u32,
        property: u32,
        type_: u32,
        long_offset: u32,
        long_length: u32,
    ) -> Option<Cookie<'_, XConnection, xproto::GetPropertyReply>> {
        let conn = self.raw()?;
        self.fail(xproto::get_property(
            conn,
            delete,
            window,
            property,
            type_,
            long_offset,
            long_length,
        ))
    }

    /// `xcb_get_property` with its reply.
    pub fn get_property(
        &self,
        delete: bool,
        window: u32,
        property: u32,
        type_: u32,
        long_offset: u32,
        long_length: u32,
    ) -> Option<xproto::GetPropertyReply> {
        let cookie =
            self.get_property_cookie(delete, window, property, type_, long_offset, long_length);
        self.reply(cookie)
    }

    /// `xcb_list_properties` with its reply (the atoms).
    pub fn list_properties(&self, window: u32) -> Option<Vec<u32>> {
        let conn = self.raw()?;
        let cookie = self.fail(xproto::list_properties(conn, window));
        self.reply(cookie).map(|r| r.atoms)
    }

    /// `xcb_change_property(conn, XCB_PROP_MODE_REPLACE, window, property,
    /// type, 8, data.len(), data)`.
    pub fn change_property8(&self, window: u32, property: u32, type_: u32, data: &[u8]) {
        self.void(|c| {
            xproto::change_property(
                c,
                xproto::PropMode::REPLACE,
                window,
                property,
                type_,
                8,
                data.len() as u32,
                data,
            )
        });
    }

    /// `xcb_change_property(conn, XCB_PROP_MODE_REPLACE, window, property,
    /// type, 32, data.len(), data)`.
    pub fn change_property32(&self, window: u32, property: u32, type_: u32, data: &[u32]) {
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
        self.void(|c| {
            xproto::change_property(
                c,
                xproto::PropMode::REPLACE,
                window,
                property,
                type_,
                32,
                data.len() as u32,
                &bytes,
            )
        });
    }

    /// `xcb_delete_property`.
    pub fn delete_property(&self, window: u32, property: u32) {
        self.void(|c| xproto::delete_property(c, window, property));
    }

    /// `xcb_configure_window`.
    pub fn configure_window(&self, window: u32, values: &xproto::ConfigureWindowAux) {
        self.void(|c| xproto::configure_window(c, window, values));
    }

    /// `xcb_map_window`.
    pub fn map_window(&self, window: u32) {
        self.void(|c| xproto::map_window(c, window));
    }

    /// `xcb_create_window` with depth `XCB_COPY_FROM_PARENT`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_window(
        &self,
        wid: u32,
        parent: u32,
        x: i16,
        y: i16,
        width: u16,
        height: u16,
        border_width: u16,
        class: xproto::WindowClass,
        visual: u32,
        values: &xproto::CreateWindowAux,
    ) {
        self.void(|c| {
            xproto::create_window(
                c,
                x11rb::COPY_DEPTH_FROM_PARENT,
                wid,
                parent,
                x,
                y,
                width,
                height,
                border_width,
                class,
                visual,
                values,
            )
        });
    }

    /// `xcb_destroy_window`.
    pub fn destroy_window(&self, window: u32) {
        self.void(|c| xproto::destroy_window(c, window));
    }

    /// `xcb_change_window_attributes`.
    pub fn change_window_attributes(
        &self,
        window: u32,
        values: &xproto::ChangeWindowAttributesAux,
    ) {
        self.void(|c| xproto::change_window_attributes(c, window, values));
    }

    /// `xcb_set_input_focus`; the request's sequence number
    /// (`xcb_void_cookie_t::sequence`).
    pub fn set_input_focus(
        &self,
        revert_to: xproto::InputFocus,
        focus: u32,
        time: u32,
    ) -> Option<SequenceNumber> {
        self.void(|c| xproto::set_input_focus(c, revert_to, focus, time))
    }

    /// `xcb_set_input_focus_checked` whose cookie is never checked: its error
    /// is discarded.
    pub fn set_input_focus_checked(&self, revert_to: xproto::InputFocus, focus: u32, time: u32) {
        let Some(conn) = self.raw() else {
            return;
        };
        if let Some(cookie) = self.fail(xproto::set_input_focus(conn, revert_to, focus, time)) {
            cookie.ignore_error();
        }
    }

    /// `xcb_send_event` of a 32-byte event.
    pub fn send_event(
        &self,
        propagate: bool,
        destination: u32,
        event_mask: xproto::EventMask,
        event: [u8; 32],
    ) {
        self.void(|c| xproto::send_event(c, propagate, destination, event_mask, event));
    }

    /// `xcb_kill_client`.
    pub fn kill_client(&self, resource: u32) {
        self.void(|c| xproto::kill_client(c, resource));
    }

    /// `xcb_set_selection_owner`.
    pub fn set_selection_owner(&self, owner: u32, selection: u32, time: u32) {
        self.void(|c| xproto::set_selection_owner(c, owner, selection, time));
    }

    /// `xcb_convert_selection`.
    pub fn convert_selection(
        &self,
        requestor: u32,
        selection: u32,
        target: u32,
        property: u32,
        time: u32,
    ) {
        self.void(|c| xproto::convert_selection(c, requestor, selection, target, property, time));
    }

    /// `xcb_create_colormap`.
    pub fn create_colormap(
        &self,
        alloc: xproto::ColormapAlloc,
        mid: u32,
        window: u32,
        visual: u32,
    ) {
        self.void(|c| xproto::create_colormap(c, alloc, mid, window, visual));
    }

    /// `xcb_create_pixmap`.
    pub fn create_pixmap(&self, depth: u8, pid: u32, drawable: u32, width: u16, height: u16) {
        self.void(|c| xproto::create_pixmap(c, depth, pid, drawable, width, height));
    }

    /// `xcb_free_pixmap`.
    pub fn free_pixmap(&self, pixmap: u32) {
        self.void(|c| xproto::free_pixmap(c, pixmap));
    }

    /// `xcb_create_gc` without values.
    pub fn create_gc(&self, cid: u32, drawable: u32) {
        self.void(|c| xproto::create_gc(c, cid, drawable, &xproto::CreateGCAux::new()));
    }

    /// `xcb_free_gc`.
    pub fn free_gc(&self, gc: u32) {
        self.void(|c| xproto::free_gc(c, gc));
    }

    /// `xcb_put_image`.
    #[allow(clippy::too_many_arguments)]
    pub fn put_image(
        &self,
        format: xproto::ImageFormat,
        drawable: u32,
        gc: u32,
        width: u16,
        height: u16,
        dst_x: i16,
        dst_y: i16,
        left_pad: u8,
        depth: u8,
        data: &[u8],
    ) {
        self.void(|c| {
            xproto::put_image(
                c, format, drawable, gc, width, height, dst_x, dst_y, left_pad, depth, data,
            )
        });
    }

    /// `xcb_free_cursor`.
    pub fn free_cursor(&self, cursor: u32) {
        self.void(|c| xproto::free_cursor(c, cursor));
    }

    // XFixes.

    /// `xcb_xfixes_query_version` with its reply (major, minor).
    pub fn xfixes_query_version(&self, major: u32, minor: u32) -> Option<(u32, u32)> {
        let conn = self.raw()?;
        let cookie = self.fail(xfixes::query_version(conn, major, minor));
        self.reply(cookie)
            .map(|r| (r.major_version, r.minor_version))
    }

    /// `xcb_xfixes_select_selection_input`.
    pub fn xfixes_select_selection_input(
        &self,
        window: u32,
        selection: u32,
        event_mask: xfixes::SelectionEventMask,
    ) {
        self.void(|c| xfixes::select_selection_input(c, window, selection, event_mask));
    }

    // Composite.

    /// `xcb_composite_redirect_subwindows`.
    pub fn composite_redirect_subwindows(&self, window: u32, update: composite::Redirect) {
        self.void(|c| composite::redirect_subwindows(c, window, update));
    }

    // Render.

    /// `xcb_render_query_pict_formats` with its reply.
    pub fn render_query_pict_formats(&self) -> Option<render::QueryPictFormatsReply> {
        let conn = self.raw()?;
        let cookie = self.fail(render::query_pict_formats(conn));
        self.reply(cookie)
    }

    /// `xcb_render_create_picture` without values.
    pub fn render_create_picture(&self, pid: u32, drawable: u32, format: u32) {
        self.void(|c| {
            render::create_picture(c, pid, drawable, format, &render::CreatePictureAux::new())
        });
    }

    /// `xcb_render_free_picture`.
    pub fn render_free_picture(&self, picture: u32) {
        self.void(|c| render::free_picture(c, picture));
    }

    /// `xcb_render_create_cursor`.
    pub fn render_create_cursor(&self, cid: u32, source: u32, x: u16, y: u16) {
        self.void(|c| render::create_cursor(c, cid, source, x, y));
    }

    // X-Resource.

    /// `xcb_res_query_version` with its reply (server major, minor).
    pub fn res_query_version(&self, major: u8, minor: u8) -> Option<(u16, u16)> {
        let conn = self.raw()?;
        let cookie = self.fail(res::query_version(conn, major, minor));
        self.reply(cookie).map(|r| (r.server_major, r.server_minor))
    }

    /// `xcb_res_query_client_ids` (the cookie).
    pub fn res_query_client_ids_cookie(
        &self,
        specs: &[res::ClientIdSpec],
    ) -> Option<Cookie<'_, XConnection, res::QueryClientIdsReply>> {
        let conn = self.raw()?;
        self.fail(res::query_client_ids(conn, specs))
    }
}
