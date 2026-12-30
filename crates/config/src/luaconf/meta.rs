// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The generated documentation of hyperwm.lua's options and lists: LuaLS
// annotations (crates/lua/meta/hyperwm-options.lua) and the key reference
// tables of docs/CONFIG.md. `cargo xtask luameta` writes both from the
// catalogue, the list layouts and the list specifications; `--check` fails
// when a committed file differs.

//! The LuaLS annotations and the key reference of `docs/CONFIG.md`.

use std::collections::BTreeMap;

use hypertk_luaconf::catalogue::{KeyDesc, ValueType};
use hypertk_luaconf::stage::{Combine, InFile, ListOrder, ListSpec};
use hypertk_luaconf::value::Value;

use super::catalogue;
use super::list_specs::{LUA_LIST_NAMES, list_specs};
use crate::schema::lists::{ListField, ListKey, list_key};
use crate::schema::{OptionKey, ValueKind, cached_option_keys};

/// The path of the annotations file below the workspace root.
pub const META_FILE: &str = "crates/lua/meta/hyperwm-options.lua";

/// The path of the configuration reference below the workspace root.
pub const CONFIG_DOC: &str = "docs/CONFIG.md";

/// The line before the generated part of docs/CONFIG.md.
pub const BEGIN_MARKER: &str =
    "<!-- BEGIN GENERATED KEY REFERENCE: written by `cargo xtask luameta`; do not edit by hand -->";

/// The line after the generated part of docs/CONFIG.md.
pub const END_MARKER: &str = "<!-- END GENERATED KEY REFERENCE -->";

// ---------------------------------------------------------------------------
// Lua literals and types
// ---------------------------------------------------------------------------

fn is_identifier(s: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "global",
        "goto", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true",
        "until", "while",
    ];
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&s)
}

fn lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\{}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn lua_float(f: f64) -> String {
    let s = format!("{f:?}");
    if s.contains(['.', 'e', 'n', 'N']) {
        s
    } else {
        format!("{s}.0")
    }
}

