// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/include.c
//   src/xkbcomp/include.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: string outputs are owned `String`s; `buf`/`buf_size` path buffers become a returned
// PORT: `String` with the same maximum length checks (PATH_MAX).

//! Include statement parsing and file lookup.

use std::fs::File;
use std::rc::Rc;

use crate::context::{
    Context, xkb_context_failed_include_path_get, xkb_context_getenv, xkb_context_include_path_get,
    xkb_context_include_path_get_extra_path, xkb_context_include_path_get_system_path,
    xkb_context_num_failed_include_paths, xkb_context_num_include_paths,
};
use crate::messages_codes::{
    XKB_ERROR_INCLUDED_FILE_NOT_FOUND, XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
    XKB_ERROR_INVALID_INCLUDED_FILE, XKB_ERROR_INVALID_PATH, XKB_ERROR_RECURSIVE_INCLUDE,
    XKB_LOG_MESSAGE_NO_ID,
};
use crate::scanner_utils::*;
use crate::utils_paths::is_absolute_path;
use crate::xkbcomp::ast::*;
use crate::xkbcomp::ast_build::xkb_file_type_to_string;
use crate::xkbcomp::scanner::XkbParseFile;

pub const INCLUDE_MAX_DEPTH: u32 = 15;

pub const MERGE_OVERRIDE_PREFIX: u8 = b'+';
pub const MERGE_AUGMENT_PREFIX: u8 = b'|';
pub const MERGE_REPLACE_PREFIX: u8 = b'^';
pub const MERGE_DEFAULT_PREFIX: u8 = MERGE_OVERRIDE_PREFIX;

#[inline]
pub fn is_merge_mode_prefix(ch: u8) -> bool {
    ch == MERGE_OVERRIDE_PREFIX || ch == MERGE_AUGMENT_PREFIX || ch == MERGE_REPLACE_PREFIX
}

pub const MERGE_MODE_PREFIXES: [u8; 3] = [
    MERGE_OVERRIDE_PREFIX,
    MERGE_AUGMENT_PREFIX,
    MERGE_REPLACE_PREFIX,
];

/// Size of the path buffers used by the include lookup (`PATH_MAX`).
pub const PATH_MAX: usize = 4096;

/// Extract the first token from an include statement.
/// @param str_inout Input statement, modified in-place. Can be passed in
/// repeatedly. If str_inout is None, the parsing has completed.
/// @param file_rtrn Set to the include file to be used.
/// @param map_rtrn Set to whatever comes after ), if any.
/// @param nextop_rtrn Set to the next operation in the complete statement.
/// @param extra_data Set to the string between ‘(’ and ‘)’, if any.
///
/// @return true if parsing was successful, false for an illegal string.
///
/// Example: "evdev+aliases(qwerty)"
///      str_inout = aliases(qwerty)
///      nextop_retrn = +
///      extra_data = NULL
///      file_rtrn = evdev
///      map_rtrn = NULL
///
/// 2nd run with "aliases(qwerty)"
///      str_inout = NULL
///      file_rtrn = aliases
///      map_rtrn = qwerty
#[allow(non_snake_case)]
pub fn ParseIncludeMap(
    str_inout: &mut Option<&str>,
    file_rtrn: &mut Option<String>,
    map_rtrn: &mut Option<String>,
    nextop_rtrn: &mut u8,
    extra_data: &mut Option<String>,
) -> bool {
    let Some(input) = *str_inout else {
        return false;
    };
    let mut str_ = input;
    let mut next: Option<&str> = None;

    // Find the position in the string where the next file is included,
    // if there is more than one left in the statement.
    if let Some(pos) = str_.bytes().position(|c| MERGE_MODE_PREFIXES.contains(&c)) {
        // Got more files, this function will be called again.
        *nextop_rtrn = str_.as_bytes()[pos];
        // Separate the string, for strchr etc. to work on this file only.
        next = Some(&str_[pos + 1..]);
        str_ = &str_[..pos];
    } else {
        // This is the last file in this statement, won't be called again.
        *nextop_rtrn = 0;
    }

    // Search for the explicit group designator, if any. If it's there,
    // it goes after the file name and map.
    if let Some(pos) = str_.find(':') {
        *extra_data = Some(str_[pos + 1..].to_owned());
        str_ = &str_[..pos];
    } else {
        *extra_data = None;
    }

    // Look for a map, if any.
    match str_.find('(') {
        None => {
            // No map.
            *file_rtrn = Some(str_.to_owned());
            *map_rtrn = None;
        }
        Some(0) => {
            // Map without file - invalid.
            *extra_data = None;
            return false;
        }
        Some(pos) => {
            // Got a map; separate the file and the map for the strdup's.
            *file_rtrn = Some(str_[..pos].to_owned());
            let rest = &str_[pos + 1..];
            match rest.find(')') {
                Some(end) if end + 1 == rest.len() => {
                    *map_rtrn = Some(rest[..end].to_owned());
                }
                _ => {
                    *file_rtrn = None;
                    *extra_data = None;
                    return false;
                }
            }
        }
    }

    // Set up the next file for the next call, if any.
    if *nextop_rtrn == 0 {
        *str_inout = None;
    } else if is_merge_mode_prefix(*nextop_rtrn) {
        *str_inout = next;
    } else {
        return false;
    }

    true
}

