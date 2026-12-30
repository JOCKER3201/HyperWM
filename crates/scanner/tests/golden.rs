// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM output checks of the scanner.
//
// Golden tests: the generated text for `wayland.xml` and `xdg-shell.xml`, on
// both sides, equals the committed files under `tests/golden/`. Every change
// of the generated code shows up in review. Regenerate the files with
// `UPDATE_GOLDEN=1 cargo test -p hyperwm-scanner --test golden`.

use std::fs;
use std::path::{Path, PathBuf};

use hyperwm_scanner::{Generator, Side};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn protocols_dir() -> PathBuf {
    manifest_dir().join("tests/protocols")
}

fn generator(side: Side) -> Generator {
    Generator::new()
        .side(side)
        .extern_search_dir(protocols_dir())
}

fn check(golden: &str, actual: &str) {
    let path = manifest_dir().join("tests/golden").join(golden);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; run with UPDATE_GOLDEN=1", path.display()));
    assert!(
        expected == actual,
        "{golden} differs from the generated code; review the change and run with UPDATE_GOLDEN=1"
    );
}

fn module(generator: Generator, name: &str) -> String {
    let generated = generator.generate().unwrap();
    generated
        .into_iter()
        .find(|g| g.module == name)
        .unwrap()
        .source
}

fn wayland(side: Side) -> Generator {
    generator(side).protocol(protocols_dir().join("wayland.xml"))
}

fn xdg_shell(side: Side) -> Generator {
    generator(side)
        .extern_protocol("wayland", "crate::wayland")
        .protocol(protocols_dir().join("xdg-shell.xml"))
}

#[test]
fn golden_wayland_server() {
    check(
        "wayland.server.rs",
        &module(wayland(Side::Server), "wayland"),
    );
}

#[test]
fn golden_wayland_client() {
    check(
        "wayland.client.rs",
        &module(wayland(Side::Client), "wayland"),
    );
}

#[test]
fn golden_xdg_shell_server() {
    check(
        "xdg_shell.server.rs",
        &module(xdg_shell(Side::Server), "xdg_shell"),
    );
}

#[test]
fn golden_xdg_shell_client() {
    check(
        "xdg_shell.client.rs",
        &module(xdg_shell(Side::Client), "xdg_shell"),
    );
}

#[test]
fn write_is_idempotent() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("scanner_write_idempotent");
    let _ = fs::remove_dir_all(&dir);
    let paths = wayland(Side::Server).write(&dir).unwrap();
    assert_eq!(paths, vec![dir.join("wayland.rs")]);
    let first = fs::metadata(&paths[0]).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    wayland(Side::Server).write(&dir).unwrap();
    let second = fs::metadata(&paths[0]).unwrap().modified().unwrap();
    assert_eq!(first, second, "an unchanged file must not be rewritten");
}
