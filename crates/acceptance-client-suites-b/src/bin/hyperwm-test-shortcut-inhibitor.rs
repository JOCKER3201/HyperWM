// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a toplevel (`shortcut-inhibitor`) that inhibits the
//! compositor's keyboard shortcuts for its surface on request.
//!
//! Standard output: `started` once the window is mapped; `inhibiting` when
//! the compositor activates the inhibitor; `inhibit disabled by compositor`
//! when it deactivates it; `inhibit disabled by request` after `off`.
//! Standard input: `on` (create the inhibitor for the surface and the seat),
//! `off` (destroy the inhibitor and exit) and `exit`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_b::clientkit::{connect, finish, quiet_sink, serve};
use hyperwm_acceptance_wl::client::keyboard_shortcuts_inhibit_unstable_v1::{
    CcZwpKeyboardShortcutsInhibitManagerV1, CcZwpKeyboardShortcutsInhibitorV1,
};
use hyperwm_acceptance_wl::client::wayland::{CcWlPointer, CcWlSeat};
use hyperwm_acceptance_wl::{Flow, Sp, Toplevel, ToplevelOptions, Wl, bind, emit};

const NAME: &str = "hyperwm-test-shortcut-inhibitor";
const STEP: Duration = Duration::from_secs(5);

fn run(wl: &Wl) -> Result<i32, String> {
    let manager = bind!(wl, CcZwpKeyboardShortcutsInhibitManagerV1, 1)
        .ok_or("the compositor announces no zwp_keyboard_shortcuts_inhibit_manager_v1")?;
    let seat = bind!(wl, CcWlSeat, 9).ok_or("the compositor announces no wl_seat")?;
    // The pointer object only has to exist, as the window of an ordinary
    // client has one; its events are not interesting here.
    let _pointer = CcWlPointer::new(
        seat.send_get_pointer()
            .ok_or("wl_seat.get_pointer failed")?,
    );

    let window = Rc::new(
        Toplevel::new(
            wl,
            quiet_sink(),
            ToplevelOptions {
                app_id: "shortcut-inhibitor".to_owned(),
                title: "shortcut-inhibitor test client".to_owned(),
                size: (1280, 720),
                ..ToplevelOptions::default()
            },
        )
        .map_err(|e| format!("cannot create the window: {e}"))?,
    );
    window
        .wait_configured(wl, STEP)
        .map_err(|e| format!("the window was not configured: {e}"))?;
    emit("started");

    let inhibitor: Rc<RefCell<Option<Sp<CcZwpKeyboardShortcutsInhibitorV1>>>> =
        Rc::new(RefCell::new(None));
    let commands = window.clone();
    let closing = window.clone();
    Ok(serve(
        NAME,
        wl,
        move |line| {
            match line.trim() {
                "on" => {
                    let Some(proxy) = manager.send_inhibit_shortcuts(commands.surface(), &seat)
                    else {
                        eprintln!("{NAME}: inhibit_shortcuts failed");
                        return Flow::Quit(1);
                    };
                    let created = CcZwpKeyboardShortcutsInhibitorV1::new(proxy);
                    created.set_active(|_| emit("inhibiting"));
                    created.set_inactive(|_| emit("inhibit disabled by compositor"));
                    *inhibitor.borrow_mut() = Some(created);
                }
                "off" => {
                    if let Some(active) = inhibitor.borrow_mut().take() {
                        active.send_destroy();
                    }
                    // Make sure the destruction reaches the compositor before
                    // the process ends.
                    if let Err(error) = wl.roundtrip(STEP) {
                        eprintln!("{NAME}: round trip failed: {error}");
                    }
                    emit("inhibit disabled by request");
                    return Flow::Quit(0);
                }
                "exit" => return Flow::Quit(0),
                other => eprintln!("{NAME}: unknown command '{other}'"),
            }
            Flow::Continue
        },
        move || {
            if closing.is_closed() {
                Flow::Quit(0)
            } else {
                Flow::Continue
            }
        },
    ))
}

fn main() {
    let result = connect(NAME).map(|wl| run(&wl));
    std::process::exit(finish(NAME, result));
}
