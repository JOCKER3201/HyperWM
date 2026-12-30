//! The process-wide `readline` and `add_history` calls, run in child
//! processes (this test binary itself, started with a mode in the
//! environment) on a pseudo-terminal or on pipes: they use the real standard
//! descriptors, the signals, and job control.
//!
//! This target has its own `main` (`harness = false`): the child must be a
//! single-threaded process, because a stop signal that the process sends to
//! itself is taken by whichever thread the kernel picks, and the libtest
//! harness runs the test on a second thread.

mod common;

use std::os::fd::OwnedFd;
use std::panic::catch_unwind;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{Terminal, open_pty};
use hyperwm_lineedit::{add_history, readline};
use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
use rustix::termios::{LocalModes, Termios, tcgetattr};

const MODE: &str = "HYPERWM_LINEEDIT_CHILD";

fn attrs(termios: &Termios) -> String {
    format!("{termios:?}")
}

/// The helper process: performs the mode named by the environment and prints
/// `RESULT:` lines.
fn run_child(mode: &str) {
    match mode {
        "line" => println!("RESULT:{:?}", readline("> ")),
        "history" => {
            add_history("old one");
            add_history("old two");
            println!("RESULT:{:?}", readline("> "));
        }
        "two" => {
            let first = readline("> ");
            println!("RESULT:{first:?}");
            if let Some(line) = &first {
                add_history(line);
            }
            println!("RESULT:{:?}", readline("> "));
        }
        "idle" => {
            println!("RESULT:{:?}", readline("> "));
            std::thread::sleep(Duration::from_secs(60));
        }
        "ignore_term" => {
            set_disposition(Signal::TERM, 1);
            println!("RESULT:{:?}", readline("> "));
        }
        "handled_term" => {
            set_disposition(Signal::TERM, count_term as extern "C" fn(i32) as usize);
            let line = readline("> ");
            println!("RESULT:{line:?} handled={}", TERMS.load(Ordering::SeqCst));
        }
        other => panic!("unknown helper mode {other}"),
    }
}

static TERMS: AtomicUsize = AtomicUsize::new(0);

extern "C" fn count_term(_: i32) {
    TERMS.fetch_add(1, Ordering::SeqCst);
}

/// `signal(2)` through the C library, as the library under test reaches it
/// (`SIG_IGN` is 1).
fn set_disposition(signal: Signal, handler: usize) {
    type SignalFn = unsafe extern "C" fn(i32, usize) -> usize;
    // SAFETY: the running program's own `signal`, called with a valid signal
    // number and `SIG_IGN` or the address of an `extern "C" fn(i32)`.
    unsafe {
        let library =
            libloading::os::unix::Library::open(None::<&str>, libloading::os::unix::RTLD_LAZY)
                .unwrap();
        let function = *library.get::<SignalFn>(b"signal\0").unwrap();
        function(signal.as_raw(), handler);
    }
}

fn spawn(mode: &str, term: &str, stdin: Stdio, stdout: Stdio, stderr: Stdio) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .env(MODE, mode)
        .env("TERM", term)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .expect("spawn the helper")
}

/// Starts the helper on a fresh pseudo-terminal. Returns the child, the
/// terminal side, a descriptor to inspect the terminal with, and the terminal
/// attributes as they were before the child started.
fn on_pty(mode: &str, term: &str) -> (Child, Terminal, OwnedFd, Termios) {
    let pty = open_pty();
    let probe = rustix::io::dup(&pty.slave).unwrap();
    let before = tcgetattr(&probe).unwrap();
    let stdio = || Stdio::from(rustix::io::dup(&pty.slave).unwrap());
    let child = spawn(mode, term, stdio(), stdio(), stdio());
    drop(pty.slave);
    (child, Terminal::new(pty.master), probe, before)
}

fn pid_of(child: &Child) -> Pid {
    Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap()
}

fn readline_edits_on_a_terminal_and_restores_it() {
    let (mut child, mut term, probe, before) = on_pty("line", "xterm");
    term.expect("> ");
    assert!(
        !tcgetattr(&probe)
            .unwrap()
            .local_modes
            .intersects(LocalModes::ICANON | LocalModes::ECHO)
    );
    term.send(b"hello\x7f\x7fp\r");
    term.expect("RESULT:Some(\"help\")");
    assert!(child.wait().unwrap().success());
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
}

