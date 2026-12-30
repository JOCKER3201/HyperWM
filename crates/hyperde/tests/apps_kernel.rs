// The kernel interfaces of HyperDE's background apps on a fake tree (unit
// hyperde-apps): cgroup v2 files, procfs, PSI and zram's statistics. Expected
// values come from the kernel's documentation of the files
// (Documentation/admin-guide/cgroup-v2.rst, Documentation/accounting/psi.rst,
// Documentation/admin-guide/blockdev/zram.rst, proc(5)) and from
// docs/BACKGROUND.md sections 3.5 and 3.6.

mod apps_support;

use std::fs;
use std::time::{Duration, Instant};

use apps_support::Tree;
use hyperde::apps::kernel::{
    self, Cgroup, PressureLevel, ProcFs, PsiMonitor, Stall, ZramStats, parse_cgroup_file,
    parse_pressure, parse_stat_ppid,
};

#[test]
fn cgroup_files() {
    let tree = Tree::new("kernel-cgroup");
    let root = Cgroup::new(tree.cgroup_dir("user"));
    let leaf = root.child("app-1");
    leaf.create().unwrap();
    leaf.create().unwrap(); // an existing one is fine
    assert_eq!(leaf.name(), "app-1");

    // One pid per write, accumulated as a fake tree keeps them.
    leaf.move_process(4242).unwrap();
    leaf.move_process(4243).unwrap();
    assert_eq!(leaf.procs(), vec![4242, 4243]);
    assert!(
        leaf.populated(),
        "without cgroup.events: populated when procs lists any"
    );

    // Napping (section 3.5): weights and the cap in the kernel's formats.
    leaf.set_cpu_weight(20).unwrap();
    leaf.set_io_weight(20).unwrap();
    leaf.set_cpu_max(Some((5000, 100_000))).unwrap();
    assert_eq!(leaf.read("cpu.weight").unwrap(), "20");
    assert_eq!(leaf.read("io.weight").unwrap(), "default 20");
    assert_eq!(leaf.read("cpu.max").unwrap(), "5000 100000");
    leaf.set_cpu_max(None).unwrap();
    assert_eq!(leaf.read("cpu.max").unwrap(), "max 100000");

    // Memory (section 3.6).
    leaf.set_memory_high(Some(1 << 30)).unwrap();
    assert_eq!(leaf.memory_high(), Some(1 << 30));
    leaf.set_memory_high(None).unwrap();
    assert_eq!(leaf.read("memory.high").unwrap(), "max");
    assert_eq!(leaf.memory_high(), None);
    leaf.set_memory_low(Some(5 << 20)).unwrap();
    assert_eq!(leaf.read("memory.low").unwrap(), "5242880");
    leaf.set_oom_group(true).unwrap();
    assert_eq!(leaf.read("memory.oom.group").unwrap(), "1");
    fs::write(leaf.path().join("memory.current"), "123456\n").unwrap();
    fs::write(
        leaf.path().join("memory.stat"),
        "anon 1000\nfile 2000\nanon_thp 0\n",
    )
    .unwrap();
    assert_eq!(leaf.memory_current(), 123_456);
    assert_eq!(leaf.memory_anon(), 1000);
    assert!(leaf.reclaim(1 << 20).unwrap());
    assert_eq!(
        leaf.read("memory.reclaim").unwrap(),
        "1048576 swappiness=200"
    );

    // Freezer and kill (core files).
    assert!(!leaf.frozen());
    leaf.set_frozen(true).unwrap();
    assert!(leaf.frozen(), "without cgroup.events: cgroup.freeze");
    fs::write(leaf.path().join("cgroup.events"), "populated 1\nfrozen 0\n").unwrap();
    assert!(!leaf.frozen(), "cgroup.events wins once it exists");
    fs::write(leaf.path().join("cgroup.events"), "populated 0\nfrozen 1\n").unwrap();
    assert!(leaf.frozen());
    assert!(!leaf.populated());
    leaf.kill().unwrap();
    assert_eq!(leaf.read("cgroup.kill").unwrap(), "1");

    // A fake leaf with only files can be removed once it is empty.
    leaf.remove().unwrap();
    assert!(!leaf.exists());
}

#[test]
fn controllers_are_enabled_when_available() {
    let tree = Tree::new("kernel-controllers");
    let root = Cgroup::new(tree.cgroup_dir("user"));
    let enabled = root.enable_controllers();
    assert_eq!(enabled, vec!["cpu", "io", "memory"]);
    assert_eq!(
        root.read("cgroup.subtree_control").unwrap(),
        "+cpu\n+io\n+memory\n"
    );

    let bare = root.child("bare");
    bare.create().unwrap();
    fs::write(bare.path().join("cgroup.controllers"), "memory\n").unwrap();
    assert_eq!(bare.enable_controllers(), vec!["memory"]);
}

