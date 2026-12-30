// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`pointer-warp`) that asks the compositor to
//! warp the pointer with `wp_pointer_warp_v1`.
//!
//! Options: `--debug` prints the pointer events on standard error.
//!
//! Standard output: `started` once the window is mapped; `pointer-enter <x>
//! <y>` whenever the pointer enters the window; `parsed request to move to
//! x:<x>, y:<y>` after each warp request was processed by the compositor.
//! Standard input: `warp <x> <y>` (surface-local integer coordinates, sent
//! with the serial of the last pointer enter) and `exit`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_b::clientkit::{connect, finish, quiet_sink, serve};
use hyperwm_acceptance_wl::client::pointer_warp_v1::CcWpPointerWarpV1;
use hyperwm_acceptance_wl::client::wayland::{CcWlPointer, CcWlSeat};
use hyperwm_acceptance_wl::{Fixed, Flow, Toplevel, ToplevelOptions, Wl, bind, emit, fmt_num};

const NAME: &str = "hyperwm-test-pointer-warp";
const STEP: Duration = Duration::from_secs(5);

fn run(wl: &Wl, debug: bool) -> Result<i32, String> {
    let seat = bind!(wl, CcWlSeat, 9).ok_or("the compositor announces no wl_seat")?;
    let warp =
        bind!(wl, CcWpPointerWarpV1, 1).ok_or("the compositor announces no wp_pointer_warp_v1")?;

    // The pointer is requested without waiting for the seat capabilities; the
    // compositor of the test instance always has one.
    let pointer = CcWlPointer::new(
        seat.send_get_pointer()
            .ok_or("wl_seat.get_pointer failed")?,
    );
    let enter_serial = Rc::new(Cell::new(0u32));
    let serial = enter_serial.clone();
    pointer.set_enter(move |_, enter, _, x, y| {
        serial.set(enter);
        emit(&format!(
            "pointer-enter {} {}",
            fmt_num(x.to_f64()),
            fmt_num(y.to_f64())
        ));
        if debug {
            eprintln!("{NAME}: pointer enter, serial {enter}");
        }
    });
    pointer.set_leave(move |_, serial, _| {
        if debug {
            eprintln!("{NAME}: pointer leave, serial {serial}");
        }
    });
    pointer.set_motion(move |_, _, x, y| {
        if debug {
            eprintln!("{NAME}: pointer motion {} {}", x.to_f64(), y.to_f64());
        }
    });

    let window = Rc::new(
        Toplevel::new(
            wl,
            quiet_sink(),
            ToplevelOptions {
                app_id: "pointer-warp".to_owned(),
                title: "pointer-warp test client".to_owned(),
                size: (1280, 720),
                ..ToplevelOptions::default()
            },
        )
        .map_err(|e| format!("cannot create the window: {e}"))?,
    );
    window
        .wait_configured(wl, STEP)
        .map_err(|e| format!("the window was not configured: {e}"))?;
    emit("started");

    let commands = window.clone();
    let closing = window.clone();
    Ok(serve(
        NAME,
        wl,
        move |line| {
            let mut words = line.split_whitespace();
            match words.next() {
                Some("exit") => return Flow::Quit(0),
                Some("warp") => {
                    let x = words.next().and_then(|w| w.parse::<i32>().ok());
                    let y = words.next().and_then(|w| w.parse::<i32>().ok());
                    let (Some(x), Some(y)) = (x, y) else {
                        eprintln!("{NAME}: usage: warp <x> <y>");
                        return Flow::Continue;
                    };
                    warp.send_warp_pointer(
                        commands.surface(),
                        &pointer,
                        Fixed::from_i32(x),
                        Fixed::from_i32(y),
                        enter_serial.get(),
                    );
                    // The compositor has handled the request once the round
                    // trip is over; only then is the reply sent.
                    if let Err(error) = wl.roundtrip(STEP) {
                        eprintln!("{NAME}: round trip failed: {error}");
                        return Flow::Quit(1);
                    }
                    emit(&format!("parsed request to move to x:{x}, y:{y}"));
                }
                Some(other) => eprintln!("{NAME}: unknown command '{other}'"),
                None => {}
            }
            Flow::Continue
        },
        move || {
            if closing.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    ))
}

fn main() {
    let mut debug = false;
    for argument in std::env::args().skip(1) {
        if argument == "--debug" {
            debug = true;
        } else {
            eprintln!("{NAME}: only the \"--debug\" switch is allowed, it turns on debug logs");
        }
    }
    let result = connect(NAME).map(|wl| run(&wl, debug));
    std::process::exit(finish(NAME, result));
}
