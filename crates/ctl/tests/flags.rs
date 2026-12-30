// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of hyperctl's flags and routing against a fake request socket.

mod common;

use common::{
    FakeServer, Reply, SIGNATURE, ScriptedLines, env, run_args, run_with_lines, runtime_dir,
};
use hyperwm_ctl::strings::{
    GETPROP_HELP, NOTIFY_HELP, OUTPUT_HELP, PLUGIN_HELP, SETPROP_HELP, SWITCHXKBLAYOUT_HELP, USAGE,
};

fn ok_server(runtime: &std::path::Path) -> FakeServer {
    FakeServer::start(runtime, |_| Reply::Bytes(b"ok".to_vec()))
}

#[test]
fn no_arguments_print_the_usage_and_exit_with_1() {
    let run = run_args(&[], env(&runtime_dir("fl")));
    assert_eq!(run.status, 1);
    assert_eq!(run.output, format!("{USAGE}\n"));
}

#[test]
fn a_plain_command_is_sent_with_an_empty_flag_prefix() {
    let runtime = runtime_dir("fl");
    let server = FakeServer::start(&runtime, |_| Reply::Bytes(b"[]".to_vec()));
    let run = run_args(&["clients"], env(&runtime));
    assert_eq!(run.status, 0);
    // `log` is `println`: the reply and a newline.
    assert_eq!(run.output, "[]\n");
    assert_eq!(server.requests(), ["/clients"]);
}

#[test]
fn arguments_are_joined_with_single_spaces() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    run_args(&["monitors", "all"], env(&runtime));
    run_args(&["dispatch", "exec", "kitty  --class", "x"], env(&runtime));
    assert_eq!(
        server.requests(),
        ["/monitors all", "/dispatch exec kitty  --class x"]
    );
}

#[test]
fn the_flag_letters_are_sent_in_the_order_given() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    for (args, expected) in [
        (&["-j", "clients"][..], "j/clients"),
        (&["-r", "reload"][..], "r/reload"),
        (&["-a", "clients"][..], "a/clients"),
        (&["-c", "version"][..], "c/version"),
        (&["--config", "version"][..], "c/version"),
        (&["-j", "-r", "monitors", "all"][..], "jr/monitors all"),
        (&["-r", "-j", "-a", "clients"][..], "rja/clients"),
        (&["clients", "-j"][..], "j/clients"),
        (&["-j", "-c", "-r", "-a", "version"][..], "jcra/version"),
    ] {
        let run = run_args(args, env(&runtime));
        assert_eq!(run.status, 0, "{args:?}");
        assert_eq!(*server.requests().last().unwrap(), expected, "{args:?}");
    }
}

#[test]
fn a_repeated_flag_is_an_unknown_flag() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    for flag in ["-j", "-r", "-a", "-c"] {
        let run = run_args(&[flag, flag, "clients"], env(&runtime));
        assert_eq!(run.status, 1, "{flag}");
        assert_eq!(run.output, format!("{USAGE}\n"), "{flag}");
    }
    let run = run_args(&["-c", "--config", "clients"], env(&runtime));
    assert_eq!(run.status, 1);
    assert!(server.requests().is_empty());
}

#[test]
fn an_unknown_flag_prints_the_usage_and_exits_with_1() {
    let runtime = runtime_dir("fl");
    for flag in ["-x", "--nope", "-jj", "-"] {
        let run = run_args(&[flag, "clients"], env(&runtime));
        assert_eq!(run.status, 1, "{flag}");
        assert_eq!(run.output, format!("{USAGE}\n"), "{flag}");
    }
}

#[test]
fn only_flags_and_no_command_print_the_usage() {
    let run = run_args(&["-j", "-r"], env(&runtime_dir("fl")));
    assert_eq!(run.status, 1);
    assert_eq!(run.output, format!("{USAGE}\n"));
}

#[test]
fn quiet_suppresses_the_reply_but_not_the_usage() {
    let runtime = runtime_dir("fl");
    let _server = ok_server(&runtime);
    for flag in ["-q", "--quiet"] {
        let run = run_args(&[flag, "clients"], env(&runtime));
        assert_eq!(run.status, 0);
        assert_eq!(run.output, "", "{flag}");
    }
    let run = run_args(&["-q", "-x"], env(&runtime));
    assert_eq!(run.output, format!("{USAGE}\n"));
}

