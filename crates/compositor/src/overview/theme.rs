// HyperWM: the overview's colours (docs/OVERVIEW.md section 6), computed as
// hyper-shell's core/theme.rs computes its theme (written from that Apache-2.0 file's behaviour: its keys, defaults,
// the source colour of the wallpaper image or the seed, `role_table_with(source, variant, 0.0, SpecVersion::Spec2021,
// OnContainerTones::Original2021)`, the dark or light entry of each role), with hypertk-color (Apache-2.0) and the
// image decoded by hypertk-image. The values come from one of two places (docs/CONFIG.md):
// - while a shell is registered, from the shell itself (`hyperwm_embed::Host::set_shell_theme`, contract 1.10): the
//   shell evaluates its settings, and the compositor runs no second evaluator of the shell's files;
// - otherwise (the standalone `hyperwm`, a shell that never hands them over, the shell gone), from the shell's files
//   read leniently: the theme keys `wallpaper`, `draw_wallpaper`, `seed_color`, `dark_mode`, `color_scheme`,
//   `theme_source` and `appearance.icon_theme` of `hyper-shell.lua` (with its `.d` modules and the packaged defaults,
//   through hypertk-luaconf's data evaluator with a lenient catalogue of only those keys: every other key is
//   ignored) and `theme_wallpaper` of the shell's state file (`$STATE/hyper-shell-state.lua`).
// Without either: seed #6750A4, dark, tonal spot, the wallpaper drawn (the shell's switch; the overview itself draws
// no wallpaper since docs/OVERVIEW.md section 13.1 item 1). The palette's source follows the shell's rule
// (docs/OVERVIEW.md section 6): `accent` takes the seed, `wallpaper` takes `theme_wallpaper` (the still image the
// shell last took its colours from; a video leaves it as it was) or the seed when it is empty. BSD-3-Clause, as the
// rest of the compositor.
// Follows hyper-shell (Apache-2.0), commit fd0c645: crates/hyper-shell/src/core/theme.rs. See
//
// The shell's theme generated 50 ms after it was made and used Material 3's baseline until then; HyperWM
// generates when the source is made (the seed's scheme at once, an image's on a worker thread, the baseline until it
// lands), so the first frame of the overview already has the shell's colours. The baseline (the tonal spot scheme of
// #6750A4 with the 2021 spec, which hypertk-color gives exactly as the shell's Core/js/baseline.js lists it) is
// computed instead of listed. The shell's `regenerate` timer (50 ms after the last change of a source) is a deadline
// the glue keeps on the compositor's event loop (`reload_at`, `deadline`, `advance`); the worker's results are taken
// with `poll` (the optional waker wakes the event loop for it).
//
// Owner (fleet Overview): unit overview-scene; docs/OVERVIEW.md section 12. The architect wrote the signatures. Fleet
// Overview 2: unit overview2-scene keeps it (docs/OVERVIEW.md section 14). Settings in Lua: unit overview-theme (the
// push and the lenient reading).

//! The overview's theme from the shell's settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use hypertk_color::{OnContainerTones, ScoreOptions, SpecVersion};
use hypertk_luaconf::catalogue::{Apply, Catalogue, KeyDesc, Storage, Strictness, ValueType};
use hypertk_luaconf::data::{self, DataApi, Snapshot};
use hypertk_luaconf::lua::Limits;
use hypertk_luaconf::paths::{Locations, Program};
use hypertk_luaconf::plan::Plan;
use hypertk_luaconf::state::StateFile;
use hypertk_luaconf::value::{KeyPath, Value};
use hypertk_luaconf::watch::WatchSet;
use hyperwm_embed::overview::ShellTheme;
use hyperwm_overview::scene::theme::{Color, Theme};
use hyperwm_overview::time::{Time, ms};

use crate::log;

