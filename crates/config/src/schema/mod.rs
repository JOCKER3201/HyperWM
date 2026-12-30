// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The typed form of the compositor options: the value kind of every option of
// the option table (crate::values), its default and range as GVariant text
// (the compositor keeps option values as GVariant values internally), and the
// layouts of the list-valued settings. The Lua catalogue (crate::luaconf) and
// the classic conversion of `hyperctl keyword` (classic) are built on it.

//! The typed form of the compositor options.
//!
//! [`option_keys`] describes every option of the table in declaration order:
//! its [`ValueKind`], its default and range in the GVariant text format
//! ([`text`]), its choices or value names, its summary and the `Field: value`
//! lines of its description. Integer options whose option map names every
//! value of their range are enumerations of that map ([`ValueKind::Enum`]);
//! the others keep the integer and list the map as value names.
//!
//! The list-valued settings (monitor rules, binds, rules, animations,
//! gestures, environment, exec, ...) are described by [`lists`].

pub mod classic;
pub mod lists;
pub mod text;

use std::collections::HashSet;
use std::sync::OnceLock;

use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

use crate::supplementary::prop_refresher::prop_refresher as supplementary;
use crate::values::config_values::{
    BoolValue, ColorValue, CssGapValue, FloatValue, FontWeightValue, GradientValue, IValue,
    IntValue, StringValue, ValidatorInfo, Vec2Value, format_float,
};

/// The value types of the options, with the GVariant type each is kept as.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ValueKind {
    /// A boolean option: `b`.
    Bool,
    /// An integer option without a usable option map: `x`.
    Int,
    /// An integer option whose option map names every value of its range: an enumeration of the map, kept as the nick.
    Enum,
    /// A float option: `d`.
    Float,
    /// A string option: `s`.
    String,
    /// A colour option: `x`, the colour as `0xAARRGGBB` (`-1` means unset where an option says so).
    Color,
    /// A gradient option: `(axd)`, the colours as `0xAARRGGBB` and the angle in degrees.
    Gradient,
    /// A vector option: `(dd)`, x and y.
    Vec2,
    /// A CSS-style gap option: `(xxxx)`, top, right, bottom and left.
    CssGap,
    /// A font weight option: `x`, the weight from 100 to 1000.
    FontWeight,
}

impl ValueKind {
    /// The GVariant type string; `None` for enumerations (kept as the nick, type `s`).
    pub fn gvariant_type(self) -> Option<&'static str> {
        match self {
            ValueKind::Bool => Some("b"),
            ValueKind::Int => Some("x"),
            ValueKind::Enum => None,
            ValueKind::Float => Some("d"),
            ValueKind::String => Some("s"),
            ValueKind::Color => Some("x"),
            ValueKind::Gradient => Some("(axd)"),
            ValueKind::Vec2 => Some("(dd)"),
            ValueKind::CssGap => Some("(xxxx)"),
            ValueKind::FontWeight => Some("x"),
        }
    }

    /// The type name of the `Type:` line of an option's description.
    pub fn type_name(self) -> &'static str {
        match self {
            ValueKind::Bool => "bool",
            ValueKind::Int => "int",
            ValueKind::Enum => "enum",
            ValueKind::Float => "float",
            ValueKind::String => "string",
            ValueKind::Color => "color",
            ValueKind::Gradient => "gradient",
            ValueKind::Vec2 => "vec2",
            ValueKind::CssGap => "css-gap",
            ValueKind::FontWeight => "font-weight",
        }
    }

    /// How the GVariant value is encoded, for the description; `None` where the type says it all.
    pub fn encoding(self) -> Option<&'static str> {
        match self {
            ValueKind::Color => Some("0xAARRGGBB as an integer"),
            ValueKind::Gradient => Some("(colors as 0xAARRGGBB integers, angle in degrees)"),
            ValueKind::Vec2 => Some("(x, y)"),
            ValueKind::CssGap => Some("(top, right, bottom, left)"),
            ValueKind::FontWeight => Some(
                "weight from 100 to 1000 (thin 100, ultralight 200, light 300, semilight 350, book 380, normal 400, medium 500, semibold 600, bold 700, ultrabold 800, heavy 900, ultraheavy 1000)",
            ),
            ValueKind::Enum => Some("the name (nick) of the value, as a string"),
            _ => None,
        }
    }
}