fn add_history_feeds_readline() {
    let (mut child, mut term, _probe, _before) = on_pty("history", "xterm");
    term.expect("> ");
    term.send(b"\x1b[A\r");
    term.expect("RESULT:Some(\"old two\")");
    assert!(child.wait().unwrap().success());

    let (mut child, mut term, _probe, _before) = on_pty("history", "xterm");
    term.expect("> ");
    term.send(b"\x1b[A\x1b[A\x1b[A\r");
    term.expect("RESULT:Some(\"old one\")");
    assert!(child.wait().unwrap().success());
}

fn a_line_added_to_the_history_is_recalled_by_the_next_call() {
    let (mut child, mut term, _probe, _before) = on_pty("two", "xterm");
    term.expect("> ");
    term.send(b"first\r");
    // Wait for the second prompt: between the calls the terminal is cooked.
    term.expect("RESULT:Some(\"first\")\r\n> ");
    term.send(b"\x1b[A\r");
    term.expect("RESULT:Some(\"first\")");
    assert!(child.wait().unwrap().success());
}

fn ctrl_d_ends_the_input() {
    let (mut child, mut term, probe, before) = on_pty("line", "xterm");
    term.expect("> ");
    term.send(b"\x04");
    term.expect("RESULT:None");
    assert!(child.wait().unwrap().success());
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
}

/// Whether the signal is ignored in this process (and so, through `exec`,
/// in the helper): a test binary started as a background job of a
/// non-interactive shell inherits `SIG_IGN` for SIGINT and SIGQUIT.
fn signal_is_ignored(signal: u32) -> bool {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask & (1 << (signal - 1)) != 0)
}

fn ctrl_c_restores_the_terminal_and_raises_sigint() {
    use std::os::unix::process::ExitStatusExt;
    if signal_is_ignored(Signal::INT.as_raw() as u32) {
        // The helper would survive its own SIGINT; this environment cannot
        // show the process dying of it.
        eprintln!(
            "SKIP ctrl_c_restores_the_terminal_and_raises_sigint: SIGINT is ignored (inherited SIG_IGN)"
        );
        return;
    }
    let (mut child, mut term, probe, before) = on_pty("line", "xterm");
    term.expect("> ");
    term.send(b"abc\x03");
    term.expect("^C");
    let status = child.wait().unwrap();
    assert_eq!(
        status.signal(),
        Some(2),
        "the process dies of SIGINT like under GNU readline: {status:?}"
    );
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
}

/// The process dies of `signal` sent from outside while it edits, and the
/// terminal is cooked again by then.
fn dies_of_an_outside_signal_with_the_terminal_restored(signal: Signal) {
    use std::os::unix::process::ExitStatusExt;
    if signal_is_ignored(signal.as_raw() as u32) {
        eprintln!("SKIP {signal:?}: ignored (inherited SIG_IGN)");
        return;
    }
    let (mut child, mut term, probe, before) = on_pty("line", "xterm");
    term.expect("> ");
    term.send(b"ab");
    term.expect("> ab");
    assert!(
        !tcgetattr(&probe)
            .unwrap()
            .local_modes
            .intersects(LocalModes::ICANON | LocalModes::ECHO),
        "raw while editing"
    );
    kill_process(pid_of(&child), signal).unwrap();
    let status = child.wait().unwrap();
    assert_eq!(
        status.signal(),
        Some(signal.as_raw()),
        "the process still dies of the signal: {status:?}"
    );
    assert_eq!(
        attrs(&tcgetattr(&probe).unwrap()),
        attrs(&before),
        "the terminal is restored by the handler"
    );
}

fn sigterm_while_editing_restores_the_terminal() {
    dies_of_an_outside_signal_with_the_terminal_restored(Signal::TERM);
}

fn sighup_while_editing_restores_the_terminal() {
    dies_of_an_outside_signal_with_the_terminal_restored(Signal::HUP);
}

fn an_outside_sigint_while_editing_restores_the_terminal() {
    dies_of_an_outside_signal_with_the_terminal_restored(Signal::INT);
}

