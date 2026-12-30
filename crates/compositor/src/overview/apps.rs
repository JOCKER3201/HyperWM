// HyperWM: the overview's app identities (docs/OVERVIEW.md section 5), as hyper-shell's
// services/desktop_entries.rs `heuristic_lookup` finds them (written from that Apache-2.0 file's rules: the entry with
// exactly the class as its id, that id ignoring case, the entry whose StartupWMClass equals the class, the same
// ignoring case; the name, else the class, else "Window"; the icon name, else ""), on hypertk-svc-desktop's
// `AppCatalog::scan` (not its `Applications` service, which needs HyperTK's event loop) and hypertk-image's icon theme
// lookup. BSD-3-Clause, as the rest of the compositor.
// Follows hyper-shell (Apache-2.0), commit fd0c645: crates/hyper-shell/src/services/desktop_entries.rs. See
// LICENSES/Apache-2.0.txt and NOTICE.
//
// The entries are Quickshell's as the shell kept them: an entry's id is the desktop file id without `.desktop`; the
// lookups search every entry that is not `Hidden` (`NoDisplay` ones too), in the catalog's order; `applications` are
// the entries of type Application that are neither `Hidden` nor `NoDisplay`. An icon is found as the shell's HyperTK
// `Icon` found an `IconSource::Theme`: an absolute path is that file, a name is looked up in the icon theme at
// `round(size × scale)` device pixels (`ceil(scale)` as the theme's scale); the theme is the shell's
// `appearance.icon_theme` (from the shell's theme push, or read from hyper-shell.lua by the standalone overview:
// overview/theme.rs), else hicolor.
//
// The catalog is scanned when the identities are made and when the caller asks (`rescan`); the shell's service
// followed the directories with inotify on its event loop.
//
// Owner (fleet Overview): unit overview-scene; docs/OVERVIEW.md section 12. The architect wrote the signatures.

//! App names and icons for the overview.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hypertk_image::{IconSearchPath, IconTheme};
use hypertk_svc_desktop::exec::ExecContext;
use hypertk_svc_desktop::{AppCatalog, DesktopEntry, EntryKind, Locale};
use hyperwm_overview::scene::icon::{AppIdentity, AppLookup};

/// The theme every lookup ends with, and the theme without the shell's.
pub const FALLBACK_ICON_THEME: &str = "hicolor";

/// A desktop entry as Quickshell names it: its id is the desktop file id without `.desktop`.
#[derive(Clone, Debug)]
pub struct AppEntry {
    id: String,
    entry: Arc<DesktopEntry>,
}

impl AppEntry {
    /// The entry of a parsed desktop file.
    pub fn new(entry: Arc<DesktopEntry>) -> AppEntry {
        let id = entry
            .id
            .strip_suffix(".desktop")
            .unwrap_or(&entry.id)
            .to_owned();
        AppEntry { id, entry }
    }

    /// The entry of a desktop file's text, by its file id (with `.desktop`) in `dir`; `None` when it does not parse.
    pub fn parse(
        file_id: &str,
        text: &str,
        dir: &Path,
        locale: Option<&Locale>,
    ) -> Option<AppEntry> {
        DesktopEntry::parse(text, file_id, &dir.join(file_id), locale)
            .ok()
            .map(|entry| AppEntry::new(Arc::new(entry)))
    }

    /// The desktop file id without `.desktop`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name.
    pub fn name(&self) -> &str {
        &self.entry.name
    }

    /// A theme icon name or an absolute path, "" for none.
    pub fn icon(&self) -> &str {
        self.entry.icon.as_deref().unwrap_or("")
    }

    /// The categories.
    pub fn categories(&self) -> &[String] {
        &self.entry.categories
    }

    /// The raw `Exec`, "" for none.
    pub fn exec_string(&self) -> &str {
        self.entry.exec.as_deref().unwrap_or("")
    }

    /// `startupClass` (`StartupWMClass`), "" for none.
    pub fn startup_class(&self) -> &str {
        self.entry.startup_wm_class.as_deref().unwrap_or("")
    }

