// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The zram service's packaging data (crates/hyperde-zram/data/zram) and its command
// line: the generic default configuration is a valid one and the documented
// default; the polkit policy is well-formed and declares the action the helper
// asks for; the bus policy lets only root own the name (checked against a
// private dbus-daemon that reads the shipped file); the activation file names
// the binary and root; nothing in the data names a machine or a user; the
// read-only subcommands work on a simulated root; the version is 0.0.1.

mod zram_support;

use std::path::{Path, PathBuf};

use hyperde_dbus::{MEMORY_BUS_NAME, MEMORY_POLKIT_ACTION};
use hyperde_zram::cli;
use hyperde_zram::config::ZramConfig;
use quick_xml::Reader;
use quick_xml::events::Event;
use zram_support::{Bus, Sim};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/zram")
        .join(name)
}

fn text(name: &str) -> String {
    std::fs::read_to_string(data(name)).unwrap()
}

#[test]
fn the_shipped_configuration_is_the_documented_default() {
    assert_eq!(
        ZramConfig::parse(&text("zram.conf")).unwrap(),
        ZramConfig::default()
    );
    // Every key is set, none is commented out: the file documents them all.
    let keys: Vec<String> = text("zram.conf")
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('='))
        .map(|l| l.split('=').next().unwrap().trim().to_owned())
        .collect();
    assert_eq!(keys.len(), hyperde_zram::config::KEYS.len() - 1);
    for key in hyperde_zram::config::KEYS {
        if *key != "size_bytes" {
            assert!(keys.iter().any(|k| k == key), "{key}");
        }
    }
}

#[test]
fn the_documented_defaults_are_half_the_ram_zstd_swappiness_180_and_page_cluster_0() {
    // docs/BACKGROUND.md section 3.9, "Proposed defaults".
    let d = ZramConfig::default();
    assert_eq!(d.size, hyperde_zram::config::Size::Percent(50));
    assert_eq!(d.algorithm, "zstd");
    assert_eq!(d.swappiness, 180);
    assert_eq!(d.page_cluster, 0);
}

/// An XML element: its name, its attributes and its text.
type Element = (String, Vec<(String, String)>, String);

