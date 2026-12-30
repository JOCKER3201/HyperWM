// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The configuration manager on the layered Lua files (docs/CONFIG.md): the `IConfigManager` implementation. A load builds the plan of hyperwm.lua (hyperwm_config::luaconf::hyperwm_plan over hypertk-luaconf: the built-ins, the packaged defaults of the mode (HyperDE's in a HyperDE session, HyperWM's own otherwise), the user's `hyperwm.lua.d/` modules and the main file; safe mode leaves the user's files out), evaluates it as one generation in a fresh Lua state of the engine (crate::lua, hyperwm-lua's loader), applies the settled generation and commits it: the managers are reset, the options and the assembled lists are applied with the runtime layer on top, the emergency binds come back when a load with errors registered no bind, the engine's new state goes live, the actions the files queued run, the `exec` entries of `when = "reload"` are spawned, and `config.reloaded` is emitted. Only an internal failure of the engine (on a reload, also locations that cannot be resolved) keeps the previous generation live, with the error listed and notified.
// The file layer is the committed generation converted to the typed values: an option's value is its Lua value in the classic text form, parsed as the option's GVariant type (the same conversion `hyperctl keyword` uses); a list entry is a dictionary (`a{sv}`) of its fields. An option's or an entry's source info is the `file:line` of the call that set it. Unknown keys and bad values are errors of that key only; failing files keep their last good record or are skipped (the generation's statuses and errors).
// The watcher is hypertk-luaconf's: it follows the files of the plan and the helpers they required, on the compositor's event loop (its fd and a debounce timer), gated by misc:disable_autoreload; `hyperctl reload` always reloads. A reload started by the watcher keeps the runtime values except those spec 3.3 drops; `IConfigManager::reload` (`hyperctl reload`) drops every runtime value.
// Errors go to the log, `hyperctl configerrors` (`file:line: message`), `j/configfiles`, the error overlay and one notification per failing file and generation.
// At startup a comments-only skeleton main file is written when neither the main file nor its module directory exists, outside safe mode, without HYPERDE_CONFIG_DIR or an explicit file.
// There are no plugin members (docs/SKELETON.md section 4.8).
// The option values and the device configs are ordered maps (iteration order is visible in the deprecation notices).
// The runtime-error notification says "config".
// The emergency binds are registered directly: SUPER + Q runs the first installed terminal of the same list through /bin/sh, SUPER + R runs hyperwm-run, SUPER + M exits, and the hyperwm-run window rule. They stay until the next load, also when the bind list is re-applied at run time.
// The runtime layer (crate::config::runtime) holds values set at run time above the files (`hyperctl keyword`, `hyperctl eval`, Lua callbacks); it is never written to a file. Its API is the section "Runtime layer" below.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use hypertk_gvariant::{Variant, VariantType};
use hypertk_luaconf::paths::{Locations, Program};
use hypertk_luaconf::plan::{LayerKind, Plan};
use hypertk_luaconf::report::ConfigError;
use hypertk_luaconf::stage::{FileStatus, Generation, Origin};
use hypertk_luaconf::watch::{Debounce, Watcher};
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::luaconf;
use hyperwm_config::macros::STRVAL_EMPTY;
use hyperwm_config::schema::classic::{self, Keyword};
use hyperwm_config::schema::lists::{ListKey, list_key};
use hyperwm_config::shared::types::{Integer, Vec2};
use hyperwm_config::values::config_values::{CONFIG_DEVICE_VALUE_NAMES, IValue, config_values};
use hyperwm_lua::{DeferredAction, LoadError};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Pinned, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{EventSource, FdMask};

use super::lists::{self, ListEntry, make_dispatcher_bind};
use super::runtime::{
    RuntimeEntryId, RuntimeLayer, RuntimeListEntry, RuntimeListOp, RuntimeOption, RuntimeSource,
    RuntimeValueInfo, entry_matches,
};
use super::typed_values::{
    ConfigBool, IConfigValue, from_generic_value, table_pairs, unwrap_variant,
};
use crate::compositor::G_COMPOSITOR;
use crate::config::config_manager::{ConfigManagerType, ConfigOptionReply, IConfigManager};
use crate::config::config_value::{ConfigSlotRef, ConfigValue};
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::config::supplementary::executor::executor::{ExecRequest, executor};
use crate::config::supplementary::jeremy::jeremy;
use crate::config::supplementary::prop_refresher::prop_refresher::{REFRESH_ALL, refresher};
use crate::desktop::rule::engine::rule_engine;
use crate::desktop::rule::layer_rule::layer_rule::LayerRule;
use crate::desktop::rule::rule::{IRule, match_prop_from_string};
use crate::desktop::rule::window_rule::window_rule::WindowRule;
use crate::desktop::rule::window_rule::window_rule_effect_container::{
    WINDOW_RULE_EFFECT_FLOAT, WINDOW_RULE_EFFECT_MOVE,
};
use crate::error_overlay::overlay::{colors, overlay as error_overlay};
use crate::event::event_bus::bus;
use crate::keybinds::manager::mgr as keybinds_mgr;
use crate::macros::ISDEBUG;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use crate::notification::notification_overlay::overlay as notification_overlay;
use crate::shared_defs::Icons;
use crate::{log, rassert};

thread_local! {
    static CURRENT: RefCell<Wp<LuaConfigManager>> = const { RefCell::new(Wp::null()) };
}

