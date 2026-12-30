// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// The writers are generic over a buffer size (`const N: usize` / `const BUFSIZE: usize`); the buffers are `[u8; N]` on the stack, the writers never allocate.
// `strsignal` has a table of the Linux signal abbreviations (glibc's `sigabbrev_np` would make the report differ between libcs; docs/CONVENTIONS.md, section 14).
// `getenv` reads `environ` and returns a `&CStr`; the writers take byte slices and C strings (`&CStr`).
// `write_cmd_output` uses libc's `fork`/`execv` (std's `Command` allocates and is not async-signal-safe); the child's failure message writes the errno as a number.
// `MaxLengthCString::write_num` loops while the divisor is positive, like `BufFileWriter::write_num`, and writes `0` for 0 (so the report of pid 1000 is named `...Report1000.txt`).
// `write` takes a `char` or a byte slice (`write_char` and `write`); appending is `push_cstr`, `push_str` and `push_char`.

use std::ffi::{CStr, c_char, c_int};

/// A C string with a fixed capacity of `N` bytes on
/// the stack; writes past the capacity set `bounds_exceeded` and are dropped.
pub struct MaxLengthCString<const N: usize> {
    str_: [u8; N],
    str_pos: usize,
    bounds_exceeded: bool,
}

impl<const N: usize> Default for MaxLengthCString<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> MaxLengthCString<N> {
    /// Creates a new instance.
    pub fn new() -> Self {
        let mut s = MaxLengthCString {
            str_: [0; N],
            str_pos: 0,
            bounds_exceeded: false,
        };
        s.str_[0] = 0;
        s
    }

    /// `operator+=(char const*)`.
    pub fn push_cstr(&mut self, rhs: &CStr) {
        self.write(rhs.to_bytes());
    }

    /// `operator+=(char const*)` for bytes that are not NUL-terminated.
    pub fn push_str(&mut self, rhs: &str) {
        self.write(rhs.as_bytes());
    }

    /// `write(char const* data, size_t len)`.
    pub fn write(&mut self, data: &[u8]) {
        if self.bounds_exceeded || self.str_pos + data.len() >= N {
            self.bounds_exceeded = true;
            return;
        }
        self.str_[self.str_pos..self.str_pos + data.len()].copy_from_slice(data);
        self.str_pos += data.len();
        self.str_[self.str_pos] = 0;
    }

    /// `write(char c)`.
    pub fn write_char(&mut self, c: u8) {
        if self.bounds_exceeded || self.str_pos + 1 >= N {
            self.bounds_exceeded = true;
            return;
        }
        self.str_[self.str_pos] = c;
        self.str_pos += 1;
        // Terminates the string, so `get_str()` after a `write_char` is a C string.
        self.str_[self.str_pos] = 0;
    }

    /// Writes the num.
    pub fn write_num(&mut self, mut num: usize) {
        let mut d: usize = 1;

        while num / 10 >= d {
            d *= 10;
        }

        // Loops on the divisor, not on the remaining number, so trailing zeros are kept (pid 1000 is written as 1000) and 0 is written as `0`.
        while d > 0 {
            let c = b'0' + (num / d) as u8;
            self.write_char(c);
            num %= d;
            d /= 10;
        }
    }

    /// Returns the str.
    pub fn get_str(&self) -> &CStr {
        // every write terminates the string, so a NUL exists
        CStr::from_bytes_until_nul(&self.str_).unwrap_or(c"")
    }

    pub fn bounds_exceeded(&self) -> bool {
        self.bounds_exceeded
    }
}

/// Buffers writes to a file
/// descriptor on the stack and flushes with `write(2)`; flushes on drop.
pub struct BufFileWriter<const BUFSIZE: usize> {
    write_buf: [u8; BUFSIZE],
    write_buf_pos: usize,
    fd: c_int,
}

