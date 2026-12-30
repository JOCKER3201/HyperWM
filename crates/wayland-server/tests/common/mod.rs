// HyperWM test support: a minimal hand-written
// Wayland client speaking the wire format over one end of a socketpair, and
// a hand-written `wl_surface`-like wrapper in exactly the shape the scanner
// generates (docs/API.md, section 8).

#![allow(dead_code, clippy::type_complexity)]

use std::collections::VecDeque;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

use hyperwm_utils::memory::{Mut, Object, Sp, make_shared_cyclic};
use hyperwm_wayland_server::protocol::WL_CALLBACK_INTERFACE;
use hyperwm_wayland_server::wrapper::{HandlerSlot, Wrapper, WrapperBase};
use hyperwm_wayland_server::{Args, Client, Display, Interface, Message, RawArgument, Resource};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};

/// One decoded event as the client sees it.
#[derive(Debug, Clone)]
pub struct Event {
    pub id: u32,
    pub opcode: u16,
    pub body: Vec<u8>,
}

impl Event {
    pub fn word(&self, i: usize) -> u32 {
        u32::from_ne_bytes(self.body[i * 4..i * 4 + 4].try_into().unwrap())
    }

    /// A string starting at word `i`; returns the string and the next word index.
    pub fn string(&self, i: usize) -> (Option<String>, usize) {
        let len = self.word(i) as usize;
        if len == 0 {
            return (None, i + 1);
        }
        let start = (i + 1) * 4;
        let s = String::from_utf8(self.body[start..start + len - 1].to_vec()).unwrap();
        (Some(s), i + 1 + len.div_ceil(4))
    }

    /// wl_display.error: (object id, code, message).
    pub fn as_error(&self) -> (u32, u32, String) {
        assert_eq!(
            (self.id, self.opcode),
            (1, 0),
            "not a wl_display.error: {self:?}"
        );
        let (msg, _) = self.string(2);
        (self.word(0), self.word(1), msg.unwrap())
    }
}

pub struct TestClient {
    pub sock: UnixStream,
    input: Vec<u8>,
    pub fds: VecDeque<OwnedFd>,
    pub next_id: u32,
}

pub fn encode(id: u32, opcode: u16, args: &[RawArgument]) -> (Vec<u8>, Vec<RawFd>) {
    let mut buf = Vec::new();
    buf.extend_from_slice(&id.to_ne_bytes());
    buf.extend_from_slice(&0u32.to_ne_bytes());
    let mut fds = Vec::new();
    for a in args {
        match a {
            RawArgument::Int(v) => buf.extend_from_slice(&v.to_ne_bytes()),
            RawArgument::Uint(v) | RawArgument::Object(v) | RawArgument::NewId(v) => {
                buf.extend_from_slice(&v.to_ne_bytes())
            }
            RawArgument::Fixed(v) => buf.extend_from_slice(&v.0.to_ne_bytes()),
            RawArgument::Str(None) => buf.extend_from_slice(&0u32.to_ne_bytes()),
            RawArgument::Str(Some(s)) => {
                buf.extend_from_slice(&((s.len() + 1) as u32).to_ne_bytes());
                buf.extend_from_slice(s.as_bytes());
                buf.push(0);
                while buf.len() % 4 != 0 {
                    buf.push(0);
                }
            }
            RawArgument::Array(v) => {
                buf.extend_from_slice(&(v.len() as u32).to_ne_bytes());
                buf.extend_from_slice(v);
                while buf.len() % 4 != 0 {
                    buf.push(0);
                }
            }
            RawArgument::Fd(fd) => fds.push(*fd),
        }
    }
    let size = buf.len() as u32;
    buf[4..8].copy_from_slice(&((size << 16) | opcode as u32).to_ne_bytes());
    (buf, fds)
}

impl TestClient {
    /// Creates a socketpair, hands one end to the display and keeps the other.
    pub fn connect(display: &Display) -> (TestClient, Client) {
        let (a, b) = UnixStream::pair().unwrap();
        let client = display.create_client(OwnedFd::from(b)).unwrap();
        a.set_nonblocking(true).unwrap();
        (
            TestClient {
                sock: a,
                input: Vec::new(),
                fds: VecDeque::new(),
                next_id: 2,
            },
            client,
        )
    }

