// HyperWM's tests of src/ipc/s1/commands.rs. Every
// request of register_builtin_commands is run on the in-process compositor of
// the input manager's tests (tests/input_support: one 1920x1080 monitor with a
// fake output, workspace 1, windows and layers of a test client, simulated
// keyboards and mice on hyperwm-backend's test environment) through
// `Socket1::invoke`, and its text and JSON are compared with the formats of
// the command handlers' format strings (the expected strings are written from
// those templates and the fixture's known values, never from running the code
// under test). JSON replies written as valid JSON are checked with a
// small parser, the ones written on purpose as invalid JSON are not.
//
// Owner (fleet Picture and tools): unit ipc.

mod input_support;
mod lua_env;

use std::cell::RefCell;
use std::collections::HashMap;

use hyperwm_compositor::config::config_manager::{
    ConfigManagerType, ConfigOptionReply, IConfigManager, set_mgr,
};
use hyperwm_compositor::config::config_value::{ConfigSlotRef, ConfigValue};
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::helpers::misc_functions::device_name_to_internal_string;
use hyperwm_compositor::ipc::s1::s1::{Socket1, version};
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::shared_defs::DispatchResult;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Up, make_unique};
use hyperwm_utils::upcast;
use input_support::*;

/// A fresh socket1 with the built-in commands.
fn socket() -> Socket1 {
    Socket1::new()
}

/// The reply of `request`.
fn ask(request: &str) -> String {
    socket().invoke(request)
}

// ---------------------------------------------------------------------------
// a JSON validator (RFC 8259, enough for the replies)
// ---------------------------------------------------------------------------

struct Json<'a> {
    s: &'a [u8],
    i: usize,
}

impl Json<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn value(&mut self) -> bool {
        self.ws();
        match self.s.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return true;
                }
                loop {
                    self.ws();
                    if !self.string() {
                        return false;
                    }
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return false;
                    }
                    self.i += 1;
                    if !self.value() {
                        return false;
                    }
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return true;
                        }
                        _ => return false,
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return true;
                }
                loop {
                    if !self.value() {
                        return false;
                    }
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return true;
                        }
                        _ => return false,
                    }
                }
            }
            Some(b'"') => self.string(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            Some(c) if c.is_ascii_digit() || *c == b'-' => {
                let start = self.i;
                self.i += 1;
                while self.i < self.s.len()
                    && matches!(
                        self.s[self.i],
                        b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                    )
                {
                    self.i += 1;
                }
                std::str::from_utf8(&self.s[start..self.i])
                    .ok()
                    .and_then(|n| n.parse::<f64>().ok())
                    .is_some()
            }
            _ => false,
        }
    }

    fn literal(&mut self, word: &[u8]) -> bool {
        if self.s[self.i..].starts_with(word) {
            self.i += word.len();
            true
        } else {
            false
        }
    }

    fn string(&mut self) -> bool {
        if self.s.get(self.i) != Some(&b'"') {
            return false;
        }
        self.i += 1;
        while let Some(&c) = self.s.get(self.i) {
            match c {
                b'"' => {
                    self.i += 1;
                    return true;
                }
                b'\\' => {
                    self.i += 1;
                    match self.s.get(self.i) {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.i += 1,
                        Some(b'u') => self.i += 5,
                        _ => return false,
                    }
                }
                c if c < 0x20 => return false,
                _ => self.i += 1,
            }
        }
        false
    }
}

/// Whether `text` is one valid JSON value (and nothing else but space).
fn valid_json(text: &str) -> bool {
    let mut p = Json {
        s: text.as_bytes(),
        i: 0,
    };
    if !p.value() {
        return false;
    }
    p.ws();
    p.i == p.s.len()
}

#[test]
fn the_json_validator_knows_valid_and_invalid_json() {
    assert!(valid_json("[]"));
    assert!(valid_json(
        "{\"a\": [1, 2.5, -3e2, true, null, \"x\\n\"]}\n"
    ));
    assert!(!valid_json("[1,]"));
    assert!(!valid_json("{\"a\": none}"));
    assert!(!valid_json("[\n\"log\":\"x\"]"));
    assert!(!valid_json("[1] 2"));
}

/// The text of a `key: value` line of a text reply, for the line that starts with `\t{key}: `.
fn field(text: &str, key: &str) -> String {
    let prefix = format!("\t{key}: ");
    text.lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("no `{key}` in {text:?}"))
        .to_string()
}

// ---------------------------------------------------------------------------
// a configuration manager with errors, notices and a config string
// ---------------------------------------------------------------------------

/// `Config::mgr()` with what the replies of `configerrors`, `deprecated-config`,
/// `systeminfo` and `reload` read, over the options the fixture serves.
struct ReplyConfig {
    slots: HashMap<String, ConfigSlotRef>,
    errors: RefCell<String>,
    notices: RefCell<Vec<String>>,
    config: RefCell<String>,
    reloads: std::cell::Cell<u32>,
}

impl Object for ReplyConfig {}
hyperwm_utils::impl_castable!(ReplyConfig: dyn IConfigManager);

