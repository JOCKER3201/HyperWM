// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The kernel's zram interface as the
// service uses it (Linux's Documentation/admin-guide/blockdev/zram.rst): the
// attributes of /sys/block/zram0, /proc/swaps and /proc/meminfo, parsed and
// written through system::Fs.

//! The kernel's zram interface.

use std::io;

use zbus::zvariant::{OwnedValue, Value};

use super::system::Fs;
use super::{DEVICE_NODE, SYSFS_DIR};

/// The path of an attribute of the device.
pub fn attr_path(name: &str) -> String {
    format!("{SYSFS_DIR}/{name}")
}

/// The compression algorithms the kernel offers and the one in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Algorithms {
    /// Every choice, in the kernel's order.
    pub available: Vec<String>,
    /// The one in use (the kernel's default before `disksize` is set).
    pub current: Option<String>,
}

/// Parses `comp_algorithm` (`lzo lzo-rle [lz4] zstd`: the current one in
/// brackets).
pub fn parse_algorithms(text: &str) -> Algorithms {
    let mut out = Algorithms::default();
    for word in text.split_whitespace() {
        if let Some(inner) = word.strip_prefix('[').and_then(|w| w.strip_suffix(']')) {
            out.current = Some(inner.to_owned());
            out.available.push(inner.to_owned());
        } else {
            out.available.push(word.to_owned());
        }
    }
    out
}

/// The fields of `mm_stat`, in the kernel's order. A field the kernel does
/// not report is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MmStat {
    /// Uncompressed size of the data stored.
    pub orig_data_size: u64,
    /// Compressed size of the data stored.
    pub compr_data_size: u64,
    /// Memory the device uses in total.
    pub mem_used_total: u64,
    /// The cap on that memory (0: none).
    pub mem_limit: u64,
    /// The most memory it has used.
    pub mem_used_max: u64,
    /// Pages filled with one value.
    pub same_pages: u64,
    /// Pages compaction freed.
    pub pages_compacted: u64,
    /// Pages that did not compress.
    pub huge_pages: Option<u64>,
    /// The same since the last reset of the counter.
    pub huge_pages_since: Option<u64>,
}

/// The names of the fields, in the order of `mm_stat`.
pub const MM_STAT_FIELDS: [&str; 9] = [
    "orig_data_size",
    "compr_data_size",
    "mem_used_total",
    "mem_limit",
    "mem_used_max",
    "same_pages",
    "pages_compacted",
    "huge_pages",
    "huge_pages_since",
];

/// Parses `mm_stat`: seven to nine numbers (older kernels report fewer).
pub fn parse_mm_stat(text: &str) -> Option<MmStat> {
    let numbers: Option<Vec<u64>> = text.split_whitespace().map(|w| w.parse().ok()).collect();
    let n = numbers?;
    if n.len() < 7 || n.len() > MM_STAT_FIELDS.len() {
        return None;
    }
    Some(MmStat {
        orig_data_size: n[0],
        compr_data_size: n[1],
        mem_used_total: n[2],
        mem_limit: n[3],
        mem_used_max: n[4],
        same_pages: n[5],
        pages_compacted: n[6],
        huge_pages: n.get(7).copied(),
        huge_pages_since: n.get(8).copied(),
    })
}

/// Parses `bd_stat` (`bd_count bd_reads bd_writes`, in 4096-byte blocks).
pub fn parse_bd_stat(text: &str) -> Option<[u64; 3]> {
    let n: Option<Vec<u64>> = text.split_whitespace().map(|w| w.parse().ok()).collect();
    let n = n?;
    <[u64; 3]>::try_from(n).ok()
}

/// One line of `/proc/swaps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwapEntry {
    /// The device or file.
    pub filename: String,
    /// Its size in KiB.
    pub size_kib: u64,
    /// What is used of it, in KiB.
    pub used_kib: u64,
    /// Its priority.
    pub priority: i32,
}

/// Parses `/proc/swaps` (a header, then `filename type size used priority`).
pub fn parse_swaps(text: &str) -> Vec<SwapEntry> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            // The kernel escapes spaces in names as `\040`; the fields after
            // the name are numbers, so split from the right.
            let mut fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 5 {
                return None;
            }
            let priority = fields.pop()?.parse().ok()?;
            let used_kib = fields.pop()?.parse().ok()?;
            let size_kib = fields.pop()?.parse().ok()?;
            let _kind = fields.pop()?;
            Some(SwapEntry {
                filename: fields.join(" "),
                size_kib,
                used_kib,
                priority,
            })
        })
        .collect()
}

/// A number of `/proc/meminfo`, in bytes (the file counts kB).
pub fn parse_meminfo(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (name, rest) = line.split_once(':')?;
        if name != key {
            return None;
        }
        let mut words = rest.split_whitespace();
        let value: u64 = words.next()?.parse().ok()?;
        match words.next() {
            Some("kB") => value.checked_mul(1024),
            None => Some(value),
            Some(_) => None,
        }
    })
}