    pub fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn send_raw(&mut self, bytes: &[u8], fds: &[RawFd]) {
        // SAFETY: the test keeps these fds open for the call.
        let borrowed: Vec<BorrowedFd<'_>> = fds
            .iter()
            .map(|f| unsafe { BorrowedFd::borrow_raw(*f) })
            .collect();
        let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(8))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !borrowed.is_empty() {
            assert!(control.push(SendAncillaryMessage::ScmRights(&borrowed)));
        }
        let n = rustix::net::sendmsg(
            &self.sock,
            &[IoSlice::new(bytes)],
            &mut control,
            SendFlags::NOSIGNAL,
        )
        .unwrap();
        assert_eq!(n, bytes.len());
    }

    pub fn send(&mut self, id: u32, opcode: u16, args: &[RawArgument]) {
        let (bytes, fds) = encode(id, opcode, args);
        self.send_raw(&bytes, &fds);
    }

    /// Reads whatever is available; returns false on EOF.
    pub fn read(&mut self) -> bool {
        loop {
            let mut buf = [0u8; 4096];
            let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(28))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            match rustix::net::recvmsg(
                &self.sock,
                &mut [IoSliceMut::new(&mut buf)],
                &mut control,
                RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT,
            ) {
                Ok(m) => {
                    for c in control.drain() {
                        if let RecvAncillaryMessage::ScmRights(fds) = c {
                            self.fds.extend(fds);
                        }
                    }
                    if m.bytes == 0 {
                        return false;
                    }
                    self.input.extend_from_slice(&buf[..m.bytes]);
                }
                Err(rustix::io::Errno::AGAIN) => return true,
                Err(e) => panic!("recvmsg: {e}"),
            }
        }
    }

    /// Decodes all complete events read so far.
    pub fn events(&mut self) -> Vec<Event> {
        self.read();
        let mut out = Vec::new();
        while self.input.len() >= 8 {
            let id = u32::from_ne_bytes(self.input[0..4].try_into().unwrap());
            let w = u32::from_ne_bytes(self.input[4..8].try_into().unwrap());
            let size = (w >> 16) as usize;
            if self.input.len() < size {
                break;
            }
            out.push(Event {
                id,
                opcode: (w & 0xffff) as u16,
                body: self.input[8..size].to_vec(),
            });
            self.input.drain(..size);
        }
        out
    }

    /// True when the server closed the connection.
    pub fn is_closed(&mut self) -> bool {
        !self.read()
    }

    pub fn get_registry(&mut self) -> u32 {
        let id = self.new_id();
        self.send(1, 1, &[RawArgument::NewId(id)]);
        id
    }

    pub fn sync(&mut self) -> u32 {
        let id = self.new_id();
        self.send(1, 0, &[RawArgument::NewId(id)]);
        id
    }

    pub fn bind(&mut self, registry: u32, name: u32, interface: &str, version: u32) -> u32 {
        let id = self.new_id();
        self.send(
            registry,
            0,
            &[
                RawArgument::Uint(name),
                RawArgument::Str(Some(interface.to_string())),
                RawArgument::Uint(version),
                RawArgument::NewId(id),
            ],
        );
        id
    }
}

/// Lets the server read and dispatch, then flushes everything to the clients.
pub fn pump(display: &Display) {
    let lp = display.get_event_loop();
    for _ in 0..4 {
        lp.dispatch(0).unwrap();
        display.flush_clients();
    }
}

