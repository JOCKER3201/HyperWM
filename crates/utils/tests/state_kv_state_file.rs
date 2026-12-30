// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The `Fixture` struct is the shared setup; parameterized tests are one
// `#[test]` per parameter (`failed_save_*`) or a loop over the cases
// (`rejects_malformed_bytes_and_never_overwrites_them`).
// `iterator_yields_each_entry_once_with_stable_identity` checks the iterator.
// The metadata test cannot check string storage identity (`get` returns owned
// strings), so it checks the values and the entry identity across the field and
// entry mutations and a failed save. Entry pointer equality is `Sp == Sp`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::rc::Rc;

use hyperwm_utils::impl_castable;
use hyperwm_utils::memory::{Object, Sp, Up, make_unique};
use hyperwm_utils::state::{
    IKvStateFileBackend, KvStateEntry, KvStateFile, KvStateFileAccess, TimePoint,
};
use hyperwm_utils::upcast;

fn at(milliseconds: i64) -> TimePoint {
    TimePoint::from_millis(milliseconds)
}

#[derive(Default)]
struct BackendState {
    bytes: Option<Vec<u8>>,
    fail_read: bool,
    fail_write: bool,
    reads: usize,
    writes: usize,
}

struct MemoryBackend {
    state: Rc<RefCell<BackendState>>,
}

impl IKvStateFileBackend for MemoryBackend {
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let mut state = self.state.borrow_mut();
        state.reads += 1;
        if state.fail_read {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(state.bytes.clone())
    }

