// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The instance signature and the quiet flag are fields of `Client`, and printing is a write to `Client`'s output, flushed after every line (standard output is fully buffered when it is a pipe, which would hold a followed log back).
// The rolling read installs its SIGINT handler without `SA_RESTART`, so the blocked `read` returns with `EINTR` at once and the loop ends with 0 and the closing line. The line is printed by the loop (a signal handler cannot print), and the previous SIGINT disposition is restored when the loop ends.
// An `EINTR` of that `read` that is not a SIGINT continues the loop.
// A request path longer than `sun_path` is cut to 107 bytes by `connect`.

//! Requests, the rolling log, the batch and the `instances` listing behind a
//! `Client` that holds its state and output.

use std::ffi::OsString;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::environment::Environment;
use crate::instance::{instances, instances_text};
use crate::ipc::{self, BUFFER_SIZE, REQUEST_TIMEOUT};

/// Set by the SIGINT handler of the rolling read.
static SIGINT_RECEIVED: AtomicBool = AtomicBool::new(false);

extern "C" fn int_handler(_signal: libc::c_int) {
    SIGINT_RECEIVED.store(true, Ordering::SeqCst);
}

/// The prefix and the end mark of the REPL's "incomplete line" reply.
const REPL_INCOMPLETE_PREFIX: &[u8] = b"error: 3 ";
const REPL_EOF_MARK: &[u8] = b"<eof>";

/// The state and the output of one run of the client.
pub struct Client<'a> {
    /// The environment variables and the user id.
    pub env: Environment,
    /// With `-q`, `log` prints nothing.
    pub quiet: bool,
    /// The instance the requests go to.
    pub instance_signature: OsString,
    out: &'a mut dyn Write,
}

impl<'a> Client<'a> {
    /// A client that prints to `out`.
    pub fn new(env: Environment, out: &'a mut dyn Write) -> Self {
        Self {
            env,
            quiet: false,
            instance_signature: OsString::new(),
            out,
        }
    }

    /// Prints a line unless `-q` was given.
    pub fn log(&mut self, text: impl AsRef<[u8]>) {
        if self.quiet {
            return;
        }
        self.println(text);
    }

    /// Prints a line, also with `-q`.
    pub fn println(&mut self, text: impl AsRef<[u8]>) {
        // A closed output (a pipe whose reader left) is ignored.
        let _ = self.out.write_all(text.as_ref());
        let _ = self.out.write_all(b"\n");
        let _ = self.out.flush();
    }

    /// Flushes the output.
    pub fn flush(&mut self) {
        let _ = self.out.flush();
    }

    /// Sends `arg` (the request) to the request
    /// socket of the instance and prints the reply. Returns the exit code:
    /// 0, 1 to 6 as `IpcError`, 7 for a reply that starts with `error:`, 8
    /// for the REPL's incomplete line and -1 for too few arguments.
    pub fn request(&mut self, arg: &str, min_args: usize, need_roll: bool, is_repl: bool) -> i32 {
        let socket = match ipc::new_stream_socket() {
            Ok(socket) => socket,
            Err(_) => {
                self.log("Couldn't open a socket (1)");
                return 1;
            }
        };

        if ipc::set_receive_timeout(&socket, REQUEST_TIMEOUT).is_err() {
            self.log("Couldn't set socket timeout (2)");
            return 2;
        }

        let args = arg.bytes().filter(|&b| b == b' ').count();

        if args < min_args {
            self.log(format!(
                "Not enough arguments in '{arg}', expected at least {min_args}"
            ));
            return -1;
        }

        if self.instance_signature.is_empty() {
            self.log("HYPERWM_INSTANCE_SIGNATURE was not set! (Is HyperWM running?) (3)");
            return 3;
        }

        let socket_path = self
            .env
            .instance_path(&self.instance_signature, ".socket.sock");

        if ipc::connect(&socket, &socket_path).is_err() {
            self.log(format!(
                "Couldn't connect to {}. (4)",
                socket_path.to_string_lossy()
            ));
            return 4;
        }

        let mut stream = UnixStream::from(socket);

        if !ipc::write_all(&mut stream, arg.as_bytes()) {
            self.log("Couldn't write (5)");
            return 5;
        }

        if need_roll {
            return self.rolling_read(stream);
        }

        // Read all data until the server closes the connection.
        let reply = match ipc::read_to_end(&mut stream) {
            Ok(reply) => reply,
            Err(error) => {
                for line in error.log_lines() {
                    self.log(line);
                }
                return 6;
            }
        };
        drop(stream);

        // Interactive REPL: check for the incomplete-line error.
        if is_repl && reply.starts_with(REPL_INCOMPLETE_PREFIX) && reply.ends_with(REPL_EOF_MARK) {
            return 8;
        }
        self.log(&reply);

        if reply.starts_with(b"error:") {
            return 7;
        }

        0
    }

