// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `Process` holds its state directly.
// Everything the child needs (argv, the environment with `add_env` applied) is
// built before `fork`, so the child only calls async-signal-safe functions. The
// child installs the prepared environment by assigning `environ`, then calls
// `execvp` (which searches the new `PATH`).
// Arguments are cut at an interior NUL byte.
// The pipes are created with `O_CLOEXEC` (`pipe2`) so concurrent forks of other
// threads cannot inherit them; `dup2` clears the flag on 1 and 2.
// The runtime starts Rust programs with SIGPIPE ignored, which exec would
// inherit; the child restores the default disposition, so the started program
// gets the usual signal state.
// The output is accumulated as bytes; `std_out`/`std_err` decode lossily and
// `std_out_bytes`/`std_err_bytes` give the raw bytes.
// File descriptors are `OwnedFd`s, so the early `return false` paths of
// `run_sync` close them.

use std::borrow::Cow;
use std::ffi::{CString, c_char, c_int};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

unsafe extern "C" {
    static mut environ: *const *const c_char;
}

pub struct Process {
    binary: String,
    out: Vec<u8>,
    err: Vec<u8>,
    args: Vec<String>,
    env: Vec<(String, String)>,
    grandchild_pid: i32,
    stdout_fd: RawFd,
    stderr_fd: RawFd,
    exit_code: i32,
    stdin_fd: RawFd,
}

/// `strdup(s.c_str())`: the string up to its first NUL.
fn to_cstring(s: &str) -> CString {
    let end = s.bytes().position(|b| b == 0).unwrap_or(s.len());
    CString::new(&s.as_bytes()[..end]).expect("cut at the first NUL")
}

fn make_pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as c_int; 2];
    // SAFETY: `fds` is a valid array of two ints.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    // SAFETY: pipe2 returned two fresh descriptors nobody else owns.
    Some(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// What the child needs to `execvp`, built before the fork.
struct ExecImage {
    binary: CString,
    argv: Vec<CString>,
    envp: Vec<CString>,
}

impl ExecImage {
    fn argv_ptrs(&self) -> Vec<*const c_char> {
        let mut ptrs: Vec<*const c_char> = self.argv.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        ptrs
    }

    fn envp_ptrs(&self) -> Vec<*const c_char> {
        let mut ptrs: Vec<*const c_char> = self.envp.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        ptrs
    }
}

fn read_into(fd: RawFd, buf: &mut [u8; 1024], out: &mut Vec<u8>) {
    loop {
        // SAFETY: `buf` is valid for 1023 bytes.
        let ret = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), 1023) };
        if ret <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..ret as usize]);
    }
    buf.fill(0);
}

