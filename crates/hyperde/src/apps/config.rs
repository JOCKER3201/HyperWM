// The settings of HyperDE's background apps
// (docs/BACKGROUND.md sections 3.3 to 3.6, 3.10 and 7). Values the document
// proposes are the defaults; where it proposes none (the open points), the
// default is the conservative choice named beside the field.
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! The background apps' configuration.

use std::path::PathBuf;
use std::time::Duration;

/// Where the kernel's files are. Production uses the real roots; tests
/// point every root at a fake tree under their target directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelRoots {
    /// The cgroup v2 mount (`/sys/fs/cgroup`).
    pub cgroup_mount: PathBuf,
    /// procfs (`/proc`): `<pid>/cgroup`, `<pid>/stat`, `<pid>/exe`,
    /// `<pid>/oom_score_adj`, `<pid>/ns/pid`, `pressure/memory`.
    pub proc_root: PathBuf,
    /// sysfs (`/sys`): `block/zram0/disksize` and `mm_stat`.
    pub sys_root: PathBuf,
}

impl Default for KernelRoots {
    fn default() -> KernelRoots {
        KernelRoots {
            cgroup_mount: PathBuf::from("/sys/fs/cgroup"),
            proc_root: PathBuf::from("/proc"),
            sys_root: PathBuf::from("/sys"),
        }
    }
}

/// The background apps' configuration: the `apps` section of HyperDE's
/// configuration file (hyperde-session reads it into this structure), with
/// the defaults below.
#[derive(Clone, Debug, PartialEq)]
pub struct AppsConfig {
    /// The kernel's files.
    pub roots: KernelRoots,
    /// The delegated cgroup subtree HyperDE manages, as a path below the
    /// cgroup mount (`/user.slice/...`); `None`: HyperDE's own cgroup at
    /// start (docs/BACKGROUND.md section 7, "Expected constraints": the
    /// privileged setup delegates it).
    pub cgroup_root: Option<PathBuf>,
    /// The session's runtime directory (`$XDG_RUNTIME_DIR`): saved states
    /// live in `hyperde/app-state/` below it and are cleared when the
    /// session ends.
    pub runtime_dir: PathBuf,
    /// `$XDG_STATE_HOME`: states an app asks to keep across reboots live in
    /// `hyperde/app-state/` below it.
    pub state_home: PathBuf,
    /// The XDG data directories, `$XDG_DATA_HOME` first: desktop entries
    /// are looked up in `applications/` below each.
    pub data_dirs: Vec<PathBuf>,
    /// The terminal emulator that runs `Terminal=true` entries: the command
    /// and its arguments before the entry's command line. Default:
    /// `xdg-terminal-exec` (the cross-desktop terminal launcher; no
    /// terminal is assumed).
    pub terminal: Vec<String>,
    /// The grace period between SIGTERM and `cgroup.kill` (proposed 5 s,
    /// section 3.3), and between close requests and SIGTERM.
    pub stop_grace: Duration,
    /// `cpu.weight` of a napped app (the default weight is 100; section 3.5
    /// proposes lowering it without a value: 20).
    pub nap_cpu_weight: u32,
    /// `io.weight` of a napped app (the same: 20).
    pub nap_io_weight: u32,
    /// `cpu.max` of a napped app that is not spared: quota and period in
    /// microseconds (proposed `5000 100000`, 5% of one CPU).
    pub nap_cpu_max: (u64, u64),
    /// Whether apps on the never-stop list are napped (open point,
    /// proposed: not napped).
    pub nap_never_stop: bool,
    /// The `oom_score_adj` given to background apps' processes (section
    /// 3.6, layer 5, "raises" without a value: 500, half way to the
    /// maximum, so that an app in front that leaks still ranks by size).
    pub background_oom_score_adj: i32,
    /// How long a HyperTK app has to acknowledge `Freezing` (proposed 2 s).
    pub freeze_ack_timeout: Duration,
    /// The PSI window (section 7: unprivileged triggers need a multiple of
    /// 2 s): stall times below are per window.
    pub psi_window: Duration,
    /// "some" memory stall per window from which HyperDE pages background
    /// apps out with `memory.reclaim` (open point "when paging out starts":
    /// no proposal; the conservative choice is a PSI level, 50 ms per 2 s).
    pub reclaim_some_stall: Duration,
    /// "some" memory stall per window from which layer 3 stops HyperTK
    /// background apps (open point: 150 ms per 2 s).
    pub stop_some_stall: Duration,
    /// "full" memory stall per window from which layer 4 asks the user
    /// (open point: 150 ms per 2 s of "full" stall, a stronger condition
    /// than layer 3's).
    pub ask_full_stall: Duration,
    /// How long the memory dialog stays away after Not now (section 3.6,
    /// "for a while", no value: 10 minutes) unless the stall at least
    /// doubles.
    pub dialog_cooldown: Duration,
    /// The share of an app's charged memory one `memory.reclaim` asks for
    /// (a quarter).
    pub reclaim_divisor: u64,
    /// At most this many apps are paged out per evaluation.
    pub reclaim_apps_per_tick: usize,
    /// What `memory.high` leaves above a background app's anonymous memory
    /// (it is never set below the anonymous memory; section 3.6).
    pub memory_high_slack: u64,
    /// `memory.low` of HyperDE's own leaf (finite, section 3.6).
    pub memory_low_session: u64,
    /// `memory.low` of the compositor's leaf (HyperWM with the shell).
    pub memory_low_compositor: u64,
    /// The largest `memory.low` an app in front gets (its current usage, up
    /// to this).
    pub memory_low_app_cap: u64,
    /// The share of the zram device that must stay free for `memory.high`
    /// to be set (section 3.6: "only while the zram device has free
    /// space"): a tenth.
    pub zram_free_divisor: u64,
    /// How often the policy runs (the worker's tick).
    pub tick: Duration,
}

