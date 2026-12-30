// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Packs throwaway git repositories under the target directory and checks the
//! tarball.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::pack::{MtimeSource, Options, Packed, pack};
use super::sha256;

/// The target directory this test binary was built into
/// (`<target>/<profile>/deps/<binary>`), else the workspace's `target`.
fn target_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.ancestors().nth(3).map(Path::to_path_buf))
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
}

/// A throwaway directory below `<target>/dist-test`, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = target_dir().join("dist-test").join(format!(
            "{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        // Remove the shared parent when this was the last scratch directory.
        if let Some(parent) = self.0.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

/// Runs git with no user, system or hook configuration.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A repository with tracked, untracked, ignored, executable, linked and
/// deleted files and long names.
fn make_tree(root: &Path, name: &str) -> PathBuf {
    let tree = root.join(name);
    fs::create_dir_all(&tree).unwrap();
    git(&tree, &["init", "-q"]);
    write(&tree.join(".gitignore"), "ignored.txt\nbuild/\n");
    write(&tree.join("src/main.rs"), "fn main() {}\n");
    write(&tree.join("script.sh"), "#!/bin/sh\n");
    fs::set_permissions(tree.join("script.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    write(&tree.join("data/readme.txt"), "text\n");
    write(&tree.join("gone.txt"), "tracked, then deleted\n");
    let deep = format!("{0}/{0}/{0}", "d".repeat(50));
    write(
        &tree.join(&deep).join("nested_file_with_a_name.txt"),
        "deep\n",
    );
    let long_name = "n".repeat(200);
    write(&tree.join(&long_name), "long name\n");
    symlink("src/main.rs", tree.join("link-to-file")).unwrap();
    symlink("data", tree.join("link-to-dir")).unwrap();
    symlink("does/not/exist", tree.join("dangling")).unwrap();
    let long_target = format!("{}/target", "t".repeat(150));
    symlink(&long_target, tree.join("long-link")).unwrap();
    git(&tree, &["add", "-A"]);
    git(&tree, &["commit", "-q", "-m", "initial"]);
    // After the commit: files that must not be stored or must be.
    write(&tree.join("ignored.txt"), "ignored\n");
    write(&tree.join("build/out.o"), "object\n");
    write(&tree.join("untracked.txt"), "untracked, not ignored\n");
    fs::remove_file(tree.join("gone.txt")).unwrap();
    tree
}

fn options(trees: &[&Path], output: &Path, epoch: Option<u64>) -> Options {
    Options {
        name: "demo".into(),
        version: "0.0.1".into(),
        trees: trees.iter().map(|t| t.to_path_buf()).collect(),
        output: output.to_path_buf(),
        source_date_epoch: epoch,
    }
}

/// One archive member as the test's own reader sees it.
#[derive(Debug)]
struct Member {
    kind: u8,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: u64,
    size: usize,
    link: String,
    uname: String,
    gname: String,
    data: Vec<u8>,
}

fn octal(field: &[u8]) -> u64 {
    let text: String = field
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect();
    u64::from_str_radix(text.trim(), 8).unwrap_or(0)
}

fn cstr(field: &[u8]) -> String {
    String::from_utf8(field.iter().take_while(|&&b| b != 0).copied().collect()).unwrap()
}

/// Reads a .tar.gz with a small reader that understands ustar and pax.
fn read_archive(path: &Path) -> Vec<(String, Member)> {
    let mut compressed = Vec::new();
    fs::File::open(path)
        .unwrap()
        .read_to_end(&mut compressed)
        .unwrap();
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(&compressed[..])
        .read_to_end(&mut tar)
        .unwrap();
    assert_eq!(tar.len() % 10240, 0, "archive is a whole number of records");
    let mut members = Vec::new();
    let mut pending: BTreeMap<String, String> = BTreeMap::new();
    let mut offset = 0;
    while offset + 512 <= tar.len() {
        let block = &tar[offset..offset + 512];
        if block.iter().all(|&b| b == 0) {
            break;
        }
        let checksum = octal(&block[148..156]) as u32;
        let mut copy = block.to_vec();
        copy[148..156].fill(b' ');
        assert_eq!(checksum, copy.iter().map(|&b| u32::from(b)).sum::<u32>());
        assert_eq!(&block[257..263], b"ustar\0");
        let size = octal(&block[124..136]) as usize;
        let data = tar[offset + 512..offset + 512 + size].to_vec();
        offset += 512 + size.div_ceil(512) * 512;
        let kind = block[156];
        if kind == b'x' {
            let mut rest = &data[..];
            while !rest.is_empty() {
                let space = rest.iter().position(|&b| b == b' ').unwrap();
                let length: usize = std::str::from_utf8(&rest[..space])
                    .unwrap()
                    .parse()
                    .unwrap();
                let record = std::str::from_utf8(&rest[space + 1..length - 1]).unwrap();
                let (key, value) = record.split_once('=').unwrap();
                pending.insert(key.to_owned(), value.to_owned());
                rest = &rest[length..];
            }
            continue;
        }
        let prefix = cstr(&block[345..500]);
        let name = cstr(&block[..100]);
        let mut path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let mut link = cstr(&block[157..257]);
        if let Some(long) = pending.remove("path") {
            path = long;
        }
        if let Some(long) = pending.remove("linkpath") {
            link = long;
        }
        members.push((
            path,
            Member {
                kind,
                mode: octal(&block[100..108]) as u32,
                uid: octal(&block[108..116]) as u32,
                gid: octal(&block[116..124]) as u32,
                mtime: octal(&block[136..148]),
                size,
                link,
                uname: cstr(&block[265..297]),
                gname: cstr(&block[297..329]),
                data,
            },
        ));
    }
    members
}

fn find<'a>(members: &'a [(String, Member)], path: &str) -> &'a Member {
    members
        .iter()
        .find(|(name, _)| name == path)
        .map(|(_, member)| member)
        .unwrap_or_else(|| panic!("{path} is not in the archive"))
}

