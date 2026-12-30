// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of instance discovery and of `hyperctl instances`.

mod common;

use common::{FakeServer, Reply, env, instance_dir, run_args, runtime_dir, write_lock};
use hyperwm_ctl::{InstanceData, instances, parse_instance};
use std::path::Path;

/// A pid that exists (this process).
fn alive() -> u32 {
    std::process::id()
}

/// A pid that does not exist: the pid of a child that has been waited for.
fn dead() -> u32 {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_hyperctl"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn add(runtime: &Path, id: &str, lock: &str) {
    write_lock(&instance_dir(runtime, id), lock);
}

#[test]
fn an_instance_is_a_directory_with_a_lock_file() {
    let runtime = runtime_dir("in");
    add(
        &runtime,
        "abc_100_xyz",
        &format!("{}\nwayland-1\n", alive()),
    );
    let found = instances(&env(&runtime));
    assert_eq!(
        found,
        [InstanceData {
            id: "abc_100_xyz".into(),
            time: 100,
            pid: alive() as u64,
            wl_socket: "wayland-1".into(),
        }]
    );
}

#[test]
fn the_signature_may_have_an_empty_hash() {
    // HyperWM's signatures start with `_` (an empty commit hash).
    let runtime = runtime_dir("in");
    add(&runtime, "_100_xyz", &format!("{}\nwayland-1\n", alive()));
    assert_eq!(instances(&env(&runtime)).len(), 1);
}

#[test]
fn the_name_must_have_two_underscores_around_a_number() {
    let runtime = runtime_dir("in");
    let lock = format!("{}\nwayland-1\n", alive());
    for id in [
        "nounderscore",
        "one_underscore",
        "a_b_c",
        "a_1x_c",
        "a__c",
        "a_-5_c",
        "a_+5_c",
        "a_ 5_c",
    ] {
        add(&runtime, id, &lock);
        assert!(
            parse_instance(&runtime.join("hyperwm").join(id)).is_none(),
            "{id}"
        );
    }
    // More underscores: the number is between the first and the last.
    assert!(
        parse_instance(&{
            add(&runtime, "a_1_b_2", &lock);
            runtime.join("hyperwm").join("a_1_b_2")
        })
        .is_none()
    ); // "1_b" is not a number
    add(&runtime, "a_17_b", &lock);
    assert_eq!(
        parse_instance(&runtime.join("hyperwm").join("a_17_b"))
            .unwrap()
            .time,
        17
    );
    // A time that does not fit an u64.
    add(&runtime, "a_99999999999999999999_b", &lock);
    assert!(parse_instance(&runtime.join("hyperwm").join("a_99999999999999999999_b")).is_none());
}

#[test]
fn the_lock_file_must_have_the_expected_shape() {
    let runtime = runtime_dir("in");
    let pid = alive();
    for (name, lock, valid) in [
        ("ok1", format!("{pid}\nsock\n"), true),
        ("ok2", format!("{pid}\nsock"), true), // no final newline
        ("ok3", format!("{pid}\nsock\n\n"), true), // an empty third line
        ("ok4", format!("{pid}\n\n"), true),   // an empty socket name
        ("no_file_content", String::new(), false),
        ("only_pid", format!("{pid}\n"), false),
        ("only_pid2", format!("{pid}"), false),
        ("extra", format!("{pid}\nsock\nmore\n"), false),
        ("badpid", "abc\nsock\n".to_string(), false),
        ("spacepid", format!("{pid} \nsock\n"), false),
        ("crlf", format!("{pid}\r\nsock\r\n"), false),
    ] {
        let id = format!("h_5_{name}");
        add(&runtime, &id, &lock);
        let parsed = parse_instance(&runtime.join("hyperwm").join(&id));
        assert_eq!(parsed.is_some(), valid, "{name}");
    }
    assert_eq!(
        parse_instance(&runtime.join("hyperwm").join("h_5_ok4"))
            .unwrap()
            .wl_socket,
        ""
    );
}

#[test]
fn a_directory_without_a_lock_file_and_a_plain_file_are_no_instances() {
    let runtime = runtime_dir("in");
    instance_dir(&runtime, "h_5_nolock");
    std::fs::write(
        runtime.join("hyperwm").join("h_6_file"),
        format!("{}\nsock\n", alive()),
    )
    .unwrap();
    assert!(instances(&env(&runtime)).is_empty());
}

#[test]
fn a_missing_runtime_directory_gives_no_instances() {
    let runtime = runtime_dir("in");
    assert!(instances(&env(&runtime)).is_empty());
}

#[test]
fn instances_of_dead_processes_are_dropped() {
    let runtime = runtime_dir("in");
    add(&runtime, "h_5_dead", &format!("{}\nsock\n", dead()));
    add(&runtime, "h_6_live", &format!("{}\nsock\n", alive()));
    let found = instances(&env(&runtime));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "h_6_live");
}

#[test]
fn instances_are_sorted_by_start_time() {
    let runtime = runtime_dir("in");
    let lock = format!("{}\nsock\n", alive());
    add(&runtime, "z_300_a", &lock);
    add(&runtime, "a_100_b", &lock);
    add(&runtime, "m_200_c", &lock);
    let ids: Vec<String> = instances(&env(&runtime))
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, ["a_100_b", "m_200_c", "z_300_a"]);
}

