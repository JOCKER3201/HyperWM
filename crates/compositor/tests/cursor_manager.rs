// HyperWM tests of the unit seat-pointer-devices:
// XCursorManager (theme paths, inherited themes, the built-in cursor, the
// scaled size, legacy shape names, animated shapes, gsettings sync) and
// the cursor manager (the Xcursor path, theme changes, animation ticks, the
// monitor layout change). Expected values come from libXcursor's
// nearest-size rule and the shape tables of the cursor managers.
//
// Every theme is written under this process' private directory
// (seat_pointer_support::base_dir): Xcursor themes in $XCURSOR_PATH and in
// the private $HOME's ~/.local/share/icons, a minimal
// org.gnome.desktop.interface schema in the private $XDG_DATA_HOME. The
// gsettings tests write to a private dconf database on a private
// dbus-daemon (dconf_env), never to the user's: the dconf bridge for GTK
// applications is the one use of dconf that stays.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

mod common;
mod dconf_env;
mod seat_pointer_support;

use std::path::Path;
use std::sync::Once;

use hypertk_dconf::Variant;
use hyperwm_backend::backend::backend::BACKEND_CAPABILITY_POINTER;
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
use hyperwm_compositor::managers::xcursor_manager::{XCursorManager, XCursors};
use hyperwm_compositor::pointer::cursor::cursor_manager::{self, CursorManager};
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Pinned, Sp, make_unique, make_unique_cyclic};
use hyperwm_xcursor::{XcursorImage, file_save};

use seat_pointer_support::{
    ConfigGuard, TestOutput, base_dir, icons_dir, install_config, test_monitor, test_output,
};

// ------------------------------------------------------------ colours

const RED: u32 = 0xFFFF_0000;
const GREEN: u32 = 0xFF00_FF00;
const BLUE: u32 = 0xFF00_00FF;
const YELLOW: u32 = 0xFFFF_FF00;
const WHITE: u32 = 0xFFFF_FFFF;
const CYAN: u32 = 0xFF00_FFFF;
const MAGENTA: u32 = 0xFFFF_00FF;
const GRAY: u32 = 0xFF80_8080;
const BLACK: u32 = 0xFF00_0000;
const ORANGE: u32 = 0xFFFF_8000;

// ------------------------------------------------------------ themes

/// One Xcursor image of a solid colour.
fn ximage(size: u32, hot: (u32, u32), delay: u32, colour: u32) -> XcursorImage {
    XcursorImage {
        version: 1,
        size,
        width: size,
        height: size,
        xhot: hot.0,
        yhot: hot.1,
        delay,
        pixels: vec![colour; (size * size) as usize],
    }
}

fn write_xcursor(theme_dir: &Path, name: &str, images: &[XcursorImage]) {
    let cursors = theme_dir.join("cursors");
    std::fs::create_dir_all(&cursors).unwrap();
    std::fs::write(
        cursors.join(name),
        file_save(images, &[]).expect("xcursor file"),
    )
    .unwrap();
}

const INTERFACE_SCHEMA: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<schemalist>
  <schema id="org.gnome.desktop.interface" path="/org/gnome/desktop/interface/">
    <key name="cursor-theme" type="s">
      <default>'default'</default>
    </key>
    <key name="cursor-size" type="i">
      <default>24</default>
    </key>
  </schema>
</schemalist>
"#;

static THEMES: Once = Once::new();