fn pack_ok(trees: &[&Path], output: &Path, epoch: Option<u64>) -> Packed {
    pack(&options(trees, output, epoch)).unwrap()
}

#[test]
fn two_packs_give_identical_bytes() {
    let scratch = Scratch::new("identical");
    let tree = make_tree(scratch.path(), "project");
    let first = pack_ok(&[&tree], &scratch.path().join("out1"), None);
    // Different file times and a different output directory change nothing.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    for file in ["src/main.rs", "script.sh", "untracked.txt"] {
        fs::File::options()
            .write(true)
            .open(tree.join(file))
            .unwrap()
            .set_modified(later)
            .unwrap();
    }
    let second = pack_ok(&[&tree], &scratch.path().join("out2"), None);
    assert_eq!(
        fs::read(&first.path).unwrap(),
        fs::read(&second.path).unwrap()
    );
    assert_eq!(first.sha256, second.sha256);
    assert_eq!(first.mtime_source, MtimeSource::Commit);
}

#[test]
fn reported_sha256_matches_the_file() {
    let scratch = Scratch::new("digest");
    let tree = make_tree(scratch.path(), "project");
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), Some(1_700_000_000));
    assert_eq!(
        packed.sha256,
        sha256::hex_of(&fs::read(&packed.path).unwrap())
    );
    assert_eq!(packed.path.file_name().unwrap(), "demo-0.0.1.tar.gz");
    let listed = Command::new("sha256sum").arg(&packed.path).output();
    if let Ok(listed) = listed {
        assert!(String::from_utf8_lossy(&listed.stdout).starts_with(&packed.sha256));
    }
}

#[test]
fn ignored_files_are_left_out_and_untracked_ones_kept() {
    let scratch = Scratch::new("ignored");
    let tree = make_tree(scratch.path(), "project");
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), Some(1));
    let members = read_archive(&packed.path);
    let names: Vec<&str> = members.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"demo-0.0.1/project/untracked.txt"));
    assert!(names.contains(&"demo-0.0.1/project/.gitignore"));
    assert!(!names.iter().any(|n| n.ends_with("ignored.txt")));
    assert!(!names.iter().any(|n| n.contains("/build")));
    assert!(!names.iter().any(|n| n.contains("/.git/")));
    assert!(
        !names.iter().any(|n| n.ends_with("gone.txt")),
        "deleted file"
    );
    // Every file's parent directory is stored before it, in sorted order.
    let dirs: Vec<&str> = members
        .iter()
        .filter(|(_, m)| m.kind == b'5')
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(dirs[0], "demo-0.0.1/");
    assert!(dirs.contains(&"demo-0.0.1/project/src/"));
    let paths: Vec<&str> = names.iter().map(|n| n.trim_end_matches('/')).collect();
    let mut sorted = paths.clone();
    sorted.sort_unstable();
    assert_eq!(paths, sorted, "entries are sorted by path");
}

