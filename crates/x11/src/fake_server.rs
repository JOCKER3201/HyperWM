// An in-process X server on a socketpair that answers the requests the window
// manager sends (window, property, selection and drag-and-drop handling), with
// the core protocol's semantics for windows, properties, selections and the
// events they generate, written from the X Window System Protocol
// specification and the XFIXES, Composite, RENDER and X-Resource extension
// specifications. Requests are decoded with x11rb's request parser.
//
// It plays the X server and the X clients of a test: the window manager is
// its only connection, and the test's "client" calls change the server state
// and send the window manager the events a real server would. Nothing here
// opens a display, a socket path or a device.

//! A fake X server for the window manager's tests.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use x11rb::protocol::xfixes;
use x11rb::protocol::xproto::{self, EventMask};
use x11rb::protocol::{Request, render, res};
use x11rb::x11_utils::{ExtInfoProvider, ExtensionInformation, RequestHeader, Serialize, TryParse};

use crate::atoms::PREDEFINED_ATOMS;

/// The root window of the only screen.
pub const ROOT: u32 = 0x0000_0500;
/// The root visual (depth 24, TrueColor).
pub const ROOT_VISUAL: u32 = 0x21;
/// The 32-bit TrueColor visual.
pub const ARGB_VISUAL: u32 = 0x22;
/// The default colormap.
pub const DEFAULT_COLORMAP: u32 = 0x20;
/// The window manager's resource id base and mask.
pub const RESOURCE_ID_BASE: u32 = 0x0040_0000;
pub const RESOURCE_ID_MASK: u32 = 0x001f_ffff;
/// The first window id of the test's clients.
pub const CLIENT_ID_BASE: u32 = 0x0080_0000;
/// The 32-bit ARGB picture format of RENDER.
pub const ARGB32_PICT_FORMAT: u32 = 0x30;
/// The 24-bit RGB picture format of RENDER.
pub const RGB24_PICT_FORMAT: u32 = 0x31;

/// The extensions the server offers: name, major opcode, first event, first
/// error.
pub const EXTENSIONS: [(&str, u8, u8, u8); 4] = [
    (xfixes::X11_EXTENSION_NAME, 138, 87, 140),
    (x11rb::protocol::composite::X11_EXTENSION_NAME, 142, 0, 0),
    (render::X11_EXTENSION_NAME, 139, 0, 142),
    (res::X11_EXTENSION_NAME, 145, 0, 0),
];

/// The XFIXES version the server reports.
pub const XFIXES_VERSION: (u32, u32) = (6, 0);
/// The X-Resource version the server reports.
pub const RES_VERSION: (u16, u16) = (1, 2);

/// One property of a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    pub type_: u32,
    pub format: u8,
    pub data: Vec<u8>,
}

impl Property {
    /// A format-32 property.
    pub fn new32(type_: u32, values: &[u32]) -> Property {
        Property {
            type_,
            format: 32,
            data: values.iter().flat_map(|v| v.to_ne_bytes()).collect(),
        }
    }

    /// A format-8 property.
    pub fn new8(type_: u32, data: &[u8]) -> Property {
        Property {
            type_,
            format: 8,
            data: data.to_vec(),
        }
    }

    /// The values of a format-32 property.
    pub fn values32(&self) -> Vec<u32> {
        self.data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_ne_bytes(*c))
            .collect()
    }
}

/// One window.
#[derive(Clone, Debug, Default)]
pub struct FakeWindow {
    pub parent: u32,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub override_redirect: bool,
    pub mapped: bool,
    pub input_only: bool,
    /// The event mask the window manager selected on the window.
    pub event_mask: u32,
    /// Created by the window manager (else by a test client).
    pub by_wm: bool,
    pub cursor: u32,
    pub properties: BTreeMap<u32, Property>,
}

/// One request the window manager sent, with its sequence number.
pub struct Recorded {
    pub seq: u64,
    pub request: Request<'static>,
}

/// The server's state, shared with the test.
pub struct ServerState {
    /// Every request in arrival order.
    pub requests: Vec<Recorded>,
    atoms: Vec<String>,
    pub windows: BTreeMap<u32, FakeWindow>,
    /// Selection owners: selection atom -> (owner window, time).
    pub selection_owners: HashMap<u32, (u32, u32)>,
    /// XFIXES SelectSelectionInput: (window, selection, mask).
    pub selection_inputs: Vec<(u32, u32, u32)>,
    /// X-Resource client pids by window.
    pub pids: HashMap<u32, u32>,
    /// The window with the input focus.
    pub focus: u32,
    /// The last request's sequence number.
    pub seq: u64,
    /// The server time in milliseconds.
    pub time: u32,
    /// Waiting for request bytes with none buffered.
    reading: bool,
    /// The window manager closed its end.
    pub disconnected: bool,
    next_client_id: u32,
}