#[allow(non_snake_case)]
fn DirectoryForInclude(type_: XkbFileType) -> &'static str {
    match type_ {
        FILE_TYPE_KEYCODES => "keycodes",
        FILE_TYPE_TYPES => "types",
        FILE_TYPE_COMPAT => "compat",
        FILE_TYPE_SYMBOLS => "symbols",
        FILE_TYPE_GEOMETRY => "geometry",
        FILE_TYPE_KEYMAP => "keymap",
        FILE_TYPE_RULES => "rules",
        _ => "",
    }
}

#[allow(non_snake_case)]
fn LogIncludePaths(ctx: &Context) {
    if xkb_context_num_include_paths(ctx) > 0 {
        log_err!(
            ctx,
            XKB_ERROR_INCLUDED_FILE_NOT_FOUND,
            "{} include paths searched:\n",
            xkb_context_num_include_paths(ctx)
        );
        for i in 0..xkb_context_num_include_paths(ctx) {
            log_err!(
                ctx,
                XKB_ERROR_INCLUDED_FILE_NOT_FOUND,
                "\t{}\n",
                xkb_context_include_path_get(ctx, i).unwrap_or_default()
            );
        }
    } else {
        log_err!(
            ctx,
            XKB_ERROR_INCLUDED_FILE_NOT_FOUND,
            "There are no include paths to search\n"
        );
    }

    if xkb_context_num_failed_include_paths(ctx) > 0 {
        log_err!(
            ctx,
            XKB_ERROR_INCLUDED_FILE_NOT_FOUND,
            "{} include paths could not be added:\n",
            xkb_context_num_failed_include_paths(ctx)
        );
        for i in 0..xkb_context_num_failed_include_paths(ctx) {
            log_err!(
                ctx,
                XKB_ERROR_INCLUDED_FILE_NOT_FOUND,
                "\t{}\n",
                xkb_context_failed_include_path_get(ctx, i).unwrap_or_default()
            );
        }
    }
}

/// Expand the `%`-escapes of an include path; None on error.
fn expand_percent(
    ctx: &Rc<Context>,
    parent_file_name: &str,
    type_dir: &str,
    buf_size: usize,
    name: &[u8],
) -> Option<Vec<u8>> {
    let mut s = scanner_init(ctx, name, parent_file_name);
    s.buf_pos = 0;

    while !scanner_eof(&s) && !scanner_eol(&s) {
        if scanner_chr(&mut s, b'%') {
            if scanner_chr(&mut s, b'%') {
                scanner_buf_append(&mut s, b'%');
            } else if scanner_chr(&mut s, b'H') {
                let Some(home) = xkb_context_getenv(ctx, "HOME") else {
                    scanner_err!(
                        s,
                        XKB_LOG_MESSAGE_NO_ID,
                        "%H was used in an include statement, but the HOME environment variable is not set"
                    );
                    return None;
                };
                if !scanner_buf_appends(&mut s, home.as_bytes()) {
                    scanner_err!(
                        s,
                        XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
                        "include path after expanding %H is too long"
                    );
                    return None;
                }
            } else if scanner_chr(&mut s, b'S') {
                let default_root = xkb_context_include_path_get_system_path(ctx);
                if !scanner_buf_appends(&mut s, default_root.as_bytes())
                    || !scanner_buf_append(&mut s, b'/')
                    || !scanner_buf_appends(&mut s, type_dir.as_bytes())
                {
                    scanner_err!(
                        s,
                        XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
                        "include path after expanding %S is too long"
                    );
                    return None;
                }
            } else if scanner_chr(&mut s, b'E') {
                let default_root = xkb_context_include_path_get_extra_path(ctx);
                if !scanner_buf_appends(&mut s, default_root.as_bytes())
                    || !scanner_buf_append(&mut s, b'/')
                    || !scanner_buf_appends(&mut s, type_dir.as_bytes())
                {
                    scanner_err!(
                        s,
                        XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
                        "include path after expanding %E is too long"
                    );
                    return None;
                }
            } else {
                let c = scanner_peek(&s) as char;
                scanner_err!(
                    s,
                    XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
                    "unknown % format ({}) in include statement",
                    c
                );
                return None;
            }
        } else {
            let c = scanner_next(&mut s);
            scanner_buf_append(&mut s, c);
        }
    }
    if !scanner_buf_append(&mut s, b'\0') {
        scanner_err!(
            s,
            XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
            "include path is too long; max: {}",
            SCANNER_BUF_SIZE
        );
        return None;
    }
    if s.buf_pos > buf_size {
        let pos = s.buf_pos;
        scanner_err!(
            s,
            XKB_ERROR_INSUFFICIENT_BUFFER_SIZE,
            "include path is too long: {} > {}",
            pos,
            buf_size
        );
        return None;
    }
    // Without the terminating NUL.
    Some(s.buf[..s.buf_pos - 1].to_vec())
}

