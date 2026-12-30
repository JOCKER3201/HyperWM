// HyperWM: the overview theme's tests (crates/compositor/src/overview/theme.rs). The first five port hyper-shell's
// crates/hyper-shell/src/core/theme.rs tests (Apache-2.0, commit fd0c645) under their names, with their expected
// values: the baseline below is Material 3's baseline scheme as the shell's crates/hyper-shell-logic/src/core/
// baseline.rs lists it (Core/js/baseline.js), and the source colours are Material Color Utilities' (#e53935 for an
// image of that one colour, Google blue #4285f4 for one without an opaque pixel). See LICENSES/Apache-2.0.txt and
// NOTICE. Those five were written for the shell before its palette source switch (the wallpaper gave the colours), so
// their settings have no `theme_source`. The rest are HyperWM's own: the theme keys read leniently from the shell's
// files (`hyper-shell.lua`, its modules, the packaged defaults and the state file, all written by the tests under the
// target directory, never the user's), their watcher, the shell's theme push through the embedding host
// (`Host::set_shell_theme`, contract 1.10) with the embedded test shell, and the theme handed to the overview; and the
// cursor sync's own dconf client (the unit's third part) against a private dconf environment (dconf_env).
// Expected values come from the specification of the settings files (priority, lenient reading, state file),
// docs/OVERVIEW.md section 6 and the embedding contract, never from running the code under test.
//
// The shell's fixture images are written by the tests (one-colour PNGs); its theme started with the baseline and
// generated 50 ms after it was made, HyperWM's generates when it is made; its `regenerate` timer is the theme source's
// deadline, its event loop the explicit `advance` and the worker's waker.
//
// Owner (fleet Overview): unit overview-scene; docs/OVERVIEW.md section 12.6. Settings in Lua: unit overview-theme.

mod dconf_env;
mod embed_support;
mod lua_env;

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use embed_support::{Hooks, default_policy, factory, new_log};
use hypertk_luaconf::paths::Locations;
use hyperwm_compositor::embed::host::{EmbedHost, pushed_shell_theme};
use hyperwm_compositor::embed::registration::{start_shell, stop_shell};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::managers::xcursor_manager::write_gnome_interface_with;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{
    MISSING_ROLE, RoleTable, SHELL_KEYS, ShellFiles, ShellSettings, ThemeSource, baseline_table,
    pick, role_table_for, shell_override_from, source_color_of_image, source_color_of_seed,
    theme_for, theme_of, variant_of,
};
use hyperwm_embed::{ContractVersion, Host, HostError, ShellTheme};
use hyperwm_overview::scene::theme::{Color, Role};
use hyperwm_overview::time::ms;

/// Material 3's baseline: `(role, [dark, light])` (Core/js/baseline.js, the shell's `baseline::ROLES`).
const BASELINE: [(&str, [&str; 2]); 49] = [
    ("background", ["#141218", "#fdf7ff"]),
    ("error", ["#ffb4ab", "#ba1a1a"]),
    ("errorContainer", ["#93000a", "#ffdad6"]),
    ("inverseOnSurface", ["#322f35", "#f5eff7"]),
    ("inversePrimary", ["#65558f", "#cfbdfe"]),
    ("inverseSurface", ["#e6e0e9", "#322f35"]),
    ("onBackground", ["#e6e0e9", "#1d1b20"]),
    ("onError", ["#690005", "#ffffff"]),
    ("onErrorContainer", ["#ffdad6", "#410002"]),
    ("onPrimary", ["#36275d", "#ffffff"]),
    ("onPrimaryContainer", ["#e9ddff", "#201047"]),
    ("onPrimaryFixed", ["#201047", "#201047"]),
    ("onPrimaryFixedVariant", ["#4d3d75", "#4d3d75"]),
    ("onSecondary", ["#332d41", "#ffffff"]),
    ("onSecondaryContainer", ["#e8def8", "#1e192b"]),
    ("onSecondaryFixed", ["#1e192b", "#1e192b"]),
    ("onSecondaryFixedVariant", ["#4a4458", "#4a4458"]),
    ("onSurface", ["#e6e0e9", "#1d1b20"]),
    ("onSurfaceVariant", ["#cac4cf", "#49454e"]),
    ("onTertiary", ["#4a2532", "#ffffff"]),
    ("onTertiaryContainer", ["#ffd9e3", "#31101d"]),
    ("onTertiaryFixed", ["#31101d", "#31101d"]),
    ("onTertiaryFixedVariant", ["#633b48", "#633b48"]),
    ("outline", ["#948f99", "#7a757f"]),
    ("outlineVariant", ["#49454e", "#cac4cf"]),
    ("primary", ["#cfbdfe", "#65558f"]),
    ("primaryContainer", ["#4d3d75", "#e9ddff"]),
    ("primaryFixed", ["#e9ddff", "#e9ddff"]),
    ("primaryFixedDim", ["#cfbdfe", "#cfbdfe"]),
    ("scrim", ["#000000", "#000000"]),
    ("secondary", ["#cbc2db", "#625b71"]),
    ("secondaryContainer", ["#4a4458", "#e8def8"]),
    ("secondaryFixed", ["#e8def8", "#e8def8"]),
    ("secondaryFixedDim", ["#cbc2db", "#cbc2db"]),
    ("shadow", ["#000000", "#000000"]),
    ("surface", ["#141218", "#fdf7ff"]),
    ("surfaceBright", ["#3b383e", "#fdf7ff"]),
    ("surfaceContainer", ["#211f24", "#f2ecf4"]),
    ("surfaceContainerHigh", ["#2b292f", "#ece6ee"]),
    ("surfaceContainerHighest", ["#36343a", "#e6e0e9"]),
    ("surfaceContainerLow", ["#1d1b20", "#f8f2fa"]),
    ("surfaceContainerLowest", ["#0f0d13", "#ffffff"]),
    ("surfaceDim", ["#141218", "#ded8e0"]),
    ("surfaceTint", ["#cfbdfe", "#65558f"]),
    ("surfaceVariant", ["#49454e", "#e7e0eb"]),
    ("tertiary", ["#efb8c8", "#7e5260"]),
    ("tertiaryContainer", ["#633b48", "#ffd9e3"]),
    ("tertiaryFixed", ["#ffd9e3", "#ffd9e3"]),
    ("tertiaryFixedDim", ["#efb8c8", "#efb8c8"]),
];

