// HyperWM: the IPC request `kiosk` and the
// `hyperwm kiosk` subcommands (docs/KIOSK.md section 4). BSD-3-Clause, as
// the rest of the compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md sections
// "Kiosk" and "IPC". `ipc::s1::commands` registers `kiosk_request` as the
// prefix command `kiosk`.
//
// The request, over socket1 (`hyperwm kiosk ...` and anything else that
// speaks it):
//
// - `kiosk run <output>`: the name of the output's socket (`kiosk-<connector>`
//   in the runtime directory), which the caller starts its program on with
//   `WAYLAND_DISPLAY` set to it; JSON: `{"output": ..., "socket": ...}`;
// - `kiosk stop <output>`: asks the kiosk window to close (`ok`);
// - `kiosk list`: the kiosk outputs and what runs on them, as text or, with
//   the `j` flag, as a JSON array.
//
// `<output>` is the connector's name or `desc:<description>`, as a monitor
// rule's `output` field names an output. An error is a line of text, as the
// other requests answer.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::time::Duration;

use hyperwm_utils::memory::Sp;

use crate::helpers::misc_functions::escape_json_strings;
use crate::ipc::s1::s1::{OutputFormat, Request, Response};

use super::kiosk_manager::{G_KIOSK_MANAGER, KioskOutput};

/// The usage text of the subcommands.
pub const USAGE: &str = "usage: hyperwm kiosk run <output> -- <program> [arguments]\n       hyperwm kiosk stop <output>\n       hyperwm kiosk list [--json]";

/// The request `kiosk run <output>` (replies with the socket's name), `kiosk
/// stop <output>` and `kiosk list` (normal and JSON formats).
pub fn kiosk_request(request: &Request) -> Response {
    Response::text(answer(request))
}

/// The reply's text.
fn answer(request: &Request) -> String {
    let Some(manager) = G_KIOSK_MANAGER.try_pin() else {
        return "kiosk outputs are not available".to_string();
    };

    // "kiosk <verb> <rest>"
    let command = request.command.trim();
    let rest = command
        .strip_prefix("kiosk")
        .unwrap_or(command)
        .trim_start();
    let (verb, argument) = match rest.split_once(char::is_whitespace) {
        Some((verb, argument)) => (verb, argument.trim()),
        None => (rest, ""),
    };

    match verb {
        "list" => list(&manager.outputs(), request.format),
        "run" | "stop" => {
            if argument.is_empty() {
                return format!("kiosk {verb}: an output is needed");
            }
            let Some(out) = manager.output_for_selector(argument) else {
                return format!("no such kiosk output: {argument}");
            };
            if verb == "run" {
                run(&out, request.format)
            } else {
                stop(&out)
            }
        }
        "" => "kiosk: a subcommand is needed (run, stop or list)".to_string(),
        other => format!("kiosk: unknown subcommand {other}"),
    }
}

/// `kiosk run`.
fn run(out: &Sp<KioskOutput>, format: OutputFormat) -> String {
    let socket = out.socket_name();
    if socket.is_empty() {
        return format!("kiosk output {} has no socket", out.connector);
    }
    if format == OutputFormat::Json {
        format!(
            "{{\"output\": \"{}\", \"socket\": \"{}\"}}",
            escape_json_strings(&out.connector),
            escape_json_strings(&socket)
        )
    } else {
        socket
    }
}

/// `kiosk stop`: asks the window to close.
fn stop(out: &Sp<KioskOutput>) -> String {
    let window = out.mapped_window();
    if !window.valid() {
        return format!("nothing runs on {}", out.connector);
    }
    window.send_close();
    "ok".to_string()
}

/// `kiosk list`.
fn list(outputs: &[Sp<KioskOutput>], format: OutputFormat) -> String {
    if format == OutputFormat::Json {
        let mut result = String::from("[");
        for (i, out) in outputs.iter().enumerate() {
            if i > 0 {
                result += ",";
            }
            let window = out.mapped_window();
            let window_json = if window.valid() {
                format!(
                    "{{\"address\": \"0x{:x}\", \"class\": \"{}\", \"title\": \"{}\"}}",
                    window.addr(),
                    escape_json_strings(&window.metadata().app_id()),
                    escape_json_strings(&window.metadata().title())
                )
            } else {
                "null".to_string()
            };
            result += &format!(
                "\n    {{\"output\": \"{}\", \"socket\": \"{}\", \"exec\": \"{}\", \"pid\": {}, \"clients\": {}, \"window\": {}}}",
                escape_json_strings(&out.connector),
                escape_json_strings(&out.socket_name()),
                escape_json_strings(&out.exec_command()),
                out.exec.pid().unwrap_or(0),
                out.client_count(),
                window_json
            );
        }
        if !outputs.is_empty() {
            result += "\n";
        }
        result += "]";
        return result;
    }

    if outputs.is_empty() {
        return "no kiosk outputs".to_string();
    }
    let mut result = String::new();
    for out in outputs {
        result += &format!("Kiosk output {}:\n", out.connector);
        result += &format!("\tsocket: {}\n", out.socket_name());
        let exec = out.exec_command();
        if !exec.is_empty() {
            result += &format!(
                "\texec: {} ({})\n",
                exec,
                match out.exec.pid() {
                    Some(pid) => format!("pid {pid}"),
                    None => "not running".to_string(),
                }
            );
        }
        result += &format!("\tclients: {}\n", out.client_count());
        let window = out.mapped_window();
        if window.valid() {
            result += &format!(
                "\twindow: 0x{:x} class: {} title: {}\n",
                window.addr(),
                window.metadata().app_id(),
                window.metadata().title()
            );
        } else {
            result += "\twindow: none\n";
        }
        result += "\n";
    }
    result
}

