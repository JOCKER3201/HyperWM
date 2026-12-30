// The background apps' model on a fake kernel tree (unit hyperde-apps):
// launching into leaf cgroups, adopting process trees when their first window
// maps, napping and the apps spared from the cap, memory.high and memory.low,
// the OOM score, the freezer with its acknowledgement and thaw rules, layer 3
// (stopping HyperTK apps) and layer 4 (the memory dialog), force stop, the
// state store through org.hyperde.AppState's methods, and the power-off
// sequence. Expected behaviour and values come from docs/BACKGROUND.md
// (sections 3.1 to 3.10 and 4) and from the defaults of `AppsConfig`, whose
// values that document proposes (5 s grace, `5000 100000`, 2 s, 10 s).
//
// Only processes this test starts (`sleep`, directly or through the model's
// own launch) are ever signalled; every kernel file is a file of the fake tree.

mod apps_support;

use std::collections::HashMap;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use apps_support::{Fixture, Owned, gone, wait_for};
use hyperde::apps::kernel::PressureLevel;
use hyperde::apps::settings::AppSettings;
use hyperde::apps::{EndProgress, SessionRole};
use hyperde_dbus::zbus::zvariant::{OwnedValue, Str, Value};

const SLEEPER: &str = "[Desktop Entry]\nType=Application\nName=Sleeper\nExec=sleep 30\n";

fn no_options() -> HashMap<String, OwnedValue> {
    HashMap::new()
}

fn option_strs(key: &str, values: &[&str]) -> HashMap<String, OwnedValue> {
    let mut options = HashMap::new();
    options.insert(
        key.to_owned(),
        OwnedValue::try_from(Value::from(
            values.iter().map(|v| v.to_string()).collect::<Vec<_>>(),
        ))
        .unwrap(),
    );
    options
}

fn leaf_of(fixture: &Fixture, pid: u32) -> std::path::PathBuf {
    fixture.apps.cgroup_of(pid).expect("the app's leaf")
}

fn read(path: &std::path::Path, file: &str) -> String {
    fs::read_to_string(path.join(file)).unwrap_or_default()
}

/// Launches the sleeper and waits for its pid in the leaf's cgroup.procs.
fn launch_sleeper(fixture: &Fixture, id: &str) -> (u32, std::path::PathBuf) {
    fixture
        .tree
        .desktop_entry(&format!("{id}.desktop"), SLEEPER);
    let pid = fixture.apps.launch(id, "", &no_options()).expect("launch");
    let leaf = leaf_of(fixture, pid);
    assert!(
        wait_for(|| read(&leaf, "cgroup.procs").trim() == pid.to_string()),
        "the child moves itself into its leaf"
    );
    (pid, leaf)
}

/// Gives a launched app a window (as HyperWM's `openwindow` would).
fn map_window(fixture: &Fixture, address: u64, pid: u32, class: &str) {
    fixture.compositor.add_client(address, pid, class);
    fixture.apps.window_opened(address, class);
}

/// Ends every app (SIGTERM to the processes in their leaves, all started
/// by this test or the model) and any extra child of the model by pid.
fn end(fixture: &Fixture, extra: &[u32]) {
    fixture.apps.terminate_remaining(Duration::from_millis(500));
    for pid in extra {
        if !gone(*pid) {
            terminate(*pid);
        }
    }
    fixture.apps.end_progress();
}

/// SIGTERM to a process the model started for this test.
fn terminate(pid: u32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }
}

#[test]
fn setup_makes_the_layout() {
    let fixture = Fixture::new("layout", AppSettings::default());
    let root = fixture.tree.cgroup_dir("user");
    for leaf in ["session", "compositor", "apps"] {
        assert!(root.join(leaf).is_dir(), "{leaf}");
    }
    assert_eq!(
        read(&root, "cgroup.subtree_control"),
        "+cpu\n+io\n+memory\n"
    );
    assert_eq!(
        read(&root.join("session"), "memory.low"),
        (128u64 << 20).to_string()
    );
    assert_eq!(
        read(&root.join("compositor"), "memory.low"),
        (512u64 << 20).to_string()
    );
    assert_eq!(fixture.apps.cgroup_root(), Some(root.clone()));
    fixture
        .apps
        .place_session_process(4321, SessionRole::Compositor)
        .unwrap();
    assert_eq!(read(&root.join("compositor"), "cgroup.procs"), "4321\n");
}

