// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The zram setup order, the resize and reset path and the teardown, on a
// simulated machine (tests/zram_support): a tree of sysfs and procfs files
// under the target directory that plays the kernel's rules (a size, an
// algorithm or a writeback device is refused once the device is set up) and
// records every write and every program in order. The expected orders come
// from the kernel's documentation of zram (Documentation/admin-guide/blockdev/
// zram.rst: algorithm, backing device and size before the device is used;
// mkswap and swapon after it) and from docs/BACKGROUND.md section 3.9.

mod zram_support;

use std::sync::Arc;

use hyperde_zram::config::{Size, ZramConfig};
use hyperde_zram::kernel::Zram;
use hyperde_zram::setup::{self, Converged, SetupError};
use hyperde_zram::system::System;
use zram_support::Sim;

fn machine(tag: &str) -> (Arc<Sim>, System) {
    let sim = Sim::new(tag);
    let sys = sim.system();
    (sim, sys)
}

fn applied(result: Result<Converged, SetupError>) -> setup::SetupReport {
    match result {
        Ok(Converged::Applied(report)) => report,
        other => panic!("expected the configuration to be applied, got {other:?}"),
    }
}

const GIB: u64 = 1 << 30;

#[test]
fn the_order_is_module_algorithm_size_mkswap_swapon_then_sysctls() {
    let (sim, sys) = machine("order");
    let report = applied(setup::converge(&sys, None, &ZramConfig::default()));
    assert!(!report.already_active);
    // 50% of 16 GiB of RAM.
    assert_eq!(
        sim.log(),
        [
            "run modprobe zram",
            "write /sys/block/zram0/comp_algorithm zstd",
            "write /sys/block/zram0/disksize 8589934592",
            "run mkswap /dev/zram0",
            "run swapon -p 100 /dev/zram0",
            "write /proc/sys/vm/swappiness 180",
            "write /proc/sys/vm/page-cluster 0",
        ]
    );
    let zram = Zram::new(&*sys.fs);
    let state = zram.state();
    assert!(state.initialized && state.swap.is_some());
    assert_eq!(state.swap.unwrap().priority, 100);
    assert_eq!(sim.get("/proc/sys/vm/swappiness"), "180");
}

#[test]
fn a_loaded_module_is_not_loaded_again() {
    let (sim, sys) = machine("loaded");
    sim.load_module();
    applied(setup::converge(&sys, None, &ZramConfig::default()));
    assert!(sim.log_with("run modprobe").is_empty());
}

#[test]
fn writeback_device_comes_before_the_size_and_the_budget_after_swapon() {
    let (sim, sys) = machine("wb-order");
    sim.add_block_device("/dev/sdb1", 8, 17);
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        writeback_limit: GIB,
        mem_limit_bytes: 2 * GIB,
        priority: 7,
        ..ZramConfig::default()
    };
    let report = applied(setup::converge(&sys, None, &config));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(
        sim.log(),
        [
            "run modprobe zram",
            "write /sys/block/zram0/comp_algorithm zstd",
            "write /sys/block/zram0/backing_dev /dev/sdb1",
            "write /sys/block/zram0/disksize 8589934592",
            "write /sys/block/zram0/mem_limit 2147483648",
            "run mkswap /dev/zram0",
            "run swapon -p 7 /dev/zram0",
            // 1 GiB in blocks of 4096 bytes
            "write /sys/block/zram0/writeback_limit 262144",
            "write /sys/block/zram0/writeback_limit_enable 1",
            "write /proc/sys/vm/swappiness 180",
            "write /proc/sys/vm/page-cluster 0",
        ]
    );
    assert_eq!(
        Zram::new(&*sys.fs).state().backing_dev.as_deref(),
        Some("/dev/sdb1")
    );
}

#[test]
fn writeback_without_a_limit_switches_the_limit_off() {
    let (sim, sys) = machine("wb-nolimit");
    sim.add_block_device("/dev/sdb1", 8, 17);
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        ..ZramConfig::default()
    };
    applied(setup::converge(&sys, None, &config));
    assert!(
        sim.position("write /sys/block/zram0/writeback_limit_enable 0")
            .is_some()
    );
    assert!(
        sim.log_with("write /sys/block/zram0/writeback_limit ")
            .is_empty()
    );
}

