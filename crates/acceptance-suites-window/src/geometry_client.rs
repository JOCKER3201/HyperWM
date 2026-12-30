// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The toolkit-like test window: a client that, as toolkit applications do,
//! declares its window geometry with every buffer it commits. It lives in the
//! group binary, which runs it when its first argument is
//! `--geometry-client`.
//!
//! Window rules that decide a window's size at map time (a remembered size, for
//! instance) only apply when the client states its geometry; a window without
//! a declared geometry is sized by its buffer. The generic test window does
//! not declare one, so the tests that depend on it use this client.
//!
//! Options: `--class <app id>` (default `hyperwm-test-geometry`).
//!
//! Standard output, one line per event: `configure <w> <h> <states>` and
//! `close` as the generic test window prints them, and `ready` once the
//! first buffer with its geometry is committed.
//!
//! Standard input: `quit` ends the client.

use std::cell::Cell;
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;

use hyperwm_acceptance_wl::{
    Flow, StdinLines, Toplevel, ToplevelOptions, Wl, emit, run_loop, stdout_sink,
};

/// Runs the client with the arguments after `--geometry-client` and returns
/// the process exit code.
pub fn main(args: impl Iterator<Item = String>) -> i32 {
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("hyperwm-test-geometry: {e}");
            1
        }
    }
}

fn run(mut args: impl Iterator<Item = String>) -> Result<i32> {
    let mut class = "hyperwm-test-geometry".to_owned();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--class" => {
                class = args
                    .next()
                    .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "--class needs a value"))?;
            }
            other => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    format!("unknown option {other}"),
                ));
            }
        }
    }

    let wl = Wl::connect()?;
    let toplevel = Toplevel::new(
        &wl,
        stdout_sink(),
        ToplevelOptions {
            app_id: class.clone(),
            title: class,
            // The geometry has to go out in the same commit as the buffer,
            // so this client commits by hand.
            auto_commit: false,
            ..ToplevelOptions::default()
        },
    )?;
    toplevel.wait_configured(&wl, Duration::from_secs(5))?;
    let handled = Cell::new(0u32);
    commit(&toplevel, &handled)?;
    wl.roundtrip(Duration::from_secs(5))?;
    emit("ready");

    let mut stdin = StdinLines::new();
    let code = run_loop(
        &wl,
        &mut stdin,
        None,
        |line| match line.trim() {
            "quit" => Flow::Quit(0),
            other => {
                eprintln!("hyperwm-test-geometry: unknown command {other:?}");
                Flow::Continue
            }
        },
        || {
            if toplevel.is_closed() {
                return Flow::Quit(0);
            }
            if toplevel.configure_count() != handled.get()
                && let Err(e) = commit(&toplevel, &handled)
            {
                eprintln!("hyperwm-test-geometry: cannot commit: {e}");
                return Flow::Quit(1);
            }
            Flow::Continue
        },
    )?;
    Ok(code.unwrap_or(0))
}

/// Declares the window geometry of the size the last configure asked for and
/// commits a buffer of that size.
fn commit(toplevel: &Toplevel, handled: &Cell<u32>) -> Result<()> {
    handled.set(toplevel.configure_count());
    let (width, height) = toplevel.size();
    toplevel
        .xdg_surface()
        .send_set_window_geometry(0, 0, width, height);
    toplevel.commit_buffer()
}