#[test]
fn the_instances_command_prints_text() {
    let runtime = runtime_dir("in");
    let pid = alive();
    add(&runtime, "a_100_b", &format!("{pid}\nwayland-0\n"));
    add(&runtime, "c_200_d", &format!("{pid}\nwayland-1\n"));
    let run = run_args(&["instances"], env(&runtime));
    assert_eq!(run.status, 0);
    // Per instance `instance ID:\n\ttime: T\n\tpid: P\n\twl socket: S\n\n`, then `log`
    // adds the result's own `\n` and println's.
    assert_eq!(
        run.output,
        format!(
            "instance a_100_b:\n\ttime: 100\n\tpid: {pid}\n\twl socket: wayland-0\n\n\
             instance c_200_d:\n\ttime: 200\n\tpid: {pid}\n\twl socket: wayland-1\n\n\n\n"
        )
    );
}

#[test]
fn the_instances_command_prints_json() {
    let runtime = runtime_dir("in");
    let pid = alive();
    add(&runtime, "a_100_b", &format!("{pid}\nwayland-0\n"));
    add(&runtime, "c_200_d", &format!("{pid}\nwayland-1\n"));
    let run = run_args(&["-j", "instances"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(
        run.output,
        format!(
            "[\n{{\n    \"instance\": \"a_100_b\",\n    \"time\": 100,\n    \"pid\": {pid},\n    \"wl_socket\": \"wayland-0\"\n}},\n\
             {{\n    \"instance\": \"c_200_d\",\n    \"time\": 200,\n    \"pid\": {pid},\n    \"wl_socket\": \"wayland-1\"\n}}\n]\n\n"
        )
    );
}

#[test]
fn the_instances_command_without_instances() {
    let runtime = runtime_dir("in");
    let run = run_args(&["instances"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(run.output, "\n\n");
    // The bracket itself is popped: only the closing line is left.
    let run = run_args(&["-j", "instances"], env(&runtime));
    assert_eq!(run.output, "\n]\n\n");
}

#[test]
fn the_instances_command_needs_no_instance_signature() {
    let runtime = runtime_dir("in");
    let mut environment = env(&runtime);
    environment.instance_signature = None;
    assert_eq!(run_args(&["instances"], environment).status, 0);
}

#[test]
fn the_instances_command_is_quiet_with_q() {
    let runtime = runtime_dir("in");
    add(&runtime, "a_100_b", &format!("{}\nwayland-0\n", alive()));
    assert_eq!(run_args(&["-q", "instances"], env(&runtime)).output, "");
}

#[test]
fn an_instance_is_selected_by_signature_with_i() {
    let runtime = runtime_dir("in");
    let dir = instance_dir(&runtime, "sel_7_x");
    let server = FakeServer::start_at(&dir.join(".socket.sock"), |_| Reply::Bytes(b"sel".to_vec()));
    for flag in ["-i", "--instance"] {
        let mut environment = env(&runtime);
        environment.instance_signature = None; // the flag replaces the variable
        let run = run_args(&[flag, "sel_7_x", "version"], environment);
        assert_eq!(run.status, 0, "{flag}");
        assert_eq!(run.output, "sel\n");
    }
    assert_eq!(server.requests(), ["/version", "/version"]);
}

#[test]
fn an_instance_is_selected_by_index_with_i() {
    let runtime = runtime_dir("in");
    let pid = alive();
    add(&runtime, "n_200_b", &format!("{pid}\nsock\n"));
    add(&runtime, "o_100_a", &format!("{pid}\nsock\n"));
    let older = FakeServer::start_at(
        &instance_dir(&runtime, "o_100_a").join(".socket.sock"),
        |_| Reply::Bytes(b"older".to_vec()),
    );
    let newer = FakeServer::start_at(
        &instance_dir(&runtime, "n_200_b").join(".socket.sock"),
        |_| Reply::Bytes(b"newer".to_vec()),
    );
    assert_eq!(
        run_args(&["-i", "0", "version"], env(&runtime)).output,
        "older\n"
    );
    assert_eq!(
        run_args(&["-i", "1", "version"], env(&runtime)).output,
        "newer\n"
    );
    assert_eq!(older.requests().len(), 1);
    assert_eq!(newer.requests().len(), 1);
}

#[test]
fn an_unknown_index_is_no_such_instance() {
    let runtime = runtime_dir("in");
    add(&runtime, "n_200_b", &format!("{}\nsock\n", alive()));
    for index in ["1", "5", "-1", "99999999999999999999"] {
        let run = run_args(&["-i", index, "version"], env(&runtime));
        assert_eq!(run.status, 1, "{index}");
        assert_eq!(run.output, "no such instance\n\n", "{index}");
    }
}

#[test]
fn an_instance_that_is_neither_signature_nor_number_is_invalid() {
    let runtime = runtime_dir("in");
    for value in ["abc", "1.5", "0x1"] {
        let run = run_args(&["-i", value, "version"], env(&runtime));
        assert_eq!(run.status, 1, "{value}");
        assert_eq!(run.output, "instance invalid\n\n", "{value}");
    }
}

#[test]
fn i_without_a_value_prints_the_usage() {
    let run = run_args(&["version", "-i"], env(&runtime_dir("in")));
    assert_eq!(run.status, 1);
    assert_eq!(run.output, format!("{}\n", hyperwm_ctl::strings::USAGE));
}

#[test]
fn the_value_of_i_may_look_like_a_flag() {
    let runtime = runtime_dir("in");
    let run = run_args(&["-i", "-j", "version"], env(&runtime));
    // `-j` is taken as the value: not a number, no underscore.
    assert_eq!(run.output, "instance invalid\n\n");
}

#[test]
fn quiet_hides_the_instance_errors() {
    let run = run_args(&["-q", "-i", "abc", "version"], env(&runtime_dir("in")));
    assert_eq!(run.status, 1);
    assert_eq!(run.output, "");
}
