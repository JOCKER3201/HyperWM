// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of hyperctl --batch: with -j, `;` and the whitespace after it become
// `;j/`.

mod common;

use common::{FakeServer, Reply, env, run_args, runtime_dir};
use hyperwm_ctl::request::prefix_json_batch;

#[test]
fn a_batch_is_sent_behind_the_marker_as_one_request() {
    let runtime = runtime_dir("ba");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"ok\n\n\nok".to_vec()));
    let run = run_args(&["--batch", "keyword a b ; dispatch exec x"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(
        server.requests(),
        ["[[BATCH]]keyword a b ; dispatch exec x"]
    );
    // The reply is printed as one block.
    assert_eq!(run.output, "ok\n\n\nok\n");
}

#[test]
fn the_batch_flag_may_come_after_the_commands_and_drops_what_came_before() {
    let runtime = runtime_dir("ba");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"".to_vec()));
    run_args(&["ignored", "--batch", "a;b"], env(&runtime));
    assert_eq!(server.requests(), ["[[BATCH]]a;b"]);
}

#[test]
fn the_batch_arguments_are_joined_with_spaces() {
    let runtime = runtime_dir("ba");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"".to_vec()));
    run_args(
        &["--batch", "dispatch", "exec", "x;", "dispatch", "exec", "y"],
        env(&runtime),
    );
    assert_eq!(
        server.requests(),
        ["[[BATCH]]dispatch exec x; dispatch exec y"]
    );
}

#[test]
fn a_json_batch_asks_every_command_for_json() {
    let runtime = runtime_dir("ba");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"[]".to_vec()));
    let run = run_args(
        &["-j", "--batch", "monitors; clients;  workspaces"],
        env(&runtime),
    );
    assert_eq!(run.status, 0);
    assert_eq!(
        server.requests(),
        ["[[BATCH]]j/monitors;j/clients;j/workspaces"]
    );
}

#[test]
fn only_the_json_flag_is_forwarded_in_batch_mode() {
    let runtime = runtime_dir("ba");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"".to_vec()));
    run_args(&["-r", "-a", "--batch", "clients"], env(&runtime));
    assert_eq!(server.requests(), ["[[BATCH]]clients"]);
}

#[test]
fn the_batch_status_is_always_0() {
    // batchRequest returns void: even a failed request does not change main()'s status.
    let runtime = runtime_dir("ba");
    let run = run_args(&["--batch", "clients"], env(&runtime)); // no server: (4)
    assert_eq!(run.status, 0);
    assert!(run.output.contains("(4)"));

    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(b"error: no".to_vec()));
    let run = run_args(&["--batch", "clients"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(run.output, "error: no\n");
}

#[test]
fn a_batch_without_commands_sends_the_flag_itself() {
    // `find_first_of(' ')` is npos, `npos + 1` is 0: the whole request.
    let runtime = runtime_dir("ba");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"".to_vec()));
    run_args(&["--batch"], env(&runtime));
    assert_eq!(server.requests(), ["[[BATCH]]/--batch"]);
}

#[test]
fn the_json_rewrite_follows_the_regex() {
    // `;` followed by any run of [\t\n\f\r ] (RE2's \s), including none.
    for (input, expected) in [
        ("a", "j/a"),
        ("a;b", "j/a;j/b"),
        ("a; b", "j/a;j/b"),
        ("a;\t \n b", "j/a;j/b"),
        ("a;b;c", "j/a;j/b;j/c"),
        ("a ; b", "j/a ;j/b"),
        ("a;", "j/a;j/"),
        ("a;;b", "j/a;j/;j/b"),
        ("a;\u{b}b", "j/a;j/\u{b}b"), // \v is not RE2's \s
        ("", "j/"),
    ] {
        assert_eq!(prefix_json_batch(input), expected, "{input:?}");
    }
}