/// Writes every theme of this binary once:
///
/// * Xcursor `xtest`: `left_ptr` (24 red hotspot (2,3), 48 green hotspot
///   (4,6)), `watch` (24: blue 50 ms, yellow 70 ms; 48: white 50 ms, cyan
///   70 ms), `hand2` (24 white), `xterm` (24 cyan), `text` (24 magenta), a
///   broken file `broken` and a directory `subdir`;
/// * Xcursor `default`: only an `index.theme` inheriting `xtest`;
/// * Xcursor `child` (`left_ptr` 24 gray, inherits `parent, xtest`) and
///   `parent` (`left_ptr` 24 black, `fleur` 24 orange);
/// * Xcursor `noleftptr`: only `zzz` (24 yellow) and `aaa` (24 blue);
/// * the schema `org.gnome.desktop.interface` with `cursor-theme` and
///   `cursor-size`.
fn ensure_themes() {
    seat_pointer_support::isolate_env();
    THEMES.call_once(|| {
        let icons = icons_dir();

        let xtest = icons.join("xtest");
        write_xcursor(
            &xtest,
            "left_ptr",
            &[ximage(24, (2, 3), 0, RED), ximage(48, (4, 6), 0, GREEN)],
        );
        write_xcursor(
            &xtest,
            "watch",
            &[
                ximage(24, (1, 1), 50, BLUE),
                ximage(24, (1, 1), 70, YELLOW),
                ximage(48, (2, 2), 50, WHITE),
                ximage(48, (2, 2), 70, CYAN),
            ],
        );
        write_xcursor(&xtest, "hand2", &[ximage(24, (5, 5), 0, WHITE)]);
        write_xcursor(&xtest, "xterm", &[ximage(24, (0, 0), 0, CYAN)]);
        write_xcursor(&xtest, "text", &[ximage(24, (0, 0), 0, MAGENTA)]);
        std::fs::write(xtest.join("cursors").join("broken"), b"not an xcursor file").unwrap();
        std::fs::create_dir_all(xtest.join("cursors").join("subdir")).unwrap();

        let default = icons.join("default");
        std::fs::create_dir_all(&default).unwrap();
        std::fs::write(
            default.join("index.theme"),
            "[Icon Theme]\n  Inherits = xtest  \n",
        )
        .unwrap();

        let child = icons.join("child");
        write_xcursor(&child, "left_ptr", &[ximage(24, (0, 0), 0, GRAY)]);
        std::fs::write(
            child.join("index.theme"),
            "[Icon Theme]\nName=child\nInherits=parent, xtest\n",
        )
        .unwrap();
        let parent = icons.join("parent");
        write_xcursor(&parent, "left_ptr", &[ximage(24, (0, 0), 0, BLACK)]);
        write_xcursor(&parent, "fleur", &[ximage(24, (0, 0), 0, ORANGE)]);

        let noleftptr = icons.join("noleftptr");
        write_xcursor(&noleftptr, "zzz", &[ximage(24, (0, 0), 0, YELLOW)]);
        write_xcursor(&noleftptr, "aaa", &[ximage(24, (0, 0), 0, BLUE)]);

        let xml_dir = base_dir().join("schema-src");
        std::fs::create_dir_all(&xml_dir).unwrap();
        std::fs::write(
            xml_dir.join("org.gnome.desktop.interface.gschema.xml"),
            INTERFACE_SCHEMA,
        )
        .unwrap();
        let compiled = hypertk_dconf::schema::compile_dir(&xml_dir).expect("schema");
        let schemas = base_dir().join("data-home/glib-2.0/schemas");
        std::fs::create_dir_all(&schemas).unwrap();
        std::fs::write(schemas.join("gschemas.compiled"), compiled).unwrap();
    });
}

// ------------------------------------------------------------ helpers

/// The pixels of a cursor buffer, read through its data pointer.
fn pixels(buf: &Sp<dyn IBuffer>) -> Vec<u32> {
    assert!(buf.valid(), "no buffer");
    let size = buf.buffer_base().size.get();
    let (ptr, _format, stride) = buf.begin_data_ptr(0);
    assert!(!ptr.is_null());
    // SAFETY: a CursorBuffer's data pointer addresses its own copy of
    // `height * stride` bytes, alive while the buffer is.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, size.y as usize * stride) };
    let out = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect();
    buf.end_data_ptr();
    out
}