/// `seed_color`'s default.
pub const DEFAULT_SEED: u32 = 0x6750A4;
/// `color_scheme`'s default.
pub const DEFAULT_SCHEME: &str = "scheme-tonal-spot";
/// `appearance.icon_theme`'s default (the GNOME default the shell's settings take over).
pub const DEFAULT_ICON_THEME: &str = "Adwaita";
/// The interval of the `regenerate` timer: the settings can change several of the sources at once.
pub const REGENERATE_MS: u64 = 50;
/// `pick`'s colour for a role that is in neither the scheme nor the baseline: `#ff00ff`.
pub const MISSING_ROLE: Color = Color::new(1.0, 0.0, 1.0, 1.0);
/// The variable that names another `hyper-shell.lua` (its modules then in `FILE.d`); every reader of the shell's
/// settings honours it.
pub const SHELL_CONFIG_ENV: &str = "HYPER_SHELL_CONFIG";
/// The shell's state file: `$STATE/hyper-shell-state.lua`.
pub const STATE_FILE_NAME: &str = "hyper-shell-state";
/// The `color_scheme` choices.
pub const COLOR_SCHEMES: [&str; 9] = [
    "scheme-monochrome",
    "scheme-neutral",
    "scheme-tonal-spot",
    "scheme-vibrant",
    "scheme-expressive",
    "scheme-fidelity",
    "scheme-content",
    "scheme-rainbow",
    "scheme-fruit-salad",
];
/// The `theme_source` choices.
pub const THEME_SOURCES: [&str; 2] = ["wallpaper", "accent"];
/// The keys of `hyper-shell.lua` the overview reads (the names other components may rely on).
pub const SHELL_KEYS: [&str; 7] = [
    "wallpaper",
    "draw_wallpaper",
    "seed_color",
    "dark_mode",
    "color_scheme",
    "theme_source",
    "appearance.icon_theme",
];
/// The key of the state file the overview reads.
pub const THEME_WALLPAPER_KEY: &str = "theme_wallpaper";

/// Role name (camel case: `primaryContainer`) → `[dark, light]` as opaque ARGB.
pub type RoleTable = BTreeMap<String, [u32; 2]>;

/// The shell's theme values the overview follows, with the shell's built-in defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSettings {
    /// The shell's wallpaper image, "" for none. The palette follows it only for a shell without `theme_source` (an
    /// older shell); a newer one follows `theme_wallpaper` ([`ShellSettings::palette_image`]).
    pub wallpaper: String,
    /// `theme_source`: `wallpaper` or `accent`; `None` for a shell without that setting (an older shell's push).
    pub theme_source: Option<String>,
    /// `theme_wallpaper` (the state file): the still image the shell last took its colours from, "" for none. The
    /// shell rewrites it only while a still image draws, so it stays as it was while a video wallpaper plays.
    pub theme_wallpaper: String,
    /// `seed_color`: `#rrggbb`.
    pub seed_color: String,
    /// `dark_mode`.
    pub dark_mode: bool,
    /// `color_scheme`: `scheme-tonal-spot` and the others.
    pub color_scheme: String,
    /// `draw_wallpaper`: whether the shell draws its wallpaper. The overview draws no wallpaper of its own since
    /// docs/OVERVIEW.md section 13.1 item 1 (the work area keeps what the shell draws), so nothing in the overview
    /// reads it; it is kept with the shell's other keys.
    pub draw_wallpaper: bool,
    /// `appearance.icon_theme`: the icon theme of the overview's app icons ("" for `hicolor`).
    pub icon_theme: String,
}

impl Default for ShellSettings {
    /// The built-in values of the shell's settings ([`ShellTheme::default`]).
    fn default() -> Self {
        ShellSettings::from(ShellTheme::default())
    }
}

impl From<ShellTheme> for ShellSettings {
    fn from(theme: ShellTheme) -> Self {
        ShellSettings {
            wallpaper: theme.wallpaper,
            theme_source: theme.theme_source,
            theme_wallpaper: theme.theme_wallpaper,
            seed_color: theme.seed_color,
            dark_mode: theme.dark_mode,
            color_scheme: theme.color_scheme,
            draw_wallpaper: theme.draw_wallpaper,
            icon_theme: theme.icon_theme,
        }
    }
}

impl From<ShellSettings> for ShellTheme {
    fn from(settings: ShellSettings) -> Self {
        ShellTheme {
            wallpaper: settings.wallpaper,
            draw_wallpaper: settings.draw_wallpaper,
            seed_color: settings.seed_color,
            dark_mode: settings.dark_mode,
            color_scheme: settings.color_scheme,
            theme_source: settings.theme_source,
            theme_wallpaper: settings.theme_wallpaper,
            icon_theme: settings.icon_theme,
        }
    }
}

