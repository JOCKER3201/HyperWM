// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`popup-render`, 320x240) with two sibling
//! popups (64x48 and 96x48) that belong directly to the toplevel, with no
//! grab or nesting. The test inspects how the compositor renders them, so
//! the buffers are zero-filled XRGB8888 pixels in one shared pool.
//!
//! Standard output: `started` once both popups were created and a round trip
//! completed. Standard input is not read. The client runs until the toplevel
//! is closed or a popup is dismissed (exit code 0).

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::os::fd::AsFd;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_b::clientkit::{connect, finish};
use hyperwm_acceptance_wl::client::wayland::{
    CcWlBuffer, CcWlCompositor, CcWlShm, CcWlShmPool, CcWlSurface, WlShmFormat,
};
use hyperwm_acceptance_wl::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XdgPositionerAnchor,
    XdgPositionerGravity,
};
use hyperwm_acceptance_wl::{Sp, Wl, bind, emit};
use rustix::fs::{MemfdFlags, memfd_create};

const NAME: &str = "hyperwm-test-popup";
const STEP: Duration = Duration::from_secs(5);

const PARENT_SIZE: (i32, i32) = (320, 240);
const POPUP_HEIGHT: i32 = 48;
const POPUP_WIDTHS: [i32; 2] = [64, 96];

/// The pool holds the parent's buffer first, then the two popups' buffers.
const POOL_BYTES: i32 = (320 * 240 + 64 * 48 + 96 * 48) * 4;

/// A surface with its `xdg_surface`, buffer and, for a popup, its role object.
struct Surface {
    surface: Sp<CcWlSurface>,
    xdg: Sp<CcXdgSurface>,
    _buffer: Sp<CcWlBuffer>,
    popup: RefCell<Option<Sp<CcXdgPopup>>>,
}

/// Creates a surface whose configure handler acknowledges, sets the window
/// geometry and commits a buffer of `width` x `height` taken from the pool at
/// `offset`.
fn create_surface(
    compositor: &CcWlCompositor,
    wm_base: &CcXdgWmBase,
    pool: &CcWlShmPool,
    width: i32,
    height: i32,
    offset: i32,
) -> Result<Surface, String> {
    let surface = compositor
        .send_create_surface()
        .map(CcWlSurface::new)
        .ok_or("wl_compositor.create_surface failed")?;
    let xdg = wm_base
        .send_get_xdg_surface(&surface)
        .map(CcXdgSurface::new)
        .ok_or("xdg_wm_base.get_xdg_surface failed")?;
    let buffer = pool
        .send_create_buffer(offset, width, height, width * 4, WlShmFormat::XRGB8888)
        .map(CcWlBuffer::new)
        .ok_or("wl_shm_pool.create_buffer failed")?;
    let (s, b) = (surface.clone(), buffer.clone());
    xdg.set_configure(move |xdg, serial| {
        xdg.send_ack_configure(serial);
        xdg.send_set_window_geometry(0, 0, width, height);
        s.send_attach(Some(&b), 0, 0);
        s.send_damage(0, 0, width, height);
        s.send_commit();
    });
    Ok(Surface {
        surface,
        xdg,
        _buffer: buffer,
        popup: RefCell::new(None),
    })
}

fn run(wl: &Wl) -> Result<i32, String> {
    let compositor =
        bind!(wl, CcWlCompositor, 6).ok_or("the compositor announces no wl_compositor")?;
    let shm = bind!(wl, CcWlShm, 1).ok_or("the compositor announces no wl_shm")?;
    let wm_base = bind!(wl, CcXdgWmBase, 1).ok_or("the compositor announces no xdg_wm_base")?;
    wm_base.set_ping(|base, serial| base.send_pong(serial));

    let memory = File::from(
        memfd_create("hyperwm-test-popup", MemfdFlags::CLOEXEC).map_err(|e| e.to_string())?,
    );
    memory
        .set_len(POOL_BYTES as u64)
        .map_err(|e| format!("cannot size the pool: {e}"))?;
    let pool = shm
        .send_create_pool(memory.as_fd(), POOL_BYTES)
        .map(CcWlShmPool::new)
        .ok_or("wl_shm.create_pool failed")?;

    let done = Rc::new(Cell::new(false));
    let mapped = Rc::new(Cell::new(false));

    let parent = create_surface(
        &compositor,
        &wm_base,
        &pool,
        PARENT_SIZE.0,
        PARENT_SIZE.1,
        0,
    )?;
    let toplevel = parent
        .xdg
        .send_get_toplevel()
        .map(CcXdgToplevel::new)
        .ok_or("xdg_surface.get_toplevel failed")?;
    toplevel.send_set_app_id("popup-render");
    toplevel.send_set_title("Popup render test client");
    let flag = mapped.clone();
    toplevel.set_configure(move |_, _, _, _| flag.set(true));
    let flag = done.clone();
    toplevel.set_close(move |_| flag.set(true));
    parent.surface.send_commit();
    while !mapped.get() && !done.get() {
        wl.roundtrip(STEP)
            .map_err(|e| format!("waiting for the toplevel: {e}"))?;
    }
    // Make sure the parent's buffer commit reached the compositor before the
    // siblings are added.
    wl.roundtrip(STEP).map_err(|e| format!("round trip: {e}"))?;
    if done.get() {
        return Ok(1);
    }

    let mut popups = Vec::new();
    for (index, width) in POPUP_WIDTHS.into_iter().enumerate() {
        let offset = PARENT_SIZE.0 * PARENT_SIZE.1 * 4
            + if index == 0 {
                0
            } else {
                POPUP_WIDTHS[0] * POPUP_HEIGHT * 4
            };
        let popup = create_surface(&compositor, &wm_base, &pool, width, POPUP_HEIGHT, offset)?;
        let positioner = wm_base
            .send_create_positioner()
            .map(CcXdgPositioner::new)
            .ok_or("xdg_wm_base.create_positioner failed")?;
        positioner.send_set_size(width, POPUP_HEIGHT);
        positioner.send_set_anchor_rect(20 + index as i32 * 120, 20, 1, 1);
        positioner.send_set_anchor(XdgPositionerAnchor::BOTTOM_RIGHT);
        positioner.send_set_gravity(XdgPositionerGravity::BOTTOM_RIGHT);
        // Both popups belong directly to the toplevel.
        let role = popup
            .xdg
            .send_get_popup(Some(&parent.xdg), &positioner)
            .map(CcXdgPopup::new)
            .ok_or("xdg_surface.get_popup failed")?;
        role.set_configure(|_, _, _, _, _| {});
        let flag = done.clone();
        role.set_popup_done(move |_| flag.set(true));
        *popup.popup.borrow_mut() = Some(role);
        popup.surface.send_commit();
        positioner.send_destroy();
        popups.push(popup);
    }
    wl.roundtrip(STEP).map_err(|e| format!("round trip: {e}"))?;
    emit("started");

    while !done.get() {
        wl.dispatch(Duration::from_secs(1))
            .map_err(|e| format!("dispatch: {e}"))?;
    }
    drop(popups);
    Ok(0)
}

fn main() {
    let result = connect(NAME).map(|wl| run(&wl));
    std::process::exit(finish(NAME, result));
}