impl<const BUFSIZE: usize> BufFileWriter<BUFSIZE> {
    /// Creates a new instance.
    pub fn new(fd: c_int) -> Self {
        BufFileWriter {
            write_buf: [0; BUFSIZE],
            write_buf_pos: 0,
            fd,
        }
    }

    /// `write(char const* data, size_t len)`.
    pub fn write(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let to_add = data.len().min(BUFSIZE - self.write_buf_pos);
            self.write_buf[self.write_buf_pos..self.write_buf_pos + to_add]
                .copy_from_slice(&data[..to_add]);
            data = &data[to_add..];
            self.write_buf_pos += to_add;
            if self.write_buf_pos == BUFSIZE {
                self.flush();
            }
        }
    }

    /// `write(char c)`.
    pub fn write_char(&mut self, c: u8) {
        if self.write_buf_pos == BUFSIZE {
            self.flush();
        }
        self.write_buf[self.write_buf_pos] = c;
        self.write_buf_pos += 1;
    }

    /// `operator+=(char const*)`.
    pub fn push_cstr(&mut self, str_: &CStr) {
        self.write(str_.to_bytes());
    }

    /// Pushes the str.
    pub fn push_str(&mut self, str_: &str) {
        self.write(str_.as_bytes());
    }

    /// `operator+=(char)`.
    pub fn push_char(&mut self, c: u8) {
        self.write_char(c);
    }

    /// Writes the num.
    pub fn write_num(&mut self, mut num: usize) {
        let mut d: usize = 1;

        while num / 10 >= d {
            d *= 10;
        }

        while d > 0 {
            let c = b'0' + (num / d) as u8;
            self.write_char(c);
            num %= d;
            d /= 10;
        }
    }

    /// Runs `cmd` with `/bin/sh -c` and
    /// writes what it prints on stdout.
    pub fn write_cmd_output(&mut self, cmd: &CStr) {
        let mut pipefd = [0 as c_int; 2];
        // SAFETY: `pipefd` is a valid array of two ints.
        if unsafe { libc::pipe(pipefd.as_mut_ptr()) } < 0 {
            self.push_str("<pipe(pipefd) failed with");
            self.write_num(errno() as usize);
            self.push_str(">\n");
            return;
        }

        // terminate child instead of waiting
        {
            // SAFETY: a zeroed sigaction is a valid starting point; the fields
            // set below are the documented ones and `act` outlives the call.
            unsafe {
                let mut act: libc::sigaction = std::mem::zeroed();
                act.sa_sigaction = libc::SIG_DFL;
                libc::sigemptyset(&mut act.sa_mask);
                act.sa_flags = libc::SA_NOCLDWAIT;
                libc::sigaction(libc::SIGCHLD, &act, std::ptr::null_mut());
            }
        }

        // SAFETY: fork is async-signal-safe; the child only calls
        // async-signal-safe functions until `execv` or `abort`.
        let pid = unsafe { libc::fork() };

        if pid < 0 {
            self.push_str("<fork() failed with ");
            self.write_num(errno() as usize);
            self.push_str(">\n");
            return;
        }

        if pid == 0 {
            // SAFETY: the child owns copies of the descriptors; every call
            // below is async-signal-safe.
            unsafe {
                libc::close(pipefd[0]);
                libc::dup2(pipefd[1], libc::STDOUT_FILENO);
                let argv: [*const c_char; 4] = [
                    c"/bin/sh".as_ptr(),
                    c"-c".as_ptr(),
                    cmd.as_ptr(),
                    std::ptr::null(),
                ];
                libc::execv(c"/bin/sh".as_ptr(), argv.as_ptr());

                let err = errno();
                let mut failmsg = BufFileWriter::<64>::new(pipefd[1]);
                failmsg.push_str("<execv(");
                failmsg.push_cstr(cmd);
                failmsg.push_str(") resulted in errno ");
                failmsg.write_num(err as usize);
                failmsg.push_str(">\n");
                failmsg.flush();
                libc::close(pipefd[1]);
                libc::abort();
            }
        } else {
            // SAFETY: the parent owns both ends; the buffer is a valid array.
            unsafe {
                libc::close(pipefd[1]);
                let mut len: isize;
                let mut readbuf = [0u8; 256];
                loop {
                    len = libc::read(
                        pipefd[0],
                        readbuf.as_mut_ptr().cast::<libc::c_void>(),
                        readbuf.len(),
                    );
                    if len <= 0 {
                        break;
                    }
                    self.write(&readbuf[..len as usize]);
                }
                if len < 0 {
                    self.push_str("<interrupted, read() resulted in errno ");
                    self.write_num(errno() as usize);
                    self.push_str(">\n");
                }
                libc::close(pipefd[0]);
            }
        }
    }

    /// `flush()`.
    pub fn flush(&mut self) {
        let mut i = 0;
        while i < self.write_buf_pos {
            // SAFETY: the pointer and length describe the initialised part of
            // the buffer.
            let written = unsafe {
                libc::write(
                    self.fd,
                    self.write_buf[i..].as_ptr().cast::<libc::c_void>(),
                    self.write_buf_pos - i,
                )
            };
            if written <= 0 {
                return;
            }
            i += written as usize;
        }
        self.write_buf_pos = 0;
    }
}

