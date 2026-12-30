// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit overlays; docs/PICTURE.md.
//
// The resource gatherer is a worker thread that renders queued resources; the surface of a resource is `ResourceAsset`'s ARGB8888 pixels (premultiplied, the CAIRO_FORMAT_ARGB32 layout), produced by hypertk-image (images, SVG) and hypertk-text (text, `render::text_engine`).
// Resources are held as `Arc<dyn IAsyncResource>`; the ready flag, the finished event and the awaiting condition variable are one `ResourceCore` (a mutex, a condition variable and the callbacks), and `render` receives the worker's `WorkerEnv` (the shared text engine).
// The worker waits on its condition variable without a timeout (the wake-up flag is set under the lock, so no wake-up is lost); a resource that panics while rendering finishes without an asset instead of ending the worker.
// A resource that cannot be rendered (an image that does not decode, a text without fonts) is `ready()` without an `asset()`.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use hyperwm_utils::math::Vector2D;

use crate::render::text_engine::{FontSource, TextEngineShared, TextSpec};

/// What a finished resource rendered.
#[derive(Clone, Debug, Default)]
pub struct ResourceAsset {
    /// ARGB8888 pixels (B, G, R, A in memory), premultiplied, `stride` bytes per row.
    pub pixels: Vec<u8>,
    /// Bytes per row.
    pub stride: u32,
    /// The pixel size.
    pub pixel_size: Vector2D,
}

/// A callback for when a resource has finished: it runs on the worker thread.
pub type FinishedCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct CoreState {
    ready: bool,
    asset: Option<ResourceAsset>,
    finished: Vec<FinishedCallback>,
}

