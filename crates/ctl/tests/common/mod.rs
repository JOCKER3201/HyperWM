// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Test support of hyperwm-ctl: a fake instance directory with a fake request
// socket, and a runner for the client that captures its output.

#![allow(dead_code)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use hyperwm_ctl::{Environment, LineReader, run};

/// The signature of the fake instance.
pub const SIGNATURE: &str = "t_1_a";

/// A private runtime directory below the target directory (short, because a
/// socket path is limited to 107 bytes).
pub fn runtime_dir(name: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "{name}{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The environment of a run against the fake instance in `runtime`.
pub fn env(runtime: &Path) -> Environment {
    Environment {
        xdg_runtime_dir: Some(runtime.as_os_str().to_os_string()),
        instance_signature: Some(OsString::from(SIGNATURE)),
        uid: 1000,
    }
}

/// `<runtime>/hyperwm/<signature>`, created.
pub fn instance_dir(runtime: &Path, signature: &str) -> PathBuf {
    let dir = runtime.join("hyperwm").join(signature);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the lock file of an instance directory.
pub fn write_lock(dir: &Path, content: &str) {
    std::fs::write(dir.join("hyperwm.lock"), content).unwrap();
}

/// What the fake server does with a request.
pub enum Reply {
    /// Writes the bytes and closes.
    Bytes(Vec<u8>),
    /// Writes the chunks with a pause after each, then closes.
    Chunks(Vec<Vec<u8>>, Duration),
    /// Closes without a reply.
    Nothing,
    /// Keeps the connection open without a reply for this long.
    Stall(Duration),
}

type Handler = dyn Fn(&[u8]) -> Reply + Send + Sync;

/// A fake `.socket.sock`.
pub struct FakeServer {
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeServer {
    /// Listens on `<runtime>/hyperwm/<SIGNATURE>/.socket.sock`.
    pub fn start(runtime: &Path, handler: impl Fn(&[u8]) -> Reply + Send + Sync + 'static) -> Self {
        Self::start_at(
            &instance_dir(runtime, SIGNATURE).join(".socket.sock"),
            handler,
        )
    }

    /// Listens on the socket at `path`.
    pub fn start_at(path: &Path, handler: impl Fn(&[u8]) -> Reply + Send + Sync + 'static) -> Self {
        let listener = UnixListener::bind(path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Arc<Handler> = Arc::new(handler);

        let thread = {
            let requests = requests.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let requests = requests.clone();
                            let handler = handler.clone();
                            std::thread::spawn(move || serve(stream, &requests, &*handler));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
            })
        };

        Self {
            requests,
            stop,
            thread: Some(thread),
        }
    }

    /// The requests received so far, as text.
    pub fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| String::from_utf8_lossy(r).into_owned())
            .collect()
    }
}

fn serve(mut stream: UnixStream, requests: &Mutex<Vec<Vec<u8>>>, handler: &Handler) {
    stream
        .set_nonblocking(false)
        .expect("a blocking stream for the fake server");
    // The client writes the whole request at once and then waits for the
    // reply: one read gets it.
    let mut buffer = vec![0u8; 65536];
    let n = stream.read(&mut buffer).unwrap_or(0);
    let request = buffer[..n].to_vec();
    requests.lock().unwrap().push(request.clone());
    match handler(&request) {
        Reply::Bytes(bytes) => {
            let _ = stream.write_all(&bytes);
        }
        Reply::Chunks(chunks, pause) => {
            for chunk in chunks {
                if stream.write_all(&chunk).is_err() {
                    return;
                }
                std::thread::sleep(pause);
            }
        }
        Reply::Nothing => {}
        Reply::Stall(duration) => std::thread::sleep(duration),
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Feeds the interactive loop scripted lines and records the history.
#[derive(Default)]
pub struct ScriptedLines {
    pub lines: Vec<String>,
    pub prompts: Vec<String>,
    pub history: Vec<String>,
}

impl ScriptedLines {
    pub fn new(lines: &[&str]) -> Self {
        Self {
            lines: lines.iter().rev().map(|l| l.to_string()).collect(),
            ..Self::default()
        }
    }
}

impl LineReader for ScriptedLines {
    fn read_line(&mut self, prompt: &str) -> Option<String> {
        self.prompts.push(prompt.to_string());
        self.lines.pop()
    }

    fn add_history(&mut self, line: &str) {
        self.history.push(line.to_string());
    }
}

/// The result of one run of the client.
#[derive(Debug)]
pub struct Run {
    pub status: i32,
    pub output: String,
}

/// Runs the client with `args` and no lines to read.
pub fn run_args(args: &[&str], env: Environment) -> Run {
    run_with_lines(args, env, &mut ScriptedLines::default())
}

/// Runs the client with `args`, reading from `lines`.
pub fn run_with_lines(args: &[&str], env: Environment, lines: &mut ScriptedLines) -> Run {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut out = Vec::new();
    let status = run(&args, env, &mut out, lines);
    Run {
        status,
        output: String::from_utf8_lossy(&out).into_owned(),
    }
}
