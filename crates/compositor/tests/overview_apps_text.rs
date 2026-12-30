// HyperWM: the tests of the overview's app identities and text measurer (crates/compositor/src/overview/apps.rs and
// text.rs). `ids_are_file_ids_without_desktop` and `lookups_follow_quickshells_rules` port hyper-shell's
// crates/hyper-shell/src/services/desktop_entries.rs tests (Apache-2.0, commit fd0c645) under their names, with their
// fixtures and expected values (see LICENSES/Apache-2.0.txt and NOTICE); the rest are HyperWM's own: the identity of a
// window's class as the shell's miniatures took it (name, else the class, else "Window"; the icon name, else ""), the
// icon theme lookup and the measurements of HyperTK's `Text` item (the advances; a line `ceil(ascent + descent)` high
// with both truncated to 1/64 px, the baseline `ascent` below its top), on fixture desktop files, icon themes and
// fonts written under the target directory, never the system's.
//
// The shell's entries were Quickshell's `DesktopEntries` with props and a change signal; here they are a plain
// list the scan (or the test) replaces, so `scanned` and `changed` have no counterpart.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14. The carousel's scene test
// `miniatures_show_the_theme_icon_or_the_letter_tile` is removed with the miniatures (section 14); its counterpart is
// `the_window_chip_shows_the_theme_icon_or_the_letter_tile` (the selected cover's chip: the app's theme icon, else the
// shell's letter tile, its name measured with the fixture font on the compositor's measurer).

use std::path::{Path, PathBuf};

use hyperwm_compositor::overview::apps::{AppEntry, AppIdentities};
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_overview::covers::CoverPose;
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::model::desks::Window;
use hyperwm_overview::model::entries::{WindowEntry, empty_desk};
use hyperwm_overview::overview::{CoverState, Overview, Phase, RowState};
use hyperwm_overview::rows::RowPlace;
use hyperwm_overview::scene::build::{SceneContext, build};
use hyperwm_overview::scene::chrome::{CLEAR_ALL_LABEL, clear_all_size};
use hyperwm_overview::scene::icon::{AppIdentity, AppLookup};
use hyperwm_overview::scene::text::{FontWeight, TextMeasurer, TextStyle};
use hyperwm_overview::scene::theme::{Color, Role, Theme};
use hyperwm_overview::scene::{Primitive, Transform};

/// A private directory of this test under the target directory, emptied.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("overview-apps-text")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the test's directory");
    dir
}

/// The applications directory the fixtures' paths name (never read).
fn applications() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("overview-apps-text/applications")
}

fn entry_from(file_id: &str, text: &str) -> AppEntry {
    AppEntry::parse(file_id, text, &applications(), None).expect("the test's desktop file parses")
}

fn fixtures() -> Vec<AppEntry> {
    vec![
        entry_from(
            "org.mozilla.firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=Firefox\nIcon=firefox\nExec=firefox %u\n\
             StartupWMClass=firefox\nCategories=Network;WebBrowser;\n",
        ),
        entry_from(
            "org.gnome.Nautilus.desktop",
            "[Desktop Entry]\nType=Application\nName=Files\nIcon=org.gnome.Nautilus\n\
             Exec=nautilus --new-window %U\nCategories=GNOME;Utility;FileManager;\n",
        ),
        entry_from(
            "kde-konsole.desktop",
            "[Desktop Entry]\nType=Application\nName=Konsole\nExec=konsole\nStartupWMClass=Konsole\n",
        ),
        // NoDisplay: for windows' icons only.
        entry_from(
            "steam-icons.desktop",
            "[Desktop Entry]\nType=Application\nName=Steam icons\nNoDisplay=true\nStartupWMClass=steam_app_1\n",
        ),
        entry_from(
            "gone.desktop",
            "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\nHidden=true\n",
        ),
        entry_from(
            "docs.desktop",
            "[Desktop Entry]\nType=Link\nName=Docs\nURL=https://example.org/\n",
        ),
    ]
}

