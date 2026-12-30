// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// org.hyperde.Memory1 on a private bus of the system bus's type: a
// dbus-daemon this test starts and stops by its PID, a fake polkit authority
// served on it as org.freedesktop.PolicyKit1, and the service on a simulated
// machine (tests/zram_support). The user's buses are never contacted. The
// authority's calls are checked against polkit's documented interface
// (org.freedesktop.PolicyKit1.Authority.CheckAuthorization(subject, action_id,
// details, flags, cancellation_id): subject kind `system-bus-name` with the
// caller's unique name, flag 1 = AllowUserInteraction).

mod zram_support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperde_dbus::memory::MemoryProxyBlocking;
use hyperde_dbus::{MEMORY_BUS_NAME, MEMORY_PATH, MEMORY_POLKIT_ACTION};
use hyperde_zram::CONFIG_PATH;
use hyperde_zram::authority::BusAuthority;
use hyperde_zram::service::{MemoryService, serve_with_interval};
use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;
use zram_support::{Bus, Sim, wait_for};

const GIB: u64 = 1 << 30;

/// What polkit was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Check {
    subject_kind: String,
    subject_name: String,
    action: String,
    flags: u32,
}

struct FakePolkit {
    allow: Arc<AtomicBool>,
    asked: Arc<Mutex<Vec<Check>>>,
    delay: Duration,
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl FakePolkit {
    #[allow(clippy::type_complexity)]
    fn check_authorization(
        &self,
        subject: (String, HashMap<String, OwnedValue>),
        action_id: String,
        _details: HashMap<String, String>,
        flags: u32,
        _cancellation_id: String,
    ) -> (bool, bool, HashMap<String, String>) {
        std::thread::sleep(self.delay);
        let name = subject
            .1
            .get("name")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        self.asked.lock().unwrap().push(Check {
            subject_kind: subject.0,
            subject_name: name,
            action: action_id,
            flags,
        });
        (self.allow.load(Ordering::SeqCst), false, HashMap::new())
    }
}

struct Rig {
    _bus: Bus,
    sim: Arc<Sim>,
    service: MemoryService,
    client: Connection,
    asked: Arc<Mutex<Vec<Check>>>,
    allow: Arc<AtomicBool>,
    _polkit: Connection,
    serving: Option<hyperde_zram::service::Serving>,
}

fn rig(tag: &str, polkit_delay: Duration) -> Option<Rig> {
    let bus = Bus::open_system(tag)?;
    let allow = Arc::new(AtomicBool::new(true));
    let asked: Arc<Mutex<Vec<Check>>> = Arc::default();
    let polkit = bus
        .builder()
        .name("org.freedesktop.PolicyKit1")
        .unwrap()
        .serve_at(
            "/org/freedesktop/PolicyKit1/Authority",
            FakePolkit {
                allow: allow.clone(),
                asked: asked.clone(),
                delay: polkit_delay,
            },
        )
        .unwrap()
        .build()
        .unwrap();
    let sim = Sim::new(tag);
    let service = MemoryService::new(
        sim.system(),
        Arc::new(BusAuthority::new(bus.connect())),
        CONFIG_PATH,
    );
    service.start().unwrap();
    service.refresh_active();
    sim.clear_log();
    let serving = serve_with_interval(bus.builder(), &service, Duration::from_millis(40)).unwrap();
    let client = bus.connect();
    Some(Rig {
        _bus: bus,
        sim,
        service,
        client,
        asked,
        allow,
        _polkit: polkit,
        serving: Some(serving),
    })
}

impl Rig {
    fn proxy(&self) -> MemoryProxyBlocking<'static> {
        MemoryProxyBlocking::builder(&self.client)
            .destination(MEMORY_BUS_NAME)
            .unwrap()
            .path(MEMORY_PATH)
            .unwrap()
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .unwrap()
    }
}

fn dict<const N: usize>(items: [(&str, OwnedValue); N]) -> HashMap<String, OwnedValue> {
    items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn error_name(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, _, _) => name.to_string(),
        zbus::Error::FDO(f) => match &**f {
            zbus::fdo::Error::InvalidArgs(_) => "org.freedesktop.DBus.Error.InvalidArgs".into(),
            zbus::fdo::Error::AccessDenied(_) => "org.freedesktop.DBus.Error.AccessDenied".into(),
            zbus::fdo::Error::Failed(_) => "org.freedesktop.DBus.Error.Failed".into(),
            other => format!("{other:?}"),
        },
        other => format!("{other:?}"),
    }
}

