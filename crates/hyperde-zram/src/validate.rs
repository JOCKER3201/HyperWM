// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The checks of a configuration that need
// the machine (docs/BACKGROUND.md section 3.9): the RAM, the algorithms the
// kernel offers, and the writeback device, which zram overwrites.

//! Validation of a configuration against the machine.

use super::config::{ConfigError, MAX_SIZE_PERCENT, MIN_SIZE_BYTES, Size, ZramConfig};
use super::kernel::{Zram, parse_swaps};
use super::system::Fs;

fn bad<T>(message: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(message.into()))
}

/// What the machine offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    /// The RAM in bytes.
    pub ram_total: u64,
    /// The algorithms the kernel offers (`None` while the zram module is not
    /// loaded: they cannot be known yet, and setup checks them).
    pub algorithms: Option<Vec<String>>,
    /// Whether the kernel has zram writeback (`CONFIG_ZRAM_WRITEBACK`;
    /// `None` while the module is not loaded).
    pub writeback_supported: Option<bool>,
}

impl Facts {
    /// Reads the facts from the machine.
    pub fn gather(fs: &dyn Fs) -> Result<Facts, ConfigError> {
        let zram = Zram::new(fs);
        let ram_total = zram
            .ram_total()
            .map_err(|e| ConfigError(format!("the RAM size is unknown: {e}")))?;
        let (algorithms, writeback_supported) = if zram.present() {
            let a = zram
                .algorithms()
                .map_err(|e| ConfigError(format!("the algorithms are unknown: {e}")))?;
            (Some(a.available), Some(zram.has("backing_dev")))
        } else {
            (None, None)
        };
        Ok(Facts {
            ram_total,
            algorithms,
            writeback_supported,
        })
    }
}

/// Checks `config` against the machine; the ranges of
/// [`ZramConfig::check`] come first.
pub fn validate(fs: &dyn Fs, config: &ZramConfig, facts: &Facts) -> Result<(), ConfigError> {
    config.check()?;
    let size = config.size_bytes(facts.ram_total);
    let largest = (u128::from(facts.ram_total) * u128::from(MAX_SIZE_PERCENT) / 100) as u64;
    if size < MIN_SIZE_BYTES {
        return bad(format!(
            "the size {size} bytes is below the minimum of {MIN_SIZE_BYTES}"
        ));
    }
    if size > largest {
        let shown = match config.size {
            Size::Percent(p) => format!("{p}% of the RAM"),
            Size::Bytes(b) => format!("{b} bytes"),
        };
        return bad(format!(
            "the size ({shown}) exceeds {MAX_SIZE_PERCENT}% of the RAM ({largest} bytes)"
        ));
    }
    if let Some(offered) = &facts.algorithms
        && !offered.contains(&config.algorithm)
    {
        return bad(format!(
            "the kernel does not offer the algorithm `{}` (it offers: {})",
            config.algorithm,
            offered.join(", ")
        ));
    }
    if !config.writeback_device.is_empty() {
        if facts.writeback_supported == Some(false) {
            return bad("the kernel has no zram writeback (CONFIG_ZRAM_WRITEBACK)");
        }
        check_backing_device(fs, &config.writeback_device)?;
    }
    Ok(())
}

/// Checks that `path` is a block device nobody uses, which zram may
/// overwrite entirely, and returns its canonical path. The kernel refuses a
/// device another holder has opened exclusively; the checks here add what it
/// does not look at: a mounted or swapped device (also through another
/// name), a device with holders or partitions, a read-only or zram device.
pub fn check_backing_device(fs: &dyn Fs, path: &str) -> Result<String, ConfigError> {
    let canonical = fs.canonicalize(path).map_err(|e| {
        ConfigError(format!(
            "the writeback device `{}` cannot be used: {e}",
            shown(path)
        ))
    })?;
    let name = canonical.rsplit('/').next().unwrap_or_default().to_owned();
    let fail = |why: &str| -> Result<String, ConfigError> {
        bad(format!("the writeback device `{}` {why}", shown(path)))
    };
    if !canonical.starts_with("/dev/") {
        return fail("is not below /dev");
    }
    match fs.is_block_device(&canonical) {
        Ok(true) => {}
        Ok(false) => return fail("is not a block device"),
        Err(e) => return fail(&format!("cannot be inspected: {e}")),
    }
    if name.starts_with("zram") {
        return fail("is a zram device");
    }
    let (major, minor) = fs
        .device_number(&canonical)
        .map_err(|e| ConfigError(format!("the writeback device cannot be inspected: {e}")))?;
    let id = format!("{major}:{minor}");

    let mounts = fs
        .read_to_string("/proc/self/mountinfo")
        .unwrap_or_default();
    if mounts
        .lines()
        .any(|l| l.split_whitespace().nth(2) == Some(id.as_str()))
    {
        return fail("is mounted");
    }
    let swaps = fs.read_to_string("/proc/swaps").unwrap_or_default();
    for entry in parse_swaps(&swaps) {
        if fs.device_number(&entry.filename).ok() == Some((major, minor)) {
            return fail("is in use as swap");
        }
    }
    let sys = format!("/sys/dev/block/{id}");
    if let Ok(holders) = fs.read_dir(&format!("{sys}/holders"))
        && !holders.is_empty()
    {
        return fail("is held by another device (a volume or encryption layer)");
    }
    if let Ok(entries) = fs.read_dir(&sys) {
        let has_partitions = entries.iter().any(|e| {
            e != "holders" && e != "partition" && fs.exists(&format!("{sys}/{e}/partition"))
        });
        if has_partitions {
            return fail("has partitions; give one of them instead");
        }
    }
    if fs
        .read_to_string(&format!("{sys}/ro"))
        .is_ok_and(|v| v.trim() == "1")
    {
        return fail("is read-only");
    }
    Ok(canonical)
}

/// The path as a message may quote it.
fn shown(path: &str) -> String {
    path.chars().filter(|c| !c.is_control()).take(80).collect()
}
