// HyperWM test: the command line of src/main.rs (the argument loop, the
// checks before the compositor starts), the version constant of
// src/version.rs and the helpers of src/init. Expected texts and exit codes
// come from the compositor's command-line contract.
//
// The environment is process-wide; the tests that change it take a lock.

use std::sync::Mutex;

use hyperwm_compositor::init::init_helpers;
use hyperwm_compositor::main::{MainOptions, ParsedArgs, check_environment, help, parse_args};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// Runs the argument loop; returns the result, stdout and stderr.
fn parse(list: &[&str]) -> (ParsedArgs, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let parsed = parse_args(&args(list), &mut out, &mut err);
    (
        parsed,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

fn help_text() -> String {
    let mut out = Vec::new();
    help(&mut out);
    String::from_utf8(out).unwrap()
}

fn defaults() -> MainOptions {
    MainOptions {
        socket_fd: -1,
        watchdog_fd: -1,
        ..MainOptions::default()
    }
}

#[test]
fn no_arguments_run_with_the_defaults() {
    let (parsed, out, err) = parse(&[]);
    assert_eq!(parsed, ParsedArgs::Run(defaults()));
    assert!(out.is_empty() && err.is_empty());
}

#[test]
fn help_lists_every_argument_and_exits_0() {
    let text = help_text();
    assert!(text.starts_with("usage: hyperwm [arg [...]].\n\n"));
    for line in [
        "    --help              -h       - Show this message again",
        "    --config FILE       -c FILE  - Specify the main config file to use (its modules are in FILE.d)",
        "    --socket NAME                - Sets the Wayland socket name (for Wayland socket handover)",
        "    --wayland-fd FD              - Sets the Wayland socket fd (for Wayland socket handover)",
        "    --watchdog-fd FD             - Used by start-hyperwm",
        "    --safe-mode                  - Starts HyperWM in safe mode",
        "    --systeminfo                 - Prints system infos",
        "    --i-am-really-stupid         - Omits root user privileges check (why would you do that?)",
        "    --verify-config              - Do not run HyperWM, only print if the config has any errors",
        "    --version           -v       - Print this binary's version",
        "    --version-json               - Print this binary's version as json",
        "    --locked-cmd [COMMAND]       - Launches locker on startup via the provided command",
    ] {
        assert!(text.contains(line), "missing: {line}");
    }

    for flag in ["-h", "--help"] {
        let (parsed, out, err) = parse(&[flag]);
        assert_eq!(parsed, ParsedArgs::Exit(0));
        assert_eq!(out, text);
        assert!(err.is_empty());
    }
}

#[test]
fn unknown_option_prints_an_error_and_help() {
    let (parsed, out, err) = parse(&["--frobnicate"]);
    assert_eq!(parsed, ParsedArgs::Exit(1));
    assert_eq!(err, "[ ERROR ] Unknown option '--frobnicate' !\n");
    assert_eq!(out, help_text());
}

#[test]
fn options_without_their_value_print_help_and_exit_1() {
    for flag in [
        "--socket",
        "--wayland-fd",
        "-c",
        "--config",
        "--watchdog-fd",
        "--locked-cmd",
    ] {
        let (parsed, out, err) = parse(&[flag]);
        assert_eq!(parsed, ParsedArgs::Exit(1), "{flag}");
        assert_eq!(out, help_text(), "{flag}");
        assert!(err.is_empty(), "{flag}");
    }
}

#[test]
fn flags_set_their_options() {
    let (parsed, out, _) = parse(&[
        "--safe-mode",
        "--verify-config",
        "--locked",
        "--i-am-really-stupid",
    ]);
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            safe_mode: true,
            verify_config: true,
            start_locked: true,
            ignore_sudo: true,
            ..defaults()
        })
    );
    assert_eq!(
        out,
        "[ WARNING ] Running HyperWM with superuser privileges might damage your system\n"
    );
}

