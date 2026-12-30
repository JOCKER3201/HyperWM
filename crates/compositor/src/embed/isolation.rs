// HyperWM (unit embed): every call into the shell
// runs under `std::panic::catch_unwind`; a panic drops the shell's scene
// elements and images and restarts it (`crate::embed::registration`), while
// clients and the session lock stay.
//
// Contract (architect of the fleet Skeleton): `call_shell`; owner: embed.
//
// "Calls into the shell" are the `Shell` methods, the factory, dropping a
// shell object, the dispatchers the shell registered (shell code run by
// key bindings, gestures, `hyperctl dispatch` or `Host::dispatch`) and
// dropping them, and the selection sources the shell offers (fleet Desktop:
// `call_shell_code`, `crate::embed::selection`). While one runs,
// `EmbedManager::in_call` is set: no other call into the shell starts, and
// events wait in the queue (`crate::embed::events`). After a panic the
// shell object stays in its slot until the restart has dropped its parts.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use hyperwm_embed::Shell;

use crate::embed::registration::{G_EMBED_MANAGER, restart_after_panic, stop_shell};
use crate::embed::{events, input};
use crate::shared_defs::DispatchResult;

/// Runs `f` on the registered shell under `catch_unwind` with the "no call
/// while a call runs" rule; returns `None` when no shell is registered, a
/// call into the shell is already running, or the call panicked (the shell
/// is then restarted, right after the call unwound). Events raised during
/// the call are delivered after it returns.
pub fn call_shell<R>(f: impl FnOnce(&mut dyn Shell) -> R) -> Option<R> {
    let mgr = G_EMBED_MANAGER.try_pin()?;
    if mgr.in_call.get() {
        crate::log!(
            Err,
            "embed: a call into the shell while another one runs was refused"
        );
        return None;
    }
    let mut shell = mgr.shell.take()?;
    drop(mgr);

    let result = run_isolated(|| f(shell.as_mut()));

    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        // The manager went away during the call (the compositor tore down):
        // the shell goes with it.
        drop_shell(Some(shell));
        return result;
    };

    match result {
        Some(value) => {
            mgr.shell.set(Some(shell));
            let stop = mgr.stop_requested.replace(false);
            let restart = mgr.restart_requested.get();
            drop(mgr);

            if stop {
                stop_shell();
            } else if restart {
                restart_after_panic();
            } else {
                events::flush_queue();
                // Keys of the shell's virtual keyboard queued during the call (contract 1.9).
                super::virtual_keyboard::run_pending();
                // A cursor shape the shell set during the call shows now
                // while the pointer is the shell's (docs/DESKTOP.md, 4.4).
                input::show_pending_cursor();
            }
            Some(value)
        }
        None => {
            // Back into its slot: the restart drops the shell's parts first
            // and the object after them (hyperwm-embed, "Isolation").
            mgr.shell.set(Some(shell));
            drop(mgr);
            restart_after_panic();
            None
        }
    }
}

/// Whether a call into the shell is running on this thread. The crash
/// reporter's panic hook asks it: a panic in shell code is caught and
/// restarts the shell, it does not end the compositor.
pub fn in_shell_call() -> bool {
    G_EMBED_MANAGER
        .try_pin()
        .is_some_and(|mgr| mgr.in_call.get())
}

/// Runs shell code `f` under `catch_unwind` with `in_call` set; `None` when
/// it panicked (logged). Does not restart: the caller decides.
pub(crate) fn run_isolated<R>(f: impl FnOnce() -> R) -> Option<R> {
    let mgr = G_EMBED_MANAGER.try_pin();
    let outer = mgr.as_ref().is_some_and(|m| m.in_call.replace(true));
    drop(mgr);

    let result = catch_unwind(AssertUnwindSafe(f));

    if !outer {
        if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
            mgr.in_call.set(false);
        }
    }

    match result {
        Ok(value) => Some(value),
        Err(payload) => {
            crate::log!(
                Err,
                "embed: the shell panicked: {}",
                panic_message(payload.as_ref())
            );
            None
        }
    }
}

/// Drops a shell object under `catch_unwind` (its `Drop` is shell code).
pub(crate) fn drop_shell(shell: Option<Box<dyn Shell>>) {
    let Some(shell) = shell else {
        return;
    };
    if run_isolated(move || drop(shell)).is_none() {
        crate::log!(
            Err,
            "embed: dropping the shell panicked; its remaining parts are leaked"
        );
    }
}

/// Runs a dispatcher the shell registered (shell code) under `catch_unwind`.
/// Outside a shell call it counts as one: events raised meanwhile wait, and
/// a panic restarts the shell. Inside a shell call (the shell ran its own
/// dispatcher through `Host::dispatch`) a panic restarts the shell once that
/// call returns.
pub(crate) fn call_shell_dispatcher(f: impl FnOnce() -> DispatchResult) -> DispatchResult {
    let nested = in_shell_call();
    match run_isolated(f) {
        Some(result) => {
            if !nested {
                events::flush_queue();
                // Keys of the shell's virtual keyboard queued during the call (contract 1.9).
                super::virtual_keyboard::run_pending();
                input::show_pending_cursor();
            }
            result
        }
        None => {
            restart_after_panic();
            DispatchResult {
                success: false,
                error: "the shell's dispatcher panicked".into(),
                ..Default::default()
            }
        }
    }
}

/// Runs other shell code `f` (a selection source's methods, dropping what
/// the shell handed over) under `catch_unwind`, as
/// [`call_shell_dispatcher`] runs a shell dispatcher: outside a shell call
/// it counts as one, and a panic restarts the shell (after the running
/// shell call, inside one). `None` when it panicked.
pub(crate) fn call_shell_code<R>(f: impl FnOnce() -> R) -> Option<R> {
    let nested = in_shell_call();
    match run_isolated(f) {
        Some(result) => {
            if !nested {
                events::flush_queue();
                // Keys of the shell's virtual keyboard queued during the call (contract 1.9).
                super::virtual_keyboard::run_pending();
            }
            Some(result)
        }
        None => {
            restart_after_panic();
            None
        }
    }
}

/// The text of a panic payload (`panic!` with a literal or a formatted
/// message).
fn panic_message(payload: &(dyn Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&'static str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.as_str()
    } else {
        "(no message)"
    }
}