#[test]
fn quiet_suppresses_the_error_lines_too() {
    let runtime = runtime_dir("fl");
    let run = run_args(&["-q", "clients"], env(&runtime)); // no server
    assert_eq!(run.status, 4);
    assert_eq!(run.output, "");
}

#[test]
fn double_dash_ends_the_flags() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    run_args(&["--", "-j", "-x"], env(&runtime));
    run_args(&["-j", "--", "clients", "-r"], env(&runtime));
    assert_eq!(server.requests(), ["/-j -x", "j/clients -r"]);
}

#[test]
fn negative_numbers_are_arguments_not_flags() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    // `-2` and `-2,` stay arguments (isNumber on the argument or without its last character).
    run_args(&["dispatch", "workspace", "-2"], env(&runtime));
    run_args(&["dispatch", "movewindow", "-2,"], env(&runtime));
    run_args(&["dispatch", "resizeactive", "-10.5"], env(&runtime));
    assert_eq!(
        server.requests(),
        [
            "/dispatch workspace -2",
            "/dispatch movewindow -2,",
            "/dispatch resizeactive -10.5"
        ]
    );
}

#[test]
fn the_empty_argument_is_an_argument() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    run_args(&["dispatch", "exec", ""], env(&runtime));
    assert_eq!(server.requests(), ["/dispatch exec "]);
}

#[test]
fn help_prints_the_text_of_the_command_named_first_and_exits_with_1() {
    let runtime = runtime_dir("fl");
    for (command, text) in [
        ("notify", NOTIFY_HELP),
        ("output", OUTPUT_HELP),
        ("plugin", PLUGIN_HELP),
        ("setprop", SETPROP_HELP),
        ("getprop", GETPROP_HELP),
        ("switchxkblayout", SWITCHXKBLAYOUT_HELP),
        ("clients", USAGE),
        ("--help", USAGE),
    ] {
        let run = run_args(&[command, "--help"], env(&runtime));
        assert_eq!(run.status, 1, "{command}");
        assert_eq!(run.output, format!("{text}\n"), "{command}");
    }
    // The command is the FIRST argument, not the last one before --help.
    let run = run_args(&["-j", "notify", "--help"], env(&runtime));
    assert_eq!(run.output, format!("{USAGE}\n"));
}

#[test]
fn help_is_printed_even_when_quiet() {
    let run = run_args(&["notify", "-q", "--help"], env(&runtime_dir("fl")));
    assert_eq!(run.output, format!("{NOTIFY_HELP}\n"));
    // `-q` first makes it the first argument, which has no help text of its own.
    let run = run_args(&["-q", "notify", "--help"], env(&runtime_dir("fl")));
    assert_eq!(run.output, format!("{USAGE}\n"));
}

#[test]
fn help_after_double_dash_is_a_request_that_prints_the_usage() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    let run = run_args(&["--", "--help"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(run.output, format!("{USAGE}\n"));
    assert!(server.requests().is_empty());
}

#[test]
fn the_usage_texts_name_the_binary() {
    for text in [
        USAGE,
        NOTIFY_HELP,
        OUTPUT_HELP,
        PLUGIN_HELP,
        SETPROP_HELP,
        GETPROP_HELP,
    ] {
        assert!(text.starts_with("usage: hyperctl [flags] "), "{text}");
    }
    assert!(SWITCHXKBLAYOUT_HELP.starts_with("usage: [flags] switchxkblayout"));
    // The usage text lists these commands and flags.
    for command in [
        "activewindow",
        "workspaces",
        "workspacerules",
        "systeminfo",
        "rollinglog",
    ] {
        assert!(USAGE.contains(command), "{command}");
    }
    for flag in [
        "-j ",
        "-r ",
        "--batch ",
        "--instance (-i) ",
        "--quiet (-q) ",
    ] {
        assert!(USAGE.contains(flag), "{flag}");
    }
    assert!(USAGE.ends_with("(three dots)"));
}

#[test]
fn follow_with_another_command_is_refused() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    for flag in ["-f", "--follow"] {
        let run = run_args(&[flag, "clients"], env(&runtime));
        assert_eq!(run.status, 1);
        assert_eq!(
            run.output,
            "only 'rollinglog' command supports '--follow' option\n"
        );
    }
    assert!(server.requests().is_empty());
}

