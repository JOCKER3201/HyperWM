// HyperWM (lineedit). Written from
// the POSIX termios interface (the cfmakeraw flag set, VMIN/VTIME), the
// TIOCGWINSZ window size query and poll(2), all through rustix.

//! The terminal: raw mode, size and the console abstraction the editor
//! runs on.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

use crate::signals::FatalSignalGuard;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::termios::{
    ControlModes, InputModes, LocalModes, OptionalActions, SpecialCodeIndex, Termios, isatty,
    tcgetattr, tcgetwinsize, tcsetattr,
};

/// The width assumed when the terminal cannot be asked.
pub const DEFAULT_WIDTH: usize = 80;

/// What waiting for one input byte produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteRead {
    /// A byte arrived.
    Byte(u8),
    /// The timeout expired before a byte arrived.
    Timeout,
    /// End of input (or the terminal hung up).
    Eof,
}

/// Everything the editor needs from its environment: bytes in, bytes out,
/// the terminal width, and raw mode. Implemented by [`Tty`] (a real
/// terminal), [`StreamConsole`] (injected input and output) and
/// [`StdioConsole`] (plain standard input and output).
pub trait Console {
    /// True when the console understands escape sequences and delivers keys
    /// one by one (a terminal in raw mode); false for plain line input.
    fn is_interactive(&self) -> bool;

    /// Reads one byte, waiting at most `timeout` (forever for `None`).
    /// Consoles that cannot time out ignore the timeout.
    fn read_byte(&mut self, timeout: Option<Duration>) -> io::Result<ByteRead>;

    /// Reads up to and including the next newline (or to the end of input)
    /// into `out` and returns the number of bytes read; used for plain line
    /// input.
    fn read_plain_line(&mut self, out: &mut Vec<u8>) -> io::Result<usize> {
        let mut n = 0;
        loop {
            match self.read_byte(None)? {
                ByteRead::Byte(b) => {
                    out.push(b);
                    n += 1;
                    if b == b'\n' {
                        return Ok(n);
                    }
                }
                ByteRead::Timeout | ByteRead::Eof => return Ok(n),
            }
        }
    }

    /// Writes all bytes.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Flushes pending output.
    fn flush(&mut self) -> io::Result<()>;

    /// The terminal width in columns.
    fn width(&mut self) -> usize {
        DEFAULT_WIDTH
    }

    /// Whether plain line input writes the prompt (a terminal in cooked mode
    /// needs it; a pipe does not).
    fn prompt_in_plain_mode(&self) -> bool {
        false
    }

    /// Switches the input to raw mode. Idempotent.
    fn enter_raw(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Restores the mode saved by [`Console::enter_raw`]. Idempotent; never
    /// fails (there is nobody to tell).
    fn leave_raw(&mut self) {}

    /// Suspends the process like Ctrl-Z does in a cooked terminal. Returns
    /// true when it did (the editor then redraws), false when the console
    /// does not support it.
    fn suspend(&mut self) -> io::Result<bool> {
        Ok(false)
    }
}

/// A [`Console`] over injected input and output; no terminal is touched.
pub struct StreamConsole<R: Read, W: Write> {
    reader: BufReader<R>,
    writer: W,
    interactive: bool,
}

impl<R: Read, W: Write> StreamConsole<R, W> {
    /// Input bytes are decoded as key presses and output receives the
    /// editing escape sequences (what a terminal would get).
    pub fn interactive(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            interactive: true,
        }
    }

    /// Input is plain lines; nothing but the lines' effects is written.
    pub fn plain(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            interactive: false,
        }
    }
}

impl<R: Read, W: Write> Console for StreamConsole<R, W> {
    fn is_interactive(&self) -> bool {
        self.interactive
    }

