// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The session's settings from hyperde.lua (unit hyperde-on-lua): the values
// the session reads from a snapshot (the TOML file's tests ported to Lua), the
// priority of the files, the mode overlay of the packaged defaults, mistakes
// that skip only their own value, a failing file that keeps its last good
// values on a reload, and which keys apply live. Every file lives under
// CARGO_TARGET_TMPDIR; no real settings directory is read.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use hyperde::config::{self, Config, DevConfig, Mode, Source};
use hypertk_luaconf::catalogue::Apply;
use hypertk_luaconf::value::KeyPath;

struct Dirs {
    root: PathBuf,
}

impl Dirs {
    fn new(tag: &str) -> Dirs {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("hyperde-config")
            .join(format!("{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["cfg/hyperde.lua.d", "defaults/hyperde", "state"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        Dirs { root }
    }

    fn source(&self, mode: Mode) -> Source {
        let vars: Vec<(&str, PathBuf)> = vec![
            ("HYPERDE_CONFIG_DIR", self.root.join("cfg")),
            ("HYPERDE_DEFAULTS_DIR", self.root.join("defaults")),
            ("HYPERDE_STATE_DIR", self.root.join("state")),
            // The session's mode wins over the environment's.
            ("HYPERDE_MODE", PathBuf::from("standalone")),
        ];
        Source::new(
            &|name| {
                vars.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| OsString::from(v))
            },
            mode,
            None,
        )
        .unwrap()
    }

    fn write(&self, relative: &str, text: &str) {
        std::fs::write(self.root.join(relative), text).unwrap();
    }

    fn load(&self, text: &str) -> (Config, Vec<String>) {
        self.write("cfg/hyperde.lua", text);
        let snapshot = self.source(Mode::HyperDe).evaluate(None);
        (
            Config::from_snapshot(&snapshot),
            config::problems(&snapshot),
        )
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

// The TOML file's test_defaults_without_a_file: no file gives the built-in
// values, and the mode decides autostart, the portals and accessibility.
#[test]
fn defaults_without_a_file() {
    let dirs = Dirs::new("defaults");
    let source = dirs.source(Mode::HyperDe);
    assert_eq!(source.main_file(), dirs.root.join("cfg/hyperde.lua"));
    let snapshot = source.evaluate(None);
    assert!(config::problems(&snapshot).is_empty());
    let config = Config::from_snapshot(&snapshot);
    assert_eq!(config, Config::default());
    assert_eq!(
        config.compositor,
        ["start-hyperwm", "--path", "hyper-shell"]
    );
    assert_eq!(
        config.standalone_compositor,
        ["start-hyperwm", "--path", "hyperwm"]
    );
    assert!(config.services.is_empty());
    assert_eq!((config.stop_timeout, config.env_timeout), (5.0, 10.0));
    assert_eq!((config.end_grace, config.dialog_timeout), (5.0, 60));
    assert_eq!(config.activation_env_command, ["dinitctl", "setenv"]);
    assert_eq!(config.tablet_mode, "auto");
    assert!(config.autostart_in(Mode::HyperDe) && !config.autostart_in(Mode::Standalone));
    assert!(config.portals_in(Mode::HyperDe) && !config.portals_in(Mode::Standalone));
    assert!(config.accessibility_in(Mode::HyperDe) && !config.accessibility_in(Mode::Standalone));
    assert!(config.moved.is_empty());
    assert_eq!(config.dev, DevConfig::default());
}

// test_file_overrides and the activation command, in Lua; a bare string is
// a one-word compositor command.
#[test]
fn the_file_overrides_the_defaults() {
    let dirs = Dirs::new("overrides");
    let (config, problems) = dirs.load(
        r#"
hyperde.config{
  stop_timeout = 3, env_timeout = 0.5, end_grace = 2, dialog_timeout = 0,
  autostart = false,
  compositor = { "hyper-shell", "--flag" },
  standalone_compositor = "hyperwm",
  activation_env_command = { },
}
hyperde.service{ name = "shell", command = { "shell", "--flag" }, restart_delay = 0.5,
                 max_restarts = 1, optional = true }
"#,
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        (config.stop_timeout, config.env_timeout, config.end_grace),
        (3.0, 0.5, 2.0)
    );
    assert_eq!(config.dialog_timeout, 0);
    assert!(!config.autostart_in(Mode::HyperDe));
    assert_eq!(config.autostart, Some(false));
    assert_eq!(config.portals, None);
    assert_eq!(config.compositor, ["hyper-shell", "--flag"]);
    assert_eq!(config.standalone_compositor, ["hyperwm"]);
    assert!(config.activation_env_command.is_empty());
    let [service] = config.services.as_slice() else {
        panic!("one service: {:?}", config.services);
    };
    assert_eq!(
        (
            service.name.as_str(),
            service.command.clone(),
            service.restart_delay,
            service.max_restarts,
            service.optional,
            service.restart_window
        ),
        (
            "shell",
            vec!["shell".into(), "--flag".into()],
            0.5,
            1,
            true,
            60.0
        )
    );
}

// test_bad_files_are_rejected becomes: a bad value is named with its file and
// line, and only that value is skipped (spec 3.2); the session still starts.
#[test]
fn a_bad_value_skips_only_itself() {
    let dirs = Dirs::new("bad");
    let (config, problems) = dirs.load(
        "hyperde.config{ env_timeout = -1, stop_timeout = 3 }\n\
         hyperde.config{ compositor = { } }\n\
         hyperde.service{ name = \"../a\", command = { \"x\" } }\n\
         hyperde.service{ name = \"b\", command = { \"y\" } }\n",
    );
    assert_eq!(config.env_timeout, 10.0, "the bad value is skipped");
    assert_eq!(config.stop_timeout, 3.0, "the good one applies");
    assert_eq!(config.compositor, Config::default().compositor);
    let names: Vec<&str> = config.services.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["b"]);
    let main = dirs.root.join("cfg/hyperde.lua").display().to_string();
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("{main}:1: ")) && p.contains("env_timeout")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("{main}:2: "))
                && p.contains("'compositor' must be a non-empty list of strings")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("{main}:3: ")) && p.contains("plain non-empty name")),
        "{problems:?}"
    );
}

