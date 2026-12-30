// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The handler of org.hyperde.Memory1 (hyperde_zram::service::MemoryService)
// on a simulated machine and a fake authority (tests/zram_support): what a
// request may do, and every request it refuses. Expected behaviour comes from
// the interface's documentation (crates/hyperde-dbus/src/memory.rs) and
// docs/BACKGROUND.md section 3.9: every write is authorised by polkit and
// validated, a resize that cannot swap off stores the configuration for the
// next boot, a planned resize does not turn the background state off.

mod zram_support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use hyperde_dbus::MEMORY_POLKIT_ACTION;
use hyperde_dbus::memory::MemoryHandler;
use hyperde_zram::CONFIG_PATH;
use hyperde_zram::authority::Credentials;
use hyperde_zram::config::ZramConfig;
use hyperde_zram::service::MemoryService;
use zbus::fdo;
use zbus::zvariant::{OwnedValue, Value};
use zram_support::{FakeAuthority, Sim};

const GIB: u64 = 1 << 30;
const CALLER: &str = ":1.42";

type Dict = HashMap<String, OwnedValue>;

fn u32v(v: u32) -> OwnedValue {
    OwnedValue::from(v)
}
fn u64v(v: u64) -> OwnedValue {
    OwnedValue::from(v)
}
fn i32v(v: i32) -> OwnedValue {
    OwnedValue::from(v)
}
fn strv(v: &str) -> OwnedValue {
    OwnedValue::try_from(Value::from(v)).unwrap()
}
fn dict<const N: usize>(items: [(&str, OwnedValue); N]) -> Dict {
    items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

struct Rig {
    sim: Arc<Sim>,
    service: MemoryService,
    authority: Arc<FakeAuthority>,
}

/// A machine whose zram is up with the default configuration.
fn rig(tag: &str) -> Rig {
    let sim = Sim::new(tag);
    let authority = FakeAuthority::new(true);
    let service = MemoryService::new(sim.system(), authority.clone(), CONFIG_PATH);
    service.start().unwrap();
    sim.clear_log();
    Rig {
        sim,
        service,
        authority,
    }
}

impl Rig {
    fn set(&self, request: Dict) -> fdo::Result<Dict> {
        self.service.set_config(Some(CALLER.into()), request)
    }

    fn stored(&self) -> ZramConfig {
        ZramConfig::parse(&self.sim.get(CONFIG_PATH)).unwrap()
    }
}

fn flag(result: &Dict, key: &str) -> bool {
    bool::try_from(&result[key]).unwrap()
}

#[track_caller]
fn assert_invalid(result: fdo::Result<Dict>, needle: &str) {
    match result {
        Err(fdo::Error::InvalidArgs(message)) => {
            assert!(message.contains(needle), "`{message}` lacks `{needle}`");
        }
        other => panic!("expected InvalidArgs mentioning `{needle}`, got {other:?}"),
    }
}

// --- reading ------------------------------------------------------------------

#[test]
fn without_a_file_the_default_configuration_is_served() {
    let r = rig("config-default");
    let c = r.service.config().unwrap();
    assert_eq!(u32::try_from(&c["size_percent"]).unwrap(), 50);
    assert_eq!(
        String::try_from(c["algorithm"].try_clone().unwrap()).unwrap(),
        "zstd"
    );
    assert_eq!(i32::try_from(&c["priority"]).unwrap(), 100);
    assert_eq!(u32::try_from(&c["swappiness"]).unwrap(), 180);
    assert_eq!(u32::try_from(&c["page_cluster"]).unwrap(), 0);
    assert_eq!(u64::try_from(&c["writeback_limit"]).unwrap(), 0);
    assert_eq!(c.len(), 10);
    assert!(!c.contains_key("size_bytes"));
}

#[test]
fn the_stored_file_is_served() {
    let r = rig("config-file");
    r.sim
        .put(CONFIG_PATH, "size_bytes = 1073741824\nalgorithm = lz4\n");
    let c = r.service.config().unwrap();
    assert_eq!(u64::try_from(&c["size_bytes"]).unwrap(), GIB);
    assert!(!c.contains_key("size_percent"));
    assert_eq!(
        String::try_from(c["algorithm"].try_clone().unwrap()).unwrap(),
        "lz4"
    );
}

#[test]
fn a_broken_file_is_an_error_that_names_it() {
    let r = rig("config-broken");
    r.sim.put(CONFIG_PATH, "swappiness = lots\n");
    match r.service.config() {
        Err(fdo::Error::Failed(m)) => {
            assert!(m.contains(CONFIG_PATH) && m.contains("line 1"), "{m}");
        }
        other => panic!("{other:?}"),
    }
    // A request cannot repair it: it would silently drop what the file held.
    let before = r.sim.log();
    assert!(matches!(
        r.set(dict([("swappiness", u32v(100))])),
        Err(fdo::Error::Failed(_))
    ));
    assert_eq!(r.sim.log(), before);
}

#[test]
fn the_statistics_come_from_mm_stat() {
    let r = rig("stats");
    r.sim.put(
        "/sys/block/zram0/mm_stat",
        "4096000 1024000 2048000 0 3072000 5 6 7 8\n",
    );
    let s = r.service.stats().unwrap();
    for (key, want) in [
        ("orig_data_size", 4_096_000u64),
        ("compr_data_size", 1_024_000),
        ("mem_used_total", 2_048_000),
        ("mem_limit", 0),
        ("mem_used_max", 3_072_000),
        ("same_pages", 5),
        ("pages_compacted", 6),
        ("huge_pages", 7),
        ("huge_pages_since", 8),
        ("disksize", 8 * GIB),
        ("ram_total", 16 * GIB),
    ] {
        assert_eq!(u64::try_from(&s[key]).unwrap(), want, "{key}");
    }
    assert_eq!(
        String::try_from(s["algorithm"].try_clone().unwrap()).unwrap(),
        "zstd"
    );
    let algorithms: Vec<String> = Vec::try_from(s["algorithms"].try_clone().unwrap()).unwrap();
    assert_eq!(algorithms, ["lzo", "lzo-rle", "lz4", "zstd"]);
    assert!(bool::try_from(&s["writeback_supported"]).unwrap());
    // No writeback device: no block statistics.
    assert!(!s.contains_key("bd_count"));
}

#[test]
fn an_older_kernel_reports_seven_fields() {
    let r = rig("stats-old");
    r.sim.put("/sys/block/zram0/mm_stat", "1 2 3 4 5 6 7\n");
    let s = r.service.stats().unwrap();
    assert_eq!(u64::try_from(&s["pages_compacted"]).unwrap(), 7);
    assert!(!s.contains_key("huge_pages") && !s.contains_key("huge_pages_since"));
}

#[test]
fn block_statistics_appear_with_a_writeback_device() {
    let r = rig("stats-bd");
    r.sim.add_block_device("/dev/sdb1", 8, 17);
    r.set(dict([("writeback_device", strv("/dev/sdb1"))]))
        .unwrap();
    r.sim.put("/sys/block/zram0/bd_stat", "10 20 30\n");
    let s = r.service.stats().unwrap();
    assert_eq!(u64::try_from(&s["bd_count"]).unwrap(), 10);
    assert_eq!(u64::try_from(&s["bd_reads"]).unwrap(), 20);
    assert_eq!(u64::try_from(&s["bd_writes"]).unwrap(), 30);
}

#[test]
fn statistics_of_a_machine_without_zram_are_nearly_empty() {
    let sim = Sim::new("stats-none");
    sim.set_module_available(false);
    let service = MemoryService::new(sim.system(), FakeAuthority::new(true), CONFIG_PATH);
    assert!(service.start().is_err());
    let s = service.stats().unwrap();
    assert_eq!(u64::try_from(&s["disksize"]).unwrap(), 0);
    assert_eq!(u64::try_from(&s["ram_total"]).unwrap(), 16 * GIB);
    let algorithms: Vec<String> = Vec::try_from(s["algorithms"].try_clone().unwrap()).unwrap();
    assert!(algorithms.is_empty());
    assert!(!service.active());
}

// --- writing ------------------------------------------------------------------

#[test]
fn a_request_is_merged_onto_the_stored_configuration_and_applied() {
    let r = rig("merge");
    let result = r
        .set(dict([("swappiness", u32v(100)), ("page_cluster", u32v(1))]))
        .unwrap();
    assert!(flag(&result, "applied") && !flag(&result, "next_boot"));
    assert!(!result.contains_key("reason"));
    let stored = r.stored();
    assert_eq!(stored.swappiness, 100);
    assert_eq!(stored.page_cluster, 1);
    assert_eq!(stored.algorithm, "zstd");
    // Live values only: no swapoff, no reset.
    assert!(r.sim.log_with("run ").is_empty());
    assert!(r.sim.log_with("write /sys/block/zram0/reset").is_empty());
    assert_eq!(r.sim.get("/proc/sys/vm/swappiness"), "100");
    assert_eq!(r.sim.get("/proc/sys/vm/page-cluster"), "1");
    // The file is replaced atomically.
    assert_eq!(r.sim.log_with("write_atomic ").len(), 1);
    // polkit was asked for the caller and the action.
    assert_eq!(
        r.authority.checked(),
        [(CALLER.to_owned(), MEMORY_POLKIT_ACTION.to_owned())]
    );
}

#[test]
fn a_new_size_resizes_the_device() {
    let r = rig("resize");
    let result = r.set(dict([("size_percent", u32v(25))])).unwrap();
    assert!(flag(&result, "applied"));
    let log = r.sim.log();
    let swapoff = r.sim.position("run swapoff /dev/zram0").unwrap();
    let reset = r.sim.position("write /sys/block/zram0/reset 1").unwrap();
    let size = r
        .sim
        .position("write /sys/block/zram0/disksize 4294967296")
        .unwrap();
    assert!(swapoff < reset && reset < size, "{log:?}");
    assert!(r.sim.swapping());
    assert_eq!(r.stored().size, hyperde_zram::config::Size::Percent(25));
}

#[test]
fn size_in_bytes_replaces_size_in_percent() {
    let r = rig("size-bytes");
    r.set(dict([("size_bytes", u64v(2 * GIB))])).unwrap();
    assert_eq!(r.stored().size, hyperde_zram::config::Size::Bytes(2 * GIB));
    assert!(
        r.sim
            .position("write /sys/block/zram0/disksize 2147483648")
            .is_some()
    );
    r.set(dict([("size_percent", u32v(50))])).unwrap();
    assert_eq!(r.stored().size, hyperde_zram::config::Size::Percent(50));
    assert!(!r.sim.get(CONFIG_PATH).contains("size_bytes"));
}

#[test]
fn a_request_that_changes_nothing_writes_nothing() {
    let r = rig("noop");
    r.set(dict([("swappiness", u32v(100))])).unwrap();
    r.sim.clear_log();
    let result = r.set(dict([("swappiness", u32v(100))])).unwrap();
    assert!(flag(&result, "applied"));
    assert!(r.sim.log_with("write_atomic").is_empty());
    assert!(r.sim.log_with("run ").is_empty());
    // An empty request is the same.
    assert!(flag(&r.set(Dict::new()).unwrap(), "applied"));
    assert!(r.sim.log_with("write_atomic").is_empty());
}

#[test]
fn a_new_algorithm_goes_through_the_reset_path() {
    let r = rig("algo");
    r.set(dict([("algorithm", strv("lz4"))])).unwrap();
    assert!(r.sim.position("run swapoff /dev/zram0").is_some());
    assert!(
        r.sim
            .position("write /sys/block/zram0/comp_algorithm lz4")
            .is_some()
    );
    assert_eq!(r.stored().algorithm, "lz4");
}

#[test]
fn a_resize_that_cannot_swap_off_is_stored_for_the_next_boot() {
    let r = rig("next-boot");
    r.sim.fail_swapoff(Some("swapoff: Cannot allocate memory"));
    let result = r.set(dict([("size_percent", u32v(10))])).unwrap();
    assert!(!flag(&result, "applied") && flag(&result, "next_boot"));
    let reason = String::try_from(result["reason"].try_clone().unwrap()).unwrap();
    assert!(reason.contains("Cannot allocate memory"), "{reason}");
    assert_eq!(r.stored().size, hyperde_zram::config::Size::Percent(10));
    assert!(r.sim.swapping());
    assert_eq!(
        r.sim.get("/sys/block/zram0/disksize").trim(),
        (8 * GIB).to_string()
    );
    assert!(r.service.active());
}

#[test]
fn a_failing_setup_restores_the_stored_configuration_and_says_why() {
    let r = rig("restore");
    r.set(dict([("swappiness", u32v(120))])).unwrap();
    r.sim
        .reject_write("/sys/block/zram0/disksize", "4294967296");
    match r.set(dict([("size_percent", u32v(25))])) {
        Err(fdo::Error::Failed(m)) => assert!(m.contains("size"), "{m}"),
        other => panic!("{other:?}"),
    }
    let stored = r.stored();
    assert_eq!(stored.size, hyperde_zram::config::Size::Percent(50));
    assert_eq!(stored.swappiness, 120);
    // The previous configuration runs again.
    assert!(r.sim.swapping());
    assert_eq!(
        r.sim.get("/sys/block/zram0/disksize").trim(),
        (8 * GIB).to_string()
    );
}

#[test]
fn a_file_that_cannot_be_written_stops_before_the_device_is_touched() {
    let r = rig("no-write");
    r.sim.fail_atomic_write(true);
    match r.set(dict([("size_percent", u32v(25))])) {
        Err(fdo::Error::Failed(m)) => assert!(m.contains(CONFIG_PATH), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(r.sim.log_with("run ").is_empty());
    assert!(r.sim.log_with("write /sys/block/zram0/").is_empty());
}

#[test]
fn a_writeback_device_is_validated_and_set() {
    let r = rig("wb-set");
    r.sim.add_block_device("/dev/sdb1", 8, 17);
    r.sim.add_link("/dev/disk/by-partlabel/spare", "/dev/sdb1");
    let result = r
        .set(dict([
            ("writeback_device", strv("/dev/disk/by-partlabel/spare")),
            ("writeback_limit", u64v(GIB)),
        ]))
        .unwrap();
    assert!(flag(&result, "applied"));
    // The kernel gets the canonical path.
    assert!(
        r.sim
            .position("write /sys/block/zram0/backing_dev /dev/sdb1")
            .is_some()
    );
    // The stored configuration keeps the name the caller used.
    assert_eq!(r.stored().writeback_device, "/dev/disk/by-partlabel/spare");
    assert!(
        r.sim
            .position("write /sys/block/zram0/writeback_limit 262144")
            .is_some()
    );
}

// --- the background state does not flap during a resize -----------------------------

#[test]
fn active_stays_true_while_the_device_is_swapped_off_for_a_resize() {
    let r = rig("active-resize");
    let seen_inactive = Arc::new(AtomicBool::new(false));
    let announced: Arc<Mutex<Vec<bool>>> = Arc::default();
    let sink = announced.clone();
    r.service
        .set_signal_sink(move |a| sink.lock().unwrap().push(a));
    r.service.refresh_active();
    let probe = r.service.clone();
    let flag = seen_inactive.clone();
    *r.sim.on_swapoff.lock().unwrap() = Some(Box::new(move || {
        // Inside swapoff the swap area still exists; poll as the monitor does.
        probe.refresh_active();
        if !probe.active() {
            flag.store(true, Ordering::SeqCst);
        }
    }));
    let sim = r.sim.clone();
    let probe = r.service.clone();
    let flag = seen_inactive.clone();
    r.sim.after_write.lock().unwrap().insert(
        "/sys/block/zram0/reset".into(),
        Box::new(move |_| {
            // Between swapoff and swapon /proc/swaps has no zram.
            assert!(!sim.swapping());
            probe.refresh_active();
            if !probe.active() {
                flag.store(true, Ordering::SeqCst);
            }
        }),
    );
    r.set(dict([("size_percent", u32v(25))])).unwrap();
    assert!(
        !seen_inactive.load(Ordering::SeqCst),
        "Active went false during the resize"
    );
    assert!(
        announced.lock().unwrap().is_empty(),
        "{:?}",
        announced.lock().unwrap()
    );
    assert!(r.service.active());
}

#[test]
fn a_resize_that_ends_without_zram_announces_it() {
    let r = rig("active-lost");
    let announced: Arc<Mutex<Vec<bool>>> = Arc::default();
    let sink = announced.clone();
    r.service
        .set_signal_sink(move |a| sink.lock().unwrap().push(a));
    r.service.refresh_active();
    // Both the new setup and the rollback fail.
    r.sim
        .reject_write("/sys/block/zram0/disksize", "4294967296");
    r.sim
        .reject_write("/sys/block/zram0/disksize", "8589934592");
    assert!(r.set(dict([("size_percent", u32v(25))])).is_err());
    assert!(!r.service.active());
    assert_eq!(*announced.lock().unwrap(), [false]);
}

#[test]
fn a_change_made_behind_the_service_is_announced_once() {
    let r = rig("active-external");
    let announced: Arc<Mutex<Vec<bool>>> = Arc::default();
    let sink = announced.clone();
    r.service
        .set_signal_sink(move |a| sink.lock().unwrap().push(a));
    r.service.refresh_active();
    r.service.refresh_active();
    assert!(announced.lock().unwrap().is_empty());
    r.sim
        .put("/proc/swaps", "Filename\tType\tSize\tUsed\tPriority\n");
    r.service.refresh_active();
    r.service.refresh_active();
    assert_eq!(*announced.lock().unwrap(), [false]);
    assert!(!r.service.active());
    r.sim.put(
        "/proc/swaps",
        "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0\tpartition\t1024\t0\t100\n",
    );
    r.service.poll();
    assert_eq!(*announced.lock().unwrap(), [false, true]);
}

#[test]
fn start_on_a_machine_without_zram_leaves_it_inactive_and_says_why() {
    let sim = Sim::new("start-nozram");
    sim.set_module_available(false);
    let service = MemoryService::new(sim.system(), FakeAuthority::new(true), CONFIG_PATH);
    let error = service.start().unwrap_err();
    assert!(
        error.to_string().contains("zram is not available"),
        "{error}"
    );
    assert!(!service.active());
}

#[test]
fn start_with_a_broken_file_does_not_touch_the_device() {
    let sim = Sim::new("start-broken");
    sim.put(CONFIG_PATH, "priority = 40000\n");
    let service = MemoryService::new(sim.system(), FakeAuthority::new(true), CONFIG_PATH);
    let error = service.start().unwrap_err();
    assert!(error.to_string().contains("out of range"), "{error}");
    assert!(sim.log().is_empty());
}

#[test]
fn start_when_zram_already_runs_as_configured_changes_nothing_but_live_values() {
    let r = rig("restart");
    let again = MemoryService::new(r.sim.system(), r.authority.clone(), CONFIG_PATH);
    again.start().unwrap();
    assert!(r.sim.log_with("run ").is_empty());
    assert!(r.sim.log_with("write /sys/block/zram0/reset").is_empty());
}

// --- every request the helper refuses ------------------------------------------------

/// Requests that fail before polkit is asked (their shape is wrong).
fn shape_errors() -> Vec<(&'static str, Dict, &'static str)> {
    let mut cases = vec![
        (
            "unknown key",
            dict([("bogus", u32v(1))]),
            "unknown key `bogus`",
        ),
        (
            "both sizes",
            dict([("size_percent", u32v(10)), ("size_bytes", u64v(GIB))]),
            "exclude each other",
        ),
        (
            "a variant in a variant",
            dict([(
                "swappiness",
                OwnedValue::try_from(Value::Value(Box::new(Value::U32(1)))).unwrap(),
            )]),
            "wrong type",
        ),
    ];
    // Every key with a value of the wrong type.
    for key in hyperde_zram::config::KEYS {
        cases.push((
            "wrong type",
            dict([(*key, OwnedValue::from(1u8))]),
            "wrong type",
        ));
    }
    // A key's type is exact: neither wider nor signed.
    cases.push((
        "u64 for a u32",
        dict([("swappiness", u64v(1))]),
        "wrong type",
    ));
    cases.push((
        "i32 for a u32",
        dict([("page_cluster", i32v(1))]),
        "wrong type",
    ));
    cases.push((
        "u32 for an i32",
        dict([("priority", u32v(1))]),
        "wrong type",
    ));
    cases.push((
        "u32 for a u64",
        dict([("writeback_limit", u32v(0))]),
        "wrong type",
    ));
    cases.push((
        "string for a u32",
        dict([("swappiness", strv("1"))]),
        "wrong type",
    ));
    cases.push((
        "u32 for a string",
        dict([("algorithm", u32v(1))]),
        "wrong type",
    ));
    cases
}

#[test]
fn a_request_of_the_wrong_shape_is_refused_before_polkit_is_asked() {
    for (name, request, needle) in shape_errors() {
        let r = rig("shape");
        r.sim.clear_log();
        let stored_before = r.sim.get(CONFIG_PATH);
        assert_invalid(r.set(request), needle);
        assert!(r.authority.checked().is_empty(), "{name}: polkit was asked");
        assert!(r.sim.log().is_empty(), "{name}: {:?}", r.sim.log());
        assert_eq!(r.sim.get(CONFIG_PATH), stored_before, "{name}");
    }
}

/// Requests that polkit allows and validation refuses: (name, request,
/// expected text, how to prepare the machine).
#[allow(clippy::type_complexity)]
fn range_errors() -> Vec<(&'static str, Dict, &'static str, fn(&Sim))> {
    fn nothing(_: &Sim) {}
    fn devices(sim: &Sim) {
        sim.add_block_device("/dev/sdb1", 8, 17); // fine, for the control case
        sim.add_block_device("/dev/sdc1", 8, 33);
        sim.mount(8, 33);
        sim.add_block_device("/dev/sdd1", 8, 49);
        sim.add_disk_swap("/dev/sdd1", 1024, -2);
        sim.add_block_device("/dev/sde1", 8, 65);
        sim.add_holder(8, 65, "dm-0");
        sim.add_block_device("/dev/sdf", 8, 80);
        sim.add_partition(8, 80, "sdf1");
        sim.add_block_device("/dev/sdg1", 8, 97);
        sim.set_read_only(8, 97);
        sim.add_block_device("/dev/zram1", 252, 1);
        sim.put("/dev/plain", "");
        sim.add_link("/dev/disk/by-id/sneaky", "/dev/plain");
        sim.put("/etc/passwd", "root\n");
        sim.add_link("/dev/disk/by-id/escape", "/etc/passwd");
        sim.add_link("/dev/disk/by-id/sdc", "/dev/sdc1");
    }
    vec![
        (
            "size_percent 0",
            dict([("size_percent", u32v(0))]),
            "size_percent 0 is out of range",
            nothing,
        ),
        (
            "size_percent 201",
            dict([("size_percent", u32v(201))]),
            "size_percent 201 is out of range",
            nothing,
        ),
        (
            "size_percent huge",
            dict([("size_percent", u32v(u32::MAX))]),
            "out of range",
            nothing,
        ),
        (
            "size_bytes small",
            dict([("size_bytes", u64v(1 << 20))]),
            "minimum",
            nothing,
        ),
        (
            "size_bytes zero",
            dict([("size_bytes", u64v(0))]),
            "minimum",
            nothing,
        ),
        (
            "size_bytes over twice the RAM",
            dict([("size_bytes", u64v(40 * GIB))]),
            "exceeds 200%",
            nothing,
        ),
        (
            "size_bytes max",
            dict([("size_bytes", u64v(u64::MAX))]),
            "exceeds 200%",
            nothing,
        ),
        (
            "algorithm not offered",
            dict([("algorithm", strv("brotli"))]),
            "does not offer the algorithm `brotli`",
            nothing,
        ),
        (
            "algorithm with a space",
            dict([("algorithm", strv("zstd lz4"))]),
            "not a valid name",
            nothing,
        ),
        (
            "algorithm with a newline",
            dict([("algorithm", strv("zstd\n1"))]),
            "not a valid name",
            nothing,
        ),
        (
            "algorithm empty",
            dict([("algorithm", strv(""))]),
            "not a valid name",
            nothing,
        ),
        (
            "algorithm dash",
            dict([("algorithm", strv("-zstd"))]),
            "not a valid name",
            nothing,
        ),
        (
            "algorithm path",
            dict([("algorithm", strv("../../x"))]),
            "not a valid name",
            nothing,
        ),
        (
            "algorithm long",
            dict([("algorithm", strv(&"z".repeat(64)))]),
            "not a valid name",
            nothing,
        ),
        (
            "priority negative",
            dict([("priority", i32v(-1))]),
            "priority -1 is out of range",
            nothing,
        ),
        (
            "priority too high",
            dict([("priority", i32v(32768))]),
            "out of range",
            nothing,
        ),
        (
            "priority min",
            dict([("priority", i32v(i32::MIN))]),
            "out of range",
            nothing,
        ),
        (
            "swappiness 201",
            dict([("swappiness", u32v(201))]),
            "swappiness 201",
            nothing,
        ),
        (
            "page_cluster 32",
            dict([("page_cluster", u32v(32))]),
            "page_cluster 32",
            nothing,
        ),
        (
            "writeback_limit not a page",
            dict([("writeback_limit", u64v(1000))]),
            "multiple of 4096",
            nothing,
        ),
        (
            "writeback_limit huge",
            dict([("writeback_limit", u64v(u64::MAX - 4095))]),
            "too large",
            nothing,
        ),
        (
            "writeback_idle_seconds huge",
            dict([("writeback_idle_seconds", u32v(u32::MAX))]),
            "out of range",
            nothing,
        ),
        (
            "writeback_interval_seconds 59",
            dict([("writeback_interval_seconds", u32v(59))]),
            "out of range",
            nothing,
        ),
        (
            "writeback_interval_seconds 86401",
            dict([("writeback_interval_seconds", u32v(86_401))]),
            "out of range",
            nothing,
        ),
        (
            "mem_limit_bytes small",
            dict([("mem_limit_bytes", u64v(4096))]),
            "out of range",
            nothing,
        ),
        (
            "device outside /dev",
            dict([("writeback_device", strv("/etc/passwd"))]),
            "not a path below /dev",
            nothing,
        ),
        (
            "device relative",
            dict([("writeback_device", strv("sdb1"))]),
            "not a path below /dev",
            nothing,
        ),
        (
            "device with ..",
            dict([("writeback_device", strv("/dev/../etc/passwd"))]),
            "not a path below /dev",
            nothing,
        ),
        (
            "device with a space",
            dict([("writeback_device", strv("/dev/sdb 1"))]),
            "not a path below /dev",
            nothing,
        ),
        (
            "device missing",
            dict([("writeback_device", strv("/dev/nonexistent"))]),
            "cannot be used",
            devices,
        ),
        (
            "device not a block device",
            dict([("writeback_device", strv("/dev/plain"))]),
            "is not a block device",
            devices,
        ),
        (
            "device link to a file",
            dict([("writeback_device", strv("/dev/disk/by-id/sneaky"))]),
            "is not a block device",
            devices,
        ),
        (
            "device link out of /dev",
            dict([("writeback_device", strv("/dev/disk/by-id/escape"))]),
            "is not below /dev",
            devices,
        ),
        (
            "device mounted",
            dict([("writeback_device", strv("/dev/sdc1"))]),
            "is mounted",
            devices,
        ),
        (
            "device mounted through a link",
            dict([("writeback_device", strv("/dev/disk/by-id/sdc"))]),
            "is mounted",
            devices,
        ),
        (
            "device in use as swap",
            dict([("writeback_device", strv("/dev/sdd1"))]),
            "is in use as swap",
            devices,
        ),
        (
            "device held",
            dict([("writeback_device", strv("/dev/sde1"))]),
            "is held by another device",
            devices,
        ),
        (
            "device with partitions",
            dict([("writeback_device", strv("/dev/sdf"))]),
            "has partitions",
            devices,
        ),
        (
            "device read-only",
            dict([("writeback_device", strv("/dev/sdg1"))]),
            "is read-only",
            devices,
        ),
        (
            "device is zram",
            dict([("writeback_device", strv("/dev/zram1"))]),
            "is a zram device",
            devices,
        ),
    ]
}

#[test]
fn every_value_out_of_range_is_refused_after_polkit_and_changes_nothing() {
    for (name, request, needle, prepare) in range_errors() {
        let r = rig("range");
        prepare(&r.sim);
        r.sim.clear_log();
        let stored_before = r.sim.get(CONFIG_PATH);
        let zram_before = r.sim.get("/sys/block/zram0/disksize");
        assert_invalid(r.set(request), needle);
        assert_eq!(r.authority.checked().len(), 1, "{name}");
        assert!(r.sim.log().is_empty(), "{name}: {:?}", r.sim.log());
        assert_eq!(r.sim.get(CONFIG_PATH), stored_before, "{name}");
        assert_eq!(
            r.sim.get("/sys/block/zram0/disksize"),
            zram_before,
            "{name}"
        );
        assert!(r.sim.swapping(), "{name}");
    }
}

#[test]
fn the_control_cases_of_the_refusals_are_accepted() {
    // The same machine and the same kinds of request, with valid values.
    let r = rig("controls");
    r.sim.add_block_device("/dev/sdb1", 8, 17);
    for ok in [
        dict([("size_percent", u32v(1))]),
        dict([("size_percent", u32v(200))]),
        dict([("size_bytes", u64v(64 << 20))]),
        dict([("priority", i32v(0))]),
        dict([("priority", i32v(32767))]),
        dict([("swappiness", u32v(0))]),
        dict([("swappiness", u32v(200))]),
        dict([("page_cluster", u32v(31))]),
        dict([("writeback_limit", u64v(4096))]),
        dict([("writeback_interval_seconds", u32v(60))]),
        dict([("writeback_interval_seconds", u32v(86_400))]),
        dict([("mem_limit_bytes", u64v(1 << 20))]),
        dict([("writeback_device", strv("/dev/sdb1"))]),
        dict([("algorithm", strv("lzo-rle"))]),
    ] {
        let shown = format!("{ok:?}");
        let result = r.set(ok).unwrap_or_else(|e| panic!("{shown}: {e}"));
        assert!(flag(&result, "applied"), "{shown}");
    }
}

#[test]
fn a_kernel_without_writeback_refuses_a_writeback_device() {
    let r = rig("wb-unsupported");
    // zram0 exists and has no backing_dev: the kernel lacks writeback.
    std::fs::remove_file(r.sim.path("/sys/block/zram0/backing_dev")).unwrap();
    r.sim.add_block_device("/dev/sdb1", 8, 17);
    r.sim.clear_log();
    assert_invalid(
        r.set(dict([("writeback_device", strv("/dev/sdb1"))])),
        "CONFIG_ZRAM_WRITEBACK",
    );
    assert!(r.sim.log().is_empty());
}

#[test]
fn a_caller_polkit_does_not_authorise_is_refused_and_nothing_is_touched() {
    let r = rig("denied");
    r.authority.allow.store(false, Ordering::SeqCst);
    r.sim.clear_log();
    match r.set(dict([("size_percent", u32v(25))])) {
        Err(fdo::Error::AccessDenied(m)) => assert!(m.contains(MEMORY_POLKIT_ACTION), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        r.authority.checked(),
        [(CALLER.to_owned(), MEMORY_POLKIT_ACTION.to_owned())]
    );
    assert!(r.sim.log().is_empty());
}

#[test]
fn a_polkit_that_fails_is_an_error_and_nothing_is_touched() {
    let r = rig("polkit-error");
    *r.authority.error.lock().unwrap() = Some("polkit: no such name".into());
    r.sim.clear_log();
    match r.set(dict([("size_percent", u32v(25))])) {
        Err(fdo::Error::Failed(m)) => assert!(m.contains("polkit"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(r.sim.log().is_empty());
}

#[test]
fn a_request_without_a_sender_is_refused() {
    let r = rig("no-sender");
    r.sim.clear_log();
    assert!(matches!(
        r.service.set_config(None, dict([("swappiness", u32v(1))])),
        Err(fdo::Error::AccessDenied(_))
    ));
    assert!(r.authority.checked().is_empty());
    assert!(r.sim.log().is_empty());
}

#[test]
fn concurrent_requests_are_applied_one_after_the_other() {
    let r = rig("concurrent");
    let service = Arc::new(r.service.clone());
    let done = Arc::new(AtomicUsize::new(0));
    let threads: Vec<_> = (0..6u32)
        .map(|i| {
            let service = service.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                let request = dict([("swappiness", u32v(100 + i))]);
                service
                    .set_config(Some(format!(":1.{i}")), request)
                    .unwrap();
                done.fetch_add(1, Ordering::SeqCst);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(done.load(Ordering::SeqCst), 6);
    // Whichever request came last, the file and the kernel agree.
    let stored = r.stored();
    assert_eq!(
        r.sim.get("/proc/sys/vm/swappiness"),
        stored.swappiness.to_string()
    );
    assert!((100..106).contains(&stored.swappiness));
}

// --- ProtectProcesses ---------------------------------------------------------------------

/// The caller is process 500 of user 1000 in session 7.
fn process_rig(tag: &str) -> Rig {
    let r = rig(tag);
    *r.authority.credentials.lock().unwrap() = Credentials {
        uid: 1000,
        pid: 500,
    };
    let s = &r.sim;
    s.add_process(500, 1, 1000, 100, 0, 7); // the session manager
    s.add_process(501, 500, 1000, 110, 0, 7); // the compositor
    s.add_process(502, 501, 1000, 120, 0, 7); // its child
    s.add_process(600, 1, 1001, 130, 0, 9); // another user's
    s.add_process(601, 1, 1000, 140, 0, 7); // the same user's, not a descendant
    s.add_process(602, 500, 1000, 150, 0, 99); // a descendant in another session
    s.add_process(603, 500, 1000, 160, -500, 7); // already protected more
    s.put(
        "/proc/604/status",
        "Name:\tx\nUid:\t1000\t0\t0\t0\n", // a setuid program
    );
    s.put(
        "/proc/604/stat",
        "604 (x) S 500 604 604 0 -1 4194560 1 0 0 0 1 2 0 0 20 0 1 0 170 1000 10\n",
    );
    s.put("/proc/604/oom_score_adj", "0\n");
    r.sim.clear_log();
    r
}

fn oom(r: &Rig, pid: u32) -> String {
    r.sim
        .get(&format!("/proc/{pid}/oom_score_adj"))
        .trim()
        .to_owned()
}

#[test]
fn the_caller_and_its_descendants_are_protected() {
    let r = process_rig("protect");
    r.service
        .protect_processes(Some(CALLER.into()), vec![500, 501, 502, 501])
        .unwrap();
    for pid in [500, 501, 502] {
        assert_eq!(oom(&r, pid), "-300", "{pid}");
    }
    // The duplicate was written once.
    assert_eq!(r.sim.log_with("write /proc/501/oom_score_adj").len(), 1);
    // polkit is not involved: the processes are the caller's own.
    assert!(r.authority.checked().is_empty());
}

#[test]
fn a_process_that_is_protected_more_is_not_raised() {
    let r = process_rig("protect-lower");
    r.service
        .protect_processes(Some(CALLER.into()), vec![603])
        .unwrap();
    assert_eq!(oom(&r, 603), "-500");
    assert!(r.sim.log().is_empty());
}

#[test]
fn an_empty_request_does_nothing() {
    let r = process_rig("protect-empty");
    r.service
        .protect_processes(Some(CALLER.into()), vec![])
        .unwrap();
    assert!(r.sim.log().is_empty());
}

#[test]
fn every_process_the_caller_may_not_protect_is_refused_and_nothing_is_written() {
    let too_many: Vec<u32> = (1000..1017).collect();
    let cases: Vec<(&str, Vec<u32>, &str)> = vec![
        ("more than 16", too_many, "at most 16"),
        ("pid 0", vec![0], "not a process id"),
        ("pid 1", vec![1], "not a process id"),
        ("above pid_max", vec![4_194_305], "not a process id"),
        ("u32 max", vec![u32::MAX], "not a process id"),
        ("no such process", vec![9999], "does not exist"),
        ("another user's", vec![600], "does not belong to the caller"),
        (
            "a setuid program of the caller",
            vec![604],
            "does not belong to the caller",
        ),
        (
            "not a descendant",
            vec![601],
            "not the caller or one of its descendants",
        ),
        (
            "another session",
            vec![602],
            "not in the caller's login session",
        ),
        (
            "a bad one after good ones",
            vec![501, 502, 600],
            "does not belong",
        ),
        (
            "a bad one before good ones",
            vec![601, 501, 502],
            "descendants",
        ),
    ];
    for (name, pids, needle) in cases {
        let r = process_rig("protect-refused");
        let result = r.service.protect_processes(Some(CALLER.into()), pids);
        match result {
            Err(fdo::Error::InvalidArgs(m)) | Err(fdo::Error::AccessDenied(m)) => {
                assert!(m.contains(needle), "{name}: `{m}` lacks `{needle}`");
            }
            other => panic!("{name}: {other:?}"),
        }
        assert!(r.sim.log().is_empty(), "{name}: {:?}", r.sim.log());
        for pid in [500, 501, 502] {
            assert_eq!(oom(&r, pid), "0", "{name}: {pid}");
        }
    }
}

#[test]
fn a_request_without_a_sender_protects_nothing() {
    let r = process_rig("protect-no-sender");
    assert!(matches!(
        r.service.protect_processes(None, vec![501]),
        Err(fdo::Error::AccessDenied(_))
    ));
    assert_eq!(oom(&r, 501), "0");
}

#[test]
fn a_process_that_changed_while_it_was_protected_gets_its_value_back() {
    let r = process_rig("protect-race");
    // The process is replaced (a new start time) right after the write.
    let sim = r.sim.clone();
    r.sim.after_write.lock().unwrap().insert(
        "/proc/501/oom_score_adj".into(),
        Box::new(move |_| {
            sim.put(
                "/proc/501/stat",
                "501 (y) S 500 501 501 0 -1 4194560 1 0 0 0 1 2 0 0 20 0 1 0 99999 1000 10\n",
            );
        }),
    );
    match r.service.protect_processes(Some(CALLER.into()), vec![501]) {
        Err(fdo::Error::Failed(m)) => assert!(m.contains("process 501"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(oom(&r, 501), "0");
}

#[test]
fn a_vanished_process_is_reported_after_the_others_were_done() {
    let r = process_rig("protect-vanish");
    let sim = r.sim.clone();
    // 502 disappears when 501 has been written.
    r.sim.after_write.lock().unwrap().insert(
        "/proc/501/oom_score_adj".into(),
        Box::new(move |_| {
            let _ = std::fs::remove_dir_all(sim.path("/proc/502"));
        }),
    );
    match r
        .service
        .protect_processes(Some(CALLER.into()), vec![501, 502])
    {
        Err(fdo::Error::Failed(m)) => assert!(m.contains("process 502"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(oom(&r, 501), "-300");
}
