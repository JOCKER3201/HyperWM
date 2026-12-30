// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of start-hyperwm's command line and of the nixGL checks.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use common::{FAKE, Fake, Running, run_to_end, scratch, start_command};
use hyperwm_start::HELP_INFO;
use hyperwm_start::core::state::State;
use hyperwm_start::helpers::logger::StartLogger;
use hyperwm_start::helpers::nix::{
    NixEnvironment, executable_exists_in_path, from_os_release, nix_environment_ok_in,
    should_use_nix_gl_in,
};

#[test]
fn help_prints_the_text_and_exits_with_0() {
    for flag in ["-h", "--help"] {
        let (status, output) = run_to_end(&[flag.to_string()]);
        assert_eq!(status.code(), Some(0), "{flag}");
        // `println("{}", HELP_INFO)`: the text ends with a newline of its own.
        assert_eq!(output, format!("{HELP_INFO}\n"), "{flag}");
    }
    assert!(
        HELP_INFO.starts_with(
            "start-hyperwm - A binary to properly start HyperWM via a watchdog process."
        )
    );
    for line in ["--path [path]", "--no-nixgl", "--force-nixgl"] {
        assert!(HELP_INFO.contains(line), "{line}");
    }
}

#[test]
fn path_without_a_value_exits_with_1() {
    for flag in ["--path", "-p"] {
        let (status, output) = run_to_end(&["--no-nixgl".to_string(), flag.to_string()]);
        assert_eq!(status.code(), Some(1), "{flag}");
        assert_eq!(output, format!("{flag} requires a path\n"), "{flag}");
    }
}

#[test]
fn p_is_the_short_form_of_path() {
    let fake = Fake::new("cl", &["exit=0"]);
    let mut args = fake.args();
    args[1] = "-p".into();
    let (status, output) = run_to_end(&args);
    assert_eq!(status.code(), Some(0), "{output}");
    assert_eq!(fake.runs().len(), 1);
}

#[test]
fn unknown_arguments_before_the_double_dash_are_ignored() {
    let fake = Fake::new("cl", &["exit=0"]);
    let mut args = vec!["--whatever".to_string(), "positional".into()];
    args.extend(fake.args());
    let (status, output) = run_to_end(&args);
    assert_eq!(status.code(), Some(0), "{output}");
    // They are not passed on either: only what follows `--` is.
    assert!(
        !fake.runs()[0]
            .iter()
            .any(|a| a == "--whatever" || a == "positional")
    );
}

#[test]
fn arguments_after_the_double_dash_are_not_parsed() {
    // `--help` after `--` is the compositor's, not the watchdog's.
    let fake = Fake::new("cl", &["exit=0"]);
    let mut args = fake.args();
    args.push("--help".into());
    args.push("--path".into());
    args.push("--".into());
    let (status, output) = run_to_end(&args);
    assert_eq!(status.code(), Some(0), "{output}");
    let run = &fake.runs()[0];
    assert_eq!(run[run.len() - 3..], ["--help", "--path", "--"]);
}

#[test]
fn the_last_path_wins() {
    let fake = Fake::new("cl", &["exit=0"]);
    let mut args = vec!["--path".to_string(), "/nonexistent/first".into()];
    args.extend(fake.args());
    let (status, _) = run_to_end(&args);
    assert_eq!(status.code(), Some(0));
    assert_eq!(fake.runs().len(), 1);
}

/// A directory in `$PATH` that holds a `nixGL` (the fake compositor, which
/// records the arguments it is started with).
fn nixgl_dir() -> std::path::PathBuf {
    let dir = scratch("nx");
    std::os::unix::fs::symlink(FAKE, dir.join("nixGL")).unwrap();
    dir
}

#[test]
fn force_nixgl_without_nixgl_in_the_path_exits_with_1() {
    let fake = Fake::new("cl", &["exit=0"]);
    let mut args = fake.args();
    args[0] = "--force-nixgl".into();
    let (status, output) = run_to_end(&args);
    assert_eq!(status.code(), Some(1), "{output}");
    assert!(output.contains("Nix environment check failed:\nHyperWM was installed using Nix, but you're not on NixOS."), "{output}");
    assert!(
        output.contains("nix profile install github:guibou/nixGL --impure"),
        "{output}"
    );
    assert!(output.contains("ERR "), "{output}");
    assert!(fake.runs().is_empty());
}

