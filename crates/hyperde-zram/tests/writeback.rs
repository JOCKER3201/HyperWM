// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The writeback scheduler on a simulated machine (tests/zram_support): idle
// pages are marked through `idle` and written out through `writeback`, a
// daily budget is set through `writeback_limit`. The expected writes come from
// the kernel's documentation of zram (the `idle` attribute takes `all` or,
// with CONFIG_ZRAM_TRACK_ENTRY_ACTIME, a number of seconds; `writeback` takes
// `idle`) and docs/BACKGROUND.md section 3.9.

mod zram_support;

use std::sync::Arc;

use hyperde_zram::config::ZramConfig;
use hyperde_zram::setup::{self, Converged};
use hyperde_zram::system::System;
use hyperde_zram::writeback::{BUDGET_PERIOD_SECONDS, Event, Writeback};
use zram_support::Sim;

const GIB: u64 = 1 << 30;

fn with_writeback(
    tag: &str,
    idle: u32,
    interval: u32,
    limit: u64,
) -> (Arc<Sim>, System, ZramConfig) {
    let sim = Sim::new(tag);
    let sys = sim.system();
    sim.add_block_device("/dev/sdb1", 8, 17);
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        writeback_idle_seconds: idle,
        writeback_interval_seconds: interval,
        writeback_limit: limit,
        ..ZramConfig::default()
    };
    assert!(matches!(
        setup::converge(&sys, None, &config).unwrap(),
        Converged::Applied(_)
    ));
    sim.clear_log();
    (sim, sys, config)
}

#[test]
fn pages_idle_for_a_while_are_marked_by_age_and_written_each_interval() {
    let (sim, sys, config) = with_writeback("age", 1800, 600, 0);
    let mut wb = Writeback::started_at(0);
    assert!(wb.tick(&sys, &config, 599).is_empty());
    assert!(sim.log().is_empty());
    assert_eq!(
        wb.tick(&sys, &config, 600),
        [Event::MarkedByAge(1800), Event::WrittenBack]
    );
    assert_eq!(
        sim.log(),
        [
            "write /sys/block/zram0/idle 1800",
            "write /sys/block/zram0/writeback idle",
        ]
    );
    sim.clear_log();
    assert!(wb.tick(&sys, &config, 1199).is_empty());
    assert_eq!(wb.tick(&sys, &config, 1200).len(), 2);
    assert_eq!(sim.log().len(), 2);
}

#[test]
fn with_no_idle_time_pages_are_marked_in_one_round_and_written_in_the_next() {
    let (sim, sys, config) = with_writeback("two-round", 0, 600, 0);
    let mut wb = Writeback::started_at(0);
    assert_eq!(wb.tick(&sys, &config, 600), [Event::MarkedAll]);
    assert_eq!(sim.log(), ["write /sys/block/zram0/idle all"]);
    sim.clear_log();
    assert_eq!(
        wb.tick(&sys, &config, 1200),
        [Event::WrittenBack, Event::MarkedAll]
    );
    assert_eq!(
        sim.log(),
        [
            "write /sys/block/zram0/writeback idle",
            "write /sys/block/zram0/idle all",
        ]
    );
}

#[test]
fn a_kernel_that_cannot_mark_by_age_falls_back_once_and_stays_with_two_rounds() {
    let (sim, sys, config) = with_writeback("noage", 1800, 600, 0);
    sim.set_age_marking(false);
    let mut wb = Writeback::started_at(0);
    assert_eq!(
        wb.tick(&sys, &config, 600),
        [Event::AgeMarkingUnsupported, Event::MarkedAll]
    );
    assert_eq!(
        sim.log(),
        [
            "write /sys/block/zram0/idle 1800",
            "write /sys/block/zram0/idle all",
        ]
    );
    sim.clear_log();
    // The number is not tried again.
    assert_eq!(
        wb.tick(&sys, &config, 1200),
        [Event::WrittenBack, Event::MarkedAll]
    );
    assert_eq!(
        sim.log(),
        [
            "write /sys/block/zram0/writeback idle",
            "write /sys/block/zram0/idle all",
        ]
    );
}

