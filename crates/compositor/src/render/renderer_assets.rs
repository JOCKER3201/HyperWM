// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit overlays; docs/PICTURE.md.
//
// This file holds the assets, the background, the text and the lock-dead screen as methods of `Renderer` and their data members as `RendererAssets` (`Renderer::assets`).
// Text and images are drawn by hypertk-text and hypertk-image (render::async_resource_gatherer, render::text_engine); the textures come from `Renderer::create_texture_argb`.
// HyperWM ships no wallpaper images (wall0.png to wall2.png) and no lock-dead images: nothing redistributes images whose authorship and terms are not stated. The default background is the plain `misc:background_color`; `request_background_resource` still loads `wall<N>.png` when a data directory holds one (`<data dir>/hyperwm/wall<N>.png`), without counting a missing one as a failed asset. The lock-dead screens are drawn by the compositor itself: an opaque backdrop and a text drawn with hypertk-text.
// `resolve_asset_path` looks in `<data dir>/hyperwm/`.
// The state that outlives one call (`once` and the texture path of `request_background_resource`, `loaded` of `ensure_lock_textures_rendered`) is held by `RendererAssets`, so that each renderer (a test installs its own) starts from the initial values.
// `render_text` draws on the calling thread through the gatherer's text engine (it shares the fonts the worker thread loaded), `render_text_resource` through the worker; without a gatherer both answer a null texture.
// A lock-dead text covers a shell that is gone while the session is locked (`lock_dead_shell_texture`): the compositor restarts the shell itself, so the text carries no instructions.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, make_unique};
use hyperwm_utils::upcast;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::helpers::color::ColorRgba;
use crate::helpers::main_loop_executor::MainLoopExecutor;
use crate::helpers::time::time::SteadyTp;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::render::async_resource_gatherer::{
    G_ASYNC_RESOURCE_GATHERER, IAsyncResource, ImageResource, ResourceAsset, TextAlignmentMode,
    TextResource,
};
use crate::render::context::RenderContext;
use crate::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::Renderer;
use crate::render::scene::scene_selection::SceneMode;
use crate::render::text_engine::TextSpec;
use crate::render::texture::ITexture;
use crate::render::types::{RenderProjectionType, asset_paths};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
use hyperwm_config::shared::types::Integer;
use hyperwm_drm::DRM_FORMAT_ARGB8888;

pub use crate::render::async_resource_gatherer::TextResourceData;

/// The lock-dead screen's backdrop: opaque and dark, behind the texts.
pub const LOCK_DEAD_BACKDROP: [f32; 4] = [0.05, 0.05, 0.07, 1.0];

/// The data members of the renderer this file uses.
#[derive(Default)]
pub struct RendererAssets {
    /// The lock screen is gone, with instructions.
    pub lock_dead_texture: Mut<Sp<dyn ITexture>>,
    /// The lock is alive but shows nothing here.
    pub lock_dead2_texture: Mut<Sp<dyn ITexture>>,
    /// The session started locked, the lock screen is expected.
    pub lock_dead3_texture: Mut<Sp<dyn ITexture>>,
    /// HyperWM: the embedded shell is gone while it held the lock.
    pub lock_dead_shell_texture: Mut<Sp<dyn ITexture>>,
    /// The lock tty text texture.
    pub lock_tty_text_texture: Mut<Sp<dyn ITexture>>,
    /// The missing asset texture.
    pub missing_asset_texture: Mut<Sp<dyn ITexture>>,
    /// The screencopy denied texture.
    pub screencopy_denied_texture: Mut<Sp<dyn ITexture>>,
    /// The background resource.
    pub background_resource: Mut<Option<Arc<ImageResource>>>,
    /// The background resource failed.
    pub background_resource_failed: Cell<bool>,
    /// The executor of `request_background_resource`'s `finished` listener (the capture keeps it alive).
    pub background_executor: Mut<Sp<MainLoopExecutor>>,
    /// The path of the background image `request_background_resource` found once it ran (`Some("")`: no image).
    pub background_path: Mut<Option<String>>,
    /// Whether `ensure_lock_textures_rendered` loaded the lock textures.
    pub lock_textures_loaded: Cell<bool>,
    /// Data directories to look in instead of `render::types::asset_paths()` (tests).
    pub asset_dirs: Mut<Option<Vec<PathBuf>>>,
}

fn white() -> ColorRgba {
    ColorRgba::new(1.0, 1.0, 1.0, 1.0)
}

