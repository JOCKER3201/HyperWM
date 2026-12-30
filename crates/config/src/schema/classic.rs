// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The classic text forms of options and list entries, converted to GVariant
// text through the typed option descriptions (crate::schema). `hyperctl
// keyword`, the Lua API's values and the test harness's configuration writer
// share this conversion, so a value that one accepts the others accept too.

//! Classic option and keyword text, converted with the option descriptions.
//!
//! Options are named as in the option table (`general:gaps_in`) and take the
//! classic value forms: booleans (`true`, `yes`, `on`, `1`, ...), integers
//! (decimal or `0x` hexadecimal, or a name of the option's value map),
//! enumeration nicks or values, decimals, colours (`rgba(RRGGBBAA)`,
//! `rgb(RRGGBB)`, `rgba(r, g, b, a)`, `rgb(r, g, b)`, `0xAARRGGBB`),
//! gradients (`rgba(..) rgba(..) 45deg`), vectors (`x y`), CSS-style gaps
//! (`5`, `5 10`, `5 10 15`, `5 10 15 20`) and font weights. The result is the
//! GVariant text of the option's type ([`option_value_text`]).
//!
//! List entries are dictionaries (`a{sv}`) typed by the list's field table
//! ([`entry_text`]). The classic keyword lines (`bind = SUPER, Q, exec,
//! kitty`, `monitor = DP-1, 1920x1080@60, 0x0, 1`, `workspace = 1,
//! monitor:DP-1`, `windowrule = float on, match:class kitty`, ...) become
//! list entries through [`parse_keyword`].

use super::lists::{ListKey, list_key};
use super::text as gvariant;
use super::{OptionKey, ValueKind, option_key_of};

/// The typed description of a classic option name ([`option_key_of`]).
pub fn schema_key_of(option: &str) -> Option<&'static OptionKey> {
    option_key_of(option)
}

// ---------------------------------------------------------------------------
// Value conversion
// ---------------------------------------------------------------------------

/// A classic boolean.
pub fn parse_bool(v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        other => Err(format!("not a boolean: {other:?}")),
    }
}

/// A classic integer (decimal, `0x` hexadecimal, or a decimal without a
/// fraction).
pub fn parse_int(v: &str) -> Result<i64, String> {
    let t = v.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).map_err(|e| format!("{t:?}: {e}"));
    }
    t.parse::<i64>()
        .or_else(|_| {
            t.parse::<f64>()
                .ok()
                .filter(|f| f.fract() == 0.0)
                .map(|f| f as i64)
                .ok_or(())
        })
        .map_err(|_| format!("not an integer: {t:?}"))
}

/// A classic decimal.
pub fn parse_float(v: &str) -> Result<f64, String> {
    v.trim()
        .parse::<f64>()
        .map_err(|_| format!("not a number: {:?}", v.trim()))
}

/// A colour in the classic forms (`rgba(RRGGBBAA)`, `rgb(RRGGBB)`,
/// `rgba(r, g, b, a)`, `rgb(r, g, b)`, `0xAARRGGBB`, a decimal integer) as
/// 0xAARRGGBB.
pub fn parse_color(v: &str) -> Result<i64, String> {
    let t = v.trim();
    let inner = |prefix: &str| {
        t.strip_prefix(prefix)
            .and_then(|r| r.strip_suffix(')'))
            .map(str::trim)
    };
    if let Some(body) = inner("rgba(") {
        if body.contains(',') {
            let parts: Vec<&str> = body.split(',').map(str::trim).collect();
            if parts.len() != 4 {
                return Err(format!("bad colour {t:?}"));
            }
            let c = |s: &str| s.parse::<u8>().map_err(|_| format!("bad colour {t:?}"));
            let a = parts[3]
                .parse::<f64>()
                .map_err(|_| format!("bad colour {t:?}"))?;
            let a = (a.clamp(0.0, 1.0) * 255.0).round() as i64;
            return Ok((a << 24)
                | (i64::from(c(parts[0])?) << 16)
                | (i64::from(c(parts[1])?) << 8)
                | i64::from(c(parts[2])?));
        }
        let x = u32::from_str_radix(body, 16).map_err(|_| format!("bad colour {t:?}"))?;
        if body.len() != 8 {
            return Err(format!("bad colour {t:?}"));
        }
        let (rgb, a) = (x >> 8, x & 0xff);
        return Ok(i64::from((a << 24) | rgb));
    }
    if let Some(body) = inner("rgb(") {
        if body.contains(',') {
            let parts: Vec<&str> = body.split(',').map(str::trim).collect();
            if parts.len() != 3 {
                return Err(format!("bad colour {t:?}"));
            }
            let c = |s: &str| s.parse::<u8>().map_err(|_| format!("bad colour {t:?}"));
            return Ok((0xff << 24)
                | (i64::from(c(parts[0])?) << 16)
                | (i64::from(c(parts[1])?) << 8)
                | i64::from(c(parts[2])?));
        }
        let x = u32::from_str_radix(body, 16).map_err(|_| format!("bad colour {t:?}"))?;
        if body.len() != 6 {
            return Err(format!("bad colour {t:?}"));
        }
        return Ok(i64::from(0xff00_0000 | x));
    }
    parse_int(t)
}

