// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// One compositor instance of a suite: started on the headless backend in the
// group's private environment, configured through its Lua files, driven over its
// request and event sockets, and stopped (`dispatch exit`, then SIGTERM,
// then SIGKILL) when the suite ends or the instance is dropped.
//
// The helpers follow the integration suite the harness is written from:
// windows are counted by `focusHistoryID: ` in `clients`, layers by
// `namespace: ` in `layers`; spawning a window waits until the count
// changes (5 s); killing windows uses `killwindow address:0x<hex>`; the
// cleanup before each test kills windows and layers, restores the
// configuration, reloads, goes to workspace 1 and puts the cursor at
// 960,540.

//! Compositor instances.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client::Client;
use crate::config::Config;
use crate::env;
use crate::log::LogSink;
use crate::text;

/// Which compositor binary an instance runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositorKind {
    /// `hyperwm-acceptance-compositor`: the compositor with the probe (the
    /// IPC request `probe` and test input devices). Falls back to `Plain`
    /// with a warning when the binary is missing.
    Probe,
    /// The compositor alone: the real `hyperwm` binary started with
    /// `HYPERWM_HEADLESS_ONLY=1` ([`env::plain_uses_hyperwm`]), else the
    /// launcher `hyperwm-acceptance-compositor-plain`.
    Plain,
    /// `hyperwm-acceptance-shell-compositor`: the compositor with the test
    /// shell embedded (and the probe).
    Shell,
}

impl CompositorKind {
    /// The binary's file name.
    pub fn binary(self) -> &'static str {
        match self {
            CompositorKind::Probe => "hyperwm-acceptance-compositor",
            CompositorKind::Plain if env::plain_uses_hyperwm() => "hyperwm",
            CompositorKind::Plain => "hyperwm-acceptance-compositor-plain",
            CompositorKind::Shell => "hyperwm-acceptance-shell-compositor",
        }
    }
}

/// How a suite's instance is started.
#[derive(Clone, Debug)]
pub struct InstanceOptions {
    /// The compositor binary.
    pub compositor: CompositorKind,
    /// Options on top of the base configuration: (classic option name,
    /// classic value).
    pub config: Vec<(String, String)>,
    /// Headless outputs created right after the start (`output create
    /// headless <name>`).
    pub create_outputs: Vec<String>,
    /// How long the start may take (scaled by the timeout scale).
    pub startup_timeout: Duration,
}

impl Default for InstanceOptions {
    fn default() -> Self {
        InstanceOptions {
            compositor: CompositorKind::Probe,
            config: Vec::new(),
            create_outputs: vec!["HEADLESS-2".to_string()],
            startup_timeout: Duration::from_secs(20),
        }
    }
}

