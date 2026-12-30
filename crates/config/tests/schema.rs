// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the typed form of the compositor options (hyperwm-config `schema`)
// and the list layouts. The expected types and defaults are derived from the
// option table as plain data (tests/common) and the documented encodings,
// never from the code under test.

mod common;

use std::collections::{HashMap, HashSet};

use common::{OptionDefault, specs};
use hyperwm_config::schema::{self, ValueKind, lists};
use hyperwm_config::values::config_values::ValidatorInfo;

/// The touch gesture options and HyperWM's own
/// (hyperwm_config::values::hyperwm_values; tests/hyperwm_values.rs checks
/// each against its source).
const EXTRA_OPTIONS: usize = 14;

/// The options of the general table (403 from upstream and HyperWM's
/// render:cm_tonemap).
const GENERAL_OPTIONS: usize = 404;

/// The documented GVariant encoding of each option type.
fn expected_type(kind: &str) -> &'static str {
    match kind {
        "Bool" => "b",
        "Int" | "Color" | "FontWeight" => "x",
        "Float" => "d",
        "String" => "s",
        "Gradient" => "(axd)",
        "Vec2" => "(dd)",
        "CssGap" => "(xxxx)",
        other => panic!("unknown type {other}"),
    }
}

fn gv_string(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn line<'a>(key: &'a schema::OptionKey, field: &str) -> Option<&'a str> {
    key.description
        .iter()
        .find(|(k, _)| k == field)
        .map(|(_, v)| v.as_str())
}

#[test]
fn every_option_is_present_once_in_table_order() {
    let specs = specs();
    assert_eq!(specs.len(), GENERAL_OPTIONS + EXTRA_OPTIONS);
    let extras = hyperwm_config::values::hyperwm_values::hyperwm_config_values();
    assert_eq!(extras.len(), EXTRA_OPTIONS);
    let keys = schema::option_keys();
    assert_eq!(keys.len(), GENERAL_OPTIONS + EXTRA_OPTIONS);
    let names: HashSet<&str> = keys.iter().map(|k| k.name).collect();
    assert_eq!(names.len(), keys.len(), "an option appears twice");
    for (spec, key) in specs.iter().zip(&keys) {
        assert_eq!(spec.name, key.name, "table order");
    }
    assert_eq!(schema::cached_option_keys(), keys.as_slice());
}