/// What the kernel shows about the device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceState {
    /// `/sys/block/zram0` exists.
    pub present: bool,
    /// `disksize` is not 0.
    pub initialized: bool,
    /// The configured size in bytes.
    pub disksize: u64,
    /// The algorithm in use.
    pub algorithm: Option<String>,
    /// The device `backing_dev` names, if any.
    pub backing_dev: Option<String>,
    /// Its line in `/proc/swaps`.
    pub swap: Option<SwapEntry>,
}

/// Access to the device's attributes.
pub struct Zram<'a> {
    fs: &'a dyn Fs,
}

impl<'a> Zram<'a> {
    /// The device through `fs`.
    pub fn new(fs: &'a dyn Fs) -> Zram<'a> {
        Zram { fs }
    }

    /// Whether the device exists.
    pub fn present(&self) -> bool {
        self.fs.exists(SYSFS_DIR)
    }

    /// An attribute's text without the trailing whitespace.
    pub fn read(&self, name: &str) -> io::Result<String> {
        Ok(self.fs.read_to_string(&attr_path(name))?.trim().to_owned())
    }

    /// Whether an attribute exists (a kernel without
    /// `CONFIG_ZRAM_WRITEBACK` has no `backing_dev`).
    pub fn has(&self, name: &str) -> bool {
        self.fs.exists(&attr_path(name))
    }

    /// Sets an attribute.
    pub fn write(&self, name: &str, value: &str) -> io::Result<()> {
        self.fs.write(&attr_path(name), value)
    }

    /// The algorithms.
    pub fn algorithms(&self) -> io::Result<Algorithms> {
        Ok(parse_algorithms(&self.read("comp_algorithm")?))
    }

    /// `mm_stat`.
    pub fn mm_stat(&self) -> io::Result<MmStat> {
        parse_mm_stat(&self.read("mm_stat")?)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable mm_stat"))
    }

    /// `bd_stat`, when the kernel has writeback.
    pub fn bd_stat(&self) -> Option<[u64; 3]> {
        parse_bd_stat(&self.read("bd_stat").ok()?)
    }

    /// The device's line in `/proc/swaps`.
    pub fn swap_entry(&self) -> Option<SwapEntry> {
        let text = self.fs.read_to_string("/proc/swaps").ok()?;
        parse_swaps(&text)
            .into_iter()
            .find(|e| e.filename == DEVICE_NODE)
    }

    /// The RAM in bytes (`MemTotal`).
    pub fn ram_total(&self) -> io::Result<u64> {
        meminfo(self.fs, "MemTotal")
    }

    /// The memory available without swapping (`MemAvailable`).
    pub fn ram_available(&self) -> io::Result<u64> {
        meminfo(self.fs, "MemAvailable")
    }

    /// Everything the kernel shows about the device.
    pub fn state(&self) -> DeviceState {
        if !self.present() {
            return DeviceState {
                present: false,
                initialized: false,
                disksize: 0,
                algorithm: None,
                backing_dev: None,
                swap: None,
            };
        }
        let disksize = self
            .read("disksize")
            .ok()
            .and_then(|t| t.parse::<u64>().ok())
            .unwrap_or(0);
        let backing_dev = self
            .read("backing_dev")
            .ok()
            .filter(|b| !b.is_empty() && b != "none");
        DeviceState {
            present: true,
            initialized: disksize != 0,
            disksize,
            algorithm: self.algorithms().ok().and_then(|a| a.current),
            backing_dev,
            swap: self.swap_entry(),
        }
    }

    /// Whether zram is set up and swapping.
    pub fn swapping(&self) -> bool {
        self.swap_entry().is_some()
    }
}

fn meminfo(fs: &dyn Fs, key: &str) -> io::Result<u64> {
    let text = fs.read_to_string("/proc/meminfo")?;
    parse_meminfo(&text, key).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no {key} in /proc/meminfo"),
        )
    })
}