/// What a command printed.
#[derive(Clone, Debug, Default)]
pub struct CommandOutput {
    /// The exit code (-1 when killed by a signal or not started).
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Where the next instance writes its compositor output (set by the group
/// per suite).
static OUTPUT_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Numbers instances, scratch directories and output files.
static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Sets the directory the next instances write their compositor output to.
pub fn set_output_dir(dir: Option<PathBuf>) {
    *OUTPUT_DIR.lock().unwrap_or_else(|e| e.into_inner()) = dir;
}

fn output_dir() -> PathBuf {
    OUTPUT_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| env::private_root().join("logs"))
}

/// A running compositor.
pub struct Instance {
    options: InstanceOptions,
    kind: CompositorKind,
    number: u32,
    child: Option<Child>,
    pid: Arc<AtomicI32>,
    aborted: Arc<AtomicBool>,
    signature: String,
    wayland_display: String,
    runtime_dir: PathBuf,
    scratch: PathBuf,
    config: Config,
    log: LogSink,
    render: bool,
    probe: bool,
    stdout_path: PathBuf,
    stderr_path: PathBuf,
}

/// Waits until `cond` holds, polling every 50 ms; false at the timeout.
fn poll(timeout: Duration, aborted: &AtomicBool, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if aborted.load(Ordering::SeqCst) {
            return false;
        }
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Instance {
    /// Starts a compositor with `options` in the private environment.
    pub fn start(options: InstanceOptions) -> Result<Instance, String> {
        Self::start_with_log(options, LogSink::default())
    }

    /// Starts a compositor that logs into `log`.
    pub fn start_with_log(options: InstanceOptions, log: LogSink) -> Result<Instance, String> {
        env::check_private()?;
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let bin = env::bin_dir();

        let mut kind = options.compositor;
        if !bin.join(kind.binary()).exists() && kind == CompositorKind::Probe {
            log.line(format!(
                "warning: {} is missing; using {}",
                kind.binary(),
                CompositorKind::Plain.binary()
            ));
            kind = CompositorKind::Plain;
        }
        let binary = bin.join(kind.binary());
        if !binary.exists() {
            return Err(format!("{} is missing", binary.display()));
        }

        let runtime_dir = env::runtime_dir();
        let scratch = env::private_root().join(format!("s{number}"));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).map_err(|e| format!("scratch directory: {e}"))?;

        let config = Config::new(&options.config, log.clone())?;
        config.write_initial()?;

        let out_dir = output_dir();
        let _ = std::fs::create_dir_all(&out_dir);
        let stdout_path = out_dir.join(format!("compositor-{number}.stdout"));
        let stderr_path = out_dir.join(format!("compositor-{number}.stderr"));
        let stdout = std::fs::File::create(&stdout_path).map_err(|e| format!("{e}"))?;
        let stderr = std::fs::File::create(&stderr_path).map_err(|e| format!("{e}"))?;

        let mut command = Command::new(&binary);
        if kind == CompositorKind::Plain && env::plain_uses_hyperwm() {
            // the real compositor, on the headless backend alone
            command.env(env::HEADLESS_ONLY, "1");
        }
        command
            .env(env::SCRATCH, &scratch)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        crate::procs::child_setup(&mut command, false);
        let started = Instant::now();
        let child = command
            .spawn()
            .map_err(|e| format!("{}: {e}", binary.display()))?;
        let pid = child.id() as i32;
        log.line(format!(
            "instance {number}: {} started, pid {pid}",
            kind.binary()
        ));

        let mut instance = Instance {
            options: options.clone(),
            kind,
            number,
            child: Some(child),
            pid: Arc::new(AtomicI32::new(pid)),
            aborted: Arc::new(AtomicBool::new(false)),
            signature: String::new(),
            wayland_display: String::new(),
            runtime_dir: runtime_dir.clone(),
            scratch,
            config,
            log: log.clone(),
            render: false,
            probe: false,
            stdout_path,
            stderr_path,
        };

        // the lock file of this pid appears once the sockets exist
        let timeout = env::scaled(options.startup_timeout);
        let ctl_env = hyperwm_ctl::Environment {
            xdg_runtime_dir: Some(runtime_dir.clone().into_os_string()),
            instance_signature: None,
            // SAFETY: getuid(2) cannot fail.
            uid: unsafe { libc::getuid() },
        };
        let deadline = started + timeout;
        loop {
            if let Some(found) = hyperwm_ctl::instances(&ctl_env)
                .into_iter()
                .find(|i| i.pid == pid as u64)
            {
                instance.signature = found.id;
                instance.wayland_display = found.wl_socket;
                break;
            }
            if !instance.alive() {
                if let Some(refusal) = instance.render_refusal() {
                    return Err(refusal);
                }
                return Err(format!(
                    "the compositor exited during startup; stderr:\n{}",
                    instance.stderr_tail(40)
                ));
            }
            if Instant::now() >= deadline {
                if let Some(refusal) = instance.render_refusal() {
                    return Err(refusal);
                }
                return Err(format!(
                    "the compositor did not create its instance within {timeout:?}; stderr:\n{}",
                    instance.stderr_tail(40)
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let ok = poll(
            deadline.saturating_duration_since(Instant::now()),
            &instance.aborted,
            || !instance.request_quiet("version").is_empty(),
        );
        if !ok {
            return Err(format!(
                "the compositor does not answer requests; stderr:\n{}",
                instance.stderr_tail(40)
            ));
        }
        instance
            .config
            .set_target(runtime_dir, instance.signature.clone());

        if let Some(refusal) = instance.render_refusal() {
            return Err(refusal);
        }
        let stdout_text = std::fs::read_to_string(&instance.stdout_path).unwrap_or_default();
        // the real compositor prints no render line: its headless outputs
        // render (`plain_uses_hyperwm` is false when rendering is switched off)
        instance.render = stdout_text.contains("acceptance: render=1")
            || (kind == CompositorKind::Plain && env::plain_uses_hyperwm());
        if stdout_text.contains("acceptance: outputs=0") && !options.create_outputs.is_empty() {
            return Err(
                "the compositor cannot create outputs: lavapipe cannot export buffers \
                 for headless outputs (it printed `acceptance: outputs=0`)"
                    .into(),
            );
        }
        instance.probe =
            kind != CompositorKind::Plain && instance.request_quiet("probe ping") == "ok";

        for name in &options.create_outputs {
            let reply = instance.request(&format!("output create headless {name}"));
            if reply != "ok" && reply != "Name already taken" {
                return Err(format!("output create headless {name}: {reply:?}"));
            }
            let found = poll(env::wait_timeout(), &instance.aborted, || {
                instance
                    .request_quiet("monitors all")
                    .contains(&format!("Monitor {name} "))
            });
            if !found {
                log.line(format!("output {name} did not appear in `monitors all`"));
            }
        }
        let errors = instance.config.errors();
        if !errors.trim().is_empty() {
            log.line(format!("configerrors after start:\n{errors}"));
        }
        log.line(format!(
            "instance {number}: ready after {:?} (signature {}, display {}, render={}, probe={})",
            started.elapsed(),
            instance.signature,
            instance.wayland_display,
            u8::from(instance.render),
            u8::from(instance.probe)
        ));
        Ok(instance)
    }

    /// Starts a new instance with the same options and log (after a crash
    /// or a timeout).
    pub fn restart(&mut self) -> Result<(), String> {
        self.shutdown();
        let fresh = Instance::start_with_log(self.options.clone(), self.log.clone())?;
        *self = fresh;
        Ok(())
    }

    /// The options the instance was started with.
    pub fn options(&self) -> &InstanceOptions {
        &self.options
    }

    /// The compositor binary actually running.
    pub fn kind(&self) -> CompositorKind {
        self.kind
    }

    /// The instance's sequence number in this group.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// The compositor's pid.
    pub fn pid(&self) -> i32 {
        self.pid.load(Ordering::SeqCst)
    }

    /// The instance signature (the IPC directory's name).
    pub fn signature(&self) -> &str {
        &self.signature
    }

    /// The Wayland socket name (relative to the runtime directory).
    pub fn wayland_display(&self) -> &str {
        &self.wayland_display
    }

    /// The private XDG runtime directory.
    pub fn runtime_dir(&self) -> &Path {
        &self.runtime_dir
    }

    /// The instance's IPC directory.
    pub fn instance_dir(&self) -> PathBuf {
        self.runtime_dir.join("hyperwm").join(&self.signature)
    }

    /// The compositor's log file.
    pub fn log_path(&self) -> PathBuf {
        self.instance_dir().join("hyperwm.log")
    }

    /// The compositor's stdout and stderr files.
    pub fn output_paths(&self) -> (PathBuf, PathBuf) {
        (self.stdout_path.clone(), self.stderr_path.clone())
    }

    /// The instance's private scratch directory (also
    /// `$HYPERWM_ACCEPTANCE_SCRATCH` in the compositor and its children).
    pub fn scratch_dir(&self) -> &Path {
        &self.scratch
    }

    /// The test log this instance writes to.
    pub fn log_sink(&self) -> LogSink {
        self.log.clone()
    }

    /// Whether headless outputs render frames.
    pub fn render_available(&self) -> bool {
        self.render
    }

    /// Whether the probe answers (`probe ping`).
    pub fn has_probe(&self) -> bool {
        self.probe
    }

    /// The configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The flag the watchdog sets when it killed the compositor.
    pub fn abort_flag(&self) -> Arc<AtomicBool> {
        self.aborted.clone()
    }

    /// The pid cell the watchdog reads.
    pub fn pid_cell(&self) -> Arc<AtomicI32> {
        self.pid.clone()
    }

    /// Whether the watchdog killed the compositor.
    pub fn aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    /// Whether the compositor still runs.
    pub fn alive(&self) -> bool {
        let pid = self.pid();
        pid > 0 && crate::procs::alive(pid)
    }

    /// The last `n` lines of the compositor's stderr.
    /// A clear refusal when the real compositor's log says no Vulkan device
    /// can allocate buffers for headless outputs (its render guard), so a
    /// host without such a device fails every group with one readable
    /// reason instead of confusing test failures. `None` otherwise.
    fn render_refusal(&self) -> Option<String> {
        if self.kind != CompositorKind::Plain || !env::plain_uses_hyperwm() {
            return None;
        }
        const MARKERS: [&str; 2] = [
            "no Vulkan device can allocate buffers for headless outputs",
            "Cannot create the headless allocator",
        ];
        [&self.stdout_path, &self.stderr_path]
            .into_iter()
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .flat_map(|text| text.lines().map(str::to_owned).collect::<Vec<_>>())
            .find(|line| MARKERS.iter().any(|m| line.contains(m)))
            .map(|line| {
                format!(
                    "cannot render: the compositor cannot create headless outputs \
                     (needs a Vulkan device that exports linear images, such as \
                     lavapipe): {}",
                    line.trim()
                )
            })
    }

    pub fn stderr_tail(&self, n: usize) -> String {
        let text = std::fs::read_to_string(&self.stderr_path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(n)..].join("\n")
    }

    /// The live log: the compositor's stdout, where the base configuration
    /// (`debug:enable_stdout_logs`) makes it write every log line and flush
    /// it at once. The log file `hyperwm.log` holds the same lines but is
    /// buffered, so waits for a log line read this file instead.
    pub fn live_log_path(&self) -> PathBuf {
        self.stdout_path.clone()
    }

    /// The size of the live log (to cut a test's slice, or to wait for lines
    /// written after a step).
    pub fn log_offset(&self) -> u64 {
        std::fs::metadata(self.live_log_path())
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// The live log from `offset` to its end.
    pub fn log_since(&self, offset: u64) -> String {
        let Ok(mut f) = std::fs::File::open(self.live_log_path()) else {
            return String::new();
        };
        if f.seek(SeekFrom::Start(offset)).is_err() {
            return String::new();
        }
        let mut buf = Vec::new();
        let _ = f.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn request_quiet(&self, request: &str) -> String {
        if self.aborted() || self.signature.is_empty() {
            return String::new();
        }
        hyperwm_ctl::request_at(&self.runtime_dir, &self.signature, request).unwrap_or_default()
    }

    /// One request on the request socket; the reply, or `""` (with a log
    /// line) when the exchange failed.
    pub fn request(&self, request: &str) -> String {
        if self.aborted() {
            return String::new();
        }
        match hyperwm_ctl::request_at(&self.runtime_dir, &self.signature, request) {
            Ok(reply) => reply,
            Err(e) => {
                self.log.line(format!("IPC error on {request:?}: {e:?}"));
                String::new()
            }
        }
    }

    /// `j/<request>` parsed as JSON; `Null` when the request or the parse
    /// failed.
    pub fn request_json(&self, request: &str) -> crate::Json {
        let reply = self.request(&format!("j/{request}"));
        match serde_json::from_str(&reply) {
            Ok(v) => v,
            Err(e) => {
                if !reply.is_empty() {
                    self.log.line(format!(
                        "JSON error on j/{request}: {e}; reply: {}",
                        reply.chars().take(400).collect::<String>()
                    ));
                }
                crate::Json::Null
            }
        }
    }

    /// `dispatch <arg>`.
    pub fn dispatch(&self, arg: &str) -> String {
        self.request(&format!("dispatch {arg}"))
    }

    /// `probe <arg>` (the probe compositor's request).
    pub fn probe(&self, arg: &str) -> String {
        self.request(&format!("probe {arg}"))
    }

    /// Runs the hyperctl binary with `args` against this instance.
    pub fn hyperctl(&self, args: &[&str]) -> CommandOutput {
        let path = env::hyperctl_path();
        let out = Command::new(&path)
            .args(args)
            .env("HYPERWM_INSTANCE_SIGNATURE", &self.signature)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(o) => CommandOutput {
                status: o.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
            },
            Err(e) => {
                self.log.line(format!("hyperctl ({}): {e}", path.display()));
                CommandOutput {
                    status: -1,
                    stdout: String::new(),
                    stderr: e.to_string(),
                }
            }
        }
    }

    /// A connection to the event socket.
    pub fn events(&self) -> std::io::Result<hyperwm_ctl::events::EventStream> {
        hyperwm_ctl::events::EventStream::connect(&self.instance_dir().join(".socket2.sock"))
    }

    /// The variables a client of this instance needs.
    pub fn client_env(&self) -> Vec<(String, String)> {
        vec![
            ("WAYLAND_DISPLAY".into(), self.wayland_display.clone()),
            (
                "XDG_RUNTIME_DIR".into(),
                self.runtime_dir.display().to_string(),
            ),
            ("HYPERWM_INSTANCE_SIGNATURE".into(), self.signature.clone()),
            (env::SCRATCH.into(), self.scratch.display().to_string()),
        ]
    }

    /// Starts a client binary (a name in the bin directory or a path).
    pub fn spawn_client(&self, binary: &str, args: &[&str]) -> std::io::Result<Client> {
        let path = if binary.contains('/') {
            PathBuf::from(binary)
        } else {
            env::bin_dir().join(binary)
        };
        Client::spawn(&path, args, &self.client_env(), self.log.clone())
    }

    /// Starts `hyperwm-test-window --class <class> <args>` and waits until
    /// the window count changes (5 s); `None` when the client exited or
    /// nothing appeared.
    pub fn spawn_window(&self, class: &str, args: &[&str]) -> Option<Client> {
        let before = self.window_count();
        let mut all: Vec<&str> = Vec::new();
        if !class.is_empty() {
            all.push("--class");
            all.push(class);
        }
        all.extend_from_slice(args);
        let mut client = match self.spawn_client("hyperwm-test-window", &all) {
            Ok(c) => c,
            Err(e) => {
                self.log.line(format!("hyperwm-test-window: {e}"));
                return None;
            }
        };
        std::thread::sleep(Duration::from_millis(10));
        let appeared = poll(env::wait_timeout(), &self.aborted, || {
            !crate::procs::alive(client.pid()) || self.window_count() != before
        });
        if !appeared || !client.alive() {
            self.log.line(format!(
                "spawn_window {class:?}: no window appeared (count stays {before})"
            ));
            return None;
        }
        Some(client)
    }

    /// Starts `hyperwm-test-layer --namespace <ns> <args>` and waits until
    /// `layers` names its pid (5 s).
    pub fn spawn_layer(&self, namespace: &str, args: &[&str]) -> Option<Client> {
        let mut all: Vec<&str> = Vec::new();
        if !namespace.is_empty() {
            all.push("--namespace");
            all.push(namespace);
        }
        all.extend_from_slice(args);
        let mut client = match self.spawn_client("hyperwm-test-layer", &all) {
            Ok(c) => c,
            Err(e) => {
                self.log.line(format!("hyperwm-test-layer: {e}"));
                return None;
            }
        };
        std::thread::sleep(Duration::from_millis(10));
        let needle = format!("pid: {}\n", client.pid());
        let appeared = poll(env::wait_timeout(), &self.aborted, || {
            !crate::procs::alive(client.pid()) || self.request_quiet("layers").contains(&needle)
        });
        if !appeared || !client.alive() {
            self.log.line(format!(
                "spawn_layer {namespace:?}: no layer surface appeared"
            ));
            return None;
        }
        Some(client)
    }

    /// The number of windows (`focusHistoryID: ` in `clients`).
    pub fn window_count(&self) -> usize {
        text::count(&self.request("clients"), "focusHistoryID: ")
    }

    /// The number of layer surfaces (`namespace: ` in `layers`).
    pub fn layer_count(&self) -> usize {
        text::count(&self.request("layers"), "namespace: ")
    }

    /// Waits (5 s) until there are `n` windows.
    pub fn wait_until_windows(&self, n: usize) -> bool {
        let ok = poll(env::wait_timeout(), &self.aborted, || {
            self.window_count() == n
        });
        if !ok {
            self.log.line(format!(
                "timed out waiting for {n} windows (have {})",
                self.window_count()
            ));
        }
        ok
    }

    /// Waits (5 s) until there are `n` layer surfaces.
    pub fn wait_until_layers(&self, n: usize) -> bool {
        let ok = poll(env::wait_timeout(), &self.aborted, || {
            self.layer_count() == n
        });
        if !ok {
            self.log.line(format!(
                "timed out waiting for {n} layers (have {})",
                self.layer_count()
            ));
        }
        ok
    }

    /// Waits until `cond` holds, polling every 50 ms (the timeout is
    /// scaled).
    pub fn wait_for(&self, timeout: Duration, cond: impl FnMut() -> bool) -> bool {
        poll(env::scaled(timeout), &self.aborted, cond)
    }

    /// Kills every window (`killwindow address:0x<hex>`) and waits until
    /// none is left.
    pub fn kill_all_windows(&self) -> bool {
        for addr in text::window_addresses(&self.request("clients")) {
            self.dispatch(&format!("killwindow address:0x{addr}"));
        }
        let ok = poll(env::wait_timeout(), &self.aborted, || {
            self.window_count() == 0
        });
        if !ok {
            self.log.line("timed out waiting for windows to close");
        }
        ok
    }

    /// Sends SIGTERM to every layer surface's process that belongs to this
    /// run (its environment carries this run's marker) and waits until no
    /// layer surface is left.
    pub fn kill_all_layers(&self) -> bool {
        let run = env::run_id();
        let reply = self.request("layers");
        for part in reply.split("pid: ").skip(1) {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            let Ok(pid) = digits.parse::<i32>() else {
                continue;
            };
            if pid > 0 && !run.is_empty() && crate::procs::carries_run(pid, &run) {
                crate::procs::signal(pid, libc::SIGTERM);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let ok = poll(env::wait_timeout(), &self.aborted, || {
            self.layer_count() == 0
        });
        if !ok {
            self.log.line("timed out waiting for layers to close");
        }
        ok
    }

    /// `rounds` `version` requests (lets queued work run).
    pub fn sync(&self, rounds: usize) {
        for _ in 0..rounds {
            self.request("version");
        }
    }

    /// The cleanup before each test: kill windows and layers, restore the
    /// configuration and reload, workspace 1, cursor at 960,540.
    pub fn reset(&self) -> Result<(), String> {
        let mut problems = Vec::new();
        if !self.alive() {
            return Err("the compositor is not running".into());
        }
        if !self.kill_all_windows() {
            problems.push("failed to kill all windows".to_string());
        }
        if !self.kill_all_layers() {
            problems.push("failed to kill all layers".to_string());
        }
        if let Err(e) = self.config.reset_to_base() {
            problems.push(format!("failed to restore the configuration: {e}"));
        }
        // the watcher reloads the restored files by itself; the next test
        // starts after that reload
        self.config.settle();
        let reload = self.request("reload");
        if reload != "ok" {
            problems.push(format!("reload replied {reload:?}"));
        }
        if !self.request("activeworkspace").contains("workspace 1 (1)") {
            let r = self.dispatch("workspace 1");
            if r != "ok" {
                problems.push(format!("workspace 1 replied {r:?}"));
            }
        }
        let r = self.dispatch("movecursor 960 540");
        if r != "ok" {
            problems.push(format!("movecursor 960 540 replied {r:?}"));
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }

    /// Stops the compositor: `dispatch exit` (5 s), SIGTERM (2 s), SIGKILL.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let pid = child.id() as i32;
        let exited = |child: &mut Child, timeout: Duration| {
            let deadline = Instant::now() + timeout;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => return true,
                    Ok(None) => {}
                    Err(_) => return !crate::procs::alive(pid),
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        if crate::procs::alive(pid) {
            if !self.aborted() {
                let _ =
                    hyperwm_ctl::request_at(&self.runtime_dir, &self.signature, "dispatch exit");
            }
            if !exited(&mut child, Duration::from_secs(5)) {
                self.log
                    .line("compositor did not exit after `dispatch exit`; SIGTERM");
                crate::procs::signal(pid, libc::SIGTERM);
                if !exited(&mut child, Duration::from_secs(2)) {
                    self.log
                        .line("compositor did not exit after SIGTERM; SIGKILL");
                    let _ = child.kill();
                }
            }
        }
        let _ = child.wait();
        self.pid.store(0, Ordering::SeqCst);
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.shutdown();
    }
}
