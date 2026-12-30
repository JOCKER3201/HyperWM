// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`surface-scale-transform`) with an optional
//! subsurface that counts the preferred buffer scale, preferred buffer
//! transform and fractional scale events of both surfaces.
//!
//! Standard output: `started` once the window is mapped, otherwise `error
//! connect`, `error bind <missing globals>` or `error setup <reason>`; one
//! reply line per command. Standard input, one command per line (every
//! command first waits up to 100 ms for pending events):
//!
//! * `report`: one line of `<surface>_<what>=<value>` fields, where the
//!   surface is `root` or `child` and the what is `scale`, `scale_count`,
//!   `transform`, `transform_count`, `fraction` or `fraction_count`; a value
//!   that never arrived is -1;
//! * `unmap` (attach no buffer), `remap` (attach the root buffer again),
//!   `hide` (destroy the toplevel role but keep the surface), `reopen`
//!   (create the role again), `subsurface` (create the child surface at
//!   10,10): `ok` or `error`;
//! * `exit`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_b::clientkit::connect;
use hyperwm_acceptance_wl::client::fractional_scale_v1::{
    CcWpFractionalScaleManagerV1, CcWpFractionalScaleV1,
};
use hyperwm_acceptance_wl::client::wayland::{
    CcWlCompositor, CcWlShm, CcWlSubcompositor, CcWlSubsurface, CcWlSurface,
};
use hyperwm_acceptance_wl::client::xdg_shell::{CcXdgSurface, CcXdgToplevel, CcXdgWmBase};
use hyperwm_acceptance_wl::{Flow, ShmBuffer, Sp, StdinLines, Wl, bind, emit, run_loop};

const NAME: &str = "hyperwm-test-scale-transform";
/// How long one wait for events lasts, and how many waits a setup step gets.
const POLL: Duration = Duration::from_millis(100);
const SETUP_WAIT: Duration = Duration::from_secs(10);
const GRAY: u32 = 0xff33_3333;

/// What one surface has been told so far; -1 marks "never".
#[derive(Clone, Copy)]
struct SurfaceStats {
    scale: i64,
    scale_count: u32,
    transform: i64,
    transform_count: u32,
    fraction: i64,
    fraction_count: u32,
}

impl Default for SurfaceStats {
    fn default() -> Self {
        SurfaceStats {
            scale: -1,
            scale_count: 0,
            transform: -1,
            transform_count: 0,
            fraction: -1,
            fraction_count: 0,
        }
    }
}

#[derive(Default)]
struct Stats {
    root: SurfaceStats,
    child: SurfaceStats,
}

impl Stats {
    fn surface(&mut self, child: bool) -> &mut SurfaceStats {
        if child {
            &mut self.child
        } else {
            &mut self.root
        }
    }

    fn report(&self) -> String {
        let (r, c) = (&self.root, &self.child);
        format!(
            "root_scale={} root_scale_count={} root_transform={} root_transform_count={} \
             root_fraction={} root_fraction_count={} child_scale={} child_scale_count={} \
             child_transform={} child_transform_count={} child_fraction={} \
             child_fraction_count={}",
            r.scale,
            r.scale_count,
            r.transform,
            r.transform_count,
            r.fraction,
            r.fraction_count,
            c.scale,
            c.scale_count,
            c.transform,
            c.transform_count,
            c.fraction,
            c.fraction_count,
        )
    }
}

/// Counts the preferred buffer scale and transform events of `surface`.
fn watch_surface(surface: &CcWlSurface, stats: &Rc<RefCell<Stats>>, child: bool) {
    let s = stats.clone();
    surface.set_preferred_buffer_scale(move |_, scale| {
        let mut stats = s.borrow_mut();
        let entry = stats.surface(child);
        entry.scale = i64::from(scale);
        entry.scale_count += 1;
    });
    let s = stats.clone();
    surface.set_preferred_buffer_transform(move |_, transform| {
        let mut stats = s.borrow_mut();
        let entry = stats.surface(child);
        entry.transform = i64::from(transform.0);
        entry.transform_count += 1;
    });
}

/// Counts the fractional scale events of `fractional`.
fn watch_fractional(fractional: &CcWpFractionalScaleV1, stats: &Rc<RefCell<Stats>>, child: bool) {
    let s = stats.clone();
    fractional.set_preferred_scale(move |_, scale| {
        let mut stats = s.borrow_mut();
        let entry = stats.surface(child);
        entry.fraction = i64::from(scale);
        entry.fraction_count += 1;
    });
}

