// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `hyperwm-test-window-tree`: a test window that can start controllable
//! child windows, for tests of window swallowing, where the parent and child
//! relation of the client processes matters.
//!
//! Options: `--class <app_id>` (default `hyperwm-test-window-tree`) and
//! `--title <title>` (default: the class).
//!
//! Events on standard output: `ready` after the window is mapped, `child
//! <index> <pid>` after `spawn`, `close` when the compositor asked the window
//! to close.
//!
//! Commands on standard input, one per line:
//! - `title <text>`, `app-id <text>`, `quit`;
//! - `spawn <options>`: starts another `hyperwm-test-window-tree` with the
//!   options as a child process of this one and numbers it from 1. The child
//!   reads its commands from a pipe this process holds, and it keeps running
//!   when this process is gone;
//! - `window <options>`: maps one more window in this same process, for the
//!   case of a program that opens another window of its own;
//! - `to <index> <command>`: sends a command line to a child, so a child can
//!   spawn grandchildren with `to 1 spawn --class <class>`.
//!
//! Unlike `hyperwm-test-window`, children are not killed with their parent:
//! a swallowed window must be able to outlive the window it replaced. The
//! test kills the windows through the compositor.

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use hyperwm_acceptance_clients::parse_options;
use hyperwm_acceptance_wl::{
    Flow, Seat, StdinLines, Toplevel, ToplevelOptions, Wl, emit, run_loop, split_words, stdout_sink,
};

const USAGE: &str = "usage: hyperwm-test-window-tree [--class APP_ID] [--title TITLE]";

/// A child process and the pipe its commands are written to.
struct Kid {
    child: Child,
    stdin: ChildStdin,
}

fn main() {
    std::process::exit(run());
}

fn parse(args: Vec<String>) -> Result<ToplevelOptions, String> {
    let mut options = ToplevelOptions {
        app_id: "hyperwm-test-window-tree".to_owned(),
        ..Default::default()
    };
    let mut title = None;
    for (name, value) in parse_options(args, &[])? {
        let value = value.unwrap_or_default();
        match name.as_str() {
            "class" => options.app_id = value,
            "title" => title = Some(value),
            other => return Err(format!("unknown option --{other}")),
        }
    }
    options.title = title.unwrap_or_else(|| options.app_id.clone());
    Ok(options)
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return 0;
    }
    let options = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("hyperwm-test-window-tree: {e}\n{USAGE}");
            return 2;
        }
    };
    match serve(options) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("hyperwm-test-window-tree: {e}");
            1
        }
    }
}

fn serve(options: ToplevelOptions) -> std::io::Result<i32> {
    let wl = Wl::connect()?;
    let sink = stdout_sink();
    let _seat = Seat::new(&wl, sink.clone());
    let window = Toplevel::new(&wl, sink, options)?;
    window.wait_configured(&wl, Duration::from_secs(10))?;
    wl.roundtrip(Duration::from_secs(5))?;
    emit("ready");

    let mut stdin = StdinLines::new();
    let mut kids: Vec<Kid> = Vec::new();
    let mut extra: Vec<Toplevel> = Vec::new();
    loop {
        let deadline = Instant::now() + Duration::from_millis(250);
        let finished = run_loop(
            &wl,
            &mut stdin,
            Some(deadline),
            |line| command(&wl, &window, &mut kids, &mut extra, line),
            || {
                if window.is_closed() {
                    emit("close");
                    Flow::Quit(0)
                } else {
                    Flow::Continue
                }
            },
        )?;
        // A reaped child keeps its index, so the numbering stays stable.
        for kid in &mut kids {
            let _ = kid.child.try_wait();
        }
        if let Some(code) = finished {
            return Ok(code);
        }
    }
}

fn command(
    wl: &Wl,
    window: &Toplevel,
    kids: &mut Vec<Kid>,
    extra: &mut Vec<Toplevel>,
    line: &str,
) -> Flow {
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    match name {
        "title" => window.set_title(rest),
        "app-id" => window.set_app_id(rest),
        "spawn" => match spawn_kid(rest) {
            Ok(kid) => {
                kids.push(kid);
                let kid = &kids[kids.len() - 1];
                emit(&format!("child {} {}", kids.len(), kid.child.id()));
            }
            Err(e) => eprintln!("hyperwm-test-window-tree: cannot spawn a child: {e}"),
        },
        "window" => match parse(split_words(rest)) {
            Ok(options) => match Toplevel::new(wl, stdout_sink(), options) {
                Ok(more) => {
                    if let Err(e) = more.wait_configured(wl, Duration::from_secs(10)) {
                        eprintln!("hyperwm-test-window-tree: the new window: {e}");
                    }
                    extra.push(more);
                }
                Err(e) => eprintln!("hyperwm-test-window-tree: cannot map a window: {e}"),
            },
            Err(e) => eprintln!("hyperwm-test-window-tree: {e}"),
        },
        "to" => {
            let (index, text) = rest.split_once(' ').unwrap_or((rest, ""));
            match index.parse::<usize>() {
                Ok(i) if i >= 1 && i <= kids.len() => {
                    if let Err(e) = writeln!(kids[i - 1].stdin, "{text}") {
                        eprintln!("hyperwm-test-window-tree: child {i} is gone: {e}");
                    }
                }
                _ => eprintln!("hyperwm-test-window-tree: no child {index:?}"),
            }
        }
        "quit" => return Flow::Quit(0),
        other => eprintln!("hyperwm-test-window-tree: unknown command {other:?}"),
    }
    Flow::Continue
}

/// Starts another instance of this executable as a child process with a
/// command pipe; its output is discarded.
fn spawn_kid(args: &str) -> std::io::Result<Kid> {
    let exe = std::env::current_exe()?;
    let mut child = Command::new(exe)
        .args(split_words(args))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("the child has no standard input"))?;
    Ok(Kid { child, stdin })
}