/// The skeleton main file written at the first start (spec 1.5).
pub const SKELETON: &str = "\
-- hyperwm.lua: your HyperWM settings (docs/CONFIG.md). The settings
-- application writes into this file.
--
-- Priority, highest first: the modules in hyperwm.lua.d/ next to this file
-- (an earlier name wins: 00-x.lua beats 10-y.lua beats 99-z.lua), then this
-- file, then the packaged defaults in the defaults directory
-- (HyperDE/defaults/hyperwm.lua under the system's data directory), then
-- the built-in values. What the settings application must not change
-- belongs in a module.
--
-- Set only what you want to change, for example:
--   hyperwm.config{ general = { gaps_in = 4 } }
--   hyperwm.bind{ keys = \"SUPER + Return\", dispatcher = \"exec\", arg = \"foot\" }
-- Shared code for the modules belongs in hyperwm.lua.d/lib/.
";

/// The key of an option in the manager's map.
pub fn config_value_name(s: &str) -> String {
    s.replace(':', ".").replace('-', "_")
}

fn normalize_device_name(dev: &str) -> String {
    dev.replace(' ', "-")
}

/// The `file:line` (or `file`) of an origin, as source infos and errors
/// write it.
pub fn origin_text(origin: &Origin) -> String {
    match origin.line {
        Some(line) => format!("{}:{line}", origin.file.display()),
        None => origin.file.display().to_string(),
    }
}

/// An error line (`file:line: message`, `file: message` or `message`) as a
/// structured error: the part before the first `": "` counts as the
/// position when it is an absolute path, with an optional line number.
pub fn parse_error_text(text: &str) -> ConfigError {
    if let Some((position, message)) = text.split_once(": ") {
        if position.starts_with('/') {
            let (file, line) = match position.rsplit_once(':') {
                Some((file, line)) if line.parse::<u32>().is_ok() => {
                    (file, line.parse::<u32>().ok())
                }
                _ => (position, None),
            };
            return ConfigError {
                file: Some(PathBuf::from(file)),
                line,
                message: message.to_string(),
            };
        }
    }
    ConfigError {
        file: None,
        line: None,
        message: text.to_string(),
    }
}

/// What started a load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadKind {
    /// The first load, or a reload after a full reset.
    Initial,
    /// The watcher (or `reload_config`): the runtime values stay except
    /// those of changed keys and lists and the entries with a Lua function.
    Watcher,
    /// `hyperctl reload`: every runtime value is dropped.
    Explicit,
}

/// One option: its typed value and the table's value.
struct OptionEntry {
    value: Up<dyn IConfigValue>,
    generic: Sp<dyn IValue>,
}

/// The value the files give an option: the value as the option's type
/// parses it and the `file:line` that set it.
#[derive(Clone, Debug)]
struct FileValue {
    value: Variant,
    source_info: String,
}

/// The configuration of one input device: its values and their set-by-user flags.
pub struct DeviceConfig {
    pub values: BTreeMap<String, Up<dyn IConfigValue>>,
}

impl DeviceConfig {
    /// Every device value with its generic default.
    pub fn new() -> Self {
        let mut values: BTreeMap<String, Up<dyn IConfigValue>> = BTreeMap::new();
        let all = config_values();
        for val_raw in CONFIG_DEVICE_VALUE_NAMES {
            let generic = all.iter().find(|g| g.name() == *val_raw);
            rassert!(
                generic.is_some(),
                "device value has no generic counterpart, what the fuck happened?"
            );
            let generic = generic.expect("checked above");

            let val_key = config_value_name(val_raw);
            let val_device = match val_key.rfind('.') {
                Some(i) => val_key[i + 1..].to_string(),
                None => val_key.clone(),
            };

            if values.contains_key(&val_device) {
                continue; // some are duped
            }

            values.insert(val_device, from_generic_value(generic));
        }

        // emplace the special keybinds one
        values.insert(
            "keybinds".into(),
            upcast!(
                hyperwm_utils::memory::make_unique(ConfigBool::new(true)),
                dyn IConfigValue
            ),
        );
        Self { values }
    }
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// The configuration manager on the Lua files.
pub struct LuaConfigManager {
    self_: Mut<Wp<LuaConfigManager>>,
    options: Mut<BTreeMap<String, OptionEntry>>,
    pub(crate) device_configs: Mut<BTreeMap<String, DeviceConfig>>,
    errors: Mut<Vec<String>>,
    config_paths: Mut<Vec<String>>,
    extra_deprecations: Mut<Vec<(String, String)>>,
    last_config_verification_was_successful: Mut<bool>,
    is_first_launch: Mut<bool>,
    manual_crash_initiated: Mut<bool>,
    is_parsing_config: Mut<bool>,
    main_config_path: Mut<String>,
    /// The options the committed generation sets, by map key.
    file_values: Mut<BTreeMap<String, FileValue>>,
    /// The committed generation's assembled lists, by list key.
    file_lists: Mut<BTreeMap<&'static str, Vec<ListEntry>>>,
    /// named window/layer rules for merge-on-redeclaration
    pub(crate) named_window_rules: Mut<BTreeMap<String, Sp<WindowRule>>>,
    pub(crate) named_layer_rules: Mut<BTreeMap<String, Sp<LayerRule>>>,
    reload_count: Cell<u64>,
    /// The runtime layer (see the file header).
    runtime: Mut<RuntimeLayer>,
    /// The errors of runtime values (`hyperctl keyword`, Lua code after the
    /// load), kept until an explicit reload; `get_errors` lists them after
    /// the load's errors.
    runtime_errors: Mut<Vec<String>>,
    /// While set, `add_error` collects here (a list re-applied at run time).
    error_capture: Mut<Option<Vec<String>>>,
    /// The window and layer rules the lists registered, so that the rule
    /// lists can be re-applied without touching other rules.
    pub(crate) config_rules: Mut<Vec<Sp<dyn IRule>>>,
    /// Whether the last load tripped the emergency mode (its binds are
    /// registered again when the bind list is re-applied at run time).
    emergency_binds: Cell<bool>,
    /// The committed generation.
    generation: RefCell<Option<Generation>>,
    /// The plan of the committed generation.
    plan: RefCell<Option<Plan>>,
    /// The locations of the last load.
    locations: RefCell<Option<Locations>>,
    /// The watcher of the files (created after the first load).
    watcher: RefCell<Option<Watcher>>,
    /// The watcher's fd and debounce timer on the compositor's loop.
    watch_sources: RefCell<Vec<EventSource>>,
    /// A load that had to wait (Lua code was running), and its kind.
    pending_reload: Cell<Option<ReloadKind>>,
    /// The `exec` entries with `when = "reload"` of the load in progress,
    /// spawned after its commit (spec 3.4).
    reload_execs: Mut<Vec<ExecRequest>>,
}

impl Object for LuaConfigManager {}
hyperwm_utils::impl_castable!(LuaConfigManager: dyn IConfigManager);

impl Drop for LuaConfigManager {
    fn drop(&mut self) {
        for source in self.watch_sources.take() {
            source.remove();
        }
    }
}

impl LuaConfigManager {
    /// Creates the manager as a unique pointer (the event sources capture
    /// the manager's handle).
    pub fn create() -> Up<LuaConfigManager> {
        let mgr = make_unique_cyclic(LuaConfigManager::new);
        CURRENT.with(|c| *c.borrow_mut() = mgr.downgrade());
        mgr
    }

    /// The manager created last on this thread, while it lives (`config_manager::mgr()`).
    pub fn current() -> Option<Pinned<LuaConfigManager>> {
        CURRENT.with(|c| c.borrow().try_pin())
    }

    /// Creates a new instance.
    pub fn new(this: &Wp<LuaConfigManager>) -> Self {
        let main_config_path = jeremy::get_main_config_path()
            .map(|p| p.path)
            .unwrap_or_default();

        let mut options_map: BTreeMap<String, OptionEntry> = BTreeMap::new();
        // The options of the main table, then the desktop options and HyperWM's own
        // (hyperwm_config::values::hyperwm_values; fleet Desktop).
        for v in crate::config::values::hyperwm_values::all_config_values() {
            options_map.insert(
                config_value_name(v.name()),
                OptionEntry {
                    value: from_generic_value(&v),
                    generic: v.clone(),
                },
            );
        }

        Self {
            self_: Mut::new(this.clone()),
            options: Mut::new(options_map),
            device_configs: Mut::new(BTreeMap::new()),
            errors: Mut::new(Vec::new()),
            config_paths: Mut::new(Vec::new()),
            extra_deprecations: Mut::new(Vec::new()),
            last_config_verification_was_successful: Mut::new(true),
            is_first_launch: Mut::new(true),
            manual_crash_initiated: Mut::new(false),
            is_parsing_config: Mut::new(false),
            main_config_path: Mut::new(main_config_path),
            file_values: Mut::new(BTreeMap::new()),
            file_lists: Mut::new(BTreeMap::new()),
            named_window_rules: Mut::new(BTreeMap::new()),
            named_layer_rules: Mut::new(BTreeMap::new()),
            reload_count: Cell::new(0),
            runtime: Mut::new(RuntimeLayer::default()),
            runtime_errors: Mut::new(Vec::new()),
            error_capture: Mut::new(None),
            config_rules: Mut::new(Vec::new()),
            emergency_binds: Cell::new(false),
            generation: RefCell::new(None),
            plan: RefCell::new(None),
            locations: RefCell::new(None),
            watcher: RefCell::new(None),
            watch_sources: RefCell::new(Vec::new()),
            pending_reload: Cell::new(None),
            reload_execs: Mut::new(Vec::new()),
        }
    }

    /// How many loads ran (for tests).
    pub fn reload_count(&self) -> u64 {
        self.reload_count.get()
    }

    /// The committed generation (`None` before the first load).
    pub fn generation(&self) -> Option<Generation> {
        self.generation.borrow().clone()
    }

    /// The plan of the committed generation.
    pub fn plan(&self) -> Option<Plan> {
        self.plan.borrow().clone()
    }

    /// The locations of the last load.
    pub fn locations(&self) -> Option<Locations> {
        self.locations.borrow().clone()
    }

    /// Whether the watcher reloads on changes (`!misc:disable_autoreload`).
    pub fn autoreload(&self) -> bool {
        let p = ConfigValue::<Integer>::new("misc:disable_autoreload");
        !(p.good() && p.get() != 0)
    }

    /// The entries the committed generation gives a list key (`binds`,
    /// `window-rules` ...).
    pub fn file_entries(&self, list: &str) -> Vec<ListEntry> {
        self.file_lists
            .with(|l| l.get(list).cloned())
            .unwrap_or_default()
    }

    /// The `file:line` that set an option in the committed generation.
    pub fn option_source(&self, name: &str) -> Option<String> {
        let key = config_value_name(name.trim());
        self.file_values
            .with(|v| v.get(&key).map(|f| f.source_info.clone()))
    }

    pub fn add_error(&self, s: String) {
        let captured = self.error_capture.with_mut(|c| match c {
            Some(c) => {
                c.push(s.clone());
                true
            }
            None => false,
        });
        if captured {
            return;
        }
        if self.is_parsing_config.get() {
            self.errors.push(s);
            return;
        }

        // pop a notification
        if let Some(overlay) = notification_overlay().try_pin() {
            overlay.add_notification(
                &format!("Runtime error in config:\n{s}"),
                &ColorRgba::from_hex(0),
                5000.0,
                Icons::Warning,
                13.0,
            );
        }
    }

    pub fn is_first_launch(&self) -> bool {
        self.is_first_launch.get()
    }

    /// Returns whether it is dynamic parse.
    pub fn is_dynamic_parse(&self) -> bool {
        !self.is_parsing_config.get()
    }

    /// Adds or replaces a typed value under a map key (tests write the value
    /// map directly); the option has no table value.
    pub fn insert_value(&self, name: &str, value: Up<dyn IConfigValue>) {
        let old = self.options.with_mut(|o| {
            o.insert(
                name.to_string(),
                OptionEntry {
                    value,
                    generic: Sp::null(),
                },
            )
        });
        drop(old);
    }

    /// The typed value of an option by its map key.
    pub fn with_option<R>(&self, key: &str, f: impl FnOnce(&dyn IConfigValue) -> R) -> Option<R> {
        self.options.with(|o| o.get(key).map(|e| f(&*e.value)))
    }

    /// The device value `field` of `dev`.
    fn find_device_value<R>(
        &self,
        dev: &str,
        field: &str,
        f: impl FnOnce(&dyn IConfigValue) -> R,
    ) -> Option<R> {
        self.device_configs.with(|d| {
            d.get(dev)
                .and_then(|c| c.values.get(field))
                .map(|v| f(&**v))
        })
    }

    /// Converts an option's classic value text to the value the option
    /// stores, checked by the option's own parser (on a scratch copy, when
    /// a manager exists). The error is the option's parse error.
    pub fn check_option_text(classic_name: &str, text: &str) -> Result<Variant, String> {
        let key = classic::schema_key_of(classic_name)
            .ok_or_else(|| format!("unknown option {classic_name:?}"))?;
        let gv = classic::option_value_text(key, text)?;
        let ty = VariantType::new(key.gvariant_type.unwrap_or("s")).ok();
        let variant = Variant::parse(&gv, ty.as_ref()).map_err(|e| e.to_string())?;
        if let Some(mgr) = Self::current() {
            let map_key = config_value_name(classic_name);
            let scratch = mgr.options.with(|o| {
                o.get(&map_key)
                    .filter(|e| e.generic.valid())
                    .map(|e| from_generic_value(&e.generic))
            });
            if let Some(scratch) = scratch {
                let err = scratch.parse(&variant);
                if !err.is_ok() {
                    return Err(err.message);
                }
            }
        }
        Ok(variant)
    }

    /// Applies the options: the runtime value, else the files' value, else
    /// the built-in.
    fn read_options(&self) {
        let keys: Vec<String> = self.options.with(|o| o.keys().cloned().collect());
        for key in keys {
            // a runtime value wins over the files' (see the file header); one
            // that does not apply is an error, and the files' value applies
            if let Some(rt) = self.runtime.with(|r| r.option(&key).cloned()) {
                let err = self.with_option(&key, |v| v.parse(&rt.value));
                match err.filter(|e| !e.is_ok()) {
                    None => continue,
                    Some(err) => {
                        self.add_error(format!(
                            "runtime {}: error setting '{}': {}",
                            rt.name, key, err.message
                        ));
                        self.with_option(&key, |v| {
                            IConfigValue::reset(v);
                            v.reset_set_by_user();
                        });
                    }
                }
            }
            let Some(file) = self.file_values.with(|v| v.get(&key).cloned()) else {
                continue;
            };
            let err = self.with_option(&key, |v| v.parse(&file.value));
            if let Some(err) = err.filter(|e| !e.is_ok()) {
                self.add_error(format!(
                    "{}: error setting '{}': {}",
                    file.source_info, key, err.message
                ));
            }
        }
    }

    /// Converts a settled generation to the file layer (options and lists)
    /// and returns the conversion errors (`file:line: ...`).
    fn set_file_layer(&self, generation: &Generation) -> Vec<String> {
        let mut errors = Vec::new();
        let mut values = BTreeMap::new();
        for (key, resolved) in generation.scalars() {
            let at = origin_text(&resolved.origin);
            let Some(classic_name) = luaconf::classic_name(&key) else {
                errors.push(format!("{at}: unknown config key '{key}'"));
                continue;
            };
            let converted = crate::lua::host::option_text(&resolved.value)
                .and_then(|text| Self::check_option_text(classic_name, &text));
            match converted {
                Ok(value) => {
                    values.insert(
                        config_value_name(classic_name),
                        FileValue {
                            value,
                            source_info: at,
                        },
                    );
                }
                Err(e) => errors.push(format!("{at}: error setting '{key}': {e}")),
            }
        }

        let entry_type = VariantType::new("a{sv}").ok();
        let mut lists_map: BTreeMap<&'static str, Vec<ListEntry>> = BTreeMap::new();
        for spec in luaconf::list_specs() {
            let Some(key) = luaconf::list_key_of(spec.name) else {
                continue;
            };
            let mut entries = Vec::new();
            for assembled in generation.assemble(&spec) {
                let at = origin_text(&assembled.entry.origin);
                let converted = crate::lua::host::entry_texts(spec.name, &assembled.entry.fields)
                    .and_then(|texts| classic::entry_text(key, &texts))
                    .and_then(|text| {
                        Variant::parse(&text, entry_type.as_ref()).map_err(|e| e.to_string())
                    });
                match converted {
                    Ok(v) => entries.push(ListEntry {
                        source_info: at,
                        fields: table_pairs(unwrap_variant(&v))
                            .into_iter()
                            .map(|(k, x)| (k, x.clone()))
                            .collect(),
                    }),
                    Err(e) => errors.push(format!("{at}: {}: {e}", spec.name)),
                }
            }
            lists_map.insert(key.key, entries);
        }

        self.file_values.set(values);
        self.file_lists.set(lists_map);
        errors
    }

    // --- loading ---------------------------------------------------------------

    /// Reads the configuration anew keeping the runtime values that spec
    /// 3.3 keeps: the reload of the watcher. `IConfigManager::reload` is
    /// the explicit reload, which drops every runtime value first.
    pub fn reload_config(&self) {
        let kind = if self.generation.borrow().is_some() {
            ReloadKind::Watcher
        } else {
            ReloadKind::Initial
        };
        self.load(kind);
    }

    /// Loads one generation (the file header).
    pub fn load(&self, kind: ReloadKind) {
        let engine = crate::lua::engine();
        if engine.is_running() {
            // A reload requested from Lua code (a callback, eval): it runs
            // once that code returned.
            self.defer_load(kind);
            return;
        }

        let locations = jeremy::locations();
        let previous = self.generation.borrow().clone();
        let (plan, mut pending, mut early_errors) = match &locations {
            Ok(loc) => {
                let plan = luaconf::hyperwm_plan(loc, jeremy::main_override().as_deref());
                match engine.evaluate(&plan, previous.as_ref()) {
                    Ok(p) => (Some(plan), Some(p), Vec::new()),
                    Err(LoadError::Busy) => {
                        self.defer_load(kind);
                        return;
                    }
                    Err(LoadError::Internal(m)) => {
                        // The previous generation stays live.
                        self.keep_previous_generation(m);
                        return;
                    }
                }
            }
            // Without a previous generation the built-ins apply (and the
            // error is listed); a reload keeps the live generation, its Lua
            // state and its watcher, so that nothing is half replaced.
            Err(e) if previous.is_some() => {
                self.keep_previous_generation(e.clone());
                return;
            }
            Err(e) => {
                log!(Err, "[cfg] {}", e);
                (None, None, vec![e.clone()])
            }
        };

        // From here on the generation is committed.
        bus().events.config.pre_reload.emit(());

        let state = jeremy::get_main_config_path();
        let main_path = match &state {
            Ok(s) => s.path.clone(),
            Err(_) => self.main_config_path.get(),
        };
        self.main_config_path.set(main_path);

        let generation = match &pending {
            Some(p) => p.generation.clone(),
            None => Generation {
                id: previous.as_ref().map_or(1, |g| g.id + 1),
                program: Program::HyperWm,
                files: Vec::new(),
                records: Vec::new(),
                failed_required: Vec::new(),
                errors: Vec::new(),
            },
        };

        // The runtime layer (spec 3.3).
        match kind {
            ReloadKind::Explicit => {
                // every runtime value goes; the entries with a Lua function
                // are listed as at every reload
                early_errors.extend(self.drop_lua_function_entries());
                self.runtime.with_mut(|r| r.drop_source(None));
                self.runtime_errors.clear();
            }
            ReloadKind::Watcher | ReloadKind::Initial => {
                early_errors.extend(self.apply_drop_rules(previous.as_ref(), &generation));
            }
        }

        self.is_parsing_config.set(true);
        self.reload_count.set(self.reload_count.get() + 1);

        // phase 2: reset and load.
        animation_tree().pin().reset();
        workspace_rule_mgr().pin().clear();
        monitor_rule_mgr().pin().clear();
        rule_engine().clear_all_rules();
        let old_config_rules = self.config_rules.take();
        drop(old_config_rules);
        trackpad_gestures().pin().clear_gestures();
        self.clear_deprecations();
        let old_window_rules = self.named_window_rules.take();
        drop(old_window_rules);
        let old_layer_rules = self.named_layer_rules.take();
        drop(old_layer_rules);
        self.errors.clear();
        let old_devices = self.device_configs.take();
        drop(old_devices);

        if let Some(kb) = keybinds_mgr().try_pin() {
            kb.clear_binds();
        }

        self.options.with(|o| {
            for e in o.values() {
                IConfigValue::reset(&*e.value);
                e.value.reset_set_by_user();
            }
        });

        for e in &generation.errors {
            self.errors.push(e.to_string());
        }
        for e in early_errors {
            self.errors.push(e);
        }
        if let (Some(plan), Ok(loc)) = (&plan, &locations) {
            // In a HyperDE session HyperDE's packaged defaults stand in for
            // HyperWM's own (luaconf::hyperwm_plan).
            if !plan
                .files
                .iter()
                .any(|f| matches!(f.kind, LayerKind::Defaults | LayerKind::ModeDefaults))
            {
                self.errors.push(format!(
                    "{}: the packaged defaults are missing; the built-in values apply",
                    loc.defaults_dir
                        .join(Program::HyperWm.file_name())
                        .display()
                ));
            }
        }

        for e in self.set_file_layer(&generation) {
            self.errors.push(e);
        }

        self.config_paths.clear();
        if let Some(plan) = &plan {
            for f in &plan.files {
                self.config_paths
                    .push(f.path.to_string_lossy().into_owned());
            }
        }

        self.read_options();
        self.reload_execs.clear();
        lists::load_lists(self);

        // the commit: the new state goes live, the queued actions run
        if let Some(p) = pending.take() {
            let loaded = engine.commit(p);
            let deferred: Vec<_> = loaded
                .deferred
                .into_iter()
                .filter(|d| match &d.action {
                    DeferredAction::Dispatch { name, arg } => {
                        let reload = crate::lua::host::is_reload(name, arg);
                        if reload {
                            self.errors.push(format!(
                                "{}: hyperwm.dispatch: a file cannot reload the configuration while it loads",
                                origin_text(&d.origin)
                            ));
                        }
                        !reload
                    }
                    DeferredAction::Call { .. } => true,
                })
                .collect();
            for e in engine.run_deferred(&deferred) {
                self.errors.push(e);
            }
        }
        // the exec entries of `when = "reload"` run once the generation is live
        for request in self.reload_execs.take() {
            executor().pin().spawn_request(&request);
        }

        *self.generation.borrow_mut() = Some(generation);
        *self.plan.borrow_mut() = plan;
        *self.locations.borrow_mut() = locations.ok();

        self.last_config_verification_was_successful
            .set(self.errors.is_empty());

        self.post_config_reload();
        self.update_watcher();

        self.is_parsing_config.set(false);
        self.is_first_launch.set(false);
    }

    /// A load that cannot build a generation (an internal failure of the
    /// engine; on a reload, also locations that cannot be resolved): the
    /// previous generation stays live and the error is listed with its
    /// errors until the next load, and notified.
    fn keep_previous_generation(&self, message: String) {
        log!(Err, "[cfg] {}", message);
        if !self.errors.with(|e| e.contains(&message)) {
            self.errors.push(message.clone());
        }
        self.last_config_verification_was_successful.set(false);
        self.update_error_overlay(self.emergency_binds.get());
        self.add_error(message);
    }

    /// Drops the runtime list entries that run a Lua function (spec 3.3:
    /// at every reload, because the state that keeps the function is
    /// replaced) and returns their `dropped at reload: ...` lines.
    fn drop_lua_function_entries(&self) -> Vec<String> {
        let mut messages = Vec::new();
        self.runtime.with_mut(|r| {
            r.list_ops.retain(|e| {
                if e.uses_lua_function() {
                    messages.push(format!(
                        "dropped at reload: {} used a Lua function from {}",
                        e.describe(),
                        e.source.name()
                    ));
                    return false;
                }
                true
            });
        });
        messages
    }

    /// Queues an `exec` entry with `when = "reload"` of the load in
    /// progress; it is spawned after the commit.
    pub(crate) fn queue_reload_exec(&self, request: ExecRequest) {
        self.reload_execs.push(request);
    }

    /// Runs a load once the Lua code that is running returned.
    fn defer_load(&self, kind: ReloadKind) {
        let merged = match (self.pending_reload.get(), kind) {
            (Some(ReloadKind::Explicit), _) | (_, ReloadKind::Explicit) => ReloadKind::Explicit,
            (Some(ReloadKind::Initial), _) | (_, ReloadKind::Initial) => ReloadKind::Initial,
            _ => ReloadKind::Watcher,
        };
        let already = self.pending_reload.replace(Some(merged)).is_some();
        if already || !G_EVENT_LOOP_MANAGER.valid() {
            return;
        }
        let this = self.self_.get();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            if let Some(this) = this.try_pin() {
                this.run_pending_load();
            }
        });
    }

    /// Runs the load a [`Self::defer_load`] postponed, if any (the event
    /// loop calls it; tests call it directly).
    pub fn run_pending_load(&self) -> bool {
        match self.pending_reload.take() {
            Some(kind) => {
                self.load(kind);
                true
            }
            None => false,
        }
    }

    /// The runtime drop rules of a reload that keeps the runtime layer
    /// (spec 3.3): the entries with a Lua function always go (reported);
    /// with a previous generation, the values of the keys and the
    /// operations of the lists whose file values changed go.
    fn apply_drop_rules(&self, previous: Option<&Generation>, next: &Generation) -> Vec<String> {
        let messages = self.drop_lua_function_entries();
        let Some(previous) = previous else {
            return messages;
        };
        let changed_keys: BTreeSet<String> = next
            .changed_keys(previous)
            .iter()
            .filter_map(|k| luaconf::classic_name(k).map(config_value_name))
            .collect();
        let changed_lists: BTreeSet<&'static str> = next
            .changed_lists(previous, &luaconf::list_specs())
            .iter()
            .filter_map(|l| luaconf::list_key_of(l).map(|k| k.key))
            .collect();
        self.runtime.with_mut(|r| {
            for m in r.options.values_mut() {
                m.retain(|key, _| !changed_keys.contains(key));
            }
            r.list_ops.retain(|e| !changed_lists.contains(e.list.key));
        });
        messages
    }

    // --- watching ---------------------------------------------------------------

    /// Points the watcher at the committed generation's files (it is made
    /// at the first call) and applies misc:disable_autoreload.
    fn update_watcher(&self) {
        let set = {
            let plan = self.plan.borrow();
            let generation = self.generation.borrow();
            match (plan.as_ref(), generation.as_ref()) {
                (Some(p), Some(g)) => p.watch_set(&g.required_paths()),
                _ => return,
            }
        };
        let enabled = self.autoreload();
        let mut created = false;
        {
            let mut watcher = self.watcher.borrow_mut();
            match watcher.as_mut() {
                Some(w) => {
                    if let Err(e) = w.update(&set) {
                        log!(Err, "[cfg] cannot watch the configuration files: {}", e);
                    }
                }
                None => match Watcher::new(&set, Debounce::default()) {
                    Ok(w) => {
                        *watcher = Some(w);
                        created = true;
                    }
                    Err(e) => {
                        log!(Err, "[cfg] cannot watch the configuration files: {}", e);
                        return;
                    }
                },
            }
            if let Some(w) = watcher.as_mut() {
                w.set_enabled(enabled);
            }
        }
        if created || self.watch_sources.borrow().is_empty() {
            self.register_watch_sources();
        }
    }

    /// Applies misc:disable_autoreload to the watcher (the refresh of the
    /// option calls it).
    pub fn update_autoreload(&self) {
        let enabled = self.autoreload();
        if let Some(w) = self.watcher.borrow_mut().as_mut() {
            w.set_enabled(enabled);
        }
    }

    /// Registers the watcher's fd and its debounce timer on the
    /// compositor's loop; nothing happens without one (tests poll with
    /// [`Self::poll_watcher`]).
    fn register_watch_sources(&self) {
        if !self.watch_sources.borrow().is_empty() || !G_COMPOSITOR.valid() {
            return;
        }
        let Some(event_loop) = G_COMPOSITOR.pin().wl_event_loop.get() else {
            return;
        };
        let watcher = self.watcher.borrow();
        let Some(w) = watcher.as_ref() else {
            return;
        };

        let this = self.self_.get();
        let timer = match event_loop.add_timer(move || {
            if let Some(this) = this.try_pin() {
                this.poll_watcher(Instant::now());
            }
            0
        }) {
            Ok(t) => t,
            Err(e) => {
                log!(Err, "[cfg] cannot watch the configuration files: {}", e);
                return;
            }
        };
        let this = self.self_.get();
        let fd = event_loop.add_fd(w.fd(), FdMask::READABLE, move |_fd, _mask| {
            if let Some(this) = this.try_pin() {
                this.poll_watcher(Instant::now());
            }
            0
        });
        match fd {
            Ok(fd) => {
                let mut sources = self.watch_sources.borrow_mut();
                sources.push(timer);
                sources.push(fd);
            }
            Err(e) => {
                timer.remove();
                log!(Err, "[cfg] cannot watch the configuration files: {}", e);
            }
        }
    }

    /// Reads the watcher's events and reloads when its debounce ended;
    /// returns whether it reloaded. The event loop calls it (fd readable,
    /// timer); tests call it directly. The timer is re-armed for the next
    /// deadline.
    pub fn poll_watcher(&self, now: Instant) -> bool {
        let (trigger, deadline) = {
            let mut watcher = self.watcher.borrow_mut();
            let Some(w) = watcher.as_mut() else {
                return false;
            };
            if let Err(e) = w.on_readable(now) {
                log!(Err, "[cfg] the configuration watcher failed: {}", e);
            }
            let trigger = w.poll(now);
            (trigger, w.deadline())
        };
        if let Some(timer) = self.watch_sources.borrow().first() {
            let ms = deadline.map_or(0, |d| {
                let left = d.saturating_duration_since(Instant::now());
                i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1)
            });
            let _ = timer.timer_update(ms);
        }
        let Some(trigger) = trigger else {
            return false;
        };
        log!(
            Debug,
            "[cfg] {} changed, reloading",
            trigger
                .changed
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        self.reload_config();
        true
    }

    /// The paths the watcher follows (tests): the watch set of the
    /// committed generation.
    pub fn watch_set(&self) -> Option<hypertk_luaconf::watch::WatchSet> {
        let plan = self.plan.borrow();
        let generation = self.generation.borrow();
        Some(
            plan.as_ref()?
                .watch_set(&generation.as_ref()?.required_paths()),
        )
    }

    /// Writes the comments-only skeleton main file when spec 1.5 says so;
    /// returns whether it wrote one.
    pub fn write_skeleton(locations: &Locations, main_override: Option<&Path>) -> bool {
        if locations.safe_mode || locations.config_dir_overridden || main_override.is_some() {
            return false;
        }
        let main = locations.main_file(Program::HyperWm);
        let module_dir = locations
            .config_dir
            .join(Program::HyperWm.module_dir_name());
        if main.symlink_metadata().is_ok() || module_dir.symlink_metadata().is_ok() {
            return false;
        }
        match hypertk_luaconf::write::create_exclusive(&main, SKELETON.as_bytes()) {
            Ok(written) => {
                if written {
                    log!(Info, "[cfg] wrote the skeleton {}", main.display());
                }
                written
            }
            Err(e) => {
                log!(
                    Err,
                    "[cfg] cannot write the skeleton {}: {:?}",
                    main.display(),
                    e
                );
                false
            }
        }
    }

    fn post_config_reload(&self) {
        let psuppresserrors = ConfigValue::<Integer>::new("debug:suppress_errors");
        let pxwayland = ConfigValue::<Integer>::new("xwayland:enabled");
        let pmanualcrash = ConfigValue::<Integer>::new("debug:manual_crash");
        let penablestdout = ConfigValue::<Integer>::new("debug:enable_stdout_logs");

        for w in crate::desktop::state::window_state::window_state().windows() {
            w.presentation().uncache_decorations();
        }

        let kb = keybinds_mgr().try_pin();
        let emergency_mode_tripped =
            !self.errors.is_empty() && kb.as_ref().is_some_and(|k| k.registry().empty());
        drop(kb);

        self.emergency_binds.set(emergency_mode_tripped);
        if emergency_mode_tripped {
            self.register_emergency_binds();
        }

        self.update_error_overlay(emergency_mode_tripped);

        // one notification per file that failed in this generation
        if psuppresserrors.get() == 0 {
            self.notify_failed_files();
        }

        // Set the modes for all monitors as we configured them
        // not on first launch because monitors might not exist yet
        // and they'll be taken care of in the new-monitor event
        if !self.is_first_launch.get() {
            // check
            let mgr = monitor_rule_mgr().pin();
            mgr.schedule_reload();
            mgr.ensure_monitor_status();
            mgr.ensure_vrr(None);
        }

        if G_COMPOSITOR.valid() {
            G_COMPOSITOR.pin().wants_xwayland.set(pxwayland.get() != 0);
            // enable/disable xwayland usage
            if !self.is_first_launch.get() && crate::xwayland::xwayland::G_XWAYLAND.valid()
            /* XWayland has to be initialized by CCompositor::initManagers for this to make sense, and it doesn't have to be (e.g. very early plugin load) */
            {
                let prev_enabled_xwayland = crate::xwayland::xwayland::G_XWAYLAND.pin().enabled();
                let wants = G_COMPOSITOR.pin().wants_xwayland.get();
                if wants != prev_enabled_xwayland {
                    crate::xwayland::xwayland::G_XWAYLAND.set(hyperwm_utils::memory::make_unique(
                        crate::xwayland::xwayland::XWayland::new(wants),
                    ));
                }
            }
        }

        if pmanualcrash.get() != 0 && !self.manual_crash_initiated.get() {
            self.manual_crash_initiated.set(true);
            if let Some(overlay) = notification_overlay().try_pin() {
                overlay.add_notification(
                    "Manual crash has been set up. Set debug.manual_crash back to 0 in order to crash the compositor.",
                    &ColorRgba::from_hex(0),
                    5000.0,
                    Icons::Info,
                    13.0,
                );
            }
        } else if self.manual_crash_initiated.get() && pmanualcrash.get() == 0 {
            // cowabunga it is
            if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                renderer.initiate_manual_crash();
            }
        }

        let disable_stdout = penablestdout.get() == 0;
        if disable_stdout && self.is_first_launch.get() {
            let instance = if G_COMPOSITOR.valid() {
                G_COMPOSITOR.pin().instance_path.get()
            } else {
                String::new()
            };
            log!(
                Debug,
                "Disabling stdout logs (debug.enable_stdout_logs = 0). Further logs will be written to {}",
                instance
                    + if ISDEBUG {
                        "/hyperwmd.log"
                    } else {
                        "/hyperwm.log"
                    }
            );
        }

        refresher().pin().schedule_refresh(REFRESH_ALL);

        bus().events.config.reloaded.emit(());
        // The event socket is created at startup; `try_pin()` posts nothing where there is none.
        if let Some(socket) = crate::ipc::s2::s2::sock().try_pin() {
            socket.post_event(crate::ipc::s2::s2::Event {
                event: "configreloaded".to_string(),
                data: String::new(),
            });
        }
    }

    /// Shows the load's errors in the error overlay (with the emergency
    /// notice when the emergency binds are active), or removes it when
    /// there are none or debug:suppress_errors is set. The text is drawn
    /// next frame.
    fn update_error_overlay(&self, emergency_mode_tripped: bool) {
        let psuppresserrors = ConfigValue::<Integer>::new("debug:suppress_errors");
        let errors = self.errors.get();
        if !errors.is_empty() && psuppresserrors.get() == 0 {
            let mut error_str = String::new();

            if emergency_mode_tripped {
                error_str = "⚠ Emergency mode tripped: A config error resulted in no binds being registered. Emergency binds active: SUPER + Q → any known terminal, SUPER + R → hyperwm-run, SUPER + M → Exit\n".to_string();
            }

            error_str += "Your config has errors:\n";

            for e in &errors {
                error_str += &format!("{e}\n");

                if error_str.matches('\n').count() > 15 {
                    error_str += "... more";
                    break;
                }
            }

            if error_str.ends_with('\n') {
                error_str.pop();
            }

            if let Some(overlay) = error_overlay().try_pin() {
                overlay.queue_create_gradient(error_str, &colors::error());
            }
        } else if let Some(overlay) = error_overlay().try_pin() {
            overlay.destroy();
        }
    }

    /// The notification texts of the files that did not settle `Ok` in the
    /// committed generation, one per file.
    pub fn failed_file_notices(&self) -> Vec<String> {
        let generation = self.generation.borrow();
        let Some(generation) = generation.as_ref() else {
            return Vec::new();
        };
        generation
            .files
            .iter()
            .filter_map(|(_, status)| match status {
                FileStatus::Ok => None,
                FileStatus::ReusedLastGood {
                    error,
                    dropped_callbacks,
                } => Some(match dropped_callbacks {
                    0 => format!("{error}; last good settings kept"),
                    1 => format!(
                        "{error}; last good settings kept, 1 Lua callback inactive until fixed"
                    ),
                    n => format!(
                        "{error}; last good settings kept, {n} Lua callbacks inactive until fixed"
                    ),
                }),
                FileStatus::Skipped { error } => Some(format!("{error}; the file was skipped")),
                FileStatus::Refused { error } => Some(error.to_string()),
            })
            .collect()
    }

    fn notify_failed_files(&self) {
        let Some(overlay) = notification_overlay().try_pin() else {
            return;
        };
        for notice in self.failed_file_notices() {
            overlay.add_notification(
                &format!("Config error:\n{notice}"),
                &ColorRgba::from_hex(0),
                8000.0,
                Icons::Warning,
                13.0,
            );
        }
    }

    /// EMERGENCY_PCALL.
    fn register_emergency_binds(&self) {
        self.register_emergency_key_binds();

        let rule = hyperwm_utils::memory::make_shared(WindowRule::new("move-hyperwm-run"));
        if let Some(prop) = match_prop_from_string("class") {
            rule.register_match(prop, "hyperwm-run");
        }
        let _ = rule.add_effect(WINDOW_RULE_EFFECT_MOVE, "20 monitor_h-120");
        let _ = rule.add_effect(WINDOW_RULE_EFFECT_FLOAT, "1");
        rule_engine().register_rule(upcast!(rule, dyn IRule));
    }

    /// Registers the emergency binds again when the last load tripped the
    /// emergency mode: the bind list re-applied at run time (a keyword or
    /// a Lua bind) keeps them until the next load.
    pub(crate) fn restore_emergency_binds(&self) {
        if self.emergency_binds.get() {
            self.register_emergency_key_binds();
        }
    }

    /// The emergency binds themselves (the window rule is not part of the
    /// bind list).
    fn register_emergency_key_binds(&self) {
        let Some(kb) = keybinds_mgr().try_pin() else {
            return;
        };
        let binds = [
            (
                "SUPER + Q",
                "exec",
                "for t in kitty alacritty foot wezterm gnome-terminal xterm; do if command -v \"$t\" >/dev/null 2>&1; then exec \"$t\"; fi; done",
            ),
            ("SUPER + R", "exec", "hyperwm-run"),
            ("SUPER + M", "exit", ""),
        ];
        for (keys, dispatcher, arg) in binds {
            match make_dispatcher_bind(keys, dispatcher, arg, 0, Default::default(), "", "") {
                Ok(bind) => {
                    kb.add_bind(bind);
                }
                Err(e) => log!(Err, "[cfg] emergency bind {}: {}", keys, e),
            }
        }
    }

    /// The text of the user's files of the plan (`hyperctl systeminfo -c`):
    /// each file's path as a comment, then its content.
    fn files_text(&self) -> String {
        let plan = self.plan.borrow();
        let Some(plan) = plan.as_ref() else {
            return String::new();
        };
        let mut out = String::new();
        for f in plan
            .files
            .iter()
            .filter(|f| matches!(f.kind, LayerKind::Main | LayerKind::Module))
        {
            out.push_str(&format!("-- {}\n", f.path.display()));
            match std::fs::read_to_string(&f.path) {
                Ok(text) => out.push_str(&text),
                Err(e) => out.push_str(&format!("-- (cannot read: {e})\n")),
            }
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }
}