/// `#rrggbb` as opaque ARGB.
fn argb(text: &str) -> u32 {
    0xff00_0000 | u32::from_str_radix(text.trim_start_matches('#'), 16).expect("#rrggbb")
}

fn hex(text: &str) -> Color {
    Color::from_rgb(argb(text))
}

/// A private directory of this test under the target directory, emptied.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("overview-theme")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the test's directory");
    dir
}

/// CRC-32 (ISO 3309), for the PNG chunks.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A 4×4 PNG of one RGBA colour (stored deflate blocks).
fn png(rgba: [u8; 4]) -> Vec<u8> {
    let (width, height) = (4u32, 4u32);
    // Each row: filter type 0, then its pixels.
    let row: Vec<u8> = std::iter::once(0)
        .chain((0..width).flat_map(|_| rgba))
        .collect();
    let raw: Vec<u8> = (0..height).flat_map(|_| row.iter().copied()).collect();
    let mut zlib = vec![0x78, 0x01, 0x01];
    let len = raw.len() as u16;
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(&raw);
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The shell's fixtures: red-600.png (one opaque #e53935) and transparent.png, and a missing file.
fn fixtures(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = scratch(name);
    let red = dir.join("red-600.png");
    std::fs::write(&red, png([0xe5, 0x39, 0x35, 0xff])).expect("red-600.png");
    let transparent = dir.join("transparent.png");
    std::fs::write(&transparent, png([0, 0, 0, 0])).expect("transparent.png");
    (red, transparent, dir.join("missing.png"))
}

/// The settings of the ported tests: the built-in values of a shell before its palette source switch (no
/// `theme_source`, so the wallpaper gives the colours, as it did there).
fn settings() -> ShellSettings {
    ShellSettings {
        theme_source: None,
        ..ShellSettings::default()
    }
}

#[test]
fn the_baseline_seed_gives_baseline_js_in_every_role() {
    // Core/js/baseline.js: Material 3's baseline, matugen's tonal spot of #6750A4.
    let table = role_table_for(0xff67_50a4, "scheme-tonal-spot");
    assert_eq!(BASELINE.len(), 49);
    for (role, [dark, light]) in BASELINE {
        let pair = table
            .get(role)
            .unwrap_or_else(|| panic!("{role} is missing"));
        assert_eq!(pair[0], argb(dark), "{role} dark");
        assert_eq!(pair[1], argb(light), "{role} light");
    }
    assert_eq!(baseline_table().len(), 49);
    for (role, pair) in baseline_table() {
        assert_eq!(table.get(role), Some(pair), "{role}");
    }
    // The prefix is optional and an unknown name is tonal spot (matugen's default).
    assert_eq!(role_table_for(0xff67_50a4, "tonal-spot"), table);
    assert_eq!(role_table_for(0xff67_50a4, "no-such-scheme"), table);
    assert_eq!(
        variant_of("scheme-vibrant"),
        hypertk_color::Variant::Vibrant
    );
    assert_eq!(
        variant_of("no-such-scheme"),
        hypertk_color::Variant::TonalSpot
    );
}

#[test]
fn pick_reads_the_mode_and_falls_back() {
    let mut source = ThemeSource::with_settings(settings(), false);
    // The default seed is the baseline; [dark, light] by darkMode.
    assert_eq!(source.theme().color(Role::SurfaceContainer), hex("#211f24"));
    assert_eq!(pick(source.scheme(), "primary", true), hex("#cfbdfe"));
    source.set_settings(
        ShellSettings {
            dark_mode: false,
            ..settings()
        },
        ms(0.0),
    );
    assert_eq!(source.theme().color(Role::SurfaceContainer), hex("#f2ecf4"));
    assert_eq!(source.theme().color(Role::Primary), hex("#65558f"));
    assert_eq!(pick(source.scheme(), "noSuchRole", false), MISSING_ROLE);
    // A scheme without a role falls back to the baseline's.
    let scheme = RoleTable::from([("primary".to_owned(), [argb("#000001"), argb("#000002")])]);
    assert_eq!(pick(&scheme, "primary", false), hex("#000002"));
    assert_eq!(pick(&scheme, "surface", false), hex("#fdf7ff"));
    assert_eq!(
        theme_of(&scheme, false).color(Role::Surface),
        hex("#fdf7ff")
    );
    assert_eq!(
        hex("#ffffff").with_alpha(0.25),
        Color::new(1.0, 1.0, 1.0, 0.25)
    );
}

#[test]
fn the_seed_gives_the_scheme() {
    let mut source = ThemeSource::with_settings(
        ShellSettings {
            seed_color: "#E53935".to_owned(),
            color_scheme: "scheme-vibrant".to_owned(),
            ..settings()
        },
        false,
    );
    let expected = role_table_for(0xffe5_3935, "scheme-vibrant");
    assert_eq!(*source.scheme(), expected);
    assert_eq!(
        source.theme().color(Role::Primary),
        Color::from_rgb(expected["primary"][0])
    );
    // A seed that is not #rrggbb leaves the scheme.
    source.set_settings(
        ShellSettings {
            seed_color: "red".to_owned(),
            color_scheme: "scheme-vibrant".to_owned(),
            ..settings()
        },
        ms(1000.0),
    );
    source.advance(ms(1050.0));
    assert_eq!(source.generated(), 2);
    assert_eq!(*source.scheme(), expected);
    assert_eq!(source_color_of_seed("#6750A4"), Some(0xff67_50a4));
    assert_eq!(source_color_of_seed("#6750A"), None);
    assert_eq!(source_color_of_seed("6750A4"), None);
    assert_eq!(source_color_of_seed("#6750G4"), None);
}

#[test]
fn the_wallpaper_image_gives_its_source_colour() {
    let (red, transparent, missing) = fixtures("wallpaper-image");
    // An image of one opaque colour quantises to that colour, which the scoring keeps.
    assert_eq!(source_color_of_image(&red), Ok(0xffe5_3935));
    // No opaque pixel: the score's fallback colour, Google blue #4285f4.
    assert_eq!(source_color_of_image(&transparent), Ok(0xff42_85f4));
    assert!(source_color_of_image(&missing).is_err());

    let mut source = ThemeSource::with_settings(
        ShellSettings {
            wallpaper: red.display().to_string(),
            ..settings()
        },
        false,
    );
    assert_eq!(
        *source.scheme(),
        role_table_for(0xffe5_3935, "scheme-tonal-spot")
    );
    // An unreadable image leaves the scheme.
    source.set_settings(
        ShellSettings {
            wallpaper: missing.display().to_string(),
            ..settings()
        },
        ms(0.0),
    );
    source.advance(ms(50.0));
    assert_eq!(source.generated(), 2);
    assert_eq!(
        *source.scheme(),
        role_table_for(0xffe5_3935, "scheme-tonal-spot")
    );
}

#[test]
fn several_changes_within_50_ms_regenerate_once() {
    let (red, _, _) = fixtures("regenerate");
    let mut source = ThemeSource::with_settings(settings(), true);
    // Made: once (the shell: once, 50 ms after it was made).
    assert_eq!(source.generated(), 1);
    let mut changed = settings();
    changed.seed_color = "#E53935".to_owned();
    source.set_settings(changed.clone(), ms(1000.0));
    changed.color_scheme = "scheme-expressive".to_owned();
    source.set_settings(changed.clone(), ms(1010.0));
    changed.seed_color = "#1E88E5".to_owned();
    source.set_settings(changed.clone(), ms(1020.0));
    assert_eq!(source.deadline(), Some(ms(1070.0)));
    source.advance(ms(1069.0));
    assert_eq!(source.generated(), 1);
    assert!(source.advance(ms(1070.0)));
    assert_eq!(source.generated(), 2);
    assert_eq!(source.deadline(), None);
    assert_eq!(
        *source.scheme(),
        role_table_for(0xff1e_88e5, "scheme-expressive")
    );
    // The mode follows at once, without a generation.
    changed.dark_mode = false;
    source.set_settings(changed.clone(), ms(1100.0));
    assert_eq!(source.deadline(), None);
    assert_eq!(
        source.theme().color(Role::Primary),
        Color::from_rgb(role_table_for(0xff1e_88e5, "scheme-expressive")["primary"][1])
    );
    // The image is read on a worker; its result lands when polled (the waker wakes the loop for it).
    let (woken, wake) = channel();
    source.set_waker(Some(Arc::new(move || {
        let _ = woken.send(());
    })));
    changed.wallpaper = red.display().to_string();
    source.set_settings(changed, ms(2000.0));
    source.advance(ms(2050.0));
    assert_eq!(source.generated(), 3);
    wake.recv_timeout(Duration::from_secs(10))
        .expect("the worker's result");
    assert!(source.poll());
    assert_eq!(
        *source.scheme(),
        role_table_for(0xffe5_3935, "scheme-expressive")
    );
}

#[test]
fn theme_for_is_the_role_table_of_a_source_colour_in_a_mode() {
    let theme = theme_for(0x6750a4, "scheme-tonal-spot", true);
    for role in Role::ALL {
        let (_, [dark, _]) = BASELINE
            .iter()
            .find(|(name, _)| *name == role.name())
            .expect("a baseline role");
        assert_eq!(theme.color(role), hex(dark), "{}", role.name());
    }
    let light = theme_for(0x6750a4, "scheme-tonal-spot", false);
    assert_eq!(light.color(Role::Surface), hex("#fdf7ff"));
    assert_ne!(theme_for(0xe53935, "scheme-tonal-spot", true), theme);
}

#[test]
fn a_waker_set_while_a_worker_runs_is_called_for_it() {
    let (red, _, _) = fixtures("late-waker");
    let mut source = ThemeSource::with_settings(
        ShellSettings {
            wallpaper: red.display().to_string(),
            ..settings()
        },
        true,
    );
    // The baseline until the worker's result is taken.
    assert_eq!(source.generated(), 1);
    let (woken, wake) = channel();
    source.set_waker(Some(Arc::new(move || {
        let _ = woken.send(());
    })));
    // Called at once (the worker may have finished before there was a waker), and by the worker if it had not.
    wake.recv_timeout(Duration::from_secs(10))
        .expect("a wake-up");
    let expected = role_table_for(0xffe5_3935, "scheme-tonal-spot");
    let mut taken = source.poll();
    while *source.scheme() != expected {
        wake.recv_timeout(Duration::from_secs(10))
            .expect("the worker's wake-up");
        taken |= source.poll();
    }
    assert!(taken);
    assert_eq!(source.theme(), theme_of(&expected, true));
}

// ------------------------------------------------------------------ the shell's files

/// The private directories of one test's settings files: `$CFG`, `$STATE` and `$DEFAULTS` under the target
/// directory (never the user's), resolved without the process environment.
struct Files {
    root: PathBuf,
    config: PathBuf,
    state: PathBuf,
    defaults: PathBuf,
}

impl Files {
    fn new(name: &str) -> Files {
        let root = scratch(&format!("files-{name}"));
        let files = Files {
            config: root.join("config"),
            state: root.join("state"),
            defaults: root.join("defaults"),
            root,
        };
        for dir in [&files.config, &files.state, &files.defaults] {
            std::fs::create_dir_all(dir).expect("a settings directory");
        }
        files
    }

    /// The locations of these directories (standalone; safe mode as given).
    fn locations(&self, safe_mode: bool) -> Locations {
        let vars: Vec<(&str, OsString)> = vec![
            ("HYPERDE_CONFIG_DIR", self.config.clone().into()),
            ("HYPERDE_STATE_DIR", self.state.clone().into()),
            ("HYPERDE_DEFAULTS_DIR", self.defaults.clone().into()),
        ];
        let get = move |name: &str| {
            vars.iter()
                .find(|(var, _)| *var == name)
                .map(|(_, value)| value.clone())
        };
        Locations::from_vars(&get)
            .expect("the test's locations")
            .with_safe_mode(safe_mode)
    }

    /// The shell's files read leniently.
    fn read(&self) -> ShellFiles {
        ShellFiles::read(self.locations(false), None)
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().expect("a parent directory")).expect("the directory");
        std::fs::write(path, text).expect("the settings file");
    }

    /// `$CFG/hyper-shell.lua`.
    fn main(&self, text: &str) {
        Files::write(&self.config.join("hyper-shell.lua"), text);
    }

    /// `$CFG/hyper-shell.lua.d/<name>`.
    fn module(&self, name: &str, text: &str) {
        Files::write(&self.config.join("hyper-shell.lua.d").join(name), text);
    }

    /// `$DEFAULTS/hyper-shell.lua`.
    fn defaults(&self, text: &str) {
        Files::write(&self.defaults.join("hyper-shell.lua"), text);
    }

    /// `$STATE/hyper-shell-state.lua` holding `theme_wallpaper` (and another state key the overview ignores).
    fn state(&self, theme_wallpaper: &str) {
        Files::write(
            &self.state.join("hyper-shell-state.lua"),
            &format!(
                "-- machine-written; do not edit; settings belong in hyper-shell.lua\n\
                 return {{ version = 1, values = {{ do_not_disturb = true, theme_wallpaper = {theme_wallpaper:?} }} }}\n"
            ),
        );
    }
}

