// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The interfaces behind which every file
// and every program of the zram service sits, so that tests replace them
// (docs/PICTURE.md, section "Test plan per unit": a fake sysfs tree, recorded
// commands).

//! The system the zram service works on: files and programs.

use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// Files, as the service reads and writes them. Paths are absolute
/// (`/sys/block/zram0/disksize`); an implementation may root them somewhere
/// else.
pub trait Fs: Send + Sync {
    /// The whole file as text.
    fn read_to_string(&self, path: &str) -> io::Result<String>;

    /// Writes `data` to an existing file as a shell's `echo data > path`
    /// does: opened for writing without creating it, truncated, written
    /// once. This is how sysfs and procfs attributes are set.
    fn write(&self, path: &str, data: &str) -> io::Result<()>;

    /// Whether the path exists (following symbolic links).
    fn exists(&self, path: &str) -> bool;

    /// Whether the path is a block device (following symbolic links).
    fn is_block_device(&self, path: &str) -> io::Result<bool>;

    /// `(major, minor)` of a block device node.
    fn device_number(&self, path: &str) -> io::Result<(u32, u32)>;

    /// The absolute path with every symbolic link resolved.
    fn canonicalize(&self, path: &str) -> io::Result<String>;

    /// The names in a directory, sorted.
    fn read_dir(&self, path: &str) -> io::Result<Vec<String>>;

    /// Replaces a regular file with `contents` atomically (a temporary file
    /// beside it, then a rename), creating missing parent directories.
    fn write_atomic(&self, path: &str, contents: &str, mode: u32) -> io::Result<()>;

    /// Whether the path is a directory (following symbolic links).
    fn is_dir(&self, _path: &str) -> bool {
        false
    }

