// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The `hyperwm-scanner` command line tool.
//
// Generates Wayland protocol bindings. The output is
// `<output-dir>/<module>.rs`; interfaces that the given file does not define are
// assumed to live at the crate root of the including crate.

use std::path::PathBuf;
use std::process::ExitCode;

use hyperwm_scanner::{Generator, Side};

const USAGE: &str = "usage: hyperwm-scanner [--client] <protocol.xml> <output-dir>";

fn main() -> ExitCode {
    let mut side = Side::Server;
    let mut paths: Vec<String> = Vec::new();

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-v" | "--version" => {
                println!("{}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "-c" | "--client" => side = Side::Client,
            "--no-interfaces" | "--wayland-enums" => {
                eprintln!("{arg} is not supported");
                return ExitCode::FAILURE;
            }
            _ => {
                if paths.len() == 2 {
                    eprintln!("Too many args or unknown arg {arg}");
                    return ExitCode::FAILURE;
                }
                paths.push(arg);
            }
        }
    }

    let [protocol, out_dir] = paths.as_slice() else {
        eprintln!("Not enough args\n{USAGE}");
        return ExitCode::FAILURE;
    };

    let result = Generator::new()
        .side(side)
        .fallback_path("crate")
        .protocol(protocol)
        .write(PathBuf::from(out_dir));
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hyperwm-scanner: {e}");
            ExitCode::FAILURE
        }
    }
}
