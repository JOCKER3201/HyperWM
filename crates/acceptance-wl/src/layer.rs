// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! A layer surface (`zwlr_layer_shell_v1`).

use std::cell::RefCell;
use std::io;
use std::rc::{Rc, Weak};
use std::time::Duration;

use crate::client::wayland::{CcWlCompositor, CcWlOutput, CcWlShm, CcWlSurface};
use crate::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer, ZwlrLayerSurfaceV1Anchor,
    ZwlrLayerSurfaceV1KeyboardInteractivity,
};
use crate::{ShmBuffer, Sink, Sp, Wl, bind};

/// The layer a surface lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Below everything.
    Background,
    /// Above the background, below windows.
    Bottom,
    /// Above windows.
    Top,
    /// Above everything, including fullscreen windows.
    Overlay,
}

impl Layer {
    /// Parses `background`, `bottom`, `top` or `overlay`.
    pub fn parse(text: &str) -> Option<Layer> {
        match text {
            "background" => Some(Layer::Background),
            "bottom" => Some(Layer::Bottom),
            "top" => Some(Layer::Top),
            "overlay" => Some(Layer::Overlay),
            _ => None,
        }
    }

    fn protocol(self) -> ZwlrLayerShellV1Layer {
        match self {
            Layer::Background => ZwlrLayerShellV1Layer::BACKGROUND,
            Layer::Bottom => ZwlrLayerShellV1Layer::BOTTOM,
            Layer::Top => ZwlrLayerShellV1Layer::TOP,
            Layer::Overlay => ZwlrLayerShellV1Layer::OVERLAY,
        }
    }
}

/// Parses a keyboard interactivity name (`none`, `exclusive`, `on-demand`).
pub fn parse_keyboard(text: &str) -> Option<ZwlrLayerSurfaceV1KeyboardInteractivity> {
    match text {
        "none" => Some(ZwlrLayerSurfaceV1KeyboardInteractivity::NONE),
        "exclusive" => Some(ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE),
        "on-demand" => Some(ZwlrLayerSurfaceV1KeyboardInteractivity::ON_DEMAND),
        _ => None,
    }
}

/// Parses a comma list of `top`, `bottom`, `left`, `right` into anchor bits.
pub fn parse_anchor(text: &str) -> Option<ZwlrLayerSurfaceV1Anchor> {
    let mut bits = 0;
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        bits |= match part {
            "top" => ZwlrLayerSurfaceV1Anchor::TOP.0,
            "bottom" => ZwlrLayerSurfaceV1Anchor::BOTTOM.0,
            "left" => ZwlrLayerSurfaceV1Anchor::LEFT.0,
            "right" => ZwlrLayerSurfaceV1Anchor::RIGHT.0,
            _ => return None,
        };
    }
    Some(ZwlrLayerSurfaceV1Anchor(bits))
}

/// How a [`LayerSurface`] starts.
#[derive(Clone, Debug)]
pub struct LayerOptions {
    /// The surface's namespace.
    pub namespace: String,
    /// The layer.
    pub layer: Layer,
    /// Anchor edges as protocol bits (see [`parse_anchor`]).
    pub anchor: u32,
    /// Requested size; 0 in a dimension lets an anchored pair of edges decide.
    pub size: (u32, u32),
    /// Exclusive zone.
    pub exclusive_zone: i32,
    /// Margins: top, right, bottom, left.
    pub margin: (i32, i32, i32, i32),
    /// Keyboard interactivity.
    pub keyboard: ZwlrLayerSurfaceV1KeyboardInteractivity,
    /// Output name (`wl_output.name`); `None` lets the compositor choose.
    pub output: Option<String>,
    /// Fill colour of the buffers (`0xAARRGGBB`).
    pub color: u32,
}

impl Default for LayerOptions {
    fn default() -> Self {
        LayerOptions {
            namespace: "hyperwm-test-layer".to_owned(),
            layer: Layer::Top,
            anchor: ZwlrLayerSurfaceV1Anchor::TOP.0
                | ZwlrLayerSurfaceV1Anchor::LEFT.0
                | ZwlrLayerSurfaceV1Anchor::RIGHT.0,
            size: (0, 30),
            exclusive_zone: 30,
            margin: (0, 0, 0, 0),
            keyboard: ZwlrLayerSurfaceV1KeyboardInteractivity::NONE,
            output: None,
            color: 0xffc0_8040,
        }
    }
}

