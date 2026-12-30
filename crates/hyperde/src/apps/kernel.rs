// The kernel interfaces of HyperDE's
// background apps (docs/BACKGROUND.md sections 3.3 to 3.6, 3.10 and 7), each
// behind a root path so that tests point them at a fake tree: cgroup v2 files
// (Documentation/admin-guide/cgroup-v2.rst: cgroup.procs, cgroup.controllers,
// cgroup.subtree_control, cgroup.events, cgroup.freeze, cgroup.kill,
// cpu.weight, cpu.max, io.weight, memory.current, memory.stat, memory.low,
// memory.high, memory.reclaim, memory.oom.group, memory.pressure), procfs
// (proc(5): <pid>/cgroup, <pid>/stat, <pid>/exe, <pid>/oom_score_adj,
// <pid>/ns/pid; pressure/memory as Documentation/accounting/psi.rst
// describes it) and zram's sysfs statistics
// (Documentation/admin-guide/blockdev/zram.rst: disksize, mm_stat); process
// handles through pidfds (pidfd_open(2), pidfd_send_signal(2), Linux 5.3).
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! cgroup v2, procfs, PSI, zram's statistics and process handles.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The controllers HyperDE enables below its delegated root.
pub const CONTROLLERS: [&str; 3] = ["cpu", "io", "memory"];

/// A process, bound to it for as long as the handle lives: a pidfd, so that a
/// signal sent through it never reaches a later process that reused the
/// number. Without pidfds (a kernel before 5.3) the handle falls back to the
/// number, as `kill` does.
#[derive(Debug)]
pub struct ProcessHandle {
    pid: u32,
    fd: Option<OwnedFd>,
}

impl ProcessHandle {
    /// Opens the process with id `pid` as it is now; `None` when no such
    /// process runs.
    pub fn open(pid: u32) -> Option<ProcessHandle> {
        let raw = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)?;
        match rustix::process::pidfd_open(raw, rustix::process::PidfdFlags::empty()) {
            Ok(fd) => Some(ProcessHandle { pid, fd: Some(fd) }),
            Err(rustix::io::Errno::SRCH | rustix::io::Errno::INVAL) => None,
            // No pidfds here (or no descriptor left): the number, as before.
            Err(_) => Some(ProcessHandle { pid, fd: None }),
        }
    }

    /// The process id.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether the handle is bound to the process itself (a pidfd), not only
    /// to its number.
    pub fn bound(&self) -> bool {
        self.fd.is_some()
    }

    /// Whether the process still runs: a pidfd turns readable when its
    /// process exits.
    pub fn alive(&self) -> bool {
        match &self.fd {
            Some(fd) => {
                let mut fds = [rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN)];
                let zero = rustix::event::Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                match rustix::event::poll(&mut fds, Some(&zero)) {
                    Ok(0) => true,
                    Ok(_) => fds[0].revents().is_empty(),
                    Err(_) => false,
                }
            }
            None => i32::try_from(self.pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
                .is_some_and(|p| rustix::process::test_kill_process(p).is_ok()),
        }
    }

    /// Sends `signal` to the process (never to a later one with its number).
    pub fn signal(&self, signal: rustix::process::Signal) -> io::Result<()> {
        match &self.fd {
            Some(fd) => rustix::process::pidfd_send_signal(fd, signal).map_err(io::Error::from),
            None => {
                let pid = i32::try_from(self.pid)
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
                rustix::process::kill_process(pid, signal).map_err(io::Error::from)
            }
        }
    }
}

/// One cgroup directory.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cgroup {
    path: PathBuf,
}

/// Writes `value` to a control file (the shell's `>`: create, truncate; a
/// real cgroupfs file exists, a fake tree's is created).
fn write_file(path: &Path, value: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(value.as_bytes())
}

/// Appends `value` as one write (the shell's `>>`, as `cgroup.procs` takes
/// one process id per write).
fn append_file(path: &Path, value: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    file.write_all(value.as_bytes())
}

/// A `key value` line of a flat-keyed file (`cgroup.events`, `memory.stat`).
fn flat_key(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        (parts.next()? == key).then(|| parts.next()?.parse().ok())?
    })
}

