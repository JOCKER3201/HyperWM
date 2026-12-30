// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The runner, `hyperwm-acceptance`:
//
//   build                  builds every member package (offline; failures
//                          are listed, the rest continue) and hyperctl from
//                          HyperWM's own manifest (offline, locked)
//   list                   lists the groups and their tests
//   run [options] [sel...] runs groups; a selector is group, group:suite or
//                          group:suite:test
//   sweep --run <id> | --all-own
//                          kills processes left over by a run
//
// Every group runs in its own private root target/r/<id> (short, because
// socket paths are limited to 108 bytes) with a fresh environment (env -i
// plus exactly the variables below; no session bus, no dconf), in a
// process group of its own; its processes carry HYPERWM_ACCEPTANCE_RUN=<id>,
// whose first four characters are the run id. After each group the runner
// kills the process group and sweeps every process of the user that carries
// the group's marker.

//! The runner (`hyperwm-acceptance`).

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::env;
use crate::procs;

const USAGE: &str = "usage: hyperwm-acceptance <command>

commands:
  build                    build every member package and hyperctl (offline)
  list                     list the groups and their tests
  run [--jobs N] [--timeout-scale F] [--group-timeout SECS] [--keep] [--no-render]
      [selector...]        run groups; selector: group, group:suite or group:suite:test;
                           --no-render makes the headless outputs buffer-less, so
                           tests that need rendering are skipped
  logs [run id]            print the log directory of a run (default: the latest
                           finished run)
  sweep --run <id> | --all-own [--include-live] [--dry-run]
                           kill processes left over by a run; --all-own kills the
                           processes of runs whose runner is gone and leaves runs
                           that are still going alone (--include-live kills those
                           too); --dry-run only lists what would be killed";

/// The runner's entry point; returns the exit code.
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("build") => build(),
        Some("list") => list(),
        Some("run") => run(&args[1..]),
        Some("sweep") => sweep(&args[1..]),
        Some("logs") => logs(&args[1..]),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

// ---------------------------------------------------------------------------
// build
// ---------------------------------------------------------------------------

/// The cargo to run: `$CARGO` (set when the runner itself runs through
/// cargo), else the system's `/usr/bin/cargo` when it exists (the system
/// toolchain links the proc-macro crates the compositor needs), else `cargo`
/// from PATH.
fn cargo() -> String {
    if let Some(c) = std::env::var("CARGO").ok().filter(|c| !c.is_empty()) {
        return c;
    }
    if Path::new("/usr/bin/cargo").exists() {
        return "/usr/bin/cargo".into();
    }
    "cargo".into()
}

/// The package a cargo failure line names: `error: could not compile
/// \`name\` (lib) due to ...` and `error: failed to run custom build command
/// for \`name 0.0.1 (path)\``.
fn failed_package(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("error: could not compile `")
        .or_else(|| line.strip_prefix("error: failed to run custom build command for `"))?;
    let name = rest.split('`').next()?;
    Some(name.split_whitespace().next()?.to_string())
}

/// The packages `build` builds: every acceptance package of the workspace
/// (named `hyperwm-acceptance*`) and the packages the harness drives
/// (`hyperctl`, the real `hyperwm`, and the session pieces the session group
/// starts: `hyperde` and `hyperwm-start`). `Err` when `cargo metadata` fails.
fn build_packages(ws: &Path) -> Result<Vec<String>, String> {
    let output = Command::new(cargo())
        .args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ])
        .current_dir(ws)
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let mut names: Vec<String> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["name"].as_str())
        .filter(|n| {
            n.starts_with("hyperwm-acceptance")
                || matches!(
                    *n,
                    "hyperwm-ctl" | "hyperwm-compositor" | "hyperde" | "hyperwm-start"
                )
        })
        .map(str::to_string)
        .collect();
    names.sort();
    Ok(names)
}

