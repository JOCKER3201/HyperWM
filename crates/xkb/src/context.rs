// Ported from libxkbcommon 1.13.2 (MIT):
//   src/context.h
//   src/context.c
//   src/context-priv.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `struct xkb_context` is shared through `Rc<Context>`; mutable members use `Cell`/`RefCell`.
// PORT: the log function receives `fmt::Arguments` instead of a printf format and va_list;
// PORT: the log macros take Rust format strings (upstream `%s`/`%d` become `{}`).
// PORT: `void *user_data` becomes `Option<Rc<dyn Any>>`.
// PORT: the text buffer (`xkb_context_get_buffer`) is gone: the *Text() helpers return `String`.
// PORT: `names_dflt` and `x11_atom_cache` are not ported (unused / xkbcommon-x11 only).
// PORT: secure_getenv is emulated: with secure getenv enabled the environment is ignored when
// PORT: the real and effective user or group IDs differ (the AT_SECURE condition of setuid/setgid).
// PORT: include paths are `String`s; directory entry names are decoded lossily.

//! Library context: include paths, logging and the atom table.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::atom::{Atom, AtomTable};
use crate::config::{
    DEFAULT_XKB_LAYOUT, DEFAULT_XKB_MODEL, DEFAULT_XKB_OPTIONS, DEFAULT_XKB_RULES,
    DEFAULT_XKB_VARIANT, DFLT_XKB_CONFIG_EXTRA_PATH, DFLT_XKB_CONFIG_ROOT,
    DFLT_XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH, DFLT_XKB_CONFIG_VERSIONED_EXTENSIONS_PATH,
    DFLT_XKB_LEGACY_ROOT,
};
use crate::messages_codes::{
    LogVerbosity, MessageCode, XKB_ERROR_NO_VALID_DEFAULT_INCLUDE_PATH, XKB_LOG_MESSAGE_NO_ID,
    XKB_LOG_VERBOSITY_DEFAULT, XKB_LOG_VERBOSITY_MINIMAL,
};
use crate::rmlvo::{RMLVO_LAYOUT, RMLVO_MODEL, RMLVO_OPTIONS, RMLVO_RULES, RMLVO_VARIANT, Rmlvo};
use crate::utils::{R_OK, X_OK, check_eaccess, is_space, isempty, istreq_prefix};
use crate::xkbcommon::xkbcommon::{
    ContextFlags, LogLevel, RuleNames, XKB_CONTEXT_NO_DEFAULT_INCLUDES,
    XKB_CONTEXT_NO_ENVIRONMENT_NAMES, XKB_CONTEXT_NO_SECURE_GETENV, XKB_LOG_LEVEL_CRITICAL,
    XKB_LOG_LEVEL_DEBUG, XKB_LOG_LEVEL_ERROR, XKB_LOG_LEVEL_INFO, XKB_LOG_LEVEL_WARNING,
};

/// `xkb_log_with_code(ctx, level, verbosity, msg_id, fmt, ...)` with a Rust format string.
#[macro_export]
macro_rules! xkb_log_with_code {
    ($ctx:expr, $level:expr, $verbosity:expr, $id:expr, $($arg:tt)+) => {
        $crate::context::xkb_log_with_code(&$ctx, $level, $verbosity, $id, format_args!($($arg)+))
    };
}