#[test]
fn launch_into_a_leaf_with_the_environment() {
    let fixture = Fixture::new("launch", AppSettings::default());
    let (pid, leaf) = launch_sleeper(&fixture, "org.example.Sleeper");
    assert_eq!(leaf.parent().unwrap(), fixture.tree.cgroup_dir("user/apps"));
    assert_eq!(
        read(&leaf, "memory.oom.group"),
        "1",
        "layer 5: the whole app"
    );
    // The child resets its inherited oom_score_adj (-100 here) to 0.
    assert_eq!(fixture.tree.read("proc/self/oom_score_adj"), "0");
    let entries = fixture.entries();
    let entry = &entries["org.example.Sleeper"];
    assert_eq!(
        Vec::<u32>::try_from(entry["pids"].try_clone().unwrap()).unwrap(),
        vec![pid]
    );
    assert!(!fixture.flag("org.example.Sleeper", "background"));
    assert!(fixture.bus.has("changed"));

    // The activation token, the options' environment and the entry's Path.
    let out = fixture.tree.root.join("env.out");
    let work = fixture.tree.root.join("work");
    fs::create_dir_all(&work).unwrap();
    fixture.tree.desktop_entry(
        "org.example.Env.desktop",
        &format!(
            "[Desktop Entry]\nType=Application\nName=Env\nPath={}\nExec=sh -c \"env > {}\"\n",
            work.display(),
            out.display()
        ),
    );
    fixture
        .apps
        .launch(
            "org.example.Env",
            "token-7",
            &option_strs("environment", &["FOO=bar", "broken"]),
        )
        .unwrap();
    assert!(wait_for(
        || fs::read_to_string(&out).is_ok_and(|t| t.contains("FOO=bar"))
    ));
    let env = fs::read_to_string(&out).unwrap();
    assert!(
        env.lines().any(|l| l == "XDG_ACTIVATION_TOKEN=token-7"),
        "{env}"
    );
    assert!(env.lines().any(|l| l == "DESKTOP_STARTUP_ID=token-7"));
    assert!(env.lines().any(|l| l == format!("PWD={}", work.display())));

    // Errors: no entry, a missing action.
    assert!(
        fixture
            .apps
            .launch("org.example.Missing", "", &no_options())
            .is_err()
    );
    let mut action = HashMap::new();
    action.insert("action".to_owned(), OwnedValue::from(Str::from("nope")));
    assert!(
        fixture
            .apps
            .launch("org.example.Sleeper", "", &action)
            .is_err()
    );

    // Force stop: SIGTERM, then cgroup.kill after the grace period.
    fixture.apps.force_stop("org.example.Sleeper").unwrap();
    assert!(wait_for(|| {
        fixture.apps.end_progress();
        gone(pid)
    }));
    fixture.apps.tick(Instant::now() + Duration::from_secs(6));
    assert_eq!(read(&leaf, "cgroup.kill"), "1");
    // Once empty the leaf goes.
    fs::write(leaf.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
    fixture.apps.tick(Instant::now() + Duration::from_secs(7));
    assert!(!leaf.exists());
    assert!(fixture.apps.force_stop("org.example.Nothing").is_err());
}

#[test]
fn launch_command_and_dbus_activation() {
    let fixture = Fixture::new("command", AppSettings::default());
    let pid = fixture
        .apps
        .launch_command("exec sleep 30", "", &no_options())
        .unwrap();
    let leaf = leaf_of(&fixture, pid);
    assert!(
        leaf.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("sleep-")
    );
    assert!(wait_for(
        || read(&leaf, "cgroup.procs").trim() == pid.to_string()
    ));
    // The app id becomes the window's class.
    map_window(&fixture, 0xa1, pid, "org.example.Real");
    assert!(fixture.entries().contains_key("org.example.Real"));
    assert!(
        fixture
            .apps
            .launch_command("  ", "", &no_options())
            .is_err()
    );

    fixture.tree.desktop_entry(
        "org.example.Service.desktop",
        "[Desktop Entry]\nType=Application\nName=S\nExec=s\nDBusActivatable=true\n",
    );
    assert_eq!(
        fixture
            .apps
            .launch("org.example.Service", "tok", &no_options())
            .unwrap(),
        0
    );
    assert!(
        fixture
            .bus
            .has("activate org.example.Service /org/example/Service")
    );
    end(&fixture, &[pid]);
}

#[test]
fn napping_memory_and_oom_score() {
    let fixture = Fixture::new("nap", AppSettings::default());
    let (pid, leaf) = launch_sleeper(&fixture, "org.example.Sleeper");
    // A procfs entry for the child, so its OOM score can be raised.
    fixture
        .tree
        .add_process(pid, 1, "/usr/bin/sleep", "/user/apps/x");
    fs::write(leaf.join("memory.stat"), "anon 104857600\nfile 0\n").unwrap();
    fs::write(leaf.join("memory.current"), "209715200\n").unwrap();
    map_window(&fixture, 0xb1, pid, "org.example.Sleeper");
    fixture.apps.tick(Instant::now());
    // In front: memory.low protects it (its usage, up to the cap).
    assert_eq!(read(&leaf, "memory.low"), (200u64 << 20).to_string());

    fixture
        .apps
        .background_window(0xb1, true, pid, true, "org.example.Sleeper");
    assert_eq!(read(&leaf, "cpu.weight"), "20");
    assert_eq!(read(&leaf, "io.weight"), "default 20");
    assert_eq!(read(&leaf, "cpu.max"), "5000 100000");
    // memory.high: the anonymous memory plus the slack, while zram has room.
    assert_eq!(
        read(&leaf, "memory.high"),
        ((100u64 << 20) + (16 << 20)).to_string()
    );
    assert_eq!(read(&leaf, "memory.low"), "0");
    assert_eq!(
        fixture.tree.read(format!("proc/{pid}/oom_score_adj")),
        "500"
    );
    assert!(fixture.flag("org.example.Sleeper", "background"));
    assert!(fixture.flag("org.example.Sleeper", "napped"));
    assert!(
        !fixture.bus.has("state-requested"),
        "only HyperTK apps are asked for their state"
    );

    // zram full: no memory.high.
    fixture.tree.set_zram(1 << 30, 1 << 30);
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "memory.high"), "max");
    fixture.tree.set_zram(8 << 30, 0);

    // Playing media spares it from the cap; the weights stay low.
    fixture.apps.set_playing_pids([pid]);
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "max 100000");
    assert_eq!(read(&leaf, "cpu.weight"), "20");
    assert_eq!(
        read(&leaf, "memory.high"),
        "max",
        "spared apps get no limit"
    );
    assert!(fixture.flag("org.example.Sleeper", "spared"));
    fixture.apps.set_playing_pids([]);
    fixture.apps.set_pipewire_pids([pid]);
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "max 100000");
    fixture.apps.set_pipewire_pids([]);
    fixture.apps.set_inhibitor_pids([pid]);
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "max 100000");
    fixture.apps.set_inhibitor_pids([]);
    fixture
        .apps
        .set_background_allowed(["org.example.Sleeper".to_owned()]);
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "max 100000");
    fixture.apps.set_background_allowed([]);
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "5000 100000");

    // Back in the overview: everything restored.
    fixture
        .apps
        .background_window(0xb1, false, pid, true, "org.example.Sleeper");
    assert_eq!(read(&leaf, "cpu.weight"), "100");
    assert_eq!(read(&leaf, "io.weight"), "default 100");
    assert_eq!(read(&leaf, "cpu.max"), "max 100000");
    assert_eq!(read(&leaf, "memory.high"), "max");
    assert_eq!(fixture.tree.read(format!("proc/{pid}/oom_score_adj")), "0");
    end(&fixture, &[pid]);
}