#[test]
fn the_budget_is_set_again_once_a_day() {
    let (sim, sys, config) = with_writeback("budget", 1800, 3600, GIB);
    let mut wb = Writeback::started_at(0);
    for t in (3600..BUDGET_PERIOD_SECONDS).step_by(3600) {
        let events = wb.tick(&sys, &config, t);
        assert!(!events.contains(&Event::BudgetRefilled), "at {t}");
    }
    sim.clear_log();
    let events = wb.tick(&sys, &config, BUDGET_PERIOD_SECONDS);
    assert_eq!(events[0], Event::BudgetRefilled);
    assert_eq!(
        sim.log()[..2],
        [
            "write /sys/block/zram0/writeback_limit 262144",
            "write /sys/block/zram0/writeback_limit_enable 1",
        ]
    );
    // The next refill is a day later.
    sim.clear_log();
    let events = wb.tick(&sys, &config, BUDGET_PERIOD_SECONDS + 3600);
    assert!(!events.contains(&Event::BudgetRefilled));
    assert!(
        sim.log_with("write /sys/block/zram0/writeback_limit")
            .is_empty()
    );
}

#[test]
fn without_a_limit_no_budget_is_written() {
    let (sim, sys, config) = with_writeback("nolimit", 1800, 3600, 0);
    let mut wb = Writeback::started_at(0);
    wb.tick(&sys, &config, BUDGET_PERIOD_SECONDS);
    assert!(
        sim.log_with("write /sys/block/zram0/writeback_limit")
            .is_empty()
    );
}

#[test]
fn nothing_happens_without_a_writeback_device_or_while_zram_is_off() {
    let sim = Sim::new("idle-machine");
    let sys = sim.system();
    let plain = ZramConfig::default();
    let mut wb = Writeback::default();
    assert!(wb.tick(&sys, &plain, 100_000).is_empty());
    assert!(sim.log().is_empty());

    let (sim, sys, config) = with_writeback("off", 1800, 60, 0);
    setup::teardown(&sys).unwrap();
    sim.clear_log();
    let mut wb = Writeback::default();
    assert!(wb.tick(&sys, &config, 100_000).is_empty());
    assert!(sim.log().is_empty());
}

#[test]
fn a_device_set_up_without_its_writeback_device_does_nothing_either() {
    // The configuration names a device, but the kernel lacks writeback.
    let sim = Sim::new("no-wb-kernel");
    sim.set_writeback_supported(false);
    sim.add_block_device("/dev/sdb1", 8, 17);
    let sys = sim.system();
    let config = ZramConfig {
        writeback_device: "/dev/sdb1".into(),
        writeback_interval_seconds: 60,
        ..ZramConfig::default()
    };
    setup::converge(&sys, None, &config).unwrap();
    sim.clear_log();
    let mut wb = Writeback::default();
    assert!(wb.tick(&sys, &config, 100_000).is_empty());
    assert!(sim.log().is_empty());
}

#[test]
fn a_first_tick_of_a_default_scheduler_runs_a_round_at_once() {
    let (sim, sys, config) = with_writeback("default", 1800, 3600, 0);
    let mut wb = Writeback::default();
    assert_eq!(wb.tick(&sys, &config, 5).len(), 2);
    assert_eq!(sim.log().len(), 2);
}

#[test]
fn a_failing_step_is_reported_not_hidden() {
    let (sim, sys, config) = with_writeback("fails", 1800, 600, 0);
    sim.reject_write("/sys/block/zram0/writeback", "idle");
    let mut wb = Writeback::started_at(0);
    let events = wb.tick(&sys, &config, 600);
    assert_eq!(events[0], Event::MarkedByAge(1800));
    assert!(
        matches!(&events[1], Event::Failed(m) if m.starts_with("writeback:")),
        "{events:?}"
    );
}

#[test]
fn a_new_setup_forgets_the_marks() {
    let (sim, sys, config) = with_writeback("reset", 0, 600, 0);
    let mut wb = Writeback::started_at(0);
    wb.tick(&sys, &config, 600);
    // The device was set up again at 700: pages marked before are gone.
    wb.reset(700);
    sim.clear_log();
    assert!(wb.tick(&sys, &config, 1299).is_empty());
    assert_eq!(wb.tick(&sys, &config, 1300), [Event::MarkedAll]);
    assert_eq!(sim.log(), ["write /sys/block/zram0/idle all"]);
}