/// A gradient (`rgba(..) rgba(..) 45deg`) as `(axd)` text.
pub fn gradient_text(v: &str) -> Result<String, String> {
    let mut colors = Vec::new();
    let mut angle = 0.0f64;
    for token in v.split_whitespace() {
        if let Some(deg) = token.strip_suffix("deg") {
            angle = parse_float(deg)?;
        } else {
            colors.push(parse_color(token)?.to_string());
        }
    }
    if colors.is_empty() {
        return Err(format!("no colours in gradient {v:?}"));
    }
    Ok(format!(
        "([{}], {})",
        colors.join(", "),
        gvariant::double_text(angle)
    ))
}

/// CSS-style gaps (`5`, `5 10`, `5 10 15`, `5 10 15 20`, commas allowed) as
/// (top, right, bottom, left).
pub fn parse_gaps(v: &str) -> Result<(i64, i64, i64, i64), String> {
    let n: Vec<i64> = v
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(parse_int)
        .collect::<Result<_, _>>()?;
    match n.as_slice() {
        [a] => Ok((*a, *a, *a, *a)),
        [v, h] => Ok((*v, *h, *v, *h)),
        [t, h, b] => Ok((*t, *h, *b, *h)),
        [t, r, b, l] => Ok((*t, *r, *b, *l)),
        _ => Err(format!("bad gaps {v:?}")),
    }
}

/// Two numbers (`x y` or `x, y`).
pub fn parse_vec2(v: &str) -> Result<(f64, f64), String> {
    let n: Vec<f64> = v
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(parse_float)
        .collect::<Result<_, _>>()?;
    match n.as_slice() {
        [x, y] => Ok((*x, *y)),
        _ => Err(format!("bad vector {v:?}")),
    }
}

