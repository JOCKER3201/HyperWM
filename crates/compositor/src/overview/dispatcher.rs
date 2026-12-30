// HyperWM: the built-in `overview` dispatcher (docs/OVERVIEW.md section 4). Its arguments:
// `toggle` (also the empty argument), `open`, `close`; an output name may follow (`toggle DP-1`), else the focused
// monitor. Key bindings, the gesture bindings of the `gestures` list, `hyperctl dispatch` and `Host::dispatch`
// reach it through the dispatcher registry. With `desktop:overview` off it does nothing. Opening this way is the
// shell's atomic opening (500 ms, emphasized curve). BSD-3-Clause, as the rest of the compositor.
//
// `close` with an output closes the overview only when it is open there (without one, `close_all`); `toggle`
// and `open` on an output that does not exist report it, as `focusmonitor` does.
//
// Owner (fleet Overview): unit overview-glue; docs/OVERVIEW.md section 12. The architect wrote the signature; the
// registration is overview-glue's targeted edit in crates/compositor/src/config/dispatchers/builtins.rs (and the
// table entry in crates/config/src/dispatchers).

//! The `overview` dispatcher.

use hyperwm_config::dispatchers::{Dispatch, OverviewAction, parse};

use crate::config::dispatchers::builtins::dispatcher_error;
use crate::config::shared::actions::config_actions::{ActionErrorCode, ActionErrorLevel};
use crate::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use crate::overview::model::monitor_by_name;
use crate::shared_defs::DispatchResult;

/// The dispatcher's name.
pub const NAME: &str = "overview";

/// `overview <toggle|open|close> [output]`.
pub fn dispatch(arg: &str) -> DispatchResult {
    match parse(NAME, arg) {
        Ok(Dispatch::Overview { action, monitor }) => run(action, monitor.as_deref()),
        Ok(other) => dispatcher_error(
            format!("{NAME}: unexpected parse {other:?}"),
            ActionErrorLevel::Error,
            ActionErrorCode::InvalidArgument,
        ),
        Err(e) => dispatcher_error(e, ActionErrorLevel::Error, ActionErrorCode::InvalidArgument),
    }
}

/// Runs a parsed `overview` call: `action` on `output` (`None`: the focused monitor).
pub fn run(action: OverviewAction, output: Option<&str>) -> DispatchResult {
    if !OverviewManager::enabled() {
        return DispatchResult::default();
    }
    let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() else {
        return DispatchResult::default();
    };
    if let Some(name) = output
        && !monitor_by_name(name).valid()
    {
        return dispatcher_error(
            format!("{NAME}: monitor not found"),
            ActionErrorLevel::Warning,
            ActionErrorCode::NotFound,
        );
    }
    mgr.run(|overviews, now| match action {
        OverviewAction::Toggle => overviews.toggle(output, now),
        OverviewAction::Open => overviews.open(output, now),
        OverviewAction::Close => {
            let open_there = match output {
                Some(name) => overviews.shared.recents_screen.as_deref() == Some(name),
                None => true,
            };
            if open_there {
                overviews.close(now);
            }
        }
    });
    DispatchResult::default()
}