/// Wraps a pass element as a boxed `IPassElement`.
fn element<T>(element: T) -> Up<dyn IPassElement>
where
    T: IPassElement + Object + hyperwm_utils::memory::Castable + 'static,
{
    upcast!(make_unique(element), dyn IPassElement)
}

/// A texture of an asset's pixels; null for an empty asset.
fn texture_from_asset(r: &Renderer, asset: &ResourceAsset) -> Sp<dyn ITexture> {
    let (w, h) = (asset.pixel_size.x as i32, asset.pixel_size.y as i32);
    if w <= 0 || h <= 0 || asset.stride != w as u32 * 4 {
        return Sp::null();
    }
    r.create_texture_argb(w, h, &asset.pixels)
}

/// The shared default body of the renderer's `render_text`.
#[allow(clippy::too_many_arguments)]
pub fn renderer_render_text_base(
    r: &Renderer,
    text: &str,
    col: ColorRgba,
    pt: i32,
    italic: bool,
    font_family: &str,
    max_width: i32,
    weight: i32,
) -> Sp<dyn ITexture> {
    let font = ConfigValue::<String>::new("misc:font_family");

    let fontfamily = if font_family.is_empty() {
        font.get()
    } else {
        font_family.to_owned()
    };

    let spec = TextSpec {
        text: text.to_owned(),
        markup: false,
        family_list: true,
        font: fontfamily,
        size_px: pt as f32,
        color: [col.r as f32, col.g as f32, col.b as f32, col.a as f32],
        weight: Some(weight.clamp(1, 1000) as u16),
        italic: Some(italic),
        align: TextAlignmentMode::Left,
        max_width: (max_width > 0).then_some(max_width as f32),
        max_height: None,
        ellipsize: max_width > 0,
        // ellipsizing a layout without a height is one line in pango.
        max_lines: (max_width > 0).then_some(1),
        wrap_chars: false,
        ink_extents: true,
    };

    let Some(gatherer) = G_ASYNC_RESOURCE_GATHERER.try_pin() else {
        log!(
            Err,
            "render_text: there is no resource gatherer, no text is drawn"
        );
        return Sp::null();
    };
    let asset = gatherer.text().render(&spec);
    drop(gatherer);

    texture_from_asset(r, &asset)
}

/// The shared default body of the renderer's `render_text_resource`.
pub fn renderer_render_text_resource_base(
    r: &Renderer,
    data: TextResourceData,
) -> Sp<dyn ITexture> {
    let Some(gatherer) = G_ASYNC_RESOURCE_GATHERER.try_pin() else {
        log!(
            Err,
            "render_text: there is no resource gatherer, no text is drawn"
        );
        return Sp::null();
    };

    let res: Arc<TextResource> = Arc::new(TextResource::new(data));
    gatherer.enqueue(res.clone());
    gatherer.await_resource(res.clone());
    drop(gatherer);

    let Some(asset) = res.asset() else {
        return Sp::null();
    };

    texture_from_asset(r, &asset)
}

/// The data directories assets are looked up in.
fn asset_dirs(assets: &RendererAssets) -> Vec<PathBuf> {
    assets
        .asset_dirs
        .get()
        .unwrap_or_else(|| asset_paths().into_iter().map(PathBuf::from).collect())
}

/// Whether `lock_missing` is what a monitor shows while the session is locked: the lock surface of the monitor is
/// missing (or the client was denied), the lock manager considers the lock gone, and no shell holds the lock with its
/// own lock screen (`render_lockscreen`'s `RENDERLOCKMISSING`, with HyperWM's shell).
pub fn lock_missing_wanted(
    surface_missing: bool,
    client_denied: bool,
    shall_consider_lock_missing: bool,
    shell_holds_lock: bool,
) -> bool {
    (surface_missing || client_denied) && shall_consider_lock_missing && !shell_holds_lock
}

/// What a lock-dead screen says; the texts the textures are made of.
pub mod lock_dead_text {
    /// The lock screen is gone; the way out.
    pub const GONE: &str = "<b>The lock screen is gone</b>\n\nThe session is still locked. To get back in, switch to another TTY, turn on the option misc:allow_session_lock_restore and start a lock screen again, for example:\n\nhyperctl --instance 0 dispatch exec &lt;lock screen command&gt;";
    /// The lock is alive, this screen shows nothing of it yet.
    pub const WAITING: &str =
        "<b>The session is locked</b>\n\nThe lock screen has not appeared on this screen.";
    /// The session started locked and waits for its lock screen.
    pub const STARTING: &str =
        "<b>The session is locked</b>\n\nWaiting for the lock screen to start.";
    /// The shell holding the lock is gone; the compositor starts it again.
    pub const SHELL_GONE: &str = "<b>The session is locked</b>\n\nThe shell is not running. It is started again; the lock screen returns with it.";
}