impl ShellSettings {
    /// The settings of a generation of `hyper-shell.lua` (the theme keys, each resolved or its built-in default)
    /// and the state file's `theme_wallpaper`.
    pub fn from_files(snapshot: &Snapshot, state: &StateFile) -> ShellSettings {
        let defaults = ShellSettings::default();
        let string = |key: &str, fallback: &str| match snapshot.get_dotted(key) {
            Some(Value::Str(text)) => text.clone(),
            _ => fallback.to_owned(),
        };
        let boolean = |key: &str, fallback: bool| match snapshot.get_dotted(key) {
            Some(Value::Bool(on)) => *on,
            _ => fallback,
        };
        let theme_wallpaper = match state.get(&KeyPath::parse_dotted(THEME_WALLPAPER_KEY)) {
            Some(Value::Str(text)) => text.clone(),
            _ => defaults.theme_wallpaper.clone(),
        };
        ShellSettings {
            wallpaper: string("wallpaper", &defaults.wallpaper),
            theme_source: Some(string(
                "theme_source",
                defaults.theme_source.as_deref().unwrap_or("wallpaper"),
            )),
            theme_wallpaper,
            seed_color: string("seed_color", &defaults.seed_color),
            dark_mode: boolean("dark_mode", defaults.dark_mode),
            color_scheme: string("color_scheme", &defaults.color_scheme),
            draw_wallpaper: boolean("draw_wallpaper", defaults.draw_wallpaper),
            icon_theme: string("appearance.icon_theme", &defaults.icon_theme),
        }
    }

    /// The image the palette comes from, `None` for the seed, by the shell's rule: `theme_source` `accent` takes the
    /// seed; `wallpaper` takes `theme_wallpaper` when it is set, else the seed. A shell without `theme_source` (older
    /// than the rule) took its colours from `wallpaper`, so the overview does too.
    pub fn palette_image(&self) -> Option<&str> {
        let image = match self.theme_source.as_deref() {
            Some("accent") => return None,
            Some(_) => self.theme_wallpaper.as_str(),
            None => self.wallpaper.as_str(),
        };
        (!image.is_empty()).then_some(image)
    }

    /// Whether the scheme's sources differ (the palette's image, `seed_color`, `color_scheme`: the shell's
    /// `regenerate`).
    fn sources_differ(&self, other: &ShellSettings) -> bool {
        self.palette_image() != other.palette_image()
            || self.seed_color != other.seed_color
            || self.color_scheme != other.color_scheme
    }
}

/// A key of the lenient catalogues.
fn key(path: &str, ty: ValueType, default: Value, summary: &str, storage: Storage) -> KeyDesc {
    KeyDesc {
        path: KeyPath::parse_dotted(path),
        ty,
        default,
        summary: summary.to_owned(),
        description: String::new(),
        apply: Apply::Live,
        storage,
        legacy_id: None,
        secret: false,
        bridge: None,
    }
}

/// The lenient catalogue of `hyper-shell.lua` as the overview reads it: only the theme keys ([`SHELL_KEYS`]), with
/// the shell's built-in defaults; every other key of the file is ignored.
pub fn shell_catalogue() -> Arc<Catalogue> {
    static CATALOGUE: OnceLock<Arc<Catalogue>> = OnceLock::new();
    CATALOGUE
        .get_or_init(|| {
            let defaults = ShellTheme::default();
            let choices =
                |names: &[&str]| ValueType::Enum(names.iter().map(|n| (*n).to_owned()).collect());
            let keys = vec![
                key(
                    "wallpaper",
                    ValueType::Str,
                    Value::Str(defaults.wallpaper),
                    "The wallpaper image",
                    Storage::Setting,
                ),
                key(
                    "draw_wallpaper",
                    ValueType::Bool,
                    Value::Bool(defaults.draw_wallpaper),
                    "Whether the shell draws the wallpaper",
                    Storage::Setting,
                ),
                key(
                    "seed_color",
                    ValueType::Str,
                    Value::Str(defaults.seed_color),
                    "The colours' seed",
                    Storage::Setting,
                ),
                key(
                    "dark_mode",
                    ValueType::Bool,
                    Value::Bool(defaults.dark_mode),
                    "Dark theme",
                    Storage::Setting,
                ),
                key(
                    "color_scheme",
                    choices(&COLOR_SCHEMES),
                    Value::Str(defaults.color_scheme),
                    "The colour scheme's type",
                    Storage::Setting,
                ),
                key(
                    "theme_source",
                    choices(&THEME_SOURCES),
                    Value::Str(defaults.theme_source.unwrap_or_default()),
                    "Where the colours come from",
                    Storage::Setting,
                ),
                key(
                    "appearance.icon_theme",
                    ValueType::Str,
                    Value::Str(defaults.icon_theme),
                    "The icon theme",
                    Storage::Setting,
                ),
            ];
            Arc::new(
                Catalogue::new(keys, Strictness::Lenient)
                    .expect("the overview's shell catalogue is valid"),
            )
        })
        .clone()
}

