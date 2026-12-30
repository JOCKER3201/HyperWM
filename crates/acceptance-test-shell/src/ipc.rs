// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The IPC request `testshell` of the shell compositor.
//!
//! - `testshell journal [prefix]`: the first line is `journal <count>`, then
//!   the journal lines that start with `prefix` (all without one), oldest
//!   first;
//! - `testshell clear`: forgets the journal lines and the consumed keys,
//!   replies `ok`;
//! - `testshell state`: `key=value` lines: `active` (1 while a shell is
//!   registered), `restarts` (the compositor's restart count), `created`,
//!   `registered`, `rendered` (frames the shell was asked
//!   for), `presented`, `name` (the registered shell's name, `-`
//!   without one), `contract`, `consume` (comma-separated keycodes, `-`),
//!   `journal_file` (the file name in the scratch directory, `-`),
//!   `scenes` (commits of the shell's elements, which `clear` does not
//!   forget),
//!   `animating` (1 while the duration of the last `testshell:animate` has
//!   not run out), `animation_renders` (the most renders any one output made
//!   while the animation asked for frames, since `testshell:animate` last
//!   ran).
//!
//! Anything else replies `unknown testshell command: <text>`.

use std::rc::Rc;
use std::time::Instant;

use hyperwm_compositor::embed::registration::{G_EMBED_MANAGER, shell_active};
use hyperwm_compositor::ipc::s1::s1::{Command, CommandMatch, Request, Response, sock};

use crate::journal;

/// Registers the request `testshell` on the request socket (an after-init
/// hook of the shell compositor: the socket exists then).
pub fn install() {
    let Some(socket) = sock().try_pin() else {
        eprintln!("acceptance: the request socket does not exist, testshell not registered");
        return;
    };
    let command = socket.register_command(Command {
        name: "testshell".to_string(),
        match_: CommandMatch::Prefix,
        handler: Rc::new(|request: &Request| Response::text(handle(&request.command))),
    });
    if command.is_null() {
        eprintln!("acceptance: a request named testshell exists already");
    }
}

/// The reply to a `testshell` request.
pub fn handle(command: &str) -> String {
    let rest = command.strip_prefix("testshell").unwrap_or(command).trim();
    let (verb, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    match verb {
        "journal" => {
            let lines = journal::lines(arg.trim());
            let mut reply = format!("journal {}", lines.len());
            for line in lines {
                reply.push('\n');
                reply.push_str(&line);
            }
            reply
        }
        "clear" => {
            journal::clear();
            "ok".to_string()
        }
        "state" => state(),
        _ => format!("unknown testshell command: {rest}"),
    }
}

/// The `testshell state` reply.
fn state() -> String {
    let (restarts, registration) = match G_EMBED_MANAGER.try_pin() {
        Some(mgr) => (mgr.restarts(), mgr.registration()),
        None => (0, None),
    };
    let (name, contract) = match &registration {
        Some(r) => (
            r.name.clone(),
            format!("{}.{}", r.contract.major, r.contract.minor),
        ),
        None => ("-".to_string(), "-".to_string()),
    };
    let (created, registered, rendered, presented, consume, animating, animation_renders, scenes) =
        journal::with(|j| {
            let consume = j
                .consume_keys
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let animating = j.animate_until.is_some_and(|until| Instant::now() < until);
            let animation_renders = j.animation_renders.values().copied().max().unwrap_or(0);
            (
                j.created,
                j.registered,
                j.rendered,
                j.presented,
                consume,
                animating,
                animation_renders,
                j.scenes,
            )
        });
    let consume = if consume.is_empty() {
        "-".to_string()
    } else {
        consume
    };
    let journal_file = journal::file_path()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "-".to_string());
    [
        format!("active={}", u8::from(shell_active())),
        format!("restarts={restarts}"),
        format!("created={created}"),
        format!("registered={registered}"),
        format!("rendered={rendered}"),
        format!("presented={presented}"),
        format!("name={name}"),
        format!("contract={contract}"),
        format!("consume={consume}"),
        format!("journal_file={journal_file}"),
        format!("scenes={scenes}"),
        format!("animating={}", u8::from(animating)),
        format!("animation_renders={animation_renders}"),
    ]
    .join("\n")
}
