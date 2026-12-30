// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client for `xdg_activation_v1`: two toplevels, a source
//! (`xdg-activation-source`) and a target (`xdg-activation-target`), and a
//! command that asks the compositor to activate the target with an
//! activation token.
//!
//! Standard output:
//!
//! * `ready` once both windows were configured and committed;
//! * `button <serial>` for every left button press on the source window (the
//!   serial is the one a token may refer to);
//! * `activated <id> empty=<0|1>` after the `activate` request of command
//!   `<id>` went through a Wayland round trip (`empty=1` when the compositor
//!   answered the token request with an empty token).
//!
//! Standard input:
//!
//! * `activate <id> missing` requests a token without a serial;
//! * `activate <id> serial <serial>` requests a token tied to a button serial
//!   of the seat;
//! * `workspaces <id>` answers `workspaces <id> <name>:urgent=<0|1>,...` after
//!   a Wayland round trip: the workspaces of `ext_workspace_manager_v1` with
//!   the urgent state the compositor has announced for each one (the state
//!   becomes valid with the `done` event that follows it), or
//!   `workspaces <id> unavailable` when the global is missing;
//! * `exit` quits.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use hyperwm_acceptance_client_suites_c::clientkit::{
    Globals, PlainWindow, WindowSpec, connect, serve,
};
use hyperwm_acceptance_wl::client::ext_workspace_v1::{
    CcExtWorkspaceHandleV1, CcExtWorkspaceManagerV1, ExtWorkspaceHandleV1State,
};
use hyperwm_acceptance_wl::client::wayland::{
    CcWlCallback, CcWlPointer, CcWlSeat, WlPointerButtonState, WlSeatCapability,
};
use hyperwm_acceptance_wl::client::xdg_activation_v1::{CcXdgActivationTokenV1, CcXdgActivationV1};
use hyperwm_acceptance_wl::{Flow, Sp, Wl, bind, emit};

const NAME: &str = "hyperwm-test-activation";
const SOURCE: &str = "xdg-activation-source";
const TARGET: &str = "xdg-activation-target";
/// `BTN_LEFT` of the evdev interface.
const BTN_LEFT: u32 = 0x110;
const WINDOW_SIZE: (i32, i32) = (320, 240);

/// One `activate` command waiting for its turn.
#[derive(Clone, Copy)]
struct Request {
    id: u32,
    serial: Option<u32>,
}

/// What the compositor announced about one workspace. The pending state
/// becomes the current one with the manager's `done` event.
#[derive(Default)]
struct WorkspaceInfo {
    name: RefCell<String>,
    pending: Cell<u32>,
    current: Cell<u32>,
    removed: Cell<bool>,
}

/// The workspaces the compositor announced through `ext_workspace_v1`.
#[derive(Default)]
struct Workspaces {
    available: Cell<bool>,
    list: RefCell<Vec<Rc<WorkspaceInfo>>>,
    /// Keeps the handles (and the callbacks of pending queries) alive.
    handles: RefCell<Vec<Sp<CcExtWorkspaceHandleV1>>>,
    callbacks: RefCell<Vec<Sp<CcWlCallback>>>,
}