impl ServerState {
    fn new() -> ServerState {
        let mut windows = BTreeMap::new();
        windows.insert(
            ROOT,
            FakeWindow {
                width: 1920,
                height: 1080,
                mapped: true,
                ..FakeWindow::default()
            },
        );
        ServerState {
            requests: Vec::new(),
            atoms: PREDEFINED_ATOMS.iter().map(|s| s.to_string()).collect(),
            windows,
            selection_owners: HashMap::new(),
            selection_inputs: Vec::new(),
            pids: HashMap::new(),
            focus: 0,
            seq: 0,
            time: 1000,
            reading: false,
            disconnected: false,
            next_client_id: CLIENT_ID_BASE,
        }
    }

    /// `InternAtom` without `only_if_exists`.
    pub fn intern(&mut self, name: &str) -> u32 {
        if let Some(i) = self.atoms.iter().position(|a| a == name) {
            return i as u32 + 1;
        }
        self.atoms.push(name.to_string());
        self.atoms.len() as u32
    }

    /// An atom's value if it exists.
    pub fn lookup(&self, name: &str) -> Option<u32> {
        self.atoms
            .iter()
            .position(|a| a == name)
            .map(|i| i as u32 + 1)
    }

    /// An atom's name.
    pub fn atom_name(&self, atom: u32) -> Option<&str> {
        if atom == 0 {
            return None;
        }
        self.atoms.get(atom as usize - 1).map(String::as_str)
    }

    /// A window's property.
    pub fn property(&self, window: u32, property: u32) -> Option<&Property> {
        self.windows.get(&window)?.properties.get(&property)
    }

    /// The requests of one kind, by a matcher.
    pub fn count(&self, pred: impl Fn(&Request<'static>) -> bool) -> usize {
        self.requests.iter().filter(|r| pred(&r.request)).count()
    }

    fn root_mask(&self) -> u32 {
        self.windows.get(&ROOT).map_or(0, |w| w.event_mask)
    }

    fn mask_of(&self, window: u32) -> u32 {
        self.windows.get(&window).map_or(0, |w| w.event_mask)
    }

    fn parent_mask(&self, window: u32) -> u32 {
        self.windows
            .get(&window)
            .map_or(0, |w| self.mask_of(w.parent))
    }

    fn tick(&mut self) -> u32 {
        self.time += 1;
        self.time
    }
}

/// The server's extension table, for x11rb's request parser.
struct Extensions;

impl ExtInfoProvider for Extensions {
    fn get_from_major_opcode(&self, major_opcode: u8) -> Option<(&str, ExtensionInformation)> {
        EXTENSIONS
            .iter()
            .find(|e| e.1 == major_opcode)
            .map(|e| (e.0, info(e)))
    }

    fn get_from_event_code(&self, event_code: u8) -> Option<(&str, ExtensionInformation)> {
        EXTENSIONS
            .iter()
            .find(|e| e.2 != 0 && event_code >= e.2 && event_code < e.2 + 8)
            .map(|e| (e.0, info(e)))
    }

    fn get_from_error_code(&self, error_code: u8) -> Option<(&str, ExtensionInformation)> {
        EXTENSIONS
            .iter()
            .find(|e| e.3 != 0 && error_code >= e.3 && error_code < e.3 + 8)
            .map(|e| (e.0, info(e)))
    }
}

fn info(e: &(&str, u8, u8, u8)) -> ExtensionInformation {
    ExtensionInformation {
        major_opcode: e.1,
        first_event: e.2,
        first_error: e.3,
    }
}

struct Shared {
    state: Mutex<ServerState>,
    changed: Condvar,
    writer: Mutex<UnixStream>,
    /// The server's socket, for the bytes waiting on it.
    probe: UnixStream,
}

/// The fake X server: a thread answering the window manager on one end of
/// a socketpair.
pub struct FakeXServer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl FakeXServer {
    /// Starts the server; the returned descriptor is the window manager's end
    /// (what Xwayland's `-wm` socket is).
    pub fn start() -> (FakeXServer, OwnedFd) {
        let (wm_end, server_end) = UnixStream::pair().expect("socketpair");
        let writer = server_end.try_clone().expect("dup socket");
        let probe = server_end.try_clone().expect("dup socket");
        let shared = Arc::new(Shared {
            state: Mutex::new(ServerState::new()),
            changed: Condvar::new(),
            writer: Mutex::new(writer),
            probe,
        });
        let thread_shared = shared.clone();
        let thread = std::thread::spawn(move || serve(thread_shared, server_end));
        (
            FakeXServer {
                shared,
                thread: Some(thread),
            },
            OwnedFd::from(wm_end),
        )
    }

