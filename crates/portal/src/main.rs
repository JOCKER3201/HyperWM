// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The terminate hook starts a watchdog thread that aborts the process when it has not exited 5 s after terminating.
// The binary is xdg-desktop-portal-hyperwm and reports HyperWM's portal version.

use std::process::ExitCode;
use std::time::Duration;

use hyperwm_portal::helpers::log::{set_quiet, set_verbose};
use hyperwm_portal::{PortalOptions, VERSION, log, run};

fn print_help() {
    print!(
        "┃ xdg-desktop-portal-hyperwm
┣━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
┃ -v (--verbose)    → enable trace logging
┃ -q (--quiet)      → disable logging
┃ -h (--help)       → print this menu
┃ -V (--version)    → print the portal's version
"
    );
}

fn main() -> ExitCode {
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--verbose" | "-v" => set_verbose(true),
            "--quiet" | "-q" => set_quiet(true),
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("xdg-desktop-portal-hyperwm v{VERSION}");
                return ExitCode::SUCCESS;
            }
            _ => {
                print_help();
                return ExitCode::FAILURE;
            }
        }
    }

    log!(Log, "Initializing the portal...");

    let options = PortalOptions {
        take_signals: true,
        on_terminate: Some(Box::new(|| {
            // if we don't exit in 5s, we'll kill by force. Nuclear option.
            let _ = std::thread::Builder::new()
                .name("portal-watchdog".into())
                .spawn(|| {
                    std::thread::sleep(Duration::from_secs(5));
                    std::process::abort();
                });
        })),
        ..PortalOptions::default()
    };

    let code = run(options);
    if code == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(code as u8)
    }
}