#[test]
fn never_stop_apps_are_not_napped() {
    let settings = AppSettings {
        never_stop: vec!["org.example.Sleeper".into()],
        ..AppSettings::default()
    };
    let fixture = Fixture::new("never-stop", settings);
    let (pid, leaf) = launch_sleeper(&fixture, "org.example.Sleeper");
    fixture
        .tree
        .add_process(pid, 1, "/usr/bin/sleep", "/user/apps/x");
    map_window(&fixture, 0xc1, pid, "org.example.Sleeper");
    fixture
        .apps
        .background_window(0xc1, true, pid, true, "org.example.Sleeper");
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "", "never written");
    assert_eq!(
        fixture
            .tree
            .read(format!("proc/{pid}/oom_score_adj"))
            .trim(),
        "0",
        "its score is not raised"
    );
    assert!(fixture.flag("org.example.Sleeper", "never_stop"));
    assert!(!fixture.flag("org.example.Sleeper", "napped"));
    end(&fixture, &[pid]);
}

#[test]
fn foreign_children_spare_a_terminal() {
    let fixture = Fixture::new("foreign", AppSettings::default());
    let (pid, leaf) = launch_sleeper(&fixture, "org.example.Term");
    let shell = Owned::sleep();
    let build = Owned::sleep();
    fixture
        .tree
        .add_process(pid, 1, "/usr/bin/foot", "/user/apps/x");
    fixture
        .tree
        .add_process(shell.pid(), pid, "/usr/bin/fish", "/user/apps/x");
    fs::write(
        leaf.join("cgroup.procs"),
        format!("{pid}\n{}\n", shell.pid()),
    )
    .unwrap();
    map_window(&fixture, 0xd1, pid, "org.example.Term");
    fixture
        .apps
        .background_window(0xd1, true, pid, true, "org.example.Term");
    // A shell alone is the terminal's own.
    assert_eq!(read(&leaf, "cpu.max"), "5000 100000");
    // What the shell runs is the user's work.
    fixture
        .tree
        .add_process(build.pid(), shell.pid(), "/usr/bin/make", "/user/apps/x");
    fs::write(
        leaf.join("cgroup.procs"),
        format!("{pid}\n{}\n{}\n", shell.pid(), build.pid()),
    )
    .unwrap();
    fixture.apps.tick(Instant::now());
    assert_eq!(read(&leaf, "cpu.max"), "max 100000");
    fs::write(leaf.join("cgroup.procs"), format!("{pid}\n")).unwrap();
    end(&fixture, &[pid]);
}

#[test]
fn first_window_adopts_the_process_tree() {
    let fixture = Fixture::new("adopt", AppSettings::default());
    let term = Owned::sleep();
    let child = Owned::sleep();
    fixture
        .tree
        .add_process(term.pid(), 1, "/usr/bin/term", "/user/session");
    fixture
        .tree
        .add_process(child.pid(), term.pid(), "/usr/bin/fish", "/user/session");
    map_window(&fixture, 0xe1, term.pid(), "org.example.Term");
    let leaf = leaf_of(&fixture, term.pid());
    assert!(
        leaf.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("org.example.Term-")
    );
    assert_eq!(
        read(&leaf, "cgroup.procs"),
        format!("{}\n{}\n", term.pid(), child.pid())
    );
    assert_eq!(read(&leaf, "memory.oom.group"), "1");

    // A program started from the terminal gets a leaf of its own when its
    // window maps.
    let program = Owned::sleep();
    let relative = format!("/user/apps/{}", leaf.file_name().unwrap().to_string_lossy());
    fixture
        .tree
        .add_process(program.pid(), child.pid(), "/usr/bin/viewer", &relative);
    fs::write(
        leaf.join("cgroup.procs"),
        format!("{}\n{}\n{}\n", term.pid(), child.pid(), program.pid()),
    )
    .unwrap();
    map_window(&fixture, 0xe2, program.pid(), "org.example.Viewer");
    let own = leaf_of(&fixture, program.pid());
    assert_ne!(own, leaf);
    assert_eq!(read(&own, "cgroup.procs"), format!("{}\n", program.pid()));
    let entries = fixture.entries();
    assert!(entries.contains_key("org.example.Term") && entries.contains_key("org.example.Viewer"));

    // A second window of the same process stays in its app.
    map_window(&fixture, 0xe3, program.pid(), "org.example.Viewer");
    assert_eq!(fixture.entries().len(), 2);

    // Protected session processes and other pid namespaces do not map.
    let compositor = Owned::sleep();
    fixture
        .tree
        .add_process(compositor.pid(), 1, "/usr/bin/hyperwm", "/user/compositor");
    fixture
        .apps
        .place_session_process(compositor.pid(), SessionRole::Compositor)
        .unwrap();
    map_window(&fixture, 0xe4, compositor.pid(), "shell");
    let flatpak = Owned::sleep();
    fixture
        .tree
        .add_process(flatpak.pid(), 1, "/app/bin/x", "/user/session");
    let ns = fixture
        .tree
        .proc()
        .join(format!("{}/ns/pid", flatpak.pid()));
    fs::remove_file(&ns).unwrap();
    std::os::unix::fs::symlink("pid:[4026532999]", &ns).unwrap();
    map_window(&fixture, 0xe5, flatpak.pid(), "org.example.Flatpak");
    assert_eq!(fixture.entries().len(), 2);
}

