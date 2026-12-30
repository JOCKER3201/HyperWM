// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Readers over an evaluated snapshot of `hyperde.lua` (feature `eval`).

use hypertk_luaconf::data::Snapshot;
use hypertk_luaconf::value::Value;

use crate::portal::PortalSettings;
use crate::validate::{ValueIssue, apps_text, validate_values};

/// A snapshot as the lookup the readers of this crate take: an effective
/// value by its dotted key (a file's value, else the catalogue default).
pub fn lookup(snapshot: &Snapshot) -> impl Fn(&str) -> Option<Value> + '_ {
    move |key| snapshot.get_dotted(key).cloned()
}

/// The `apps` settings that are set, as `(name, text)` for the background
/// apps, in name order. A value of the wrong type is left out (and reported
/// by [`validate_snapshot`]).
pub fn apps_pairs(snapshot: &Snapshot) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for (path, resolved) in snapshot.generation().scalars() {
        if let [section, name] = path.0.as_slice()
            && section == "apps"
            && let Ok(text) = apps_text(name, &resolved.value)
        {
            pairs.push((name.clone(), text));
        }
    }
    pairs
}

/// Every check the type system cannot make ([`validate_values`] and the
/// `apps` values), as `file:line: message` where the offending value was
/// written. Evaluation errors are in `Snapshot::errors`, not here.
pub fn validate_snapshot(snapshot: &Snapshot) -> Vec<String> {
    let get = lookup(snapshot);
    let mut issues = validate_values(&get);
    for (path, resolved) in snapshot.generation().scalars() {
        if let [section, name] = path.0.as_slice()
            && section == "apps"
            && let Err(message) = apps_text(name, &resolved.value)
        {
            issues.push(ValueIssue { key: path, message });
        }
    }
    issues
        .into_iter()
        .map(|issue| match snapshot.resolved(&issue.key) {
            Some(resolved) => match resolved.origin.line {
                Some(line) => format!(
                    "{}:{line}: {}",
                    resolved.origin.file.display(),
                    issue.message
                ),
                None => format!("{}: {}", resolved.origin.file.display(), issue.message),
            },
            None => issue.message,
        })
        .collect()
}

impl PortalSettings {
    /// The portal's settings from a snapshot (of [`crate::portal_api`] or of
    /// [`crate::data_api`]).
    pub fn from_snapshot(snapshot: &Snapshot) -> PortalSettings {
        PortalSettings::from_values(&lookup(snapshot))
    }
}