/// The lenient catalogue of the shell's state file as the overview reads it: only `theme_wallpaper`.
pub fn state_catalogue() -> Arc<Catalogue> {
    static CATALOGUE: OnceLock<Arc<Catalogue>> = OnceLock::new();
    CATALOGUE
        .get_or_init(|| {
            let keys = vec![key(
                THEME_WALLPAPER_KEY,
                ValueType::Str,
                Value::Str(String::new()),
                "The image the colours were last taken from",
                Storage::State,
            )];
            Arc::new(
                Catalogue::new(keys, Strictness::Lenient)
                    .expect("the overview's state catalogue is valid"),
            )
        })
        .clone()
}

/// The data API of the lenient reading: `hypershell.config{}` and `hypershell.get` over [`shell_catalogue`], no
/// lists.
fn shell_api() -> DataApi {
    DataApi {
        program: Program::HyperShell,
        catalogue: shell_catalogue(),
        lists: Vec::new(),
    }
}

/// The explicit `hyper-shell.lua` of `$HYPER_SHELL_CONFIG` (unset or empty: none).
pub fn shell_override_from(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The shell's files read leniently for the standalone overview: one generation of `hyper-shell.lua` (main file,
/// modules, packaged defaults) and the state file.
#[derive(Debug)]
pub struct ShellFiles {
    locations: Locations,
    main_override: Option<PathBuf>,
    plan: Plan,
    snapshot: Snapshot,
    state: StateFile,
}

impl ShellFiles {
    /// Reads the files of `locations` (`main_override`: another `hyper-shell.lua`).
    pub fn read(locations: Locations, main_override: Option<PathBuf>) -> ShellFiles {
        let plan = Plan::build(Program::HyperShell, &locations, main_override.as_deref());
        let snapshot = data::evaluate(&shell_api(), &plan, None, &Limits::DATA);
        let (state, error) = StateFile::load(&locations, STATE_FILE_NAME, state_catalogue());
        let files = ShellFiles {
            locations,
            main_override,
            plan,
            snapshot,
            state,
        };
        files.report(error.map(|e| e.to_string()));
        files
    }

    /// The files of the compositor's environment: its locations (with `--safe-mode`) and `$HYPER_SHELL_CONFIG`.
    pub fn from_env() -> Result<ShellFiles, String> {
        let locations = crate::config::supplementary::jeremy::jeremy::locations()?;
        Ok(ShellFiles::read(
            locations,
            shell_override_from(std::env::var_os(SHELL_CONFIG_ENV)),
        ))
    }

    /// Reads them again (after a change the watcher saw): a new plan and generation (a file that fails keeps its
    /// last good values) and the state file.
    pub fn reload(&mut self) {
        self.plan = Plan::build(
            Program::HyperShell,
            &self.locations,
            self.main_override.as_deref(),
        );
        self.snapshot = data::evaluate(
            &shell_api(),
            &self.plan,
            Some(&self.snapshot),
            &Limits::DATA,
        );
        let error = self.state.reload().err();
        self.report(error.map(|e| e.to_string()));
    }

    /// The theme values of the files.
    pub fn settings(&self) -> ShellSettings {
        ShellSettings::from_files(&self.snapshot, &self.state)
    }

    /// The generation of `hyper-shell.lua`.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Its plan.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The state file's path.
    pub fn state_path(&self) -> &Path {
        self.state.path()
    }

    /// What the watcher follows: the plan's files (and the helpers the generation required) plus the state file.
    pub fn watch_set(&self) -> WatchSet {
        let mut set = self
            .plan
            .watch_set(&self.snapshot.generation().required_paths());
        set.extra_files.push(self.state.path().to_path_buf());
        set
    }

    /// Logs the errors of the generation and of the state file (lenient: the overview goes on with the defaults).
    fn report(&self, state_error: Option<String>) {
        for error in self.snapshot.errors() {
            log!(Warn, "overview: {}", error);
        }
        if let Some(error) = state_error {
            log!(Warn, "overview: {}", error);
        }
    }
}

/// An opaque ARGB colour.
fn color_of_argb(argb: u32) -> Color {
    Color::from_rgb(argb)
}

/// The variant of a `color-scheme` value (`scheme-monochrome`, `-neutral`, `-tonal-spot`, `-vibrant`, `-expressive`,
/// `-fidelity`, `-content`, `-rainbow`, `-fruit-salad`; anything else tonal spot), as the shell's theme.rs maps them.
pub fn variant_of(scheme: &str) -> hypertk_color::Variant {
    hypertk_color::Variant::from_name(scheme).unwrap_or(hypertk_color::Variant::TonalSpot)
}

/// Every role of a scheme from a source colour (ARGB): `role_table_with(source, variant_of(scheme), 0.0,
/// SpecVersion::Spec2021, OnContainerTones::Original2021)` by the roles' camel-case names (the shell's
/// `role_table_for`).
pub fn role_table_for(source: u32, scheme: &str) -> RoleTable {
    hypertk_color::role_table_with(
        source,
        variant_of(scheme),
        0.0,
        SpecVersion::Spec2021,
        OnContainerTones::Original2021,
    )
    .into_iter()
    .map(|colors| (colors.role.camel_name(), [colors.dark, colors.light]))
    .collect()
}

/// The roles of the shell's Core/js/baseline.js (Material 3's baseline scheme), in its order.
pub const BASELINE_ROLES: [&str; 49] = [
    "background",
    "error",
    "errorContainer",
    "inverseOnSurface",
    "inversePrimary",
    "inverseSurface",
    "onBackground",
    "onError",
    "onErrorContainer",
    "onPrimary",
    "onPrimaryContainer",
    "onPrimaryFixed",
    "onPrimaryFixedVariant",
    "onSecondary",
    "onSecondaryContainer",
    "onSecondaryFixed",
    "onSecondaryFixedVariant",
    "onSurface",
    "onSurfaceVariant",
    "onTertiary",
    "onTertiaryContainer",
    "onTertiaryFixed",
    "onTertiaryFixedVariant",
    "outline",
    "outlineVariant",
    "primary",
    "primaryContainer",
    "primaryFixed",
    "primaryFixedDim",
    "scrim",
    "secondary",
    "secondaryContainer",
    "secondaryFixed",
    "secondaryFixedDim",
    "shadow",
    "surface",
    "surfaceBright",
    "surfaceContainer",
    "surfaceContainerHigh",
    "surfaceContainerHighest",
    "surfaceContainerLow",
    "surfaceContainerLowest",
    "surfaceDim",
    "surfaceTint",
    "surfaceVariant",
    "tertiary",
    "tertiaryContainer",
    "tertiaryFixed",
    "tertiaryFixedDim",
];

/// Material 3's baseline (the shell's Core/js/baseline.js): the roles of [`BASELINE_ROLES`] in the tonal spot scheme
/// of #6750A4.
pub fn baseline_table() -> &'static RoleTable {
    static BASELINE: OnceLock<RoleTable> = OnceLock::new();
    BASELINE.get_or_init(|| {
        let mut table = role_table_for(0xff00_0000 | DEFAULT_SEED, DEFAULT_SCHEME);
        table.retain(|role, _| BASELINE_ROLES.contains(&role.as_str()));
        table
    })
}

