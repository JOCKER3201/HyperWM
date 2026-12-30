// Ported from libxkbcommon 1.13.2 (MIT):
//   test/context.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: upstream mutates the process environment, so every case runs sequentially inside one
// PORT: #[test] (this file's only test, hence no other thread reads the environment).
// PORT: temporary directories live under CARGO_TARGET_TMPDIR; `test_get_context` is replaced
// PORT: by a context with one include path under it.
// PORT: test_config_root_include_path_fallback only checks the legacy root when it exists.

use std::path::PathBuf;

use hyperwm_xkb::atom::XKB_ATOM_NONE;
use hyperwm_xkb::config::DFLT_XKB_LEGACY_ROOT;
use hyperwm_xkb::context::*;
use hyperwm_xkb::*;

const ENV_VARS: &[&str] = &[
    "XKB_CONFIG_ROOT",
    "XKB_CONFIG_EXTRA_PATH",
    "XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH",
    "XKB_CONFIG_VERSIONED_EXTENSIONS_PATH",
    "XDG_CONFIG_HOME",
    "HOME",
    "XKB_LOG_LEVEL",
    "XKB_LOG_VERBOSITY",
];

fn setenv(key: &str, value: &str) {
    // SAFETY: this file has a single test, so no other thread reads the environment.
    unsafe { std::env::set_var(key, value) };
}

fn unsetenv(key: &str) {
    // SAFETY: see `setenv`.
    unsafe { std::env::remove_var(key) };
}

fn maketmpdir(name: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("xkb-context-test")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_str().unwrap().to_owned()
}

