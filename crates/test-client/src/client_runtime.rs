// HyperWM test support. Copied from
// crates/protocols/tests/support/client_runtime.rs (protocol-bindings) so that
// every crate's protocol tests share one runtime; that copy stays for the
// protocols crate's own tests.
//
// A minimal, synchronous client runtime that the generated client code
// (`<OUT_DIR>/client/*.rs`) is compiled against until hyperwm-wayland-client
// exists. It implements exactly the surface that the scanner documents for the
// client side (docs/API.md, section 9; crates/scanner/src/lib.rs): `Args`,
// `Proxy`, `proxy::{HandlerSlot, ProxyBase, ProxyWrapper}`, and the wire types
// re-exported from hyperwm-wayland-server. The wire encoding is libwayland's
// (connection.c): 32-bit native-endian words, strings and arrays padded to
// 4 bytes, fds over SCM_RIGHTS. One test thread drives both ends, so the
// socket is non-blocking and `read_events` handles what is available.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, IoSlice, IoSliceMut};
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};

use hyperwm_utils::memory::{Mut, Object, Wp};
pub use hyperwm_wayland_server::{ArgKind, Fixed, Interface, Message, RawArgument};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};

/// Most fds one message of the core protocols carries.
const MAX_FDS: usize = 28;

type Dispatcher = Rc<dyn Fn(u16, Args)>;

struct Entry {
    interface: &'static Interface,
    version: u32,
    dispatcher: Option<Dispatcher>,
}

struct Inner {
    socket: UnixStream,
    objects: RefCell<HashMap<u32, Entry>>,
    next_id: Cell<u32>,
    input: RefCell<Vec<u8>>,
    fds_in: RefCell<VecDeque<OwnedFd>>,
    error: RefCell<Option<(u32, u32, String)>>,
    write_error: RefCell<Option<io::Error>>,
}

/// The client end of one connection (`wl_display*` of libwayland-client).
#[derive(Clone)]
pub struct Connection(Rc<Inner>);

impl Connection {
    /// `wl_display_connect_to_fd`: object 1 is the `wl_display`.
    pub fn connect_to_fd(fd: OwnedFd) -> Connection {
        let socket = UnixStream::from(fd);
        socket.set_nonblocking(true).expect("set_nonblocking");
        let mut objects = HashMap::new();
        objects.insert(
            1,
            Entry {
                interface: &hyperwm_wayland_server::protocol::WL_DISPLAY_INTERFACE,
                version: 1,
                dispatcher: None,
            },
        );
        Connection(Rc::new(Inner {
            socket,
            objects: RefCell::new(objects),
            next_id: Cell::new(2),
            input: RefCell::new(Vec::new()),
            fds_in: RefCell::new(VecDeque::new()),
            error: RefCell::new(None),
            write_error: RefCell::new(None),
        }))
    }

    /// The `wl_display` proxy (id 1).
    pub fn display(&self) -> Proxy {
        Proxy {
            id: 1,
            interface: &hyperwm_wayland_server::protocol::WL_DISPLAY_INTERFACE,
            version: 1,
            conn: Rc::downgrade(&self.0),
        }
    }

    /// The last `wl_display.error` received: (object id, code, message).
    pub fn protocol_error(&self) -> Option<(u32, u32, String)> {
        self.0.error.borrow().clone()
    }

    /// The error of the last failed write, if any (`wl_display_get_error`).
    pub fn write_error(&self) -> Option<io::ErrorKind> {
        self.0.write_error.borrow().as_ref().map(io::Error::kind)
    }

    /// Whether the client still knows the object id (not yet released by
    /// `wl_display.delete_id`).
    pub fn knows_id(&self, id: u32) -> bool {
        self.0.objects.borrow().contains_key(&id)
    }

    /// Reads everything the server has sent so far and dispatches every
    /// complete message (`wl_display_dispatch_pending` after a read). Returns
    /// the number of messages handled; an error if the server hung up.
    pub fn read_events(&self) -> io::Result<usize> {
        let hangup = self.0.read()?;
        let mut handled = 0;
        while let Some((id, opcode, body)) = self.0.next_message() {
            self.0.handle(id, opcode, &body);
            handled += 1;
        }
        if hangup {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(handled)
    }
}

impl Inner {
    /// Reads what is available; `Ok(true)` when the server hung up (the
    /// bytes read before that are still dispatched, so a final
    /// `wl_display.error` is seen).
    fn read(&self) -> io::Result<bool> {
        loop {
            let mut buf = [0u8; 4096];
            let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let msg = match rustix::net::recvmsg(
                &self.socket,
                &mut [IoSliceMut::new(&mut buf)],
                &mut control,
                RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT,
            ) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(rustix::io::Errno::AGAIN) => return Ok(false),
                Err(e) => return Err(e.into()),
                Ok(m) => m,
            };
            for cmsg in control.drain() {
                if let RecvAncillaryMessage::ScmRights(fds) = cmsg {
                    self.fds_in.borrow_mut().extend(fds);
                }
            }
            if msg.bytes == 0 {
                return Ok(true);
            }
            self.input.borrow_mut().extend_from_slice(&buf[..msg.bytes]);
        }
    }