// older_keys_are_accepted_and_named, test_tablet_mode_at_the_top_is_still_read.
#[test]
fn older_keys_are_accepted_and_named() {
    let dirs = Dirs::new("moved");
    let (config, problems) = dirs.load(
        "hyperde.config{ shell = \"dms\", sensor = \"x\", auto_rotate = \"always\", tablet_mode = \"on\" }\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    let names: Vec<&str> = config.moved.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["shell", "tablet_mode", "auto_rotate", "sensor"]);
    assert_eq!(config.tablet_mode, "on");
    let (config, _) = dirs.load(
        "hyperde.config{ tablet_mode = \"off\", dev = { enabled = true, tablet_mode = \"on\" } }\n",
    );
    assert_eq!(config.tablet_mode, "on", "dev wins");
}

// test_options_apply_only_when_enabled, with the values the session reads.
#[test]
fn developer_options() {
    let dirs = Dirs::new("dev");
    let (config, _) = dirs
        .load("hyperde.config{ dev = { tablet_mode = \"on\", phone = true, shell_dev = true } }\n");
    assert_eq!(config.tablet_mode, "auto", "not enabled");
    assert!(config::dev_variables(&config.dev, "eDP-1").is_empty());
    let (config, problems) = dirs.load(
        "hyperde.config{ dev = { enabled = true, tablet_mode = \"on\", phone = true, phone_diagonal = 6,\n\
         phone_output = \"DSI-1\", shell_dev = true, shell_debug = true, touch_first = true, verbose = true } }\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(config.tablet_mode, "on");
    assert_eq!(
        (config.dev.phone_diagonal, config.dev.phone_output.as_str()),
        (6.0, "DSI-1")
    );
    assert!(config.dev.verbose && config.dev.touch_first);
    let env: std::collections::HashMap<String, String> =
        config::dev_variables(&config.dev, "DSI-1")
            .into_iter()
            .collect();
    assert_eq!(
        env["HYPER_SHELL_DISPLAYS"],
        r#"{"DSI-1": {"diagonal": 6.0}}"#
    );
    // test_bad_values: each is named, and dev keeps its default for it.
    for (text, message) in [
        ("hyperde.config{ dev = 1 }", "'dev' is a section"),
        (
            "hyperde.config{ dev = { enabled = \"yes\" } }",
            "dev.enabled",
        ),
        (
            "hyperde.config{ dev = { tablet_mode = \"sometimes\" } }",
            "dev.tablet_mode",
        ),
        (
            "hyperde.config{ dev = { phone_diagonal = 10 } }",
            "dev.phone_diagonal",
        ),
        (
            "hyperde.config{ dev = { phone_diagonal = 0 } }",
            "dev.phone_diagonal",
        ),
        (
            "hyperde.config{ dev = { phones = true } }",
            "unknown config key 'dev.phones'",
        ),
    ] {
        let (config, problems) = dirs.load(text);
        assert!(
            problems.iter().any(|p| p.contains(message)),
            "{text}: {problems:?}"
        );
        assert_eq!(config.dev, DevConfig::default(), "{text}");
    }
}

// The apps settings arrive as text for the background apps.
#[test]
fn apps_settings_are_text() {
    let dirs = Dirs::new("apps");
    let (config, problems) = dirs.load(
        "hyperde.config{ apps = { [\"stop-grace-ms\"] = 5000, terminal = { \"foot\", \"-e\" }, [\"nap-never-stop\"] = true } }\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        config.apps,
        [
            ("nap-never-stop".to_owned(), "true".to_owned()),
            ("stop-grace-ms".to_owned(), "5000".to_owned()),
            ("terminal".to_owned(), "foot -e".to_owned()),
        ]
    );
}

// Priority (R2): 00- beats 99-, which beats the main file, which beats the
// mode overlay, which beats the packaged defaults; the overlay applies in
// HyperDE mode only.
#[test]
fn the_files_rank_as_the_spec_says() {
    let dirs = Dirs::new("ranks");
    dirs.write(
        "defaults/hyperde.lua",
        "hyperde.config{ stop_timeout = 1, end_grace = 1, env_timeout = 1, dialog_timeout = 1 }\n",
    );
    dirs.write(
        "defaults/hyperde/hyperde.lua",
        "hyperde.config{ stop_timeout = 2, end_grace = 2, env_timeout = 2 }\n",
    );
    dirs.write(
        "cfg/hyperde.lua.d/99-late.lua",
        "hyperde.config{ stop_timeout = 3, end_grace = 3 }\n",
    );
    dirs.write(
        "cfg/hyperde.lua.d/00-early.lua",
        "hyperde.config{ stop_timeout = 4 }\n",
    );
    let hyperde = Config::from_snapshot(&dirs.source(Mode::HyperDe).evaluate(None));
    assert_eq!(
        (
            hyperde.stop_timeout,
            hyperde.end_grace,
            hyperde.env_timeout,
            hyperde.dialog_timeout
        ),
        (4.0, 3.0, 2.0, 1)
    );
    let standalone = Config::from_snapshot(&dirs.source(Mode::Standalone).evaluate(None));
    assert_eq!(standalone.env_timeout, 1.0, "no overlay in standalone mode");
    // The main file ranks below the modules: it loses where a module sets
    // the same key, and beats the overlay and the defaults elsewhere.
    dirs.write(
        "cfg/hyperde.lua",
        "hyperde.config{ stop_timeout = 5, dialog_timeout = 6, env_timeout = 7 }\n",
    );
    let main = Config::from_snapshot(&dirs.source(Mode::HyperDe).evaluate(None));
    assert_eq!(
        (
            main.stop_timeout,
            main.end_grace,
            main.env_timeout,
            main.dialog_timeout
        ),
        (4.0, 3.0, 7.0, 6)
    );
    // Safe mode reads the packaged defaults only.
    let mut safe = dirs.source(Mode::HyperDe);
    safe.locations.safe_mode = true;
    let safe = Config::from_snapshot(&safe.evaluate(None));
    assert_eq!(safe.stop_timeout, 2.0);
}

// The packaged defaults of the repository evaluate without errors and set
// nothing that differs from the built-in values.
#[test]
fn the_packaged_hyperde_lua_is_clean() {
    let dirs = Dirs::new("packaged");
    let packaged = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("data/defaults/hyperde.lua"),
    )
    .unwrap();
    dirs.write("defaults/hyperde.lua", &packaged);
    let snapshot = dirs.source(Mode::HyperDe).evaluate(None);
    assert!(
        config::problems(&snapshot).is_empty(),
        "{:?}",
        config::problems(&snapshot)
    );
    assert!(snapshot.generation().scalars().is_empty());
    assert_eq!(Config::from_snapshot(&snapshot), Config::default());
    assert!(!packaged.contains("/home/"));
}

// A file that fails on a reload keeps its last good values (spec 3.1), and
// the failure is named; at the start it is skipped.
#[test]
fn a_failing_file_keeps_its_last_good_values() {
    let dirs = Dirs::new("reload");
    let source = dirs.source(Mode::HyperDe);
    dirs.write(
        "cfg/hyperde.lua",
        "hyperde.config{ dev = { enabled = true, shell_debug = true } }\n",
    );
    let first = source.evaluate(None);
    assert!(Config::from_snapshot(&first).dev.shell_debug);
    dirs.write(
        "cfg/hyperde.lua",
        "hyperde.config{ dev = { enabled = = true } }\n",
    );
    let second = source.evaluate(Some(&first));
    assert!(Config::from_snapshot(&second).dev.shell_debug);
    let failed = config::failed_files(&second);
    assert!(
        failed.iter().any(|f| f.contains("last good settings kept")),
        "{failed:?}"
    );
    let fresh = source.evaluate(None);
    assert!(!Config::from_snapshot(&fresh).dev.shell_debug);
    assert!(
        config::failed_files(&fresh)
            .iter()
            .any(|f| f.contains("skipped")),
    );
}

// Which changes apply live (spec 3.7): dev, apps, background, portal and the
// restart policy; the commands, the bus, the timeouts and the mode-dependent
// switches at the next login.
#[test]
fn live_and_next_login_keys() {
    let dirs = Dirs::new("live");
    let source = dirs.source(Mode::HyperDe);
    let before = source.evaluate(None);
    dirs.write(
        "cfg/hyperde.lua",
        "hyperde.config{ stop_timeout = 3, compositor = \"x\", dev = { enabled = true },\n\
         apps = { [\"stop-grace-ms\"] = 1 }, background = { freeze = true },\n\
         portal = { screencopy = { max_fps = 30 } } }\n",
    );
    let after = source.evaluate(Some(&before));
    let catalogue = hyperde_config::catalogue();
    let apply = |key: &KeyPath| catalogue.get(key).map(|d| d.apply);
    let changed = after.changed(&before);
    let mut live: Vec<String> = Vec::new();
    let mut next: Vec<String> = Vec::new();
    for key in &changed {
        match apply(key) {
            Some(Apply::Live) => live.push(key.to_string()),
            Some(Apply::NextLogin) => next.push(key.to_string()),
            None => panic!("{key} is not in the catalogue"),
        }
    }
    assert_eq!(next, ["compositor", "stop_timeout"]);
    assert_eq!(live.len(), 4, "{live:?}");
    assert_eq!(
        hyperde_config::service_field_apply("restart_delay"),
        Apply::Live
    );
    assert_eq!(
        hyperde_config::service_field_apply("command"),
        Apply::NextLogin
    );
}

// The comments-only main file (spec 1.5): written when neither the main file
// nor its modules exist; never with a rig's settings directory, a --config
// file or in safe mode. It changes nothing.
#[test]
fn the_skeleton_is_written_only_when_nothing_is_there() {
    let dirs = Dirs::new("skeleton");
    let home = dirs.root.join("home");
    let vars: Vec<(&str, PathBuf)> = vec![
        ("HOME", home.clone()),
        ("HYPERDE_DEFAULTS_DIR", dirs.root.join("defaults")),
        ("HYPERDE_STATE_DIR", dirs.root.join("state")),
    ];
    let source = |extra: &[(&str, PathBuf)], main: Option<&Path>| {
        let all: Vec<(&str, PathBuf)> = vars.iter().cloned().chain(extra.iter().cloned()).collect();
        Source::new(
            &|name| {
                all.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| OsString::from(v))
            },
            Mode::HyperDe,
            main,
        )
        .unwrap()
    };
    let plain = source(&[], None);
    let main = home.join(".config/HyperDE/hyperde.lua");
    assert_eq!(plain.main_file(), main);
    for skipped in [
        source(&[("HYPERDE_SAFE_MODE", PathBuf::from("1"))], None),
        source(&[("HYPERDE_CONFIG_DIR", dirs.root.join("rig"))], None),
        source(&[], Some(&dirs.root.join("other.lua"))),
    ] {
        assert_eq!(config::write_skeleton(&skipped), Ok(None));
    }
    assert!(!main.exists());
    assert_eq!(config::write_skeleton(&plain), Ok(Some(main.clone())));
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(text.lines().all(|l| l.starts_with("--")), "{text}");
    assert!(text.contains("00-x.lua beats 10-y.lua beats 99-z.lua"));
    let snapshot = plain.evaluate(None);
    assert!(config::problems(&snapshot).is_empty());
    assert_eq!(Config::from_snapshot(&snapshot), Config::default());
    // Written once: an existing file stays as it is.
    std::fs::write(&main, "-- mine\n").unwrap();
    assert_eq!(config::write_skeleton(&plain), Ok(None));
    assert_eq!(std::fs::read_to_string(&main).unwrap(), "-- mine\n");
    // A module directory alone is enough to keep it away.
    std::fs::remove_file(&main).unwrap();
    std::fs::create_dir_all(home.join(".config/HyperDE/hyperde.lua.d")).unwrap();
    assert_eq!(config::write_skeleton(&plain), Ok(None));
}