impl IConfigManager for LuaConfigManager {
    fn type_(&self) -> ConfigManagerType {
        ConfigManagerType::Lua
    }

    fn init(&self) {
        self.load(ReloadKind::Initial);
    }

    /// An explicit reload (`hyperctl reload`): drops every runtime value
    /// and the errors of runtime values, then loads a new generation.
    fn reload(&self) {
        self.load(ReloadKind::Explicit);
    }

    fn verify(&self) -> String {
        let mut errors = self.errors.get();
        errors.extend(self.runtime_errors.get());
        if errors.is_empty() {
            return "config ok".into();
        }

        errors.join("\n")
    }

    fn get_device_int(&self, dev: &str, field: &str, fb: &str) -> i32 {
        let fallback = config_value_name(fb);
        if let Some(Some(v)) = self.find_device_value(
            &normalize_device_name(dev),
            &config_value_name(field),
            |v| v.set_by_user().then(|| v.as_int()),
        ) {
            return v as i32;
        }
        if !fallback.is_empty() {
            if let Some(v) = self.with_option(&fallback, |v| v.as_int()) {
                return v as i32;
            }
        }
        0
    }

    fn get_device_float(&self, dev: &str, field: &str, fb: &str) -> f32 {
        let fallback = config_value_name(fb);
        if let Some(Some(v)) = self.find_device_value(
            &normalize_device_name(dev),
            &config_value_name(field),
            |v| v.set_by_user().then(|| v.as_float()),
        ) {
            return v;
        }
        if !fallback.is_empty() {
            if let Some(v) = self.with_option(&fallback, |v| v.as_float()) {
                return v;
            }
        }
        0.0
    }

