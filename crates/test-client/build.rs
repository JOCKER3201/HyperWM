// HyperWM build script: copies the client side that
// hyperwm-protocols' build script generated (its OUT_DIR, announced through
// the `links` metadata as DEP_HYPERWM_PROTOCOLS_OUT_DIR) into this crate's
// OUT_DIR, so that src/lib.rs includes it with this crate's own `OUT_DIR`.

use std::path::PathBuf;

fn main() {
    let source = PathBuf::from(
        std::env::var_os("DEP_HYPERWM_PROTOCOLS_OUT_DIR")
            .expect("hyperwm-protocols announces its OUT_DIR"),
    );
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let client = out_dir.join("client");
    std::fs::create_dir_all(&client).expect("create OUT_DIR/client");
    let modules = source.join("client_modules.rs");
    println!("cargo::rerun-if-changed={}", modules.display());
    copy_if_changed(&modules, &out_dir.join("client_modules.rs"));
    for entry in std::fs::read_dir(source.join("client")).expect("generated client dir") {
        let entry = entry.expect("dir entry");
        copy_if_changed(&entry.path(), &client.join(entry.file_name()));
    }
}

fn copy_if_changed(from: &std::path::Path, to: &std::path::Path) {
    let data = std::fs::read(from).unwrap_or_else(|e| panic!("read {}: {e}", from.display()));
    if std::fs::read(to).is_ok_and(|old| old == data) {
        return;
    }
    std::fs::write(to, data).unwrap_or_else(|e| panic!("write {}: {e}", to.display()));
}
