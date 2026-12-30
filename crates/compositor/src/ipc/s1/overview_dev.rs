// HyperWM: the overview's dev functions as a socket1
// request (docs/OVERVIEW.md section 12: "exposing them over IPC (and the
// HYPER_SHELL_DEV gate)"). BSD-3-Clause, as the rest of the compositor.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
//
// The request `overviewdev FUNCTION [ARGUMENTS]` runs one of the functions of
// hyperwm-overview's `dev.rs` (the `recents` target of hyper-shell, which
// has the same functions) on the open overview, with the time now:
//
//   overviewdev key NAME                 NAME is one of left, right, tab, backtab, enter, delete, escape
//   overviewdev drag X Y DX DY MS        a played finger from (X, Y) moving by (DX, DY) in MS milliseconds
//   overviewdev hold X Y DX DY MS        the same, its moves starting 500 ms after the press
//   overviewdev add SIDE                 the add-desk row
//   overviewdev state                    `closed`, or the open overview as compact JSON
//
// The reply is the function's: `ok`, `recents is closed`, `unknown key NAME`,
// or the state. The functions play input (keys and fingers), so the request
// exists only when the environment variable `HYPERWM_OVERVIEW_DEV` is set to
// something other than an empty string or `0` when the compositor creates
// its socket (hyper-shell's gate is `HYPER_SHELL_DEV`); without it the
// request is not registered and answers `unknown request`.

use crate::ipc::s1::s1::{Request, Response};
use crate::overview::manager::G_OVERVIEW_MANAGER;
use hyperwm_utils::string::VarList;

/// The environment variable that turns the request on.
pub const DEV_GATE: &str = "HYPERWM_OVERVIEW_DEV";

/// Whether the gate is open: the variable is set to something other than
/// an empty string or `0`.
pub fn dev_gate_open() -> bool {
    std::env::var_os(DEV_GATE).is_some_and(|value| !value.is_empty() && value != "0")
}

/// The requests' number arguments: `Number(arg)` of a played function (a
/// finite number or nothing).
fn number(arg: &str) -> Option<f64> {
    arg.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

/// The request `overviewdev`.
pub fn overview_dev_request(request: &Request) -> Response {
    let vars = VarList::new(&request.command, 0, ' ', false);
    let function = vars.get(1);

    let Some(manager) = G_OVERVIEW_MANAGER.try_pin() else {
        return Response::text("recents is closed");
    };

    let reply = match function.as_str() {
        "key" => {
            let name = vars.get(2);
            manager.run(|overviews, now| overviews.dev_key(&name, now))
        }
        "drag" | "hold" => {
            let mut args = [0.0f64; 5];
            for (i, arg) in args.iter_mut().enumerate() {
                match number(&vars.get(i + 2)) {
                    Some(n) => *arg = n,
                    None => return Response::text(format!("invalid arg {}", i + 1)),
                }
            }
            let ms = args[4] as i64;
            manager.run(|overviews, now| {
                if function == "drag" {
                    overviews.dev_drag(args[0], args[1], args[2], args[3], ms, now)
                } else {
                    overviews.dev_hold(args[0], args[1], args[2], args[3], ms, now)
                }
            })
        }
        "add" => {
            let side = vars.get(2);
            manager.run(|overviews, now| overviews.dev_add(&side, now))
        }
        "state" => manager.run(|overviews, _now| overviews.dev_state()),
        _ => "not enough args".to_string(),
    };

    Response::text(reply)
}