#[test]
fn links_modes_owners_and_times_are_fixed() {
    let scratch = Scratch::new("metadata");
    let tree = make_tree(scratch.path(), "project");
    let epoch = 1_700_000_000;
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), Some(epoch));
    assert_eq!(packed.mtime_source, MtimeSource::Environment);
    let members = read_archive(&packed.path);
    for (name, member) in &members {
        assert_eq!((member.uid, member.gid), (0, 0), "{name}");
        assert_eq!(
            (member.uname.as_str(), member.gname.as_str()),
            ("", ""),
            "{name}"
        );
        assert_eq!(member.mtime, epoch, "{name}");
    }
    let base = "demo-0.0.1/project";
    let link = find(&members, &format!("{base}/link-to-file"));
    assert_eq!((link.kind, link.link.as_str()), (b'2', "src/main.rs"));
    let dir_link = find(&members, &format!("{base}/link-to-dir"));
    assert_eq!((dir_link.kind, dir_link.link.as_str()), (b'2', "data"));
    let dangling = find(&members, &format!("{base}/dangling"));
    assert_eq!(
        (dangling.kind, dangling.link.as_str()),
        (b'2', "does/not/exist")
    );
    let long_link = find(&members, &format!("{base}/long-link"));
    assert_eq!(long_link.link, format!("{}/target", "t".repeat(150)));
    assert_eq!(find(&members, &format!("{base}/script.sh")).mode, 0o755);
    assert_eq!(find(&members, &format!("{base}/src/main.rs")).mode, 0o644);
    let main = find(&members, &format!("{base}/src/main.rs"));
    assert_eq!(
        (main.kind, main.size, main.data.as_slice()),
        (b'0', 13, &b"fn main() {}\n"[..])
    );
    assert_eq!(find(&members, &format!("{base}/src/")).mode, 0o755);
}

#[test]
fn long_names_survive() {
    let scratch = Scratch::new("long");
    let tree = make_tree(scratch.path(), "project");
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), Some(1));
    let members = read_archive(&packed.path);
    let long = format!("demo-0.0.1/project/{}", "n".repeat(200));
    assert_eq!(find(&members, &long).data, b"long name\n");
    let deep = format!(
        "demo-0.0.1/project/{0}/{0}/{0}/nested_file_with_a_name.txt",
        "d".repeat(50)
    );
    assert_eq!(find(&members, &deep).data, b"deep\n");
    // The system's tar reads the same archive, when there is one.
    if Command::new("tar").arg("--version").output().is_ok() {
        let extract = scratch.path().join("extract");
        fs::create_dir_all(&extract).unwrap();
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(&packed.path)
            .arg("-C")
            .arg(&extract)
            .status()
            .unwrap();
        assert!(status.success());
        let root = extract.join("demo-0.0.1/project");
        assert_eq!(
            fs::read(root.join("n".repeat(200))).unwrap(),
            b"long name\n"
        );
        assert_eq!(
            fs::read_link(root.join("link-to-file")).unwrap(),
            Path::new("src/main.rs")
        );
        assert_eq!(
            fs::read_link(root.join("long-link")).unwrap(),
            Path::new(&format!("{}/target", "t".repeat(150)))
        );
        assert_eq!(
            fs::metadata(root.join("script.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert!(!root.join("ignored.txt").exists());
    }
}

#[test]
fn gzip_header_holds_no_name_or_time() {
    let scratch = Scratch::new("gzip");
    let tree = make_tree(scratch.path(), "project");
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), Some(5));
    let bytes = fs::read(&packed.path).unwrap();
    assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
    assert_eq!(bytes[3], 0, "no file name, comment or extra field");
    assert_eq!(&bytes[4..8], &[0, 0, 0, 0], "no time");
}