/// Registry global events: (name, interface, version).
pub fn globals(events: &[Event], registry: u32) -> Vec<(u32, String, u32)> {
    events
        .iter()
        .filter(|e| e.id == registry && e.opcode == 0)
        .map(|e| {
            let (s, next) = e.string(1);
            (e.word(0), s.unwrap(), e.word(next))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Test protocol: a wl_compositor with create_surface and a wl_surface.

pub static WL_COMPOSITOR_INTERFACE: Interface = Interface {
    name: "wl_compositor",
    version: 6,
    requests: &[Message {
        name: "create_surface",
        signature: "n",
        types: &[Some(&WL_SURFACE_INTERFACE)],
    }],
    events: &[],
};

pub static WL_SURFACE_INTERFACE: Interface = Interface {
    name: "wl_surface",
    version: 6,
    requests: &[
        Message {
            name: "destroy",
            signature: "",
            types: &[],
        },
        Message {
            name: "set_parent",
            signature: "?o",
            types: &[Some(&WL_SURFACE_INTERFACE)],
        },
        Message {
            name: "set_title",
            signature: "s",
            types: &[None],
        },
        Message {
            name: "frame",
            signature: "n",
            types: &[Some(&WL_CALLBACK_INTERFACE)],
        },
        Message {
            name: "offset",
            signature: "5ii",
            types: &[None, None],
        },
        Message {
            name: "pass_fd",
            signature: "h",
            types: &[None],
        },
        Message {
            name: "fail",
            signature: "u",
            types: &[None],
        },
        Message {
            name: "put_array",
            signature: "af",
            types: &[None, None],
        },
    ],
    events: &[
        Message {
            name: "enter",
            signature: "o",
            types: &[Some(&WL_SURFACE_INTERFACE)],
        },
        Message {
            name: "since6",
            signature: "6u",
            types: &[None],
        },
        Message {
            name: "give_fd",
            signature: "h",
            types: &[None],
        },
    ],
};

#[derive(Default)]
pub struct WlSurfaceRequests {
    pub destroy: HandlerSlot<dyn Fn(&WlSurface)>,
    pub set_parent: HandlerSlot<dyn Fn(&WlSurface, Option<&Resource>)>,
    pub set_title: HandlerSlot<dyn Fn(&WlSurface, &str)>,
    pub frame: HandlerSlot<dyn Fn(&WlSurface, u32)>,
    pub offset: HandlerSlot<dyn Fn(&WlSurface, i32, i32)>,
    pub pass_fd: HandlerSlot<dyn Fn(&WlSurface, OwnedFd)>,
    pub fail: HandlerSlot<dyn Fn(&WlSurface, u32)>,
    pub put_array: HandlerSlot<dyn Fn(&WlSurface, &[u8], hyperwm_wayland_server::Fixed)>,
}

pub struct WlSurface {
    base: WrapperBase<WlSurface>,
    pub requests: WlSurfaceRequests,
}

impl Wrapper for WlSurface {
    const INTERFACE: &'static Interface = &WL_SURFACE_INTERFACE;
    fn base(&self) -> &WrapperBase<Self> {
        &self.base
    }
    fn dispatch(&self, opcode: u16, mut args: Args) {
        match opcode {
            0 => {
                if let Some(h) = self.requests.destroy.get() {
                    h(self)
                }
            }
            1 => {
                let parent = args.object();
                if let Some(h) = self.requests.set_parent.get() {
                    h(self, parent.as_ref())
                }
            }
            2 => {
                let title = args.string();
                if let Some(h) = self.requests.set_title.get() {
                    h(self, title.as_deref().unwrap())
                }
            }
            3 => {
                let id = args.new_id();
                if let Some(h) = self.requests.frame.get() {
                    h(self, id)
                }
            }
            4 => {
                let x = args.int();
                let y = args.int();
                if let Some(h) = self.requests.offset.get() {
                    h(self, x, y)
                }
            }
            5 => {
                let fd = args.fd();
                if let Some(h) = self.requests.pass_fd.get() {
                    h(self, fd)
                }
            }
            6 => {
                let v = args.uint();
                if let Some(h) = self.requests.fail.get() {
                    h(self, v)
                }
            }
            7 => {
                let a = args.array();
                let f = args.fixed();
                if let Some(h) = self.requests.put_array.get() {
                    h(self, &a, f)
                }
            }
            _ => {}
        }
    }
}

impl Object for WlSurface {
    fn destructor(&self) {
        self.base.destructor()
    }
}

impl WlSurface {
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlSurface> {
        make_shared_cyclic(|this| WlSurface {
            base: WrapperBase::new(this, client, version, id),
            requests: Default::default(),
        })
    }
    pub fn from_resource(resource: &Resource) -> Sp<WlSurface> {
        WrapperBase::from_resource(resource)
    }
    pub fn set_on_destroy(&self, h: impl Fn(&WlSurface) + 'static) {
        self.base.set_on_destroy(h)
    }
    pub fn set_data<T: 'static>(&self, data: T) {
        self.base.set_data(data)
    }
    pub fn data<T: Clone + 'static>(&self) -> Option<T> {
        self.base.data()
    }
    pub fn resource(&self) -> Option<Resource> {
        self.base.resource()
    }
    pub fn client(&self) -> Client {
        self.base.client()
    }
    pub fn version(&self) -> u32 {
        self.base.version()
    }
    pub fn error(&self, code: impl Into<u32>, message: &str) {
        self.base.error(code, message)
    }
    pub fn no_memory(&self) {
        self.base.no_memory()
    }
    // --------------- Requests --------------- //
    pub fn set_destroy(&self, h: impl Fn(&WlSurface) + 'static) {
        self.requests.destroy.set(Some(std::rc::Rc::new(h)));
    }
    pub fn set_fail(&self, h: impl Fn(&WlSurface, u32) + 'static) {
        self.requests.fail.set(Some(std::rc::Rc::new(h)));
    }
    pub fn set_pass_fd(&self, h: impl Fn(&WlSurface, OwnedFd) + 'static) {
        self.requests.pass_fd.set(Some(std::rc::Rc::new(h)));
    }
    pub fn set_set_title(&self, h: impl Fn(&WlSurface, &str) + 'static) {
        self.requests.set_title.set(Some(std::rc::Rc::new(h)));
    }
    pub fn set_put_array(
        &self,
        h: impl Fn(&WlSurface, &[u8], hyperwm_wayland_server::Fixed) + 'static,
    ) {
        self.requests.put_array.set(Some(std::rc::Rc::new(h)));
    }
    // --------------- Events --------------- //
    pub fn send_enter(&self, output: &WlSurface) {
        self.base.post(
            0,
            vec![RawArgument::Object(WrapperBase::<WlSurface>::object_id(
                Some(output),
            ))],
        );
    }
    pub fn send_since6(&self, v: u32) {
        self.base.post(1, vec![RawArgument::Uint(v)]);
    }
    pub fn send_give_fd(&self, fd: BorrowedFd<'_>) {
        use std::os::fd::AsRawFd;
        self.base
            .post(2, vec![RawArgument::Fd(fd.as_fd().as_raw_fd())]);
    }
}

/// The compositor-side owner of a surface (it holds the surface resource).
pub struct SurfaceOwner {
    pub resource: Sp<WlSurface>,
}

impl Object for SurfaceOwner {}

/// Shared state of the test compositor.
#[derive(Default)]
pub struct TestCompositor {
    pub surfaces: Mut<Vec<Sp<SurfaceOwner>>>,
    pub log: Mut<Vec<String>>,
}