#[test]
fn commands_with_a_minimum_of_arguments_are_checked_before_sending() {
    // (command line, the number of spaces the request requires in the request)
    for (command, min) in [
        ("switchxkblayout", 2),
        ("seterror", 1),
        ("setprop", 3),
        ("plugin", 1),
        ("notify", 2),
        ("output", 2),
        ("setcursor", 1),
        ("dispatch", 1),
        ("keyword", 2),
        ("decorations", 1),
        ("eval", 1),
    ] {
        let runtime = runtime_dir("fl");
        let server = ok_server(&runtime);

        // One argument too few.
        let mut args = vec![command];
        args.extend(std::iter::repeat_n("a", min - 1));
        let run = run_args(&args, env(&runtime));
        let request = format!("/{}", args.join(" "));
        assert_eq!(run.status, -1, "{command}");
        assert_eq!(
            run.output,
            format!("Not enough arguments in '{request}', expected at least {min}\n"),
            "{command}"
        );
        assert!(server.requests().is_empty(), "{command}");

        // Exactly enough.
        args.push("a");
        let run = run_args(&args, env(&runtime));
        assert_eq!(run.status, 0, "{command}");
        assert_eq!(
            server.requests(),
            [format!("/{}", args.join(" "))],
            "{command}"
        );
    }
}

