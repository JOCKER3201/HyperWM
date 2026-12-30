// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The tests of the session group: a HyperDE session with the embedded shell
// and a standalone session, each from login to logout.

//! The session tests.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use hyperwm_acceptance::{Client, TestResult, env, procs};

use crate::farm::{
    self, Binaries, DEFAULTS_PROBE_OPTION, Mode, USER_PROBE_VALUE, user_probe_statement,
};
use crate::group::{Ctx, SessionTest};
use crate::session::{
    EventLines, HyperWmInstance, Session, environ_var, exe_of, foreign_marked_processes,
    instances_of, same_bus, wait_until,
};

/// The class (app id) and title of the test window.
const WINDOW_CLASS: &str = "session-window";

/// The headless output the test creates when the compositor starts without
/// one.
const OUTPUT_NAME: &str = "SESSION-1";

/// Every test of the group, in the order they run.
pub fn tests() -> Vec<SessionTest> {
    vec![
        SessionTest {
            suite: "hyperde",
            name: "session_with_embedded_shell_from_login_to_logout",
            run: hyperde_session,
            timeout: Duration::from_secs(240),
        },
        SessionTest {
            suite: "standalone",
            name: "standalone_session_from_login_to_logout",
            run: standalone_session,
            timeout: Duration::from_secs(240),
        },
    ]
}

/// `hyperde`: HyperDE starts `start-hyperwm --path hyper-shell`, the
/// compositor runs with the embedded shell registered, and logout ends
/// everything.
fn hyperde_session(ctx: &mut Ctx) -> TestResult {
    run_session(ctx, Mode::HyperDe, "sd")
}

/// `hyperde --standalone`: HyperWM on its own (`start-hyperwm --path
/// hyperwm`), no shell.
fn standalone_session(ctx: &mut Ctx) -> TestResult {
    run_session(ctx, Mode::Standalone, "ss")
}

/// Prepares the farm, starts the session, runs the checks, and keeps the
/// session's logs in the test's log directory.
fn run_session(ctx: &mut Ctx, mode: Mode, name: &str) -> TestResult {
    let bins = match Binaries::find() {
        Ok(b) => b,
        Err(reason) => return Err(ctx.skip(reason)),
    };
    ctx.log(format!(
        "embedded shell: {} ({})",
        bins.shell.display(),
        if bins.test_shell {
            "the harness's test shell"
        } else {
            "named by HYPERWM_ACCEPTANCE_SESSION_SHELL"
        }
    ));
    let farm = farm::prepare(mode, &bins, name).map_err(|e| ctx.fail(format!("setup: {e}")))?;
    ctx.log(format!(
        "farm in {}: root {}, defaults {}, settings {}",
        farm.dir.display(),
        farm.root.display(),
        farm.defaults_dir.display(),
        farm.config_path.display()
    ));
    let mut session = Session::start(ctx, farm, bins).map_err(|e| ctx.fail(e))?;
    let result = check_session(ctx, &mut session);
    if session.running() {
        ctx.log("the session still runs after the checks: killing it");
        session.kill();
    }
    keep_logs(ctx, &session);
    result
}

/// Copies HyperDE's log, the compositor's output and the shell's journal
/// into the test's log directory.
fn keep_logs(ctx: &Ctx, session: &Session) {
    let farm = &session.farm;
    let _ = std::fs::copy(farm.hyperde_log(), ctx.log_dir.join("hyperde.log"));
    let _ = std::fs::copy(farm.compositor_log(), ctx.log_dir.join("hyperwm.log"));
    if let Ok(entries) = std::fs::read_dir(&farm.scratch) {
        for entry in entries.flatten() {
            let _ = std::fs::copy(entry.path(), ctx.log_dir.join(entry.file_name()));
        }
    }
    if let Some(signature) = &session.signature {
        let log = env::runtime_dir()
            .join("hyperwm")
            .join(signature)
            .join("hyperwm.log");
        let _ = std::fs::copy(log, ctx.log_dir.join("instance.log"));
    }
}

/// The value of an `int` option (`hyperctl -j getoption`).
fn int_option(session: &Session, instance: &HyperWmInstance, option: &str) -> Option<i64> {
    let out = session.hyperctl(instance, &["-j", "getoption", option]);
    serde_json::from_str::<serde_json::Value>(out.stdout.trim())
        .ok()?
        .get("int")?
        .as_i64()
}