/// The GVariant text of a classic value for the option `key`, typed with
/// the option's GVariant type.
pub fn option_value_text(key: &OptionKey, value: &str) -> Result<String, String> {
    let v = value.trim();
    let typed = |t: &str, text: String| format!("@{t} {text}");
    Ok(match key.kind {
        ValueKind::Bool => gvariant::bool_text(parse_bool(v)?),
        ValueKind::Int => {
            let n = match parse_int(v) {
                Ok(n) => n,
                Err(e) => key
                    .names
                    .iter()
                    .find(|(n, _)| n == v)
                    .map(|(_, x)| *x)
                    .ok_or(e)?,
            };
            typed("x", gvariant::int_text(n))
        }
        ValueKind::Enum => {
            let nick = if let Ok(n) = parse_int(v) {
                key.enum_values
                    .iter()
                    .find(|(_, x)| *x == n)
                    .map(|(nick, _)| nick.clone())
                    .ok_or_else(|| format!("{}: no value {n}", key.name))?
            } else {
                key.enum_values
                    .iter()
                    .find(|(nick, _)| nick == v)
                    .map(|(nick, _)| nick.clone())
                    .ok_or_else(|| format!("{}: no value named {v:?}", key.name))?
            };
            gvariant::string_text(&nick)
        }
        ValueKind::Float => typed("d", gvariant::double_text(parse_float(v)?)),
        ValueKind::String => gvariant::string_text(value),
        ValueKind::Color => typed("x", gvariant::int_text(parse_color(v)?)),
        ValueKind::Gradient => typed("(axd)", gradient_text(v)?),
        ValueKind::Vec2 => {
            let (x, y) = parse_vec2(v)?;
            typed(
                "(dd)",
                format!(
                    "({}, {})",
                    gvariant::double_text(x),
                    gvariant::double_text(y)
                ),
            )
        }
        ValueKind::CssGap => {
            let (t, r, b, l) = parse_gaps(v)?;
            typed("(xxxx)", format!("({t}, {r}, {b}, {l})"))
        }
        ValueKind::FontWeight => {
            let n = match parse_int(v) {
                Ok(n) => n,
                Err(_) => {
                    crate::shared::complex::complex_data_types::FontWeightConfigValueData::from_weight(v)
                        .map_err(|e| format!("bad font weight {v:?}: {e}"))?
                        .value
                }
            };
            typed("x", gvariant::int_text(n))
        }
    })
}

/// A value typed by its form, for fields whose type the list does not name
/// (rule effects, match maps): booleans, integers, decimals, else strings.
pub fn value_by_form(v: &str) -> String {
    let t = v.trim();
    if t == "true" || t == "false" {
        return t.to_string();
    }
    if !t.is_empty() && t.parse::<i64>().is_ok() {
        return format!("@x {t}");
    }
    if t.contains('.') && t.parse::<f64>().is_ok_and(f64::is_finite) {
        return format!("@d {t}");
    }
    gvariant::string_text(v)
}

/// A match map written `key=value;key=value` as `a{sv}` text.
pub fn match_map_text(v: &str) -> String {
    let entries: Vec<String> = v
        .split(';')
        .filter(|e| !e.trim().is_empty())
        .filter_map(|e| e.split_once('='))
        .map(|(k, val)| {
            format!(
                "{}: <{}>",
                gvariant::string_text(k.trim()),
                value_by_form(val)
            )
        })
        .collect();
    map_text(&entries)
}

fn map_text(entries: &[String]) -> String {
    if entries.is_empty() {
        "@a{sv} {}".to_string()
    } else {
        format!("{{{}}}", entries.join(", "))
    }
}

/// The GVariant text (inside a variant) of a list field value of type `ty`.
/// A value starting with `@gv ` is taken as GVariant text as it is.
pub fn field_value_text(ty: Option<&str>, value: &str) -> Result<String, String> {
    if let Some(raw) = value.strip_prefix("@gv ") {
        return Ok(raw.to_string());
    }
    let v = value.trim();
    Ok(match ty {
        Some("s") => gvariant::string_text(value),
        Some("b") => gvariant::bool_text(parse_bool(v)?),
        Some("x") => format!("@x {}", parse_int(v)?),
        Some("d") => format!("@d {}", gvariant::double_text(parse_float(v)?)),
        Some("as") => {
            let items: Vec<String> = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(gvariant::string_text)
                .collect();
            if items.is_empty() {
                "@as []".into()
            } else {
                format!("[{}]", items.join(", "))
            }
        }
        Some("(xxxx)") => {
            let (t, r, b, l) = parse_gaps(v)?;
            format!("@(xxxx) ({t}, {r}, {b}, {l})")
        }
        Some("(dd)") => {
            let (x, y) = parse_vec2(v)?;
            format!(
                "@(dd) ({}, {})",
                gvariant::double_text(x),
                gvariant::double_text(y)
            )
        }
        Some("a(dd)") => {
            let n: Vec<f64> = v
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .map(parse_float)
                .collect::<Result<_, _>>()?;
            if !n.len().is_multiple_of(2) {
                return Err(format!("odd number of coordinates in {v:?}"));
            }
            let pts: Vec<String> = n
                .chunks(2)
                .map(|p| {
                    format!(
                        "({}, {})",
                        gvariant::double_text(p[0]),
                        gvariant::double_text(p[1])
                    )
                })
                .collect();
            format!("@a(dd) [{}]", pts.join(", "))
        }
        Some("a{sv}") => match_map_text(value),
        _ => value_by_form(value),
    })
}