#[test]
fn two_trees_sit_side_by_side() {
    let scratch = Scratch::new("trees");
    let first = make_tree(scratch.path(), "alpha");
    let second = make_tree(scratch.path(), "beta");
    let packed = pack_ok(&[&first, &second], &scratch.path().join("out"), Some(1));
    let members = read_archive(&packed.path);
    assert_eq!(
        find(&members, "demo-0.0.1/alpha/src/main.rs").data,
        b"fn main() {}\n"
    );
    assert_eq!(
        find(&members, "demo-0.0.1/beta/src/main.rs").data,
        b"fn main() {}\n"
    );
    assert_eq!(find(&members, "demo-0.0.1/beta/").kind, b'5');
}

#[test]
fn commit_time_is_used_without_source_date_epoch() {
    let scratch = Scratch::new("commit");
    let tree = scratch.path().join("project");
    fs::create_dir_all(&tree).unwrap();
    git(&tree, &["init", "-q"]);
    write(&tree.join("a.txt"), "a\n");
    git(&tree, &["add", "-A"]);
    let status = Command::new("git")
        .arg("-C")
        .arg(&tree)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "x",
        ])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("GIT_AUTHOR_DATE", "2001-09-09T01:46:40Z")
        .env("GIT_COMMITTER_DATE", "2001-09-09T01:46:40Z")
        .status()
        .unwrap();
    assert!(status.success());
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), None);
    assert_eq!(
        (packed.mtime, packed.mtime_source),
        (1_000_000_000, MtimeSource::Commit)
    );
}

#[test]
fn a_tree_without_commits_uses_the_fixed_time() {
    let scratch = Scratch::new("nocommit");
    let tree = scratch.path().join("project");
    fs::create_dir_all(&tree).unwrap();
    git(&tree, &["init", "-q"]);
    write(&tree.join("a.txt"), "a\n");
    let packed = pack_ok(&[&tree], &scratch.path().join("out"), None);
    assert_eq!(packed.mtime_source, MtimeSource::Fallback);
    assert_eq!(packed.entries, 1);
}

#[test]
fn trees_are_never_written() {
    let scratch = Scratch::new("readonly");
    let tree = make_tree(scratch.path(), "project");
    let snapshot = |dir: &Path| {
        let mut state = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            for entry in fs::read_dir(&current).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                state.push((path.clone(), meta.len(), meta.modified().unwrap()));
                if meta.is_dir() {
                    stack.push(path);
                }
            }
        }
        state.sort();
        state
    };
    let before = snapshot(&tree);
    pack_ok(&[&tree], &scratch.path().join("out"), None);
    assert_eq!(before, snapshot(&tree));
    // An output directory inside the tree is refused.
    let error = pack(&options(&[&tree], &tree.join("sources"), None)).unwrap_err();
    assert!(error.to_string().contains("inside the tree"), "{error}");
    assert_eq!(before, snapshot(&tree));
}

#[test]
fn bad_input_is_refused() {
    let scratch = Scratch::new("bad");
    let tree = make_tree(scratch.path(), "project");
    let out = scratch.path().join("out");
    let mut bad_name = options(&[&tree], &out, Some(1));
    bad_name.name = "../x".into();
    assert!(pack(&bad_name).is_err());
    let mut no_trees = options(&[], &out, Some(1));
    no_trees.trees.clear();
    assert!(pack(&no_trees).is_err());
    let plain = scratch.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    assert!(
        pack(&options(&[&plain], &out, Some(1))).is_err(),
        "not a git tree"
    );
    assert!(
        pack(&options(&[&tree, &tree], &out, Some(1))).is_err(),
        "same name twice"
    );
}

#[test]
fn a_directory_inside_a_git_tree_is_refused() {
    let scratch = Scratch::new("inside");
    let tree = make_tree(scratch.path(), "project");
    let inner = tree.join("data");
    let error = pack(&options(&[&inner], &scratch.path().join("out"), Some(1))).unwrap_err();
    assert!(
        error.to_string().contains("not the top of a git work tree"),
        "{error}"
    );
}
