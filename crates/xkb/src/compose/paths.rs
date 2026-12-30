// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/paths.h
//   src/compose/paths.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: strdup'ed results are `Option<String>`.
// PORT: get_locale_compose_file_path takes the `#else` branch of upstream's HAVE_NEWLOCALE
// PORT: block: validating an unlisted locale with newlocale(3) needs libc, which this crate
// PORT: does not depend on, so a locale missing from compose.dir has no Compose file.

//! Lookup of Compose files.

use std::fs::File;

use crate::config::XLOCALEDIR;
use crate::context::{Context, xkb_context_getenv};
use crate::utils::{is_space, map_file, streq};
use crate::utils_paths::is_absolute_path;

/// `enum resolve_name_direction`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolveNameDirection {
    LeftToRight,
    RightToLeft,
}

/// `get_xlocaledir_path`.
pub fn get_xlocaledir_path(ctx: &Context) -> String {
    xkb_context_getenv(ctx, "XLOCALEDIR").unwrap_or_else(|| XLOCALEDIR.to_owned())
}

/// Files like compose.dir have the format LEFT: RIGHT.  Lookup `name` in
/// such a file and return its matching value, according to `direction`.
/// `filename` is relative to the xlocaledir.
fn resolve_name(
    ctx: &Context,
    filename: &str,
    direction: ResolveNameDirection,
    name: &str,
) -> Option<String> {
    let xlocaledir = get_xlocaledir_path(ctx);

    let path = format!("{xlocaledir}/{filename}");
    if path.len() >= 512 {
        return None;
    }

    let mut file = File::open(&path).ok()?;
    let string = map_file(&mut file)?;
    drop(file);

    let end = string.len();
    let mut s = 0;
    let name = name.as_bytes();
    let name_len = name.len();
    let mut matched: Option<String> = None;

    while s < end {
        // Skip spaces.
        while s < end && is_space(string[s]) {
            s += 1;
        }

        // Skip comments.
        if s < end && string[s] == b'#' {
            while s < end && string[s] != b'\n' {
                s += 1;
            }
            continue;
        }

        // Get the left value.
        let left = s;
        while s < end && !is_space(string[s]) && string[s] != b':' {
            s += 1;
        }
        let left_len = s - left;

        // There's an optional colon between left and right.
        if s < end && string[s] == b':' {
            s += 1;
        }

        // Skip spaces.
        while s < end && is_space(string[s]) {
            s += 1;
        }

        // Get the right value.
        let right = s;
        while s < end && !is_space(string[s]) {
            s += 1;
        }
        let right_len = s - right;

        // Discard rest of line.
        while s < end && string[s] != b'\n' {
            s += 1;
        }

        if direction == ResolveNameDirection::LeftToRight {
            if left_len == name_len && string[left..left + left_len] == *name {
                matched =
                    Some(String::from_utf8_lossy(&string[right..right + right_len]).into_owned());
                break;
            }
        } else if right_len == name_len && string[right..right + right_len] == *name {
            matched = Some(String::from_utf8_lossy(&string[left..left + left_len]).into_owned());
            break;
        }
    }

    matched
}

/// `resolve_locale`.
pub fn resolve_locale(ctx: &Context, locale: &str) -> Option<String> {
    let alias = resolve_name(
        ctx,
        "locale.alias",
        ResolveNameDirection::LeftToRight,
        locale,
    );
    Some(alias.unwrap_or_else(|| locale.to_owned()))
}

/// `get_xcomposefile_path`.
pub fn get_xcomposefile_path(ctx: &Context) -> Option<String> {
    xkb_context_getenv(ctx, "XCOMPOSEFILE")
}

/// `get_xdg_xcompose_file_path`.
pub fn get_xdg_xcompose_file_path(ctx: &Context) -> Option<String> {
    let xdg_config_home = xkb_context_getenv(ctx, "XDG_CONFIG_HOME");
    match xdg_config_home {
        Some(dir) if is_absolute_path(&dir) => Some(format!("{dir}/XCompose")),
        _ => {
            let home = xkb_context_getenv(ctx, "HOME")?;
            Some(format!("{home}/.config/XCompose"))
        }
    }
}

/// `get_home_xcompose_file_path`.
pub fn get_home_xcompose_file_path(ctx: &Context) -> Option<String> {
    let home = xkb_context_getenv(ctx, "HOME")?;
    Some(format!("{home}/.XCompose"))
}

/// `get_locale_compose_file_path`.
pub fn get_locale_compose_file_path(ctx: &Context, locale: &str) -> Option<String> {
    // WARNING: Random workaround ahead.
    //
    // We currently do not support non-UTF-8 Compose files.  The C/POSIX
    // locale is specified to be the default fallback locale with an
    // ASCII charset.  But for some reason the compose.dir points the C
    // locale to the iso8859-1/Compose file, which is not ASCII but
    // ISO8859-1.  Since this is bound to happen a lot, and since our API
    // is UTF-8 based, and since 99% of the time a C locale is really just
    // a misconfiguration for UTF-8, let's do the most helpful thing.
    const FALLBACK: &str = "en_US.UTF-8";
    const REGISTRY: &str = "compose.dir";
    let locale = if streq(locale, "C") { FALLBACK } else { locale };

    let resolved = resolve_name(ctx, REGISTRY, ResolveNameDirection::RightToLeft, locale)?; // PORT: no HAVE_NEWLOCALE fallback

    if is_absolute_path(&resolved) {
        Some(resolved)
    } else {
        let xlocaledir = get_xlocaledir_path(ctx);
        Some(format!("{xlocaledir}/{resolved}"))
    }
}