#[test]
fn size_in_bytes_is_used_as_given() {
    let (sim, sys) = machine("bytes");
    let config = ZramConfig {
        size: Size::Bytes(3 * GIB),
        algorithm: "lz4".into(),
        ..ZramConfig::default()
    };
    applied(setup::converge(&sys, None, &config));
    assert!(
        sim.position("write /sys/block/zram0/disksize 3221225472")
            .is_some()
    );
    assert!(
        sim.position("write /sys/block/zram0/comp_algorithm lz4")
            .is_some()
    );
}

#[test]
fn without_the_module_nothing_else_happens() {
    let (sim, sys) = machine("nomodule");
    sim.set_module_available(false);
    let error = setup::converge(&sys, None, &ZramConfig::default()).unwrap_err();
    assert!(
        matches!(error, SetupError::NoZram(ref m) if m.contains("modprobe zram")),
        "{error}"
    );
    assert_eq!(sim.log(), ["run modprobe zram"]);
}

#[test]
fn an_algorithm_the_kernel_does_not_offer_stops_before_any_write() {
    let (sim, sys) = machine("badalgo");
    sim.set_algorithms(&["lzo", "lzo-rle", "lz4"]);
    let error = setup::converge(&sys, None, &ZramConfig::default()).unwrap_err();
    assert!(
        matches!(error, SetupError::Invalid(ref m) if m.contains("zstd") && m.contains("lzo-rle")),
        "{error}"
    );
    assert_eq!(sim.log(), ["run modprobe zram"]);
}

#[test]
fn a_kernel_without_writeback_sets_up_without_it_and_says_so() {
    let (sim, sys) = machine("nowb");
    sim.set_writeback_supported(false);
    sim.add_block_device("/dev/sdb1", 8, 17);
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        writeback_limit: GIB,
        ..ZramConfig::default()
    };
    let report = applied(setup::converge(&sys, None, &config));
    assert_eq!(report.warnings.len(), 1);
    assert!(
        report.warnings[0].contains("CONFIG_ZRAM_WRITEBACK"),
        "{:?}",
        report.warnings
    );
    assert!(
        sim.log_with("write /sys/block/zram0/backing_dev")
            .is_empty()
    );
    assert!(sim.log_with("write /sys/block/zram0/writeback").is_empty());
    assert!(sim.swapping());
}

#[test]
fn a_writeback_device_in_use_is_left_alone_and_zram_still_comes_up() {
    let (sim, sys) = machine("wb-mounted");
    sim.add_block_device("/dev/sdb1", 8, 17);
    sim.mount(8, 17);
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        ..ZramConfig::default()
    };
    let report = applied(setup::converge(&sys, None, &config));
    assert!(
        report.warnings[0].contains("is mounted"),
        "{:?}",
        report.warnings
    );
    assert!(
        sim.log_with("write /sys/block/zram0/backing_dev")
            .is_empty()
    );
    assert!(sim.swapping());
}

#[test]
fn a_failing_swapon_resets_the_device_and_reports_the_step() {
    let (sim, sys) = machine("swapon-fails");
    sim.fail_swapon(Some("swapon: /dev/zram0: swapon failed: Invalid argument"));
    let error = setup::converge(&sys, None, &ZramConfig::default()).unwrap_err();
    assert!(
        matches!(error, SetupError::Step { step: "swapon", ref message } if message.contains("Invalid argument")),
        "{error}"
    );
    let log = sim.log();
    assert_eq!(log.last().unwrap(), "write /sys/block/zram0/reset 1");
    assert!(!sim.initialized());
    assert!(!sim.swapping());
}

#[test]
fn a_failing_mkswap_resets_the_device() {
    let (sim, sys) = machine("mkswap-fails");
    sim.fail_mkswap(Some("mkswap: failed"));
    let error = setup::converge(&sys, None, &ZramConfig::default()).unwrap_err();
    assert!(
        matches!(error, SetupError::Step { step: "mkswap", .. }),
        "{error}"
    );
    assert!(!sim.initialized());
    assert!(sim.position("run swapon -p 100 /dev/zram0").is_none());
}