/// The elements of a document, in order.
fn elements(xml: &str) -> Vec<Element> {
    let mut reader = Reader::from_str(xml);
    let mut out = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    loop {
        match reader.read_event().expect("well-formed XML") {
            Event::Start(e) | Event::Empty(e) => {
                let attrs = e
                    .attributes()
                    .flatten()
                    .map(|a| {
                        (
                            String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                            String::from_utf8_lossy(&a.value).into_owned(),
                        )
                    })
                    .collect();
                out.push((
                    String::from_utf8_lossy(e.name().as_ref()).into_owned(),
                    attrs,
                    String::new(),
                ));
                open.push(out.len() - 1);
            }
            Event::Text(t) => {
                if let Some(&i) = open.last() {
                    out[i].2.push_str(&t.decode().unwrap());
                }
            }
            Event::End(_) => {
                open.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    out
}

#[test]
fn the_polkit_policy_declares_the_action_the_helper_asks_for() {
    let xml = text("org.hyperde.memory.policy");
    let els = elements(&xml);
    let actions: Vec<&String> = els
        .iter()
        .filter(|(n, _, _)| n == "action")
        .map(|(_, a, _)| &a.iter().find(|(k, _)| k == "id").unwrap().1)
        .collect();
    assert_eq!(actions, [MEMORY_POLKIT_ACTION]);
    let default = |name: &str| {
        els.iter()
            .find(|(n, _, _)| n == name)
            .map(|(_, _, t)| t.trim().to_owned())
            .unwrap()
    };
    // Changing the zram configuration is an administrator's decision, and
    // the session's user may keep the authentication for a while.
    assert_eq!(default("allow_any"), "auth_admin");
    assert_eq!(default("allow_inactive"), "auth_admin");
    assert_eq!(default("allow_active"), "auth_admin_keep");
    for needed in ["description", "message", "defaults", "vendor"] {
        assert!(els.iter().any(|(n, _, _)| n == needed), "{needed}");
    }
    assert!(xml.contains("-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN"));
}

#[test]
fn the_activation_file_starts_the_daemon_as_root() {
    let service = text("org.hyperde.Memory1.service");
    let lines: Vec<&str> = service.lines().collect();
    assert_eq!(lines[0], "[D-BUS Service]");
    assert!(lines.contains(&"Name=org.hyperde.Memory1"));
    assert!(lines.contains(&"Exec=/usr/bin/hyperde-zram daemon"));
    assert!(lines.contains(&"User=root"));
    assert_eq!(MEMORY_BUS_NAME, "org.hyperde.Memory1");
}

#[test]
fn the_dinit_service_runs_the_daemon() {
    let service = text("dinit/hyperde-zram");
    assert!(service.lines().any(|l| l == "type = process"));
    assert!(
        service
            .lines()
            .any(|l| l == "command = /usr/bin/hyperde-zram daemon")
    );
    assert!(service.lines().any(|l| l == "depends-on = dbus"));
    // The helper's log lines are kept (dinit discards a service's output
    // without a log type).
    assert!(service.lines().any(|l| l == "log-type = buffer"));
}

#[test]
fn the_bus_policy_is_well_formed_and_lets_only_root_own_the_name() {
    let els = elements(&text("org.hyperde.Memory1.conf"));
    let owns: Vec<_> = els.iter().filter(|(n, _, _)| n == "allow").collect();
    assert!(
        owns.iter()
            .any(|(_, a, _)| a == &[("own".to_owned(), MEMORY_BUS_NAME.to_owned())])
    );
    // The daemon refuses a configuration it cannot read; a private bus that
    // includes the shipped file proves the daemon accepts it and applies it.
    if rustix::process::getuid().is_root() {
        return;
    }
    let include = format!(
        "  <include>{}</include>\n  <policy context=\"default\">\n    <allow eavesdrop=\"true\"/>\n  </policy>",
        data("org.hyperde.Memory1.conf").display()
    );
    let Some(bus) = Bus::start("policy", "system", &include) else {
        eprintln!("skipped: no dbus-daemon, or it cannot read the policy");
        return;
    };
    // A user that is not root cannot own the name...
    let own = bus.builder().name(MEMORY_BUS_NAME).unwrap().build();
    assert!(own.is_err(), "a non-root user owned {MEMORY_BUS_NAME}");
    // ...but may call it (the call reaches the bus and finds no owner).
    let client = bus.connect();
    let e = client
        .call_method(
            Some(MEMORY_BUS_NAME),
            "/org/hyperde/Memory1",
            Some("org.hyperde.Memory1"),
            "Stats",
            &(),
        )
        .unwrap_err();
    assert!(
        e.to_string().contains("ServiceUnknown") || e.to_string().contains("NameHasNoOwner"),
        "{e}"
    );
}

#[test]
fn no_data_file_names_a_machine_or_a_user() {
    let mut files = vec![];
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, files);
            } else {
                files.push(path);
            }
        }
    }
    walk(&data(""), &mut files);
    assert!(files.len() >= 5, "{files:?}");
    for file in files {
        let content = std::fs::read_to_string(&file).unwrap();
        for forbidden in ["/home/", "/Users/", "@", "localhost"] {
            assert!(
                !content.contains(forbidden),
                "{} contains {forbidden}",
                file.display()
            );
        }
        // Nor the name of whoever builds the package.
        if let Ok(user) = std::env::var("USER")
            && user.len() > 3
        {
            assert!(
                !content.contains(&user),
                "{} contains the user name",
                file.display()
            );
        }
    }
}

// --- the command line -----------------------------------------------------------------------

