// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a parent toplevel (`child-test-parent`) and, on request,
//! child toplevels (`child-test-child`) with `xdg_toplevel.set_parent`.
//!
//! Standard output: `started` once the parent window is mapped, `child
//! started` after each requested child was created. Standard input:
//! `toplevel` creates a child window, `exit` quits.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_a::clientkit::{connect, quiet_sink, serve};
use hyperwm_acceptance_wl::client::wayland::{CcWlCompositor, CcWlShm, CcWlSurface};
use hyperwm_acceptance_wl::client::xdg_shell::{CcXdgSurface, CcXdgToplevel, CcXdgWmBase};
use hyperwm_acceptance_wl::{Flow, ShmBuffer, Sp, Toplevel, ToplevelOptions, Wl, bind, emit};

const NAME: &str = "hyperwm-test-child-window";
const CHILD_SIZE: (i32, i32) = (1280, 720);

/// One child window: its objects stay alive as long as it exists.
struct Child {
    _surface: Sp<CcWlSurface>,
    _xdg_surface: Sp<CcXdgSurface>,
    _toplevel: Sp<CcXdgToplevel>,
    _buffer: Rc<ShmBuffer>,
}

fn create_child(
    compositor: &CcWlCompositor,
    shm: &CcWlShm,
    wm_base: &CcXdgWmBase,
    parent: &CcXdgToplevel,
) -> Option<Child> {
    let surface = CcWlSurface::new(compositor.send_create_surface()?);
    let xdg_surface = CcXdgSurface::new(wm_base.send_get_xdg_surface(&surface)?);
    let toplevel = CcXdgToplevel::new(xdg_surface.send_get_toplevel()?);
    let buffer = Rc::new(ShmBuffer::new(shm, CHILD_SIZE.0, CHILD_SIZE.1, 0xff80_4040).ok()?);

    // Answer each configure with a buffer.
    let (answered, kept) = (surface.clone(), buffer.clone());
    xdg_surface.set_configure(move |xdg, serial| {
        xdg.send_ack_configure(serial);
        answered.send_attach(Some(kept.buffer()), 0, 0);
        answered.send_commit();
    });
    toplevel.send_set_title("child-test child");
    toplevel.send_set_app_id("child-test-child");
    toplevel.send_set_parent(Some(parent));
    surface.send_attach(None, 0, 0);
    surface.send_commit();
    Some(Child {
        _surface: surface,
        _xdg_surface: xdg_surface,
        _toplevel: toplevel,
        _buffer: buffer,
    })
}

fn run(wl: &Wl) -> Result<i32, String> {
    let parent = Rc::new(
        Toplevel::new(
            wl,
            quiet_sink(),
            ToplevelOptions {
                app_id: "child-test-parent".to_owned(),
                title: "child-test parent".to_owned(),
                size: (1280, 720),
                ..ToplevelOptions::default()
            },
        )
        .map_err(|e| format!("cannot create the parent window: {e}"))?,
    );
    parent
        .wait_configured(wl, Duration::from_secs(5))
        .map_err(|e| format!("the parent window was not configured: {e}"))?;

    let need = |what: &str| format!("the compositor does not announce {what}");
    let compositor = bind!(wl, CcWlCompositor).ok_or_else(|| need("wl_compositor"))?;
    let shm = bind!(wl, CcWlShm).ok_or_else(|| need("wl_shm"))?;
    let wm_base = bind!(wl, CcXdgWmBase).ok_or_else(|| need("xdg_wm_base"))?;
    wm_base.set_ping(|base, serial| base.send_pong(serial));
    emit("started");

    let children: Rc<RefCell<Vec<Child>>> = Rc::default();
    let list = children.clone();
    let closing = parent.clone();
    let code = serve(
        NAME,
        wl,
        move |line| match line.trim() {
            "exit" => Flow::Quit(0),
            "toplevel" => {
                match create_child(&compositor, &shm, &wm_base, parent.xdg_toplevel()) {
                    Some(child) => {
                        list.borrow_mut().push(child);
                        emit("child started");
                    }
                    None => eprintln!("{NAME}: cannot create the child window"),
                }
                Flow::Continue
            }
            other => {
                eprintln!("{NAME}: unknown command '{other}'");
                Flow::Continue
            }
        },
        // Closing the parent ends the client.
        move || {
            if closing.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    );
    drop(children);
    Ok(code)
}

fn main() {
    let code = match connect(NAME).map(|wl| run(&wl)) {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => {
            eprintln!("{NAME}: {message}");
            1
        }
        Err(code) => code,
    };
    std::process::exit(code);
}