    fn get_device_vec(&self, dev: &str, field: &str, fb: &str) -> Vector2D {
        let fallback = config_value_name(fb);
        let to_vec = |v: Vec2| Vector2D::new(v.x as f64, v.y as f64);
        if let Some(Some(v)) = self.find_device_value(
            &normalize_device_name(dev),
            &config_value_name(field),
            |v| v.set_by_user().then(|| v.as_vec2()),
        ) {
            return to_vec(v);
        }
        if !fallback.is_empty() {
            if let Some(v) = self.with_option(&fallback, |v| v.as_vec2()) {
                return to_vec(v);
            }
        }
        Vector2D::new(0.0, 0.0)
    }

    fn get_device_string(&self, dev: &str, field: &str, fb: &str) -> String {
        let fallback = config_value_name(fb);
        let clean = |s: String| if s == STRVAL_EMPTY { String::new() } else { s };
        if let Some(Some(v)) = self.find_device_value(
            &normalize_device_name(dev),
            &config_value_name(field),
            |v| v.set_by_user().then(|| v.as_string()),
        ) {
            return clean(v);
        }
        if !fallback.is_empty() {
            if let Some(v) = self.with_option(&fallback, |v| v.as_string()) {
                return clean(v);
            }
        }
        String::new()
    }

    fn device_config_explicitly_set(&self, dev: &str, field: &str) -> bool {
        self.find_device_value(
            &normalize_device_name(dev),
            &config_value_name(field),
            |v| v.set_by_user(),
        )
        .unwrap_or(false)
    }

