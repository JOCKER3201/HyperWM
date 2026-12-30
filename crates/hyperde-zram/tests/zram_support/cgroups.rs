// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Test support of the cgroup delegation (unit hyperde-zram): the simulated
// machine's cgroup v2 hierarchy below /sys/fs/cgroup, which plays the kernel's
// rules as Documentation/admin-guide/cgroup-v2.rst states them: a new cgroup
// gets the control files and the controllers its parent enables for its
// children, a controller is enabled only when the cgroup has it (ENOENT
// otherwise) and, outside the root, only while no process lives in the cgroup
// (EBUSY: the no-internal-process rule), writing a process id to cgroup.procs
// moves the process, rmdir fails while the cgroup has children or processes,
// and cgroup.events reports `populated` for the subtree.

use std::io;
use std::path::Path;

use super::{EBUSY, Sim, errno};

pub const MOUNT: &str = "/sys/fs/cgroup";
const ENOENT: i32 = 2;
const ENOTEMPTY: i32 = 39;

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl Sim {
    /// The root cgroup, with `controllers` available, and nothing below.
    pub fn add_cgroup_root(&self, controllers: &[&str]) {
        self.put(
            &format!("{MOUNT}/cgroup.controllers"),
            &format!("{}\n", controllers.join(" ")),
        );
        self.put(&format!("{MOUNT}/cgroup.subtree_control"), "");
        self.put(&format!("{MOUNT}/cgroup.procs"), "");
    }

    /// Makes a cgroup (and what is above it) as an unprivileged user or the
    /// helper would, with the files the kernel creates.
    pub fn add_cgroup(&self, path: &str) {
        let mut current = MOUNT.to_owned();
        for part in path
            .trim_start_matches('/')
            .split('/')
            .filter(|p| !p.is_empty())
        {
            current = format!("{current}/{part}");
            if !self.path(&current).is_dir() {
                self.cgroup_mkdir(&current);
            }
        }
    }

    /// The files of a new cgroup directory.
    pub(super) fn cgroup_mkdir(&self, dir: &str) {
        std::fs::create_dir(self.path(dir)).unwrap();
        let parent = parent_of(dir);
        let available = self.cgroup_enabled(parent);
        self.put(
            &format!("{dir}/cgroup.controllers"),
            &format!("{}\n", available.join(" ")),
        );
        self.put(&format!("{dir}/cgroup.procs"), "");
        self.put(&format!("{dir}/cgroup.subtree_control"), "");
        self.put(&format!("{dir}/cgroup.freeze"), "0\n");
        self.put(&format!("{dir}/cgroup.kill"), "");
        self.put(&format!("{dir}/cgroup.events"), "populated 0\nfrozen 0\n");
        if available.iter().any(|c| c == "memory") {
            self.put(&format!("{dir}/memory.low"), "0\n");
        }
    }

    /// What `dir` has available (`cgroup.controllers`).
    fn cgroup_controllers(&self, dir: &str) -> Vec<String> {
        self.get(&format!("{dir}/cgroup.controllers"))
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    /// Puts a process into a cgroup (and writes its `/proc/<pid>/cgroup`),
    /// as a login or the init system did before the test.
    pub fn set_cgroup_of(&self, pid: u32, path: &str) {
        self.add_cgroup(path);
        self.move_to_cgroup(
            pid,
            &format!("{MOUNT}{}", if path == "/" { "" } else { path }),
        );
    }

    fn move_to_cgroup(&self, pid: u32, dir: &str) {
        self.forget_process(pid, &self.path(MOUNT));
        let procs = format!("{dir}/cgroup.procs");
        let mut text = self.get(&procs);
        text.push_str(&format!("{pid}\n"));
        self.put(&procs, &text);
        let relative = dir.strip_prefix(MOUNT).unwrap();
        let relative = if relative.is_empty() { "/" } else { relative };
        self.put(&format!("/proc/{pid}/cgroup"), &format!("0::{relative}\n"));
    }

    fn forget_process(&self, pid: u32, dir: &Path) {
        let procs = dir.join("cgroup.procs");
        if let Ok(text) = std::fs::read_to_string(&procs) {
            let kept: String = text
                .lines()
                .filter(|l| l.trim().parse::<u32>().ok() != Some(pid))
                .map(|l| format!("{l}\n"))
                .collect();
            if kept != text {
                std::fs::write(&procs, kept).unwrap();
            }
        }
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                self.forget_process(pid, &entry.path());
            }
        }
    }

    /// The processes in a cgroup (its own list), e.g. `/hyperde/user-1000`.
    pub fn cgroup_procs(&self, path: &str) -> Vec<u32> {
        self.get(&format!("{MOUNT}{path}/cgroup.procs"))
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect()
    }

    /// What `/proc/<pid>/cgroup` says.
    pub fn cgroup_of(&self, pid: u32) -> String {
        self.get(&format!("/proc/{pid}/cgroup")).trim().to_owned()
    }

    /// Whether a cgroup directory exists.
    pub fn has_cgroup(&self, path: &str) -> bool {
        self.path(&format!("{MOUNT}{path}")).is_dir()
    }

    /// Gives a path to a user without going through the file system
    /// interface (the state before the helper ran, as systemd left it).
    pub fn chown_for_test(&self, path: &str, uid: u32) {
        self.state
            .lock()
            .unwrap()
            .owners
            .insert(path.to_owned(), uid);
    }

    /// The owner of a path (0 unless somebody gave it away).
    pub fn owner_of(&self, path: &str) -> u32 {
        self.state
            .lock()
            .unwrap()
            .owners
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    /// Whether anything lives in the directory or below it.
    fn subtree_populated(&self, dir: &Path) -> bool {
        let own = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
        if !own.trim().is_empty() {
            return true;
        }
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().is_dir() && self.subtree_populated(&e.path()))
    }

    /// `cgroup.events` is computed; every other file is the stored one.
    pub(super) fn cgroup_read(&self, path: &str) -> Option<String> {
        let dir = path.strip_prefix(MOUNT)?.strip_suffix("/cgroup.events")?;
        let dir = format!("{MOUNT}{dir}");
        let populated = self.subtree_populated(&self.path(&dir));
        let frozen = self.get(&format!("{dir}/cgroup.freeze")).trim() == "1";
        Some(format!(
            "populated {}\nfrozen {}\n",
            u8::from(populated),
            u8::from(frozen)
        ))
    }

    /// The kernel's rules for a write below the mount. `Ok(true)`: the
    /// write was done here.
    pub(super) fn cgroup_write(&self, path: &str, data: &str) -> io::Result<bool> {
        let Some(rest) = path.strip_prefix(MOUNT) else {
            return Ok(false);
        };
        let Some((dir_rest, file)) = rest.rsplit_once('/') else {
            return Ok(false);
        };
        let dir = format!("{MOUNT}{dir_rest}");
        match file {
            "cgroup.procs" => {
                let pid: u32 = data.trim().parse().map_err(|_| errno(22))?;
                let controlled = !self.cgroup_enabled(&dir).is_empty();
                if controlled && !dir_rest.is_empty() {
                    return Err(errno(EBUSY));
                }
                if !self.path(&format!("/proc/{pid}/status")).exists() {
                    return Err(errno(3));
                }
                self.move_to_cgroup(pid, &dir);
                Ok(true)
            }
            "cgroup.subtree_control" => {
                let available = self.cgroup_controllers(&dir);
                let mut enabled = self.cgroup_enabled(&dir);
                let populated = !self.get(&format!("{dir}/cgroup.procs")).trim().is_empty();
                for token in data.split_whitespace() {
                    if let Some(c) = token.strip_prefix('+') {
                        if !available.iter().any(|a| a == c) {
                            return Err(errno(ENOENT));
                        }
                        if populated && !dir_rest.is_empty() {
                            return Err(errno(EBUSY));
                        }
                        if !enabled.iter().any(|e| e == c) {
                            enabled.push(c.to_owned());
                        }
                    } else if let Some(c) = token.strip_prefix('-') {
                        enabled.retain(|e| e != c);
                    } else {
                        return Err(errno(22));
                    }
                }
                self.put(path, &format!("{}\n", enabled.join(" ")));
                for entry in std::fs::read_dir(self.path(&dir)).unwrap().flatten() {
                    let child = entry.path();
                    if !child.is_dir() {
                        continue;
                    }
                    std::fs::write(
                        child.join("cgroup.controllers"),
                        format!("{}\n", enabled.join(" ")),
                    )
                    .unwrap();
                    if enabled.iter().any(|e| e == "memory") && !child.join("memory.low").exists() {
                        std::fs::write(child.join("memory.low"), "0\n").unwrap();
                    }
                }
                Ok(true)
            }
            "memory.low" if !self.path(path).exists() => Err(errno(ENOENT)),
            _ => Ok(false),
        }
    }

    fn cgroup_enabled(&self, dir: &str) -> Vec<String> {
        self.get(&format!("{dir}/cgroup.subtree_control"))
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    /// `rmdir` of a cgroup: refused with children or processes.
    pub(super) fn cgroup_rmdir(&self, path: &str) -> io::Result<()> {
        let dir = self.path(path);
        if !dir.is_dir() {
            return Err(errno(ENOENT));
        }
        if std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.path().is_dir())
        {
            return Err(errno(ENOTEMPTY));
        }
        if !std::fs::read_to_string(dir.join("cgroup.procs"))
            .unwrap_or_default()
            .trim()
            .is_empty()
        {
            return Err(errno(EBUSY));
        }
        std::fs::remove_dir_all(dir)
    }
}
