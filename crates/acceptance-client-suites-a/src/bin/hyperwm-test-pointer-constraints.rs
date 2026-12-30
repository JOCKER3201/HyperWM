// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`pointer-constraints`) made of a root surface
//! (320x240) and a subsurface (96x80 at 80,60) that locks or confines the
//! pointer on request and counts what happens to it.
//!
//! Standard output: `started` once the window is mapped (`error setup`
//! otherwise); one reply line per command. Standard input, one command per
//! line; every command first synchronises with the compositor, so events that
//! the compositor already sent are counted:
//!
//! * `report`: a line of `key=value` fields (`locked`, `unlocked`,
//!   `confined`, `unconfined`, `active`, `pointer`, `root_enters`,
//!   `child_enters`, `keyboard`, `keyboard_enters`, `keyboard_leaves`,
//!   `motions`, `motion_x`, `motion_y`, `locked_motions`, `confined_motions`,
//!   `outside_motions`, `bad_activations`);
//! * `lock|confine root|child persistent|oneshot`: `ok` or `error command`;
//!   a confinement covers the region (10,10) 32x32 of its surface;
//! * `destroy`: destroys the constraint object, `ok`;
//! * `exit`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_a::clientkit::{connect, serve};
use hyperwm_acceptance_wl::client::pointer_constraints_unstable_v1::{
    CcZwpConfinedPointerV1, CcZwpLockedPointerV1, CcZwpPointerConstraintsV1,
    ZwpPointerConstraintsV1Lifetime,
};
use hyperwm_acceptance_wl::client::wayland::{
    CcWlCompositor, CcWlKeyboard, CcWlPointer, CcWlSeat, CcWlShm, CcWlSubcompositor,
    CcWlSubsurface, CcWlSurface,
};
use hyperwm_acceptance_wl::client::xdg_shell::{CcXdgSurface, CcXdgToplevel, CcXdgWmBase};
use hyperwm_acceptance_wl::{Flow, Proxy, ShmBuffer, Sp, Wl, bind, emit};

const NAME: &str = "hyperwm-test-pointer-constraints";
const STEP: Duration = Duration::from_secs(5);

/// Which surface a pointer or keyboard event concerns.
fn surface_name(state: &State, surface: Option<&Proxy>) -> &'static str {
    match surface.map(Proxy::id) {
        Some(id) if id == state.root_id => "root",
        Some(id) if id == state.child_id => "child",
        _ => "other",
    }
}

#[derive(Default)]
struct State {
    root_id: u32,
    child_id: u32,
    configured: bool,
    active: bool,
    /// A lock (as opposed to a confinement) is the current constraint.
    has_lock: bool,
    locked: u32,
    unlocked: u32,
    confined: u32,
    unconfined: u32,
    root_enters: u32,
    child_enters: u32,
    keyboard_enters: u32,
    keyboard_leaves: u32,
    motions: u32,
    locked_motions: u32,
    confined_motions: u32,
    outside_motions: u32,
    bad_activations: u32,
    motion_x: i32,
    motion_y: i32,
    pointer_target: &'static str,
    keyboard_target: &'static str,
    constraint_target: &'static str,
}

fn report(state: &State) -> String {
    format!(
        "locked={} unlocked={} confined={} unconfined={} active={} pointer={} root_enters={} \
         child_enters={} keyboard={} keyboard_enters={} keyboard_leaves={} motions={} \
         motion_x={} motion_y={} locked_motions={} confined_motions={} outside_motions={} \
         bad_activations={}",
        state.locked,
        state.unlocked,
        state.confined,
        state.unconfined,
        u8::from(state.active),
        state.pointer_target,
        state.root_enters,
        state.child_enters,
        state.keyboard_target,
        state.keyboard_enters,
        state.keyboard_leaves,
        state.motions,
        state.motion_x,
        state.motion_y,
        state.locked_motions,
        state.confined_motions,
        state.outside_motions,
        state.bad_activations,
    )
}

/// The objects of the client that commands need.
struct Client {
    wl_compositor: Sp<CcWlCompositor>,
    constraints: Sp<CcZwpPointerConstraintsV1>,
    pointer: Sp<CcWlPointer>,
    root: Sp<CcWlSurface>,
    child: Sp<CcWlSurface>,
    lock: Option<Sp<CcZwpLockedPointerV1>>,
    confine: Option<Sp<CcZwpConfinedPointerV1>>,
    state: Rc<RefCell<State>>,
    _keep: Box<dyn std::any::Any>,
}

impl Client {
    /// `lock|confine root|child persistent|oneshot`.
    fn constrain(&mut self, wl: &Wl, command: &str) -> bool {
        let mut words = command.split_whitespace();
        let (Some(kind), Some(target), Some(lifetime)) = (words.next(), words.next(), words.next())
        else {
            return false;
        };
        let target_name: &'static str = match target {
            "root" => "root",
            "child" => "child",
            _ => return false,
        };
        let lifetime = match lifetime {
            "persistent" => ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            "oneshot" => ZwpPointerConstraintsV1Lifetime::ONESHOT,
            _ => return false,
        };
        if self.lock.is_some() || self.confine.is_some() || words.next().is_some() {
            return false;
        }
        let surface = if target_name == "child" {
            &self.child
        } else {
            &self.root
        };
        self.state.borrow_mut().constraint_target = target_name;

