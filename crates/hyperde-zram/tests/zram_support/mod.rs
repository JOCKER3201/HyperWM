// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Test support of the zram service (unit hyperde-zram): a simulated machine
// below a directory under CARGO_TARGET_TMPDIR (sysfs and procfs files), which
// also plays the kernel's rules for zram (a size, an algorithm or a writeback
// device is refused once the device is set up, reset clears it, swapon and
// swapoff change /proc/swaps) and records every write and every program in
// order; a fake authority; a private dbus-daemon of the system bus's type.
// Nothing here touches the running system, its buses or its devices.

#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use hyperde_zram::authority::{Authority, Credentials};
use hyperde_zram::system::{CommandOutput, Commands, Fs, RootedFs, System};
use zbus::fdo;

mod cgroups;
pub mod delegation;

const EBUSY: i32 = 16;
const EINVAL: i32 = 22;

/// The zram files the simulated kernel creates when the module loads.
const ZRAM_FILES: &[&str] = &[
    "comp_algorithm",
    "disksize",
    "initstate",
    "mm_stat",
    "mem_limit",
    "reset",
    "idle",
    "writeback",
    "writeback_limit",
    "writeback_limit_enable",
    "bd_stat",
    "backing_dev",
];

struct State {
    log: Vec<String>,
    block: HashMap<String, (u32, u32)>,
    links: HashMap<String, String>,
    module_available: bool,
    writeback_supported: bool,
    age_marking: bool,
    swapoff_error: Option<String>,
    mkswap_error: Option<String>,
    swapon_error: Option<String>,
    fail_atomic_write: bool,
    algorithms: Vec<String>,
    swaps: Vec<(String, u64, i32)>,
    rejected: Vec<(String, String)>,
    owners: HashMap<String, u32>,
    /// Paths whose chown fails with EPERM.
    chown_refused: Vec<String>,
}

/// What runs after a write.
pub type WriteHook = Box<dyn Fn(&Sim) + Send + Sync>;

/// A simulated machine.
pub struct Sim {
    pub root: PathBuf,
    fs: RootedFs,
    state: Mutex<State>,
    /// Called inside `swapoff`, before it acts.
    pub on_swapoff: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// Called after every write to a file whose path ends with the key.
    pub after_write: Mutex<HashMap<String, WriteHook>>,
}