#[test]
fn starting_again_brings_background_windows_back() {
    let fixture = Fixture::new("again", AppSettings::default());
    let (pid, leaf) = launch_sleeper(&fixture, "org.example.Sleeper");
    map_window(&fixture, 0xf1, pid, "org.example.Sleeper");
    fixture
        .apps
        .background_window(0xf1, true, pid, true, "org.example.Sleeper");
    assert_eq!(read(&leaf, "cpu.weight"), "20");
    assert_eq!(
        fixture
            .apps
            .launch("org.example.Sleeper", "", &no_options())
            .unwrap(),
        0
    );
    assert!(fixture.compositor.calls().contains(&"focus f1".to_owned()));
    assert_eq!(read(&leaf, "cpu.weight"), "100", "the cap is lifted first");
    // "New window" always starts one.
    let mut options = HashMap::new();
    options.insert("new_window".to_owned(), OwnedValue::from(true));
    let second = fixture
        .apps
        .launch("org.example.Sleeper", "", &options)
        .unwrap();
    assert_ne!(second, 0);
    // An entry that asks for a new window when started again.
    fixture.tree.desktop_entry(
        "org.example.Fresh.desktop",
        "[Desktop Entry]\nType=Application\nName=F\nExec=sleep 30\nX-HyperDE-StartAgain=new\n",
    );
    let fresh = fixture
        .apps
        .launch("org.example.Fresh", "", &no_options())
        .unwrap();
    map_window(&fixture, 0xf2, fresh, "org.example.Fresh");
    fixture
        .apps
        .background_window(0xf2, true, fresh, true, "org.example.Fresh");
    assert_ne!(
        fixture
            .apps
            .launch("org.example.Fresh", "", &no_options())
            .unwrap(),
        0
    );
    end(&fixture, &[]);
}

/// A HyperTK app: launched, registered (as the D-Bus side links it), with a
/// window.
fn hypertk_app(
    fixture: &Fixture,
    id: &str,
    address: u64,
    caller: &str,
) -> (u32, std::path::PathBuf, String) {
    let (pid, leaf) = launch_sleeper(fixture, id);
    let instance = fixture
        .apps
        .register(Some(caller.to_owned()), id, "")
        .unwrap();
    assert!(fixture.bus.has(&format!("resolve {instance} {caller}")));
    fixture.apps.registration_pid(&instance, pid);
    map_window(fixture, address, pid, id);
    (pid, leaf, instance)
}

#[test]
fn freezing_with_acknowledgement_and_thaw_rules() {
    let settings = AppSettings {
        freeze: true,
        ..AppSettings::default()
    };
    let fixture = Fixture::new("freeze", settings);
    let (pid, leaf, instance) = hypertk_app(&fixture, "org.example.Notes", 0x101, ":1.50");
    assert!(fixture.flag("org.example.Notes", "hypertk"));
    fixture
        .apps
        .background_window(0x101, true, pid, true, "org.example.Notes");
    assert!(
        fixture.bus.has(&format!("state-requested {instance}")),
        "section 3.7"
    );

    let start = Instant::now();
    fixture.apps.tick(start + Duration::from_secs(5));
    assert!(
        !fixture.bus.has("freezing"),
        "10 s after entering the background"
    );
    fixture.apps.tick(start + Duration::from_secs(11));
    assert!(fixture.bus.has(&format!("freezing {instance} 1")));
    // Only the app's own connection may acknowledge.
    assert!(
        fixture
            .apps
            .acknowledge_freezing(Some(":1.99".into()), &instance, 1)
            .is_err()
    );
    fixture
        .apps
        .acknowledge_freezing(Some(":1.50".into()), &instance, 1)
        .unwrap();
    assert_eq!(read(&leaf, "cgroup.freeze"), "1");
    assert!(
        fixture
            .compositor
            .calls()
            .contains(&format!("freeze {pid} 1"))
    );
    assert!(fixture.bus.has("watch 1"), "the bus monitor watches it");
    assert!(fixture.flag("org.example.Notes", "frozen"));

    // HyperWM needs it thawed (backgroundthaw): thawed, frozen again later.
    fixture.apps.background_thaw(pid);
    assert_eq!(read(&leaf, "cgroup.freeze"), "0");
    assert!(
        fixture
            .compositor
            .calls()
            .contains(&format!("freeze {pid} 0"))
    );
    assert!(fixture.bus.has(&format!("thawed {instance}")));
    fixture.apps.tick(Instant::now() + Duration::from_secs(11));
    assert!(fixture.bus.has(&format!("freezing {instance} 2")));
    // No acknowledgement within 2 s: left napped.
    fixture.apps.tick(Instant::now() + Duration::from_secs(14));
    assert!(
        fixture
            .apps
            .acknowledge_freezing(Some(":1.50".into()), &instance, 2)
            .is_err()
    );
    fixture.apps.tick(Instant::now() + Duration::from_secs(40));
    assert!(
        !fixture.bus.has(&format!("freezing {instance} 3")),
        "declined until it comes back"
    );
    assert_eq!(read(&leaf, "cgroup.freeze"), "0");

    // Coming back resets it; leaving again starts over.
    fixture
        .apps
        .background_window(0x101, false, pid, true, "org.example.Notes");
    fixture
        .apps
        .background_window(0x101, true, pid, true, "org.example.Notes");
    fixture.apps.tick(Instant::now() + Duration::from_secs(11));
    assert!(fixture.bus.has(&format!("freezing {instance} 3")));
    fixture
        .apps
        .acknowledge_freezing(Some(":1.50".into()), &instance, 3)
        .unwrap();
    assert_eq!(read(&leaf, "cgroup.freeze"), "1");
    // The shell's Thaw, by app id.
    fixture.apps.thaw("org.example.Notes", 0).unwrap();
    assert_eq!(read(&leaf, "cgroup.freeze"), "0");
    // The bus monitor's thaw.
    fixture.apps.tick(Instant::now() + Duration::from_secs(11));
    fixture
        .apps
        .acknowledge_freezing(Some(":1.50".into()), &instance, 4)
        .unwrap();
    fixture.apps.thaw_for_bus_call(&instance);
    assert_eq!(read(&leaf, "cgroup.freeze"), "0");

    // Work in progress keeps it from freezing (section 3.10).
    let activity = fixture
        .apps
        .begin_activity(Some(":1.50".into()), &instance, "upload")
        .unwrap();
    fixture.apps.tick(Instant::now() + Duration::from_secs(30));
    assert!(!fixture.bus.has(&format!("freezing {instance} 5")));
    assert!(fixture.flag("org.example.Notes", "work_in_progress"));
    fixture
        .apps
        .end_activity(Some(":1.50".into()), &instance, activity)
        .unwrap();
    end(&fixture, &[pid]);
}