    fn next_message(&self) -> Option<(u32, u16, Vec<u8>)> {
        let mut input = self.input.borrow_mut();
        if input.len() < 8 {
            return None;
        }
        let id = word(&input, 0);
        let size_opcode = word(&input, 4);
        let size = (size_opcode >> 16) as usize;
        assert!(size >= 8, "malformed event header");
        if input.len() < size {
            return None;
        }
        let body = input[8..size].to_vec();
        input.drain(..size);
        Some((id, (size_opcode & 0xffff) as u16, body))
    }

    fn handle(self: &Rc<Self>, id: u32, opcode: u16, body: &[u8]) {
        let Some((interface, version, dispatcher)) = self
            .objects
            .borrow()
            .get(&id)
            .map(|e| (e.interface, e.version, e.dispatcher.clone()))
        else {
            return;
        };
        let message = &interface.events[opcode as usize];
        let mut args = self.demarshal(message, version, body);
        if id == 1 {
            match (opcode, args.0.make_contiguous()) {
                // wl_display.delete_id is consumed by the runtime itself.
                (1, [Argument::Uint(deleted)]) => {
                    self.objects.borrow_mut().remove(deleted);
                    return;
                }
                (
                    0,
                    [
                        Argument::Object(object),
                        Argument::Uint(code),
                        Argument::Str(msg),
                    ],
                ) => {
                    let object = object.as_ref().map_or(0, |p| p.id);
                    *self.error.borrow_mut() =
                        Some((object, *code, msg.clone().unwrap_or_default()));
                }
                _ => {}
            }
        }
        if let Some(dispatcher) = dispatcher {
            dispatcher(opcode, args);
        }
    }

    fn demarshal(self: &Rc<Self>, message: &Message, version: u32, body: &[u8]) -> Args {
        let mut pos = 0usize;
        let mut next = || {
            let w = word(body, pos);
            pos += 4;
            w
        };
        let mut args = VecDeque::new();
        let mut bytes = Vec::new();
        for spec in message.args() {
            let arg = match spec.kind {
                ArgKind::Int => Argument::Int(next() as i32),
                ArgKind::Uint => Argument::Uint(next()),
                ArgKind::Fixed => Argument::Fixed(Fixed(next() as i32)),
                ArgKind::Object => {
                    let id = next();
                    Argument::Object(self.proxy_for(id))
                }
                ArgKind::NewId => {
                    let id = next();
                    let interface = spec
                        .interface
                        .expect("server-created object without interface");
                    self.objects.borrow_mut().insert(
                        id,
                        Entry {
                            interface,
                            version,
                            dispatcher: None,
                        },
                    );
                    Argument::NewId(self.proxy_for(id))
                }
                ArgKind::Str | ArgKind::Array => {
                    let len = next() as usize;
                    bytes.clear();
                    for _ in 0..len.div_ceil(4) {
                        bytes.extend_from_slice(&next().to_ne_bytes());
                    }
                    bytes.truncate(len);
                    if spec.kind == ArgKind::Array {
                        Argument::Array(bytes.clone())
                    } else if len == 0 {
                        Argument::Str(None)
                    } else {
                        Argument::Str(Some(
                            String::from_utf8_lossy(&bytes[..len - 1]).into_owned(),
                        ))
                    }
                }
                ArgKind::Fd => Argument::Fd(
                    self.fds_in
                        .borrow_mut()
                        .pop_front()
                        .expect("event fd missing"),
                ),
            };
            args.push_back(arg);
        }
        Args(args)
    }

    fn proxy_for(self: &Rc<Self>, id: u32) -> Option<Proxy> {
        let objects = self.objects.borrow();
        let entry = objects.get(&id)?;
        Some(Proxy {
            id,
            interface: entry.interface,
            version: entry.version,
            conn: Rc::downgrade(self),
        })
    }

