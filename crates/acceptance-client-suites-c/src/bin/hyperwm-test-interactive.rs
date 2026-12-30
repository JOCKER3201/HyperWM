// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client for interactive move and resize requests
//! (`xdg_toplevel.move` and `xdg_toplevel.resize`): a window
//! (`xdg-interactive`) that records the pointer events it receives and starts
//! an interactive operation on command.
//!
//! Standard output:
//!
//! * `started` after the first configure was acknowledged;
//! * `button <serial>` for every button press on the window;
//! * `requested move <serial>` and `requested resize <serial> <edge>` after
//!   the request was sent (`<edge>` is the numeric protocol value);
//! * `configure resizing=<0|1>` whenever the resizing state of the window
//!   changes after start-up;
//! * `unknown edge <name>` for an edge name that is not known;
//! * `status leave=<n> motion_after_request=<n> last_button=<serial>
//!   button_presses=<n> resizing=<0|1>` as the answer to `status`.
//!
//! Standard input:
//!
//! * `move` and `resize <edge>` use the serial of the last button press;
//! * `move-serial <serial>` and `resize-serial <serial> <edge>` use the given
//!   serial;
//! * `resize-raw <value>` sends an arbitrary numeric edge (a protocol error
//!   when the value is not a valid edge; the compositor then disconnects the
//!   client);
//! * `status` prints the status line; `exit` quits.
//!
//! Edge names: `none`, `top`, `bottom`, `left`, `right`, `top_left`,
//! `top_right`, `bottom_left`, `bottom_right`. Every request resets the
//! counters of `leave` and `motion_after_request`.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_acceptance_client_suites_c::clientkit::{
    ConfigureHook, ConfigureInfo, Globals, PlainWindow, WindowSpec, connect, serve,
};
use hyperwm_acceptance_wl::client::wayland::{CcWlPointer, CcWlSeat, WlPointerButtonState};
use hyperwm_acceptance_wl::client::xdg_shell::{CcXdgToplevel, XdgToplevelResizeEdge};
use hyperwm_acceptance_wl::{Flow, Sp, Wl, bind, emit};

const NAME: &str = "hyperwm-test-interactive";

#[derive(Default)]
struct Shared {
    started: Cell<bool>,
    resizing: Cell<bool>,
    request_active: Cell<bool>,
    leave_after_request: Cell<u32>,
    motion_after_request: Cell<u32>,
    last_button_serial: Cell<u32>,
    button_presses: Cell<u32>,
}

impl Shared {
    fn begin_request(&self) {
        self.request_active.set(true);
        self.leave_after_request.set(0);
        self.motion_after_request.set(0);
    }
}

fn edge_from_name(name: &str) -> Option<XdgToplevelResizeEdge> {
    Some(match name {
        "none" => XdgToplevelResizeEdge::NONE,
        "top" => XdgToplevelResizeEdge::TOP,
        "bottom" => XdgToplevelResizeEdge::BOTTOM,
        "left" => XdgToplevelResizeEdge::LEFT,
        "right" => XdgToplevelResizeEdge::RIGHT,
        "top_left" => XdgToplevelResizeEdge::TOP_LEFT,
        "top_right" => XdgToplevelResizeEdge::TOP_RIGHT,
        "bottom_left" => XdgToplevelResizeEdge::BOTTOM_LEFT,
        "bottom_right" => XdgToplevelResizeEdge::BOTTOM_RIGHT,
        _ => return None,
    })
}

/// Creates the pointer and counts its events.
fn watch_pointer(seat: &Sp<CcWlSeat>, shared: &Rc<Shared>) -> Option<Sp<CcWlPointer>> {
    let pointer = CcWlPointer::new(seat.send_get_pointer()?);
    // Pointer focus changes go to standard error, which the harness keeps in
    // the test log.
    pointer.set_enter(|_, serial, _surface, x, y| {
        eprintln!(
            "{NAME}: pointer enter, serial {serial}, at {} {}",
            x.to_f64(),
            y.to_f64()
        );
    });
    let on_leave = shared.clone();
    pointer.set_leave(move |_, serial, _surface| {
        eprintln!("{NAME}: pointer leave, serial {serial}");
        if on_leave.request_active.get() {
            on_leave
                .leave_after_request
                .set(on_leave.leave_after_request.get() + 1);
        }
    });
    let on_motion = shared.clone();
    pointer.set_motion(move |_, _time, _x, _y| {
        if on_motion.request_active.get() {
            on_motion
                .motion_after_request
                .set(on_motion.motion_after_request.get() + 1);
        }
    });
    let on_button = shared.clone();
    pointer.set_button(move |_, serial, _time, _button, state| {
        if state != WlPointerButtonState::PRESSED {
            return;
        }
        on_button.last_button_serial.set(serial);
        on_button
            .button_presses
            .set(on_button.button_presses.get() + 1);
        emit(&format!("button {serial}"));
    });
    Some(pointer)
}