#[test]
fn ids_are_file_ids_without_desktop() {
    let entries = fixtures();
    let ids: Vec<&str> = entries.iter().map(AppEntry::id).collect();
    assert_eq!(
        ids,
        [
            "org.mozilla.firefox",
            "org.gnome.Nautilus",
            "kde-konsole",
            "steam-icons",
            "gone",
            "docs"
        ]
    );
    assert_eq!(entries[0].name(), "Firefox");
    assert_eq!(entries[0].icon(), "firefox");
    assert_eq!(entries[0].exec_string(), "firefox %u");
    assert_eq!(entries[0].startup_class(), "firefox");
    assert_eq!(entries[0].categories(), ["Network", "WebBrowser"]);
    // command: Exec expanded without files or URLs (the argument holding only %u/%U goes).
    assert_eq!(entries[0].command(), ["firefox"]);
    assert_eq!(entries[1].command(), ["nautilus", "--new-window"]);
    assert_eq!(entries[3].command(), Vec::<String>::new());
}

#[test]
fn lookups_follow_quickshells_rules() {
    let mut entries = AppIdentities::with_dirs(&[], &[]);
    assert!(entries.entries().is_empty());
    entries.set_entries(fixtures());
    // applications: type Application, neither Hidden nor NoDisplay.
    let applications: Vec<&str> = entries.applications().iter().map(AppEntry::id).collect();
    assert_eq!(
        applications,
        ["org.mozilla.firefox", "org.gnome.Nautilus", "kde-konsole"]
    );
    // byId: exact, then ignoring case; NoDisplay entries are found.
    assert_eq!(entries.by_id("org.gnome.Nautilus").unwrap().name(), "Files");
    assert_eq!(entries.by_id("ORG.GNOME.NAUTILUS").unwrap().name(), "Files");
    assert_eq!(entries.by_id("steam-icons").unwrap().name(), "Steam icons");
    assert!(entries.by_id("nautilus").is_none());
    // heuristicLookup: byId, then StartupWMClass exactly, then ignoring case.
    assert_eq!(
        entries.heuristic_lookup("firefox").unwrap().id(),
        "org.mozilla.firefox"
    );
    assert_eq!(
        entries.heuristic_lookup("Konsole").unwrap().id(),
        "kde-konsole"
    );
    assert_eq!(
        entries.heuristic_lookup("konsole").unwrap().id(),
        "kde-konsole"
    );
    assert_eq!(
        entries.heuristic_lookup("steam_app_1").unwrap().id(),
        "steam-icons"
    );
    assert!(entries.heuristic_lookup("unknown").is_none());
    // As Quickshell compares, "" equals an absent StartupWMClass (HomeItems.entryOf never asks for "").
    assert_eq!(entries.heuristic_lookup("").unwrap().startup_class(), "");
}

#[test]
fn a_windows_identity_is_its_entry_else_its_class_else_window() {
    let mut entries = AppIdentities::with_dirs(&[], &[]);
    entries.set_entries(fixtures());
    let identity = |name: &str, icon: &str| AppIdentity {
        name: name.to_owned(),
        icon: icon.to_owned(),
    };
    // The entry with that id, that id ignoring case, then by StartupWMClass.
    assert_eq!(
        entries.identity("org.mozilla.firefox"),
        identity("Firefox", "firefox")
    );
    assert_eq!(
        entries.identity("ORG.MOZILLA.FIREFOX"),
        identity("Firefox", "firefox")
    );
    assert_eq!(entries.identity("firefox"), identity("Firefox", "firefox"));
    assert_eq!(entries.identity("KONSOLE"), identity("Konsole", ""));
    // No entry: the class names it, the letter tile draws it.
    assert_eq!(
        entries.identity("org.example.App"),
        identity("org.example.App", "")
    );
    // No class: "Window" (an empty class is not looked up).
    assert_eq!(entries.identity(""), identity("Window", ""));
}

