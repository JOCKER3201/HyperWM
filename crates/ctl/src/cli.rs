// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// `run(args, env, out, lines)` takes the arguments after the program's name, the environment, the output and the line reader as parameters, so the tests run every flag in process against a fake server socket; `main.rs` passes the process's own.
// The interactive line editor is `hyperwm_lineedit::readline` and `add_history` behind the `LineReader` trait (the tests feed lines to it); unlike GNU readline, the editor does not print the prompt when standard input is not a terminal.
// An `--instance` number that does not fit in 64 bits is "no such instance".
// The interactive `repl` loop sends every line to the compositor's Lua state (docs/SCRIPTING.md); a line whose error ends in `<eof>` is incomplete and the next line continues it, and the loop ends with exit status 7 at ^D when the last reply was an `error:` reply.

//! The command line of `hyperctl`: flags, instance selection and the
//! routing of a request.

use std::io::Write;

use hyperwm_utils::string::is_number;

use crate::environment::Environment;
use crate::instance::instances;
use crate::request::Client;
use crate::strings::{
    GETPROP_HELP, NOTIFY_HELP, OUTPUT_HELP, PLUGIN_HELP, SETPROP_HELP, SWITCHXKBLAYOUT_HELP, USAGE,
};

/// What the interactive `repl` mode reads its lines with.
pub trait LineReader {
    /// Reads one line after printing `prompt`: `None` at the end of the input
    /// (^D).
    fn read_line(&mut self, prompt: &str) -> Option<String>;
    /// Adds `line` to the history.
    fn add_history(&mut self, line: &str);
}

/// The line editor of the workspace, `hyperwm-lineedit`.
pub struct LineeditReader;

impl LineReader for LineeditReader {
    fn read_line(&mut self, prompt: &str) -> Option<String> {
        hyperwm_lineedit::readline(prompt)
    }

    fn add_history(&mut self, line: &str) {
        hyperwm_lineedit::add_history(line);
    }
}

/// The help text `--help` prints for the command named first on the line.
fn help_for(command: &str) -> &'static str {
    match command {
        "notify" => NOTIFY_HELP,
        "output" => OUTPUT_HELP,
        "plugin" => PLUGIN_HELP,
        "setprop" => SETPROP_HELP,
        "getprop" => GETPROP_HELP,
        "switchxkblayout" => SWITCHXKBLAYOUT_HELP,
        _ => USAGE,
    }
}

/// The requests that need a minimum of arguments (the number of spaces in
/// the whole request), in the order they are tested: the request is routed
/// by the first needle it contains.
const ROUTES: [(&str, usize); 12] = [
    ("/switchxkblayout", 2),
    ("/seterror", 1),
    ("/setprop", 3),
    ("/plugin", 1),
    ("/dismissnotify", 0),
    ("/notify", 2),
    ("/output", 2),
    ("/setcursor", 1),
    ("/dispatch", 1),
    ("/keyword", 2),
    ("/decorations", 1),
    ("/eval", 1),
];