// --------------------------------------------------------------------------
// The subcommands: a client of socket1.
// --------------------------------------------------------------------------

/// The path of socket1 of the running instance: `$XDG_RUNTIME_DIR/hyperwm/
/// $HYPERWM_INSTANCE_SIGNATURE/.socket.sock`.
fn socket_path() -> Result<PathBuf, String> {
    let signature = std::env::var("HYPERWM_INSTANCE_SIGNATURE")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or("HYPERWM_INSTANCE_SIGNATURE is not set (is HyperWM running?)")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|s| !s.is_empty())
        .ok_or("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(runtime)
        .join("hyperwm")
        .join(signature)
        .join(".socket.sock"))
}

/// Sends `request` to socket1 at `path` and reads the reply to its end.
pub fn send_request(path: &std::path::Path, request: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(path)
        .map_err(|e| format!("cannot connect to {}: {e}", path.display()))?;
    let timeout = Some(Duration::from_secs(5));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("cannot write the request: {e}"))?;
    let mut reply = Vec::new();
    stream
        .read_to_end(&mut reply)
        .map_err(|e| format!("cannot read the reply: {e}"))?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// `hyperwm kiosk run <output> -- <program> [arguments]`, `hyperwm kiosk
/// stop <output>`, `hyperwm kiosk list`: the binary's subcommands, a client
/// of socket1; returns the process exit code.
pub fn kiosk_command(args: &[String]) -> i32 {
    kiosk_command_at(args, socket_path())
}

/// [`kiosk_command`] with the socket's place given (tests use a private one).
pub fn kiosk_command_at(args: &[String], socket: Result<PathBuf, String>) -> i32 {
    let usage = || {
        eprintln!("{USAGE}");
        2
    };
    let Some(verb) = args.first().map(String::as_str) else {
        return usage();
    };
    let rest = &args[1..];

    match verb {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            0
        }
        "list" => {
            let json = match rest {
                [] => false,
                [flag] if flag == "--json" || flag == "-j" => true,
                _ => return usage(),
            };
            let path = match socket {
                Ok(path) => path,
                Err(e) => {
                    eprintln!("hyperwm kiosk: {e}");
                    return 1;
                }
            };
            let request = if json { "j/kiosk list" } else { "kiosk list" };
            match send_request(&path, request) {
                Ok(reply) => {
                    println!("{}", reply.trim_end());
                    0
                }
                Err(e) => {
                    eprintln!("hyperwm kiosk: {e}");
                    1
                }
            }
        }
        "stop" => {
            let [output] = rest else {
                return usage();
            };
            let path = match socket {
                Ok(path) => path,
                Err(e) => {
                    eprintln!("hyperwm kiosk: {e}");
                    return 1;
                }
            };
            match send_request(&path, &format!("kiosk stop {output}")) {
                Ok(reply) if reply.trim() == "ok" => 0,
                Ok(reply) => {
                    eprintln!("hyperwm kiosk: {}", reply.trim());
                    1
                }
                Err(e) => {
                    eprintln!("hyperwm kiosk: {e}");
                    1
                }
            }
        }
        "run" => {
            // <output> -- <program> [arguments]
            let Some(separator) = rest.iter().position(|a| a == "--") else {
                return usage();
            };
            let output = rest[..separator].join(" ");
            let program = &rest[separator + 1..];
            if output.is_empty() || program.is_empty() {
                return usage();
            }
            let path = match socket {
                Ok(path) => path,
                Err(e) => {
                    eprintln!("hyperwm kiosk: {e}");
                    return 1;
                }
            };
            let name = match send_request(&path, &format!("kiosk run {output}")) {
                Ok(reply) => reply.trim().to_string(),
                Err(e) => {
                    eprintln!("hyperwm kiosk: {e}");
                    return 1;
                }
            };
            if name.is_empty() || name.contains(char::is_whitespace) {
                eprintln!("hyperwm kiosk: {name}");
                return 1;
            }
            // the program replaces this process: it keeps the caller's
            // environment and working directory, with its own display
            let error = std::process::Command::new(&program[0])
                .args(&program[1..])
                .env("WAYLAND_DISPLAY", &name)
                .env_remove("WAYLAND_SOCKET")
                .exec();
            eprintln!("hyperwm kiosk: cannot run {}: {error}", program[0]);
            if error.kind() == std::io::ErrorKind::NotFound {
                127
            } else {
                126
            }
        }
        _ => usage(),
    }
}