    fn marshal(&self, id: u32, opcode: u16, message: &Message, args: &[RawArgument]) {
        let mut body: Vec<u8> = Vec::new();
        let mut fds: Vec<BorrowedFd<'_>> = Vec::new();
        let push_bytes = |body: &mut Vec<u8>, data: &[u8]| {
            body.extend_from_slice(data);
            body.resize(body.len().next_multiple_of(4), 0);
        };
        for arg in args {
            match arg {
                RawArgument::Int(v) => body.extend_from_slice(&v.to_ne_bytes()),
                RawArgument::Uint(v) | RawArgument::Object(v) | RawArgument::NewId(v) => {
                    body.extend_from_slice(&v.to_ne_bytes())
                }
                RawArgument::Fixed(f) => body.extend_from_slice(&f.0.to_ne_bytes()),
                RawArgument::Str(None) => body.extend_from_slice(&0u32.to_ne_bytes()),
                RawArgument::Str(Some(s)) => {
                    body.extend_from_slice(&(s.len() as u32 + 1).to_ne_bytes());
                    let mut data = s.as_bytes().to_vec();
                    data.push(0);
                    push_bytes(&mut body, &data);
                }
                RawArgument::Array(a) => {
                    body.extend_from_slice(&(a.len() as u32).to_ne_bytes());
                    push_bytes(&mut body, a);
                }
                // SAFETY: the generated sender took the fd as a `BorrowedFd`
                // that outlives this call, and `marshal` sends it before it
                // returns.
                RawArgument::Fd(fd) => fds.push(unsafe { BorrowedFd::borrow_raw(*fd) }),
            }
        }
        assert_eq!(
            args.len(),
            message.arg_count(),
            "argument count of {}",
            message.name
        );
        let mut buf = Vec::with_capacity(8 + body.len());
        buf.extend_from_slice(&id.to_ne_bytes());
        buf.extend_from_slice(&((((8 + body.len()) as u32) << 16) | opcode as u32).to_ne_bytes());
        buf.extend_from_slice(&body);

        let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !fds.is_empty() {
            assert!(
                control.push(SendAncillaryMessage::ScmRights(&fds)),
                "too many fds"
            );
        }
        // As libwayland-client, a failed write leaves the connection in an
        // error state instead of failing the caller (destructors send too).
        match rustix::net::sendmsg(
            &self.socket,
            &[IoSlice::new(&buf)],
            &mut control,
            SendFlags::NOSIGNAL,
        ) {
            Ok(sent) => assert_eq!(sent, buf.len(), "short write"),
            Err(e) => *self.write_error.borrow_mut() = Some(e.into()),
        }
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes(bytes[at..at + 4].try_into().expect("truncated message"))
}

/// A client-side object (`wl_proxy*`).
#[derive(Clone)]
pub struct Proxy {
    id: u32,
    interface: &'static Interface,
    version: u32,
    conn: Weak<Inner>,
}

impl Proxy {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn interface(&self) -> &'static Interface {
        self.interface
    }

    fn conn(&self) -> Rc<Inner> {
        self.conn.upgrade().expect("connection gone")
    }
}

impl PartialEq for Proxy {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && Weak::ptr_eq(&self.conn, &other.conn)
    }
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.interface.name, self.id)
    }
}

/// A decoded event argument.
pub enum Argument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(Option<Proxy>),
    NewId(Option<Proxy>),
    Array(Vec<u8>),
    Fd(OwnedFd),
}

/// Typed extraction for generated event dispatch; each accessor panics on a
/// kind mismatch, because the runtime decoded the message by its signature.
pub struct Args(VecDeque<Argument>);

macro_rules! accessor {
    ($name:ident, $variant:ident, $ty:ty) => {
        pub fn $name(&mut self) -> $ty {
            match self.0.pop_front() {
                Some(Argument::$variant(v)) => v,
                _ => panic!(concat!(
                    "argument kind mismatch: expected ",
                    stringify!($variant)
                )),
            }
        }
    };
}

impl Args {
    accessor!(int, Int, i32);
    accessor!(uint, Uint, u32);
    accessor!(fixed, Fixed, Fixed);
    accessor!(string, Str, Option<String>);
    accessor!(object, Object, Option<Proxy>);
    accessor!(new_id, NewId, Option<Proxy>);
    accessor!(array, Array, Vec<u8>);
    accessor!(fd, Fd, OwnedFd);
}

pub mod proxy {
    use super::*;

    pub type HandlerSlot<F> = Mut<Option<Rc<F>>>;