/// The typed description of one option.
#[derive(Clone, PartialEq, Debug)]
pub struct OptionKey {
    /// The option (`general:border_size`).
    pub name: &'static str,
    pub kind: ValueKind,
    /// The GVariant type; `None` for enumerations (kept as the nick, `s`).
    pub gvariant_type: Option<&'static str>,
    /// The enumeration's values (nick, value) in declaration order, for enumerations.
    pub enum_values: Vec<(String, i64)>,
    /// The value names of an integer option that is no enumeration (name, value).
    pub names: Vec<(String, i64)>,
    /// The default in the GVariant text format.
    pub default: String,
    /// The inclusive range (min, max) in the GVariant text format.
    pub range: Option<(String, String)>,
    /// The allowed strings of a string option whose choices are exact (the
    /// default first when the choices do not include it).
    pub choices: Vec<String>,
    /// The option's description.
    pub summary: String,
    /// The `Field: value` lines of the description (`Type` first).
    pub description: Vec<(String, String)>,
}

impl OptionKey {
    /// The description lines joined as `Field: value` lines.
    pub fn description_text(&self) -> String {
        self.description
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The names of the refresh flags whose own bit is set, in bit order.
pub fn refresh_names(bits: supplementary::PropRefreshBits) -> Vec<&'static str> {
    const FLAGS: &[(&str, u16)] = &[
        ("REFRESH_LAYOUTS", supplementary::REFRESH_LAYOUTS),
        (
            "REFRESH_INPUT_DEVICES",
            supplementary::REFRESH_INPUT_DEVICES,
        ),
        (
            "REFRESH_SCREEN_SHADER",
            supplementary::REFRESH_SCREEN_SHADER,
        ),
        ("REFRESH_BLUR_FB", supplementary::REFRESH_BLUR_FB),
        ("REFRESH_RULES", supplementary::REFRESH_RULES),
        ("REFRESH_WINDOW_STATES", 1 << 5),
        ("REFRESH_MONITOR_STATES", 1 << 6),
        ("REFRESH_CURSOR_ZOOMS", supplementary::REFRESH_CURSOR_ZOOMS),
        (
            "REFRESH_CONFIG_WATCHER",
            supplementary::REFRESH_CONFIG_WATCHER,
        ),
        (
            "REFRESH_GRADIENTS_GROUPBAR",
            supplementary::REFRESH_GRADIENTS_GROUPBAR,
        ),
    ];
    FLAGS
        .iter()
        .filter(|(_, bit)| bits & bit != 0)
        .map(|(name, _)| *name)
        .collect()
}

/// Whether an option map is an enumeration: it names every value of
/// `[min, max]` once, the default among them, with distinct nicks of at least
/// two characters.
fn map_is_enum(int: &IntValue) -> bool {
    let (Some(map), Some(min), Some(max)) = (&int.map, int.min, int.max) else {
        return false;
    };
    if min > max {
        return false;
    }
    let values: HashSet<i64> = map.iter().map(|(_, v)| *v).collect();
    let nicks: HashSet<&str> = map.iter().map(|(k, _)| k.as_str()).collect();
    values.len() == map.len()
        && nicks.len() == map.len()
        && map.iter().all(|(k, _)| k.len() >= 2)
        && (max - min + 1) as u128 == values.len() as u128
        && (min..=max).all(|v| values.contains(&v))
        && values.contains(&int.default_val())
}

fn map_text(map: &[(String, i64)]) -> String {
    map.iter()
        .map(|(k, v)| format!("{k} = {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The typed description of one option.
pub fn option_key(value: &Sp<dyn IValue>) -> OptionKey {
    // The touch gesture options and HyperWM's own options name their origin
    // (crate::values::hyperwm_values).
    let origin = crate::values::hyperwm_values::extra_origin(value.name());
    let mut description: Vec<(String, String)> = Vec::new();
    let mut names = Vec::new();
    let mut enum_values = Vec::new();
    let mut range = None;
    let mut choices = Vec::new();
    let mut extra: Vec<(String, String)> = Vec::new();

    let (kind, default) = if let Some(x) = dynamic_pointer_cast::<BoolValue, _>(value).try_deref() {
        (ValueKind::Bool, text::bool_text(x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<IntValue, _>(value).try_deref() {
        if map_is_enum(x) {
            let map = x.map.clone().unwrap_or_default();
            let nick = map
                .iter()
                .find(|(_, v)| *v == x.default_val())
                .map(|(k, _)| k.clone())
                .unwrap_or_default();
            extra.push(("Values".into(), map_text(&map)));
            enum_values = map;
            (ValueKind::Enum, text::string_text(&nick))
        } else {
            if x.min.is_some() || x.max.is_some() {
                range = Some((
                    text::int_text(x.min.unwrap_or(i64::MIN)),
                    text::int_text(x.max.unwrap_or(i64::MAX)),
                ));
            }
            if let Some(map) = &x.map {
                extra.push(("Names".into(), map_text(map)));
                names = map.clone();
            }
            (ValueKind::Int, text::int_text(x.default_val()))
        }
    } else if let Some(x) = dynamic_pointer_cast::<FloatValue, _>(value).try_deref() {
        if x.min.is_some() || x.max.is_some() {
            range = Some((
                x.min
                    .map(text::float_text)
                    .unwrap_or_else(|| text::double_text(f64::MIN)),
                x.max
                    .map(text::float_text)
                    .unwrap_or_else(|| text::double_text(f64::MAX)),
            ));
        }
        (ValueKind::Float, text::float_text(x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<StringValue, _>(value).try_deref() {
        if let Some(validator) = x.validator() {
            match validator.info() {
                ValidatorInfo::StrChoice(list) => {
                    let quoted: Vec<String> = list.iter().map(|e| format!("\"{e}\"")).collect();
                    let prefix_note = if list.iter().any(|e| e.ends_with('*')) {
                        " (an entry ending in * is a prefix)"
                    } else {
                        ""
                    };
                    extra.push((
                        "Allowed values".into(),
                        format!("{}{prefix_note}", quoted.join(", ")),
                    ));
                    if list.iter().all(|e| !e.is_empty() && !e.ends_with('*')) {
                        let default = x.default_val();
                        if !list.contains(&default) {
                            choices.push(default);
                        }
                        choices.extend(list.iter().cloned());
                    }
                }
                ValidatorInfo::Vec2Range { .. } | ValidatorInfo::Custom => {
                    extra.push(("Validated".into(), "yes".into()));
                }
            }
        }
        (ValueKind::String, text::string_text(&x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<ColorValue, _>(value).try_deref() {
        (ValueKind::Color, text::int_text(x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<GradientValue, _>(value).try_deref() {
        (ValueKind::Gradient, text::gradient_text(&x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<Vec2Value, _>(value).try_deref() {
        if let Some(validator) = x.validator() {
            match *validator.info() {
                ValidatorInfo::Vec2Range {
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                } => extra.push((
                    "Vector range".into(),
                    format!(
                        "[{}, {}] to [{}, {}]",
                        format_float(min_x),
                        format_float(min_y),
                        format_float(max_x),
                        format_float(max_y)
                    ),
                )),
                ValidatorInfo::StrChoice(_) | ValidatorInfo::Custom => {
                    extra.push(("Validated".into(), "yes".into()))
                }
            }
        }
        (ValueKind::Vec2, text::vec2_text(x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<CssGapValue, _>(value).try_deref() {
        if x.min.is_some() || x.max.is_some() {
            extra.push((
                "Side range".into(),
                format!(
                    "{} to {}",
                    x.min.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    x.max.map(|v| v.to_string()).unwrap_or_else(|| "-".into())
                ),
            ));
        }
        (ValueKind::CssGap, text::css_gap_text(x.default_val()))
    } else if let Some(x) = dynamic_pointer_cast::<FontWeightValue, _>(value).try_deref() {
        // The range a font weight accepts; the named weights map into it.
        range = Some((text::int_text(100), text::int_text(1000)));
        (ValueKind::FontWeight, text::int_text(x.default_val().value))
    } else {
        panic!(
            "schema: option {} has a value type this module does not know",
            value.name()
        );
    };

    description.push(("Type".into(), kind.type_name().into()));
    if let Some(encoding) = kind.encoding() {
        description.push(("Encoding".into(), encoding.into()));
    }
    description.extend(extra);
    let refresh = refresh_names(value.refresh_bits());
    if !refresh.is_empty() {
        description.push(("Refresh".into(), refresh.join(" | ")));
    }
    if let Some(notice) = value.deprecation_notice() {
        description.push(("Deprecated".into(), notice.into()));
    }
    if let Some(origin) = origin {
        description.push(("Origin".into(), origin.source.into()));
    }

    OptionKey {
        name: value.name(),
        kind,
        gvariant_type: kind.gvariant_type(),
        enum_values,
        names,
        default,
        range,
        choices,
        summary: value.description().to_string(),
        description,
    }
}

/// Every option: the options of the general table in declaration order,
/// then the touch gesture options and HyperWM's own
/// (`crate::values::hyperwm_values`).
pub fn option_keys() -> Vec<OptionKey> {
    crate::values::hyperwm_values::all_config_values()
        .iter()
        .map(option_key)
        .collect()
}

/// [`option_keys`], built once per process.
pub fn cached_option_keys() -> &'static [OptionKey] {
    static KEYS: OnceLock<Vec<OptionKey>> = OnceLock::new();
    KEYS.get_or_init(option_keys)
}

/// The option of a classic name (`decoration:blur:passes`).
pub fn option_key_of(name: &str) -> Option<&'static OptionKey> {
    let name = name.trim();
    cached_option_keys().iter().find(|k| k.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_flag_names() {
        assert_eq!(
            refresh_names(supplementary::REFRESH_WINDOW_STATES),
            ["REFRESH_RULES", "REFRESH_WINDOW_STATES"]
        );
        assert_eq!(
            refresh_names(supplementary::REFRESH_MONITOR_STATES),
            ["REFRESH_LAYOUTS", "REFRESH_MONITOR_STATES"]
        );
        assert!(refresh_names(0).is_empty());
    }

    #[test]
    fn value_kinds() {
        assert_eq!(ValueKind::Gradient.gvariant_type(), Some("(axd)"));
        assert_eq!(ValueKind::Enum.gvariant_type(), None);
        assert_eq!(ValueKind::CssGap.type_name(), "css-gap");
    }

    // Expected values: the documented option table (border_size: integer, default
    // 1, 0 to 20; input:follow_mouse: the map disabled 0, follow 1, detached 2,
    // separate 3, default 1).
    #[test]
    fn option_descriptions() {
        let k = option_key_of("general:border_size").unwrap();
        assert_eq!(k.kind, ValueKind::Int);
        assert_eq!(k.default, "1");
        let k = option_key_of(" input:follow_mouse ").unwrap();
        assert_eq!(k.kind, ValueKind::Enum);
        assert_eq!(k.default, "'follow'");
        assert_eq!(k.enum_values[1], ("follow".to_string(), 1));
        assert_eq!(k.description[0], ("Type".to_string(), "enum".to_string()));
        assert!(option_key_of("general:no_such_option").is_none());
    }
}
