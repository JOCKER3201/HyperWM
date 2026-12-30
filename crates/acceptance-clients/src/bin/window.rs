// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `hyperwm-test-window`: an `xdg_toplevel` that reports what it sees.
//!
//! Options: `--class <app_id>` (default `hyperwm-test-window`), `--title
//! <title>` (default: the class), `--size <W>x<H>` (buffer size while the
//! compositor leaves the size to the client, default 640x480), `--min-size
//! WxH`, `--max-size WxH`, `--fullscreen`, `--maximized`, `--ignore-close`,
//! `--color <AARRGGBB>`.
//!
//! Events on standard output, one per line: `ready`, `configure <w> <h>
//! <states|->`, `close`, `keyboard-enter`, `keyboard-leave`, `key <code>
//! pressed|released`, `modifiers <depressed> <latched> <locked> <group>`,
//! `pointer-enter <x> <y>`, `pointer-leave`, `motion <x> <y>`, `button <code>
//! pressed|released`, `axis <axis> <value>`, `axis-value120 <axis> <value>`,
//! `child <pid>`.
//!
//! Commands on standard input, one per line: `title <text>`, `app-id <text>`,
//! `size <W>x<H>`, `fullscreen`, `unfullscreen`, `maximize`, `unmaximize`,
//! `minimize`, `min-size WxH`, `max-size WxH`, `spawn-child <args...>`,
//! `quit`.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hyperwm_acceptance_clients::{parse_color, parse_options, parse_size_option};
use hyperwm_acceptance_wl::{
    Flow, Seat, StdinLines, Toplevel, ToplevelOptions, Wl, emit, parse_size, run_loop, split_words,
    stdout_sink,
};

const USAGE: &str = "usage: hyperwm-test-window [--class APP_ID] [--title TITLE] [--size WxH] \
[--min-size WxH] [--max-size WxH] [--fullscreen] [--maximized] [--ignore-close] [--color AARRGGBB]";

fn main() {
    std::process::exit(run());
}

fn parse(args: Vec<String>) -> Result<ToplevelOptions, String> {
    let mut options = ToplevelOptions::default();
    let mut title = None;
    let mut class = None;
    for (name, value) in parse_options(args, &["fullscreen", "maximized", "ignore-close"])? {
        let value = value.unwrap_or_default();
        match name.as_str() {
            "class" => class = Some(value),
            "title" => title = Some(value),
            "size" => options.size = parse_size_option(&name, &value)?,
            "min-size" => options.min_size = Some(parse_size_option(&name, &value)?),
            "max-size" => options.max_size = Some(parse_size_option(&name, &value)?),
            "fullscreen" => options.fullscreen = true,
            "maximized" => options.maximized = true,
            "ignore-close" => options.ignore_close = true,
            "color" => options.color = parse_color(&value)?,
            other => return Err(format!("unknown option --{other}")),
        }
    }
    if let Some(class) = class {
        options.app_id = class;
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
            eprintln!("hyperwm-test-window: {e}\n{USAGE}");
            return 2;
        }
    };
    match serve(options) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("hyperwm-test-window: {e}");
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
    // The seat's keyboard and pointer are requested while the map completes;
    // one more round trip makes the compositor know them before `ready`.
    wl.roundtrip(Duration::from_secs(5))?;
    emit("ready");
    // A close request that arrived while the window was being mapped was
    // dispatched during the round trips above and left the socket idle, so
    // the event loop would never see it.
    if window.is_closed() {
        return Ok(0);
    }

    let mut stdin = StdinLines::new();
    let mut children: Vec<Child> = Vec::new();
    loop {
        let deadline = Instant::now() + Duration::from_millis(250);
        let finished = run_loop(
            &wl,
            &mut stdin,
            Some(deadline),
            |line| command(&window, &mut children, line),
            || {
                if window.is_closed() {
                    Flow::Quit(0)
                } else {
                    Flow::Continue
                }
            },
        )?;
        // Reap exited child windows so that they do not stay zombies.
        children.retain_mut(|c| c.try_wait().ok().flatten().is_none());
        if let Some(code) = finished {
            return Ok(code);
        }
    }
}

fn command(window: &Toplevel, children: &mut Vec<Child>, line: &str) -> Flow {
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    let size = |what: &str| {
        let parsed = parse_size(rest);
        if parsed.is_none() {
            eprintln!("hyperwm-test-window: {what}: expected WxH, got {rest:?}");
        }
        parsed
    };
    match name {
        "title" => window.set_title(rest),
        "app-id" => window.set_app_id(rest),
        "size" => {
            if let Some((w, h)) = size("size")
                && let Err(e) = window.resize(w, h)
            {
                eprintln!("hyperwm-test-window: cannot resize: {e}");
            }
        }
        "fullscreen" => window.set_fullscreen(true),
        "unfullscreen" => window.set_fullscreen(false),
        "maximize" => window.set_maximized(true),
        "unmaximize" => window.set_maximized(false),
        "minimize" => window.set_minimized(),
        "min-size" => {
            if let Some((w, h)) = size("min-size") {
                window.set_min_size(w, h);
            }
        }
        "max-size" => {
            if let Some((w, h)) = size("max-size") {
                window.set_max_size(w, h);
            }
        }
        "spawn-child" => match spawn_child(rest) {
            Ok(child) => {
                emit(&format!("child {}", child.id()));
                children.push(child);
            }
            Err(e) => eprintln!("hyperwm-test-window: cannot spawn a child: {e}"),
        },
        "quit" => return Flow::Quit(0),
        other => eprintln!("hyperwm-test-window: unknown command {other:?}"),
    }
    Flow::Continue
}

/// Starts another `hyperwm-test-window` from this executable's directory as
/// a child of this process. The child has no controlling pipe (standard input
/// and output are `/dev/null`) and dies with this process.
fn spawn_child(args: &str) -> std::io::Result<Child> {
    let exe = std::env::current_exe()?.with_file_name("hyperwm-test-window");
    let mut command = Command::new(exe);
    command
        .args(split_words(args))
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    // SAFETY: the closure only calls the async-signal-safe `prctl` between
    // fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}