    /// `Exec` parsed and expanded without files or URLs (empty without `Exec` or for a broken one).
    pub fn command(&self) -> Vec<String> {
        let Ok(line) = self.entry.exec_line(None) else {
            return Vec::new();
        };
        let context = ExecContext {
            files: Vec::new(),
            urls: Vec::new(),
            icon: self.entry.icon.clone(),
            name: Some(self.entry.name.clone()),
            location: Some(self.entry.path.clone()),
        };
        line.expand(&context).into_iter().next().unwrap_or_default()
    }

    /// The entry itself.
    pub fn entry(&self) -> &Arc<DesktopEntry> {
        &self.entry
    }
}

/// The theme a name asks for: the name, `hicolor` for "".
fn icon_theme_name(icon_theme: &str) -> &str {
    if icon_theme.is_empty() {
        FALLBACK_ICON_THEME
    } else {
        icon_theme
    }
}

/// The entries of a scan: every one that is not `Hidden`, in the catalog's order (by file id).
fn entries_of(catalog: &AppCatalog) -> Vec<AppEntry> {
    catalog
        .entries
        .values()
        .filter(|entry| !entry.hidden)
        .map(|entry| AppEntry::new(entry.clone()))
        .collect()
}

/// The desktop entries and the icon theme.
pub struct AppIdentities {
    catalog: hypertk_svc_desktop::AppCatalog,
    icons: hypertk_image::IconTheme,
    /// The icon theme's name as it was asked for ([`AppIdentities::set_icon_theme`]).
    icon_theme: String,
    /// The scanned directories and the locale (for `rescan`).
    dirs: Vec<PathBuf>,
    locale: Option<Locale>,
    /// Every entry that is not `Hidden`: what the lookups search.
    entries: Vec<AppEntry>,
    /// The entries of type Application that are neither `Hidden` nor `NoDisplay`.
    applications: Vec<AppEntry>,
}

impl AppIdentities {
    /// The entries of the XDG application directories and the fallback icon theme (`hicolor`).
    pub fn new() -> AppIdentities {
        AppIdentities::with_icon_theme(FALLBACK_ICON_THEME)
    }

    /// The entries of the XDG application directories and the icon theme `icon_theme` (the shell's
    /// `appearance.icon_theme`; "" for `hicolor`).
    pub fn with_icon_theme(icon_theme: &str) -> AppIdentities {
        AppIdentities::from_xdg(&hypertk_core::xdg::XdgDirs::from_env(), icon_theme)
    }

    /// The entries and the icon theme `icon_theme` of `xdg`'s directories ("" for `hicolor`).
    pub fn from_xdg(xdg: &hypertk_core::xdg::XdgDirs, icon_theme: &str) -> AppIdentities {
        let name = icon_theme_name(icon_theme);
        let mut identities = AppIdentities::scanned(
            hypertk_svc_desktop::applications::application_dirs(xdg),
            Locale::from_env(),
            IconTheme::from_name_in(name, xdg),
        );
        identities.icon_theme = name.to_owned();
        identities
    }

    /// Follows the shell's icon theme (`appearance.icon_theme`, "" for `hicolor`) in the same search path; true when
    /// it changed (the icons are then looked up anew).
    pub fn set_icon_theme(&mut self, icon_theme: &str) -> bool {
        let name = icon_theme_name(icon_theme);
        if name == self.icon_theme {
            return false;
        }
        self.icons = IconTheme::with_search_path(name, self.icons.search_path());
        self.icon_theme = name.to_owned();
        true
    }

    /// The icon theme's name as it was asked for (the theme itself is `hicolor` when it does not exist:
    /// [`IconTheme::name`]).
    pub fn icon_theme(&self) -> &str {
        &self.icon_theme
    }

    /// The icon theme.
    pub fn icons(&self) -> &hypertk_image::IconTheme {
        &self.icons
    }