/// One list entry as `a{sv}` dictionary text; each field is a pair (name,
/// classic value).
pub fn entry_text<N: AsRef<str>, V: AsRef<str>>(
    list: &ListKey,
    fields: &[(N, V)],
) -> Result<String, String> {
    let mut parts = Vec::new();
    for (name, value) in fields {
        let (name, value) = (name.as_ref(), value.as_ref());
        let ty = list.field(name).map(|f| f.gvariant_type);
        if ty.is_none() && list.open_fields.is_none() {
            return Err(format!("list {} has no field {name:?}", list.key));
        }
        let text = field_value_text(ty, value).map_err(|e| format!("field {name:?}: {e}"))?;
        parts.push(format!("{}: <{}>", gvariant::string_text(name), text));
    }
    Ok(format!("{{{}}}", parts.join(", ")))
}

/// A list's entries as `aa{sv}` text.
pub fn list_text(entries: &[String]) -> String {
    if entries.is_empty() {
        "@aa{sv} []".into()
    } else {
        format!("[{}]", entries.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Keyword lines
// ---------------------------------------------------------------------------

/// What a classic keyword line sets.
#[derive(Clone, Debug, PartialEq)]
pub enum Keyword {
    /// An option of the table: its classic name and GVariant text.
    Option { name: String, text: String },
    /// One list entry: the list and the entry's fields (name, classic
    /// value), in the order of [`entry_text`].
    Entry {
        list: &'static ListKey,
        fields: Vec<(String, String)>,
    },
    /// Removes the binds of a key string (`unbind`); `keys` is in the list
    /// form (`SUPER + Q`).
    Unbind { keys: String },
}

impl Keyword {
    /// The entry's text (`a{sv}`), for [`Keyword::Entry`].
    pub fn entry_text(&self) -> Option<Result<String, String>> {
        match self {
            Keyword::Entry { list, fields } => Some(entry_text(list, fields)),
            _ => None,
        }
    }
}

/// The list keywords [`parse_keyword`] knows, besides the options and
/// `device:<name>:<option>`: `bind` with its flag letters, `unbind`,
/// `monitor`, `workspace`, `windowrule`, `layerrule`, `animation`, `bezier`
/// and `gesture`.
pub const LIST_KEYWORDS: &[&str] = &[
    "bind",
    "unbind",
    "monitor",
    "workspace",
    "windowrule",
    "layerrule",
    "animation",
    "bezier",
    "gesture",
];

/// Whether `name` is `bind` followed by flag letters (`binde`, `bindl`,
/// `bindm` ...).
pub fn is_bind_keyword(name: &str) -> bool {
    name.strip_prefix("bind")
        .is_some_and(|f| f.chars().all(|c| c.is_ascii_lowercase()))
}

/// Splits at top-level commas (commas inside parentheses, brackets or braces
/// stay), trimming each part.
pub fn split_args(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for c in v.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                current.push(c);
            }
            ')' | ']' | '}' => {
                depth -= 1;
                current.push(c);
            }
            ',' if depth <= 0 => {
                out.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    out.push(current.trim().to_string());
    out
}

/// The key string of the list form (`SUPER + SHIFT + Q`) from classic
/// modifiers (`SUPER SHIFT`, `SUPER_SHIFT`, `SUPER+SHIFT`, empty) and a key.
pub fn classic_keys(mods: &str, key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("a bind requires a key".into());
    }
    let mut parts: Vec<String> = mods
        .split(|c: char| c.is_whitespace() || c == '_' || c == '+')
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();
    parts.push(key.to_string());
    Ok(parts.join(" + "))
}

/// The bind field each classic flag letter sets.
const BIND_FLAGS: &[(char, &str)] = &[
    ('l', "locked"),
    ('r', "release"),
    ('c', "click"),
    ('g', "drag"),
    ('o', "long_press"),
    ('e', "repeating"),
    ('n', "non_consuming"),
    ('m', "mouse"),
    ('t', "transparent"),
    ('i', "ignore_mods"),
    ('p', "dont_inhibit"),
    ('u', "submap_universal"),
];

/// A classic bind line (`MODS, key, dispatcher, argument`; with the flag `d`
/// `MODS, key, description, dispatcher, argument`) as bind fields.
pub fn bind_fields(flags: &str, value: &str) -> Result<Vec<(String, String)>, String> {
    let has_description = flags.contains('d');
    let mut fields: Vec<(String, String)> = Vec::new();
    for c in flags.chars() {
        if c == 'd' {
            continue;
        }
        let Some((_, field)) = BIND_FLAGS.iter().find(|(f, _)| *f == c) else {
            return Err(format!("bind flag '{c}' is not supported"));
        };
        if !fields.iter().any(|(n, _)| n == field) {
            fields.push(((*field).to_string(), "true".to_string()));
        }
    }

    // MODS, key, [description,] dispatcher, argument (the argument keeps its commas)
    let min = if has_description { 4 } else { 3 };
    let parts: Vec<&str> = value.splitn(min + 1, ',').collect();
    if parts.len() < min {
        return Err(format!(
            "bind: expected {}",
            if has_description {
                "MODS, key, description, dispatcher[, argument]"
            } else {
                "MODS, key, dispatcher[, argument]"
            }
        ));
    }
    let keys = classic_keys(parts[0], parts[1])?;
    let (description, dispatcher) = if has_description {
        (Some(parts[2].trim()), parts[3].trim())
    } else {
        (None, parts[2].trim())
    };
    let arg = parts.get(min).map(|a| a.trim()).unwrap_or("");
    if dispatcher.is_empty() {
        return Err("bind: the dispatcher is empty".into());
    }

    let mut out = vec![
        ("keys".to_string(), keys),
        ("dispatcher".to_string(), dispatcher.to_string()),
        ("arg".to_string(), arg.to_string()),
    ];
    if let Some(d) = description {
        out.push(("description".to_string(), d.to_string()));
    }
    out.extend(fields);
    Ok(out)
}

/// A classic monitor line (`name, mode, position, scale[, key, value]...`,
/// `name, disable`, `name, addreserved, top, bottom, left, right`) as monitor
/// fields.
pub fn monitor_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    let args = split_args(value);
    let output = args[0].clone();
    let mut fields = vec![("output".to_string(), output)];
    let Some(second) = args.get(1) else {
        return Err("monitor: expected name, mode, position, scale".into());
    };
    match second.as_str() {
        "disable" | "disabled" => {
            fields.push(("disabled".into(), "true".into()));
            return Ok(fields);
        }
        "addreserved" => {
            if args.len() != 6 {
                return Err("monitor: addreserved takes top, bottom, left, right".into());
            }
            let n: Vec<i64> = args[2..6]
                .iter()
                .map(|s| parse_int(s))
                .collect::<Result<_, _>>()?;
            // the field is (top, right, bottom, left)
            fields.push((
                "reserved".into(),
                format!("{} {} {} {}", n[0], n[3], n[1], n[2]),
            ));
            return Ok(fields);
        }
        _ => {}
    }
    if args.len() < 4 {
        return Err("monitor: expected name, mode, position, scale".into());
    }
    fields.push(("mode".into(), args[1].clone()));
    fields.push(("position".into(), args[2].clone()));
    fields.push(("scale".into(), args[3].clone()));
    fields.push(("disabled".into(), "false".into()));

    let list = list_key("monitors").expect("the monitors list");
    let mut rest = args[4..].iter();
    while let Some(k) = rest.next() {
        let Some(v) = rest.next() else {
            return Err(format!("monitor: {k} has no value"));
        };
        if list.field(k).is_none() || k == "output" {
            return Err(format!("monitor: unknown argument {k:?}"));
        }
        fields.push((k.clone(), v.clone()));
    }
    Ok(fields)
}

/// A classic workspace rule line (`selector, rule:value, ...`) as workspace
/// rule fields.
pub fn workspace_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    let args = split_args(value);
    let selector = args[0].clone();
    if selector.is_empty() {
        return Err("workspace: the workspace selector is empty".into());
    }
    let mut fields = vec![("workspace".to_string(), selector)];
    let mut layout_opts: Vec<String> = Vec::new();
    for arg in &args[1..] {
        if arg.is_empty() {
            continue;
        }
        let Some((rule, v)) = arg.split_once(':') else {
            return Err(format!("workspace: {arg:?} is no rule:value"));
        };
        let (rule, v) = (rule.trim(), v.trim());
        let negated = |field: &str| -> Result<(String, String), String> {
            Ok((field.to_string(), (!parse_bool(v)?).to_string()))
        };
        let field = match rule {
            "monitor" => ("monitor".to_string(), v.to_string()),
            "default" => ("default".to_string(), v.to_string()),
            "persistent" => ("persistent".to_string(), v.to_string()),
            "gapsin" => ("gaps_in".to_string(), v.to_string()),
            "gapsout" => ("gaps_out".to_string(), v.to_string()),
            "floatgaps" | "float_gaps" => ("float_gaps".to_string(), v.to_string()),
            "bordersize" => ("border_size".to_string(), v.to_string()),
            "border" => negated("no_border")?,
            "rounding" => negated("no_rounding")?,
            "shadow" => negated("no_shadow")?,
            "decorate" => ("decorate".to_string(), v.to_string()),
            "on-created-empty" => ("on_created_empty".to_string(), v.to_string()),
            "defaultName" | "defaultname" => ("default_name".to_string(), v.to_string()),
            "layout" => ("layout".to_string(), v.to_string()),
            "animation" => ("animation".to_string(), v.to_string()),
            "enabled" => ("enabled".to_string(), v.to_string()),
            "layoutopt" => {
                let Some((k, val)) = v.split_once(':') else {
                    return Err(format!("workspace: layoutopt {v:?} is no key:value"));
                };
                layout_opts.push(format!(
                    "{}: <{}>",
                    gvariant::string_text(k.trim()),
                    value_by_form(val)
                ));
                continue;
            }
            other => return Err(format!("workspace: unknown rule {other:?}")),
        };
        fields.push(field);
    }
    if !layout_opts.is_empty() {
        fields.push((
            "layout_opts".to_string(),
            format!("@gv {}", map_text(&layout_opts)),
        ));
    }
    Ok(fields)
}