impl Cgroup {
    /// The cgroup at a directory.
    pub fn new(path: impl Into<PathBuf>) -> Cgroup {
        Cgroup { path: path.into() }
    }

    /// Its directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its last path component.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// A child cgroup (not created).
    pub fn child(&self, name: &str) -> Cgroup {
        Cgroup::new(self.path.join(name))
    }

    /// Creates the directory (an existing one is fine).
    pub fn create(&self) -> io::Result<()> {
        match fs::create_dir(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        }
    }

    /// Removes the directory (an empty cgroup; a fake tree's files go with
    /// it).
    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_dir(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::NOTEMPTY.raw_os_error()) => {
                // A fake tree's directory holds regular files; a real
                // cgroup with children or processes refuses with EBUSY.
                let only_files = fs::read_dir(&self.path)?
                    .flatten()
                    .all(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false));
                if only_files && !self.populated() {
                    fs::remove_dir_all(&self.path)
                } else {
                    Err(e)
                }
            }
            other => other,
        }
    }

    /// Whether the directory exists.
    pub fn exists(&self) -> bool {
        self.path.is_dir()
    }

    /// Reads a control file.
    pub fn read(&self, file: &str) -> io::Result<String> {
        fs::read_to_string(self.path.join(file))
    }

    /// Writes a control file.
    pub fn write(&self, file: &str, value: &str) -> io::Result<()> {
        write_file(&self.path.join(file), value)
    }

    /// The processes in it (`cgroup.procs`).
    pub fn procs(&self) -> Vec<u32> {
        self.read("cgroup.procs")
            .map(|t| {
                t.split_whitespace()
                    .filter_map(|p| p.parse().ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Moves a process into it (`cgroup.procs`, one write per process).
    pub fn move_process(&self, pid: u32) -> io::Result<()> {
        append_file(&self.path.join("cgroup.procs"), &format!("{pid}\n"))
    }

    /// The controllers available in it (`cgroup.controllers`).
    pub fn controllers(&self) -> Vec<String> {
        self.read("cgroup.controllers")
            .map(|t| t.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Enables the controllers of [`CONTROLLERS`] that are available for
    /// its children (`cgroup.subtree_control`, one write each so that a
    /// missing one does not stop the others). Returns the enabled ones.
    pub fn enable_controllers(&self) -> Vec<String> {
        let available = self.controllers();
        let mut enabled = Vec::new();
        for controller in CONTROLLERS {
            if available.iter().any(|c| c == controller) {
                let path = self.path.join("cgroup.subtree_control");
                // A fake tree accumulates the writes; the kernel applies each.
                let wrote = if path.exists() {
                    append_file(&path, &format!("+{controller}\n"))
                } else {
                    write_file(&path, &format!("+{controller}\n"))
                };
                if wrote.is_ok() {
                    enabled.push(controller.to_owned());
                }
            }
        }
        enabled
    }

    /// Whether processes live in it or below (`cgroup.events` `populated`;
    /// a fake tree without the file: whether `cgroup.procs` lists any).
    pub fn populated(&self) -> bool {
        match self.read("cgroup.events") {
            Ok(text) => flat_key(&text, "populated") == Some(1),
            Err(_) => !self.procs().is_empty(),
        }
    }

    /// Whether it is frozen (`cgroup.events` `frozen`; a fake tree without
    /// the file: `cgroup.freeze`).
    pub fn frozen(&self) -> bool {
        match self.read("cgroup.events") {
            Ok(text) if flat_key(&text, "frozen").is_some() => flat_key(&text, "frozen") == Some(1),
            _ => self
                .read("cgroup.freeze")
                .map(|t| t.trim() == "1")
                .unwrap_or(false),
        }
    }

    /// Freezes or thaws it (`cgroup.freeze`).
    pub fn set_frozen(&self, frozen: bool) -> io::Result<()> {
        self.write("cgroup.freeze", if frozen { "1" } else { "0" })
    }

    /// Kills every process in it and below (`cgroup.kill`, Linux 5.14; it
    /// also reaches a frozen cgroup and children forked meanwhile).
    pub fn kill(&self) -> io::Result<()> {
        self.write("cgroup.kill", "1")
    }

    /// The memory charged to it (`memory.current`).
    pub fn memory_current(&self) -> u64 {
        self.read("memory.current")
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0)
    }

    /// Its anonymous memory (`memory.stat` `anon`).
    pub fn memory_anon(&self) -> u64 {
        self.read("memory.stat")
            .ok()
            .and_then(|t| flat_key(&t, "anon"))
            .unwrap_or(0)
    }

    /// Sets `memory.low` (`None`: 0, no protection).
    pub fn set_memory_low(&self, bytes: Option<u64>) -> io::Result<()> {
        self.write("memory.low", &bytes.unwrap_or(0).to_string())
    }

    /// Sets `memory.high` (`None`: `max`, no limit).
    pub fn set_memory_high(&self, bytes: Option<u64>) -> io::Result<()> {
        match bytes {
            Some(b) => self.write("memory.high", &b.to_string()),
            None => self.write("memory.high", "max"),
        }
    }

    /// The current `memory.high` (`None` for `max` or unreadable).
    pub fn memory_high(&self) -> Option<u64> {
        self.read("memory.high")
            .ok()
            .and_then(|t| t.trim().parse().ok())
    }

    /// Asks the kernel to reclaim `bytes` of its memory (`memory.reclaim`,
    /// Linux 5.19), preferring anonymous memory with `swappiness=200` where
    /// the kernel takes the key (Linux 6.8; an older one answers EINVAL and
    /// the request goes again without it). `Ok(false)` when the kernel
    /// reclaimed less than asked (EAGAIN).
    pub fn reclaim(&self, bytes: u64) -> io::Result<bool> {
        let attempt = |value: &str| match self.write("memory.reclaim", value) {
            Ok(()) => Ok(true),
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::AGAIN.raw_os_error()) => {
                Ok(false)
            }
            Err(e) => Err(e),
        };
        match attempt(&format!("{bytes} swappiness=200")) {
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::INVAL.raw_os_error()) => {
                attempt(&bytes.to_string())
            }
            other => other,
        }
    }

    /// Sets `memory.oom.group`.
    pub fn set_oom_group(&self, group: bool) -> io::Result<()> {
        self.write("memory.oom.group", if group { "1" } else { "0" })
    }

    /// Sets `cpu.weight` (1 to 10000; the default is 100).
    pub fn set_cpu_weight(&self, weight: u32) -> io::Result<()> {
        self.write("cpu.weight", &weight.to_string())
    }

    /// Sets `io.weight`'s default (1 to 10000; the default is 100).
    pub fn set_io_weight(&self, weight: u32) -> io::Result<()> {
        self.write("io.weight", &format!("default {weight}"))
    }

    /// Sets `cpu.max` (`None`: no cap, `max 100000`).
    pub fn set_cpu_max(&self, max: Option<(u64, u64)>) -> io::Result<()> {
        match max {
            Some((quota, period)) => self.write("cpu.max", &format!("{quota} {period}")),
            None => self.write("cpu.max", "max 100000"),
        }
    }
}

/// procfs at a root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcFs {
    root: PathBuf,
}

impl ProcFs {
    /// procfs at `root`.
    pub fn new(root: impl Into<PathBuf>) -> ProcFs {
        ProcFs { root: root.into() }
    }

    /// The root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn pid_dir(&self, pid: u32) -> PathBuf {
        self.root.join(pid.to_string())
    }

    /// The cgroup v2 path of a process (`0::/path` in `<pid>/cgroup`).
    pub fn cgroup_of(&self, pid: u32) -> Option<PathBuf> {
        parse_cgroup_file(&fs::read_to_string(self.pid_dir(pid).join("cgroup")).ok()?)
    }

    /// The cgroup v2 path of this process (`self/cgroup`).
    pub fn self_cgroup(&self) -> Option<PathBuf> {
        parse_cgroup_file(&fs::read_to_string(self.root.join("self/cgroup")).ok()?)
    }

    /// The parent of a process (`<pid>/stat`, the field after the command
    /// name, which may hold spaces and parentheses).
    pub fn parent_of(&self, pid: u32) -> Option<u32> {
        parse_stat_ppid(&fs::read_to_string(self.pid_dir(pid).join("stat")).ok()?)
    }

    /// Every process id (the numeric directories).
    pub fn pids(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = fs::read_dir(&self.root)
            .map(|dir| {
                dir.flatten()
                    .filter_map(|e| e.file_name().to_str()?.parse().ok())
                    .collect()
            })
            .unwrap_or_default();
        pids.sort_unstable();
        pids
    }

    /// A process and its descendants, the process first.
    pub fn tree(&self, pid: u32) -> Vec<u32> {
        let parents: Vec<(u32, u32)> = self
            .pids()
            .into_iter()
            .filter_map(|p| Some((p, self.parent_of(p)?)))
            .collect();
        let mut tree = vec![pid];
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            for (child, ppid) in &parents {
                if *ppid == parent && !tree.contains(child) {
                    tree.push(*child);
                }
            }
            i += 1;
        }
        tree
    }

    /// Whether a process exists.
    pub fn exists(&self, pid: u32) -> bool {
        self.pid_dir(pid).is_dir()
    }

    /// The executable of a process (`<pid>/exe`).
    pub fn exe(&self, pid: u32) -> Option<PathBuf> {
        fs::read_link(self.pid_dir(pid).join("exe")).ok()
    }

    /// The pid namespace of a process (`<pid>/ns/pid`'s link text).
    pub fn pid_namespace(&self, pid: u32) -> Option<String> {
        fs::read_link(self.pid_dir(pid).join("ns/pid"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }

    /// The pid namespace of this process.
    pub fn self_pid_namespace(&self) -> Option<String> {
        fs::read_link(self.root.join("self/ns/pid"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }

    /// `<pid>/oom_score_adj`.
    pub fn oom_score_adj(&self, pid: u32) -> Option<i32> {
        fs::read_to_string(self.pid_dir(pid).join("oom_score_adj"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Writes `<pid>/oom_score_adj` (raising needs no privilege).
    pub fn set_oom_score_adj(&self, pid: u32, value: i32) -> io::Result<()> {
        let path = self.pid_dir(pid).join("oom_score_adj");
        if !path.exists() {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        write_file(&path, &value.to_string())
    }

    /// The system's memory pressure (`pressure/memory`).
    pub fn memory_pressure(&self) -> Option<Pressure> {
        parse_pressure(&fs::read_to_string(self.root.join("pressure/memory")).ok()?)
    }

    /// The path of `pressure/memory` (for a PSI trigger).
    pub fn memory_pressure_path(&self) -> PathBuf {
        self.root.join("pressure/memory")
    }
}

/// The cgroup v2 line of a `/proc/<pid>/cgroup` file.
pub fn parse_cgroup_file(text: &str) -> Option<PathBuf> {
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(|p| PathBuf::from(p.trim()))
}

/// The parent pid of a `/proc/<pid>/stat` line: the second field after the
/// last `)`.
pub fn parse_stat_ppid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

/// One line of a PSI file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressureLine {
    /// `avg10`, percent.
    pub avg10: f64,
    /// `avg60`, percent.
    pub avg60: f64,
    /// `avg300`, percent.
    pub avg300: f64,
    /// `total`, microseconds stalled since boot.
    pub total: u64,
}

/// A PSI file (`some` and `full`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pressure {
    /// Some tasks stalled.
    pub some: PressureLine,
    /// All non-idle tasks stalled.
    pub full: PressureLine,
}

/// Parses a PSI file (`some avg10=0.00 avg60=0.00 avg300=0.00 total=0`,
/// then the `full` line; the CPU file of older kernels has no `full`).
pub fn parse_pressure(text: &str) -> Option<Pressure> {
    let mut pressure = Pressure::default();
    let mut seen = false;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let target = match parts.next() {
            Some("some") => &mut pressure.some,
            Some("full") => &mut pressure.full,
            _ => continue,
        };
        for part in parts {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            match key {
                "avg10" => target.avg10 = value.parse().ok()?,
                "avg60" => target.avg60 = value.parse().ok()?,
                "avg300" => target.avg300 = value.parse().ok()?,
                "total" => target.total = value.parse().ok()?,
                _ => {}
            }
        }
        seen = true;
    }
    seen.then_some(pressure)
}

/// The memory stall of the last window, scaled to the PSI window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stall {
    /// "some" stall per window.
    pub some: Duration,
    /// "full" stall per window.
    pub full: Duration,
}

/// How bad memory pressure is (docs/BACKGROUND.md section 3.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum PressureLevel {
    /// Nothing to do.
    #[default]
    None,
    /// Layer 1: page background apps out.
    Reclaim,
    /// Layer 3: stop HyperTK background apps.
    Stop,
    /// Layer 4: ask the user.
    Ask,
}

/// Turns PSI totals into stall per window, as a PSI trigger counts it: the
/// growth of `total` since the last sample, scaled to the window.
#[derive(Clone, Debug, Default)]
pub struct PsiMonitor {
    last: Option<(Instant, Pressure)>,
}

impl PsiMonitor {
    /// A monitor without samples.
    pub fn new() -> PsiMonitor {
        PsiMonitor::default()
    }

    /// Feeds a sample taken at `now`; returns the stall per `window` since
    /// the previous one (`None` for the first sample or no time passed).
    pub fn sample(&mut self, now: Instant, pressure: Pressure, window: Duration) -> Option<Stall> {
        let previous = self.last.replace((now, pressure));
        let (then, before) = previous?;
        let elapsed = now.checked_duration_since(then)?.as_micros();
        if elapsed == 0 {
            return None;
        }
        let scale = |now: u64, before: u64| {
            let grown = u128::from(now.saturating_sub(before));
            let per_window = grown * window.as_micros() / elapsed;
            Duration::from_micros(per_window.min(u128::from(u64::MAX)) as u64)
        };
        Some(Stall {
            some: scale(pressure.some.total, before.some.total),
            full: scale(pressure.full.total, before.full.total),
        })
    }
}

/// The level of a stall for the thresholds of [`crate::apps::AppsConfig`].
pub fn pressure_level(
    stall: Stall,
    reclaim_some: Duration,
    stop_some: Duration,
    ask_full: Duration,
) -> PressureLevel {
    if stall.full >= ask_full {
        PressureLevel::Ask
    } else if stall.some >= stop_some {
        PressureLevel::Stop
    } else if stall.some >= reclaim_some {
        PressureLevel::Reclaim
    } else {
        PressureLevel::None
    }
}

/// Registers a PSI trigger on a pressure file (`some 150000 2000000`): the
/// returned file reports `POLLPRI` when the stall in a window passes the
/// threshold. Unprivileged windows must be multiples of 2 s.
pub fn psi_trigger(
    path: &Path,
    full: bool,
    stall: Duration,
    window: Duration,
) -> io::Result<fs::File> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let kind = if full { "full" } else { "some" };
    file.write_all(format!("{kind} {} {}\0", stall.as_micros(), window.as_micros()).as_bytes())?;
    Ok(file)
}

/// zram's sysfs statistics at a sysfs root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZramStats {
    root: PathBuf,
}