fn an_ignored_signal_stays_ignored_and_editing_goes_on() {
    let (mut child, mut term, probe, before) = on_pty("ignore_term", "xterm");
    term.expect("> ");
    term.send(b"ab");
    term.expect("> ab");
    kill_process(pid_of(&child), Signal::TERM).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(child.try_wait().unwrap().is_none(), "SIGTERM stays ignored");
    assert!(
        !tcgetattr(&probe)
            .unwrap()
            .local_modes
            .contains(LocalModes::ICANON),
        "still raw"
    );
    term.send(b"c\r");
    term.expect("RESULT:Some(\"abc\")");
    assert!(child.wait().unwrap().success());
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
}

fn a_handler_of_the_program_is_left_in_place() {
    let (mut child, mut term, _probe, _before) = on_pty("handled_term", "xterm");
    term.expect("> ");
    term.send(b"ab");
    term.expect("> ab");
    kill_process(pid_of(&child), Signal::TERM).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the program's handler ran instead of ours"
    );
    term.send(b"c\r");
    term.expect("RESULT:Some(\"abc\") handled=1");
    assert!(child.wait().unwrap().success());
}

/// The signals the process at `pid` catches (`SigCgt` of its status).
fn caught_signals(pid: Pid) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid.as_raw_nonzero()))
        .expect("read the status");
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigCgt:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .expect("SigCgt")
}

fn the_handlers_exist_only_while_a_line_is_edited() {
    let fatal =
        [Signal::HUP, Signal::INT, Signal::QUIT, Signal::TERM].map(|s| 1u64 << (s.as_raw() - 1));
    let all = fatal.iter().fold(0, |a, b| a | b);
    let (mut child, mut term, _probe, _before) = on_pty("idle", "xterm");
    term.expect("> ");
    let pid = pid_of(&child);
    assert_eq!(caught_signals(pid) & all, all, "caught while editing");
    term.send(b"x\r");
    term.expect("RESULT:Some(\"x\")");
    assert_eq!(
        caught_signals(pid) & all,
        0,
        "the default actions are back once the line is read"
    );
    kill_process(pid, Signal::KILL).unwrap();
    let _ = child.wait();
}