#[test]
fn only_freezable_hypertk_apps_freeze() {
    let settings = AppSettings {
        freeze: true,
        freeze_delay: Duration::from_secs(1),
        ..AppSettings::default()
    };
    let fixture = Fixture::new("freeze-only", settings);
    // Not built with HyperTK.
    let (plain, _) = launch_sleeper(&fixture, "org.example.Plain");
    map_window(&fixture, 0x201, plain, "org.example.Plain");
    fixture
        .apps
        .background_window(0x201, true, plain, true, "org.example.Plain");
    // HyperTK, but binds a broadcast global (not freezable).
    let (bound, _, _) = hypertk_app(&fixture, "org.example.Bound", 0x202, ":1.60");
    fixture
        .apps
        .background_window(0x202, true, bound, false, "org.example.Bound");
    fixture.apps.tick(Instant::now() + Duration::from_secs(5));
    assert!(!fixture.bus.has("freezing"));

    // Freezing off (the default): nothing freezes.
    let fixture2 = Fixture::new("freeze-off", AppSettings::default());
    let (pid, _, _) = hypertk_app(&fixture2, "org.example.Notes", 0x203, ":1.61");
    fixture2
        .apps
        .background_window(0x203, true, pid, true, "org.example.Notes");
    fixture2.apps.tick(Instant::now() + Duration::from_secs(60));
    assert!(!fixture2.bus.has("freezing"));
    end(&fixture, &[plain, bound]);
    end(&fixture2, &[pid]);
}

#[test]
fn app_state_methods() {
    let fixture = Fixture::new("state", AppSettings::default());
    assert!(
        fixture
            .apps
            .register(Some(":1.7".into()), "../evil", "")
            .is_err()
    );
    assert!(
        fixture
            .apps
            .register(Some(":1.7".into()), "org.example.Notes", "bad/token")
            .is_err()
    );
    let instance = fixture
        .apps
        .register(Some(":1.7".into()), "org.example.Notes", "")
        .unwrap();
    assert_eq!(instance.len(), 32);
    assert!(
        fixture
            .apps
            .register(Some(":1.8".into()), "org.example.Notes", &instance)
            .is_err(),
        "another connection cannot take the instance"
    );
    fixture
        .apps
        .push_state(Some(":1.7".into()), &instance, b"tab=2", false)
        .unwrap();
    assert_eq!(
        fixture
            .apps
            .restore(Some(":1.7".into()), &instance)
            .unwrap(),
        b"tab=2"
    );
    assert!(
        fixture
            .apps
            .restore(Some(":1.8".into()), &instance)
            .is_err()
    );
    assert_eq!(
        fixture
            .apps
            .state_store()
            .get("org.example.Notes", &instance)
            .unwrap(),
        b"tab=2",
        "kept outside the app"
    );
    fixture
        .apps
        .change_unsaved(Some(":1.7".into()), &instance, true)
        .unwrap();
    fixture
        .apps
        .change_unsaved(Some(":1.7".into()), &instance, false)
        .unwrap();
    assert!(
        fixture
            .apps
            .change_unsaved(Some(":1.7".into()), &instance, false)
            .is_err()
    );
    let a = fixture
        .apps
        .begin_activity(Some(":1.7".into()), &instance, "a")
        .unwrap();
    let b = fixture
        .apps
        .begin_activity(Some(":1.7".into()), &instance, "b")
        .unwrap();
    assert_ne!(a, b);
    fixture
        .apps
        .end_activity(Some(":1.7".into()), &instance, a)
        .unwrap();
    assert!(
        fixture
            .apps
            .end_activity(Some(":1.7".into()), &instance, a)
            .is_err()
    );
    // The connection leaves the bus: the registration ends.
    fixture.apps.bus_name_lost(":1.7");
    assert!(
        fixture
            .apps
            .push_state(Some(":1.7".into()), &instance, b"x", false)
            .is_err()
    );
    // The same token may register again (an app started again with it).
    assert_eq!(
        fixture
            .apps
            .register(Some(":1.9".into()), "org.example.Notes", &instance)
            .unwrap(),
        instance
    );
    assert_eq!(
        fixture
            .apps
            .restore(Some(":1.9".into()), &instance)
            .unwrap(),
        b"tab=2"
    );
}

#[test]
fn layer_3_stops_hypertk_apps_and_brings_them_back() {
    let fixture = Fixture::new("layer3", AppSettings::default());
    let out = fixture.tree.root.join("instance.out");
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Notes\nExec=sh -c \"echo $HYPERDE_APP_INSTANCE > {} ; exec sleep 30\"\n",
        out.display()
    );
    let (pid, leaf, instance) = hypertk_app(&fixture, "org.example.Notes", 0x301, ":1.70");
    fixture
        .tree
        .desktop_entry("org.example.Notes.desktop", &entry);
    fixture
        .apps
        .push_state(Some(":1.70".into()), &instance, b"doc=7", false)
        .unwrap();
    // Kept out: unsaved changes, the never-stop list, apps in front, other apps.
    let (busy, busy_leaf, busy_instance) =
        hypertk_app(&fixture, "org.example.Busy", 0x302, ":1.71");
    fixture
        .apps
        .change_unsaved(Some(":1.71".into()), &busy_instance, true)
        .unwrap();
    let (plain, plain_leaf) = launch_sleeper(&fixture, "org.example.Plain");
    map_window(&fixture, 0x303, plain, "org.example.Plain");
    for (address, p, id) in [
        (0x301, pid, "org.example.Notes"),
        (0x302, busy, "org.example.Busy"),
        (0x303, plain, "org.example.Plain"),
    ] {
        fixture.apps.background_window(address, true, p, true, id);
    }

    let t0 = Instant::now();
    fixture.apps.tick(t0);
    // 200 ms of "some" stall in 2 s: layer 3.
    fixture.tree.set_pressure(200_000, 0);
    fixture.apps.tick(t0 + Duration::from_secs(2));
    assert_eq!(fixture.apps.pressure_level(), PressureLevel::Stop);
    assert_eq!(read(&leaf, "cgroup.kill"), "1");
    assert_eq!(read(&busy_leaf, "cgroup.kill"), "");
    assert_eq!(
        read(&plain_leaf, "cgroup.kill"),
        "",
        "other apps are never stopped by the system"
    );
    // Reclaim (layer 1) wrote to the background apps that are not spared.
    assert!(
        read(&plain_leaf, "memory.reclaim").is_empty()
            || read(&plain_leaf, "memory.reclaim").contains("swappiness")
    );

    // The kernel empties the leaf; the app is listed as stopped by the
    // system, and its state stays.
    // (The fake cgroup.kill killed nothing: the child is ended here.)
    terminate(pid);
    assert!(wait_for(|| {
        fixture.apps.end_progress();
        gone(pid)
    }));
    fs::write(leaf.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
    fixture.apps.window_closed(0x301);
    fixture.apps.tick(t0 + Duration::from_secs(3));
    let entries = fixture.entries();
    let stopped = &entries["org.example.Notes"];
    assert!(bool::try_from(&*stopped["stopped_by_system"]).unwrap());
    assert_eq!(<&str>::try_from(&*stopped["instance"]).unwrap(), instance);
    assert_eq!(
        fixture
            .apps
            .state_store()
            .get("org.example.Notes", &instance)
            .unwrap(),
        b"doc=7"
    );

    // Starting it again passes its token.
    let again = fixture
        .apps
        .launch("org.example.Notes", "", &no_options())
        .unwrap();
    assert!(wait_for(
        || fs::read_to_string(&out).is_ok_and(|t| !t.trim().is_empty())
    ));
    assert_eq!(fs::read_to_string(&out).unwrap().trim(), instance);
    // The pid we killed through the fake cgroup.kill is the model's child.
    end(&fixture, &[pid, busy, plain, again]);
}

