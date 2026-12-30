// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Start-up, main loop and a plain toplevel window shared by the scenario
//! clients.
//!
//! Every scenario client is a separate program that the harness starts inside
//! a private instance. It talks to the harness through a line protocol: the
//! test writes one command per line to standard input, the client answers on
//! standard output (the exact lines are documented in each client).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::rc::Rc;

use hyperwm_acceptance_wl::client::wayland::{
    CcWlBuffer, CcWlCompositor, CcWlShm, CcWlShmPool, CcWlSurface, WlShmFormat,
};
use hyperwm_acceptance_wl::client::xdg_shell::{CcXdgSurface, CcXdgToplevel, CcXdgWmBase};
use hyperwm_acceptance_wl::{Flow, Sp, StdinLines, Wl, bind, run_loop};
use rustix::fs::{MemfdFlags, memfd_create};

/// How many replaced buffers a window keeps alive: the compositor may still
/// read them until it sends the release.
const KEPT_BUFFERS: usize = 4;

/// Connects to the compositor named by the environment. A client refuses to
/// run outside an instance started by the acceptance runner: without
/// `HYPERWM_ACCEPTANCE_PRIVATE=1` it could be talking to a real session.
pub fn connect(name: &str) -> Result<Wl, i32> {
    if std::env::var_os("HYPERWM_ACCEPTANCE_PRIVATE").is_none_or(|v| v != "1") {
        eprintln!("{name}: refusing to run outside a private acceptance instance");
        return Err(2);
    }
    Wl::connect().map_err(|error| {
        eprintln!("{name}: cannot connect to the compositor: {error}");
        1
    })
}

/// Runs the client until `on_line` or `after_events` asks to quit; returns
/// the process exit code. A hung-up compositor or a protocol error ends the
/// client with code 1.
pub fn serve(
    name: &str,
    wl: &Wl,
    on_line: impl FnMut(&str) -> Flow,
    after_events: impl FnMut() -> Flow,
) -> i32 {
    let mut stdin = StdinLines::new();
    match run_loop(wl, &mut stdin, None, on_line, after_events) {
        Ok(Some(code)) => code,
        Ok(None) => 0,
        Err(error) => {
            eprintln!("{name}: {error}");
            1
        }
    }
}

/// The globals every window needs.
pub struct Globals {
    /// `wl_compositor`.
    pub compositor: Sp<CcWlCompositor>,
    /// `wl_shm`.
    pub shm: Sp<CcWlShm>,
    /// `xdg_wm_base`, answering pings.
    pub wm_base: Sp<CcXdgWmBase>,
}

impl Globals {
    /// Binds `wl_compositor`, `wl_shm` and `xdg_wm_base`.
    pub fn bind(wl: &Wl) -> Result<Globals, String> {
        let need = |what: &str| format!("the compositor does not announce {what}");
        let compositor = bind!(wl, CcWlCompositor).ok_or_else(|| need("wl_compositor"))?;
        let shm = bind!(wl, CcWlShm).ok_or_else(|| need("wl_shm"))?;
        let wm_base = bind!(wl, CcXdgWmBase).ok_or_else(|| need("xdg_wm_base"))?;
        wm_base.set_ping(|base, serial| base.send_pong(serial));
        Ok(Globals {
            compositor,
            shm,
            wm_base,
        })
    }
}

/// What the compositor said in one configure sequence.
#[derive(Clone, Debug, Default)]
pub struct ConfigureInfo {
    /// The serial that was acknowledged.
    pub serial: u32,
    /// The size of the buffer the window is about to commit.
    pub size: (i32, i32),
    /// The `xdg_toplevel` state values of the sequence.
    pub states: Vec<u32>,
    /// Whether this is the first configure of the window.
    pub first: bool,
}

impl ConfigureInfo {
    /// The `xdg_toplevel` state value for "resizing".
    pub const RESIZING: u32 = 3;

    /// Whether the sequence carried the resizing state.
    pub fn resizing(&self) -> bool {
        self.states.contains(&Self::RESIZING)
    }
}

/// A hook called with the configure sequence and the window's toplevel.
pub type ConfigureHook = Box<dyn Fn(&ConfigureInfo, &CcXdgToplevel)>;

/// How a [`PlainWindow`] looks and behaves.
pub struct WindowSpec {
    /// `xdg_toplevel.set_app_id`.
    pub app_id: String,
    /// `xdg_toplevel.set_title`.
    pub title: String,
    /// The buffer size until the compositor configures a size.
    pub size: (i32, i32),
    /// Fill colour (`0xAARRGGBB`).
    pub color: u32,
    /// Called for every configure sequence after the acknowledgement and
    /// before the buffer is committed.
    pub on_configure: Option<ConfigureHook>,
    /// Called after every commit.
    pub on_committed: Option<ConfigureHook>,
}

struct Pending {
    size: (i32, i32),
    states: Vec<u32>,
}

struct WindowState {
    size: (i32, i32),
    pending: Option<Pending>,
    configures: u32,
    closed: bool,
    buffers: VecDeque<OpaqueBuffer>,
}

/// A toplevel window that acknowledges every configure, announces its window
/// geometry and answers with a buffer of the configured size.
pub struct PlainWindow {
    surface: Sp<CcWlSurface>,
    xdg_surface: Sp<CcXdgSurface>,
    toplevel: Sp<CcXdgToplevel>,
    state: Rc<RefCell<WindowState>>,
}