fn first_pixel(buf: &Sp<dyn IBuffer>) -> u32 {
    pixels(buf)[0]
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn solid(shape: &Sp<XCursors>, frame: usize) -> u32 {
    let p = &shape.images[frame].pixels;
    assert!(p.iter().all(|x| *x == p[0]), "not a solid image");
    p[0]
}

// ------------------------------------------------------------ XCursorManager

#[test]
fn xcursor_manager_starts_with_the_built_in_cursor() {
    ensure_themes();
    let xc = XCursorManager::new();
    let shape = xc.get_shape("left_ptr", 0, 0.0);

    assert_eq!(shape.shape, "left_ptr");
    assert_eq!(shape.images.len(), 1);
    assert_eq!(shape.images[0].size, v(32.0, 32.0));
    assert_eq!(shape.images[0].hotspot, v(3.0, 2.0));
    assert_eq!(shape.images[0].delay, 0);
    assert_eq!(shape.images[0].pixels.len(), 1024);
    // BUILTIN_XCURSOR_PIXELS[4]
    assert_eq!(shape.images[0].pixels[4], 0x1b00_1816);
}

#[test]
fn xcursor_manager_unknown_theme_falls_back_to_the_built_in_cursor() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let xc = XCursorManager::new();
    xc.load_theme("no-such-theme", 24, 1.0);

    assert_eq!(xc.theme_name(), "no-such-theme");
    assert!(xc.cursors().is_empty());
    let shape = xc.get_shape("left_ptr", 24, 1.0);
    assert_eq!(shape.images[0].size, v(32.0, 32.0));
    assert_eq!(shape.images[0].hotspot, v(3.0, 2.0));
}

#[test]
fn xcursor_manager_loads_a_theme_directory_at_the_scaled_size() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let xc = XCursorManager::new();
    xc.load_theme("xtest", 24, 1.0);

    assert_eq!(xc.theme_name(), "xtest");
    assert_eq!(xc.last_load_size(), 24);
    let left = xc.get_shape("left_ptr", 24, 1.0);
    assert_eq!(left.images.len(), 1);
    assert_eq!(left.images[0].size, v(24.0, 24.0));
    assert_eq!(left.images[0].hotspot, v(2.0, 3.0));
    assert_eq!(solid(&left, 0), RED);

    // the broken file and the directory are skipped
    let names: Vec<String> = xc.cursors().iter().map(|c| c.shape.clone()).collect();
    assert!(
        !names.iter().any(|n| n == "broken" || n == "subdir"),
        "{names:?}"
    );

    // a fractional scale loads size * ceil(scale)
    let left = xc.get_shape("left_ptr", 24, 1.5);
    assert_eq!(xc.last_load_size(), 48);
    assert_eq!(left.images[0].size, v(48.0, 48.0));
    assert_eq!(left.images[0].hotspot, v(4.0, 6.0));
    assert_eq!(solid(&left, 0), GREEN);

    // a size the file does not have: the nearest one (libXcursor)
    let hand = xc.get_shape("hand2", 24, 2.0);
    assert_eq!(hand.images[0].size, v(24.0, 24.0));
    assert_eq!(solid(&hand, 0), WHITE);
}

#[test]
fn xcursor_manager_keeps_the_frames_and_delays_of_animated_shapes() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let xc = XCursorManager::new();
    xc.load_theme("xtest", 24, 1.0);

    let watch = xc.get_shape("watch", 24, 1.0);
    assert_eq!(watch.images.len(), 2);
    assert_eq!((solid(&watch, 0), watch.images[0].delay), (BLUE, 50));
    assert_eq!((solid(&watch, 1), watch.images[1].delay), (YELLOW, 70));
    // the legacy names of `watch` share its frames
    let progress = xc.get_shape("progress", 24, 1.0);
    assert_eq!(progress.shape, "progress");
    assert_eq!(progress.images, watch.images);
    assert_eq!(xc.get_shape("wait", 24, 1.0).images, watch.images);
}

#[test]
fn xcursor_manager_adds_legacy_names_without_replacing_theme_shapes() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let xc = XCursorManager::new();
    xc.load_theme("xtest", 24, 1.0);

    // legacy shape names: default -> left_ptr, pointer -> hand2
    let default = xc.get_shape("default", 24, 1.0);
    assert_eq!(default.shape, "default");
    assert_eq!(solid(&default, 0), RED);
    assert_eq!(solid(&xc.get_shape("pointer", 24, 1.0), 0), WHITE);
    // vertical-text -> xterm, but the theme's own `text` is kept
    assert_eq!(solid(&xc.get_shape("vertical-text", 24, 1.0), 0), CYAN);
    assert_eq!(solid(&xc.get_shape("text", 24, 1.0), 0), MAGENTA);
    // a legacy name whose shape the theme lacks is not added
    assert!(!xc.cursors().iter().any(|c| c.shape == "all-scroll"));
    // an unknown shape gives the default cursor (left_ptr)
    let unknown = xc.get_shape("no-such-shape", 24, 1.0);
    assert_eq!(unknown.shape, "left_ptr");
    assert_eq!(solid(&unknown, 0), RED);
}