    /// The server's state.
    pub fn state(&self) -> MutexGuard<'_, ServerState> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until `pred` holds (re-checked after every request), at most
    /// five seconds.
    pub fn wait_for(&self, pred: impl Fn(&ServerState) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = self.state();
        loop {
            if pred(&state) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Waits until the server has handled every request the window manager
    /// has written so far (it waits for bytes with none buffered).
    pub fn wait_idle(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = self.state();
        loop {
            // waiting for bytes with none on the socket: everything written so
            // far has been handled
            if state.disconnected || (state.reading && pending_bytes(&self.shared.probe) == 0) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the fake X server did not become idle"
            );
            state = self
                .shared
                .changed
                .wait_timeout(state, Duration::from_millis(2))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// The atom of `name`, interned on the server.
    pub fn atom(&self, name: &str) -> u32 {
        self.state().intern(name)
    }

    /// Sends a raw 32-byte event with the current sequence number.
    pub fn send_event(&self, event: [u8; 32]) {
        let state = self.state();
        emit(&self.shared, &state, event);
    }

    /// A test client creates a top-level window; the window manager gets
    /// CreateNotify when it selected SubstructureNotify on the root.
    pub fn create_client_window(
        &self,
        x: i16,
        y: i16,
        width: u16,
        height: u16,
        override_redirect: bool,
    ) -> u32 {
        let mut state = self.state();
        let id = state.next_client_id;
        state.next_client_id += 1;
        state.windows.insert(
            id,
            FakeWindow {
                parent: ROOT,
                x,
                y,
                width,
                height,
                override_redirect,
                ..FakeWindow::default()
            },
        );
        if state.root_mask() & u32::from(EventMask::SUBSTRUCTURE_NOTIFY) != 0 {
            let ev = xproto::CreateNotifyEvent {
                response_type: xproto::CREATE_NOTIFY_EVENT,
                sequence: 0,
                parent: ROOT,
                window: id,
                x,
                y,
                width,
                height,
                border_width: 0,
                override_redirect,
            };
            emit(&self.shared, &state, (&ev).into());
        }
        id
    }

    /// A test client sets a property on one of its windows.
    pub fn client_set_property(&self, window: u32, property: u32, value: Property) {
        let mut state = self.state();
        if let Some(w) = state.windows.get_mut(&window) {
            w.properties.insert(property, value);
        }
        property_notify(
            &self.shared,
            &mut state,
            window,
            property,
            xproto::Property::NEW_VALUE,
        );
    }

    /// A test client deletes a property of one of its windows.
    pub fn client_delete_property(&self, window: u32, property: u32) {
        let mut state = self.state();
        let removed = state
            .windows
            .get_mut(&window)
            .and_then(|w| w.properties.remove(&property))
            .is_some();
        if removed {
            property_notify(
                &self.shared,
                &mut state,
                window,
                property,
                xproto::Property::DELETE,
            );
        }
    }

    /// A test client maps a window: MapRequest to the window manager when it
    /// redirects the root's substructure, else the window maps.
    pub fn client_map(&self, window: u32) {
        let mut state = self.state();
        let Some(w) = state.windows.get(&window).cloned() else {
            return;
        };
        if !w.override_redirect
            && state.mask_of(w.parent) & u32::from(EventMask::SUBSTRUCTURE_REDIRECT) != 0
        {
            let ev = xproto::MapRequestEvent {
                response_type: xproto::MAP_REQUEST_EVENT,
                sequence: 0,
                parent: w.parent,
                window,
            };
            emit(&self.shared, &state, (&ev).into());
            return;
        }
        map_window(&self.shared, &mut state, window);
    }

    /// A test client unmaps a window.
    pub fn client_unmap(&self, window: u32) {
        let mut state = self.state();
        let Some(w) = state.windows.get_mut(&window) else {
            return;
        };
        w.mapped = false;
        let parent = w.parent;
        if state.mask_of(parent) & u32::from(EventMask::SUBSTRUCTURE_NOTIFY) != 0 {
            let ev = xproto::UnmapNotifyEvent {
                response_type: xproto::UNMAP_NOTIFY_EVENT,
                sequence: 0,
                event: parent,
                window,
                from_configure: false,
            };
            emit(&self.shared, &state, (&ev).into());
        }
    }

    /// A test client destroys a window.
    pub fn client_destroy(&self, window: u32) {
        let mut state = self.state();
        destroy_window(&self.shared, &mut state, window);
    }

    /// A test client asks to configure a window (ConfigureRequest to the
    /// window manager).
    pub fn client_configure_request(
        &self,
        window: u32,
        value_mask: u16,
        x: i16,
        y: i16,
        width: u16,
        height: u16,
    ) {
        let state = self.state();
        let parent = state.windows.get(&window).map_or(ROOT, |w| w.parent);
        let ev = xproto::ConfigureRequestEvent {
            response_type: xproto::CONFIGURE_REQUEST_EVENT,
            stack_mode: xproto::StackMode::ABOVE,
            sequence: 0,
            parent,
            window,
            sibling: 0,
            x,
            y,
            width,
            height,
            border_width: 0,
            value_mask: value_mask.into(),
        };
        emit(&self.shared, &state, (&ev).into());
    }

    /// A test client sends a format-32 ClientMessage about `window` to the
    /// root (SubstructureRedirect), as EWMH clients do.
    pub fn client_message(&self, window: u32, type_: u32, data: [u32; 5]) {
        let state = self.state();
        let ev = xproto::ClientMessageEvent::new(32, window, type_, data);
        emit(&self.shared, &state, (&ev).into());
    }

    /// The window manager gets FocusIn for `window`.
    pub fn focus_in(&self, window: u32, mode: xproto::NotifyMode, detail: xproto::NotifyDetail) {
        let mut state = self.state();
        state.focus = window;
        let ev = xproto::FocusInEvent {
            response_type: xproto::FOCUS_IN_EVENT,
            detail,
            sequence: 0,
            event: window,
            mode,
        };
        emit(&self.shared, &state, (&ev).into());
    }

    /// A test client becomes the owner of `selection`; the window manager
    /// gets the XFIXES notification if it selected it.
    pub fn client_set_selection_owner(&self, owner: u32, selection: u32) {
        let mut state = self.state();
        set_selection_owner(&self.shared, &mut state, owner, selection, 0);
    }

    /// A test client asks the owner of `selection` to convert it: the window
    /// manager gets SelectionRequest when one of its windows owns it.
    pub fn client_convert_selection(
        &self,
        requestor: u32,
        selection: u32,
        target: u32,
        property: u32,
    ) {
        let mut state = self.state();
        let time = state.tick();
        let Some(&(owner, _)) = state.selection_owners.get(&selection) else {
            return;
        };
        if !state.windows.get(&owner).is_some_and(|w| w.by_wm) {
            return;
        }
        let ev = xproto::SelectionRequestEvent {
            response_type: xproto::SELECTION_REQUEST_EVENT,
            sequence: 0,
            time,
            owner,
            requestor,
            selection,
            target,
            property,
        };
        emit(&self.shared, &state, (&ev).into());
    }

    /// The selection owner answers a conversion: SelectionNotify to the
    /// requestor (the window manager's window).
    pub fn client_selection_notify(
        &self,
        requestor: u32,
        selection: u32,
        target: u32,
        property: u32,
    ) {
        let mut state = self.state();
        let time = state.tick();
        let ev = xproto::SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time,
            requestor,
            selection,
            target,
            property,
        };
        emit(&self.shared, &state, (&ev).into());
    }

    /// The X-Resource pid of the client of `window`.
    pub fn set_pid(&self, window: u32, pid: u32) {
        self.state().pids.insert(window, pid);
    }

    /// Closes the server's end, as when Xwayland dies.
    pub fn disconnect(&self) {
        let writer = self.shared.writer.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writer.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for FakeXServer {
    fn drop(&mut self) {
        self.disconnect();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Writes `event` with the state's current sequence number.
fn emit(shared: &Shared, state: &ServerState, mut event: [u8; 32]) {
    event[2..4].copy_from_slice(&(state.seq as u16).to_ne_bytes());
    let mut writer = shared.writer.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writer.write_all(&event);
}

/// Writes a reply padded to its announced length.
fn write_reply(shared: &Shared, mut bytes: Vec<u8>) {
    let extra = u32::from_ne_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    bytes.resize(32 + 4 * extra, 0);
    let mut writer = shared.writer.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writer.write_all(&bytes);
}

fn words(bytes: usize) -> u32 {
    bytes.div_ceil(4) as u32
}

fn property_notify(
    shared: &Shared,
    state: &mut ServerState,
    window: u32,
    atom: u32,
    kind: xproto::Property,
) {
    if state.mask_of(window) & u32::from(EventMask::PROPERTY_CHANGE) == 0 {
        return;
    }
    let time = state.tick();
    let ev = xproto::PropertyNotifyEvent {
        response_type: xproto::PROPERTY_NOTIFY_EVENT,
        sequence: 0,
        window,
        atom,
        time,
        state: kind,
    };
    emit(shared, state, (&ev).into());
}

fn map_window(shared: &Shared, state: &mut ServerState, window: u32) {
    let Some(w) = state.windows.get_mut(&window) else {
        return;
    };
    if w.mapped {
        return;
    }
    w.mapped = true;
    let (parent, override_redirect) = (w.parent, w.override_redirect);
    if state.mask_of(parent) & u32::from(EventMask::SUBSTRUCTURE_NOTIFY) != 0 {
        let ev = xproto::MapNotifyEvent {
            response_type: xproto::MAP_NOTIFY_EVENT,
            sequence: 0,
            event: parent,
            window,
            override_redirect,
        };
        emit(shared, state, (&ev).into());
    }
}

fn destroy_window(shared: &Shared, state: &mut ServerState, window: u32) {
    let Some(w) = state.windows.remove(&window) else {
        return;
    };
    // selections owned by the window lose their owner
    let owned: Vec<u32> = state
        .selection_owners
        .iter()
        .filter(|(_, (owner, _))| *owner == window)
        .map(|(sel, _)| *sel)
        .collect();
    for sel in owned {
        state.selection_owners.remove(&sel);
    }
    if state.mask_of(w.parent) & u32::from(EventMask::SUBSTRUCTURE_NOTIFY) != 0 {
        let ev = xproto::DestroyNotifyEvent {
            response_type: xproto::DESTROY_NOTIFY_EVENT,
            sequence: 0,
            event: w.parent,
            window,
        };
        emit(shared, state, (&ev).into());
    }
}

fn set_selection_owner(
    shared: &Shared,
    state: &mut ServerState,
    owner: u32,
    selection: u32,
    time: u32,
) {
    let now = state.tick();
    let time = if time == 0 { now } else { time };
    if owner == 0 {
        state.selection_owners.remove(&selection);
    } else {
        state.selection_owners.insert(selection, (owner, time));
    }
    let selectors: Vec<u32> = state
        .selection_inputs
        .iter()
        .filter(|(_, sel, mask)| {
            *sel == selection
                && mask & u32::from(xfixes::SelectionEventMask::SET_SELECTION_OWNER) != 0
        })
        .map(|(w, _, _)| *w)
        .collect();
    for window in selectors {
        let ev = xfixes::SelectionNotifyEvent {
            response_type: EXTENSIONS[0].2 + xfixes::SELECTION_NOTIFY_EVENT,
            subtype: xfixes::SelectionEvent::SET_SELECTION_OWNER,
            sequence: 0,
            window,
            owner,
            selection,
            timestamp: now,
            selection_timestamp: time,
        };
        emit(shared, state, (&ev).into());
    }
}

/// The server loop: the setup, then one request at a time.
fn serve(shared: Arc<Shared>, mut stream: UnixStream) {
    if !setup(&shared, &mut stream) {
        finish(&shared);
        return;
    }
    loop {
        {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.reading = pending_bytes(&stream) == 0;
            shared.changed.notify_all();
        }
        let mut header = [0u8; 4];
        if stream.read_exact(&mut header).is_err() {
            break;
        }
        {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.reading = false;
        }
        let length = u16::from_ne_bytes([header[2], header[3]]) as usize;
        if length == 0 {
            // BIG-REQUESTS is not offered
            break;
        }
        let mut body = vec![0u8; length * 4 - 4];
        if stream.read_exact(&mut body).is_err() {
            break;
        }
        handle(&shared, header, &body);
        shared.changed.notify_all();
    }
    finish(&shared);
}

fn finish(shared: &Shared) {
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.disconnected = true;
    state.reading = false;
    shared.changed.notify_all();
}

fn pending_bytes(stream: &UnixStream) -> usize {
    rustix::io::ioctl_fionread(stream).map_or(0, |n| n as usize)
}

/// The connection setup: one screen with depths 24 and 32.
fn setup(shared: &Shared, stream: &mut UnixStream) -> bool {
    let mut head = [0u8; 12];
    if stream.read_exact(&mut head).is_err() {
        return false;
    }
    let n = u16::from_ne_bytes([head[6], head[7]]) as usize;
    let d = u16::from_ne_bytes([head[8], head[9]]) as usize;
    let mut auth = vec![0u8; n.div_ceil(4) * 4 + d.div_ceil(4) * 4];
    if stream.read_exact(&mut auth).is_err() {
        return false;
    }

    let visual = |id| xproto::Visualtype {
        visual_id: id,
        class: xproto::VisualClass::TRUE_COLOR,
        bits_per_rgb_value: 8,
        colormap_entries: 256,
        red_mask: 0x00ff_0000,
        green_mask: 0x0000_ff00,
        blue_mask: 0x0000_00ff,
    };
    let mut setup = xproto::Setup {
        status: 1,
        protocol_major_version: 11,
        protocol_minor_version: 0,
        length: 0,
        release_number: 1,
        resource_id_base: RESOURCE_ID_BASE,
        resource_id_mask: RESOURCE_ID_MASK,
        motion_buffer_size: 0,
        maximum_request_length: 65535,
        image_byte_order: xproto::ImageOrder::LSB_FIRST,
        bitmap_format_bit_order: xproto::ImageOrder::LSB_FIRST,
        bitmap_format_scanline_unit: 32,
        bitmap_format_scanline_pad: 32,
        min_keycode: 8,
        max_keycode: 255,
        vendor: b"HyperWM test server".to_vec(),
        pixmap_formats: vec![
            xproto::Format {
                depth: 24,
                bits_per_pixel: 32,
                scanline_pad: 32,
            },
            xproto::Format {
                depth: 32,
                bits_per_pixel: 32,
                scanline_pad: 32,
            },
        ],
        roots: vec![xproto::Screen {
            root: ROOT,
            default_colormap: DEFAULT_COLORMAP,
            white_pixel: 0x00ff_ffff,
            black_pixel: 0,
            current_input_masks: EventMask::NO_EVENT,
            width_in_pixels: 1920,
            height_in_pixels: 1080,
            width_in_millimeters: 508,
            height_in_millimeters: 285,
            min_installed_maps: 1,
            max_installed_maps: 1,
            root_visual: ROOT_VISUAL,
            backing_stores: xproto::BackingStore::NOT_USEFUL,
            save_unders: false,
            root_depth: 24,
            allowed_depths: vec![
                xproto::Depth {
                    depth: 24,
                    visuals: vec![visual(ROOT_VISUAL)],
                },
                xproto::Depth {
                    depth: 32,
                    visuals: vec![visual(ARGB_VISUAL)],
                },
            ],
        }],
    };
    let bytes = setup.serialize();
    setup.length = ((bytes.len() - 8) / 4) as u16;
    let bytes = setup.serialize();
    let mut writer = shared.writer.lock().unwrap_or_else(|e| e.into_inner());
    writer.write_all(&bytes).is_ok()
}

fn error_reply(shared: &Shared, code: u8, seq: u64, major: u8, minor: u16) {
    let mut e = [0u8; 32];
    e[0] = 0;
    e[1] = code;
    e[2..4].copy_from_slice(&(seq as u16).to_ne_bytes());
    e[8..10].copy_from_slice(&minor.to_ne_bytes());
    e[10] = major;
    let mut writer = shared.writer.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writer.write_all(&e);
}

/// Handles one request.
fn handle(shared: &Shared, header: [u8; 4], body: &[u8]) {
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.seq += 1;
    let seq = state.seq;
    let s16 = seq as u16;
    let request_header = RequestHeader {
        major_opcode: header[0],
        minor_opcode: header[1],
        remaining_length: (body.len() / 4) as u32,
    };
    let mut fds = Vec::new();
    let request = match Request::parse(request_header, body, &mut fds, &Extensions) {
        Ok(r) => r.into_owned(),
        Err(_) => {
            // BadImplementation for anything the parser does not know
            error_reply(shared, 17, seq, header[0], u16::from(header[1]));
            return;
        }
    };

    match &request {
        Request::QueryExtension(r) => {
            let name = String::from_utf8_lossy(&r.name).into_owned();
            let ext = EXTENSIONS.iter().find(|e| e.0 == name);
            let reply = xproto::QueryExtensionReply {
                sequence: s16,
                length: 0,
                present: ext.is_some(),
                major_opcode: ext.map_or(0, |e| e.1),
                first_event: ext.map_or(0, |e| e.2),
                first_error: ext.map_or(0, |e| e.3),
            };
            write_reply(shared, reply.serialize().to_vec());
        }
        Request::InternAtom(r) => {
            let name = String::from_utf8_lossy(&r.name).into_owned();
            let atom = if r.only_if_exists {
                state.lookup(&name).unwrap_or(0)
            } else {
                state.intern(&name)
            };
            let reply = xproto::InternAtomReply {
                sequence: s16,
                length: 0,
                atom,
            };
            write_reply(shared, reply.serialize().to_vec());
        }
        Request::GetAtomName(r) => match state.atom_name(r.atom).map(str::to_string) {
            Some(name) => {
                // the name follows the 32 fixed bytes
                let reply = xproto::GetAtomNameReply {
                    sequence: s16,
                    length: words(name.len()),
                    name: name.into_bytes(),
                };
                write_reply(shared, reply.serialize());
            }
            None => error_reply(shared, 5, seq, header[0], 0),
        },
        Request::GetInputFocus(_) => {
            let reply = xproto::GetInputFocusReply {
                revert_to: xproto::InputFocus::POINTER_ROOT,
                sequence: s16,
                length: 0,
                focus: state.focus,
            };
            write_reply(shared, reply.serialize().to_vec());
        }
        Request::GetProperty(r) => {
            let (delete, window, prop, type_, offset, length) = (
                r.delete,
                r.window,
                r.property,
                r.type_,
                r.long_offset,
                r.long_length,
            );
            if !state.windows.contains_key(&window) {
                error_reply(shared, 3, seq, header[0], 0);
                return;
            }
            let reply = match state.property(window, prop).cloned() {
                None => xproto::GetPropertyReply {
                    format: 0,
                    sequence: s16,
                    length: 0,
                    type_: 0,
                    bytes_after: 0,
                    value_len: 0,
                    value: Vec::new(),
                },
                Some(p) if type_ != 0 && type_ != p.type_ => xproto::GetPropertyReply {
                    format: p.format,
                    sequence: s16,
                    length: 0,
                    type_: p.type_,
                    bytes_after: p.data.len() as u32,
                    value_len: 0,
                    value: Vec::new(),
                },
                Some(p) => {
                    let n = p.data.len();
                    let i = (4 * offset as usize).min(n);
                    let t = n - i;
                    let l = t.min(4 * length as usize);
                    let a = n - (i + l);
                    let unit = usize::from(p.format / 8).max(1);
                    let value = p.data[i..i + l].to_vec();
                    if delete && a == 0 {
                        if let Some(w) = state.windows.get_mut(&window) {
                            w.properties.remove(&prop);
                        }
                        property_notify(shared, &mut state, window, prop, xproto::Property::DELETE);
                    }
                    xproto::GetPropertyReply {
                        format: p.format,
                        sequence: s16,
                        length: words(value.len()),
                        type_: p.type_,
                        bytes_after: a as u32,
                        value_len: (value.len() / unit) as u32,
                        value,
                    }
                }
            };
            write_reply(shared, reply.serialize());
        }
        Request::ListProperties(r) => {
            let atoms: Vec<u32> = state
                .windows
                .get(&r.window)
                .map(|w| w.properties.keys().copied().collect())
                .unwrap_or_default();
            let reply = xproto::ListPropertiesReply {
                sequence: s16,
                length: atoms.len() as u32,
                atoms,
            };
            write_reply(shared, reply.serialize());
        }
        Request::ChangeProperty(r) => {
            let (window, prop, mode) = (r.window, r.property, r.mode);
            let new = Property {
                type_: r.type_,
                format: r.format,
                data: r.data.to_vec(),
            };
            if let Some(w) = state.windows.get_mut(&window) {
                match (mode, w.properties.get_mut(&prop)) {
                    (xproto::PropMode::APPEND, Some(old)) => old.data.extend_from_slice(&new.data),
                    (xproto::PropMode::PREPEND, Some(old)) => {
                        let mut data = new.data.clone();
                        data.extend_from_slice(&old.data);
                        old.data = data;
                    }
                    _ => {
                        w.properties.insert(prop, new);
                    }
                }
                property_notify(
                    shared,
                    &mut state,
                    window,
                    prop,
                    xproto::Property::NEW_VALUE,
                );
            } else {
                error_reply(shared, 3, seq, header[0], 0);
            }
        }
        Request::DeleteProperty(r) => {
            let (window, prop) = (r.window, r.property);
            let removed = state
                .windows
                .get_mut(&window)
                .and_then(|w| w.properties.remove(&prop))
                .is_some();
            if removed {
                property_notify(shared, &mut state, window, prop, xproto::Property::DELETE);
            }
        }
        Request::CreateWindow(r) => {
            let window = FakeWindow {
                parent: r.parent,
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
                override_redirect: r.value_list.override_redirect.unwrap_or(0) != 0,
                mapped: false,
                input_only: r.class == xproto::WindowClass::INPUT_ONLY,
                event_mask: r.value_list.event_mask.map_or(0, u32::from),
                by_wm: true,
                cursor: r.value_list.cursor.unwrap_or(0),
                properties: BTreeMap::new(),
            };
            let (wid, parent, x, y, width, height, or) = (
                r.wid,
                r.parent,
                r.x,
                r.y,
                r.width,
                r.height,
                window.override_redirect,
            );
            state.windows.insert(wid, window);
            if state.mask_of(parent) & u32::from(EventMask::SUBSTRUCTURE_NOTIFY) != 0 {
                let ev = xproto::CreateNotifyEvent {
                    response_type: xproto::CREATE_NOTIFY_EVENT,
                    sequence: 0,
                    parent,
                    window: wid,
                    x,
                    y,
                    width,
                    height,
                    border_width: 0,
                    override_redirect: or,
                };
                emit(shared, &state, (&ev).into());
            }
        }
        Request::DestroyWindow(r) => {
            let window = r.window;
            destroy_window(shared, &mut state, window);
        }
        Request::ChangeWindowAttributes(r) => {
            let window = r.window;
            if let Some(w) = state.windows.get_mut(&window) {
                if let Some(mask) = r.value_list.event_mask {
                    w.event_mask = u32::from(mask);
                }
                if let Some(cursor) = r.value_list.cursor {
                    w.cursor = cursor;
                }
            }
        }
        Request::MapWindow(r) => {
            let window = r.window;
            map_window(shared, &mut state, window);
        }
        Request::ConfigureWindow(r) => {
            let window = r.window;
            let values = *r.value_list;
            let notify = state.parent_mask(window) & u32::from(EventMask::SUBSTRUCTURE_NOTIFY) != 0;
            if let Some(w) = state.windows.get_mut(&window) {
                let old = (w.x, w.y, w.width, w.height);
                if let Some(x) = values.x {
                    w.x = x as i16;
                }
                if let Some(y) = values.y {
                    w.y = y as i16;
                }
                if let Some(width) = values.width {
                    w.width = width as u16;
                }
                if let Some(height) = values.height {
                    w.height = height as u16;
                }
                let new = (w.x, w.y, w.width, w.height);
                let (parent, or) = (w.parent, w.override_redirect);
                if notify && (old != new || values.stack_mode.is_some()) {
                    let ev = xproto::ConfigureNotifyEvent {
                        response_type: xproto::CONFIGURE_NOTIFY_EVENT,
                        sequence: 0,
                        event: parent,
                        window,
                        above_sibling: 0,
                        x: new.0,
                        y: new.1,
                        width: new.2,
                        height: new.3,
                        border_width: 0,
                        override_redirect: or,
                    };
                    emit(shared, &state, (&ev).into());
                }
            }
        }
        Request::SetInputFocus(r) => {
            state.focus = r.focus;
        }
        Request::SetSelectionOwner(r) => {
            let (owner, selection, time) = (r.owner, r.selection, r.time);
            set_selection_owner(shared, &mut state, owner, selection, time);
        }
        Request::KillClient(r) => {
            let resource = r.resource;
            destroy_window(shared, &mut state, resource);
        }
        Request::XfixesQueryVersion(_) => {
            let reply = xfixes::QueryVersionReply {
                sequence: s16,
                length: 0,
                major_version: XFIXES_VERSION.0,
                minor_version: XFIXES_VERSION.1,
            };
            write_reply(shared, reply.serialize().to_vec());
        }
        Request::XfixesSelectSelectionInput(r) => {
            let (window, selection, mask) = (r.window, r.selection, u32::from(r.event_mask));
            state
                .selection_inputs
                .retain(|(w, s, _)| !(*w == window && *s == selection));
            state.selection_inputs.push((window, selection, mask));
        }
        Request::RenderQueryPictFormats(_) => {
            let direct = render::Directformat {
                red_shift: 16,
                red_mask: 0xff,
                green_shift: 8,
                green_mask: 0xff,
                blue_shift: 0,
                blue_mask: 0xff,
                alpha_shift: 24,
                alpha_mask: 0xff,
            };
            let mut reply = render::QueryPictFormatsReply {
                sequence: s16,
                length: 0,
                num_depths: 0,
                num_visuals: 0,
                formats: vec![
                    render::Pictforminfo {
                        id: RGB24_PICT_FORMAT,
                        type_: render::PictType::DIRECT,
                        depth: 24,
                        direct: render::Directformat {
                            alpha_mask: 0,
                            alpha_shift: 0,
                            ..direct
                        },
                        colormap: 0,
                    },
                    render::Pictforminfo {
                        id: ARGB32_PICT_FORMAT,
                        type_: render::PictType::DIRECT,
                        depth: 32,
                        direct,
                        colormap: 0,
                    },
                ],
                screens: Vec::new(),
                subpixels: Vec::new(),
            };
            let bytes = reply.serialize();
            reply.length = ((bytes.len() - 32) / 4) as u32;
            write_reply(shared, reply.serialize());
        }
        Request::ResQueryVersion(_) => {
            let reply = res::QueryVersionReply {
                sequence: s16,
                length: 0,
                server_major: RES_VERSION.0,
                server_minor: RES_VERSION.1,
            };
            write_reply(shared, reply.serialize().to_vec());
        }
        Request::ResQueryClientIds(r) => {
            let mut ids = Vec::new();
            for spec in r.specs.iter() {
                if let Some(pid) = state.pids.get(&spec.client) {
                    ids.push(res::ClientIdValue {
                        spec: res::ClientIdSpec {
                            client: spec.client,
                            mask: res::ClientIdMask::LOCAL_CLIENT_PID,
                        },
                        value: vec![*pid],
                    });
                }
            }
            let mut reply = res::QueryClientIdsReply {
                sequence: s16,
                length: 0,
                ids,
            };
            let bytes = reply.serialize();
            reply.length = ((bytes.len() - 32) / 4) as u32;
            write_reply(shared, reply.serialize());
        }
        _ => {}
    }

    state.requests.push(Recorded { seq, request });
}

/// Decodes a 32-byte event the window manager sent with SendEvent.
pub fn parse_sent_event<E: TryParse>(event: &[u8; 32]) -> Option<E> {
    E::try_parse(event).ok().map(|(e, _)| e)
}
