// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The activating test window: a client that asks for its own activation when
//! told to. It lives in the group binary, which runs it when its first
//! argument is `--activating-client`, so the crate ships no further binary.
//!
//! Options: `--class <app id>` (default `hyperwm-test-activating`).
//!
//! Standard output, one line per event: `ready` once the window is mapped,
//! then the events of the window and its seat (`configure ...`,
//! `keyboard-enter`, `keyboard-leave`, ...), `activate-sent <serial>` after the
//! activation request went out and `close` when the compositor asks the
//! window to close.
//!
//! Standard input: `activate` gets an activation token that carries the serial
//! of the seat's last event, as an application does when it wants attention,
//! and activates the window with it; `quit` ends the client.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_wl::client::wayland::{CcWlKeyboard, CcWlSeat, WlSeatCapability};
use hyperwm_acceptance_wl::client::xdg_activation_v1::{CcXdgActivationTokenV1, CcXdgActivationV1};
use hyperwm_acceptance_wl::{
    Flow, Sp, StdinLines, Toplevel, ToplevelOptions, Wl, bind, emit, run_loop, stdout_sink,
};

/// Runs the client with the arguments after `--activating-client` and returns
/// the process exit code.
pub fn main(args: impl Iterator<Item = String>) -> i32 {
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("hyperwm-test-activating: {e}");
            1
        }
    }
}

fn run(mut args: impl Iterator<Item = String>) -> std::io::Result<i32> {
    let mut class = "hyperwm-test-activating".to_owned();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--class" => {
                class = args.next().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "--class needs a value")
                })?;
            }
            other => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("unknown option {other}"),
                ));
            }
        }
    }

    let wl = Wl::connect()?;
    // The seat comes first, with its keyboard: the window is focused as soon
    // as it maps, and only a keyboard that exists by then gets the enter event
    // whose serial an activation token needs.
    let seat = KeyboardSerial::new(&wl)?;
    wl.roundtrip(Duration::from_secs(5))?;
    wl.roundtrip(Duration::from_secs(5))?;
    let activation = bind!(wl, CcXdgActivationV1, 1).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "the compositor does not announce xdg_activation_v1",
        )
    })?;
    let toplevel = Toplevel::new(
        &wl,
        stdout_sink(),
        ToplevelOptions {
            app_id: class.clone(),
            title: class,
            ..ToplevelOptions::default()
        },
    )?;
    toplevel.wait_configured(&wl, Duration::from_secs(5))?;
    wl.roundtrip(Duration::from_secs(5))?;
    emit("ready");
    if toplevel.is_closed() {
        return Ok(0);
    }

    let mut stdin = StdinLines::new();
    let code = run_loop(
        &wl,
        &mut stdin,
        None,
        |line| match line.trim() {
            "activate" => {
                if let Err(e) = activate(&wl, &activation, &seat, &toplevel) {
                    eprintln!("hyperwm-test-activating: activation failed: {e}");
                } else {
                    emit(&format!(
                        "activate-sent {} keyboard={}",
                        seat.last_serial(),
                        seat.has_keyboard()
                    ));
                }
                Flow::Continue
            }
            "quit" => Flow::Quit(0),
            other => {
                eprintln!("hyperwm-test-activating: unknown command {other:?}");
                Flow::Continue
            }
        },
        || {
            if toplevel.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    )?;
    Ok(code.unwrap_or(0))
}

/// Gets a token with the seat's last serial and activates the window with it.
fn activate(
    wl: &Wl,
    activation: &CcXdgActivationV1,
    seat: &KeyboardSerial,
    toplevel: &Toplevel,
) -> std::io::Result<()> {
    let proxy = activation.send_get_activation_token().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "get_activation_token failed",
        )
    })?;
    let token = CcXdgActivationTokenV1::new(proxy);
    let done: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let slot = done.clone();
    token.set_done(move |_, value| *slot.borrow_mut() = Some(value.to_owned()));
    token.send_set_serial(seat.last_serial(), seat.seat());
    token.send_commit();
    wl.dispatch_until(Duration::from_secs(5), || done.borrow().is_some())?;
    let value = done.borrow().clone().unwrap_or_default();
    activation.send_activate(&value, toplevel.surface());
    wl.roundtrip(Duration::from_secs(5))
}

/// The seat and the serial of the last keyboard event the window saw (the
/// enter event that focused it, or a later key or modifiers event), which is
/// what an activation token must carry to be allowed to move the focus.
struct KeyboardSerial {
    seat: Sp<CcWlSeat>,
    keyboard: Rc<RefCell<Option<Sp<CcWlKeyboard>>>>,
    serial: Rc<Cell<u32>>,
}

impl KeyboardSerial {
    fn new(wl: &Wl) -> std::io::Result<KeyboardSerial> {
        let seat = bind!(wl, CcWlSeat, 5).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the compositor does not announce wl_seat",
            )
        })?;
        let keyboard: Rc<RefCell<Option<Sp<CcWlKeyboard>>>> = Rc::new(RefCell::new(None));
        let serial = Rc::new(Cell::new(0u32));
        let slot = keyboard.clone();
        let last = serial.clone();
        seat.set_capabilities(move |seat, caps| {
            if !caps.contains(WlSeatCapability::KEYBOARD) || slot.borrow().is_some() {
                return;
            }
            let Some(proxy) = seat.send_get_keyboard() else {
                return;
            };
            let kb = CcWlKeyboard::new(proxy);
            kb.set_keymap(|_, _, _fd, _size| {});
            let s = last.clone();
            kb.set_enter(move |_, serial, _, _| {
                s.set(serial);
                emit("keyboard-enter");
            });
            let s = last.clone();
            kb.set_leave(move |_, serial, _| {
                s.set(serial);
                emit("keyboard-leave");
            });
            let s = last.clone();
            kb.set_key(move |_, serial, _, _, _| s.set(serial));
            let s = last.clone();
            kb.set_modifiers(move |_, serial, _, _, _, _| s.set(serial));
            *slot.borrow_mut() = Some(kb);
        });
        Ok(KeyboardSerial {
            seat,
            keyboard,
            serial,
        })
    }

    fn seat(&self) -> &Sp<CcWlSeat> {
        &self.seat
    }

    fn last_serial(&self) -> u32 {
        self.serial.get()
    }

    fn has_keyboard(&self) -> bool {
        self.keyboard.borrow().is_some()
    }
}
