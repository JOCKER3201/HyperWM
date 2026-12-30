// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `entries` is a `BTreeMap`, not a hash map: the prefix fallback scans it in
// order and the result is observable.
// The translation function is an `Rc<dyn Fn>`, cloned out of the entry before it
// is called so the function may re-enter the engine. The two registration
// overloads are `register_entry` and `register_entry_fn`.
// `get_system_locale` never touches the process locale: it reads `LC_ALL`,
// `LC_MESSAGES` and `LANG` like the C library would and yields "C" when none is
// set. A locale that is not installed cannot occur, so the `en_US.UTF-8`
// fallback is not reachable.
// `start` advances explicitly at the end of each loop iteration.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use super::i18n_locale::I18nLocale;
use crate::memory::{Mut, Object, Up, make_unique};
use crate::string::string::find_bytes;

pub type TranslationVarMap = HashMap<String, String>;
pub type TranslationFn = Rc<dyn Fn(&TranslationVarMap) -> String>;

#[derive(Clone, Default)]
struct I18nTranslationEntry {
    exists: bool,
    entry: String,
    fn_: Option<TranslationFn>,
}

struct I18nEngineImpl {
    entries: Mut<BTreeMap<String, Vec<I18nTranslationEntry>>>,
    fallback_locale: Mut<String>,
}

impl Object for I18nEngineImpl {}

pub struct I18nEngine {
    impl_: Up<I18nEngineImpl>,
}

impl Default for I18nEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl I18nEngine {
    pub fn new() -> Self {
        Self {
            impl_: make_unique(I18nEngineImpl {
                entries: Mut::new(BTreeMap::new()),
                fallback_locale: Mut::new("en_US".to_string()),
            }),
        }
    }

    /// Register a translation entry. The internal translation db is kept as a vector,
    /// so make sure your keys are linear, don't use e.g. 2 billion as that will call
    /// .resize() on the vec to 2 billion.
    ///
    /// If you pass a Fn (`register_entry_fn`), you can do logic, e.g. "1 point" vs "2 points".
    pub fn register_entry(&self, locale: &str, key: u64, translation_utf8: String) {
        self.impl_.entries.with_mut(|entries| {
            let entry_vec = entries.entry(locale.to_string()).or_default();

            if entry_vec.len() <= key as usize {
                entry_vec.resize(key as usize + 1, I18nTranslationEntry::default());
            }

            entry_vec[key as usize].entry = translation_utf8;
            entry_vec[key as usize].exists = true;
        });
    }

    pub fn register_entry_fn(
        &self,
        locale: &str,
        key: u64,
        translation_fn: impl Fn(&TranslationVarMap) -> String + 'static,
    ) {
        self.impl_.entries.with_mut(|entries| {
            let entry_vec = entries.entry(locale.to_string()).or_default();

            if entry_vec.len() <= key as usize {
                entry_vec.resize(key as usize + 1, I18nTranslationEntry::default());
            }

            entry_vec[key as usize].fn_ = Some(Rc::new(translation_fn));
            entry_vec[key as usize].exists = true;
        });
    }

    pub fn set_fallback_locale(&self, locale: &str) {
        self.impl_.fallback_locale.set(locale.to_string());
    }

    pub fn localize_entry(&self, locale: &str, key: u64, map: &TranslationVarMap) -> String {
        let key = key as usize;
        let entry = self.find_entry(locale, key);

        let Some(entry) = entry.filter(|e| e.exists) else {
            return String::new();
        };

        let fn_string_container;
        let raw_str: &str = if let Some(f) = &entry.fn_ {
            fn_string_container = f(map);
            &fn_string_container
        } else {
            &entry.entry
        };

        struct Range<'a> {
            begin: usize,
            end: usize,
            val: &'a str,
        }
        let mut ranges_found: Vec<Range<'_>> = Vec::new();
        let raw = raw_str.as_bytes();

        // discover all replacable ranges
        for (k, v) in map {
            let mut start = find_bytes(raw, k.as_bytes(), 0);
            while let Some(s) = start {
                if s == 0 || s + k.len() >= raw.len() {
                    break;
                }

                if raw[s - 1] == b'{' && raw[s + k.len()] == b'}' {
                    // add range
                    ranges_found.push(Range {
                        begin: s - 1,
                        end: s + k.len() + 1,
                        val: v,
                    });
                }

                // always move the pointer
                start = find_bytes(raw, k.as_bytes(), s + 1);
            }
        }

        if ranges_found.is_empty() {
            return raw_str.to_string();
        }

        // build the new string. First, sort our entries
        ranges_found.sort_by_key(|r| r.begin);

        // calc the size
        let mut string_len = 0;
        let mut last_begin = 0;
        for r in &ranges_found {
            string_len += r.begin - last_begin + r.val.len();
            last_begin = r.end;
        }
        string_len += raw_str.len() - last_begin;

        last_begin = 0;
        let mut new_str = String::with_capacity(string_len);

        for r in &ranges_found {
            new_str += &raw_str[last_begin..r.begin];
            new_str += r.val;

            last_begin = r.end;
        }
        new_str += &raw_str[last_begin..];

        new_str
    }

    /// The entry lookup of `localize_entry`: the locale, `lang_LANG`, any
    /// `lang_*`, then the fallback locale. The returned entry may be absent
    /// (`exists == false`).
    fn find_entry(&self, locale: &str, key: usize) -> Option<I18nTranslationEntry> {
        let entries = self.impl_.entries.borrow(); // leaf: no calls out below
        let at = |loc: &str| -> Option<&I18nTranslationEntry> {
            entries.get(loc).and_then(|v| v.get(key))
        };

        let mut entry: Option<&I18nTranslationEntry> = at(locale);
        let exists = |e: Option<&I18nTranslationEntry>| e.is_some_and(|e| e.exists);

        if let Some(underscore) = locale.find('_') {
            if !exists(entry) {
                // try to fall back to lang_LANG
                let stem = &locale[..underscore];
                let stem_upper = stem.to_ascii_uppercase();
                let new_locale = format!("{stem}_{stem_upper}");
                if let Some(e) = at(&new_locale) {
                    entry = Some(e);
                }
            }

            if !exists(entry) {
                // try to fall back to any lang prefixed with our prefix

                let stem = &locale[..underscore + 1];
                let stem_raw = &locale[..underscore];
                for k in entries.keys() {
                    if k.starts_with(stem) || k == stem_raw {
                        if let Some(e) = at(k) {
                            entry = Some(e);
                        }

                        if exists(entry) {
                            break;
                        }
                    }
                }
            }
        } else {
            // locale doesn't have a _, e.g. pl
            // find any locale that has the same stem
            let prefix = format!("{locale}_");
            for k in entries.keys() {
                if k.starts_with(&prefix) || k == locale {
                    if let Some(e) = at(k) {
                        entry = Some(e);
                    }

                    if exists(entry) {
                        break;
                    }
                }
            }
        }

        if !exists(entry) {
            // fall back to general fallback
            let fallback = self.impl_.fallback_locale.get();
            if let Some(e) = at(&fallback) {
                entry = Some(e);
            }
        }

        entry.cloned()
    }

    pub fn get_system_locale(&self) -> I18nLocale {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                return I18nLocale::new(v.to_string_lossy().into_owned());
            }
        }
        I18nLocale::new("C".to_string())
    }
}