#[test]
fn the_catalog_is_scanned_from_its_directories() {
    let root = scratch("catalog");
    let user = root.join("user/applications");
    let system = root.join("system/applications");
    std::fs::create_dir_all(&user).expect("the user's applications");
    std::fs::create_dir_all(system.join("kde")).expect("the system's applications");
    std::fs::write(
        system.join("org.example.Editor.desktop"),
        "[Desktop Entry]\nType=Application\nName=Editor\nIcon=accessories-text-editor\nExec=editor\n",
    )
    .expect("an entry");
    std::fs::write(
        system.join("kde/konsole.desktop"),
        "[Desktop Entry]\nType=Application\nName=Konsole\nExec=konsole\nStartupWMClass=konsole\n",
    )
    .expect("a nested entry");
    // The user's file of the same id comes first; a hidden one is left out.
    std::fs::write(
        user.join("org.example.Editor.desktop"),
        "[Desktop Entry]\nType=Application\nName=My editor\nIcon=editor\nExec=editor\n",
    )
    .expect("the user's entry");
    std::fs::write(
        user.join("hidden.desktop"),
        "[Desktop Entry]\nType=Application\nName=Hidden\nExec=hidden\nHidden=true\n",
    )
    .expect("a hidden entry");
    let mut entries = AppIdentities::with_dirs(&[user.clone(), system], &[]);
    assert_eq!(entries.identity("org.example.Editor").name, "My editor");
    // Nested directories give ids joined with '-'.
    assert_eq!(entries.identity("kde-konsole").name, "Konsole");
    assert_eq!(entries.identity("konsole").name, "Konsole");
    assert!(entries.by_id("hidden").is_none());
    // A new file shows after a rescan.
    std::fs::write(
        user.join("org.example.Viewer.desktop"),
        "[Desktop Entry]\nType=Application\nName=Viewer\nExec=viewer\n",
    )
    .expect("a new entry");
    assert_eq!(
        entries.identity("org.example.Viewer").name,
        "org.example.Viewer"
    );
    entries.rescan();
    assert_eq!(entries.identity("org.example.Viewer").name, "Viewer");
}

#[test]
fn icons_are_found_in_the_theme_or_at_their_path() {
    let root = scratch("icons");
    let theme = root.join("icons/hicolor");
    std::fs::create_dir_all(theme.join("48x48/apps")).expect("the theme's directory");
    std::fs::create_dir_all(theme.join("scalable/apps")).expect("the theme's scalable directory");
    std::fs::write(
        theme.join("index.theme"),
        "[Icon Theme]\nName=Hicolor\nDirectories=48x48/apps,scalable/apps\n\n\
         [48x48/apps]\nSize=48\nType=Fixed\n\n[scalable/apps]\nSize=48\nMinSize=8\nMaxSize=512\nType=Scalable\n",
    )
    .expect("index.theme");
    let png = theme.join("48x48/apps/firefox.png");
    std::fs::write(&png, b"not decoded by the lookup").expect("firefox.png");
    let svg = theme.join("scalable/apps/editor.svg");
    std::fs::write(&svg, b"<svg/>").expect("editor.svg");
    let entries = AppIdentities::with_dirs(&[], &[root.join("icons")]);
    assert_eq!(entries.icon_file("firefox", 48.0, 1.0), Some(png.clone()));
    // A header's 18 dp icon: the closest size the theme has.
    assert_eq!(entries.icon_file("firefox", 18.0, 1.0), Some(png.clone()));
    assert_eq!(entries.icon_file("editor", 18.0, 2.0), Some(svg));
    assert_eq!(entries.icon_file("missing", 48.0, 1.0), None);
    assert_eq!(entries.icon_file("", 48.0, 1.0), None);
    // An absolute path is that file, if it is there.
    let path = png.display().to_string();
    assert_eq!(entries.icon_file(&path, 48.0, 1.0), Some(png));
    let gone = root.join("gone.png").display().to_string();
    assert_eq!(entries.icon_file(&gone, 48.0, 1.0), None);
}

