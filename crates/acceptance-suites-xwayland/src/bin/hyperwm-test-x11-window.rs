// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `hyperwm-test-x11-window`: an X11 window that reports what it sees.
//!
//! The display comes only from `DISPLAY`, which must be the absolute path of
//! the X socket of the instance under test (the harness's private socket
//! directory). The client opens that socket itself and never falls back to
//! a default display: x11rb's own lookup would try `/tmp/.X11-unix`, which
//! could be the user's X server.
//!
//! Options: `--class <class>` (WM_CLASS instance and class, default
//! `hyperwm-test-x11-window`), `--title <title>` (default: the class),
//! `--size <W>x<H>` (default 400x300).
//!
//! Events on standard output, one per line: `ready <window>`, `configure <x>
//! <y> <w> <h>`, `focus-in`, `focus-out`, `key <keycode> pressed|released`,
//! `enter <window>`, `net-wm-state <states|->` (`fullscreen`, `focused`,
//! else `atom-<n>`), `close` (WM_DELETE_WINDOW;
//! the client exits), `popup <window>` (an override-redirect window is
//! mapped), `selection-clear <name>`. Windows are printed as `0x<hex>`.
//!
//! Commands on standard input, one per line, each answered by one line:
//! `title <text>` (`ok`), `fullscreen` / `unfullscreen` (`ok`; a
//! `_NET_WM_STATE` request to the window manager), `geometry` (`geometry
//! <x> <y> <w> <h>` in root coordinates), `popup <x> <y> <w>x<h>` (`popup
//! <window>` once mapped: an override-redirect popup menu with the class and
//! title `<class>-popup`), `stacking` (`stacking <window>...`: this client's
//! windows from bottom to top), `set-selection <name> <text>` (`owner <name>
//! self|other|none` after taking the ownership), `get-selection <name>`
//! (`selection <name> <text>` or `selection-failed <name> <reason>`),
//! `owner <name>` (`owner <name> self|other|none`), `quit` (exits). Names are
//! `clipboard` and `primary`.

use std::collections::HashMap;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, NotifyDetail,
    PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
};
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

const NAME: &str = "hyperwm-test-x11-window";
const USAGE: &str = "usage: hyperwm-test-x11-window [--class CLASS] [--title TITLE] [--size WxH]";
/// How long a selection transfer may take.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

type Error = Box<dyn std::error::Error>;

fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

struct Options {
    class: String,
    title: String,
    size: (u16, u16),
}