/// Builds the harness's packages of the workspace into the runner's target
/// directory in one cargo invocation (one feature resolution, so shared
/// dependencies are compiled once), keeps going past failures and returns the
/// packages cargo reported as failed. Cargo's own output is passed through to
/// stderr. `Err` when cargo could not run at all.
fn build_workspace(ws: &Path) -> Result<(bool, Vec<String>), String> {
    use std::io::BufRead;
    let mut command = Command::new(cargo());
    command
        .args(["build", "--offline", "--keep-going", "--target-dir"])
        .arg(env::build_target_dir());
    for package in build_packages(ws)? {
        command.args(["-p", &package]);
    }
    let mut child = command
        .current_dir(ws)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cargo build: {e}"))?;
    let mut failed: Vec<String> = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        for line in std::io::BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
        {
            eprintln!("{line}");
            if let Some(name) = failed_package(&line)
                && !failed.contains(&name)
            {
                failed.push(name);
            }
        }
    }
    let status = child.wait().map_err(|e| format!("cargo build: {e}"))?;
    failed.sort();
    Ok((status.success(), failed))
}

/// The binaries every run needs next to the runner.
const REQUIRED_BINARIES: &[&str] = &[
    "hyperwm",
    "hyperwm-acceptance-compositor-plain",
    "hyperwm-acceptance-compositor",
    "hyperwm-acceptance-shell-compositor",
    "hyperwm-test-window",
    "hyperwm-test-layer",
];

fn build() -> i32 {
    let ws = env::workspace_dir();
    let mut failed = Vec::new();
    println!(
        "== building the harness's packages and hyperctl into {} (offline)",
        env::build_target_dir().display()
    );
    match build_workspace(&ws) {
        Ok((true, _)) => {}
        Ok((false, packages)) => {
            if packages.is_empty() {
                failed.push("workspace (see the output above)".to_string());
            }
            failed.extend(packages);
        }
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    }
    // the layout every run relies on: all binaries in one directory
    let bin = env::bin_dir();
    let mut missing: Vec<String> = REQUIRED_BINARIES
        .iter()
        .filter(|b| !bin.join(b).is_file())
        .map(|b| b.to_string())
        .collect();
    if !env::hyperctl_path().is_file() {
        missing.push(format!("hyperctl ({})", env::hyperctl_path().display()));
    }
    let found = groups();
    println!(
        "== layout: {} group binaries in {}",
        found.len(),
        bin.display()
    );
    if !missing.is_empty() {
        println!("== layout: missing: {}", missing.join(", "));
        failed.extend(missing);
    }
    if failed.is_empty() {
        println!("== build: every package built");
        0
    } else {
        println!("== build: failed: {}", failed.join(", "));
        1
    }
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

/// The group binaries next to the runner: (group, path), sorted.
fn groups() -> Vec<(String, PathBuf)> {
    let dir = env::bin_dir();
    let prefix = "hyperwm-acceptance-group-";
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let group = name.strip_prefix(prefix)?.to_string();
                    if group.contains('.') || group.ends_with(".d") {
                        return None;
                    }
                    let meta = e.metadata().ok()?;
                    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                        return None;
                    }
                    Some((group, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn list() -> i32 {
    for (group, path) in groups() {
        println!("{group}");
        match Command::new(&path).arg("--list").output() {
            Ok(o) => {
                for line in String::from_utf8_lossy(&o.stdout).lines() {
                    println!("  {group}:{line}");
                }
            }
            Err(e) => println!("  (cannot list: {e})"),
        }
    }
    0
}

// ---------------------------------------------------------------------------
// run
// ---------------------------------------------------------------------------

/// Random lowercase letters and digits.
fn random_id(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = vec![0u8; len];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !ok {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            ^ u128::from(std::process::id());
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (seed >> (i * 7)) as u8;
        }
    }
    let mut out: String = bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect();
    // the id starts with a letter
    if let Some(first) = out.chars().next()
        && first.is_ascii_digit()
    {
        out.replace_range(0..1, "r");
    }
    out
}

/// A UTC timestamp `YYYYMMDD-HHMMSS`.
fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // civil date from days since 1970-01-01
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

/// The lavapipe ICD file.
fn lavapipe_icd() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir("/usr/share/vulkan/icd.d")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("lvp_icd") && n.ends_with(".json"))
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// The options of `run`.
struct RunOptions {
    jobs: usize,
    timeout_scale: f64,
    group_timeout: Duration,
    keep: bool,
    no_render: bool,
    selectors: Vec<String>,
}

fn parse_run_options(args: &[String]) -> Result<RunOptions, String> {
    let mut o = RunOptions {
        jobs: 2,
        timeout_scale: 1.0,
        group_timeout: Duration::from_secs(2700),
        keep: false,
        no_render: false,
        selectors: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--jobs" => {
                o.jobs = value("--jobs")?
                    .parse()
                    .map_err(|_| "bad --jobs".to_string())?;
                o.jobs = o.jobs.max(1);
            }
            "--timeout-scale" => {
                o.timeout_scale = value("--timeout-scale")?
                    .parse()
                    .map_err(|_| "bad --timeout-scale".to_string())?;
                if o.timeout_scale <= 0.0 || !o.timeout_scale.is_finite() {
                    return Err("bad --timeout-scale".into());
                }
            }
            "--group-timeout" => {
                let s: u64 = value("--group-timeout")?
                    .parse()
                    .map_err(|_| "bad --group-timeout".to_string())?;
                o.group_timeout = Duration::from_secs(s);
            }
            "--keep" => o.keep = true,
            "--no-render" => o.no_render = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s => o.selectors.push(s.to_string()),
        }
    }
    Ok(o)
}