impl AppsConfig {
    /// The defaults with the given session directories.
    pub fn new(runtime_dir: PathBuf, state_home: PathBuf, data_dirs: Vec<PathBuf>) -> AppsConfig {
        AppsConfig {
            roots: KernelRoots::default(),
            cgroup_root: None,
            runtime_dir,
            state_home,
            data_dirs,
            terminal: vec!["xdg-terminal-exec".to_owned()],
            stop_grace: Duration::from_secs(5),
            nap_cpu_weight: 20,
            nap_io_weight: 20,
            nap_cpu_max: (5000, 100_000),
            nap_never_stop: false,
            background_oom_score_adj: 500,
            freeze_ack_timeout: Duration::from_secs(2),
            psi_window: Duration::from_secs(2),
            reclaim_some_stall: Duration::from_millis(50),
            stop_some_stall: Duration::from_millis(150),
            ask_full_stall: Duration::from_millis(150),
            dialog_cooldown: Duration::from_secs(600),
            reclaim_divisor: 4,
            reclaim_apps_per_tick: 3,
            memory_high_slack: 16 << 20,
            memory_low_session: 128 << 20,
            memory_low_compositor: 512 << 20,
            memory_low_app_cap: 512 << 20,
            zram_free_divisor: 10,
            tick: Duration::from_secs(1),
        }
    }

    /// The defaults from the process environment (`XDG_RUNTIME_DIR`,
    /// `XDG_STATE_HOME` or `~/.local/state`, `XDG_DATA_HOME` or
    /// `~/.local/share`, `XDG_DATA_DIRS` or `/usr/local/share:/usr/share`).
    pub fn from_env() -> AppsConfig {
        AppsConfig::from_lookup(|name| {
            std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
        })
    }

    /// The same from any lookup (tests).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> AppsConfig {
        let non_empty = |name: &str| lookup(name).filter(|v| !v.is_empty());
        let home = non_empty("HOME").map(PathBuf::from).unwrap_or_default();
        let runtime_dir = non_empty("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_default();
        let state_home = non_empty("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));
        let data_home = non_empty("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let mut data_dirs = vec![data_home];
        let system =
            non_empty("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
        data_dirs.extend(
            system
                .split(':')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        );
        AppsConfig::new(runtime_dir, state_home, data_dirs)
    }

    /// Sets one key of the `apps` section from its text (`stop-grace-ms`,
    /// `nap-cpu-weight`, `nap-io-weight`, `nap-cpu-max` as `QUOTA PERIOD`,
    /// `nap-never-stop`, `background-oom-score-adj`, `reclaim-some-stall-ms`,
    /// `stop-some-stall-ms`, `ask-full-stall-ms`, `dialog-cooldown-s`,
    /// `memory-low-session`, `memory-low-compositor`, `memory-low-app-cap`
    /// in bytes, `cgroup-root`, `terminal` as words). Returns an error
    /// message for an unknown key or a bad value.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        fn num<T: std::str::FromStr>(key: &str, value: &str) -> Result<T, String> {
            value
                .trim()
                .parse()
                .map_err(|_| format!("apps: bad value for `{key}`: `{value}`"))
        }
        match key {
            "stop-grace-ms" => self.stop_grace = Duration::from_millis(num(key, value)?),
            "nap-cpu-weight" => self.nap_cpu_weight = num::<u32>(key, value)?.clamp(1, 10000),
            "nap-io-weight" => self.nap_io_weight = num::<u32>(key, value)?.clamp(1, 10000),
            "nap-cpu-max" => {
                let mut parts = value.split_whitespace();
                let quota = num(key, parts.next().unwrap_or(""))?;
                let period = num(key, parts.next().unwrap_or("100000"))?;
                self.nap_cpu_max = (quota, period);
            }
            "nap-never-stop" => self.nap_never_stop = num(key, value)?,
            "background-oom-score-adj" => {
                self.background_oom_score_adj = num::<i32>(key, value)?.clamp(0, 1000)
            }
            "reclaim-some-stall-ms" => {
                self.reclaim_some_stall = Duration::from_millis(num(key, value)?)
            }
            "stop-some-stall-ms" => self.stop_some_stall = Duration::from_millis(num(key, value)?),
            "ask-full-stall-ms" => self.ask_full_stall = Duration::from_millis(num(key, value)?),
            "dialog-cooldown-s" => self.dialog_cooldown = Duration::from_secs(num(key, value)?),
            "memory-low-session" => self.memory_low_session = num(key, value)?,
            "memory-low-compositor" => self.memory_low_compositor = num(key, value)?,
            "memory-low-app-cap" => self.memory_low_app_cap = num(key, value)?,
            "cgroup-root" => self.cgroup_root = Some(PathBuf::from(value.trim())),
            "terminal" => self.terminal = value.split_whitespace().map(str::to_owned).collect(),
            _ => return Err(format!("apps: unknown key `{key}`")),
        }
        Ok(())
    }
}