impl Process {
    /// Creates a process object, doesn't run yet
    pub fn new(
        binary: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            binary: binary.into(),
            out: Vec::new(),
            err: Vec::new(),
            args: args.into_iter().map(Into::into).collect(),
            env: Vec::new(),
            grandchild_pid: 0,
            stdout_fd: -1,
            stderr_fd: -1,
            exit_code: 0,
            stdin_fd: -1,
        }
    }

    pub fn add_env(&mut self, name: &str, value: &str) {
        self.env.push((name.to_string(), value.to_string()));
    }

    // only for async, sync doesn't make sense
    pub fn set_stdin_fd(&mut self, fd: RawFd) {
        self.stdin_fd = fd;
    }

    // only for async, sync doesn't make sense
    pub fn set_stdout_fd(&mut self, fd: RawFd) {
        self.stdout_fd = fd;
    }

    // only for async, sync doesn't make sense
    pub fn set_stderr_fd(&mut self, fd: RawFd) {
        self.stderr_fd = fd;
    }

    fn exec_image(&self) -> ExecImage {
        // build argv
        let mut argv = vec![to_cstring(&self.binary)];
        for arg in &self.args {
            argv.push(to_cstring(arg));
        }

        // pass env: the current environment, overridden by `add_env` in order
        let mut vars: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        {
            use std::os::unix::ffi::OsStrExt;
            for (k, v) in std::env::vars_os() {
                vars.push((k.as_bytes().to_vec(), v.as_bytes().to_vec()));
            }
        }
        for (n, v) in &self.env {
            let name = to_cstring(n).into_bytes();
            let value = to_cstring(v).into_bytes();
            if let Some(existing) = vars.iter_mut().find(|(k, _)| *k == name) {
                existing.1 = value;
            } else {
                vars.push((name, value));
            }
        }
        let envp = vars
            .into_iter()
            .filter_map(|(k, v)| {
                let mut entry = k;
                entry.push(b'=');
                entry.extend_from_slice(&v);
                CString::new(entry).ok()
            })
            .collect();

        ExecImage {
            binary: to_cstring(&self.binary),
            argv,
            envp,
        }
    }

    /// Run the process, synchronously, get the stdout and stderr. False on fail
    pub fn run_sync(&mut self) -> bool {
        let Some((out_read, out_write)) = make_pipe() else {
            return false;
        };
        let Some((err_read, err_write)) = make_pipe() else {
            return false;
        };

        let image = self.exec_image();
        let argv = image.argv_ptrs();
        let envp = image.envp_ptrs();

        // SAFETY: fork; the child below only calls async-signal-safe functions.
        let pid = unsafe { libc::fork() };
        if pid == -1 {
            return false;
        }

        if pid == 0 {
            // child
            // SAFETY: only async-signal-safe libc calls on prepared data, then
            // exec or _exit; the closed descriptors belong to this process.
            unsafe {
                use std::os::fd::AsRawFd;
                libc::close(out_read.as_raw_fd());
                libc::close(err_read.as_raw_fd());

                libc::dup2(out_write.as_raw_fd(), 1 /* stdout */);
                libc::dup2(err_write.as_raw_fd(), 2 /* stderr */);

                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                environ = envp.as_ptr();

                libc::execvp(image.binary.as_ptr(), argv.as_ptr());
                libc::_exit(1);
            }
        }

        // parent
        use std::os::fd::AsRawFd;
        drop(out_write);
        drop(err_write);

        self.out.clear();
        self.err.clear();

        self.grandchild_pid = pid;

        let mut buf = [0u8; 1024];

        // wait for read
        let out_fd = out_read.as_raw_fd();
        let err_fd = err_read.as_raw_fd();

        // SAFETY: fcntl on descriptors we own.
        unsafe {
            let fd_flags = libc::fcntl(out_fd, libc::F_GETFL, 0);
            if libc::fcntl(out_fd, libc::F_SETFL, fd_flags | libc::O_NONBLOCK) < 0 {
                return false;
            }
            let fd_flags = libc::fcntl(err_fd, libc::F_GETFL, 0);
            if libc::fcntl(err_fd, libc::F_SETFL, fd_flags | libc::O_NONBLOCK) < 0 {
                return false;
            }
        }

        let mut pollfds = [
            libc::pollfd {
                fd: out_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: err_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        loop {
            // SAFETY: `pollfds` is a valid array of two pollfds.
            let ret = unsafe { libc::poll(pollfds.as_mut_ptr(), 2, 5000) };

            if ret < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }

                return false;
            }

            let mut hupd = false;

            for pfd in &pollfds {
                if (pfd.revents & libc::POLLHUP) != 0 {
                    hupd = true;
                    break;
                }
            }

            if hupd {
                break;
            }

            if (pollfds[0].revents & libc::POLLIN) != 0 {
                read_into(out_fd, &mut buf, &mut self.out);
            }

            if (pollfds[1].revents & libc::POLLIN) != 0 {
                read_into(err_fd, &mut buf, &mut self.err);
            }
        }

        // Final reads. Nonblock, so its ok.
        read_into(out_fd, &mut buf, &mut self.out);
        read_into(err_fd, &mut buf, &mut self.err);

        drop(out_read);
        drop(err_read);

        // reap child
        let mut status: c_int = 0;
        // SAFETY: waitpid on our own child with a valid status pointer.
        unsafe { libc::waitpid(pid, &mut status, 0) };

        if libc::WIFEXITED(status) {
            self.exit_code = libc::WEXITSTATUS(status);
        }

        true
    }

    /// Run the process, asynchronously. This will detach the process from this object (and process) and let it live a happy life. False on fail.
    pub fn run_async(&mut self) -> bool {
        use std::os::fd::AsRawFd;

        let Some((sock_read, sock_write)) = make_pipe() else {
            return false;
        };

        let image = self.exec_image();
        let argv = image.argv_ptrs();
        let envp = image.envp_ptrs();

        // SAFETY: fork; the children below only call async-signal-safe functions.
        let child = unsafe { libc::fork() };
        if child < 0 {
            return false;
        }

        if child == 0 {
            // run in child
            // SAFETY: only async-signal-safe libc calls on prepared data, then
            // exec or _exit.
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());

                let grandchild = libc::fork();
                if grandchild == 0 {
                    // run in grandchild
                    libc::close(sock_read.as_raw_fd());
                    libc::close(sock_write.as_raw_fd());

                    libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                    environ = envp.as_ptr();

                    if self.stdin_fd != -1 {
                        libc::dup2(self.stdin_fd, libc::STDIN_FILENO);
                        libc::close(self.stdin_fd);
                    }
                    if self.stdout_fd != -1 {
                        libc::dup2(self.stdout_fd, libc::STDOUT_FILENO);
                        libc::close(self.stdout_fd);
                    }
                    if self.stderr_fd != -1 {
                        libc::dup2(self.stderr_fd, libc::STDERR_FILENO);
                        libc::close(self.stderr_fd);
                    }

                    libc::execvp(image.binary.as_ptr(), argv.as_ptr());

                    libc::_exit(1);
                }
                libc::close(sock_read.as_raw_fd());
                let written = libc::write(
                    sock_write.as_raw_fd(),
                    (&grandchild as *const libc::pid_t).cast(),
                    std::mem::size_of::<libc::pid_t>(),
                );
                if written != std::mem::size_of::<libc::pid_t>() as isize {
                    libc::close(sock_write.as_raw_fd());
                    libc::_exit(1);
                }
                libc::close(sock_write.as_raw_fd());
                libc::_exit(0);
            }
        }

        // run in parent
        drop(sock_write);
        let mut grandchild: libc::pid_t = 0;
        // SAFETY: reading at most a pid_t into a pid_t.
        let bytes_read = unsafe {
            libc::read(
                sock_read.as_raw_fd(),
                (&mut grandchild as *mut libc::pid_t).cast(),
                std::mem::size_of::<libc::pid_t>(),
            )
        };
        drop(sock_read);

        if bytes_read != std::mem::size_of::<libc::pid_t>() as isize {
            // SAFETY: waitpid on our own child.
            unsafe { libc::waitpid(child, std::ptr::null_mut(), 0) };
            return false;
        }

        // clear child and leave grandchild to init
        // SAFETY: waitpid on our own child.
        unsafe { libc::waitpid(child, std::ptr::null_mut(), 0) };

        self.grandchild_pid = grandchild;

        true
    }

    // only populated when ran sync
    pub fn std_out(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.out)
    }

    pub fn std_err(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.err)
    }

    pub fn std_out_bytes(&self) -> &[u8] {
        &self.out
    }

    pub fn std_err_bytes(&self) -> &[u8] {
        &self.err
    }

    pub fn pid(&self) -> i32 {
        self.grandchild_pid
    }

    // only for sync
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }
}
