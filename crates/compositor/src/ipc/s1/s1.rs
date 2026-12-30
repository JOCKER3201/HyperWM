// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
// The architect wrote the types, `register_command` and
// `unregister_command` (the registration API other units use: kiosk,
// hidden-windows); unit ipc writes the rest.
//
// `ResponseResult` (a string or a promise of one) is the result of a `Response`; a command's `handler` is `Rc<dyn Fn(&Request) -> Response>`; `IImplementation` is a trait with the socket's start (in `impl_.rs`, re-exported here).
// `Socket1::new` builds the socket and its commands; starting the transport needs the shared socket (the request handler captures it), so it happens in `create` right after `make_unique` (docs/CONVENTIONS.md section 1).
// A request handler reports errors as `Result`s and replies with the error text, and a panic is a crash as everywhere else in the compositor.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Up, make_shared, make_unique};
use hyperwm_utils::string::trim;

use crate::helpers::defer::promise::{Promise, PromiseResolver};
use crate::ipc::s1::commands::{refresh_state, register_builtin_commands};
use crate::ipc::s1::unix::UnixImpl;
use crate::log;

pub use crate::ipc::s1::impl_::{IImplementation, RequestHandler};

const BATCH_TOKEN: &str = "[[BATCH]]";
const BATCH_DELIMITER: &str = "\n\n\n";

/// The output format.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputFormat {
    /// The text format.
    #[default]
    Normal = 0,
    /// The JSON format.
    Json,
}

/// The command match.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandMatch {
    /// The request must equal the command's name.
    #[default]
    Exact = 0,
    /// The request has to start with the command's name.
    Prefix,
}

/// The reply mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplyMode {
    /// Closes the connection after the reply.
    #[default]
    Close = 0,
    /// Keeps the connection open and follows the log.
    Follow,
}

/// The request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// The request without its flags.
    pub command: String,
    pub format: OutputFormat,
    pub refresh: bool,
    pub all: bool,
    pub include_config: bool,
    pub follow: bool,
    /// The peer's process id (0 when unknown).
    pub pid: i32,
}

/// The response result.
pub enum ResponseResult {
    /// A reply ready now.
    Text(String),
    /// A reply that comes later.
    Promise(Sp<Promise<String>>),
}

/// The response.
pub struct Response {
    pub result: ResponseResult,
    pub mode: ReplyMode,
}

impl Default for Response {
    /// An empty reply.
    fn default() -> Self {
        Response::text("")
    }
}

impl Response {
    pub fn text(response: impl Into<String>) -> Response {
        Response {
            result: ResponseResult::Text(response.into()),
            mode: ReplyMode::Close,
        }
    }

    pub fn text_with_mode(response: impl Into<String>, mode: ReplyMode) -> Response {
        Response {
            result: ResponseResult::Text(response.into()),
            mode,
        }
    }

    pub fn promise(promise: Sp<Promise<String>>, mode: ReplyMode) -> Response {
        Response {
            result: ResponseResult::Promise(promise),
            mode,
        }
    }
}

/// The command handler.
pub type CommandHandler = Rc<dyn Fn(&Request) -> Response>;

/// The command.
pub struct Command {
    pub name: String,
    pub match_: CommandMatch,
    pub handler: CommandHandler,
}

impl Object for Command {}

/// The socket1.
#[derive(Default)]
pub struct Socket1 {
    pub commands: Mut<Vec<Sp<Command>>>,
    pub impl_: Mut<Option<Box<dyn IImplementation>>>,
}

impl Object for Socket1 {}

/// What an aggregated batch reply waits for.
struct BatchState {
    replies: Mut<Vec<String>>,
    remaining: Cell<usize>,
    resolver: Sp<PromiseResolver<String>>,
}

impl Object for BatchState {}

fn join_batch_replies(replies: &[String]) -> String {
    replies.join(BATCH_DELIMITER)
}

impl Socket1 {
    /// Creates the socket and registers the built-in commands
    /// (`commands::register_builtin_commands`); the transport is started by
    /// `create`.
    pub fn new() -> Socket1 {
        let socket = Socket1::default();
        register_builtin_commands(&socket);
        socket
    }

    /// Creates the socket with its transport started.
    pub fn create() -> Up<Socket1> {
        let socket = make_unique(Socket1::new());
        let this = socket.downgrade();
        let transport = UnixImpl::new();
        // the request handler captures the shared socket, which exists only now (docs/CONVENTIONS.md section 1).
        transport.start(Box::new(move |request, pid| match this.try_pin() {
            Some(socket) => socket.dispatch(request, pid),
            None => Response::default(),
        }));
        socket.impl_.set(Some(Box::new(transport)));
        socket
    }

    fn parse_request(&self, request: String, pid: i32) -> Request {
        let mut parsed = Request {
            command: request,
            pid,
            ..Request::default()
        };

        if !parsed.command.contains('/') {
            return parsed;
        }

        let mut separator = 0usize;
        for character in parsed.command.bytes() {
            if character == b'/' {
                break;
            }

            if character == b' ' {
                separator = parsed.command.len();
                break;
            }

            separator += 1;

            match character {
                b'j' => parsed.format = OutputFormat::Json,
                b'r' => parsed.refresh = true,
                b'a' => parsed.all = true,
                b'c' => parsed.include_config = true,
                b'f' => parsed.follow = true,
                _ => {}
            }
        }

        if separator < parsed.command.len() {
            // the byte at `separator` is the '/' (ASCII), so the next index is a char boundary
            parsed.command = parsed.command[separator + 1..].to_string();
        }

        parsed
    }