struct Child {
    _surface: Sp<CcWlSurface>,
    _subsurface: Sp<CcWlSubsurface>,
    _fractional: Sp<CcWpFractionalScaleV1>,
    _buffer: ShmBuffer,
}

struct App<'a> {
    wl: &'a Wl,
    compositor: Sp<CcWlCompositor>,
    subcompositor: Sp<CcWlSubcompositor>,
    shm: Sp<CcWlShm>,
    wm_base: Sp<CcXdgWmBase>,
    fractional: Sp<CcWpFractionalScaleManagerV1>,
    stats: Rc<RefCell<Stats>>,
    configured: Rc<Cell<bool>>,
    surface: Sp<CcWlSurface>,
    _root_fractional: Sp<CcWpFractionalScaleV1>,
    root_buffer: Rc<RefCell<Option<ShmBuffer>>>,
    xdg_surface: Option<Sp<CcXdgSurface>>,
    toplevel: Option<Sp<CcXdgToplevel>>,
    child: Option<Child>,
}

/// Dispatches events for one wait; false when the connection failed.
fn poll_display(wl: &Wl) -> bool {
    wl.dispatch(POLL).is_ok()
}

impl App<'_> {
    /// Creates the toplevel role on the surface, and waits for its first
    /// configure. The first commit carries no buffer; the configure handler
    /// attaches the root buffer.
    fn create_toplevel(&mut self) -> Result<(), String> {
        self.configured.set(false);
        let broken = |what: &str| format!("{what} failed");
        let xdg_surface = self
            .wm_base
            .send_get_xdg_surface(&self.surface)
            .map(CcXdgSurface::new)
            .ok_or_else(|| broken("xdg_wm_base.get_xdg_surface"))?;
        let toplevel = xdg_surface
            .send_get_toplevel()
            .map(CcXdgToplevel::new)
            .ok_or_else(|| broken("xdg_surface.get_toplevel"))?;

        toplevel.set_close(|_| std::process::exit(0));
        toplevel.set_configure(|_, _, _, _| {});
        let configured = self.configured.clone();
        let surface = self.surface.clone();
        let shm = self.shm.clone();
        let root_buffer = self.root_buffer.clone();
        xdg_surface.set_configure(move |xdg, serial| {
            xdg.send_ack_configure(serial);
            configured.set(true);
            let mut slot = root_buffer.borrow_mut();
            if slot.is_none() {
                *slot = ShmBuffer::new(&shm, 320, 240, GRAY).ok();
            }
            surface.send_attach(slot.as_ref().map(ShmBuffer::buffer), 0, 0);
            surface.send_commit();
        });
        toplevel.send_set_title("surface scale transform test");
        toplevel.send_set_app_id("surface-scale-transform");
        // The initial commit stays empty, also when the role is created again
        // on an existing wl_surface.
        self.surface.send_commit();
        self.xdg_surface = Some(xdg_surface);
        self.toplevel = Some(toplevel);

        let configured = self.configured.clone();
        self.wl
            .dispatch_until(SETUP_WAIT, move || configured.get())
            .map_err(|_| "timeout".to_owned())?;
        if self.root_buffer.borrow().is_none() {
            return Err("buffer".to_owned());
        }
        Ok(())
    }

    /// Waits until the root surface got its scale, transform and fractional
    /// scale.
    fn wait_root_events(&self) -> Result<(), String> {
        let stats = self.stats.clone();
        self.wl
            .dispatch_until(SETUP_WAIT, move || {
                let s = stats.borrow();
                s.root.scale != -1 && s.root.transform != -1 && s.root.fraction != -1
            })
            .map_err(|_| "surface-events".to_owned())
    }

    fn create_child(&mut self) -> bool {
        if self.child.is_some() {
            return true;
        }
        let Some(surface) = self.compositor.send_create_surface().map(CcWlSurface::new) else {
            return false;
        };
        watch_surface(&surface, &self.stats, true);
        let Some(fractional) = self
            .fractional
            .send_get_fractional_scale(&surface)
            .map(CcWpFractionalScaleV1::new)
        else {
            return false;
        };
        watch_fractional(&fractional, &self.stats, true);
        let Some(subsurface) = self
            .subcompositor
            .send_get_subsurface(&surface, &self.surface)
            .map(CcWlSubsurface::new)
        else {
            return false;
        };
        subsurface.send_set_position(10, 10);
        let Ok(buffer) = ShmBuffer::new(&self.shm, 64, 64, GRAY) else {
            return false;
        };
        surface.send_attach(Some(buffer.buffer()), 0, 0);
        surface.send_commit();
        self.surface.send_commit();
        self.child = Some(Child {
            _surface: surface,
            _subsurface: subsurface,
            _fractional: fractional,
            _buffer: buffer,
        });

        let stats = self.stats.clone();
        self.wl
            .dispatch_until(SETUP_WAIT, move || {
                let s = stats.borrow();
                s.child.scale != -1 && s.child.transform != -1 && s.child.fraction != -1
            })
            .is_ok()
    }

    /// The reply to one command line.
    fn handle(&mut self, command: &str) -> Option<String> {
        poll_display(self.wl);
        Some(match command {
            "report" => self.stats.borrow().report(),
            "unmap" => {
                self.surface.send_attach(None, 0, 0);
                self.surface.send_commit();
                self.configured.set(false);
                poll_display(self.wl);
                "ok".to_owned()
            }
            "remap" => {
                {
                    let slot = self.root_buffer.borrow();
                    self.surface
                        .send_attach(slot.as_ref().map(ShmBuffer::buffer), 0, 0);
                }
                self.surface.send_commit();
                verdict(poll_display(self.wl))
            }
            "hide" => {
                if let Some(toplevel) = self.toplevel.take() {
                    toplevel.send_destroy();
                }
                if let Some(xdg_surface) = self.xdg_surface.take() {
                    xdg_surface.send_destroy();
                }
                self.configured.set(false);
                // Clear the buffer after removing the role, keeping the
                // wl_surface for reopening.
                self.surface.send_attach(None, 0, 0);
                self.surface.send_commit();
                verdict(poll_display(self.wl))
            }
            "reopen" => verdict(self.create_toplevel().is_ok() && poll_display(self.wl)),
            "subsurface" => verdict(self.create_child()),
            "exit" => return None,
            _ => "unknown".to_owned(),
        })
    }
}

