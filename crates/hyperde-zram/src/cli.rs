// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The command line of `hyperde-zram`
// (src/main.rs calls `run`).

//! The `hyperde-zram` command line.
//!
//! ```text
//! hyperde-zram daemon [--config FILE]     set zram up, then serve org.hyperde.Memory1 (root)
//! hyperde-zram setup [--config FILE]      bring zram to the configuration once (root)
//! hyperde-zram teardown                   swap zram off and reset it (root)
//! hyperde-zram status [--root DIR] [--config FILE]
//!                                         print the configuration, the device and its statistics
//! hyperde-zram check-config [FILE]        check a configuration file
//! hyperde-zram --version | --help
//! ```
//!
//! Exit codes: 0 success, 1 failure, 2 a usage error.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use zbus::blocking::{Connection, connection};

use super::authority::BusAuthority;
use super::config::ZramConfig;
use super::kernel::Zram;
use super::service::{MemoryService, load_config, serve};
use super::setup::{self, Converged};
use super::system::System;
use super::{CONFIG_PATH, log};

/// Exit code of a success.
pub const EXIT_OK: u8 = 0;
/// Exit code of a failure.
pub const EXIT_FAILURE: u8 = 1;
/// Exit code of a usage error.
pub const EXIT_USAGE: u8 = 2;

/// How long a call to polkit may wait for the user to authenticate.
const POLKIT_TIMEOUT: Duration = Duration::from_secs(600);

const USAGE: &str = "usage: hyperde-zram daemon [--config FILE]\n\
       hyperde-zram setup [--config FILE]\n\
       hyperde-zram teardown\n\
       hyperde-zram status [--root DIR] [--config FILE]\n\
       hyperde-zram check-config [FILE]\n\
       hyperde-zram --version | --help\n";

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `daemon`.
    Daemon {
        /// The configuration file.
        config: String,
    },
    /// `setup`.
    Setup {
        /// The configuration file.
        config: String,
    },
    /// `teardown`.
    Teardown,
    /// `status`.
    Status {
        /// The root the files are read below.
        root: String,
        /// The configuration file.
        config: String,
    },
    /// `check-config`.
    CheckConfig {
        /// The file.
        file: String,
    },
    /// `--version`.
    Version,
    /// `--help`.
    Help,
}

/// Parses the arguments after the program's name.
pub fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut args = args.iter().map(String::as_str);
    let Some(first) = args.next() else {
        return Err("no command".into());
    };
    let mut config = CONFIG_PATH.to_owned();
    let mut root = "/".to_owned();
    let mut positional: Vec<String> = Vec::new();
    let allowed: &[&str] = match first {
        "daemon" | "setup" => &["--config"],
        "status" => &["--config", "--root"],
        "teardown" | "check-config" => &[],
        "--version" | "-V" => return finish(args, Command::Version),
        "--help" | "-h" => return finish(args, Command::Help),
        other => return Err(format!("unknown command `{other}`")),
    };
    while let Some(arg) = args.next() {
        if let Some(name) = arg.strip_prefix("--") {
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (name, None),
            };
            let flag = format!("--{name}");
            if !allowed.contains(&flag.as_str()) {
                return Err(format!("`{first}` does not take `{flag}`"));
            }
            let value = match inline {
                Some(v) => v,
                None => args
                    .next()
                    .ok_or_else(|| format!("`{flag}` needs a value"))?
                    .to_owned(),
            };
            if !value.starts_with('/') {
                return Err(format!("`{flag}` needs an absolute path"));
            }
            if flag == "--config" {
                config = value;
            } else {
                root = value;
            }
        } else {
            positional.push(arg.to_owned());
        }
    }
    match first {
        "daemon" | "setup" | "status" | "teardown" if !positional.is_empty() => {
            Err(format!("`{first}` takes no argument"))
        }
        "daemon" => Ok(Command::Daemon { config }),
        "setup" => Ok(Command::Setup { config }),
        "teardown" => Ok(Command::Teardown),
        "status" => Ok(Command::Status { root, config }),
        "check-config" => match positional.as_slice() {
            [file] => Ok(Command::CheckConfig { file: file.clone() }),
            _ => Err("`check-config` takes one file".into()),
        },
        _ => unreachable!("every command was matched above"),
    }
}

fn finish<'a>(
    mut rest: impl Iterator<Item = &'a str>,
    command: Command,
) -> Result<Command, String> {
    match rest.next() {
        None => Ok(command),
        Some(extra) => Err(format!("unexpected `{extra}`")),
    }
}

