//! The license gate behind `cargo xtask license-check`.
//!
//! Runs `cargo metadata --format-version 1`, evaluates the SPDX license
//! expression of every package against the allowlist and checks every package
//! name against the denylist of forbidden crates.
//!
//! Expression semantics: `A OR B` passes if either side passes, `A AND B`
//! needs both, `X WITH exception` passes when `X` does (an exception only
//! adds permissions, so `Apache-2.0 WITH LLVM-exception` is allowed), a
//! trailing `+` ("or later") is ignored, and the legacy `A/B` of old crate
//! manifests means `A OR B`. A package without a license expression, or with
//! one that does not parse, is an offender.

use std::path::Path;
use std::process::{Command, ExitCode};

use serde_json::Value;

/// SPDX identifiers that may be depended on.
const ALLOWED_LICENSES: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "0BSD",
    "CC0-1.0",
    "MIT-0",
    "BSL-1.0",
    // The Unicode license family (Unicode data files and tables).
    "Unicode",
    "Unicode-3.0",
    "Unicode-DFS-2016",
];

/// Crates that must never appear in the dependency graph.
const FORBIDDEN_CRATES: &[&str] = &[
    "smithay",
    "wayland-server",
    "wayland-client",
    "wayland-backend",
    "wayland-scanner",
    "wayland-sys",
    "wayland-protocols",
    "drm",
    "drm-ffi",
    "drm-sys",
    "gbm",
    "input",
    "input-sys",
    "calloop",
    "udev",
    "smithay-client-toolkit",
];

/// Name prefixes of further crates of the same organizations (Smithay and
/// wayland-rs), which the rule "no crate from its organization" covers.
const FORBIDDEN_CRATE_PREFIXES: &[&str] = &[
    "smithay-",
    "wayland-protocols-",
    "wayland-cursor",
    "wayland-egl",
    "gbm-",
    "calloop-",
];

/// One package that fails the gate.
#[derive(Debug, PartialEq, Eq)]
pub struct Offender {
    pub package: String,
    pub version: String,
    pub reason: String,
}

/// Whether a single SPDX license identifier is on the allowlist.
fn license_allowed(id: &str) -> bool {
    ALLOWED_LICENSES
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(id))
}

/// Why a crate name is forbidden, if it is. Crates.io treats `-` and `_` as
/// the same and ignores case, so the comparison does too (`Wayland_Server`
/// is `wayland-server`).
pub fn forbidden_crate(name: &str) -> Option<String> {
    let normalized = name.to_ascii_lowercase().replace('_', "-");
    if FORBIDDEN_CRATES.contains(&normalized.as_str()) {
        return Some(format!("crate `{name}` is on the forbidden list"));
    }
    FORBIDDEN_CRATE_PREFIXES
        .iter()
        .find(|prefix| normalized.starts_with(**prefix))
        .map(|prefix| format!("crate `{name}` belongs to a forbidden family (`{prefix}*`)"))
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    And,
    Or,
    With,
    Id(String),
}

fn tokenize(expression: &str) -> Vec<Token> {
    // The legacy separator `/` means OR.
    let spaced = expression
        .replace('/', " OR ")
        .replace('(', " ( ")
        .replace(')', " ) ");
    spaced
        .split_whitespace()
        .map(|word| match word {
            "(" => Token::Open,
            ")" => Token::Close,
            w if w.eq_ignore_ascii_case("AND") => Token::And,
            w if w.eq_ignore_ascii_case("OR") => Token::Or,
            w if w.eq_ignore_ascii_case("WITH") => Token::With,
            w => Token::Id(w.to_string()),
        })
        .collect()
}

/// The outcome of evaluating a (sub)expression: whether it passes and which
/// identifiers were not allowed (for the message).
struct Eval {
    ok: bool,
    rejected: Vec<String>,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&Token> {
        self.pos += 1;
        self.tokens.get(self.pos - 1)
    }

    /// expr := and_expr (OR and_expr)*
    fn expr(&mut self) -> Result<Eval, String> {
        let mut result = self.and_expr()?;
        while self.peek() == Some(&Token::Or) {
            self.pos += 1;
            let rhs = self.and_expr()?;
            result = if result.ok || rhs.ok {
                Eval {
                    ok: true,
                    rejected: Vec::new(),
                }
            } else {
                Eval {
                    ok: false,
                    rejected: [result.rejected, rhs.rejected].concat(),
                }
            };
        }
        Ok(result)
    }