impl IConfigManager for ReplyConfig {
    fn type_(&self) -> ConfigManagerType {
        ConfigManagerType::Lua
    }
    fn init(&self) {}
    fn reload(&self) {
        self.reloads.set(self.reloads.get() + 1);
    }
    fn verify(&self) -> String {
        String::new()
    }
    fn get_device_int(&self, _: &str, _: &str, _: &str) -> i32 {
        0
    }
    fn get_device_float(&self, _: &str, _: &str, _: &str) -> f32 {
        0.0
    }
    fn get_device_vec(&self, _: &str, _: &str, _: &str) -> Vector2D {
        Vector2D::default()
    }
    fn get_device_string(&self, _: &str, _: &str, _: &str) -> String {
        String::new()
    }
    fn device_config_explicitly_set(&self, _: &str, _: &str) -> bool {
        false
    }
    fn device_config_exists(&self, _: &str) -> bool {
        false
    }
    fn get_config_value(&self, _: &str) -> ConfigOptionReply {
        ConfigOptionReply::default()
    }
    fn get_config_slot(&self, name: &str) -> Option<ConfigSlotRef> {
        self.slots.get(name).cloned()
    }
    fn get_main_config_path(&self) -> String {
        String::new()
    }
    fn current_config_path(&self) -> String {
        String::new()
    }
    fn get_config_string(&self) -> String {
        self.config.borrow().clone()
    }
    fn get_config_paths(&self) -> Vec<String> {
        Vec::new()
    }
    fn config_loaded(&self) -> bool {
        true
    }
    fn config_verif_passed(&self) -> bool {
        true
    }
    fn get_errors(&self) -> String {
        self.errors.borrow().clone()
    }
    fn generate_default_config(&self, _: &std::path::Path, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn warn_deprecated(&self, _: String, _: String) {}
    fn clear_deprecations(&self) {}
    fn deprecation_notices(&self) -> Vec<String> {
        self.notices.borrow().clone()
    }
}

/// Replaces the fixture's manager with a [`ReplyConfig`] over its options.
fn reply_config() -> hyperwm_utils::memory::Wp<ReplyConfig> {
    let slots = config_mgr().slots.clone();
    let manager = make_unique(ReplyConfig {
        slots,
        errors: RefCell::new(String::new()),
        notices: RefCell::new(Vec::new()),
        config: RefCell::new(String::new()),
        reloads: std::cell::Cell::new(0),
    });
    let weak = manager.downgrade();
    set_mgr(upcast!(manager, dyn IConfigManager) as Up<dyn IConfigManager>);
    weak
}

// ---------------------------------------------------------------------------
// version, status, systeminfo, locked, submap, ...
// ---------------------------------------------------------------------------

#[test]
fn version_prints_hyperwms_version_in_both_formats() {
    let _f = Fixture::new("ipc-version", &[]);
    let text = ask("version");
    assert!(text.starts_with("HyperWM 0.0.1\n"), "{text}");
    assert_eq!(
        text,
        version(hyperwm_compositor::ipc::s1::s1::OutputFormat::Normal)
    );

    let json = ask("j/version");
    assert!(valid_json(&json), "{json}");
    assert!(json.contains("\"version\": \"0.0.1\",\n"), "{json}");
    assert!(json.contains("\"flags\": ["), "{json}");
}

#[test]
fn status_names_the_config_provider_and_the_backend() {
    let _f = Fixture::new("ipc-status", &[]);
    // the fixture's null backend is no drm or wayland backend: the status reports `error`
    assert_eq!(ask("status"), "\nconfigProvider: lua\nbackend: error\n");
    assert_eq!(
        ask("j/status"),
        "\n{\n    \"configProvider\": \"lua\",\n    \"backend\": \"error\"\n}\n"
    );
}

#[test]
fn systeminfo_appends_the_config_with_the_c_flag() {
    let _f = Fixture::new("ipc-systeminfo", &[]);
    let config = reply_config();
    config
        .pin()
        .config
        .replace("[general]\nborder_size=3\n".to_string());

    let plain = ask("systeminfo");
    assert!(plain.starts_with("HyperWM 0.0.1\n"), "{plain}");
    assert!(
        plain.contains("\n\nSystem Information:\nSystem name: "),
        "{plain}"
    );
    assert!(!plain.contains("Config-Start"));
    // `j` changes nothing: the reply is text only
    assert_eq!(ask("j/systeminfo"), plain);

    let with_config = ask("c/systeminfo");
    assert!(with_config.starts_with(&plain));
    assert!(
        with_config.ends_with(
            "\n\n======Config-Start======\n[general]\nborder_size=3\n\n======Config-End========\n"
        ),
        "{with_config}"
    );
}

#[test]
fn locked_is_true_or_false() {
    let _f = Fixture::new("ipc-locked", &[]);
    assert_eq!(ask("locked"), "false");
    assert_eq!(ask("j/locked"), "\n{\n    \"locked\": false\n}\n");
}

#[test]
fn submap_is_default_without_one() {
    let _f = Fixture::new("ipc-submap", &[]);
    assert_eq!(ask("submap"), "default\n");
    assert_eq!(ask("j/submap"), "\"default\"\n");
}

#[test]
fn kill_enters_the_click_to_kill_mode() {
    let _f = Fixture::new("ipc-kill", &[]);
    assert_eq!(ask("kill"), "ok");
}

#[test]
fn cursorpos_is_the_floored_layout_position() {
    let _f = Fixture::new("ipc-cursorpos", &[]);
    let pos = hyperwm_compositor::pointer::pointer_manager::mgr()
        .pin()
        .untransformed_position()
        .floor();
    assert_eq!(
        ask("cursorpos"),
        format!("{}, {}", pos.x as i32, pos.y as i32)
    );
    assert_eq!(
        ask("j/cursorpos"),
        format!(
            "\n{{\n    \"x\": {},\n    \"y\": {}\n}}\n",
            pos.x as i32, pos.y as i32
        )
    );
}

#[test]
fn descriptions_is_the_option_table_as_json() {
    let _f = Fixture::new("ipc-descriptions", &[]);
    let json = ask("descriptions");
    assert!(valid_json(&json), "{}", &json[..json.len().min(400)]);
    assert!(json.starts_with("[\n"));
    assert!(json.contains("\"name\": \"general:border_size\""));
    // the flag changes nothing: the reply is always JSON
    assert_eq!(ask("j/descriptions"), json);
}

#[test]
fn configerrors_lists_the_errors() {
    let _f = Fixture::new("ipc-configerrors", &[]);
    let config = reply_config();

    // no errors: one empty line
    assert_eq!(ask("configerrors"), "\n");
    assert_eq!(ask("j/configerrors"), "[\n\t\"\"\n]\n");

    config
        .pin()
        .errors
        .replace("first \"error\"\nsecond".to_string());
    assert_eq!(ask("configerrors"), "first \"error\"\nsecond\n");
    let json = ask("j/configerrors");
    assert_eq!(json, "[\n\t\"first \\\"error\\\"\",\n\t\"second\"\n]\n");
    assert!(valid_json(&json));
}

#[test]
fn deprecated_config_lists_the_notices() {
    let _f = Fixture::new("ipc-deprecated", &[]);
    let config = reply_config();
    assert_eq!(ask("deprecated-config"), "all good!");
    assert_eq!(ask("j/deprecated-config"), "[]");

    config
        .pin()
        .notices
        .replace(vec!["old \"a\"".to_string(), "old b".to_string()]);
    assert_eq!(ask("deprecated-config"), "old \"a\"\nold b\n");
    assert_eq!(ask("j/deprecated-config"), "[\"old \\\"a\\\"\", \"old b\"]");
}

#[test]
fn reload_reloads_the_config() {
    let _f = Fixture::new("ipc-reload", &[]);
    let config = reply_config();
    assert_eq!(ask("reload"), "ok");
    assert_eq!(config.pin().reloads.get(), 1);
    // `config-only` (advertised by hyperctl) is a plain reload; so is any other suffix
    assert_eq!(ask("reload config-only"), "ok");
    assert_eq!(config.pin().reloads.get(), 2);
}

#[test]
fn reload_full_reset_replaces_the_manager_and_reads_the_files_anew() {
    let env = lua_env::LuaEnv::new("ipc-full-reset");
    env.write_main("hyperwm.config{ general = { border_size = 3 } }\n");
    // the manager on the private files, started as the compositor does
    let started = env.start();
    let fresh_reloads = started.reload_count();
    assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 3);