    fn device_config_exists(&self, dev: &str) -> bool {
        self.device_configs
            .with(|d| d.contains_key(&normalize_device_name(dev)))
    }

    fn get_config_value(&self, s: &str) -> ConfigOptionReply {
        let lookup = |key: &str| {
            self.options.with(|o| {
                o.get(key).map(|e| ConfigOptionReply {
                    value: e.generic.clone(),
                    set_by_user: e.value.set_by_user(),
                })
            })
        };

        if let Some(r) = lookup(s) {
            return r;
        }

        lookup(&config_value_name(s)).unwrap_or_default()
    }

    fn get_config_slot(&self, s: &str) -> Option<ConfigSlotRef> {
        let lookup = |key: &str| self.options.with(|o| o.get(key).map(|e| e.value.slot()));
        lookup(s).or_else(|| lookup(&config_value_name(s)))
    }

    fn get_main_config_path(&self) -> String {
        self.main_config_path.get()
    }

    fn current_config_path(&self) -> String {
        self.main_config_path.get()
    }

    fn get_config_string(&self) -> String {
        self.files_text()
    }

    fn get_config_paths(&self) -> Vec<String> {
        self.config_paths.get()
    }

    fn config_loaded(&self) -> bool {
        !(self.is_first_launch.get() || self.is_parsing_config.get())
    }