/// The role's colour in the mode from `scheme`, else from the baseline, else [`MISSING_ROLE`].
pub fn pick(scheme: &RoleTable, role: &str, dark: bool) -> Color {
    let index = if dark { 0 } else { 1 };
    scheme
        .get(role)
        .or_else(|| baseline_table().get(role))
        .map_or(MISSING_ROLE, |pair| color_of_argb(pair[index]))
}

/// The overview's colours of a role table in a mode.
pub fn theme_of(scheme: &RoleTable, dark: bool) -> Theme {
    Theme::from_fn(|role| pick(scheme, role.name(), dark))
}

/// The theme of a source colour (`0xRRGGBB`), a scheme name (`scheme-tonal-spot`, ...) and the mode, as the shell's
/// `role_table_for` and `pick` give it.
pub fn theme_for(source: u32, scheme: &str, dark: bool) -> Theme {
    theme_of(
        &role_table_for(0xff00_0000 | (source & 0x00ff_ffff), scheme),
        dark,
    )
}

/// The source colour of a seed text (`"#6750A4"`, ARGB); `None` when it is not `#rrggbb`.
pub fn source_color_of_seed(seed: &str) -> Option<u32> {
    let hex = seed.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16)
        .ok()
        .map(|rgb| 0xff00_0000 | rgb)
}