/// A rule effect value: `on`/`yes`/`true` and `off`/`no`/`false` are
/// booleans, other values are typed by their form; an effect without a value
/// is `true`.
fn effect_value(v: &str) -> String {
    match v.trim().to_ascii_lowercase().as_str() {
        "" | "on" | "yes" | "true" => "true".into(),
        "off" | "no" | "false" => "false".into(),
        _ => v.trim().to_string(),
    }
}

/// The comma-separated tokens of a rule line: `match:<property> <value>`
/// tokens build the match map, `name <name>` names the rule, every other
/// token is `<effect> [<value>]`.
fn rule_fields(kind: &str, value: &str) -> Result<Vec<(String, String)>, String> {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut matches: Vec<String> = Vec::new();
    for token in split_args(value) {
        if token.is_empty() {
            continue;
        }
        let (head, rest) = match token.split_once(char::is_whitespace) {
            Some((h, r)) => (h.trim(), r.trim()),
            None => (token.as_str(), ""),
        };
        if let Some(prop) = head.strip_prefix("match:") {
            if prop.is_empty() || rest.is_empty() {
                return Err(format!("{kind}: {token:?} is no match:<property> <value>"));
            }
            matches.push(format!(
                "{}: <{}>",
                gvariant::string_text(prop),
                value_by_form(&effect_value_for_match(rest))
            ));
            continue;
        }
        if head == "name" {
            fields.push(("name".into(), rest.to_string()));
            continue;
        }
        fields.push((head.to_string(), effect_value(rest)));
    }
    if matches.is_empty() {
        return Err(format!(
            "{kind}: a rule needs at least one match:<property> <value>"
        ));
    }
    fields.push(("match".into(), format!("@gv {}", map_text(&matches))));
    Ok(fields)
}