impl Renderer {
    /// Text as a texture (the pango way, in pixels); null when nothing could be drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn render_text(
        &self,
        text: &str,
        col: ColorRgba,
        pt: i32,
        italic: bool,
        font_family: &str,
        max_width: i32,
        weight: i32,
    ) -> Sp<dyn ITexture> {
        if self.has_backend() {
            self.backend
                .render_text(self, text, col, pt, italic, font_family, max_width, weight)
        } else {
            renderer_render_text_base(self, text, col, pt, italic, font_family, max_width, weight)
        }
    }

    /// Text through the resource gatherer.
    pub fn render_text_resource(&self, data: TextResourceData) -> Sp<dyn ITexture> {
        if self.has_backend() {
            self.backend.render_text_resource(self, data)
        } else {
            renderer_render_text_resource_base(self, data)
        }
    }

    pub fn render_monitor_background(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        time: &SteadyTp,
        workspace: &WorkspaceSp,
        mode: SceneMode,
    ) {
        // HyperWM: a kiosk output shows no wallpaper and no logo, only its program (docs/KIOSK.md section 3).
        if !crate::kiosk::kiosk_manager::is_kiosk_output(monitor) {
            self.render_background(ctx, monitor);
        }

        // ZWLR_LAYER_SHELL_V1_LAYER_BACKGROUND is layer 0.
        for ls in monitor.layer_surface_layers[0].snapshot() {
            self.render_layer(
                ctx,
                &ls.lock(),
                monitor,
                time,
                false,
                false,
                mode != SceneMode::Monitor,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            crate::desktop::state::fadeout::FadeoutPlane::LayerBackground,
            workspace.clone(),
            mode,
        );
    }

    /// The monitor's background texture once the image is loaded, scaled down to the monitor when
    /// it is larger; null while there is none.
    pub fn get_background(&self, ctx: &RenderContext, monitor: &MonitorSp) -> Sp<dyn ITexture> {
        if self.assets.background_resource_failed.get() {
            return Sp::null();
        }

        let Some(resource) = self.assets.background_resource.get() else {
            // queue the asset to be created
            self.request_background_resource();
            return Sp::null();
        };

        if !resource.ready() {
            return Sp::null();
        }

        // an image that did not decode is a failed background.
        let Some(asset) = resource.asset() else {
            log!(
                Err,
                "get_background: the background image could not be decoded"
            );
            self.assets.background_resource_failed.set(true);
            self.reset_background_resource();
            return Sp::null();
        };

        log!(Debug, "Creating a texture for BGTex");
        let mut background_texture = texture_from_asset(self, &asset);

        if !background_texture.valid() || !background_texture.ok() {
            return Sp::null();
        }

        log!(Debug, "BGTex created for monitor {}", monitor.name.get());

        let transformed = monitor.transformed_size.get();
        let mon_w = transformed.x.round() as i32;
        let mon_h = transformed.y.round() as i32;
        let orig = background_texture.texture_base().size.get();
        let (orig_w, orig_h) = (orig.x as i32, orig.y as i32);

        if mon_w > 0 && mon_h > 0 {
            let scale_x = f64::from(mon_w) / f64::from(orig_w);
            let scale_y = f64::from(mon_h) / f64::from(orig_h);
            let scale = scale_x.max(scale_y);

            // scale the background if it's larger than the monitor
            if scale < 1.0 {
                let fb = self.create_fb("BGTex scale");
                fb.alloc(mon_w, mon_h, DRM_FORMAT_ARGB8888);

                let state = ctx.save_draw_state();
                let bindings = self.bind_temp_fb(ctx, fb.clone());

                ctx.data.borrow_mut().fb_size = Vector2D::new(f64::from(mon_w), f64::from(mon_h));
                self.set_projection_type(ctx, RenderProjectionType::Export);
                ctx.data.borrow_mut().transform_damage = false;
                self.set_viewport(0, 0, mon_w, mon_h);

                let full_damage = Region::from_rect(0.0, 0.0, f64::from(mon_w), f64::from(mon_h));
                self.draw_clear(
                    ctx,
                    &ClearData {
                        color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                    },
                    &full_damage,
                );

                let tex_w = f64::from(orig_w) * scale;
                let tex_h = f64::from(orig_h) * scale;
                let off_x = (f64::from(mon_w) - tex_w) / 2.0;
                let off_y = (f64::from(mon_h) - tex_h) / 2.0;

                self.draw_tex(
                    ctx,
                    &TexRenderData {
                        tex: background_texture.clone(),
                        box_: CBox::new(off_x, off_y, tex_w, tex_h),
                        damage: full_damage.clone(),
                        ..TexRenderData::default()
                    },
                    &full_damage,
                );

                background_texture = fb.get_texture();

                log!(
                    Info,
                    "BGTex scaled from {}x{} to {}x{} for monitor {}",
                    orig_w,
                    orig_h,
                    mon_w,
                    mon_h,
                    monitor.name.get()
                );

                drop(bindings);
                drop(state);
            }
        }

        // clear the resource after we're done using it
        self.reset_background_resource();

        // set the animation to start for fading this background in nicely
        monitor.background_opacity.pin().set_value_and_warp(0.0);
        monitor.background_opacity.pin().assign(1.0);

        background_texture
    }

    fn reset_background_resource(&self) {
        if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
            event_loop.do_later(move || {
                // `self` is the global renderer (the closure outlives the borrow).
                if let Some(r) = crate::render::renderer::G_RENDERER.try_pin() {
                    r.assets.background_resource.set(None);
                    r.assets.background_executor.reset();
                }
            });
        } else {
            self.assets.background_resource.set(None);
            self.assets.background_executor.reset();
        }
    }

    pub fn render_background(&self, ctx: &RenderContext, monitor: &MonitorSp) {
        for e in self.background_elements(ctx, monitor) {
            Self::add_pass_element(ctx, e);
        }
    }

    /// The pass elements `render_background` adds, in order: the clears and the background image.
    pub fn background_elements(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
    ) -> Vec<Up<dyn IPassElement>> {
        let prendertex = ConfigValue::<Integer>::new("misc:disable_default_wallpaper");
        let pbackgroundcolor = ConfigValue::<Integer>::new("misc:background_color");

        let background_color = || ColorRgba::from_hex(pbackgroundcolor.get() as u64);
        let clear = || {
            element(ClearPassElement::new(ClearData {
                color: background_color(),
            }))
        };

        let mut out = Vec::new();

        if prendertex.get() != 0 /* inverted cfg flag */ || monitor.background_opacity.pin().is_being_animated()
        {
            out.push(clear());
        }

        if prendertex.get() == 0 {
            if !monitor.background.get().valid() {
                monitor.background.set(self.get_background(ctx, monitor));
            }

            let background = monitor.background.get();
            if !background.valid() {
                out.push(clear());
            } else {
                let transformed = monitor.transformed_size.get();
                let bg_size = background.texture_base().size.get();
                let monratio = transformed.x / transformed.y;
                let wpratio = bg_size.x / bg_size.y;
                let mut origin = Vector2D::default();
                let scale;

                if monratio > wpratio {
                    scale = transformed.x / bg_size.x;
                    origin.y = (transformed.y - bg_size.y * scale) / 2.0;
                } else {
                    scale = transformed.y / bg_size.y;
                    origin.x = (transformed.x - bg_size.x * scale) / 2.0;
                }

                if monratio != wpratio {
                    out.push(clear());
                }

                let data = TexRenderData {
                    box_: CBox::from_pos_size(origin, bg_size * scale),
                    a: monitor.background_opacity.pin().value(),
                    tex: background,
                    ..TexRenderData::default()
                };
                out.push(element(TexPassElement::new(data)));
            }
        }

        out
    }

    pub fn request_background_resource(&self) {
        if self.assets.background_resource.get().is_some() {
            return;
        }

        let pnowallpaper = ConfigValue::<Integer>::new("misc:disable_default_wallpaper");
        let pforcewallpaper = ConfigValue::<Integer>::new("misc:force_default_wallpaper");

        let forcewallpaper = pforcewallpaper.get().clamp(-1, 2);

        if pnowallpaper.get() != 0 {
            return;
        }

        if self.assets.background_path.get().is_none() {
            // get the adequate tex
            let mut tex_path = String::from("wall");
            if forcewallpaper == -1 {
                tex_path += &random_up_to(2).to_string();
            } else {
                tex_path += &pforcewallpaper.get().clamp(0, 2).to_string();
            }
            tex_path += ".png";

            // a missing image is no failed asset: HyperWM ships none (see the file header).
            let resolved = self.find_asset(&tex_path).unwrap_or_default();
            self.assets.background_path.set(Some(resolved));
        }

        let tex_path = self.assets.background_path.get().unwrap_or_default();
        if tex_path.is_empty() {
            self.assets.background_resource_failed.set(true);
            return;
        }

        let resource = Arc::new(ImageResource::new(&tex_path));

        // doesn't have to be ASP as it's passed
        let executor = MainLoopExecutor::create(|| {
            if let Some(r) = crate::render::renderer::G_RENDERER.try_pin() {
                for m in monitor_state().monitors() {
                    r.damage_monitor(&m);
                }
            }
        });
        let signaller = executor.signaller();
        resource.core().listen_finished(Arc::new(move || {
            // this is in the worker thread.
            signaller.signal();
        }));
        self.assets.background_executor.set(executor);
        self.assets.background_resource.set(Some(resource.clone()));

        let Some(gatherer) = G_ASYNC_RESOURCE_GATHERER.try_pin() else {
            log!(
                Err,
                "request_background_resource: there is no resource gatherer"
            );
            self.assets.background_resource_failed.set(true);
            return;
        };
        gatherer.enqueue(resource);
    }

    /// Without counting a miss: the first data directory that holds the file.
    pub fn find_asset(&self, filename: &str) -> Option<String> {
        for e in asset_dirs(&self.assets) {
            let p = format!("{}/hyperwm/{}", e.display(), filename);
            match Path::new(&p).try_exists() {
                Ok(true) => return Some(p),
                Ok(false) => log!(
                    Debug,
                    "resolve_asset_path: looking at {} unsuccessful: not found",
                    filename
                ),
                Err(ec) => log!(
                    Debug,
                    "resolve_asset_path: looking at {} unsuccessful: ec {}",
                    filename,
                    ec
                ),
            }
        }
        None
    }

    /// The data directory (`render::types::asset_paths`).
    pub fn resolve_asset_path(&self, filename: &str) -> String {
        match self.find_asset(filename) {
            Some(path) => path,
            None => {
                self.failed_assets_no.set(self.failed_assets_no.get() + 1);
                log!(
                    Err,
                    "resolve_asset_path: looking for {} failed (no provider found)",
                    filename
                );
                String::new()
            }
        }
    }

    pub fn load_asset(&self, filename: &str) -> Sp<dyn ITexture> {
        let full_path = self.resolve_asset_path(filename);

        if full_path.is_empty() {
            return self.assets.missing_asset_texture.get();
        }

        // any format hypertk-image decodes, not only PNG.
        let pixmap = match hypertk_image::decode_path(Path::new(&full_path), None, 1) {
            Ok(pixmap) if pixmap.width > 0 && pixmap.height > 0 => pixmap,
            _ => {
                self.failed_assets_no.set(self.failed_assets_no.get() + 1);
                log!(
                    Err,
                    "load_asset: failed to load {} (corrupt / inaccessible / not an image)",
                    full_path
                );
                return self.assets.missing_asset_texture.get();
            }
        };

        let mut pixels = pixmap.data.clone();
        for px in pixels.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        self.create_texture_argb(pixmap.width as i32, pixmap.height as i32, &pixels)
    }

    /// 512 x 512, black with two magenta quadrants.
    pub fn init_missing_asset_texture(&self) {
        const SIZE: usize = 512;
        let mut pixels = vec![0u8; SIZE * SIZE * 4];
        for y in 0..SIZE {
            for x in 0..SIZE {
                // black, source operator; magenta at (256, 0, 256, 256) and (0, 256, 256, 256).
                let magenta = (x >= 256 && y < 256) || (x < 256 && y >= 256);
                let px = &mut pixels[(y * SIZE + x) * 4..][..4];
                px.copy_from_slice(&if magenta {
                    [255, 0, 255, 255]
                } else {
                    [0, 0, 0, 255]
                });
            }
        }

        let tex = self.create_texture_argb(SIZE as i32, SIZE as i32, &pixels);

        self.assets.missing_asset_texture.set(tex);
    }

    pub fn init_assets(&self) {
        self.init_missing_asset_texture();

        self.assets.screencopy_denied_texture.set(self.render_text(
            "Permission denied to share screen",
            white(),
            20,
            false,
            "",
            0,
            400,
        ));
    }

    pub fn ensure_lock_textures_rendered(&self, load: bool) {
        if self.assets.lock_textures_loaded.get() == load {
            return;
        }

        self.assets.lock_textures_loaded.set(load);

        if load {
            // this will cause a small hitch. I don't think we can do much, other than wasting VRAM and having this loaded all the time.
            let text = |text: &str| {
                self.render_text_resource(TextResourceData {
                    text: text.to_owned(),
                    font_size: 20,
                    color: [0.92, 0.92, 0.92, 1.0],
                    align: TextAlignmentMode::Center,
                    max_size: Some(Vector2D::new(1000.0, -1.0)),
                    ..TextResourceData::default()
                })
            };
            self.assets
                .lock_dead_texture
                .set(text(lock_dead_text::GONE));
            self.assets
                .lock_dead2_texture
                .set(text(lock_dead_text::WAITING));
            self.assets
                .lock_dead3_texture
                .set(text(lock_dead_text::STARTING));
            self.assets
                .lock_dead_shell_texture
                .set(text(lock_dead_text::SHELL_GONE));

            // without a backend (a compositor that never connected one) the tty is unknown.
            let vt = G_COMPOSITOR
                .try_pin()
                .filter(|c| c.backend.valid())
                .and_then(|c| c.get_vt_nr());

            self.assets.lock_tty_text_texture.set(self.render_text(
                &format!(
                    "Running on tty {}",
                    vt.map_or_else(|| "unknown".to_owned(), |vt| vt.to_string())
                ),
                ColorRgba::new(0.9, 0.9, 0.9, 0.7),
                20,
                true,
                "",
                0,
                400,
            ));
        } else {
            self.assets.lock_dead_texture.reset();
            self.assets.lock_dead2_texture.reset();
            self.assets.lock_dead3_texture.reset();
            self.assets.lock_dead_shell_texture.reset();
            self.assets.lock_tty_text_texture.reset();
        }
    }

    /// The lock-dead screen.
    pub fn render_session_lock_missing(&self, ctx: &RenderContext, monitor: &MonitorSp) {
        for e in self.lock_missing_elements(monitor) {
            Self::add_pass_element(ctx, e);
        }
    }

    /// The pass elements of the lock-dead screen of `monitor`: the backdrop, the message and the tty text; none while
    /// a session started locked with a command (the lock screen is about to appear).
    pub fn lock_missing_elements(&self, monitor: &MonitorSp) -> Vec<Up<dyn IPassElement>> {
        let Some(compositor) = G_COMPOSITOR.try_pin() else {
            return Vec::new();
        };

        if compositor.start_locked.get() && !compositor.start_locked_command.get().is_empty() {
            return Vec::new();
        }

        let any_present = G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|lock| lock.any_session_lock_surfaces_present());
        let start_locked_waiting =
            compositor.start_locked.get() && compositor.start_locked_command.get().is_empty();
        let shell_gone = crate::embed::registration::shell_lock_owner_gone();
        drop(compositor);

        // ANY_PRESENT: render image2, without instructions. Lock still "alive", unless texture dead
        // else: render image, with instructions. Lock is gone.
        let monbox = CBox::from_pos_size(Vector2D::default(), monitor.transformed_size.get());

        let mut out = Vec::new();
        out.push(element(RectPassElement::new(RectData {
            box_: monbox,
            color: ColorRgba::new(
                LOCK_DEAD_BACKDROP[0],
                LOCK_DEAD_BACKDROP[1],
                LOCK_DEAD_BACKDROP[2],
                LOCK_DEAD_BACKDROP[3],
            ),
            ..RectData::default()
        })));

        let tex = if start_locked_waiting {
            self.assets.lock_dead3_texture.get()
        } else if shell_gone {
            self.assets.lock_dead_shell_texture.get()
        } else if any_present {
            self.assets.lock_dead2_texture.get()
        } else {
            self.assets.lock_dead_texture.get()
        };

        if tex.valid() {
            // The message is centred, and smaller if the monitor is.
            let size = tex.texture_base().size.get();
            let mon = monbox.size();
            let fit = (mon.x * 0.9 / size.x).min(mon.y * 0.9 / size.y).min(1.0);
            let shown = size * fit;
            out.push(element(TexPassElement::new(TexRenderData {
                box_: CBox::from_pos_size(
                    Vector2D::new((mon.x - shown.x) / 2.0, (mon.y - shown.y) / 2.0),
                    shown,
                ),
                tex,
                a: 1.0,
                ..TexRenderData::default()
            })));
        }

        let tty = self.assets.lock_tty_text_texture.get();
        if !any_present && tty.valid() {
            // also render text for the tty number
            let size = tty.texture_base().size.get();
            out.push(element(TexPassElement::new(TexRenderData {
                box_: CBox::from_pos_size(Vector2D::default(), size),
                tex: tty,
                a: 1.0,
                ..TexRenderData::default()
            })));
        }

        out
    }
}

