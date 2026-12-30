// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Naming of generated items: the Rust naming of docs/API.md (`WlSurface`,
// `WL_SURFACE_INTERFACE`); Rust keywords are sanitized.

/// Identifiers that cannot be used as they are in generated code: Rust
/// keywords (strict, reserved and edition 2024 ones) and the local names the
/// generated dispatch code uses itself.
const RESERVED: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
    // Locals of the generated code.
    "args", "h", "opcode",
];

/// A name that is safe to use as an identifier in generated code.
pub fn sanitize(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    if RESERVED.contains(&out.as_str()) {
        out.push('_');
    }
    out
}

/// Camel case: `wl_output_transform` becomes `WlOutputTransform`. Empty
/// segments (leading, trailing or doubled underscores) are dropped.
pub fn pascal(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    for part in snake.split(['_', '-']).filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// Name of the interface table: `wl_surface` becomes `WL_SURFACE_INTERFACE`.
pub fn table_name(interface: &str) -> String {
    format!("{}_INTERFACE", sanitize_upper(interface))
}

fn sanitize_upper(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Name of the server wrapper (`WlSurface`).
pub fn server_wrapper(interface: &str) -> String {
    pascal(interface)
}

/// Name of the client wrapper (`CcWlSurface`).
pub fn client_wrapper(interface: &str) -> String {
    format!("Cc{}", pascal(interface))
}

/// Module name of a protocol file: the XML stem in snake case.
pub fn module_name(stem: &str) -> String {
    let mut out = String::new();
    let mut previous_lower = false;
    for c in stem.chars() {
        if c.is_ascii_uppercase() {
            if previous_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            previous_lower = false;
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
            previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        } else {
            out.push('_');
            previous_lower = false;
        }
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    if RESERVED.contains(&out.as_str()) {
        out.push('_');
    }
    out
}

/// Name of the constant for an enum entry: the `<IFACE>_<ENUM>_` prefix of
/// the XML value name is dropped and a leading digit gets an underscore
/// (`transform` entry `90` becomes `_90`).
pub fn entry_const(entry: &str) -> String {
    let mut out = sanitize_upper(entry);
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pascal_case() {
        assert_eq!(pascal("wl_output_transform"), "WlOutputTransform");
        assert_eq!(pascal("zwlr_layer_shell_v1"), "ZwlrLayerShellV1");
        assert_eq!(client_wrapper("wl_surface"), "CcWlSurface");
    }

    #[test]
    fn modules_and_tables() {
        assert_eq!(module_name("xdg-shell"), "xdg_shell");
        assert_eq!(
            module_name("wlr-layer-shell-unstable-v1"),
            "wlr_layer_shell_unstable_v1"
        );
        assert_eq!(module_name("XDGShell"), "xdgshell");
        assert_eq!(table_name("wl_surface"), "WL_SURFACE_INTERFACE");
    }

    #[test]
    fn identifiers() {
        assert_eq!(sanitize("move"), "move_");
        assert_eq!(sanitize("type"), "type_");
        assert_eq!(sanitize("x"), "x");
        assert_eq!(entry_const("90"), "_90");
        assert_eq!(entry_const("flipped_90"), "FLIPPED_90");
    }
}