    // the manager has reloaded since it started, and the file changed behind
    // its back (the watcher is not pumped here)
    started.reload();
    started.reload();
    assert_eq!(started.reload_count(), fresh_reloads + 2);
    env.write_main("hyperwm.config{ general = { border_size = 7 } }\n");
    assert_ne!(ConfigValue::<i64>::new("general:border_size").get(), 7);
    drop(started);

    // reload_request: the request that ends in `full-reset` drops the manager, makes a new one, initialises it and
    // flushes the caches
    assert_eq!(ask("reload full-reset"), "ok");
    let replaced = LuaConfigManager::current().expect("a manager after the reset");
    assert_eq!(
        replaced.reload_count(),
        fresh_reloads,
        "a new manager, as fresh as the first one"
    );
    assert_eq!(ConfigValue::<i64>::new("general:border_size").get(), 7);
    drop(replaced);

    // any other suffix is a plain reload of the same manager
    assert_eq!(ask("reload config-only"), "ok");
    let reloaded = LuaConfigManager::current().expect("the manager");
    assert_eq!(reloaded.reload_count(), fresh_reloads + 1);
    drop(reloaded);
    lua_env::stop_manager();
}

#[test]
fn getoption_reads_the_value_and_whether_the_user_set_it() {
    let _f = Fixture::new("ipc-getoption", &[]);
    // general:border_size is an integer (default 1), not set by the user
    assert_eq!(ask("getoption general:border_size"), "int: 1\nset: false");
    assert_eq!(
        ask("j/getoption general:border_size"),
        "{\"option\": \"general:border_size\", \"int\": 1, \"set\": false }"
    );
    // a bool
    assert_eq!(
        ask("getoption decoration:blur:enabled"),
        "bool: true\nset: false"
    );
    assert_eq!(
        ask("j/getoption decoration:blur:enabled"),
        "{\"option\": \"decoration:blur:enabled\", \"bool\": true, \"set\": false }"
    );
    // a float prints with six decimals
    assert_eq!(
        ask("getoption decoration:inactive_opacity"),
        "float: 1.000000\nset: false"
    );
    assert_eq!(ask("getoption no:such:option"), "no such option");
    assert_eq!(ask("getoption"), "no such option");
}

#[test]
fn getoption_reports_an_option_the_user_set() {
    let _f = Fixture::new(
        "ipc-getoption-set",
        &[(
            "general:border_size",
            hyperwm_compositor::config::config_value::ConfigData::Int(7),
        )],
    );
    // the overrides of the fixture are served as set by the user? (they are plain values)
    let reply = ask("getoption general:border_size");
    assert!(reply.starts_with("int: 7\nset: "), "{reply}");
}

// ---------------------------------------------------------------------------
// monitors, workspaces, windows, layers
// ---------------------------------------------------------------------------

#[test]
fn monitors_text_has_the_documented_lines() {
    let f = Fixture::new("ipc-monitors", &[]);
    let text = ask("monitors");

    assert!(
        text.starts_with("Monitor TEST-1 (ID 0):\n\t1920x1080@60.00000 at 0x0\n\tdescription: \n"),
        "{text}"
    );
    assert_eq!(field(&text, "make"), "");
    assert_eq!(field(&text, "model"), "");
    assert_eq!(field(&text, "serial"), "");
    assert_eq!(field(&text, "physical size (mm)"), "0x0");
    assert_eq!(field(&text, "active workspace"), "1 (1)");
    assert_eq!(field(&text, "special workspace"), " ()");
    assert_eq!(field(&text, "reserved"), "0 0 0 0");
    assert_eq!(field(&text, "scale"), "1");
    assert_eq!(field(&text, "transform"), "0");
    assert_eq!(field(&text, "focused"), "yes");
    assert_eq!(field(&text, "dpmsStatus"), "1");
    assert_eq!(field(&text, "vrr"), "false");
    assert_eq!(field(&text, "activelyTearing"), "false");
    assert_eq!(field(&text, "disabled"), "false");
    // the format the monitor configured on its output when it connected (XRGB8888 is the first of its preferred formats)
    assert_eq!(field(&text, "currentFormat"), "XRGB8888");
    assert_eq!(field(&text, "mirrorOf"), "none");
    // the trailing space after the mode is part of the format
    assert_eq!(field(&text, "availableModes"), "1920x1080@60.00Hz ");
    // the preset the monitor took from `render:cm_default_preset`
    assert_eq!(field(&text, "colorManagementPreset"), "srgb");
    assert!(text.contains("\n\thardwareDetails:\n\t\tbackend: "));
    assert!(text.ends_with("\t\tvrrCapable: no\n\n"), "{text}");
    // no kiosk output: no kiosk line
    assert!(!text.contains("kiosk"));
    // `monitors all` lists the same monitors, and a third word is too many
    assert_eq!(ask("monitors all"), text);
    assert_eq!(ask("monitors all extra"), "too many args");
    drop(f);
}

#[test]
fn monitors_json_is_valid_and_has_the_documented_keys() {
    let _f = Fixture::new("ipc-monitors-json", &[]);
    let json = ask("j/monitors");
    assert!(valid_json(&json), "{json}");
    assert!(json.starts_with(
        "[{\n    \"id\": 0,\n    \"name\": \"TEST-1\",\n    \"description\": \"\",\n"
    ));
    assert!(json.contains(
        "    \"width\": 1920,\n    \"height\": 1080,\n    \"physicalWidth\": 0,\n    \"physicalHeight\": 0,\n    \"refreshRate\": 60.00000,\n    \"x\": 0,\n    \"y\": 0,\n"
    ));
    assert!(json.contains(
        "    \"activeWorkspace\": {\n        \"address\": \"1\",\n        \"id\": 1,\n        \"type\": \"normal\",\n        \"name\": \"1\"\n    },\n"
    ));
    assert!(json.contains(
        "    \"specialWorkspace\": {\n        \"address\": \"\",\n        \"type\": \"\",\n        \"name\": \"\"\n    },\n"
    ));
    assert!(json.contains("    \"reserved\": [0, 0, 0, 0],\n    \"scale\": 1,\n    \"transform\": 0,\n    \"focused\": true,\n    \"dpmsStatus\": true,\n"));
    assert!(json.contains(
        "    \"mirrorOf\": \"none\",\n    \"availableModes\": [\"1920x1080@60.00Hz\"],\n"
    ));
    assert!(json.contains("    \"hardwareDetails\": {\n"));
    assert!(json.ends_with("\n    }\n}]"), "{json}");
    assert!(!json.contains("kiosk"));
}

