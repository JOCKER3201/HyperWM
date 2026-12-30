// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The zram service's configuration
// (docs/BACKGROUND.md section 3.9): its file in /etc, the D-Bus dictionary of
// org.hyperde.Memory1 and the checks every value passes.

//! The configuration.
//!
//! The file is `key = value` lines (blank lines and lines starting with `#`
//! are ignored); the keys are the ones of the D-Bus dictionary
//! (`hyperde_dbus::memory`). Numbers are plain decimal integers, the unit is
//! in the key's name or documented there. A key may appear once. An unknown
//! key, a malformed line or a value out of range is an error, never ignored.

use std::collections::HashMap;
use std::fmt;

use zbus::zvariant::{OwnedValue, Value};

use super::PAGE_SIZE;

/// The smallest uncompressed size of the device.
pub const MIN_SIZE_BYTES: u64 = 64 << 20;
/// The largest size in percent of the RAM (compressed memory takes less
/// than the uncompressed size, but not less than half of it for
/// incompressible data).
pub const MAX_SIZE_PERCENT: u32 = 200;
/// The highest swap priority the kernel takes.
pub const MAX_PRIORITY: i32 = 32767;
/// The highest `vm.swappiness` (kernel 5.8 and later).
pub const MAX_SWAPPINESS: u32 = 200;
/// The highest `vm.page-cluster`.
pub const MAX_PAGE_CLUSTER: u32 = 31;
/// The shortest and the longest time between two writeback rounds.
pub const WRITEBACK_INTERVAL_RANGE: (u32, u32) = (60, 86_400);
/// The longest idle time (a year).
pub const MAX_IDLE_SECONDS: u32 = 365 * 86_400;
/// The longest name of a compression algorithm.
pub const MAX_ALGORITHM_LEN: usize = 32;

/// Every key, in the order the file lists them.
pub const KEYS: &[&str] = &[
    "size_percent",
    "size_bytes",
    "algorithm",
    "priority",
    "writeback_device",
    "writeback_limit",
    "writeback_idle_seconds",
    "writeback_interval_seconds",
    "mem_limit_bytes",
    "swappiness",
    "page_cluster",
];

/// A configuration that is not valid, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

fn bad<T>(message: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(message.into()))
}

/// How big the device is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Percent of the RAM.
    Percent(u32),
    /// Bytes.
    Bytes(u64),
}

/// The configuration of the zram device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZramConfig {
    /// The uncompressed size.
    pub size: Size,
    /// The compression algorithm.
    pub algorithm: String,
    /// The swap priority.
    pub priority: i32,
    /// The block device for writeback, empty for none.
    pub writeback_device: String,
    /// Bytes written back per day, 0 for no limit.
    pub writeback_limit: u64,
    /// Seconds a page must be unused before writeback; 0 marks pages idle in
    /// one round and writes back those still idle in the next.
    pub writeback_idle_seconds: u32,
    /// Seconds between writeback rounds.
    pub writeback_interval_seconds: u32,
    /// Caps the compressed memory in bytes, 0 for no cap.
    pub mem_limit_bytes: u64,
    /// `vm.swappiness`.
    pub swappiness: u32,
    /// `vm.page-cluster`.
    pub page_cluster: u32,
}

impl Default for ZramConfig {
    /// The defaults docs/BACKGROUND.md section 3.9 proposes: half of the RAM,
    /// zstd, `vm.swappiness` 180 and `vm.page-cluster` 0, no writeback.
    fn default() -> ZramConfig {
        ZramConfig {
            size: Size::Percent(50),
            algorithm: "zstd".into(),
            priority: 100,
            writeback_device: String::new(),
            writeback_limit: 0,
            writeback_idle_seconds: 3600,
            writeback_interval_seconds: 3600,
            mem_limit_bytes: 0,
            swappiness: 180,
            page_cluster: 0,
        }
    }
}

/// What a request or a file changes: every field the request carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigPatch {
    /// A new size.
    pub size: Option<Size>,
    /// A new algorithm.
    pub algorithm: Option<String>,
    /// A new priority.
    pub priority: Option<i32>,
    /// A new writeback device.
    pub writeback_device: Option<String>,
    /// A new writeback limit.
    pub writeback_limit: Option<u64>,
    /// A new idle time.
    pub writeback_idle_seconds: Option<u32>,
    /// A new writeback interval.
    pub writeback_interval_seconds: Option<u32>,
    /// A new cap on the compressed memory.
    pub mem_limit_bytes: Option<u64>,
    /// A new `vm.swappiness`.
    pub swappiness: Option<u32>,
    /// A new `vm.page-cluster`.
    pub page_cluster: Option<u32>,
}