/// The source colour of an image file (ARGB): decoded at `extraction_size` of its size, the first of
/// `source_colors_from_rgba` (default score options). Blocking: the theme calls it on a worker.
pub fn source_color_of_image(path: &Path) -> Result<u32, String> {
    let error = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let bytes = std::fs::read(path).map_err(|e| error(&e))?;
    let (width, height) = hypertk_image::image_size(&bytes).map_err(|e| error(&e))?;
    let size = hypertk_color::extraction_size(width, height);
    // The pixmap is premultiplied; only opaque pixels count, and those are the same straight.
    let pixmap = hypertk_image::decode(&bytes, Some(size), 1).map_err(|e| error(&e))?;
    hypertk_color::source_colors_from_rgba(&pixmap.data, ScoreOptions::default())
        .first()
        .copied()
        .ok_or_else(|| error(&"no source colour"))
}

/// The scheme of a generation's source: the palette image's when there is one ([`ShellSettings::palette_image`]), else
/// the seed's.
fn scheme_of(settings: &ShellSettings) -> Result<RoleTable, String> {
    match settings.palette_image() {
        None => source_color_of_seed(&settings.seed_color)
            .map(|argb| role_table_for(argb, &settings.color_scheme))
            .ok_or_else(|| format!("the seed colour {:?} is not #rrggbb", settings.seed_color)),
        Some(image) => source_color_of_image(&PathBuf::from(image))
            .map(|argb| role_table_for(argb, &settings.color_scheme)),
    }
}

/// A generation's result from the worker: its id and the roles or the error.
type Generated = (u64, Result<RoleTable, String>);

/// Wakes the compositor's event loop when a worker's result is ready (the glue then calls [`ThemeSource::poll`]).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Where a theme source's own settings come from (the shell's push replaces them while it lasts).
#[derive(Debug)]
enum OwnReading {
    /// Settings given directly ([`ThemeSource::with_settings`]): nothing is read.
    Given(ShellSettings),
    /// The shell's files, read leniently ([`ThemeSource::new`], [`ThemeSource::from_files`]); `None` until they are
    /// first read ([`ThemeSource::for_shell`] reads them only when the shell goes without handing its theme over).
    Files(Option<Box<ShellFiles>>),
}

/// The theme and the shell's `draw_wallpaper`, kept current from the shell's push or the shell's files.
pub struct ThemeSource {
    theme: Theme,
    draw_wallpaper: bool,
    settings: ShellSettings,
    /// The scheme: the baseline until the first generation lands.
    scheme: RoleTable,
    /// Decode images on worker threads (else at once, blocking).
    background: bool,
    /// The settings of its own: given, or read from the shell's files.
    own: OwnReading,
    /// The shell handed its theme over ([`ThemeSource::set_pushed`]): its own reading rests.
    pushed: bool,
    /// The `regenerate` timer's deadline.
    regenerate_at: Option<Time>,
    /// The generation whose result counts.
    generation: u64,
    /// How many times a generation started.
    generated: u64,
    sender: Sender<Generated>,
    receiver: Receiver<Generated>,
    /// Shared with the workers, so that one still running when the waker is set uses it.
    waker: Arc<Mutex<Option<Waker>>>,
    /// A worker of the current generation has not been polled yet.
    pending: bool,
}

impl ThemeSource {
    /// The standalone overview's theme: the shell's files of the compositor's environment read now
    /// ([`ShellFiles::from_env`]; the wallpaper's source colour decoded off the event loop's thread when there is one);
    /// the built-in defaults when the locations cannot be resolved (logged).
    pub fn new() -> ThemeSource {
        match ShellFiles::from_env() {
            Ok(files) => ThemeSource::from_files(files, true),
            Err(error) => {
                log!(
                    Warn,
                    "overview: the shell's settings are not read: {}",
                    error
                );
                let mut source = ThemeSource::with_settings(ShellSettings::default(), true);
                source.own = OwnReading::Files(None);
                source
            }
        }
    }

    /// The theme of files read already (tests: files under the target directory).
    pub fn from_files(files: ShellFiles, background: bool) -> ThemeSource {
        let mut source = ThemeSource::with_settings(files.settings(), background);
        source.own = OwnReading::Files(Some(Box::new(files)));
        source
    }

