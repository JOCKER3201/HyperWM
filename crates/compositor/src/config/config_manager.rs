// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): the configuration manager's
// interface, `init_config_manager` and `mgr`; owner: config-manager, which
// writes the bodies and the implementation on the Lua files
// (`crate::config::manager`, docs/CONFIG.md).
//
// `ConfigManagerType` has the one value `Lua` (the configuration is hyperwm.lua with its modules and the packaged defaults); its string form is "lua".
// An option's reply is the option's `Sp<dyn IValue>` from hyperwm-config's table plus `set_by_user`.
// There are no loadable plugins (docs/MAP.md, section 4: plugins/); the embedded shell keeps its settings in its own file, hyper-shell.lua.
// `mgr()` returns a pin of the thread-local slot (`None` before `init_config_manager`), and `set_mgr` replaces it.
// Default arguments (`fallback = ""`, `safe_mode = false`) are written at the call sites.
// The live storage of an option is `get_config_slot`, which the population hook of `ConfigValue` (crate::config::config_value) calls.
// `get_config_paths` returns the list by value (the manager's list sits behind a borrow).
// `init_config_manager` writes the comments-only skeleton main file through `generate_default_config` when spec 1.5 says so (no main file and no module directory, outside safe mode, without HYPERDE_CONFIG_DIR or an explicit file); `--verify-config` writes none.
// `set_mgr` also installs or removes the population hook of `ConfigValue` and flushes the bound values.

use std::path::Path;

use hyperwm_config::values::types::i_value::IValue;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Pinned, Sp, Up};
use hyperwm_utils::upcast;

use crate::config::config_value::{ConfigSlotRef, install_population_hook, remove_population_hook};
use crate::config::manager::LuaConfigManager;
use crate::config::supplementary::jeremy::jeremy;
use crate::{log, rassert};

/// The kind of configuration provider.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConfigManagerType {
    /// The configuration is hyperwm.lua (with its modules and the packaged
    /// defaults).
    #[default]
    Lua,
}

pub fn type_to_string(t: ConfigManagerType) -> &'static str {
    match t {
        ConfigManagerType::Lua => "lua",
    }
}

/// The reply to an option query: the option and whether the user set it.
#[derive(Clone, Default)]
pub struct ConfigOptionReply {
    /// The option (null when there is none of that name).
    pub value: Sp<dyn IValue>,
    /// Whether the user set it (a file or the runtime layer sets the key).
    pub set_by_user: bool,
}

/// The config manager interface.
pub trait IConfigManager: Castable {
    /// `type`.
    fn type_(&self) -> ConfigManagerType;

    /// `init`.
    fn init(&self);
    /// `reload`.
    fn reload(&self);
    /// `verify`: checks the configuration and returns the errors (empty:
    /// fine).
    fn verify(&self) -> String;

    /// Returns the device int.
    fn get_device_int(&self, dev: &str, field: &str, fallback: &str) -> i32;
    /// Returns the device float.
    fn get_device_float(&self, dev: &str, field: &str, fallback: &str) -> f32;
    /// Returns the device vec.
    fn get_device_vec(&self, dev: &str, field: &str, fallback: &str) -> Vector2D;
    /// Returns the device string.
    fn get_device_string(&self, dev: &str, field: &str, fallback: &str) -> String;
    fn device_config_explicitly_set(&self, dev: &str, field: &str) -> bool;
    fn device_config_exists(&self, dev: &str) -> bool;

    /// Returns the config value.
    fn get_config_value(&self, name: &str) -> ConfigOptionReply;

    /// The live storage of an option (its data and the set-by-user flag),
    /// `None` when there is no option of that name.
    fn get_config_slot(&self, name: &str) -> Option<ConfigSlotRef> {
        let _ = name;
        None
    }

    /// The main file of the configuration (`$CFG/hyperwm.lua`, the
    /// explicit file, or in safe mode the packaged defaults' main file).
    fn get_main_config_path(&self) -> String;
    fn current_config_path(&self) -> String;
    /// The configuration as text (the user's files of the plan, each
    /// after its path as a comment).
    fn get_config_string(&self) -> String;
    /// Returns the config paths.
    fn get_config_paths(&self) -> Vec<String>;

    fn config_loaded(&self) -> bool;
    fn config_verif_passed(&self) -> bool;

    /// Returns the errors.
    fn get_errors(&self) -> String;

    /// At first launch, writes the comments-only skeleton main file when
    /// spec 1.5 says so.
    fn generate_default_config(&self, path: &Path, safe_mode: bool) -> Result<(), String>;

    fn warn_deprecated(&self, what: String, why: String);
    /// Clears the deprecations.
    fn clear_deprecations(&self);
    fn deprecation_notices(&self) -> Vec<String>;
}

thread_local! {
    static MGR: Mut<Up<dyn IConfigManager>> = const { Mut::new(Up::null()) };
}

/// Inits the config manager.
pub fn init_config_manager() -> bool {
    if mgr().is_some() {
        return true;
    }

    // run this bitch
    let cfg_path = match jeremy::get_main_config_path() {
        Ok(p) => p,
        Err(e) => {
            log!(Crit, "[cfg] Couldn't load config: {}", e);
            return false;
        }
    };

    let file_path = cfg_path.path.clone();

    if cfg_path.type_ == jeremy::ConfigType::Regular {
        log!(Debug, "[cfg] Regular config at {}", file_path);
    } else {
        log!(Debug, "[cfg] Config is either explicit or special");
    }
    set_mgr(upcast!(LuaConfigManager::create(), dyn IConfigManager));
    // The `lua` dispatcher runs the Lua functions of binds and gestures.
    crate::lua::register_lua_dispatcher();

    rassert!(
        mgr().is_some(),
        "failed to create a suitable config manager"
    );

    // generate default
    // The existence check is part of generate_default_config (see the file header).
    // `--verify-config` only reads: it writes no skeleton.
    let verify_only = crate::compositor::G_COMPOSITOR.valid()
        && crate::compositor::G_COMPOSITOR
            .pin()
            .only_config_verification
            .get();
    let generated = mgr()
        .expect("checked above")
        .generate_default_config(Path::new(&file_path), verify_only);
    if let Err(e) = generated {
        log!(Crit, "[cfg] Couldn't generate default config: {}", e);
        return false;
    }

    // The options of the main table, then the desktop options and HyperWM's own
    // (hyperwm_config::values::hyperwm_values; fleet Desktop).
    for v in crate::config::values::hyperwm_values::all_config_values() {
        v.commence();
    }

    true
}

/// The manager, `None` before `init_config_manager`.
pub fn mgr() -> Option<Pinned<dyn IConfigManager>> {
    MGR.with(|m| m.try_pin())
}

/// Assigns the config manager (or resets it with a null pointer).
pub fn set_mgr(manager: Up<dyn IConfigManager>) {
    let valid = manager.valid();
    MGR.with(|m| m.set(manager));
    if valid {
        install_population_hook();
    } else {
        remove_population_hook();
    }
}