#[test]
fn the_files_give_the_theme_keys_with_their_defaults() {
    // No file at all: the shell's built-in values, no error.
    let files = Files::new("defaults");
    let read = files.read();
    assert!(
        read.snapshot().errors().is_empty(),
        "{:?}",
        read.snapshot().errors()
    );
    assert_eq!(
        read.settings(),
        ShellSettings {
            wallpaper: String::new(),
            theme_source: Some("wallpaper".to_owned()),
            theme_wallpaper: String::new(),
            seed_color: "#6750A4".to_owned(),
            dark_mode: true,
            color_scheme: "scheme-tonal-spot".to_owned(),
            draw_wallpaper: true,
            icon_theme: "Adwaita".to_owned(),
        }
    );
    assert_eq!(read.settings(), ShellSettings::default());
    // The keys other components rely on (the specification of hyper-shell.lua fixes them).
    assert_eq!(
        SHELL_KEYS,
        [
            "wallpaper",
            "draw_wallpaper",
            "seed_color",
            "dark_mode",
            "color_scheme",
            "theme_source",
            "appearance.icon_theme"
        ]
    );

    // Every theme key set, next to keys of the shell the overview does not know: those are ignored without an error
    // (the reading is lenient), nested or dotted.
    files.main(
        r##"hypershell.config{
  dark_mode = false, seed_color = "#E53935", theme_source = "accent", color_scheme = "scheme-vibrant",
  wallpaper = "/usr/share/backgrounds/example.png", draw_wallpaper = false,
  idle = { dim_ac = 120 }, screensaver = { enabled = false },
  appearance = { gtk_theme = "Example-GTK", icon_theme = "Example", font = "Sans 11" },
  ["clock.format"] = "24h",
  notifications = { show_banners = true, apps = { ["org.example.App"] = { enable = false } } },
}
assert(hypershell.get("seed_color") == "#E53935")
assert(hypershell.get("appearance.icon_theme") == "Example")
"##,
    );
    files.state("/usr/share/backgrounds/still.png");
    let read = files.read();
    assert!(
        read.snapshot().errors().is_empty(),
        "{:?}",
        read.snapshot().errors()
    );
    assert_eq!(
        read.settings(),
        ShellSettings {
            wallpaper: "/usr/share/backgrounds/example.png".to_owned(),
            theme_source: Some("accent".to_owned()),
            theme_wallpaper: "/usr/share/backgrounds/still.png".to_owned(),
            seed_color: "#E53935".to_owned(),
            dark_mode: false,
            color_scheme: "scheme-vibrant".to_owned(),
            draw_wallpaper: false,
            icon_theme: "Example".to_owned(),
        }
    );
    // The state file is read, never rewritten.
    assert_eq!(
        std::fs::read_to_string(files.state.join("hyper-shell-state.lua")).expect("the state file"),
        "-- machine-written; do not edit; settings belong in hyper-shell.lua\n\
         return { version = 1, values = { do_not_disturb = true, theme_wallpaper = \"/usr/share/backgrounds/still.png\" } }\n"
    );

    // A value of the wrong type or not one of the choices keeps the default; the error names the file and the line.
    files.main(
        "hypershell.config{ color_scheme = \"scheme-unknown\", draw_wallpaper = 0, dark_mode = false }\n",
    );
    let read = files.read();
    let errors: Vec<String> = read
        .snapshot()
        .errors()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    let main = files.config.join("hyper-shell.lua").display().to_string();
    assert!(
        errors
            .iter()
            .all(|e| e.starts_with(&format!("{main}:1: error setting "))),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("'color_scheme'")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("'draw_wallpaper'")),
        "{errors:?}"
    );
    let settings = read.settings();
    assert_eq!(settings.color_scheme, "scheme-tonal-spot");
    assert!(settings.draw_wallpaper);
    assert!(!settings.dark_mode);
}