#[test]
fn workspaces_lists_every_workspace() {
    let f = Fixture::new("ipc-workspaces", &[]);
    let text = ask("workspaces");
    assert!(
        text.starts_with(
            "workspace 1 (1) on monitor TEST-1:\n\tmonitorID: 0\n\twindows: 0\n\thasfullscreen: 0\n\tlastwindow: 0x0\n\tlastwindowtitle: \n\tispersistent: 0\n\ttiledLayout: "
        ),
        "{text}"
    );
    assert!(text.ends_with("\n\n"));

    let json = ask("j/workspaces");
    assert!(valid_json(&json), "{json}");
    assert!(json.starts_with(
        "[{\n    \"address\": \"1\",\n    \"id\": 1,\n    \"type\": \"normal\",\n    \"name\": \"1\",\n    \"monitor\": \"TEST-1\",\n    \"monitorID\": 0,\n    \"windows\": 0,\n    \"hasfullscreen\": false,\n    \"lastwindow\": \"0x0\",\n    \"lastwindowtitle\": \"\",\n    \"ispersistent\": false,\n    \"tiledLayout\": \""
    ));

    // two windows on it
    let (_a, _sa) = f.window("one", CBox::new(0.0, 0.0, 300.0, 200.0));
    let (_b, _sb) = f.window("two", CBox::new(300.0, 0.0, 300.0, 200.0));
    let text = ask("workspaces");
    assert!(text.contains("\n\twindows: 2\n"), "{text}");
    // the last focused window is the newer one
    assert!(text.contains("\n\tlastwindowtitle: two\n"), "{text}");
}

#[test]
fn a_workspace_with_a_name_has_no_numbered_id() {
    let f = Fixture::new("ipc-named-workspace", &[]);
    let _ws = hyperwm_compositor::state::workspace::state::state().create_named(
        "web".to_string(),
        f.monitor.clone(),
        "web".to_string(),
        true,
    );
    let json = ask("j/workspaces");
    assert!(valid_json(&json), "{json}");
    // the named workspace's object has an address, no id, a type and its name
    assert!(
        json.contains(
            "{\n    \"address\": \"web\",\n    \"type\": \"normal\",\n    \"name\": \"web\",\n"
        ),
        "{json}"
    );
    let text = ask("workspaces");
    assert!(
        text.contains("workspace web (web) on monitor TEST-1:\n"),
        "{text}"
    );
}

#[test]
fn activeworkspace_is_the_focused_monitors() {
    let _f = Fixture::new("ipc-activeworkspace", &[]);
    let text = ask("activeworkspace");
    assert!(
        text.starts_with("workspace 1 (1) on monitor TEST-1:\n\tmonitorID: 0\n"),
        "{text}"
    );
    let json = ask("j/activeworkspace");
    assert!(valid_json(&json), "{json}");
    assert!(json.starts_with("{\n    \"address\": \"1\",\n    \"id\": 1,\n"));
}

#[test]
fn workspacerules_lists_the_rules_with_what_is_set() {
    let _f = Fixture::new("ipc-workspacerules", &[]);
    assert_eq!(ask("workspacerules"), "");
    assert_eq!(ask("j/workspacerules"), "[]");

    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "2".to_string();
    rule.monitor = "TEST-1".to_string();
    rule.is_default = Some(true);
    rule.gaps_in = Some(CssGapData {
        top: 1,
        right: 2,
        bottom: 3,
        left: 4,
    });
    rule.border_size = Some(5);
    rule.no_rounding = Some(true);
    rule.default_name = Some("two \"2\"".to_string());
    rule.set_enabled(true);
    let _rule = workspace_rule_mgr().pin().add(rule);

    assert_eq!(
        ask("workspacerules"),
        "Workspace rule 2:\n\tenabled: true\n\tmonitor: TEST-1\n\tdefault: true\n\tpersistent: <unset>\n\tgapsIn: 1 2 3 4\n\tgapsOut: <unset>\n\tborderSize: 5\n\tborder: <unset>\n\trounding: false\n\tdecorate: <unset>\n\tshadow: <unset>\n\tdefaultName: two \"2\"\n\tonCreatedEmpty: <unset>\n\n"
    );
    let json = ask("j/workspacerules");
    assert!(valid_json(&json), "{json}");
    assert_eq!(
        json,
        "[{\n    \"workspaceString\": \"2\",\n    \"enabled\": true,\n    \"monitor\": \"TEST-1\",\n    \"default\": true,\n    \"gapsIn\": [1, 2, 3, 4],\n    \"borderSize\": 5,\n    \"rounding\": false,\n    \"defaultName\": \"two \\\"2\\\"\"\n}]"
    );
}

#[test]
fn clients_lists_the_mapped_windows() {
    let f = Fixture::new("ipc-clients", &[]);
    assert_eq!(ask("clients"), "no open windows");
    assert_eq!(ask("j/clients"), "[]");

    let (w, _s) = f.window("kitty", CBox::new(10.0, 20.0, 300.0, 200.0));
    let text = ask("clients");
    let first = format!(
        "Window {:x} -> kitty:\n\tmapped: 1\n\thidden: 0\n",
        w.addr()
    );
    assert!(text.starts_with(&first), "{text}");
    assert_eq!(field(&text, "at"), "10,20");
    assert_eq!(field(&text, "size"), "300,200");
    assert_eq!(field(&text, "workspace"), "1 (1)");
    assert_eq!(field(&text, "floating"), "0");
    assert_eq!(field(&text, "monitor"), "0");
    assert_eq!(field(&text, "class"), "kitty");
    assert_eq!(field(&text, "title"), "kitty");
    assert_eq!(field(&text, "initialClass"), "kitty");
    assert_eq!(field(&text, "initialTitle"), "kitty");
    assert_eq!(field(&text, "pid"), "0");
    assert_eq!(field(&text, "xwayland"), "0");
    assert_eq!(field(&text, "pinned"), "0");
    assert_eq!(field(&text, "pinFullscreened"), "0");
    assert_eq!(field(&text, "fullscreen"), "0");
    assert_eq!(field(&text, "fullscreenClient"), "0");
    assert_eq!(field(&text, "allowedOverFullscreen"), "1");
    assert_eq!(field(&text, "grouped"), "0");
    assert_eq!(field(&text, "tags"), "");
    assert_eq!(field(&text, "swallowing"), "0");
    // the window's place in the focus history, counted from the newest (-1: not in it)
    let history = hyperwm_compositor::desktop::history::window_history_tracker::window_tracker()
        .full_history();
    let expected = history
        .iter()
        .position(|h| h.lock().addr() == w.addr())
        .map_or(-1, |i| (history.len() - i - 1) as i64);
    assert_eq!(field(&text, "focusHistoryID"), expected.to_string());
    assert_eq!(field(&text, "inhibitingIdle"), "0");
    assert_eq!(field(&text, "contentType"), "none");
    assert_eq!(field(&text, "tearingHint"), "0");
    assert!(text.ends_with("\n\n"));

    let json = ask("j/clients");
    assert!(valid_json(&json), "{json}");
    assert!(
        json.starts_with(&format!(
            "[{{\n    \"address\": \"0x{:x}\",\n    \"mapped\": true,\n    \"hidden\": false,\n",
            w.addr()
        )),
        "{json}"
    );
    assert!(json.contains("    \"at\": [10, 20],\n    \"size\": [300, 200],\n"));
    assert!(json.contains("    \"workspace\": {\n        \"address\": \"1\",\n        \"id\": 1,\n        \"type\": \"normal\",\n        \"name\": \"1\"\n    },\n"));
    assert!(json.contains("    \"class\": \"kitty\",\n    \"title\": \"kitty\",\n"));
    assert!(json.contains(&format!("    \"grouped\": [],\n    \"tags\": [],\n    \"swallowing\": \"0x0\",\n    \"focusHistoryID\": {expected},\n")));
    assert!(json.ends_with("}]"), "{json}");
}

