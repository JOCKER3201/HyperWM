// HyperWM's tests of src/ipc/s1 (the socket1 server and its unix socket).
// Expected values are read off the server and docs/PICTURE.md section
// 4.12: the flag prefix, the matching order, the batch, the one request per
// connection, the 1 MiB limit, the 5 second timeout, the follow mode.
//
// Owner (fleet Picture and tools): unit ipc.
//
// The sockets are real `AF_UNIX` sockets in a private instance directory
// under CARGO_TARGET_TMPDIR; the server is the in-process compositor of
// tests/common. Nothing touches the user's session.

mod common;

use std::cell::RefCell;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use common::{Fixture, Globals};
use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::debug::log::rolling_log_follow;
use hyperwm_compositor::helpers::defer::promise::{Promise, PromiseResolver};
use hyperwm_compositor::ipc::s1::s1::{
    Command, CommandMatch, OutputFormat, ReplyMode, Request, Response, ResponseResult, Socket1,
    sock,
};
use hyperwm_compositor::ipc::s1::unix::UnixPeer;
use hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use hyperwm_utils::memory::{Sp, Wp};

/// The in-process compositor with a private instance directory and a started
/// socket1.
struct Env {
    fixture: Fixture,
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let fixture = Fixture::new(Globals::default());
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ipc-s1-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("instance directory");
        G_COMPOSITOR
            .pin()
            .instance_path
            .set(dir.to_str().expect("utf-8 path").to_string());
        // the 5 second request timer and the follow timer fire from the loop the tests dispatch
        G_EVENT_LOOP_MANAGER.pin().watch_timers();
        sock().set(Socket1::create());
        Env { fixture, dir }
    }

    fn socket_path(&self) -> PathBuf {
        self.dir.join(".socket.sock")
    }

    /// One non-blocking dispatch of the server's event loop.
    fn pump(&self) {
        self.fixture
            .display
            .get_event_loop()
            .dispatch(5)
            .expect("dispatch");
    }

    /// Connects, writes `request`, then pumps the server and reads until the
    /// server closes the connection (or `limit` passes).
    fn request(&self, request: &[u8]) -> String {
        let mut client = UnixStream::connect(self.socket_path()).expect("connect");
        client.set_nonblocking(true).expect("nonblocking");
        client.write_all(request).expect("write");
        self.read_all(&mut client, Duration::from_secs(5))
            .expect("the server closed the connection")
    }

    /// Reads until EOF; `None` when `limit` passed first.
    fn read_all(&self, client: &mut UnixStream, limit: Duration) -> Option<String> {
        let start = Instant::now();
        let mut reply = Vec::new();
        let mut buffer = [0u8; 4096];
        while start.elapsed() < limit {
            self.pump();
            loop {
                match client.read(&mut buffer) {
                    Ok(0) => return Some(String::from_utf8_lossy(&reply).into_owned()),
                    Ok(n) => reply.extend_from_slice(&buffer[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::ConnectionReset => {
                        return Some(String::from_utf8_lossy(&reply).into_owned());
                    }
                    Err(e) => panic!("read: {e}"),
                }
            }
        }
        None
    }

    fn socket1(&self) -> hyperwm_utils::memory::Pinned<Socket1> {
        sock().pin()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        sock().reset();
    }
}

/// A prefix command `cap` that keeps the last request it saw.
fn capture(env: &Env) -> Rc<RefCell<Option<Request>>> {
    let seen: Rc<RefCell<Option<Request>>> = Rc::default();
    let sink = seen.clone();
    env.socket1().register_command(Command {
        name: "cap".to_string(),
        match_: CommandMatch::Prefix,
        handler: Rc::new(move |request: &Request| {
            *sink.borrow_mut() = Some(request.clone());
            Response::text("")
        }),
    });
    seen
}

/// The request `cap` saw for `text`.
fn parsed(env: &Env, seen: &Rc<RefCell<Option<Request>>>, text: &str) -> Request {
    seen.borrow_mut().take();
    let _ = env.socket1().dispatch(text.to_string(), 0);
    seen.borrow().clone().expect("the capture ran")
}

// ---------------------------------------------------------------------------
// the request's parsing (parse_request)
// ---------------------------------------------------------------------------

#[test]
fn parse_request_without_a_slash_is_the_command_verbatim() {
    let env = Env::new("parse-plain");
    let seen = capture(&env);
    let request = parsed(&env, &seen, "cap jar");
    assert_eq!(request.command, "cap jar");
    assert_eq!(request.format, OutputFormat::Normal);
    assert!(!request.refresh && !request.all && !request.include_config && !request.follow);
}

#[test]
fn parse_request_flags_before_the_slash() {
    let env = Env::new("parse-flags");
    let seen = capture(&env);
    // `j` json, `a` all, `c` config, `f` follow: each letter sets its flag
    let request = parsed(&env, &seen, "jacf/cap x");
    // the flag prefix is cut: the command is what follows the slash
    assert_eq!(request.command, "cap x");
    assert_eq!(request.format, OutputFormat::Json);
    assert!(request.all);
    assert!(request.include_config);
    assert!(request.follow);
    assert!(!request.refresh);
}

#[test]
fn parse_request_unknown_letters_are_consumed_and_ignored() {
    let env = Env::new("parse-unknown");
    let seen = capture(&env);
    let request = parsed(&env, &seen, "xyzj/cap");
    assert_eq!(request.command, "cap");
    assert_eq!(request.format, OutputFormat::Json);
    assert!(!request.all && !request.include_config && !request.follow);
}

#[test]
fn parse_request_only_the_first_slash_ends_the_flags() {
    let env = Env::new("parse-second-slash");
    let seen = capture(&env);
    let request = parsed(&env, &seen, "/cap a/b");
    assert_eq!(request.command, "cap a/b");
    assert_eq!(request.format, OutputFormat::Normal);
}

#[test]
fn parse_request_a_space_before_the_slash_keeps_the_whole_string() {
    // a raw client trap: `capture a/b` has a space before its slash, so the string
    // stays whole, but the letters scanned before the space already set flags
    // (`separator = size`; `c`, `a`, `p`, `t`, `u`, `r`, `e`: c, a and r are flags)
    let env = Env::new("parse-trap");
    let seen: Rc<RefCell<Option<Request>>> = Rc::default();
    let sink = seen.clone();
    // a refresh request would run the refresh (managers): the command must not carry `r`
    env.socket1().register_command(Command {
        name: "ac".to_string(),
        match_: CommandMatch::Prefix,
        handler: Rc::new(move |request: &Request| {
            *sink.borrow_mut() = Some(request.clone());
            Response::text("")
        }),
    });
    let _ = env.socket1().dispatch("ac b/c".to_string(), 0);
    let request = seen.borrow().clone().expect("the command ran");
    assert_eq!(request.command, "ac b/c");
    assert!(request.all);
    assert!(request.include_config);
}

#[test]
fn parse_request_the_pid_is_the_peers() {
    let env = Env::new("parse-pid");
    let seen: Rc<RefCell<Option<Request>>> = Rc::default();
    let sink = seen.clone();
    env.socket1().register_command(Command {
        name: "who".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(move |request: &Request| {
            *sink.borrow_mut() = Some(request.clone());
            Response::text("seen")
        }),
    });
    // through the socket the pid is SO_PEERCRED's: this process
    assert_eq!(env.request(b"/who"), "seen");
    let request = seen.borrow().clone().expect("the command ran");
    assert_eq!(request.pid, std::process::id() as i32);
    // in process it is 0
    let _ = env.socket1().dispatch("/who".to_string(), 0);
    assert_eq!(seen.borrow().clone().expect("ran").pid, 0);
}

// ---------------------------------------------------------------------------
// the matching (dispatch_single) and the registration
// ---------------------------------------------------------------------------

fn text(response: Response) -> String {
    match response.result {
        ResponseResult::Text(text) => text,
        ResponseResult::Promise(_) => panic!("a deferred reply"),
    }
}

fn command(name: &str, match_: CommandMatch, reply: &'static str) -> Command {
    Command {
        name: name.to_string(),
        match_,
        handler: Rc::new(move |_: &Request| Response::text(reply)),
    }
}

#[test]
fn an_unknown_request_is_unknown() {
    let env = Env::new("unknown");
    assert_eq!(
        text(env.socket1().dispatch("nonsense".to_string(), 0)),
        "unknown request"
    );
    assert_eq!(
        text(env.socket1().dispatch(String::new(), 0)),
        "unknown request"
    );
}

#[test]
fn exact_commands_match_by_name_and_prefix_commands_by_prefix_without_a_word_boundary() {
    let env = Env::new("matching");
    let s = env.socket1();
    s.register_command(command("exactly", CommandMatch::Exact, "exact"));
    s.register_command(command("pre", CommandMatch::Prefix, "prefix"));

    assert_eq!(text(s.dispatch("exactly".to_string(), 0)), "exact");
    // an exact command does not match a longer request
    assert_eq!(
        text(s.dispatch("exactlyx".to_string(), 0)),
        "unknown request"
    );
    // a prefix command matches any string that starts with its name
    assert_eq!(text(s.dispatch("pre".to_string(), 0)), "prefix");
    assert_eq!(text(s.dispatch("prefix words".to_string(), 0)), "prefix");
    assert_eq!(text(s.dispatch("preXYZ".to_string(), 0)), "prefix");
}

#[test]
fn exact_matches_come_before_prefix_matches_and_prefixes_go_in_registration_order() {
    let env = Env::new("matching-order");
    let s = env.socket1();
    s.register_command(command("same", CommandMatch::Prefix, "prefix first"));
    s.register_command(command("same", CommandMatch::Exact, "exact second"));
    s.register_command(command("sam", CommandMatch::Prefix, "shorter prefix"));

    // the exact command wins although it was registered second
    assert_eq!(text(s.dispatch("same".to_string(), 0)), "exact second");
    // the prefixes are tried in the order of their registration
    assert_eq!(text(s.dispatch("same x".to_string(), 0)), "prefix first");
    assert_eq!(text(s.dispatch("sam".to_string(), 0)), "shorter prefix");
}

#[test]
fn registering_a_name_and_kind_twice_is_refused_and_unregistering_removes_it() {
    let env = Env::new("register");
    let s = env.socket1();
    let first = s.register_command(command("once", CommandMatch::Exact, "one"));
    assert!(first.valid());
    // the same name and kind: refused with a null pointer, the first stays
    assert!(
        !s.register_command(command("once", CommandMatch::Exact, "two"))
            .valid()
    );
    assert_eq!(text(s.dispatch("once".to_string(), 0)), "one");
    // the same name as a prefix is another command
    assert!(
        s.register_command(command("once", CommandMatch::Prefix, "three"))
            .valid()
    );

    s.unregister_command(&first);
    assert_eq!(text(s.dispatch("once".to_string(), 0)), "three");
}

#[test]
fn the_builtin_requests_are_registered_exactly_once() {
    let env = Env::new("builtins");
    let commands = env.socket1().commands.snapshot();
    let exact: Vec<String> = commands
        .iter()
        .filter(|c| c.match_ == CommandMatch::Exact)
        .map(|c| c.name.clone())
        .collect();
    let prefix: Vec<String> = commands
        .iter()
        .filter(|c| c.match_ == CommandMatch::Prefix)
        .map(|c| c.name.clone())
        .collect();

    // register_builtin_commands, in order: 23 exact, 16 prefix
    assert_eq!(
        exact,
        [
            "workspaces",
            "workspacerules",
            "activeworkspace",
            "clients",
            "kill",
            "activewindow",
            "layers",
            "version",
            "devices",
            "cursorpos",
            "binds",
            "globalshortcuts",
            "systeminfo",
            "animations",
            "rollinglog",
            "configerrors",
            "configsources",
            "configfiles",
            "locked",
            "descriptions",
            "submap",
            "status",
            "deprecated-config",
        ]
    );
    // the 17 core prefix names (`keyword` since the runtime layer), then three more (the longer `backgroundfreeze` first)
    assert_eq!(
        prefix,
        [
            "reloadshaders",
            "monitors",
            "reload",
            "plugin",
            "notify",
            "dismissnotify",
            "getprop",
            "seterror",
            "switchxkblayout",
            "output",
            "dispatch",
            "keyword",
            "setcursor",
            "getoption",
            "decorations",
            "eval",
            "repl",
            "kiosk",
            "backgroundfreeze",
            "background",
        ]
    );
    assert_eq!(commands.len(), 23 + 17 + 3);
}

#[test]
fn setprop_and_layouts_are_not_requests() {
    // they are answered `unknown request`; `keyword` is a request since the
    // runtime layer (tests/keyword.rs)
    let env = Env::new("not-registered");
    let s = env.socket1();
    for request in ["setprop x y z", "layouts"] {
        assert_eq!(text(s.dispatch(request.to_string(), 0)), "unknown request");
    }
    assert_ne!(
        text(s.dispatch("keyword a b".to_string(), 0)),
        "unknown request"
    );
}

#[test]
fn invoke_returns_the_text_and_refuses_a_deferred_reply() {
    let env = Env::new("invoke");
    let s = env.socket1();
    s.register_command(command("now", CommandMatch::Exact, "text"));
    s.register_command(Command {
        name: "later".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(|_: &Request| {
            Response::promise(Promise::<String>::make(|_| {}), ReplyMode::Close)
        }),
    });
    assert_eq!(s.invoke("now"), "text");
    assert_eq!(
        s.invoke("later"),
        "deferred response unavailable for in-process invocation"
    );
}

// ---------------------------------------------------------------------------
// the batch (dispatch_batch)
// ---------------------------------------------------------------------------

fn batch_env(name: &str) -> Env {
    let env = Env::new(name);
    let s = env.socket1();
    s.register_command(Command {
        name: "say".to_string(),
        match_: CommandMatch::Prefix,
        handler: Rc::new(|request: &Request| {
            Response::text(format!(
                "{}{}",
                if request.format == OutputFormat::Json {
                    "json:"
                } else {
                    "text:"
                },
                request.command
            ))
        }),
    });
    s.register_command(Command {
        name: "follow".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(|_: &Request| Response::text_with_mode("following", ReplyMode::Follow)),
    });
    env
}

#[test]
fn a_batch_joins_the_replies_with_three_newlines() {
    let env = batch_env("batch");
    let reply = text(
        env.socket1()
            .dispatch("[[BATCH]]say one;say two;say three".to_string(), 0),
    );
    assert_eq!(reply, "text:say one\n\n\ntext:say two\n\n\ntext:say three");
}

#[test]
fn every_piece_of_a_batch_has_its_own_flags_and_is_trimmed() {
    let env = batch_env("batch-flags");
    let reply = text(
        env.socket1()
            .dispatch("[[BATCH]]  j/say a ;  say b  ".to_string(), 0),
    );
    assert_eq!(reply, "json:say a\n\n\ntext:say b");
}

#[test]
fn a_batch_escapes_the_semicolon_and_the_backslash() {
    let env = batch_env("batch-escapes");
    let reply = text(
        env.socket1()
            .dispatch(r"[[BATCH]]say a\;b;say c\\d".to_string(), 0),
    );
    assert_eq!(reply, "text:say a;b\n\n\ntext:say c\\d");
}

#[test]
fn a_batch_keeps_a_backslash_that_escapes_nothing() {
    let env = batch_env("batch-bad-escape");
    let reply = text(env.socket1().dispatch(r"[[BATCH]]say a\x".to_string(), 0));
    assert_eq!(reply, "text:say a\\x");
    // a trailing backslash is kept too
    let reply = text(env.socket1().dispatch("[[BATCH]]say a\\".to_string(), 0));
    assert_eq!(reply, "text:say a\\");
}

#[test]
fn an_empty_batch_is_one_empty_command() {
    let env = batch_env("batch-empty");
    assert_eq!(
        text(env.socket1().dispatch("[[BATCH]]".to_string(), 0)),
        "unknown request"
    );
    // an empty piece between two semicolons is an unknown request too
    assert_eq!(
        text(
            env.socket1()
                .dispatch("[[BATCH]]say a;;say b".to_string(), 0)
        ),
        "text:say a\n\n\nunknown request\n\n\ntext:say b"
    );
}

#[test]
fn a_follow_mode_command_aborts_the_batch_after_the_earlier_ones_ran() {
    let env = batch_env("batch-follow");
    let ran: Rc<RefCell<Vec<String>>> = Rc::default();
    let sink = ran.clone();
    env.socket1().register_command(Command {
        name: "mark".to_string(),
        match_: CommandMatch::Prefix,
        handler: Rc::new(move |request: &Request| {
            sink.borrow_mut().push(request.command.clone());
            Response::text("marked")
        }),
    });
    let reply = text(
        env.socket1()
            .dispatch("[[BATCH]]mark 1;follow;mark 2".to_string(), 0),
    );
    assert_eq!(reply, "follow mode is unavailable in batch requests");
    // the command before the follow command ran, the one after did not
    assert_eq!(*ran.borrow(), ["mark 1"]);
}

#[test]
fn a_batch_with_a_deferred_reply_resolves_with_all_the_replies() {
    let env = batch_env("batch-deferred");
    let resolver: Rc<RefCell<Option<Sp<PromiseResolver<String>>>>> = Rc::default();
    let slot = resolver.clone();
    env.socket1().register_command(Command {
        name: "slow".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(move |_: &Request| {
            let slot = slot.clone();
            Response::promise(
                Promise::<String>::make(move |r| *slot.borrow_mut() = Some(r)),
                ReplyMode::Close,
            )
        }),
    });
    let response = env
        .socket1()
        .dispatch("[[BATCH]]say a;slow;say b".to_string(), 0);
    let ResponseResult::Promise(promise) = response.result else {
        panic!("the batch is deferred while one command is");
    };
    let result: Rc<RefCell<Option<String>>> = Rc::default();
    let sink = result.clone();
    promise.then(move |r| {
        *sink.borrow_mut() = Some(if r.has_error() { r.error() } else { r.result() });
    });
    assert!(result.borrow().is_none(), "not resolved yet");
    resolver
        .borrow()
        .as_ref()
        .expect("the slow command ran")
        .resolve("done".to_string());
    assert_eq!(
        result.borrow().as_deref(),
        Some("text:say a\n\n\ndone\n\n\ntext:say b")
    );
}

#[test]
fn a_rejected_piece_of_a_deferred_batch_is_its_error_text() {
    let env = batch_env("batch-rejected");
    env.socket1().register_command(Command {
        name: "bad".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(|_: &Request| {
            Response::promise(
                Promise::<String>::make(|r| r.reject("it failed")),
                ReplyMode::Close,
            )
        }),
    });
    let response = env.socket1().dispatch("[[BATCH]]bad;say x".to_string(), 0);
    let ResponseResult::Promise(promise) = response.result else {
        panic!("deferred");
    };
    let result: Rc<RefCell<Option<String>>> = Rc::default();
    let sink = result.clone();
    promise.then(move |r| *sink.borrow_mut() = Some(r.result()));
    assert_eq!(
        result.borrow().as_deref(),
        Some("it failed\n\n\ntext:say x")
    );
}

// ---------------------------------------------------------------------------
// the transport (the unix socket)
// ---------------------------------------------------------------------------

#[test]
fn the_socket_is_bound_in_the_instance_directory_and_removed_with_the_socket() {
    let env = Env::new("path");
    assert!(env.socket_path().exists());
    sock().reset();
    assert!(!env.socket_path().exists(), "the destructor unlinks it");
}

#[test]
fn a_request_gets_its_reply_and_the_connection_closes() {
    let env = batch_env("transport-reply");
    assert_eq!(env.request(b"say hello"), "text:say hello");
    assert_eq!(env.request(b"j/say hello"), "json:say hello");
    assert_eq!(env.request(b"nonsense"), "unknown request");
}

#[test]
fn a_client_that_shuts_down_its_writing_end_is_served() {
    // EOF after data is accepted (only an empty input is closed on EOF)
    let env = batch_env("transport-eof");
    let mut client = UnixStream::connect(env.socket_path()).expect("connect");
    client.set_nonblocking(true).expect("nonblocking");
    client.write_all(b"say eof").expect("write");
    client
        .shutdown(std::net::Shutdown::Write)
        .expect("shutdown");
    assert_eq!(
        env.read_all(&mut client, Duration::from_secs(5)).as_deref(),
        Some("text:say eof")
    );
}

#[test]
fn a_connection_that_closes_without_data_is_dropped_quietly() {
    let env = batch_env("transport-empty");
    {
        let _client = UnixStream::connect(env.socket_path()).expect("connect");
    }
    for _ in 0..10 {
        env.pump();
    }
    // the socket still serves
    assert_eq!(env.request(b"say after"), "text:say after");
}

#[test]
fn a_request_over_one_mebibyte_is_dropped_without_a_reply() {
    // `read_request` reads until the socket would block and gives up (the peer is
    // removed, no reply) when more than REQUEST_LIMIT bytes are in. A socket never holds that
    // much at once (its buffer is a few hundred KiB), so the peer reads a regular file here,
    // which has all its bytes ready and never blocks.
    let _env = Env::new("transport-limit");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ipc-s1-limit-files");
    std::fs::create_dir_all(&dir).expect("directory");

    let read = |name: &str, size: usize| -> (bool, usize) {
        let path = dir.join(name);
        std::fs::write(&path, vec![b'a'; size]).expect("request file");
        let fd = std::os::fd::OwnedFd::from(std::fs::File::open(&path).expect("open"));
        let peer = UnixPeer::new(fd, 0, Wp::default());
        let mut request = String::new();
        let kept = peer.read_request(&mut request);
        (kept, request.len())
    };

    // exactly the limit is a request
    assert_eq!(read("exact", 1024 * 1024), (true, 1024 * 1024));
    // one byte more is not: the peer is dropped
    assert!(!read("over", 1024 * 1024 + 1).0);
    // an empty input at EOF closes the peer as well
    assert!(!read("empty", 0).0);
}

#[test]
fn a_silent_connection_is_closed_after_five_seconds() {
    let env = batch_env("transport-timeout");
    let mut client = UnixStream::connect(env.socket_path()).expect("connect");
    client.set_nonblocking(true).expect("nonblocking");

    // not yet after 4 seconds
    let start = Instant::now();
    let mut buffer = [0u8; 8];
    while start.elapsed() < Duration::from_millis(4000) {
        env.pump();
        match client.read(&mut buffer) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            other => panic!("the connection ended early: {other:?}"),
        }
    }

    // then it is closed (EOF)
    let mut eof = false;
    while start.elapsed() < Duration::from_secs(7) {
        env.pump();
        match client.read(&mut buffer) {
            Ok(0) => {
                eof = true;
                break;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => {
                eof = true;
                break;
            }
            Ok(_) => panic!("unexpected data"),
        }
    }
    assert!(eof, "the silent connection was closed");
    assert!(
        start.elapsed() >= Duration::from_millis(4900),
        "not before the five seconds ({:?})",
        start.elapsed()
    );
}

#[test]
fn several_clients_are_served_one_after_the_other() {
    let env = batch_env("transport-several");
    let mut clients: Vec<UnixStream> = (0..5)
        .map(|i| {
            let mut c = UnixStream::connect(env.socket_path()).expect("connect");
            c.set_nonblocking(true).expect("nonblocking");
            c.write_all(format!("say {i}").as_bytes()).expect("write");
            c
        })
        .collect();
    for (i, client) in clients.iter_mut().enumerate() {
        assert_eq!(
            env.read_all(client, Duration::from_secs(5)).as_deref(),
            Some(format!("text:say {i}").as_str())
        );
    }
}

#[test]
fn a_deferred_reply_is_written_when_the_promise_resolves() {
    let env = batch_env("transport-deferred");
    let resolver: Rc<RefCell<Option<Sp<PromiseResolver<String>>>>> = Rc::default();
    let slot = resolver.clone();
    env.socket1().register_command(Command {
        name: "slow".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(move |_: &Request| {
            let slot = slot.clone();
            Response::promise(
                Promise::<String>::make(move |r| *slot.borrow_mut() = Some(r)),
                ReplyMode::Close,
            )
        }),
    });
    let mut client = UnixStream::connect(env.socket_path()).expect("connect");
    client.set_nonblocking(true).expect("nonblocking");
    client.write_all(b"slow").expect("write");

    // nothing arrives while the promise is open (and the 5 s timer is gone: the request was read)
    let start = Instant::now();
    let mut buffer = [0u8; 64];
    while start.elapsed() < Duration::from_millis(300) {
        env.pump();
        match client.read(&mut buffer) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            other => panic!("unexpected: {other:?}"),
        }
    }
    resolver
        .borrow()
        .as_ref()
        .expect("the command ran")
        .resolve("late".to_string());
    assert_eq!(
        env.read_all(&mut client, Duration::from_secs(5)).as_deref(),
        Some("late")
    );
}