#[test]
fn xcursor_manager_follows_inherited_themes() {
    let _config = install_config(&[], &[]);
    ensure_themes();

    // the empty name is "default", which only inherits xtest
    let xc = XCursorManager::new();
    xc.load_theme("", 24, 1.0);
    assert_eq!(xc.theme_name(), "default");
    assert_eq!(solid(&xc.get_shape("left_ptr", 24, 1.0), 0), RED);

    // child inherits parent and xtest; the theme paths are a sorted set, so
    // child's left_ptr comes first, then parent's fleur, then xtest's hand2
    let xc = XCursorManager::new();
    xc.load_theme("child", 24, 1.0);
    assert_eq!(solid(&xc.get_shape("left_ptr", 24, 1.0), 0), GRAY);
    assert_eq!(solid(&xc.get_shape("fleur", 24, 1.0), 0), ORANGE);
    assert_eq!(solid(&xc.get_shape("hand2", 24, 1.0), 0), WHITE);
    // all-scroll -> fleur
    assert_eq!(solid(&xc.get_shape("all-scroll", 24, 1.0), 0), ORANGE);
    assert_eq!(
        xc.cursors()
            .iter()
            .filter(|c| c.shape == "left_ptr")
            .count(),
        1
    );
}

#[test]
fn xcursor_manager_without_left_ptr_takes_the_first_shape_as_default() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let xc = XCursorManager::new();
    xc.load_theme("noleftptr", 24, 1.0);

    // a directory is read in name order: aaa first
    let unknown = xc.get_shape("left_ptr", 24, 1.0);
    assert_eq!(unknown.shape, "aaa");
    assert_eq!(solid(&unknown, 0), BLUE);
}

#[test]
fn xcursor_manager_reloads_only_when_name_size_or_scale_change() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let xc = XCursorManager::new();
    xc.load_theme("xtest", 24, 1.0);
    let first = xc.get_shape("left_ptr", 24, 1.0);
    // the same name, size and scale: the same shape objects
    xc.load_theme("xtest", 24, 1.0);
    assert!(xc.get_shape("left_ptr", 24, 1.0) == first);
    // another theme: reloaded
    xc.load_theme("child", 24, 1.0);
    assert_eq!(solid(&xc.get_shape("left_ptr", 24, 1.0), 0), GRAY);
}

// ------------------------------------------------------------ gsettings

/// A private dconf environment (a bus and a database) the gsettings sync
/// writes through: the dconf bridge for GTK applications is the one use of
/// dconf that stays (the configuration itself is in Lua files). The sync's
/// client options point at it while the environment lives.
struct GsettingsEnv {
    env: dconf_env::DconfEnv,
}

impl Drop for GsettingsEnv {
    fn drop(&mut self) {
        hyperwm_compositor::managers::xcursor_manager::set_gsettings_options(None);
    }
}

fn gsettings_env(tag: &str) -> Option<GsettingsEnv> {
    let env = dconf_env::DconfEnv::start(tag)?;
    hyperwm_compositor::managers::xcursor_manager::set_gsettings_options(Some(env.options()));
    Some(GsettingsEnv { env })
}

/// What a client of the test's dconf environment reads at `key`.
fn read_key(env: &dconf_env::DconfEnv, key: &str) -> Option<Variant> {
    env.client().read(key)
}

#[test]
fn xcursor_manager_syncs_the_theme_and_unscaled_size_to_gsettings() {
    let _config = install_config(&[], &[]);
    ensure_themes();
    let Some(env) = gsettings_env("xcursor-sync") else {
        return;
    };

    let xc = XCursorManager::new();
    // 32 * ceil(1.5) = 64 loaded, 64 / ceil(1.5) = 32 synced
    xc.load_theme("xtest", 32, 1.5);
    assert_eq!(
        read_key(&env.env, "/org/gnome/desktop/interface/cursor-theme"),
        Some(Variant::String("xtest".to_string()))
    );
    assert_eq!(
        read_key(&env.env, "/org/gnome/desktop/interface/cursor-size"),
        Some(Variant::Int32(32))
    );
}