fn ctrl_z_suspends_with_the_terminal_restored_and_resumes_editing() {
    let (mut child, mut term, probe, before) = on_pty("line", "xterm");
    term.expect("> ");
    term.send(b"ab\x1a");

    let pid = pid_of(&child);
    let deadline = Instant::now() + Duration::from_secs(5);
    let stopped = loop {
        match waitpid(Some(pid), WaitOptions::UNTRACED | WaitOptions::NOHANG).unwrap() {
            Some((_, status)) if status.stopped() => break true,
            Some((_, status)) => panic!("the helper ended instead of stopping: {status:?}"),
            None if Instant::now() > deadline => break false,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if !stopped {
        // SIGTSTP is discarded for processes of an orphaned process group;
        // this environment cannot show job control.
        eprintln!(
            "SKIP ctrl_z_suspends_with_the_terminal_restored_and_resumes_editing: SIGTSTP was discarded"
        );
        term.send(b"\r");
        term.expect("RESULT:");
        let _ = child.wait();
        return;
    }
    assert_eq!(
        attrs(&tcgetattr(&probe).unwrap()),
        attrs(&before),
        "restored while stopped"
    );

    kill_process(pid, Signal::CONT).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while tcgetattr(&probe)
        .unwrap()
        .local_modes
        .contains(LocalModes::ICANON)
    {
        assert!(Instant::now() < deadline, "raw mode was not re-entered");
        std::thread::sleep(Duration::from_millis(20));
    }
    term.send(b"c\r");
    term.expect("RESULT:Some(\"abc\")");
    assert!(child.wait().unwrap().success());
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
}

fn a_dumb_terminal_gets_plain_lines_with_the_prompt() {
    let (mut child, mut term, probe, before) = on_pty("line", "dumb");
    term.expect("> ");
    assert_eq!(
        attrs(&tcgetattr(&probe).unwrap()),
        attrs(&before),
        "the terminal stays cooked"
    );
    term.send(b"abc\n");
    term.expect("RESULT:Some(\"abc\")");
    assert!(child.wait().unwrap().success());
}

fn without_a_terminal_plain_lines_are_read_and_no_prompt_is_written() {
    use std::io::{Read, Write};
    let mut child = spawn(
        "two",
        "xterm",
        Stdio::piped(),
        Stdio::piped(),
        Stdio::null(),
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"first\nsecond\r\n")
        .unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert!(child.wait().unwrap().success());
    let results: Vec<&str> = out.lines().filter(|l| l.starts_with("RESULT:")).collect();
    assert_eq!(
        results,
        ["RESULT:Some(\"first\")", "RESULT:Some(\"second\")"]
    );
    assert!(!out.contains("> "), "no prompt without a terminal: {out:?}");
}

fn without_a_terminal_end_of_input_is_none() {
    use std::io::Read;
    let mut child = spawn(
        "line",
        "xterm",
        Stdio::null(),
        Stdio::piped(),
        Stdio::null(),
    );
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert!(child.wait().unwrap().success());
    assert!(out.contains("RESULT:None"), "{out:?}");
}

fn an_unset_terminal_type_means_plain_lines() {
    let (mut child, mut term, probe, before) = on_pty("line", "");
    term.expect("> ");
    assert_eq!(attrs(&tcgetattr(&probe).unwrap()), attrs(&before));
    term.send(b"x\n");
    term.expect("RESULT:Some(\"x\")");
    assert!(child.wait().unwrap().success());
}

fn main() {
    if let Ok(mode) = std::env::var(MODE) {
        run_child(&mode);
        return;
    }
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let tests: &[(&str, fn())] = &[
        (
            "readline_edits_on_a_terminal_and_restores_it",
            readline_edits_on_a_terminal_and_restores_it,
        ),
        ("add_history_feeds_readline", add_history_feeds_readline),
        (
            "a_line_added_to_the_history_is_recalled_by_the_next_call",
            a_line_added_to_the_history_is_recalled_by_the_next_call,
        ),
        ("ctrl_d_ends_the_input", ctrl_d_ends_the_input),
        (
            "ctrl_c_restores_the_terminal_and_raises_sigint",
            ctrl_c_restores_the_terminal_and_raises_sigint,
        ),
        (
            "sigterm_while_editing_restores_the_terminal",
            sigterm_while_editing_restores_the_terminal,
        ),
        (
            "sighup_while_editing_restores_the_terminal",
            sighup_while_editing_restores_the_terminal,
        ),
        (
            "an_outside_sigint_while_editing_restores_the_terminal",
            an_outside_sigint_while_editing_restores_the_terminal,
        ),
        (
            "an_ignored_signal_stays_ignored_and_editing_goes_on",
            an_ignored_signal_stays_ignored_and_editing_goes_on,
        ),
        (
            "the_handlers_exist_only_while_a_line_is_edited",
            the_handlers_exist_only_while_a_line_is_edited,
        ),
        (
            "a_handler_of_the_program_is_left_in_place",
            a_handler_of_the_program_is_left_in_place,
        ),
        (
            "ctrl_z_suspends_with_the_terminal_restored_and_resumes_editing",
            ctrl_z_suspends_with_the_terminal_restored_and_resumes_editing,
        ),
        (
            "a_dumb_terminal_gets_plain_lines_with_the_prompt",
            a_dumb_terminal_gets_plain_lines_with_the_prompt,
        ),
        (
            "without_a_terminal_plain_lines_are_read_and_no_prompt_is_written",
            without_a_terminal_plain_lines_are_read_and_no_prompt_is_written,
        ),
        (
            "without_a_terminal_end_of_input_is_none",
            without_a_terminal_end_of_input_is_none,
        ),
        (
            "an_unset_terminal_type_means_plain_lines",
            an_unset_terminal_type_means_plain_lines,
        ),
    ];
    let mut failed = Vec::new();
    let mut run = 0;
    for (name, test) in tests {
        if !filters.is_empty() && !filters.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        run += 1;
        if catch_unwind(*test).is_ok() {
            println!("test {name} ... ok");
        } else {
            println!("test {name} ... FAILED");
            failed.push(*name);
        }
    }
    if failed.is_empty() {
        println!("\ntest result: ok. {run} passed; 0 failed");
    } else {
        println!(
            "\ntest result: FAILED. {} passed; {} failed: {failed:?}",
            run - failed.len(),
            failed.len()
        );
        std::process::exit(1);
    }
}