#[test]
fn a_rejected_promise_is_written_as_its_error() {
    let env = batch_env("transport-rejected");
    env.socket1().register_command(Command {
        name: "bad".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(|_: &Request| {
            Response::promise(
                Promise::<String>::make(|r| r.reject("no good")),
                ReplyMode::Close,
            )
        }),
    });
    assert_eq!(env.request(b"bad"), "no good");
}

#[test]
fn a_reply_larger_than_the_socket_buffer_is_written_in_full() {
    let env = Env::new("transport-large");
    let big: String = (0..800_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    let expected = big.clone();
    env.socket1().register_command(Command {
        name: "big".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(move |_: &Request| Response::text(big.clone())),
    });
    // read slowly: the server has to wait for the socket to become writable again
    let mut client = UnixStream::connect(env.socket_path()).expect("connect");
    client.set_nonblocking(true).expect("nonblocking");
    client.write_all(b"big").expect("write");
    let reply = env
        .read_all(&mut client, Duration::from_secs(10))
        .expect("the full reply");
    assert_eq!(reply.len(), expected.len());
    assert!(reply == expected);
}

/// The followed log is one process-wide queue per socket that every added line goes to: the follow tests run one at a time.
static FOLLOW: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn the_follow_mode_streams_the_log_after_the_reply() {
    let _serial = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
    let env = Env::new("follow");
    env.socket1().register_command(Command {
        name: "tail".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(|request: &Request| {
            Response::text_with_mode(
                "so far",
                if request.follow {
                    ReplyMode::Follow
                } else {
                    ReplyMode::Close
                },
            )
        }),
    });

    // without `f` the connection closes after the reply
    assert_eq!(env.request(b"tail"), "so far");

    let mut client = UnixStream::connect(env.socket_path()).expect("connect");
    client.set_nonblocking(true).expect("nonblocking");
    client.write_all(b"f/tail").expect("write");

    let mut got = Vec::new();
    let mut buffer = [0u8; 4096];
    let start = Instant::now();
    let mut added = false;
    while start.elapsed() < Duration::from_secs(5) {
        env.pump();
        match client.read(&mut buffer) {
            Ok(0) => panic!("the connection closed in follow mode"),
            Ok(n) => got.extend_from_slice(&buffer[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => panic!("read: {e}"),
        }
        let so_far = String::from_utf8_lossy(&got).into_owned();
        if !added && so_far.contains("started\n") {
            rolling_log_follow::add_log("a followed line");
            added = true;
        }
        if so_far.contains("a followed line\n") {
            break;
        }
    }
    let got = String::from_utf8_lossy(&got).into_owned();
    // the reply, the notice of the follow and the line, each line ending in a newline
    assert!(got.starts_with("so far"), "{got:?}");
    assert!(got.contains("[LOG] Following log to socket: "), "{got:?}");
    // other log lines may follow it: the compositor logs while it runs
    assert!(got.contains("a followed line\n"), "{got:?}");
}

#[test]
fn a_follower_with_more_than_64_kib_of_log_at_once_is_dropped() {
    let _serial = FOLLOW.lock().unwrap_or_else(|e| e.into_inner());
    let env = Env::new("follow-overflow");
    env.socket1().register_command(Command {
        name: "tail".to_string(),
        match_: CommandMatch::Exact,
        handler: Rc::new(|_: &Request| Response::text_with_mode("", ReplyMode::Follow)),
    });
    let mut client = UnixStream::connect(env.socket_path()).expect("connect");
    client.set_nonblocking(true).expect("nonblocking");
    client.write_all(b"tail").expect("write");

    let mut buffer = [0u8; 4096];
    let start = Instant::now();
    let mut got = Vec::new();
    while !String::from_utf8_lossy(&got).contains("started\n") {
        assert!(start.elapsed() < Duration::from_secs(5), "never following");
        env.pump();
        if let Ok(n) = client.read(&mut buffer) {
            got.extend_from_slice(&buffer[..n]);
        }
    }

    // FOLLOW_QUEUE_LIMIT: one 70 KiB line is more than the queue takes
    rolling_log_follow::add_log(&"x".repeat(70 * 1024));
    let mut closed = false;
    while start.elapsed() < Duration::from_secs(8) {
        env.pump();
        loop {
            match client.read(&mut buffer) {
                Ok(0) => {
                    closed = true;
                    break;
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    closed = true;
                    break;
                }
            }
        }
        if closed {
            break;
        }
    }
    assert!(closed, "the follower was dropped");
}