/// One group to run.
struct Job {
    group: String,
    binary: PathBuf,
    filter: String,
    id: String,
}

/// The result of one group.
struct GroupOutcome {
    group: String,
    exit: Option<i32>,
    timed_out: bool,
    swept: Vec<(i32, String)>,
    duration: Duration,
}

/// Creates the private root of a job; returns its path.
fn make_root(id: &str) -> Result<PathBuf, String> {
    let root = env::private_roots_dir().join(id);
    // The longest socket below the root: the instance's event socket,
    // `x/hyperwm/_<10 digits>_<10 digits>/.socket2.sock` (47 bytes), plus a
    // margin of 4 bytes.
    let len = root.as_os_str().len() + "/x/hyperwm/_1798474660_1479487796/.socket2.sock".len() + 4;
    if len > 107 {
        return Err(format!(
            "the private root {} is too long for socket paths ({len} > 107 bytes)",
            root.display()
        ));
    }
    let _ = std::fs::remove_dir_all(&root);
    // hcfg, hdef and hstate are HyperDE's directories of the Lua settings
    // files (docs/CONFIG.md): the instances' `hyperwm.lua`, the packaged
    // defaults (an empty `hyperwm.lua`: the base configuration is
    // self-contained) and the state.
    for d in [
        "home", "config", "cache", "data", "state", "x", "hcfg", "hdef", "hstate",
    ] {
        std::fs::create_dir_all(root.join(d)).map_err(|e| format!("{}: {e}", root.display()))?;
    }
    std::fs::write(
        root.join("hdef").join("hyperwm.lua"),
        "-- the acceptance environment's packaged defaults: none\n",
    )
    .map_err(|e| format!("{e}"))?;
    std::fs::set_permissions(root.join("x"), std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{e}"))?;
    Ok(root)
}

/// Runs one group in its private environment.
fn run_job(
    job: &Job,
    run_id: &str,
    log_root: &Path,
    icd: &Path,
    o: &RunOptions,
) -> Result<GroupOutcome, String> {
    let root = make_root(&job.id)?;
    let log_dir = log_root.join(&job.group);
    std::fs::create_dir_all(&log_dir).map_err(|e| format!("{e}"))?;
    let bin = env::bin_dir();
    let p = |d: &str| root.join(d).display().to_string();
    let vars: Vec<(&str, String)> = vec![
        ("HOME", p("home")),
        ("XDG_CONFIG_HOME", p("config")),
        ("XDG_CACHE_HOME", p("cache")),
        ("XDG_DATA_HOME", p("data")),
        ("XDG_STATE_HOME", p("state")),
        ("XDG_RUNTIME_DIR", p("x")),
        // A system bus address that names a socket that does not exist, so
        // nothing in a group reaches the real system bus (the default address
        // would be /var/run/dbus/system_bus_socket).
        (
            env::DBUS_SYSTEM_BUS_ADDRESS,
            format!(
                "unix:path={}",
                root.join("x").join(env::NO_SYSTEM_BUS).display()
            ),
        ),
        (crate::config::CONFIG_DIR, p("hcfg")),
        ("HYPERDE_DEFAULTS_DIR", p("hdef")),
        ("HYPERDE_STATE_DIR", p("hstate")),
        ("PATH", format!("{}:/usr/bin:/bin", bin.display())),
        ("LANG", "C.UTF-8".into()),
        ("VK_DRIVER_FILES", icd.display().to_string()),
        ("VK_ICD_FILENAMES", icd.display().to_string()),
        ("VK_LOADER_LAYERS_DISABLE", "~implicit~".into()),
        ("HYPERWM_NO_CRASHREPORTER", "1".into()),
        ("HYPERWM_NO_SD_NOTIFY", "1".into()),
        ("HYPERWM_NO_SD_VARS", "1".into()),
        ("LIBSEAT_BACKEND", "noop".into()),
        (env::PRIVATE, "1".into()),
        (procs::RUN_MARKER, job.id.clone()),
        (env::BIN_DIR, bin.display().to_string()),
        (env::HYPERCTL, env::hyperctl_path().display().to_string()),
        (env::LOG_DIR, log_dir.display().to_string()),
        (env::FILTER, job.filter.clone()),
        (env::TIMEOUT_SCALE, o.timeout_scale.to_string()),
    ];
    let mut vars = vars;
    if o.no_render {
        // read by the compositor launcher: headless outputs get no buffers
        vars.push(("HYPERWM_ACCEPTANCE_RENDER", "0".into()));
    }
    let out = std::fs::File::create(log_dir.join("group.stdout")).map_err(|e| format!("{e}"))?;
    let err = std::fs::File::create(log_dir.join("group.stderr")).map_err(|e| format!("{e}"))?;
    let mut command = Command::new(&job.binary);
    command
        .env_clear()
        .envs(vars.iter().map(|(k, v)| (*k, v.as_str())))
        .current_dir(root.join("home"))
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    procs::child_setup(&mut command, true);
    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| format!("{}: {e}", job.binary.display()))?;
    let pgid = child.id() as i32;
    println!(
        "[{run_id}] {} started ({}, root {})",
        job.group,
        job.id,
        root.display()
    );
    let deadline = started + o.group_timeout;
    let mut timed_out = false;
    let exit = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {}
            Err(_) => break None,
        }
        if Instant::now() >= deadline {
            timed_out = true;
            procs::signal_group(pgid, libc::SIGTERM);
            let grace = Instant::now() + Duration::from_secs(2);
            while Instant::now() < grace {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            procs::signal_group(pgid, libc::SIGKILL);
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    procs::signal_group(pgid, libc::SIGKILL);
    let swept = procs::sweep_run(&job.id);
    if !o.keep {
        let _ = std::fs::remove_dir_all(&root);
    }
    Ok(GroupOutcome {
        group: job.group.clone(),
        exit,
        timed_out,
        swept,
        duration: started.elapsed(),
    })
}

/// Counts per status of a results.jsonl file, and the lines of the tests
/// that did not pass or skip.
fn read_results(path: &Path) -> (BTreeMap<String, usize>, Vec<String>) {
    let mut counts = BTreeMap::new();
    let mut bad = Vec::new();
    for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let status = v["status"].as_str().unwrap_or("?").to_string();
        *counts.entry(status.clone()).or_insert(0) += 1;
        if status != "pass" && status != "skip" {
            bad.push(format!(
                "{} {}:{}:{} - {}",
                status.to_uppercase(),
                v["group"].as_str().unwrap_or(""),
                v["suite"].as_str().unwrap_or(""),
                v["test"].as_str().unwrap_or(""),
                v["reason"].as_str().unwrap_or("")
            ));
        }
    }
    (counts, bad)
}