fn parse_size(text: &str) -> Option<(u16, u16)> {
    let (w, h) = text.split_once(['x', 'X'])?;
    let (w, h) = (w.parse::<u16>().ok()?, h.parse::<u16>().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn parse(args: Vec<String>) -> Result<Options, String> {
    let mut class = NAME.to_string();
    let mut title = None;
    let mut size = (400, 300);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("option {name} needs a value"))
        };
        match name.as_str() {
            "--class" => class = value()?,
            "--title" => title = Some(value()?),
            "--size" => {
                let v = value()?;
                size = parse_size(&v).ok_or_else(|| format!("invalid size {v:?}"))?;
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let title = title.unwrap_or_else(|| class.clone());
    Ok(Options { class, title, size })
}

/// The atoms the client uses.
struct Atoms {
    wm_protocols: u32,
    wm_delete_window: u32,
    net_wm_name: u32,
    net_wm_pid: u32,
    net_wm_state: u32,
    net_wm_state_fullscreen: u32,
    net_wm_state_focused: u32,
    net_wm_window_type: u32,
    net_wm_window_type_popup_menu: u32,
    utf8_string: u32,
    clipboard: u32,
    targets: u32,
    text: u32,
    text_plain_utf8: u32,
    text_plain: u32,
    incr: u32,
    transfer: u32,
}

impl Atoms {
    fn intern(conn: &RustConnection) -> Result<Atoms, Error> {
        let names = [
            "WM_PROTOCOLS",
            "WM_DELETE_WINDOW",
            "_NET_WM_NAME",
            "_NET_WM_PID",
            "_NET_WM_STATE",
            "_NET_WM_STATE_FULLSCREEN",
            "_NET_WM_STATE_FOCUSED",
            "_NET_WM_WINDOW_TYPE",
            "_NET_WM_WINDOW_TYPE_POPUP_MENU",
            "UTF8_STRING",
            "CLIPBOARD",
            "TARGETS",
            "TEXT",
            "text/plain;charset=utf-8",
            "text/plain",
            "INCR",
            "HYPERWM_TEST_TRANSFER",
        ];
        let cookies = names
            .iter()
            .map(|n| conn.intern_atom(false, n.as_bytes()))
            .collect::<Result<Vec<_>, _>>()?;
        let mut atoms = Vec::with_capacity(names.len());
        for cookie in cookies {
            atoms.push(cookie.reply()?.atom);
        }
        Ok(Atoms {
            wm_protocols: atoms[0],
            wm_delete_window: atoms[1],
            net_wm_name: atoms[2],
            net_wm_pid: atoms[3],
            net_wm_state: atoms[4],
            net_wm_state_fullscreen: atoms[5],
            net_wm_state_focused: atoms[6],
            net_wm_window_type: atoms[7],
            net_wm_window_type_popup_menu: atoms[8],
            utf8_string: atoms[9],
            clipboard: atoms[10],
            targets: atoms[11],
            text: atoms[12],
            text_plain_utf8: atoms[13],
            text_plain: atoms[14],
            incr: atoms[15],
            transfer: atoms[16],
        })
    }

    /// The text targets this client serves.
    fn text_targets(&self) -> [u32; 5] {
        [
            self.utf8_string,
            AtomEnum::STRING.into(),
            self.text,
            self.text_plain_utf8,
            self.text_plain,
        ]
    }
}

struct App {
    conn: RustConnection,
    class: String,
    root: u32,
    window: u32,
    atoms: Atoms,
    /// The text of each selection this client owns.
    owned: HashMap<u32, String>,
    popups: Vec<u32>,
    /// Popups created but not yet reported as mapped.
    pending_popups: Vec<u32>,
    mapped: bool,
    closed: bool,
}

/// Connects to the X socket named by `DISPLAY` (an absolute path).
fn connect() -> Result<RustConnection, Error> {
    let display = std::env::var("DISPLAY").map_err(|_| "DISPLAY is not set")?;
    if !display.starts_with('/') {
        return Err(format!(
            "DISPLAY must be the absolute path of the instance's X socket, got {display:?}"
        )
        .into());
    }
    let stream = UnixStream::connect(&display).map_err(|e| format!("{display}: {e}"))?;
    let (stream, _) = DefaultStream::from_unix_stream(stream)?;
    Ok(RustConnection::connect_to_stream(stream, 0)?)
}

impl App {
    fn new(options: &Options) -> Result<App, Error> {
        let conn = connect()?;
        let screen = conn.setup().roots[0].clone();
        let atoms = Atoms::intern(&conn)?;
        let window = conn.generate_id()?;
        let events = EventMask::STRUCTURE_NOTIFY
            | EventMask::FOCUS_CHANGE
            | EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::PROPERTY_CHANGE
            | EventMask::ENTER_WINDOW
            | EventMask::EXPOSURE;
        conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            window,
            screen.root,
            0,
            0,
            options.size.0,
            options.size.1,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux::new()
                .background_pixel(0x0040_80c0)
                .event_mask(events),
        )?;
        let class = format!("{0}\0{0}\0", options.class);
        conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            class.as_bytes(),
        )?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atoms.wm_protocols,
            AtomEnum::ATOM,
            &[atoms.wm_delete_window],
        )?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atoms.net_wm_pid,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        )?;
        // WM_HINTS: the input hint set (the window takes the keyboard focus)
        conn.change_property32(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_HINTS,
            AtomEnum::WM_HINTS,
            &[1, 1, 0, 0, 0, 0, 0, 0, 0],
        )?;
        let app = App {
            conn,
            class: options.class.clone(),
            root: screen.root,
            window,
            atoms,
            owned: HashMap::new(),
            popups: Vec::new(),
            pending_popups: Vec::new(),
            mapped: false,
            closed: false,
        };
        app.set_title(&options.title)?;
        app.conn.map_window(window)?;
        app.conn.flush()?;
        Ok(app)
    }

    fn set_title(&self, title: &str) -> Result<(), Error> {
        self.conn.change_property8(
            PropMode::REPLACE,
            self.window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        )?;
        self.conn.change_property8(
            PropMode::REPLACE,
            self.window,
            self.atoms.net_wm_name,
            self.atoms.utf8_string,
            title.as_bytes(),
        )?;
        Ok(())
    }

    fn selection_atom(&self, name: &str) -> Option<u32> {
        match name {
            "clipboard" => Some(self.atoms.clipboard),
            "primary" => Some(AtomEnum::PRIMARY.into()),
            _ => None,
        }
    }

    fn selection_name(&self, atom: u32) -> String {
        if atom == self.atoms.clipboard {
            "clipboard".into()
        } else if atom == u32::from(AtomEnum::PRIMARY) {
            "primary".into()
        } else {
            format!("atom-{atom}")
        }
    }

    fn owner_text(&self, selection: u32) -> Result<&'static str, Error> {
        let owner = self.conn.get_selection_owner(selection)?.reply()?.owner;
        Ok(if owner == NONE {
            "none"
        } else if owner == self.window {
            "self"
        } else {
            "other"
        })
    }

    /// Waits up to `timeout` until the X socket is readable.
    fn wait_x(&self, timeout: Duration) -> Result<(), Error> {
        let mut fds = [libc::pollfd {
            fd: self.conn.stream().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
        // SAFETY: one valid pollfd structure.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 1, ms) };
        if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }

    /// Handles every event x11rb has read so far.
    fn drain(&mut self) -> Result<(), Error> {
        while let Some(event) = self.conn.poll_for_event()? {
            self.handle(event)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn handle(&mut self, event: Event) -> Result<(), Error> {
        match event {
            Event::ConfigureNotify(e) if e.window == self.window => {
                emit(&format!(
                    "configure {} {} {} {}",
                    e.x, e.y, e.width, e.height
                ));
            }
            Event::MapNotify(e) => {
                if e.window == self.window && !self.mapped {
                    self.mapped = true;
                    emit(&format!("ready 0x{:x}", self.window));
                } else if let Some(i) = self.pending_popups.iter().position(|&p| p == e.window) {
                    self.pending_popups.remove(i);
                    emit(&format!("popup 0x{:x}", e.window));
                }
            }
            Event::FocusIn(e) if e.event == self.window && e.detail != NotifyDetail::POINTER => {
                emit("focus-in");
            }
            Event::FocusOut(e) if e.event == self.window && e.detail != NotifyDetail::POINTER => {
                emit("focus-out");
            }
            Event::KeyPress(e) => emit(&format!("key {} pressed", e.detail)),
            Event::KeyRelease(e) => emit(&format!("key {} released", e.detail)),
            Event::EnterNotify(e) => emit(&format!("enter 0x{:x}", e.event)),
            Event::ClientMessage(e)
                if e.type_ == self.atoms.wm_protocols
                    && e.format == 32
                    && e.data.as_data32()[0] == self.atoms.wm_delete_window =>
            {
                emit("close");
                self.closed = true;
            }
            Event::PropertyNotify(e)
                if e.window == self.window && e.atom == self.atoms.net_wm_state =>
            {
                let reply = self
                    .conn
                    .get_property(
                        false,
                        self.window,
                        self.atoms.net_wm_state,
                        AtomEnum::ATOM,
                        0,
                        64,
                    )?
                    .reply()?;
                let states: Vec<String> = reply
                    .value32()
                    .into_iter()
                    .flatten()
                    .map(|a| {
                        if a == self.atoms.net_wm_state_fullscreen {
                            "fullscreen".to_string()
                        } else if a == self.atoms.net_wm_state_focused {
                            "focused".to_string()
                        } else {
                            format!("atom-{a}")
                        }
                    })
                    .collect();
                if states.is_empty() {
                    emit("net-wm-state -");
                } else {
                    emit(&format!("net-wm-state {}", states.join(",")));
                }
            }
            Event::SelectionRequest(e) => self.serve(&e)?,
            Event::SelectionClear(e) if e.owner == self.window => {
                self.owned.remove(&e.selection);
                emit(&format!(
                    "selection-clear {}",
                    self.selection_name(e.selection)
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// Answers a request for a selection this client owns.
    fn serve(&mut self, e: &SelectionRequestEvent) -> Result<(), Error> {
        // obsolete requestors leave the property empty: use the target
        let property = if e.property == NONE {
            e.target
        } else {
            e.property
        };
        let mut answered = NONE;
        if let Some(text) = self.owned.get(&e.selection) {
            let text_targets = self.atoms.text_targets();
            if e.target == self.atoms.targets {
                let mut targets = vec![self.atoms.targets];
                targets.extend_from_slice(&text_targets);
                self.conn.change_property32(
                    PropMode::REPLACE,
                    e.requestor,
                    property,
                    AtomEnum::ATOM,
                    &targets,
                )?;
                answered = property;
            } else if text_targets.contains(&e.target) {
                let kind = if e.target == self.atoms.text {
                    self.atoms.utf8_string
                } else {
                    e.target
                };
                self.conn.change_property8(
                    PropMode::REPLACE,
                    e.requestor,
                    property,
                    kind,
                    text.as_bytes(),
                )?;
                answered = property;
            }
        }
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: answered,
        };
        self.conn
            .send_event(false, e.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Converts the selection to UTF8_STRING and returns the text.
    fn get_selection(&mut self, selection: u32) -> Result<Result<String, String>, Error> {
        let property = self.atoms.transfer;
        self.conn.delete_property(self.window, property)?;
        self.conn.convert_selection(
            self.window,
            selection,
            self.atoms.utf8_string,
            property,
            CURRENT_TIME,
        )?;
        self.conn.flush()?;
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                match event {
                    Event::SelectionNotify(e)
                        if e.requestor == self.window && e.selection == selection =>
                    {
                        if e.property == NONE {
                            return Ok(Err("refused".into()));
                        }
                        let reply = self
                            .conn
                            .get_property(true, self.window, e.property, AtomEnum::ANY, 0, 1 << 20)?
                            .reply()?;
                        self.conn.flush()?;
                        if reply.type_ == self.atoms.incr {
                            return Ok(Err("incremental transfer".into()));
                        }
                        return Ok(Ok(String::from_utf8_lossy(&reply.value).into_owned()));
                    }
                    other => self.handle(other)?,
                }
            }
            self.conn.flush()?;
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Err("timeout".into()));
            }
            self.wait_x(left.min(Duration::from_millis(100)))?;
        }
    }

    fn set_fullscreen(&self, on: bool) -> Result<(), Error> {
        let event = ClientMessageEvent::new(
            32,
            self.window,
            self.atoms.net_wm_state,
            [u32::from(on), self.atoms.net_wm_state_fullscreen, 0, 1, 0],
        );
        self.conn.send_event(
            false,
            self.root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        )?;
        self.conn.flush()?;
        Ok(())
    }

    fn popup(&mut self, x: i16, y: i16, w: u16, h: u16) -> Result<(), Error> {
        let screen_visual = self.conn.setup().roots[0].root_visual;
        let popup = self.conn.generate_id()?;
        self.conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            popup,
            self.root,
            x,
            y,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            screen_visual,
            &CreateWindowAux::new()
                .background_pixel(0x00c0_8040)
                .override_redirect(1)
                .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::ENTER_WINDOW),
        )?;
        // a popup menu with a class and title of its own (`<class>-popup`)
        let name = format!("{}-popup", self.class);
        let class = format!("{name}\0{name}\0");
        self.conn.change_property8(
            PropMode::REPLACE,
            popup,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            class.as_bytes(),
        )?;
        self.conn.change_property8(
            PropMode::REPLACE,
            popup,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            name.as_bytes(),
        )?;
        self.conn.change_property32(
            PropMode::REPLACE,
            popup,
            self.atoms.net_wm_window_type,
            AtomEnum::ATOM,
            &[self.atoms.net_wm_window_type_popup_menu],
        )?;
        self.pending_popups.push(popup);
        self.popups.push(popup);
        self.conn.map_window(popup)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Runs one command; false when the client should exit.
    fn command(&mut self, line: &str) -> Result<bool, Error> {
        let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        match name {
            "quit" => return Ok(false),
            "title" => {
                self.set_title(rest)?;
                self.conn.flush()?;
                emit("ok");
            }
            "fullscreen" => {
                self.set_fullscreen(true)?;
                emit("ok");
            }
            "unfullscreen" => {
                self.set_fullscreen(false)?;
                emit("ok");
            }
            "geometry" => {
                let geometry = self.conn.get_geometry(self.window)?.reply()?;
                let at = self
                    .conn
                    .translate_coordinates(self.window, self.root, 0, 0)?
                    .reply()?;
                emit(&format!(
                    "geometry {} {} {} {}",
                    at.dst_x, at.dst_y, geometry.width, geometry.height
                ));
            }
            "popup" => {
                let words: Vec<&str> = rest.split_whitespace().collect();
                let parsed = match words.as_slice() {
                    [x, y, size] => match (x.parse::<i16>(), y.parse::<i16>(), parse_size(size)) {
                        (Ok(x), Ok(y), Some((w, h))) => Some((x, y, w, h)),
                        _ => None,
                    },
                    _ => None,
                };
                match parsed {
                    Some((x, y, w, h)) => self.popup(x, y, w, h)?,
                    None => emit(&format!("error popup: expected X Y WxH, got {rest:?}")),
                }
            }
            "stacking" => {
                let tree = self.conn.query_tree(self.root)?.reply()?;
                let own: Vec<String> = tree
                    .children
                    .iter()
                    .filter(|w| **w == self.window || self.popups.contains(w))
                    .map(|w| format!("0x{w:x}"))
                    .collect();
                emit(&format!("stacking {}", own.join(" ")));
            }
            "set-selection" => {
                let (which, text) = rest.split_once(' ').unwrap_or((rest, ""));
                match self.selection_atom(which) {
                    Some(selection) => {
                        self.owned.insert(selection, text.to_string());
                        self.conn
                            .set_selection_owner(self.window, selection, CURRENT_TIME)?;
                        self.conn.flush()?;
                        emit(&format!("owner {which} {}", self.owner_text(selection)?));
                    }
                    None => emit(&format!("error unknown selection {which:?}")),
                }
            }
            "get-selection" => match self.selection_atom(rest) {
                Some(selection) => match self.get_selection(selection)? {
                    Ok(text) => emit(&format!("selection {rest} {text}")),
                    Err(reason) => emit(&format!("selection-failed {rest} {reason}")),
                },
                None => emit(&format!("error unknown selection {rest:?}")),
            },
            "owner" => match self.selection_atom(rest) {
                Some(selection) => emit(&format!("owner {rest} {}", self.owner_text(selection)?)),
                None => emit(&format!("error unknown selection {rest:?}")),
            },
            other => emit(&format!("error unknown command {other:?}")),
        }
        Ok(true)
    }
}

/// Reads what standard input has (after a readable poll) and returns the
/// complete lines; `None` at end of input.
fn read_stdin(pending: &mut Vec<u8>) -> Option<Vec<String>> {
    let mut buf = [0u8; 4096];
    // SAFETY: a valid writable buffer of the given length.
    let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
    if n == 0 {
        return None;
    }
    if n > 0 {
        pending.extend_from_slice(&buf[..n as usize]);
    }
    let mut lines = Vec::new();
    while let Some(end) = pending.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = pending.drain(..=end).collect();
        let text = String::from_utf8_lossy(&line).trim_end().to_string();
        if !text.is_empty() {
            lines.push(text);
        }
    }
    Some(lines)
}

fn serve(options: &Options) -> Result<i32, Error> {
    let mut app = App::new(options)?;
    let mut pending = Vec::new();
    let mut stdin_open = true;
    loop {
        app.drain()?;
        if app.closed {
            return Ok(0);
        }
        let mut fds = vec![libc::pollfd {
            fd: app.conn.stream().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if stdin_open {
            fds.push(libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        // SAFETY: valid pollfd structures and their count.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 250) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        if fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0
            && fds[0].revents & libc::POLLIN == 0
        {
            return Err("the X server closed the connection".into());
        }
        if stdin_open && fds[1].revents != 0 {
            match read_stdin(&mut pending) {
                None => stdin_open = false,
                Some(lines) => {
                    for line in lines {
                        if !app.command(&line)? {
                            return Ok(0);
                        }
                    }
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return;
    }
    let options = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{NAME}: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    match serve(&options) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("{NAME}: {e}");
            std::process::exit(1);
        }
    }
}