    /// Prints what the server sends until it closes
    /// the connection or a SIGINT arrives. Returns 0, or 5 for a read error.
    fn rolling_read(&mut self, mut stream: UnixStream) -> i32 {
        SIGINT_RECEIVED.store(false, Ordering::SeqCst);
        let previous = install_sigint_handler();

        self.println("[hyperctl] reading from socket following up log:");

        let mut buffer = [0u8; BUFFER_SIZE];
        let mut status = 0;

        while !SIGINT_RECEIVED.load(Ordering::SeqCst) {
            use std::io::Read;
            match stream.read(&mut buffer) {
                // The server closed the connection.
                Ok(0) => break,
                Ok(n) => self.println(&buffer[..n]),
                // The receive timeout ran out (`EAGAIN`) or a signal arrived.
                Err(e) if ipc::is_timeout(&e) || e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.println(format!(
                        "Couldn't read (5): {}: {}",
                        ipc::strerror(&e),
                        e.raw_os_error().unwrap_or(0)
                    ));
                    status = 5;
                    break;
                }
            }

            // Poll at most ten times a second.
            std::thread::sleep(Duration::from_millis(100));
        }

        if SIGINT_RECEIVED.load(Ordering::SeqCst) {
            self.println("[hyperctl] SIGINT received, closing connection");
        }

        restore_sigint_handler(previous);
        status
    }

    /// Runs a batch: `arg` is the whole request, the commands follow its
    /// first space. The status of the request is not the program's.
    pub fn batch_request(&mut self, arg: &str, json: bool) {
        let mut commands = arg[arg.find(' ').map_or(0, |at| at + 1)..].to_string();

        if json {
            commands = prefix_json_batch(&commands);
        }

        let rq = format!("[[BATCH]]{commands}");
        self.request(&rq, 0, false, false);
    }

    /// Prints the list of the running instances.
    pub fn instances_request(&mut self, json: bool) {
        let result = instances_text(&instances(&self.env), json);
        self.log(format!("{result}\n"));
    }
}

/// The batch of a `-j` run: every `;` and the whitespace after it
/// (`[\t\n\f\r ]`) become `;j/`, and a `j/` goes in front of the first
/// command.
pub fn prefix_json_batch(commands: &str) -> String {
    let mut result = String::from("j/");
    let mut chars = commands.chars().peekable();
    while let Some(c) = chars.next() {
        result.push(c);
        if c == ';' {
            while chars
                .peek()
                .is_some_and(|c| matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' '))
            {
                chars.next();
            }
            result.push_str("j/");
        }
    }
    result
}

/// Installs the SIGINT handler without `SA_RESTART`; the previous
/// disposition (`None` where it could not be read).
fn install_sigint_handler() -> Option<libc::sigaction> {
    // SAFETY: `sigaction` is plain data, zeroed before use; the handler only
    // stores to an atomic, which is async-signal-safe.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = int_handler as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = 0;
        let mut previous: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, &action, &mut previous) == 0 {
            Some(previous)
        } else {
            None
        }
    }
}

/// Puts the disposition `install_sigint_handler` found back.
fn restore_sigint_handler(previous: Option<libc::sigaction>) {
    if let Some(previous) = previous {
        // SAFETY: `previous` was filled in by `sigaction`.
        unsafe {
            libc::sigaction(libc::SIGINT, &previous, std::ptr::null_mut());
        }
    }
}