impl Sim {
    /// A machine with 16 GiB of RAM (12 GiB available), the zram module
    /// available but not loaded, and a kernel with writeback and age marking.
    pub fn new(tag: &str) -> Arc<Sim> {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("zram-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let sim = Arc::new(Sim {
            fs: RootedFs::new(&root),
            root,
            state: Mutex::new(State {
                log: Vec::new(),
                block: HashMap::new(),
                links: HashMap::new(),
                module_available: true,
                writeback_supported: true,
                age_marking: true,
                swapoff_error: None,
                mkswap_error: None,
                swapon_error: None,
                fail_atomic_write: false,
                algorithms: ["lzo", "lzo-rle", "lz4", "zstd"].map(String::from).to_vec(),
                swaps: Vec::new(),
                rejected: Vec::new(),
                owners: HashMap::new(),
                chown_refused: Vec::new(),
            }),
            on_swapoff: Mutex::new(None),
            after_write: Mutex::new(HashMap::new()),
        });
        sim.put("/proc/swaps", &swaps_text(&[]));
        sim.put("/proc/self/mountinfo", "");
        sim.put("/proc/sys/vm/swappiness", "60\n");
        sim.put("/proc/sys/vm/page-cluster", "3\n");
        sim.set_meminfo(16 << 20, 12 << 20);
        sim.put("/etc/hyperde/.keep", "");
        sim
    }

    pub fn system(self: &Arc<Sim>) -> System {
        System {
            fs: self.clone(),
            commands: self.clone(),
        }
    }

    // --- files of the tree ---------------------------------------------

    pub fn path(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    pub fn put(&self, path: &str, contents: &str) {
        let p = self.path(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, contents).unwrap();
    }

    pub fn get(&self, path: &str) -> String {
        std::fs::read_to_string(self.path(path)).unwrap_or_default()
    }

    pub fn set_meminfo(&self, total_kib: u64, available_kib: u64) {
        self.put(
            "/proc/meminfo",
            &format!(
                "MemTotal:       {total_kib} kB\nMemFree:        1000 kB\nMemAvailable:   {available_kib} kB\n"
            ),
        );
    }

    // --- the machine ----------------------------------------------------

    pub fn set_module_available(&self, yes: bool) {
        self.state.lock().unwrap().module_available = yes;
    }
    pub fn set_writeback_supported(&self, yes: bool) {
        self.state.lock().unwrap().writeback_supported = yes;
    }
    pub fn set_age_marking(&self, yes: bool) {
        self.state.lock().unwrap().age_marking = yes;
    }
    pub fn set_algorithms(&self, names: &[&str]) {
        self.state.lock().unwrap().algorithms = names.iter().map(|s| (*s).to_owned()).collect();
    }
    pub fn fail_swapoff(&self, message: Option<&str>) {
        self.state.lock().unwrap().swapoff_error = message.map(str::to_owned);
    }
    pub fn fail_mkswap(&self, message: Option<&str>) {
        self.state.lock().unwrap().mkswap_error = message.map(str::to_owned);
    }
    pub fn fail_swapon(&self, message: Option<&str>) {
        self.state.lock().unwrap().swapon_error = message.map(str::to_owned);
    }
    pub fn fail_atomic_write(&self, yes: bool) {
        self.state.lock().unwrap().fail_atomic_write = yes;
    }

    /// The module is loaded: the device exists, blank.
    pub fn load_module(&self) {
        if self.path("/sys/block/zram0").exists() {
            return;
        }
        for name in ZRAM_FILES {
            self.put(&format!("/sys/block/zram0/{name}"), "");
        }
        if !self.state.lock().unwrap().writeback_supported {
            for name in [
                "backing_dev",
                "bd_stat",
                "writeback",
                "writeback_limit",
                "writeback_limit_enable",
            ] {
                let _ = std::fs::remove_file(self.path(&format!("/sys/block/zram0/{name}")));
            }
        }
        self.blank_device();
    }

    fn blank_device(&self) {
        let algorithms = self.state.lock().unwrap().algorithms.clone();
        let text = algorithms
            .iter()
            .map(|a| {
                if a == "lzo-rle"
                    || (a == &algorithms[0] && !algorithms.iter().any(|x| x == "lzo-rle"))
                {
                    format!("[{a}]")
                } else {
                    a.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        self.put("/sys/block/zram0/comp_algorithm", &format!("{text}\n"));
        self.put("/sys/block/zram0/disksize", "0\n");
        self.put("/sys/block/zram0/initstate", "0\n");
        self.put("/sys/block/zram0/mm_stat", "0 0 0 0 0 0 0 0 0\n");
        self.put("/sys/block/zram0/mem_limit", "0\n");
        if self.path("/sys/block/zram0/backing_dev").exists() {
            self.put("/sys/block/zram0/backing_dev", "none\n");
            self.put("/sys/block/zram0/bd_stat", "0 0 0\n");
        }
    }

    pub fn initialized(&self) -> bool {
        self.get("/sys/block/zram0/initstate").trim() == "1"
    }

    /// Whether zram is a swap area.
    pub fn swapping(&self) -> bool {
        self.state
            .lock()
            .unwrap()
            .swaps
            .iter()
            .any(|(name, _, _)| name == "/dev/zram0")
    }

    /// Giving this file away fails with EPERM.
    pub fn fail_chown(&self, path: &str) {
        self.state
            .lock()
            .unwrap()
            .chown_refused
            .push(path.to_owned());
    }

    /// The kernel refuses this value for this file with EINVAL.
    pub fn reject_write(&self, path: &str, value: &str) {
        self.state
            .lock()
            .unwrap()
            .rejected
            .push((path.to_owned(), value.to_owned()));
    }

    fn write_swaps(&self) {
        let swaps = self.state.lock().unwrap().swaps.clone();
        self.put("/proc/swaps", &swaps_text(&swaps));
    }

    /// Adds a swap area that is not zram's (a disk's swap).
    pub fn add_disk_swap(&self, filename: &str, size_kib: u64, priority: i32) {
        self.state
            .lock()
            .unwrap()
            .swaps
            .push((filename.to_owned(), size_kib, priority));
        self.write_swaps();
    }

    // --- block devices ----------------------------------------------------

    pub fn add_block_device(&self, path: &str, major: u32, minor: u32) {
        self.put(path, "");
        self.state
            .lock()
            .unwrap()
            .block
            .insert(path.to_owned(), (major, minor));
        let sys = format!("/sys/dev/block/{major}:{minor}");
        self.put(&format!("{sys}/ro"), "0\n");
        std::fs::create_dir_all(self.path(&format!("{sys}/holders"))).unwrap();
    }

    pub fn add_link(&self, link: &str, target: &str) {
        self.put(link, "");
        self.state
            .lock()
            .unwrap()
            .links
            .insert(link.to_owned(), target.to_owned());
    }

    pub fn mount(&self, major: u32, minor: u32) {
        let mut text = self.get("/proc/self/mountinfo");
        text.push_str(&format!(
            "36 1 {major}:{minor} / /mnt rw,relatime shared:1 - ext4 /dev/x rw\n"
        ));
        self.put("/proc/self/mountinfo", &text);
    }

    pub fn add_holder(&self, major: u32, minor: u32, holder: &str) {
        self.put(
            &format!("/sys/dev/block/{major}:{minor}/holders/{holder}"),
            "",
        );
    }

    pub fn add_partition(&self, major: u32, minor: u32, name: &str) {
        self.put(
            &format!("/sys/dev/block/{major}:{minor}/{name}/partition"),
            "1\n",
        );
    }

    pub fn set_read_only(&self, major: u32, minor: u32) {
        self.put(&format!("/sys/dev/block/{major}:{minor}/ro"), "1\n");
    }

    // --- processes --------------------------------------------------------

    /// A process of `/proc`: its parent, its user, its start time, its
    /// oom_score_adj and its audit session.
    pub fn add_process(&self, pid: u32, ppid: u32, uid: u32, start: u64, oom: i32, session: u32) {
        let dir = format!("/proc/{pid}");
        self.put(
            &format!("{dir}/status"),
            &format!(
                "Name:\tx\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{uid}\t{uid}\t{uid}\t{uid}\n"
            ),
        );
        self.put(
            &format!("{dir}/stat"),
            &format!(
                "{pid} (x y) S {ppid} {pid} {pid} 0 -1 4194560 1 0 0 0 1 2 0 0 20 0 1 0 {start} 1000 10\n"
            ),
        );
        self.put(&format!("{dir}/oom_score_adj"), &format!("{oom}\n"));
        self.put(&format!("{dir}/sessionid"), &format!("{session}\n"));
    }

    // --- the log ----------------------------------------------------------

    /// Every write and every program so far, in order.
    pub fn log(&self) -> Vec<String> {
        self.state.lock().unwrap().log.clone()
    }

    pub fn clear_log(&self) {
        self.state.lock().unwrap().log.clear();
    }

    /// The log lines that start with `prefix`.
    pub fn log_with(&self, prefix: &str) -> Vec<String> {
        self.log()
            .into_iter()
            .filter(|l| l.starts_with(prefix))
            .collect()
    }

    /// The position of the first line equal to `line`.
    pub fn position(&self, line: &str) -> Option<usize> {
        self.log().iter().position(|l| l == line)
    }

    fn record(&self, line: String) {
        self.state.lock().unwrap().log.push(line);
    }

    /// Whether any line wrote below `/sys/block/zram0`.
    pub fn wrote_to_zram(&self) -> bool {
        !self.log_with("write /sys/block/zram0/").is_empty() || !self.log_with("run ").is_empty()
    }
}

fn swaps_text(swaps: &[(String, u64, i32)]) -> String {
    let mut text = String::from("Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n");
    for (name, size, priority) in swaps {
        text.push_str(&format!("{name}\tpartition\t{size}\t0\t{priority}\n"));
    }
    text
}

fn errno(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

impl Fs for Sim {
    fn read_to_string(&self, path: &str) -> io::Result<String> {
        if let Some(text) = self.cgroup_read(path) {
            return Ok(text);
        }
        self.fs.read_to_string(path)
    }

    fn write(&self, path: &str, data: &str) -> io::Result<()> {
        self.record(format!("write {path} {}", data.trim()));
        if self
            .state
            .lock()
            .unwrap()
            .rejected
            .iter()
            .any(|(p, v)| p == path && v == data.trim())
        {
            return Err(errno(EINVAL));
        }
        if self.cgroup_write(path, data)? {
            self.run_hooks(path);
            return Ok(());
        }
        let stored = match path.strip_prefix("/sys/block/zram0/") {
            Some(name) => self.kernel_write(name, data.trim())?,
            None => None,
        };
        match stored {
            Some(text) => self.fs.write(path, &text)?,
            None => self.fs.write(path, data)?,
        }
        self.run_hooks(path);
        Ok(())
    }

    fn exists(&self, path: &str) -> bool {
        self.fs.exists(path)
    }

    fn is_block_device(&self, path: &str) -> io::Result<bool> {
        if !self.fs.exists(path) {
            return Err(errno(2));
        }
        Ok(self.state.lock().unwrap().block.contains_key(path))
    }

    fn device_number(&self, path: &str) -> io::Result<(u32, u32)> {
        let state = self.state.lock().unwrap();
        let resolved = state.links.get(path).map_or(path, String::as_str);
        state.block.get(resolved).copied().ok_or_else(|| errno(2))
    }

    fn canonicalize(&self, path: &str) -> io::Result<String> {
        let resolved = self
            .state
            .lock()
            .unwrap()
            .links
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_owned());
        if self.fs.exists(&resolved) {
            Ok(resolved)
        } else {
            Err(errno(2))
        }
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<String>> {
        self.fs.read_dir(path)
    }

    fn write_atomic(&self, path: &str, contents: &str, mode: u32) -> io::Result<()> {
        self.record(format!("write_atomic {path}"));
        if self.state.lock().unwrap().fail_atomic_write {
            return Err(errno(28));
        }
        // The real thing (`RootedFs::write_atomic`) is tested in
        // zram_data.rs; its fsync is slow on a busy disk, and this machine
        // writes the configuration in many tests.
        let _ = mode;
        self.put(path, contents);
        Ok(())
    }

    fn is_dir(&self, path: &str) -> bool {
        self.path(path).is_dir()
    }

    fn create_dir(&self, path: &str) -> io::Result<()> {
        self.record(format!("mkdir {path}"));
        if self.path(path).is_dir() {
            return Ok(());
        }
        let parent = path.rsplit_once('/').map_or("/", |(p, _)| p);
        if !self.path(parent).is_dir() {
            return Err(errno(2));
        }
        if path.starts_with(cgroups::MOUNT) {
            self.cgroup_mkdir(path);
        } else {
            std::fs::create_dir(self.path(path))?;
        }
        Ok(())
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.record(format!("rmdir {path}"));
        if path.starts_with(cgroups::MOUNT) {
            self.cgroup_rmdir(path)
        } else {
            std::fs::remove_dir(self.path(path))
        }
    }

    fn owner(&self, path: &str) -> io::Result<u32> {
        if !self.fs.exists(path) {
            return Err(errno(2));
        }
        Ok(self.owner_of(path))
    }

    fn chown(&self, path: &str, uid: u32) -> io::Result<()> {
        self.record(format!("chown {path} {uid}"));
        if !self.fs.exists(path) {
            return Err(errno(2));
        }
        if self
            .state
            .lock()
            .unwrap()
            .chown_refused
            .iter()
            .any(|p| p == path)
        {
            return Err(errno(1));
        }
        self.state
            .lock()
            .unwrap()
            .owners
            .insert(path.to_owned(), uid);
        Ok(())
    }
}

impl Sim {
    fn run_hooks(&self, path: &str) {
        let hooks = self.after_write.lock().unwrap();
        for (suffix, hook) in hooks.iter() {
            if path.ends_with(suffix.as_str()) {
                hook(self);
            }
        }
    }

    /// The kernel's rules for the device's attributes. `Ok(Some(text))` is
    /// what the attribute then reads.
    fn kernel_write(&self, name: &str, value: &str) -> io::Result<Option<String>> {
        match name {
            "disksize" => {
                if self.initialized() {
                    return Err(errno(EBUSY));
                }
                let bytes: u64 = value.parse().map_err(|_| errno(EINVAL))?;
                self.put("/sys/block/zram0/initstate", "1\n");
                Ok(Some(format!("{bytes}\n")))
            }
            "comp_algorithm" => {
                if self.initialized() {
                    return Err(errno(EBUSY));
                }
                let algorithms = self.state.lock().unwrap().algorithms.clone();
                if !algorithms.iter().any(|a| a == value) {
                    return Err(errno(EINVAL));
                }
                let text = algorithms
                    .iter()
                    .map(|a| {
                        if a == value {
                            format!("[{a}]")
                        } else {
                            a.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                Ok(Some(format!("{text}\n")))
            }
            "backing_dev" => {
                if self.initialized() {
                    return Err(errno(EBUSY));
                }
                if !self.state.lock().unwrap().block.contains_key(value) {
                    return Err(errno(EINVAL));
                }
                Ok(Some(format!("{value}\n")))
            }
            "reset" => {
                if self.swapping() {
                    return Err(errno(EBUSY));
                }
                self.blank_device();
                Ok(Some(String::new()))
            }
            "idle" => {
                if value != "all" && !self.state.lock().unwrap().age_marking {
                    return Err(errno(EINVAL));
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

fn ok() -> io::Result<CommandOutput> {
    Ok(CommandOutput::default())
}

fn fail(message: &str) -> io::Result<CommandOutput> {
    Ok(CommandOutput {
        code: 1,
        stdout: String::new(),
        stderr: format!("{message}\n"),
    })
}

impl Commands for Sim {
    fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        self.record(
            format!("run {program} {}", args.join(" "))
                .trim_end()
                .to_owned(),
        );
        match (program, args) {
            ("modprobe", ["zram"]) => {
                if !self.state.lock().unwrap().module_available {
                    return fail("modprobe: FATAL: Module zram not found");
                }
                self.load_module();
                ok()
            }
            ("mkswap", ["/dev/zram0"]) => {
                if let Some(m) = self.state.lock().unwrap().mkswap_error.clone() {
                    return fail(&m);
                }
                if !self.initialized() {
                    return fail("mkswap: /dev/zram0: device is not set up");
                }
                ok()
            }
            ("swapon", ["-p", priority, "/dev/zram0"]) => {
                if let Some(m) = self.state.lock().unwrap().swapon_error.clone() {
                    return fail(&m);
                }
                let size: u64 = self
                    .get("/sys/block/zram0/disksize")
                    .trim()
                    .parse()
                    .unwrap_or(0);
                self.state.lock().unwrap().swaps.push((
                    "/dev/zram0".into(),
                    size / 1024,
                    priority.parse().unwrap(),
                ));
                self.write_swaps();
                ok()
            }
            ("swapoff", ["/dev/zram0"]) => {
                if let Some(hook) = &*self.on_swapoff.lock().unwrap() {
                    hook();
                }
                if let Some(m) = self.state.lock().unwrap().swapoff_error.clone() {
                    return fail(&m);
                }
                self.state
                    .lock()
                    .unwrap()
                    .swaps
                    .retain(|(name, _, _)| name != "/dev/zram0");
                self.write_swaps();
                ok()
            }
            _ => fail(&format!("the simulated machine has no `{program}`")),
        }
    }
}

// --- authority --------------------------------------------------------------

/// An authority that answers as told and records what it was asked.
pub struct FakeAuthority {
    pub allow: AtomicBool,
    pub error: Mutex<Option<String>>,
    pub credentials: Mutex<Credentials>,
    pub checks: Mutex<Vec<(String, String)>>,
}

impl FakeAuthority {
    pub fn new(allow: bool) -> Arc<FakeAuthority> {
        Arc::new(FakeAuthority {
            allow: AtomicBool::new(allow),
            error: Mutex::new(None),
            credentials: Mutex::new(Credentials {
                uid: 1000,
                pid: 500,
            }),
            checks: Mutex::new(Vec::new()),
        })
    }

    pub fn checked(&self) -> Vec<(String, String)> {
        self.checks.lock().unwrap().clone()
    }
}

impl Authority for FakeAuthority {
    fn credentials(&self, _caller: &str) -> fdo::Result<Credentials> {
        Ok(*self.credentials.lock().unwrap())
    }

    fn is_authorized(&self, caller: &str, action: &str) -> fdo::Result<bool> {
        self.checks
            .lock()
            .unwrap()
            .push((caller.to_owned(), action.to_owned()));
        if let Some(e) = &*self.error.lock().unwrap() {
            return Err(fdo::Error::Failed(e.clone()));
        }
        Ok(self.allow.load(Ordering::SeqCst))
    }
}

// --- a private bus ------------------------------------------------------------

/// A private dbus-daemon, stopped (by its PID) on drop. `kind` is the bus
/// type of its configuration (`system` for the zram helper's tests); `extra`
/// is configuration put inside `<busconfig>`.
pub struct Bus {
    child: Child,
    pub address: String,
    dir: PathBuf,
}

impl Bus {
    pub fn start(tag: &str, kind: &str, extra: &str) -> Option<Bus> {
        let daemon = ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())?;
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("zram-bus-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>{kind}</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
{extra}
</busconfig>
"#,
                dir.join("bus").display()
            ),
        )
        .unwrap();
        let mut child = Command::new(daemon)
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        if line.trim().is_empty() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        Some(Bus {
            child,
            address: line.trim().to_owned(),
            dir,
        })
    }

    /// A private system-type bus on which everyone may do everything.
    pub fn open_system(tag: &str) -> Option<Bus> {
        Bus::start(
            tag,
            "system",
            r#"  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>"#,
        )
    }

    pub fn open_session(tag: &str) -> Option<Bus> {
        Bus::start(
            tag,
            "session",
            r#"  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>"#,
        )
    }

    pub fn builder(&self) -> zbus::blocking::connection::Builder<'static> {
        zbus::blocking::connection::Builder::address(self.address.as_str()).unwrap()
    }

    pub fn connect(&self) -> zbus::blocking::Connection {
        self.builder().build().unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Waits (up to `seconds`) until `check` holds.
pub fn wait_for(seconds: u64, mut check: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < end {
        if check() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    check()
}