        match kind {
            "lock" => {
                let Some(proxy) =
                    self.constraints
                        .send_lock_pointer(surface, &self.pointer, None, lifetime)
                else {
                    return false;
                };
                let lock = CcZwpLockedPointerV1::new(proxy);
                let state = self.state.clone();
                lock.set_locked(move |_| {
                    let mut s = state.borrow_mut();
                    if s.pointer_target != s.constraint_target {
                        s.bad_activations += 1;
                    }
                    s.locked += 1;
                    s.active = true;
                });
                let state = self.state.clone();
                lock.set_unlocked(move |_| {
                    let mut s = state.borrow_mut();
                    s.unlocked += 1;
                    s.active = false;
                });
                self.state.borrow_mut().has_lock = true;
                self.lock = Some(lock);
            }
            "confine" => {
                let Some(region) = self
                    .wl_compositor
                    .send_create_region()
                    .map(hyperwm_acceptance_wl::client::wayland::CcWlRegion::new)
                else {
                    return false;
                };
                region.send_add(10, 10, 32, 32);
                let proxy = self.constraints.send_confine_pointer(
                    surface,
                    &self.pointer,
                    Some(&region),
                    lifetime,
                );
                region.send_destroy();
                let Some(proxy) = proxy else {
                    return false;
                };
                let confine = CcZwpConfinedPointerV1::new(proxy);
                let state = self.state.clone();
                confine.set_confined(move |_| {
                    let mut s = state.borrow_mut();
                    if s.pointer_target != s.constraint_target {
                        s.bad_activations += 1;
                    }
                    s.confined += 1;
                    s.active = true;
                });
                let state = self.state.clone();
                confine.set_unconfined(move |_| {
                    let mut s = state.borrow_mut();
                    s.unconfined += 1;
                    s.active = false;
                });
                self.state.borrow_mut().has_lock = false;
                self.confine = Some(confine);
            }
            _ => return false,
        }
        wl.roundtrip(STEP).is_ok()
    }

    /// Destroys the constraint object. The protocol has no event for it, so
    /// every counter stays as observed.
    fn destroy(&mut self, wl: &Wl) -> bool {
        if let Some(lock) = self.lock.take() {
            lock.send_destroy();
        }
        if let Some(confine) = self.confine.take() {
            confine.send_destroy();
        }
        self.state.borrow_mut().active = false;
        wl.roundtrip(STEP).is_ok()
    }
}

