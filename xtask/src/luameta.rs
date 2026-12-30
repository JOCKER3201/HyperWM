// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `cargo xtask luameta [--check]`: the generated documentation of hyperwm.lua
// (hyperwm-config's luaconf::meta). It writes the LuaLS annotations
// crates/lua/meta/hyperwm-options.lua and the key reference between the
// markers of docs/CONFIG.md, or fails when a committed file differs from the
// generator's output.

//! `cargo xtask luameta [--check]`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use hyperwm_config::luaconf::meta;

/// The workspace root (the parent of the xtask crate).
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .to_path_buf()
}

/// The generated files as (path below `root`, expected content). docs/CONFIG.md
/// keeps its text outside the markers; a missing file or missing markers
/// are errors.
pub fn expected(root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let doc_path = root.join(meta::CONFIG_DOC);
    let doc = std::fs::read_to_string(&doc_path)
        .map_err(|e| format!("cannot read {}: {e}", doc_path.display()))?;
    let doc = meta::splice(&doc, &meta::config_reference())
        .map_err(|e| format!("{}: {e}", doc_path.display()))?;
    Ok(vec![
        (root.join(meta::META_FILE), meta::lua_annotations()),
        (doc_path, doc),
    ])
}

/// The paths among `files` whose committed content differs.
pub fn stale(files: &[(PathBuf, String)]) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|(path, content)| std::fs::read_to_string(path).ok().as_ref() != Some(content))
        .map(|(path, _)| path.clone())
        .collect()
}

pub fn run(args: Vec<String>) -> ExitCode {
    let mut check = false;
    for arg in &args {
        match arg.as_str() {
            "--check" => check = true,
            other => {
                eprintln!(
                    "luameta: unknown argument `{other}` (usage: cargo xtask luameta [--check])"
                );
                return ExitCode::from(2);
            }
        }
    }

    let files = match expected(&workspace_root()) {
        Ok(files) => files,
        Err(e) => {
            eprintln!("luameta: {e}");
            return ExitCode::FAILURE;
        }
    };

    if check {
        let stale = stale(&files);
        if stale.is_empty() {
            for (path, _) in &files {
                println!("luameta: {} is current", path.display());
            }
            return ExitCode::SUCCESS;
        }
        for path in stale {
            eprintln!(
                "luameta: {} differs from the generator's output; run `cargo xtask luameta`",
                path.display()
            );
        }
        return ExitCode::FAILURE;
    }

    for (path, content) in &files {
        if let Some(dir) = path.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            eprintln!("luameta: cannot create {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
        if let Err(e) = std::fs::write(path, content) {
            eprintln!("luameta: cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        println!("luameta: wrote {}", path.display());
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    // The committed annotations and key reference equal the generator's
    // output (`cargo xtask luameta` refreshes them).
    #[test]
    fn luameta_committed_files_are_current() {
        let files = expected(&workspace_root()).expect("the generated files");
        assert_eq!(stale(&files), Vec::<PathBuf>::new());
    }

    // The generator's output does not depend on the run (no hash-map order).
    #[test]
    fn luameta_output_is_deterministic() {
        assert_eq!(meta::lua_annotations(), meta::lua_annotations());
        assert_eq!(meta::config_reference(), meta::config_reference());
        let root = workspace_root();
        assert_eq!(expected(&root).unwrap(), expected(&root).unwrap());
    }

    // --check reports a file whose generated part is out of date (a changed
    // table row or annotation), and a missing file; a current one is not
    // reported, and splicing is idempotent.
    #[test]
    fn luameta_check_detects_stale_files() {
        let target = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.ancestors().nth(3).map(Path::to_path_buf))
            .expect("the test binary lies in a target directory");
        let root = target
            .join("luameta-stale")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(root.join("docs")).unwrap();
        let doc = format!(
            "# prose before\n\n{}\nold table\n{}\n\nprose after\n",
            meta::BEGIN_MARKER,
            meta::END_MARKER
        );
        std::fs::write(root.join(meta::CONFIG_DOC), &doc).unwrap();
        let files = expected(&root).unwrap();
        let (meta_path, doc_path) = (files[0].0.clone(), files[1].0.clone());
        // Nothing written yet: the annotations are missing, the table is old.
        assert_eq!(stale(&files), vec![meta_path.clone(), doc_path.clone()]);
        for (path, content) in &files {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        assert!(stale(&files).is_empty());
        // The prose around the markers survives and a second splice is a no-op.
        let written = std::fs::read_to_string(&doc_path).unwrap();
        assert!(written.starts_with("# prose before\n"));
        assert!(written.ends_with("\n\nprose after\n"));
        assert_eq!(expected(&root).unwrap(), files);
        // A stale row in the generated table.
        let row = "| `general.border_size` |";
        assert!(written.contains(row));
        std::fs::write(
            &doc_path,
            written.replacen(row, "| `general.border_width` |", 1),
        )
        .unwrap();
        assert_eq!(stale(&files), vec![doc_path.clone()]);
        // A stale annotation.
        std::fs::write(&doc_path, &written).unwrap();
        std::fs::write(&meta_path, format!("{}\n-- edited\n", files[0].1)).unwrap();
        assert_eq!(stale(&files), vec![meta_path]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn luameta_reports_missing_markers() {
        // Below the target directory this test binary was built into
        // (`<target>/<profile>/deps/<binary>`).
        let target = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.ancestors().nth(3).map(Path::to_path_buf))
            .expect("the test binary lies in a target directory");
        let root = target
            .join("luameta-test")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join(meta::CONFIG_DOC), "# no markers\n").unwrap();
        let e = expected(&root).unwrap_err();
        assert!(e.contains("marker"), "{e}");
        std::fs::remove_file(root.join(meta::CONFIG_DOC)).unwrap();
        assert!(expected(&root).unwrap_err().contains("cannot read"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
