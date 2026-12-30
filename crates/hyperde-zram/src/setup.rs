// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Setting zram up, resizing it and taking
// it down (docs/BACKGROUND.md section 3.9). The order is the kernel's
// (Documentation/admin-guide/blockdev/zram.rst): the module, comp_algorithm,
// backing_dev, disksize (these are refused once the device is set up), then
// mkswap and swapon with a priority.

//! Setting zram up, resizing it, taking it down.

use std::fmt;

use super::config::ZramConfig;
use super::kernel::Zram;
use super::log;
use super::system::System;
use super::validate::{self, Facts};
use super::{DEVICE_NODE, PAGE_SIZE};

/// Where `vm.swappiness` and `vm.page-cluster` are set.
pub const SWAPPINESS_PATH: &str = "/proc/sys/vm/swappiness";
/// See [`SWAPPINESS_PATH`].
pub const PAGE_CLUSTER_PATH: &str = "/proc/sys/vm/page-cluster";
/// The control file that adds a zram device when the module has none.
pub const HOT_ADD_PATH: &str = "/sys/class/zram-control/hot_add";

/// Why zram could not be set up.
#[derive(Debug, PartialEq, Eq)]
pub enum SetupError {
    /// The kernel has no zram, or the module cannot be loaded.
    NoZram(String),
    /// The configuration does not fit the machine.
    Invalid(String),
    /// A step failed.
    Step {
        /// What was being done.
        step: &'static str,
        /// What went wrong.
        message: String,
    },
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupError::NoZram(m) => write!(f, "zram is not available: {m}"),
            SetupError::Invalid(m) => write!(f, "the configuration cannot be applied: {m}"),
            SetupError::Step { step, message } => write!(f, "{step}: {message}"),
        }
    }
}

impl std::error::Error for SetupError {}

fn step_error(step: &'static str, message: impl fmt::Display) -> SetupError {
    SetupError::Step {
        step,
        message: message.to_string(),
    }
}

/// What a setup did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupReport {
    /// What was done, in order (for the log).
    pub steps: Vec<String>,
    /// What did not work but did not stop zram (for the log).
    pub warnings: Vec<String>,
    /// The device was already set up as configured.
    pub already_active: bool,
}

/// The outcome of bringing the running device to a configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Converged {
    /// The device runs as configured.
    Applied(SetupReport),
    /// The device was left as it is, because it could not be swapped off;
    /// the configuration applies at the next boot.
    Deferred(String),
}

/// Makes sure `/sys/block/zram0` exists: loads the module, or adds the
/// device when the module has none.
pub fn ensure_device(sys: &System) -> Result<(), SetupError> {
    let zram = Zram::new(&*sys.fs);
    if zram.present() {
        return Ok(());
    }
    // A kernel with zram built in has the device already; `modprobe` of a
    // built-in module succeeds without doing anything.
    sys.run_checked("modprobe", &["zram"])
        .map_err(SetupError::NoZram)?;
    if !zram.present() && sys.fs.exists(HOT_ADD_PATH) {
        let id = sys
            .fs
            .read_to_string(HOT_ADD_PATH)
            .map_err(|e| SetupError::NoZram(format!("adding a device: {e}")))?;
        log::info(&format!("added zram device {}", id.trim()));
    }
    if zram.present() {
        Ok(())
    } else {
        Err(SetupError::NoZram(
            "the module is loaded but /sys/block/zram0 does not exist".into(),
        ))
    }
}

/// The writeback device the configuration asks for, when the kernel and the
/// machine allow it: its canonical path. `Err` carries the reason it is not
/// used, as a warning.
pub fn effective_writeback(sys: &System, config: &ZramConfig) -> Result<Option<String>, String> {
    if config.writeback_device.is_empty() {
        return Ok(None);
    }
    let zram = Zram::new(&*sys.fs);
    if !zram.has("backing_dev") {
        return Err("the kernel has no zram writeback (CONFIG_ZRAM_WRITEBACK)".into());
    }
    validate::check_backing_device(&*sys.fs, &config.writeback_device)
        .map(Some)
        .map_err(|e| e.0)
}

fn write_attr(
    zram: &Zram<'_>,
    step: &'static str,
    name: &str,
    value: &str,
) -> Result<(), SetupError> {
    zram.write(name, value)
        .map_err(|e| step_error(step, format!("writing `{value}` to {name}: {e}")))
}