#[test]
fn types_and_defaults_match_the_table() {
    let flags = common::refresh_flags();
    let keys: HashMap<&str, schema::OptionKey> = schema::option_keys()
        .into_iter()
        .map(|k| (k.name, k))
        .collect();

    for o in specs() {
        let ctx = &o.name;
        let key = &keys[o.name.as_str()];
        let default = &key.default;
        let description = key.description_text();
        assert_eq!(key.summary, o.description, "{ctx}: summary");
        assert_eq!(key.description[0].0, "Type", "{ctx}: the type comes first");

        // An option map that names every value of [min, max] is an enumeration.
        let is_enum = o.kind == "Int"
            && match (&o.map, o.int_range) {
                (Some(map), (Some(min), Some(max))) => {
                    let values: HashSet<i64> = map.iter().map(|(_, v)| *v).collect();
                    values.len() == map.len()
                        && (min..=max).all(|v| values.contains(&v))
                        && values.len() as i64 == max - min + 1
                }
                _ => false,
            };

        let type_name = line(key, "Type").unwrap();
        if is_enum {
            assert_eq!(type_name, "enum", "{ctx}");
            assert_eq!(key.kind, ValueKind::Enum, "{ctx}");
            assert_eq!(key.gvariant_type, None, "{ctx}");
            assert_eq!(Some(&key.enum_values), o.map.as_ref(), "{ctx}: enum values");
            for (nick, _) in &key.enum_values {
                assert!(nick.chars().count() >= 2, "{ctx}: nick {nick}");
            }
            let OptionDefault::Int(d) = o.default else {
                panic!("{ctx}: an enumeration has an integer default")
            };
            let nick = &key
                .enum_values
                .iter()
                .find(|(_, v)| *v == d)
                .expect("default in the map")
                .0;
            assert_eq!(default, &gv_string(nick), "{ctx}: default");
            continue;
        }

        assert_eq!(
            key.gvariant_type,
            Some(expected_type(o.kind)),
            "{ctx}: type"
        );
        let expected_name = match o.kind {
            "Bool" => "bool",
            "Int" => "int",
            "Color" => "color",
            "FontWeight" => "font-weight",
            "Float" => "float",
            "String" => "string",
            "Gradient" => "gradient",
            "Vec2" => "vec2",
            "CssGap" => "css-gap",
            _ => unreachable!(),
        };
        assert_eq!(type_name, expected_name, "{ctx}");
        assert_eq!(key.kind.type_name(), expected_name, "{ctx}");

        let range = key.range.clone();
        match &o.default {
            OptionDefault::Bool(d) => {
                assert_eq!(default, if *d { "true" } else { "false" }, "{ctx}")
            }
            OptionDefault::CssGap(t, r, b, l) => {
                assert_eq!(default, &format!("({t}, {r}, {b}, {l})"), "{ctx}")
            }
            OptionDefault::Color(d) => assert_eq!(default, &d.to_string(), "{ctx}"),
            OptionDefault::FontWeight(d) => {
                assert_eq!(default, &d.to_string(), "{ctx}");
                // Font weights accept 100 to 1000.
                assert_eq!(range, Some(("100".into(), "1000".into())), "{ctx}");
            }
            OptionDefault::Int(d) => {
                assert_eq!(default, &d.to_string(), "{ctx}");
                let (min, max) = o.int_range;
                let expected = (min.is_some() || max.is_some()).then(|| {
                    (
                        min.unwrap_or(i64::MIN).to_string(),
                        max.unwrap_or(i64::MAX).to_string(),
                    )
                });
                assert_eq!(range, expected, "{ctx}: range");
                if let Some((lo, hi)) = &range {
                    assert!(
                        lo.parse::<i64>().unwrap() <= *d && *d <= hi.parse::<i64>().unwrap(),
                        "{ctx}: default in range"
                    );
                }
                match &o.map {
                    Some(map) => {
                        let names: Vec<String> =
                            map.iter().map(|(k, v)| format!("{k} = {v}")).collect();
                        assert_eq!(line(key, "Names"), Some(names.join(", ").as_str()), "{ctx}");
                        assert_eq!(&key.names, map, "{ctx}: names");
                    }
                    None => assert!(key.names.is_empty(), "{ctx}: names"),
                }
            }
            OptionDefault::Float(d) => {
                // The shortest decimal of the f32, which reads back as the same f32.
                assert_eq!(default, &format!("{d:?}"), "{ctx}");
                assert_eq!(
                    (default.parse::<f64>().unwrap() as f32).to_bits(),
                    d.to_bits(),
                    "{ctx}"
                );
                let expected = match o.float_range {
                    (None, None) => None,
                    (min, max) => Some((
                        min.map(|n| format!("{n:?}"))
                            .unwrap_or_else(|| format!("{:?}", f64::MIN)),
                        max.map(|n| format!("{n:?}"))
                            .unwrap_or_else(|| format!("{:?}", f64::MAX)),
                    )),
                };
                assert_eq!(range, expected, "{ctx}: range");
                if let Some((lo, hi)) = &range {
                    let v = default.parse::<f64>().unwrap();
                    assert!(
                        lo.parse::<f64>().unwrap() <= v && v <= hi.parse::<f64>().unwrap(),
                        "{ctx}: default in range"
                    );
                }
            }
            OptionDefault::Str(d) => {
                assert_eq!(default, &gv_string(d), "{ctx}");
                match &o.validator {
                    Some(ValidatorInfo::StrChoice(list))
                        if list.iter().all(|e| !e.is_empty() && !e.ends_with('*')) =>
                    {
                        let mut expected = Vec::new();
                        if !list.contains(d) {
                            expected.push(d.clone());
                        }
                        expected.extend(list.iter().cloned());
                        assert_eq!(key.choices, expected, "{ctx}: choices");
                    }
                    _ => assert!(key.choices.is_empty(), "{ctx}: choices"),
                }
                if let Some(ValidatorInfo::StrChoice(list)) = &o.validator {
                    let quoted: Vec<String> = list.iter().map(|e| format!("\"{e}\"")).collect();
                    assert!(
                        description.contains(&format!("Allowed values: {}", quoted.join(", "))),
                        "{ctx}"
                    );
                }
            }
            OptionDefault::Gradient(hex) => {
                assert_eq!(default, &format!("([{hex}], 0.0)"), "{ctx}");
            }
            OptionDefault::Vec2(x, y) => {
                assert_eq!(default, &format!("({x:?}, {y:?})"), "{ctx}");
                if let Some(ValidatorInfo::Vec2Range { .. }) = &o.validator {
                    assert!(description.contains("Vector range: ["), "{ctx}");
                }
            }
        }

        if !matches!(o.kind, "Int" | "Float" | "FontWeight") {
            assert!(key.range.is_none(), "{ctx}: range");
        }
        if let Some(n) = &o.deprecation_notice {
            assert_eq!(line(key, "Deprecated"), Some(n.as_str()), "{ctx}");
        }
        if o.refresh != 0 {
            let refresh = line(key, "Refresh").expect("refresh line");
            let bits = refresh.split(" | ").fold(0u16, |acc, n| acc | flags[n]);
            assert_eq!(bits, o.refresh, "{ctx}: refresh");
        } else {
            assert!(line(key, "Refresh").is_none(), "{ctx}");
        }
    }
}