impl ZramStats {
    /// `block/zram0` below `sys_root`.
    pub fn new(sys_root: &Path) -> ZramStats {
        ZramStats {
            root: sys_root.join("block/zram0"),
        }
    }

    /// Whether the device has free space: the uncompressed data
    /// (`mm_stat` field 1, `orig_data_size`) leaves at least
    /// `1/free_divisor` of `disksize`, and the compressed memory
    /// (`mem_used_total`, field 3) stays as far below `mem_limit` (field
    /// 4) when one is set. A missing or empty device has none.
    pub fn has_free_space(&self, free_divisor: u64) -> bool {
        let disksize: u64 = match fs::read_to_string(self.root.join("disksize"))
            .ok()
            .and_then(|t| t.trim().parse().ok())
        {
            Some(size) if size > 0 => size,
            _ => return false,
        };
        let Some(stat) = fs::read_to_string(self.root.join("mm_stat")).ok() else {
            return false;
        };
        let fields: Vec<u64> = stat
            .split_whitespace()
            .filter_map(|f| f.parse().ok())
            .collect();
        let (Some(&orig), Some(&used), Some(&limit)) =
            (fields.first(), fields.get(2), fields.get(3))
        else {
            return false;
        };
        let divisor = free_divisor.max(1);
        let data_ok = orig.saturating_add(disksize / divisor) <= disksize;
        let limit_ok = limit == 0 || used.saturating_add(limit / divisor) <= limit;
        data_ok && limit_ok
    }
}
