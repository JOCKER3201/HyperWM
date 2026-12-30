// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The rigs of the cgroup delegation tests (tests/delegate.rs in this crate and
// the apps' setup tests in crates/hyperde/tests/zram_apps.rs): a machine
// without systemd, and the same machine with the caller inside its login
// session's cgroup (elogind's flat layout).

use std::collections::HashMap;
use std::sync::Arc;

use hyperde_dbus::memory::MemoryHandler;
use hyperde_zram::CONFIG_PATH;
use hyperde_zram::authority::Credentials;
use hyperde_zram::service::MemoryService;
use zbus::fdo;
use zbus::zvariant::OwnedValue;

use super::{FakeAuthority, Sim};

pub const CALLER: &str = ":1.42";
pub const MOUNT: &str = "/sys/fs/cgroup";
pub const FILES: [&str; 4] = [
    "cgroup.procs",
    "cgroup.subtree_control",
    "cgroup.freeze",
    "cgroup.kill",
];

pub type Dict = HashMap<String, OwnedValue>;

pub struct Rig {
    pub sim: Arc<Sim>,
    pub service: MemoryService,
    pub authority: Arc<FakeAuthority>,
}

/// A machine without systemd: every controller in the root cgroup, and the
/// caller (process 500 of user 1000 in login session 7) sitting in the root
/// cgroup, where a dinit service or a login left it.
pub fn rig(tag: &str) -> Rig {
    let sim = Sim::new(&format!("delegate-{tag}"));
    sim.add_cgroup_root(&["cpuset", "cpu", "io", "memory", "pids"]);
    sim.add_process(500, 1, 1000, 100, 0, 7);
    sim.set_cgroup_of(500, "/");
    let authority = FakeAuthority::new(true);
    *authority.credentials.lock().unwrap() = Credentials {
        uid: 1000,
        pid: 500,
    };
    let service = MemoryService::new(sim.system(), authority.clone(), CONFIG_PATH);
    sim.clear_log();
    Rig {
        sim,
        service,
        authority,
    }
}

impl Rig {
    pub fn delegate(&self) -> fdo::Result<Dict> {
        self.service.delegate_cgroup(Some(CALLER.into()))
    }

    pub fn untouched(&self) {
        let log = self.sim.log();
        assert!(
            log.iter().all(|l| !l.starts_with("mkdir ")
                && !l.starts_with("chown ")
                && !l.contains("cgroup.procs")),
            "{log:?}"
        );
    }
}

pub fn text(d: &Dict, key: &str) -> String {
    <&str>::try_from(&d[key]).unwrap().to_owned()
}

pub fn flag(d: &Dict, key: &str) -> bool {
    bool::try_from(&d[key]).unwrap()
}

pub fn list(d: &Dict, key: &str) -> Vec<String> {
    Vec::<String>::try_from(d[key].try_clone().unwrap()).unwrap()
}

pub fn words(sim: &Sim, path: &str) -> Vec<String> {
    sim.get(path)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

pub const LAYOUT: &str = "/hyperde/user-1000/session-7";

pub const SESSION: &str = "/7";
pub const NESTED: &str = "/7/hyperde";
pub const LOGIN: &str = "/7/login";

/// The rig, with the caller in its login session's cgroup `/7` beside the
/// display manager's session process (process 400 of root, same session).
pub fn session_rig(tag: &str) -> Rig {
    let r = rig(tag);
    r.sim.add_process(400, 1, 0, 90, 0, 7);
    r.sim.set_cgroup_of(400, SESSION);
    r.sim.set_cgroup_of(500, SESSION);
    r.sim.clear_log();
    r
}

/// The login session elogind reads from a cgroup path: its first component.
pub fn session_of(sim: &Sim, pid: u32) -> String {
    let line = sim.cgroup_of(pid);
    let path = line.strip_prefix("0::/").unwrap();
    path.split('/').next().unwrap().to_owned()
}

/// What a session that did not wait for the helper's answer leaves in its
/// login session's cgroup `/7` (on the rig of [`session_rig`]): the
/// compositor (process 600) the caller started, and its instance (610); a
/// setuid program of the caller (620), whose ids are not all the user's; and a
/// process of the user that the display manager started beside the caller
/// (700). The log is cleared.
pub fn descendants_scene(r: &Rig) {
    // The compositor HyperDE started, and its instance below it.
    r.sim.add_process(600, 500, 1000, 110, 0, 7);
    r.sim.add_process(610, 600, 1000, 111, 0, 7);
    // A setuid program the caller started: not all four ids are the user's.
    r.sim.add_process(620, 500, 0, 112, 0, 7);
    // A process of the user that the display manager started beside it.
    r.sim.add_process(700, 400, 1000, 95, 0, 7);
    for pid in [600, 610, 620, 700] {
        r.sim.set_cgroup_of(pid, SESSION);
    }
    r.sim.clear_log();
}