    fn config_verif_passed(&self) -> bool {
        self.last_config_verification_was_successful.get()
    }

    fn get_errors(&self) -> String {
        let mut errors = self.errors.get();
        errors.extend(self.runtime_errors.get());
        errors.join("\n")
    }

    /// Writes the comments-only skeleton main file (spec 1.5); `path` and
    /// `safe_mode` are those of the caller, the rest comes from the
    /// locations.
    fn generate_default_config(&self, path: &Path, safe_mode: bool) -> Result<(), String> {
        let _ = path;
        if safe_mode {
            return Ok(());
        }
        let locations = jeremy::locations()?;
        Self::write_skeleton(&locations, jeremy::main_override().as_deref());
        Ok(())
    }

    fn warn_deprecated(&self, what: String, why: String) {
        self.extra_deprecations.push((what, why));
    }

    fn clear_deprecations(&self) {
        self.extra_deprecations.clear();
    }

    fn deprecation_notices(&self) -> Vec<String> {
        let mut accum = self.options.with(|o| {
            o.iter()
                .filter(|(_, e)| e.value.set_by_user())
                .filter_map(|(k, e)| e.value.deprecation_notice().map(|n| format!("{k}: {n}")))
                .collect::<Vec<_>>()
        });

        for (what, why) in self.extra_deprecations.get() {
            accum.push(format!("{what}: {why}"));
        }

        accum
    }
}

// --- Runtime layer -------------------------------------------------------------

/// The list key a `keyword reset` name stands for, and which operations of
/// it the name means (`Some(true)`: added entries, `Some(false)`: unbinds,
/// `None`: both).
fn reset_target(name: &str) -> Option<(&'static str, Option<bool>)> {
    Some(match name {
        "unbind" => ("binds", Some(false)),
        "monitor" => ("monitors", None),
        "workspace" => ("workspace-rules", None),
        "windowrule" => ("window-rules", None),
        "layerrule" => ("layer-rules", None),
        "animation" => ("animations", None),
        "bezier" => ("curves", None),
        "gesture" => ("gestures", None),
        "device" => ("devices", None),
        n if classic::is_bind_keyword(n) => ("binds", Some(true)),
        _ => return None,
    })
}