/// Sets the idle device up as `config` says: comp_algorithm, backing_dev,
/// disksize, mem_limit, mkswap, swapon, then the live settings. The device
/// must not be swapping. A failing step resets the device again.
pub fn setup(sys: &System, config: &ZramConfig) -> Result<SetupReport, SetupError> {
    let mut report = SetupReport::default();
    ensure_device(sys)?;
    let zram = Zram::new(&*sys.fs);
    if zram.swapping() {
        return Err(step_error(
            "setup",
            "the device is in use as swap; it must be swapped off first",
        ));
    }
    let facts = Facts::gather(&*sys.fs).map_err(|e| SetupError::Invalid(e.0))?;

    // A writeback device that cannot be used does not stop zram itself.
    let mut effective = config.clone();
    let mut backing = match effective_writeback(sys, config) {
        Ok(device) => device,
        Err(reason) => {
            let warning = format!("writeback is off: {reason}");
            log::warn(&warning);
            report.warnings.push(warning);
            effective.writeback_device.clear();
            None
        }
    };
    validate::validate(&*sys.fs, &effective, &facts).map_err(|e| SetupError::Invalid(e.0))?;
    let size = effective.size_bytes(facts.ram_total);

    let state = zram.state();
    let result = (|| {
        if state.initialized {
            write_attr(&zram, "reset", "reset", "1")?;
            report.steps.push("reset the device".into());
        }
        write_attr(&zram, "algorithm", "comp_algorithm", &config.algorithm)?;
        report
            .steps
            .push(format!("comp_algorithm {}", config.algorithm));
        if let Some(device) = backing.clone() {
            // The kernel may still refuse the device (another holder has
            // it): zram then runs without writeback.
            match zram.write("backing_dev", &device) {
                Ok(()) => report.steps.push(format!("backing_dev {device}")),
                Err(e) => {
                    let warning = format!("writeback is off: the kernel refused {device}: {e}");
                    log::warn(&warning);
                    report.warnings.push(warning);
                    backing = None;
                    effective.writeback_device.clear();
                }
            }
        }
        write_attr(&zram, "size", "disksize", &size.to_string())?;
        report.steps.push(format!("disksize {size}"));
        if config.mem_limit_bytes != 0 {
            write_attr(
                &zram,
                "memory limit",
                "mem_limit",
                &config.mem_limit_bytes.to_string(),
            )?;
            report
                .steps
                .push(format!("mem_limit {}", config.mem_limit_bytes));
        }
        sys.run_checked("mkswap", &[DEVICE_NODE])
            .map_err(|m| step_error("mkswap", m))?;
        report.steps.push(format!("mkswap {DEVICE_NODE}"));
        let priority = config.priority.to_string();
        sys.run_checked("swapon", &["-p", &priority, DEVICE_NODE])
            .map_err(|m| step_error("swapon", m))?;
        report
            .steps
            .push(format!("swapon -p {priority} {DEVICE_NODE}"));
        Ok::<(), SetupError>(())
    })();
    if let Err(e) = result {
        // Leave a blank device behind, not a half configured one.
        if let Err(reset) = zram.write("reset", "1") {
            log::warn(&format!(
                "could not reset the device after a failure: {reset}"
            ));
        }
        return Err(e);
    }
    // mem_limit was written before mkswap.
    let warnings = apply_settings(sys, &effective, backing.is_some(), false);
    report.warnings.extend(warnings);
    Ok(report)
}

/// The settings that need no reset: the writeback budget, `mem_limit` (when
/// the device is set up) and the two sysctls. Returns what could not be
/// written, as warnings.
pub fn apply_live(sys: &System, config: &ZramConfig, writeback_active: bool) -> Vec<String> {
    apply_settings(sys, config, writeback_active, true)
}

fn apply_settings(
    sys: &System,
    config: &ZramConfig,
    writeback_active: bool,
    mem_limit: bool,
) -> Vec<String> {
    let zram = Zram::new(&*sys.fs);
    let mut warnings = Vec::new();
    let mut note = |what: &str, result: std::io::Result<()>| {
        if let Err(e) = result {
            let warning = format!("{what}: {e}");
            log::warn(&warning);
            warnings.push(warning);
        }
    };
    if zram.state().initialized {
        if mem_limit {
            note(
                "mem_limit",
                zram.write("mem_limit", &config.mem_limit_bytes.to_string()),
            );
        }
        if writeback_active {
            note("writeback_limit", set_writeback_budget(&zram, config));
        }
    }
    note(
        "vm.swappiness",
        sys.fs
            .write(SWAPPINESS_PATH, &config.swappiness.to_string()),
    );
    note(
        "vm.page-cluster",
        sys.fs
            .write(PAGE_CLUSTER_PATH, &config.page_cluster.to_string()),
    );
    warnings
}