/// A number in `[0, max]`.
// std's randomly seeded SipHash gives the random number; only the distribution's range is observable.
fn random_up_to(max: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};

    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
    );
    let z = hasher.finish();
    if max == u64::MAX { z } else { z % (max + 1) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::Compositor;
    use crate::embed::registration::{EmbedManager, G_EMBED_MANAGER, shell_lock_owner_gone};
    use crate::output::monitor::Monitor;
    use crate::render::texture::TextureBase;
    use hyperwm_embed::lock::{LockOwner, LockState};
    use hyperwm_embed::shell::RestartPolicy;
    use hyperwm_utils::memory::{dynamic_pointer_cast, make_shared};
    use std::rc::Rc;

    /// A texture without storage (nothing reads its pixels).
    struct TestTexture {
        base: TextureBase,
    }

    impl hyperwm_utils::memory::Object for TestTexture {}
    hyperwm_utils::impl_castable!(TestTexture: dyn ITexture);

    impl ITexture for TestTexture {
        fn texture_base(&self) -> &TextureBase {
            &self.base
        }

        fn update(&self, _drm_format: u32, _pixels: *mut u8, _stride: u32, _damage: &Region) {}
    }

    fn texture(w: f64, h: f64) -> Sp<dyn ITexture> {
        let base = TextureBase::default();
        base.size.set(Vector2D::new(w, h));
        upcast!(make_shared(TestTexture { base }), dyn ITexture)
    }

    fn monitor(w: f64, h: f64) -> MonitorSp {
        let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
        m.self_.set(m.downgrade());
        m.transformed_size.set(Vector2D::new(w, h));
        m
    }

    /// Whether `e` is the texture element drawing `tex`.
    fn draws(e: &Up<dyn IPassElement>, tex: &Sp<dyn ITexture>) -> bool {
        let el = dynamic_pointer_cast::<TexPassElement, _>(&e.downgrade());
        el.valid() && el.pin().data.borrow().tex == *tex
    }

    /// A renderer whose lock-dead textures are test textures.
    fn renderer() -> Renderer {
        let r = Renderer::default();
        r.assets.lock_dead_texture.set(texture(100.0, 50.0));
        r.assets.lock_dead2_texture.set(texture(100.0, 50.0));
        r.assets.lock_dead3_texture.set(texture(100.0, 50.0));
        r.assets.lock_dead_shell_texture.set(texture(100.0, 50.0));
        r.assets.lock_tty_text_texture.set(texture(60.0, 10.0));
        r
    }

    struct World;

    impl World {
        fn new() -> World {
            G_COMPOSITOR.set(make_unique(Compositor::new(true)));
            World
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            G_EMBED_MANAGER.reset();
            G_COMPOSITOR.reset();
        }
    }

    #[test]
    fn the_lock_dead_screen_is_wanted_when_the_lock_screen_is_missing_and_no_shell_holds_the_lock()
    {
        // (surface missing, client denied, the lock manager says missing, a shell holds the lock)
        for bits in 0u8..16 {
            let (surface_missing, denied, considered, shell) =
                (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            assert_eq!(
                lock_missing_wanted(surface_missing, denied, considered, shell),
                (surface_missing || denied) && considered && !shell,
                "{bits:04b}"
            );
        }
        // The cases that matter: a client's lock screen is gone for good; a shell that holds the lock shows its own; a
        // shell that is gone leaves the lock to the compositor (the caller passes `shell_holds_lock` false then).
        assert!(lock_missing_wanted(true, false, true, false));
        assert!(!lock_missing_wanted(true, false, true, true));
        assert!(
            !lock_missing_wanted(true, false, false, false),
            "not yet: the delay has not passed"
        );
        assert!(
            !lock_missing_wanted(false, false, true, false),
            "the lock surface is there"
        );
    }

    #[test]
    fn a_shell_lock_whose_owner_is_gone_is_the_compositors_to_show() {
        let _world = World::new();
        assert!(!shell_lock_owner_gone(), "no shell at all");

        G_EMBED_MANAGER.set(make_unique(EmbedManager::new(
            Rc::new(|| panic!("the factory is not run")),
            RestartPolicy::default(),
        )));
        let mgr = G_EMBED_MANAGER.pin();
        assert!(!shell_lock_owner_gone(), "no lock");
        mgr.lock.set(LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: false,
        });
        assert!(!shell_lock_owner_gone(), "the shell holds it");
        mgr.lock.set(LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true,
        });
        assert!(shell_lock_owner_gone(), "the shell is gone");
        mgr.lock.set(LockState::Locked {
            owner: LockOwner::Client { pid: 7 },
            owner_gone: true,
        });
        assert!(
            !shell_lock_owner_gone(),
            "a client's lock is the lock manager's"
        );
        mgr.lock.set(LockState::Unlocked);
        assert!(!shell_lock_owner_gone());
    }

    #[test]
    fn the_lock_dead_screen_picks_its_message_by_what_is_gone() {
        let _world = World::new();
        let r = renderer();
        let m = monitor(800.0, 600.0);

        // A locker that died: the backdrop, the instructions and the tty.
        let elements = r.lock_missing_elements(&m);
        assert_eq!(elements.len(), 3);
        assert!(dynamic_pointer_cast::<RectPassElement, _>(&elements[0].downgrade()).valid());
        assert!(draws(&elements[1], &r.assets.lock_dead_texture.get()));
        assert!(draws(&elements[2], &r.assets.lock_tty_text_texture.get()));

        // The message is centred and fits: 100 x 50 on 800 x 600 (the box is the texture's own size).
        let el = dynamic_pointer_cast::<TexPassElement, _>(&elements[1].downgrade());
        let b = el.pin().data.borrow().box_;
        assert_eq!((b.x, b.y, b.w, b.h), (350.0, 275.0, 100.0, 50.0));

        // A shell that is gone while it held the lock: its own message.
        G_EMBED_MANAGER.set(make_unique(EmbedManager::new(
            Rc::new(|| panic!("the factory is not run")),
            RestartPolicy::default(),
        )));
        G_EMBED_MANAGER.pin().lock.set(LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true,
        });
        let elements = r.lock_missing_elements(&m);
        assert_eq!(elements.len(), 3);
        assert!(draws(&elements[1], &r.assets.lock_dead_shell_texture.get()));

        // A session started locked waits for its lock screen; the start-locked state comes before the shell's.
        G_COMPOSITOR.pin().start_locked.set(true);
        let elements = r.lock_missing_elements(&m);
        assert!(draws(&elements[1], &r.assets.lock_dead3_texture.get()));
        // With a command that starts it nothing is drawn.
        G_COMPOSITOR
            .pin()
            .start_locked_command
            .set("lock".to_owned());
        assert!(r.lock_missing_elements(&m).is_empty());

        // Without a message texture only the backdrop is drawn.
        G_COMPOSITOR.pin().start_locked.set(false);
        G_EMBED_MANAGER.reset();
        r.assets.lock_dead_texture.reset();
        r.assets.lock_tty_text_texture.reset();
        assert_eq!(r.lock_missing_elements(&m).len(), 1);
    }

    #[test]
    fn a_message_larger_than_the_monitor_is_scaled_to_fit_it() {
        let _world = World::new();
        let r = renderer();
        r.assets.lock_dead_texture.set(texture(2000.0, 500.0));
        // 90% of 1000 x 500 is 900 x 450: the width limits, the factor is 900 / 2000 = 0.45.
        let elements = r.lock_missing_elements(&monitor(1000.0, 500.0));
        let el = dynamic_pointer_cast::<TexPassElement, _>(&elements[1].downgrade());
        let b = el.pin().data.borrow().box_;
        assert!(
            (b.w - 900.0).abs() < 1e-9 && (b.h - 225.0).abs() < 1e-9,
            "{b:?}"
        );
        assert!(
            (b.x - 50.0).abs() < 1e-9 && (b.y - 137.5).abs() < 1e-9,
            "{b:?}"
        );
    }

    #[test]
    fn without_a_compositor_there_is_no_lock_dead_screen() {
        assert!(
            Renderer::default()
                .lock_missing_elements(&monitor(10.0, 10.0))
                .is_empty()
        );
    }
}