#[test]
fn the_files_layer_as_every_settings_file_does() {
    // Priority, highest first: the main file, the modules (the earlier name wins), the packaged defaults, the
    // built-ins.
    let files = Files::new("layers");
    files.defaults(
        "hypershell.config{ seed_color = \"#111111\", dark_mode = false, color_scheme = \"scheme-content\", \
         appearance = { icon_theme = \"Packaged\" } }\n",
    );
    files.module(
        "99-late.lua",
        "hypershell.config{ seed_color = \"#999999\", color_scheme = \"scheme-rainbow\" }\n",
    );
    files.module(
        "00-early.lua",
        "hypershell.config{ seed_color = \"#000000\" }\n",
    );
    files.main("hypershell.config{ dark_mode = true }\n");
    let read = files.read();
    assert!(
        read.snapshot().errors().is_empty(),
        "{:?}",
        read.snapshot().errors()
    );
    let settings = read.settings();
    // 00- beats 99-, which beats the defaults.
    assert_eq!(settings.seed_color, "#000000");
    // Only 99- and the defaults set it: 99- wins.
    assert_eq!(settings.color_scheme, "scheme-rainbow");
    // The main file beats the defaults.
    assert!(settings.dark_mode);
    // Only the defaults set it.
    assert_eq!(settings.icon_theme, "Packaged");

    // Safe mode: the user's files are not read, the packaged defaults are.
    let safe = ShellFiles::read(files.locations(true), None).settings();
    assert_eq!(safe.seed_color, "#111111");
    assert!(!safe.dark_mode);
    assert_eq!(safe.color_scheme, "scheme-content");

    // `$HYPER_SHELL_CONFIG` names another main file, with its modules in FILE.d; the defaults still apply.
    assert_eq!(shell_override_from(None), None);
    assert_eq!(shell_override_from(Some(OsString::new())), None);
    let other = files.root.join("elsewhere").join("theme.lua");
    assert_eq!(
        shell_override_from(Some(other.clone().into_os_string())),
        Some(other.clone())
    );
    Files::write(&other, "hypershell.config{ seed_color = \"#ABCDEF\" }\n");
    Files::write(
        &files
            .root
            .join("elsewhere")
            .join("theme.lua.d")
            .join("10-x.lua"),
        "hypershell.config{ wallpaper = \"/usr/share/backgrounds/other.png\" }\n",
    );
    let overridden = ShellFiles::read(files.locations(false), Some(other)).settings();
    assert_eq!(overridden.seed_color, "#ABCDEF");
    assert_eq!(overridden.wallpaper, "/usr/share/backgrounds/other.png");
    // $CFG's own files are replaced: its main file and modules are not read.
    assert!(!overridden.dark_mode);
    assert_eq!(overridden.color_scheme, "scheme-content");
}

