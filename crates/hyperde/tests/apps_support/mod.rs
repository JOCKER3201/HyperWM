// Shared support of the background apps' tests (unit hyperde-apps): a fake
// kernel tree (cgroup v2 mount, procfs, zram's sysfs) under the test target's
// temporary directory, a fake HyperWM and a recording D-Bus side. Nothing here
// touches the real /sys, /proc, the user's session or its buses; processes
// are only ever signalled when a test started them itself.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyperde::apps::settings::AppSettings;
use hyperde::apps::{Apps, AppsConfig, Bus, ClientWindow, Compositor, DbusActivation, KernelRoots};
use hyperde_dbus::apps::AppEntry;

/// A fake tree for one test.
pub struct Tree {
    pub root: PathBuf,
}

impl Tree {
    pub fn new(tag: &str) -> Tree {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hyperde-apps-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let tree = Tree { root };
        // The delegated root `/user` with the three controllers.
        let user = tree.cgroup_dir("user");
        fs::create_dir_all(&user).unwrap();
        fs::write(
            user.join("cgroup.controllers"),
            "cpuset cpu io memory pids\n",
        )
        .unwrap();
        fs::write(user.join("cgroup.procs"), "").unwrap();
        // HyperDE's own procfs entries.
        let me = tree.proc().join("self");
        fs::create_dir_all(me.join("ns")).unwrap();
        fs::write(me.join("cgroup"), "0::/user\n").unwrap();
        fs::write(me.join("oom_score_adj"), "-100\n").unwrap();
        std::os::unix::fs::symlink("pid:[4026531836]", me.join("ns/pid")).unwrap();
        fs::create_dir_all(tree.proc().join("pressure")).unwrap();
        tree.set_pressure(0, 0);
        fs::create_dir_all(tree.sys().join("block/zram0")).unwrap();
        tree.set_zram(8 << 30, 0);
        tree
    }

    pub fn cgroup_mount(&self) -> PathBuf {
        self.root.join("cgroup")
    }

    pub fn cgroup_dir(&self, relative: &str) -> PathBuf {
        self.cgroup_mount().join(relative)
    }

    pub fn proc(&self) -> PathBuf {
        self.root.join("proc")
    }

    pub fn sys(&self) -> PathBuf {
        self.root.join("sys")
    }

    pub fn runtime(&self) -> PathBuf {
        self.root.join("runtime")
    }

    pub fn state_home(&self) -> PathBuf {
        self.root.join("state")
    }

    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    /// The memory PSI totals (microseconds of "some" and "full" stall).
    pub fn set_pressure(&self, some_total: u64, full_total: u64) {
        fs::write(
            self.proc().join("pressure/memory"),
            format!(
                "some avg10=0.00 avg60=0.00 avg300=0.00 total={some_total}\nfull avg10=0.00 avg60=0.00 avg300=0.00 total={full_total}\n"
            ),
        )
        .unwrap();
    }

    /// zram's disksize and the uncompressed data in it.
    pub fn set_zram(&self, disksize: u64, orig: u64) {
        let dir = self.sys().join("block/zram0");
        fs::write(dir.join("disksize"), format!("{disksize}\n")).unwrap();
        fs::write(
            dir.join("mm_stat"),
            format!("{orig} {} {} 0 0 0 0 0 0\n", orig / 3, orig / 3),
        )
        .unwrap();
    }

    /// A fake procfs entry for a process the test started.
    pub fn add_process(&self, pid: u32, ppid: u32, exe: &str, cgroup: &str) {
        let dir = self.proc().join(pid.to_string());
        fs::create_dir_all(dir.join("ns")).unwrap();
        fs::write(
            dir.join("stat"),
            format!("{pid} (some (odd) name) S {ppid} {pid} {pid} 0 -1\n"),
        )
        .unwrap();
        fs::write(dir.join("cgroup"), format!("0::{cgroup}\n")).unwrap();
        fs::write(dir.join("oom_score_adj"), "0\n").unwrap();
        let _ = fs::remove_file(dir.join("exe"));
        std::os::unix::fs::symlink(exe, dir.join("exe")).unwrap();
        let _ = fs::remove_file(dir.join("ns/pid"));
        std::os::unix::fs::symlink("pid:[4026531836]", dir.join("ns/pid")).unwrap();
    }

    pub fn read(&self, path: impl AsRef<Path>) -> String {
        fs::read_to_string(self.root.join(path)).unwrap_or_default()
    }

    /// The configuration pointing at this tree.
    pub fn config(&self) -> AppsConfig {
        let mut config = AppsConfig::new(self.runtime(), self.state_home(), vec![self.data()]);
        config.roots = KernelRoots {
            cgroup_mount: self.cgroup_mount(),
            proc_root: self.proc(),
            sys_root: self.sys(),
        };
        config
    }

