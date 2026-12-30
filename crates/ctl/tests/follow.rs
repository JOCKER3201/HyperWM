// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of `hyperctl rollinglog -f` and of the binary.

mod common;

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::time::Duration;

use common::{FakeServer, Reply, SIGNATURE, env, instance_dir, run_args, runtime_dir};

const FOLLOW_HEADER: &str = "[hyperctl] reading from socket following up log:\n";

#[test]
fn rollinglog_without_follow_is_a_plain_request() {
    let runtime = runtime_dir("fo");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"log text".to_vec()));
    let run = run_args(&["rollinglog"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(run.output, "log text\n");
    assert_eq!(server.requests(), ["/rollinglog"]);
}

#[test]
fn follow_prints_every_chunk_until_the_server_closes_and_exits_with_0() {
    let runtime = runtime_dir("fo");
    let server = FakeServer::start(&runtime, |_| {
        Reply::Chunks(
            vec![b"first".to_vec(), b"second".to_vec()],
            Duration::from_millis(400),
        )
    });
    for flag in ["-f", "--follow"] {
        let run = run_args(&[flag, "rollinglog"], env(&runtime));
        assert_eq!(run.status, 0, "{flag}");
        // The header, then every chunk with println's newline.
        assert_eq!(
            run.output,
            format!("{FOLLOW_HEADER}first\nsecond\n"),
            "{flag}"
        );
    }
    assert_eq!(server.requests(), ["f/rollinglog", "f/rollinglog"]);
}

#[test]
fn follow_keeps_the_other_flag_letters() {
    let runtime = runtime_dir("fo");
    let server = FakeServer::start(&runtime, |_| Reply::Nothing);
    run_args(&["-j", "-f", "rollinglog"], env(&runtime));
    assert_eq!(server.requests(), ["jf/rollinglog"]);
}

#[test]
fn follow_prints_its_header_even_when_quiet() {
    let runtime = runtime_dir("fo");
    let _server = FakeServer::start(&runtime, |_| {
        Reply::Chunks(vec![b"x".to_vec()], Duration::ZERO)
    });
    let run = run_args(&["-q", "-f", "rollinglog"], env(&runtime));
    assert_eq!(run.status, 0);
    // The header is printed even with `-q`.
    assert!(run.output.starts_with(FOLLOW_HEADER), "{}", run.output);
}

#[test]
fn follow_without_a_server_exits_with_4() {
    let runtime = runtime_dir("fo");
    let run = run_args(&["-f", "rollinglog"], env(&runtime));
    assert_eq!(run.status, 4);
}

fn binary(runtime: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hyperctl"));
    command
        .env_clear()
        .env("XDG_RUNTIME_DIR", runtime)
        .env("HYPERWM_INSTANCE_SIGNATURE", SIGNATURE)
        .stdin(Stdio::null());
    command
}

#[test]
fn sigint_ends_a_follow_with_its_line_and_exit_status_0() {
    let runtime = runtime_dir("fo");
    // A server that sent one line and keeps the connection open.
    let _server = FakeServer::start(&runtime, |_| {
        Reply::Chunks(vec![b"line".to_vec()], Duration::from_secs(30))
    });
    let mut child = binary(&runtime)
        .args(["-f", "rollinglog"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // The header is printed after the handler is installed.
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line + "", FOLLOW_HEADER);

    // SAFETY: signalling a child this test started.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }

    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0), "{status:?} {rest}");
    assert!(
        rest.ends_with("[hyperctl] SIGINT received, closing connection\n"),
        "{rest}"
    );
}

#[test]
fn the_binary_exits_with_the_status_of_the_request() {
    let runtime = runtime_dir("fo");
    let _server = FakeServer::start(&runtime, |request| {
        if request == b"/clients" {
            Reply::Bytes(b"error: nope".to_vec())
        } else {
            Reply::Bytes(b"fine".to_vec())
        }
    });
    let output = binary(&runtime).arg("clients").output().unwrap();
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"error: nope\n");

    let output = binary(&runtime).arg("version").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"fine\n");
}

#[test]
fn the_binary_exits_with_255_for_too_few_arguments() {
    let runtime = runtime_dir("fo");
    let output = binary(&runtime).args(["setprop", "a"]).output().unwrap();
    assert_eq!(output.status.code(), Some(255));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Not enough arguments in '/setprop a', expected at least 3\n"
    );
}

#[test]
fn the_binary_without_arguments_prints_the_usage() {
    let runtime = runtime_dir("fo");
    let output = binary(&runtime).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{}\n", hyperwm_ctl::strings::USAGE)
    );
}

#[test]
fn the_binary_reads_its_environment() {
    let runtime = runtime_dir("fo");
    // No signature.
    let output = binary(&runtime)
        .env_remove("HYPERWM_INSTANCE_SIGNATURE")
        .arg("clients")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));

    // No XDG_RUNTIME_DIR: /run/user/<uid>/hyperwm.
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let output = binary(&runtime)
        .env_remove("XDG_RUNTIME_DIR")
        .arg("clients")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("Couldn't connect to /run/user/{uid}/hyperwm/{SIGNATURE}/.socket.sock. (4)\n")
    );
}

#[test]
fn the_binary_lists_instances_of_its_runtime_directory() {
    let runtime = runtime_dir("fo");
    let dir = instance_dir(&runtime, "h_42_r");
    std::fs::write(
        dir.join("hyperwm.lock"),
        format!("{}\nwayland-9\n", std::process::id()),
    )
    .unwrap();
    let output = binary(&runtime).args(["-j", "instances"]).output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\"instance\": \"h_42_r\""), "{text}");
    assert!(text.contains("\"wl_socket\": \"wayland-9\""), "{text}");
}

#[test]
fn the_binary_dies_of_sigpipe_when_its_reader_leaves() {
    // `hyperctl rollinglog -f | head`: the default action of SIGPIPE is
    // restored, so the follow loop does not run for ever.
    let runtime = runtime_dir("fo");
    let _server = FakeServer::start(&runtime, |_| {
        Reply::Chunks(vec![b"x".to_vec(); 200], Duration::from_millis(20))
    });
    let mut child = binary(&runtime)
        .args(["-f", "rollinglog"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut byte = [0u8; 1];
    stdout.read_exact(&mut byte).unwrap();
    drop(stdout);
    let status = child.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(status.signal(), Some(libc::SIGPIPE));
}

#[test]
fn the_binary_reads_repl_lines_through_the_line_editor() {
    use std::io::Write;
    // Standard input is no terminal: the editor reads plain lines and does
    // not print the prompt (GNU readline would).
    let runtime = runtime_dir("fo");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"ok".to_vec()));
    let mut child = binary(&runtime)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"one\n\ntwo\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"ok\nok\n");
    assert_eq!(server.requests(), ["/repl one", "/repl two"]);
}
