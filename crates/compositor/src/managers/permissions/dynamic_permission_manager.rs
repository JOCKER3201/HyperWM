// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The prompt is `hyperwm-dialog` through AsyncDialogBox.
//
// A client is an `Option<Client>` (hyperwm-wayland-server's handle, compared by identity); the rule's client destroy listener is a listener on the client's `destroy` event, dropped with the rule.
// Binary patterns are matched with the regex crate, anchored as `^(?:pattern)\z`; a pattern that does not compile logs an error and matches nothing.
// The variants of `promise_for` are `promise_for_client`, `promise_for_key` and `promise_for_pid`.
// Rules are created by the manager only: `DynamicPermissionRule::new_config` and `new_user` are private to this module.
// `config_rules()` gives the configured rules as data, for the configuration's tests and introspection.
// Binary names come from helpers/misc_functions.

use std::collections::HashMap;

use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::Client;
use regex::Regex;

use crate::config::config_value::ConfigValue;
use crate::helpers::async_dialog_box::AsyncDialogBox;
use crate::helpers::defer::promise::{Promise, PromiseResolver};
use crate::helpers::misc_functions::{binary_name_for_pid, binary_name_for_wl_client};
use crate::i18n::engine::{I18nKeys, i18n_engine};
use crate::log;

/// The dynamic permission type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DynamicPermissionType {
    #[default]
    Unknown = 0,
    Screencopy,
    Plugin,
    Keyboard,
    CursorPos,
    InputCapture,
}

/// The dynamic permission rule source.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DynamicPermissionRuleSource {
    #[default]
    Unknown = 0,
    Config,
    RuntimeUser,
}

/// The dynamic permission allow mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DynamicPermissionAllowMode {
    #[default]
    Unknown = 0,
    Deny,
    Ask,
    Allow,
    /// popup is open
    Pending,
}

pub const SPECIAL_PID_TYPE_CONFIG: i32 = -3;
pub const SPECIAL_PID_TYPE_NONE: i32 = -2;

/// A rule from the configuration (a dynamic permission rule with the
/// config source), as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigPermissionRule {
    pub binary_path: String,
    pub type_: DynamicPermissionType,
    pub mode: DynamicPermissionAllowMode,
}

/// The compiled binary regex of a configuration rule (`None` inside for a
/// pattern that does not compile).
struct BinaryRegex {
    source: String,
    regex: Option<Regex>,
}

impl BinaryRegex {
    fn new(pattern: &str) -> BinaryRegex {
        let regex = match Regex::new(&format!(r"^(?:{pattern})\z")) {
            Ok(r) => Some(r),
            Err(e) => {
                log!(
                    Err,
                    "DynamicPermissionRule: invalid regex '{}': {}",
                    pattern,
                    e
                );
                None
            }
        };
        BinaryRegex {
            source: pattern.to_string(),
            regex,
        }
    }

    fn full_match(&self, text: &str) -> bool {
        self.regex.as_ref().is_some_and(|r| r.is_match(text))
    }
}

/// The dynamic permission rule.
pub struct DynamicPermissionRule {
    type_: DynamicPermissionType,
    source: DynamicPermissionRuleSource,
    client: Option<Client>,
    binary_path: Mut<String>,
    binary_regex: Option<BinaryRegex>,
    key_string: Mut<String>,
    pid: Mut<i32>,

    allow_mode: Mut<DynamicPermissionAllowMode>,
    /// for pending
    dialog_box: Mut<Sp<AsyncDialogBox>>,
    /// for pending
    promise: Mut<Sp<Promise<String>>>,
    /// for external promise
    promise_resolver_for_external: Mut<Sp<PromiseResolver<DynamicPermissionAllowMode>>>,

    /// The client's destroy listener.
    destroy_listener: Mut<ListenerHandle>,
}

impl Object for DynamicPermissionRule {
    /// Releases the resources of the object.
    fn destructor(&self) {
        if self.client.is_some() {
            self.destroy_listener.set(ListenerHandle::default());
        }

        if self.dialog_box.valid() && self.dialog_box.pin().is_running() {
            self.dialog_box.pin().kill();
        }
    }
}
hyperwm_utils::impl_castable!(DynamicPermissionRule);

