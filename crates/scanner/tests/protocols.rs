// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM output checks of the scanner on the vendored protocols.
//
// Generates code for every XML under `crates/protocols/protocols`, on both
// sides, and checks that every output is valid Rust (rustfmt), that the whole
// run type checks against the mock runtimes of `tests/mock` without warnings,
// and that the command line tool handles each file alone.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use hyperwm_scanner::{Generator, Side};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The vendored protocol XML of the `hyperwm-protocols` crate.
fn vendored_dir() -> PathBuf {
    manifest_dir().join("../protocols/protocols")
}

/// Every XML below `dir`, sorted by path.
fn xml_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files.extend(xml_files(&path));
        } else if path.extension().is_some_and(|e| e == "xml") {
            files.push(path);
        }
    }
    files
}

/// Every vendored protocol, in one generator.
fn full_run(side: Side) -> Generator {
    let mut generator = Generator::new().side(side);
    for file in xml_files(&vendored_dir()) {
        generator = generator.protocol(file);
    }
    generator
}

fn rustfmt_accepts(file: &Path) {
    let output = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .arg(file)
        .output()
        .expect("rustfmt must be installed to run this test");
    assert!(
        output.status.success(),
        "rustfmt rejected {}:\n{}",
        file.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn check_side(side: Side, label: &str) {
    let generator = full_run(side);
    let out_dir = tmp(&format!("all_protocols_{label}"));
    let paths = generator.write(&out_dir).unwrap();
    assert!(paths.len() >= 2);
    for path in &paths {
        rustfmt_accepts(path);
    }

    // Type check the whole run against the mock runtime.
    let mut lib = String::new();
    lib.push_str("#![allow(dead_code, unused_imports)]\n");
    lib.push_str("extern crate self as hyperwm_utils;\n");
    lib.push_str(&format!("extern crate self as hyperwm_wayland_{label};\n"));
    lib.push_str(&format!(
        "include!({:?});\n",
        manifest_dir().join(format!("tests/mock/{label}_runtime.rs"))
    ));
    for path in &paths {
        let module = path.file_stem().unwrap().to_string_lossy();
        lib.push_str(&format!("#[path = {:?}]\npub mod {module};\n", path));
    }
    let lib_path = out_dir.join("lib.rs");
    fs::write(&lib_path, lib).unwrap();

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args([
            "--edition",
            "2024",
            "--crate-type",
            "lib",
            "--crate-name",
            "all_protocols",
        ])
        .args(["--emit", "metadata", "-D", "warnings", "--out-dir"])
        .arg(&out_dir)
        .arg(&lib_path)
        .output()
        .expect("rustc must be runnable to run this test");
    assert!(
        output.status.success(),
        "generated {label} code does not compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn all_protocols_server_compile() {
    check_side(Side::Server, "server");
}

#[test]
fn all_protocols_client_compile() {
    check_side(Side::Client, "client");
}

#[test]
fn command_line_tool_handles_every_file_alone() {
    let files = xml_files(&vendored_dir());
    for (flag, label) in [(None, "server"), (Some("--client"), "client")] {
        let out_dir = tmp(&format!("cli_{label}"));
        for file in &files {
            let mut command = Command::new(env!("CARGO_BIN_EXE_hyperwm-scanner"));
            command.args(flag).arg(file).arg(&out_dir);
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{} failed: {}",
                file.display(),
                String::from_utf8_lossy(&output.stderr)
            );
            let stem = file
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .replace('-', "_");
            let generated = out_dir.join(format!("{stem}.rs"));
            assert!(
                generated.is_file(),
                "{} was not written",
                generated.display()
            );
            rustfmt_accepts(&generated);
        }
    }
}

#[test]
fn command_line_arguments() {
    let tool = env!("CARGO_BIN_EXE_hyperwm-scanner");
    let version = Command::new(tool).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&version.stdout).trim(), "0.0.1");
    assert!(!Command::new(tool).output().unwrap().status.success());
    assert!(
        !Command::new(tool)
            .args(["a", "b", "c"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let missing = Command::new(tool)
        .args(["does-not-exist.xml", "out"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
}

#[test]
fn unresolved_interfaces_are_an_error_without_a_fallback() {
    let source = r#"<protocol name="p"><interface name="a" version="1">
        <request name="r"><arg name="x" type="object" interface="missing"/></request>
        </interface></protocol>"#;
    let err = Generator::new()
        .protocol_source("p.xml", source)
        .generate()
        .unwrap_err();
    assert!(err.to_string().contains("missing"), "{err}");
    let ok = Generator::new()
        .fallback_path("crate::other")
        .protocol_source("p.xml", source)
        .generate()
        .unwrap();
    assert!(
        ok[0]
            .source
            .contains("Some(&crate::other::MISSING_INTERFACE)")
    );
}