impl ConfigPatch {
    /// Whether the patch carries nothing.
    pub fn is_empty(&self) -> bool {
        *self == ConfigPatch::default()
    }

    /// `base` with the patch's fields replaced. The result is not checked.
    pub fn apply(&self, base: &ZramConfig) -> ZramConfig {
        let mut c = base.clone();
        if let Some(v) = self.size {
            c.size = v;
        }
        if let Some(v) = &self.algorithm {
            c.algorithm = v.clone();
        }
        if let Some(v) = self.priority {
            c.priority = v;
        }
        if let Some(v) = &self.writeback_device {
            c.writeback_device = v.clone();
        }
        if let Some(v) = self.writeback_limit {
            c.writeback_limit = v;
        }
        if let Some(v) = self.writeback_idle_seconds {
            c.writeback_idle_seconds = v;
        }
        if let Some(v) = self.writeback_interval_seconds {
            c.writeback_interval_seconds = v;
        }
        if let Some(v) = self.mem_limit_bytes {
            c.mem_limit_bytes = v;
        }
        if let Some(v) = self.swappiness {
            c.swappiness = v;
        }
        if let Some(v) = self.page_cluster {
            c.page_cluster = v;
        }
        c
    }

    /// The patch of a D-Bus dictionary. The type of every value is exact;
    /// an unknown key, a wrong type, or `size_percent` together with
    /// `size_bytes` is an error. Ranges are checked by [`ZramConfig::check`]
    /// on the merged configuration.
    pub fn from_dict(dict: &HashMap<String, OwnedValue>) -> Result<ConfigPatch, ConfigError> {
        let mut patch = ConfigPatch::default();
        // Sorted, so that the first error is the same for the same request.
        let mut keys: Vec<&String> = dict.keys().collect();
        keys.sort();
        let mut size_keys = 0;
        for key in keys {
            let value: &Value<'_> = &dict[key];
            match (key.as_str(), value) {
                ("size_percent", Value::U32(v)) => {
                    patch.size = Some(Size::Percent(*v));
                    size_keys += 1;
                }
                ("size_bytes", Value::U64(v)) => {
                    patch.size = Some(Size::Bytes(*v));
                    size_keys += 1;
                }
                ("algorithm", Value::Str(v)) => patch.algorithm = Some(v.as_str().to_owned()),
                ("priority", Value::I32(v)) => patch.priority = Some(*v),
                ("writeback_device", Value::Str(v)) => {
                    patch.writeback_device = Some(v.as_str().to_owned());
                }
                ("writeback_limit", Value::U64(v)) => patch.writeback_limit = Some(*v),
                ("writeback_idle_seconds", Value::U32(v)) => {
                    patch.writeback_idle_seconds = Some(*v);
                }
                ("writeback_interval_seconds", Value::U32(v)) => {
                    patch.writeback_interval_seconds = Some(*v);
                }
                ("mem_limit_bytes", Value::U64(v)) => patch.mem_limit_bytes = Some(*v),
                ("swappiness", Value::U32(v)) => patch.swappiness = Some(*v),
                ("page_cluster", Value::U32(v)) => patch.page_cluster = Some(*v),
                (name, _) if KEYS.contains(&name) => {
                    return bad(format!(
                        "`{name}` has the wrong type `{}`; expected `{}`",
                        value.value_signature(),
                        expected_type(name)
                    ));
                }
                (name, _) => {
                    let shown: String = name.chars().take(40).collect();
                    return bad(format!("unknown key `{shown}`"));
                }
            }
        }
        if size_keys > 1 {
            return bad("`size_percent` and `size_bytes` exclude each other");
        }
        Ok(patch)
    }
}

/// The D-Bus type a key has.
pub fn expected_type(key: &str) -> &'static str {
    match key {
        "size_percent"
        | "writeback_idle_seconds"
        | "writeback_interval_seconds"
        | "swappiness"
        | "page_cluster" => "u",
        "size_bytes" | "writeback_limit" | "mem_limit_bytes" => "t",
        "algorithm" | "writeback_device" => "s",
        "priority" => "i",
        _ => "",
    }
}

