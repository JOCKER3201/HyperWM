// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Scenario client: a one-shot helper that finds the foreign toplevel with a
//! given app id through `zwlr_foreign_toplevel_manager_v1` and asks the
//! compositor to minimize or restore it.
//!
//! Usage: `hyperwm-test-foreign-toplevel APP_ID minimize|restore`. Exit code
//! 0 once the request was synchronised with the compositor; 1 with a message
//! on standard error otherwise (no manager, no toplevel with that app id,
//! failed synchronisation, wrong usage).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_acceptance_client_suites_b::clientkit::{connect, finish};
use hyperwm_acceptance_wl::client::wlr_foreign_toplevel_management_unstable_v1::{
    CcZwlrForeignToplevelHandleV1, CcZwlrForeignToplevelManagerV1,
};
use hyperwm_acceptance_wl::{Sp, Wl, bind};

const NAME: &str = "hyperwm-test-foreign-toplevel";
const STEP: Duration = Duration::from_secs(5);

type Target = Rc<RefCell<Option<Sp<CcZwlrForeignToplevelHandleV1>>>>;

fn run(wl: &Wl, app_id: &str, restore: bool) -> Result<i32, String> {
    let manager = bind!(wl, CcZwlrForeignToplevelManagerV1, 3)
        .ok_or("foreign toplevel manager is unavailable")?;

    let target: Target = Rc::new(RefCell::new(None));
    let handles: Rc<RefCell<Vec<Sp<CcZwlrForeignToplevelHandleV1>>>> =
        Rc::new(RefCell::new(Vec::new()));
    let wanted = app_id.to_owned();
    let (found, kept) = (target.clone(), handles.clone());
    manager.set_toplevel(move |_, proxy| {
        let handle = CcZwlrForeignToplevelHandleV1::new(proxy.clone());
        let announced = Rc::new(RefCell::new(String::new()));
        let id = announced.clone();
        handle.set_app_id(move |_, app_id| *id.borrow_mut() = app_id.to_owned());
        let (wanted, slot, this) = (wanted.clone(), found.clone(), handle.clone());
        let id = announced.clone();
        handle.set_done(move |_| {
            if *id.borrow() == wanted {
                *slot.borrow_mut() = Some(this.clone());
            }
        });
        let (slot, this) = (found.clone(), handle.clone());
        handle.set_closed(move |_| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|t| t.addr() == this.addr()) {
                *slot = None;
            }
        });
        kept.borrow_mut().push(handle);
    });
    manager.set_finished(|_| {});

    wl.roundtrip(STEP)
        .map_err(|e| format!("cannot read the toplevel list: {e}"))?;
    for _ in 0..3 {
        if target.borrow().is_some() {
            break;
        }
        wl.roundtrip(STEP)
            .map_err(|e| format!("cannot read the toplevel list: {e}"))?;
    }
    let Some(handle) = target.borrow().clone() else {
        return Err(format!("no foreign toplevel found for app ID {app_id}"));
    };

    if restore {
        handle.send_unset_minimized();
    } else {
        handle.send_set_minimized();
    }
    wl.roundtrip(STEP)
        .map_err(|e| format!("failed to synchronize the request: {e}"))?;
    Ok(0)
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (app_id, action) = match arguments.as_slice() {
        [app_id, action] => (app_id.clone(), action.clone()),
        _ => {
            eprintln!("usage: {NAME} APP_ID minimize|restore");
            std::process::exit(1);
        }
    };
    let restore = match action.as_str() {
        "minimize" => false,
        "restore" => true,
        other => {
            eprintln!("{NAME}: unknown action: {other}");
            std::process::exit(1);
        }
    };
    let result = connect(NAME).map(|wl| run(&wl, &app_id, restore));
    std::process::exit(finish(NAME, result));
}