fn makedir(parent: &str, name: &str) -> String {
    let path = format!("{parent}/{name}");
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// Neutral environment: nothing points at real directories.
fn clean_env() {
    for v in ENV_VARS {
        unsetenv(v);
    }
    setenv("XKB_CONFIG_ROOT", "");
    setenv("XKB_CONFIG_EXTRA_PATH", "");
    setenv("XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH", "");
    setenv("XKB_CONFIG_VERSIONED_EXTENSIONS_PATH", "");
}

fn quiet(ctx: &Context) {
    xkb_context_set_log_level(ctx, XKB_LOG_LEVEL_CRITICAL);
}

fn test_main() {
    clean_env();
    let tmp = maketmpdir("main");
    let context = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
    quiet(&context);
    assert_eq!(xkb_context_include_path_append(&context, &tmp), 1);

    assert_eq!(xkb_context_num_include_paths(&context), 1);
    assert_eq!(xkb_context_include_path_append(&context, "¡NONSENSE!"), 0);
    assert_eq!(xkb_context_num_include_paths(&context), 1);
    assert_eq!(xkb_context_num_failed_include_paths(&context), 1);
    assert_eq!(
        xkb_context_failed_include_path_get(&context, 0).as_deref(),
        Some("¡NONSENSE!")
    );

    let atom = xkb_atom_intern(&context, &"HELLOjunkjunkjunk"[..5]);
    assert_ne!(atom, XKB_ATOM_NONE);
    assert_eq!(xkb_atom_text(&context, atom).as_deref(), Some("HELLO"));

    let atom = xkb_atom_intern(&context, "HELLOjunkjunkjunk");
    assert_ne!(atom, XKB_ATOM_NONE);
    assert_eq!(
        xkb_atom_text(&context, atom).as_deref(),
        Some("HELLOjunkjunkjunk")
    );
}

fn test_config_root_include_path() {
    clean_env();
    let tmpdir = maketmpdir("config_root");
    setenv("XKB_CONFIG_ROOT", &tmpdir);

    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    let nincludes = xkb_context_num_include_paths(&ctx);
    assert!(nincludes >= 1);
    let context_path = xkb_context_include_path_get(&ctx, nincludes - 1).unwrap();
    assert_eq!(context_path, tmpdir);
}

fn test_config_root_include_path_fallback() {
    clean_env();
    if std::fs::metadata(DFLT_XKB_LEGACY_ROOT).is_ok_and(|m| m.is_dir()) {
        setenv("XKB_CONFIG_ROOT", "¡NONSENSE!");
        let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
        quiet(&ctx);
        let nincludes = xkb_context_num_include_paths(&ctx);
        assert!(nincludes >= 1);
        let context_path = xkb_context_include_path_get(&ctx, nincludes - 1).unwrap();
        assert_eq!(context_path, DFLT_XKB_LEGACY_ROOT);
    }

    // Empty root: no fallback
    let tmpdir = maketmpdir("config_root_fallback");
    setenv("XKB_CONFIG_EXTRA_PATH", &tmpdir);
    setenv("XKB_CONFIG_ROOT", "");
    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    let nincludes = xkb_context_num_include_paths(&ctx);
    assert!(nincludes >= 1);
    let context_path = xkb_context_include_path_get(&ctx, nincludes - 1).unwrap();
    assert_eq!(context_path, tmpdir);

    // No valid path at all
    setenv("XKB_CONFIG_EXTRA_PATH", "");
    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    assert_eq!(xkb_context_num_include_paths(&ctx), 0);
}

fn test_xkbdir_include_path() {
    clean_env();
    let tmpdir = maketmpdir("xkbdir");
    let xkb_path = makedir(&tmpdir, ".xkb");
    setenv("HOME", &tmpdir);
    setenv("XDG_CONFIG_HOME", &tmpdir);

    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    assert!(xkb_context_num_include_paths(&ctx) >= 1);
    let context_path = xkb_context_include_path_get(&ctx, 0).unwrap();
    assert_eq!(context_path, xkb_path);
}

fn test_xdg_include_path() {
    clean_env();
    let tmpdir = maketmpdir("xdg");
    let xdg_path = makedir(&tmpdir, "xkb");
    setenv("XDG_CONFIG_HOME", &tmpdir);

    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    assert!(xkb_context_num_include_paths(&ctx) >= 1);
    let context_path = xkb_context_include_path_get(&ctx, 0).unwrap();
    assert_eq!(context_path, xdg_path);
}

fn test_xdg_include_path_fallback() {
    clean_env();
    let tmpdir = maketmpdir("xdg_fallback");
    let xdg_root = makedir(&tmpdir, ".config");
    let xdg_path = makedir(&xdg_root, "xkb");
    setenv("HOME", &tmpdir);
    unsetenv("XDG_CONFIG_HOME");

    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    assert!(xkb_context_num_include_paths(&ctx) >= 1);
    let context_path = xkb_context_include_path_get(&ctx, 0).unwrap();
    assert_eq!(context_path, xdg_path);
}

fn test_include_order() {
    clean_env();
    let tmpdir = maketmpdir("include_order");
    let xdg_path = makedir(&tmpdir, "xkb");
    let xkb_home_path = makedir(&tmpdir, ".xkb");
    let xkb_root_path = makedir(&tmpdir, "xkbroot");
    setenv("HOME", &tmpdir);
    setenv("XDG_CONFIG_HOME", &tmpdir);
    setenv("XKB_CONFIG_ROOT", &xkb_root_path);

    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    assert!(xkb_context_num_include_paths(&ctx) >= 3);
    // XDG is first
    assert_eq!(xkb_context_include_path_get(&ctx, 0).unwrap(), xdg_path);
    // $HOME/.xkb is second
    assert_eq!(
        xkb_context_include_path_get(&ctx, 1).unwrap(),
        xkb_home_path
    );
    // CONFIG_ROOT is last
    assert_eq!(
        xkb_context_include_path_get(&ctx, 2).unwrap(),
        xkb_root_path
    );
}

fn test_extensions_directories() {
    clean_env();
    let tmpdir = maketmpdir("extensions");
    let versioned = makedir(&tmpdir, "versioned");
    let unversioned = makedir(&tmpdir, "unversioned");
    let v_b = makedir(&versioned, "b");
    let v_a = makedir(&versioned, "a");
    let _u_a = makedir(&unversioned, "a");
    let u_c = makedir(&unversioned, "c");
    std::fs::write(format!("{unversioned}/file"), b"").unwrap();
    let root = makedir(&tmpdir, "root");
    setenv("XKB_CONFIG_VERSIONED_EXTENSIONS_PATH", &versioned);
    setenv("XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH", &unversioned);
    setenv("XKB_CONFIG_ROOT", &root);

    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    // Versioned subdirectories sorted, then unversioned ones not already versioned, then root.
    assert_eq!(xkb_context_include_paths(&ctx), vec![v_a, v_b, u_c, root]);
}

fn test_delayed_includes() {
    clean_env();
    let xkb_root_path = maketmpdir("delayed");

    // Empty paths, so that currently a call to
    // xkb_context_include_path_append_default() would fail
    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    // Context should initialize correctly, despite no include path is
    // currently available
    assert_eq!(xkb_context_num_include_paths(&ctx), 0);
    // Setting XKB_CONFIG_ROOT correctly is too late, because we used API that
    // requires to initialize the include paths
    setenv("XKB_CONFIG_ROOT", &xkb_root_path);
    assert_eq!(xkb_context_num_include_paths(&ctx), 0);
    // We cannot add further paths, since the default paths failed
    assert_eq!(xkb_context_include_path_append(&ctx, &xkb_root_path), 0);
    drop(ctx);

    setenv("XKB_CONFIG_ROOT", "");
    let ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS).unwrap();
    quiet(&ctx);
    // Set XKB_CONFIG_ROOT correctly before using any API that requires the
    // to initialize the include paths
    setenv("XKB_CONFIG_ROOT", &xkb_root_path);
    assert_eq!(xkb_context_num_include_paths(&ctx), 1);
    assert_eq!(
        xkb_context_include_path_get(&ctx, 0).unwrap(),
        xkb_root_path
    );
    assert_eq!(xkb_context_include_path_append(&ctx, &xkb_root_path), 1);
    assert_eq!(xkb_context_num_include_paths(&ctx), 2);
}