/// The runtime layer's API: values set at run time above the files by
/// `hyperctl keyword` ([`RuntimeSource::Keyword`]), `hyperctl eval`
/// ([`RuntimeSource::Eval`]) and Lua callbacks ([`RuntimeSource::Callback`]);
/// see crate::config::runtime for the precedence. Values are given in the
/// classic text forms and converted with hyperwm-config's schema
/// (`hyperwm_config::schema::classic`), exactly as the files' values, so the
/// layer and the files accept the same values.
///
/// Every change is applied at once: an option's value is stored and the
/// option's refresh flags are scheduled; a list change re-applies that list
/// (and the lists that share its state: curves with animations, window
/// rules with layer rules). A value that does not apply (a bad value, an
/// entry the list loader rejects) is not kept: the call returns the error,
/// and the error is listed by `get_errors` (`hyperctl configerrors`) until
/// the next explicit reload.
impl LuaConfigManager {
    /// Applies a classic keyword as `hyperctl keyword <name> <value>` does:
    /// an option (`general:gaps_in`, `5`), a device option
    /// (`device:<name>:<option>`), a list keyword (`bind` and its flag
    /// variants, `monitor`, `workspace`, `windowrule`, `layerrule`,
    /// `animation`, `bezier`, `gesture`) or `unbind`. Returns the id of the
    /// list operation it made (`None` for an option). An error is recorded
    /// (`get_errors`) and returned.
    pub fn apply_keyword(
        &self,
        source: RuntimeSource,
        name: &str,
        value: &str,
    ) -> Result<Option<RuntimeEntryId>, String> {
        let result = classic::parse_keyword(name, value).and_then(|k| match k {
            Keyword::Option { name, text, .. } => self
                .set_runtime_option_text(source, &name, value, &text)
                .map(|_| None),
            Keyword::Entry { list, fields } => {
                self.add_entry_fields(source, list, fields).map(Some)
            }
            Keyword::Unbind { keys } => self
                .push_list_op(
                    source,
                    list_key("binds").expect("the binds list"),
                    RuntimeListOp::Unbind { keys },
                )
                .map(Some),
        });
        result.map_err(|e| self.runtime_error(e))
    }

    /// Sets an option from its classic name and value text
    /// (`decoration:rounding`, `8`).
    pub fn set_runtime_option(
        &self,
        source: RuntimeSource,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let result = classic::schema_key_of(name)
            .ok_or_else(|| format!("unknown option {name:?}"))
            .and_then(|key| {
                classic::option_value_text(key, value).map_err(|e| format!("{name}: {e}"))
            })
            .and_then(|text| self.set_runtime_option_text(source, name, value, &text));
        result.map_err(|e| self.runtime_error(e))
    }

    /// Adds a runtime entry to a list (`binds`, `monitors`, `window-rules`
    /// ...: the keys of the list layout); `fields` are (field, classic
    /// value) pairs typed by the list's field table. Returns the entry's id.
    pub fn add_runtime_list_entry(
        &self,
        source: RuntimeSource,
        list: &str,
        fields: &[(&str, &str)],
    ) -> Result<RuntimeEntryId, String> {
        let result = list_key(list)
            .ok_or_else(|| format!("unknown list {list:?}"))
            .and_then(|key| {
                let fields = fields
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect();
                self.add_entry_fields(source, key, fields)
            });
        result.map_err(|e| self.runtime_error(e))
    }

    /// Removes the binds of a key string (`MODS, key` or the list form
    /// `SUPER + Q`) that come before this operation, the files' included, until
    /// the operation is dropped. Returns the operation's id.
    pub fn add_runtime_unbind(
        &self,
        source: RuntimeSource,
        keys: &str,
    ) -> Result<RuntimeEntryId, String> {
        let keys = match keys.split_once(',') {
            Some((mods, key)) => classic::classic_keys(mods, key),
            None => Ok(keys.trim().to_string()),
        };
        let result = keys.and_then(|keys| {
            self.push_list_op(
                source,
                list_key("binds").expect("the binds list"),
                RuntimeListOp::Unbind { keys },
            )
        });
        result.map_err(|e| self.runtime_error(e))
    }

    /// Removes the entries of a list (`binds`, `window-rules` ...) before
    /// this operation, the files' included, whose identity has every field
    /// of `identity` (`hyperwm.remove`). Returns the operation's id.
    pub fn add_runtime_remove(
        &self,
        source: RuntimeSource,
        list: &str,
        identity: hypertk_luaconf::stage::Identity,
    ) -> Result<RuntimeEntryId, String> {
        let result = list_key(list)
            .ok_or_else(|| format!("unknown list {list:?}"))
            .and_then(|key| self.push_list_op(source, key, RuntimeListOp::Remove { identity }));
        result.map_err(|e| self.runtime_error(e))
    }

    /// Drops every entry of a list before this operation, the files'
    /// included (`hyperwm.reset_list`). Returns the operation's id.
    pub fn add_runtime_reset(
        &self,
        source: RuntimeSource,
        list: &str,
    ) -> Result<RuntimeEntryId, String> {
        let result = list_key(list)
            .ok_or_else(|| format!("unknown list {list:?}"))
            .and_then(|key| self.push_list_op(source, key, RuntimeListOp::Reset));
        result.map_err(|e| self.runtime_error(e))
    }

    /// Drops one runtime list operation by its id; true when there was one.
    pub fn remove_runtime_entry(&self, id: RuntimeEntryId) -> bool {
        let removed = self.runtime.with_mut(|r| {
            let at = r.list_ops.iter().position(|e| e.id == id)?;
            Some(r.list_ops.remove(at).list.key)
        });
        match removed {
            Some(list) => {
                self.reapply_list(list, None);
                true
            }
            None => false,
        }
    }

    /// Drops the runtime value of an option (`source` `None`: of every
    /// source); the option takes its next effective value at once. True
    /// when there was one.
    pub fn drop_runtime_option(&self, source: Option<RuntimeSource>, name: &str) -> bool {
        let key = config_value_name(name.trim());
        let dropped = self.runtime.with_mut(|r| {
            let mut any = false;
            for (s, m) in r.options.iter_mut() {
                if source.is_none_or(|x| x == *s) {
                    any |= m.remove(&key).is_some();
                }
            }
            any
        });
        if dropped {
            let _ = self.apply_option(&key);
            self.after_option_change(&key);
        }
        dropped
    }

    /// Drops the runtime operations of a list (`source` `None`: of every
    /// source) that match `selector` (crate::config::runtime's
    /// `entry_matches`; empty: all); `adds` limits them to added entries
    /// (`Some(true)`) or unbinds (`Some(false)`). Returns how many were
    /// dropped; the list is re-applied when any was.
    pub fn drop_runtime_entries(
        &self,
        source: Option<RuntimeSource>,
        list: &str,
        selector: &str,
        adds: Option<bool>,
    ) -> usize {
        let before = self.runtime.with(|r| r.list_ops.len());
        self.runtime.with_mut(|r| {
            r.list_ops.retain(|e| {
                let kind = matches!(e.op, RuntimeListOp::Add { .. });
                let hit = e.list.key == list
                    && source.is_none_or(|x| x == e.source)
                    && adds.is_none_or(|a| a == kind)
                    && entry_matches(e, selector);
                !hit
            })
        });
        let dropped = before - self.runtime.with(|r| r.list_ops.len());
        if dropped > 0 {
            self.reapply_list(list, None);
        }
        dropped
    }

    /// Drops runtime values as `hyperctl keyword reset <name> [<selector>]`
    /// does: `name` is an option (`general:gaps_in`), a device option
    /// (`device:<name>:<option>`), a list keyword with an optional selector
    /// (`monitor DP-1`, `workspace 1`, `bind SUPER, Return`, `unbind SUPER,
    /// Q`, `windowrule <name>`, `layerrule <name>`, `animation <name>`,
    /// `bezier <name>`, `gesture 3, horizontal`, `device <name>`; without a
    /// selector every runtime entry of that list), or `all`. Returns how
    /// many values were dropped (0 is no error: a revert may run twice); an
    /// unknown name is an error, recorded like the others.
    pub fn drop_runtime_value(
        &self,
        source: Option<RuntimeSource>,
        name: &str,
        selector: &str,
    ) -> Result<usize, String> {
        let name = name.trim();
        if name == "all" {
            let count = self
                .runtime
                .with(|r| r.list_ops.len() + r.options.values().map(|m| m.len()).sum::<usize>());
            self.drop_runtime_values(source);
            return Ok(count);
        }
        if let Some(rest) = name.strip_prefix("device:") {
            let Some((device, option)) = rest.rsplit_once(':') else {
                return Err(self.runtime_error(format!(
                    "keyword reset: {name:?}: expected device:<name>:<option>"
                )));
            };
            let before = self.runtime.with(|r| r.list_ops.len());
            self.runtime.with_mut(|r| {
                r.list_ops.retain(|e| {
                    !(e.list.key == "devices"
                        && source.is_none_or(|x| x == e.source)
                        && e.field("name") == Some(device)
                        && e.field(option).is_some())
                })
            });
            let dropped = before - self.runtime.with(|r| r.list_ops.len());
            if dropped > 0 {
                self.reapply_list("devices", None);
            }
            return Ok(dropped);
        }
        if classic::schema_key_of(name).is_some() {
            return Ok(usize::from(self.drop_runtime_option(source, name)));
        }
        match reset_target(name) {
            Some((list, adds)) => Ok(self.drop_runtime_entries(source, list, selector, adds)),
            None => {
                Err(self
                    .runtime_error(format!("keyword reset: unknown keyword or option {name:?}")))
            }
        }
    }