impl ZramConfig {
    /// Checks every value against its range (what can be checked without
    /// looking at the machine; `validate` adds the RAM, the kernel's
    /// algorithms and the writeback device).
    pub fn check(&self) -> Result<(), ConfigError> {
        match self.size {
            Size::Percent(p) if !(1..=MAX_SIZE_PERCENT).contains(&p) => {
                return bad(format!(
                    "size_percent {p} is out of range (1 to {MAX_SIZE_PERCENT})"
                ));
            }
            Size::Bytes(b) if b < MIN_SIZE_BYTES => {
                return bad(format!(
                    "size_bytes {b} is below the minimum of {MIN_SIZE_BYTES}"
                ));
            }
            _ => {}
        }
        if !valid_algorithm_name(&self.algorithm) {
            return bad(format!(
                "algorithm `{}` is not a valid name (1 to {MAX_ALGORITHM_LEN} characters of letters, digits, `-`, `_` and `.`)",
                shorten(&self.algorithm)
            ));
        }
        if !(0..=MAX_PRIORITY).contains(&self.priority) {
            return bad(format!(
                "priority {} is out of range (0 to {MAX_PRIORITY})",
                self.priority
            ));
        }
        if !self.writeback_device.is_empty() && !valid_device_path(&self.writeback_device) {
            return bad(format!(
                "writeback_device `{}` is not a path below /dev",
                shorten(&self.writeback_device)
            ));
        }
        if !self.writeback_limit.is_multiple_of(PAGE_SIZE) {
            return bad(format!(
                "writeback_limit {} is not a multiple of {PAGE_SIZE}",
                self.writeback_limit
            ));
        }
        if self.writeback_limit > u64::MAX / 2 {
            return bad("writeback_limit is too large");
        }
        if self.writeback_idle_seconds > MAX_IDLE_SECONDS {
            return bad(format!(
                "writeback_idle_seconds {} is out of range (0 to {MAX_IDLE_SECONDS})",
                self.writeback_idle_seconds
            ));
        }
        let (lo, hi) = WRITEBACK_INTERVAL_RANGE;
        if !(lo..=hi).contains(&self.writeback_interval_seconds) {
            return bad(format!(
                "writeback_interval_seconds {} is out of range ({lo} to {hi})",
                self.writeback_interval_seconds
            ));
        }
        if self.mem_limit_bytes != 0
            && (self.mem_limit_bytes < (1 << 20) || self.mem_limit_bytes > u64::MAX / 2)
        {
            return bad(format!(
                "mem_limit_bytes {} is out of range (0, or 1 MiB and more)",
                self.mem_limit_bytes
            ));
        }
        if self.swappiness > MAX_SWAPPINESS {
            return bad(format!(
                "swappiness {} is out of range (0 to {MAX_SWAPPINESS})",
                self.swappiness
            ));
        }
        if self.page_cluster > MAX_PAGE_CLUSTER {
            return bad(format!(
                "page_cluster {} is out of range (0 to {MAX_PAGE_CLUSTER})",
                self.page_cluster
            ));
        }
        Ok(())
    }

    /// The size in bytes for a machine with `ram_bytes` of RAM, a multiple
    /// of the page size.
    pub fn size_bytes(&self, ram_bytes: u64) -> u64 {
        let bytes = match self.size {
            Size::Percent(p) => (u128::from(ram_bytes) * u128::from(p) / 100) as u64,
            Size::Bytes(b) => b,
        };
        bytes - bytes % PAGE_SIZE
    }

