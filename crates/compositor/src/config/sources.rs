// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Where the configuration's values come from, for the request socket
// (contract C.1 of the settings app): `j/configsources` is hypertk-luaconf's
// `SourcesReport` of the committed generation (every option a file sets with
// its winning write and the chain of the writes it overrides, every entry of
// the assembled lists with its identity and origins, and the runtime
// layer), `j/configfiles` its `FilesReport` (the planned files with their
// statuses, the switches and the load's errors). Both are serialised with
// hypertk-luaconf's serde wire format. `configsources` and `configfiles`
// without `j/` print the same as text for hyperctl.

//! The configuration's sources as reports for the request socket.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use hypertk_luaconf::paths::Program;
use hypertk_luaconf::plan::FileCheck;
use hypertk_luaconf::report::{
    ChainItem, ConfigError, EntrySource, FileReport, FileStatusReport, FilesReport, OptionSource,
    OriginReport, RuntimeSource as RuntimeSourceReport, SourcesReport,
};
use hypertk_luaconf::stage::FileStatus;
use hypertk_luaconf::value::Value;
use hyperwm_config::luaconf;

use super::config_manager::IConfigManager;
use super::lists::variant_to_value;
use super::manager::{LuaConfigManager, parse_error_text};
use super::runtime::RuntimeListOp;

/// The typed form of a value's classic text (an integer, a number, else
/// the text).
fn typed_text(text: &str) -> Value {
    if let Ok(i) = text.parse::<i64>() {
        return Value::Int(i);
    }
    if let Ok(f) = text.parse::<f64>() {
        if f.is_finite() {
            return Value::Float(f);
        }
    }
    Value::Str(text.to_string())
}

/// The `j/configsources` report of the manager's committed generation.
pub fn sources_report(mgr: &LuaConfigManager) -> SourcesReport {
    let generation = mgr.generation();
    let mut report = SourcesReport {
        generation: generation.as_ref().map_or(0, |g| g.id),
        program: Program::HyperWm,
        options: Vec::new(),
        lists: Vec::new(),
        runtime: Vec::new(),
    };

    if let Some(generation) = &generation {
        for (key, resolved) in generation.scalars() {
            let effective = luaconf::classic_name(&key).and_then(|c| mgr.effective_option(c));
            report.options.push(OptionSource {
                key: key.to_string(),
                value: resolved.value.clone(),
                effective,
                origin: OriginReport::from(&resolved.origin),
                chain: resolved
                    .chain
                    .iter()
                    .map(|(value, origin)| ChainItem {
                        value: value.clone(),
                        origin: OriginReport::from(origin),
                    })
                    .collect(),
            });
        }
        for spec in luaconf::list_specs() {
            for (index, assembled) in generation.assemble(&spec).into_iter().enumerate() {
                let entry = &assembled.entry;
                report.lists.push(EntrySource {
                    list: spec.name.to_string(),
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                    identity: entry.identity.as_ref().map(|i| i.0.clone()),
                    fields: entry.fields.iter().cloned().collect(),
                    origin: OriginReport::from(&entry.origin),
                    merged_from: assembled
                        .merged_from
                        .iter()
                        .map(OriginReport::from)
                        .collect(),
                    has_callback: entry.has_callback(),
                });
            }
        }
    }

    for info in mgr.runtime_values() {
        if info.id.is_some() {
            continue;
        }
        report.runtime.push(RuntimeSourceReport {
            key: Some(luaconf::option_path(&info.name).to_string()),
            list: None,
            value: typed_text(&info.value),
            kind: info.source.kind(),
        });
    }
    for list in hyperwm_config::schema::lists::LIST_KEYS {
        for op in mgr.runtime_list_ops(list.key) {
            let lua_name = luaconf::lua_list_name(list.key).unwrap_or(list.key);
            let value = match &op.op {
                RuntimeListOp::Add { entry, .. } => variant_to_value(entry),
                RuntimeListOp::Unbind { keys } => Value::Map(BTreeMap::from([(
                    "unbind".to_string(),
                    Value::Str(keys.clone()),
                )])),
                RuntimeListOp::Remove { identity } => Value::Map(BTreeMap::from([(
                    "remove".to_string(),
                    Value::Map(
                        identity
                            .0
                            .iter()
                            .map(|(k, v)| (k.clone(), Value::Str(v.clone())))
                            .collect(),
                    ),
                )])),
                RuntimeListOp::Reset => {
                    Value::Map(BTreeMap::from([("reset".to_string(), Value::Bool(true))]))
                }
            };
            report.runtime.push(RuntimeSourceReport {
                key: None,
                list: Some(lua_name.to_string()),
                value,
                kind: op.source.kind(),
            });
        }
    }
    report
}

