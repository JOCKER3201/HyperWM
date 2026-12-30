// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! What the packer asks git about a tree. Only read-only commands run, and
//! never a command that could write inside the tree.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

use super::Error;

/// The paths (relative to `tree`) of the files git does not ignore: tracked
/// files and untracked ones that no ignore rule hides. Entries are raw bytes
/// as git prints them; the list may name files that no longer exist.
///
/// `tree` must be the top of its own git work tree: a directory inside
/// another repository (git would answer for that repository) is refused.
pub fn list_files(tree: &Path) -> Result<Vec<Vec<u8>>, Error> {
    check_top_level(tree)?;
    let output = Command::new("git")
        .arg("-C")
        .arg(tree)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .output()
        .map_err(|e| Error::new(format!("cannot run git: {e}")))?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "git ls-files failed in {}: {}",
            tree.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output
        .stdout
        .split(|&b| b == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// Refuses `tree` unless it is the top of a git work tree of its own. Inside
/// another repository git finds the enclosing work tree and lists that
/// repository's files below `tree`, so a plain directory below a checkout
/// would pass as a tree without this check.
fn check_top_level(tree: &Path) -> Result<(), Error> {
    let output = Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| Error::new(format!("cannot run git: {e}")))?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "{} is not a git work tree: {}",
            tree.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let top = Path::new(OsStr::from_bytes(output.stdout.trim_ascii_end()));
    let same = match (std::fs::canonicalize(top), std::fs::canonicalize(tree)) {
        (Ok(top), Ok(tree)) => top == tree,
        _ => false,
    };
    if !same {
        return Err(Error::new(format!(
            "{} is not the top of a git work tree (it lies inside {})",
            tree.display(),
            top.display()
        )));
    }
    Ok(())
}

/// The commit time of the tree's current commit, or `None` when the tree has
/// no commit yet.
pub fn commit_time(tree: &Path) -> Option<u64> {
    let output = Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(["log", "-1", "--format=%ct"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// The path of a listed file below `tree`.
pub fn join(tree: &Path, relative: &[u8]) -> std::path::PathBuf {
    tree.join(OsStr::from_bytes(relative))
}
