// The `hyperde` binary (HyperDE's session
// manager). Translated from the command line of HyperDE's session script
// where it has one (`main`, `run_ctl`, `run_report_env`, `run_dev`,
// `send_request`, `version_text`; this project's code); the two modes and
// the power commands over org.hyperde.SessionManager are designed anew. The
// settings are hyperde.lua's (docs/CONFIG.md): `--config FILE` names the main
// file, whose modules are FILE.d.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.
//
// `hyperde tablet`, `hyperde rotation` and `hyperde shell` are gone:
// tablet mode and rotation are HyperWM's settings (desktop:tablet_mode,
// desktop:auto_rotate, desktop:rotation_lock), and every HyperDE session
// runs hyper-shell; the session entry chooses the mode.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use hyperde::config::{self, Config, ConfigError, Mode, Source};
use hyperde::session::{control, env, manager};
use hyperde_dbus::session_manager::SessionManagerProxyBlocking;
use hyperde_dbus::{LogoutMode, zbus};

const USAGE: &str =
    "usage: hyperde [-h] [--version] [--config CONFIG] [--standalone | --mode {hyperde,standalone}]
               {ctl,report-env,dev,logout,shutdown,reboot,suspend} ...";

const HELP: &str = "Run the HyperDE session: hyper-shell on HyperWM (or HyperWM on its own),
its services, autostart, the session bus's environment, logout and power.

options:
  -h, --help            show this help message and exit
  --version             show the version and the components, and exit
  --config CONFIG       settings file, whose modules are CONFIG.d (default:
                        hyperde.lua in the settings directory, $XDG_CONFIG_HOME/HyperDE)
  --standalone          run HyperWM on its own, with no shell
  --mode {hyperde,standalone}
                        the session's mode (default: hyperde)

commands:
  ctl [SERVICE [{start,stop,restart,toggle,status}]] [--socket SOCKET]
                        control a service of the running session
  report-env [--socket SOCKET]
                        hand the session HyperWM's environment (HyperWM runs it when the session asks)
  dev                   show what the developer options (dev) give a session
  logout [--no-confirm | --force]
                        end the session (through the shell's dialog)
  shutdown, reboot      power off or reboot (through the shell's dialog)
  suspend               suspend (through the dialog only when something inhibits it)";

const NO_SOCKET: &str =
    "hyperde: HYPERDE_SOCKET is not set; run this inside a HyperDE session or pass --socket";

/// A usage error: argparse's message and exit status 2.
fn usage_error(message: &str) -> ExitCode {
    eprintln!("{USAGE}\nhyperde: error: {message}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<PathBuf> = None;
    let mut mode = Mode::HyperDe;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-h" | "--help" => {
                println!("{USAGE}\n\n{HELP}");
                return ExitCode::SUCCESS;
            }
            "--version" => {
                let root = env::install_root(&env::original_environment());
                println!("{}", manager::version_text(&root));
                return ExitCode::SUCCESS;
            }
            "--config" => {
                let Some(value) = args.get(i + 1) else {
                    return usage_error("argument --config: expected one argument");
                };
                config_path = Some(PathBuf::from(value));
                i += 2;
            }
            "--standalone" => {
                mode = Mode::Standalone;
                i += 1;
            }
            "--mode" => {
                let Some(value) = args.get(i + 1).and_then(|v| Mode::parse(v)) else {
                    return usage_error("argument --mode: expected hyperde or standalone");
                };
                mode = value;
                i += 2;
            }
            _ if arg.starts_with("--config=") => {
                config_path = Some(PathBuf::from(&arg["--config=".len()..]));
                i += 1;
            }
            _ if arg.starts_with('-') => {
                return usage_error(&format!("unrecognized arguments: {arg}"));
            }
            _ => break,
        }
    }
    let command = args.get(i).cloned();
    let rest: Vec<String> = args.iter().skip(i + 1).cloned().collect();
    let config_path = config_path.as_deref();
    let result = match command.as_deref() {
        None => run_session(config_path, mode),
        Some("ctl") => return run_ctl(&rest),
        Some("report-env") => return run_report_env(&rest),
        Some("dev") => {
            if !rest.is_empty() {
                return usage_error(&format!("unrecognized arguments: {}", rest.join(" ")));
            }
            run_dev(config_path, mode)
        }
        Some(action @ ("logout" | "shutdown" | "reboot" | "suspend")) => {
            return run_power(action, &rest);
        }
        Some(other) => {
            return usage_error(&format!(
                "argument command: invalid choice: '{other}' (choose from 'ctl', 'report-env', 'dev', 'logout', 'shutdown', 'reboot', 'suspend')"
            ));
        }
    };
    match result {
        Ok(status) => ExitCode::from(u8::try_from(status).unwrap_or(1)),
        Err(error) => {
            eprintln!("hyperde: {error}");
            ExitCode::from(2)
        }
    }
}