#[test]
fn layer_4_asks_the_user() {
    let fixture = Fixture::with_config("layer4", AppSettings::default(), |c| {
        c.stop_grace = Duration::from_millis(200)
    });
    let (old, old_leaf) = launch_sleeper(&fixture, "org.example.Old");
    let (recent, _) = launch_sleeper(&fixture, "org.example.Recent");
    let (front, front_leaf) = launch_sleeper(&fixture, "org.example.Front");
    map_window(&fixture, 0x401, old, "org.example.Old");
    map_window(&fixture, 0x402, recent, "org.example.Recent");
    map_window(&fixture, 0x403, front, "org.example.Front");
    fs::write(front_leaf.join("memory.current"), "1000\n").unwrap();
    fs::write(old_leaf.join("memory.current"), "5000\n").unwrap();
    fixture
        .apps
        .background_window(0x401, true, old, true, "org.example.Old");
    std::thread::sleep(Duration::from_millis(5));
    fixture
        .apps
        .background_window(0x402, true, recent, true, "org.example.Recent");

    let t0 = Instant::now();
    let mut full = 0u64;
    let mut tick = |fixture: &Fixture, secs: u64, add: u64| {
        full += add;
        fixture.tree.set_pressure(full * 2, full);
        fixture.apps.tick(t0 + Duration::from_secs(secs));
    };
    tick(&fixture, 0, 0);
    // 200 ms of "full" stall in 2 s: layer 4.
    tick(&fixture, 2, 200_000);
    assert_eq!(fixture.apps.pressure_level(), PressureLevel::Ask);
    let dialogs = fixture.bus.dialogs.lock().unwrap().clone();
    assert_eq!(dialogs.len(), 1);
    // The least recently used background app first, then the other
    // background one, then the app in front.
    assert_eq!(
        dialogs[0].0,
        vec!["org.example.Old", "org.example.Recent", "org.example.Front"]
    );
    let serial = dialogs[0].1;
    assert_eq!(
        fixture
            .apps
            .memory_candidates()
            .first()
            .map(|(id, _)| id.clone())
            .as_deref(),
        Some("org.example.Old")
    );
    // Not now: no dialog for a while, unless the stall doubles.
    fixture.apps.memory_dialog_not_now(serial);
    fixture.apps.memory_dialog_closed(serial);
    tick(&fixture, 4, 200_000);
    assert_eq!(fixture.bus.dialogs.lock().unwrap().len(), 1);
    tick(&fixture, 6, 400_000);
    assert_eq!(fixture.bus.dialogs.lock().unwrap().len(), 2);
    let serial = fixture.bus.dialogs.lock().unwrap()[1].1;
    // A stale answer does nothing; Close closes the chosen app: close
    // requests, SIGTERM after the grace period, cgroup.kill after another.
    fixture
        .apps
        .memory_dialog_chosen(serial + 7, "org.example.Recent");
    assert!(
        fixture
            .compositor
            .calls()
            .iter()
            .all(|c| !c.starts_with("close"))
    );
    fixture.apps.memory_dialog_chosen(serial, "org.example.Old");
    assert!(fixture.compositor.calls().contains(&"close 401".to_owned()));
    assert!(!gone(old));
    fixture
        .apps
        .tick(Instant::now() + Duration::from_millis(300));
    assert!(wait_for(|| {
        fixture.apps.end_progress();
        gone(old)
    }));
    fixture.apps.tick(Instant::now() + Duration::from_secs(1));
    assert_eq!(read(&old_leaf, "cgroup.kill"), "1");
    // Closed without an answer counts as Not now.
    fixture.apps.memory_dialog_closed(serial);
    end(&fixture, &[recent, front]);
}