    fn read_byte(&mut self, _timeout: Option<Duration>) -> io::Result<ByteRead> {
        let mut byte = [0u8; 1];
        loop {
            return match self.reader.read(&mut byte) {
                Ok(0) => Ok(ByteRead::Eof),
                Ok(_) => Ok(ByteRead::Byte(byte[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => Err(e),
            };
        }
    }

    fn read_plain_line(&mut self, out: &mut Vec<u8>) -> io::Result<usize> {
        loop {
            match self.reader.read_until(b'\n', out) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

/// A [`Console`] over the process's standard input and output when they are
/// not a terminal (or the terminal is `TERM=dumb`): plain lines.
#[derive(Debug)]
pub struct StdioConsole {
    prompt: bool,
}

impl StdioConsole {
    /// Plain line input from standard input. With `prompt` set the prompt is
    /// written to standard output (a dumb terminal).
    pub fn new(prompt: bool) -> Self {
        Self { prompt }
    }
}

impl Console for StdioConsole {
    fn is_interactive(&self) -> bool {
        false
    }

    fn read_byte(&mut self, _timeout: Option<Duration>) -> io::Result<ByteRead> {
        let mut byte = [0u8; 1];
        loop {
            return match io::stdin().lock().read(&mut byte) {
                Ok(0) => Ok(ByteRead::Eof),
                Ok(_) => Ok(ByteRead::Byte(byte[0])),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => Err(e),
            };
        }
    }

    fn read_plain_line(&mut self, out: &mut Vec<u8>) -> io::Result<usize> {
        loop {
            match io::stdin().lock().read_until(b'\n', out) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        io::stdout().write_all(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }

    fn prompt_in_plain_mode(&self) -> bool {
        self.prompt
    }
}

/// Applies the raw mode used for editing to `termios`: the `cfmakeraw` flag
/// set (no echo, no canonical mode, no signal keys, no flow control, no
/// input translation, 8-bit characters, one byte per read) except that
/// output post-processing stays on, so a plain `\n` written by the program
/// still moves to the start of the next line.
pub fn make_raw(termios: &mut Termios) {
    termios.input_modes.remove(
        InputModes::IGNBRK
            | InputModes::BRKINT
            | InputModes::PARMRK
            | InputModes::ISTRIP
            | InputModes::INLCR
            | InputModes::IGNCR
            | InputModes::ICRNL
            | InputModes::IXON,
    );
    termios.local_modes.remove(
        LocalModes::ECHO
            | LocalModes::ECHONL
            | LocalModes::ICANON
            | LocalModes::ISIG
            | LocalModes::IEXTEN,
    );
    termios
        .control_modes
        .remove(ControlModes::CSIZE | ControlModes::PARENB);
    termios.control_modes.insert(ControlModes::CS8);
    termios.special_codes[SpecialCodeIndex::VMIN] = 1;
    termios.special_codes[SpecialCodeIndex::VTIME] = 0;
}

/// A terminal: raw mode through termios on the input descriptor, escape
/// sequences out on the output descriptor. The saved mode is restored by
/// [`Console::leave_raw`] and when the value is dropped (including while a
/// panic unwinds).
#[derive(Debug)]
pub struct Tty {
    input: OwnedFd,
    output: OwnedFd,
    saved: Option<Termios>,
    restore_on_signals: bool,
    signal_guard: Option<FatalSignalGuard>,
}

impl Tty {
    /// A terminal reading from `input` and writing to `output` (they may be
    /// the same descriptor duplicated).
    pub fn new(input: OwnedFd, output: OwnedFd) -> Self {
        Self {
            input,
            output,
            saved: None,
            restore_on_signals: false,
            signal_guard: None,
        }
    }

    /// A terminal on one bidirectional descriptor (a pseudo-terminal slave,
    /// for instance); the descriptor is duplicated for the output.
    pub fn from_fd(fd: OwnedFd) -> io::Result<Self> {
        let output = rustix::io::dup(&fd)?;
        Ok(Self::new(fd, output))
    }

    /// The process's terminal: duplicates of standard input and standard
    /// output. `None` when standard input is not a terminal.
    pub fn stdio() -> Option<Self> {
        let stdin = rustix::stdio::stdin();
        if !isatty(stdin) {
            return None;
        }
        let input = rustix::io::fcntl_dupfd_cloexec(stdin, 3).ok()?;
        let output = rustix::io::fcntl_dupfd_cloexec(rustix::stdio::stdout(), 3).ok()?;
        let mut tty = Self::new(input, output);
        tty.restore_on_fatal_signals(true);
        Some(tty)
    }

    /// Whether, while the terminal is raw, a fatal signal from outside
    /// (SIGHUP, SIGINT, SIGQUIT, SIGTERM that still have their default
    /// action) restores the terminal before it ends the process, as GNU
    /// readline does. Off by default, because it changes the process's signal
    /// dispositions; [`Tty::stdio`] turns it on.
    pub fn restore_on_fatal_signals(&mut self, enabled: bool) {
        self.restore_on_signals = enabled;
    }

    /// True while the saved mode is waiting to be restored.
    pub fn is_raw(&self) -> bool {
        self.saved.is_some()
    }

    /// The current terminal attributes of the input descriptor.
    pub fn attributes(&self) -> io::Result<Termios> {
        Ok(tcgetattr(&self.input)?)
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        self.leave_raw();
    }
}

fn read_fd(fd: &OwnedFd, timeout: Option<Duration>) -> io::Result<ByteRead> {
    if let Some(timeout) = timeout {
        let spec = Timespec {
            tv_sec: timeout.as_secs() as _,
            tv_nsec: timeout.subsec_nanos() as _,
        };
        loop {
            let mut fds = [PollFd::new(fd, PollFlags::IN)];
            match poll(&mut fds, Some(&spec)) {
                Ok(0) => return Ok(ByteRead::Timeout),
                Ok(_) => break,
                Err(Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
    let mut byte = [0u8; 1];
    loop {
        match rustix::io::read(fd, &mut byte[..]) {
            Ok(0) => return Ok(ByteRead::Eof),
            Ok(_) => return Ok(ByteRead::Byte(byte[0])),
            Err(Errno::INTR) => continue,
            // The terminal went away (the master side closed).
            Err(Errno::IO) => return Ok(ByteRead::Eof),
            Err(e) => return Err(e.into()),
        }
    }
}

fn write_fd(fd: &OwnedFd, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        match rustix::io::write(fd, bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(Errno::INTR) => continue,
            // The terminal went away (the master side closed): the input
            // reports the end of the input, there is nobody to draw for.
            Err(Errno::IO) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

impl Console for Tty {
    fn is_interactive(&self) -> bool {
        true
    }

    fn read_byte(&mut self, timeout: Option<Duration>) -> io::Result<ByteRead> {
        read_fd(&self.input, timeout)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        write_fd(&self.output, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn width(&mut self) -> usize {
        for fd in [self.output.as_fd(), self.input.as_fd()] {
            if let Ok(size) = tcgetwinsize(fd)
                && size.ws_col > 0
            {
                return usize::from(size.ws_col);
            }
        }
        DEFAULT_WIDTH
    }

    fn enter_raw(&mut self) -> io::Result<()> {
        if self.saved.is_some() {
            return Ok(());
        }
        let original = tcgetattr(&self.input)?;
        let mut raw = original.clone();
        make_raw(&mut raw);
        // The handlers are in place before the terminal changes, so no window
        // leaves it raw without them.
        let guard = if self.restore_on_signals {
            Some(FatalSignalGuard::install(
                rustix::io::dup(&self.input)?,
                original.clone(),
            ))
        } else {
            None
        };
        tcsetattr(&self.input, OptionalActions::Drain, &raw)?;
        self.signal_guard = guard;
        self.saved = Some(original);
        Ok(())
    }

    fn leave_raw(&mut self) {
        if let Some(original) = self.saved.take() {
            let _ = tcsetattr(&self.input, OptionalActions::Drain, &original);
        }
        self.signal_guard = None;
    }

    fn suspend(&mut self) -> io::Result<bool> {
        let was_raw = self.saved.is_some();
        self.leave_raw();
        rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::TSTP)?;
        // A single-threaded process stops before `kill` returns. In a
        // multi-threaded one the signal may be taken by another thread and
        // stop this one an instant later (a limit of signalling the process
        // instead of a thread); this short pause makes it unlikely that the
        // raw mode below is set again before the stop. Execution continues
        // here once the process is continued.
        std::thread::sleep(Duration::from_millis(20));
        if was_raw {
            self.enter_raw()?;
        }
        Ok(true)
    }
}