/// The client's destroy handler.
fn client_destroy_internal(client: &Client) {
    if let Some(mgr) = G_DYNAMIC_PERMISSION_MANAGER.try_pin() {
        mgr.remove_rules_for_client(Some(client));
    }
}

impl DynamicPermissionRule {
    /// Creates a config rule from a binary path regex, a type and a default
    /// allow mode.
    fn new_config(
        binary_path_regex: &str,
        type_: DynamicPermissionType,
        default_allow_mode: DynamicPermissionAllowMode,
    ) -> DynamicPermissionRule {
        DynamicPermissionRule {
            type_,
            source: DynamicPermissionRuleSource::Config,
            client: None,
            binary_path: Mut::new(String::new()),
            binary_regex: Some(BinaryRegex::new(binary_path_regex)),
            key_string: Mut::new(String::new()),
            pid: Mut::new(0),
            allow_mode: Mut::new(default_allow_mode),
            dialog_box: Mut::new(Sp::null()),
            promise: Mut::new(Sp::null()),
            promise_resolver_for_external: Mut::new(Sp::null()),
            destroy_listener: Mut::new(ListenerHandle::default()),
        }
    }

    /// Creates a user rule for a client, a type and a default allow mode.
    fn new_user(
        client: Option<&Client>,
        type_: DynamicPermissionType,
        default_allow_mode: DynamicPermissionAllowMode,
    ) -> DynamicPermissionRule {
        let s = DynamicPermissionRule {
            type_,
            source: DynamicPermissionRuleSource::RuntimeUser,
            client: client.cloned(),
            binary_path: Mut::new(String::new()),
            binary_regex: None,
            key_string: Mut::new(String::new()),
            pid: Mut::new(0),
            allow_mode: Mut::new(default_allow_mode),
            dialog_box: Mut::new(Sp::null()),
            promise: Mut::new(Sp::null()),
            promise_resolver_for_external: Mut::new(Sp::null()),
            destroy_listener: Mut::new(ListenerHandle::default()),
        };
        if let Some(client) = client {
            s.destroy_listener
                .set(client.events().destroy.listen(client_destroy_internal));
        }
        s
    }

    pub fn client(&self) -> Option<Client> {
        self.client.clone()
    }

    /// The rule's type.
    pub fn type_(&self) -> DynamicPermissionType {
        self.type_
    }

    /// The rule's source.
    pub fn source(&self) -> DynamicPermissionRuleSource {
        self.source
    }

    /// The rule's mode.
    pub fn allow_mode(&self) -> DynamicPermissionAllowMode {
        self.allow_mode.get()
    }

    /// The remembered binary path.
    pub fn binary_path(&self) -> String {
        self.binary_path.get()
    }

    /// The key of a rule without a client.
    pub fn key_string(&self) -> String {
        self.key_string.get()
    }

    /// The pid of a rule asked for a key.
    pub fn pid(&self) -> i32 {
        self.pid.get()
    }

    /// The prompt of a pending rule.
    pub fn dialog_box(&self) -> Sp<AsyncDialogBox> {
        self.dialog_box.get()
    }
}

fn permission_to_string(type_: DynamicPermissionType) -> &'static str {
    match type_ {
        DynamicPermissionType::Unknown => "PERMISSION_TYPE_UNKNOWN",
        DynamicPermissionType::Screencopy => "PERMISSION_TYPE_SCREENCOPY",
        DynamicPermissionType::Plugin => "PERMISSION_TYPE_PLUGIN",
        DynamicPermissionType::Keyboard => "PERMISSION_TYPE_KEYBOARD",
        DynamicPermissionType::CursorPos => "PERMISSION_TYPE_CURSOR_POS",
        DynamicPermissionType::InputCapture => "PERMISSION_TYPE_INPUT_CAPTURE",
    }
}

fn special_pid_to_string(type_: i32) -> &'static str {
    match type_ {
        SPECIAL_PID_TYPE_CONFIG => "config",
        _ => "",
    }
}

/// The client's address in logs (`rc<uintptr_t>(client)`).
fn client_addr(client: Option<&Client>) -> usize {
    client.map_or(0, |c| c.addr())
}