#[test]
fn a_configuration_the_running_device_already_has_only_sets_the_live_values() {
    let (sim, sys) = machine("same");
    let config = ZramConfig::default();
    applied(setup::converge(&sys, None, &config));
    sim.clear_log();
    let report = applied(setup::converge(&sys, Some(&config), &config));
    assert!(report.already_active);
    assert_eq!(
        sim.log(),
        [
            "write /sys/block/zram0/mem_limit 0",
            "write /proc/sys/vm/swappiness 180",
            "write /proc/sys/vm/page-cluster 0",
        ]
    );
}

#[test]
fn sysctls_and_the_memory_cap_change_without_a_reset() {
    let (sim, sys) = machine("live");
    let old = ZramConfig::default();
    applied(setup::converge(&sys, None, &old));
    sim.clear_log();
    let new = ZramConfig {
        swappiness: 100,
        page_cluster: 1,
        mem_limit_bytes: GIB,
        ..old.clone()
    };
    let report = applied(setup::converge(&sys, Some(&old), &new));
    assert!(report.already_active);
    assert_eq!(
        sim.log(),
        [
            "write /sys/block/zram0/mem_limit 1073741824",
            "write /proc/sys/vm/swappiness 100",
            "write /proc/sys/vm/page-cluster 1",
        ]
    );
    assert!(sim.swapping());
}

#[test]
fn a_resize_swaps_off_resets_and_sets_up_again() {
    let (sim, sys) = machine("resize");
    let old = ZramConfig::default();
    applied(setup::converge(&sys, None, &old));
    sim.clear_log();
    let new = ZramConfig {
        size: Size::Percent(25),
        ..old.clone()
    };
    applied(setup::converge(&sys, Some(&old), &new));
    assert_eq!(
        sim.log(),
        [
            "run swapoff /dev/zram0",
            "write /sys/block/zram0/reset 1",
            "write /sys/block/zram0/comp_algorithm zstd",
            "write /sys/block/zram0/disksize 4294967296",
            "run mkswap /dev/zram0",
            "run swapon -p 100 /dev/zram0",
            "write /proc/sys/vm/swappiness 180",
            "write /proc/sys/vm/page-cluster 0",
        ]
    );
    assert_eq!(Zram::new(&*sys.fs).state().disksize, 4 * GIB);
}

#[test]
fn a_new_algorithm_or_priority_also_takes_the_reset_path() {
    for (tag, change) in [
        (
            "algo",
            ZramConfig {
                algorithm: "lz4".into(),
                ..ZramConfig::default()
            },
        ),
        (
            "prio",
            ZramConfig {
                priority: 50,
                ..ZramConfig::default()
            },
        ),
    ] {
        let (sim, sys) = machine(&format!("reset-{tag}"));
        let old = ZramConfig::default();
        applied(setup::converge(&sys, None, &old));
        sim.clear_log();
        applied(setup::converge(&sys, Some(&old), &change));
        let swapoff = sim.position("run swapoff /dev/zram0").unwrap();
        let reset = sim.position("write /sys/block/zram0/reset 1").unwrap();
        let swapon = sim
            .log()
            .iter()
            .position(|l| l.starts_with("run swapon"))
            .unwrap();
        assert!(swapoff < reset && reset < swapon, "{:?}", sim.log());
    }
}