    /// The theme of a compositor with an embedded shell: the built-in defaults until the shell hands its theme over
    /// ([`ThemeSource::set_pushed`]); the shell's files are read only when the shell goes without it
    /// ([`ThemeSource::end_push`]).
    pub fn for_shell() -> ThemeSource {
        let mut source = ThemeSource::with_settings(ShellSettings::default(), true);
        source.own = OwnReading::Files(None);
        source
    }

    /// The theme of `settings`, generated at once (an image on a worker when `background`, else blocking); `reload`
    /// reads nothing (tests, and callers that read the settings themselves).
    pub fn with_settings(settings: ShellSettings, background: bool) -> ThemeSource {
        let (sender, receiver) = channel();
        let given = settings.clone();
        let mut source = ThemeSource {
            theme: theme_of(baseline_table(), settings.dark_mode),
            draw_wallpaper: settings.draw_wallpaper,
            settings,
            scheme: baseline_table().clone(),
            background,
            own: OwnReading::Given(given),
            pushed: false,
            regenerate_at: None,
            generation: 0,
            generated: 0,
            sender,
            receiver,
            waker: Arc::new(Mutex::new(None)),
            pending: false,
        };
        source.generate();
        source
    }

    /// The colours now.
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// The shell's `draw_wallpaper` (true by default): the shell's own switch; the overview draws no wallpaper
    /// (docs/OVERVIEW.md section 13.1 item 1).
    pub fn draw_wallpaper(&self) -> bool {
        self.draw_wallpaper
    }

    /// The settings the theme follows.
    pub fn settings(&self) -> &ShellSettings {
        &self.settings
    }

    /// The scheme now (the baseline until the first generation landed).
    pub fn scheme(&self) -> &RoleTable {
        &self.scheme
    }

    /// How many generations started.
    pub fn generated(&self) -> u64 {
        self.generated
    }

    /// Called from a worker when its result is ready; called at once when a worker is still pending (it may have
    /// finished before there was a waker).
    pub fn set_waker(&mut self, waker: Option<Waker>) {
        let mut slot = self.waker.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = waker;
        if self.pending
            && let Some(waker) = slot.as_ref()
        {
            waker();
        }
    }

    /// Reads the shell's files again (after the watcher saw a change) and regenerates at once when a source changed;
    /// nothing while the shell's push lasts or for settings given directly.
    pub fn reload(&mut self) {
        if let Some(settings) = self.read_settings() {
            if self.apply_settings(settings) {
                self.regenerate_at = None;
                self.generate();
            }
        }
    }

    /// Reads the shell's files again at `now` (after the watcher saw a change): the mode and `draw_wallpaper` follow
    /// at once, a changed source (re)starts the `regenerate` timer (50 ms); nothing while the shell's push lasts or
    /// for settings given directly.
    pub fn reload_at(&mut self, now: Time) {
        if let Some(settings) = self.read_settings() {
            self.set_settings(settings, now);
        }
    }

    /// The shell's theme at `now` (`Host::set_shell_theme`): it replaces the own reading until
    /// [`ThemeSource::end_push`]; the mode and `draw_wallpaper` follow at once, a changed source (re)starts the
    /// `regenerate` timer.
    pub fn set_pushed(&mut self, theme: ShellTheme, now: Time) {
        self.pushed = true;
        self.set_settings(ShellSettings::from(theme), now);
    }

    /// The shell went (or never hands its theme over) at `now`: back to the own settings, the shell's files read
    /// anew (first read for [`ThemeSource::for_shell`]) or the settings given at the start.
    pub fn end_push(&mut self, now: Time) {
        self.pushed = false;
        let settings = match &self.own {
            OwnReading::Given(settings) => Some(settings.clone()),
            OwnReading::Files(_) => self.read_settings(),
        };
        if let Some(settings) = settings {
            self.set_settings(settings, now);
        }
    }

    /// Whether the shell's push replaces the own reading now.
    pub fn is_pushed(&self) -> bool {
        self.pushed
    }

    /// Whether the own reading follows the shell's files (and wants a watcher while no push lasts).
    pub fn reads_files(&self) -> bool {
        matches!(self.own, OwnReading::Files(_))
    }

    /// The shell's files as last read, `None` before they were read or for settings given directly.
    pub fn files(&self) -> Option<&ShellFiles> {
        match &self.own {
            OwnReading::Files(files) => files.as_deref(),
            OwnReading::Given(_) => None,
        }
    }

