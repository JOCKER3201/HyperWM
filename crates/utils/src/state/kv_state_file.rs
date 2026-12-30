// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Keys, property names and values are `String`: a file whose strings are not
// valid UTF-8 is rejected like any other malformed file. The backend moves raw
// bytes (`Vec<u8>`).
// `KvStateEntry::get` returns an owned `Option<String>` (a view into a `Mut`
// cannot outlive its borrow), so values never change under a reader.
// Entries are `Sp<KvStateEntry>` and each entry keeps a `Wp<KvStateFile>` to its
// file; an entry whose file is gone or which the file no longer holds (removed,
// pruned) rejects `set` with `false`. `get` returns a clone of the entry's `Sp`;
// pointer identity is `Sp == Sp`.
// `iter()` is a snapshot iterator of `(String, Sp<KvStateEntry>)` (const-ness
// does not exist behind `Sp`). Order is unspecified.
// Timestamps are `TimePoint`, i64 milliseconds since the Unix epoch. Errors are
// `std::io::Error`. The sync callback follows Rust conventions
// (`io::Result<()>`). The file is created with `KvStateFile::create(path)` (an
// `Up`, because entries point back at their file). `set` writes the candidate
// snapshot first and updates the entry in place after, so a failed write leaves
// the entry untouched.

use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::rc::Rc;

use super::kv_state_file_backend::make_kv_state_file_backend;
use crate::memory::{Castable, Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};

/// A point in wall-clock time in milliseconds since the Unix epoch.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct TimePoint(i64);

impl TimePoint {
    pub const MAX: TimePoint = TimePoint(i64::MAX);
    pub const MIN: TimePoint = TimePoint(i64::MIN);

    pub const fn from_millis(milliseconds: i64) -> Self {
        TimePoint(milliseconds)
    }

    /// `time_since_epoch().count()`.
    pub const fn millis(self) -> i64 {
        self.0
    }

    /// The time point `milliseconds` later (wraps on overflow).
    pub const fn plus_millis(self, milliseconds: i64) -> Self {
        TimePoint(self.0.wrapping_add(milliseconds))
    }
}

const MAGIC: &[u8; 8] = b"HYPERKV\0";
const VERSION: u64 = 1;

struct Reader<'a> {
    input: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { input }
    }

    fn u64(&mut self) -> Option<u64> {
        if self.input.len() < size_of::<u64>() {
            return None;
        }

        let mut value: u64 = 0;
        for i in 0..size_of::<u64>() {
            value |= u64::from(self.input[i]) << (i * 8);
        }
        self.input = &self.input[size_of::<u64>()..];
        Some(value)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let length = self.u64()?;
        if length > self.input.len() as u64 {
            return None;
        }

        let (value, rest) = self.input.split_at(length as usize);
        self.input = rest;
        Some(value)
    }

    fn remaining(&self) -> usize {
        self.input.len()
    }
}

fn append_u64(output: &mut Vec<u8>, value: u64) {
    for shift in (0..64).step_by(8) {
        output.push(((value >> shift) & 0xFF) as u8);
    }
}

fn append_string(output: &mut Vec<u8>, value: &str) {
    append_u64(output, value.len() as u64);
    output.extend_from_slice(value.as_bytes());
}

type EntryMap = HashMap<String, Sp<KvStateEntry>>;

pub type KvStateClock = Rc<dyn Fn() -> TimePoint>;
/// Replaces `fsync` for tests. Retried while it reports `ErrorKind::Interrupted`.
pub type KvStateFileSync = Rc<dyn Fn(RawFd) -> io::Result<()>>;

pub trait IKvStateFileBackend: Castable {
    /// `None` means the file does not exist, not a read error.
    fn read(&self) -> io::Result<Option<Vec<u8>>>;
    /// Success confirms atomic replacement and file/parent-directory synchronization.
    /// Failure before replacement preserves the old contents. Failure afterwards is an uncertain commit, not a rollback.
    fn write(&self, contents: &[u8]) -> io::Result<()>;
}

/// Entries are owned by their file and become invalid on removal, pruning, or file destruction.
pub struct KvStateEntry {
    vals: Mut<HashMap<String, String>>,
    file: Wp<KvStateFile>,
    modified: Mut<TimePoint>,
}

impl KvStateEntry {
    fn new(file: Wp<KvStateFile>, values: HashMap<String, String>, modified: TimePoint) -> Self {
        Self {
            vals: Mut::new(values),
            file,
            modified: Mut::new(modified),
        }
    }

    pub fn get(&self, what: &str) -> Option<String> {
        self.vals.borrow().get(what).cloned()
    }