#[test]
fn power_off_sequence() {
    let fixture = Fixture::new("power-off", AppSettings::default());
    let (tk, tk_leaf, instance) = hypertk_app(&fixture, "org.example.Saved", 0x501, ":1.80");
    let (dirty, dirty_leaf, dirty_instance) =
        hypertk_app(&fixture, "org.example.Dirty", 0x502, ":1.81");
    fixture
        .apps
        .change_unsaved(Some(":1.81".into()), &dirty_instance, true)
        .unwrap();
    let (plain, plain_leaf) = launch_sleeper(&fixture, "org.example.Plain");
    map_window(&fixture, 0x503, plain, "org.example.Plain");
    fixture
        .apps
        .push_state(Some(":1.80".into()), &instance, b"s", false)
        .unwrap();

    let progress = fixture.apps.begin_session_end(Duration::from_secs(1));
    // The HyperTK app without unsaved changes is killed at once.
    assert_eq!(read(&tk_leaf, "cgroup.kill"), "1");
    assert_eq!(read(&dirty_leaf, "cgroup.kill"), "");
    let calls = fixture.compositor.calls();
    assert!(calls.contains(&"close 502".to_owned()) && calls.contains(&"close 503".to_owned()));
    assert!(!calls.contains(&"close 501".to_owned()));
    assert_eq!(progress, EndProgress { remaining: 2 });

    // The fake kernel empties the killed leaf; the others empty when their
    // processes are gone.
    fs::write(tk_leaf.join("cgroup.events"), "populated 0\n").unwrap();
    let watcher = {
        let leaves = vec![(dirty, dirty_leaf.clone()), (plain, plain_leaf.clone())];
        std::thread::spawn(move || {
            for (pid, leaf) in leaves {
                if wait_for(|| gone(pid)) {
                    fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
                }
            }
        })
    };
    let _ = tk;
    let done = fixture.apps.terminate_remaining(Duration::from_secs(5));
    watcher.join().unwrap();
    assert!(gone(dirty) && gone(plain), "SIGTERM reached them");
    assert_eq!(done, EndProgress { remaining: 0 });
    assert!(
        !fixture.apps.state_store().runtime_dir().exists(),
        "the session's states are cleared"
    );
}

#[test]
fn background_switch_is_announced() {
    let fixture = Fixture::new("switch", AppSettings::default());
    assert!(!fixture.apps.background_enabled());
    fixture.apps.set_background_enabled(true);
    fixture.apps.set_background_enabled(true);
    assert!(fixture.apps.background_enabled());
    assert_eq!(
        fixture
            .bus
            .events()
            .iter()
            .filter(|e| *e == "background true")
            .count(),
        1
    );
}

// ---- the review of the session's security --------------------------------

// docs/BACKGROUND.md sections 1 (decisions 6 and 10), 3.4 and 3.6: only an
// app built with HyperTK is stopped by the system or killed at once at power
// off. A HyperTK program started from a terminal registers from inside the
// terminal's leaf; that must not make the terminal (and everything running
// in it) a HyperTK app. The program's own first window makes it an app of
// its own, which is a HyperTK one.
#[test]
fn a_hypertk_process_inside_another_app_does_not_make_it_a_hypertk_app() {
    let fixture = Fixture::new("registrant-inside", AppSettings::default());
    let (term, term_leaf) = launch_sleeper(&fixture, "org.example.Term");
    map_window(&fixture, 0x811, term, "org.example.Term");
    let tool = Owned::sleep();
    let relative = format!(
        "/user/apps/{}",
        term_leaf.file_name().unwrap().to_string_lossy()
    );
    fixture
        .tree
        .add_process(tool.pid(), term, "/usr/bin/tool", &relative);
    fs::write(
        term_leaf.join("cgroup.procs"),
        format!("{term}\n{}\n", tool.pid()),
    )
    .unwrap();
    let instance = fixture
        .apps
        .register(Some(":1.90".into()), "org.example.Tool", "")
        .unwrap();
    fixture.apps.registration_pid(&instance, tool.pid());
    assert!(
        !fixture.flag("org.example.Term", "hypertk"),
        "the terminal is not built with HyperTK"
    );
    // Another window of the terminal links nothing either.
    map_window(&fixture, 0x812, term, "org.example.Term");
    assert!(!fixture.flag("org.example.Term", "hypertk"));

    // Layer 3 does not stop the terminal: it is not a HyperTK app.
    fixture
        .apps
        .background_window(0x811, true, term, true, "org.example.Term");
    fixture
        .apps
        .background_window(0x812, true, term, true, "org.example.Term");
    let t0 = Instant::now();
    fixture.apps.tick(t0);
    fixture.tree.set_pressure(200_000, 0);
    fixture.apps.tick(t0 + Duration::from_secs(2));
    assert_eq!(fixture.apps.pressure_level(), PressureLevel::Stop);
    assert_eq!(
        read(&term_leaf, "cgroup.kill"),
        "",
        "never stopped by the system"
    );
    assert!(!fixture.flag("org.example.Term", "stopped_by_system"));

    // The program's own window: an app of its own, built with HyperTK.
    fixture
        .apps
        .background_window(0x811, false, term, true, "org.example.Term");
    map_window(&fixture, 0x813, tool.pid(), "org.example.Tool");
    let tool_leaf = leaf_of(&fixture, tool.pid());
    assert_ne!(tool_leaf, term_leaf);
    assert!(fixture.flag("org.example.Tool", "hypertk"));
    assert!(!fixture.flag("org.example.Term", "hypertk"));

    // Power off: the terminal gets the usual close requests and is not
    // killed at once; the HyperTK program without unsaved changes is.
    fixture.apps.begin_session_end(Duration::from_secs(1));
    assert_eq!(read(&term_leaf, "cgroup.kill"), "");
    let calls = fixture.compositor.calls();
    assert!(calls.contains(&"close 811".to_owned()) && calls.contains(&"close 812".to_owned()));
    assert_eq!(read(&tool_leaf, "cgroup.kill"), "1");
    assert!(!calls.contains(&"close 813".to_owned()));
    end(&fixture, &[term]);
}