    /// What a watcher follows while the own reading is in use: the shell's files; `None` while the shell's push
    /// lasts, before the files were read, or for settings given directly.
    pub fn watch_set(&self) -> Option<WatchSet> {
        if self.pushed {
            return None;
        }
        self.files().map(ShellFiles::watch_set)
    }

    /// New settings at `now`: the mode and `draw_wallpaper` follow at once, a changed source (re)starts the
    /// `regenerate` timer (`onSourceChanged`, `onSeedChanged`, `onSchemeTypeChanged`: `regenerate.restart()`).
    pub fn set_settings(&mut self, settings: ShellSettings, now: Time) {
        if self.apply_settings(settings) {
            self.regenerate_at = Some(now + ms(REGENERATE_MS as f64));
        }
    }

    /// The `regenerate` timer's deadline.
    pub fn deadline(&self) -> Option<Time> {
        self.regenerate_at
    }

    /// The clock: generates when the `regenerate` timer is due, and takes the worker's results; true when the colours
    /// changed.
    pub fn advance(&mut self, now: Time) -> bool {
        let before = self.theme;
        if self.regenerate_at.is_some_and(|at| at <= now) {
            self.regenerate_at = None;
            self.generate();
        }
        self.poll();
        self.theme != before
    }

    /// Takes the results the workers sent: the newest generation's replaces the scheme; true when the colours changed.
    pub fn poll(&mut self) -> bool {
        let before = self.theme;
        while let Ok((id, result)) = self.receiver.try_recv() {
            if id == self.generation {
                self.pending = false;
                self.apply(result);
            }
        }
        self.theme != before
    }

    /// The settings of the shell's files, read anew (first read from the environment when they were not read yet);
    /// `None` while the shell's push lasts or for settings given directly.
    fn read_settings(&mut self) -> Option<ShellSettings> {
        if self.pushed {
            return None;
        }
        let OwnReading::Files(files) = &mut self.own else {
            return None;
        };
        match files {
            Some(files) => files.reload(),
            None => match ShellFiles::from_env() {
                Ok(read) => *files = Some(Box::new(read)),
                Err(error) => {
                    log!(
                        Warn,
                        "overview: the shell's settings are not read: {}",
                        error
                    );
                    return Some(ShellSettings::default());
                }
            },
        }
        files.as_deref().map(ShellFiles::settings)
    }

    /// Takes new settings: the mode and `draw_wallpaper` at once; true when a source of the scheme changed.
    fn apply_settings(&mut self, settings: ShellSettings) -> bool {
        let regenerate = self.settings.sources_differ(&settings);
        self.draw_wallpaper = settings.draw_wallpaper;
        self.settings = settings;
        self.theme = theme_of(&self.scheme, self.settings.dark_mode);
        regenerate
    }

    /// The scheme from the palette image (when there is one) or the seed; a result without colours leaves the scheme (logged).
    fn generate(&mut self) {
        self.generated += 1;
        // A result still to come from an earlier generation no longer counts.
        self.generation += 1;
        let id = self.generation;
        if self.settings.palette_image().is_none() || !self.background {
            self.pending = false;
            let result = scheme_of(&self.settings);
            self.apply(result);
            return;
        }
        let settings = self.settings.clone();
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        self.pending = true;
        let spawned = std::thread::Builder::new()
            .name("hyperwm-overview-theme".to_owned())
            .spawn(move || {
                let _ = sender.send((id, scheme_of(&settings)));
                let waker = waker.lock().unwrap_or_else(PoisonError::into_inner).clone();
                if let Some(waker) = waker {
                    waker();
                }
            });
        if let Err(error) = spawned {
            self.pending = false;
            self.apply(Err(error.to_string()));
        }
    }

    /// A generation's result: the new scheme, or the warning.
    fn apply(&mut self, result: Result<RoleTable, String>) {
        match result {
            Ok(table) if !table.is_empty() => {
                self.scheme = table;
                self.theme = theme_of(&self.scheme, self.settings.dark_mode);
            }
            Ok(_) => log!(Warn, "the theme got no colours: no roles"),
            Err(error) => log!(Warn, "the theme got no colours: {}", error),
        }
    }
}

impl Default for ThemeSource {
    fn default() -> Self {
        ThemeSource::new()
    }
}