/// A JSON array reply of hyperctl (`None` when it is not one).
fn json_list(
    session: &Session,
    instance: &HyperWmInstance,
    request: &str,
) -> Option<Vec<serde_json::Value>> {
    let out = session.hyperctl(instance, &["-j", request]);
    serde_json::from_str::<serde_json::Value>(out.stdout.trim())
        .ok()?
        .as_array()
        .cloned()
}

/// The embedded test shell's journal (empty when there is none).
fn journal(session: &Session, instance: &HyperWmInstance) -> String {
    let file = session
        .farm
        .scratch
        .join(hyperwm_acceptance_test_shell::journal::file_name(
            instance.pid as u32,
        ));
    std::fs::read_to_string(file).unwrap_or_default()
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The checks of one session, from its start to after its logout.
fn check_session(ctx: &mut Ctx, s: &mut Session) -> TestResult {
    let mode = s.farm.mode;
    let program = mode.compositor_program();

    // HyperDE runs and serves its control socket.
    let socket = s.control_socket();
    let up = wait_until(Duration::from_secs(20), || socket.exists() || !s.running());
    ctx.require(
        up && s.running(),
        format!("hyperde serves its control socket {}", socket.display()),
    )?;

    // HyperWM's instance, started by HyperDE.
    let mut instance = None;
    wait_until(Duration::from_secs(60), || {
        instance = instances_of(s.pid).into_iter().next();
        instance.is_some() || !s.running()
    });
    let Some(instance) = instance else {
        ctx.log(format!("compositor output:\n{}", s.compositor_log()));
        return Err(ctx.fail("a HyperWM instance started by hyperde appears"));
    };
    ctx.log(format!(
        "instance {} (compositor pid {}, Wayland socket {})",
        instance.signature, instance.pid, instance.wayland_socket
    ));
    s.signature = Some(instance.signature.clone());

    // HyperDE started `start-hyperwm --path <program>` from the install
    // root, which started the program as the compositor.
    let expected = format!("start-hyperwm --path {program}");
    let starter = s
        .processes()
        .into_iter()
        .find(|p| procs::cmdline_of(*p) == expected);
    ctx.check(
        starter.is_some(),
        format!(
            "hyperde runs `{expected}` (session processes: {:?})",
            describe(&s.processes())
        ),
    );
    if let Some(starter) = starter {
        ctx.check(
            procs::ppid_of(starter) == Some(s.pid),
            "start-hyperwm is hyperde's child",
        );
        ctx.check(
            procs::ppid_of(instance.pid) == Some(starter),
            "the compositor is start-hyperwm's child",
        );
        ctx.check(
            exe_of(starter).is_some_and(|e| same_file(&e, &s.bins.start_hyperwm)),
            "start-hyperwm is the farm's hyperwm/bin/start-hyperwm",
        );
    }
    let compositor_binary = match mode {
        Mode::HyperDe => s.bins.shell.clone(),
        Mode::Standalone => s.bins.hyperwm.clone(),
    };
    ctx.check(
        exe_of(instance.pid).is_some_and(|e| same_file(&e, &compositor_binary)),
        format!(
            "the compositor runs {} (exe {:?})",
            compositor_binary.display(),
            exe_of(instance.pid)
        ),
    );
    let root = s.farm.root.display().to_string();
    ctx.check(
        s.hyperde_log().contains(&format!(
            "{expected}, from {root}/hyperwm/bin/start-hyperwm"
        )),
        "hyperde's log names the compositor command and the install root's start-hyperwm",
    );

    // The environment the session gave the compositor.
    // A bus address may carry the bus's `,guid=...`.
    let env_is = |name: &str, value: Option<&str>| {
        let got = environ_var(instance.pid, name);
        let ok = match (got.as_deref(), value) {
            (Some(got), Some(value)) if name == "DBUS_SESSION_BUS_ADDRESS" => same_bus(got, value),
            (got, value) => got == value,
        };
        (ok, got)
    };
    let settings = s.farm.settings_dir.display().to_string();
    let defaults = s.farm.defaults_dir.display().to_string();
    let settings_state = s.farm.settings_state.display().to_string();
    let bus = s.farm.bus_address();
    let system_bus = s.farm.system_bus.clone();
    let desktop = match mode {
        Mode::HyperDe => "HyperDE",
        Mode::Standalone => "HyperWM",
    };
    let shell_var = match mode {
        Mode::HyperDe => Some("hyper-shell"),
        Mode::Standalone => None,
    };
    for (name, value) in [
        ("HYPERDE_MODE", Some(mode.name())),
        ("HYPERDE_SHELL", shell_var),
        ("HYPERWM_HEADLESS_ONLY", Some("1")),
        ("DCONF_PROFILE", None),
        ("HYPERDE_CONFIG_DIR", Some(settings.as_str())),
        ("HYPERDE_DEFAULTS_DIR", Some(defaults.as_str())),
        ("HYPERDE_STATE_DIR", Some(settings_state.as_str())),
        ("DBUS_SESSION_BUS_ADDRESS", Some(bus.as_str())),
        ("DBUS_SYSTEM_BUS_ADDRESS", Some(system_bus.as_str())),
        ("XDG_CURRENT_DESKTOP", Some(desktop)),
        ("HYPERDE_ROOT", Some(root.as_str())),
    ] {
        let (ok, got) = env_is(name, value);
        ctx.check(
            ok,
            format!("compositor environment {name}: expected {value:?}, got {got:?}"),
        );
    }

    // The session bus HyperDE started.
    let bus_daemon = s.bus_daemon();
    ctx.check(
        bus_daemon.is_some() && s.farm.bus_path.exists(),
        format!("hyperde runs its own session bus at {bus}"),
    );

    // The request socket answers.
    let mut version = String::new();
    let answered = wait_until(Duration::from_secs(20), || {
        let out = s.hyperctl(&instance, &["-j", "version"]);
        version = out.text();
        out.code == 0 && serde_json::from_str::<serde_json::Value>(out.stdout.trim()).is_ok()
    });
    ctx.log(format!("hyperctl -j version: {version}"));
    ctx.require(answered, "the request socket answers hyperctl -j version")?;

    // An output to map windows on.
    let monitors = json_list(s, &instance, "monitors").unwrap_or_default();
    if monitors.is_empty() {
        let out = s.hyperctl(&instance, &["output", "create", "headless", OUTPUT_NAME]);
        ctx.log(format!(
            "no output at start; hyperctl output create headless {OUTPUT_NAME}: {}",
            out.text()
        ));
        let mut reply = String::new();
        let created = wait_until(Duration::from_secs(20), || {
            let out = s.hyperctl(&instance, &["-j", "monitors"]);
            reply = out.text();
            serde_json::from_str::<serde_json::Value>(out.stdout.trim())
                .ok()
                .and_then(|v| v.as_array().map(|m| !m.is_empty()))
                .unwrap_or(false)
        });
        ctx.require(
            created,
            format!("the compositor has an output (last hyperctl -j monitors: {reply:?})"),
        )?;
    } else {
        ctx.log(format!("outputs at start: {}", monitors.len()));
    }

    // The embedded shell.
    check_shell(ctx, s, &instance);

    // The event socket answers.
    let mut events = match EventLines::connect(&instance.event_socket()) {
        Ok(e) => {
            ctx.check(true, "the event socket accepts a connection");
            Some(e)
        }
        Err(e) => {
            ctx.check(false, format!("the event socket accepts a connection: {e}"));
            None
        }
    };

    // The Wayland socket answers, and a window maps.
    ctx.check(
        UnixStream::connect(instance.wayland_path()).is_ok(),
        format!(
            "the Wayland socket {} accepts a connection",
            instance.wayland_path().display()
        ),
    );
    let mut window = Client::spawn(
        &s.bins.test_window,
        &["--class", WINDOW_CLASS, "--title", WINDOW_CLASS],
        &[
            ("WAYLAND_DISPLAY".into(), instance.wayland_socket.clone()),
            (
                "XDG_RUNTIME_DIR".into(),
                env::runtime_dir().display().to_string(),
            ),
        ],
        ctx.sink(),
    )
    .map_err(|e| ctx.fail(format!("cannot start the test window: {e}")))?;
    let configured = window
        .wait_line("configure", env::scaled(Duration::from_secs(20)))
        .is_some();
    ctx.check(configured, "the test window is configured");
    let mapped = wait_until(Duration::from_secs(20), || {
        json_list(s, &instance, "clients").is_some_and(|clients| {
            clients.iter().any(|c| {
                c.get("class").and_then(|v| v.as_str()) == Some(WINDOW_CLASS)
                    && c.get("mapped").and_then(|v| v.as_bool()) == Some(true)
            })
        })
    });
    ctx.check(
        mapped,
        "hyperctl -j clients lists the test window as mapped",
    );
    if let Some(events) = events.as_mut() {
        let line = events.wait_for("openwindow>>", Duration::from_secs(10));
        ctx.check(
            line.as_ref().is_some_and(|l| l.contains(WINDOW_CLASS)),
            format!("the event socket reports the window: {line:?}"),
        );
    }
    match mode {
        Mode::HyperDe if s.bins.test_shell => {
            let seen = wait_until(Duration::from_secs(10), || {
                journal(s, &instance).lines().any(|l| {
                    l.contains(" window-opened ") && l.contains(&format!("class={WINDOW_CLASS}"))
                })
            });
            ctx.check(
                seen,
                "the embedded shell sees the window (journal: window-opened)",
            );
        }
        _ => {}
    }

    // A command HyperWM starts (`exec`; in a HyperDE session through
    // HyperDE's LaunchCommand) gets the environment of the compositor's
    // children: its instance and Wayland socket.
    let exec_report = s.farm.dir.join("exec.env");
    let command = format!(
        "printf '%s %s\\n' \"$WAYLAND_DISPLAY\" \"$HYPERWM_INSTANCE_SIGNATURE\" > '{}'",
        exec_report.display()
    );
    let dispatched = s.hyperctl(&instance, &["dispatch", "exec", &command]);
    ctx.log(format!("hyperctl dispatch exec: {}", dispatched.text()));
    let expected_exec = format!("{} {}", instance.wayland_socket, instance.signature);
    let mut exec_env = String::new();
    let exec_ok = wait_until(Duration::from_secs(10), || {
        exec_env = std::fs::read_to_string(&exec_report)
            .unwrap_or_default()
            .trim()
            .to_owned();
        exec_env == expected_exec
    });
    ctx.check(
        exec_ok,
        format!(
            "a command started with exec gets the compositor's environment: expected {expected_exec:?}, got {exec_env:?}"
        ),
    );

    // HyperWM reported its environment to HyperDE, and the service started
    // with the instance's environment.
    let reported = format!(
        "HyperWM instance {} reported its environment",
        instance.signature
    );
    ctx.check(
        wait_until(Duration::from_secs(30), || {
            s.hyperde_log().contains(&reported)
        }),
        "HyperWM reported its environment to hyperde (hyperde report-env)",
    );
    let expected_report = format!(
        "{} {} {}",
        instance.wayland_socket,
        instance.signature,
        mode.name()
    );
    let mut report = String::new();
    let started = wait_until(Duration::from_secs(30), || {
        report = std::fs::read_to_string(&s.farm.service_report)
            .unwrap_or_default()
            .trim()
            .to_owned();
        report == expected_report
    });
    ctx.check(
        started,
        format!("the service probe started with the instance's environment: expected {expected_report:?}, got {report:?}"),
    );

    // HyperDE's ctl answers.
    let ctl = s.hyperde(&["ctl"]);
    ctx.log(format!("hyperde ctl: {}", ctl.text()));
    ctx.check(
        ctl.code == 0 && ctl.stdout.contains("probe: running (pid "),
        "hyperde ctl answers and lists the service probe as running",
    );
    let ctl_one = s.hyperde(&["ctl", "probe", "status"]);
    ctx.check(
        ctl_one.code == 0 && ctl_one.stdout.starts_with("probe: running"),
        format!("hyperde ctl probe status: {}", ctl_one.text()),
    );

    // The session's packaged defaults (the mode overlay), and a user's value
    // over them.
    let default_value = int_option(s, &instance, DEFAULTS_PROBE_OPTION);
    ctx.check(
        default_value == Some(mode.default_probe_value()),
        format!(
            "{DEFAULTS_PROBE_OPTION} is the {} session's default: expected {}, got {default_value:?}",
            mode.name(),
            mode.default_probe_value()
        ),
    );
    let write = s
        .farm
        .write_user_hyperwm(&user_probe_statement(USER_PROBE_VALUE));
    ctx.check(
        write.is_ok(),
        format!("writing the user's hyperwm.lua: {write:?}"),
    );
    let mut user_value = None;
    let applied = wait_until(Duration::from_secs(15), || {
        user_value = int_option(s, &instance, DEFAULTS_PROBE_OPTION);
        user_value == Some(USER_PROBE_VALUE)
    });
    ctx.check(
        applied,
        format!("the user's value wins over the session's default: expected {USER_PROBE_VALUE}, got {user_value:?}"),
    );
    // Whatever the session bus activated (nothing is expected: it has no
    // activation files) ends with the session too.
    let activated = s.bus_activated();

    // Logout.
    let mut before: Vec<i32> = s.processes();
    before.extend(activated.iter().copied());
    before.extend(s.bus_activated());
    before.sort_unstable();
    before.dedup();
    ctx.log(format!(
        "session processes before logout: {:?}",
        describe(&before)
    ));
    window.send("quit");
    if window
        .wait_exit(env::scaled(Duration::from_secs(5)))
        .is_none()
    {
        ctx.log("the test window did not quit; killing it");
        window.kill();
    }
    drop(window);
    let logout = s.hyperde(&["logout", "--no-confirm"]);
    ctx.check(
        logout.code == 0,
        format!(
            "hyperde logout --no-confirm: exit {} {}",
            logout.code,
            logout.text()
        ),
    );
    let status = s.wait_exit(Duration::from_secs(40));
    ctx.require(
        status == Some(0),
        format!("hyperde ends with status 0 after logout: {status:?}"),
    )?;
    let mut survivors = Vec::new();
    wait_until(Duration::from_secs(10), || {
        procs::reap_children();
        survivors = before
            .iter()
            .copied()
            .filter(|p| procs::alive(*p))
            .collect();
        survivors.is_empty()
    });
    ctx.check(
        survivors.is_empty(),
        format!(
            "logout ended the compositor, the shell, the session bus and every child: survivors {:?}",
            describe(&survivors)
        ),
    );
    ctx.check(
        !instance.request_socket().exists() || !procs::alive(instance.pid),
        "the compositor is gone",
    );
    ctx.check(!socket.exists(), "hyperde removed its control socket");
    let foreign = foreign_marked_processes(&[]);
    ctx.check(
        foreign.is_empty(),
        format!("no process of this run is left (the runner's sweep would find {foreign:?})"),
    );
    Ok(())
}

/// The embedded shell: registered with its dispatchers in the HyperDE mode,
/// absent in the standalone mode.
fn check_shell(ctx: &mut Ctx, s: &Session, instance: &HyperWmInstance) {
    let echo = |s: &Session| {
        s.hyperctl(instance, &["dispatch", "testshell:echo", "session-check"])
            .stdout
            .trim()
            .to_owned()
    };
    match s.farm.mode {
        Mode::HyperDe if s.bins.test_shell => {
            let mut reply = String::new();
            let registered = wait_until(Duration::from_secs(20), || {
                reply = echo(s);
                reply == "ok"
            });
            ctx.check(
                registered,
                format!("the embedded shell's dispatcher answers (testshell:echo: {reply:?})"),
            );
            let journal = journal(s, instance);
            ctx.check(
                journal.lines().any(|l| {
                    l.starts_with("registered 0 name=acceptance-test-shell ")
                        && l.contains(&format!("signature={}", instance.signature))
                }),
                "the embedded shell registered with the compositor (journal: registered 0)",
            );
            ctx.check(
                journal
                    .lines()
                    .any(|l| l == "dispatch 0 testshell:echo session-check"),
                "the shell journaled the dispatcher call",
            );
        }
        Mode::HyperDe => {
            ctx.log("another shell than the test shell: its registration is not checked");
        }
        Mode::Standalone => {
            let reply = echo(s);
            ctx.check(
                reply != "ok",
                format!("no shell is embedded (testshell:echo: {reply:?})"),
            );
            ctx.check(
                journal(s, instance).is_empty(),
                "no shell journal in the standalone mode",
            );
        }
    }
}

/// Processes with their command lines, for the log.
fn describe(pids: &[i32]) -> Vec<String> {
    pids.iter()
        .map(|p| format!("{p} {}", procs::cmdline_of(*p)))
        .collect()
}