    fn dispatch_single(&self, request: String, pid: i32) -> Response {
        let parsed = self.parse_request(request, pid);

        let commands = self.commands.snapshot();
        let mut matched: Sp<Command> = Sp::null();

        for command in &commands {
            if command.match_ == CommandMatch::Exact && command.name == parsed.command {
                matched = command.clone();
                break;
            }
        }

        if matched.is_null() {
            for command in &commands {
                if command.match_ == CommandMatch::Prefix
                    && parsed.command.starts_with(command.name.as_str())
                {
                    matched = command.clone();
                    break;
                }
            }
        }

        if matched.is_null() {
            return Response::text("unknown request");
        }

        let handler = matched.handler.clone();
        let response = handler(&parsed);

        if parsed.refresh {
            refresh_state();
        }

        response
    }

    fn dispatch_batch(&self, request: String, pid: i32) -> Response {
        let request = &request.as_bytes()[BATCH_TOKEN.len()..];

        let mut commands: Vec<String> = Vec::new();
        let mut parsed_command: Vec<u8> = Vec::new();

        let mut i = 0usize;
        while i <= request.len() {
            let at_end = i == request.len();
            if at_end || request[i] == b';' {
                let text = String::from_utf8_lossy(&parsed_command).into_owned();
                commands.push(trim(&text).to_string());
                parsed_command.clear();
                i += 1;
                continue;
            }

            if request[i] == b'\\' {
                if matches!(request.get(i + 1), Some(b'\\' | b';')) {
                    i += 1;
                } else {
                    log!(
                        Err,
                        "Malformed socket1 request: invalid escape sequence {} at position {}, using it verbatim",
                        String::from_utf8_lossy(&request[i..(i + 2).min(request.len())]),
                        i
                    );
                }
            }
            parsed_command.push(request[i]);
            i += 1;
        }

        let mut responses: Vec<Response> = Vec::with_capacity(commands.len());

        let mut has_deferred = false;
        for command in commands {
            let response = self.dispatch_single(command, pid);
            if response.mode == ReplyMode::Follow {
                return Response::text("follow mode is unavailable in batch requests");
            }

            has_deferred |= matches!(response.result, ResponseResult::Promise(_));
            responses.push(response);
        }

        if !has_deferred {
            let replies: Vec<String> = responses
                .into_iter()
                .map(|response| match response.result {
                    ResponseResult::Text(text) => text,
                    ResponseResult::Promise(_) => String::new(),
                })
                .collect();
            return Response::text(join_batch_replies(&replies));
        }

        let aggregate = Promise::<String>::make(move |resolver| {
            let remaining = responses
                .iter()
                .filter(|response| matches!(response.result, ResponseResult::Promise(_)))
                .count();
            let state = make_shared(BatchState {
                replies: Mut::new(vec![String::new(); responses.len()]),
                remaining: Cell::new(remaining),
                resolver,
            });

            // the text replies are stored before any promise is subscribed to, so a promise that is already settled cannot resolve the batch before the replies after it are in.
            let mut promises = Vec::new();
            for (i, response) in responses.into_iter().enumerate() {
                match response.result {
                    ResponseResult::Text(text) => state.replies.borrow_mut()[i] = text,
                    ResponseResult::Promise(promise) => promises.push((i, promise)),
                }
            }

            for (i, promise) in promises {
                let state = state.clone();
                promise.then(move |result| {
                    let reply = if result.has_error() {
                        result.error()
                    } else {
                        result.result()
                    };
                    state.replies.borrow_mut()[i] = reply;

                    state.remaining.set(state.remaining.get() - 1);
                    if state.remaining.get() == 0 {
                        let replies = state.replies.snapshot();
                        state.resolver.resolve(join_batch_replies(&replies));
                    }
                });
            }
        });

        Response::promise(aggregate, ReplyMode::Close)
    }

    pub fn dispatch(&self, request: String, pid: i32) -> Response {
        if request.starts_with(BATCH_TOKEN) {
            return self.dispatch_batch(request, pid);
        }

        self.dispatch_single(request, pid)
    }

    /// Dispatches a request and waits for the reply (for callers in
    /// the compositor).
    pub fn invoke(&self, request: &str) -> String {
        let response = self.dispatch(request.to_string(), 0);
        match response.result {
            ResponseResult::Promise(_) => {
                "deferred response unavailable for in-process invocation".to_string()
            }
            ResponseResult::Text(text) => text,
        }
    }

    /// Adds a command; the returned pointer
    /// unregisters it. A second command of the same name and kind is refused
    /// (a null pointer).
    pub fn register_command(&self, command: Command) -> Sp<Command> {
        let duplicate = self.commands.any(|registered| {
            registered.name == command.name && registered.match_ == command.match_
        });
        if duplicate {
            return Sp::null();
        }

        let command = make_shared(command);
        self.commands.push(command.clone());
        command
    }

    pub fn unregister_command(&self, command: &Sp<Command>) {
        self.commands.erase_if(|c| c.addr() == command.addr());
    }
}

pub fn version(format: OutputFormat) -> String {
    crate::helpers::system_info::get_version(format)
}

pub fn system_info(format: OutputFormat, include_config: bool) -> String {
    let _ = format;
    let mut result = crate::helpers::system_info::get_system_info();

    if include_config {
        result += "\n\n======Config-Start======\n";
        if let Some(mgr) = crate::config::config_manager::mgr() {
            result += &mgr.get_config_string();
        }
        result += "\n======Config-End========\n";
    }

    result
}

global!(static SOCKET1: Socket1);

/// The global request socket: set by the compositor's startup (unit ipc).
pub fn sock() -> &'static Global<Socket1> {
    &SOCKET1
}