fn test_log_level_from_environment() {
    clean_env();
    setenv("XKB_LOG_LEVEL", "debug");
    setenv("XKB_LOG_VERBOSITY", "5");
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
    assert_eq!(xkb_context_get_log_level(&ctx), XKB_LOG_LEVEL_DEBUG);
    assert_eq!(xkb_context_get_log_verbosity(&ctx), 5);
    unsetenv("XKB_LOG_LEVEL");
    unsetenv("XKB_LOG_VERBOSITY");
}

fn test_sanitize_rule_names() {
    clean_env();
    setenv("XKB_DEFAULT_LAYOUT", "de");
    setenv("XKB_DEFAULT_VARIANT", "nodeadkeys");
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).unwrap();
    quiet(&ctx);
    let mut names = RuleNames::default();
    xkb_context_sanitize_rule_names(&ctx, &mut names);
    assert_eq!(
        names.rules.as_deref(),
        Some(hyperwm_xkb::config::DEFAULT_XKB_RULES)
    );
    assert_eq!(
        names.model.as_deref(),
        Some(hyperwm_xkb::config::DEFAULT_XKB_MODEL)
    );
    assert_eq!(names.layout.as_deref(), Some("de"));
    assert_eq!(names.variant.as_deref(), Some("nodeadkeys"));

    // Without environment names the build defaults are used.
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .unwrap();
    quiet(&ctx);
    let mut names = RuleNames {
        options: Some(String::new()),
        ..Default::default()
    };
    xkb_context_sanitize_rule_names(&ctx, &mut names);
    assert_eq!(
        names.layout.as_deref(),
        Some(hyperwm_xkb::config::DEFAULT_XKB_LAYOUT)
    );
    assert_eq!(names.options.as_deref(), Some(""));
    unsetenv("XKB_DEFAULT_LAYOUT");
    unsetenv("XKB_DEFAULT_VARIANT");
}

#[test]
fn context() {
    test_main();
    test_config_root_include_path();
    test_config_root_include_path_fallback();
    test_xkbdir_include_path();
    test_xdg_include_path();
    test_xdg_include_path_fallback();
    test_include_order();
    test_extensions_directories();
    test_delayed_includes();
    test_log_level_from_environment();
    test_sanitize_rule_names();
}
