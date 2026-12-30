// HyperWM: replaces the `config.h`
// that libxkbcommon 1.13.2 (MIT) generates from meson.build and meson_options.txt.
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: meson reads the xkeyboard-config paths from pkg-config at build time; here each value
// PORT: can be overridden with an environment variable of the same name at `cargo build` time,
// PORT: and otherwise falls back to meson's generic defaults for a /usr prefix.

//! Build-time defaults (`DFLT_XKB_*`, `DEFAULT_XKB_*`, `XLOCALEDIR`).

/// Legacy X11 XKB root (`DFLT_XKB_LEGACY_ROOT`).
pub const DFLT_XKB_LEGACY_ROOT: &str = match option_env!("DFLT_XKB_LEGACY_ROOT") {
    Some(v) => v,
    None => "/usr/share/X11/xkb",
};

/// Canonical XKB root (`DFLT_XKB_CONFIG_ROOT`). Without xkeyboard-config's pkg-config
/// file meson falls back to the legacy root, which every xkeyboard-config release provides.
pub const DFLT_XKB_CONFIG_ROOT: &str = match option_env!("DFLT_XKB_CONFIG_ROOT") {
    Some(v) => v,
    None => DFLT_XKB_LEGACY_ROOT,
};

/// Extra include path (`DFLT_XKB_CONFIG_EXTRA_PATH`, `<sysconfdir>/xkb`).
pub const DFLT_XKB_CONFIG_EXTRA_PATH: &str = match option_env!("DFLT_XKB_CONFIG_EXTRA_PATH") {
    Some(v) => v,
    None => "/etc/xkb",
};

/// Unversioned extensions directory (`DFLT_XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH`).
/// Meson leaves it undefined when xkeyboard-config is unknown at build time.
pub const DFLT_XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH: Option<&str> =
    option_env!("DFLT_XKB_CONFIG_UNVERSIONED_EXTENSIONS_PATH");

/// Versioned extensions directory (`DFLT_XKB_CONFIG_VERSIONED_EXTENSIONS_PATH`).
pub const DFLT_XKB_CONFIG_VERSIONED_EXTENSIONS_PATH: Option<&str> =
    option_env!("DFLT_XKB_CONFIG_VERSIONED_EXTENSIONS_PATH");

/// Default rules (`DEFAULT_XKB_RULES`, meson option `default-rules`).
pub const DEFAULT_XKB_RULES: &str = match option_env!("DEFAULT_XKB_RULES") {
    Some(v) => v,
    None => "evdev",
};

/// Default model (`DEFAULT_XKB_MODEL`).
pub const DEFAULT_XKB_MODEL: &str = match option_env!("DEFAULT_XKB_MODEL") {
    Some(v) => v,
    None => "pc105",
};

/// Default layout (`DEFAULT_XKB_LAYOUT`).
pub const DEFAULT_XKB_LAYOUT: &str = match option_env!("DEFAULT_XKB_LAYOUT") {
    Some(v) => v,
    None => "us",
};

/// Default variant (`DEFAULT_XKB_VARIANT`; `NULL` when the meson option is empty).
pub const DEFAULT_XKB_VARIANT: Option<&str> = option_env!("DEFAULT_XKB_VARIANT");

/// Default options (`DEFAULT_XKB_OPTIONS`; `NULL` when the meson option is empty).
pub const DEFAULT_XKB_OPTIONS: Option<&str> = option_env!("DEFAULT_XKB_OPTIONS");

/// X locale root for Compose files (`XLOCALEDIR`).
pub const XLOCALEDIR: &str = match option_env!("XLOCALEDIR") {
    Some(v) => v,
    None => "/usr/share/X11/locale",
};
