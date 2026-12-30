// HyperWM: HyperWM's part of the background state
// (docs/BACKGROUND.md sections 3.1, 3.2, 3.10 and 4). BSD-3-Clause, as the
// rest of the compositor.
//
// Owner (fleet Picture and tools): unit hidden-windows; docs/PICTURE.md
// sections "Hidden windows" and "IPC". The architect fixed the switch and the
// wire formats (docs/PICTURE.md): HyperDE turns the state on and off at run
// time with the socket1 request `background on|off` (no argument: reports
// `on` or `off`), never through dconf; it freezes and thaws a client's
// optional events with `backgroundfreeze <pid> 1|0`. HyperWM reports on
// socket2 `backgroundwindow>>ADDRESS,ENTERED,PID,FREEZABLE,APPID` (ENTERED
// and FREEZABLE are 1 or 0, ADDRESS as in `openwindow`) and
// `backgroundthaw>>PID` when it needs a frozen client thawed (an activation
// or a start request for it). Standalone HyperWM leaves the state off.
//
// What the background state does here:
// - the overview's close button, Clear all, dismissing and Delete send a
//   window to the background while the switch is on (`send_to_background`,
//   called by the overview's glue instead of the close request); off, they
//   close as before;
// - a window in the background is hidden (`hidden_state`), leaves the
//   layouts (its layout target is removed from its space, so a tiled one
//   leaves no hole), stops being fullscreen while there (its mode comes back
//   with it, so a hidden fullscreen window does not make its workspace
//   fullscreen), and leaves the overview's model;
// - it comes back on an activation (`home_manager::bring_back` through the
//   focus gate), with the window open animation;
// - freezing (the optional battery saver for HyperTK apps): HyperWM holds
//   back the configures of a frozen client (frame callbacks, presentation
//   feedback and pings stop already for windows in the background), raises
//   its buffer limit, watches its queue and asks HyperDE to thaw it once the
//   queue passes half of the limit; a thawed client gets its held configures
//   and starts with a fresh count of missed pings.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_wayland_server::Client;

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::window_state::window_state;
use crate::home::hidden_state::{self, HiddenReason};
use crate::ipc::s1::s1::{OutputFormat, Request, Response};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;

/// The buffer limit of a frozen client: 8 MiB, eight times the compositor's
/// default (`compositor.rs` sets 1 MiB for every client).
// docs/BACKGROUND.md section 3.10 asks for a raised limit without a value; 8 MiB leaves the thaw request (at 4 MiB) far from the default disconnect.
pub const FROZEN_MAX_BUFFER_SIZE: usize = 8 * 1024 * 1024;
/// The buffer limit every client has otherwise (`compositor.rs`).
pub const DEFAULT_MAX_BUFFER_SIZE: usize = 1024 * 1024;
/// How often the queues of frozen clients are looked at.
pub const QUEUE_WATCH_INTERVAL: Duration = Duration::from_millis(250);

/// Globals whose events reach every client that binds them, whatever it
/// does: a client bound to one of them is not freezable, since its queue
/// would fill while frozen (docs/BACKGROUND.md section 3.10, "foreign-toplevel,
/// data-control and the like").
pub const BROADCAST_INTERFACES: &[&str] = &[
    "zwlr_foreign_toplevel_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "zwlr_data_control_manager_v1",
    "ext_data_control_manager_v1",
    "zwlr_output_manager_v1",
    "ext_workspace_manager_v1",
    "ext_idle_notifier_v1",
    "hyperwm_toplevel_mapping_manager_v1",
];

/// A client process HyperDE froze.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Frozen {
    pid: i32,
    /// `backgroundthaw` was posted for its queue and not answered yet.
    thaw_asked: bool,
}

