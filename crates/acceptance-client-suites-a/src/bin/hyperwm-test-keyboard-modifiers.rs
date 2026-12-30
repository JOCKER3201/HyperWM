// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`keyboard-modifiers`) that remembers the
//! locked-modifier mask of the last `wl_keyboard.modifiers` event.
//!
//! Standard output: `started` once the window is mapped; the mask as a
//! decimal number as the answer to `get`. Standard input: `get`, `exit`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_a::clientkit::{connect, quiet_sink, serve};
use hyperwm_acceptance_wl::client::wayland::{CcWlKeyboard, CcWlSeat};
use hyperwm_acceptance_wl::{Flow, Toplevel, ToplevelOptions, Wl, bind, emit};

const NAME: &str = "hyperwm-test-keyboard-modifiers";

fn run(wl: &Wl) -> Result<i32, String> {
    let seat = bind!(wl, CcWlSeat, 9).ok_or("the compositor announces no wl_seat")?;
    // The seat's capabilities arrive with the next round trip.
    wl.roundtrip(Duration::from_secs(5))
        .map_err(|e| format!("round trip failed: {e}"))?;
    let keyboard = CcWlKeyboard::new(
        seat.send_get_keyboard()
            .ok_or("wl_seat.get_keyboard failed")?,
    );
    let locked = Rc::new(Cell::new(0u32));
    let seen = locked.clone();
    keyboard.set_keymap(|_, _, _fd, _size| {});
    keyboard.set_modifiers(move |_, _serial, _depressed, _latched, locked, _group| {
        seen.set(locked);
    });

    let window = Rc::new(
        Toplevel::new(
            wl,
            quiet_sink(),
            ToplevelOptions {
                app_id: "keyboard-modifiers".to_owned(),
                title: "keyboard-modifiers test client".to_owned(),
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
    // The seat and the keyboard must outlive the main loop to keep reporting.
    let keep = (seat, keyboard);
    Ok(serve(
        NAME,
        wl,
        move |line| {
            let _ = &keep;
            match line.trim() {
                "get" => emit(&locked.get().to_string()),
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