    /// Drops every runtime value of `source` (`None`: of all) and applies
    /// the configuration without them. Unlike an explicit reload, the files
    /// are not read anew.
    pub fn drop_runtime_values(&self, source: Option<RuntimeSource>) {
        let options: Vec<String> = self.runtime.with(|r| {
            r.options
                .iter()
                .filter(|(s, _)| source.is_none_or(|x| x == **s))
                .flat_map(|(_, m)| m.keys().cloned())
                .collect()
        });
        let (lists, _) = self.runtime.with_mut(|r| r.drop_source(source));
        for key in &options {
            let _ = self.apply_option(key);
        }
        for list in lists {
            self.reapply_list(list, None);
        }
        if !options.is_empty() {
            self.after_option_change_bits(
                options
                    .iter()
                    .filter_map(|k| self.with_option(k, |v| v.refresh_bits()))
                    .fold(0, |a, b| a | b),
            );
        }
    }

    /// The effective value of an option as the option's typed value prints
    /// it (`getoption` reads the same value); `None` for an unknown option.
    pub fn effective_option(&self, name: &str) -> Option<String> {
        let key = config_value_name(name.trim());
        self.with_option(&key, |v| v.to_string())
    }

    /// The effective runtime value of an option (keyword before eval
    /// before callback), `None` when the files' value (or the default) is
    /// in effect.
    pub fn runtime_option(&self, name: &str) -> Option<RuntimeOption> {
        let key = config_value_name(name.trim());
        self.runtime.with(|r| r.option(&key).cloned())
    }

    /// The runtime operations of a list in effective order (callback, eval,
    /// then keyword).
    pub fn runtime_list_ops(&self, list: &str) -> Vec<RuntimeListEntry> {
        self.runtime.with(|r| r.ops_of(list))
    }

    /// Every runtime value: the options (by source and name), then the list
    /// operations in the order they were made.
    pub fn runtime_values(&self) -> Vec<RuntimeValueInfo> {
        self.runtime.with(|r| {
            let mut out: Vec<RuntimeValueInfo> = r
                .options
                .iter()
                .flat_map(|(s, m)| {
                    m.values().map(|o| RuntimeValueInfo {
                        source: *s,
                        name: o.name.clone(),
                        value: o.text.clone(),
                        id: None,
                    })
                })
                .collect();
            out.extend(r.list_ops.iter().map(|e| {
                RuntimeValueInfo {
                    source: e.source,
                    name: match &e.op {
                        RuntimeListOp::Add { .. } => e.list.key.to_string(),
                        RuntimeListOp::Unbind { .. } => "unbind".to_string(),
                        RuntimeListOp::Remove { .. } => format!("remove {}", e.list.key),
                        RuntimeListOp::Reset => format!("reset {}", e.list.key),
                    },
                    value: match &e.op {
                        RuntimeListOp::Add { entry, .. } => entry.print(true),
                        RuntimeListOp::Unbind { keys } => keys.clone(),
                        RuntimeListOp::Remove { identity } => identity
                            .0
                            .iter()
                            .map(|(k, v)| format!("{k} = {v:?}"))
                            .collect::<Vec<_>>()
                            .join(", "),
                        RuntimeListOp::Reset => String::new(),
                    },
                    id: Some(e.id),
                }
            }));
            out
        })
    }

    /// The errors of runtime values since the last explicit reload.
    pub fn runtime_errors(&self) -> Vec<String> {
        self.runtime_errors.get()
    }

    // --- internals ---

    /// Records the error of a runtime value and returns it.
    fn runtime_error(&self, e: String) -> String {
        if !self.runtime_errors.with(|v| v.contains(&e)) {
            self.runtime_errors.push(e.clone());
        }
        e
    }

    fn set_runtime_option_text(
        &self,
        source: RuntimeSource,
        name: &str,
        value: &str,
        text: &str,
    ) -> Result<(), String> {
        let key = config_value_name(name.trim());
        if self.options.with(|o| !o.contains_key(&key)) {
            return Err(format!("unknown option {name:?}"));
        }
        // the schema's type (the cached schema of the classic conversion)
        let ty = classic::schema_key_of(name)
            .and_then(|k| VariantType::new(k.gvariant_type.unwrap_or("s")).ok());
        let variant = Variant::parse(text, ty.as_ref()).map_err(|e| format!("{name}: {e}"))?;
        let _ = value;
        let option = RuntimeOption {
            name: name.trim().to_string(),
            text: value.trim().to_string(),
            value: variant,
        };
        let previous = self.runtime.with_mut(|r| {
            r.options
                .entry(source)
                .or_default()
                .insert(key.clone(), option)
        });
        // a value under a stronger source's value is recorded, not applied
        let shadowed = self.runtime.with(|r| r.option_source(&key)) != Some(source);
        if shadowed {
            return Ok(());
        }
        if let Err(e) = self.apply_option(&key) {
            self.runtime.with_mut(|r| {
                let m = r.options.entry(source).or_default();
                match previous {
                    Some(p) => m.insert(key.clone(), p),
                    None => m.remove(&key),
                }
            });
            let _ = self.apply_option(&key);
            return Err(format!("{}: {e}", name.trim()));
        }
        self.after_option_change(&key);
        Ok(())
    }

    /// Stores the effective value of an option (runtime, else the files',
    /// else the default) in the option's typed value.
    fn apply_option(&self, key: &str) -> Result<(), String> {
        if self.options.with(|o| !o.contains_key(key)) {
            return Ok(());
        }
        let value = self
            .runtime
            .with(|r| r.option(key).map(|o| o.value.clone()))
            .or_else(|| {
                self.file_values
                    .with(|v| v.get(key).map(|f| f.value.clone()))
            });
        self.with_option(key, |v| {
            IConfigValue::reset(v);
            v.reset_set_by_user();
        });
        let Some(value) = value else {
            return Ok(());
        };
        match self.with_option(key, |v| v.parse(&value)) {
            Some(err) if !err.is_ok() => Err(err.message),
            _ => Ok(()),
        }
    }

    fn after_option_change(&self, key: &str) {
        let bits = self.with_option(key, |v| v.refresh_bits()).unwrap_or(0);
        self.after_option_change_bits(bits);
    }

    /// What follows a runtime change: the decorations are drawn again, the
    /// refresh flags are scheduled and the configuration's listeners hear a
    /// reload (they read the options again).
    fn after_option_change_bits(
        &self,
        bits: hyperwm_config::supplementary::prop_refresher::prop_refresher::PropRefreshBits,
    ) {
        for w in crate::desktop::state::window_state::window_state().windows() {
            w.presentation().uncache_decorations();
        }
        if bits != 0 {
            refresher().pin().schedule_refresh(bits);
        }
        bus().events.config.reloaded.emit(());
    }

    fn add_entry_fields(
        &self,
        source: RuntimeSource,
        list: &'static ListKey,
        fields: Vec<(String, String)>,
    ) -> Result<RuntimeEntryId, String> {
        let text = classic::entry_text(list, &fields).map_err(|e| format!("{}: {e}", list.key))?;
        let ty = hypertk_gvariant::VariantType::new("a{sv}").ok();
        let entry = Variant::parse(&text, ty.as_ref()).map_err(|e| format!("{}: {e}", list.key))?;
        self.push_list_op(source, list, RuntimeListOp::Add { entry, fields })
    }

    fn push_list_op(
        &self,
        source: RuntimeSource,
        list: &'static ListKey,
        op: RuntimeListOp,
    ) -> Result<RuntimeEntryId, String> {
        let entry = self.runtime.with_mut(|r| {
            let e = RuntimeListEntry {
                id: r.next_id(),
                source,
                list,
                op,
            };
            r.list_ops.push(e.clone());
            e
        });
        let errors = self.reapply_list(list.key, Some(&entry.source_info()));
        if !errors.is_empty() {
            self.runtime
                .with_mut(|r| r.list_ops.retain(|e| e.id != entry.id));
            self.reapply_list(list.key, None);
            return Err(errors.join("\n"));
        }
        Ok(entry.id)
    }

    /// The runtime operations of a list in effective order (the lists'
    /// loader appends them to the files' entries).
    pub(crate) fn runtime_ops_of(&self, list: &str) -> Vec<RuntimeListEntry> {
        self.runtime.with(|r| r.ops_of(list))
    }

    /// Re-applies a list (and the lists that share its state) with the
    /// files' entries and the runtime operations; returns the errors whose
    /// source info starts with `watch` (the errors of the files' entries are
    /// already listed by the last load).
    fn reapply_list(&self, list: &str, watch: Option<&str>) -> Vec<String> {
        self.error_capture.set(Some(Vec::new()));
        lists::reapply_list(self, list);
        let captured = self.error_capture.take().unwrap_or_default();
        if !self.is_parsing_config.get() {
            bus().events.config.reloaded.emit(());
        }
        match watch {
            Some(prefix) => {
                let prefix = format!("{prefix}:");
                captured
                    .into_iter()
                    .filter(|e| e.starts_with(&prefix))
                    .collect()
            }
            None => Vec::new(),
        }
    }
}