/// A match value: booleans stay words the engine reads (`true`/`false`),
/// anything else is the text.
fn effect_value_for_match(v: &str) -> String {
    match v.trim() {
        "on" | "yes" => "true".into(),
        "off" | "no" => "false".into(),
        other => other.to_string(),
    }
}

/// A classic window rule line (`<effect> [<value>], match:<property>
/// <value>, ...`, optionally `name <name>`) as window rule fields.
pub fn window_rule_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    rule_fields("windowrule", value)
}

/// A classic layer rule line (`<effect> [<value>], match:namespace <value>,
/// ...`) as layer rule fields. Only the list's own fields are taken here, so
/// a mistyped effect fails at once; an effect a plugin registers at run time
/// (the list's open fields) is written as a field of a `hyperwm.layer_rule`
/// entry in the files.
pub fn layer_rule_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    let fields = rule_fields("layerrule", value)?;
    let list = list_key("layer-rules").expect("the layer rules list");
    for (k, _) in &fields {
        if list.field(k).is_none() {
            return Err(format!("layerrule: unknown effect {k:?}"));
        }
    }
    Ok(fields)
}

/// A classic animation line (`name, on/off, speed, curve[, style]`) as
/// animation fields.
pub fn animation_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    let args = split_args(value);
    if args.len() < 2 || args[0].is_empty() {
        return Err("animation: expected name, on/off, speed, curve[, style]".into());
    }
    let enabled = parse_bool(&args[1])?;
    let mut fields = vec![
        ("leaf".to_string(), args[0].clone()),
        ("enabled".to_string(), enabled.to_string()),
    ];
    if !enabled {
        return Ok(fields);
    }
    if args.len() < 4 {
        return Err("animation: expected name, on/off, speed, curve[, style]".into());
    }
    fields.push(("speed".into(), args[2].clone()));
    fields.push(("bezier".into(), args[3].clone()));
    if let Some(style) = args.get(4) {
        fields.push(("style".into(), style.clone()));
    }
    Ok(fields)
}