    /// and_expr := term (AND term)*
    fn and_expr(&mut self) -> Result<Eval, String> {
        let mut result = self.term()?;
        while self.peek() == Some(&Token::And) {
            self.pos += 1;
            let rhs = self.term()?;
            result = Eval {
                ok: result.ok && rhs.ok,
                rejected: [result.rejected, rhs.rejected].concat(),
            };
        }
        Ok(result)
    }

    /// term := '(' expr ')' | id ['+'] [WITH exception]
    fn term(&mut self) -> Result<Eval, String> {
        match self.next() {
            Some(Token::Open) => {
                let inner = self.expr()?;
                match self.next() {
                    Some(Token::Close) => Ok(inner),
                    _ => Err("missing `)`".to_string()),
                }
            }
            Some(Token::Id(id)) => {
                let id = id.clone();
                let base = id.strip_suffix('+').unwrap_or(&id);
                if base.is_empty() {
                    return Err("empty license identifier".to_string());
                }
                let ok = license_allowed(base);
                if self.peek() == Some(&Token::With) {
                    self.pos += 1;
                    match self.next() {
                        Some(Token::Id(_)) => {}
                        _ => {
                            return Err(format!(
                                "`WITH` after `{id}` needs an exception identifier"
                            ));
                        }
                    }
                }
                Ok(Eval {
                    ok,
                    rejected: if ok {
                        Vec::new()
                    } else {
                        vec![base.to_string()]
                    },
                })
            }
            Some(other) => Err(format!("unexpected {other:?}")),
            None => Err("unexpected end of expression".to_string()),
        }
    }
}

/// Evaluates an SPDX license expression against the allowlist. `Ok(Ok(()))`
/// passes, `Ok(Err(ids))` fails with the identifiers that were not allowed,
/// `Err(message)` is an expression that does not parse.
pub fn check_expression(expression: &str) -> Result<Result<(), Vec<String>>, String> {
    let mut parser = Parser {
        tokens: tokenize(expression),
        pos: 0,
    };
    let eval = parser.expr()?;
    if parser.pos != parser.tokens.len() {
        return Err(format!(
            "unexpected {:?} in `{expression}`",
            parser.tokens[parser.pos]
        ));
    }
    Ok(if eval.ok { Ok(()) } else { Err(eval.rejected) })
}

/// Checks every package of a `cargo metadata` document.
pub fn check_metadata(metadata: &Value) -> Result<Vec<Offender>, String> {
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or("`cargo metadata` output has no `packages` array")?;
    let mut offenders = Vec::new();
    for package in packages {
        let name = package
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("<unnamed>")
            .to_string();
        let version = package
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string();
        let mut offend = |reason: String| {
            offenders.push(Offender {
                package: name.clone(),
                version: version.clone(),
                reason,
            });
        };

        if let Some(reason) = forbidden_crate(&name) {
            offend(reason);
        }
        match package.get("license").and_then(Value::as_str) {
            None => {
                let hint = if package.get("license_file").is_some_and(|f| !f.is_null()) {
                    "has only a license file, no SPDX license expression"
                } else {
                    "declares no license"
                };
                offend(hint.to_string());
            }
            Some(expression) => match check_expression(expression) {
                Ok(Ok(())) => {}
                Ok(Err(rejected)) => offend(format!(
                    "license `{expression}` is not allowed (rejected: {})",
                    rejected.join(", ")
                )),
                Err(message) => offend(format!("license `{expression}` does not parse: {message}")),
            },
        }
    }
    Ok(offenders)
}

