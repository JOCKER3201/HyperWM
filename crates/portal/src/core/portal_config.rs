// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The portal's settings: the `portal` section of hyperde.lua (docs/CONFIG.md),
// evaluated leniently through hyperde-config's portal_api (every other key of
// the file, and its services, are ignored without a message, so the portal
// never fails on a setting that is not its own) and followed by the settings
// watcher on the portal's loop. The portal reads no other settings file.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.

use std::ffi::OsString;
use std::path::PathBuf;

use hypertk_luaconf::data::{Snapshot, evaluate};
use hypertk_luaconf::lua::Limits;
use hypertk_luaconf::paths::{Locations, Program};
use hypertk_luaconf::plan::Plan;
use hypertk_luaconf::watch::WatchSet;

pub use hyperde_config::PortalSettings;

use crate::helpers::environment;

/// Where the portal's settings come from: the settings directories (from the
/// portal's environment) and an explicit main file (the tests).
#[derive(Clone, Debug)]
pub struct ConfigSource {
    /// `$CFG`, `$DEFAULTS`, the session mode and safe mode.
    pub locations: Locations,
    /// A main file in place of `$CFG/hyperde.lua` (its modules are
    /// `FILE.d`).
    pub main_override: Option<PathBuf>,
}

impl ConfigSource {
    /// The locations from the portal's environment
    /// ([`environment::get_env`], so the tests' overrides apply).
    pub fn from_environment(main_override: Option<PathBuf>) -> Result<ConfigSource, String> {
        let locations =
            Locations::from_vars(&|name| environment::get_env(name).map(OsString::from))
                .map_err(|e| e.to_string())?;
        Ok(ConfigSource {
            locations,
            main_override,
        })
    }

    /// The files of one generation of hyperde.lua.
    pub fn plan(&self) -> Plan {
        Plan::build(
            Program::HyperDe,
            &self.locations,
            self.main_override.as_deref(),
        )
    }

    /// Evaluates the `portal` section (`previous`: the generation it
    /// replaces, so that a failing file keeps its last good values).
    pub fn evaluate(&self, previous: Option<&Snapshot>) -> Snapshot {
        evaluate(
            &hyperde_config::portal_api(),
            &self.plan(),
            previous,
            &Limits::DATA,
        )
    }

    /// The files the watcher follows after a generation.
    pub fn watch_set(&self, snapshot: &Snapshot) -> WatchSet {
        self.plan()
            .watch_set(&snapshot.generation().required_paths())
    }
}