#[test]
fn procfs_files() {
    let tree = Tree::new("kernel-proc");
    // Pids of processes this test never signals; only files are read.
    tree.add_process(900_001, 1, "/usr/bin/foot", "/user/apps/foot-1");
    tree.add_process(900_002, 900_001, "/usr/bin/fish", "/user/apps/foot-1");
    tree.add_process(900_003, 900_002, "/usr/bin/make", "/user/apps/foot-1");
    tree.add_process(900_004, 1, "/usr/bin/other", "/user/session");
    let proc = ProcFs::new(tree.proc());
    assert_eq!(
        proc.self_cgroup().unwrap(),
        std::path::PathBuf::from("/user")
    );
    assert_eq!(
        proc.cgroup_of(900_002).unwrap(),
        std::path::PathBuf::from("/user/apps/foot-1")
    );
    assert_eq!(proc.parent_of(900_003), Some(900_002));
    assert_eq!(proc.tree(900_001), vec![900_001, 900_002, 900_003]);
    assert_eq!(
        proc.exe(900_003).unwrap(),
        std::path::PathBuf::from("/usr/bin/make")
    );
    assert_eq!(proc.pid_namespace(900_001), proc.self_pid_namespace());
    assert_eq!(proc.oom_score_adj(900_001), Some(0));
    proc.set_oom_score_adj(900_001, 500).unwrap();
    assert_eq!(proc.oom_score_adj(900_001), Some(500));
    assert!(
        proc.set_oom_score_adj(900_999, 500).is_err(),
        "no such process"
    );
    assert!(proc.exists(900_004));
    assert!(!proc.exists(900_999));
}

#[test]
fn parsers() {
    // proc(5): the command name may hold spaces and parentheses.
    assert_eq!(
        parse_stat_ppid("42 (a (b) c) S 7 42 42 0 -1 4194560"),
        Some(7)
    );
    assert_eq!(parse_stat_ppid("garbage"), None);
    // cgroup v2's line is `0::path`; v1 lines are skipped.
    assert_eq!(
        parse_cgroup_file("12:pids:/x\n0::/user.slice/app\n"),
        Some(std::path::PathBuf::from("/user.slice/app"))
    );
    // psi.rst's example format.
    let p = parse_pressure(
        "some avg10=0.12 avg60=0.34 avg300=0.56 total=1234\nfull avg10=0.01 avg60=0.02 avg300=0.03 total=567\n",
    )
    .unwrap();
    assert_eq!(p.some.total, 1234);
    assert_eq!(p.full.total, 567);
    assert!((p.some.avg60 - 0.34).abs() < 1e-9);
    // The CPU file of older kernels has only `some`.
    assert_eq!(
        parse_pressure("some avg10=0.00 avg60=0.00 avg300=0.00 total=9\n")
            .unwrap()
            .some
            .total,
        9
    );
    assert!(parse_pressure("").is_none());
}

#[test]
fn psi_monitor_scales_to_the_window() {
    let tree = Tree::new("kernel-psi");
    let proc = ProcFs::new(tree.proc());
    let mut monitor = PsiMonitor::new();
    let start = Instant::now();
    let window = Duration::from_secs(2);
    assert!(
        monitor
            .sample(start, proc.memory_pressure().unwrap(), window)
            .is_none(),
        "first sample"
    );
    // 1 s later, 100 ms of "some" and 40 ms of "full" stall: per 2 s
    // window that is 200 ms and 80 ms.
    tree.set_pressure(100_000, 40_000);
    let stall = monitor
        .sample(
            start + Duration::from_secs(1),
            proc.memory_pressure().unwrap(),
            window,
        )
        .unwrap();
    assert_eq!(
        stall,
        Stall {
            some: Duration::from_millis(200),
            full: Duration::from_millis(80)
        }
    );
    let (reclaim, stop, ask) = (
        Duration::from_millis(50),
        Duration::from_millis(150),
        Duration::from_millis(150),
    );
    assert_eq!(
        kernel::pressure_level(stall, reclaim, stop, ask),
        PressureLevel::Stop
    );
    assert_eq!(
        kernel::pressure_level(
            Stall {
                some: Duration::from_millis(60),
                full: Duration::ZERO
            },
            reclaim,
            stop,
            ask
        ),
        PressureLevel::Reclaim
    );
    assert_eq!(
        kernel::pressure_level(
            Stall {
                some: Duration::from_millis(500),
                full: Duration::from_millis(150)
            },
            reclaim,
            stop,
            ask
        ),
        PressureLevel::Ask
    );
    assert_eq!(
        kernel::pressure_level(Stall::default(), reclaim, stop, ask),
        PressureLevel::None
    );
    assert!(
        PressureLevel::Ask > PressureLevel::Stop && PressureLevel::Stop > PressureLevel::Reclaim
    );
}

#[test]
fn psi_trigger_writes_the_kernel_format() {
    let tree = Tree::new("kernel-trigger");
    let path = tree.proc().join("pressure/memory");
    fs::write(&path, "").unwrap();
    let _file = kernel::psi_trigger(
        &path,
        false,
        Duration::from_millis(150),
        Duration::from_secs(2),
    )
    .unwrap();
    // psi.rst: `"some 150000 1000000"` with its terminating NUL.
    assert_eq!(fs::read(&path).unwrap(), b"some 150000 2000000\0");
}

#[test]
fn zram_free_space() {
    let tree = Tree::new("kernel-zram");
    let zram = ZramStats::new(&tree.sys());
    tree.set_zram(10 << 30, 1 << 30);
    assert!(zram.has_free_space(10));
    // 9.5 GiB of 10: less than a tenth left.
    tree.set_zram(10 << 30, (19 << 30) / 2);
    assert!(!zram.has_free_space(10));
    // No device set up.
    tree.set_zram(0, 0);
    assert!(!zram.has_free_space(10));
    // mem_limit reached.
    let dir = tree.sys().join("block/zram0");
    fs::write(dir.join("disksize"), "1000000\n").unwrap();
    fs::write(dir.join("mm_stat"), "1000 500 950 1000 0 0 0 0 0\n").unwrap();
    assert!(!zram.has_free_space(10));
    fs::write(dir.join("mm_stat"), "1000 500 500 1000 0 0 0 0 0\n").unwrap();
    assert!(zram.has_free_space(10));
}