/// Runs `hyperctl` with the arguments after the program's name.
/// Returns the exit status (-1 is 255 as a process's).
pub fn run(
    args: &[String],
    env: Environment,
    out: &mut dyn Write,
    lines: &mut dyn LineReader,
) -> i32 {
    let mut client = Client::new(env, out);

    if args.is_empty() {
        client.println(USAGE);
        return 1;
    }

    let mut parse_args = true;
    let mut full_request = String::new();
    let mut full_args = String::new();
    let mut json = false;
    let mut need_roll = false;
    let mut override_instance = String::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();

        if arg == "--" {
            // Stop parsing arguments after --
            parse_args = false;
            i += 1;
            continue;
        }

        if parse_args && arg.starts_with('-') && !is_number_argument(arg) {
            // parse
            if arg == "-j" && !full_args.contains('j') {
                full_args.push('j');
                json = true;
            } else if arg == "-r" && !full_args.contains('r') {
                full_args.push('r');
            } else if arg == "-a" && !full_args.contains('a') {
                full_args.push('a');
            } else if (arg == "-c" || arg == "--config") && !full_args.contains('c') {
                full_args.push('c');
            } else if (arg == "-f" || arg == "--follow") && !full_args.contains('f') {
                full_args.push('f');
                need_roll = true;
            } else if arg == "--batch" {
                full_request = "--batch ".to_string();
            } else if arg == "--instance" || arg == "-i" {
                i += 1;

                if i >= args.len() {
                    client.println(USAGE);
                    return 1;
                }

                override_instance = args[i].clone();
            } else if arg == "-q" || arg == "--quiet" {
                client.quiet = true;
            } else if arg == "--help" {
                client.println(help_for(&args[0]));
                return 1;
            } else {
                client.println(USAGE);
                return 1;
            }

            i += 1;
            continue;
        }

        full_request += &format!("{arg} ");
        i += 1;
    }

    if full_request.is_empty() {
        client.println(USAGE);
        return 1;
    }

    full_request.pop(); // remove trailing space

    let full_request = format!("{full_args}/{full_request}");

    // `instances` does not need an instance signature.
    if full_request.contains("/instances") {
        client.instances_request(json);
        return 0;
    }

    if need_roll && !full_request.contains("/rollinglog") {
        client.log("only 'rollinglog' command supports '--follow' option");
        return 1;
    }

    if override_instance.contains('_') {
        client.instance_signature = override_instance.into();
    } else if !override_instance.is_empty() {
        if !is_number(&override_instance, false) {
            client.log("instance invalid\n");
            return 1;
        }

        let found = override_instance
            .parse::<i64>()
            .ok()
            .and_then(|number| usize::try_from(number).ok())
            .and_then(|number| instances(&client.env).into_iter().nth(number));

        let Some(instance) = found else {
            client.log("no such instance\n");
            return 1;
        };

        client.instance_signature = instance.id.into();
    } else {
        let Some(signature) = client.env.instance_signature.clone() else {
            client.log("HYPERWM_INSTANCE_SIGNATURE not set! (is HyperWM running?)\n");
            return 1;
        };

        client.instance_signature = signature;
    }

    let mut exit_status = 0;
    let request = full_request.as_str();

    if request.contains("/--batch") {
        client.batch_request(request, json);
    } else if let Some((_, min_args)) = ROUTES.iter().find(|(needle, _)| request.contains(needle)) {
        exit_status = client.request(request, *min_args, false, false);
    } else if request.contains("/--help") {
        client.println(USAGE);
    } else if request.contains("/rollinglog") && need_roll {
        exit_status = client.request(request, 0, true, false);
    } else if let Some(pos) = request.find("/repl") {
        if request.len() > pos + 5 {
            // single command with output
            exit_status = client.request(request, 1, false, false);
        } else {
            // interactive REPL mode
            exit_status = repl(&mut client, lines);
        }
    } else {
        exit_status = client.request(request, 0, false, false);
    }

    client.flush();
    exit_status
}

/// Whether the argument is a number or a number followed by one more byte:
/// an argument such as `-2` or `-2,` is not a flag. The second test cuts one
/// byte, so an argument that ends in a multi-byte character never passes it.
fn is_number_argument(arg: &str) -> bool {
    if is_number(arg, true) {
        return true;
    }
    let cut = arg.len() - 1;
    arg.is_char_boundary(cut) && is_number(&arg[..cut], true)
}

/// The interactive loop of `repl` without code. Returns the exit status of
/// the last request (0 when nothing was sent).
fn repl(client: &mut Client<'_>, lines: &mut dyn LineReader) -> i32 {
    let mut exit_status = 0;
    let mut continuing = false;
    let mut line = String::new();

    while let Some(input) = lines.read_line(if continuing { ">> " } else { "> " }) {
        // extend line if incomplete, replace otherwise
        if continuing {
            line.push('\n');
            line.push_str(&input);
        } else {
            line = input;
        }

        if !line.is_empty() {
            exit_status = client.request(&format!("/repl {line}"), 0, false, true);
            // check for incomplete-line error, retry
            if exit_status == 8 {
                continuing = true;
            } else {
                continuing = false;
                lines.add_history(&line);
            }
        }
    }

    exit_status
}
