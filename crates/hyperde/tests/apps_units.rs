// Smaller parts of the background apps (unit hyperde-apps): the
// configuration's defaults and `apps` keys (docs/BACKGROUND.md's proposed
// values), the launch helpers, the spare rules, the PipeWire nodes per process
// (PipeWire's registry properties `client.id`, `pipewire.sec.pid`,
// `application.process.id`), HyperWM's requests as the model sends them (to a
// fake request socket under the target directory), and the model's event
// intake from hyperde-session's parsed socket2 lines.

mod apps_support;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apps_support::{Fixture, wait_for};
use hyperde::apps::settings::AppSettings;
use hyperde::apps::{AppsConfig, Compositor, launch, pipewire, spare};
use hyperde::hyperwm::{Event, HyperWm};
use hypertk_pipewire::{Global, ObjectType, Properties};

#[test]
fn config_defaults_and_keys() {
    let config = AppsConfig::from_lookup(|name| match name {
        "HOME" => Some("/srv/user".into()),
        "XDG_RUNTIME_DIR" => Some("/run/user/1".into()),
        "XDG_DATA_DIRS" => Some("/usr/share:/opt/share".into()),
        _ => None,
    });
    assert_eq!(config.runtime_dir, PathBuf::from("/run/user/1"));
    assert_eq!(config.state_home, PathBuf::from("/srv/user/.local/state"));
    assert_eq!(
        config.data_dirs,
        vec![
            PathBuf::from("/srv/user/.local/share"),
            PathBuf::from("/usr/share"),
            PathBuf::from("/opt/share")
        ]
    );
    // The values docs/BACKGROUND.md proposes.
    assert_eq!(config.stop_grace, Duration::from_secs(5));
    assert_eq!(config.nap_cpu_max, (5000, 100_000));
    assert_eq!(config.freeze_ack_timeout, Duration::from_secs(2));
    assert_eq!(config.psi_window, Duration::from_secs(2));
    assert!(!config.nap_never_stop);
    assert_eq!(config.roots.cgroup_mount, PathBuf::from("/sys/fs/cgroup"));

    let mut config = config;
    config.set("nap-cpu-max", "10000 100000").unwrap();
    config.set("stop-grace-ms", "2500").unwrap();
    config.set("nap-never-stop", "true").unwrap();
    config.set("terminal", "foot -e").unwrap();
    config.set("background-oom-score-adj", "5000").unwrap();
    assert_eq!(config.nap_cpu_max, (10_000, 100_000));
    assert_eq!(config.stop_grace, Duration::from_millis(2500));
    assert!(config.nap_never_stop);
    assert_eq!(config.terminal, vec!["foot", "-e"]);
    assert_eq!(
        config.background_oom_score_adj, 1000,
        "clamped to the kernel's range"
    );
    assert!(config.set("nap-cpu-weight", "lots").is_err());
    assert!(config.set("no-such-key", "1").is_err());
}

#[test]
fn launch_helpers() {
    assert_eq!(launch::cgroup_name("org.example.App"), "org.example.App");
    assert_eq!(launch::cgroup_name(".hidden/../x y"), "_hidden_.._x_y");
    assert_eq!(launch::cgroup_name(""), "app");
    assert_eq!(launch::cgroup_name(&"a".repeat(100)).len(), 64);
    assert_eq!(
        launch::command_app_id("FOO=1 env /usr/bin/foot --server"),
        "foot"
    );
    assert_eq!(launch::command_app_id("exec kitty"), "kitty");
    assert_eq!(
        launch::parse_env(&["A=1".into(), "B==2".into(), "=x".into(), "C".into()]),
        vec![
            ("A".to_owned(), "1".to_owned()),
            ("B".to_owned(), "=2".to_owned())
        ]
    );
    assert!(launch::activation_env("").is_empty());
    assert_eq!(launch::activation_env("t").len(), 2);
    assert!(
        launch::spawn(&launch::Spawn::default()).is_err(),
        "an empty command line"
    );
}

#[test]
fn spare_rules() {
    let p = |s: &str| PathBuf::from(s);
    assert!(!spare::is_foreign_child(
        &p("/usr/lib/firefox/firefox"),
        &p("/usr/lib/firefox/firefox")
    ));
    assert!(!spare::is_foreign_child(
        &p("/usr/bin/chromium"),
        &p("/usr/lib/chromium/chrome_crashpad")
    ));
    assert!(!spare::is_foreign_child(
        &p("/usr/bin/foot"),
        &p("/usr/bin/fish")
    ));
    assert!(spare::is_foreign_child(
        &p("/usr/bin/foot"),
        &p("/usr/bin/make")
    ));
    assert!(spare::is_foreign_child(
        &p("/usr/bin/konsole"),
        &p("/usr/local/bin/rsync")
    ));
    assert_eq!(
        spare::mpris_names(&["org.mpris.MediaPlayer2.mpv".into(), "org.example.X".into()]),
        vec!["org.mpris.MediaPlayer2.mpv"]
    );
    let mut table = HashMap::new();
    table.insert("org.example.Sync".to_owned(), vec!["yes".to_owned()]);
    table.insert("org.example.No".to_owned(), vec!["no".to_owned()]);
    assert_eq!(spare::background_allowed(&table), vec!["org.example.Sync"]);
}