fn setup(wl: &Wl) -> Result<Client, String> {
    let need = |what: &str| format!("the compositor does not announce {what}");
    let compositor = bind!(wl, CcWlCompositor).ok_or_else(|| need("wl_compositor"))?;
    let subcompositor = bind!(wl, CcWlSubcompositor).ok_or_else(|| need("wl_subcompositor"))?;
    let shm = bind!(wl, CcWlShm).ok_or_else(|| need("wl_shm"))?;
    let seat = bind!(wl, CcWlSeat, 9).ok_or_else(|| need("wl_seat"))?;
    let wm_base = bind!(wl, CcXdgWmBase).ok_or_else(|| need("xdg_wm_base"))?;
    let constraints =
        bind!(wl, CcZwpPointerConstraintsV1).ok_or_else(|| need("zwp_pointer_constraints_v1"))?;
    wm_base.set_ping(|base, serial| base.send_pong(serial));
    // The seat's capabilities arrive with the next round trip.
    wl.roundtrip(STEP)
        .map_err(|e| format!("round trip failed: {e}"))?;

    let state = Rc::new(RefCell::new(State {
        pointer_target: "none",
        keyboard_target: "none",
        ..State::default()
    }));

    let failed = |what: &str| format!("{what} failed");
    let root = CcWlSurface::new(
        compositor
            .send_create_surface()
            .ok_or_else(|| failed("create_surface"))?,
    );
    let child = CcWlSurface::new(
        compositor
            .send_create_surface()
            .ok_or_else(|| failed("create_surface"))?,
    );
    {
        let mut s = state.borrow_mut();
        s.root_id = root.proxy().map_or(0, |p| p.id());
        s.child_id = child.proxy().map_or(0, |p| p.id());
    }

    let pointer = CcWlPointer::new(
        seat.send_get_pointer()
            .ok_or_else(|| failed("get_pointer"))?,
    );
    let s = state.clone();
    pointer.set_enter(move |_, _serial, surface, _x, _y| {
        let mut s = s.borrow_mut();
        s.pointer_target = surface_name(&s, surface);
        match s.pointer_target {
            "root" => s.root_enters += 1,
            "child" => s.child_enters += 1,
            _ => {}
        }
    });
    let s = state.clone();
    pointer.set_leave(move |_, _serial, _surface| s.borrow_mut().pointer_target = "none");
    let s = state.clone();
    pointer.set_motion(move |_, _time, x, y| {
        let mut s = s.borrow_mut();
        s.motions += 1;
        s.motion_x = x.to_i32();
        s.motion_y = y.to_i32();
        if !s.active {
            return;
        }
        if s.has_lock {
            s.locked_motions += 1;
        } else {
            s.confined_motions += 1;
            // The confinement region is [10,42) in surface coordinates.
            let (x, y) = (x.to_f64(), y.to_f64());
            if !(10.0..42.0).contains(&x) || !(10.0..42.0).contains(&y) {
                s.outside_motions += 1;
            }
        }
    });

    let keyboard = CcWlKeyboard::new(
        seat.send_get_keyboard()
            .ok_or_else(|| failed("get_keyboard"))?,
    );
    keyboard.set_keymap(|_, _, _fd, _size| {});
    let s = state.clone();
    keyboard.set_enter(move |_, _serial, surface, _keys| {
        let mut s = s.borrow_mut();
        s.keyboard_target = surface_name(&s, surface);
        s.keyboard_enters += 1;
    });
    let s = state.clone();
    keyboard.set_leave(move |_, _serial, _surface| {
        let mut s = s.borrow_mut();
        s.keyboard_target = "none";
        s.keyboard_leaves += 1;
    });

    let subsurface = CcWlSubsurface::new(
        subcompositor
            .send_get_subsurface(&child, &root)
            .ok_or_else(|| failed("get_subsurface"))?,
    );
    subsurface.send_set_position(80, 60);
    // Opaque black buffers; their content does not matter.
    let root_buffer = ShmBuffer::new(&shm, 320, 240, 0xff00_0000).map_err(|e| e.to_string())?;
    let child_buffer = ShmBuffer::new(&shm, 96, 80, 0xff00_0000).map_err(|e| e.to_string())?;
    child.send_attach(Some(child_buffer.buffer()), 0, 0);
    child.send_commit();

    let xdg_surface = CcXdgSurface::new(
        wm_base
            .send_get_xdg_surface(&root)
            .ok_or_else(|| failed("get_xdg_surface"))?,
    );
    let toplevel = CcXdgToplevel::new(
        xdg_surface
            .send_get_toplevel()
            .ok_or_else(|| failed("get_toplevel"))?,
    );
    let (answered, flag, buffer) = (root.clone(), state.clone(), Rc::new(root_buffer));
    xdg_surface.set_configure(move |xdg, serial| {
        xdg.send_ack_configure(serial);
        answered.send_attach(Some(buffer.buffer()), 0, 0);
        answered.send_commit();
        flag.borrow_mut().configured = true;
    });
    toplevel.send_set_app_id("pointer-constraints");
    toplevel.send_set_title("pointer constraints test");
    root.send_commit();
    let deadline = std::time::Instant::now() + STEP;
    while !state.borrow().configured {
        if std::time::Instant::now() >= deadline {
            return Err("the window was not configured".to_owned());
        }
        wl.roundtrip(STEP).map_err(|e| e.to_string())?;
    }
    wl.roundtrip(STEP).map_err(|e| e.to_string())?;

    // Everything the handlers and the window need stays alive with the client.
    let keep: Box<dyn std::any::Any> = Box::new((
        seat,
        shm,
        subcompositor,
        wm_base,
        keyboard,
        subsurface,
        xdg_surface,
        toplevel,
        child_buffer,
    ));
    Ok(Client {
        _keep: keep,
        wl_compositor: compositor,
        constraints,
        pointer,
        root,
        child,
        lock: None,
        confine: None,
        state,
    })
}

fn main() {
    let wl = match connect(NAME) {
        Ok(wl) => wl,
        Err(code) => std::process::exit(code),
    };
    let mut client = match setup(&wl) {
        Ok(client) => client,
        Err(message) => {
            eprintln!("{NAME}: {message}");
            emit("error setup");
            std::process::exit(1);
        }
    };
    emit("started");

    let code = serve(
        NAME,
        &wl,
        |line| {
            let line = line.trim();
            if line == "exit" {
                return Flow::Quit(0);
            }
            // Every command is a synchronisation point with the compositor.
            if wl.roundtrip(STEP).is_err() {
                return Flow::Quit(1);
            }
            if line == "report" {
                emit(&report(&client.state.borrow()));
            } else if line == "destroy" {
                emit(if client.destroy(&wl) {
                    "ok"
                } else {
                    "error destroy"
                });
            } else {
                emit(if client.constrain(&wl, line) {
                    "ok"
                } else {
                    "error command"
                });
            }
            Flow::Continue
        },
        || Flow::Continue,
    );
    std::process::exit(code);
}