/// A classic bezier line (`name, x0, y0, x1, y1`) as curve fields.
pub fn bezier_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    let args = split_args(value);
    if args.len() != 5 || args[0].is_empty() {
        return Err("bezier: expected name, x0, y0, x1, y1".into());
    }
    for a in &args[1..] {
        parse_float(a)?;
    }
    Ok(vec![
        ("name".into(), args[0].clone()),
        ("type".into(), "bezier".into()),
        ("points".into(), args[1..].join(" ")),
    ])
}

/// A classic gesture line (`fingers, direction[, mod: MODS][, scale: S],
/// action[, arguments]`) as gesture fields.
pub fn gesture_fields(value: &str) -> Result<Vec<(String, String)>, String> {
    let args = split_args(value);
    if args.len() < 3 {
        return Err("gesture: expected fingers, direction, action".into());
    }
    let mut fields = vec![
        ("fingers".to_string(), args[0].clone()),
        ("direction".to_string(), args[1].clone()),
    ];
    let mut i = 2;
    while let Some(a) = args.get(i) {
        if let Some(m) = a.strip_prefix("mod:") {
            fields.push(("mods".into(), m.trim().to_string()));
        } else if let Some(s) = a.strip_prefix("scale:") {
            fields.push(("scale".into(), s.trim().to_string()));
        } else if a == "disable_inhibit" || a == "disableinhibit" {
            fields.push(("disable_inhibit".into(), "true".into()));
        } else {
            break;
        }
        i += 1;
    }
    let Some(action) = args.get(i) else {
        return Err("gesture: the action is missing".into());
    };
    let rest = &args[i + 1..];
    let action = match action.as_str() {
        "cursorZoom" => "cursor_zoom",
        "scrollMove" => "scroll_move",
        other => other,
    };
    fields.push(("action".into(), action.to_string()));
    match action {
        "special" => {
            if let Some(n) = rest.first() {
                fields.push(("workspace_name".into(), n.clone()));
            }
        }
        "float" | "fullscreen" => {
            if let Some(m) = rest.first() {
                fields.push(("mode".into(), m.clone()));
            }
        }
        "cursor_zoom" => {
            if let Some(l) = rest.first() {
                fields.push(("zoom_level".into(), l.clone()));
            }
            if let Some(m) = rest.get(1) {
                fields.push(("mode".into(), m.clone()));
            }
        }
        "dispatcher" => {
            let Some(d) = rest.first() else {
                return Err("gesture: dispatcher needs a dispatcher name".into());
            };
            fields.push(("dispatcher".into(), d.clone()));
            fields.push(("arg".into(), rest[1..].join(", ")));
        }
        _ => {
            if !rest.is_empty() {
                return Err(format!("gesture: {action} takes no arguments"));
            }
        }
    }
    Ok(fields)
}