#[test]
fn every_option_map_is_an_enumeration() {
    // Every option map names every value of its range.
    let maps = specs().into_iter().filter(|o| o.map.is_some()).count();
    let enums = schema::option_keys()
        .into_iter()
        .filter(|k| k.kind == ValueKind::Enum)
        .count();
    assert_eq!(enums, maps);
}

// The list layout of crates/config/src/schema/lists.rs: twelve lists in a
// fixed order, descriptions naming the list first and every field on its
// own line.
#[test]
fn list_layout() {
    for list in lists::LIST_KEYS {
        let description = list.description_text();
        assert_eq!(
            description.lines().next().unwrap(),
            format!("HyperWM list: {}", list.key)
        );
        for field in list.fields {
            assert!(
                description.contains(&format!("Field {} ({}, ", field.name, field.gvariant_type)),
                "{}: {}",
                list.key,
                field.name
            );
        }
        assert_eq!(lists::list_key(list.key), Some(list));
    }
    let names: Vec<&str> = lists::LIST_KEYS.iter().map(|k| k.key).collect();
    assert_eq!(
        names,
        [
            "monitors",
            "devices",
            "binds",
            "curves",
            "animations",
            "gestures",
            "window-rules",
            "layer-rules",
            "workspace-rules",
            "env",
            "exec",
            "permissions"
        ]
    );
}

/// The documented semantics of the lists HyperTK's settings application
/// writes match what the compositor does with them (a monitor entry starts
/// from the earlier rule of the same output and replaces its fields; binds
/// and gestures may name a dispatcher the embedded shell registers).
#[test]
fn list_layout_documents_monitor_merging_and_shell_dispatchers() {
    use hyperwm_config::schema::lists::list_key;
    let monitors = list_key("monitors").unwrap().description_text();
    assert!(
        monitors.contains("a later entry for the same output updates the earlier rule"),
        "{monitors}"
    );
    assert!(monitors.contains("the others are kept"), "{monitors}");
    let binds = list_key("binds").unwrap().description_text();
    assert!(
        binds.contains("Field dispatcher (s, required): dispatcher name in the classic syntax"),
        "{binds}"
    );
    assert!(
        binds.contains("or one the embedded shell registers"),
        "{binds}"
    );
    let gestures = list_key("gestures").unwrap().description_text();
    assert!(
        gestures.contains("or one the embedded shell registers"),
        "{gestures}"
    );
}