    /// Parses the file's text.
    pub fn parse(text: &str) -> Result<ZramConfig, ConfigError> {
        let mut patch = ConfigPatch::default();
        let mut seen: Vec<&str> = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return bad(format!("line {number}: expected `key = value`"));
            };
            let (key, value) = (key.trim(), value.trim());
            if !KEYS.contains(&key) {
                return bad(format!("line {number}: unknown key `{}`", shorten(key)));
            }
            if seen.contains(&key) {
                return bad(format!("line {number}: `{key}` appears twice"));
            }
            seen.push(key);
            let number_of = |what: &str| -> Result<u64, ConfigError> {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return bad(format!("line {number}: {what} needs a decimal number"));
                }
                value
                    .parse::<u64>()
                    .map_err(|_| ConfigError(format!("line {number}: {what} is too large")))
            };
            let small = |what: &str| -> Result<u32, ConfigError> {
                u32::try_from(number_of(what)?)
                    .map_err(|_| ConfigError(format!("line {number}: {what} is too large")))
            };
            match key {
                "size_percent" => patch.size = Some(Size::Percent(small(key)?)),
                "size_bytes" => patch.size = Some(Size::Bytes(number_of(key)?)),
                "algorithm" => patch.algorithm = Some(value.to_owned()),
                "priority" => {
                    patch.priority =
                        Some(i32::try_from(number_of(key)?).map_err(|_| {
                            ConfigError(format!("line {number}: {key} is too large"))
                        })?);
                }
                "writeback_device" => patch.writeback_device = Some(value.to_owned()),
                "writeback_limit" => patch.writeback_limit = Some(number_of(key)?),
                "writeback_idle_seconds" => patch.writeback_idle_seconds = Some(small(key)?),
                "writeback_interval_seconds" => {
                    patch.writeback_interval_seconds = Some(small(key)?);
                }
                "mem_limit_bytes" => patch.mem_limit_bytes = Some(number_of(key)?),
                "swappiness" => patch.swappiness = Some(small(key)?),
                "page_cluster" => patch.page_cluster = Some(small(key)?),
                _ => unreachable!("every key of KEYS is handled"),
            }
        }
        if seen.contains(&"size_percent") && seen.contains(&"size_bytes") {
            return bad("`size_percent` and `size_bytes` exclude each other");
        }
        let config = patch.apply(&ZramConfig::default());
        config.check()?;
        Ok(config)
    }

    /// The file's text for this configuration.
    pub fn to_text(&self) -> String {
        let size = match self.size {
            Size::Percent(p) => format!("size_percent = {p}"),
            Size::Bytes(b) => format!("size_bytes = {b}"),
        };
        format!(
            "# HyperDE zram configuration (the settings' Memory page writes this file).\n\
             # key = value, one per line; see the generic default in the package.\n\
             \n\
             {size}\n\
             algorithm = {}\n\
             priority = {}\n\
             writeback_device = {}\n\
             writeback_limit = {}\n\
             writeback_idle_seconds = {}\n\
             writeback_interval_seconds = {}\n\
             mem_limit_bytes = {}\n\
             swappiness = {}\n\
             page_cluster = {}\n",
            self.algorithm,
            self.priority,
            self.writeback_device,
            self.writeback_limit,
            self.writeback_idle_seconds,
            self.writeback_interval_seconds,
            self.mem_limit_bytes,
            self.swappiness,
            self.page_cluster,
        )
    }

    /// The D-Bus dictionary (`size_percent` or `size_bytes`, whichever is
    /// configured).
    pub fn to_dict(&self) -> HashMap<String, OwnedValue> {
        let mut d: HashMap<String, OwnedValue> = HashMap::new();
        match self.size {
            Size::Percent(p) => d.insert("size_percent".into(), OwnedValue::from(p)),
            Size::Bytes(b) => d.insert("size_bytes".into(), OwnedValue::from(b)),
        };
        d.insert(
            "algorithm".into(),
            OwnedValue::try_from(Value::from(self.algorithm.as_str())).expect("a string"),
        );
        d.insert("priority".into(), OwnedValue::from(self.priority));
        d.insert(
            "writeback_device".into(),
            OwnedValue::try_from(Value::from(self.writeback_device.as_str())).expect("a string"),
        );
        d.insert(
            "writeback_limit".into(),
            OwnedValue::from(self.writeback_limit),
        );
        d.insert(
            "writeback_idle_seconds".into(),
            OwnedValue::from(self.writeback_idle_seconds),
        );
        d.insert(
            "writeback_interval_seconds".into(),
            OwnedValue::from(self.writeback_interval_seconds),
        );
        d.insert(
            "mem_limit_bytes".into(),
            OwnedValue::from(self.mem_limit_bytes),
        );
        d.insert("swappiness".into(), OwnedValue::from(self.swappiness));
        d.insert("page_cluster".into(), OwnedValue::from(self.page_cluster));
        d
    }
}

/// The start of a text a message quotes.
fn shorten(text: &str) -> String {
    let mut shown: String = text.chars().filter(|c| !c.is_control()).take(60).collect();
    if shown.len() < text.len() {
        shown.push_str("...");
    }
    shown
}