#[test]
fn a_failing_file_keeps_its_last_good_values() {
    let files = Files::new("failing");
    files.main("hypershell.config{ seed_color = \"#1E88E5\" }\n");
    let mut read = files.read();
    assert_eq!(read.settings().seed_color, "#1E88E5");
    // A syntax error: the file keeps the values of its last good evaluation, the error is reported.
    files.main("hypershell.config{ seed_color = \"#E53935\"\n");
    read.reload();
    assert_eq!(read.settings().seed_color, "#1E88E5");
    assert!(!read.snapshot().errors().is_empty());
    // A runtime error at the start without an earlier generation: the file is skipped, the defaults apply.
    files.main("error(\"broken\")\nhypershell.config{ seed_color = \"#E53935\" }\n");
    let fresh = files.read();
    assert_eq!(fresh.settings().seed_color, "#6750A4");
    assert!(!fresh.snapshot().errors().is_empty());
    // A corrupt state file: the state's built-ins (no image taken).
    files.main("hypershell.config{ theme_source = \"wallpaper\" }\n");
    Files::write(&files.state.join("hyper-shell-state.lua"), "return {\n");
    assert_eq!(files.read().settings().theme_wallpaper, "");
}

#[test]
fn the_palette_follows_theme_source_and_theme_wallpaper_as_the_shell_does() {
    // Expected colours as in the tests above: the one-colour image gives #e53935, the transparent one Google blue
    // #4285f4 (Material Color Utilities' scoring), a seed gives its own scheme.
    let (red, transparent, _) = fixtures("theme-source");
    let red_scheme = role_table_for(0xffe5_3935, "scheme-tonal-spot");
    let files = Files::new("theme-source");

    // The built-in values: the source is the wallpaper, no image taken yet, so the seed's scheme.
    let defaults = files.read().settings();
    assert_eq!(defaults.theme_source.as_deref(), Some("wallpaper"));
    assert_eq!(defaults.theme_wallpaper, "");
    assert_eq!(defaults.palette_image(), None);
    assert_eq!(
        *ThemeSource::from_files(files.read(), false).scheme(),
        role_table_for(0xff67_50a4, "scheme-tonal-spot")
    );

    // A video plays: `wallpaper` names the video's stand-in, the state file's `theme_wallpaper` still the still image
    // the colours came from, which wins.
    files.main(&format!(
        "hypershell.config{{ wallpaper = {:?} }}\n",
        transparent.display().to_string()
    ));
    files.state(&red.display().to_string());
    let read = files.read().settings();
    assert_eq!(
        read.palette_image(),
        Some(red.display().to_string().as_str())
    );
    let mut source = ThemeSource::from_files(files.read(), false);
    assert_eq!(*source.scheme(), red_scheme);
    // The wallpaper changing again leaves the palette's sources alone: no regeneration is scheduled.
    files.main("hypershell.config{ wallpaper = \"\" }\n");
    source.reload_at(ms(1000.0));
    assert_eq!(source.settings().wallpaper, "");
    assert_eq!(source.deadline(), None);
    assert_eq!(*source.scheme(), red_scheme);

    // The accent: the seed's scheme whatever image is set.
    files.main("hypershell.config{ theme_source = \"accent\", seed_color = \"#1E88E5\" }\n");
    source.reload_at(ms(2000.0));
    assert_eq!(source.settings().palette_image(), None);
    assert_eq!(source.deadline(), Some(ms(2050.0)));
    source.advance(ms(2050.0));
    assert_eq!(
        *source.scheme(),
        role_table_for(0xff1e_88e5, "scheme-tonal-spot")
    );

    // A value that is not one of the choices stays at the default, the wallpaper.
    files.main("hypershell.config{ theme_source = \"bogus\" }\n");
    assert_eq!(
        files.read().settings().theme_source.as_deref(),
        Some("wallpaper")
    );

    // An older shell's push, without `theme_source`: the colours come from `wallpaper`, as they did there.
    let older = ShellTheme {
        wallpaper: red.display().to_string(),
        theme_source: None,
        theme_wallpaper: String::new(),
        ..ShellTheme::default()
    };
    let older = ShellSettings::from(older);
    assert_eq!(
        older.palette_image(),
        Some(red.display().to_string().as_str())
    );
    assert_eq!(
        *ThemeSource::with_settings(older, false).scheme(),
        red_scheme
    );
}