    pub fn set(&self, what: &str, to: &str) -> bool {
        match self.file.try_pin() {
            Some(file) => file.impl_.set(self, what, to),
            None => false,
        }
    }

    pub fn last_modified(&self) -> TimePoint {
        self.modified.get()
    }
}

impl Object for KvStateEntry {}

struct Impl {
    // Snapshots share unchanged entries, keeping their identity stable across commits.
    entries: Mut<EntryMap>,
    backend: Up<dyn IKvStateFileBackend>,
    clock: KvStateClock,
    latest: Mut<Option<TimePoint>>,
    healthy: Mut<bool>,
}

impl Impl {
    fn new(backend: Up<dyn IKvStateFileBackend>, clock: KvStateClock) -> Self {
        Self {
            entries: Mut::new(HashMap::new()),
            backend,
            clock,
            latest: Mut::new(None),
            healthy: Mut::new(true),
        }
    }

    fn load(&self, file: &Wp<KvStateFile>) -> bool {
        let Ok(contents) = self.backend.pin().read() else {
            return false;
        };
        let Some(bytes) = contents else {
            return true;
        };

        if !bytes.starts_with(MAGIC) {
            return false;
        }

        let mut reader = Reader::new(&bytes[MAGIC.len()..]);
        let version = reader.u64();
        let count = reader.u64();
        // Every entry needs at least a key length, timestamp, and property count.
        let (Some(version), Some(count)) = (version, count) else {
            return false;
        };
        if version != VERSION || count > (reader.remaining() / 24) as u64 {
            return false;
        }

        let mut loaded = EntryMap::new();
        for _ in 0..count {
            let key = reader.string();
            let modified = reader.u64();
            let fields = reader.u64();
            let (Some(key), Some(modified), Some(fields)) = (key, modified, fields) else {
                return false;
            };
            if fields > (reader.remaining() / 16) as u64 {
                return false;
            }

            let mut values = HashMap::new();
            for _ in 0..fields {
                let name = reader.string();
                let value = reader.string();
                let (Some(name), Some(value)) = (name, value) else {
                    return false;
                };
                let (Ok(name), Ok(value)) = (std::str::from_utf8(name), std::str::from_utf8(value))
                else {
                    return false;
                };
                if values.insert(name.to_string(), value.to_string()).is_some() {
                    return false;
                }
            }

            let Ok(key) = std::str::from_utf8(key) else {
                return false;
            };
            let timestamp = TimePoint(modified as i64);
            let entry = make_shared(KvStateEntry::new(file.clone(), values, timestamp));
            if loaded.insert(key.to_string(), entry).is_some() {
                return false;
            }
        }

        if reader.remaining() != 0 {
            return false;
        }

        for entry in loaded.values() {
            let modified = entry.last_modified();
            if self.latest.get().is_none_or(|latest| modified > latest) {
                self.latest.set(Some(modified));
            }
        }
        self.entries.set(loaded);
        true
    }

    fn next_modified(&self) -> Option<TimePoint> {
        let mut now = (self.clock)();
        if let Some(latest) = self.latest.get()
            && now <= latest
        {
            if latest == TimePoint::MAX {
                self.healthy.set(false);
                return None;
            }
            now = latest.plus_millis(1);
        }
        Some(now)
    }

    fn save(&self, candidate: &EntryMap) -> bool {
        let mut bytes = MAGIC.to_vec();
        append_u64(&mut bytes, VERSION);
        append_u64(&mut bytes, candidate.len() as u64);
        for (key, entry) in candidate {
            append_string(&mut bytes, key);
            append_u64(&mut bytes, entry.modified.get().millis() as u64);
            let vals = entry.vals.borrow();
            append_u64(&mut bytes, vals.len() as u64);
            for (name, value) in vals.iter() {
                append_string(&mut bytes, name);
                append_string(&mut bytes, value);
            }
        }

        let healthy = self.backend.pin().write(&bytes).is_ok();
        self.healthy.set(healthy);
        healthy
    }

    fn set(&self, entry: &KvStateEntry, what: &str, to: &str) -> bool {
        if !self.healthy.get() {
            return false;
        }

        let name = what.to_string();
        let current = entry.vals.borrow().get(&name).cloned();
        if current.as_deref() == Some(to) {
            return true;
        }

        let Some(modified) = self.next_modified() else {
            return false;
        };

        let mut values = entry.vals.get();
        values.insert(name.clone(), to.to_string());
        let replacement = make_shared(KvStateEntry::new(entry.file.clone(), values, modified));
        let mut candidate = self.entries.get();
        // An entry the file no longer holds cannot be updated.
        let Some(owner) = candidate.values_mut().find(|held| held.points_to(entry)) else {
            return false;
        };
        *owner = replacement;

        if !self.save(&candidate) {
            return false;
        }

        entry.vals.borrow_mut().insert(name, to.to_string());
        entry.modified.set(modified);
        self.latest.set(Some(modified));
        true
    }
}

