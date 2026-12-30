// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The checks of `hyperde.lua` that a key's type cannot express, and the
// small readers the session manager needs (the TOML file's messages kept).

use hypertk_luaconf::paths::SessionMode;
use hypertk_luaconf::value::{KeyPath, Value};

use crate::{MODE_DEPENDENT_KEYS, MOVED_KEYS};

/// A value that fails a check the key's type cannot make.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueIssue {
    /// The key.
    pub key: KeyPath,
    /// The message, without position (the file and line of the write come
    /// from the snapshot, see `validate_snapshot`).
    pub message: String,
}

/// The words of a command: a list of non-empty strings (an empty table is an
/// empty list); a bare string is one word when `accept_bare` is set. `None`:
/// not a command.
pub(crate) fn words(value: &Value, accept_bare: bool) -> Option<Vec<String>> {
    match value {
        Value::Str(s) if accept_bare && !s.is_empty() => Some(vec![s.clone()]),
        Value::List(items) => items
            .iter()
            .map(|item| match item {
                Value::Str(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Value::Map(map) if map.is_empty() => Some(Vec::new()),
        _ => None,
    }
}

fn command_error(key: &str) -> String {
    format!("'{key}' must be a non-empty list of strings")
}

/// A command (`compositor`, `standalone_compositor`): a non-empty list of
/// non-empty strings, or one string (a program without arguments).
pub fn command_words(key: &str, value: &Value) -> Result<Vec<String>, String> {
    match words(value, true) {
        Some(command) if !command.is_empty() => Ok(command),
        _ => Err(command_error(key)),
    }
}

/// A list of non-empty strings that may be empty (`activation_env_command`,
/// `background.never_stop`); `session_bus` must not be empty and is checked
/// by [`validate_values`].
pub fn string_list(key: &str, value: &Value) -> Result<Vec<String>, String> {
    words(value, false).ok_or_else(|| command_error(key))
}

/// An `apps` value as the text the background apps' settings take: a string
/// as it is, a number or a boolean written out, a list of strings joined by
/// spaces. Any other value is an error.
pub fn apps_text(key: &str, value: &Value) -> Result<String, String> {
    let wrong = || format!("[apps] '{key}' has the wrong type");
    match value {
        Value::Str(s) => Ok(s.clone()),
        Value::Int(i) => Ok(i.to_string()),
        Value::Float(f) => Ok(f.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::List(items) => items
            .iter()
            .map(|item| match item {
                Value::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect::<Option<Vec<&str>>>()
            .map(|words| words.join(" "))
            .ok_or_else(wrong),
        Value::Map(map) if map.is_empty() => Ok(String::new()),
        _ => Err(wrong()),
    }
}

/// Checks the values no type can check: `compositor` and
/// `standalone_compositor` are commands, `session_bus` a non-empty command
/// and `activation_env_command` a list of non-empty strings. `get` reads an
/// effective value by its dotted key (a snapshot's `get_dotted`, cloned).
pub fn validate_values(get: &dyn Fn(&str) -> Option<Value>) -> Vec<ValueIssue> {
    let mut issues = Vec::new();
    let mut report = |key: &str, message: String| {
        issues.push(ValueIssue {
            key: KeyPath::parse_dotted(key),
            message,
        });
    };
    for key in ["compositor", "standalone_compositor"] {
        if let Some(value) = get(key)
            && let Err(message) = command_words(key, &value)
        {
            report(key, message);
        }
    }
    if let Some(value) = get("session_bus")
        && let Err(message) = command_words("session_bus", &value)
    {
        report("session_bus", message);
    }
    if let Some(value) = get("activation_env_command")
        && let Err(message) = string_list("activation_env_command", &value)
    {
        report("activation_env_command", message);
    }
    issues
}

/// The moved keys that are set, with where they went, in [`MOVED_KEYS`]
/// order. `is_set` tells whether a file set a top-level key.
pub fn moved_keys(is_set: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    MOVED_KEYS
        .iter()
        .filter(|(key, _)| is_set(key))
        .map(|(key, place)| ((*key).to_owned(), (*place).to_owned()))
        .collect()
}

/// The tablet mode the session reports: the legacy top-level `tablet_mode`,
/// replaced by `dev.tablet_mode` while `dev.enabled` is true.
pub fn effective_tablet_mode(get: &dyn Fn(&str) -> Option<Value>) -> String {
    let text = |key: &str| match get(key) {
        Some(Value::Str(mode)) => Some(mode),
        _ => None,
    };
    let enabled = matches!(get("dev.enabled"), Some(Value::Bool(true)));
    let mode = if enabled {
        text("dev.tablet_mode")
    } else {
        text("tablet_mode")
    };
    mode.unwrap_or_else(|| "auto".to_owned())
}

/// What an unset mode-dependent key ([`MODE_DEPENDENT_KEYS`]) means in a
/// mode: on in HyperDE mode, off standalone. `None` for any other key.
pub fn mode_default(key: &str, mode: SessionMode) -> Option<bool> {
    MODE_DEPENDENT_KEYS
        .contains(&key)
        .then_some(mode == SessionMode::HyperDe)
}
