// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: compositor-init.
//
// Notes:
// - `main(args, shell)` is called by the `hyperwm` binary (src/bin/hyperwm.rs) with no shell and by `hyper-shell` with its `ShellFactory`; it returns the exit code.
// - The argument loop is `parse_args`, which writes to the given streams and returns the options or the exit code, so that it can be tested; `main` passes stdout and stderr.
// - Zombie children are reaped automatically with sigaction through libc (SA_NOCLDWAIT), the same on musl and glibc.
// - The version and system information texts come straight from `helpers::system_info` rather than through `crate::ipc::s1`.
// - Error messages are the Display text of the Rust error (`StoError` of hyperwm-utils for number parsing, `std::io::Error` for filesystem errors).
// - The usage line names the `hyperwm` binary.
// - `--headless`, or `HYPERWM_HEADLESS_ONLY` (`compositor::HEADLESS_ONLY_ENV`) in the environment, calls `compositor::request_headless_only` before the compositor is created, so `init_server` uses the headless backend alone. The variable is then removed from the environment: the switch applies to this compositor, and the programs it starts (a nested compositor, a shell started from the session) do not inherit it.

use std::io::Write;

use hyperwm_utils::memory::make_unique;

use crate::compositor::{
    Compositor, G_COMPOSITOR, HEADLESS_ONLY_ENV, headless_only_requested, request_headless_only,
    set_env, unset_env,
};
use crate::init::init_helpers;
use crate::log;

/// What the command line asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainOptions {
    /// `--config FILE`: the main file of hyperwm.lua, made absolute (its
    /// modules are in `FILE.d`); it need not exist yet.
    pub config_path: String,
    /// `--socket NAME`.
    pub socket_name: String,
    /// `--locked-cmd COMMAND`.
    pub start_locked_command: String,
    /// `--wayland-fd FD` (-1 when absent).
    pub socket_fd: i32,
    /// `--i-am-really-stupid`.
    pub ignore_sudo: bool,
    /// `--verify-config`.
    pub verify_config: bool,
    /// `--safe-mode`.
    pub safe_mode: bool,
    /// `--locked` or `--locked-cmd`.
    pub start_locked: bool,
    /// `--watchdog-fd FD` (-1 when absent).
    pub watchdog_fd: i32,
    /// `--headless`: the headless backend alone (as `HYPERWM_HEADLESS_ONLY=1`,
    /// but not inherited by the programs the compositor starts).
    pub headless: bool,
}

/// The result of [`parse_args`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedArgs {
    /// Start with these options.
    Run(MainOptions),
    /// Exit with this code (help, version, or an error already printed).
    Exit(i32),
}

/// Writes the usage text to `out`.
pub fn help(out: &mut dyn Write) {
    let _ = writeln!(out, "usage: hyperwm [arg [...]].\n");
    let _ = writeln!(
        out,
        r#"Arguments:
    --help              -h       - Show this message again
    --config FILE       -c FILE  - Specify the main config file to use (its modules are in FILE.d)
    --socket NAME                - Sets the Wayland socket name (for Wayland socket handover)
    --wayland-fd FD              - Sets the Wayland socket fd (for Wayland socket handover)
    --watchdog-fd FD             - Used by start-hyperwm
    --safe-mode                  - Starts HyperWM in safe mode
    --headless                   - Uses only the headless backend (no seat, no GPU outputs)
    --systeminfo                 - Prints system infos
    --i-am-really-stupid         - Omits root user privileges check (why would you do that?)
    --verify-config              - Do not run HyperWM, only print if the config has any errors
    --version           -v       - Print this binary's version
    --version-json               - Print this binary's version as json
    --locked-cmd [COMMAND]       - Launches locker on startup via the provided command"#
    );
}

/// Makes the kernel reap terminated child processes automatically.
fn reap_zombie_children_automatically() {
    // SAFETY: sigaction with a zeroed struct, the default handler, an empty
    // mask and SA_NOCLDWAIT (sa_restorer stays null).
    unsafe {
        let mut act: libc::sigaction = std::mem::zeroed();
        act.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut act.sa_mask);
        act.sa_flags = libc::SA_NOCLDWAIT;
        libc::sigaction(libc::SIGCHLD, &act, std::ptr::null_mut());
    }
}

/// Whether `fd` is an open descriptor (`fcntl(fd, F_GETFD) != -1`).
fn fd_is_open(fd: i32) -> bool {
    // SAFETY: F_GETFD on an integer; an invalid descriptor fails with EBADF.
    unsafe { libc::fcntl(fd, libc::F_GETFD) != -1 }
}

