// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The case behind exit code 1 of a request: `socket()` fails (no descriptor
// left). This file holds one test only because it lowers the descriptor limit
// of its own process.

mod common;

use common::{env, run_args, runtime_dir};

#[test]
fn without_a_free_descriptor_the_socket_cannot_be_opened() {
    let runtime = runtime_dir("nd");
    let environment = env(&runtime);

    // A limit of 64 descriptors, all of them in use.
    let limit = libc::rlimit {
        rlim_cur: 64,
        rlim_max: 64,
    };
    // SAFETY: lowering this process's limit; no other thread runs.
    unsafe {
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0);
    }
    let mut held = Vec::new();
    while let Ok(file) = std::fs::File::open("/dev/null") {
        held.push(file);
    }

    let run = run_args(&["clients"], environment.clone());
    assert_eq!(run.status, 1);
    assert_eq!(run.output, "Couldn't open a socket (1)\n");

    let run = run_args(&["monitors"], environment.clone());
    assert_eq!(run.status, 1);
    assert_eq!(run.output, "Couldn't open a socket (1)\n");

    let run = run_args(&["-j", "--batch", "clients"], environment);
    // The batch ignores the status of its request but prints its line.
    assert_eq!(run.status, 0);
    assert_eq!(run.output, "Couldn't open a socket (1)\n");

    drop(held);
}