/// The part of the binary path after the last '/', when it has one.
fn base_name(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => path[i + 1..].to_string(),
        None => path.to_string(),
    }
}

/// The dynamic permission manager.
#[derive(Default)]
pub struct DynamicPermissionManager {
    rules: Mut<Vec<Sp<DynamicPermissionRule>>>,
}

impl Object for DynamicPermissionManager {}
hyperwm_utils::impl_castable!(DynamicPermissionManager);

impl DynamicPermissionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_config_permissions(&self) {
        self.rules
            .erase_if(|e| e.source == DynamicPermissionRuleSource::Config);
    }

    pub fn add_config_permission_rule(
        &self,
        binary_name: &str,
        type_: DynamicPermissionType,
        mode: DynamicPermissionAllowMode,
    ) {
        self.rules
            .push(make_shared(DynamicPermissionRule::new_config(
                binary_name,
                type_,
                mode,
            )));
    }

    /// If the rule is "ask", or
    /// missing, pops up a dialog and returns pending until the user agrees
    /// (and keeps returning deny if the user does not agree).
    pub fn client_permission_mode(
        &self,
        client: Option<&Client>,
        permission: DynamicPermissionType,
    ) -> DynamicPermissionAllowMode {
        let pperm = ConfigValue::<i64>::new("ecosystem:enforce_permissions");

        if pperm.get() == 0 {
            return DynamicPermissionAllowMode::Allow;
        }

        let lookup = binary_name_for_wl_client(client);

        log!(
            Trace,
            "DynamicPermissionManager::client_has_permission: checking permission {} for client {:x} (binary {})",
            permission_to_string(permission),
            client_addr(client),
            match &lookup {
                Ok(v) => v.clone(),
                Err(e) => format!("lookup failed: {e}"),
            }
        );

        // first, check if we have the client + perm combo in our cache.
        let mut it = self
            .rules
            .find(|e| e.client.as_ref() == client && e.type_ == permission);
        if it.is_none() {
            log!(
                Trace,
                "DynamicPermissionManager::client_has_permission: permission not cached, checking binary name"
            );

            match &lookup {
                Err(_) => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: binary name check failed"
                    );
                }
                Ok(client_binary_path) => {
                    let binname = base_name(client_binary_path);
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: binary path {}, name {}",
                        client_binary_path,
                        binname
                    );

                    it = self.rules.find(|e| {
                        if e.type_ != permission {
                            return false; // wrong perm
                        }

                        let binary_path = e.binary_path.borrow();
                        if !binary_path.is_empty() && *binary_path == *client_binary_path {
                            return true; // matches binary path
                        }

                        let Some(regex) = &e.binary_regex else {
                            return false; // a client rule
                        };

                        // regex match
                        regex.full_match(client_binary_path)
                    });

                    match &it {
                        None => log!(
                            Trace,
                            "DynamicPermissionManager::client_has_permission: no rule for binary"
                        ),
                        Some(rule) => match rule.allow_mode.get() {
                            DynamicPermissionAllowMode::Allow => {
                                log!(
                                    Trace,
                                    "DynamicPermissionManager::client_has_permission: permission allowed by config rule"
                                );
                                return DynamicPermissionAllowMode::Allow;
                            }
                            DynamicPermissionAllowMode::Deny => {
                                log!(
                                    Trace,
                                    "DynamicPermissionManager::client_has_permission: permission denied by config rule"
                                );
                                return DynamicPermissionAllowMode::Deny;
                            }
                            DynamicPermissionAllowMode::Pending => {
                                log!(
                                    Trace,
                                    "DynamicPermissionManager::client_has_permission: permission pending by config rule"
                                );
                                return DynamicPermissionAllowMode::Pending;
                            }
                            _ => log!(
                                Trace,
                                "DynamicPermissionManager::client_has_permission: permission ask by config rule"
                            ),
                        },
                    }
                }
            }
        } else if let Some(rule) = &it {
            match rule.allow_mode.get() {
                DynamicPermissionAllowMode::Allow => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission allowed before by user"
                    );
                    return DynamicPermissionAllowMode::Allow;
                }
                DynamicPermissionAllowMode::Deny => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission denied before by user"
                    );
                    return DynamicPermissionAllowMode::Deny;
                }
                DynamicPermissionAllowMode::Pending => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission pending before by user"
                    );
                    return DynamicPermissionAllowMode::Pending;
                }
                _ => {}
            }
        }

        // if we are here, we need to ask, that's the fallback for all these (keyboards won't come here)
        self.ask_for_permission(client, &lookup.unwrap_or_default(), permission, 0);

        DynamicPermissionAllowMode::Pending
    }

    /// For plugins
    /// and keyboards; pid 0 means unknown.
    pub fn client_permission_mode_with_string(
        &self,
        pid: i32,
        str_: &str,
        permission: DynamicPermissionType,
    ) -> DynamicPermissionAllowMode {
        let pperm = ConfigValue::<i64>::new("ecosystem:enforce_permissions");

        if pperm.get() == 0 {
            return DynamicPermissionAllowMode::Allow;
        }

        let mut lookup: Result<String, String> = Err(String::new());

        if pid > 0 {
            lookup = binary_name_for_pid(pid);

            log!(
                Trace,
                "DynamicPermissionManager::client_has_permission: checking permission {} for key {} (binary {})",
                permission_to_string(permission),
                str_,
                match &lookup {
                    Ok(v) => v.clone(),
                    Err(e) => format!("lookup failed: {e}"),
                }
            );
        }

        // first, check if we have the client + perm combo in our cache.
        let mut it = self.rules.find(|e| {
            *e.key_string.borrow() == str_
                && pid != 0
                && pid == e.pid.get()
                && e.type_ == permission
        });
        if it.is_none() {
            log!(
                Trace,
                "DynamicPermissionManager::client_has_permission: permission not cached, checking key"
            );

            it = self.rules.find(|e| {
                if e.type_ != permission {
                    return false; // wrong perm
                }

                let Some(regex) = &e.binary_regex else {
                    return false; // no regex
                };

                // regex match
                regex.full_match(str_) || lookup.as_ref().is_ok_and(|l| regex.full_match(l))
            });

            match &it {
                None => log!(
                    Trace,
                    "DynamicPermissionManager::client_has_permission: no rule for key"
                ),
                Some(rule) => match rule.allow_mode.get() {
                    DynamicPermissionAllowMode::Allow => {
                        log!(
                            Trace,
                            "DynamicPermissionManager::client_has_permission: permission allowed by config rule"
                        );
                        return DynamicPermissionAllowMode::Allow;
                    }
                    DynamicPermissionAllowMode::Deny => {
                        log!(
                            Trace,
                            "DynamicPermissionManager::client_has_permission: permission denied by config rule"
                        );
                        return DynamicPermissionAllowMode::Deny;
                    }
                    DynamicPermissionAllowMode::Pending => {
                        log!(
                            Trace,
                            "DynamicPermissionManager::client_has_permission: permission pending by config rule"
                        );
                        return DynamicPermissionAllowMode::Pending;
                    }
                    DynamicPermissionAllowMode::Ask => {
                        log!(
                            Trace,
                            "DynamicPermissionManager::client_has_permission: permission ask by config rule"
                        );
                        self.ask_for_permission(None, str_, permission, pid);
                        return DynamicPermissionAllowMode::Pending;
                    }
                    _ => log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission ask by config rule"
                    ),
                },
            }
        } else if let Some(rule) = &it {
            match rule.allow_mode.get() {
                DynamicPermissionAllowMode::Allow => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission allowed before by user"
                    );
                    return DynamicPermissionAllowMode::Allow;
                }
                DynamicPermissionAllowMode::Deny => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission denied before by user"
                    );
                    return DynamicPermissionAllowMode::Deny;
                }
                DynamicPermissionAllowMode::Pending => {
                    log!(
                        Trace,
                        "DynamicPermissionManager::client_has_permission: permission pending before by user"
                    );
                    return DynamicPermissionAllowMode::Pending;
                }
                _ => {}
            }
        }

        // keyboards are allow default
        if permission == DynamicPermissionType::Keyboard {
            return DynamicPermissionAllowMode::Allow;
        }

        // if we are here, we need to ask.
        self.ask_for_permission(None, str_, permission, pid);

        DynamicPermissionAllowMode::Pending
    }

    /// Asks the user for a permission (`pid` is 0 by default).
    fn ask_for_permission(
        &self,
        client: Option<&Client>,
        binary_path: &str,
        type_: DynamicPermissionType,
        pid: i32,
    ) {
        let rule = make_shared(DynamicPermissionRule::new_user(
            client,
            type_,
            DynamicPermissionAllowMode::Pending,
        ));
        self.rules.push(rule.clone());

        if client.is_none() {
            rule.key_string.set(binary_path.to_string());
        }

        rule.pid.set(pid);

        let engine = i18n_engine();
        let vars = |pairs: &[(&str, String)]| -> HashMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect()
        };

        let app_name = if binary_path.is_empty() {
            engine.localize(
                I18nKeys::PermissionUnknownWaylandApp,
                &vars(&[("wayland_id", format!("{:x}", client_addr(client)))]),
            )
        } else if client.is_some() {
            base_name(binary_path)
        } else if pid < 0 {
            special_pid_to_string(pid).to_string()
        } else {
            let lookup = binary_name_for_pid(pid);
            lookup.unwrap_or_else(|_| {
                engine.localize(I18nKeys::PermissionUnknownName, &HashMap::new())
            })
        };

        let mut description = match rule.type_ {
            DynamicPermissionType::Screencopy => engine.localize(
                I18nKeys::PermissionRequestScreencopy,
                &vars(&[("app", app_name.clone())]),
            ),
            DynamicPermissionType::CursorPos => engine.localize(
                I18nKeys::PermissionRequestCursorPos,
                &vars(&[("app", app_name.clone())]),
            ),
            DynamicPermissionType::Plugin => engine.localize(
                I18nKeys::PermissionRequestPlugin,
                &vars(&[
                    ("app", app_name.clone()),
                    ("plugin", binary_path.to_string()),
                ]),
            ),
            DynamicPermissionType::Keyboard => engine.localize(
                I18nKeys::PermissionRequestKeyboard,
                &vars(&[("keyboard", binary_path.to_string())]),
            ),
            DynamicPermissionType::Unknown => engine.localize(
                I18nKeys::PermissionRequestUnknown,
                &vars(&[("app", app_name.clone())]),
            ),
            DynamicPermissionType::InputCapture => engine.localize(
                I18nKeys::PermissionRequestInputCapture,
                &vars(&[("app", app_name.clone())]),
            ),
        };

        let allow = engine.localize(I18nKeys::PermissionAllow, &HashMap::new());
        let allow_and_remember =
            engine.localize(I18nKeys::PermissionAllowAndRemember, &HashMap::new());
        let allow_once = engine.localize(I18nKeys::PermissionAllowOnce, &HashMap::new());
        let deny = engine.localize(I18nKeys::PermissionDeny, &HashMap::new());

        let options = if !binary_path.is_empty() && client.is_some() {
            description += &format!(
                "<br/><br/><i>{}</i>",
                engine.localize(I18nKeys::PermissionPersistenceHint, &HashMap::new())
            );
            vec![deny.clone(), allow_and_remember.clone(), allow_once.clone()]
        } else {
            vec![deny.clone(), allow.clone()]
        };

        rule.dialog_box.set(AsyncDialogBox::create(
            &engine.localize(I18nKeys::PermissionTitle, &HashMap::new()),
            &description,
            options,
        ));

        if !rule.dialog_box.valid() {
            log!(
                Err,
                "DynamicPermissionManager::ask_for_permission: hyperwm-dialog likely missing, cannot ask! Disabling permission control..."
            );
            rule.allow_mode.set(DynamicPermissionAllowMode::Allow);
            return;
        }
        rule.dialog_box.pin().priority.set(true);

        rule.promise.set(rule.dialog_box.pin().open());
        // a dialog that failed to open gives a null promise; the rule stays pending.
        if !rule.promise.valid() {
            log!(
                Err,
                "DynamicPermissionManager::ask_for_permission: the dialog could not be opened"
            );
            return;
        }

        let r: Wp<DynamicPermissionRule> = rule.downgrade();
        let binary_path = binary_path.to_string();
        rule.promise.pin().then(move |pr| {
            let Some(r) = r.try_pin() else {
                return;
            };

            if pr.has_error() {
                // not reachable for now
                log!(Trace, "DynamicPermissionRule: error spawning dialog box");
                if r.promise_resolver_for_external.valid() {
                    r.promise_resolver_for_external
                        .pin()
                        .reject("error spawning dialog box");
                }
                r.promise_resolver_for_external.reset();
                return;
            }

            let result = pr.result();

            log!(Trace, "DynamicPermissionRule: user returned {}", result);

            if result.starts_with(&allow_once) {
                r.allow_mode.set(DynamicPermissionAllowMode::Allow);
            } else if result.starts_with(&deny) {
                r.allow_mode.set(DynamicPermissionAllowMode::Deny);
                r.binary_path.set(binary_path.clone());
            } else if result.starts_with(&allow_and_remember) {
                r.allow_mode.set(DynamicPermissionAllowMode::Allow);
                r.binary_path.set(binary_path.clone());
            } else if result.starts_with(&allow) {
                r.allow_mode.set(DynamicPermissionAllowMode::Allow);
            }

            if r.promise_resolver_for_external.valid() {
                r.promise_resolver_for_external
                    .pin()
                    .resolve(r.allow_mode.get());
            }

            r.promise.reset();
            r.promise_resolver_for_external.reset();
        });
    }

    /// The external promise of `rule` (the shared tail of `promise_for`).
    fn promise_for_rule(
        rule: Option<Sp<DynamicPermissionRule>>,
    ) -> Sp<Promise<DynamicPermissionAllowMode>> {
        let Some(rule) = rule else {
            return Sp::null();
        };

        if !rule.promise.valid() {
            return Sp::null();
        }

        if rule.promise_resolver_for_external.valid() {
            return Sp::null();
        }

        Promise::make(|r| rule.promise_resolver_for_external.set(r))
    }

    /// A promise for the result; null if
    /// one was already requested for the client or the state is not pending.
    pub fn promise_for_client(
        &self,
        client: Option<&Client>,
        permission: DynamicPermissionType,
    ) -> Sp<Promise<DynamicPermissionAllowMode>> {
        let rule = self
            .rules
            .find(|e| e.client.as_ref() == client && e.type_ == permission);
        Self::promise_for_rule(rule)
    }

    pub fn promise_for_key(
        &self,
        key: &str,
        permission: DynamicPermissionType,
    ) -> Sp<Promise<DynamicPermissionAllowMode>> {
        let rule = self
            .rules
            .find(|e| *e.key_string.borrow() == key && e.type_ == permission);
        Self::promise_for_rule(rule)
    }

    pub fn promise_for_pid(
        &self,
        pid: i32,
        key: &str,
        permission: DynamicPermissionType,
    ) -> Sp<Promise<DynamicPermissionAllowMode>> {
        let rule = self
            .rules
            .find(|e| e.pid.get() == pid && *e.key_string.borrow() == key && e.type_ == permission);
        Self::promise_for_rule(rule)
    }

    pub fn remove_rules_for_client(&self, client: Option<&Client>) {
        self.rules.erase_if(|e| e.client.as_ref() == client);
    }

    /// The configured rules, in order.
    pub fn config_rules(&self) -> Vec<ConfigPermissionRule> {
        self.rules
            .snapshot()
            .iter()
            .filter(|r| r.source == DynamicPermissionRuleSource::Config)
            .map(|r| ConfigPermissionRule {
                binary_path: r
                    .binary_regex
                    .as_ref()
                    .map(|b| b.source.clone())
                    .unwrap_or_default(),
                type_: r.type_,
                mode: r.allow_mode.get(),
            })
            .collect()
    }

    /// Every rule, in order, for tests and introspection.
    pub fn rules(&self) -> Vec<Sp<DynamicPermissionRule>> {
        self.rules.snapshot()
    }
}

global!(
    pub static G_DYNAMIC_PERMISSION_MANAGER: DynamicPermissionManager
);