#[test]
fn the_push_replaces_the_files_until_the_shell_goes() {
    let files = Files::new("push");
    files.main("hypershell.config{ seed_color = \"#E53935\", dark_mode = false }\n");
    let mut source = ThemeSource::from_files(files.read(), false);
    assert!(source.reads_files());
    assert!(!source.is_pushed());
    let watched = source.watch_set().expect("the files are watched");
    assert_eq!(watched.main, files.config.join("hyper-shell.lua"));
    assert_eq!(watched.module_dir, files.config.join("hyper-shell.lua.d"));
    assert!(
        watched
            .extra_files
            .contains(&files.state.join("hyper-shell-state.lua"))
    );
    assert!(
        watched
            .defaults
            .contains(&files.defaults.join("hyper-shell.lua"))
    );
    assert_eq!(
        *source.scheme(),
        role_table_for(0xffe5_3935, "scheme-tonal-spot")
    );

    // The shell's theme replaces the files: the mode at once, the colours after the 50 ms debounce.
    let pushed = ShellTheme {
        seed_color: "#1E88E5".to_owned(),
        dark_mode: true,
        icon_theme: "Example".to_owned(),
        ..ShellTheme::default()
    };
    source.set_pushed(pushed.clone(), ms(1000.0));
    assert!(source.is_pushed());
    assert_eq!(source.settings(), &ShellSettings::from(pushed.clone()));
    assert_eq!(ShellTheme::from(source.settings().clone()), pushed);
    assert_eq!(source.watch_set(), None);
    assert_eq!(source.deadline(), Some(ms(1050.0)));
    source.advance(ms(1050.0));
    let blue = role_table_for(0xff1e_88e5, "scheme-tonal-spot");
    assert_eq!(*source.scheme(), blue);
    assert_eq!(source.theme(), theme_of(&blue, true));

    // While it lasts, a change of the files is not read.
    files.main("hypershell.config{ seed_color = \"#43A047\", dark_mode = false }\n");
    source.reload_at(ms(2000.0));
    source.reload();
    assert_eq!(source.settings().seed_color, "#1E88E5");
    assert_eq!(source.deadline(), None);

    // The shell went: the files are read anew (their change included) and watched again.
    source.end_push(ms(3000.0));
    assert!(!source.is_pushed());
    assert_eq!(source.settings().seed_color, "#43A047");
    assert!(!source.settings().dark_mode);
    assert!(source.watch_set().is_some());
    source.advance(ms(3050.0));
    assert_eq!(
        *source.scheme(),
        role_table_for(0xff43_a047, "scheme-tonal-spot")
    );

    // Settings given directly come back as given; nothing is read or watched.
    let mut given = ThemeSource::with_settings(settings(), false);
    assert!(!given.reads_files());
    assert_eq!(given.watch_set(), None);
    given.set_pushed(pushed, ms(0.0));
    given.end_push(ms(10.0));
    assert_eq!(given.settings(), &settings());

    // With an embedded shell nothing is read until the shell goes without a push.
    let waiting = ThemeSource::for_shell();
    assert!(waiting.reads_files());
    assert!(waiting.files().is_none());
    assert_eq!(waiting.watch_set(), None);
    assert_eq!(waiting.settings(), &ShellSettings::default());
}

// ------------------------------------------------------------------ the overview's manager

/// Sets the overview's manager with the shell's files of `files` (no compositor: the watcher is polled by hand and
/// the shell's going is handled at once) and fixture icon directories under the target directory.
fn set_manager(files: &Files) {
    let icons = files.root.join("icons");
    std::fs::create_dir_all(&icons).expect("the icon directory");
    let mgr = OverviewManager::create_with(
        ThemeSource::from_files(files.read(), false),
        FontMeasurer::with_dirs(&[]),
        AppIdentities::with_dirs(&[], &[icons]),
    );
    mgr.watch_shell_files();
    G_OVERVIEW_MANAGER.set(mgr);
}

