// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// hyperctl is a library plus the binary `hyperctl` (src/main.rs), so HyperDE talks to HyperWM's request socket through the same code (docs/PICTURE.md, section "hyperctl and start-hyperwm"). The modules are `environment` (the variables the client reads and the runtime directory), `ipc` (the socket exchange), `instance` (instance discovery), `request` (requests, batch, the rolling log, the instance listing), `cli` (the command line) and `strings` (the usage texts); `events` is a client of `.socket2.sock` for HyperDE, and `ipc::send` and `request_at` run one request and return its reply without printing it.

//! hyperctl: the client of the request socket (`.socket.sock`) and of the
//! event socket (`.socket2.sock`) under
//! `$XDG_RUNTIME_DIR/hyperwm/<instance signature>/`.

pub mod cli;
pub mod environment;
pub mod events;
pub mod instance;
pub mod ipc;
pub mod request;
pub mod strings;

pub use cli::{LineReader, LineeditReader, run};
pub use environment::Environment;
pub use instance::{InstanceData, instances, parse_instance};
pub use ipc::IpcError;
pub use request::Client;

/// One request to the instance `signature` below the runtime directory
/// `runtime_dir` (the directory that holds `hyperwm/`), with a 5 s receive
/// timeout; the reply as text (invalid UTF-8 is replaced). This is
/// `hyperctl <request>` without the command line and the printing, for
/// HyperDE; errors are `request()`'s, with its exit codes
/// (`IpcError::exit_code`).
pub fn request_at(
    runtime_dir: &std::path::Path,
    signature: &str,
    request: &str,
) -> Result<String, IpcError> {
    if signature.is_empty() {
        return Err(IpcError::NoInstance);
    }
    let path = runtime_dir
        .join("hyperwm")
        .join(signature)
        .join(".socket.sock");
    let reply = ipc::send(&path, request.as_bytes(), Some(ipc::REQUEST_TIMEOUT))?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// `main` for the process: runs `hyperctl` with the process's arguments,
/// environment, standard output and line editor. Returns the exit status
/// (-1 is 255 as a process's).
pub fn run_process() -> i32 {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    run(
        &args,
        Environment::from_process(),
        &mut out,
        &mut LineeditReader,
    )
}