/// Gives the device its writeback budget: the limit (in 4096-byte blocks)
/// and its switch.
pub fn set_writeback_budget(zram: &Zram<'_>, config: &ZramConfig) -> std::io::Result<()> {
    if config.writeback_limit == 0 {
        return zram.write("writeback_limit_enable", "0");
    }
    zram.write(
        "writeback_limit",
        &(config.writeback_limit / PAGE_SIZE).to_string(),
    )?;
    zram.write("writeback_limit_enable", "1")
}

/// Whether the running device is what `config` asks for (so that only the
/// live settings need writing).
pub fn running_matches(sys: &System, config: &ZramConfig) -> bool {
    let zram = Zram::new(&*sys.fs);
    let state = zram.state();
    let Some(swap) = &state.swap else {
        return false;
    };
    let Ok(ram) = zram.ram_total() else {
        return false;
    };
    let wanted_backing = effective_writeback(sys, config).unwrap_or(None);
    swap.priority == config.priority
        && state.disksize == config.size_bytes(ram)
        && state.algorithm.as_deref() == Some(config.algorithm.as_str())
        && state.backing_dev == wanted_backing
}

/// Whether the machine has the free memory to take the compressed pages
/// back: swapoff moves every swapped page into RAM, and when it runs out the
/// kernel's OOM killer acts before swapoff fails.
pub fn swapoff_headroom(sys: &System) -> Result<(), String> {
    let zram = Zram::new(&*sys.fs);
    let mm = zram.mm_stat().map_err(|e| format!("mm_stat: {e}"))?;
    let total = zram.ram_total().map_err(|e| format!("RAM size: {e}"))?;
    let available = zram
        .ram_available()
        .map_err(|e| format!("free memory: {e}"))?;
    let reserve = (256u64 << 20).max(total / 20);
    let needed = mm
        .orig_data_size
        .saturating_sub(mm.compr_data_size)
        .saturating_add(reserve);
    if available < needed {
        return Err(format!(
            "swapping zram off needs about {} MiB of free memory and {} MiB are available",
            needed >> 20,
            available >> 20
        ));
    }
    Ok(())
}

/// Swaps the device off.
pub fn swapoff(sys: &System) -> Result<(), String> {
    sys.run_checked("swapoff", &[DEVICE_NODE]).map(|_| ())
}

/// Brings the device to `new`: only the live settings when it already runs
/// as configured; otherwise swapoff, reset and setup again. `previous` is
/// the configuration the device ran with, set up again when the new one
/// fails. When swapoff is not possible nothing changes and the result is
/// [`Converged::Deferred`].
pub fn converge(
    sys: &System,
    previous: Option<&ZramConfig>,
    new: &ZramConfig,
) -> Result<Converged, SetupError> {
    ensure_device(sys)?;
    if running_matches(sys, new) {
        let backing = effective_writeback(sys, new).unwrap_or(None).is_some();
        let warnings = apply_live(sys, new, backing);
        return Ok(Converged::Applied(SetupReport {
            steps: vec!["already set up as configured".into()],
            warnings,
            already_active: true,
        }));
    }
    let zram = Zram::new(&*sys.fs);
    let was_swapping = zram.swapping();
    if was_swapping {
        if let Err(reason) = swapoff_headroom(sys) {
            return Ok(Converged::Deferred(reason));
        }
        if let Err(reason) = swapoff(sys) {
            return Ok(Converged::Deferred(reason));
        }
    }
    match setup(sys, new) {
        Ok(report) => Ok(Converged::Applied(report)),
        Err(error) => {
            if was_swapping && let Some(old) = previous {
                match setup(sys, old) {
                    Ok(_) => log::warn("the previous configuration is set up again"),
                    Err(e) => log::error(&format!(
                        "could not set the previous configuration up again: {e}"
                    )),
                }
            }
            Err(error)
        }
    }
}

/// Swaps the device off and resets it.
pub fn teardown(sys: &System) -> Result<(), SetupError> {
    let zram = Zram::new(&*sys.fs);
    if !zram.present() {
        return Ok(());
    }
    if zram.swapping() {
        swapoff(sys).map_err(|m| step_error("swapoff", m))?;
    }
    if zram.state().initialized {
        write_attr(&zram, "reset", "reset", "1")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_read_well() {
        assert_eq!(
            SetupError::NoZram("x".into()).to_string(),
            "zram is not available: x"
        );
        assert_eq!(step_error("mkswap", "failed").to_string(), "mkswap: failed");
    }
}