#[test]
fn a_device_that_cannot_be_swapped_off_is_left_alone_and_the_change_is_deferred() {
    let (sim, sys) = machine("defer");
    let old = ZramConfig::default();
    applied(setup::converge(&sys, None, &old));
    sim.clear_log();
    sim.fail_swapoff(Some(
        "swapoff: /dev/zram0: swapoff failed: Cannot allocate memory",
    ));
    let new = ZramConfig {
        size: Size::Percent(10),
        ..old.clone()
    };
    match setup::converge(&sys, Some(&old), &new).unwrap() {
        Converged::Deferred(reason) => {
            assert!(reason.contains("Cannot allocate memory"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    // Only the swapoff was tried; nothing was reset or written.
    assert_eq!(sim.log(), ["run swapoff /dev/zram0"]);
    assert!(sim.swapping());
    assert_eq!(Zram::new(&*sys.fs).state().disksize, 8 * GIB);
}

#[test]
fn without_the_memory_to_take_the_pages_back_swapoff_is_not_even_tried() {
    let (sim, sys) = machine("headroom");
    let old = ZramConfig::default();
    applied(setup::converge(&sys, None, &old));
    // 6 GiB stored uncompressed in 1 GiB; 2 GiB of RAM are available:
    // 6 - 1 = 5 GiB (plus the 819 MiB reserve) are needed.
    sim.put(
        "/sys/block/zram0/mm_stat",
        &format!("{} {} {} 0 0 0 0 0 0\n", 6 * GIB, GIB, GIB),
    );
    sim.set_meminfo(16 << 20, 2 << 20);
    sim.clear_log();
    let new = ZramConfig {
        size: Size::Percent(10),
        ..old.clone()
    };
    match setup::converge(&sys, Some(&old), &new).unwrap() {
        Converged::Deferred(reason) => assert!(reason.contains("free memory"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(sim.log().is_empty(), "{:?}", sim.log());
    assert!(sim.swapping());
}

#[test]
fn with_enough_memory_the_resize_goes_on() {
    let (sim, sys) = machine("headroom-ok");
    let old = ZramConfig::default();
    applied(setup::converge(&sys, None, &old));
    sim.put(
        "/sys/block/zram0/mm_stat",
        &format!("{} {} {} 0 0 0 0 0 0\n", 6 * GIB, GIB, GIB),
    );
    sim.set_meminfo(16 << 20, 8 << 20);
    let new = ZramConfig {
        size: Size::Percent(10),
        ..old.clone()
    };
    applied(setup::converge(&sys, Some(&old), &new));
    assert_eq!(
        Zram::new(&*sys.fs).state().disksize,
        1_717_985_280 / 4096 * 4096
    );
}

#[test]
fn a_failing_new_setup_brings_the_previous_configuration_back() {
    let (sim, sys) = machine("rollback");
    let old = ZramConfig::default();
    applied(setup::converge(&sys, None, &old));
    sim.clear_log();
    // The kernel refuses the new size only.
    sim.reject_write("/sys/block/zram0/disksize", "4294967296");
    let new = ZramConfig {
        size: Size::Percent(25),
        ..old.clone()
    };
    let error = setup::converge(&sys, Some(&old), &new).unwrap_err();
    assert!(
        matches!(error, SetupError::Step { step: "size", .. }),
        "{error}"
    );
    // Swapped off, reset, the new size refused, reset again, then the old
    // configuration set up again.
    let log = sim.log();
    assert_eq!(log[0], "run swapoff /dev/zram0");
    assert_eq!(
        sim.log_with("write /sys/block/zram0/disksize"),
        [
            "write /sys/block/zram0/disksize 4294967296",
            "write /sys/block/zram0/disksize 8589934592",
        ]
    );
    assert_eq!(log.last().unwrap(), "write /proc/sys/vm/page-cluster 0");
    assert!(sim.swapping());
    assert_eq!(Zram::new(&*sys.fs).state().disksize, 8 * GIB);
    assert!(setup::running_matches(&sys, &old));
}

#[test]
fn a_failing_setup_of_an_idle_machine_leaves_nothing_to_roll_back() {
    let (sim, sys) = machine("no-rollback");
    sim.reject_write("/sys/block/zram0/disksize", "8589934592");
    let error =
        setup::converge(&sys, Some(&ZramConfig::default()), &ZramConfig::default()).unwrap_err();
    assert!(
        matches!(error, SetupError::Step { step: "size", .. }),
        "{error}"
    );
    assert_eq!(sim.log_with("write /sys/block/zram0/disksize").len(), 1);
    assert!(!sim.swapping() && !sim.initialized());
}

#[test]
fn the_teardown_swaps_off_then_resets() {
    let (sim, sys) = machine("teardown");
    applied(setup::converge(&sys, None, &ZramConfig::default()));
    sim.clear_log();
    setup::teardown(&sys).unwrap();
    assert_eq!(
        sim.log(),
        ["run swapoff /dev/zram0", "write /sys/block/zram0/reset 1"]
    );
    assert!(!sim.initialized() && !sim.swapping());
    // And again: nothing is left to do.
    sim.clear_log();
    setup::teardown(&sys).unwrap();
    assert!(sim.log().is_empty());
}

#[test]
fn the_teardown_of_a_machine_without_zram_does_nothing() {
    let (sim, sys) = machine("teardown-none");
    setup::teardown(&sys).unwrap();
    assert!(sim.log().is_empty());
}

#[test]
fn a_failing_swapoff_stops_the_teardown() {
    let (sim, sys) = machine("teardown-fails");
    applied(setup::converge(&sys, None, &ZramConfig::default()));
    sim.clear_log();
    sim.fail_swapoff(Some("swapoff: busy"));
    let error = setup::teardown(&sys).unwrap_err();
    assert!(
        matches!(
            error,
            SetupError::Step {
                step: "swapoff",
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(sim.log(), ["run swapoff /dev/zram0"]);
}

#[test]
fn running_matches_compares_size_algorithm_priority_and_writeback() {
    let (sim, sys) = machine("matches");
    sim.add_block_device("/dev/sdb1", 8, 17);
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        ..ZramConfig::default()
    };
    assert!(!setup::running_matches(&sys, &config));
    applied(setup::converge(&sys, None, &config));
    assert!(setup::running_matches(&sys, &config));
    for different in [
        ZramConfig {
            size: Size::Percent(51),
            ..config.clone()
        },
        ZramConfig {
            algorithm: "lz4".into(),
            ..config.clone()
        },
        ZramConfig {
            priority: 99,
            ..config.clone()
        },
        ZramConfig {
            writeback_device: String::new(),
            ..config.clone()
        },
    ] {
        assert!(!setup::running_matches(&sys, &different), "{different:?}");
    }
    // Live settings do not matter.
    let live = ZramConfig {
        swappiness: 1,
        writeback_limit: GIB,
        ..config.clone()
    };
    assert!(setup::running_matches(&sys, &live));
}

#[test]
fn a_device_left_set_up_but_not_swapping_is_reset_first() {
    let (sim, sys) = machine("leftover");
    sim.load_module();
    sim.put("/sys/block/zram0/disksize", "1048576\n");
    sim.put("/sys/block/zram0/initstate", "1\n");
    applied(setup::converge(&sys, None, &ZramConfig::default()));
    let log = sim.log();
    assert_eq!(log[0], "write /sys/block/zram0/reset 1");
    assert!(sim.swapping());
}

#[test]
fn disk_swap_is_not_touched() {
    let (sim, sys) = machine("disk-swap");
    sim.add_disk_swap("/dev/sda3", 2_097_148, -2);
    applied(setup::converge(&sys, None, &ZramConfig::default()));
    let swaps = sim.get("/proc/swaps");
    assert!(swaps.contains("/dev/sda3") && swaps.contains("/dev/zram0"));
    setup::teardown(&sys).unwrap();
    assert!(sim.get("/proc/swaps").contains("/dev/sda3"));
}

#[test]
fn a_writeback_device_the_kernel_refuses_does_not_stop_zram() {
    let (sim, sys) = machine("wb-refused");
    sim.add_block_device("/dev/sdb1", 8, 17);
    // The device passes every check of ours, and the kernel still refuses it
    // (another holder has it open exclusively).
    sim.reject_write("/sys/block/zram0/backing_dev", "/dev/sdb1");
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        writeback_limit: GIB,
        ..ZramConfig::default()
    };
    let report = applied(setup::converge(&sys, None, &config));
    assert_eq!(report.warnings.len(), 1);
    assert!(
        report.warnings[0].contains("the kernel refused /dev/sdb1"),
        "{:?}",
        report.warnings
    );
    assert!(sim.swapping());
    // No writeback budget either, since there is no writeback.
    assert!(
        sim.log_with("write /sys/block/zram0/writeback_limit")
            .is_empty()
    );
    assert_eq!(Zram::new(&*sys.fs).state().backing_dev, None);
}