fn run(args: &[String]) -> i32 {
    let o = match parse_run_options(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return 2;
        }
    };
    let Some(icd) = lavapipe_icd() else {
        eprintln!("refusing to run: no lavapipe ICD (/usr/share/vulkan/icd.d/lvp_icd*.json)");
        return 2;
    };

    // selectors per group
    let available = groups();
    let mut wanted: Vec<(String, PathBuf, Vec<String>)> = Vec::new();
    if o.selectors.is_empty() {
        for (g, p) in &available {
            wanted.push((g.clone(), p.clone(), Vec::new()));
        }
    } else {
        for s in &o.selectors {
            let (g, rest) = match s.split_once(':') {
                Some((g, r)) => (g.to_string(), Some(r.to_string())),
                None => (s.clone(), None),
            };
            let Some((_, path)) = available.iter().find(|(name, _)| *name == g) else {
                eprintln!("unknown group {g:?} (build first; groups: {})", {
                    available
                        .iter()
                        .map(|(n, _)| n.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                });
                return 2;
            };
            match wanted.iter_mut().find(|(name, _, _)| *name == g) {
                Some((_, _, filters)) => {
                    if let Some(r) = rest {
                        if !filters.is_empty() {
                            filters.push(r);
                        }
                    } else {
                        filters.clear();
                    }
                }
                None => wanted.push((g, path.clone(), rest.into_iter().collect())),
            }
        }
    }
    if wanted.is_empty() {
        eprintln!(
            "no group binaries found in {} (run `hyperwm-acceptance build`)",
            env::bin_dir().display()
        );
        return 2;
    }

    let run_id = random_id(4);
    let log_root = env::workspace_dir()
        .join("target")
        .join("acceptance-logs")
        .join(format!("{}-{run_id}", stamp()));
    if let Err(e) = std::fs::create_dir_all(&log_root) {
        eprintln!("{}: {e}", log_root.display());
        return 2;
    }
    // `latest` is shared by every run; it is set when a run finishes. The
    // run id always finds its own directory in `by-id`.
    if let Some(logs_dir) = log_root.parent() {
        let by_id = logs_dir.join("by-id");
        let _ = std::fs::create_dir_all(&by_id);
        let _ = std::fs::remove_file(by_id.join(&run_id));
        let _ = std::os::unix::fs::symlink(&log_root, by_id.join(&run_id));
    }
    // the sweep leaves runs alone whose runner still lives
    let runner_file = env::private_roots_dir().join(format!("{run_id}.runner"));
    let me = std::process::id() as i32;
    let _ = std::fs::create_dir_all(env::private_roots_dir());
    let _ = std::fs::write(
        &runner_file,
        format!("{me} {}\n", procs::starttime_of(me).unwrap_or(0)),
    );
    println!("run id: {run_id}");
    println!("logs:   {}", log_root.display());

    let jobs: Vec<Job> = wanted
        .into_iter()
        .enumerate()
        .map(|(i, (group, binary, filters))| Job {
            group,
            binary,
            filter: filters.join(","),
            id: format!("{run_id}{}", base36(i)),
        })
        .collect();
    let queue = Arc::new(Mutex::new(
        jobs.into_iter().collect::<std::collections::VecDeque<_>>(),
    ));
    let outcomes = Arc::new(Mutex::new(Vec::<GroupOutcome>::new()));
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    std::thread::scope(|scope| {
        for _ in 0..o.jobs {
            let queue = queue.clone();
            let outcomes = outcomes.clone();
            let errors = errors.clone();
            let (o, log_root, icd, run_id) = (&o, &log_root, &icd, &run_id);
            scope.spawn(move || {
                loop {
                    let job = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                    let Some(job) = job else { break };
                    match run_job(&job, run_id, log_root, icd, o) {
                        Ok(outcome) => {
                            let (counts, _) =
                                read_results(&log_root.join(&outcome.group).join("results.jsonl"));
                            println!(
                                "[{run_id}] {} finished in {:.1} s: {}{}",
                                outcome.group,
                                outcome.duration.as_secs_f64(),
                                format_counts(&counts),
                                if outcome.timed_out {
                                    " (group timeout)"
                                } else {
                                    ""
                                }
                            );
                            outcomes
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(outcome);
                        }
                        Err(e) => {
                            println!("[{run_id}] {}: {e}", job.group);
                            errors
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(format!("{}: {e}", job.group));
                        }
                    }
                }
            });
        }
    });

    // the final sweep over every group of the run
    let mut leftover_ids: Vec<String> = procs::own_runs()
        .into_iter()
        .map(|(_, id)| id)
        .filter(|id| id.starts_with(&run_id))
        .collect();
    leftover_ids.sort();
    leftover_ids.dedup();
    let mut swept_final = Vec::new();
    for id in leftover_ids {
        swept_final.extend(procs::sweep_run(&id));
    }

    let mut outcomes = std::mem::take(&mut *outcomes.lock().unwrap_or_else(|e| e.into_inner()));
    outcomes.sort_by(|a, b| a.group.cmp(&b.group));
    let errors = std::mem::take(&mut *errors.lock().unwrap_or_else(|e| e.into_inner()));
    let mut summary = String::new();
    summary.push_str(&format!("run id: {run_id}\n"));
    summary.push_str(&format!(
        "timeout scale: {}, jobs: {}, group timeout: {} s\n\n",
        o.timeout_scale,
        o.jobs,
        o.group_timeout.as_secs()
    ));
    let mut total: BTreeMap<String, usize> = BTreeMap::new();
    let mut not_passed = Vec::new();
    let mut ok = errors.is_empty();
    for outcome in &outcomes {
        let (counts, bad) = read_results(&log_root.join(&outcome.group).join("results.jsonl"));
        for (k, v) in &counts {
            *total.entry(k.clone()).or_insert(0) += v;
        }
        summary.push_str(&format!(
            "{:24} {:>7.1} s  exit {:?}{}  {}\n",
            outcome.group,
            outcome.duration.as_secs_f64(),
            outcome.exit,
            if outcome.timed_out { " TIMEOUT" } else { "" },
            format_counts(&counts)
        ));
        if !outcome.swept.is_empty() {
            summary.push_str(&format!(
                "    warning: the sweep killed {} leftover process(es):\n",
                outcome.swept.len()
            ));
            for (pid, cmd) in &outcome.swept {
                summary.push_str(&format!("      {pid} {cmd}\n"));
            }
        }
        if outcome.exit != Some(0) || outcome.timed_out || !bad.is_empty() {
            ok = false;
        }
        not_passed.extend(bad);
    }
    summary.push_str(&format!("\ntotal: {}\n", format_counts(&total)));
    if !swept_final.is_empty() {
        summary.push_str(&format!(
            "warning: the final sweep killed {} process(es)\n",
            swept_final.len()
        ));
    }
    for e in &errors {
        summary.push_str(&format!("error: {e}\n"));
    }
    if !not_passed.is_empty() {
        summary.push_str("\nnot passed:\n");
        for l in &not_passed {
            summary.push_str(&format!("  {l}\n"));
        }
    }
    let _ = std::fs::write(log_root.join("summary.txt"), &summary);
    let _ = std::fs::remove_file(&runner_file);
    set_latest(&log_root);
    print!("\n{summary}");
    let _ = std::io::stdout().flush();
    if ok { 0 } else { 1 }
}