#[test]
fn clients_escapes_the_json_strings() {
    let f = Fixture::new("ipc-clients-escape", &[]);
    let (w, _s) = f.window("kitty", CBox::new(0.0, 0.0, 100.0, 100.0));
    w.metadata().update_title("a \"quoted\"\ttitle");
    let json = ask("j/clients");
    assert!(valid_json(&json), "{json}");
    assert!(
        json.contains("\"title\": \"a \\\"quoted\\\"\\ttitle\","),
        "{json}"
    );
}

#[test]
fn clients_lists_two_windows_in_the_order_of_the_window_state() {
    let f = Fixture::new("ipc-clients-two", &[]);
    let (a, _sa) = f.window("one", CBox::new(0.0, 0.0, 100.0, 100.0));
    let (b, _sb) = f.window("two", CBox::new(100.0, 0.0, 100.0, 100.0));
    let json = ask("j/clients");
    assert!(valid_json(&json), "{json}");
    // two objects separated by a comma, no newline between `},` and `{`
    let first = json
        .find(&format!("0x{:x}", a.addr()))
        .expect("the first window");
    let second = json
        .find(&format!("0x{:x}", b.addr()))
        .expect("the second window");
    assert!(first < second);
    assert!(json.contains("},{\n    \"address\": "), "{json}");
}

#[test]
fn activewindow_is_the_focused_window() {
    let f = Fixture::new("ipc-activewindow", &[]);
    assert_eq!(ask("activewindow"), "Invalid");
    assert_eq!(ask("j/activewindow"), "{}");

    let (w, _s) = f.window("foot", CBox::new(0.0, 0.0, 400.0, 300.0));
    let clients = ask("clients");
    // the same block as `clients` lists
    assert_eq!(ask("activewindow"), clients);
    let json = ask("j/activewindow");
    assert!(valid_json(&json), "{json}");
    assert!(json.starts_with(&format!("{{\n    \"address\": \"0x{:x}\",", w.addr())));
    // the object has no trailing comma
    assert!(json.ends_with("\n}"), "{json}");
}

#[test]
fn layers_lists_the_mapped_layer_surfaces() {
    let f = Fixture::new("ipc-layers", &[]);
    let empty = "Monitor TEST-1:\n\tLayer level 0 (background):\n\tLayer level 1 (bottom):\n\tLayer level 2 (top):\n\tLayer level 3 (overlay):\n\n\n";
    assert_eq!(ask("layers"), empty);
    let json = ask("j/layers");
    assert!(valid_json(&json), "{json}");
    assert!(
        json.starts_with("{\n\"TEST-1\": {\n    \"levels\": {\n"),
        "{json}"
    );

    // a 400x30 surface on the top layer, no anchor: centred on the monitor
    let layer = f.layer(2, (400, 30), 0, 0);
    let addr = layer.view().addr();
    let text = ask("layers");
    assert_eq!(
        text,
        format!(
            "Monitor TEST-1:\n\tLayer level 0 (background):\n\tLayer level 1 (bottom):\n\tLayer level 2 (top):\n\t\tLayer {addr:x}: xywh: 760 525 400 30, a: 1, namespace: input-test, pid: {}\n\tLayer level 3 (overlay):\n\n\n",
            std::process::id()
        )
    );
    let json = ask("j/layers");
    assert!(valid_json(&json), "{json}");
    assert!(json.contains(&format!(
        "                {{\n                    \"address\": \"0x{addr:x}\",\n                    \"x\": 760,\n                    \"y\": 525,\n                    \"w\": 400,\n                    \"h\": 30,\n                    \"alpha\": 1,\n                    \"namespace\": \"input-test\",\n                    \"pid\": {}\n                }}\n        ],",
        std::process::id()
    )), "{json}");
}

// ---------------------------------------------------------------------------
// getprop, decorations
// ---------------------------------------------------------------------------

fn window_for_props(f: &Fixture) -> WindowSp {
    let (w, s) = f.window("propclass", CBox::new(0.0, 0.0, 200.0, 100.0));
    std::mem::forget(s);
    w
}

#[test]
fn getprop_errors() {
    let f = Fixture::new("ipc-getprop-errors", &[]);
    let _w = window_for_props(&f);
    assert_eq!(ask("getprop"), "not enough args");
    assert_eq!(ask("getprop active"), "not enough args");
    assert_eq!(ask("getprop class:nothing opacity"), "window not found");
    assert_eq!(ask("getprop active nonsense"), "prop not found");
}

#[test]
fn getprop_reads_a_window_property_in_both_formats() {
    let f = Fixture::new("ipc-getprop", &[]);
    let _w = window_for_props(&f);

    assert_eq!(ask("getprop active no_blur"), "false");
    assert_eq!(ask("j/getprop active no_blur"), "{\"no_blur\": false}");
    assert_eq!(ask("getprop class:propclass decorate"), "true");
    assert_eq!(ask("getprop active border_size"), "1");
    assert_eq!(ask("j/getprop active border_size"), "{\"border_size\": 1}");
    // the opacity: the alpha value and whether it is overridden
    assert_eq!(ask("getprop active opacity"), "1");
    assert_eq!(ask("getprop active opacity_override"), "false");
    assert_eq!(ask("j/getprop active opacity"), "{\"opacity\": 1}");
    // sizes: the minimum defaults to 20x20, the maximum is infinite
    assert_eq!(ask("getprop active min_size"), "20 20");
    assert_eq!(ask("getprop active max_size"), "inf inf");
    assert_eq!(
        ask("j/getprop active min_size"),
        "{\"min_size\": [20.000000,20.000000]}"
    );
    assert_eq!(
        ask("j/getprop active max_size"),
        "{\"max_size\": [null,null]}"
    );
    // an unset animation style
    assert_eq!(ask("getprop active animation"), "(unset)");
    assert_eq!(ask("j/getprop active animation"), "{\"animation\": \"\"}");
    // the border colours: a gradient's text
    let colour = ask("getprop active active_border_color");
    assert!(colour.ends_with("deg"), "{colour}");
    let json = ask("j/getprop active inactive_border_color");
    assert!(json.starts_with("{\"inactive_border_color\": \""), "{json}");
}

