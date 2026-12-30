// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Test support of hyperwm-start: a compositor the watchdog's tests start. It
// is a program that exits with a code or kills itself with a signal, and goes
// further: it follows a plan, one line per run, so a test can make the
// compositor initialise, lock the session, crash, ask for a restart and end.
//
// Arguments it understands (the watchdog passes the first group, the test
// passes the second after `--`):
//   --watchdog-fd FD, --safe-mode, --locked
//   --plan FILE   the plan: line N (from 0) is the plan of run N, the last
//                 line serves every further run
//   --log FILE    every run appends a record
//   --version-json  prints $FAKE_VERSION_JSON (`{"flags": []}` when unset)
//
// A plan line is words separated by spaces, executed in order:
//   init | end | lock | unlock   write that word and a newline to the watchdog fd
//   write=TEXT                   write TEXT and a newline to the watchdog fd
//   print=TEXT                   print TEXT on standard output
//   sleep=MILLISECONDS
//   wait-term                    wait for SIGTERM, log "term", exit 0
//   exit=CODE                    exit with CODE
//   signal=NUMBER                send that signal to itself
// A plan that ends without exit or signal exits with 0.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: libc::c_int) {
    TERM.store(true, Ordering::SeqCst);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--version-json") {
        let json = std::env::var("FAKE_VERSION_JSON").unwrap_or_else(|_| r#"{"flags": []}"#.into());
        println!("{json}");
        return;
    }

    let mut watchdog_fd = None;
    let mut plan_path = None;
    let mut log_path = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--watchdog-fd" => watchdog_fd = it.next().and_then(|v| v.parse::<i32>().ok()),
            "--plan" => plan_path = it.next().cloned(),
            "--log" => log_path = it.next().cloned(),
            _ => {}
        }
    }

    // Before the log file takes a descriptor of its own.
    let open_fds = (0..64)
        .filter(|fd| {
            // SAFETY: F_GETFD only asks whether the descriptor exists.
            unsafe { libc::fcntl(*fd, libc::F_GETFD) != -1 }
        })
        .map(|fd| fd.to_string())
        .collect::<Vec<_>>()
        .join(",");

    let mut log = log_path.as_ref().map(|path| {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open the log")
    });

    // The run's number: the records of the runs before it.
    let run = log_path
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map_or(0, |text| {
            text.lines().filter(|l| l.starts_with("run ")).count()
        });

    let mut record = |line: String| {
        if let Some(log) = log.as_mut() {
            writeln!(log, "{line}").expect("write the log");
        }
    };

    record(format!("run {run}: {}", args.join(" ")));
    record(format!("pdeathsig {}", pdeathsig()));
    record(format!("open fds {open_fds}"));

    let watchdog = watchdog_fd.map(|fd| {
        // SAFETY: the watchdog passed this descriptor on purpose; this
        // program owns it from here on.
        std::mem::ManuallyDrop::new(unsafe { OwnedFd::from_raw_fd(fd) })
    });

    let plan = plan_path
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| {
            let lines: Vec<&str> = text.lines().collect();
            lines
                .get(run)
                .or(lines.last())
                .map(|l| (*l).to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default();

    for word in plan.split_whitespace() {
        match word.split_once('=') {
            None if matches!(word, "init" | "end" | "lock" | "unlock") => {
                send(&watchdog, &format!("{word}\n"));
            }
            None if word == "wait-term" => {
                // SAFETY: installing a handler that only stores to an atomic.
                unsafe {
                    libc::signal(
                        libc::SIGTERM,
                        on_term as extern "C" fn(libc::c_int) as usize,
                    );
                }
                record("waiting".to_string());
                while !TERM.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                record("term".to_string());
                std::process::exit(0);
            }
            Some(("write", text)) => send(&watchdog, &format!("{text}\n")),
            Some(("print", text)) => {
                println!("{text}");
                let _ = std::io::stdout().flush();
            }
            Some(("sleep", ms)) => {
                std::thread::sleep(Duration::from_millis(ms.parse().expect("sleep=MS")));
            }
            Some(("exit", code)) => {
                record(format!("exit {code}"));
                std::process::exit(code.parse().expect("exit=CODE"));
            }
            Some(("signal", number)) => {
                record(format!("signal {number}"));
                // SAFETY: signalling this program itself.
                unsafe {
                    libc::kill(libc::getpid(), number.parse().expect("signal=NUMBER"));
                }
                // A signal that is handled or ignored returns here.
                std::thread::sleep(Duration::from_millis(200));
            }
            _ => panic!("unknown plan word {word:?}"),
        }
    }

    std::process::exit(0);
}

/// Writes to the watchdog descriptor.
fn send(watchdog: &Option<std::mem::ManuallyDrop<OwnedFd>>, text: &str) {
    let Some(fd) = watchdog else {
        return;
    };
    let fd: BorrowedFd<'_> = std::os::fd::AsFd::as_fd(&**fd);
    rustix::io::write(fd, text.as_bytes()).expect("write to the watchdog");
}

#[cfg(target_os = "linux")]
fn pdeathsig() -> i32 {
    let mut signal: libc::c_int = -1;
    // SAFETY: PR_GET_PDEATHSIG stores one int.
    unsafe {
        libc::prctl(libc::PR_GET_PDEATHSIG, &mut signal as *mut libc::c_int);
    }
    signal
}

#[cfg(not(target_os = "linux"))]
fn pdeathsig() -> i32 {
    -1
}