impl Workspaces {
    /// `name:urgent=<0|1>` for every live workspace, comma separated.
    fn report(&self) -> String {
        let urgent = ExtWorkspaceHandleV1State::URGENT.0;
        self.list
            .borrow()
            .iter()
            .filter(|w| !w.removed.get())
            .map(|w| {
                format!(
                    "{}:urgent={}",
                    w.name.borrow(),
                    u8::from(w.current.get() & urgent != 0)
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Follows the workspace manager: names, and states applied on `done`.
fn watch_workspaces(manager: &Sp<CcExtWorkspaceManagerV1>, workspaces: &Rc<Workspaces>) {
    let announced = workspaces.clone();
    manager.set_workspace(move |_, proxy| {
        let info = Rc::new(WorkspaceInfo::default());
        let handle = CcExtWorkspaceHandleV1::new(proxy.clone());
        let named = info.clone();
        handle.set_name(move |_, name| *named.name.borrow_mut() = name.to_owned());
        let stated = info.clone();
        handle.set_state(move |_, state| stated.pending.set(state.0));
        let removed = info.clone();
        handle.set_removed(move |_| removed.removed.set(true));
        announced.list.borrow_mut().push(info);
        announced.handles.borrow_mut().push(handle);
    });
    let applied = workspaces.clone();
    manager.set_done(move |_| {
        for workspace in applied.list.borrow().iter() {
            workspace.current.set(workspace.pending.get());
        }
    });
    manager.set_finished(|_| {});
}

/// State shared by the handlers of the client.
#[derive(Default)]
struct Shared {
    requests: RefCell<VecDeque<Request>>,
    ready: Cell<bool>,
    source_configured: Cell<bool>,
    target_configured: Cell<bool>,
    pointer_on_source: Cell<bool>,
    /// The request whose token has not been answered yet.
    busy: Cell<bool>,
}

fn window(
    globals: &Globals,
    shared: &Rc<Shared>,
    app_id: &'static str,
) -> Result<PlainWindow, String> {
    let marker = shared.clone();
    PlainWindow::new(
        globals,
        WindowSpec {
            app_id: app_id.to_owned(),
            title: app_id.to_owned(),
            size: WINDOW_SIZE,
            color: 0xff00_0000,
            on_configure: None,
            on_committed: Some(Box::new(move |_, _| {
                if app_id == SOURCE {
                    marker.source_configured.set(true);
                } else {
                    marker.target_configured.set(true);
                }
                if !marker.ready.get()
                    && marker.source_configured.get()
                    && marker.target_configured.get()
                {
                    marker.ready.set(true);
                    emit("ready");
                }
            })),
        },
        |_| {},
    )
    .ok_or_else(|| format!("cannot create the window {app_id}"))
}

/// Follows the seat's pointer: reports left button presses on the source.
fn watch_pointer(seat: &Sp<CcWlSeat>, shared: &Rc<Shared>, source_surface_id: u32) {
    let pointer: Rc<RefCell<Option<Sp<CcWlPointer>>>> = Rc::default();
    let shared = shared.clone();
    seat.set_capabilities(move |seat, caps| {
        if !caps.contains(WlSeatCapability::POINTER) {
            pointer.borrow_mut().take();
            shared.pointer_on_source.set(false);
            return;
        }
        if pointer.borrow().is_some() {
            return;
        }
        let Some(proxy) = seat.send_get_pointer() else {
            eprintln!("{NAME}: cannot create the pointer");
            return;
        };
        let new_pointer = CcWlPointer::new(proxy);
        let on_enter = shared.clone();
        new_pointer.set_enter(move |_, _serial, surface, _x, _y| {
            on_enter
                .pointer_on_source
                .set(surface.is_some_and(|s| s.id() == source_surface_id));
        });
        let on_leave = shared.clone();
        new_pointer.set_leave(move |_, _serial, _surface| on_leave.pointer_on_source.set(false));
        let on_button = shared.clone();
        new_pointer.set_button(move |_, serial, _time, button, state| {
            if on_button.pointer_on_source.get()
                && button == BTN_LEFT
                && state == WlPointerButtonState::PRESSED
            {
                emit(&format!("button {serial}"));
            }
        });
        *pointer.borrow_mut() = Some(new_pointer);
    });
}

/// Starts the next queued request: asks for a token and, when the compositor
/// answers, activates the target with it.
struct Activator {
    activation: Sp<CcXdgActivationV1>,
    seat: Sp<CcWlSeat>,
    target_surface: Sp<hyperwm_acceptance_wl::client::wayland::CcWlSurface>,
    wl_display: Sp<hyperwm_acceptance_wl::client::wayland::CcWlDisplay>,
    shared: Rc<Shared>,
    /// Objects of the request in flight; dropped when it finished.
    in_flight: RefCell<Vec<Box<dyn std::any::Any>>>,
    finished: Rc<Cell<bool>>,
}

impl Activator {
    fn advance(&self) {
        if self.finished.replace(false) {
            self.in_flight.borrow_mut().clear();
            self.shared.busy.set(false);
        }
        if !self.shared.ready.get() || self.shared.busy.get() {
            return;
        }
        let Some(request) = self.shared.requests.borrow_mut().pop_front() else {
            return;
        };
        let Some(proxy) = self.activation.send_get_activation_token() else {
            eprintln!("{NAME}: cannot create an activation token");
            return;
        };
        self.shared.busy.set(true);
        let token = CcXdgActivationTokenV1::new(proxy);
        let activation = self.activation.clone();
        let target = self.target_surface.clone();
        let display = self.wl_display.clone();
        let finished = self.finished.clone();
        let keep = Rc::new(RefCell::new(Vec::<Box<dyn std::any::Any>>::new()));
        let keep_in_handler = keep.clone();
        token.set_done(move |_, token| {
            let empty = token.is_empty();
            activation.send_activate(token, &target);
            // The reply follows the round trip of the activate request, so
            // that the compositor has handled it when the test reads it.
            let Some(callback) = display.send_sync().map(CcWlCallback::new) else {
                eprintln!("{NAME}: cannot synchronise after the activation");
                return;
            };
            let id = request.id;
            let done = finished.clone();
            callback.set_done(move |_, _| {
                emit(&format!("activated {id} empty={}", u8::from(empty)));
                done.set(true);
            });
            keep_in_handler.borrow_mut().push(Box::new(callback));
        });
        if let Some(serial) = request.serial {
            token.send_set_serial(serial, &self.seat);
        }
        token.send_commit();
        self.in_flight.borrow_mut().push(Box::new(token));
        self.in_flight.borrow_mut().push(Box::new(keep));
    }
}

/// Answers a `workspaces` query once the compositor has handled everything
/// the client sent before it and the events that this produced have arrived.
fn answer_workspaces(
    id: &str,
    workspaces: &Rc<Workspaces>,
    display: &Sp<hyperwm_acceptance_wl::client::wayland::CcWlDisplay>,
) {
    if !workspaces.available.get() {
        emit(&format!("workspaces {id} unavailable"));
        return;
    }
    let Some(callback) = display.send_sync().map(CcWlCallback::new) else {
        eprintln!("{NAME}: cannot synchronise before the workspace report");
        return;
    };
    let (id, shared) = (id.to_owned(), workspaces.clone());
    callback.set_done(move |_, _| emit(&format!("workspaces {id} {}", shared.report())));
    workspaces.callbacks.borrow_mut().push(callback);
}

fn parse_command(
    line: &str,
    shared: &Shared,
    workspaces: &Rc<Workspaces>,
    display: &Sp<hyperwm_acceptance_wl::client::wayland::CcWlDisplay>,
) -> Flow {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        ["exit"] => Flow::Quit(0),
        ["workspaces", id] => {
            answer_workspaces(id, workspaces, display);
            Flow::Continue
        }
        ["activate", id, "missing"] => match id.parse() {
            Ok(id) => {
                shared
                    .requests
                    .borrow_mut()
                    .push_back(Request { id, serial: None });
                Flow::Continue
            }
            Err(_) => invalid(line),
        },
        ["activate", id, "serial", serial] => match (id.parse(), serial.parse()) {
            (Ok(id), Ok(serial)) => {
                shared.requests.borrow_mut().push_back(Request {
                    id,
                    serial: Some(serial),
                });
                Flow::Continue
            }
            _ => invalid(line),
        },
        _ => invalid(line),
    }
}

fn invalid(line: &str) -> Flow {
    eprintln!("{NAME}: invalid command '{line}'");
    Flow::Quit(1)
}

fn run(wl: &Wl) -> Result<i32, String> {
    let globals = Globals::bind(wl)?;
    let seat = bind!(wl, CcWlSeat, 9).ok_or("the compositor does not announce wl_seat")?;
    let activation = bind!(wl, CcXdgActivationV1, 1)
        .ok_or("the compositor does not announce xdg_activation_v1")?;
    let shared = Rc::new(Shared::default());
    let workspaces = Rc::new(Workspaces::default());
    // Bound for the lifetime of the client; a compositor without the global
    // makes the `workspaces` query answer `unavailable`.
    let manager = bind!(wl, CcExtWorkspaceManagerV1, 1);
    if let Some(manager) = &manager {
        workspaces.available.set(true);
        watch_workspaces(manager, &workspaces);
    }

    let source = window(&globals, &shared, SOURCE)?;
    let target = window(&globals, &shared, TARGET)?;
    let source_id = source
        .surface()
        .proxy()
        .map(|p| p.id())
        .ok_or("the source surface has no proxy")?;
    watch_pointer(&seat, &shared, source_id);

    let activator = Rc::new(Activator {
        activation,
        seat,
        target_surface: target.surface().clone(),
        wl_display: wl.display().clone(),
        shared: shared.clone(),
        in_flight: RefCell::default(),
        finished: Rc::default(),
    });

    let commands = shared.clone();
    let display = wl.display().clone();
    let on_command = activator.clone();
    let after = activator.clone();
    let windows = Rc::new((source, target));
    let watched = windows.clone();
    let code = serve(
        NAME,
        wl,
        move |line| {
            let flow = parse_command(line, &commands, &workspaces, &display);
            on_command.advance();
            flow
        },
        move || {
            after.advance();
            // Closing either window ends the client.
            if watched.0.is_closed() || watched.1.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    );
    drop(windows);
    drop(manager);
    Ok(code)
}

fn main() {
    let code = match connect(NAME).map(|wl| run(&wl)) {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => {
            eprintln!("{NAME}: {message}");
            1
        }
        Err(code) => code,
    };
    std::process::exit(code);
}
