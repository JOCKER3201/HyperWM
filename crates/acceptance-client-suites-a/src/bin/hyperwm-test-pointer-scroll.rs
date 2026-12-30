// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`pointer-scroll`) that remembers the value of
//! the last `wl_pointer.axis` event.
//!
//! Standard output: `started` once the window is mapped; `delta=<value>` with
//! two decimals (or `delta=none` before the first axis event) as the answer to
//! `get`. Standard input: `get`, `exit`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_a::clientkit::{connect, quiet_sink, serve};
use hyperwm_acceptance_wl::client::wayland::{CcWlPointer, CcWlSeat};
use hyperwm_acceptance_wl::{Flow, Toplevel, ToplevelOptions, Wl, bind, emit};

const NAME: &str = "hyperwm-test-pointer-scroll";

fn run(wl: &Wl) -> Result<i32, String> {
    let seat = bind!(wl, CcWlSeat, 9).ok_or("the compositor announces no wl_seat")?;
    // The seat's capabilities arrive with the next round trip.
    wl.roundtrip(Duration::from_secs(5))
        .map_err(|e| format!("round trip failed: {e}"))?;
    let pointer = CcWlPointer::new(
        seat.send_get_pointer()
            .ok_or("wl_seat.get_pointer failed")?,
    );
    let last: Rc<Cell<Option<f64>>> = Rc::default();
    let seen = last.clone();
    pointer.set_axis(move |_, _time, _axis, value| seen.set(Some(value.to_f64())));

    let window = Rc::new(
        Toplevel::new(
            wl,
            quiet_sink(),
            ToplevelOptions {
                app_id: "pointer-scroll".to_owned(),
                title: "pointer-scroll test client".to_owned(),
                size: (1280, 720),
                ..ToplevelOptions::default()
            },
        )
        .map_err(|e| format!("cannot create the window: {e}"))?,
    );
    window
        .wait_configured(wl, Duration::from_secs(5))
        .map_err(|e| format!("the window was not configured: {e}"))?;
    emit("started");

    let closing = window.clone();
    // The seat and the pointer must outlive the main loop to keep reporting.
    let keep = (seat, pointer);
    Ok(serve(
        NAME,
        wl,
        move |line| {
            let _ = &keep;
            match line.trim() {
                "get" => match last.get() {
                    Some(delta) => emit(&format!("delta={delta:.2}")),
                    None => emit("delta=none"),
                },
                "exit" => return Flow::Quit(0),
                other => eprintln!("{NAME}: unknown command '{other}'"),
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