#[test]
fn force_nixgl_starts_the_compositor_through_nixgl() {
    let fake = Fake::new("cl", &["init end"]);
    let mut args = fake.args();
    args[0] = "--force-nixgl".into();
    let mut command = start_command(&args);
    command.env("PATH", format!("{}:/usr/bin:/bin", nixgl_dir().display()));
    let (status, output) = Running::spawn(command).finish(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{output}");
    assert!(
        output.contains("HyperWM was compiled with Nix - will use nixGL"),
        "{output}"
    );

    // nixGL gets the compositor's path first, then the compositor's arguments.
    let run = &fake.runs()[0];
    assert_eq!(run[0], FAKE);
    assert_eq!(run[1], "--watchdog-fd");
}

#[test]
fn no_nixgl_wins_over_the_check_but_force_nixgl_wins_over_no_nixgl() {
    let log = StartLogger::new();
    let environment = NixEnvironment {
        os_release: "/nonexistent".into(),
        opengl_driver: "/nonexistent".into(),
        path: None,
        compositor: "/nonexistent/compositor".into(),
    };
    let state = State {
        no_nix_gl: true,
        ..State::default()
    };
    assert!(!should_use_nix_gl_in(&state, &log, &environment));
    let state = State {
        force_nix_gl: true,
        no_nix_gl: true,
        ..State::default()
    };
    assert!(should_use_nix_gl_in(&state, &log, &environment));
    assert!(nix_environment_ok_in(&state, &log, &environment).is_err());
}

/// An environment whose compositor is the fake.
fn environment(name: &str, os_release: &str, opengl: bool) -> NixEnvironment {
    let dir = scratch(name);
    // The compositor is the fake, which prints $FAKE_VERSION_JSON for
    // `--version-json` (set by `with_version_json`).
    let compositor = dir.join("compositor");
    std::os::unix::fs::symlink(FAKE, &compositor).unwrap();
    let os = dir.join("os-release");
    std::fs::write(&os, os_release).unwrap();
    let driver = dir.join("opengl-driver");
    if opengl {
        std::fs::create_dir(&driver).unwrap();
    }
    NixEnvironment {
        os_release: os,
        opengl_driver: driver,
        path: Some(nixgl_dir().display().to_string()),
        compositor: compositor.display().to_string(),
    }
}

/// Runs `check` with `FAKE_VERSION_JSON` set (the process's environment is
/// shared: one test at a time).
fn with_version_json<T>(json: &str, check: impl FnOnce() -> T) -> T {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // SAFETY: serialised by the lock; no other thread of this test binary
    // reads or writes this variable.
    unsafe {
        std::env::set_var("FAKE_VERSION_JSON", json);
    }
    let result = check();
    // SAFETY: as above.
    unsafe {
        std::env::remove_var("FAKE_VERSION_JSON");
    }
    result
}

const NIX_JSON: &str = r#"{"version": "0.0.1", "flags": ["debug", "nix"]}"#;

#[test]
fn a_nix_build_outside_nixos_without_the_driver_needs_nixgl() {
    let log = StartLogger::new();
    let state = State::default();
    let env = environment("nx", "NAME=\"Arch Linux\"\n", false);
    with_version_json(NIX_JSON, || {
        assert!(should_use_nix_gl_in(&state, &log, &env));
        // nixGL is in the PATH of `env`.
        assert!(nix_environment_ok_in(&state, &log, &env).is_ok());
    });
    let mut without = env.clone();
    without.path = Some("/nonexistent".into());
    with_version_json(NIX_JSON, || {
        let error = nix_environment_ok_in(&state, &log, &without).unwrap_err();
        assert!(error.starts_with("HyperWM was installed using Nix, but you're not on NixOS."));
    });
}

#[test]
fn nixos_and_the_opengl_driver_need_no_nixgl() {
    let log = StartLogger::new();
    let state = State::default();
    let nixos = environment("nx", "ID=nixos\nNAME=NixOS\n", false);
    let quoted = environment("nx", "NAME=\"NixOS\"\n", false);
    let driver = environment("nx", "NAME=Fedora\n", true);
    with_version_json(NIX_JSON, || {
        assert!(!should_use_nix_gl_in(&state, &log, &nixos));
        assert!(!should_use_nix_gl_in(&state, &log, &quoted));
        assert!(!should_use_nix_gl_in(&state, &log, &driver));
    });
}

#[test]
fn a_missing_os_release_counts_as_not_nixos() {
    let log = StartLogger::new();
    let mut env = environment("nx", "", false);
    env.os_release = "/nonexistent/os-release".into();
    with_version_json(NIX_JSON, || {
        assert!(should_use_nix_gl_in(&State::default(), &log, &env));
    });
}

#[test]
fn a_build_without_the_nix_flag_needs_no_nixgl() {
    let log = StartLogger::new();
    let env = environment("nx", "NAME=Arch\n", false);
    for json in [
        r#"{"flags": []}"#,
        r#"{"flags": ["debug", "nixos"]}"#,
        r#"{"version": "1"}"#,
        r#"{"flags": "nix"}"#,
        r#"{"flags": [1, null, ["nix"]]}"#,
    ] {
        with_version_json(json, || {
            assert!(
                !should_use_nix_gl_in(&State::default(), &log, &env),
                "{json}"
            );
        });
    }
}

#[test]
fn a_version_string_that_is_not_json_needs_no_nixgl() {
    let log = StartLogger::new();
    let env = environment("nx", "NAME=Arch\n", false);
    for text in ["", "not json", "{\"flags\": [\"nix\""] {
        with_version_json(text, || {
            assert!(
                !should_use_nix_gl_in(&State::default(), &log, &env),
                "{text:?}"
            );
        });
    }
    // A compositor that does not exist: no output, no JSON.
    let mut missing = env.clone();
    missing.compositor = "/nonexistent/compositor".into();
    assert!(!should_use_nix_gl_in(&State::default(), &log, &missing));
}

#[test]
fn the_name_is_read_from_the_first_matching_line() {
    for (content, expected) in [
        ("NAME=NixOS\n", Some("NixOS")),
        ("NAME=\"NixOS\"\n", Some("NixOS")),
        ("ID=x\nNAME='Arch'\nNAME=Other\n", Some("'Arch'")),
        ("PRETTY_NAME=\"X\"\nNAME=Y\n", Some("Y")),
        // A line that starts with NAME and has an '=': everything after the first '=', trimmed.
        ("NAME = Spaced\n", Some("Spaced")),
        ("", None),
        ("ID=nixos\n", None),
        ("NAME=\n", Some("")),
        ("NAME=\"\n", Some("")),
        ("NAME=\"A\"\n\n", Some("A")),
        ("  NAME=Indented\n", Some("Indented")),
    ] {
        assert_eq!(
            from_os_release(content, "NAME").as_deref(),
            expected,
            "{content:?}"
        );
    }
}

#[test]
fn nixgl_must_be_a_file_others_can_execute() {
    let dir = scratch("nx");
    let file = |name: &str, mode: u32| {
        let path = dir.join(name);
        std::fs::write(&path, "x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    file("exec", 0o755);
    file("ownerexec", 0o700);
    file("plain", 0o644);
    std::fs::create_dir(dir.join("directory")).unwrap();
    std::fs::set_permissions(
        dir.join("directory"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let path = |dirs: &[&Path]| {
        dirs.iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(":")
    };
    let path_of_dir = path(&[&dir]);
    assert!(executable_exists_in_path("exec", Some(&path_of_dir)));
    assert!(!executable_exists_in_path("ownerexec", Some(&path_of_dir)));
    assert!(!executable_exists_in_path("plain", Some(&path_of_dir)));
    assert!(!executable_exists_in_path("directory", Some(&path_of_dir)));
    assert!(!executable_exists_in_path("missing", Some(&path_of_dir)));
    assert!(!executable_exists_in_path("exec", None));
    // Empty entries are skipped; later directories are searched.
    let longer = format!("::/nonexistent:{path_of_dir}");
    assert!(executable_exists_in_path("exec", Some(&longer)));
}
