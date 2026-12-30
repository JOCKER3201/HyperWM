// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! A desktop window: `wl_surface` + `xdg_surface` + `xdg_toplevel`.

use std::cell::RefCell;
use std::io;
use std::rc::{Rc, Weak};
use std::time::Duration;

use crate::client::wayland::{CcWlCompositor, CcWlShm, CcWlSurface};
use crate::client::xdg_shell::{CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XdgToplevelState};
use crate::{ShmBuffer, Sink, Sp, Wl, bind};

/// Buffers kept alive after being replaced (the compositor may still read
/// them until it sends the release).
const KEPT_BUFFERS: usize = 4;

/// The names the line protocol uses for `xdg_toplevel` states, in the order
/// the compositor listed them: `maximized`, `fullscreen`, `resizing`,
/// `activated`, `tiled_left`, `tiled_right`, `tiled_top`, `tiled_bottom`,
/// `suspended`, `constrained_left`, `constrained_right`, `constrained_top`,
/// `constrained_bottom`; an unknown value is `state-<n>`. Empty list: `-`.
pub fn state_names(states: &[u32]) -> String {
    if states.is_empty() {
        return "-".to_owned();
    }
    states
        .iter()
        .map(|&s| match s {
            1 => "maximized".to_owned(),
            2 => "fullscreen".to_owned(),
            3 => "resizing".to_owned(),
            4 => "activated".to_owned(),
            5 => "tiled_left".to_owned(),
            6 => "tiled_right".to_owned(),
            7 => "tiled_top".to_owned(),
            8 => "tiled_bottom".to_owned(),
            9 => "suspended".to_owned(),
            10 => "constrained_left".to_owned(),
            11 => "constrained_right".to_owned(),
            12 => "constrained_top".to_owned(),
            13 => "constrained_bottom".to_owned(),
            n => format!("state-{n}"),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// How a [`Toplevel`] starts.
#[derive(Clone, Debug)]
pub struct ToplevelOptions {
    /// `xdg_toplevel.set_app_id`.
    pub app_id: String,
    /// `xdg_toplevel.set_title`.
    pub title: String,
    /// Buffer size used when the compositor leaves the size to the client
    /// (a configure with width or height 0).
    pub size: (i32, i32),
    /// `xdg_toplevel.set_min_size`, sent before the first commit.
    pub min_size: Option<(i32, i32)>,
    /// `xdg_toplevel.set_max_size`, sent before the first commit.
    pub max_size: Option<(i32, i32)>,
    /// Request fullscreen before the first commit.
    pub fullscreen: bool,
    /// Request maximized before the first commit.
    pub maximized: bool,
    /// Fill colour of the buffers (`0xAARRGGBB`).
    pub color: u32,
    /// Acknowledge each configure and commit a buffer of the configured size
    /// at once. Switch off to drive the commit sequence by hand.
    pub auto_commit: bool,
    /// Keep the window after `xdg_toplevel.close` (the event is still
    /// reported).
    pub ignore_close: bool,
}

impl Default for ToplevelOptions {
    fn default() -> Self {
        ToplevelOptions {
            app_id: "hyperwm-test-window".to_owned(),
            title: "hyperwm-test-window".to_owned(),
            size: (640, 480),
            min_size: None,
            max_size: None,
            fullscreen: false,
            maximized: false,
            color: 0xff40_80c0,
            auto_commit: true,
            ignore_close: false,
        }
    }
}

struct Pending {
    width: i32,
    height: i32,
    states: Vec<u32>,
}

struct State {
    /// Size of the next buffer.
    size: (i32, i32),
    pending: Option<Pending>,
    configured: bool,
    closed: bool,
    configures: u32,
    last_serial: u32,
    last_states: Vec<u32>,
    buffers: Vec<ShmBuffer>,
}

struct Inner {
    surface: Sp<CcWlSurface>,
    xdg_surface: Sp<CcXdgSurface>,
    toplevel: Sp<CcXdgToplevel>,
    shm: Sp<CcWlShm>,
    _wm_base: Sp<CcXdgWmBase>,
    _compositor: Sp<CcWlCompositor>,
    sink: Sink,
    options: ToplevelOptions,
    state: RefCell<State>,
}

/// A window. Reports `configure ...` and `close` lines through its sink.
pub struct Toplevel {
    inner: Rc<Inner>,
}

impl Toplevel {
    /// Creates the surface, applies the options and sends the initial commit
    /// (without a buffer), which makes the compositor send the first
    /// configure. Call [`Toplevel::wait_configured`] to finish the map.
    pub fn new(wl: &Wl, sink: Sink, options: ToplevelOptions) -> io::Result<Toplevel> {
        let missing = |name: &str| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("the compositor does not announce {name}"),
            )
        };
        let compositor = bind!(wl, CcWlCompositor).ok_or_else(|| missing("wl_compositor"))?;
        let shm = bind!(wl, CcWlShm).ok_or_else(|| missing("wl_shm"))?;
        let wm_base = bind!(wl, CcXdgWmBase).ok_or_else(|| missing("xdg_wm_base"))?;
        wm_base.set_ping(|base, serial| base.send_pong(serial));
        let broken = || io::Error::new(io::ErrorKind::BrokenPipe, "request failed");
        let surface = CcWlSurface::new(compositor.send_create_surface().ok_or_else(broken)?);
        let xdg_surface =
            CcXdgSurface::new(wm_base.send_get_xdg_surface(&surface).ok_or_else(broken)?);
        let toplevel = CcXdgToplevel::new(xdg_surface.send_get_toplevel().ok_or_else(broken)?);

        let inner = Rc::new(Inner {
            surface,
            xdg_surface,
            toplevel,
            shm,
            _wm_base: wm_base,
            _compositor: compositor,
            sink,
            state: RefCell::new(State {
                size: options.size,
                pending: None,
                configured: false,
                closed: false,
                configures: 0,
                last_serial: 0,
                last_states: Vec::new(),
                buffers: Vec::new(),
            }),
            options: options.clone(),
        });
        install_handlers(&inner);

        let t = &inner.toplevel;
        t.send_set_app_id(&options.app_id);
        t.send_set_title(&options.title);
        if let Some((w, h)) = options.min_size {
            t.send_set_min_size(w, h);
        }
        if let Some((w, h)) = options.max_size {
            t.send_set_max_size(w, h);
        }
        if options.maximized {
            t.send_set_maximized();
        }
        if options.fullscreen {
            t.send_set_fullscreen(None);
        }
        inner.surface.send_commit();
        Ok(Toplevel { inner })
    }

    /// Dispatches events until the first configure was acknowledged (and,
    /// with `auto_commit`, answered by a buffer), then does one round trip.
    pub fn wait_configured(&self, wl: &Wl, timeout: Duration) -> io::Result<()> {
        wl.dispatch_until(timeout, || self.inner.state.borrow().configured)?;
        wl.roundtrip(timeout)
    }

    /// Whether a configure was acknowledged.
    pub fn is_configured(&self) -> bool {
        self.inner.state.borrow().configured
    }

    /// Whether `xdg_toplevel.close` was received and not ignored.
    pub fn is_closed(&self) -> bool {
        self.inner.state.borrow().closed
    }

    /// How many configure sequences were acknowledged.
    pub fn configure_count(&self) -> u32 {
        self.inner.state.borrow().configures
    }

    /// The serial of the last acknowledged configure.
    pub fn last_serial(&self) -> u32 {
        self.inner.state.borrow().last_serial
    }

    /// The states of the last acknowledged configure.
    pub fn states(&self) -> Vec<u32> {
        self.inner.state.borrow().last_states.clone()
    }

    /// Whether the last acknowledged configure carried `state`.
    pub fn has_state(&self, state: XdgToplevelState) -> bool {
        self.inner.state.borrow().last_states.contains(&state.0)
    }

    /// The size the next buffer gets.
    pub fn size(&self) -> (i32, i32) {
        self.inner.state.borrow().size
    }

    /// The `wl_surface`.
    pub fn surface(&self) -> &Sp<CcWlSurface> {
        &self.inner.surface
    }

    /// The `xdg_surface`.
    pub fn xdg_surface(&self) -> &Sp<CcXdgSurface> {
        &self.inner.xdg_surface
    }

    /// The `xdg_toplevel`.
    pub fn xdg_toplevel(&self) -> &Sp<CcXdgToplevel> {
        &self.inner.toplevel
    }

    /// `xdg_toplevel.set_title` (takes effect without a commit).
    pub fn set_title(&self, title: &str) {
        self.inner.toplevel.send_set_title(title);
    }

    /// `xdg_toplevel.set_app_id`.
    pub fn set_app_id(&self, app_id: &str) {
        self.inner.toplevel.send_set_app_id(app_id);
    }

    /// `xdg_toplevel.set_min_size`, committed.
    pub fn set_min_size(&self, width: i32, height: i32) {
        self.inner.toplevel.send_set_min_size(width, height);
        self.inner.surface.send_commit();
    }

    /// `xdg_toplevel.set_max_size`, committed.
    pub fn set_max_size(&self, width: i32, height: i32) {
        self.inner.toplevel.send_set_max_size(width, height);
        self.inner.surface.send_commit();
    }

    /// Requests or leaves fullscreen.
    pub fn set_fullscreen(&self, on: bool) {
        if on {
            self.inner.toplevel.send_set_fullscreen(None);
        } else {
            self.inner.toplevel.send_unset_fullscreen();
        }
    }

    /// Requests or leaves the maximized state.
    pub fn set_maximized(&self, on: bool) {
        if on {
            self.inner.toplevel.send_set_maximized();
        } else {
            self.inner.toplevel.send_unset_maximized();
        }
    }

    /// `xdg_toplevel.set_minimized`.
    pub fn set_minimized(&self) {
        self.inner.toplevel.send_set_minimized();
    }

    /// Changes the size of the buffers and commits a new one of that size.
    pub fn resize(&self, width: i32, height: i32) -> io::Result<()> {
        self.inner.state.borrow_mut().size = (width, height);
        self.inner.commit_buffer()
    }

    /// Attaches a fresh buffer of the current size and commits.
    pub fn commit_buffer(&self) -> io::Result<()> {
        self.inner.commit_buffer()
    }

    /// Destroys the toplevel, the `xdg_surface` and the surface, in that
    /// order. The window unmaps.
    pub fn destroy(&self) {
        self.inner.toplevel.send_destroy();
        self.inner.xdg_surface.send_destroy();
        self.inner.surface.send_destroy();
    }
}

impl Inner {
    fn commit_buffer(&self) -> io::Result<()> {
        let (w, h) = self.state.borrow().size;
        let buffer = ShmBuffer::new(&self.shm, w.max(1), h.max(1), self.options.color)?;
        self.surface.send_attach(Some(buffer.buffer()), 0, 0);
        self.surface
            .send_damage_buffer(0, 0, buffer.width(), buffer.height());
        self.surface.send_commit();
        let mut state = self.state.borrow_mut();
        state.buffers.push(buffer);
        let newest = state.buffers.len() - 1;
        let mut index = 0;
        state.buffers.retain(|b| {
            let keep = index == newest || !b.is_released();
            index += 1;
            keep
        });
        while state.buffers.len() > KEPT_BUFFERS {
            state.buffers.remove(0);
        }
        Ok(())
    }
}

fn install_handlers(inner: &Rc<Inner>) {
    let weak: Weak<Inner> = Rc::downgrade(inner);

    let w = weak.clone();
    inner
        .toplevel
        .set_configure(move |_, width, height, states| {
            let Some(this) = w.upgrade() else { return };
            let states: Vec<u32> = states
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_ne_bytes(*c))
                .collect();
            (this.sink)(&format!(
                "configure {width} {height} {}",
                state_names(&states)
            ));
            this.state.borrow_mut().pending = Some(Pending {
                width,
                height,
                states,
            });
        });

    let w = weak.clone();
    inner.xdg_surface.set_configure(move |xdg, serial| {
        let Some(this) = w.upgrade() else { return };
        xdg.send_ack_configure(serial);
        {
            let mut state = this.state.borrow_mut();
            if let Some(p) = state.pending.take() {
                if p.width > 0 && p.height > 0 {
                    state.size = (p.width, p.height);
                }
                state.last_states = p.states;
            }
            state.last_serial = serial;
            state.configures += 1;
        }
        if this.options.auto_commit
            && let Err(e) = this.commit_buffer()
        {
            eprintln!("hyperwm-acceptance-wl: cannot commit a buffer: {e}");
        }
        this.state.borrow_mut().configured = true;
    });

    let w = weak;
    inner.toplevel.set_close(move |_| {
        let Some(this) = w.upgrade() else { return };
        (this.sink)("close");
        if !this.options.ignore_close {
            this.state.borrow_mut().closed = true;
        }
    });
}