thread_local! {
    static BACKGROUND_ENABLED: Cell<bool> = const { Cell::new(false) };
    // The thread-locals below are never dropped at thread exit (docs/CONVENTIONS.md section 5); `reset` empties them at teardown.
    static FROZEN: RefCell<Vec<Frozen>> = const { RefCell::new(Vec::new()) };
    /// Windows whose configure was held back while their client was frozen.
    static HELD_CONFIGURES: RefCell<Vec<WindowWp>> = const { RefCell::new(Vec::new()) };
    /// The fullscreen mode a window had when it entered the background.
    static FULLSCREEN_BEFORE: RefCell<Vec<(WindowWp, FullscreenMode)>> = const { RefCell::new(Vec::new()) };
    /// The queue watch while a client is frozen.
    static WATCH: RefCell<Sp<EventLoopTimer>> = const { RefCell::new(Sp::null()) };
}

/// Whether the background state is on (HyperDE set it; off in standalone
/// HyperWM and after a restart until HyperDE sets it again).
pub fn background_enabled() -> bool {
    BACKGROUND_ENABLED.with(Cell::get)
}

/// Turns the background state on or off. Turning it off only stops new
/// windows from entering it; windows already there stay until they come
/// back.
pub fn set_background_enabled(enabled: bool) {
    BACKGROUND_ENABLED.with(|b| b.set(enabled));
    // The overview's close button, Clear all, dismissing and Delete read the switch when they run
    // (`overview::actions::run`), so the overview needs no refresh.
}

/// A close the user asks the compositor for: a key binding (`killactive`,
/// `closewindow`), the dock, the overview's close button, the touchpad's close
/// gesture, a taskbar through foreign-toplevel, a group bar. While the
/// background state is on, a window that is not a dialog goes to the
/// background instead of getting the close request (docs/BACKGROUND.md
/// section 3.1, decision 4 as extended on 2026-12-29); a dialog, a kiosk
/// program's window and every window while the state is off get the close
/// request. Returns whether the window went to the background. A kill
/// (`killwindow`, `forcekillactive`, a signal) and the session manager's
/// `requestclose` do not come here.
pub fn close_by_user(window: &WindowSp) -> bool {
    if !window.backend().parent().valid() && send_to_background(window) {
        return true;
    }
    window.send_close();
    false
}

/// Sends `window` to the background instead of closing it (every close the
/// user asks the compositor for, through [`close_by_user`]; docs/BACKGROUND.md
/// section 3.1). Returns false, and does nothing, when the window should be
/// closed instead: the switch is off (no zram), or the window is a kiosk
/// program's (its kiosk window, a dialog or second window of it, or another
/// window of a process with a kiosk window: such a process is never sent to
/// the background, napped or frozen). A window already there stays.
pub fn send_to_background(window: &WindowSp) -> bool {
    if !background_enabled() || !window.valid() || !window.mapped() {
        return false;
    }
    if crate::kiosk::kiosk_manager::is_kiosk_program_window(window) {
        return false;
    }
    if hidden_state::window_in_background(window) {
        return true;
    }

    // A hidden fullscreen window does not make its workspace fullscreen: its mode comes back with it.
    let fs = fullscreen();
    if fs.is_fullscreen(window) {
        let mode = fs.get_fullscreen_modes(window).internal;
        FULLSCREEN_BEFORE.with(|list| {
            let mut list = list.borrow_mut(); // leaf
            list.retain(|(w, _)| !w.expired() && *w != window.downgrade());
            list.push((window.downgrade(), mode));
        });
        fs.set_fullscreen_mode(window, Some(FullscreenMode::None), None, None);
    }

    // A grouped window leaves its group, which stays in the layout.
    let group = window.grouping().group();
    if group.valid() {
        group.remove(
            window,
            crate::helpers::math::direction::Direction::Default,
            crate::desktop::view::group::RemoveFromGroupReason::Unknown,
        );
    }

    hidden_state::set_reason(window, HiddenReason::Background, true, false);

    // It leaves the layouts: a tiled one leaves no hole.
    if let Some(layout) = crate::layout::layout_manager::G_LAYOUT_MANAGER.try_pin() {
        layout.remove_target(window.layout_target());
    }

    post_window_event(window, true);
    // The shell's dock and settings read `WindowInfo::background` (contract 1.5).
    crate::embed::events::window_changed(window);
    crate::overview::manager::model_changed();
    true
}