/// A device option (`device:<name>:<option>`) as a device entry.
pub fn device_fields(name: &str, value: &str) -> Result<Vec<(String, String)>, String> {
    let rest = name
        .strip_prefix("device:")
        .ok_or_else(|| format!("{name:?} is no device option"))?;
    let Some((device, option)) = rest.rsplit_once(':') else {
        return Err(format!("{name:?}: expected device:<name>:<option>"));
    };
    if device.is_empty() {
        return Err(format!("{name:?}: the device name is empty"));
    }
    let list = list_key("devices").expect("the devices list");
    if option == "name" || list.field(option).is_none() {
        return Err(format!("unknown device option {option:?}"));
    }
    Ok(vec![
        ("name".into(), device.to_string()),
        (option.to_string(), value.trim().to_string()),
    ])
}

/// The key string of an `unbind` line (`MODS, key`).
pub fn unbind_keys(value: &str) -> Result<String, String> {
    let parts: Vec<&str> = value.splitn(2, ',').collect();
    if parts.len() != 2 {
        return Err("unbind: expected MODS, key".into());
    }
    classic_keys(parts[0], parts[1])
}

/// What the classic keyword `name` with `value` sets: an option of the table
/// (converted with [`option_value_text`]), a device option, a list entry, or
/// an unbind. The entry's fields are checked against the list's field table
/// (their values are converted by [`entry_text`]).
pub fn parse_keyword(name: &str, value: &str) -> Result<Keyword, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("keyword: no name".into());
    }

    let entry = |list: &str, fields: Vec<(String, String)>| -> Result<Keyword, String> {
        let list = list_key(list).expect("a list of the layout");
        // checks the fields and their values
        entry_text(list, &fields).map_err(|e| format!("{name}: {e}"))?;
        Ok(Keyword::Entry { list, fields })
    };

    if name.starts_with("device:") {
        return entry("devices", device_fields(name, value)?);
    }
    if let Some(key) = schema_key_of(name) {
        let text = option_value_text(key, value).map_err(|e| format!("{name}: {e}"))?;
        return Ok(Keyword::Option {
            name: name.to_string(),
            text,
        });
    }
    match name {
        "unbind" => Ok(Keyword::Unbind {
            keys: unbind_keys(value)?,
        }),
        "monitor" => entry("monitors", monitor_fields(value)?),
        "workspace" => entry("workspace-rules", workspace_fields(value)?),
        "windowrule" => entry("window-rules", window_rule_fields(value)?),
        "layerrule" => entry("layer-rules", layer_rule_fields(value)?),
        "animation" => entry("animations", animation_fields(value)?),
        "bezier" => entry("curves", bezier_fields(value)?),
        "gesture" => entry("gestures", gesture_fields(value)?),
        n if is_bind_keyword(n) => entry("binds", bind_fields(&n["bind".len()..], value)?),
        _ => Err(format!("unknown keyword or option {name:?}")),
    }
}