    pub trait ProxyWrapper: Object + Sized + 'static {
        const INTERFACE: &'static Interface;
        fn base(&self) -> &ProxyBase<Self>;
        fn dispatch(&self, opcode: u16, args: Args);
    }

    /// Plays the role of `WrapperBase` for generated client wrappers.
    pub struct ProxyBase<W: ProxyWrapper> {
        proxy: Proxy,
        destroyed: Cell<bool>,
        data: Mut<Option<Rc<dyn Any>>>,
        wrapper: PhantomData<fn() -> W>,
    }

    impl<W: ProxyWrapper> ProxyBase<W> {
        /// Installs the event dispatcher; it holds only a `Wp` and pins the
        /// wrapper for the call, as the server-side `WrapperBase` does.
        pub fn new(this: &Wp<W>, proxy: Proxy) -> Self {
            let weak = this.clone();
            let dispatcher: Dispatcher = Rc::new(move |opcode, args| {
                if let Some(w) = weak.try_pin() {
                    w.dispatch(opcode, args);
                }
            });
            if let Some(entry) = proxy.conn().objects.borrow_mut().get_mut(&proxy.id) {
                entry.interface = W::INTERFACE;
                entry.dispatcher = Some(dispatcher);
            }
            ProxyBase {
                proxy,
                destroyed: Cell::new(false),
                data: Mut::default(),
                wrapper: PhantomData,
            }
        }

        fn message(&self, opcode: u16) -> &'static Message {
            &W::INTERFACE.requests[opcode as usize]
        }

        /// Sends a request. Nothing is sent on a destroyed proxy or a closed
        /// connection (wrappers dropped after the connection must not
        /// panic). A request newer than the proxy's version is sent as it is,
        /// so tests can check the server's validation.
        pub fn send(&self, opcode: u16, args: Vec<RawArgument>) {
            if self.destroyed.get() {
                return;
            }
            let message = self.message(opcode);
            let Some(conn) = self.proxy.conn.upgrade() else {
                return;
            };
            conn.marshal(self.proxy.id, opcode, message, &args);
        }

        /// A destructor request: sent, then the proxy is inert. The id stays
        /// reserved until the server's `delete_id`. A destructor request the
        /// proxy's version does not have yet (`wl_compositor.release` before
        /// version 7) is not sent; the proxy only becomes inert, as a
        /// wrapper's drop does for interfaces without a destructor request.
        pub fn send_destructor(&self, opcode: u16, args: Vec<RawArgument>) {
            if self.message(opcode).since() <= self.proxy.version {
                self.send(opcode, args);
            }
            self.destroy_proxy();
        }

        /// A request with a `new_id`: allocates the id, fills the `NewId(0)`
        /// placeholder and registers the new object.
        pub fn send_new(
            &self,
            opcode: u16,
            mut args: Vec<RawArgument>,
            new_interface: Option<&'static Interface>,
            version: Option<u32>,
        ) -> Option<Proxy> {
            if self.destroyed.get() {
                return None;
            }
            let conn = self.proxy.conn();
            let id = conn.next_id.get();
            conn.next_id.set(id + 1);
            for arg in &mut args {
                if let RawArgument::NewId(placeholder) = arg {
                    *placeholder = id;
                }
            }
            let interface = new_interface.expect("new_id without interface");
            let version = version.unwrap_or(self.proxy.version);
            conn.objects.borrow_mut().insert(
                id,
                Entry {
                    interface,
                    version,
                    dispatcher: None,
                },
            );
            conn.marshal(self.proxy.id, opcode, self.message(opcode), &args);
            Some(Proxy {
                id,
                interface,
                version,
                conn: Rc::downgrade(&conn),
            })
        }

        /// `wl_proxy_destroy`: no more events are dispatched to the wrapper.
        pub fn destroy_proxy(&self) {
            self.destroyed.set(true);
            if let Some(conn) = self.proxy.conn.upgrade()
                && let Some(entry) = conn.objects.borrow_mut().get_mut(&self.proxy.id)
            {
                entry.dispatcher = None;
            }
        }

        pub fn is_destroyed(&self) -> bool {
            self.destroyed.get()
        }

        pub fn proxy(&self) -> Option<Proxy> {
            (!self.destroyed.get()).then(|| self.proxy.clone())
        }

        pub fn version(&self) -> u32 {
            self.proxy.version
        }

        pub fn set_data<T: 'static>(&self, data: T) {
            self.data.set(Some(Rc::new(data)));
        }

        pub fn data<T: Clone + 'static>(&self) -> Option<T> {
            self.data.get().and_then(|d| d.downcast_ref::<T>().cloned())
        }
    }
}
