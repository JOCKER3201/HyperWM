// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client for initially maximized toplevels: a window
//! (`xdg-initial-maximize`) that asks to be maximized before it is mapped.
//!
//! Usage: `hyperwm-test-initial-maximize before-initial-commit|before-map`.
//!
//! * `before-initial-commit` sends `xdg_toplevel.set_maximized` before the
//!   first (buffer-less) commit;
//! * `before-map` sends it while answering the first configure, in the same
//!   commit that attaches the first buffer.
//!
//! The client prints nothing on standard output; it runs until the window is
//! closed or the process is killed.

use std::rc::Rc;

use hyperwm_acceptance_client_suites_c::clientkit::{
    ConfigureHook, ConfigureInfo, Globals, PlainWindow, WindowSpec, connect, serve,
};
use hyperwm_acceptance_wl::client::xdg_shell::CcXdgToplevel;
use hyperwm_acceptance_wl::{Flow, Wl};

const NAME: &str = "hyperwm-test-initial-maximize";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Timing {
    BeforeInitialCommit,
    BeforeMap,
}

fn parse_timing(args: &[String]) -> Option<Timing> {
    match args {
        [arg] if arg == "before-initial-commit" => Some(Timing::BeforeInitialCommit),
        [arg] if arg == "before-map" => Some(Timing::BeforeMap),
        _ => None,
    }
}

fn run(wl: &Wl, timing: Timing) -> Result<i32, String> {
    let globals = Globals::bind(wl)?;
    let window = Rc::new(
        PlainWindow::new(
            &globals,
            WindowSpec {
                app_id: "xdg-initial-maximize".to_owned(),
                title: "XDG initial maximize test client".to_owned(),
                size: (640, 480),
                color: 0xff00_0000,
                // The `before-map` request is made once, while answering the
                // first configure, right before the first buffer is committed.
                on_configure: (timing == Timing::BeforeMap).then(|| {
                    Box::new(|info: &ConfigureInfo, toplevel: &CcXdgToplevel| {
                        if info.first {
                            toplevel.send_set_maximized();
                        }
                    }) as ConfigureHook
                }),
                on_committed: None,
            },
            |toplevel| {
                if timing == Timing::BeforeInitialCommit {
                    toplevel.send_set_maximized();
                }
            },
        )
        .ok_or("cannot create the window")?,
    );
    let watched = window.clone();
    let code = serve(
        NAME,
        wl,
        |_| Flow::Continue,
        move || {
            if watched.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    );
    Ok(code)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(timing) = parse_timing(&args) else {
        eprintln!("usage: {NAME} <before-initial-commit|before-map>");
        std::process::exit(1);
    };
    let code = match connect(NAME).map(|wl| run(&wl, timing)) {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => {
            eprintln!("{NAME}: {message}");
            1
        }
        Err(code) => code,
    };
    std::process::exit(code);
}