#[test]
fn a_second_i_am_really_stupid_is_unknown() {
    let (parsed, _, err) = parse(&["--i-am-really-stupid", "--i-am-really-stupid"]);
    assert_eq!(parsed, ParsedArgs::Exit(1));
    assert_eq!(err, "[ ERROR ] Unknown option '--i-am-really-stupid' !\n");
}

#[test]
fn locked_cmd_takes_the_command() {
    let (parsed, _, _) = parse(&["--locked-cmd", "locker --now", "--safe-mode"]);
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            start_locked: true,
            start_locked_command: "locker --now".to_string(),
            safe_mode: true,
            ..defaults()
        })
    );
}

#[test]
fn socket_and_wayland_fd_are_parsed() {
    let (read, _write) = rustix::pipe::pipe().unwrap();
    let fd = std::os::fd::AsRawFd::as_raw_fd(&read);
    let (parsed, _, err) = parse(&["--socket", "wayland-7", "--wayland-fd", &fd.to_string()]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            socket_name: "wayland-7".to_string(),
            socket_fd: fd,
            ..defaults()
        })
    );
}

#[test]
fn wayland_fd_must_be_a_number_and_open() {
    let (parsed, out, err) = parse(&["--wayland-fd", "abc"]);
    assert_eq!(parsed, ParsedArgs::Exit(1));
    assert!(err.starts_with("[ ERROR ] (main."), "{err}");
    assert!(err.contains(") | Invalid Wayland FD 'abc': "), "{err}");
    assert!(err.ends_with("!\n"));
    assert_eq!(out, help_text());

    // a closed descriptor
    let (read, write) = rustix::pipe::pipe().unwrap();
    let fd = std::os::fd::AsRawFd::as_raw_fd(&read);
    drop(read);
    drop(write);
    let (parsed, _, err) = parse(&["--wayland-fd", &fd.to_string()]);
    assert_eq!(parsed, ParsedArgs::Exit(1));
    assert!(
        err.contains(&format!(
            ") | Invalid Wayland FD '{fd}': invalid or closed file descriptor!"
        )),
        "{err}"
    );
}

#[test]
fn watchdog_fd_is_parsed_with_stoi() {
    let (parsed, _, _) = parse(&["--watchdog-fd", " 42xyz"]);
    // std::stoi skips leading space and stops at the first non-digit
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            watchdog_fd: 42,
            ..defaults()
        })
    );

    let (parsed, out, err) = parse(&["--watchdog-fd", "x"]);
    assert_eq!(parsed, ParsedArgs::Exit(1));
    assert!(err.contains(") | Invalid watchdog FD 'x': "), "{err}");
    assert_eq!(out, help_text());
}

#[test]
fn config_takes_an_absolute_file_path() {
    // The main file need not exist yet (the packaged defaults apply): an
    // absolute path is taken as given, without canonicalization.
    for flag in ["-c", "--config"] {
        let (parsed, out, err) = parse(&[flag, "/nonexistent-dir/hyperwm.lua"]);
        assert!(err.is_empty(), "{err}");
        assert!(out.is_empty(), "{out}");
        assert_eq!(
            parsed,
            ParsedArgs::Run(MainOptions {
                config_path: "/nonexistent-dir/hyperwm.lua".to_string(),
                ..defaults()
            })
        );
    }
}

#[test]
fn config_makes_a_relative_path_absolute() {
    let (parsed, _, err) = parse(&["--config", "conf/hyperwm.lua"]);
    assert!(err.is_empty(), "{err}");
    let expected = std::env::current_dir().unwrap().join("conf/hyperwm.lua");
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            config_path: expected.to_string_lossy().into_owned(),
            ..defaults()
        })
    );
}