    /// Writes a desktop entry into the data directory.
    pub fn desktop_entry(&self, id: &str, text: &str) {
        let dir = self.data().join("applications");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(id), text).unwrap();
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A fake HyperWM.
#[derive(Default)]
pub struct FakeCompositor {
    pub clients: Mutex<Vec<ClientWindow>>,
    pub calls: Mutex<Vec<String>>,
}

impl FakeCompositor {
    pub fn add_client(&self, address: u64, pid: u32, class: &str) {
        self.clients.lock().unwrap().push(ClientWindow {
            address,
            pid,
            class: class.to_owned(),
            xwayland: false,
        });
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Compositor for FakeCompositor {
    fn clients(&self) -> io::Result<Vec<ClientWindow>> {
        Ok(self.clients.lock().unwrap().clone())
    }
    fn close_window(&self, address: u64) -> io::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("close {address:x}"));
        Ok(())
    }
    fn focus_window(&self, address: u64) -> io::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("focus {address:x}"));
        Ok(())
    }
    fn background_freeze(&self, pid: u32, frozen: bool) -> io::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("freeze {pid} {}", u8::from(frozen)));
        Ok(())
    }
}

/// A recording D-Bus side.
#[derive(Default)]
pub struct FakeBus {
    pub events: Mutex<Vec<String>>,
    pub dialogs: Mutex<Vec<(Vec<String>, u32)>>,
}

impl FakeBus {
    pub fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    pub fn has(&self, prefix: &str) -> bool {
        self.events().iter().any(|e| e.starts_with(prefix))
    }

    fn push(&self, event: String) {
        self.events.lock().unwrap().push(event);
    }
}

impl Bus for FakeBus {
    fn apps_changed(&self) {
        self.push("changed".into());
    }
    fn background_enabled_changed(&self, enabled: bool) {
        self.push(format!("background {enabled}"));
    }
    fn state_requested(&self, instance: &str) {
        self.push(format!("state-requested {instance}"));
    }
    fn freezing(&self, instance: &str, serial: u32) {
        self.push(format!("freezing {instance} {serial}"));
    }
    fn thawed(&self, instance: &str) {
        self.push(format!("thawed {instance}"));
    }
    fn open_memory_dialog(&self, candidates: Vec<AppEntry>, serial: u32) {
        self.dialogs
            .lock()
            .unwrap()
            .push((candidates.into_iter().map(|(id, _)| id).collect(), serial));
        self.push(format!("dialog {serial}"));
    }
    fn close_memory_dialog(&self) {
        self.push("dialog-close".into());
    }
    fn activate_application(&self, request: DbusActivation) {
        self.push(format!("activate {} {}", request.name, request.path));
    }
    fn watch_frozen(&self, names: Vec<(String, String)>) {
        self.push(format!("watch {}", names.len()));
    }
    fn resolve_caller(&self, instance: &str, caller: &str) {
        self.push(format!("resolve {instance} {caller}"));
    }
}

/// A model on a fake tree, set up, with a fake HyperWM and bus.
pub struct Fixture {
    pub tree: Tree,
    pub apps: Apps,
    pub compositor: Arc<FakeCompositor>,
    pub bus: Arc<FakeBus>,
}

impl Fixture {
    pub fn new(tag: &str, settings: AppSettings) -> Fixture {
        Fixture::with_config(tag, settings, |_| {})
    }

    pub fn with_config(
        tag: &str,
        settings: AppSettings,
        adjust: impl FnOnce(&mut AppsConfig),
    ) -> Fixture {
        let tree = Tree::new(tag);
        let mut config = tree.config();
        adjust(&mut config);
        let apps = Apps::new(config, settings);
        apps.setup().expect("the fake tree's layout");
        let compositor = Arc::new(FakeCompositor::default());
        let bus = Arc::new(FakeBus::default());
        apps.set_compositor(compositor.clone());
        apps.set_bus(bus.clone());
        Fixture {
            tree,
            apps,
            compositor,
            bus,
        }
    }

    /// The app entries by app id.
    pub fn entries(
        &self,
    ) -> HashMap<String, HashMap<String, hyperde_dbus::zbus::zvariant::OwnedValue>> {
        self.apps.running_apps().into_iter().collect()
    }

    pub fn flag(&self, app_id: &str, key: &str) -> bool {
        let entries = self.entries();
        let value = &entries[app_id][key];
        bool::try_from(&**value).unwrap()
    }
}

/// A child process the test owns (killed and reaped on drop).
pub struct Owned(pub Child);

impl Owned {
    pub fn sleep() -> Owned {
        Owned(
            Command::new("sleep")
                .arg("60")
                .stdin(Stdio::null())
                .spawn()
                .expect("sleep"),
        )
    }

    pub fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Waits until `check` holds (up to 10 s).
pub fn wait_for(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    check()
}

/// Whether a process the test started is gone (reaped by its owner or a
/// zombie).
pub fn gone(pid: u32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| state == "Z" || state == "X"),
    }
}
