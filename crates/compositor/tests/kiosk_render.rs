// HyperWM's own tests of how a kiosk output is drawn (docs/KIOSK.md sections
// 3 and 5): `kiosk::render::draw_kiosk_monitor`
// through the monitor scene, on the real Vulkan renderer on Mesa's lavapipe,
// read back and compared with colours derived here.
//
// - A kiosk output with no window shows black and nothing else: neither the
//   wallpaper nor the background colour (docs/KIOSK.md section 3).
// - The kiosk window fills the output and shows its picture.
// - While the session is locked the output shows black only (the shell that
//   locks the session does not know the output, so HyperWM covers it),
//   unless the monitor rule says `kiosk_over_lock` (section 5).
//
// The compositor is the in-process one of tests/kiosk.rs (the headless
// backend with a desktop output and a kiosk output, the kiosk program
// connecting through the kiosk output's socket); the frames are off-screen
// (FULL_FAKE) frames of the kiosk monitor into an ARGB8888 framebuffer, drawn
// by `MonitorScene` as `render_monitor` does and ended through the render
// pass. The window's picture is a solid colour (straight sRGB, opaque); colour
// management is off, so the colours reach the framebuffer unchanged and UNORM
// stores round(c * 255), compared with a tolerance of one step.
//
// Owner (fleet Picture and tools): unit kiosk.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe every case
// prints `skipped:` and passes. Every case runs on a thread of its own, since
// the compositor's globals are thread-local. Nothing but CARGO_TARGET_TMPDIR
// is written.

mod kiosk_support;

use std::sync::OnceLock;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable as _;
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::kiosk::kiosk_manager::is_kiosk_window;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::scene::monitor_scene::MonitorScene;
use hyperwm_compositor::render::scene::scene::IScene as _;
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use kiosk_support::*;

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context of the case's thread.
fn context() -> Option<Context> {
    if !lavapipe_or_skip() {
        return None;
    }
    Some(
        Context::new(&ContextOptions {
            application_name: "hyperwm-compositor kiosk_render".into(),
            allow_software: true,
            ..Default::default()
        })
        .expect("a lavapipe context"),
    )
}

/// The renderer on lavapipe as the compositor creates it at startup
/// (`G_VULKAN`, then `G_RENDERER`).
struct RendererScope {
    _ctx: Context,
}

impl RendererScope {
    fn new(ctx: Context) -> RendererScope {
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // init_assets belongs to unit overlays; these frames draw no asset.
        G_RENDERER.pin().assets_initialised.set(true);
        RendererScope { _ctx: ctx }
    }
}

impl Drop for RendererScope {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
    }
}

/// The in-process compositor with two outputs (a desktop output and a kiosk
/// one) and the renderer on lavapipe. The renderer goes first when the
/// environment is dropped; a case declares its clients after it, so that
/// they go before it.
struct Env {
    // taken by `drop` below, before the world's clients and their textures go
    renderer: Option<RendererScope>,
    world: World,
}

impl Env {
    /// `kiosk_rule` is the monitor rule of HEADLESS-2.
    fn new(tag: &str, kiosk_rule: MonitorRule) -> Option<(Env, MonitorSp)> {
        let ctx = context()?;
        // colour management off (draws without it) and no blur
        let world = World::with_options(
            tag,
            &[
                ("render:cm_enabled", ConfigData::Int(0)),
                ("decoration:blur:enabled", ConfigData::Int(0)),
            ],
        );
        let renderer = RendererScope::new(ctx);
        world.add_rule(rule("HEADLESS-1"));
        world.add_rule(kiosk_rule);
        let _desktop = world.monitor("HEADLESS-1");
        let kiosk = world.monitor("HEADLESS-2");
        kiosk.drm_format.set(DRM_FORMAT_ARGB8888);
        kiosk.image_description.set(get_default_image_description());
        Some((
            Env {
                renderer: Some(renderer),
                world,
            },
            kiosk,
        ))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.renderer.take();
    }
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("kiosk-render test"), dyn IFramebuffer);
    assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());
    fb
}

/// Reads an ARGB8888 framebuffer back as B8G8R8A8 bytes.
fn read_framebuffer(fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
    let size = fb.framebuffer_base().size.get();
    let (w, h) = (size.x as u32, size.y as u32);
    let mut out = vec![0u8; (w * h * 4) as usize];
    assert!(G_VULKAN.pin().read_texture_pixels(
        &fb.get_texture(),
        0,
        0,
        w,
        h,
        DRM_FORMAT_ARGB8888,
        (w * 4) as usize,
        &mut out
    ));
    out
}

/// A frame of `monitor` as the renderer draws an output: the monitor scene
/// into an off-screen frame, ended through the render pass.
struct Frame {
    width: u32,
    data: Vec<u8>,
}

fn frame(monitor: &MonitorSp) -> Frame {
    let size = monitor.pixel_size.get();
    let fb = framebuffer(size.x as i32, size.y as i32);
    {
        let renderer = G_RENDERER.pin();
        let mut damage = Region::from_rect(0.0, 0.0, size.x, size.y);
        assert!(renderer.begin_full_fake_render(monitor, &mut damage, fb.clone()));
        MonitorScene::new(monitor.downgrade()).draw(&renderer.context, &steady_now());
        let _ = renderer.end_render(None);
    }
    G_VULKAN.pin().finish();
    Frame {
        width: size.x as u32,
        data: read_framebuffer(&fb),
    }
}