/// Brings `window` back from the background: into its workspace's layout,
/// with its fullscreen mode, the window open animation when `animate` and its
/// workspace shows, and `backgroundthaw` first when its client is frozen. On
/// a workspace whose output is home, it goes under the desktop with the
/// others instead of showing.
pub fn leave_background(window: &WindowSp, animate: bool) {
    if !window.valid() || !hidden_state::window_in_background(window) {
        return;
    }

    let pid = window.backend().pid();
    if pid_frozen(pid) {
        request_thaw(pid);
    }

    let home = crate::home::home_manager::home_takes(window);
    if home {
        crate::home::home_manager::adopt(window);
    }

    hidden_state::set_reason(window, HiddenReason::Background, false, false);

    let workspace = window.workspace.get();
    if let Some(layout) = crate::layout::layout_manager::G_LAYOUT_MANAGER.try_pin()
        && workspace.valid()
    {
        layout.new_target(window.layout_target(), workspace.space());
    }

    let mode = FULLSCREEN_BEFORE.with(|list| {
        let mut list = list.borrow_mut(); // leaf
        let mode = list
            .iter()
            .find(|(w, _)| *w == window.downgrade())
            .map(|(_, m)| *m);
        list.retain(|(w, _)| !w.expired() && *w != window.downgrade());
        mode
    });
    if let Some(mode) = mode
        && mode != FullscreenMode::None
    {
        fullscreen().set_fullscreen_mode(window, Some(mode), None, None);
    }

    if animate && !home && workspace.valid() && workspace.visible() {
        crate::home::home_manager::animate_in(window);
    }

    post_window_event(window, false);
    crate::embed::events::window_changed(window);
    crate::overview::manager::model_changed();
}

/// A window unmapped: it leaves the background with it (the event tells
/// HyperDE), and nothing of it is kept.
pub fn window_unmapped(window: &WindowSp) {
    if hidden_state::window_in_background(window) {
        post_window_event(window, false);
    }
    FULLSCREEN_BEFORE.with(|list| {
        list.borrow_mut()
            .retain(|(w, _)| !w.expired() && *w != window.downgrade())
    });
    HELD_CONFIGURES.with(|list| {
        list.borrow_mut()
            .retain(|w| !w.expired() && *w != window.downgrade())
    });
}

/// The Wayland client of `window`, if it has one (Xwayland windows have
/// Xwayland's).
fn client_of(window: &WindowSp) -> Option<Client> {
    let surface = window.wl_surface();
    if !surface.valid() {
        return None;
    }
    let resource = surface.resource();
    if !resource.valid() {
        return None;
    }
    resource.client()
}

/// Whether `client` binds none of [`BROADCAST_INTERFACES`].
pub fn client_freezable(client: &Client) -> bool {
    let mut freezable = true;
    client.for_each_resource(|resource| {
        if BROADCAST_INTERFACES.contains(&resource.interface().name) {
            freezable = false;
            return hyperwm_wayland_server::IterResult::Stop;
        }
        hyperwm_wayland_server::IterResult::Continue
    });
    freezable
}

/// Whether HyperDE may freeze the app of `window`: a Wayland client of its
/// own that binds no broadcast globals. Xwayland windows share Xwayland's
/// connection and are never freezable.
pub fn window_freezable(window: &WindowSp) -> bool {
    if window.backend().is_x11() {
        return false;
    }
    client_of(window).is_some_and(|client| client_freezable(&client))
}

/// The socket2 data of `backgroundwindow`: `ADDRESS,ENTERED,PID,FREEZABLE,APPID`.
pub fn background_window_event_data(
    address: u64,
    entered: bool,
    pid: i32,
    freezable: bool,
    app_id: &str,
) -> String {
    format!(
        "{address:x},{},{pid},{},{app_id}",
        u8::from(entered),
        u8::from(freezable)
    )
}