/// Runs `cargo metadata --format-version 1` in `dir` (the current directory
/// when `None`) and parses its output.
pub fn run_metadata(dir: Option<&Path>) -> Result<Value, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.args(["metadata", "--format-version", "1"]);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let output = command
        .output()
        .map_err(|e| format!("cannot run `cargo metadata`: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`cargo metadata` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("cannot parse `cargo metadata` output: {e}"))
}

/// Runs the gate on the workspace in `dir`; the offenders, or an error when
/// the metadata cannot be obtained.
pub fn check_workspace(dir: Option<&Path>) -> Result<Vec<Offender>, String> {
    check_metadata(&run_metadata(dir)?)
}

/// `cargo xtask license-check`: prints the offenders and exits non-zero if
/// there are any.
pub fn run() -> ExitCode {
    match check_workspace(None) {
        Ok(offenders) if offenders.is_empty() => {
            println!("license-check: all dependencies pass");
            ExitCode::SUCCESS
        }
        Ok(offenders) => {
            eprintln!("license-check: {} offending package(s):", offenders.len());
            for o in &offenders {
                eprintln!("  {} {}: {}", o.package, o.version, o.reason);
            }
            ExitCode::FAILURE
        }
        Err(message) => {
            eprintln!("license-check: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn passes(expression: &str) -> bool {
        matches!(check_expression(expression), Ok(Ok(())))
    }

    #[test]
    fn single_allowed_licenses_pass() {
        for id in [
            "MIT",
            "Apache-2.0",
            "BSD-2-Clause",
            "BSD-3-Clause",
            "ISC",
            "Zlib",
            "0BSD",
            "CC0-1.0",
            "MIT-0",
            "BSL-1.0",
            "Unicode-3.0",
            "Unicode-DFS-2016",
        ] {
            assert!(passes(id), "{id}");
        }
    }

    #[test]
    fn disallowed_licenses_fail_and_are_named() {
        for id in [
            "GPL-3.0-only",
            "LGPL-2.1",
            "MPL-2.0",
            "AGPL-3.0",
            "Unlicense",
            "Proprietary",
        ] {
            assert_eq!(check_expression(id), Ok(Err(vec![id.to_string()])), "{id}");
        }
    }

    #[test]
    fn or_passes_when_any_branch_is_allowed() {
        assert!(passes("MIT OR Apache-2.0"));
        assert!(passes("Unlicense OR MIT"));
        assert!(passes("GPL-3.0-only OR MIT"));
        assert!(passes(
            "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
        ));
        assert!(!passes("GPL-2.0-only OR LGPL-3.0-only"));
    }

    #[test]
    fn and_needs_all_branches() {
        assert!(passes("MIT AND BSD-3-Clause"));
        assert!(!passes("MIT AND GPL-3.0-only"));
        assert!(!passes("GPL-3.0-only AND MIT"));
        assert!(passes("(MIT OR Apache-2.0) AND Unicode-3.0"));
        assert!(!passes("(MIT OR Apache-2.0) AND GPL-3.0-only"));
        assert!(
            passes("MIT OR GPL-3.0-only AND LGPL-2.1"),
            "AND binds tighter than OR"
        );
        assert!(!passes("(MIT OR GPL-3.0-only) AND LGPL-2.1"));
    }

    #[test]
    fn with_exceptions_follow_their_base_license() {
        assert!(passes("Apache-2.0 WITH LLVM-exception"));
        assert!(!passes("GPL-2.0-only WITH Classpath-exception-2.0"));
        assert!(passes("(Apache-2.0 WITH LLVM-exception) AND MIT"));
    }

    #[test]
    fn legacy_slash_and_plus_and_case() {
        assert!(passes("MIT/Apache-2.0"));
        assert!(!passes("GPL-3.0-only/LGPL-3.0-only"));
        assert!(passes("Apache-2.0+"));
        assert!(!passes("GPL-2.0+"));
        assert!(passes("mit or apache-2.0"));
    }

    #[test]
    fn malformed_expressions_do_not_parse() {
        for bad in [
            "",
            "MIT OR",
            "OR MIT",
            "(MIT",
            "MIT)",
            "MIT AND AND ISC",
            "MIT WITH",
            "MIT ISC",
        ] {
            assert!(check_expression(bad).is_err(), "`{bad}` should not parse");
        }
    }

    #[test]
    fn forbidden_crates_are_detected() {
        for name in [
            "smithay",
            "wayland-server",
            "wayland-client",
            "wayland-backend",
            "wayland-scanner",
            "wayland-sys",
            "wayland-protocols",
            "drm",
            "drm-ffi",
            "drm-sys",
            "gbm",
            "input",
            "input-sys",
            "calloop",
            "udev",
            "smithay-client-toolkit",
            "smithay-drm-extras",
            "wayland-protocols-wlr",
            "wayland-cursor",
            "wayland-egl",
            "gbm-sys",
            "calloop-wayland-source",
        ] {
            assert!(forbidden_crate(name).is_some(), "{name}");
        }
        for name in [
            "wayland_server",
            "Wayland-Client",
            "smithay_client_toolkit",
            "wayland_protocols_wlr",
            "calloop_wayland_source",
        ] {
            assert!(forbidden_crate(name).is_some(), "{name}");
        }
        for name in [
            "hyperwm-drm",
            "hyperwm-wayland-server",
            "hyperwm-scanner",
            "rustix",
            "libc",
            "drm-fourcc-like",
            "inputs",
        ] {
            assert!(forbidden_crate(name).is_none(), "{name}");
        }
    }

    fn package(name: &str, license: Value) -> Value {
        json!({ "name": name, "version": "1.2.3", "license": license, "license_file": null })
    }

    #[test]
    fn metadata_collects_every_offender() {
        let metadata = json!({ "packages": [
            package("fine", json!("MIT OR Apache-2.0")),
            package("copyleft", json!("GPL-3.0-only")),
            package("unlicensed", Value::Null),
            package("garbled", json!("MIT OR")),
            package("smithay", json!("MIT")),
            json!({ "name": "file-only", "version": "0.1.0", "license": null, "license_file": "LICENSE" }),
        ]});
        let offenders = check_metadata(&metadata).unwrap();
        let by_name = |n: &str| offenders.iter().filter(|o| o.package == n).count();
        assert_eq!(by_name("fine"), 0);
        assert_eq!(by_name("copyleft"), 1);
        assert_eq!(by_name("unlicensed"), 1);
        assert_eq!(by_name("garbled"), 1);
        assert_eq!(by_name("smithay"), 1);
        assert_eq!(by_name("file-only"), 1);
        assert_eq!(offenders.len(), 5);
        assert!(
            offenders
                .iter()
                .find(|o| o.package == "copyleft")
                .unwrap()
                .reason
                .contains("GPL-3.0-only")
        );
        assert!(
            offenders
                .iter()
                .find(|o| o.package == "file-only")
                .unwrap()
                .reason
                .contains("license file")
        );
    }

    /// Synthetic metadata with one package of each kind the gate must judge.
    #[test]
    fn synthetic_metadata_gpl_or_and_denylist() {
        let metadata = json!({ "packages": [
            package("gpl-only", json!("GPL-3.0-only")),
            package("gpl-or-later", json!("GPL-2.0+")),
            package("mit-or-gpl", json!("MIT OR GPL-3.0-only")),
            package("mit-and-gpl", json!("MIT AND GPL-3.0-only")),
            package("mit-slash-gpl", json!("MIT/GPL-3.0-only")),
            package("gpl-with-exception-and-mit", json!("(GPL-2.0-only WITH Classpath-exception-2.0) AND MIT")),
            package("calloop", json!("MIT")),
            package("Wayland_Backend", json!("MIT")),
            package("clean", json!("MIT")),
        ]});
        let offenders = check_metadata(&metadata).unwrap();
        let mut names: Vec<&str> = offenders.iter().map(|o| o.package.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "Wayland_Backend",
                "calloop",
                "gpl-only",
                "gpl-or-later",
                "gpl-with-exception-and-mit",
                "mit-and-gpl"
            ],
        );
        let reason = |n: &str| {
            offenders
                .iter()
                .find(|o| o.package == n)
                .unwrap()
                .reason
                .clone()
        };
        assert!(
            reason("gpl-only").contains("GPL-3.0-only"),
            "{}",
            reason("gpl-only")
        );
        assert!(
            reason("mit-and-gpl").contains("rejected: GPL-3.0-only"),
            "{}",
            reason("mit-and-gpl")
        );
        assert!(
            reason("calloop").contains("forbidden"),
            "{}",
            reason("calloop")
        );
    }

    #[test]
    fn a_forbidden_crate_with_a_bad_license_is_reported_for_both() {
        let metadata = json!({ "packages": [package("wayland-client", json!("MPL-2.0"))] });
        assert_eq!(check_metadata(&metadata).unwrap().len(), 2);
    }

    #[test]
    fn metadata_without_packages_is_an_error() {
        assert!(check_metadata(&json!({})).is_err());
    }

    /// The gate on this workspace: `cargo test --workspace` fails when a
    /// dependency has a forbidden license or is a forbidden crate.
    #[test]
    fn workspace_dependencies_pass_the_license_check() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let offenders = check_workspace(Some(&workspace)).expect("cargo metadata");
        assert!(
            offenders.is_empty(),
            "forbidden dependencies: {offenders:#?}"
        );
    }
}