/// Tears down what a test of the manager set up on this thread.
fn teardown() {
    stop_shell();
    G_OVERVIEW_MANAGER.reset();
    reset_bus();
}

/// Polls the manager's watcher until it read the files (the watcher's debounce is 150 ms).
fn wait_for_reading(mgr: &OverviewManager) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if mgr.poll_shell_files(Instant::now()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn the_manager_follows_a_watched_change_of_the_files() {
    let files = Files::new("watched");
    files.main(
        "hypershell.config{ dark_mode = false, appearance = { icon_theme = \"Example\" } }\n",
    );
    set_manager(&files);
    let mgr = G_OVERVIEW_MANAGER.pin();
    assert!(mgr.watches_shell_files());
    assert!(!mgr.theme.borrow().settings().dark_mode);
    // Nothing changed: nothing is read.
    assert!(!mgr.poll_shell_files(Instant::now()));

    // A save of the main file is read after the watcher's debounce: the mode follows at once, the icon theme of the
    // app identities too.
    files.main(
        "hypershell.config{ dark_mode = true, seed_color = \"#1E88E5\", appearance = { icon_theme = \"Other\" } }\n",
    );
    assert!(
        wait_for_reading(&mgr),
        "the change of hyper-shell.lua was read"
    );
    assert!(mgr.theme.borrow().settings().dark_mode);
    assert_eq!(mgr.theme.borrow().settings().icon_theme, "Other");
    assert_eq!(mgr.apps.borrow().icon_theme(), "Other");
    // A changed seed (re)starts the 50 ms regenerate timer.
    assert!(mgr.theme.borrow().deadline().is_some());

    // A new module, and the state file the shell writes.
    files.module(
        "10-mode.lua",
        "hypershell.config{ color_scheme = \"scheme-expressive\" }\n",
    );
    assert!(wait_for_reading(&mgr), "the new module was read");
    assert_eq!(
        mgr.theme.borrow().settings().color_scheme,
        "scheme-expressive"
    );
    files.state("/usr/share/backgrounds/still.png");
    assert!(wait_for_reading(&mgr), "the state file was read");
    assert_eq!(
        mgr.theme.borrow().settings().theme_wallpaper,
        "/usr/share/backgrounds/still.png"
    );

    // An unrelated file in the same directory never wakes it.
    Files::write(
        &files.config.join("hyperwm.lua"),
        "-- not the shell's file\n",
    );
    Files::write(&files.state.join("other-state.lua"), "return {}\n");
    std::thread::sleep(Duration::from_millis(400));
    assert!(!mgr.poll_shell_files(Instant::now()));
    drop(mgr);
    teardown();
}

#[test]
fn the_shell_hands_its_theme_over_through_the_host() {
    let files = Files::new("host-push");
    files.main("hypershell.config{ seed_color = \"#E53935\", dark_mode = false }\n");
    set_manager(&files);
    let pushed = ShellTheme {
        seed_color: "#1E88E5".to_owned(),
        dark_mode: true,
        icon_theme: "Example".to_owned(),
        ..ShellTheme::default()
    };
    let answers: Rc<RefCell<Vec<Result<(), HostError>>>> = Rc::new(RefCell::new(Vec::new()));
    let hooks = Hooks {
        on_registered: Some(Box::new({
            let pushed = pushed.clone();
            let answers = answers.clone();
            move |_, host, _| {
                answers
                    .borrow_mut()
                    .push(host.set_shell_theme(pushed.clone()))
            }
        })),
        ..Hooks::default()
    };
    let log = new_log();
    start_shell(factory(&log, hooks), default_policy());
    assert_eq!(*answers.borrow(), vec![Ok(())]);
    assert_eq!(pushed_shell_theme(), Some(pushed.clone()));
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let theme = mgr.theme.borrow();
        assert!(theme.is_pushed());
        assert_eq!(ShellTheme::from(theme.settings().clone()), pushed);
        drop(theme);
        // The files are no longer watched; the icon theme follows the push.
        assert!(!mgr.watches_shell_files());
        assert_eq!(mgr.apps.borrow().icon_theme(), "Example");
        // The colours after the 50 ms debounce.
        let at = mgr.theme.borrow().deadline().expect("the regenerate timer");
        mgr.theme.borrow_mut().advance(at);
        assert_eq!(
            *mgr.theme.borrow().scheme(),
            role_table_for(0xff1e_88e5, "scheme-tonal-spot")
        );
    }

    // A change: the overview follows it; the same values again change nothing.
    let host = log.borrow().host();
    let light = ShellTheme {
        dark_mode: false,
        ..pushed.clone()
    };
    assert_eq!(host.set_shell_theme(light.clone()), Ok(()));
    assert!(!G_OVERVIEW_MANAGER.pin().theme.borrow().settings().dark_mode);
    assert_eq!(host.set_shell_theme(light.clone()), Ok(()));
    assert_eq!(G_OVERVIEW_MANAGER.pin().theme.borrow().deadline(), None);
    assert_eq!(pushed_shell_theme(), Some(light));

    // A change of the files meanwhile is not read.
    files.main("hypershell.config{ seed_color = \"#43A047\", dark_mode = true }\n");
    assert!(!G_OVERVIEW_MANAGER.pin().poll_shell_files(Instant::now()));

    // The shell goes: its theme goes with it, the overview reads the files anew and watches them again.
    stop_shell();
    assert_eq!(pushed_shell_theme(), None);
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        assert!(!mgr.theme.borrow().is_pushed());
        assert_eq!(mgr.theme.borrow().settings().seed_color, "#43A047");
        assert!(mgr.theme.borrow().settings().dark_mode);
        assert_eq!(mgr.theme.borrow().settings().icon_theme, "Adwaita");
        assert_eq!(mgr.apps.borrow().icon_theme(), "Adwaita");
        assert!(mgr.watches_shell_files());
    }
    teardown();
}