    /// The entries of `dirs` and the icon themes under `icon_dirs` only (tests: fixture directories under the target
    /// directory).
    pub fn with_dirs(dirs: &[PathBuf], icon_dirs: &[PathBuf]) -> AppIdentities {
        let search = IconSearchPath {
            base_dirs: icon_dirs.to_vec(),
            fallback_dirs: Vec::new(),
        };
        AppIdentities::scanned(
            dirs.to_vec(),
            None,
            IconTheme::with_search_path(FALLBACK_ICON_THEME, search),
        )
    }

    fn scanned(dirs: Vec<PathBuf>, locale: Option<Locale>, icons: IconTheme) -> AppIdentities {
        let mut identities = AppIdentities {
            catalog: AppCatalog::default(),
            icon_theme: FALLBACK_ICON_THEME.to_owned(),
            icons,
            dirs,
            locale,
            entries: Vec::new(),
            applications: Vec::new(),
        };
        identities.rescan();
        identities
    }

    /// Scans the entries again (the caller decides when: HyperTK's service that watches them needs its event loop).
    pub fn rescan(&mut self) {
        self.catalog = AppCatalog::scan(&self.dirs, self.locale.as_ref());
        let entries = entries_of(&self.catalog);
        self.set_entries(entries);
        self.icons.invalidate();
    }

    /// Replaces the entries (a scan's; tests).
    pub fn set_entries(&mut self, entries: Vec<AppEntry>) {
        self.applications = entries
            .iter()
            .filter(|entry| {
                entry.entry.kind == EntryKind::Application
                    && !entry.entry.hidden
                    && !entry.entry.no_display
            })
            .cloned()
            .collect();
        self.entries = entries;
    }

    /// Every entry the lookups search.
    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
    }

    /// Type Application, neither `Hidden` nor `NoDisplay`.
    pub fn applications(&self) -> &[AppEntry] {
        &self.applications
    }

    /// The catalog.
    pub fn catalog(&self) -> &hypertk_svc_desktop::AppCatalog {
        &self.catalog
    }

    /// The entry of exactly that id, else of that id ignoring case.
    pub fn by_id(&self, id: &str) -> Option<&AppEntry> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .or_else(|| {
                let lower = id.to_lowercase();
                self.entries
                    .iter()
                    .find(|entry| entry.id.to_lowercase() == lower)
            })
    }

    /// The entry found by name: `by_id(name)`, else the first entry whose `StartupWMClass` equals `name`, else the first
    /// whose `StartupWMClass` equals it ignoring case.
    pub fn heuristic_lookup(&self, name: &str) -> Option<&AppEntry> {
        if let Some(entry) = self.by_id(name) {
            return Some(entry);
        }
        self.entries
            .iter()
            .find(|entry| entry.startup_class() == name)
            .or_else(|| {
                let lower = name.to_lowercase();
                self.entries
                    .iter()
                    .find(|entry| entry.startup_class().to_lowercase() == lower)
            })
    }
}

impl Default for AppIdentities {
    fn default() -> Self {
        AppIdentities::new()
    }
}

impl AppLookup for AppIdentities {
    fn identity(&self, class: &str) -> AppIdentity {
        let found = if class.is_empty() {
            None
        } else {
            self.heuristic_lookup(class)
        };
        let name = found
            .map(|entry| entry.name().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                if class.is_empty() {
                    "Window".to_owned()
                } else {
                    class.to_owned()
                }
            });
        let icon = found
            .map(|entry| entry.icon().to_owned())
            .unwrap_or_default();
        AppIdentity { name, icon }
    }

    fn icon_file(&self, icon: &str, size: f64, scale: f64) -> Option<PathBuf> {
        if icon.is_empty() {
            return None;
        }
        if icon.starts_with('/') {
            let path = PathBuf::from(icon);
            return path.is_file().then_some(path);
        }
        let pixels = (size * scale).round().max(1.0) as u32;
        let theme_scale = scale.ceil().max(1.0) as u32;
        self.icons
            .lookup(icon, pixels.div_ceil(theme_scale), theme_scale)
    }
}
