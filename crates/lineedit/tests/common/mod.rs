//! Helpers shared by the integration tests of the line editor.
#![allow(dead_code)]

use std::cell::RefCell;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hyperwm_lineedit::{LineEditor, ReadResult};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

/// An output that can be read back after the editor wrote to it.
#[derive(Clone, Default)]
pub struct Sink(pub Rc<RefCell<Vec<u8>>>);

impl Sink {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// An interactive editor reading `keys` and writing to the returned sink.
pub fn editor(keys: &[u8], width: usize) -> (LineEditor, Sink) {
    let sink = Sink::default();
    let mut editor = LineEditor::new(io::Cursor::new(keys.to_vec()), sink.clone());
    editor.set_width(Some(width));
    (editor, sink)
}

/// Reads one line from `keys` at the default width of 80 columns.
pub fn run(keys: &[u8], prompt: &str) -> (ReadResult, String) {
    run_width(keys, prompt, 80)
}

pub fn run_width(keys: &[u8], prompt: &str, width: usize) -> (ReadResult, String) {
    let (mut editor, sink) = editor(keys, width);
    let result = editor.read_line(prompt).expect("read_line");
    (result, sink.text())
}

pub fn line(text: &str) -> ReadResult {
    ReadResult::Line(text.to_owned())
}

/// A pseudo-terminal pair created by the test.
pub struct Pty {
    pub master: OwnedFd,
    pub slave: OwnedFd,
}

pub fn open_pty() -> Pty {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("openpt");
    grantpt(&master).expect("grantpt");
    unlockpt(&master).expect("unlockpt");
    let name = ptsname(&master, Vec::new()).expect("ptsname");
    let slave = rustix::fs::open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY,
        Mode::empty(),
    )
    .expect("open slave");
    Pty { master, slave }
}

/// The terminal side of a pseudo-terminal: writes keystrokes and collects
/// what the program printed.
pub struct Terminal {
    master: OwnedFd,
    pub output: Vec<u8>,
}

impl Terminal {
    pub fn new(master: OwnedFd) -> Self {
        Self {
            master,
            output: Vec::new(),
        }
    }

    /// Reads what is available within `wait`; true when something arrived.
    fn pump(&mut self, wait: Duration) -> bool {
        let spec = Timespec {
            tv_sec: 0,
            tv_nsec: i64::from(wait.subsec_millis()) * 1_000_000,
        };
        let mut fds = [PollFd::new(&self.master, PollFlags::IN)];
        match poll(&mut fds, Some(&spec)) {
            Ok(n) if n > 0 => {}
            _ => return false,
        }
        let mut chunk = [0u8; 4096];
        match rustix::io::read(&self.master, &mut chunk[..]) {
            Ok(n) if n > 0 => {
                self.output.extend_from_slice(&chunk[..n]);
                true
            }
            _ => false,
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    /// Waits until the output contains `needle`.
    pub fn expect(&mut self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.text().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?}; got {:?}",
                self.text()
            );
            self.pump(Duration::from_millis(20));
        }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = rustix::io::write(&self.master, rest).expect("write to master");
            rest = &rest[n..];
        }
    }

    /// Collects output until nothing arrives for a while.
    pub fn drain(&mut self) {
        while self.pump(Duration::from_millis(150)) {}
    }

    pub fn attributes(&self) -> rustix::termios::Termios {
        rustix::termios::tcgetattr(&self.master).expect("tcgetattr on master")
    }

    pub fn master(&self) -> &OwnedFd {
        &self.master
    }
}

/// The terminal side running in a thread. The master descriptor stays open
/// until [`Driver::join`], so the test can still inspect the terminal after
/// the editor finished.
pub struct Driver {
    handle: JoinHandle<String>,
    release: mpsc::Sender<()>,
}

impl Driver {
    /// Lets the thread end and returns the complete output; panics when the
    /// script failed.
    pub fn join(self) -> String {
        let _ = self.release.send(());
        self.handle.join().expect("the terminal script failed")
    }
}

/// Runs `script` on the terminal side in a thread.
pub fn drive<F>(master: OwnedFd, script: F) -> Driver
where
    F: FnOnce(&mut Terminal) + Send + 'static,
{
    let (release, wait) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut terminal = Terminal::new(master);
        script(&mut terminal);
        terminal.drain();
        let _ = wait.recv_timeout(Duration::from_secs(30));
        terminal.text()
    });
    Driver { handle, release }
}

/// Like [`drive`], but the master is closed as soon as the script ends (the
/// terminal hangs up).
pub fn drive_then_hang_up<F>(master: OwnedFd, script: F) -> JoinHandle<()>
where
    F: FnOnce(&mut Terminal) + Send + 'static,
{
    std::thread::spawn(move || {
        let mut terminal = Terminal::new(master);
        script(&mut terminal);
    })
}
