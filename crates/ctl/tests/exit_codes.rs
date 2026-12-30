// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of hyperctl's exit codes and error lines against a fake request
// socket.

mod common;

use std::time::{Duration, Instant};

use common::{FakeServer, Reply, SIGNATURE, env, instance_dir, run_args, runtime_dir};
use hyperwm_ctl::{Client, IpcError, ipc};

#[test]
fn a_reply_without_an_error_exits_with_0() {
    let runtime = runtime_dir("ec");
    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(b"ok".to_vec()));
    let run = run_args(&["dispatch", "exec", "x"], env(&runtime));
    assert_eq!(run.status, 0);
}

#[test]
fn other_error_strings_of_the_server_still_exit_with_0() {
    for reply in [
        "unknown request",
        "invalid arg 1",
        "window not found",
        "not enough args",
    ] {
        let runtime = runtime_dir("ec");
        let _server = FakeServer::start(&runtime, move |_| Reply::Bytes(reply.as_bytes().to_vec()));
        let run = run_args(&["dispatch", "x"], env(&runtime));
        assert_eq!(run.status, 0, "{reply}");
        assert_eq!(run.output, format!("{reply}\n"));
    }
}

#[test]
fn a_reply_starting_with_error_colon_exits_with_7() {
    let runtime = runtime_dir("ec");
    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(b"error: broken".to_vec()));
    let run = run_args(&["dispatch", "x"], env(&runtime));
    assert_eq!(run.status, 7);
    assert_eq!(run.output, "error: broken\n");
}

#[test]
fn error_must_start_the_reply_and_carry_the_colon() {
    for reply in ["an error: x", "error x", " error:", "Error: x"] {
        let runtime = runtime_dir("ec");
        let _server = FakeServer::start(&runtime, move |_| Reply::Bytes(reply.as_bytes().to_vec()));
        let run = run_args(&["dispatch", "x"], env(&runtime));
        assert_eq!(run.status, 0, "{reply}");
    }
}

#[test]
fn a_missing_signature_in_main_exits_with_1() {
    let runtime = runtime_dir("ec");
    let mut environment = env(&runtime);
    environment.instance_signature = None;
    let run = run_args(&["clients"], environment);
    assert_eq!(run.status, 1);
    assert_eq!(
        run.output,
        "HYPERWM_INSTANCE_SIGNATURE not set! (is HyperWM running?)\n\n"
    );
}

#[test]
fn an_empty_signature_exits_with_3_in_request() {
    // `getenv` returns "" for a variable that is set but empty: main() takes
    // it, and request() refuses it.
    let runtime = runtime_dir("ec");
    let mut environment = env(&runtime);
    environment.instance_signature = Some("".into());
    let run = run_args(&["clients"], environment);
    assert_eq!(run.status, 3);
    assert_eq!(
        run.output,
        "HYPERWM_INSTANCE_SIGNATURE was not set! (Is HyperWM running?) (3)\n"
    );
}

#[test]
fn no_server_exits_with_4_and_names_the_socket() {
    let runtime = runtime_dir("ec");
    let run = run_args(&["clients"], env(&runtime));
    assert_eq!(run.status, 4);
    assert_eq!(
        run.output,
        format!(
            "Couldn't connect to {}/hyperwm/{SIGNATURE}/.socket.sock. (4)\n",
            runtime.display()
        )
    );
}

#[test]
fn a_stale_socket_file_exits_with_4() {
    // A socket file nobody listens on.
    let runtime = runtime_dir("ec");
    let dir = instance_dir(&runtime, SIGNATURE);
    drop(std::os::unix::net::UnixListener::bind(dir.join(".socket.sock")).unwrap());
    let run = run_args(&["clients"], env(&runtime));
    assert_eq!(run.status, 4);
}

#[test]
fn without_xdg_runtime_dir_the_socket_is_below_run_user_uid() {
    let mut environment = env(&runtime_dir("ec"));
    environment.xdg_runtime_dir = None;
    environment.uid = 4242;
    let run = run_args(&["clients"], environment);
    assert_eq!(run.status, 4);
    assert_eq!(
        run.output,
        format!("Couldn't connect to /run/user/4242/hyperwm/{SIGNATURE}/.socket.sock. (4)\n")
    );
}

#[test]
fn an_empty_xdg_runtime_dir_gives_hyperwm_at_the_root() {
    let mut environment = env(&runtime_dir("ec"));
    environment.xdg_runtime_dir = Some("".into());
    let run = run_args(&["clients"], environment);
    assert_eq!(run.status, 4);
    assert_eq!(
        run.output,
        format!("Couldn't connect to /hyperwm/{SIGNATURE}/.socket.sock. (4)\n")
    );
}

#[test]
fn a_path_longer_than_sun_path_is_cut_like_strncpy_cuts_it() {
    // The path is cut to 107 bytes and connect() tries the cut path, which
    // does not exist; the message names the full path.
    let runtime = runtime_dir("ec");
    let mut environment = env(&runtime);
    environment.instance_signature = Some("x".repeat(120).into());
    let run = run_args(&["clients"], environment);
    assert_eq!(run.status, 4);
    assert!(run.output.starts_with("Couldn't connect to "));
    assert!(run.output.ends_with("/.socket.sock. (4)\n"));
}