/// A value as a Lua literal.
pub fn lua_literal(v: &Value) -> String {
    match v {
        Value::Nil | Value::Function(_) => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => lua_float(*f),
        Value::Str(s) => lua_string(s),
        Value::List(items) if items.is_empty() => "{}".into(),
        Value::List(items) => format!(
            "{{ {} }}",
            items.iter().map(lua_literal).collect::<Vec<_>>().join(", ")
        ),
        Value::Map(map) if map.is_empty() => "{}".into(),
        Value::Map(map) => format!(
            "{{ {} }}",
            map.iter()
                .map(|(k, v)| {
                    let key = if is_identifier(k) {
                        k.clone()
                    } else {
                        format!("[{}]", lua_string(k))
                    };
                    format!("{key} = {}", lua_literal(v))
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The LuaLS type of an option.
fn option_lua_type(desc: &KeyDesc, key: &OptionKey) -> String {
    let names = |pairs: &[(String, i64)]| -> String {
        pairs
            .iter()
            .map(|(n, _)| lua_string(n))
            .collect::<Vec<_>>()
            .join("|")
    };
    match (&desc.ty, key.kind) {
        (ValueType::Bool, _) => "boolean".into(),
        (ValueType::Int { .. }, _) => "integer".into(),
        (ValueType::Double { .. }, _) => "number".into(),
        (ValueType::Str, _) => "string".into(),
        (ValueType::Enum(choices), _) => choices
            .iter()
            .map(|c| lua_string(c))
            .collect::<Vec<_>>()
            .join("|"),
        (_, ValueKind::Enum) => format!("integer|{}", names(&key.enum_values)),
        (_, ValueKind::Int) if !key.names.is_empty() => {
            format!("integer|{}", names(&key.names))
        }
        (_, ValueKind::Color) => "string|integer".into(),
        (_, ValueKind::Gradient) => "string|string[]|{ colors: string[], angle?: number }".into(),
        (_, ValueKind::Vec2) => "number[]|{ x: number, y: number }|string".into(),
        (_, ValueKind::CssGap) => {
            "integer|integer[]|{ top: integer, right: integer, bottom: integer, left: integer }|string"
                .into()
        }
        (_, ValueKind::FontWeight) => "integer|string".into(),
        _ => "any".into(),
    }
}

/// A short type description for the reference table.
fn option_type_text(desc: &KeyDesc, key: &OptionKey) -> String {
    let range = |min: String, max: String, lo: bool, hi: bool| match (lo, hi) {
        (true, true) => format!(", {min} to {max}"),
        (true, false) => format!(", at least {min}"),
        (false, true) => format!(", at most {max}"),
        (false, false) => String::new(),
    };
    match (&desc.ty, key.kind) {
        (ValueType::Bool, _) => "boolean".into(),
        (ValueType::Int { min, max }, _) => format!(
            "integer{}",
            range(
                min.to_string(),
                max.to_string(),
                *min != i64::MIN,
                *max != i64::MAX
            )
        ),
        (ValueType::Double { min, max }, _) => format!(
            "number{}",
            range(
                lua_float(*min),
                lua_float(*max),
                *min != f64::MIN,
                *max != f64::MAX
            )
        ),
        (ValueType::Str, _) => "string".into(),
        (ValueType::Enum(choices), _) => format!(
            "one of {}",
            choices
                .iter()
                .map(|c| format!("`{}`", lua_string(c)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        (_, ValueKind::Enum) => format!(
            "one of {} (or the number)",
            key.enum_values
                .iter()
                .map(|(n, v)| format!("`\"{n}\"` ({v})"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        (_, ValueKind::Int) => format!(
            "integer or a name: {}",
            key.names
                .iter()
                .map(|(n, v)| format!("`\"{n}\"` ({v})"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        (_, ValueKind::Color) => "colour".into(),
        (_, ValueKind::Gradient) => "gradient".into(),
        (_, ValueKind::Vec2) => "vector `{ x, y }`".into(),
        (_, ValueKind::CssGap) => "gaps (one integer or `{ top, right, bottom, left }`)".into(),
        (_, ValueKind::FontWeight) => "font weight (100 to 1000 or a name)".into(),
        _ => "any".into(),
    }
}

/// The LuaLS type of a list field.
fn field_lua_type(f: &ListField) -> &'static str {
    match f.gvariant_type {
        "s" => "string",
        "b" => "boolean",
        "x" => "integer",
        "d" => "number",
        "(xxxx)" => "integer|integer[]|string",
        "(dd)" => "number[]|string",
        "as" => "string[]",
        "a(dd)" => "number[][]",
        "a{sv}" => "table<string, string|boolean|number>",
        _ => "any",
    }
}

/// A list field's default (GVariant text) as a Lua literal: `'preferred'`
/// is `"preferred"`, `(5, 5, 5, 5)` is `{ 5, 5, 5, 5 }`, `[]` is `{}`.
fn field_default_lua(f: &ListField) -> Option<String> {
    let text = f.default?;
    Some(match f.gvariant_type {
        "s" => {
            let inner = text
                .strip_prefix('\'')
                .and_then(|t| t.strip_suffix('\''))
                .unwrap_or(text);
            lua_string(&inner.replace("\\'", "'").replace("\\\\", "\\"))
        }
        "b" | "x" | "d" => text.to_string(),
        _ => {
            let t = text.replace(['(', '['], "{ ").replace([')', ']'], " }");
            if t.replace(' ', "") == "{}" {
                "{}".to_string()
            } else {
                t
            }
        }
    })
}

fn class_segment(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// A field name for `---@field`: a Lua name, with `?` when optional; any
/// other name as a string-literal index (`["tap-to-click"]`), which is
/// optional by itself.
fn field_name(name: &str, optional: bool) -> String {
    match (is_identifier(name), optional) {
        (true, true) => format!("{name}?"),
        (true, false) => name.to_string(),
        (false, _) => format!("[{}]", lua_string(name)),
    }
}

/// One line of text for an annotation comment.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// The annotations file
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Section {
    leaves: Vec<usize>,
    children: BTreeMap<String, Section>,
}

fn pairs() -> Vec<(KeyDesc, OptionKey)> {
    let catalogue = catalogue();
    catalogue
        .keys()
        .cloned()
        .zip(cached_option_keys().iter().cloned())
        .collect()
}

fn write_section(
    out: &mut String,
    class: &str,
    title: &str,
    section: &Section,
    options: &[(KeyDesc, OptionKey)],
) {
    out.push_str(&format!("---{title}\n---@class {class}\n"));
    for name in section.children.keys() {
        out.push_str(&format!(
            "---@field {} {class}.{}\n",
            field_name(name, true),
            class_segment(name)
        ));
    }
    for &i in &section.leaves {
        let (desc, key) = &options[i];
        let leaf = desc.path.0.last().expect("a key path has segments");
        out.push_str(&format!(
            "---@field {} {} {} (default {})\n",
            field_name(leaf, true),
            option_lua_type(desc, key),
            one_line(&desc.summary),
            lua_literal(&desc.default)
        ));
    }
    out.push('\n');
    for (name, child) in &section.children {
        let child_class = format!("{class}.{}", class_segment(name));
        let child_title = format!("The options of section `{name}`.");
        write_section(out, &child_class, &child_title, child, options);
    }
}

fn identity_extra(list: &str) -> &'static [(&'static str, &'static str, &'static str)] {
    match list {
        "binds" => &[(
            "keys",
            "string",
            "the key string (`SUPER + Q`), for mods and key",
        )],
        "animations" => &[("leaf", "string", "the animation tree node, for name")],
        _ => &[],
    }
}

fn identity_field_doc(list: &str, field: &str) -> &'static str {
    match (list, field) {
        ("binds", "submap") => "the submap (empty: the global one)",
        ("binds", "mods") => "the modifiers (`SHIFT + SUPER`)",
        ("binds", "key") => "the key (`q`, `code:24`, `mouse:272`)",
        ("binds", "flags") => "the trigger class (`press`, `release`, `long_press`, ...)",
        (_, "fingers") => "the number of fingers",
        (_, "direction") => "the direction",
        (_, "mods") => "the modifiers",
        (_, "output") => "the output name or desc:<description>",
        (_, "workspace") => "the workspace selector",
        (_, "binary") => "the regular expression of the executable",
        (_, "type") => "the permission type",
        _ => "the entry's name",
    }
}

/// The LuaLS annotations of the options and list entries.
pub fn lua_annotations() -> String {
    let options = pairs();
    let mut root = Section::default();
    for (i, (desc, _)) in options.iter().enumerate() {
        let (_, sections) = desc.path.0.split_last().expect("a key path has segments");
        let mut node = &mut root;
        for s in sections {
            node = node.children.entry(s.clone()).or_default();
        }
        node.leaves.push(i);
    }

    let mut out = String::new();
    out.push_str(
        "-- SPDX-License-Identifier: BSD-3-Clause\n\
         -- Copyright notices: see NOTICE and LICENSES/.\n\
         --\n\
         -- Generated by `cargo xtask luameta` from hyperwm-config; do not edit.\n\
         -- `cargo xtask luameta --check` fails when this file is out of date.\n\
         --\n\
         -- LuaLS annotations of the options and list entries of hyperwm.lua\n\
         -- (docs/CONFIG.md): the table of hyperwm.config{...}, the entry tables\n\
         -- of the list functions, the list names and the identities that\n\
         -- hyperwm.remove takes. Add this directory to the language server's\n\
         -- workspace.library; the file is never run.\n\n\
         ---@meta\n\n",
    );

    write_section(
        &mut out,
        "hyperwm.Options",
        "The options of `hyperwm.config{...}`; nested tables name the sections.",
        &root,
        &options,
    );

    let specs = list_specs();
    out.push_str("---A list of hyperwm.lua (the dashed names are accepted too).\n");
    out.push_str(&format!(
        "---@alias hyperwm.ListName {}\n\n",
        LUA_LIST_NAMES
            .iter()
            .map(|(n, _)| lua_string(n))
            .collect::<Vec<_>>()
            .join("|")
    ));

    for (lua, dashed) in LUA_LIST_NAMES {
        let key: &ListKey = list_key(dashed).expect("every list has a layout");
        out.push_str(&format!(
            "---An entry of the list `{lua}`: {}.\n---@class hyperwm.Entry.{lua}\n",
            key.semantics
        ));
        for f in key.fields {
            let default = field_default_lua(f)
                .map(|d| format!(" (default {d})"))
                .unwrap_or_default();
            out.push_str(&format!(
                "---@field {} {} {}{default}\n",
                field_name(f.name, f.default.is_some()),
                field_lua_type(f),
                one_line(f.description)
            ));
        }
        if *lua == "binds" {
            out.push_str("---@field action? fun() a Lua function to run instead of a dispatcher\n");
        }
        if key.open_fields.is_some() {
            out.push_str("---@field [string] string|boolean|number the rule's effects\n");
        }
        out.push('\n');

        let spec = specs
            .iter()
            .find(|s| s.name == *lua)
            .expect("every list has a spec");
        out.push_str(&format!(
            "---The identity fields of `{lua}` for hyperwm.remove.\n---@class hyperwm.Identity.{lua}\n"
        ));
        for field in spec.identity_fields {
            out.push_str(&format!(
                "---@field {field}? string {}\n",
                identity_field_doc(lua, field)
            ));
        }
        for (field, ty, doc) in identity_extra(lua) {
            out.push_str(&format!("---@field {field}? {ty} {doc}\n"));
        }
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

// ---------------------------------------------------------------------------
// The reference tables of docs/CONFIG.md
// ---------------------------------------------------------------------------

fn md_cell(s: &str) -> String {
    one_line(s).replace('|', "\\|")
}

fn md_code(s: &str) -> String {
    if s.contains('`') {
        format!("`` {} ``", s.replace('|', "\\|"))
    } else {
        format!("`{}`", s.replace('|', "\\|"))
    }
}

fn order_text(spec: &ListSpec) -> &'static str {
    match spec.order {
        ListOrder::LastWins => "lower ranks first",
        ListOrder::FirstMatch => "higher ranks first (the first match decides)",
    }
}

fn in_file_text(spec: &ListSpec) -> &'static str {
    match spec.in_file {
        InFile::Keep => "kept in order",
        InFile::Replace => "a later entry replaces an earlier one",
        InFile::MergeFields => "merged field by field",
        InFile::Error => "a duplicate is an error",
    }
}

fn across_text(spec: &ListSpec) -> &'static str {
    match spec.across {
        Combine::Replace => "a higher rank replaces the entry",
        Combine::MergeFields => "a higher rank overrides the fields it sets",
    }
}

/// The generated part of docs/CONFIG.md, without the markers: the option
/// table and the list table.
pub fn config_reference() -> String {
    let options = pairs();
    let mut out = String::new();
    out.push_str(&format!(
        "### Options\n\n{} options. The key is the path in `hyperwm.config{{...}}` \
         (`general.border_size` is `hyperwm.config{{ general = {{ border_size = 2 }} }}`); \
         the default is the built-in one, which the packaged defaults may change.\n\n",
        options.len()
    ));
    out.push_str("| Key | Type | Default | Description |\n|---|---|---|---|\n");
    for (desc, key) in &options {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            md_code(&desc.path.to_string()),
            md_cell(&option_type_text(desc, key)),
            md_code(&lua_literal(&desc.default)),
            md_cell(&desc.summary)
        ));
    }

    out.push_str(
        "\n### Lists\n\nThe entries of a list are made by its function \
         (`hyperwm.bind{...}`, `hyperwm.window_rule{...}`, ...) or by \
         `hyperwm.add(list, entry)`. Entries with the same identity combine as \
         the table says; entries without identity accumulate.\n\n",
    );
    out.push_str("| List | Also | Identity | Within a file | Across files | Order across files |\n|---|---|---|---|---|---|\n");
    for spec in list_specs() {
        let identity = match spec.name {
            "window_rules" | "layer_rules" | "exec" => "`name`, when not empty".to_string(),
            "animations" => "`name` (the field `leaf`)".to_string(),
            _ => spec
                .identity_fields
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", "),
        };
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} |\n",
            spec.name,
            spec.aliases
                .iter()
                .map(|a| format!("`{a}`"))
                .collect::<Vec<_>>()
                .join(", "),
            identity,
            in_file_text(&spec),
            across_text(&spec),
            order_text(&spec)
        ));
    }

    for (lua, dashed) in LUA_LIST_NAMES {
        let key = list_key(dashed).expect("every list has a layout");
        out.push_str(&format!(
            "\n#### `{lua}`\n\n{}.\n\n| Field | Type | Default | Description |\n|---|---|---|---|\n",
            key.semantics
        ));
        for f in key.fields {
            out.push_str(&format!(
                "| `{}` | {} | {} | {} |\n",
                f.name,
                md_cell(field_lua_type(f)),
                field_default_lua(f)
                    .map(|d| md_code(&d))
                    .unwrap_or_else(|| "required".into()),
                md_cell(f.description)
            ));
        }
        if let Some(open) = key.open_fields {
            out.push_str(&format!("\nOther fields: {}.\n", md_cell(open)));
        }
    }
    out
}

/// `doc` with the part between [`BEGIN_MARKER`] and [`END_MARKER`] replaced
/// by `generated`; an error when the markers are missing or out of order.
pub fn splice(doc: &str, generated: &str) -> Result<String, String> {
    let begin = doc
        .find(BEGIN_MARKER)
        .ok_or_else(|| format!("the begin marker is missing: {BEGIN_MARKER}"))?;
    let after_begin = begin + BEGIN_MARKER.len();
    let end = doc[after_begin..]
        .find(END_MARKER)
        .map(|i| after_begin + i)
        .ok_or_else(|| format!("the end marker is missing after the begin marker: {END_MARKER}"))?;
    Ok(format!(
        "{}\n\n{}\n{}",
        &doc[..after_begin],
        generated.trim_end(),
        &doc[end..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals() {
        assert_eq!(lua_literal(&Value::Float(1.0)), "1.0");
        assert_eq!(lua_literal(&Value::Float(0.1696)), "0.1696");
        assert_eq!(lua_literal(&Value::Str("a\"b".into())), "\"a\\\"b\"");
        assert_eq!(
            lua_literal(&Value::List(vec![Value::Int(1), Value::Int(2)])),
            "{ 1, 2 }"
        );
        let map = Value::Map(BTreeMap::from([
            ("x".to_string(), Value::Int(1)),
            ("a-b".to_string(), Value::Bool(true)),
        ]));
        assert_eq!(lua_literal(&map), "{ [\"a-b\"] = true, x = 1 }");
    }

    #[test]
    fn list_field_defaults() {
        let monitors = list_key("monitors").unwrap();
        let lua = |name: &str| field_default_lua(monitors.field(name).unwrap());
        assert_eq!(lua("mode").as_deref(), Some("\"preferred\""));
        assert_eq!(lua("reserved").as_deref(), Some("{ 0, 0, 0, 0 }"));
        assert_eq!(lua("disabled").as_deref(), Some("false"));
        assert_eq!(lua("output"), None);
        let binds = list_key("binds").unwrap();
        assert_eq!(
            field_default_lua(binds.field("device_list").unwrap()).as_deref(),
            Some("{}")
        );
        let rules = list_key("window-rules").unwrap();
        assert_eq!(
            field_default_lua(rules.field("match").unwrap()).as_deref(),
            Some("{}")
        );
    }

    #[test]
    fn splicing() {
        let doc = format!("intro\n{BEGIN_MARKER}\nold\n{END_MARKER}\noutro\n");
        assert_eq!(
            splice(&doc, "new\n").unwrap(),
            format!("intro\n{BEGIN_MARKER}\n\nnew\n{END_MARKER}\noutro\n")
        );
        assert!(splice("no markers", "x").is_err());
        assert!(splice(&format!("{END_MARKER}\n{BEGIN_MARKER}"), "x").is_err());
    }
}