// docs/BACKGROUND.md sections 1 and 3.3: at power off a HyperTK app without
// unsaved changes is killed at once, but not one that runs programs that are
// not its own helpers (a HyperTK terminal with an editor in it): the editor
// is not built with HyperTK and gets the usual close requests with its app.
#[test]
fn power_off_does_not_kill_at_once_a_hypertk_app_running_other_programs() {
    let fixture = Fixture::new("power-off-foreign", AppSettings::default());
    let (term, term_leaf, _instance) =
        hypertk_app(&fixture, "org.example.Terminal", 0x941, ":1.95");
    let editor = Owned::sleep();
    fixture
        .tree
        .add_process(term, 1, "/usr/bin/terminal", "/user/apps/x");
    fixture
        .tree
        .add_process(editor.pid(), term, "/usr/bin/vi", "/user/apps/x");
    fs::write(
        term_leaf.join("cgroup.procs"),
        format!("{term}\n{}\n", editor.pid()),
    )
    .unwrap();
    let (tk, tk_leaf, _) = hypertk_app(&fixture, "org.example.Saved", 0x942, ":1.96");

    fixture.apps.begin_session_end(Duration::from_secs(1));
    assert_eq!(read(&term_leaf, "cgroup.kill"), "", "not killed at once");
    assert!(
        fixture.compositor.calls().contains(&"close 941".to_owned()),
        "its windows get the close requests"
    );
    assert_eq!(
        read(&tk_leaf, "cgroup.kill"),
        "1",
        "a HyperTK app on its own is killed at once"
    );
    fs::write(term_leaf.join("cgroup.procs"), format!("{term}\n")).unwrap();
    let _ = tk;
    end(&fixture, &[term]);
}

// A model without cgroups (no delegated root): an app is its main process's
// tree. The main process is bound to its handle when it is adopted; once it
// has exited, its number may belong to an unrelated process (simulated here
// by the fake procfs entry that stays, with a child of the test under it),
// which a force stop must never signal.
#[test]
fn a_main_process_that_exited_is_never_signalled_through_its_number() {
    let tree = apps_support::Tree::new("pid-reuse");
    let apps = hyperde::apps::Apps::new(tree.config(), AppSettings::default());
    let compositor = Arc::new(apps_support::FakeCompositor::default());
    apps.set_compositor(compositor.clone());
    apps.set_bus(Arc::new(apps_support::FakeBus::default()));
    let mut viewer = Owned::sleep();
    let main = viewer.pid();
    tree.add_process(main, 1, "/usr/bin/viewer", "/user/session");
    compositor.add_client(0x921, main, "org.example.Viewer");
    apps.window_opened(0x921, "org.example.Viewer");
    assert!(
        apps.running_apps()
            .iter()
            .any(|(id, _)| id == "org.example.Viewer")
    );
    assert_eq!(apps.cgroup_of(main), None, "no cgroups");

    // The main process exits; a process with its number and a child of it
    // appear in procfs.
    viewer.0.kill().unwrap();
    viewer.0.wait().unwrap();
    let unrelated = Owned::sleep();
    tree.add_process(unrelated.pid(), main, "/usr/bin/editor", "/user/session");

    apps.force_stop("org.example.Viewer").unwrap();
    apps.terminate_remaining(Duration::from_millis(200));
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !gone(unrelated.pid()),
        "the unrelated process was not signalled"
    );
    assert_eq!(
        apps.end_progress(),
        EndProgress { remaining: 0 },
        "the app ended with its main process"
    );
}

// docs/BACKGROUND.md section 3.6, layer 5: the old score comes back to the
// app's processes when a window comes back, and only to them: a process that
// is no longer in the app (its number may belong to another process by now)
// keeps its score.
#[test]
fn the_oom_score_comes_back_only_to_the_apps_processes() {
    let fixture = Fixture::new("oom-restore", AppSettings::default());
    let (pid, leaf) = launch_sleeper(&fixture, "org.example.Sleeper");
    let other = Owned::sleep();
    fixture
        .tree
        .add_process(pid, 1, "/usr/bin/sleep", "/user/apps/x");
    fixture
        .tree
        .add_process(other.pid(), 1, "/usr/bin/sleep", "/user/apps/x");
    fs::write(
        leaf.join("cgroup.procs"),
        format!("{pid}\n{}\n", other.pid()),
    )
    .unwrap();
    map_window(&fixture, 0x931, pid, "org.example.Sleeper");
    fixture
        .apps
        .background_window(0x931, true, pid, true, "org.example.Sleeper");
    assert_eq!(
        fixture.tree.read(format!("proc/{pid}/oom_score_adj")),
        "500"
    );
    assert_eq!(
        fixture
            .tree
            .read(format!("proc/{}/oom_score_adj", other.pid())),
        "500"
    );
    // `other` leaves the app.
    fs::write(leaf.join("cgroup.procs"), format!("{pid}\n")).unwrap();
    fixture
        .apps
        .background_window(0x931, false, pid, true, "org.example.Sleeper");
    assert_eq!(fixture.tree.read(format!("proc/{pid}/oom_score_adj")), "0");
    assert_eq!(
        fixture
            .tree
            .read(format!("proc/{}/oom_score_adj", other.pid())),
        "500",
        "left alone"
    );
    end(&fixture, &[]);
}

// docs/BACKGROUND.md section 4: Xwayland windows do not map to apps. A
// `backgroundwindow` event of one names an X client's process, which must
// not be adopted, napped or given a raised score; nor is a window HyperWM
// does not list.
#[test]
fn background_events_of_xwayland_windows_adopt_nothing() {
    let fixture = Fixture::new("xwayland-background", AppSettings::default());
    let x = Owned::sleep();
    fixture
        .tree
        .add_process(x.pid(), 1, "/usr/bin/xterm", "/user/session");
    fixture
        .compositor
        .clients
        .lock()
        .unwrap()
        .push(hyperde::apps::ClientWindow {
            address: 0xa01,
            pid: x.pid(),
            class: "xterm".into(),
            xwayland: true,
        });
    fixture.apps.window_opened(0xa01, "xterm");
    fixture
        .apps
        .background_window(0xa01, true, x.pid(), false, "xterm");
    fixture
        .apps
        .background_window(0xa02, true, x.pid(), false, "unlisted");
    fixture.apps.tick(Instant::now());
    assert!(fixture.entries().is_empty(), "no app");
    assert_eq!(fixture.apps.cgroup_of(x.pid()), None);
    let leaves = fs::read_dir(fixture.tree.cgroup_dir("user/apps"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_type().unwrap().is_dir())
        .count();
    assert_eq!(leaves, 0, "no leaf was made");
    assert_eq!(
        fixture
            .tree
            .read(format!("proc/{}/oom_score_adj", x.pid()))
            .trim(),
        "0"
    );
}
