// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Command-line helpers shared by the generic test clients.
//!
//! The clients are `hyperwm-test-window` (an `xdg_toplevel`) and
//! `hyperwm-test-layer` (a layer surface). Both print one event per line on
//! standard output and read one command per line from standard input; see
//! `README.md` of the workspace and the `--help` output of each client.

/// One parsed `--name[=value]` option.
pub type ParsedOption = (String, Option<String>);

/// Splits `args` into options. `flags` names the options that take no value;
/// every other option takes the next argument (or the text after `=`).
/// Positional arguments are an error: the clients take options only.
pub fn parse_options(
    args: impl IntoIterator<Item = String>,
    flags: &[&str],
) -> Result<Vec<ParsedOption>, String> {
    let mut parsed = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let Some(option) = arg.strip_prefix("--") else {
            return Err(format!("unexpected argument {arg:?}"));
        };
        if let Some((name, value)) = option.split_once('=') {
            parsed.push((name.to_owned(), Some(value.to_owned())));
        } else if flags.contains(&option) {
            parsed.push((option.to_owned(), None));
        } else {
            let value = args
                .next()
                .ok_or_else(|| format!("option --{option} needs a value"))?;
            parsed.push((option.to_owned(), Some(value)));
        }
    }
    Ok(parsed)
}

/// Parses `AARRGGBB` or `0xAARRGGBB`.
pub fn parse_color(text: &str) -> Result<u32, String> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16).map_err(|_| format!("invalid colour {text:?}"))
}

/// Parses `WxH` for an option, with the option's name in the error.
pub fn parse_size_option(option: &str, text: &str) -> Result<(i32, i32), String> {
    hyperwm_acceptance_wl::parse_size(text)
        .ok_or_else(|| format!("option --{option}: invalid size {text:?} (expected WxH)"))
}