/// The state every resource shares: the ready flag, the asset and the finished callbacks.
#[derive(Default)]
pub struct ResourceCore {
    state: Mutex<CoreState>,
    cv: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ResourceCore {
    /// The ready.
    pub fn ready(&self) -> bool {
        lock(&self.state).ready
    }

    pub fn asset(&self) -> Option<ResourceAsset> {
        lock(&self.state).asset.clone()
    }

    /// The callback runs on the worker thread once the resource is rendered.
    pub fn listen_finished(&self, callback: FinishedCallback) {
        lock(&self.state).finished.push(callback);
    }

    /// The end of `render()` as the worker does it: the asset is set, the awaiting thread is woken, the ready flag becomes
    /// true and the finished callbacks fire.
    pub fn finish(&self, asset: Option<ResourceAsset>) {
        let callbacks = {
            let mut state = lock(&self.state);
            state.asset = asset;
            state.ready = true;
            state.finished.clone()
        };
        self.cv.notify_all();
        for callback in callbacks {
            callback();
        }
    }

    /// `await`: blocks until the resource is finished.
    pub fn wait(&self) {
        let mut state = lock(&self.state);
        while !state.ready {
            state = self.cv.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// What the worker thread gives a resource to render with.
pub struct WorkerEnv<'a> {
    /// The text engine (fonts, shaping, glyphs).
    pub text: &'a TextEngineShared,
}

/// An asynchronously rendered resource.
pub trait IAsyncResource: Send + Sync {
    /// Runs on the worker thread and ends with `core().finish(..)`.
    fn render(&self, env: &WorkerEnv<'_>);
    /// The shared state.
    fn core(&self) -> &ResourceCore;
    /// The ready.
    fn ready(&self) -> bool {
        self.core().ready()
    }
    /// Once `ready()`.
    fn asset(&self) -> Option<ResourceAsset> {
        self.core().asset()
    }
}

/// The text alignment mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlignmentMode {
    /// `TEXT_ALIGN_LEFT`.
    #[default]
    Left = 0,
    /// `TEXT_ALIGN_CENTER`.
    Center,
    /// `TEXT_ALIGN_RIGHT`.
    Right,
}

/// The text resource data (cairo's antialias and hint style are hypertk-text's own).
#[derive(Clone, Debug, PartialEq)]
pub struct TextResourceData {
    /// `text` (Pango markup; text that is not valid markup is drawn as it is).
    pub text: String,
    /// `font`: a Pango font description (`Sans Bold`).
    pub font: String,
    /// In points (96 dpi, so 4/3 pixels each).
    pub font_size: usize,
    /// `color`: sRGB; the alpha is not used.
    pub color: [f32; 4],
    /// `align`.
    pub align: TextAlignmentMode,
    /// A negative component is no limit.
    pub max_size: Option<Vector2D>,
    /// `ellipsize` (only with `max_size`).
    pub ellipsize: bool,
    /// `wrap` (only with `max_size`).
    pub wrap: bool,
    /// `weight`: negative keeps the font description's.
    pub weight: i32,
    /// `italic`: negative keeps the font description's.
    pub italic: i32,
}

impl Default for TextResourceData {
    fn default() -> Self {
        TextResourceData {
            text: "Sample Text".to_owned(),
            font: "Sans Serif".to_owned(),
            font_size: 16,
            color: [1.0, 1.0, 1.0, 1.0],
            align: TextAlignmentMode::Left,
            max_size: None,
            ellipsize: false,
            wrap: true,
            weight: -1,
            italic: -1,
        }
    }
}

impl TextResourceData {
    /// What rendering the text resource does with the data, as a description for the text engine.
    pub fn spec(&self) -> TextSpec {
        let max = self.max_size;
        TextSpec {
            text: self.text.clone(),
            markup: true,
            font: self.font.clone(),
            family_list: false,
            // pango_font_description_set_size: points, at pangocairo's 96 dpi.
            size_px: self.font_size as f32 * 96.0 / 72.0,
            color: [self.color[0], self.color[1], self.color[2], 1.0],
            weight: (self.weight >= 0).then_some(self.weight.min(i32::from(u16::MAX)) as u16),
            italic: (self.italic >= 0).then_some(self.italic != 0),
            align: self.align,
            max_width: max.filter(|m| m.x >= 0.0).map(|m| m.x as f32),
            max_height: max.filter(|m| m.y >= 0.0).map(|m| m.y as f32),
            ellipsize: self.ellipsize && max.is_some(),
            max_lines: None,
            wrap_chars: self.wrap && max.is_some(),
            ink_extents: false,
        }
    }
}

/// A text rendered on the worker thread.
pub struct TextResource {
    data: TextResourceData,
    core: ResourceCore,
}

impl TextResource {
    /// Creates a new instance.
    pub fn new(data: TextResourceData) -> TextResource {
        TextResource {
            data,
            core: ResourceCore::default(),
        }
    }
}

impl IAsyncResource for TextResource {
    fn render(&self, env: &WorkerEnv<'_>) {
        let asset = env.text.render(&self.data.spec());
        self.core
            .finish((asset.pixel_size.x > 0.0 && asset.pixel_size.y > 0.0).then_some(asset));
    }

    fn core(&self) -> &ResourceCore {
        &self.core
    }
}

/// What an image resource is made of.
enum ImageSource {
    /// The path.
    Path(String),
    /// And the SVG constructor: encoded bytes and the size an SVG is rendered at.
    Data {
        bytes: Vec<u8>,
        size: Option<(u32, u32)>,
    },
}

/// An image decoded on the worker thread.
pub struct ImageResource {
    source: ImageSource,
    core: ResourceCore,
}

impl ImageResource {
    /// PNG, JPEG, WebP or SVG by the file's contents.
    pub fn new(path: &str) -> ImageResource {
        ImageResource {
            source: ImageSource::Path(path.to_owned()),
            core: ResourceCore::default(),
        }
    }

    /// Encoded bytes; `size` is where an SVG is fitted (none: its own size).
    pub fn from_data(bytes: Vec<u8>, size: Option<(u32, u32)>) -> ImageResource {
        ImageResource {
            source: ImageSource::Data { bytes, size },
            core: ResourceCore::default(),
        }
    }

    /// SVG source fitted into `size`.
    pub fn from_svg(svg: &str, size: (u32, u32)) -> ImageResource {
        ImageResource::from_data(svg.as_bytes().to_vec(), Some(size))
    }
}

/// An image's pixels as a resource asset: hypertk-image's premultiplied RGBA is cairo's premultiplied ARGB32 once the
/// bytes are swapped to B, G, R, A.
fn asset_from_pixmap(pixmap: &hypertk_image::Pixmap) -> ResourceAsset {
    let mut pixels = pixmap.data.clone();
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    ResourceAsset {
        pixels,
        stride: pixmap.width * 4,
        pixel_size: Vector2D::new(f64::from(pixmap.width), f64::from(pixmap.height)),
    }
}

impl IAsyncResource for ImageResource {
    fn render(&self, _env: &WorkerEnv<'_>) {
        let decoded = match &self.source {
            ImageSource::Path(path) => {
                hypertk_image::decode_path(std::path::Path::new(path), None, 1)
            }
            ImageSource::Data { bytes, size } => hypertk_image::decode(bytes, *size, 1),
        };
        match decoded {
            Ok(pixmap) if pixmap.width > 0 && pixmap.height > 0 => {
                self.core.finish(Some(asset_from_pixmap(&pixmap)))
            }
            Ok(_) => self.core.finish(None),
            Err(error) => {
                crate::log!(Err, "ImageResource: failed to decode the image: {}", error);
                self.core.finish(None);
            }
        }
    }

    fn core(&self) -> &ResourceCore {
        &self.core
    }
}

#[derive(Default)]
struct Queue {
    targets: VecDeque<Arc<dyn IAsyncResource>>,
    exit: bool,
}

struct GathererShared {
    queue: Mutex<Queue>,
    wake: Condvar,
    text: TextEngineShared,
}

/// A worker thread that renders queued resources.
pub struct AsyncResourceGatherer {
    shared: Arc<GathererShared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Whether the worker thread runs; without it resources render on the calling thread.
    // Creating the thread can fail; a gatherer without a worker renders where it is asked.
    worker_running: bool,
}

fn worker(shared: Arc<GathererShared>) {
    // The fonts are loaded while nothing asks for them yet, so that the first text does not wait for the scan.
    shared.text.warm_up();
    let env = WorkerEnv { text: &shared.text };

    loop {
        let requests: Vec<Arc<dyn IAsyncResource>> = {
            let mut queue = lock(&shared.queue);
            while queue.targets.is_empty() && !queue.exit {
                queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
            if queue.exit {
                // Whoever still waits for a resource is let go.
                let left: Vec<_> = queue.targets.drain(..).collect();
                drop(queue);
                for r in left {
                    r.core().finish(None);
                }
                return;
            }
            queue.targets.drain(..).collect()
        };

        for r in requests {
            if catch_unwind(AssertUnwindSafe(|| r.render(&env))).is_err() {
                crate::log!(
                    Err,
                    "AsyncResourceGatherer: a resource panicked while rendering"
                );
                if !r.ready() {
                    r.core().finish(None);
                }
            }
        }
    }
}

impl AsyncResourceGatherer {
    /// Starts the worker thread; the fonts are the system's.
    pub fn new() -> AsyncResourceGatherer {
        AsyncResourceGatherer::with_fonts(FontSource::System)
    }

    /// The gatherer over another set of fonts (tests).
    pub fn with_fonts(fonts: FontSource) -> AsyncResourceGatherer {
        let shared = Arc::new(GathererShared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            text: TextEngineShared::new(fonts),
        });
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("resource-gatherer".to_owned())
                .spawn(move || worker(shared))
                .map_err(|e| {
                    crate::log!(
                        Crit,
                        "AsyncResourceGatherer: cannot start the worker thread: {}",
                        e
                    )
                })
                .ok()
        };
        let worker_running = thread.is_some();
        AsyncResourceGatherer {
            shared,
            thread: Mutex::new(thread),
            worker_running,
        }
    }

    pub fn enqueue(&self, resource: Arc<dyn IAsyncResource>) {
        if !self.worker_running {
            resource.render(&WorkerEnv {
                text: &self.shared.text,
            });
            if !resource.ready() {
                resource.core().finish(None);
            }
            return;
        }
        lock(&self.shared.queue).targets.push_back(resource);
        self.shared.wake.notify_all();
    }

    /// Waits until the resource is rendered.
    pub fn await_resource(&self, resource: Arc<dyn IAsyncResource>) {
        resource.core().wait();
    }

    /// The text engine the worker uses (also for text drawn on the calling thread: `render_text`).
    pub fn text(&self) -> &TextEngineShared {
        &self.shared.text
    }
}

impl Default for AsyncResourceGatherer {
    fn default() -> Self {
        AsyncResourceGatherer::new()
    }
}

impl Drop for AsyncResourceGatherer {
    /// Releases the resources.
    fn drop(&mut self) {
        lock(&self.shared.queue).exit = true;
        self.shared.wake.notify_all();
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
    }
}

hyperwm_utils::global!(
    /// The g async resource gatherer.
    pub static G_ASYNC_RESOURCE_GATHERER: AsyncResourceGatherer
);

impl hyperwm_utils::memory::Object for AsyncResourceGatherer {}