#[test]
fn dismissnotify_needs_no_argument_and_is_not_notify() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    let run = run_args(&["dismissnotify"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(server.requests(), ["/dismissnotify"]);
    // `notify` needs two spaces.
    let run = run_args(&["notify", "1"], env(&runtime));
    assert_eq!(run.status, -1);
}

#[test]
fn the_argument_count_is_the_number_of_spaces_in_the_whole_request() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    // One argument holding two spaces satisfies `setprop`'s minimum of 3 with `/setprop x y z`.
    let run = run_args(&["setprop", "a b c"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(server.requests(), ["/setprop a b c"]);
}

#[test]
fn routing_is_by_substring_of_the_whole_request() {
    // An argument that contains `/dispatch` routes the request as a dispatch
    // (the routing tests the whole request for each command).
    let runtime = runtime_dir("fl");
    let _server = ok_server(&runtime);
    let run = run_args(&["foo/dispatch"], env(&runtime));
    assert_eq!(run.status, -1);
    assert!(run.output.contains("expected at least 1"));
}

#[test]
fn the_reply_is_printed_with_one_newline_added() {
    let runtime = runtime_dir("fl");
    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(b"line one\nline two\n".to_vec()));
    let run = run_args(&["version"], env(&runtime));
    assert_eq!(run.output, "line one\nline two\n\n");
}

#[test]
fn an_empty_reply_prints_an_empty_line() {
    let runtime = runtime_dir("fl");
    let _server = FakeServer::start(&runtime, |_| Reply::Nothing);
    let run = run_args(&["dispatch", "exec", "x"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(run.output, "\n");
}

#[test]
fn a_long_reply_is_read_to_the_end() {
    let runtime = runtime_dir("fl");
    let big = "x".repeat(100_000);
    let reply = big.clone().into_bytes();
    let _server = FakeServer::start(&runtime, move |_| Reply::Bytes(reply.clone()));
    let run = run_args(&["clients"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(run.output, format!("{big}\n"));
}

#[test]
fn a_reply_that_is_not_utf8_is_passed_on_unchanged() {
    use hyperwm_ctl::Client;
    let runtime = runtime_dir("fl");
    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(vec![0xff, 0xfe, b'a']));
    let mut out = Vec::new();
    let mut client = Client::new(env(&runtime), &mut out);
    client.instance_signature = SIGNATURE.into();
    assert_eq!(client.request("/clients", 0, false, false), 0);
    assert_eq!(out, [0xff, 0xfe, b'a', b'\n']);
}

#[test]
fn the_signature_comes_from_the_environment() {
    let runtime = runtime_dir("fl");
    let dir = common::instance_dir(&runtime, "other_9_b");
    let server = FakeServer::start_at(&dir.join(".socket.sock"), |_| {
        Reply::Bytes(b"other".to_vec())
    });
    let mut environment = env(&runtime);
    environment.instance_signature = Some("other_9_b".into());
    let run = run_args(&["version"], environment);
    assert_eq!(run.output, "other\n");
    assert_eq!(server.requests(), ["/version"]);
}

#[test]
fn eval_and_plugin_requests_reach_the_server_whose_error_exits_with_7() {
    // A failing Lua string (and a plugin request, since HyperWM has no plugins) gets an `error: ...`
    // reply, which the client reports with status 7.
    let runtime = runtime_dir("fl");
    let _server = FakeServer::start(&runtime, |_| {
        Reply::Bytes(b"error: [string \"eval\"]:1: boom".to_vec())
    });
    let run = run_args(&["eval", "print(1)"], env(&runtime));
    assert_eq!(run.status, 7);
    assert_eq!(run.output, "error: [string \"eval\"]:1: boom\n");
}

#[test]
fn repl_with_code_is_a_single_request_needing_one_argument() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    let run = run_args(&["repl", "return 1"], env(&runtime));
    assert_eq!(run.status, 0);
    assert_eq!(server.requests(), ["/repl return 1"]);
}

#[test]
fn the_interactive_repl_sends_every_line_and_keeps_the_history() {
    let runtime = runtime_dir("fl");
    let server = ok_server(&runtime);
    let mut lines = ScriptedLines::new(&["one", "", "two"]);
    let run = run_with_lines(&["repl"], env(&runtime), &mut lines);
    assert_eq!(run.status, 0);
    // The empty line is not sent and not added to the history.
    assert_eq!(server.requests(), ["/repl one", "/repl two"]);
    assert_eq!(lines.history, ["one", "two"]);
    assert_eq!(lines.prompts, ["> ", "> ", "> ", "> "]);
    assert_eq!(run.output, "ok\nok\n");
}

#[test]
fn the_repl_continues_an_incomplete_line_with_the_other_prompt() {
    let runtime = runtime_dir("fl");
    let server = FakeServer::start(&runtime, |request| {
        // `error: 3 ... <eof>` is the reply for an unfinished chunk of code.
        if request == b"/repl for i=1,2 do" {
            Reply::Bytes(b"error: 3 [string]:1: 'end' expected near <eof>".to_vec())
        } else {
            Reply::Bytes(b"done".to_vec())
        }
    });
    let mut lines = ScriptedLines::new(&["for i=1,2 do", "end"]);
    let run = run_with_lines(&["repl"], env(&runtime), &mut lines);
    assert_eq!(run.status, 0);
    assert_eq!(
        server.requests(),
        ["/repl for i=1,2 do", "/repl for i=1,2 do\nend"]
    );
    assert_eq!(lines.prompts, ["> ", ">> ", "> "]);
    // The incomplete reply is not printed; the line is added to the history once, complete.
    assert_eq!(run.output, "done\n");
    assert_eq!(lines.history, ["for i=1,2 do\nend"]);
}

#[test]
fn the_repl_status_is_that_of_the_last_request() {
    let runtime = runtime_dir("fl");
    let _server = FakeServer::start(&runtime, |_| Reply::Bytes(b"error: no scripting".to_vec()));
    let mut lines = ScriptedLines::new(&["x"]);
    let run = run_with_lines(&["repl"], env(&runtime), &mut lines);
    assert_eq!(run.status, 7);
    assert_eq!(run.output, "error: no scripting\n");
}

#[test]
fn the_repl_without_input_exits_with_0() {
    let runtime = runtime_dir("fl");
    let mut lines = ScriptedLines::new(&[]);
    let run = run_with_lines(&["repl"], env(&runtime), &mut lines);
    assert_eq!(run.status, 0);
    assert_eq!(lines.prompts, ["> "]);
}