#[test]
fn a_request_the_server_does_not_read_exits_with_5() {
    // A request larger than the socket buffer, a server that closes without
    // reading it all: the write fails (EPIPE or ECONNRESET).
    let runtime = runtime_dir("ec");
    let _server = FakeServer::start(&runtime, |_| Reply::Nothing);
    let big = "a".repeat(8 * 1024 * 1024);
    let run = run_args(&["dispatch", "exec", &big], env(&runtime));
    assert_eq!(run.status, 5);
    assert_eq!(run.output, "Couldn't write (5)\n");
}

#[test]
fn a_server_that_does_not_answer_in_five_seconds_exits_with_6() {
    let runtime = runtime_dir("ec");
    let _server = FakeServer::start(&runtime, |_| Reply::Stall(Duration::from_secs(7)));
    let started = Instant::now();
    let run = run_args(&["clients"], env(&runtime));
    let elapsed = started.elapsed();
    assert_eq!(run.status, 6);
    assert_eq!(
        run.output,
        "HyperWM IPC didn't respond in time\n\nCouldn't read (6)\n"
    );
    assert!(elapsed >= Duration::from_secs(5), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(7), "{elapsed:?}");
}

#[test]
fn not_enough_arguments_exit_with_minus_one() {
    let runtime = runtime_dir("ec");
    let run = run_args(&["setprop", "a"], env(&runtime));
    assert_eq!(run.status, -1);
    assert_eq!(
        run.output,
        "Not enough arguments in '/setprop a', expected at least 3\n"
    );
}

#[test]
fn the_ipc_errors_carry_the_exit_codes_and_lines() {
    let socket = |msg: &str| std::io::Error::other(msg.to_string());
    let cases = [
        (
            IpcError::Socket(socket("x")),
            1,
            vec!["Couldn't open a socket (1)"],
        ),
        (
            IpcError::Timeout(socket("x")),
            2,
            vec!["Couldn't set socket timeout (2)"],
        ),
        (
            IpcError::NoInstance,
            3,
            vec!["HYPERWM_INSTANCE_SIGNATURE was not set! (Is HyperWM running?) (3)"],
        ),
        (
            IpcError::Connect {
                path: "/p".into(),
                error: socket("x"),
            },
            4,
            vec!["Couldn't connect to /p. (4)"],
        ),
        (IpcError::Write(socket("x")), 5, vec!["Couldn't write (5)"]),
        (
            IpcError::Read {
                timed_out: true,
                error: socket("x"),
            },
            6,
            vec!["HyperWM IPC didn't respond in time\n", "Couldn't read (6)"],
        ),
        (
            IpcError::Read {
                timed_out: false,
                error: socket("x"),
            },
            6,
            vec!["Couldn't read (6)"],
        ),
    ];
    for (error, code, lines) in cases {
        assert_eq!(error.exit_code(), code);
        assert_eq!(error.log_lines(), lines);
    }
}

#[test]
fn send_returns_the_reply_for_other_programs() {
    let runtime = runtime_dir("ec");
    let server = FakeServer::start(&runtime, |request| {
        let mut reply = b"re:".to_vec();
        reply.extend_from_slice(request);
        Reply::Bytes(reply)
    });
    let path = runtime.join("hyperwm").join(SIGNATURE).join(".socket.sock");
    let reply = ipc::send(&path, b"j/clients", Some(ipc::REQUEST_TIMEOUT)).unwrap();
    assert_eq!(reply, b"re:j/clients");
    assert_eq!(server.requests(), ["j/clients"]);

    let missing = runtime.join("none.sock");
    let error = ipc::send(&missing, b"x", None).unwrap_err();
    assert_eq!(error.exit_code(), 4);
}

#[test]
fn the_client_can_be_used_without_main() {
    let runtime = runtime_dir("ec");
    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(b"[]".to_vec()));
    let mut out = Vec::new();
    let mut client = Client::new(env(&runtime), &mut out);
    client.instance_signature = SIGNATURE.into();
    assert_eq!(client.request("j/workspaces", 0, false, false), 0);
    assert_eq!(out, b"[]\n");
}

#[test]
fn strerror_drops_the_rust_suffix() {
    let error = std::io::Error::from_raw_os_error(2);
    assert_eq!(ipc::strerror(&error), "No such file or directory");
}

#[test]
fn request_at_sends_one_request_to_an_instance_of_a_runtime_directory() {
    let runtime = runtime_dir("ec");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"[{\"x\":1}]".to_vec()));
    let reply = hyperwm_ctl::request_at(&runtime, SIGNATURE, "j/clients").unwrap();
    assert_eq!(reply, "[{\"x\":1}]");
    assert_eq!(server.requests(), ["j/clients"]);

    assert_eq!(
        hyperwm_ctl::request_at(&runtime, "", "x")
            .unwrap_err()
            .exit_code(),
        3
    );
    assert_eq!(
        hyperwm_ctl::request_at(&runtime, "gone_1_x", "x")
            .unwrap_err()
            .exit_code(),
        4
    );
}

#[test]
fn the_receive_timeout_cannot_be_set_on_something_that_is_no_socket() {
    // The case behind exit code 2 (`Couldn't set socket timeout (2)`).
    let file: std::os::fd::OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
    assert!(ipc::set_receive_timeout(&file, Duration::from_secs(5)).is_err());
}