impl PlainWindow {
    /// Creates the window and sends the initial commit without a buffer.
    /// `before_commit` runs after the toplevel was set up and before that
    /// commit (the place for requests that must precede the first commit).
    pub fn new(
        globals: &Globals,
        spec: WindowSpec,
        before_commit: impl FnOnce(&CcXdgToplevel),
    ) -> Option<PlainWindow> {
        let surface = CcWlSurface::new(globals.compositor.send_create_surface()?);
        let xdg_surface = CcXdgSurface::new(globals.wm_base.send_get_xdg_surface(&surface)?);
        let toplevel = CcXdgToplevel::new(xdg_surface.send_get_toplevel()?);
        let state = Rc::new(RefCell::new(WindowState {
            size: spec.size,
            pending: None,
            configures: 0,
            closed: false,
            buffers: VecDeque::new(),
        }));

        let pending_state = state.clone();
        toplevel.set_configure(move |_, width, height, states| {
            let states = states
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            pending_state.borrow_mut().pending = Some(Pending {
                size: (width, height),
                states,
            });
        });
        let closed_state = state.clone();
        toplevel.set_close(move |_| closed_state.borrow_mut().closed = true);

        let configured_state = state.clone();
        let surface_for_commit = surface.clone();
        let shm = globals.shm.clone();
        let color = spec.color;
        let on_configure = spec.on_configure;
        let on_committed = spec.on_committed;
        let toplevel_for_hooks = toplevel.clone();
        xdg_surface.set_configure(move |xdg, serial| {
            xdg.send_ack_configure(serial);
            let info = {
                let mut state = configured_state.borrow_mut();
                let mut info = ConfigureInfo {
                    serial,
                    first: state.configures == 0,
                    ..ConfigureInfo::default()
                };
                if let Some(pending) = state.pending.take() {
                    // A size of zero leaves the choice to the client.
                    if pending.size.0 > 0 {
                        state.size.0 = pending.size.0;
                    }
                    if pending.size.1 > 0 {
                        state.size.1 = pending.size.1;
                    }
                    info.states = pending.states;
                }
                info.size = state.size;
                state.configures += 1;
                info
            };
            if let Some(hook) = &on_configure {
                hook(&info, &toplevel_for_hooks);
            }
            let (width, height) = info.size;
            xdg.send_set_window_geometry(0, 0, width, height);
            match OpaqueBuffer::new(&shm, width.max(1), height.max(1), color) {
                Ok(buffer) => {
                    surface_for_commit.send_attach(Some(&buffer.buffer), 0, 0);
                    surface_for_commit.send_damage(0, 0, width, height);
                    surface_for_commit.send_commit();
                    let mut state = configured_state.borrow_mut();
                    state.buffers.push_back(buffer);
                    while state.buffers.len() > KEPT_BUFFERS {
                        state.buffers.pop_front();
                    }
                }
                Err(error) => eprintln!("cannot create a buffer: {error}"),
            }
            if let Some(hook) = &on_committed {
                hook(&info, &toplevel_for_hooks);
            }
        });

        toplevel.send_set_title(&spec.title);
        toplevel.send_set_app_id(&spec.app_id);
        before_commit(&toplevel);
        surface.send_attach(None, 0, 0);
        surface.send_commit();
        Some(PlainWindow {
            surface,
            xdg_surface,
            toplevel,
            state,
        })
    }

    /// The `wl_surface`.
    pub fn surface(&self) -> &Sp<CcWlSurface> {
        &self.surface
    }

    /// The `xdg_surface`.
    pub fn xdg_surface(&self) -> &Sp<CcXdgSurface> {
        &self.xdg_surface
    }

    /// The `xdg_toplevel`.
    pub fn toplevel(&self) -> &Sp<CcXdgToplevel> {
        &self.toplevel
    }

    /// Whether `xdg_toplevel.close` arrived.
    pub fn is_closed(&self) -> bool {
        self.state.borrow().closed
    }

    /// How many configure sequences were acknowledged.
    pub fn configure_count(&self) -> u32 {
        self.state.borrow().configures
    }
}

/// A memfd-backed `wl_buffer` in the format XRGB8888 (every pixel opaque, the
/// alpha byte is ignored), filled with one colour.
struct OpaqueBuffer {
    buffer: Sp<CcWlBuffer>,
    // Keeps the memory mapping source alive for the buffer's lifetime.
    _file: File,
}

impl OpaqueBuffer {
    /// Creates a `width` x `height` buffer filled with `color` (`0xAARRGGBB`;
    /// the alpha byte does not matter for this format).
    fn new(shm: &CcWlShm, width: i32, height: i32, color: u32) -> io::Result<OpaqueBuffer> {
        let too_large = || io::Error::new(io::ErrorKind::InvalidInput, "buffer too large");
        let stride = width.checked_mul(4).ok_or_else(too_large)?;
        let size = stride.checked_mul(height).ok_or_else(too_large)?;
        let file = File::from(memfd_create("hyperwm-test-buffer", MemfdFlags::CLOEXEC)?);
        file.set_len(size as u64)?;
        let row: Vec<u8> = (0..width).flat_map(|_| color.to_le_bytes()).collect();
        for y in 0..height {
            file.write_all_at(&row, y as u64 * row.len() as u64)?;
        }
        let broken = |what: &str| io::Error::new(io::ErrorKind::BrokenPipe, what.to_owned());
        let pool = CcWlShmPool::new(
            shm.send_create_pool(file.as_fd(), size)
                .ok_or_else(|| broken("wl_shm.create_pool failed"))?,
        );
        let buffer = CcWlBuffer::new(
            pool.send_create_buffer(0, width, height, stride, WlShmFormat::XRGB8888)
                .ok_or_else(|| broken("wl_shm_pool.create_buffer failed"))?,
        );
        pool.send_destroy();
        Ok(OpaqueBuffer {
            buffer,
            _file: file,
        })
    }
}

/// Maps an I/O error of a setup step to the message printed by a client.
pub fn describe(step: &str, error: io::Error) -> String {
    format!("{step}: {error}")
}