/// Expand the `%`-escapes of a path: `Ok(None)` when there is nothing to expand,
/// `Err(())` on error (upstream: 0 / -1 / expanded length).
#[allow(clippy::result_unit_err)]
pub fn expand_path(
    ctx: &Rc<Context>,
    parent_file_name: &str,
    name: &str,
    type_: XkbFileType,
    buf_size: usize,
) -> Result<Option<String>, ()> {
    // Detect %-expansion
    let Some(k) = name.bytes().position(|c| c == b'%') else {
        return Ok(None);
    };

    // Process %-expansion

    // Copy prefix (usual case: k == 0)
    if k >= buf_size {
        log_err!(
            ctx,
            XKB_ERROR_INVALID_PATH,
            "Path is too long: {} > {}, got raw path: {}\n",
            k,
            buf_size,
            name
        );
        return Err(());
    }

    // Proceed to %-expansion
    let type_dir = DirectoryForInclude(type_);
    let expanded = expand_percent(
        ctx,
        parent_file_name,
        type_dir,
        buf_size - k,
        &name.as_bytes()[k..],
    )
    .ok_or(())?;
    let mut out = name.as_bytes()[..k].to_vec();
    out.extend_from_slice(&expanded);
    Ok(Some(String::from_utf8_lossy(&out).into_owned()))
}

/// Return an open file handle to the first file (counting from offset) with the
/// given name in the include paths, starting at the offset.
///
/// `offset` must be zero the first time this is called and is set to the index the
/// file was found. Call again with `offset+1` to keep searching through the
/// include paths.
///
/// If this function returns `Some`, `path` holds the full path to the file.
#[allow(non_snake_case)]
pub fn FindFileInXkbPath(
    ctx: &Context,
    _parent_file_name: &str,
    name: &str,
    type_: XkbFileType,
    path: &mut String,
    offset: &mut u32,
    required: bool,
) -> Option<File> {
    // We do not handle absolute paths here
    debug_assert!(!is_absolute_path(name));

    let type_dir = DirectoryForInclude(type_);

    let mut i = *offset;
    while i < xkb_context_num_include_paths(ctx) {
        let base = xkb_context_include_path_get(ctx, i).unwrap_or_default();
        let candidate = format!("{base}/{type_dir}/{name}");
        if candidate.len() >= PATH_MAX {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_PATH,
                "Path is too long: expected max length of {}, got: {}/{}/{}\n",
                PATH_MAX,
                base,
                type_dir,
                name
            );
            i += 1;
            continue;
        }

        if let Ok(file) = File::open(&candidate) {
            *path = candidate;
            *offset = i;
            return Some(file);
        }
        i += 1;
    }

    // We only print warnings if we can’t find the file on the first lookup
    if required && *offset == 0 {
        log_err!(
            ctx,
            XKB_ERROR_INCLUDED_FILE_NOT_FOUND,
            "Couldn't find file \"{}/{}\" in include paths\n",
            type_dir,
            name
        );
        LogIncludePaths(ctx);
    }

    None
}