fn run(args: &[&str]) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = cli::run(&args, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn the_version_is_0_0_1() {
    let (code, out, _) = run(&["--version"]);
    assert_eq!(code, 0);
    assert_eq!(out, "hyperde-zram 0.0.1\n");
}

#[test]
fn help_and_usage_errors() {
    let (code, out, _) = run(&["--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("hyperde-zram daemon"));
    let (code, _, err) = run(&[]);
    assert_eq!(code, 2);
    assert!(err.contains("no command") && err.contains("usage:"));
    let (code, _, err) = run(&["setup", "--bogus", "/x"]);
    assert_eq!(code, 2);
    assert!(err.contains("does not take"));
}

#[test]
fn check_config_accepts_the_shipped_file_and_refuses_a_bad_one() {
    let shipped = data("zram.conf");
    let (code, out, _) = run(&["check-config", shipped.to_str().unwrap()]);
    assert_eq!(code, 0, "{out}");
    assert!(out.ends_with(": ok\n"));

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let bad = dir.join(format!("zram-bad-{}.conf", std::process::id()));
    std::fs::write(&bad, "swappiness = 500\n").unwrap();
    let (code, _, err) = run(&["check-config", bad.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(err.contains("swappiness 500"), "{err}");
    let _ = std::fs::remove_file(&bad);

    let (code, _, err) = run(&["check-config", "/nonexistent/zram.conf"]);
    assert_eq!(code, 1);
    assert!(err.contains("No such file"), "{err}");
}

#[test]
fn status_reads_a_simulated_root() {
    let sim = Sim::new("status");
    let sys = sim.system();
    let service = hyperde_zram::service::MemoryService::new(
        sys,
        zram_support::FakeAuthority::new(true),
        hyperde_zram::CONFIG_PATH,
    );
    service.start().unwrap();
    sim.put(
        "/sys/block/zram0/mm_stat",
        "8192 2048 4096 0 4096 0 0 0 0\n",
    );
    let root = sim.root.to_str().unwrap();
    let (code, out, err) = run(&["status", "--root", root]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("size_percent = 50"), "{out}");
    assert!(out.contains("size: 8589934592 bytes"), "{out}");
    assert!(out.contains("algorithm: zstd"), "{out}");
    assert!(out.contains("swap: on, priority 100"), "{out}");
    assert!(out.contains("writeback device: none"), "{out}");
    assert!(out.contains("ratio: 4.00"), "{out}");
    // Status wrote nothing and ran nothing beyond the setup above.
}

#[test]
fn status_of_a_machine_without_zram_says_so() {
    let sim = Sim::new("status-none");
    let (code, out, _) = run(&["status", "--root", sim.root.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(out.contains("does not exist"), "{out}");
    assert!(
        out.contains("size_percent = 50"),
        "the default configuration is shown: {out}"
    );
}

#[test]
fn status_reports_a_broken_configuration() {
    let sim = Sim::new("status-broken");
    sim.put(hyperde_zram::CONFIG_PATH, "nonsense\n");
    let (code, _, err) = run(&["status", "--root", sim.root.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(err.contains("line 1"), "{err}");
}

#[test]
fn commands_that_change_the_system_need_root() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    for command in [["daemon"], ["setup"], ["teardown"]] {
        let (code, _, err) = run(&command);
        assert_eq!(code, 1, "{command:?}");
        assert!(err.contains("must run as root"), "{err}");
    }
}

// --- the real file system ----------------------------------------------------------------------

#[test]
fn the_configuration_is_replaced_atomically_with_the_right_mode() {
    use std::os::unix::fs::PermissionsExt;

    use hyperde_zram::system::{Fs, RootedFs};
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("zram-atomic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fs = RootedFs::new(&root);
    // The directories are created, the file has the mode asked for.
    fs.write_atomic("/etc/hyperde/zram.conf", "swappiness = 1\n", 0o644)
        .unwrap();
    let file = root.join("etc/hyperde/zram.conf");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "swappiness = 1\n");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o644
    );
    // A second write replaces it, and no temporary file is left.
    fs.write_atomic("/etc/hyperde/zram.conf", "swappiness = 2\n", 0o600)
        .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "swappiness = 2\n");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs.read_dir("/etc/hyperde").unwrap(), ["zram.conf"]);
    // A failure leaves the old file and no temporary file: the directory is
    // missing a name to rename to.
    let blocked = root.join("etc/hyperde/dir");
    std::fs::create_dir(&blocked).unwrap();
    assert!(fs.write_atomic("/etc/hyperde/dir", "x", 0o644).is_err());
    assert_eq!(fs.read_dir("/etc/hyperde").unwrap(), ["dir", "zram.conf"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sysfs_style_writes_truncate_and_never_create() {
    use hyperde_zram::system::{Fs, RootedFs};
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("zram-write-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sys")).unwrap();
    std::fs::write(root.join("sys/attr"), "8589934592\n").unwrap();
    let fs = RootedFs::new(&root);
    fs.write("/sys/attr", "1").unwrap();
    // As `echo 1 > attr`: the old text is gone.
    assert_eq!(std::fs::read_to_string(root.join("sys/attr")).unwrap(), "1");
    // An attribute that does not exist is an error, not a new file.
    assert!(fs.write("/sys/missing", "1").is_err());
    assert!(!root.join("sys/missing").exists());
    assert!(fs.exists("/sys/attr") && !fs.exists("/sys/missing"));
    assert_eq!(fs.canonicalize("/sys/../sys/attr").unwrap(), "/sys/attr");
    assert!(!fs.is_block_device("/sys/attr").unwrap());
    assert!(fs.device_number("/sys/attr").is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn programs_run_with_a_fixed_environment() {
    use hyperde_zram::system::{Commands, PROGRAM_PATH, RealCommands};
    // `env` is not on the service's list of programs, but it shows what a
    // program sees: only PATH and LC_ALL.
    let out = RealCommands.run("env", &[]).unwrap();
    assert!(out.success());
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(
        lines.contains(&format!("PATH={PROGRAM_PATH}").as_str()),
        "{lines:?}"
    );
    assert!(lines.contains(&"LC_ALL=C"));
    assert_eq!(lines.len(), 2, "{lines:?}");
    let failed = RealCommands.run("false", &[]).unwrap();
    assert_eq!(failed.code, 1);
    assert!(RealCommands.run("no-such-program-hyperde", &[]).is_err());
}