/// Runs the command line and returns the exit code. `daemon` returns only
/// when it fails.
pub fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let command = match parse_args(args) {
        Ok(c) => c,
        Err(message) => {
            let _ = writeln!(err, "hyperde-zram: {message}");
            let _ = err.write_all(USAGE.as_bytes());
            return EXIT_USAGE;
        }
    };
    match command {
        Command::Version => {
            let _ = writeln!(out, "hyperde-zram {}", env!("CARGO_PKG_VERSION"));
            EXIT_OK
        }
        Command::Help => {
            let _ = out.write_all(USAGE.as_bytes());
            EXIT_OK
        }
        Command::CheckConfig { file } => check_config(&file, out, err),
        Command::Status { root, config } => status(&System::rooted_files(root), &config, out, err),
        Command::Teardown => {
            if !is_root(err) {
                return EXIT_FAILURE;
            }
            match setup::teardown(&System::real()) {
                Ok(()) => EXIT_OK,
                Err(e) => {
                    let _ = writeln!(err, "hyperde-zram: {e}");
                    EXIT_FAILURE
                }
            }
        }
        Command::Setup { config } => {
            if !is_root(err) {
                return EXIT_FAILURE;
            }
            let sys = System::real();
            let loaded = load_config(&sys, &config)
                .map_err(|e| e.0)
                .and_then(|c| setup::converge(&sys, None, &c).map_err(|e| e.to_string()));
            match loaded {
                Ok(Converged::Applied(report)) => {
                    for step in &report.steps {
                        let _ = writeln!(out, "{step}");
                    }
                    for warning in &report.warnings {
                        let _ = writeln!(err, "hyperde-zram: warning: {warning}");
                    }
                    EXIT_OK
                }
                Ok(Converged::Deferred(reason)) => {
                    let _ = writeln!(
                        err,
                        "hyperde-zram: zram runs with another configuration and cannot be swapped off: {reason}"
                    );
                    EXIT_FAILURE
                }
                Err(message) => {
                    let _ = writeln!(err, "hyperde-zram: {message}");
                    EXIT_FAILURE
                }
            }
        }
        Command::Daemon { config } => {
            if !is_root(err) {
                return EXIT_FAILURE;
            }
            match daemon(&config) {
                Ok(()) => EXIT_OK,
                Err(message) => {
                    let _ = writeln!(err, "hyperde-zram: {message}");
                    EXIT_FAILURE
                }
            }
        }
    }
}

fn is_root(err: &mut dyn Write) -> bool {
    if rustix::process::geteuid().is_root() {
        true
    } else {
        let _ = writeln!(err, "hyperde-zram: this command must run as root");
        false
    }
}

fn check_config(file: &str, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    match std::fs::read_to_string(file) {
        Ok(text) => match ZramConfig::parse(&text) {
            Ok(_) => {
                let _ = writeln!(out, "{file}: ok");
                EXIT_OK
            }
            Err(e) => {
                let _ = writeln!(err, "{file}: {e}");
                EXIT_FAILURE
            }
        },
        Err(e) => {
            let _ = writeln!(err, "{file}: {e}");
            EXIT_FAILURE
        }
    }
}

/// What `status` prints: the configuration, the device and the statistics.
pub fn status(sys: &System, config_path: &str, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let mut code = EXIT_OK;
    match load_config(sys, config_path) {
        Ok(config) => {
            let _ = writeln!(out, "configuration ({config_path}):");
            for line in config
                .to_text()
                .lines()
                .filter(|l| !l.starts_with('#') && !l.is_empty())
            {
                let _ = writeln!(out, "  {line}");
            }
        }
        Err(e) => {
            let _ = writeln!(err, "hyperde-zram: {e}");
            code = EXIT_FAILURE;
        }
    }
    let zram = Zram::new(&*sys.fs);
    let state = zram.state();
    let _ = writeln!(out, "device:");
    if !state.present {
        let _ = writeln!(
            out,
            "  /sys/block/zram0 does not exist (the zram module is not loaded)"
        );
        return code;
    }
    let _ = writeln!(out, "  size: {} bytes", state.disksize);
    let _ = writeln!(
        out,
        "  algorithm: {}",
        state.algorithm.as_deref().unwrap_or("unknown")
    );
    match &state.swap {
        Some(swap) => {
            let _ = writeln!(
                out,
                "  swap: on, priority {}, {} of {} KiB used",
                swap.priority, swap.used_kib, swap.size_kib
            );
        }
        None => {
            let _ = writeln!(out, "  swap: off");
        }
    }
    let _ = writeln!(
        out,
        "  writeback device: {}",
        state.backing_dev.as_deref().unwrap_or("none")
    );
    if let Ok(mm) = zram.mm_stat() {
        let _ = writeln!(out, "statistics:");
        let _ = writeln!(out, "  stored (uncompressed): {} bytes", mm.orig_data_size);
        let _ = writeln!(out, "  stored (compressed): {} bytes", mm.compr_data_size);
        let _ = writeln!(out, "  memory used: {} bytes", mm.mem_used_total);
        if mm.compr_data_size > 0 {
            let _ = writeln!(
                out,
                "  ratio: {:.2}",
                mm.orig_data_size as f64 / mm.compr_data_size as f64
            );
        }
    }
    code
}