#[allow(non_snake_case)]
pub fn ExceedsIncludeMaxDepth(ctx: &Context, include_depth: u32) -> bool {
    if include_depth >= INCLUDE_MAX_DEPTH {
        log_err!(
            ctx,
            XKB_ERROR_RECURSIVE_INCLUDE,
            "Exceeded include depth threshold ({})",
            INCLUDE_MAX_DEPTH
        );
        true
    } else {
        false
    }
}

/// Open the file given in the include statement and parse its contents.
#[allow(non_snake_case)]
pub fn ProcessIncludeFile(
    ctx: &Rc<Context>,
    stmt: &IncludeStmt,
    file_type: XkbFileType,
) -> Option<XkbFile> {
    // Resolve include statement:
    // - Explicit map name: look for an *exact match* only.
    // - Default map: look for an *explicit default* map (i.e. tagged with
    //   `default`: exact match), else fallback to the first *implicit* default
    //   map (weak match).
    let mut xkb_file: Option<XkbFile> = None; // Exact match
    let mut candidate: Option<XkbFile> = None; // Weak match

    let mut stmt_file: String = stmt.file.clone();
    let mut path = String::new();

    // Process %-expansion, if any
    // FIXME: use parent file name instead of “(unknow)”.
    let expanded = match expand_path(ctx, "(unknown)", &stmt.file, file_type, PATH_MAX) {
        Err(()) => return None, // Error
        Ok(Some(e)) => {
            // %-expanded
            stmt_file = e;
            true
        }
        Ok(None) => false,
    };

    // Lookup the first candidate
    let mut offset: u32 = 0;
    let absolute_path = is_absolute_path(&stmt_file);
    let mut file = if absolute_path {
        // Absolute path: no need for lookup in XKB paths
        File::open(&stmt_file).ok()
    } else if expanded {
        // Relative path after expansion
        //
        // Unlikely to happen, because %-expansion is meant to use absolute
        // paths. Considering that:
        // - we do not resolve paths before expansion, leading to unexpected
        //   result here;
        // - we need the buffer afterwards, but it currently contains the
        //   expanded path;
        // - this is an edge case;
        // we simply make the lookup fail.
        None
    } else {
        // FIXME: use parent file name instead of “(unknow)”.
        FindFileInXkbPath(
            ctx,
            "(unknown)",
            &stmt_file,
            file_type,
            &mut path,
            &mut offset,
            true,
        )
    };

    while let Some(mut f) = file.take() {
        xkb_file = XkbParseFile(ctx, &mut f, &stmt.file, stmt.map.as_deref());
        drop(f);

        if let Some(xf) = xkb_file.take() {
            if xf.file_type != file_type {
                log_err!(
                    ctx,
                    XKB_ERROR_INVALID_INCLUDED_FILE,
                    "Include file of wrong type (expected {}, got {}); Include file \"{}\" ignored\n",
                    xkb_file_type_to_string(file_type),
                    xkb_file_type_to_string(xf.file_type),
                    stmt.file
                );
            } else if stmt.map.is_some() || (xf.flags & MAP_IS_DEFAULT) != 0 {
                // Exact match: explicit map name or explicit default map.
                // Lookup stops here.
                xkb_file = Some(xf);
                break;
            } else if candidate.is_none() {
                // Weak match: looking for an explicit default map, but found
                // only the first *implicit* default map (e.g. first map of the
                // file). Use as fallback, but keep looking for an exact match.
                candidate = Some(xf);
            } else {
                // Weak match, but we already have a previous candidate.
                // Keep looking for an exact match.
            }
        }

        if absolute_path {
            // There is no point to search further if the path is absolute
            break;
        }

        offset += 1;
        file = FindFileInXkbPath(
            ctx,
            "(unknown)",
            &stmt_file,
            file_type,
            &mut path,
            &mut offset,
            true,
        );
    }

    if xkb_file.is_none() {
        // No exact match: use weak match, if any
        xkb_file = candidate;
    }

    if xkb_file.is_none() {
        if let Some(map) = &stmt.map {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_INCLUDED_FILE,
                "Couldn't process include statement for '{}({})'\n",
                stmt.file,
                map
            );
        } else {
            log_err!(
                ctx,
                XKB_ERROR_INVALID_INCLUDED_FILE,
                "Couldn't process include statement for '{}'\n",
                stmt.file
            );
        }
    }

    xkb_file
}