impl Frame {
    fn px(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    /// Asserts pixel (`x`, `y`) within one step (UNORM rounding).
    fn assert_px(&self, x: u32, y: u32, expected: [u8; 4]) {
        let got = self.px(x, y);
        let close = got
            .iter()
            .zip(expected.iter())
            .all(|(g, e)| g.abs_diff(*e) <= 1);
        assert!(
            close,
            "pixel ({x}, {y}): got {got:?}, expected {expected:?}"
        );
    }
}

/// The B8G8R8A8 bytes of an opaque 8-bit RGB colour.
fn bgra(rgb: [u8; 3]) -> [u8; 4] {
    [rgb[2], rgb[1], rgb[0], 255]
}

/// Black, opaque.
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// The picture of the kiosk program: a solid colour no default of the
/// compositor produces (the background colour is 0xff111111).
const PICTURE: [u8; 3] = [200, 100, 50];

/// The sample points of a 1920 x 1080 frame: the corners and the centre.
const POINTS: [(u32, u32); 5] = [(0, 0), (1919, 0), (0, 1079), (1919, 1079), (960, 540)];

/// The kiosk program's window, showing `PICTURE` over the whole output.
fn show_picture(env: &Env, client: &Client, kiosk: &MonitorSp) -> Toplevel {
    let t = client.toplevel(env.world.display());
    client.map(env.world.display(), &t);
    assert!(is_kiosk_window(&t.window));
    let size = kiosk.size.get();
    let pixels: Vec<u8> = (0..16).flat_map(|_| bgra(PICTURE)).collect();
    let texture = G_RENDERER.pin().create_texture_argb(4, 4, &pixels);
    assert!(texture.valid());
    t.show(texture, size, Vector2D::new(4.0, 4.0));
    // the open animation is over: the window is where the layout put it
    let position = t.window.geometric.position_animation().pin();
    position.set_value_and_warp(position.goal());
    let size = t.window.geometric.size_animation().pin();
    size.set_value_and_warp(size.goal());
    t.window.alpha().warp(false);
    t
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

/// docs/KIOSK.md section 3: the output shows black, then its program; the
/// wallpaper and the background colour belong to the desktop.
fn an_empty_kiosk_output_shows_black_only() {
    let Some((_env, kiosk)) = Env::new("render-empty", kiosk_rule("HEADLESS-2")) else {
        return;
    };
    let image = frame(&kiosk);
    for (x, y) in POINTS {
        image.assert_px(x, y, BLACK);
    }
}

/// The kiosk window is fullscreen at the output's size: its picture is all
/// the output shows.
fn the_kiosk_window_fills_the_output() {
    let Some((env, kiosk)) = Env::new("render-window", kiosk_rule("HEADLESS-2")) else {
        return;
    };
    let client = env.world.kiosk_client("HEADLESS-2");
    let _window = show_picture(&env, &client, &kiosk);
    let image = frame(&kiosk);
    for (x, y) in POINTS {
        image.assert_px(x, y, bgra(PICTURE));
    }
}

/// docs/KIOSK.md section 5: while the session is locked the output shows
/// black only, and its program again after the unlock.
fn a_locked_session_blanks_the_kiosk_output() {
    let Some((env, kiosk)) = Env::new("render-lock", kiosk_rule("HEADLESS-2")) else {
        return;
    };
    let client = env.world.kiosk_client("HEADLESS-2");
    let _window = show_picture(&env, &client, &kiosk);
    frame(&kiosk).assert_px(960, 540, bgra(PICTURE));

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    let locked = frame(&kiosk);
    for (x, y) in POINTS {
        locked.assert_px(x, y, BLACK);
    }

    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    let unlocked = frame(&kiosk);
    for (x, y) in POINTS {
        unlocked.assert_px(x, y, bgra(PICTURE));
    }
}

/// The exception of section 5: `kiosk_over_lock` keeps the program on
/// through the lock.
fn kiosk_over_lock_keeps_the_program_on() {
    let rule = MonitorRule {
        name: "HEADLESS-2".into(),
        kiosk: true,
        kiosk_over_lock: true,
        ..MonitorRule::default()
    };
    let Some((env, kiosk)) = Env::new("render-over-lock", rule) else {
        return;
    };
    let client = env.world.kiosk_client("HEADLESS-2");
    let _window = show_picture(&env, &client, &kiosk);

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    let locked = frame(&kiosk);
    for (x, y) in POINTS {
        locked.assert_px(x, y, bgra(PICTURE));
    }
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

/// A case wrapped to run on a thread of its own.
type Case = Box<dyn Fn()>;

/// Runs `case` on a thread of its own (the compositor's globals are
/// thread-local).
fn on_thread(case: fn()) -> impl Fn() {
    move || {
        let result = std::thread::Builder::new()
            .name("case".into())
            .spawn(case)
            .expect("a thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}

fn main() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: no other thread exists yet.
        unsafe {
            use_lavapipe();
        }
    });
    let cases: Vec<(&str, fn())> = vec![
        (
            "an_empty_kiosk_output_shows_black_only",
            an_empty_kiosk_output_shows_black_only,
        ),
        (
            "the_kiosk_window_fills_the_output",
            the_kiosk_window_fills_the_output,
        ),
        (
            "a_locked_session_blanks_the_kiosk_output",
            a_locked_session_blanks_the_kiosk_output,
        ),
        (
            "kiosk_over_lock_keeps_the_program_on",
            kiosk_over_lock_keeps_the_program_on,
        ),
    ];
    let wrapped: Vec<(&str, Case)> = cases
        .into_iter()
        .map(|(name, case)| (name, Box::new(on_thread(case)) as Case))
        .collect();
    let refs: Vec<(&str, &dyn Fn())> = wrapped
        .iter()
        .map(|(name, case)| (*name, case.as_ref()))
        .collect();
    run_cases(&refs);
}