/// `log_dbg(ctx, id, fmt, ...)`.
#[macro_export]
macro_rules! log_dbg {
    ($ctx:expr, $id:expr, $($arg:tt)+) => {
        $crate::xkb_log_with_code!($ctx, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_DEBUG,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `log_info(ctx, id, fmt, ...)`.
#[macro_export]
macro_rules! log_info {
    ($ctx:expr, $id:expr, $($arg:tt)+) => {
        $crate::xkb_log_with_code!($ctx, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_INFO,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `log_warn(ctx, id, fmt, ...)`.
#[macro_export]
macro_rules! log_warn {
    ($ctx:expr, $id:expr, $($arg:tt)+) => {
        $crate::xkb_log_with_code!($ctx, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_WARNING,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `log_vrb(ctx, verbosity, id, fmt, ...)`.
#[macro_export]
macro_rules! log_vrb {
    ($ctx:expr, $vrb:expr, $id:expr, $($arg:tt)+) => {
        $crate::xkb_log_with_code!($ctx, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_WARNING,
            $vrb, $id, $($arg)+)
    };
}

/// `log_err(ctx, id, fmt, ...)`.
#[macro_export]
macro_rules! log_err {
    ($ctx:expr, $id:expr, $($arg:tt)+) => {
        $crate::xkb_log_with_code!($ctx, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_ERROR,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `log_wsgo(ctx, id, fmt, ...)`.
#[macro_export]
macro_rules! log_wsgo {
    ($ctx:expr, $id:expr, $($arg:tt)+) => {
        $crate::xkb_log_with_code!($ctx, $crate::xkbcommon::xkbcommon::XKB_LOG_LEVEL_CRITICAL,
            $crate::messages_codes::XKB_LOG_VERBOSITY_MINIMAL, $id, $($arg)+)
    };
}

/// `log_err_func(ctx, id, fmt, ...)` / `log_err_func1`: prefixed by the function name, which
/// Rust has no `__func__` for, so it is passed explicitly: `log_err_func!(ctx, id, "fname", ...)`.
#[macro_export]
macro_rules! log_err_func {
    ($ctx:expr, $id:expr, $func:expr, $fmt:literal $($arg:tt)*) => {
        $crate::log_err!($ctx, $id, concat!("{}: ", $fmt), $func $($arg)*)
    };
}

/// A logging callback (`log_fn`).
pub type LogFn = Rc<dyn Fn(&Context, LogLevel, fmt::Arguments<'_>)>;

/// Opaque top level library context object (`struct xkb_context`).
pub struct Context {
    log_fn: RefCell<LogFn>,
    log_level: Cell<LogLevel>,
    log_verbosity: Cell<LogVerbosity>,
    user_data: RefCell<Option<Rc<dyn Any>>>,

    includes: RefCell<Vec<String>>,
    failed_includes: RefCell<Vec<String>>,

    atom_table: RefCell<AtomTable>,

    use_environment_names: bool,
    use_secure_getenv: bool,
    pending_default_includes: Cell<bool>,
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("log_level", &self.log_level.get())
            .field("log_verbosity", &self.log_verbosity.get())
            .field("includes", &self.includes.borrow())
            .field("failed_includes", &self.failed_includes.borrow())
            .finish_non_exhaustive()
    }
}

// --- context-priv.c ---------------------------------------------------------

/// Whether the process runs with elevated privileges (the AT_SECURE condition).
fn is_secure_execution() -> bool {
    use rustix::process::{getegid, geteuid, getgid, getuid};
    getuid() != geteuid() || getgid() != getegid()
}

/// `xkb_context_getenv`.
pub fn xkb_context_getenv(ctx: &Context, name: &str) -> Option<String> {
    if ctx.use_secure_getenv && is_secure_execution() {
        return None;
    }
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// `xkb_context_init_includes`.
pub fn xkb_context_init_includes(ctx: &Context) -> bool {
    if ctx.pending_default_includes.get() {
        if ctx.failed_includes.borrow().is_empty() {
            if xkb_context_include_path_append_default(ctx) == 0 {
                log_err!(
                    ctx,
                    XKB_ERROR_NO_VALID_DEFAULT_INCLUDE_PATH,
                    "Failed to add any default include path (system path: {})\n",
                    xkb_context_include_path_get_system_path(ctx)
                );
                return false;
            }
            ctx.pending_default_includes.set(false);
        } else {
            // If there are failed includes then we already tried to load
            // default include paths, so avoid further attempts.
            return false;
        }
    }
    true
}

/// `xkb_context_num_failed_include_paths`.
pub fn xkb_context_num_failed_include_paths(ctx: &Context) -> usize {
    if xkb_context_init_includes(ctx) {
        ctx.failed_includes.borrow().len()
    } else {
        0
    }
}

/// `xkb_context_failed_include_path_get`.
pub fn xkb_context_failed_include_path_get(ctx: &Context, idx: usize) -> Option<String> {
    if idx >= xkb_context_num_failed_include_paths(ctx) {
        return None;
    }
    Some(ctx.failed_includes.borrow()[idx].clone())
}

/// `xkb_atom_table_size`.
pub fn xkb_atom_table_size(ctx: &Context) -> usize {
    ctx.atom_table.borrow().size()
}

/// Returns `XKB_ATOM_NONE` if `string` was not previously interned,
/// otherwise returns the atom (`xkb_atom_lookup`).
pub fn xkb_atom_lookup(ctx: &Context, string: &str) -> Atom {
    ctx.atom_table.borrow_mut().intern(string, false)
}

/// `xkb_atom_intern` (also `xkb_atom_intern_literal` and `xkb_atom_steal`).
pub fn xkb_atom_intern(ctx: &Context, string: &str) -> Atom {
    ctx.atom_table.borrow_mut().intern(string, true)
}

/// `xkb_atom_text`: `None` for `XKB_ATOM_NONE`.
pub fn xkb_atom_text(ctx: &Context, atom: Atom) -> Option<Rc<str>> {
    ctx.atom_table.borrow().text(atom)
}

/// `xkb_log`: the formatted message is passed to the log function if `level` and
/// `verbosity` are enabled.
pub fn xkb_log(ctx: &Context, level: LogLevel, verbosity: i32, args: fmt::Arguments<'_>) {
    if ctx.log_level.get() < level || ctx.log_verbosity.get() < verbosity {
        return;
    }
    let log_fn = ctx.log_fn.borrow().clone();
    log_fn(ctx, level, args);
}

/// `xkb_log_with_code`: like `xkb_log`, with the `[XKB-%03d] ` prefix for registered codes.
pub fn xkb_log_with_code(
    ctx: &Context,
    level: LogLevel,
    verbosity: i32,
    msg_id: MessageCode,
    args: fmt::Arguments<'_>,
) {
    if msg_id == XKB_LOG_MESSAGE_NO_ID {
        xkb_log(ctx, level, verbosity, args);
    } else {
        xkb_log(
            ctx,
            level,
            verbosity,
            format_args!("[XKB-{msg_id:03}] {args}"),
        );
    }
}

fn xkb_context_get_default_rules(ctx: &Context) -> String {
    let env = if ctx.use_environment_names {
        xkb_context_getenv(ctx, "XKB_DEFAULT_RULES")
    } else {
        None
    };
    env.unwrap_or_else(|| DEFAULT_XKB_RULES.to_owned())
}

fn xkb_context_get_default_model(ctx: &Context) -> String {
    let env = if ctx.use_environment_names {
        xkb_context_getenv(ctx, "XKB_DEFAULT_MODEL")
    } else {
        None
    };
    env.unwrap_or_else(|| DEFAULT_XKB_MODEL.to_owned())
}

fn xkb_context_get_default_layout(ctx: &Context) -> String {
    let env = if ctx.use_environment_names {
        xkb_context_getenv(ctx, "XKB_DEFAULT_LAYOUT")
    } else {
        None
    };
    env.unwrap_or_else(|| DEFAULT_XKB_LAYOUT.to_owned())
}

fn xkb_context_get_default_variant(ctx: &Context) -> Option<String> {
    let mut env = None;
    let layout = xkb_context_getenv(ctx, "XKB_DEFAULT_LAYOUT");

    // We don't want to inherit the variant if they haven't also set a
    // layout, since they're so closely paired.
    if layout.is_some() && ctx.use_environment_names {
        env = xkb_context_getenv(ctx, "XKB_DEFAULT_VARIANT");
    }

    env.or_else(|| DEFAULT_XKB_VARIANT.map(str::to_owned))
}

fn xkb_context_get_default_options(ctx: &Context) -> Option<String> {
    let env = if ctx.use_environment_names {
        xkb_context_getenv(ctx, "XKB_DEFAULT_OPTIONS")
    } else {
        None
    };
    env.or_else(|| DEFAULT_XKB_OPTIONS.map(str::to_owned))
}

/// `xkb_context_sanitize_rule_names`: fill the unset names with the defaults; returns the
/// mask of modified components.
pub fn xkb_context_sanitize_rule_names(ctx: &Context, rmlvo: &mut RuleNames) -> Rmlvo {
    let mut modified: Rmlvo = 0;

    if isempty(rmlvo.rules.as_deref()) {
        rmlvo.rules = Some(xkb_context_get_default_rules(ctx));
        modified |= RMLVO_RULES;
    }
    if isempty(rmlvo.model.as_deref()) {
        rmlvo.model = Some(xkb_context_get_default_model(ctx));
        modified |= RMLVO_MODEL;
    }
    // Layout and variant are tied together, so don't try to use one from
    // the caller and one from the environment.
    if isempty(rmlvo.layout.as_deref()) {
        rmlvo.layout = Some(xkb_context_get_default_layout(ctx));
        modified |= RMLVO_LAYOUT;
        let variant = xkb_context_get_default_variant(ctx);
        if !isempty(rmlvo.variant.as_deref()) {
            log_warn!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Layout not provided, but variant set to \"{}\": ignoring variant and using \
                 defaults for both: layout=\"{}\", variant=\"{}\".\n",
                rmlvo.variant.as_deref().unwrap_or_default(),
                rmlvo.layout.as_deref().unwrap_or_default(),
                variant.as_deref().unwrap_or("")
            );
        }
        rmlvo.variant = variant;
        modified |= RMLVO_VARIANT;
    }
    // Options can be empty, so respect that if passed in.
    if rmlvo.options.is_none() {
        rmlvo.options = xkb_context_get_default_options(ctx);
        modified |= RMLVO_OPTIONS;
    }

    modified
}

// --- context.c --------------------------------------------------------------

/// `strerror(err)` without the " (os error N)" suffix of `io::Error`.
fn strerror(err: i32) -> String {
    let s = std::io::Error::from_raw_os_error(err).to_string();
    match s.rfind(" (os error ") {
        Some(pos) => s[..pos].to_owned(),
        None => s,
    }
}

const ENOTDIR: i32 = rustix::io::Errno::NOTDIR.raw_os_error();
const EACCES: i32 = rustix::io::Errno::ACCESS.raw_os_error();

/// `stat(path)` + `S_ISDIR` + `check_eaccess(path, R_OK | X_OK)`; returns the errno on failure.
fn check_include_dir(path: &str) -> Result<(), i32> {
    let meta = std::fs::metadata(path).map_err(|e| e.raw_os_error().unwrap_or(EACCES))?;
    if !meta.is_dir() {
        return Err(ENOTDIR);
    }
    if !check_eaccess(path, R_OK | X_OK) {
        return Err(EACCES);
    }
    Ok(())
}

/// Append one directory to the context's include path.
fn context_include_path_append(ctx: &Context, path: &str) -> i32 {
    match check_include_dir(path) {
        Ok(()) => {
            ctx.includes.borrow_mut().push(path.to_owned());
            // Use "info" log level to facilitate bug reporting.
            log_info!(ctx, XKB_LOG_MESSAGE_NO_ID, "Include path added: {}\n", path);
            1
        }
        Err(err) => {
            ctx.failed_includes.borrow_mut().push(path.to_owned());
            // This error is not fatal because some valid paths may still be defined.
            // Use "info" log level to facilitate bug reporting.
            log_info!(
                ctx,
                XKB_LOG_MESSAGE_NO_ID,
                "Include path failed: \"{}\" ({})\n",
                path,
                strerror(err)
            );
            0
        }
    }
}

/// Append one directory to the context's include path.
pub fn xkb_context_include_path_append(ctx: &Context, path: &str) -> i32 {
    if xkb_context_init_includes(ctx) {
        context_include_path_append(ctx, path)
    } else {
        0
    }
}

/// `xkb_context_include_path_get_extra_path`.
pub fn xkb_context_include_path_get_extra_path(ctx: &Context) -> String {
    // Only use default if path is undefined, but accept empty string, which may
    // be unintentional and should be reported.
    xkb_context_getenv(ctx, "XKB_CONFIG_EXTRA_PATH")
        .unwrap_or_else(|| DFLT_XKB_CONFIG_EXTRA_PATH.to_owned())
}

/// `xkb_context_include_path_get_unversioned_extensions_path`.
pub fn xkb_context_include_path_get_unversioned_extensions_path(ctx: &Context) -> Option<String> {
    xkb_context_getenv(ctx, "XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH")
        .or_else(|| DFLT_XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH.map(str::to_owned))
}

/// `xkb_context_include_path_get_versioned_extensions_path`.
pub fn xkb_context_include_path_get_versioned_extensions_path(ctx: &Context) -> Option<String> {
    xkb_context_getenv(ctx, "XKB_CONFIG_VERSIONED_EXTENSIONS_PATH")
        .or_else(|| DFLT_XKB_CONFIG_VERSIONED_EXTENSIONS_PATH.map(str::to_owned))
}

fn add_direct_subdirectories(
    ctx: &Context,
    path: &str,
    extensions: &mut Vec<String>,
    versioned_count: usize,
    mut versioned_path_length: usize,
) -> i32 {
    let mut ret = 0;

    // Check extensions parent directory
    let dir =
        match check_include_dir(path).and_then(|()| std::fs::read_dir(path).map_err(|_| EACCES)) {
            Ok(dir) => dir,
            Err(err) => {
                log_dbg!(
                    ctx,
                    XKB_LOG_MESSAGE_NO_ID,
                    "Include extensions path failed: {} ({})\n",
                    path,
                    strerror(err)
                );
                return ret;
            }
        };

    versioned_path_length += 1; // Additional final '/'
    'entries: for entry in dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Skip special entries
        if name == "." || name == ".." {
            continue;
        }

        let path_buf = format!("{path}/{name}");
        if !std::fs::metadata(&path_buf).is_ok_and(|m| m.is_dir()) {
            continue;
        }

        // Skip if the corresponding versioned directory is already included
        for prev in &extensions[..versioned_count] {
            let prev_name = prev.get(versioned_path_length..).unwrap_or("");
            if name == prev_name {
                continue 'entries;
            }
        }

        extensions.push(path_buf);
    }

    if extensions.len() > versioned_count {
        // Sort the entries, so that they are appended in lexicographic order
        extensions[versioned_count..].sort();
        for ext_path in &extensions[versioned_count..] {
            ret |= context_include_path_append(ctx, ext_path);
        }
    }

    ret
}

/// `xkb_context_include_path_get_system_path`.
pub fn xkb_context_include_path_get_system_path(ctx: &Context) -> String {
    // Only use default if path is undefined, but accept empty string, which may
    // be unintentional and should be reported.
    xkb_context_getenv(ctx, "XKB_CONFIG_ROOT").unwrap_or_else(|| DFLT_XKB_CONFIG_ROOT.to_owned())
}

/// Append the default include directories to the context.
pub fn xkb_context_include_path_append_default(ctx: &Context) -> i32 {
    // We do not call `xkb_context_init_includes()` here, because either
    // we already initialized the includes paths or we are doing it now.
    let mut ret = 0;

    let home = xkb_context_getenv(ctx, "HOME");
    let xdg = xkb_context_getenv(ctx, "XDG_CONFIG_HOME");

    // Accept empty string, which may be unintentional and should be reported
    if let Some(xdg) = &xdg {
        ret |= context_include_path_append(ctx, &format!("{xdg}/xkb"));
    } else if let Some(home) = &home {
        // XDG_CONFIG_HOME fallback is $HOME/.config/
        ret |= context_include_path_append(ctx, &format!("{home}/.config/xkb"));
    }

    if let Some(home) = &home {
        ret |= context_include_path_append(ctx, &format!("{home}/.xkb"));
    }

    let extra = xkb_context_include_path_get_extra_path(ctx);
    ret |= context_include_path_append(ctx, &extra);

    let mut extensions: Vec<String> = Vec::new();

    // Versioned extensions directory
    let mut versioned_path_length = 0;
    if let Some(extensions_path) = xkb_context_include_path_get_versioned_extensions_path(ctx) {
        // Add direct subdirectories
        ret |= add_direct_subdirectories(ctx, &extensions_path, &mut extensions, 0, 0);
        versioned_path_length = extensions_path.len();
    }

    // Unversioned extensions directory
    if let Some(extensions_path) = xkb_context_include_path_get_unversioned_extensions_path(ctx) {
        // Add direct subdirectories, except those already added from the
        // *versioned* extensions path hereinabove.
        let count = extensions.len();
        ret |= add_direct_subdirectories(
            ctx,
            &extensions_path,
            &mut extensions,
            count,
            versioned_path_length,
        );
    }

    // Canonical XKB root
    let root = xkb_context_include_path_get_system_path(ctx);
    let has_root = context_include_path_append(ctx, &root);
    ret |= has_root;

    // Fallback for misconfigured setups.
    // Some setups use the assumption that the canonical XKB root is always the
    // legacy X11 one, but this is no longer true since xkeyboard-config 2.45,
    // where the X11 path is now a mere symlink to a dedicated xkeyboard-config
    // data directory.
    // This fallback can still be skipped if deliberately using an empty string
    // for the canonical XKB root hereinabove.
    if has_root == 0 && !root.is_empty() {
        log_warn!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Root include path failed; fallback to \"{}\". The setup is probably misconfigured. \
             Please ensure that \"{}\" is available in the environment.\n",
            DFLT_XKB_LEGACY_ROOT,
            root
        );
        ret |= context_include_path_append(ctx, DFLT_XKB_LEGACY_ROOT);
    }

    ret
}

/// Remove all entries in the context's include path.
pub fn xkb_context_include_path_clear(ctx: &Context) {
    let includes = std::mem::take(&mut *ctx.includes.borrow_mut());
    drop(includes);
    let failed = std::mem::take(&mut *ctx.failed_includes.borrow_mut());
    drop(failed);
    // It does not make sense to keep the pending defaults
    ctx.pending_default_includes.set(false);
}

/// `xkb_context_include_path_clear()` + `xkb_context_include_path_append_default()`.
pub fn xkb_context_include_path_reset_defaults(ctx: &Context) -> i32 {
    xkb_context_include_path_clear(ctx);
    xkb_context_include_path_append_default(ctx)
}

/// Returns the number of entries in the context's include path.
pub fn xkb_context_num_include_paths(ctx: &Context) -> u32 {
    if xkb_context_init_includes(ctx) {
        ctx.includes.borrow().len() as u32
    } else {
        0
    }
}

/// Returns the given entry in the context's include path, or `None` if an
/// invalid index is passed.
pub fn xkb_context_include_path_get(ctx: &Context, idx: u32) -> Option<String> {
    if idx >= xkb_context_num_include_paths(ctx) {
        return None;
    }
    Some(ctx.includes.borrow()[idx as usize].clone())
}

/// A snapshot of the include paths, for iteration (`darray_foreach(path, ctx->includes)`).
/// Initializes the delayed default include paths first, like `xkb_context_num_include_paths`.
pub fn xkb_context_include_paths(ctx: &Context) -> Vec<String> {
    if !xkb_context_init_includes(ctx) {
        return Vec::new();
    }
    ctx.includes.borrow().clone()
}

fn log_level_to_prefix(level: LogLevel) -> Option<&'static str> {
    match level {
        XKB_LOG_LEVEL_DEBUG => Some("xkbcommon: DEBUG: "),
        XKB_LOG_LEVEL_INFO => Some("xkbcommon: INFO: "),
        XKB_LOG_LEVEL_WARNING => Some("xkbcommon: WARNING: "),
        XKB_LOG_LEVEL_ERROR => Some("xkbcommon: ERROR: "),
        XKB_LOG_LEVEL_CRITICAL => Some("xkbcommon: CRITICAL: "),
        _ => None,
    }
}

fn default_log_fn(_ctx: &Context, level: LogLevel, args: fmt::Arguments<'_>) {
    use std::io::Write;
    let mut stderr = std::io::stderr().lock();
    if let Some(prefix) = log_level_to_prefix(level) {
        let _ = write!(stderr, "{prefix}");
    }
    let _ = stderr.write_fmt(args);
}

/// `strtol(s, &endptr, 10)`: returns the value, the index of `endptr` and whether errno was
/// left at 0 (no overflow).
fn strtol(s: &str) -> (i64, usize, bool) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && is_space(b[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let digits_start = i;
    let mut value: i128 = 0;
    let mut overflow = false;
    while i < b.len() && b[i].is_ascii_digit() {
        value = value * 10 + i128::from(b[i] - b'0');
        if value > i128::from(i64::MAX) + 1 {
            overflow = true;
            value = i128::from(i64::MAX) + 1;
        }
        i += 1;
    }
    if i == digits_start {
        // No conversion: endptr is the start of the string.
        return (0, 0, true);
    }
    let signed = if neg { -value } else { value };
    if signed > i128::from(i64::MAX) || signed < i128::from(i64::MIN) || overflow {
        let clamped = if neg { i64::MIN } else { i64::MAX };
        return (clamped, i, false);
    }
    (signed as i64, i, true)
}

fn log_level(level: &str) -> LogLevel {
    let (lvl, end, ok) = strtol(level);
    let endptr = level.as_bytes().get(end).copied().unwrap_or(0);
    if ok && (endptr == 0 || is_space(endptr)) {
        return lvl as LogLevel;
    }
    if istreq_prefix("crit", level) {
        return XKB_LOG_LEVEL_CRITICAL;
    }
    if istreq_prefix("err", level) {
        return XKB_LOG_LEVEL_ERROR;
    }
    if istreq_prefix("warn", level) {
        return XKB_LOG_LEVEL_WARNING;
    }
    if istreq_prefix("info", level) {
        return XKB_LOG_LEVEL_INFO;
    }
    if istreq_prefix("debug", level) || istreq_prefix("dbg", level) {
        return XKB_LOG_LEVEL_DEBUG;
    }

    XKB_LOG_LEVEL_ERROR
}

fn log_verbosity(verbosity: &str) -> i32 {
    let (v, _, ok) = strtol(verbosity);
    if ok {
        // Truncate
        return v as i32;
    }
    XKB_LOG_VERBOSITY_DEFAULT
}

/// Create a new context.
pub fn xkb_context_new(flags: ContextFlags) -> Option<Rc<Context>> {
    let ctx = Context {
        log_fn: RefCell::new(Rc::new(default_log_fn)),
        log_level: Cell::new(XKB_LOG_LEVEL_ERROR),
        log_verbosity: Cell::new(XKB_LOG_VERBOSITY_DEFAULT),
        user_data: RefCell::new(None),
        includes: RefCell::new(Vec::new()),
        failed_includes: RefCell::new(Vec::new()),
        atom_table: RefCell::new(AtomTable::new()),
        use_environment_names: flags & XKB_CONTEXT_NO_ENVIRONMENT_NAMES == 0,
        use_secure_getenv: flags & XKB_CONTEXT_NO_SECURE_GETENV == 0,
        // Default includes paths are delayed and added only if necessary.
        //
        // It is more efficient for most clients, which only get the keymap from the
        // server: it avoids unnecessary allocations and file system queries.
        //
        // It also avoid the corner case where a containerized app lacks access to
        // the XKB directories.
        //
        // There might be an issue in case the environment variables relevant to the
        // include paths change between the context initialization and the call to
        // `xkb_context_include_path_append_default()`. However this seems very
        // unlikely and would have already triggered issues when the `%`-expansion
        // is used.
        pending_default_includes: Cell::new(flags & XKB_CONTEXT_NO_DEFAULT_INCLUDES == 0),
    };

    // Environment overwrites defaults.
    if let Some(env) = xkb_context_getenv(&ctx, "XKB_LOG_LEVEL") {
        xkb_context_set_log_level(&ctx, log_level(&env));
    }

    if let Some(env) = xkb_context_getenv(&ctx, "XKB_LOG_VERBOSITY") {
        xkb_context_set_log_verbosity(&ctx, log_verbosity(&env));
    }

    Some(Rc::new(ctx))
}

/// `xkb_context_set_log_fn`: `None` restores the default (stderr) logger.
pub fn xkb_context_set_log_fn(ctx: &Context, log_fn: Option<LogFn>) {
    *ctx.log_fn.borrow_mut() = log_fn.unwrap_or_else(|| Rc::new(default_log_fn));
}

pub fn xkb_context_get_log_level(ctx: &Context) -> LogLevel {
    ctx.log_level.get()
}

pub fn xkb_context_set_log_level(ctx: &Context, level: LogLevel) {
    ctx.log_level.set(level);
}

pub fn xkb_context_get_log_verbosity(ctx: &Context) -> i32 {
    ctx.log_verbosity.get()
}

pub fn xkb_context_set_log_verbosity(ctx: &Context, verbosity: i32) {
    ctx.log_verbosity.set(verbosity);
}

pub fn xkb_context_get_user_data(ctx: Option<&Context>) -> Option<Rc<dyn Any>> {
    ctx.and_then(|ctx| ctx.user_data.borrow().clone())
}

pub fn xkb_context_set_user_data(ctx: &Context, user_data: Option<Rc<dyn Any>>) {
    let old = ctx.user_data.replace(user_data);
    drop(old);
}

// Keep the constant referenced for parity with upstream's verbosity macros.
const _: LogVerbosity = XKB_LOG_VERBOSITY_MINIMAL;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_log_level_parsing() {
        assert_eq!(log_level("10"), 10);
        assert_eq!(log_level("  50"), 50);
        assert_eq!(log_level("42 "), 42);
        assert_eq!(log_level(""), 0);
        assert_eq!(log_level("crit"), XKB_LOG_LEVEL_CRITICAL);
        assert_eq!(log_level("CRITICAL"), XKB_LOG_LEVEL_CRITICAL);
        assert_eq!(log_level("error"), XKB_LOG_LEVEL_ERROR);
        assert_eq!(log_level("warning"), XKB_LOG_LEVEL_WARNING);
        assert_eq!(log_level("info"), XKB_LOG_LEVEL_INFO);
        assert_eq!(log_level("debug"), XKB_LOG_LEVEL_DEBUG);
        assert_eq!(log_level("dbg"), XKB_LOG_LEVEL_DEBUG);
        assert_eq!(log_level("12x"), XKB_LOG_LEVEL_ERROR);
        assert_eq!(log_level("garbage"), XKB_LOG_LEVEL_ERROR);
        assert_eq!(log_verbosity("7"), 7);
        assert_eq!(log_verbosity("x"), 0);
        assert_eq!(log_verbosity("-1"), -1);
    }

    #[test]
    fn context_strerror_has_no_suffix() {
        let s = strerror(ENOTDIR);
        assert!(!s.contains("os error"), "{s}");
        assert!(!s.is_empty());
    }
}