fn base36(mut n: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = vec![ALPHABET[n % 36]];
    n /= 36;
    out.push(ALPHABET[n % 36]);
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn format_counts(counts: &BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "no results".into();
    }
    counts
        .iter()
        .map(|(k, v)| format!("{k} {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Points `target/acceptance-logs/latest` at `log_root` (atomically, so
/// readers never see it missing; concurrent runs overwrite each other, the
/// last one to finish wins).
fn set_latest(log_root: &Path) {
    let Some(dir) = log_root.parent() else { return };
    let Some(name) = log_root.file_name() else {
        return;
    };
    let tmp = dir.join(format!(".latest.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    if std::os::unix::fs::symlink(name, &tmp).is_ok()
        && std::fs::rename(&tmp, dir.join("latest")).is_err()
    {
        let _ = std::fs::remove_file(&tmp);
    }
}

// ---------------------------------------------------------------------------
// logs
// ---------------------------------------------------------------------------

fn logs(args: &[String]) -> i32 {
    let dir = env::workspace_dir().join("target").join("acceptance-logs");
    let link = match args {
        [] => dir.join("latest"),
        [id] => dir.join("by-id").join(id),
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match link.canonicalize() {
        Ok(p) => {
            println!("{}", p.display());
            0
        }
        Err(_) => {
            eprintln!("no such run: {}", link.display());
            1
        }
    }
}

// ---------------------------------------------------------------------------
// sweep
// ---------------------------------------------------------------------------

/// The pid of the runner driving a run, when it is still alive: the one its
/// registration file (`target/r/<run id>.runner`) names, else (a runner
/// that did not register) a runner process among the ancestors of one of
/// the run's processes `pids`.
fn live_runner(run_id: &str, pids: &[i32]) -> Option<i32> {
    let registered =
        std::fs::read_to_string(env::private_roots_dir().join(format!("{run_id}.runner")))
            .ok()
            .and_then(|text| {
                let mut fields = text.split_whitespace();
                let pid: i32 = fields.next()?.parse().ok()?;
                let start: u64 = fields.next()?.parse().ok()?;
                (procs::alive(pid) && procs::starttime_of(pid) == Some(start)).then_some(pid)
            });
    if registered.is_some() {
        return registered;
    }
    pids.iter()
        .copied()
        .find(|p| procs::has_runner_ancestor(*p))
        .and_then(procs::ppid_of)
}

fn sweep(args: &[String]) -> i32 {
    let mut include_live = false;
    let mut dry_run = false;
    let mut mode: Option<Option<String>> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--run" => match it.next() {
                Some(id) => mode = Some(Some(id.clone())),
                None => {
                    eprintln!("{USAGE}");
                    return 2;
                }
            },
            "--all-own" => mode = Some(None),
            "--include-live" => include_live = true,
            "--dry-run" => dry_run = true,
            _ => {
                eprintln!("{USAGE}");
                return 2;
            }
        }
    }
    let Some(mode) = mode else {
        eprintln!("{USAGE}");
        return 2;
    };
    let own = procs::own_runs();
    let mut ids: Vec<String> = match &mode {
        Some(id) => own
            .iter()
            .map(|(_, r)| r.clone())
            .filter(|r| r.starts_with(id.as_str()))
            .collect(),
        None => own.iter().map(|(_, r)| r.clone()).collect(),
    };
    ids.sort();
    ids.dedup();
    let mut killed = 0;
    for id in ids {
        // `--all-own` leaves runs alone that a live runner still drives
        if mode.is_none() && !include_live {
            let run = id.chars().take(4).collect::<String>();
            let pids: Vec<i32> = own
                .iter()
                .filter(|(_, r)| r.starts_with(&run))
                .map(|(p, _)| *p)
                .collect();
            if let Some(pid) = live_runner(&run, &pids) {
                println!("skipped {id}: its runner (pid {pid}) is still going");
                continue;
            }
        }
        if dry_run {
            for (pid, r) in &own {
                if *r == id {
                    println!("would kill {pid} ({id}): {}", procs::cmdline_of(*pid));
                    killed += 1;
                }
            }
            continue;
        }
        for (pid, cmd) in procs::sweep_run(&id) {
            println!("killed {pid} ({id}): {cmd}");
            killed += 1;
        }
    }
    println!(
        "{killed} process(es) {}",
        if dry_run { "would be killed" } else { "killed" }
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_packages_from_cargo_output() {
        assert_eq!(
            failed_package(
                "error: could not compile `hyperwm-acceptance-suites-ipc` (lib) due to 2 previous errors"
            ),
            Some("hyperwm-acceptance-suites-ipc".to_string())
        );
        assert_eq!(
            failed_package("error: failed to run custom build command for `libfoo v1.0.0 (/x)`"),
            Some("libfoo".to_string())
        );
        assert_eq!(
            failed_package("warning: build failed, waiting for other jobs"),
            None
        );
    }

    #[test]
    fn this_process_is_a_live_runner_by_its_start_time() {
        let me = std::process::id() as i32;
        let start = procs::starttime_of(me).expect("start time");
        assert!(procs::alive(me));
        assert_eq!(procs::starttime_of(me), Some(start));
        // a recycled pid would have another start time
        assert_ne!(procs::starttime_of(me), Some(start + 1));
    }
}
