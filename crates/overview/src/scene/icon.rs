// HyperWM: how the overview names its icons and asks for app identities.
// hyper-shell drew Material Symbols Rounded glyphs by name (its widgets/icon.rs: pixel size `round(size)`, opsz
// `clamp(size, 20, 48)`, wght 400, not filled), app icons from the icon theme, and the letter tile of its
// widgets/folder_icon.rs; it looked apps up with `DesktopEntries::heuristic_lookup` (services/desktop_entries.rs). The
// compositor implements `AppLookup` with hypertk-svc-desktop's AppCatalog and hypertk-image's icon theme lookup
// (crates/compositor/src/overview/apps.rs). Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and
// NOTICE.
//
// Owner (fleet Overview): architect (written in full); unit overview-scene keeps it; docs/OVERVIEW.md section 12.

//! Icons and app identities.

use std::path::PathBuf;

/// The Material Symbols the overview and the card draw, by name.
pub mod symbols {
    /// An add-desk button; a pending desk's empty icon.
    pub const ADD: &str = "add";
    /// A desk's chip; an empty desk's icon.
    pub const DESKTOP_WINDOWS: &str = "desktop_windows";
    /// The dismiss button; a window's close button.
    pub const CLOSE: &str = "close";
    /// The card: Recents.
    pub const GRID_VIEW: &str = "grid_view";
    /// The card: Previous.
    pub const ARROW_BACK: &str = "arrow_back";
    /// The card: Next.
    pub const ARROW_FORWARD: &str = "arrow_forward";
    /// The card: anything else.
    pub const EXPAND_LESS: &str = "expand_less";
}

/// A Material Symbol's optical size for a glyph of `size`: `clamp(size, 20, 48)`.
pub fn symbol_opsz(size: f64) -> f64 {
    size.clamp(20.0, 48.0)
}

/// An app as the overview shows it: its name (the desktop entry's name if not empty, else the class, else "Window")
/// and its icon name (the entry's icon, "" for none).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppIdentity {
    pub name: String,
    pub icon: String,
}

/// App identities and icon files (implemented by the compositor; tests use fixtures).
pub trait AppLookup {
    /// The identity of a window's class, by the shell's heuristic lookup order (the entry with exactly that id, that
    /// id ignoring case, the entry whose StartupWMClass equals the class, the same ignoring case).
    fn identity(&self, class: &str) -> AppIdentity;

    /// The file of the theme icon `icon` (a name, or an absolute path) for `size` logical pixels at `scale`, if one is
    /// found; `None` draws the letter tile instead.
    fn icon_file(&self, icon: &str, size: f64, scale: f64) -> Option<PathBuf>;
}