/// The portal's settings in a snapshot.
pub fn settings(snapshot: &Snapshot) -> PortalSettings {
    PortalSettings::from_snapshot(snapshot)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::*;

    struct Dirs {
        root: PathBuf,
    }

    impl Dirs {
        fn new(tag: &str) -> Dirs {
            let exe = std::env::current_exe().unwrap();
            let target = exe
                .ancestors()
                .find(|dir| dir.join("CACHEDIR.TAG").is_file())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| exe.parent().unwrap().to_path_buf());
            let root = target
                .join("portal-config-tests")
                .join(format!("{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for dir in ["config/HyperDE", "defaults", "state"] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            let mut vars: HashMap<String, Option<String>> = HashMap::new();
            let mut set = |k: &str, v: &Path| {
                vars.insert(k.to_owned(), Some(v.display().to_string()));
            };
            set("HOME", &root);
            set("XDG_CONFIG_HOME", &root.join("config"));
            set("HYPERDE_DEFAULTS_DIR", &root.join("defaults"));
            set("HYPERDE_STATE_DIR", &root.join("state"));
            vars.insert("HYPERDE_CONFIG_DIR".into(), None);
            vars.insert("HYPERDE_MODE".into(), None);
            vars.insert("HYPERDE_SAFE_MODE".into(), None);
            environment::set_overrides(vars);
            Dirs { root }
        }

        fn main(&self) -> PathBuf {
            self.root.join("config/HyperDE/hyperde.lua")
        }
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            environment::set_overrides(HashMap::new());
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn defaults_are_the_documented_values() {
        let c = PortalSettings::default();
        assert!(!c.toplevel_dynamic_bind);
        assert_eq!(c.max_fps, 120);
        assert!(!c.allow_token_by_default);
        assert_eq!(c.custom_picker_binary, "");
        assert!(!c.force_shm);
        assert_eq!(c.cursor_mode, 0);
    }

    // The portal section of hyperde.lua in the settings directory, with the
    // rest of the file ignored: other sections, unknown keys and services.
    #[test]
    fn the_portal_section_of_hyperde_lua() {
        let dirs = Dirs::new("section");
        let source = ConfigSource::from_environment(None).unwrap();
        assert_eq!(settings(&source.evaluate(None)), PortalSettings::default());
        std::fs::write(
            dirs.main(),
            r#"
hyperde.config{
  stop_timeout = 3, no_such_key = 1, dev = { enabled = "not a boolean" },
  portal = {
    toplevel_dynamic_bind = true,
    screencopy = { max_fps = 30, allow_token_by_default = true,
                   custom_picker_binary = "/opt/picker", force_shm = true, cursor_mode = 2 },
  },
}
hyperde.service{ name = "x", command = "not a list" }
"#,
        )
        .unwrap();
        let snapshot = source.evaluate(None);
        assert!(snapshot.errors().is_empty(), "{:?}", snapshot.errors());
        assert_eq!(
            settings(&snapshot),
            PortalSettings {
                toplevel_dynamic_bind: true,
                max_fps: 30,
                allow_token_by_default: true,
                custom_picker_binary: "/opt/picker".into(),
                force_shm: true,
                cursor_mode: 2,
            }
        );
    }

    // A bad value of the portal's own keys is named and keeps the default; a
    // module and the packaged defaults rank as everywhere else.
    #[test]
    fn bad_values_and_ranks() {
        let dirs = Dirs::new("ranks");
        std::fs::write(
            dirs.root.join("defaults/hyperde.lua"),
            "hyperde.config{ portal = { screencopy = { max_fps = 60, cursor_mode = 1 } } }\n",
        )
        .unwrap();
        std::fs::create_dir_all(dirs.root.join("config/HyperDE/hyperde.lua.d")).unwrap();
        std::fs::write(
            dirs.root.join("config/HyperDE/hyperde.lua.d/10-portal.lua"),
            "hyperde.config{ portal = { screencopy = { max_fps = 90 } } }\n",
        )
        .unwrap();
        std::fs::write(
            dirs.main(),
            "hyperde.config{ portal = { screencopy = { max_fps = \"lots\" } } }\n",
        )
        .unwrap();
        let snapshot = ConfigSource::from_environment(None).unwrap().evaluate(None);
        let config = settings(&snapshot);
        assert_eq!((config.max_fps, config.cursor_mode), (90, 1));
        assert!(
            snapshot
                .errors()
                .iter()
                .any(|e| e.to_string().contains("portal.screencopy.max_fps")),
            "{:?}",
            snapshot.errors()
        );
    }

    // The watcher follows hyperde.lua: a save is seen, and the new
    // generation has the new value.
    #[test]
    fn a_save_is_followed() {
        use hypertk_luaconf::watch::{Debounce, Watcher};
        use std::time::{Duration, Instant};
        let dirs = Dirs::new("watch");
        std::fs::write(
            dirs.main(),
            "hyperde.config{ portal = { screencopy = { max_fps = 30 } } }\n",
        )
        .unwrap();
        let source = ConfigSource::from_environment(None).unwrap();
        let first = source.evaluate(None);
        assert_eq!(settings(&first).max_fps, 30);
        let mut watcher = Watcher::new(&source.watch_set(&first), Debounce::default()).unwrap();
        std::fs::write(
            dirs.main(),
            "hyperde.config{ portal = { screencopy = { max_fps = 45 } } }\n",
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let trigger = loop {
            let now = Instant::now();
            watcher.on_readable(now).unwrap();
            if let Some(trigger) = watcher.poll(now) {
                break trigger;
            }
            assert!(now < deadline, "the save was not seen");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(trigger.changed.iter().any(|p| p.ends_with("hyperde.lua")));
        assert_eq!(settings(&source.evaluate(Some(&first))).max_fps, 45);
    }
}