/// The `j/configfiles` report of the manager's committed generation.
pub fn files_report(mgr: &LuaConfigManager) -> FilesReport {
    let generation = mgr.generation();
    let plan = mgr.plan();
    let locations = mgr.locations();
    let config_dir = locations
        .as_ref()
        .map(|l| l.config_dir.clone())
        .unwrap_or_default();
    let main_file = match (&plan, &locations) {
        (Some(plan), _) if plan.main_override.is_some() => {
            plan.main_override.clone().unwrap_or_default()
        }
        (_, Some(loc)) => loc.main_file(Program::HyperWm),
        _ => std::path::PathBuf::from(mgr.get_main_config_path()),
    };
    let files = generation
        .as_ref()
        .map(|g| {
            g.files
                .iter()
                .map(|(file, status)| FileReport {
                    path: file.path.clone(),
                    layer: file.kind,
                    rank: file.rank.0,
                    status: FileStatusReport::from(status),
                    error: match status {
                        FileStatus::Ok => None,
                        FileStatus::ReusedLastGood { error, .. }
                        | FileStatus::Skipped { error }
                        | FileStatus::Refused { error } => Some(error.clone()),
                    },
                    warning: match &file.check {
                        FileCheck::Warning(w) => Some(w.clone()),
                        _ => None,
                    },
                    dropped_callbacks: match status {
                        FileStatus::ReusedLastGood {
                            dropped_callbacks, ..
                        } => *dropped_callbacks,
                        _ => 0,
                    },
                })
                .collect()
        })
        .unwrap_or_default();
    let errors: Vec<ConfigError> = mgr
        .get_errors()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(parse_error_text)
        .collect();
    FilesReport {
        generation: generation.as_ref().map_or(0, |g| g.id),
        program: Program::HyperWm,
        config_dir,
        main_file,
        safe_mode: locations.as_ref().is_some_and(|l| l.safe_mode),
        autoreload: mgr.autoreload(),
        // The report type is HyperTK's; HyperWM has nothing to put there.
        unmigrated: None,
        files,
        errors,
    }
}

/// The JSON of `j/configsources`.
pub fn sources_json(mgr: &LuaConfigManager) -> String {
    serde_json::to_string(&sources_report(mgr)).unwrap_or_else(|e| error_json(&e.to_string()))
}

/// The JSON of `j/configfiles`.
pub fn files_json(mgr: &LuaConfigManager) -> String {
    serde_json::to_string(&files_report(mgr)).unwrap_or_else(|e| error_json(&e.to_string()))
}

fn error_json(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

fn value_text(v: &Value) -> String {
    match v {
        Value::Nil => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => format!("{f:?}"),
        Value::Str(s) => format!("{s:?}"),
        Value::List(items) => format!(
            "{{ {} }}",
            items.iter().map(value_text).collect::<Vec<_>>().join(", ")
        ),
        Value::Map(map) => format!(
            "{{ {} }}",
            map.iter()
                .map(|(k, v)| format!("{k} = {}", value_text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Function(_) => "<function>".into(),
    }
}

fn layer_name(layer: hypertk_luaconf::plan::LayerKind) -> &'static str {
    use hypertk_luaconf::plan::LayerKind;
    match layer {
        LayerKind::Builtin => "builtin",
        LayerKind::Defaults => "defaults",
        LayerKind::ModeDefaults => "mode_defaults",
        LayerKind::Module => "module",
        LayerKind::Main => "main",
        LayerKind::Runtime => "runtime",
    }
}

fn origin_line(origin: &OriginReport) -> String {
    let file = origin
        .file
        .as_ref()
        .map(|f| f.display().to_string())
        .unwrap_or_default();
    match origin.line {
        Some(line) => format!("{} {file}:{line}", layer_name(origin.layer)),
        None => format!("{} {file}", layer_name(origin.layer)),
    }
}

/// `configsources` as text: the options with the file that set them (and
/// what they override), the entries of the lists, the runtime values.
pub fn sources_text(mgr: &LuaConfigManager) -> String {
    let report = sources_report(mgr);
    let mut out = String::new();
    let _ = writeln!(out, "generation {}", report.generation);
    let _ = writeln!(out, "options:");
    for o in &report.options {
        let _ = write!(
            out,
            "\t{} = {}\t({})",
            o.key,
            value_text(&o.value),
            origin_line(&o.origin)
        );
        for c in &o.chain {
            let _ = write!(
                out,
                "; overrides {} ({})",
                value_text(&c.value),
                origin_line(&c.origin)
            );
        }
        out.push('\n');
    }
    let _ = writeln!(out, "lists:");
    for e in &report.lists {
        let _ = writeln!(
            out,
            "\t{}[{}] {}\t({})",
            e.list,
            e.index,
            value_text(&Value::Map(e.fields.clone())),
            origin_line(&e.origin)
        );
    }
    let _ = writeln!(out, "runtime:");
    for r in &report.runtime {
        let what = r.key.clone().or_else(|| r.list.clone()).unwrap_or_default();
        let _ = writeln!(out, "\t{:?} {} = {}", r.kind, what, value_text(&r.value));
    }
    out
}

/// `configfiles` as text: the switches and every planned file with its
/// status.
pub fn files_text(mgr: &LuaConfigManager) -> String {
    let report = files_report(mgr);
    let mut out = String::new();
    let _ = writeln!(out, "generation {}", report.generation);
    let _ = writeln!(out, "config dir: {}", report.config_dir.display());
    let _ = writeln!(out, "main file: {}", report.main_file.display());
    let _ = writeln!(out, "safe mode: {}", report.safe_mode);
    let _ = writeln!(out, "autoreload: {}", report.autoreload);
    let _ = writeln!(out, "files:");
    for f in &report.files {
        let _ = write!(
            out,
            "\t{:?}\t{} (rank {}) {}",
            f.status,
            layer_name(f.layer),
            f.rank,
            f.path.display()
        );
        if let Some(e) = &f.error {
            let _ = write!(out, ": {e}");
        }
        out.push('\n');
    }
    out
}