fn request_move(shared: &Shared, seat: &CcWlSeat, toplevel: &CcXdgToplevel, serial: u32) {
    shared.begin_request();
    toplevel.send_move(seat, serial);
    emit(&format!("requested move {serial}"));
}

fn request_resize(
    shared: &Shared,
    seat: &CcWlSeat,
    toplevel: &CcXdgToplevel,
    serial: u32,
    edge: XdgToplevelResizeEdge,
) {
    shared.begin_request();
    toplevel.send_resize(seat, serial, edge);
    emit(&format!("requested resize {serial} {}", edge.0));
}

/// Handles one command line.
fn command(line: &str, shared: &Shared, seat: &CcWlSeat, toplevel: &CcXdgToplevel) -> Flow {
    let words: Vec<&str> = line.split_whitespace().collect();
    let last = shared.last_button_serial.get();
    match words.as_slice() {
        ["exit"] => return Flow::Quit(0),
        ["move"] => request_move(shared, seat, toplevel, last),
        ["move-serial", serial] => {
            request_move(shared, seat, toplevel, serial.parse().unwrap_or(0))
        }
        ["resize", edge] => match edge_from_name(edge) {
            Some(edge) => request_resize(shared, seat, toplevel, last, edge),
            None => emit(&format!("unknown edge {edge}")),
        },
        ["resize-serial", serial, edge] => match edge_from_name(edge) {
            Some(edge) => request_resize(shared, seat, toplevel, serial.parse().unwrap_or(0), edge),
            None => emit(&format!("unknown edge {edge}")),
        },
        ["resize-raw", value] => request_resize(
            shared,
            seat,
            toplevel,
            last,
            XdgToplevelResizeEdge(value.parse().unwrap_or(0)),
        ),
        ["status"] => emit(&format!(
            "status leave={} motion_after_request={} last_button={} button_presses={} resizing={}",
            shared.leave_after_request.get(),
            shared.motion_after_request.get(),
            shared.last_button_serial.get(),
            shared.button_presses.get(),
            u8::from(shared.resizing.get()),
        )),
        _ => eprintln!("{NAME}: unknown command '{line}'"),
    }
    Flow::Continue
}

fn run(wl: &Wl) -> Result<i32, String> {
    let globals = Globals::bind(wl)?;
    let seat = bind!(wl, CcWlSeat, 9).ok_or("the compositor does not announce wl_seat")?;
    seat.set_capabilities(|_, caps| eprintln!("{NAME}: seat capabilities {caps:?}"));
    let shared = Rc::new(Shared::default());
    let _pointer = watch_pointer(&seat, &shared).ok_or("cannot create the pointer")?;

    let tracker = shared.clone();
    let on_configure: ConfigureHook = Box::new(move |info: &ConfigureInfo, _| {
        let resizing = info.resizing();
        if tracker.started.get() && resizing != tracker.resizing.get() {
            emit(&format!("configure resizing={}", u8::from(resizing)));
        }
        tracker.resizing.set(resizing);
    });
    let announcer = shared.clone();
    let on_committed: ConfigureHook = Box::new(move |_, _| {
        if !announcer.started.replace(true) {
            emit("started");
        }
    });
    let window = Rc::new(
        PlainWindow::new(
            &globals,
            WindowSpec {
                app_id: "xdg-interactive".to_owned(),
                title: "xdg interactive test client".to_owned(),
                size: (500, 400),
                color: 0xff00_0000,
                on_configure: Some(on_configure),
                on_committed: Some(on_committed),
            },
            |_| {},
        )
        .ok_or("cannot create the window")?,
    );

    let toplevel = window.toplevel().clone();
    let watched = window.clone();
    let state = shared.clone();
    let code = serve(
        NAME,
        wl,
        move |line| command(line, &state, &seat, &toplevel),
        move || {
            if watched.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    );
    drop(window);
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
