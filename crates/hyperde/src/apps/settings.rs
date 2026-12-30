// The background settings of HyperDE's background apps (docs/BACKGROUND.md
// sections 3.8 and 3.10): the never-stop list and "Freeze background apps"
// with its delay, the `background` section of hyperde.lua (docs/CONFIG.md),
// read from the session's newest snapshot.
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.

//! The background settings.

use std::time::Duration;

use hypertk_luaconf::data::Snapshot;
use hypertk_luaconf::value::Value;

use crate::config::SharedSnapshot;

/// The background settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSettings {
    /// The never-stop list (`background.never_stop`).
    pub never_stop: Vec<String>,
    /// "Freeze background apps" (`background.freeze`).
    pub freeze: bool,
    /// The freezing delay (`background.freeze_delay`).
    pub freeze_delay: Duration,
}

impl Default for AppSettings {
    fn default() -> AppSettings {
        AppSettings {
            never_stop: Vec::new(),
            freeze: false,
            freeze_delay: Duration::from_secs(10),
        }
    }
}

impl AppSettings {
    /// Whether an app (by app id or desktop id) is on the never-stop list.
    pub fn is_never_stop(&self, app_id: &str) -> bool {
        let id = app_id.strip_suffix(".desktop").unwrap_or(app_id);
        self.never_stop
            .iter()
            .any(|n| n.strip_suffix(".desktop").unwrap_or(n) == id)
    }

    /// The settings in a snapshot of hyperde.lua; a missing or mistyped
    /// value is its default.
    pub fn from_snapshot(snapshot: &Snapshot) -> AppSettings {
        let mut settings = AppSettings::default();
        if let Some(Value::List(items)) = snapshot.get_dotted("background.never_stop") {
            settings.never_stop = items
                .iter()
                .filter_map(|item| match item {
                    Value::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
        }
        if let Some(Value::Bool(b)) = snapshot.get_dotted("background.freeze") {
            settings.freeze = *b;
        }
        if let Some(Value::Int(s)) = snapshot.get_dotted("background.freeze_delay") {
            settings.freeze_delay = Duration::from_secs(s.clamp(&1, &3600).unsigned_abs());
        }
        settings
    }
}

/// Where the settings come from.
pub trait SettingsSource: Send + Sync + 'static {
    /// The current settings.
    fn settings(&self) -> AppSettings;
}

/// Fixed settings (standalone use and tests).
impl SettingsSource for AppSettings {
    fn settings(&self) -> AppSettings {
        self.clone()
    }
}

/// The settings of the session's newest snapshot: every read takes the
/// snapshot the session's loop published last (a reload of hyperde.lua
/// applies at the background apps' next tick).
impl SettingsSource for SharedSnapshot {
    fn settings(&self) -> AppSettings {
        AppSettings::from_snapshot(&self.get())
    }
}
