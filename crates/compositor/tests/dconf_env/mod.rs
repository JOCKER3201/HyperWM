// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test support: the private dconf environment of the tests of the
// dconf bridge for GTK applications (the cursor theme sync to GSettings,
// SPEC D3): directories under the target's temporary directory, a private
// dbus-daemon started and stopped by its PID, and hypertk-dconf's writer
// service in a thread of the test. The configuration itself is in Lua files
// (tests/lua_env); nothing in this module is used for it. Nothing here
// touches the user's session bus, $HOME, ~/.config, $XDG_RUNTIME_DIR, /tmp or
// the user's dconf database.

#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hypertk_dconf::service::{self, ServiceOptions};
use hypertk_dconf::{Bus, Client, ClientOptions, DconfPaths, Profile};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// The private environment.
pub struct DconfEnv {
    pub dir: PathBuf,
    pub paths: DconfPaths,
    pub address: String,
    daemon: Option<Child>,
    stop: Arc<AtomicBool>,
    service: Option<JoinHandle<()>>,
}

fn dbus_daemon() -> Option<PathBuf> {
    ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

impl DconfEnv {
    /// Directories, a private bus and the writer service; `None` (after
    /// printing "skipped") when dbus-daemon is not installed.
    pub fn start(tag: &str) -> Option<DconfEnv> {
        let Some(daemon) = dbus_daemon() else {
            println!("skipped: dbus-daemon is not installed");
            return None;
        };
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "cfg-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let config_home = dir.join("config");
        let runtime_dir = dir.join("run");
        for d in [
            &config_home,
            &runtime_dir,
            &dir.join("etc"),
            &dir.join("share"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let paths = DconfPaths {
            config_home,
            runtime_dir: runtime_dir.clone(),
            sysconf_dir: dir.join("etc"),
            data_dirs: vec![dir.join("share")],
        };

        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                runtime_dir.join("bus").display()
            ),
        )
        .unwrap();
        let mut child = Command::new(daemon)
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start dbus-daemon");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line.trim().to_string();
        assert!(!address.is_empty(), "dbus-daemon printed no address");

        let stop = Arc::new(AtomicBool::new(false));
        let service_options = ServiceOptions {
            paths: paths.clone(),
            bus: Bus::Address(address.clone()),
        };
        let s = stop.clone();
        let service = std::thread::spawn(move || {
            service::run(service_options, Some(s)).expect("dconf service");
        });

        let env = DconfEnv {
            dir,
            paths,
            address,
            daemon: Some(child),
            stop,
            service: Some(service),
        };
        env.wait_for_writer();
        Some(env)
    }

    fn wait_for_writer(&self) {
        let connection = zbus::blocking::connection::Builder::address(self.address.as_str())
            .unwrap()
            .build()
            .unwrap();
        let proxy = zbus::blocking::fdo::DBusProxy::new(&connection).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let name = zbus::names::BusName::try_from(hypertk_dconf::WRITER_BUS_NAME).unwrap();
        while !proxy.name_has_owner(name.clone()).unwrap_or(false) {
            assert!(Instant::now() < deadline, "the dconf writer did not appear");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The client options of this environment.
    pub fn options(&self) -> ClientOptions {
        ClientOptions {
            profile: Some(Profile::default_profile()),
            paths: Some(self.paths.clone()),
            bus: Bus::Address(self.address.clone()),
        }
    }

    /// A second client (another writer, as the settings application).
    pub fn client(&self) -> Client {
        Client::new(self.options()).expect("dconf client")
    }
}

impl Drop for DconfEnv {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = self.service.take() {
            let _ = s.join();
        }
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Calls `f` until it is true or `timeout` passes.
pub fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if f() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