/// Where the settings come from: the process environment's directories, the
/// session's mode, `--config FILE`.
fn source(config_path: Option<&Path>, mode: Mode) -> Result<Source, ConfigError> {
    Source::new(&|name| std::env::var_os(name), mode, config_path)
}

fn run_session(config_path: Option<&Path>, mode: Mode) -> Result<i32, ConfigError> {
    let source = source(config_path, mode)?;
    manager::run_session(source, mode, env::original_environment())
}

/// `--socket PATH` among the arguments (removed), else `$HYPERDE_SOCKET`.
fn take_socket(args: &mut Vec<String>) -> Result<Option<String>, ExitCode> {
    let mut socket = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--socket" {
            if i + 1 >= args.len() {
                return Err(usage_error("argument --socket: expected one argument"));
            }
            socket = Some(args.remove(i + 1));
            args.remove(i);
        } else if let Some(value) = args[i].strip_prefix("--socket=") {
            socket = Some(value.to_owned());
            args.remove(i);
        } else {
            i += 1;
        }
    }
    Ok(socket
        .or_else(|| std::env::var("HYPERDE_SOCKET").ok())
        .filter(|s| !s.is_empty()))
}

/// Sends a request and checks the reply's `ok`.
fn request(
    path: &str,
    request: &serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>, ExitCode> {
    let reply = control::send_request(std::path::Path::new(path), request).map_err(|error| {
        eprintln!("hyperde: cannot reach the session at {path}: {error}");
        ExitCode::from(1)
    })?;
    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        let error = reply
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("request failed");
        eprintln!("hyperde: {error}");
        return Err(ExitCode::from(1));
    }
    Ok(reply)
}

fn run_ctl(args: &[String]) -> ExitCode {
    let mut args = args.to_vec();
    let socket = match take_socket(&mut args) {
        Ok(s) => s,
        Err(code) => return code,
    };
    if args.len() > 2 {
        return usage_error(&format!("unrecognized arguments: {}", args[2..].join(" ")));
    }
    if let Some(action) = args.get(1)
        && !["start", "stop", "restart", "toggle", "status"].contains(&action.as_str())
    {
        return usage_error(&format!(
            "argument action: invalid choice: '{action}' (choose from 'start', 'stop', 'restart', 'toggle', 'status')"
        ));
    }
    let Some(path) = socket else {
        eprintln!("{NO_SOCKET}");
        return ExitCode::from(2);
    };
    let mut body = serde_json::Map::new();
    body.insert(
        "action".into(),
        args.get(1).map_or("status", String::as_str).into(),
    );
    if let Some(service) = args.first() {
        body.insert("service".into(), service.as_str().into());
    }
    let reply = match request(&path, &serde_json::Value::Object(body)) {
        Ok(r) => r,
        Err(code) => return code,
    };
    // A session without services lists none (the script printed
    // "None: None" for an empty list, which never happened with its default
    // services; HyperDE's default list is empty).
    let infos: Vec<serde_json::Value> = match reply.get("services").and_then(|s| s.as_array()) {
        Some(list) => list.clone(),
        None => vec![reply.get("service").cloned().unwrap_or_default()],
    };
    for info in infos {
        let name = info.get("name").and_then(|v| v.as_str()).unwrap_or("None");
        let state = info.get("state").and_then(|v| v.as_str()).unwrap_or("None");
        let extra = info
            .get("pid")
            .map(|pid| format!(" (pid {pid})"))
            .unwrap_or_default();
        println!("{name}: {state}{extra}");
    }
    ExitCode::SUCCESS
}