/// Posts a socket2 event (no socket, no event: tests and early startup).
fn post(event: &str, data: String) {
    if let Some(sock) = crate::ipc::s2::s2::sock().try_pin() {
        sock.post_event(crate::ipc::s2::s2::Event {
            event: event.to_string(),
            data,
        });
    }
}

/// `backgroundwindow` for `window` entering or leaving the background.
fn post_window_event(window: &WindowSp, entered: bool) {
    post(
        "backgroundwindow",
        background_window_event_data(
            window.addr() as u64,
            entered,
            window.backend().pid(),
            window_freezable(window),
            &window.metadata().app_id(),
        ),
    );
}

/// `backgroundthaw>>PID`: HyperWM needs the frozen client `pid` thawed (an
/// activation or a start request for it, or its queue).
pub fn request_thaw(pid: i32) {
    post("backgroundthaw", pid.to_string());
}

/// Whether HyperDE froze the process `pid`.
pub fn pid_frozen(pid: i32) -> bool {
    pid > 0 && FROZEN.with(|f| f.borrow().iter().any(|f| f.pid == pid))
}

/// The Wayland clients of the process `pid`.
fn clients_of_pid(pid: i32) -> Vec<Client> {
    let Some(compositor) = crate::compositor::G_COMPOSITOR.try_pin() else {
        return Vec::new();
    };
    let Some(display) = compositor.wl_display.get() else {
        return Vec::new();
    };
    display
        .get_client_list()
        .into_iter()
        .filter(|c| c.is_alive() && c.get_credentials().0 == pid)
        .collect()
}

/// HyperDE froze (`frozen`) or thawed the process `pid`
/// (`backgroundfreeze <pid> 1|0`): its clients' buffer limit goes up or back,
/// the queue watch runs while any client is frozen, and a thawed client gets
/// its held configures and a fresh count of missed pings.
pub fn set_frozen(pid: i32, frozen: bool) {
    if frozen {
        let added = FROZEN.with(|f| {
            let mut f = f.borrow_mut(); // leaf
            if let Some(entry) = f.iter_mut().find(|e| e.pid == pid) {
                entry.thaw_asked = false;
                false
            } else {
                f.push(Frozen {
                    pid,
                    thaw_asked: false,
                });
                true
            }
        });
        if added {
            for client in clients_of_pid(pid) {
                client.set_max_buffer_size(FROZEN_MAX_BUFFER_SIZE);
            }
        }
        arm_watch();
        return;
    }

    let was = FROZEN.with(|f| {
        let mut f = f.borrow_mut(); // leaf
        let before = f.len();
        f.retain(|e| e.pid != pid);
        before != f.len()
    });
    if !was {
        return;
    }
    restore_limits(pid);

    // A thawed client starts with a fresh count of missed pings.
    if let Some(anr) = crate::managers::anr_manager::G_ANR_MANAGER.try_pin() {
        for data in anr.data() {
            if data.pid == pid {
                data.missed_responses.set(0);
            }
        }
    }

    // The configures held back while it was frozen.
    let held: Vec<WindowSp> = HELD_CONFIGURES.with(|list| {
        let mut list = list.borrow_mut(); // leaf
        let (theirs, rest): (Vec<WindowWp>, Vec<WindowWp>) = list
            .drain(..)
            .filter(|w| !w.expired())
            .partition(|w| w.lock().backend().pid() == pid);
        *list = rest;
        theirs.into_iter().map(|w| w.lock()).collect()
    });
    for window in held {
        if window.valid() && window.mapped() {
            window.send_window_size(true);
        }
    }
}