struct State {
    /// Size of the next buffer.
    size: (i32, i32),
    configured: bool,
    closed: bool,
    configures: u32,
    buffers: Vec<ShmBuffer>,
}

struct Inner {
    surface: Sp<CcWlSurface>,
    layer_surface: Sp<CcZwlrLayerSurfaceV1>,
    shm: Sp<CcWlShm>,
    _shell: Sp<CcZwlrLayerShellV1>,
    _compositor: Sp<CcWlCompositor>,
    sink: Sink,
    color: u32,
    state: RefCell<State>,
}

/// A layer surface. Reports `configure <w> <h> -` and `close` lines through
/// its sink.
pub struct LayerSurface {
    inner: Rc<Inner>,
}

impl LayerSurface {
    /// Creates the surface, applies the options and sends the initial commit.
    /// Call [`LayerSurface::wait_configured`] to finish the map.
    pub fn new(wl: &Wl, sink: Sink, options: LayerOptions) -> io::Result<LayerSurface> {
        let missing = |name: &str| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("the compositor does not announce {name}"),
            )
        };
        let compositor = bind!(wl, CcWlCompositor).ok_or_else(|| missing("wl_compositor"))?;
        let shm = bind!(wl, CcWlShm).ok_or_else(|| missing("wl_shm"))?;
        let shell = bind!(wl, CcZwlrLayerShellV1).ok_or_else(|| missing("zwlr_layer_shell_v1"))?;
        let broken = || io::Error::new(io::ErrorKind::BrokenPipe, "request failed");

        // Outputs are only needed to resolve a name to a `wl_output`.
        let output: Option<Sp<CcWlOutput>> = match &options.output {
            None => None,
            Some(name) => Some(find_output(wl, name)?),
        };
        let surface = CcWlSurface::new(compositor.send_create_surface().ok_or_else(broken)?);
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            shell
                .send_get_layer_surface(
                    &surface,
                    output.as_deref(),
                    options.layer.protocol(),
                    &options.namespace,
                )
                .ok_or_else(broken)?,
        );
        let inner = Rc::new(Inner {
            surface,
            layer_surface,
            shm,
            _shell: shell,
            _compositor: compositor,
            sink,
            color: options.color,
            state: RefCell::new(State {
                size: (options.size.0.max(1) as i32, options.size.1.max(1) as i32),
                configured: false,
                closed: false,
                configures: 0,
                buffers: Vec::new(),
            }),
        });
        install_handlers(&inner);
        let ls = &inner.layer_surface;
        ls.send_set_size(options.size.0, options.size.1);
        ls.send_set_anchor(ZwlrLayerSurfaceV1Anchor(options.anchor));
        ls.send_set_exclusive_zone(options.exclusive_zone);
        let (t, r, b, l) = options.margin;
        ls.send_set_margin(t, r, b, l);
        ls.send_set_keyboard_interactivity(options.keyboard);
        inner.surface.send_commit();
        Ok(LayerSurface { inner })
    }

    /// Dispatches events until the first configure was acknowledged and
    /// answered by a buffer, then does one round trip.
    pub fn wait_configured(&self, wl: &Wl, timeout: Duration) -> io::Result<()> {
        wl.dispatch_until(timeout, || self.inner.state.borrow().configured)?;
        wl.roundtrip(timeout)
    }

    /// Whether a configure was acknowledged.
    pub fn is_configured(&self) -> bool {
        self.inner.state.borrow().configured
    }

    /// Whether the compositor closed the surface.
    pub fn is_closed(&self) -> bool {
        self.inner.state.borrow().closed
    }

    /// How many configures were acknowledged.
    pub fn configure_count(&self) -> u32 {
        self.inner.state.borrow().configures
    }

    /// The size of the last configure that decided one (0 replaced by the
    /// requested size).
    pub fn size(&self) -> (i32, i32) {
        self.inner.state.borrow().size
    }

    /// The `wl_surface`.
    pub fn surface(&self) -> &Sp<CcWlSurface> {
        &self.inner.surface
    }

    /// The `zwlr_layer_surface_v1`.
    pub fn layer_surface(&self) -> &Sp<CcZwlrLayerSurfaceV1> {
        &self.inner.layer_surface
    }

    /// Requests a new size and commits.
    pub fn set_size(&self, width: u32, height: u32) {
        self.inner.layer_surface.send_set_size(width, height);
        self.inner.surface.send_commit();
    }

    /// Changes the exclusive zone and commits.
    pub fn set_exclusive_zone(&self, zone: i32) {
        self.inner.layer_surface.send_set_exclusive_zone(zone);
        self.inner.surface.send_commit();
    }

    /// Changes the keyboard interactivity and commits.
    pub fn set_keyboard(&self, mode: ZwlrLayerSurfaceV1KeyboardInteractivity) {
        self.inner
            .layer_surface
            .send_set_keyboard_interactivity(mode);
        self.inner.surface.send_commit();
    }

    /// Moves the surface to another layer and commits.
    pub fn set_layer(&self, layer: Layer) {
        self.inner.layer_surface.send_set_layer(layer.protocol());
        self.inner.surface.send_commit();
    }

    /// Changes the anchor and commits.
    pub fn set_anchor(&self, anchor: ZwlrLayerSurfaceV1Anchor) {
        self.inner.layer_surface.send_set_anchor(anchor);
        self.inner.surface.send_commit();
    }

    /// Changes the margins and commits.
    pub fn set_margin(&self, top: i32, right: i32, bottom: i32, left: i32) {
        self.inner
            .layer_surface
            .send_set_margin(top, right, bottom, left);
        self.inner.surface.send_commit();
    }

    /// Destroys the layer surface and the surface.
    pub fn destroy(&self) {
        self.inner.layer_surface.send_destroy();
        self.inner.surface.send_destroy();
    }
}