#[test]
fn reads_and_writes_over_the_bus() {
    let Some(r) = rig("bus-rw", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let proxy = r.proxy();
    assert!(proxy.active().unwrap());
    let config = proxy.config().unwrap();
    assert_eq!(u32::try_from(&config["size_percent"]).unwrap(), 50);

    let result = proxy
        .set_config(&dict([
            ("size_percent", OwnedValue::from(25u32)),
            ("swappiness", OwnedValue::from(120u32)),
        ]))
        .unwrap();
    assert!(bool::try_from(&result["applied"]).unwrap());
    assert!(!bool::try_from(&result["next_boot"]).unwrap());
    assert_eq!(
        proxy.config().unwrap()["swappiness"],
        OwnedValue::from(120u32)
    );
    assert_eq!(
        r.sim.get("/sys/block/zram0/disksize").trim(),
        (4 * GIB).to_string()
    );
    let stats = proxy.stats().unwrap();
    assert_eq!(u64::try_from(&stats["disksize"]).unwrap(), 4 * GIB);

    // polkit was asked once, for the caller, with interaction allowed.
    let asked = r.asked.lock().unwrap().clone();
    assert_eq!(
        asked,
        [Check {
            subject_kind: "system-bus-name".into(),
            subject_name: r.client.unique_name().unwrap().to_string(),
            action: MEMORY_POLKIT_ACTION.into(),
            flags: 1,
        }]
    );
}

#[test]
fn refusals_arrive_as_the_documented_errors_and_change_nothing() {
    let Some(r) = rig("bus-refusals", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let proxy = r.proxy();
    let log_before = r.sim.log();

    // An unknown key and a wrong type: refused before polkit.
    for request in [
        dict([("bogus", OwnedValue::from(1u32))]),
        dict([("swappiness", OwnedValue::from(1u8))]),
    ] {
        let e = proxy.set_config(&request).unwrap_err();
        assert_eq!(
            error_name(&e),
            "org.freedesktop.DBus.Error.InvalidArgs",
            "{e}"
        );
    }
    assert!(r.asked.lock().unwrap().is_empty());

    // A value out of range: polkit says yes, validation says no.
    let e = proxy
        .set_config(&dict([("swappiness", OwnedValue::from(999u32))]))
        .unwrap_err();
    assert_eq!(
        error_name(&e),
        "org.freedesktop.DBus.Error.InvalidArgs",
        "{e}"
    );
    assert_eq!(r.asked.lock().unwrap().len(), 1);

    // polkit says no.
    r.allow.store(false, Ordering::SeqCst);
    let e = proxy
        .set_config(&dict([("swappiness", OwnedValue::from(100u32))]))
        .unwrap_err();
    assert_eq!(
        error_name(&e),
        "org.freedesktop.DBus.Error.AccessDenied",
        "{e}"
    );
    assert_eq!(r.asked.lock().unwrap().len(), 2);

    // Nothing was written, run or changed.
    assert_eq!(r.sim.log(), log_before);
    assert!(proxy.active().unwrap());
}

#[test]
fn a_long_request_does_not_stop_the_other_calls() {
    let Some(r) = rig("bus-concurrent", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    // The swapoff of the resize takes a while.
    *r.sim.on_swapoff.lock().unwrap() =
        Some(Box::new(|| std::thread::sleep(Duration::from_millis(1500))));
    let proxy = r.proxy();
    let started = Instant::now();
    let worker = {
        let connection = r.client.clone();
        std::thread::spawn(move || {
            let proxy = MemoryProxyBlocking::new(&connection).unwrap();
            proxy
                .set_config(&dict([("size_percent", OwnedValue::from(25u32))]))
                .unwrap()
        })
    };
    assert!(wait_for(5, || !r.sim.log_with("run swapoff").is_empty()));
    // While it waits, reads are answered at once, and Active is still true.
    let before = Instant::now();
    assert!(proxy.active().unwrap());
    let stats = proxy.stats().unwrap();
    assert!(stats.contains_key("disksize"));
    assert!(
        before.elapsed() < Duration::from_millis(1000),
        "{:?}",
        before.elapsed()
    );
    let result = worker.join().unwrap();
    assert!(bool::try_from(&result["applied"]).unwrap());
    assert!(started.elapsed() >= Duration::from_millis(1500));
    assert!(proxy.active().unwrap());
}

#[test]
fn a_request_waits_for_polkit_without_blocking_the_service() {
    let Some(r) = rig("bus-polkit-wait", Duration::from_millis(800)) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let proxy = r.proxy();
    let worker = {
        let connection = r.client.clone();
        std::thread::spawn(move || {
            MemoryProxyBlocking::new(&connection)
                .unwrap()
                .set_config(&dict([("swappiness", OwnedValue::from(90u32))]))
        })
    };
    std::thread::sleep(Duration::from_millis(150));
    let before = Instant::now();
    assert!(proxy.active().unwrap());
    assert!(before.elapsed() < Duration::from_millis(500));
    assert!(worker.join().unwrap().is_ok());
}

#[test]
fn active_changed_is_emitted_when_zram_goes_away_and_comes_back() {
    let Some(r) = rig("bus-signal", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let proxy = r.proxy();
    let mut signals = proxy.receive_active_changed().unwrap();
    let got: Arc<Mutex<Vec<bool>>> = Arc::default();
    let sink = got.clone();
    std::thread::spawn(move || {
        for signal in &mut signals {
            if let Ok(args) = signal.args() {
                sink.lock().unwrap().push(*args.active());
            }
        }
    });
    // Somebody swaps zram off behind the service's back; the monitor
    // (40 ms here) notices.
    r.sim
        .put("/proc/swaps", "Filename\tType\tSize\tUsed\tPriority\n");
    assert!(
        wait_for(5, || *got.lock().unwrap() == [false]),
        "{:?}",
        got.lock().unwrap()
    );
    assert!(!proxy.active().unwrap());
    r.sim.put(
        "/proc/swaps",
        "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0\tpartition\t1024\t0\t100\n",
    );
    assert!(
        wait_for(5, || *got.lock().unwrap() == [false, true]),
        "{:?}",
        got.lock().unwrap()
    );
    assert!(proxy.active().unwrap());
    assert!(r.service.is_active());
}

#[test]
fn protect_processes_uses_the_callers_credentials_from_the_bus() {
    let Some(r) = rig("bus-protect", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let uid = rustix::process::getuid().as_raw();
    let me = std::process::id();
    // The test process is the session manager; 4001 is its child, 4002 is
    // somebody else's.
    r.sim.add_process(me, 1, uid, 10, 0, 3);
    r.sim.add_process(4001, me, uid, 20, 0, 3);
    r.sim.add_process(4002, 1, uid + 1, 30, 0, 3);
    let proxy = r.proxy();
    proxy.protect_processes(&[me, 4001]).unwrap();
    assert_eq!(
        r.sim.get(&format!("/proc/{me}/oom_score_adj")).trim(),
        "-300"
    );
    assert_eq!(r.sim.get("/proc/4001/oom_score_adj").trim(), "-300");
    let e = proxy.protect_processes(&[4002]).unwrap_err();
    assert_eq!(
        error_name(&e),
        "org.freedesktop.DBus.Error.AccessDenied",
        "{e}"
    );
    assert_eq!(r.sim.get("/proc/4002/oom_score_adj").trim(), "0");
    let e = proxy.protect_processes(&[1]).unwrap_err();
    assert_eq!(
        error_name(&e),
        "org.freedesktop.DBus.Error.InvalidArgs",
        "{e}"
    );
    // None of this asked polkit.
    assert!(r.asked.lock().unwrap().is_empty());
}

#[test]
fn delegate_cgroup_uses_the_callers_credentials_from_the_bus() {
    let Some(r) = rig("bus-delegate", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let uid = rustix::process::getuid().as_raw();
    if uid == 0 {
        eprintln!("skipped: the test runs as root, which needs no delegation");
        return;
    }
    let me = std::process::id();
    // The test process plays the session manager: in login session 3, in the
    // root cgroup of a simulated machine.
    r.sim.add_cgroup_root(&["cpu", "io", "memory"]);
    r.sim.add_process(me, 1, uid, 10, 0, 3);
    r.sim.set_cgroup_of(me, "/");
    let proxy = r.proxy();
    let reply = proxy.delegate_cgroup().unwrap();
    let expected = format!("/hyperde/user-{uid}/session-3");
    assert_eq!(<&str>::try_from(&reply["path"]).unwrap(), expected);
    assert!(bool::try_from(&reply["created"]).unwrap());
    assert!(bool::try_from(&reply["moved"]).unwrap());
    assert_eq!(
        Vec::<String>::try_from(reply["controllers"].try_clone().unwrap()).unwrap(),
        ["cpu", "io", "memory"]
    );
    assert_eq!(r.sim.cgroup_of(me), format!("0::{expected}"));
    assert_eq!(
        r.sim
            .owner_of(&format!("/sys/fs/cgroup{expected}/cgroup.procs")),
        uid
    );
    // A second call finds it.
    let again = proxy.delegate_cgroup().unwrap();
    assert!(!bool::try_from(&again["created"]).unwrap());
    assert!(!bool::try_from(&again["moved"]).unwrap());
    // A caller whose process does not exist in /proc is refused by name.
    r.sim.add_process(me, 1, uid + 1, 10, 0, 3);
    let e = proxy.delegate_cgroup().unwrap_err();
    assert_eq!(
        error_name(&e),
        "org.freedesktop.DBus.Error.AccessDenied",
        "{e}"
    );
    // None of this asked polkit.
    assert!(r.asked.lock().unwrap().is_empty());
}

/// A login of the test process (the session manager) in login session
/// `session`: its audit id, and elogind's cgroup of the session (`/<id>`), or
/// the root cgroup when `in_session_cgroup` is false.
fn log_in(sim: &Sim, me: u32, uid: u32, session: u32, in_session_cgroup: bool) {
    sim.add_process(me, 1, uid, 10, 0, session);
    if in_session_cgroup {
        sim.set_cgroup_of(me, &format!("/{session}"));
    } else {
        sim.set_cgroup_of(me, "/");
    }
}

// The 25 s wait of a session start: `DelegateCgroup` must be answered (with
// a result or an error) at once, at a first login and at a second one of the
// same user (with the first session's cgroups still there), in both layouts.
// The client gives up after 2 s, so a hang fails the test instead of holding
// it up.
#[test]
fn delegate_cgroup_is_answered_within_two_seconds_at_every_login() {
    let Some(r) = rig("bus-logins", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let uid = rustix::process::getuid().as_raw();
    if uid == 0 {
        eprintln!("skipped: the test runs as root, which needs no delegation");
        return;
    }
    let me = std::process::id();
    r.sim.add_cgroup_root(&["cpu", "io", "memory"]);
    let client = r
        ._bus
        .builder()
        .method_timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let proxy = MemoryProxyBlocking::builder(&client)
        .destination(MEMORY_BUS_NAME)
        .unwrap()
        .path(MEMORY_PATH)
        .unwrap()
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .unwrap();
    let ask = |what: &str| {
        let started = Instant::now();
        let reply = proxy.delegate_cgroup();
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "{what}: {took:?}");
        reply.unwrap_or_else(|e| panic!("{what}: {e}"))
    };
    // elogind's layout: the session cgroups are top-level, named by id.
    for (session, login) in [(3, "first login"), (4, "second login")] {
        log_in(&r.sim, me, uid, session, true);
        let reply = ask(login);
        assert_eq!(
            <&str>::try_from(&reply["path"]).unwrap(),
            format!("/{session}/hyperde"),
            "{login}"
        );
    }
    // The layout outside a login session's cgroup, where the second call
    // looks after the first session's cgroups.
    for (session, login) in [
        (5, "first login, root cgroup"),
        (6, "second login, root cgroup"),
    ] {
        log_in(&r.sim, me, uid, session, false);
        let reply = ask(login);
        assert_eq!(
            <&str>::try_from(&reply["path"]).unwrap(),
            format!("/hyperde/user-{uid}/session-{session}"),
            "{login}"
        );
    }
    // ProtectProcesses goes on answering beside it.
    let started = Instant::now();
    proxy.protect_processes(&[me]).unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn the_service_stops_cleanly_and_leaves_the_name() {
    let Some(mut r) = rig("bus-stop", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let dbus = zbus::blocking::fdo::DBusProxy::new(&r.client).unwrap();
    let name = zbus::names::BusName::try_from(MEMORY_BUS_NAME).unwrap();
    assert!(dbus.name_has_owner(name.clone()).unwrap());
    r.serving.take().unwrap().stop();
    assert!(wait_for(5, || !dbus.name_has_owner(name.clone()).unwrap()));
}

#[test]
fn a_second_service_does_not_get_the_name() {
    let Some(r) = rig("bus-twice", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let second = MemoryService::new(
        r.sim.system(),
        Arc::new(BusAuthority::new(r.client.clone())),
        CONFIG_PATH,
    );
    let builder = zbus::blocking::connection::Builder::address(r._bus.address.as_str()).unwrap();
    assert!(serve_with_interval(builder, &second, Duration::from_millis(40)).is_err());
}

#[test]
fn the_served_object_introspects_as_the_committed_xml() {
    let Some(r) = rig("bus-introspect", Duration::ZERO) else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let reply = r
        .client
        .call_method(
            Some(MEMORY_BUS_NAME),
            MEMORY_PATH,
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &(),
        )
        .unwrap();
    let xml: String = reply.body().deserialize().unwrap();
    for member in [
        "Config",
        "SetConfig",
        "Stats",
        "ProtectProcesses",
        "DelegateCgroup",
        "ActiveChanged",
        "Active",
    ] {
        assert!(
            xml.contains(&format!("name=\"{member}\"")),
            "{member} missing in {xml}"
        );
    }
}
