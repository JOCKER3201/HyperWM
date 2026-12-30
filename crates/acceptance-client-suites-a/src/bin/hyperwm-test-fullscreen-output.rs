// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`fullscreen-with-monitor`) that requests
//! fullscreen on an explicit `wl_output` and reports whether the compositor's
//! last configure carried the fullscreen state.
//!
//! Standard output: `started` once the window is mapped; `1` or `0` as the
//! answer to `get`. Standard input: `fullscreen` (`xdg_toplevel.set_fullscreen`
//! with the first output), `unfullscreen`, `get`, `exit`.

use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_a::clientkit::{connect, quiet_sink, serve};
use hyperwm_acceptance_wl::client::wayland::CcWlOutput;
use hyperwm_acceptance_wl::client::xdg_shell::XdgToplevelState;
use hyperwm_acceptance_wl::{Flow, Toplevel, ToplevelOptions, Wl, bind, emit};

const NAME: &str = "hyperwm-test-fullscreen-output";

fn run(wl: &Wl) -> Result<i32, String> {
    // Only the first output is used: the test environment has one at a time
    // that matters.
    let output = bind!(wl, CcWlOutput, 4).ok_or("the compositor announces no wl_output")?;
    let window = Rc::new(
        Toplevel::new(
            wl,
            quiet_sink(),
            ToplevelOptions {
                app_id: "fullscreen-with-monitor".to_owned(),
                title: "fullscreen-with-monitor client".to_owned(),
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

    let commands = window.clone();
    let closing = window.clone();
    Ok(serve(
        NAME,
        wl,
        move |line| {
            match line.trim() {
                "fullscreen" => commands.xdg_toplevel().send_set_fullscreen(Some(&output)),
                "unfullscreen" => commands.xdg_toplevel().send_unset_fullscreen(),
                "get" => emit(if commands.has_state(XdgToplevelState::FULLSCREEN) {
                    "1"
                } else {
                    "0"
                }),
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