/// Brings zram to the stored configuration and logs what was done.
fn apply_stored(sys: &System, config: &str) {
    let result = load_config(sys, config)
        .map_err(|e| e.0)
        .and_then(|c| setup::converge(sys, None, &c).map_err(|e| e.to_string()));
    match result {
        Ok(Converged::Applied(report)) => {
            for step in &report.steps {
                log::info(step);
            }
            for warning in &report.warnings {
                log::warn(warning);
            }
        }
        Ok(Converged::Deferred(reason)) => log::warn(&format!(
            "zram runs with another configuration and cannot be swapped off: {reason}"
        )),
        Err(message) => log::error(&message),
    }
}

/// The daemon: sets zram up, serves the helper on the system bus and
/// watches the device. Returns only on an error.
fn daemon(config: &str) -> Result<(), String> {
    let sys = System::real();
    // zram first: it does not wait for the bus, and the helper is served even
    // when zram cannot be set up, so that its clients learn at once that zram
    // is missing (`Active` is false).
    apply_stored(&sys, config);
    let authority_bus: Connection = connection::Builder::system()
        .and_then(|b| b.method_timeout(POLKIT_TIMEOUT).build())
        .map_err(|e| format!("the system bus cannot be reached: {e}"))?;
    let service = MemoryService::new(sys, Arc::new(BusAuthority::new(authority_bus)), config);
    // Nothing to change now; this records the state and starts the writeback
    // schedule.
    let _ = service.start();
    let builder = connection::Builder::system()
        .map_err(|e| format!("the system bus cannot be reached: {e}"))?;
    let serving = serve(builder, &service)
        .map_err(|e| format!("org.hyperde.Memory1 cannot be served: {e}"))?;
    log::info("serving org.hyperde.Memory1");
    serving.wait();
    Err("the monitor ended".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn commands_parse() {
        assert_eq!(
            parse_args(&args(&["daemon"])),
            Ok(Command::Daemon {
                config: CONFIG_PATH.into()
            })
        );
        assert_eq!(
            parse_args(&args(&["setup", "--config", "/x/y.conf"])),
            Ok(Command::Setup {
                config: "/x/y.conf".into()
            })
        );
        assert_eq!(
            parse_args(&args(&["status", "--root=/mnt", "--config=/z"])),
            Ok(Command::Status {
                root: "/mnt".into(),
                config: "/z".into()
            })
        );
        assert_eq!(parse_args(&args(&["teardown"])), Ok(Command::Teardown));
        assert_eq!(
            parse_args(&args(&["check-config", "/a"])),
            Ok(Command::CheckConfig { file: "/a".into() })
        );
        assert_eq!(parse_args(&args(&["--version"])), Ok(Command::Version));
        assert_eq!(parse_args(&args(&["-h"])), Ok(Command::Help));
    }

    #[test]
    fn bad_command_lines_are_errors() {
        for bad in [
            args(&[]),
            args(&["frobnicate"]),
            args(&["daemon", "extra"]),
            args(&["daemon", "--root", "/"]),
            args(&["daemon", "--config"]),
            args(&["daemon", "--config", "relative"]),
            args(&["teardown", "--config", "/x"]),
            args(&["check-config"]),
            args(&["check-config", "/a", "/b"]),
            args(&["--version", "x"]),
        ] {
            assert!(parse_args(&bad).is_err(), "{bad:?}");
        }
    }
}
