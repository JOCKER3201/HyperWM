// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Zram writeback (docs/BACKGROUND.md section
// 3.9), as Android does it: idle pages are marked through `idle` and written
// to the backing device through `writeback`, and `writeback_limit` caps what
// is written, so an SSD is not worn out. Marking by age needs
// CONFIG_ZRAM_TRACK_ENTRY_ACTIME; without it pages are marked in one round
// and the ones still idle in the next are written.

//! Writeback of idle pages.

use std::io;

use super::config::ZramConfig;
use super::kernel::Zram;
use super::log;
use super::setup::set_writeback_budget;
use super::system::System;

/// How long a writeback budget lasts: the limit is a budget per day, set
/// again once a day.
pub const BUDGET_PERIOD_SECONDS: u64 = 86_400;

/// The scheduler's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Writeback {
    last_round: Option<u64>,
    last_refill: Option<u64>,
    /// Pages were marked idle in the previous round (two-round marking).
    marked: bool,
    /// Whether the kernel marks pages by age (`None`: not known yet).
    age_marking: Option<bool>,
}

/// What a round did, for the log and the tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The budget was set again.
    BudgetRefilled,
    /// Pages idle for this long were marked.
    MarkedByAge(u32),
    /// All pages were marked idle, for the next round.
    MarkedAll,
    /// Idle pages were written to the backing device.
    WrittenBack,
    /// The kernel cannot mark by age; the two-round marking is used.
    AgeMarkingUnsupported,
    /// A step failed.
    Failed(String),
}

impl Writeback {
    /// A scheduler that starts now: the budget was just set by the setup.
    pub fn started_at(now: u64) -> Writeback {
        Writeback {
            last_round: Some(now),
            last_refill: Some(now),
            marked: false,
            age_marking: None,
        }
    }

    /// Forgets the marks: the device was set up again.
    pub fn reset(&mut self, now: u64) {
        *self = Writeback {
            age_marking: self.age_marking,
            ..Writeback::started_at(now)
        };
    }

    /// Runs what is due at `now` (seconds of a monotonic clock). Does
    /// nothing unless zram swaps with a writeback device.
    pub fn tick(&mut self, sys: &System, config: &ZramConfig, now: u64) -> Vec<Event> {
        let mut events = Vec::new();
        if config.writeback_device.is_empty() {
            return events;
        }
        let zram = Zram::new(&*sys.fs);
        let state = zram.state();
        if state.swap.is_none() || state.backing_dev.is_none() {
            return events;
        }

        let refill_due = self
            .last_refill
            .is_none_or(|t| now.saturating_sub(t) >= BUDGET_PERIOD_SECONDS);
        if refill_due && config.writeback_limit != 0 {
            match set_writeback_budget(&zram, config) {
                Ok(()) => events.push(Event::BudgetRefilled),
                Err(e) => events.push(Event::Failed(format!("writeback_limit: {e}"))),
            }
        }
        if refill_due {
            self.last_refill = Some(now);
        }

        let interval = u64::from(config.writeback_interval_seconds);
        if self
            .last_round
            .is_some_and(|t| now.saturating_sub(t) < interval)
        {
            return events;
        }
        self.last_round = Some(now);
        self.round(&zram, config, &mut events);
        for event in &events {
            if let Event::Failed(message) = event {
                log::warn(&format!("writeback: {message}"));
            }
        }
        events
    }

    fn round(&mut self, zram: &Zram<'_>, config: &ZramConfig, events: &mut Vec<Event>) {
        let idle = config.writeback_idle_seconds;
        let mut by_age = false;
        if idle > 0 && self.age_marking != Some(false) {
            match zram.write("idle", &idle.to_string()) {
                Ok(()) => {
                    self.age_marking = Some(true);
                    by_age = true;
                    events.push(Event::MarkedByAge(idle));
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                    self.age_marking = Some(false);
                    events.push(Event::AgeMarkingUnsupported);
                }
                Err(e) => {
                    events.push(Event::Failed(format!("idle: {e}")));
                    return;
                }
            }
        }
        if by_age {
            write_back(zram, events);
            return;
        }
        // Two rounds: what was marked in the previous round and was not used
        // since is written now, then everything is marked again.
        if self.marked {
            write_back(zram, events);
        }
        match zram.write("idle", "all") {
            Ok(()) => {
                self.marked = true;
                events.push(Event::MarkedAll);
            }
            Err(e) => events.push(Event::Failed(format!("idle: {e}"))),
        }
    }
}

fn write_back(zram: &Zram<'_>, events: &mut Vec<Event>) {
    match zram.write("writeback", "idle") {
        Ok(()) => events.push(Event::WrittenBack),
        Err(e) => events.push(Event::Failed(format!("writeback: {e}"))),
    }
}