fn verdict(ok: bool) -> String {
    if ok { "ok" } else { "error" }.to_owned()
}

fn missing_globals(wl: &Wl) -> String {
    let mut missing = Vec::new();
    for name in [
        "wl_compositor",
        "wl_subcompositor",
        "wl_shm",
        "xdg_wm_base",
        "wp_fractional_scale_manager_v1",
    ] {
        if !wl.has_global(name) {
            missing.push(name);
        }
    }
    if missing.is_empty() {
        "dispatch".to_owned()
    } else {
        missing.join(" ")
    }
}

fn run(wl: &Wl) -> i32 {
    let (Some(compositor), Some(subcompositor), Some(shm), Some(wm_base), Some(fractional)) = (
        bind!(wl, CcWlCompositor, 6),
        bind!(wl, CcWlSubcompositor, 1),
        bind!(wl, CcWlShm, 1),
        bind!(wl, CcXdgWmBase, 1),
        bind!(wl, CcWpFractionalScaleManagerV1, 1),
    ) else {
        emit(&format!("error bind {}", missing_globals(wl)));
        return 1;
    };
    wm_base.set_ping(|base, serial| base.send_pong(serial));

    let stats = Rc::new(RefCell::new(Stats::default()));
    let Some(surface) = compositor.send_create_surface().map(CcWlSurface::new) else {
        emit("error setup surface");
        return 1;
    };
    watch_surface(&surface, &stats, false);
    let Some(root_fractional) = fractional
        .send_get_fractional_scale(&surface)
        .map(CcWpFractionalScaleV1::new)
    else {
        emit("error setup fractional");
        return 1;
    };
    watch_fractional(&root_fractional, &stats, false);

    let mut app = App {
        wl,
        compositor,
        subcompositor,
        shm,
        wm_base,
        fractional,
        stats,
        configured: Rc::new(Cell::new(false)),
        surface,
        _root_fractional: root_fractional,
        root_buffer: Rc::new(RefCell::new(None)),
        xdg_surface: None,
        toplevel: None,
        child: None,
    };
    if let Err(reason) = app.create_toplevel().and_then(|()| app.wait_root_events()) {
        emit(&format!("error setup {reason}"));
        return 1;
    }
    emit("started");

    let mut stdin = StdinLines::new();
    let result = run_loop(
        wl,
        &mut stdin,
        None,
        |line| match app.handle(line.trim()) {
            Some(reply) => {
                emit(&reply);
                Flow::Continue
            }
            None => Flow::Quit(0),
        },
        || Flow::Continue,
    );
    match result {
        Ok(code) => code.unwrap_or(0),
        Err(error) => {
            eprintln!("{NAME}: {error}");
            1
        }
    }
}

fn main() {
    let code = match connect(NAME) {
        Ok(wl) => run(&wl),
        Err(code) => {
            emit("error connect");
            code
        }
    };
    std::process::exit(code);
}