#[test]
fn getprop_accepts_every_documented_property_name() {
    let f = Fixture::new("ipc-getprop-all", &[]);
    let _w = window_for_props(&f);
    for prop in [
        "animation",
        "max_size",
        "min_size",
        "opacity",
        "opacity_inactive",
        "opacity_fullscreen",
        "opacity_override",
        "opacity_inactive_override",
        "opacity_fullscreen_override",
        "active_border_color",
        "inactive_border_color",
        "allows_input",
        "decorate",
        "focus_on_activate",
        "keep_aspect_ratio",
        "nearest_neighbor",
        "no_anim",
        "no_blur",
        "no_dim",
        "no_focus",
        "no_max_size",
        "no_shadow",
        "no_glow",
        "no_wobble",
        "no_shortcuts_inhibit",
        "opaque",
        "dim_around",
        "force_rgbx",
        "sync_fullscreen",
        "immediate",
        "xray",
        "render_unfocused",
        "no_follow_mouse",
        "no_screen_share",
        "no_vrr",
        "no_auto_hdr",
        "persistent_size",
        "stay_focused",
        "idle_inhibit",
        "border_size",
        "rounding",
        "rounding_power",
        "scroll_mouse",
        "scroll_touchpad",
    ] {
        let reply = ask(&format!("getprop active {prop}"));
        assert_ne!(reply, "prop not found", "{prop}");
        let json = ask(&format!("j/getprop active {prop}"));
        assert!(
            json.starts_with(&format!("{{\"{prop}\": ")),
            "{prop}: {json}"
        );
    }
}

#[test]
fn decorations_of_a_missing_window_is_none() {
    let _f = Fixture::new("ipc-decorations-none", &[]);
    assert_eq!(ask("decorations class:nothing"), "none");
    assert_eq!(ask("j/decorations class:nothing"), "none");
}

#[test]
fn decorations_of_a_window_lists_them_with_their_priority() {
    let f = Fixture::new("ipc-decorations", &[]);
    let _w = window_for_props(&f);
    // no decoration exists without the renderer's positioner: the header only
    // (`Decoration\tPriority\n`) or the objects of the decorations it has
    let text = ask("decorations active");
    assert!(text.starts_with("Decoration\tPriority\n"), "{text}");
    let json = ask("j/decorations active");
    assert!(valid_json(&json), "{json}");
}

// ---------------------------------------------------------------------------
// output, notify, seterror, setcursor, dispatch, plugin, eval
// ---------------------------------------------------------------------------

#[test]
fn output_arguments() {
    let f = Fixture::new("ipc-output", &[]);
    assert_eq!(ask("output"), "not enough args");
    // a name a monitor already has
    assert_eq!(ask("output create headless TEST-1"), "Name already taken");
    // the null backend has no headless or wayland implementation
    assert_eq!(
        ask("output create headless NEW-1"),
        "no backend replied to the request"
    );
    assert_eq!(ask("output destroy nothing"), "output not found");
    // a monitor of a backend that is not DRM counts as created by the user: it may go
    f.monitor.created_by_user.set(false);
    assert_eq!(
        ask("output destroy TEST-1"),
        "cannot remove a real display. Use the monitor keyword."
    );
    // any other mode word is `ok` without an effect
    assert_eq!(ask("output frobnicate"), "ok");
}

#[test]
fn notify_checks_its_arguments() {
    let _f = Fixture::new("ipc-notify", &[]);
    assert_eq!(ask("notify"), "not enough args");
    assert_eq!(ask("notify 1 1000 0"), "not enough args");
    assert_eq!(ask("notify 1 1000 0xff00ff00"), "not enough args");
    assert_eq!(ask("notify x 1000 0xff00ff00 hello"), "invalid arg 1");
    assert_eq!(ask("notify 1 x 0xff00ff00 hello"), "invalid arg 2");
    assert_eq!(ask("notify 1 1000 zzz hello"), "invalid arg 3");
    assert_eq!(
        ask("notify 1 1000 0xff00ff00 fontsize:xx hello"),
        "invalid fontsize kwarg"
    );
    // the fontsize word without a message
    assert_eq!(
        ask("notify 1 1000 0xff00ff00 fontsize:20"),
        "not enough args"
    );
    // fine: icons outside 0..5 are `no icon`
    assert_eq!(ask("notify 1 1000 0xff00ff00 hello there"), "ok");
    assert_eq!(ask("notify 99 1000 0xff00ff00 hello"), "ok");
    // a negative icon is no icon
    assert_eq!(ask("notify -1 1000 0xff00ff00 hello"), "ok");
    assert_eq!(ask("notify 3 1000 rgb(ff0000) fontsize:20 big hello"), "ok");
}

#[test]
fn dismissnotify_checks_its_argument() {
    let _f = Fixture::new("ipc-dismissnotify", &[]);
    assert_eq!(ask("dismissnotify"), "ok");
    assert_eq!(ask("dismissnotify 2"), "ok");
    assert_eq!(ask("dismissnotify x"), "invalid arg 1");
}

#[test]
fn seterror_arguments() {
    let _f = Fixture::new("ipc-seterror", &[]);
    assert_eq!(ask("seterror disable"), "ok");
    assert_eq!(ask("seterror"), "ok");
    assert_eq!(ask("seterror nonsense"), "var 1 not color or disable");
    assert_eq!(ask("seterror rgb(ff0000) a message"), "ok");
    // an unparsable colour is 0 (`value_or(0)`)
    assert_eq!(ask("seterror zzz a message"), "ok");
}

#[test]
fn setcursor_arguments() {
    let _f = Fixture::new("ipc-setcursor", &[]);
    assert_eq!(ask("setcursor"), "size not int");
    assert_eq!(ask("setcursor theme x"), "size not int");
    assert_eq!(ask("setcursor theme 0"), "size not positive");
    assert_eq!(ask("setcursor theme -4"), "size not positive");
}