/// KV State File
/// This is a persistent, on-disk file that can be accessed.
/// Creating it will populate it with data if it already exists
/// A missing file is an empty store. A failed load leaves an empty, bad store.
/// Mutations save immediately, syncing the file before atomic replacement and its parent directory afterwards.
/// A failed save preserves the previous in-memory state and marks the store bad, but does not guarantee on-disk rollback.
/// If replacement succeeds but directory synchronization fails, the new state is visible but its durability is uncertain.
/// Bad stores reject further mutations. Only one writer per file is supported; access is not thread-safe.
pub struct KvStateFile {
    impl_: Impl,
    self_: Wp<KvStateFile>,
}

impl KvStateFile {
    /// `explicit CKVStateFile(std::filesystem::path where)`.
    pub fn create(where_: impl Into<PathBuf>) -> Up<KvStateFile> {
        let backend = make_kv_state_file_backend(where_.into(), None);
        let clock: KvStateClock = Rc::new(|| {
            let milliseconds =
                match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                    Ok(since) => since.as_millis() as i64,
                    Err(before) => -(before.duration().as_millis() as i64),
                };
            TimePoint(milliseconds)
        });
        Self::from_impl(Impl::new(backend, clock))
    }

    fn from_impl(impl_: Impl) -> Up<KvStateFile> {
        make_unique_cyclic(|this| {
            let file = KvStateFile {
                impl_,
                self_: this.clone(),
            };
            let healthy = file.impl_.load(&file.self_);
            file.impl_.healthy.set(healthy);
            file
        })
    }

    pub fn good(&self) -> bool {
        self.impl_.healthy.get()
    }

    pub fn size(&self) -> usize {
        self.impl_.entries.borrow().len()
    }

    pub fn get(&self, key: &str) -> Option<Sp<KvStateEntry>> {
        self.impl_.entries.borrow().get(key).cloned()
    }

    pub fn insert(&self, key: &str, data: HashMap<String, String>) -> bool {
        if !self.good() || self.impl_.entries.borrow().contains_key(key) {
            return false;
        }

        let Some(modified) = self.impl_.next_modified() else {
            return false;
        };

        let mut candidate = self.impl_.entries.get();
        candidate.insert(
            key.to_string(),
            make_shared(KvStateEntry::new(self.self_.clone(), data, modified)),
        );
        if !self.impl_.save(&candidate) {
            return false;
        }

        self.impl_.entries.set(candidate);
        self.impl_.latest.set(Some(modified));
        true
    }

    pub fn remove(&self, key: &str) -> bool {
        if !self.good() || !self.impl_.entries.borrow().contains_key(key) {
            return false;
        }

        let mut candidate = self.impl_.entries.get();
        candidate.remove(key);
        if !self.impl_.save(&candidate) {
            return false;
        }

        self.impl_.entries.set(candidate);
        true
    }

    /// Order is unspecified. A snapshot: structural changes do not affect an iterator in flight.
    pub fn iter(&self) -> std::vec::IntoIter<(String, Sp<KvStateEntry>)> {
        let entries: Vec<(String, Sp<KvStateEntry>)> = self
            .impl_
            .entries
            .borrow()
            .iter()
            .map(|(key, entry)| (key.clone(), entry.clone()))
            .collect();
        entries.into_iter()
    }

    /// Returns the number removed, or zero on failure (check good()). Saves once, without touching survivors.
    pub fn prune_old(&self, until_max: usize) -> usize {
        if !self.good() || self.size() <= until_max {
            return 0;
        }

        let mut ordered: Vec<(TimePoint, String)> = self
            .impl_
            .entries
            .borrow()
            .iter()
            .map(|(key, entry)| (entry.last_modified(), key.clone()))
            .collect();
        ordered.sort();

        let removed = self.size() - until_max;
        let mut candidate = self.impl_.entries.get();
        for (_, key) in ordered.iter().take(removed) {
            candidate.remove(key);
        }
        if !self.impl_.save(&candidate) {
            return 0;
        }

        self.impl_.entries.set(candidate);
        removed
    }
}

impl Object for KvStateFile {}

/// `SKVStateFileAccess`: test access to the file with a custom backend and clock.
pub struct KvStateFileAccess;

impl KvStateFileAccess {
    pub fn create(backend: Up<dyn IKvStateFileBackend>, clock: KvStateClock) -> Up<KvStateFile> {
        KvStateFile::from_impl(Impl::new(backend, clock))
    }
}