#[test]
fn an_embedded_overview_reads_the_files_only_without_a_push() {
    let env = lua_env::LuaEnv::empty("overview-theme-embedded");
    env.write_config_file(
        "hyper-shell.lua",
        "hypershell.config{ seed_color = \"#E53935\", dark_mode = false }\n",
    );
    G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
        ThemeSource::for_shell(),
        FontMeasurer::with_dirs(&[]),
        AppIdentities::with_dirs(&[], &[]),
    ));
    // A shell of this contract that hands nothing over yet: the defaults, nothing read.
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        assert!(mgr.theme.borrow().files().is_none());
        assert_eq!(mgr.theme.borrow().settings(), &ShellSettings::default());
        assert!(!mgr.watches_shell_files());
    }
    // It goes: the files of the environment are read and watched.
    stop_shell();
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        assert!(mgr.theme.borrow().files().is_some());
        assert_eq!(mgr.theme.borrow().settings().seed_color, "#E53935");
        assert!(!mgr.theme.borrow().settings().dark_mode);
        mgr.watch_shell_files();
        assert!(mgr.watches_shell_files());
    }
    G_OVERVIEW_MANAGER.reset();

    // A shell built before contract 1.10 never hands its theme over: the files are read as soon as it registered.
    G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
        ThemeSource::for_shell(),
        FontMeasurer::with_dirs(&[]),
        AppIdentities::with_dirs(&[], &[]),
    ));
    let hooks = Hooks {
        on_registration: Some(Box::new(|_, registration| {
            registration.contract = ContractVersion { major: 1, minor: 9 };
        })),
        ..Hooks::default()
    };
    let log = new_log();
    start_shell(factory(&log, hooks), default_policy());
    assert_eq!(log.borrow().entries, vec!["created 0", "registered 0"]);
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        assert_eq!(mgr.theme.borrow().settings().seed_color, "#E53935");
        assert!(mgr.watches_shell_files());
    }
    teardown();
    drop(env);
}

#[test]
fn set_shell_theme_needs_an_embedded_shell() {
    assert!(matches!(
        EmbedHost::default().set_shell_theme(ShellTheme::default()),
        Err(HostError::Failed(_))
    ));
    assert_eq!(pushed_shell_theme(), None);
    // Without an overview the host keeps the theme for the overview made later.
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();
    let theme = ShellTheme {
        seed_color: "#1E88E5".to_owned(),
        ..ShellTheme::default()
    };
    assert_eq!(host.set_shell_theme(theme.clone()), Ok(()));
    assert_eq!(pushed_shell_theme(), Some(theme));
    teardown();
}

// ------------------------------------------------------------------ the cursor sync

/// The cursor keys of `org.gnome.desktop.interface` (GNOME's schema has these names and types).
const INTERFACE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<schemalist>
  <schema id="org.gnome.desktop.interface" path="/org/gnome/desktop/interface/">
    <key name="cursor-theme" type="s"><default>'Adwaita'</default></key>
    <key name="cursor-size" type="i"><default>24</default></key>
  </schema>
</schemalist>
"#;

#[test]
fn the_cursor_sync_writes_only_the_keys_that_differ() {
    use hypertk_dconf::Variant;

    let Some(env) = dconf_env::DconfEnv::start("cursor-sync") else {
        return;
    };
    let dir = scratch("cursor-sync-schema");
    std::fs::write(
        dir.join("org.gnome.desktop.interface.gschema.xml"),
        INTERFACE_XML,
    )
    .expect("the schema");
    let compiled = hypertk_dconf::schema::compile_dir(&dir).expect("the schema compiles");
    std::fs::write(dir.join("gschemas.compiled"), compiled).expect("gschemas.compiled");
    let schemas = hypertk_dconf::SchemaSource::from_dirs(vec![dir]);
    let theme_key = "/org/gnome/desktop/interface/cursor-theme";
    let size_key = "/org/gnome/desktop/interface/cursor-size";
    let observer = env.client();
    observer.watch("/org/gnome/desktop/interface/");
    let changes = |wait: Duration| {
        let deadline = Instant::now() + wait;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            seen.extend(observer.dispatch());
            std::thread::sleep(Duration::from_millis(20));
        }
        seen
    };

    write_gnome_interface_with(
        &schemas,
        env.options(),
        &[
            ("cursor-theme", Variant::String("example".to_owned())),
            ("cursor-size", Variant::Int32(32)),
            // A key the schema lacks is skipped.
            ("cursor-blink", Variant::Boolean(false)),
        ],
    );
    assert_eq!(
        observer.read(theme_key),
        Some(Variant::String("example".to_owned()))
    );
    assert_eq!(observer.read(size_key), Some(Variant::Int32(32)));
    assert_eq!(
        observer.read("/org/gnome/desktop/interface/cursor-blink"),
        None
    );
    // One change set: one notification.
    assert_eq!(changes(Duration::from_millis(500)).len(), 1);

    // The same values again: nothing is written, nobody is notified.
    write_gnome_interface_with(
        &schemas,
        env.options(),
        &[
            ("cursor-theme", Variant::String("example".to_owned())),
            ("cursor-size", Variant::Int32(32)),
        ],
    );
    assert!(changes(Duration::from_millis(500)).is_empty());

    // Only the size differs: only the size is written.
    write_gnome_interface_with(
        &schemas,
        env.options(),
        &[
            ("cursor-theme", Variant::String("example".to_owned())),
            ("cursor-size", Variant::Int32(48)),
        ],
    );
    assert_eq!(observer.read(size_key), Some(Variant::Int32(48)));
    let seen = changes(Duration::from_millis(500));
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(
        seen[0]
            .full_paths()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec![size_key]
    );
}