#[test]
fn config_must_be_a_regular_file_when_it_exists() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("main-args-config-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("hyperwm.lua");
    std::fs::write(&file, "").unwrap();

    // an existing file, also through a symlink, which is kept
    let link = dir.join("link.lua");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let (parsed, _, err) = parse(&["--config", &link.to_string_lossy(), "--safe-mode"]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            config_path: link.to_string_lossy().into_owned(),
            safe_mode: true,
            ..defaults()
        })
    );

    // a directory
    let (parsed, out, err) = parse(&["-c", &dir.to_string_lossy()]);
    assert_eq!(parsed, ParsedArgs::Exit(1));
    assert!(
        err.contains(&format!(
            ") | Config file '{}' is invalid: not a regular file!",
            dir.display()
        )),
        "{err}"
    );
    assert_eq!(out, help_text());

    // a missing file in an existing directory
    let missing = dir.join("missing.lua");
    let (parsed, _, err) = parse(&["-c", &missing.to_string_lossy()]);
    assert!(err.is_empty(), "{err}");
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            config_path: missing.to_string_lossy().into_owned(),
            ..defaults()
        })
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn environment_needs_xdg_runtime_dir() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = std::env::var_os("XDG_RUNTIME_DIR");

    // SAFETY: the tests that touch the environment hold ENV_LOCK.
    unsafe { std::env::remove_var("XDG_RUNTIME_DIR") };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut o = defaults();
    o.ignore_sudo = true;
    assert_eq!(check_environment(&o, &mut out, &mut err), Err(1));
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "[ ERROR ] XDG_RUNTIME_DIR is not set. Make sure you're running on a real, properly set up user.\n"
    );

    // SAFETY: see above.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", "") };
    let mut err = Vec::new();
    assert_eq!(check_environment(&o, &mut Vec::new(), &mut err), Err(1));

    match saved {
        // SAFETY: see above.
        Some(v) => unsafe { std::env::set_var("XDG_RUNTIME_DIR", v) },
        // SAFETY: see above.
        None => unsafe { std::env::remove_var("XDG_RUNTIME_DIR") },
    }
}

#[test]
fn environment_needs_both_socket_and_fd_or_neither() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = std::env::var_os("XDG_RUNTIME_DIR");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("main-args-runtime");
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: the tests that touch the environment hold ENV_LOCK.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };

    let message = "[ ERROR ] HyperWM was launched with only one of --socket and --wayland-fd.\n          Hint: Pass both --socket and --wayland-fd to perform Wayland socket handover.\n";

    let mut o = defaults();
    o.ignore_sudo = true;
    o.socket_name = "wayland-9".to_string();
    let mut err = Vec::new();
    assert_eq!(check_environment(&o, &mut Vec::new(), &mut err), Err(1));
    assert_eq!(String::from_utf8(err).unwrap(), message);

    let mut o = defaults();
    o.ignore_sudo = true;
    o.socket_fd = 3;
    let mut err = Vec::new();
    assert_eq!(check_environment(&o, &mut Vec::new(), &mut err), Err(1));
    assert_eq!(String::from_utf8(err).unwrap(), message);

    let mut o = defaults();
    o.ignore_sudo = true;
    o.socket_name = "wayland-9".to_string();
    o.socket_fd = 3;
    assert_eq!(
        check_environment(&o, &mut Vec::new(), &mut Vec::new()),
        Ok(())
    );

    let mut o = defaults();
    o.ignore_sudo = true;
    assert_eq!(
        check_environment(&o, &mut Vec::new(), &mut Vec::new()),
        Ok(())
    );

    match saved {
        // SAFETY: see above.
        Some(v) => unsafe { std::env::set_var("XDG_RUNTIME_DIR", v) },
        // SAFETY: see above.
        None => unsafe { std::env::remove_var("XDG_RUNTIME_DIR") },
    }
}