    /// Creates a directory (mode 0755, as a cgroup's) whose parent exists;
    /// an existing one is fine. On a cgroup hierarchy the kernel fills it
    /// with the control files. Added for the cgroup delegation
    /// (`delegate.rs`); a file system without it refuses.
    fn create_dir(&self, _path: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Removes an empty directory (on a cgroup hierarchy: a cgroup without
    /// processes and children).
    fn remove_dir(&self, _path: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// The owner (user id) of a file or directory, not following a final
    /// symbolic link.
    fn owner(&self, _path: &str) -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Gives a file or directory to `uid` (the group stays), not following
    /// a final symbolic link.
    fn chown(&self, _path: &str, _uid: u32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The result of a program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOutput {
    /// The exit code (-1 when a signal ended the program).
    pub code: i32,
    /// What it printed on standard output.
    pub stdout: String,
    /// What it printed on standard error.
    pub stderr: String,
}

impl CommandOutput {
    /// Whether it exited with 0.
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

/// Programs (`modprobe`, `mkswap`, `swapon`, `swapoff`). `Err` means the
/// program could not be started at all.
pub trait Commands: Send + Sync {
    /// Runs `program` (a bare name, found in the fixed search path) with
    /// `args` to the end.
    fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput>;
}

/// Both together.
#[derive(Clone)]
pub struct System {
    /// Files.
    pub fs: Arc<dyn Fs>,
    /// Programs.
    pub commands: Arc<dyn Commands>,
}

impl System {
    /// The running system.
    pub fn real() -> System {
        System {
            fs: Arc::new(RootedFs::new("/")),
            commands: Arc::new(RealCommands),
        }
    }

    /// Files below `root` (`/` is the running system) and the real
    /// programs. For the read-only subcommands only: a program run against
    /// a different root would still act on the running kernel.
    pub fn rooted_files(root: impl Into<PathBuf>) -> System {
        System {
            fs: Arc::new(RootedFs::new(root)),
            commands: Arc::new(RealCommands),
        }
    }

    /// Runs a program and turns a failure (not started, or a non-zero exit)
    /// into an error text that names the command and its message.
    pub fn run_checked(&self, program: &str, args: &[&str]) -> Result<CommandOutput, String> {
        let line = std::iter::once(program)
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ");
        match self.commands.run(program, args) {
            Ok(out) if out.success() => Ok(out),
            Ok(out) => {
                let message = out.stderr.trim();
                if message.is_empty() {
                    Err(format!("`{line}` exited with {}", out.code))
                } else {
                    Err(format!("`{line}` exited with {}: {message}", out.code))
                }
            }
            Err(e) => Err(format!("`{line}` could not be run: {e}")),
        }
    }
}

/// Files below a root directory.
#[derive(Clone, Debug)]
pub struct RootedFs {
    root: PathBuf,
}

impl RootedFs {
    /// Files below `root`.
    pub fn new(root: impl Into<PathBuf>) -> RootedFs {
        RootedFs { root: root.into() }
    }

    /// The directory the paths are rooted at.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn join(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }
}

impl Fs for RootedFs {
    fn read_to_string(&self, path: &str) -> io::Result<String> {
        std::fs::read_to_string(self.join(path))
    }

    fn write(&self, path: &str, data: &str) -> io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(self.join(path))?;
        // One write call: sysfs attributes take the whole value at once.
        file.write_all(data.as_bytes())
    }

    fn exists(&self, path: &str) -> bool {
        self.join(path).exists()
    }

    fn is_block_device(&self, path: &str) -> io::Result<bool> {
        let st = rustix::fs::stat(self.join(path))?;
        Ok(rustix::fs::FileType::from_raw_mode(st.st_mode) == rustix::fs::FileType::BlockDevice)
    }

    fn device_number(&self, path: &str) -> io::Result<(u32, u32)> {
        let st = rustix::fs::stat(self.join(path))?;
        Ok((rustix::fs::major(st.st_rdev), rustix::fs::minor(st.st_rdev)))
    }

    fn canonicalize(&self, path: &str) -> io::Result<String> {
        let real = std::fs::canonicalize(self.join(path))?;
        let root = std::fs::canonicalize(&self.root)?;
        let relative = real
            .strip_prefix(&root)
            .map_err(|_| io::Error::other("the path leaves the root"))?;
        Ok(format!("/{}", relative.to_string_lossy()))
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(self.join(path))? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    }

    fn write_atomic(&self, path: &str, contents: &str, mode: u32) -> io::Result<()> {
        let target = self.join(path);
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::other("the path has no directory"))?;
        std::fs::create_dir_all(parent)?;
        let name = target
            .file_name()
            .ok_or_else(|| io::Error::other("the path has no file name"))?
            .to_string_lossy()
            .into_owned();
        let temporary = parent.join(format!(".{name}.{}.tmp", std::process::id()));
        // create_new refuses an existing file or a planted symbolic link.
        let written = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&temporary)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&temporary, &target)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        } else if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        written
    }

    fn is_dir(&self, path: &str) -> bool {
        self.join(path).is_dir()
    }

    fn create_dir(&self, path: &str) -> io::Result<()> {
        match std::fs::create_dir(self.join(path)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && self.is_dir(path) => Ok(()),
            other => other,
        }
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        std::fs::remove_dir(self.join(path))
    }

    fn owner(&self, path: &str) -> io::Result<u32> {
        use std::os::unix::fs::MetadataExt;
        Ok(std::fs::symlink_metadata(self.join(path))?.uid())
    }

    fn chown(&self, path: &str, uid: u32) -> io::Result<()> {
        rustix::fs::chownat(
            rustix::fs::CWD,
            self.join(path),
            Some(rustix::fs::Uid::from_raw(uid)),
            None,
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .map_err(io::Error::from)
    }
}

/// The directories the programs are searched in. A fixed list, since the
/// service is started by an init system or by the bus daemon with whatever
/// environment those have.
pub const PROGRAM_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

/// The real programs.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealCommands;

impl Commands for RealCommands {
    fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        let output = Command::new(program)
            .args(args)
            .env_clear()
            .env("PATH", PROGRAM_PATH)
            // Messages the service quotes in its errors stay untranslated.
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()?;
        Ok(CommandOutput {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}