fn global(id: u32, object_type: ObjectType, props: &[(&str, &str)]) -> Global {
    Global {
        id,
        permissions: 0o700,
        type_name: String::new(),
        object_type,
        version: 3,
        props: Properties::from_pairs(props.iter().copied()),
    }
}

#[test]
fn pipewire_nodes_per_process() {
    let globals = vec![
        global(30, ObjectType::Client, &[("pipewire.sec.pid", "4100")]),
        global(
            31,
            ObjectType::Client,
            &[("application.process.id", "4200")],
        ),
        global(32, ObjectType::Client, &[("pipewire.sec.pid", "4300")]),
        global(
            40,
            ObjectType::Node,
            &[("client.id", "30"), ("media.class", "Stream/Output/Audio")],
        ),
        global(
            41,
            ObjectType::Node,
            &[("client.id", "31"), ("media.class", "Stream/Input/Video")],
        ),
        global(42, ObjectType::Node, &[("application.process.id", "4400")]),
        global(43, ObjectType::Node, &[("client.id", "99")]),
    ];
    let pids = pipewire::node_pids(&globals);
    let mut pids: Vec<u32> = pids.into_iter().collect();
    pids.sort_unstable();
    // Client 32 has no node.
    assert_eq!(pids, vec![4100, 4200, 4400]);
}

/// A fake HyperWM request socket that answers `ok` and records requests.
fn fake_request_socket(runtime: &std::path::Path, signature: &str) -> Arc<Mutex<Vec<String>>> {
    let dir = runtime.join("hyperwm").join(signature);
    std::fs::create_dir_all(&dir).unwrap();
    let listener = UnixListener::bind(dir.join(".socket.sock")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buffer = [0u8; 8192];
            let n = stream.read(&mut buffer).unwrap_or(0);
            record
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buffer[..n]).into_owned());
            let _ = stream.write_all(b"ok");
        }
    });
    seen
}

#[test]
fn hyperwm_requests() {
    let fixture = Fixture::new("hyperwm-requests", AppSettings::default());
    // A short path: socket addresses have a length limit.
    let runtime = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("ha-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&runtime);
    let seen = fake_request_socket(&runtime, "sig");
    let hyperwm = HyperWm::new(&runtime, "sig");
    Compositor::close_window(&hyperwm, 0x55d0c2a0).unwrap();
    Compositor::focus_window(&hyperwm, 0xabc).unwrap();
    Compositor::background_freeze(&hyperwm, 4321, true).unwrap();
    assert!(wait_for(|| seen.lock().unwrap().len() == 3));
    let seen = seen.lock().unwrap().clone();
    assert!(
        seen[0].ends_with("dispatch requestclose address:0x55d0c2a0"),
        "{seen:?}"
    );
    assert!(
        seen[1].ends_with("dispatch focuswindow address:0xabc"),
        "{seen:?}"
    );
    assert!(seen[2].ends_with("backgroundfreeze 4321 1"), "{seen:?}");
    drop(fixture);
    let _ = std::fs::remove_dir_all(&runtime);
}

#[test]
fn events_from_the_session() {
    let fixture = Fixture::new("events", AppSettings::default());
    fixture.tree.desktop_entry(
        "org.example.Sleeper.desktop",
        "[Desktop Entry]\nType=Application\nName=S\nExec=sleep 30\n",
    );
    let pid = fixture
        .apps
        .launch("org.example.Sleeper", "", &HashMap::new())
        .unwrap();
    fixture
        .compositor
        .add_client(0x91, pid, "org.example.Sleeper");
    fixture.apps.handle_event(&Event::OpenWindow {
        address: 0x91,
        workspace: "1".into(),
        class: "org.example.Sleeper".into(),
        title: "t".into(),
    });
    fixture.apps.handle_event(&Event::BackgroundWindow {
        address: 0x91,
        entered: true,
        pid: pid as i32,
        freezable: true,
        app_id: "org.example.Sleeper".into(),
    });
    assert!(fixture.flag("org.example.Sleeper", "background"));
    fixture.apps.handle_event(&Event::Other {
        name: "activewindowv2".into(),
        data: "91".into(),
    });
    fixture
        .apps
        .handle_event(&Event::BackgroundThaw { pid: pid as i32 });
    fixture
        .apps
        .handle_event(&Event::CloseWindow { address: 0x91 });
    assert!(
        !fixture.flag("org.example.Sleeper", "background"),
        "no window: not in the background"
    );
    fixture.apps.terminate_remaining(Duration::from_millis(500));
}
