// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `cargo xtask dist` packs working trees into the reproducible source tarballs
//! the package templates build from: every file git does not ignore, stored
//! below `<name>-<version>/<tree directory name>/`, in sorted order with fixed
//! owners, modes and times, compressed without a file name or time in the
//! gzip header. The same trees always give the same bytes.

mod git;
mod pack;
mod sha256;
mod tar;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::process::ExitCode;

use pack::{MtimeSource, Options, pack};

/// A packing failure with a message for the person running the tool.
#[derive(Debug)]
struct Error(String);

impl Error {
    /// An error with `message`.
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Adds `context` (usually a path) to an I/O error.
fn io_error(context: impl std::fmt::Display) -> impl FnOnce(std::io::Error) -> Error {
    move |e| Error::new(format!("{context}: {e}"))
}

const USAGE: &str = "usage: cargo xtask dist --name NAME --version VERSION --tree DIR [--tree DIR ...] --output DIR";

const HELP: &str = "Packs git working trees into a reproducible source tarball
OUTPUT/NAME-VERSION.tar.gz for a package template.

Every file git does not ignore (tracked, or untracked and not ignored) is stored
below NAME-VERSION/<name of its tree directory>/. Entries are sorted, owned by
0:0, and have mode 0644 or 0755; their time is SOURCE_DATE_EPOCH, else the
newest commit time of the trees. The trees are only read.

options:
  --name NAME        package name
  --version VERSION  package version
  --tree DIR         a git working tree; may be given more than once
  --output DIR       directory for the tarball (created when missing)
  -h, --help         show this help and exit
  --version-info     show the tool's version and exit

The path and SHA-256 of the tarball are printed on standard output.";

/// Runs `cargo xtask dist` with the arguments after the task name.
pub fn run(args: Vec<String>) -> ExitCode {
    match run_inner(args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("xtask dist: {message}");
            ExitCode::from(1)
        }
    }
}

fn run_inner(args: Vec<String>) -> Result<ExitCode, String> {
    let mut name = None;
    let mut version = None;
    let mut trees = Vec::new();
    let mut output = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |what: &str| {
            args.next()
                .ok_or_else(|| format!("{arg} needs {what}\n{USAGE}"))
        };
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}\n\n{HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--version-info" => {
                println!("xtask dist {}", env!("CARGO_PKG_VERSION"));
                return Ok(ExitCode::SUCCESS);
            }
            "--name" => name = Some(value("a package name")?),
            "--version" => version = Some(value("a version")?),
            "--tree" => trees.push(PathBuf::from(value("a directory")?)),
            "--output" => output = Some(PathBuf::from(value("a directory")?)),
            other => return Err(format!("unrecognized argument: {other}\n{USAGE}")),
        }
    }
    let missing = |what: &str| format!("{what} is required\n{USAGE}");
    let source_date_epoch = match std::env::var("SOURCE_DATE_EPOCH") {
        Ok(text) => Some(
            text.trim()
                .parse::<u64>()
                .map_err(|_| format!("SOURCE_DATE_EPOCH is not a number of seconds: {text}"))?,
        ),
        Err(_) => None,
    };
    let options = Options {
        name: name.ok_or_else(|| missing("--name"))?,
        version: version.ok_or_else(|| missing("--version"))?,
        trees,
        output: output.ok_or_else(|| missing("--output"))?,
        source_date_epoch,
    };
    let packed = pack(&options).map_err(|e| e.to_string())?;
    if packed.mtime_source == MtimeSource::Fallback {
        eprintln!(
            "xtask dist: no commit in any tree and no SOURCE_DATE_EPOCH; \
             entries carry the fixed time {}",
            packed.mtime
        );
    }
    eprintln!(
        "xtask dist: {} files and links, entry time {}",
        packed.entries, packed.mtime
    );
    println!("path: {}", packed.path.display());
    println!("sha256: {}", packed.sha256);
    Ok(ExitCode::SUCCESS)
}