fn run_report_env(args: &[String]) -> ExitCode {
    let mut args = args.to_vec();
    let socket = match take_socket(&mut args) {
        Ok(s) => s,
        Err(code) => return code,
    };
    if !args.is_empty() {
        return usage_error(&format!("unrecognized arguments: {}", args.join(" ")));
    }
    let signature = std::env::var("HYPERWM_INSTANCE_SIGNATURE").unwrap_or_default();
    let (Some(path), false) = (socket, signature.is_empty()) else {
        eprintln!(
            "hyperde: report-env runs from HyperWM in a HyperDE session (it needs HYPERDE_SOCKET and HYPERWM_INSTANCE_SIGNATURE)"
        );
        return ExitCode::from(2);
    };
    let environment: serde_json::Map<String, serde_json::Value> = env::original_environment()
        .into_iter()
        .map(|(k, v)| (k, serde_json::Value::from(v)))
        .collect();
    let body =
        serde_json::json!({"action": "environment", "instance": signature, "env": environment});
    match request(&path, &body) {
        Ok(_) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

/// `hyperde dev`: what a session takes from the settings files: `dev`, the
/// tablet mode they hold (reported only) and the environment the shell gets.
/// The output playing a phone is looked up in the running HyperWM when
/// `dev` names none. Mistakes in the files are printed after the report
/// (a wrong value is skipped and the value below it applies, as in a
/// session).
fn run_dev(config_path: Option<&Path>, mode: Mode) -> Result<i32, ConfigError> {
    let snapshot = source(config_path, mode)?.evaluate(None);
    let config = Config::from_snapshot(&snapshot);
    let dev = &config.dev;
    let signature = std::env::var("HYPERWM_INSTANCE_SIGNATURE").unwrap_or_default();
    let in_hyperwm = !signature.is_empty();
    let mut phone_output = String::new();
    if dev.enabled && dev.phone {
        phone_output = dev.phone_output.clone();
        if phone_output.is_empty() && in_hyperwm {
            let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
            match hyperde::hyperwm::HyperWm::new(runtime, &signature).request("j/monitors") {
                Ok(json) => phone_output = env::built_in_panel(&json),
                Err(error) => eprintln!("hyperde: dev phone: cannot list the outputs: {error}"),
            }
        }
    }
    let shell_environment: serde_json::Map<String, serde_json::Value> =
        config::dev_variables(dev, &phone_output)
            .into_iter()
            .map(|(k, v)| (k, serde_json::Value::from(v)))
            .collect();
    let report = serde_json::json!({
        "dev": dev.to_json(),
        "tablet_mode": config.tablet_mode,
        "shell_environment": shell_environment,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_default()
    );
    for line in config::failed_files(&snapshot)
        .into_iter()
        .chain(config::problems(&snapshot))
    {
        println!("hyperde: {line}");
    }
    for (key, place) in &config.moved {
        println!("hyperde: {key} in the settings file has moved: {place}");
    }
    if !dev.enabled {
        println!("hyperde: dev.enabled is false: none of its options applies");
    } else if dev.phone && phone_output.is_empty() && in_hyperwm {
        println!("hyperde: dev.phone: no output plays a phone; dev.phone_output names one");
    } else if dev.phone && phone_output.is_empty() {
        println!(
            "hyperde: dev.phone: the session plays the phone on the first built-in panel it finds (outside HyperWM none is looked up here)"
        );
    }
    Ok(0)
}

/// `hyperde logout|shutdown|reboot|suspend`: asks the session over
/// `org.hyperde.SessionManager`.
fn run_power(action: &str, args: &[String]) -> ExitCode {
    let mut mode = LogoutMode::Normal;
    for arg in args {
        match (action, arg.as_str()) {
            ("logout", "--no-confirm") => mode = LogoutMode::NoConfirmation,
            ("logout", "--force") => mode = LogoutMode::Force,
            _ => return usage_error(&format!("unrecognized arguments: {arg}")),
        }
    }
    let result = (|| -> zbus::Result<()> {
        let connection = zbus::blocking::Connection::session()?;
        let proxy = SessionManagerProxyBlocking::new(&connection)?;
        match action {
            "logout" => proxy.logout(mode as u32),
            "shutdown" => proxy.shutdown(),
            "reboot" => proxy.reboot(),
            _ => proxy.suspend(),
        }
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hyperde: {error}");
            ExitCode::from(1)
        }
    }
}