/// The argument loop of `main` (`args` without the program
/// name): writes help, versions and errors to `out` and `err`.
pub fn parse_args(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> ParsedArgs {
    let mut o = MainOptions {
        socket_fd: -1,
        watchdog_fd: -1,
        ..MainOptions::default()
    };

    let mut it = 0;
    while it < args.len() {
        let value = args[it].as_str();
        let next = args.get(it + 1);

        if value == "--i-am-really-stupid" && !o.ignore_sudo {
            let _ = writeln!(
                out,
                "[ WARNING ] Running HyperWM with superuser privileges might damage your system"
            );

            o.ignore_sudo = true;
        } else if value == "--socket" {
            let Some(next) = next else {
                help(out);

                return ParsedArgs::Exit(1);
            };

            o.socket_name = next.clone();
            it += 1;
        } else if value == "--wayland-fd" {
            let Some(fd_str) = next else {
                help(out);

                return ParsedArgs::Exit(1);
            };

            let parsed = hyperwm_utils::string::stoi::stoi(fd_str)
                .map_err(|e| e.to_string())
                .and_then(|fd| {
                    // check if socketFd is a valid file descriptor
                    if !fd_is_open(fd) {
                        return Err("invalid or closed file descriptor".to_string());
                    }
                    Ok(fd)
                });
            match parsed {
                Ok(fd) => o.socket_fd = fd,
                Err(e) => {
                    let _ = writeln!(
                        err,
                        "[ ERROR ] (main.rs:{}) | Invalid Wayland FD '{}': {}!",
                        line!(),
                        fd_str,
                        e
                    );
                    help(out);

                    return ParsedArgs::Exit(1);
                }
            }

            it += 1;
        } else if value == "-c" || value == "--config" {
            let Some(next) = next else {
                help(out);

                return ParsedArgs::Exit(1);
            };
            o.config_path = next.clone();

            // `--config` names the main file of hyperwm.lua (its modules are in FILE.d): a missing file is fine (the packaged defaults apply), anything that exists must be a regular file. The path is made absolute without resolving symlinks, so that a symlinked main file is named where it was given.
            let checked = std::path::absolute(&o.config_path)
                .map_err(|e| e.to_string())
                .and_then(|abs_path| match std::fs::metadata(&abs_path) {
                    Ok(m) if !m.is_file() => Err("not a regular file".to_string()),
                    _ => Ok(abs_path),
                });
            match checked {
                Ok(abs_path) => o.config_path = abs_path.to_string_lossy().into_owned(),
                Err(e) => {
                    let _ = writeln!(
                        err,
                        "[ ERROR ] (main.rs:{}) | Config file '{}' is invalid: {}!",
                        line!(),
                        o.config_path,
                        e
                    );
                    help(out);

                    return ParsedArgs::Exit(1);
                }
            }

            log!(Debug, "User-specified config location: '{}'", o.config_path);

            it += 2;

            continue;
        } else if value == "-h" || value == "--help" {
            help(out);

            return ParsedArgs::Exit(0);
        } else if value == "-v" || value == "--version" {
            let _ = writeln!(out, "{}", version_text(false));
            return ParsedArgs::Exit(0);
        } else if value == "--version-json" {
            let _ = writeln!(out, "{}", version_text(true));
            return ParsedArgs::Exit(0);
        } else if value == "--systeminfo" {
            let _ = writeln!(out, "{}", system_info_text());
            return ParsedArgs::Exit(0);
        } else if value == "--verify-config" {
            o.verify_config = true;
            it += 1;
            continue;
        } else if value == "--safe-mode" {
            o.safe_mode = true;
            it += 1;
            continue;
        } else if value == "--headless" {
            o.headless = true;
            it += 1;
            continue;
        } else if value == "--watchdog-fd" {
            let Some(watchdog_str) = next else {
                help(out);
                return ParsedArgs::Exit(1);
            };

            match hyperwm_utils::string::stoi::stoi(watchdog_str) {
                Ok(fd) => {
                    o.watchdog_fd = fd;
                    it += 1;
                }
                Err(e) => {
                    let _ = writeln!(
                        err,
                        "[ ERROR ] (main.rs:{}) | Invalid watchdog FD '{}': {}!",
                        line!(),
                        watchdog_str,
                        e
                    );
                    help(out);
                    return ParsedArgs::Exit(1);
                }
            }
        } else if value == "--locked-cmd" {
            let Some(next) = next else {
                help(out);
                return ParsedArgs::Exit(1);
            };

            o.start_locked = true;
            o.start_locked_command = next.clone();
            it += 2;

            continue;
        } else if value == "--locked" {
            o.start_locked = true;
            it += 1;
            continue;
        } else {
            let _ = writeln!(err, "[ ERROR ] Unknown option '{value}' !");
            help(out);

            return ParsedArgs::Exit(1);
        }

        it += 1;
    }

    ParsedArgs::Run(o)
}

/// The version text, as plain text or as JSON.
pub fn version_text(json: bool) -> String {
    use crate::helpers::system_info::{OutputFormat, get_version};
    get_version(if json {
        OutputFormat::Json
    } else {
        OutputFormat::Normal
    })
}

/// The system information text.
pub fn system_info_text() -> String {
    crate::helpers::system_info::get_system_info()
}

/// The checks of `main` between the argument loop and the
/// compositor's creation; `Err` is the exit code (the message is written).
pub fn check_environment(
    o: &MainOptions,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), i32> {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|v| v.is_empty()) {
        let _ = writeln!(
            err,
            "[ ERROR ] XDG_RUNTIME_DIR is not set. Make sure you're running on a real, properly set up user."
        );
        return Err(1);
    }

    if !o.ignore_sudo && init_helpers::is_sudo() {
        let _ = writeln!(
            err,
            "[ ERROR ] HyperWM was launched with superuser privileges, but the privileges check is not omitted.\n          Hint: Use the --i-am-really-stupid flag to omit that check."
        );

        return Err(1);
    } else if o.ignore_sudo && init_helpers::is_sudo() {
        let _ = writeln!(
            out,
            "Superuser privileges check is omitted. I hope you know what you're doing."
        );
    }

    if o.socket_name.is_empty() ^ (o.socket_fd == -1) {
        let _ = writeln!(
            err,
            "[ ERROR ] HyperWM was launched with only one of --socket and --wayland-fd.\n          Hint: Pass both --socket and --wayland-fd to perform Wayland socket handover."
        );

        return Err(1);
    }

    Ok(())
}