/// The statistics dictionary of `org.hyperde.Memory1` (`hyperde_dbus::memory`).
pub fn stats_dict(zram: &Zram<'_>) -> io::Result<std::collections::HashMap<String, OwnedValue>> {
    let mut d = std::collections::HashMap::new();
    let mut put = |key: &str, value: OwnedValue| {
        d.insert(key.to_owned(), value);
    };
    if let Ok(ram) = zram.ram_total() {
        put("ram_total", OwnedValue::from(ram));
    }
    put(
        "writeback_supported",
        OwnedValue::from(zram.has("backing_dev")),
    );
    if !zram.present() {
        put("algorithms", string_array(&[]));
        put("algorithm", string_value(""));
        put("disksize", OwnedValue::from(0u64));
        return Ok(d);
    }
    let algorithms = zram.algorithms().unwrap_or_default();
    put("algorithms", string_array(&algorithms.available));
    put(
        "algorithm",
        string_value(&algorithms.current.clone().unwrap_or_default()),
    );
    let state = zram.state();
    put("disksize", OwnedValue::from(state.disksize));
    let mm = zram.mm_stat()?;
    let fields = [
        mm.orig_data_size,
        mm.compr_data_size,
        mm.mem_used_total,
        mm.mem_limit,
        mm.mem_used_max,
        mm.same_pages,
        mm.pages_compacted,
    ];
    for (name, value) in MM_STAT_FIELDS.iter().zip(fields) {
        put(name, OwnedValue::from(value));
    }
    if let Some(v) = mm.huge_pages {
        put("huge_pages", OwnedValue::from(v));
    }
    if let Some(v) = mm.huge_pages_since {
        put("huge_pages_since", OwnedValue::from(v));
    }
    if state.backing_dev.is_some()
        && let Some([count, reads, writes]) = zram.bd_stat()
    {
        put("bd_count", OwnedValue::from(count));
        put("bd_reads", OwnedValue::from(reads));
        put("bd_writes", OwnedValue::from(writes));
    }
    Ok(d)
}

pub(super) fn string_value(s: &str) -> OwnedValue {
    OwnedValue::try_from(Value::from(s)).expect("a string")
}

pub(super) fn string_array(items: &[String]) -> OwnedValue {
    OwnedValue::try_from(Value::new(items.to_vec())).expect("an array of strings")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn algorithms_mark_the_current_one() {
        let a = parse_algorithms("lzo lzo-rle [lz4] zstd\n");
        assert_eq!(a.available, ["lzo", "lzo-rle", "lz4", "zstd"]);
        assert_eq!(a.current.as_deref(), Some("lz4"));
        let b = parse_algorithms("");
        assert!(b.available.is_empty() && b.current.is_none());
    }

    #[test]
    fn mm_stat_with_nine_and_with_seven_fields() {
        // orig compr used limit max same compacted huge huge_since
        let nine = parse_mm_stat("4096 1024 8192 0 16384 3 2 1 5\n").unwrap();
        assert_eq!(nine.orig_data_size, 4096);
        assert_eq!(nine.compr_data_size, 1024);
        assert_eq!(nine.mem_used_total, 8192);
        assert_eq!(nine.mem_limit, 0);
        assert_eq!(nine.mem_used_max, 16384);
        assert_eq!(nine.same_pages, 3);
        assert_eq!(nine.pages_compacted, 2);
        assert_eq!(nine.huge_pages, Some(1));
        assert_eq!(nine.huge_pages_since, Some(5));
        let seven = parse_mm_stat("1 2 3 4 5 6 7").unwrap();
        assert_eq!(seven.huge_pages, None);
        assert_eq!(seven.huge_pages_since, None);
        assert_eq!(parse_mm_stat("1 2 3"), None);
        assert_eq!(parse_mm_stat("1 2 3 4 5 6 7 8 9 10"), None);
        assert_eq!(parse_mm_stat("1 2 3 4 5 6 x"), None);
    }

    #[test]
    fn bd_stat_has_three_numbers() {
        assert_eq!(parse_bd_stat("  10  20  30\n"), Some([10, 20, 30]));
        assert_eq!(parse_bd_stat("1 2"), None);
    }

    #[test]
    fn swaps_lists_the_priority_after_the_name() {
        let text = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n\
                    /dev/zram0                              partition\t8388604\t\t1024\t\t100\n\
                    /swapfile                               file\t\t2097148\t\t0\t\t-2\n";
        let e = parse_swaps(text);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].filename, "/dev/zram0");
        assert_eq!(e[0].size_kib, 8_388_604);
        assert_eq!(e[0].used_kib, 1024);
        assert_eq!(e[0].priority, 100);
        assert_eq!(e[1].priority, -2);
        assert!(parse_swaps("Filename Type Size Used Priority\n").is_empty());
        assert!(parse_swaps("").is_empty());
    }

    #[test]
    fn meminfo_counts_kilobytes() {
        let text = "MemTotal:       16384000 kB\nMemFree:  100 kB\nMemAvailable:    8192000 kB\nHugePages_Total:       0\n";
        assert_eq!(parse_meminfo(text, "MemTotal"), Some(16_384_000 * 1024));
        assert_eq!(parse_meminfo(text, "MemAvailable"), Some(8_192_000 * 1024));
        assert_eq!(parse_meminfo(text, "HugePages_Total"), Some(0));
        assert_eq!(parse_meminfo(text, "Nothing"), None);
    }
}
