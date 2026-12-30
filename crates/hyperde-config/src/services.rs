// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The `services` list of `hyperde.lua` (`hyperde.service{}`): one supervised
// service per entry, as the `[[service]]` tables of the TOML file were.

use std::collections::BTreeMap;

use hypertk_luaconf::catalogue::Apply;
use hypertk_luaconf::stage::{Combine, Identity, InFile, ListOrder, ListSpec};
use hypertk_luaconf::value::Value;

use crate::MAX_SECONDS;
use crate::validate::words;

/// The options of a service entry.
const SERVICE_OPTIONS: [&str; 6] = [
    "name",
    "command",
    "optional",
    "restart_delay",
    "max_restarts",
    "restart_window",
];

/// One supervised service, validated.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceDef {
    /// Its name: plain, unique.
    pub name: String,
    /// The program and its arguments (looked up in the session's PATH).
    pub command: Vec<String>,
    /// A crash (non-zero exit) starts the service again after this many
    /// seconds, unless it crashed `max_restarts` times within
    /// `restart_window` seconds.
    pub restart_delay: f64,
    /// See `restart_delay`.
    pub max_restarts: u32,
    /// See `restart_delay`.
    pub restart_window: f64,
    /// An optional service whose program is not installed is left out
    /// ("unavailable") instead of failing.
    pub optional: bool,
}

impl ServiceDef {
    /// A service with the defaults (2 s, 5, 60 s, not optional).
    pub fn new(name: impl Into<String>, command: Vec<String>) -> ServiceDef {
        ServiceDef {
            name: name.into(),
            command,
            restart_delay: 2.0,
            max_restarts: 5,
            restart_window: 60.0,
            optional: false,
        }
    }
}

/// A plain service name: not empty, no `/`, not `.` or `..`.
fn is_plain_name(name: &str) -> bool {
    !(name.is_empty() || name.contains('/') || name == "." || name == "..")
}

/// A seconds field: a finite number from 0 to [`MAX_SECONDS`].
fn seconds(at: &dyn Fn(String) -> String, field: &str, value: &Value) -> Result<f64, String> {
    let number = match value {
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        _ => return Err(at(format!("'{field}' has the wrong type"))),
    };
    if !number.is_finite() {
        return Err(at(format!("'{field}' must be a finite number")));
    }
    if number < 0.0 {
        return Err(at(format!("'{field}' must not be negative")));
    }
    if number > MAX_SECONDS {
        return Err(at(format!("'{field}' must not be more than {MAX_SECONDS}")));
    }
    Ok(number)
}

/// Validates the fields of one `hyperde.service{}` call (in the order the
/// TOML file checked them: name, `optional`, `command`, `restart_delay`,
/// `max_restarts`, `restart_window`; an unknown option is an error) and
/// fills the defaults. The messages are the TOML file's, prefixed with the
/// service.
pub fn service_def(fields: &[(String, Value)]) -> Result<ServiceDef, String> {
    let field = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    let name = match field("name") {
        None => "",
        Some(Value::Str(name)) => name.as_str(),
        Some(_) => return Err("service: 'name' has the wrong type".to_owned()),
    };
    if !is_plain_name(name) {
        return Err("service: 'name' must be a plain non-empty name".to_owned());
    }
    let at = |message: String| format!("service '{name}': {message}");

    let mut unknown: Vec<&str> = fields
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| !SERVICE_OPTIONS.contains(k))
        .collect();
    unknown.sort_unstable();
    unknown.dedup();
    if !unknown.is_empty() {
        let names: Vec<String> = unknown.iter().map(|n| format!("'{n}'")).collect();
        return Err(at(format!("unknown option {}", names.join(", "))));
    }

    let optional = match field("optional") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(at("'optional' must be true or false".to_owned())),
    };
    let command = match field("command").and_then(|v| words(v, false)) {
        Some(command) if !command.is_empty() => command,
        _ => {
            return Err(at(
                "'command' must be a non-empty list of strings".to_owned()
            ));
        }
    };
    let mut service = ServiceDef::new(name, command);
    service.optional = optional;
    if let Some(value) = field("restart_delay") {
        service.restart_delay = seconds(&at, "restart_delay", value)?;
    }
    if let Some(value) = field("max_restarts") {
        let count = match value {
            Value::Int(i) => *i,
            Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => *f as i64,
            _ => return Err(at("'max_restarts' has the wrong type".to_owned())),
        };
        if count < 0 {
            return Err(at("'max_restarts' must not be negative".to_owned()));
        }
        service.max_restarts = u32::try_from(count).unwrap_or(u32::MAX);
    }
    if let Some(value) = field("restart_window") {
        service.restart_window = seconds(&at, "restart_window", value)?;
    }
    Ok(service)
}

/// When a change to a service's option applies: the restart policy is read
/// whenever a service crashes, the rest when it starts.
pub fn service_field_apply(field: &str) -> Apply {
    match field {
        "restart_delay" | "max_restarts" | "restart_window" => Apply::Live,
        _ => Apply::NextLogin,
    }
}

fn name_identity(name: String) -> Identity {
    Identity(BTreeMap::from([("name".to_owned(), name)]))
}

/// The identity of an entry is its name; the whole entry is validated here,
/// because this is the one place the staging calls with every field.
fn service_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    service_def(fields).map(|service| Some(name_identity(service.name)))
}

/// `hyperde.remove("services", { name = "x" })`.
fn parse_service_identity(value: &Value) -> Result<Identity, String> {
    let Value::Map(table) = value else {
        return Err("services: an identity is a table such as { name = \"x\" }".to_owned());
    };
    let mut identity = BTreeMap::new();
    for (field, value) in table {
        match value {
            Value::Str(text) => {
                identity.insert(field.clone(), text.clone());
            }
            _ => {
                return Err(format!(
                    "services: identity field '{field}' must be a string"
                ));
            }
        }
    }
    Ok(Identity(identity))
}

/// The `services` list: identity `name`; a higher-rank file replaces the
/// entry of a lower one; the same name twice in one file is an error.
pub(crate) fn services_spec() -> ListSpec {
    ListSpec {
        name: "services",
        aliases: &["service"],
        order: ListOrder::LastWins,
        across: Combine::Replace,
        in_file: InFile::Error,
        identity_fields: &["name"],
        identity: service_identity,
        parse_identity: parse_service_identity,
    }
}

/// The portal's reading of the `services` list: the calls must not fail, and
/// nothing is checked or kept.
#[cfg(feature = "eval")]
fn lenient_identity(_: &[(String, Value)]) -> Result<Option<Identity>, String> {
    Ok(None)
}

#[cfg(feature = "eval")]
fn lenient_parse_identity(value: &Value) -> Result<Identity, String> {
    Ok(Identity(match value {
        Value::Map(table) => table
            .iter()
            .filter_map(|(k, v)| match v {
                Value::Str(s) => Some((k.clone(), s.clone())),
                _ => None,
            })
            .collect(),
        _ => BTreeMap::new(),
    }))
}

#[cfg(feature = "eval")]
pub(crate) fn lenient_services_spec() -> ListSpec {
    ListSpec {
        name: "services",
        aliases: &["service"],
        order: ListOrder::LastWins,
        across: Combine::Replace,
        in_file: InFile::Keep,
        identity_fields: &["name"],
        identity: lenient_identity,
        parse_identity: lenient_parse_identity,
    }
}