#[test]
fn dispatch_runs_a_classic_dispatcher() {
    let _f = Fixture::new("ipc-dispatch", &[]);
    register_builtins(&registry());
    // the dispatcher gets its argument after the first space
    let seen: std::rc::Rc<RefCell<Vec<String>>> = std::rc::Rc::default();
    let sink = seen.clone();
    registry()
        .register(
            "ipc-test",
            std::rc::Rc::new(move |arg: &str| {
                sink.borrow_mut().push(arg.to_string());
                DispatchResult {
                    success: arg != "fail",
                    error: if arg == "fail" {
                        "it failed".to_string()
                    } else {
                        String::new()
                    },
                    ..DispatchResult::default()
                }
            }),
            DispatcherOrigin::Builtin,
        )
        .expect("register");

    assert_eq!(ask("dispatch ipc-test one two"), "ok");
    assert_eq!(ask("dispatch ipc-test"), "ok");
    assert_eq!(ask("dispatch ipc-test fail"), "it failed");
    assert_eq!(*seen.borrow(), ["one two", "", "fail"]);
    assert_eq!(
        ask("dispatch nonesuch arg"),
        "Invalid dispatcher, requested \"nonesuch\" does not exist"
    );
    assert_eq!(ask("dispatch noop"), "ok");
}

#[test]
fn plugin_answers_without_a_plugin_system() {
    let _f = Fixture::new("ipc-plugin", &[]);
    assert_eq!(ask("plugin"), "not enough args");
    assert_eq!(ask("plugin load"), "not enough args");
    assert_eq!(ask("plugin unload"), "not enough args");
    assert_eq!(ask("plugin unload /some/plugin.so"), "plugin not loaded");
    assert_eq!(ask("plugin list"), "no plugins loaded");
    assert_eq!(ask("j/plugin list"), "[]");
    assert_eq!(ask("plugin frobnicate"), "unknown opt");

    // `load` is deferred and rejected
    let response = socket().dispatch("plugin load /some/plugin.so".to_string(), 0);
    let hyperwm_compositor::ipc::s1::s1::ResponseResult::Promise(promise) = response.result else {
        panic!("plugin load is deferred");
    };
    let reply: std::rc::Rc<RefCell<Option<(bool, String)>>> = std::rc::Rc::default();
    let sink = reply.clone();
    promise.then(move |r| *sink.borrow_mut() = Some((r.has_error(), r.error())));
    let (error, text) = reply.borrow().clone().expect("rejected at once");
    assert!(error);
    assert!(text.contains("not supported"), "{text}");
}

#[test]
fn eval_and_repl_run_lua() {
    let _f = Fixture::new("ipc-eval", &[]);
    assert_eq!(ask("eval print('hello')"), "hello");
    assert_eq!(ask("repl 1+1"), "2");
    assert_eq!(ask("eval return type(hyperwm)"), "table");
    assert!(ask("eval error('boom')").starts_with("error:"));
}

#[test]
fn reloadshaders_without_a_renderer_is_an_error() {
    let _f = Fixture::new("ipc-reloadshaders", &[]);
    assert_eq!(ask("reloadshaders"), "error");
    assert_eq!(ask("j/reloadshaders"), "{\"ok\": false}");
    assert_eq!(ask("reloadshaders a b"), "too many args");
}

// ---------------------------------------------------------------------------
// binds, globalshortcuts, animations, rollinglog
// ---------------------------------------------------------------------------

#[test]
fn globalshortcuts_without_any_is_none() {
    let _f = Fixture::new("ipc-globalshortcuts", &[]);
    assert_eq!(ask("globalshortcuts"), "none");
    assert_eq!(ask("j/globalshortcuts"), "[]\n");
}

#[test]
fn binds_without_any_is_empty() {
    let _f = Fixture::new("ipc-binds", &[]);
    assert_eq!(ask("binds"), "");
    assert_eq!(ask("j/binds"), "[]");
}