impl<const BUFSIZE: usize> Drop for BufFileWriter<BUFSIZE> {
    /// Releases the resources of the value.
    fn drop(&mut self) {
        self.flush();
    }
}

/// The calling thread's `errno`.
fn errno() -> c_int {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

unsafe extern "C" {
    static environ: *const *const c_char;
}

/// Looks the variable up in `environ` without
/// allocating or locking.
pub fn getenv(name: &CStr) -> Option<&'static CStr> {
    let name = name.to_bytes();
    // SAFETY: `environ` is a NULL-terminated array of NUL-terminated strings
    // owned by the C library; it is read unsynchronised.
    unsafe {
        let mut var = environ;
        if var.is_null() {
            return None;
        }
        while !(*var).is_null() {
            let entry = CStr::from_ptr(*var).to_bytes();
            if entry.len() > name.len() && entry.starts_with(name) && entry[name.len()] == b'=' {
                return Some(CStr::from_ptr((*var).add(name.len() + 1)));
            }
            var = var.add(1);
        }
    }
    None
}

/// The signal's abbreviation without the `SIG`
/// prefix, "unknown" for a signal outside the Linux table.
pub fn strsignal(sig: c_int) -> &'static CStr {
    match sig {
        libc::SIGHUP => c"HUP",
        libc::SIGINT => c"INT",
        libc::SIGQUIT => c"QUIT",
        libc::SIGILL => c"ILL",
        libc::SIGTRAP => c"TRAP",
        libc::SIGABRT => c"ABRT",
        libc::SIGBUS => c"BUS",
        libc::SIGFPE => c"FPE",
        libc::SIGKILL => c"KILL",
        libc::SIGUSR1 => c"USR1",
        libc::SIGSEGV => c"SEGV",
        libc::SIGUSR2 => c"USR2",
        libc::SIGPIPE => c"PIPE",
        libc::SIGALRM => c"ALRM",
        libc::SIGTERM => c"TERM",
        libc::SIGSTKFLT => c"STKFLT",
        libc::SIGCHLD => c"CHLD",
        libc::SIGCONT => c"CONT",
        libc::SIGSTOP => c"STOP",
        libc::SIGTSTP => c"TSTP",
        libc::SIGTTIN => c"TTIN",
        libc::SIGTTOU => c"TTOU",
        libc::SIGURG => c"URG",
        libc::SIGXCPU => c"XCPU",
        libc::SIGXFSZ => c"XFSZ",
        libc::SIGVTALRM => c"VTALRM",
        libc::SIGPROF => c"PROF",
        libc::SIGWINCH => c"WINCH",
        libc::SIGIO => c"IO",
        libc::SIGPWR => c"PWR",
        libc::SIGSYS => c"SYS",
        _ => c"unknown",
    }
}