#[test]
fn xcursor_manager_gsettings_sync_follows_its_option() {
    let _config = install_config(&[("cursor:sync_gsettings_theme", ConfigData::Int(0))], &[]);
    ensure_themes();
    let Some(env) = gsettings_env("xcursor-nosync") else {
        return;
    };

    let xc = XCursorManager::new();
    xc.load_theme("xtest", 24, 1.0);
    assert_eq!(
        read_key(&env.env, "/org/gnome/desktop/interface/cursor-theme"),
        None
    );
    assert_eq!(
        read_key(&env.env, "/org/gnome/desktop/interface/cursor-size"),
        None
    );
}

#[test]
fn xcursor_manager_failed_theme_is_not_synced_to_gsettings() {
    // a theme without shapes returns before the sync
    let _config = install_config(&[], &[]);
    ensure_themes();
    let Some(env) = gsettings_env("xcursor-empty") else {
        return;
    };

    let xc = XCursorManager::new();
    xc.load_theme("no-such-theme", 24, 1.0);
    assert_eq!(
        read_key(&env.env, "/org/gnome/desktop/interface/cursor-theme"),
        None
    );
}

// ------------------------------------------------------------ CursorManager

/// The managers the cursor manager reaches, monitors at the given scales
/// (side by side, 1920x1080 logical each) and then the cursor manager.
struct World {
    outputs: Vec<Sp<TestOutput>>,
    monitors: Vec<MonitorSp>,
    _config: ConfigGuard,
    _fixture: common::Fixture,
}

impl World {
    fn new(overrides: &[(&str, ConfigData)], scales: &[f32]) -> World {
        let config = install_config(overrides, &[]);
        ensure_themes();
        let fixture = common::Fixture::new(common::Globals::surface());
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        let _ = monitor_state();
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));

        let mut world = World {
            outputs: Vec::new(),
            monitors: Vec::new(),
            _config: config,
            _fixture: fixture,
        };
        for scale in scales {
            world.add_monitor(*scale);
        }
        cursor_manager::mgr().set(make_unique_cyclic(CursorManager::new));
        world
    }

    fn add_monitor(&mut self, scale: f32) -> MonitorSp {
        let i = self.monitors.len();
        let output = test_output(&format!("T-{i}"), BACKEND_CAPABILITY_POINTER);
        let monitor = test_monitor(&output, v(1920.0 * i as f64, 0.0), v(1920.0, 1080.0), scale);
        output.backend_enabled.set(false);
        monitor_state().add(monitor.clone());
        output.backend_enabled.set(true);
        bus().events.monitor.added.emit(monitor.clone());
        self.outputs.push(output);
        self.monitors.push(monitor.clone());
        monitor
    }
}

impl Drop for World {
    fn drop(&mut self) {
        cursor_manager::mgr().reset();
        pointer_manager::mgr().reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        reset_monitor_state();
    }
}

fn cm() -> Pinned<CursorManager> {
    cursor_manager::mgr().pin()
}

fn pm() -> Pinned<PointerManager> {
    pointer_manager::mgr().pin()
}

#[test]
fn cursor_manager_uses_the_default_xcursor_theme() {
    let _w = World::new(&[], &[1.0]);

    // no $XCURSOR_SIZE: 24; no $XCURSOR_THEME: "default" (inherits xtest)
    assert_eq!(cm().size(), 24);
    assert_eq!(cm().xcursor().theme_name(), "default");
    assert_eq!(cm().get_scaled_size(), 24.0);

    cm().set_cursor_from_name("left_ptr");
    let image = pm().current_cursor_image();
    assert!(image.p_buffer == cm().get_cursor_buffer());
    assert_eq!(image.size, v(24.0, 24.0));
    assert_eq!(image.hotspot, v(2.0, 3.0));
    assert_eq!(image.scale, 1.0);
    assert_eq!(first_pixel(&image.p_buffer), RED);
    assert!(pm().cursor_images().is_empty());

    // a legacy name
    cm().set_cursor_from_name("pointer");
    let image = pm().current_cursor_image();
    assert_eq!(first_pixel(&image.p_buffer), WHITE);
    assert_eq!(image.hotspot, v(5.0, 5.0));
}