/// `main`: parses the command line (`--config`, `--socket`, `--wayland-fd`,
/// `--safe-mode`, `--headless`, `--verify-config`, `--watchdog-fd`, `--version`,
/// `--version-json`, `--systeminfo`, `--i-am-really-stupid`, `--locked`,
/// `--locked-cmd`, `--help`), sets up the compositor, runs it and returns
/// the exit code. `shell` is the embedded shell of `hyper-shell` (none for
/// the standalone `hyperwm`).
pub fn main(args: Vec<String>, shell: Option<hyperwm_embed::ShellFactory>) -> i32 {
    // export HYPERWM_CMD
    let mut cmd = args.first().cloned().unwrap_or_default();
    for a in args.iter().skip(1) {
        cmd += &format!(" {a}");
    }

    set_env("HYPERWM_CMD", &cmd);
    set_env("XDG_BACKEND", "wayland");
    set_env("XDG_SESSION_TYPE", "wayland");
    set_env("_JAVA_AWT_WM_NONREPARENTING", "1");
    set_env("MOZ_ENABLE_WAYLAND", "1");

    // parse some args
    let rest = args.get(1..).unwrap_or(&[]);
    let o = match parse_args(rest, &mut std::io::stdout(), &mut std::io::stderr()) {
        ParsedArgs::Run(o) => o,
        ParsedArgs::Exit(code) => return code,
    };

    if let Err(code) = check_environment(&o, &mut std::io::stdout(), &mut std::io::stderr()) {
        return code;
    }

    // headless only: a switch of this process, not of the programs it starts
    if o.headless || headless_only_requested() {
        request_headless_only();
    }
    if std::env::var_os(HEADLESS_ONLY_ENV).is_some() {
        unset_env(HEADLESS_ONLY_ENV);
    }

    if !o.verify_config {
        println!("Welcome to HyperWM!");
    }

    init_helpers::lower_ambient_caps();

    // let's init the compositor.
    // it initializes basic Wayland stuff in the constructor.
    match Compositor::try_new(o.verify_config) {
        Ok(c) => {
            G_COMPOSITOR.set(make_unique(c));
            G_COMPOSITOR
                .pin()
                .explicit_config_path
                .set(o.config_path.clone());
        }
        Err(e) => {
            eprintln!("HyperWM threw in ctor: {e}\nCannot continue.");
            return 1;
        }
    }

    reap_zombie_children_automatically();

    let mut watchdog_ok = o.watchdog_fd > 0;

    if o.watchdog_fd > 0 {
        watchdog_ok = G_COMPOSITOR.pin().set_watchdog_fd(o.watchdog_fd);
    }
    if o.safe_mode {
        G_COMPOSITOR.pin().safe_mode.set(true);
    }

    if o.start_locked {
        G_COMPOSITOR.pin().start_locked.set(true);
        G_COMPOSITOR
            .pin()
            .start_locked_command
            .set(o.start_locked_command.clone());
    }

    if !watchdog_ok && !o.verify_config {
        log!(
            Warn,
            "WARNING: HyperWM is being launched without start-hyperwm. This is highly advised against."
        );
    }

    // The embedded shell starts with the compositor.
    G_COMPOSITOR.pin().embedded_shell.set(shell);

    G_COMPOSITOR
        .pin()
        .init_server(o.socket_name.clone(), o.socket_fd);

    if o.verify_config {
        let verify = crate::config::config_manager::mgr()
            .expect("the config manager is not set")
            .config_verif_passed();
        crate::config::config_manager::set_mgr(hyperwm_utils::memory::Up::null());
        return i32::from(!verify);
    }

    log!(Debug, "HyperWM init finished.");

    // If all's good to go, start.
    G_COMPOSITOR.pin().start_compositor();

    G_COMPOSITOR.pin().cleanup();

    G_COMPOSITOR.reset();

    log!(Debug, "HyperWM has reached the end.");

    // The logger lives in a thread-local, which is not dropped at exit on every libc, so the log
    // file is flushed explicitly.
    crate::debug::log::logger::logger().utils_logger().flush();

    0
}