/// Gives the clients of a thawed `pid` the default buffer limit back once
/// their queue fits it; until then the watch keeps looking.
fn restore_limits(pid: i32) -> bool {
    let mut all = true;
    for client in clients_of_pid(pid) {
        if client.queued_output_size() < DEFAULT_MAX_BUFFER_SIZE {
            client.set_max_buffer_size(DEFAULT_MAX_BUFFER_SIZE);
        } else {
            all = false;
            PENDING_RESTORE.with(|p| {
                let mut p = p.borrow_mut(); // leaf
                if !p.contains(&pid) {
                    p.push(pid);
                }
            });
        }
    }
    if !all {
        arm_watch();
    }
    all
}

thread_local! {
    /// Thawed processes whose clients still have more queued than the default limit.
    static PENDING_RESTORE: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

/// Whether the configure of `window` is held back: its client is frozen
/// (docs/BACKGROUND.md section 3.10). The window gets it when thawed.
pub fn hold_configure(window: &WindowSp) -> bool {
    if !window.valid() || !pid_frozen(window.backend().pid()) {
        return false;
    }
    HELD_CONFIGURES.with(|list| {
        let mut list = list.borrow_mut(); // leaf
        list.retain(|w| !w.expired());
        if !list.contains(&window.downgrade()) {
            list.push(window.downgrade());
        }
    });
    true
}

/// Starts the queue watch, unless it runs.
fn arm_watch() {
    let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() else {
        return;
    };
    let timer = WATCH.with(|w| w.borrow().clone());
    if timer.valid() {
        if !timer.armed() {
            timer.update_timeout(Some(QUEUE_WATCH_INTERVAL));
        }
        return;
    }
    let timer = make_shared(EventLoopTimer::new(
        Some(QUEUE_WATCH_INTERVAL),
        std::rc::Rc::new(|timer: Sp<EventLoopTimer>| {
            if watch_queues() {
                timer.update_timeout(Some(QUEUE_WATCH_INTERVAL));
            }
        }),
    ));
    WATCH.with(|w| *w.borrow_mut() = timer.clone());
    event_loop.add_timer(timer);
}

/// One look at the queues: a frozen client whose queue passed half of its
/// limit gets one `backgroundthaw` (until HyperDE freezes it again); a thawed
/// client whose queue drained gets the default limit back. Returns whether
/// the watch goes on.
pub fn watch_queues() -> bool {
    let frozen: Vec<Frozen> = FROZEN.with(|f| f.borrow().clone());
    for entry in &frozen {
        if entry.thaw_asked {
            continue;
        }
        let over = clients_of_pid(entry.pid)
            .iter()
            .any(|c| c.queued_output_size() > FROZEN_MAX_BUFFER_SIZE / 2);
        if over {
            FROZEN.with(|f| {
                if let Some(e) = f.borrow_mut().iter_mut().find(|e| e.pid == entry.pid) {
                    e.thaw_asked = true;
                }
            });
            request_thaw(entry.pid);
        }
    }

    let pending: Vec<i32> = PENDING_RESTORE.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for pid in pending {
        if !pid_frozen(pid) {
            restore_limits(pid);
        }
    }

    let frozen_left = FROZEN.with(|f| !f.borrow().is_empty());
    let pending_left = PENDING_RESTORE.with(|p| !p.borrow().is_empty());
    frozen_left || pending_left
}

/// The answer to a peer that may not switch the background state or freeze
/// clients ([`may_switch`]).
pub const NOT_THE_SESSION_MANAGER: &str = "permission denied: only the session manager that started HyperWM switches the background state";

/// Whether the socket1 peer with process id `pid` may turn the background
/// state on or off and freeze or thaw clients: HyperDE only, which sets the
/// state at run time (docs/BACKGROUND.md section 4; standalone HyperWM leaves
/// it off, and no stored option or other program turns it on). HyperDE
/// started the compositor, so it is the compositor's process or one of its
/// ancestors; any other peer, and one whose process is unknown (0), may only
/// read the state.
pub fn may_switch(pid: i32) -> bool {
    may_switch_with(pid, std::process::id() as i32, parent_of)
}

/// [`may_switch`] for the process `own` with the parents `parent_of` gives.
pub fn may_switch_with(pid: i32, own: i32, parent_of: impl Fn(i32) -> Option<i32>) -> bool {
    if pid <= 1 {
        return false;
    }
    let mut current = own;
    // A chain of parents is short; the bound keeps a broken one finite.
    for _ in 0..64 {
        if current <= 1 {
            return false;
        }
        if current == pid {
            return true;
        }
        match parent_of(current) {
            Some(parent) => current = parent,
            None => return false,
        }
    }
    false
}

/// The parent of process `pid` (`/proc/<pid>/stat`, the second field after
/// the command name, which may hold spaces and parentheses).
fn parent_of(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The socket1 request `background [on|off]`.
pub fn background_request(request: &Request) -> Response {
    let mut words = request.command.split_whitespace();
    let _name = words.next();
    let arg = words.next();
    if words.next().is_some() {
        return Response::text("invalid arguments: expected background [on|off]");
    }
    match arg {
        None => {
            let enabled = background_enabled();
            Response::text(match request.format {
                OutputFormat::Json => format!("{{\"enabled\": {enabled}}}"),
                OutputFormat::Normal => if enabled { "on" } else { "off" }.to_string(),
            })
        }
        Some("on" | "off") if !may_switch(request.pid) => Response::text(NOT_THE_SESSION_MANAGER),
        Some("on") => {
            set_background_enabled(true);
            Response::text("ok")
        }
        Some("off") => {
            set_background_enabled(false);
            Response::text("ok")
        }
        Some(_) => Response::text("invalid arguments: expected background [on|off]"),
    }
}

/// The socket1 request `backgroundfreeze <pid> 1|0`.
pub fn background_freeze_request(request: &Request) -> Response {
    const USAGE: &str = "invalid arguments: expected backgroundfreeze <pid> 1|0";
    let mut words = request.command.split_whitespace();
    let _name = words.next();
    let (Some(pid), Some(state), None) = (words.next(), words.next(), words.next()) else {
        return Response::text(USAGE);
    };
    let Ok(pid) = pid.parse::<i32>() else {
        return Response::text(USAGE);
    };
    if pid <= 0 || !matches!(state, "1" | "0") {
        return Response::text(USAGE);
    }
    if !may_switch(request.pid) {
        return Response::text(NOT_THE_SESSION_MANAGER);
    }
    match state {
        "1" => set_frozen(pid, true),
        "0" => set_frozen(pid, false),
        _ => return Response::text(USAGE),
    }
    Response::text("ok")
}

/// The windows of process `pid` that are in the background.
pub fn background_windows_of(pid: i32) -> Vec<WindowSp> {
    window_state()
        .windows()
        .into_iter()
        .filter(|w| w.valid() && w.backend().pid() == pid && hidden_state::window_in_background(w))
        .collect()
}

/// Forgets every frozen process, held configure and saved fullscreen mode,
/// stops the queue watch and turns the switch off (the compositor's
/// teardown, tests).
pub fn reset() {
    BACKGROUND_ENABLED.with(|b| b.set(false));
    let frozen = FROZEN.with(|f| std::mem::take(&mut *f.borrow_mut()));
    drop(frozen);
    let held = HELD_CONFIGURES.with(|l| std::mem::take(&mut *l.borrow_mut()));
    drop(held);
    let fs = FULLSCREEN_BEFORE.with(|l| std::mem::take(&mut *l.borrow_mut()));
    drop(fs);
    let pending = PENDING_RESTORE.with(|p| std::mem::take(&mut *p.borrow_mut()));
    drop(pending);
    let timer = WATCH.with(|w| std::mem::replace(&mut *w.borrow_mut(), Sp::null()));
    if timer.valid() {
        timer.cancel();
        if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
            event_loop.remove_timer(timer);
        }
    }
}