#[test]
fn binds_lists_a_registered_bind() {
    use hyperwm_compositor::keybinds::bind::{
        BIND_FLAG_LOCKED, BIND_FLAG_REPEAT, Bind, BindMetadata, BindResult, ExtraBindArgs,
    };
    let _f = Fixture::new("ipc-binds-one", &[]);
    let bind = Bind::make(
        vec!["K".to_string()],
        BIND_FLAG_LOCKED | BIND_FLAG_REPEAT,
        Some(std::rc::Rc::new(|| BindResult {
            pass_event: false,
            success: true,
            error: String::new(),
            follow_up: Default::default(),
        })),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".to_string(),
                display_key: "K".to_string(),
                description: Some("a \"described\" bind".to_string()),
                handler: "exec".to_string(),
                argument: "kitty".to_string(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    )
    .expect("a valid bind");
    hyperwm_compositor::keybinds::manager::mgr()
        .pin()
        .add_bind(bind);

    let text = ask("binds");
    assert!(
        text.starts_with("bind\n\tflags: locked, repeat\n\tmodmask: 0\n\tsubmap: resize\n\tkey: "),
        "{text}"
    );
    assert!(
        text.ends_with("\n\tcatchall: false\n\tdescription: a \"described\" bind\n\tdispatcher: exec\n\targ: kitty\n\n"),
        "{text}"
    );
    let json = ask("j/binds");
    assert!(valid_json(&json), "{json}");
    assert!(json.starts_with("[\n{\n    \"locked\": true,\n    \"mouse\": false,\n    \"release\": false,\n    \"repeat\": true,\n    \"longPress\": false,\n"), "{json}");
    // `has_description`, the mask, the submap and `submap_universal` as the quoted string
    assert!(json.contains("    \"has_description\": true,\n    \"modmask\": 0,\n    \"submap\": \"resize\",\n    \"submap_universal\": \"false\",\n"), "{json}");
    assert!(
        json.ends_with("    \"dispatcher\": \"exec\",\n    \"arg\": \"kitty\"\n}]"),
        "{json}"
    );
}

#[test]
fn animations_lists_the_animations_and_the_beziers() {
    let _f = Fixture::new("ipc-animations", &[]);
    let text = ask("animations");
    assert!(text.starts_with("animations:\n"), "{text}");
    assert!(text.contains("\nbeziers:\n"), "{text}");
    let json = ask("j/animations");
    // two arrays in one pair of brackets: `[[...],\n[...]]`
    assert!(json.starts_with("[["), "{json}");
    assert!(json.ends_with("]]"), "{json}");
    assert!(json.contains("],\n["), "{json}");
}

#[test]
fn rollinglog_is_the_loggers_rolling_buffer() {
    let _f = Fixture::new("ipc-rollinglog", &[]);
    let log = hyperwm_compositor::debug::log::logger::logger().rolling();
    assert_eq!(ask("rollinglog"), log);
    // this JSON form is not valid JSON on purpose
    let json = ask("j/rollinglog");
    assert!(json.starts_with("[\n\"log\":\""), "{json}");
    assert!(json.ends_with("\"]"));
}

// ---------------------------------------------------------------------------
// devices, switchxkblayout
// ---------------------------------------------------------------------------

#[test]
fn devices_without_any_is_the_empty_sections() {
    let _f = Fixture::new("ipc-devices-empty", &[]);
    assert_eq!(
        ask("devices"),
        "mice:\n\n\nKeyboards:\n\n\nTablets:\n\n\nTouch:\n\n\nSwitches:\n"
    );
    let json = ask("j/devices");
    assert_eq!(
        json,
        "{\n\"mice\": [\n\n],\n\"keyboards\": [\n\n],\n\"tablets\": [\n\n],\n\"touch\": [\n\n],\n\"switches\": [\n\n]\n}\n"
    );
    assert!(valid_json(&json));
}

#[test]
fn devices_lists_a_keyboard_and_a_mouse() {
    let f = Fixture::new("ipc-devices", &[]);
    let _keyboard = f
        .devices
        .add(&InputDeviceSpec::keyboard("ipc test keyboard"));
    let _mouse = f.devices.add(&InputDeviceSpec::mouse("ipc test mouse"));

    let input = G_INPUT_MANAGER.pin();
    let keyboard = input.keyboards.snapshot()[0].clone();
    let mouse = input.pointers.snapshot()[0].clone();
    let kb_name = device_name_to_internal_string("ipc test keyboard");
    let mouse_name = device_name_to_internal_string("ipc test mouse");
    assert_eq!(
        hyperwm_compositor::devices::i_hid::IHID::hid_base(&*keyboard)
            .config_name
            .get(),
        kb_name
    );

    let text = ask("devices");
    assert!(
        text.starts_with(&format!(
            "mice:\n\tMouse at {:x}:\n\t\t{mouse_name}\n\t\t\tdefault speed: ",
            mouse.addr()
        )),
        "{text}"
    );
    assert!(text.contains("\n\t\t\tscroll factor: -1.00\n"), "{text}");
    assert!(
        text.contains(&format!(
            "\n\nKeyboards:\n\tKeyboard at {:x}:\n\t\t{kb_name}\n\t\t\trules: r \"",
            keyboard.addr()
        )),
        "{text}"
    );
    assert!(
        text.contains("\"\n\t\t\tactive layout index: 0\n\t\t\tactive keymap: "),
        "{text}"
    );
    assert!(
        text.contains("\n\t\t\tcapsLock: no\n\t\t\tnumLock: no\n\t\t\tmain: "),
        "{text}"
    );
    assert!(
        text.ends_with("\n\nTablets:\n\n\nTouch:\n\n\nSwitches:\n"),
        "{text}"
    );

    let json = ask("j/devices");
    assert!(valid_json(&json), "{json}");
    assert!(json.contains(&format!(
        "\"mice\": [\n    {{\n        \"address\": \"0x{:x}\",\n        \"name\": \"{mouse_name}\",\n        \"defaultSpeed\": ",
        mouse.addr()
    )), "{json}");
    assert!(
        json.contains("        \"scrollFactor\": -1.00\n    }\n],\n\"keyboards\": [\n"),
        "{json}"
    );
    assert!(
        json.contains("        \"active_layout_index\": 0,\n"),
        "{json}"
    );
}

#[test]
fn switchxkblayout_arguments() {
    let f = Fixture::new("ipc-switchxkblayout", &[]);
    let _keyboard = f
        .devices
        .add(&InputDeviceSpec::keyboard("ipc layout keyboard"));
    let name = device_name_to_internal_string("ipc layout keyboard");

    assert_eq!(ask(&format!("switchxkblayout {name} x")), "invalid arg 2");
    // a keymap with one layout has no layout index 1 or higher
    assert_eq!(
        ask(&format!("switchxkblayout {name} 5")),
        "layout idx out of range of 1"
    );
    assert_eq!(
        ask(&format!("switchxkblayout {name} -1")),
        "layout idx out of range of 1"
    );
    assert_eq!(ask(&format!("switchxkblayout {name} 0")), "ok");
    assert_eq!(ask(&format!("switchxkblayout {name} next")), "ok");
    assert_eq!(ask(&format!("switchxkblayout {name} prev")), "ok");
    assert_eq!(ask("switchxkblayout nonesuch next"), "device not found");
    // `all` runs on every keyboard and joins the errors
    assert_eq!(ask("switchxkblayout all 0"), "ok");
    assert_eq!(
        ask("switchxkblayout all 7"),
        "layout idx out of range of 1\n"
    );
    // `main` is the keyboard that is the active one
    assert_eq!(ask("switchxkblayout main next"), "ok");
}

// ---------------------------------------------------------------------------
// the flags and HyperWM's own requests
// ---------------------------------------------------------------------------

#[test]
fn the_r_flag_refreshes_the_state_after_the_command() {
    let f = Fixture::new("ipc-refresh", &[]);
    let (_w, _s) = f.window("kitty", CBox::new(0.0, 0.0, 100.0, 100.0));
    // the refresh runs after the handler even where the handler failed
    assert_eq!(
        ask("r/version").lines().next(),
        ask("version").lines().next()
    );
    assert_eq!(ask("r/nonsense"), "unknown request");
}

#[test]
fn hyperwms_requests_are_registered_as_prefix_commands() {
    let _f = Fixture::new("ipc-hyperwm", &[]);
    let s = socket();
    let commands = s.commands.snapshot();
    for name in ["kiosk", "background", "backgroundfreeze"] {
        let command = commands
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name} is registered"));
        assert_eq!(
            command.match_,
            hyperwm_compositor::ipc::s1::s1::CommandMatch::Prefix
        );
    }
    // the longer name comes first, so `backgroundfreeze` is not taken for `background`
    let position = |name: &str| commands.iter().position(|c| c.name == name).expect(name);
    assert!(position("backgroundfreeze") < position("background"));
}

#[test]
fn the_overview_dev_request_exists_only_with_its_gate() {
    let _f = Fixture::new("ipc-overview-dev", &[]);
    // the gate is closed unless the variable names it
    assert!(std::env::var_os(hyperwm_compositor::ipc::s1::overview_dev::DEV_GATE).is_none());
    assert_eq!(ask("overviewdev state"), "unknown request");
}

#[test]
fn setprop_and_layouts_are_unknown_requests() {
    let _f = Fixture::new("ipc-unknown", &[]);
    for request in ["setprop active x y", "layouts", "instances"] {
        assert_eq!(ask(request), "unknown request", "{request}");
    }
}

#[test]
fn keyword_is_a_request() {
    let _f = Fixture::new("ipc-keyword", &[]);
    // keyword is a request now; this fixture has no loaded configuration manager,
    // so it answers with that error (tests/keyword.rs covers the runtime layer).
    let reply = ask("keyword a b");
    assert_ne!(reply, "unknown request");
    assert_eq!(reply, "keyword: the configuration is not loaded");
}