    fn write(&self, contents: &[u8]) -> io::Result<()> {
        let mut state = self.state.borrow_mut();
        state.writes += 1;
        if state.fail_write {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        state.bytes = Some(contents.to_vec());
        Ok(())
    }
}

impl Object for MemoryBackend {}
impl_castable!(MemoryBackend: dyn IKvStateFileBackend);

#[derive(Clone)]
struct FixtureEntry {
    key: String,
    modified: i64,
    properties: Vec<(String, String)>,
}

fn entry(key: &str, modified: i64, properties: &[(&str, &str)]) -> FixtureEntry {
    FixtureEntry {
        key: key.to_string(),
        modified,
        properties: properties
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

fn props(properties: &[(&str, &str)]) -> HashMap<String, String> {
    properties
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn props_of(entry: &FixtureEntry) -> HashMap<String, String> {
    entry.properties.iter().cloned().collect()
}

// Build the version-1 wire format independently: timestamps are signed int64 milliseconds.
// Vectors deliberately allow duplicate keys for malformed fixtures.
fn append_u64(bytes: &mut Vec<u8>, value: u64) {
    for shift in (0..64).step_by(8) {
        bytes.push(((value >> shift) & 0xFF) as u8);
    }
}

fn append_string(bytes: &mut Vec<u8>, value: &str) {
    append_u64(bytes, value.len() as u64);
    bytes.extend_from_slice(value.as_bytes());
}

fn fixture_bytes_version(entries: &[FixtureEntry], version: u64) -> Vec<u8> {
    let mut bytes = b"HYPERKV\0".to_vec();
    append_u64(&mut bytes, version);
    append_u64(&mut bytes, entries.len() as u64);
    for entry in entries {
        append_string(&mut bytes, &entry.key);
        append_u64(&mut bytes, entry.modified as u64);
        append_u64(&mut bytes, entry.properties.len() as u64);
        for (key, value) in &entry.properties {
            append_string(&mut bytes, key);
            append_string(&mut bytes, value);
        }
    }
    bytes
}

fn fixture_bytes(entries: &[FixtureEntry]) -> Vec<u8> {
    fixture_bytes_version(entries, 1)
}

fn replace_u64(mut bytes: Vec<u8>, offset: usize, value: u64) -> Vec<u8> {
    let mut encoded = Vec::new();
    append_u64(&mut encoded, value);
    bytes[offset..offset + encoded.len()].copy_from_slice(&encoded);
    bytes
}

fn special_entries() -> Vec<FixtureEntry> {
    vec![
        entry("", 100, &[("", ""), ("empty-value", "")]),
        entry(
            "entry\0suffix",
            200,
            &[("property\0suffix", "value\0suffix"), ("\0", "\0\0")],
        ),
        entry("日本語-λ-🙂", 300, &[("clé-雪", "café-世界-🙂")]),
        entry(
            "\"entry\"\nnext\r\t\\",
            400,
            &[("\"property\"\n", "\"value\"\n\r\t\\")],
        ),
        entry("no-properties", 500, &[]),
    ]
}

fn expect_entries(file: &KvStateFile, entries: &[FixtureEntry]) {
    assert_eq!(file.size(), entries.len());
    for expected in entries {
        let found = file
            .get(&expected.key)
            .unwrap_or_else(|| panic!("missing entry {:?}", expected.key));
        assert_eq!(
            found.last_modified(),
            at(expected.modified),
            "{:?}",
            expected.key
        );
        for (key, value) in &expected.properties {
            assert_eq!(found.get(key).as_deref(), Some(value.as_str()), "{key:?}");
        }
    }
}

struct Fixture {
    backend: Rc<RefCell<BackendState>>,
    clock: Rc<Cell<TimePoint>>,
}

impl Fixture {
    fn new() -> Self {
        Fixture {
            backend: Rc::new(RefCell::new(BackendState::default())),
            clock: Rc::new(Cell::new(at(100))),
        }
    }

    fn open(&self) -> Up<KvStateFile> {
        let backend = make_unique(MemoryBackend {
            state: self.backend.clone(),
        });
        let clock = self.clock.clone();
        KvStateFileAccess::create(
            upcast!(backend, dyn IKvStateFileBackend),
            Rc::new(move || clock.get()),
        )
    }

    fn writes(&self) -> usize {
        self.backend.borrow().writes
    }

    fn reads(&self) -> usize {
        self.backend.borrow().reads
    }

    fn bytes(&self) -> Option<Vec<u8>> {
        self.backend.borrow().bytes.clone()
    }

    fn set_bytes(&self, bytes: Option<Vec<u8>>) {
        self.backend.borrow_mut().bytes = bytes;
    }

    fn set_fail_write(&self, fail: bool) {
        self.backend.borrow_mut().fail_write = fail;
    }

    fn advance_clock(&self, milliseconds: i64) {
        self.clock.set(self.clock.get().plus_millis(milliseconds));
    }

    fn expect_rejected_bytes(&self, bytes: &[u8]) {
        self.set_bytes(Some(bytes.to_vec()));
        let reads_before = self.reads();
        let writes_before = self.writes();
        let file = self.open();
        assert!(!file.good());
        assert_eq!(file.size(), 0);
        assert!(file.iter().next().is_none());
        assert!(file.get("first").is_none());
        assert!(file.get("second").is_none());
        assert_eq!(self.reads(), reads_before + 1);

        assert!(!file.insert(
            "replacement",
            props(&[("value", "must not overwrite corrupt bytes")])
        ));
        assert!(!file.remove("first"));
        assert_eq!(file.prune_old(0), 0);
        assert!(!file.good());
        assert_eq!(file.size(), 0);
        drop(file);
        assert_eq!(self.writes(), writes_before);
        assert_eq!(self.bytes(), Some(bytes.to_vec()));
    }
}

fn same(a: &Option<Sp<KvStateEntry>>, b: &Sp<KvStateEntry>) -> bool {
    a.as_ref() == Some(b)
}

#[test]
fn missing_store_is_healthy_and_empty_without_writing() {
    let fx = Fixture::new();
    let file = fx.open();
    assert!(file.good());
    assert_eq!(file.size(), 0);
    assert!(file.get("missing").is_none());
    assert!(file.iter().next().is_none());
    assert!(!file.remove("missing"));
    assert_eq!(file.prune_old(0), 0);
    assert_eq!(file.prune_old(100), 0);
    assert!(file.good());
    assert_eq!(fx.reads(), 1);
    assert_eq!(fx.writes(), 0);
    assert!(fx.bytes().is_none());
    drop(file);
    assert_eq!(fx.writes(), 0);
    assert!(fx.bytes().is_none());
}

#[test]
fn existing_encoded_empty_store_is_healthy_without_rewriting() {
    let fx = Fixture::new();
    fx.set_bytes(Some(fixture_bytes(&[])));
    let before = fx.bytes();
    let file = fx.open();
    assert!(file.good());
    assert_eq!(file.size(), 0);
    assert!(file.iter().next().is_none());
    drop(file);
    assert_eq!(fx.writes(), 0);
    assert_eq!(fx.bytes(), before);
}

#[test]
fn loads_independent_fixture_with_binary_and_text_keys_and_values() {
    let fx = Fixture::new();
    let entries = special_entries();
    fx.set_bytes(Some(fixture_bytes(&entries)));
    let before = fx.bytes();
    let file = fx.open();
    assert!(file.good());
    expect_entries(&file, &entries);
    assert!(file.get("").is_some());
    assert!(file.get("").unwrap().get("missing-property").is_none());
    assert!(file.get("entry").is_none());
    assert!(file.get("entry\0suffix").is_some());
    assert!(file.get("entry\0suffix").unwrap().get("property").is_none());
    drop(file);
    assert_eq!(fx.writes(), 0);
    assert_eq!(fx.bytes(), before);
}

#[test]
fn decodes_signed_millisecond_timestamps_without_changing_them_on_load() {
    let fx = Fixture::new();
    let entries = vec![
        entry("minimum", i64::MIN, &[]),
        entry("negative", -0x0102030405060708, &[]),
        entry("minus-one", -1, &[]),
        entry("epoch", 0, &[]),
        entry("positive", 0x0102030405060708, &[]),
        entry("maximum", i64::MAX, &[]),
    ];
    fx.set_bytes(Some(fixture_bytes(&entries)));
    let file = fx.open();
    assert!(file.good());
    expect_entries(&file, &entries);
    assert_eq!(fx.writes(), 0);
}

#[test]
fn inserts_round_trip_binary_and_text_bytes_before_writer_destruction() {
    let fx = Fixture::new();
    let file = fx.open();
    assert!(file.good());
    let mut inserted: Vec<FixtureEntry> = Vec::new();
    for entry in special_entries() {
        fx.clock.set(at(entry.modified));
        assert!(file.insert(&entry.key, props_of(&entry)), "{:?}", entry.key);
        inserted.push(entry);
        assert_eq!(fx.writes(), inserted.len());
        assert!(fx.bytes().is_some());
        expect_entries(&file, &inserted);

        let reopened = fx.open();
        assert!(reopened.good());
        expect_entries(&reopened, &inserted);
        assert_eq!(fx.writes(), inserted.len());
    }
    drop(file);
    assert_eq!(fx.writes(), inserted.len());
    let reopened = fx.open();
    assert!(reopened.good());
    expect_entries(&reopened, &inserted);
}

#[test]
fn single_entry_serialization_matches_independent_wire_fixture() {
    let fx = Fixture::new();
    let single = entry(
        "entry\0\n\"",
        0x0102030405060708,
        &[("property\0\"\n", "雪\0value\n")],
    );
    fx.clock.set(at(single.modified));
    let file = fx.open();
    assert!(file.good());
    assert!(file.insert(&single.key, props_of(&single)));
    assert_eq!(fx.writes(), 1);
    // One entry and one property make this comparison independent of map iteration order.
    assert_eq!(
        fx.bytes().expect("bytes"),
        fixture_bytes(std::slice::from_ref(&single))
    );
    expect_entries(&file, std::slice::from_ref(&single));
}

#[test]
fn set_and_remove_save_immediately_and_preserve_unrelated_entries() {
    let fx = Fixture::new();
    let mut entries = vec![
        entry("first", 100, &[("value", "old")]),
        entry("second", 200, &[("value", "untouched")]),
    ];
    fx.set_bytes(Some(fixture_bytes(&entries)));
    let file = fx.open();
    assert!(file.good());
    let first = file.get("first").expect("first");
    let second = file.get("second").expect("second");

    fx.clock.set(at(300));
    assert!(first.set("value", "new\0value\n\"雪"));
    assert!(same(&file.get("first"), &first));
    entries[0].properties[0].1 = "new\0value\n\"雪".to_string();
    entries[0].modified = 300;
    assert_eq!(fx.writes(), 1);
    expect_entries(&file, &entries);
    expect_entries(&fx.open(), &entries);

    fx.clock.set(at(400));
    assert!(first.set("", ""));
    entries[0].properties.push((String::new(), String::new()));
    entries[0].modified = 400;
    assert_eq!(fx.writes(), 2);
    assert!(same(&file.get("first"), &first));
    assert!(same(&file.get("second"), &second));
    expect_entries(&file, &entries);
    expect_entries(&fx.open(), &entries);

    fx.clock.set(at(500));
    assert!(file.remove("first"));
    entries.remove(0);
    assert_eq!(fx.writes(), 3);
    assert!(file.get("first").is_none());
    assert!(same(&file.get("second"), &second));
    expect_entries(&file, &entries);
    {
        let reopened = fx.open();
        assert!(reopened.good());
        assert!(reopened.get("first").is_none());
        expect_entries(&reopened, &entries);
    }

    assert!(file.remove("second"));
    assert_eq!(fx.writes(), 4);
    assert_eq!(file.size(), 0);
    assert_eq!(fx.bytes().expect("bytes"), fixture_bytes(&[]));
    let reopened = fx.open();
    assert!(reopened.good());
    assert_eq!(reopened.size(), 0);
}

#[test]
fn no_op_set_duplicate_insert_missing_remove_and_no_op_prune_do_not_save_or_retimestamp() {
    let fx = Fixture::new();
    let entries = vec![entry("entry", 100, &[("value", "same"), ("empty", "")])];
    fx.set_bytes(Some(fixture_bytes(&entries)));
    let before = fx.bytes();
    let file = fx.open();
    assert!(file.good());
    let held = file.get("entry").expect("entry");
    fx.clock.set(at(10000));
    fx.set_fail_write(true);

    assert!(held.set("value", "same"));
    assert!(held.set("empty", ""));
    assert!(!file.insert(
        "entry",
        props(&[("value", "replacement"), ("extra", "must not appear")])
    ));
    assert!(!file.remove("missing"));
    assert_eq!(file.prune_old(1), 0);
    assert_eq!(file.prune_old(100), 0);
    assert!(file.good());
    assert!(same(&file.get("entry"), &held));
    assert!(held.get("extra").is_none());
    expect_entries(&file, &entries);
    assert_eq!(fx.writes(), 0);
    assert_eq!(fx.bytes(), before);
    drop(file);
    assert_eq!(fx.writes(), 0);
    assert_eq!(fx.bytes(), before);
}

#[test]
fn metadata_values_survive_other_field_and_entry_mutations_and_failed_save() {
    let fx = Fixture::new();
    let heap = "L".repeat(256);
    let values = [("short", "tiny".to_string()), ("heap", heap)];
    let mut expected = entry(
        "anchor",
        100,
        &[
            ("short", "tiny"),
            ("heap", &values[1].1),
            ("editable", "old"),
        ],
    );
    fx.set_bytes(Some(fixture_bytes(&[
        expected.clone(),
        entry("old", 50, &[]),
    ])));
    let file = fx.open();
    assert!(file.good());
    let anchor = file.get("anchor").expect("anchor");
    for (key, value) in &values {
        assert_eq!(anchor.get(key).as_deref(), Some(value.as_str()));
    }
    let expect_retained = |file: &KvStateFile, anchor: &Sp<KvStateEntry>| {
        assert!(same(&file.get("anchor"), anchor));
        for (key, value) in &values {
            assert_eq!(anchor.get(key).as_deref(), Some(value.as_str()), "{key}");
        }
    };

    fx.clock.set(at(1000));
    assert!(anchor.set("editable", "changed"));
    expected.properties[2].1 = "changed".to_string();
    expect_retained(&file, &anchor);
    for i in 0..32 {
        fx.clock.set(at(1001 + i));
        let key = format!("added-{i}");
        assert!(anchor.set(&key, "new field"));
        expected.properties.push((key, "new field".to_string()));
        expect_retained(&file, &anchor);
    }
    expected.modified = anchor.last_modified().millis();
    assert!(file.insert("unrelated", props(&[("value", "temporary")])));
    expect_retained(&file, &anchor);
    assert!(file.remove("unrelated"));
    expect_retained(&file, &anchor);
    assert_eq!(file.prune_old(1), 1);
    expect_retained(&file, &anchor);
    expect_entries(&file, std::slice::from_ref(&expected));

    let before = fx.bytes();
    let writes_before = fx.writes();
    fx.set_fail_write(true);
    assert!(!anchor.set("heap", "unsaved"));
    assert!(!file.good());
    expect_retained(&file, &anchor);
    fx.set_fail_write(false);
    assert!(!anchor.set("editable", "retry"));
    assert_eq!(fx.writes(), writes_before + 1);
    assert_eq!(fx.bytes(), before);
    expect_entries(&file, std::slice::from_ref(&expected));

    let reopened = fx.open();
    assert!(reopened.good());
    expect_entries(&reopened, std::slice::from_ref(&expected));
}

#[test]
fn set_accepts_names_and_values_taken_from_existing_metadata() {
    let fx = Fixture::new();
    let payload = format!("{}::middle::{}", "a".repeat(80), "z".repeat(80));
    let self_name = "k".repeat(64);
    let mut expected = entry(
        "entry",
        100,
        &[
            ("name", "destination"),
            ("source", &payload),
            (&self_name, &self_name),
        ],
    );
    fx.set_bytes(Some(fixture_bytes(std::slice::from_ref(&expected))));
    let file = fx.open();
    assert!(file.good());
    let held = file.get("entry").expect("entry");

    fx.clock.set(at(200));
    {
        let name = held.get("name").expect("name");
        let value = held.get("source").expect("source");
        assert!(held.set(&name, &value));
    }
    assert!(same(&file.get("entry"), &held));
    expected
        .properties
        .push(("destination".to_string(), payload.clone()));

    fx.clock.set(at(300));
    {
        let value = held.get("source").expect("source");
        assert!(held.set("source", &value[78..78 + 13]));
    }
    assert!(same(&file.get("entry"), &held));
    expected.properties[1].1 = payload[78..78 + 13].to_string();

    fx.clock.set(at(400));
    {
        let name = held.get(&self_name).expect("self name");
        let value = held.get("source").expect("source");
        assert!(held.set(&name, &value));
    }
    expected.properties[2].1 = payload[78..78 + 13].to_string();
    expected.modified = 400;
    assert_eq!(fx.writes(), 3);
    expect_entries(&file, std::slice::from_ref(&expected));
    let reopened = fx.open();
    assert!(reopened.good());
    expect_entries(&reopened, std::slice::from_ref(&expected));
}

#[test]
fn timestamps_follow_clock_and_are_strictly_monotonic_across_ties_and_backwards_time() {
    let fx = Fixture::new();
    fx.clock.set(at(1000));
    let mut file = fx.open();
    assert!(file.insert("first", props(&[("value", "one")])));
    let first = file.get("first").expect("first");
    let initial = first.last_modified();
    assert_eq!(initial, fx.clock.get());

    assert!(file.insert("second", props(&[("value", "two")])));
    assert!(same(&file.get("first"), &first));
    let second = file.get("second").expect("second");
    let tied = second.last_modified();
    assert_eq!(tied, initial.plus_millis(1));
    assert_eq!(first.last_modified(), initial);

    fx.clock.set(at(-500));
    assert!(first.set("value", "backwards"));
    assert!(same(&file.get("first"), &first));
    assert!(same(&file.get("second"), &second));
    let backwards = first.last_modified();
    assert_eq!(backwards, tied.plus_millis(1));
    assert_eq!(second.last_modified(), tied);

    fx.clock.set(at(1000000));
    assert!(second.set("value", "forward"));
    assert!(same(&file.get("first"), &first));
    assert!(same(&file.get("second"), &second));
    let forward = second.last_modified();
    assert_eq!(forward, fx.clock.get());
    assert!(forward > backwards);
    assert_eq!(first.last_modified(), backwards);
    assert_eq!(fx.writes(), 4);

    drop(file);
    fx.clock.set(at(1));
    file = fx.open();
    assert!(file.good());
    assert_eq!(file.get("first").expect("first").last_modified(), backwards);
    assert_eq!(file.get("second").expect("second").last_modified(), forward);
    assert!(file.insert("after-reopen", HashMap::new()));
    let after_reopen = file
        .get("after-reopen")
        .expect("after-reopen")
        .last_modified();
    assert_eq!(after_reopen, forward.plus_millis(1));

    fx.clock.set(after_reopen);
    assert!(file.get("first").unwrap().set("value", "tie after reopen"));
    assert_eq!(
        file.get("first").unwrap().last_modified(),
        after_reopen.plus_millis(1)
    );
    assert_eq!(file.get("second").unwrap().last_modified(), forward);
    assert_eq!(fx.writes(), 6);
}

#[test]
fn reopen_clamps_against_largest_persisted_timestamp_regardless_of_file_order() {
    let fx = Fixture::new();
    let entries = vec![
        entry("first", 50, &[]),
        entry("newest", 9000, &[]),
        entry("last", 100, &[]),
    ];
    fx.set_bytes(Some(fixture_bytes(&entries)));
    fx.clock.set(at(1));
    let file = fx.open();
    assert!(file.good());
    expect_entries(&file, &entries);
    assert!(file.insert("inserted", HashMap::new()));
    let inserted = file.get("inserted").expect("inserted").last_modified();
    assert_eq!(inserted, at(9001));
    expect_entries(
        &file,
        &[
            entry("first", 50, &[]),
            entry("newest", 9000, &[]),
            entry("last", 100, &[]),
            entry("inserted", inserted.millis(), &[]),
        ],
    );
    assert!(file.get("first").unwrap().set("value", "edited"));
    assert_eq!(
        file.get("first").unwrap().last_modified(),
        inserted.plus_millis(1)
    );
    assert_eq!(fx.writes(), 2);
}

#[test]
fn timestamp_exhaustion_rejects_changes_without_writing_and_is_sticky() {
    let fx = Fixture::new();
    let maximum = i64::MAX;
    fx.set_bytes(Some(fixture_bytes(&[entry(
        "entry",
        maximum - 1,
        &[("value", "before")],
    )])));
    fx.clock.set(at(1));
    let file = fx.open();
    assert!(file.good());
    let held = file.get("entry").expect("entry");
    assert_eq!(held.last_modified(), at(maximum - 1));

    assert!(held.set("value", "at limit"));
    assert!(same(&file.get("entry"), &held));
    let expected = vec![entry("entry", maximum, &[("value", "at limit")])];
    expect_entries(&file, &expected);
    assert_eq!(fx.bytes(), Some(fixture_bytes(&expected)));
    assert!(held.set("value", "at limit"));
    assert!(file.good());
    assert_eq!(fx.writes(), 1);

    let before = fx.bytes();
    assert!(!held.set("value", "overflow"));
    assert!(!file.good());
    assert!(same(&file.get("entry"), &held));
    assert!(!file.remove("entry"));
    expect_entries(&file, &expected);
    assert_eq!(fx.writes(), 1);
    assert_eq!(fx.bytes(), before);

    let reopened = fx.open();
    assert!(reopened.good());
    expect_entries(&reopened, &expected);
    assert_eq!(fx.writes(), 1);
}

#[test]
fn prune_keeps_hundred_most_recently_edited_entries_and_preserves_survivors_across_reopen() {
    let fx = Fixture::new();
    let mut file = fx.open();
    let mut entries: Vec<FixtureEntry> = Vec::new();
    for i in 0..105 {
        fx.clock.set(at(100 + i));
        entries.push(entry(
            &format!("entry-{i}"),
            100 + i,
            &[("value", &i.to_string())],
        ));
        assert!(file.insert(
            &entries.last().unwrap().key,
            props(&[("value", &i.to_string())])
        ));
    }
    assert_eq!(file.size(), 105);
    assert_eq!(fx.writes(), 105);
    fx.clock.set(at(10000));
    assert!(file.get("entry-0").unwrap().set("value", "recently edited"));
    entries[0].modified = 10000;
    entries[0].properties[0].1 = "recently edited".to_string();
    assert_eq!(fx.writes(), 106);

    drop(file);
    fx.clock.set(at(-1000));
    file = fx.open();
    assert!(file.good());
    expect_entries(&file, &entries);
    // Reading an old entry must not make it more recent for pruning.
    assert_eq!(
        file.get("entry-1").unwrap().get("value").as_deref(),
        Some("1")
    );

    entries.drain(1..6);
    let survivors: Vec<Sp<KvStateEntry>> = entries
        .iter()
        .map(|e| file.get(&e.key).expect("survivor"))
        .collect();
    let before = fx.bytes();
    assert_eq!(file.prune_old(100), 5);
    assert!(file.good());
    assert_eq!(fx.writes(), 107);
    assert_ne!(fx.bytes(), before);
    expect_entries(&file, &entries);
    for (e, survivor) in entries.iter().zip(&survivors) {
        assert!(same(&file.get(&e.key), survivor));
    }
    for i in 1..=5 {
        assert!(file.get(&format!("entry-{i}")).is_none());
    }

    {
        let reopened = fx.open();
        assert!(reopened.good());
        expect_entries(&reopened, &entries);
        for i in 1..=5 {
            assert!(reopened.get(&format!("entry-{i}")).is_none());
        }
    }
    assert_eq!(file.prune_old(100), 0);
    assert_eq!(file.prune_old(200), 0);
    assert_eq!(fx.writes(), 107);
    expect_entries(&file, &entries);

    assert_eq!(file.prune_old(0), 100);
    assert!(file.good());
    assert_eq!(file.size(), 0);
    assert_eq!(fx.writes(), 108);
    let reopened = fx.open();
    assert!(reopened.good());
    assert_eq!(reopened.size(), 0);
}

#[test]
fn iterator_yields_each_entry_once_with_stable_identity() {
    let fx = Fixture::new();
    let entries = vec![
        entry("alpha", 100, &[]),
        entry("beta", 200, &[]),
        entry("gamma", 300, &[]),
    ];
    fx.set_bytes(Some(fixture_bytes(&entries)));
    let file = fx.open();
    assert!(file.good());
    assert_eq!(file.size(), 3);

    let mut visited = BTreeSet::new();
    for (key, held) in file.iter() {
        assert!(visited.insert(key.clone()));
        assert!(same(&file.get(&key), &held));
    }
    assert_eq!(
        visited,
        BTreeSet::from(["alpha".to_string(), "beta".to_string(), "gamma".to_string()])
    );

    // An iterator in flight is a snapshot; a second one starts from the beginning.
    let mut first = file.iter();
    let second = file.iter();
    assert!(first.next().is_some());
    assert_eq!(first.count(), 2);
    assert_eq!(second.count(), 3);
    assert_eq!(fx.writes(), 0);
    expect_entries(&file, &entries);
}

#[test]
fn range_for_allows_entry_mutation_while_iterating() {
    let fx = Fixture::new();
    fx.set_bytes(Some(fixture_bytes(&[
        entry("alpha", 100, &[("value", "old")]),
        entry("beta", 200, &[("value", "old")]),
        entry("gamma", 300, &[("value", "old")]),
    ])));
    fx.clock.set(at(1000));
    let file = fx.open();
    assert!(file.good());
    let mut visited = BTreeSet::new();
    let mut expected: Vec<FixtureEntry> = Vec::new();
    for (key, held) in file.iter() {
        assert!(visited.insert(key.clone()));
        assert!(same(&file.get(&key), &held));
        fx.advance_clock(1);
        assert!(held.set("value", &key));
        assert_eq!(held.last_modified(), fx.clock.get());
        fx.advance_clock(1);
        assert!(held.set("added", "during iteration"));
        assert_eq!(held.last_modified(), fx.clock.get());
        assert!(same(&file.get(&key), &held));
        assert_eq!(fx.writes(), visited.len() * 2);
        expected.push(entry(
            &key,
            held.last_modified().millis(),
            &[("value", &key), ("added", "during iteration")],
        ));
    }
    assert_eq!(
        visited,
        BTreeSet::from(["alpha".to_string(), "beta".to_string(), "gamma".to_string()])
    );
    visited.clear();
    for (key, held) in file.iter() {
        assert!(visited.insert(key.clone()));
        assert_eq!(held.get("value").as_deref(), Some(key.as_str()));
    }
    assert_eq!(visited.len(), 3);
    expect_entries(&file, &expected);
    let reopened = fx.open();
    assert!(reopened.good());
    expect_entries(&reopened, &expected);
    assert_eq!(fx.writes(), 6);
}

#[test]
fn entry_pointers_remain_stable_across_insertions_and_updates() {
    let fx = Fixture::new();
    let file = fx.open();
    assert!(file.insert("anchor", props(&[("value", "original")])));
    let anchor = file.get("anchor").expect("anchor");
    let const_anchor = file.get("anchor").expect("anchor");
    assert_eq!(anchor, const_anchor);
    let original_time = anchor.last_modified();
    for i in 0..256 {
        assert!(file.insert(&format!("other-{i}"), props(&[("value", &i.to_string())])));
        assert!(same(&file.get("anchor"), &anchor));
    }
    assert_eq!(anchor.last_modified(), original_time);
    let other = file.get("other-0").expect("other-0");
    assert!(other.set("value", "updated elsewhere"));
    assert!(same(&file.get("anchor"), &anchor));
    assert!(same(&file.get("other-0"), &other));
    assert_eq!(anchor.last_modified(), original_time);
    assert_eq!(const_anchor.get("value").as_deref(), Some("original"));

    assert!(anchor.set("value", "updated through saved pointer"));
    assert!(same(&file.get("anchor"), &anchor));
    assert!(same(&file.get("other-0"), &other));
    assert_eq!(
        const_anchor.get("value").as_deref(),
        Some("updated through saved pointer")
    );
    assert_eq!(other.get("value").as_deref(), Some("updated elsewhere"));
    assert!(file.remove("other-255"));
    assert!(same(&file.get("anchor"), &anchor));
    assert!(same(&file.get("other-0"), &other));
}

#[derive(Clone, Copy)]
enum FailingMutation {
    Insert,
    SetExisting,
    SetNew,
    Remove,
    Prune,
}

fn failed_save_rolls_back_memory_and_timestamps_and_rejects_all_later_mutations(
    mutation: FailingMutation,
) {
    let fx = Fixture::new();
    let entries = vec![
        entry("first", 100, &[("value", "original")]),
        entry("second", 200, &[("value", "second value")]),
        entry("third", 300, &[("value", "third value")]),
    ];
    fx.set_bytes(Some(fixture_bytes(&entries)));
    let before = fx.bytes();
    let file = fx.open();
    assert!(file.good());
    let pointers: Vec<Sp<KvStateEntry>> = entries
        .iter()
        .map(|e| file.get(&e.key).expect("entry"))
        .collect();
    fx.clock.set(at(1000));
    fx.set_fail_write(true);
    match mutation {
        FailingMutation::Insert => assert!(!file.insert("new-entry", props(&[("value", "new")]))),
        FailingMutation::SetExisting => assert!(!pointers[0].set("value", "changed")),
        FailingMutation::SetNew => assert!(!pointers[0].set("new-property", "new")),
        FailingMutation::Remove => assert!(!file.remove("first")),
        FailingMutation::Prune => assert_eq!(file.prune_old(1), 0),
    }
    assert!(!file.good());
    assert_eq!(fx.writes(), 1);
    assert_eq!(fx.bytes(), before);
    expect_entries(&file, &entries);
    for (e, pointer) in entries.iter().zip(&pointers) {
        assert!(same(&file.get(&e.key), pointer));
    }
    assert!(file.get("new-entry").is_none());
    assert!(pointers[0].get("new-property").is_none());

    fx.set_fail_write(false);
    fx.clock.set(at(2000));
    assert!(!file.insert("later-entry", props(&[("value", "later")])));
    assert!(!pointers[0].set("value", "later change"));
    assert!(!pointers[0].set("new-property", "later change"));
    assert!(!file.remove("second"));
    assert_eq!(file.prune_old(0), 0);
    assert!(!file.good());
    assert_eq!(fx.writes(), 1);
    assert_eq!(fx.reads(), 1);
    assert_eq!(fx.bytes(), before);
    expect_entries(&file, &entries);
    assert!(file.get("later-entry").is_none());
    for (e, pointer) in entries.iter().zip(&pointers) {
        assert!(same(&file.get(&e.key), pointer));
    }
    assert!(pointers[0].get("new-property").is_none());

    drop(file);
    assert_eq!(fx.writes(), 1);
    assert_eq!(fx.bytes(), before);
    let reopened = fx.open();
    assert!(reopened.good());
    expect_entries(&reopened, &entries);
    assert!(reopened.get("new-entry").is_none());
    assert!(reopened.get("later-entry").is_none());
    assert_eq!(fx.writes(), 1);
}

#[test]
fn failed_save_insert() {
    failed_save_rolls_back_memory_and_timestamps_and_rejects_all_later_mutations(
        FailingMutation::Insert,
    );
}

#[test]
fn failed_save_set_existing_property() {
    failed_save_rolls_back_memory_and_timestamps_and_rejects_all_later_mutations(
        FailingMutation::SetExisting,
    );
}

#[test]
fn failed_save_set_new_property() {
    failed_save_rolls_back_memory_and_timestamps_and_rejects_all_later_mutations(
        FailingMutation::SetNew,
    );
}

#[test]
fn failed_save_remove() {
    failed_save_rolls_back_memory_and_timestamps_and_rejects_all_later_mutations(
        FailingMutation::Remove,
    );
}

#[test]
fn failed_save_prune() {
    failed_save_rolls_back_memory_and_timestamps_and_rejects_all_later_mutations(
        FailingMutation::Prune,
    );
}

#[test]
fn failed_first_insert_leaves_store_missing_and_bad() {
    let fx = Fixture::new();
    let file = fx.open();
    assert!(file.good());
    fx.set_fail_write(true);
    assert!(!file.insert("first", props(&[("value", "unsaved")])));
    assert!(!file.good());
    assert_eq!(file.size(), 0);
    assert!(file.get("first").is_none());
    assert_eq!(fx.writes(), 1);
    assert!(fx.bytes().is_none());
    fx.set_fail_write(false);
    assert!(!file.insert("retry", HashMap::new()));
    assert!(!file.remove("first"));
    assert_eq!(file.prune_old(0), 0);
    drop(file);
    assert_eq!(fx.writes(), 1);
    assert!(fx.bytes().is_none());
    let reopened = fx.open();
    assert!(reopened.good());
    assert_eq!(reopened.size(), 0);
}

#[test]
fn read_failures_are_sticky_and_distinct_from_a_missing_store() {
    let persisted = [
        None,
        Some(fixture_bytes(&[entry(
            "first",
            100,
            &[("value", "stored")],
        )])),
    ];
    for bytes in persisted {
        let fx = Fixture::new();
        fx.set_bytes(bytes.clone());
        fx.backend.borrow_mut().fail_read = true;
        let file = fx.open();
        assert!(!file.good());
        assert_eq!(file.size(), 0);
        assert!(file.get("first").is_none());
        assert!(file.iter().next().is_none());
        fx.backend.borrow_mut().fail_read = false;
        assert!(!file.insert("replacement", props(&[("value", "must not save")])));
        assert!(!file.remove("first"));
        assert_eq!(file.prune_old(0), 0);
        assert!(!file.good());
        assert_eq!(file.size(), 0);
        assert_eq!(fx.reads(), 1);
        drop(file);
        assert_eq!(fx.writes(), 0);
        assert_eq!(fx.bytes(), bytes);
    }
}

fn invalid_files() -> Vec<(String, Vec<u8>)> {
    let key = "first";
    let property = "property";
    let valid = fixture_bytes(&[entry(key, 123, &[(property, "value")])]);
    let mut cases: Vec<(String, Vec<u8>)> = vec![
        ("EmptyExistingFile".into(), Vec::new()),
        ("VersionZero".into(), fixture_bytes_version(&[], 0)),
        ("VersionTwo".into(), fixture_bytes_version(&[], 2)),
        (
            "VersionOverflow".into(),
            fixture_bytes_version(&[], u64::MAX),
        ),
        (
            "DuplicateEntries".into(),
            fixture_bytes(&[
                entry("first", 100, &[("a", "one")]),
                entry("first", 200, &[("b", "two")]),
            ]),
        ),
        (
            "DuplicateEmptyEntryKeys".into(),
            fixture_bytes(&[entry("", 100, &[]), entry("", 200, &[])]),
        ),
        (
            "DuplicateProperties".into(),
            fixture_bytes(&[entry(
                "first",
                100,
                &[("property", "one"), ("property", "two")],
            )]),
        ),
        (
            "DuplicateEmptyPropertyKeys".into(),
            fixture_bytes(&[entry("first", 100, &[("", "one"), ("", "two")])]),
        ),
        (
            "TrailingBytes".into(),
            [valid.clone(), b"trailing".to_vec()].concat(),
        ),
        ("TrailingNul".into(), [valid.clone(), vec![0]].concat()),
        (
            "TrailingNulAfterEmptyStore".into(),
            [fixture_bytes(&[]), vec![0]].concat(),
        ),
        (
            "EntryCountWithoutEntries".into(),
            replace_u64(fixture_bytes(&[]), 16, 1),
        ),
        (
            "EntriesAfterZeroCount".into(),
            replace_u64(valid.clone(), 16, 0),
        ),
    ];
    for i in 0..8 {
        let mut bad_magic = valid.clone();
        bad_magic[i] ^= 0x01;
        cases.push((format!("BadMagicByte{i}"), bad_magic));
    }

    let entry_key_length_offset = 8 + 8 + 8;
    let timestamp_offset = entry_key_length_offset + 8 + key.len();
    let property_count_offset = timestamp_offset + 8;
    let property_key_length_offset = property_count_offset + 8;
    let value_length_offset = property_key_length_offset + 8 + property.len();
    let fields = [
        ("EntryCount", 16),
        ("EntryKeyLength", entry_key_length_offset),
        ("PropertyCount", property_count_offset),
        ("PropertyKeyLength", property_key_length_offset),
        ("ValueLength", value_length_offset),
    ];
    let invalid_sizes: [(&str, u64); 4] = [
        ("ExceedsRemainingBytes", valid.len() as u64 + 1),
        ("Overflows32Bits", 1u64 << 32),
        ("HighBit", 1u64 << 63),
        ("MaximumU64", u64::MAX),
    ];
    for (field, offset) in fields {
        for (kind, value) in invalid_sizes {
            cases.push((
                format!("{field}{kind}"),
                replace_u64(valid.clone(), offset, value),
            ));
        }
    }
    cases.push((
        "PropertiesAfterZeroCount".into(),
        replace_u64(valid, property_count_offset, 0),
    ));
    cases
}

#[test]
fn rejects_malformed_bytes_and_never_overwrites_them() {
    for (name, bytes) in invalid_files() {
        let fx = Fixture::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fx.expect_rejected_bytes(&bytes)
        }));
        assert!(result.is_ok(), "case {name}");
    }
}

#[test]
fn rejects_non_utf8_strings_like_any_malformed_file() {
    let mut bytes = fixture_bytes(&[entry("first", 1, &[("a", "b")])]);
    let last = bytes.len() - 1;
    bytes[last] = 0xFF;
    Fixture::new().expect_rejected_bytes(&bytes);
}

#[test]
fn rejects_every_truncated_prefix_including_after_a_complete_entry() {
    let complete = fixture_bytes(&[
        entry("first", 100, &[("property", "value")]),
        entry("second", -200, &[("another", "payload"), ("", "")]),
    ]);
    for length in 0..complete.len() {
        Fixture::new().expect_rejected_bytes(&complete[..length]);
    }
}

#[test]
fn entry_set_after_file_destruction_is_rejected() {
    let fx = Fixture::new();
    let file = fx.open();
    assert!(file.insert("entry", props(&[("value", "one")])));
    let held = file.get("entry").expect("entry");
    drop(file);
    assert!(!held.set("value", "two"));
    assert_eq!(held.get("value").as_deref(), Some("one"));
    assert_eq!(fx.writes(), 1);
}

#[test]
fn entry_removed_from_the_file_rejects_set() {
    let fx = Fixture::new();
    let file = fx.open();
    assert!(file.insert("entry", props(&[("value", "one")])));
    let held = file.get("entry").expect("entry");
    assert!(file.remove("entry"));
    assert!(!held.set("value", "two"));
    assert_eq!(fx.writes(), 2);
}