/// A minimal TrueType font: `family`, 1000 units per em, ascender 800 and descender −200, ASCII from the space to `~`
/// mapped to empty glyphs of `advance` units each.
fn font(family: &str, advance: u16) -> Vec<u8> {
    fn u16s(out: &mut Vec<u8>, values: &[u16]) {
        for value in values {
            out.extend_from_slice(&value.to_be_bytes());
        }
    }
    let glyphs: u16 = 96;
    let mut head = Vec::new();
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    head.extend_from_slice(&0u32.to_be_bytes());
    head.extend_from_slice(&0x5f0f_3cf5u32.to_be_bytes());
    u16s(&mut head, &[0x000b, 1000]);
    head.extend_from_slice(&[0; 16]);
    u16s(
        &mut head,
        &[0, (-200i16) as u16, advance, 800, 0, 8, 2, 0, 0],
    );
    let mut hhea = Vec::new();
    hhea.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    u16s(
        &mut hhea,
        &[
            800,
            (-200i16) as u16,
            0,
            advance,
            0,
            0,
            advance,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            glyphs,
        ],
    );
    let mut maxp = Vec::new();
    maxp.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    u16s(&mut maxp, &[glyphs, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut hmtx = Vec::new();
    for _ in 0..glyphs {
        u16s(&mut hmtx, &[advance, 0]);
    }
    // cmap: one Windows Unicode BMP subtable, format 4, 0x20..=0x7e → glyphs 1..=95.
    let mut cmap = Vec::new();
    u16s(&mut cmap, &[0, 1, 3, 1]);
    cmap.extend_from_slice(&12u32.to_be_bytes());
    u16s(
        &mut cmap,
        &[
            4,
            32,
            0,
            4,
            4,
            1,
            0,
            0x7e,
            0xffff,
            0,
            0x20,
            0xffff,
            1u16.wrapping_sub(0x20),
            1,
            0,
            0,
        ],
    );
    let loca = vec![0u8; 2 * (usize::from(glyphs) + 1)];
    let glyf = Vec::new();
    // name: the family (1), the subfamily (2) and the PostScript name (6), Windows Unicode English.
    let strings: Vec<(u16, Vec<u8>)> = [
        (1, family.to_owned()),
        (2, "Regular".to_owned()),
        (6, family.replace(' ', "")),
    ]
    .into_iter()
    .map(|(id, text)| (id, text.encode_utf16().flat_map(u16::to_be_bytes).collect()))
    .collect();
    let mut name = Vec::new();
    u16s(
        &mut name,
        &[0, strings.len() as u16, 6 + 12 * strings.len() as u16],
    );
    let mut offset = 0u16;
    for (id, bytes) in &strings {
        u16s(&mut name, &[3, 1, 0x0409, *id, bytes.len() as u16, offset]);
        offset += bytes.len() as u16;
    }
    for (_, bytes) in &strings {
        name.extend_from_slice(bytes);
    }
    let tables: [(&[u8; 4], Vec<u8>); 8] = [
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
    ];
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    u16s(&mut out, &[tables.len() as u16, 128, 3, 0]);
    let mut data_offset = 12 + 16 * tables.len();
    let mut data = Vec::new();
    for (tag, bytes) in &tables {
        let checksum = bytes
            .chunks(4)
            .map(|chunk| {
                let mut word = [0u8; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                u32::from_be_bytes(word)
            })
            .fold(0u32, u32::wrapping_add);
        out.extend_from_slice(*tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(data_offset as u32).to_be_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        let mut padded = bytes.clone();
        while padded.len() % 4 != 0 {
            padded.push(0);
        }
        data_offset += padded.len();
        data.extend_from_slice(&padded);
    }
    out.extend_from_slice(&data);
    out
}

/// A directory holding one fixture font.
fn font_dir(root: &Path, family: &str, advance: u16) -> PathBuf {
    let dir = root.join(family.replace(' ', "-"));
    std::fs::create_dir_all(&dir).expect("the font's directory");
    std::fs::write(dir.join("font.ttf"), font(family, advance)).expect("the font");
    dir
}

/// Qt's line of a font with ascent 0.8 and descent 0.2 of `size`: both truncated to 1/64 px, `ceil` of their sum.
fn line_height(size: f64) -> f64 {
    let truncated = |value: f64| (value * 64.0).floor() / 64.0;
    (truncated(0.8 * size) + truncated(0.2 * size)).ceil()
}

fn style(pixel_size: f64, weight: FontWeight) -> TextStyle {
    TextStyle { pixel_size, weight }
}

#[test]
fn texts_are_measured_with_the_fonts_advances() {
    let root = scratch("fonts");
    let sans = font_dir(&root, "Fixture Sans", 500);
    let measurer = FontMeasurer::with_dirs(std::slice::from_ref(&sans));
    // Without Google Sans Flex the other face: 16 px × 0.5 per character.
    let metrics = measurer.measure(CLEAR_ALL_LABEL, &style(16.0, FontWeight::Medium));
    assert_eq!(metrics.width, 9.0 * 8.0);
    assert_eq!(metrics.height, line_height(16.0));
    assert_eq!(metrics.ascent, (0.8 * 16.0 * 64.0_f64).floor() / 64.0);
    // MEDIUM is drawn at wght 400: the same as normal.
    assert_eq!(
        measurer.measure(CLEAR_ALL_LABEL, &style(16.0, FontWeight::Normal)),
        metrics
    );
    assert_eq!(
        measurer.measure("", &style(16.0, FontWeight::Normal)).width,
        0.0
    );
    // Google Sans Flex when installed: 0.625 per character.
    let google = font_dir(&root, "Google Sans Flex", 625);
    let measurer = FontMeasurer::with_dirs(&[sans, google]);
    assert_eq!(
        measurer
            .measure(CLEAR_ALL_LABEL, &style(16.0, FontWeight::Medium))
            .width,
        9.0 * 10.0
    );
    // Clear all's size: the label at round(dp×14) plus dp×48, by dp×40 for a pointer (at 16/14 px per dp: 16 px).
    let profile = hyperwm_overview::profile::Profile {
        px_per_dp: 16.0 / 14.0,
        ..hyperwm_overview::profile::Profile::default()
    };
    let size = clear_all_size(&measurer, &profile);
    assert!((size.width - (90.0 + 48.0 * 16.0 / 14.0)).abs() < 1e-9);
    assert!((size.height - 40.0 * 16.0 / 14.0).abs() < 1e-9);
}

#[test]
fn a_measurer_without_fonts_measures_nothing() {
    let measurer = FontMeasurer::with_dirs(&[scratch("no-fonts")]);
    assert!(measurer.db().faces().is_empty());
    let metrics = measurer.measure(CLEAR_ALL_LABEL, &style(14.0, FontWeight::Medium));
    assert_eq!(metrics.width, 0.0);
}

/// An open overview whose middle row holds one window of class `class` (800 × 400, its face 400 × 200 under
/// translate(405, 245)), selected, with its chrome in: 1280 × 720 at 1 px per dp, the work area (7, 24, 1210, 689).
fn chip_overview(class: &str) -> Overview {
    let mut overview = Overview::new("HEADLESS-1");
    overview.profile = hyperwm_overview::profile::Profile {
        screen: Size::new(1280.0, 720.0),
        scale: 1.0,
        px_per_dp: 1.0,
        work_area: Rect::new(7.0, 24.0, 1210.0, 689.0),
        frame_radius: 10.0,
        touch_first: false,
    };
    overview.open = true;
    overview.phase = Phase::Open;
    overview.chrome = 1.0;
    overview.progress = 1.0;
    let entry = WindowEntry {
        window: Window {
            address: "a".to_owned(),
            workspace: 1,
            focus_history_id: Some(0),
            ..Window::default()
        },
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 400.0,
        app_id: class.to_owned(),
        title: "A window".to_owned(),
        buffer: Some(Size::new(800.0, 400.0)),
    };
    let mut desk = empty_desk("workspace:1", 1);
    desk.desk.windows = vec![entry.window.clone()];
    desk.windows = vec![entry];
    let mut row = RowState::new("workspace:1".to_owned(), 0, desk.clone());
    row.covers = vec![CoverState {
        address: "a".to_owned(),
        entry: 0,
        face: Size::new(400.0, 200.0),
        pose: CoverPose::default(),
        transform: Transform::translate(405.0, 245.0),
        visible: true,
    }];
    row.place = RowPlace {
        offset: 0.0,
        transform: Transform::IDENTITY,
        scale: 1.0,
        dim: 0.0,
        band: Rect::new(100.0, 50.0, 1000.0, 450.0),
        visible: true,
    };
    overview.desks = vec![desk];
    overview.rows = vec![row];
    overview.selection.row = "workspace:1".to_owned();
    overview
        .selection
        .covers
        .insert("workspace:1".to_owned(), "a".to_owned());
    overview
}

#[test]
fn the_window_chip_shows_the_theme_icon_or_the_letter_tile() {
    let root = scratch("window-chip");
    let sans = font_dir(&root, "Fixture Sans", 500);
    let measurer = FontMeasurer::with_dirs(std::slice::from_ref(&sans));
    let theme_dir = root.join("icons/hicolor");
    std::fs::create_dir_all(theme_dir.join("48x48/apps")).expect("the theme's directory");
    std::fs::write(
        theme_dir.join("index.theme"),
        "[Icon Theme]\nName=Hicolor\nDirectories=48x48/apps\n\n[48x48/apps]\nSize=48\nType=Fixed\n",
    )
    .expect("index.theme");
    let png = theme_dir.join("48x48/apps/firefox.png");
    std::fs::write(&png, b"not decoded by the lookup").expect("firefox.png");
    let mut apps = AppIdentities::with_dirs(&[], &[root.join("icons")]);
    apps.set_entries(fixtures());
    let theme = Theme::from_fn(|role| {
        let index = Role::ALL.iter().position(|r| *r == role).unwrap_or(0) as f32;
        let level = (index + 1.0) / 18.0;
        Color::new(level, level, level, 1.0)
    });
    let cx = SceneContext {
        theme: &theme,
        text: &measurer,
        apps: &apps,
    };
    // The cover's face under the work area's origin and its own translation.
    let on_face = Transform::translate(7.0, 24.0).then(Transform::translate(405.0, 245.0));

    // Firefox has a desktop entry with a theme icon: its 24 dp icon 8 dp into the chip, centred on it (the chip at
    // (8, 8), 36 dp high: 8 + centred(36, 24) = 14), the 48 px file the theme has for it.
    let scene = build(&chip_overview("org.mozilla.firefox"), &cx);
    let flats = scene.flatten();
    let icon = flats
        .iter()
        .find(|flat| matches!(flat.primitive, Primitive::Image { .. }))
        .expect("the app's icon");
    assert_eq!(
        icon.primitive,
        &Primitive::Image {
            path: png.clone(),
            dest: Rect::new(16.0, 14.0, 24.0, 24.0),
        }
    );
    assert_eq!(icon.transform, on_face);
    // The entry's name 40 dp into the chip, elided at 86 dp; the fixture font's line at 14 px is
    // ceil(11.1875 + 2.796875) = 14 high, so it stands at 8 + centred(36, 14) = 8 + 11 = 19.
    let name = flats
        .iter()
        .find_map(|flat| match flat.primitive {
            Primitive::Text(run) if run.text == "Firefox" => Some((run, flat.transform)),
            _ => None,
        })
        .expect("the app's name");
    assert_eq!(name.0.origin, Point::new(48.0, 19.0));
    assert_eq!(name.0.max_width, Some(86.0));
    assert_eq!(name.0.style, style(14.0, FontWeight::Medium));
    assert_eq!(name.1, on_face);
    // Measured by the compositor's measurer with the fixture font: 7 characters × 14 px × 0.5.
    assert_eq!(measurer.measure("Firefox", &name.0.style).width, 49.0);

    // A class without an entry: the class names it, and the letter tile draws its icon: 24 dp at (16, 14), corners
    // 0.28 of it, the tertiary container, its first letter at round(24 × 0.5) = 12 px (6 wide and 12 high with the
    // fixture font) centred: (16 + centred(24, 6), 14 + centred(24, 12)) = (25, 20).
    let scene = build(&chip_overview("org.example.App"), &cx);
    let flats = scene.flatten();
    assert!(
        !flats
            .iter()
            .any(|flat| matches!(flat.primitive, Primitive::Image { .. }))
    );
    assert!(flats.iter().any(|flat| flat.transform == on_face
        && flat.primitive
            == &Primitive::Fill {
                shape: hyperwm_overview::scene::RoundedRect::new(
                    Rect::new(16.0, 14.0, 24.0, 24.0),
                    24.0 * 0.28
                ),
                color: theme.color(Role::TertiaryContainer),
            }));
    let letter = flats
        .iter()
        .find_map(|flat| match flat.primitive {
            Primitive::Text(run) if run.text == "O" => Some(run),
            _ => None,
        })
        .expect("the letter");
    assert_eq!(letter.origin, Point::new(25.0, 20.0));
    assert_eq!(letter.style, style(12.0, FontWeight::Medium));
    assert_eq!(letter.color, theme.color(Role::OnTertiaryContainer));
    // Its name (15 characters, 105 px) is elided at 86 dp.
    let name = flats
        .iter()
        .find_map(|flat| match flat.primitive {
            Primitive::Text(run) if run.text == "org.example.App" => Some(run),
            _ => None,
        })
        .expect("the class as the name");
    assert_eq!(name.max_width, Some(86.0));
    assert_eq!(measurer.measure(&name.text, &name.style).width, 105.0);
}
