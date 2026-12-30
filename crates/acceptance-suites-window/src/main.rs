// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The group binary of the window suites: `hyperwm-acceptance-group-window`.
//!
//! With `--activating-client` or `--geometry-client` as the first argument it
//! runs that test window instead of the suites; the tests start them that way.

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("--activating-client") {
        args.next();
        std::process::exit(hyperwm_acceptance_suites_window::activating_client::main(
            args,
        ));
    }
    if args.peek().map(String::as_str) == Some("--geometry-client") {
        args.next();
        std::process::exit(hyperwm_acceptance_suites_window::geometry_client::main(
            args,
        ));
    }
    std::process::exit(hyperwm_acceptance::group_main(
        "window",
        hyperwm_acceptance_suites_window::suites(),
    ));
}