#[test]
fn sudo_check_follows_the_user_ids() {
    // NInit::isSudo: getuid() != geteuid() || !geteuid()
    // SAFETY: plain id queries.
    let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
    assert_eq!(init_helpers::is_sudo(), uid != euid || euid == 0);

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = std::env::var_os("XDG_RUNTIME_DIR");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("main-args-runtime");
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: the tests that touch the environment hold ENV_LOCK.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };

    let mut out = Vec::new();
    let mut err = Vec::new();
    let result = check_environment(&defaults(), &mut out, &mut err);
    if init_helpers::is_sudo() {
        assert_eq!(result, Err(1));
        assert!(String::from_utf8(err).unwrap().starts_with(
            "[ ERROR ] HyperWM was launched with superuser privileges, but the privileges check is not omitted."
        ));
    } else {
        assert_eq!(result, Ok(()));
        assert!(out.is_empty() && err.is_empty());
    }

    match saved {
        // SAFETY: see above.
        Some(v) => unsafe { std::env::set_var("XDG_RUNTIME_DIR", v) },
        // SAFETY: see above.
        None => unsafe { std::env::remove_var("XDG_RUNTIME_DIR") },
    }
}

#[test]
fn lower_ambient_caps_keeps_the_process_running() {
    // prctl(PR_CAP_AMBIENT_LOWER, CAP_SYS_NICE) only lowers a capability
    init_helpers::lower_ambient_caps();
    init_helpers::lower_ambient_caps();
}

#[test]
fn version_constants() {
    assert_eq!(hyperwm_compositor::version::HYPERWM_VERSION, "0.0.1");
    assert_eq!(hyperwm_compositor::version::GIT_COMMIT_HASH, "");
}

#[test]
fn version_prints_the_version_text() {
    for flag in ["-v", "--version"] {
        let (parsed, out, err) = parse(&[flag]);
        assert_eq!(parsed, ParsedArgs::Exit(0));
        assert!(err.is_empty());
        assert_eq!(
            out,
            format!("{}\n", hyperwm_compositor::main::version_text(false))
        );
        // HyperWM's version first; no empty git fields.
        assert!(out.starts_with("HyperWM 0.0.1\n"), "{out}");
        assert!(out.contains("Version ABI string: "), "{out}");
        assert!(!out.contains("built from branch"), "{out}");
        assert!(!out.contains("Tag: "), "{out}");
    }

    let (parsed, out, _) = parse(&["--version-json"]);
    assert_eq!(parsed, ParsedArgs::Exit(0));
    assert_eq!(
        out,
        format!("{}\n", hyperwm_compositor::main::version_text(true))
    );
    assert!(out.contains("\"version\": \"0.0.1\""), "{out}");
}

/// Runs the `hyperwm` binary with `args` in an empty environment (it never
/// gets far enough to start a compositor).
fn run_binary(args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_hyperwm"))
        .args(args)
        .env_clear()
        .envs(env.iter().copied())
        .output()
        .expect("run hyperwm")
}

#[test]
fn binary_prints_help_and_exits_0() {
    let output = run_binary(&["--help"], &[]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), help_text());
}

#[test]
fn binary_rejects_unknown_options() {
    let output = run_binary(&["--bogus"], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "[ ERROR ] Unknown option '--bogus' !\n"
    );
}

#[test]
fn binary_needs_xdg_runtime_dir() {
    let output = run_binary(&["--i-am-really-stupid"], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("[ ERROR ] XDG_RUNTIME_DIR is not set.")
    );
}

#[test]
fn binary_refuses_half_a_socket_handover() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("main-args-binary-runtime");
    std::fs::create_dir_all(&dir).unwrap();
    let output = run_binary(
        &["--i-am-really-stupid", "--socket", "wayland-5"],
        &[("XDG_RUNTIME_DIR", dir.to_str().unwrap())],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("[ ERROR ] HyperWM was launched with only one of --socket and --wayland-fd.")
    );
}

#[test]
fn binary_prints_its_version() {
    let output = run_binary(&["--version"], &[]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .starts_with("HyperWM 0.0.1\n")
    );
}