/// Whether `name` can be an algorithm's name: letters, digits, `-`, `_`
/// and `.`, 1 to [`MAX_ALGORITHM_LEN`] characters, not starting with `-`.
pub fn valid_algorithm_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_ALGORITHM_LEN
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Whether `path` is an absolute path below `/dev` without control
/// characters, spaces, empty components, `.` or `..`.
pub fn valid_device_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/dev/") else {
        return false;
    };
    path.len() <= 4096
        && !rest.is_empty()
        && rest
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
        && path.chars().all(|c| c.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_documented_ones() {
        let c = ZramConfig::default();
        assert_eq!(c.size, Size::Percent(50));
        assert_eq!(c.algorithm, "zstd");
        assert_eq!(c.swappiness, 180);
        assert_eq!(c.page_cluster, 0);
        assert_eq!(c.priority, 100);
        assert!(c.writeback_device.is_empty());
        c.check().unwrap();
    }

    #[test]
    fn text_round_trips() {
        let c = ZramConfig {
            size: Size::Bytes(1 << 30),
            algorithm: "lz4".into(),
            priority: 5,
            writeback_device: "/dev/disk/by-partlabel/spare".into(),
            writeback_limit: 4096 * 1000,
            writeback_idle_seconds: 0,
            writeback_interval_seconds: 120,
            mem_limit_bytes: 1 << 29,
            swappiness: 100,
            page_cluster: 1,
        };
        assert_eq!(ZramConfig::parse(&c.to_text()), Ok(c));
        let d = ZramConfig::default();
        assert_eq!(ZramConfig::parse(&d.to_text()), Ok(d));
    }

    #[test]
    fn empty_file_is_the_default() {
        assert_eq!(ZramConfig::parse(""), Ok(ZramConfig::default()));
        assert_eq!(
            ZramConfig::parse("# only a comment\n\n  \n"),
            Ok(ZramConfig::default())
        );
    }

    #[test]
    fn file_errors_name_the_line() {
        let err = |t: &str| ZramConfig::parse(t).unwrap_err().0;
        assert!(err("nonsense").contains("line 1"));
        assert!(err("\n\nfoo = 1").contains("line 3"));
        assert!(err("foo = 1").contains("unknown key `foo`"));
        assert!(err("swappiness = 1\nswappiness = 2").contains("line 2"));
        assert!(err("swappiness = -1").contains("decimal"));
        assert!(err("swappiness = 1.5").contains("decimal"));
        assert!(err("swappiness = ").contains("decimal"));
        assert!(err("swappiness = 201").contains("out of range"));
        assert!(err("page_cluster = 32").contains("out of range"));
        assert!(err("size_percent = 0").contains("out of range"));
        assert!(err("size_percent = 201").contains("out of range"));
        assert!(err("size_bytes = 100").contains("minimum"));
        assert!(err("size_percent = 10\nsize_bytes = 1073741824").contains("exclude"));
        assert!(err("priority = 40000").contains("out of range"));
        assert!(err("priority = 99999999999").contains("too large"));
        assert!(err("algorithm = ").contains("not a valid name"));
        assert!(err("algorithm = zstd lz4").contains("not a valid name"));
        assert!(err("algorithm = -zstd").contains("not a valid name"));
        assert!(err("writeback_device = /etc/passwd").contains("below /dev"));
        assert!(err("writeback_limit = 1000").contains("multiple of 4096"));
        assert!(err("writeback_interval_seconds = 5").contains("out of range"));
        assert!(err("writeback_idle_seconds = 99999999").contains("out of range"));
        assert!(err("mem_limit_bytes = 100").contains("out of range"));
    }

    #[test]
    fn size_resolves_to_whole_pages() {
        let c = ZramConfig::default();
        assert_eq!(c.size_bytes(16 << 30), 8 << 30);
        assert_eq!(c.size_bytes(4097 * 100), (4097 * 100 / 2) / 4096 * 4096);
        let b = ZramConfig {
            size: Size::Bytes((1 << 30) + 17),
            ..ZramConfig::default()
        };
        assert_eq!(b.size_bytes(1 << 40), 1 << 30);
    }

    #[test]
    fn names_and_paths() {
        assert!(valid_algorithm_name("lzo-rle"));
        assert!(valid_algorithm_name("842"));
        assert!(!valid_algorithm_name(""));
        assert!(!valid_algorithm_name("a b"));
        assert!(!valid_algorithm_name("a\nb"));
        assert!(!valid_algorithm_name(&"a".repeat(33)));
        assert!(valid_device_path("/dev/sda5"));
        assert!(valid_device_path("/dev/disk/by-partlabel/swap-2"));
        assert!(!valid_device_path("/dev/"));
        assert!(!valid_device_path("/dev/../etc/passwd"));
        assert!(!valid_device_path("/dev//sda"));
        assert!(!valid_device_path("/dev/sda 5"));
        assert!(!valid_device_path("/dev/sda\n"));
        assert!(!valid_device_path("/dev/\u{e9}"));
        assert!(!valid_device_path("sda5"));
        assert!(!valid_device_path("/devices/sda5"));
    }
}