#[test]
fn cursor_manager_xcursor_on_a_scaled_output_loads_the_bigger_size() {
    let _w = World::new(&[], &[1.0, 1.5]);

    assert_eq!(cm().get_scaled_size(), 24.0 * 1.5);
    cm().set_cursor_from_name("left_ptr");
    let image = pm().current_cursor_image();
    // size * ceil(1.5): the 48 px image, its hotspot divided by ceil(scale)
    assert_eq!(image.size, v(48.0, 48.0));
    assert_eq!(image.hotspot, v(2.0, 3.0));
    assert_eq!(image.scale, 2.0);
    assert_eq!(first_pixel(&image.p_buffer), GREEN);
}

#[test]
fn cursor_manager_ticks_animated_xcursors() {
    let _w = World::new(&[], &[1.0]);

    cm().set_cursor_from_name("watch");
    assert_eq!(first_pixel(&pm().current_cursor_image().p_buffer), BLUE);
    cm().tick_animated_cursor();
    assert_eq!(first_pixel(&pm().current_cursor_image().p_buffer), YELLOW);
    // past the last frame: back to the first
    cm().tick_animated_cursor();
    assert_eq!(first_pixel(&pm().current_cursor_image().p_buffer), BLUE);

    // once a client's surface (here none: the reset image) replaced the
    // cursor, a tick changes nothing
    cm().set_cursor_surface(Sp::null(), v(0.0, 0.0));
    assert!(pm().current_cursor_image().p_buffer.is_null());
    cm().tick_animated_cursor();
    assert!(pm().current_cursor_image().p_buffer.is_null());
}

#[test]
fn cursor_manager_static_xcursor_does_not_animate() {
    let _w = World::new(&[], &[1.0]);

    cm().set_cursor_from_name("left_ptr");
    let before = pm().current_cursor_image().p_buffer;
    cm().tick_animated_cursor();
    assert!(pm().current_cursor_image().p_buffer == before);
}

#[test]
fn cursor_manager_change_theme_to_an_xcursor_theme() {
    let _w = World::new(&[], &[1.0]);

    assert!(cm().change_theme("child", 32));
    assert_eq!(cm().theme(), "child");
    assert_eq!(cm().size(), 32);
    assert_eq!(cm().xcursor().theme_name(), "child");
    cm().set_cursor_from_name("left_ptr");
    // child's left_ptr only has 24 px: the nearest size
    assert_eq!(first_pixel(&pm().current_cursor_image().p_buffer), GRAY);

    // a size that is not positive is 24; the empty name is $XCURSOR_THEME
    // or "default"
    assert!(cm().change_theme("", 0));
    assert_eq!(cm().size(), 24);
    assert_eq!(cm().theme(), "");
    assert_eq!(cm().xcursor().theme_name(), "default");
}

#[test]
fn cursor_manager_layout_change_restores_the_cursor_for_new_scales() {
    let mut w = World::new(&[], &[1.0]);

    cm().set_cursor_from_name("left_ptr");
    assert!(pm().cursor_images().is_empty());

    // a 2x output appears: the theme is updated and the cursor set again,
    // now from the 48 px image
    w.add_monitor(2.0);
    bus().events.monitor.layout_changed.emit(());
    assert_eq!(cm().get_scaled_size(), 48.0);
    let image = pm().current_cursor_image();
    assert_eq!(image.scale, 2.0);
    assert_eq!(image.size, v(48.0, 48.0));
    assert_eq!(first_pixel(&image.p_buffer), GREEN);
    assert!(pm().cursor_images().is_empty());
    for m in &w.monitors {
        assert_eq!(m.force_full_frames.get(), 5);
    }

    // a cursor that is not ours is not restored
    cm().set_cursor_surface(Sp::null(), v(0.0, 0.0));
    bus().events.monitor.layout_changed.emit(());
    assert!(pm().current_cursor_image().p_buffer.is_null());
}