impl Inner {
    fn commit_buffer(&self) -> io::Result<()> {
        let (w, h) = self.state.borrow().size;
        let buffer = ShmBuffer::new(&self.shm, w.max(1), h.max(1), self.color)?;
        self.surface.send_attach(Some(buffer.buffer()), 0, 0);
        self.surface
            .send_damage_buffer(0, 0, buffer.width(), buffer.height());
        self.surface.send_commit();
        let mut state = self.state.borrow_mut();
        state.buffers.push(buffer);
        while state.buffers.len() > 4 {
            state.buffers.remove(0);
        }
        Ok(())
    }
}

fn install_handlers(inner: &Rc<Inner>) {
    let weak: Weak<Inner> = Rc::downgrade(inner);
    let w = weak.clone();
    inner
        .layer_surface
        .set_configure(move |layer_surface, serial, width, height| {
            let Some(this) = w.upgrade() else { return };
            layer_surface.send_ack_configure(serial);
            (this.sink)(&format!("configure {width} {height} -"));
            {
                let mut state = this.state.borrow_mut();
                if width > 0 {
                    state.size.0 = width as i32;
                }
                if height > 0 {
                    state.size.1 = height as i32;
                }
                state.configures += 1;
            }
            if let Err(e) = this.commit_buffer() {
                eprintln!("hyperwm-acceptance-wl: cannot commit a buffer: {e}");
            }
            this.state.borrow_mut().configured = true;
        });
    let w = weak;
    inner.layer_surface.set_closed(move |_| {
        let Some(this) = w.upgrade() else { return };
        (this.sink)("close");
        this.state.borrow_mut().closed = true;
    });
}

/// Binds every `wl_output`, waits for the names and returns the one called
/// `name`.
fn find_output(wl: &Wl, name: &str) -> io::Result<Sp<CcWlOutput>> {
    let outputs: Vec<(Sp<CcWlOutput>, Rc<RefCell<String>>)> = wl
        .bind_all(
            <CcWlOutput as crate::proxy::ProxyWrapper>::INTERFACE,
            <CcWlOutput as crate::proxy::ProxyWrapper>::INTERFACE.version,
        )
        .into_iter()
        .map(|proxy| {
            let output = CcWlOutput::new(proxy);
            let output_name = Rc::new(RefCell::new(String::new()));
            let target = output_name.clone();
            output.set_name(move |_, n| *target.borrow_mut() = n.to_owned());
            (output, output_name)
        })
        .collect();
    wl.roundtrip(Duration::from_secs(5))?;
    outputs
        .into_iter()
        .find(|(_, n)| *n.borrow() == name)
        .map(|(o, _)| o)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no output named {name}")))
}
