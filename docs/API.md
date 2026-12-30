# HyperWM Wayland core and scanner contract

The contract between `hyperwm-wayland-server` (the core: a pure Rust
implementation of the server half of libwayland, MIT), `hyperwm-scanner` (a
pure text generator) and the crates that use the
generated code. Two agents implement the core and the scanner in parallel
against this document; neither may change a name or a shape listed here
without updating this file. Pointer types are those of `docs/CONVENTIONS.md`
(`Sp`, `Wp`, `Up`, `Mut`, `Pinned`, `SignalT`, `ListenerHandle` from
`hyperwm_utils`).

## 1. Crates and dependencies

| crate | depends on | contains |
|---|---|---|
| `hyperwm-utils` | std, libc | pointers, signals, math, ... |
| `hyperwm-wayland-server` | `hyperwm-utils`, `rustix`, `libc` | `wire`, `Display`, `Client`, `Resource`, `Global`, `EventLoop`, `EventSource`, `shm`, `protocol` (hand-written wl_display, wl_registry, wl_callback), `wrapper` (support for generated code) |
| `hyperwm-scanner` | `quick-xml` | `Generator`; **no dependency on the core** |
| `hyperwm-protocols` (later) | `hyperwm-wayland-server`; build-dependency `hyperwm-scanner` | `build.rs` generates one module per vendored XML in `protocols/` (copyright blocks intact) and `pub mod wayland { include!(concat!(env!("OUT_DIR"), "/wayland.rs")); }` for each; the compositor uses `hyperwm_protocols::wayland::WlSurface` |
| `hyperwm-wayland-client` (later) | `hyperwm-wayland-server::wire` (split into `hyperwm-wayland-wire` when it exists) | `Connection`, `Proxy`, `EventQueue`, `proxy` wrapper support |

The scanner crate has golden tests: committed expected output for
`wayland.xml` and `xdg-shell.xml`, both sides, under
`crates/scanner/tests/golden/`, plus a compile test crate under
`crates/scanner/tests/compile/` that includes the generated server module
against the core. Every change to generated code is visible in review.

## 2. Wire types (`hyperwm_wayland_server::wire`, re-exported at the crate root)

```rust
pub struct Interface {           // wl_interface; equality by name (wl_interface_equal: pointer or name)
    pub name: &'static str,
    pub version: u32,
    pub requests: &'static [Message],
    pub events: &'static [Message],
}
impl PartialEq for Interface { /* name == name */ }
pub struct Message {             // wl_message, libwayland signature encoding: "2?oii", "3u", "" ...
    pub name: &'static str,
    pub signature: &'static str, // leading digits = since version; '?' = nullable; i u f s o n a h
    pub types: &'static [Option<&'static Interface>], // one entry per argument (new_id with no interface: None)
}
impl Message {
    pub fn since(&self) -> u32;                 // leading digits, 1 when absent
    pub fn args(&self) -> impl Iterator<Item = ArgSpec>;  // parsed signature
}
pub struct ArgSpec { pub kind: ArgKind, pub nullable: bool, pub interface: Option<&'static Interface> }
pub enum ArgKind { Int, Uint, Fixed, Str, Object, NewId, Array, Fd }
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Debug)]
pub struct Fixed(pub i32);       // wl_fixed_t: from_f64 / to_f64 / from_i32 / to_i32 with libwayland rounding
pub enum Argument {              // a decoded request argument, owned
    Int(i32), Uint(u32), Fixed(Fixed), Str(Option<String>), Object(Option<Resource>),
    NewId(u32), Array(Vec<u8>), Fd(OwnedFd),
}
pub enum RawArgument {           // an event argument as sent: objects and new_ids as ids
    Int(i32), Uint(u32), Fixed(Fixed), Str(Option<String>), Object(u32), NewId(u32),
    Array(Vec<u8>), Fd(RawFd),   // the core dups the fd
}
pub struct Args(/* cursor over Vec<Argument> */);   // typed extraction for generated dispatch
impl Args {
    pub fn new(args: Vec<Argument>) -> Args;
    pub fn int(&mut self) -> i32;  pub fn uint(&mut self) -> u32;  pub fn fixed(&mut self) -> Fixed;
    pub fn string(&mut self) -> Option<String>;   // non-nullable args: Some, guaranteed by validation
    pub fn object(&mut self) -> Option<Resource>; pub fn new_id(&mut self) -> u32;
    pub fn array(&mut self) -> Vec<u8>;           pub fn fd(&mut self) -> OwnedFd;
}   // each panics on a kind mismatch: the core validated the message, so that is a core bug
pub struct DisplayError(pub u32);  // wl_display_error
impl DisplayError { pub const INVALID_OBJECT: Self = Self(0); pub const INVALID_METHOD: Self = Self(1);
                    pub const NO_MEMORY: Self = Self(2); pub const IMPLEMENTATION: Self = Self(3); }
pub struct FdMask(pub u32);        // WL_EVENT_*: READABLE = 1, WRITABLE = 2, HANGUP = 4, ERROR = 8; BitOr/BitAnd/contains
pub enum ProtocolLoggerType { Request, Event }
pub struct ProtocolLoggerMessage<'a> { pub resource: &'a Resource, pub opcode: u16, pub message: &'a Message, pub arguments: &'a [Argument] }
```

The connection layer (private) follows libwayland's `connection.c`: 4096-byte ring buffers
(adjustable with `set_max_buffer_size`), fds via SCM_RIGHTS with
`MSG_CMSG_CLOEXEC` (rustix `sendmsg`/`recvmsg`), unclaimed fds closed. A
request fd becomes an `OwnedFd` owned by the handler; an event fd is a
`BorrowedFd` that the core dups. `WAYLAND_DEBUG=1|server` (read with
`std::env::var`) prints the libwayland trace format to stderr.

## 3. Display, client, resource, global

Handles are cheap `Clone` types over `Sp<...Inner>`, compare and hash by
identity (as libwayland compares `wl_client*`/`wl_resource*`), and are `!Send`. All
callbacks are `Fn` closures stored in `Rc`, cloned out before they are called,
so they may re-enter the core, destroy their own resource or drop the object
that registered them. `wl_*_add_*_listener` becomes a public `SignalT` in an
`events` field (listen with `.listen(..)`, keep the `ListenerHandle`).
`void* data` parameters do not exist; closures capture.

```rust
pub struct Display;  #[derive(Default)] pub struct DisplayEvents { pub destroy: SignalT<()>, pub client_created: SignalT<Client> }
impl Display {
    pub fn create() -> io::Result<Display>;                                 // wl_display_create
    pub fn events(&self) -> &DisplayEvents;
    pub fn get_event_loop(&self) -> EventLoop;                              // wl_display_get_event_loop
    pub fn add_socket(&self, name: Option<&str>) -> io::Result<()>;         // wl_display_add_socket: $XDG_RUNTIME_DIR, <name>.lock + flock
    pub fn add_socket_in(&self, dir: &Path, name: &str) -> io::Result<()>;  // explicit directory (tests: CARGO_TARGET_TMPDIR)
    pub fn add_socket_auto(&self) -> io::Result<String>;                    // wl_display_add_socket_auto: wayland-0 .. wayland-32
    pub fn add_socket_fd(&self, fd: OwnedFd) -> io::Result<()>;             // wl_display_add_socket_fd
    pub fn remove_socket_fd(&self, fd: RawFd) -> io::Result<()>;            // wl_display_remove_socket_fd
    pub fn run(&self);  pub fn terminate(&self);                            // wl_display_run / _terminate
    pub fn flush_clients(&self);                                            // wl_display_flush_clients
    pub fn destroy_clients(&self);                                          // wl_display_destroy_clients
    pub fn destroy(&self);                                                  // wl_display_destroy (idempotent; also on last drop)
    pub fn get_serial(&self) -> u32;  pub fn next_serial(&self) -> u32;     // wl_display_get_serial / _next_serial
    pub fn create_client(&self, fd: OwnedFd) -> io::Result<Client>;         // wl_client_create
    pub fn get_client_list(&self) -> Vec<Client>;                           // wl_display_get_client_list
    pub fn set_global_filter(&self, f: Option<Rc<dyn Fn(&Client, &Global) -> bool>>); // wl_display_set_global_filter
    pub fn set_default_max_buffer_size(&self, size: usize);                 // wl_display_set_default_max_buffer_size
    pub fn add_protocol_logger(&self, f: impl Fn(ProtocolLoggerType, &ProtocolLoggerMessage<'_>) + 'static) -> ProtocolLogger;
}
pub struct ProtocolLogger;  impl ProtocolLogger { pub fn destroy(self); }   // wl_protocol_logger_destroy (also on drop)

pub struct Client;  #[derive(Default)] pub struct ClientEvents { pub destroy: SignalT<Client>, pub destroy_late: SignalT<Client>, pub resource_created: SignalT<Resource> }
impl Client {
    pub fn events(&self) -> &ClientEvents;
    pub fn get_display(&self) -> Display;                                   // wl_client_get_display
    pub fn get_credentials(&self) -> (i32 /*pid*/, u32 /*uid*/, u32 /*gid*/); // wl_client_get_credentials (SO_PEERCRED)
    pub fn get_fd(&self) -> BorrowedFd<'_>;                                 // wl_client_get_fd
    pub fn get_object(&self, id: u32) -> Option<Resource>;                  // wl_client_get_object
    pub fn flush(&self);                                                    // wl_client_flush
    pub fn post_no_memory(&self);                                           // wl_client_post_no_memory
    pub fn post_implementation_error(&self, msg: &str);                     // wl_client_post_implementation_error
    pub fn set_max_buffer_size(&self, size: usize);                         // wl_client_set_max_buffer_size
    pub fn for_each_resource(&self, f: impl FnMut(&Resource) -> IterResult); // wl_client_for_each_resource (on a snapshot)
    pub fn destroy(&self);                                                  // wl_client_destroy: events.destroy, resources, events.destroy_late
    pub fn is_alive(&self) -> bool;
}
pub enum IterResult { Stop, Continue }

pub struct Resource;  #[derive(Default)] pub struct ResourceEvents { pub destroy: SignalT<Resource> }  // emitted before removal
impl Resource {
    pub fn create(client: &Client, interface: &'static Interface, version: u32, id: u32) -> Option<Resource>; // wl_resource_create (id 0 = server id); None = post_no_memory done
    pub fn events(&self) -> &ResourceEvents;
    pub fn id(&self) -> u32;  pub fn version(&self) -> u32;                 // wl_resource_get_id / _get_version
    pub fn interface(&self) -> &'static Interface;  pub fn class(&self) -> &'static str; // wl_resource_get_class
    pub fn client(&self) -> Option<Client>;                                 // wl_resource_get_client (None after destroy)
    pub fn instance_of(&self, interface: &Interface) -> bool;               // wl_resource_instance_of
    pub fn set_dispatcher(&self, f: impl Fn(&Resource, u16 /*opcode*/, Args) + 'static); // wl_resource_set_dispatcher
    pub fn set_user_data(&self, data: Option<Box<dyn Any>>);                // wl_resource_set_user_data (stores a Wp<Wrapper> in practice)
    pub fn user_data<T: Clone + 'static>(&self) -> Option<T>;               // wl_resource_get_user_data, checked and cloned out
    pub fn post_event(&self, opcode: u16, args: Vec<RawArgument>);          // wl_resource_post_event; drops (and logs) events whose since > version
    pub fn queue_event(&self, opcode: u16, args: Vec<RawArgument>);         // wl_resource_queue_event
    pub fn post_error(&self, code: impl Into<u32>, msg: &str);              // wl_resource_post_error: wl_display.error, then the client is marked errored
    pub fn post_no_memory(&self);                                           // wl_resource_post_no_memory
    pub fn destroy(&self);                                                  // wl_resource_destroy: events.destroy (resource still alive), map removal, delete_id for ids < 0xff000000
    pub fn is_alive(&self) -> bool;  pub fn addr(&self) -> usize;
}

pub struct Global;
impl Global {
    pub fn create(display: &Display, interface: &'static Interface, version: u32,
                  bind: impl Fn(&Client, u32 /*version*/, u32 /*id*/) + 'static) -> Option<Global>; // wl_global_create
    pub fn remove(&self);  pub fn destroy(&self);                           // wl_global_remove / wl_global_destroy
    pub fn get_interface(&self) -> &'static Interface;  pub fn get_version(&self) -> u32;
    pub fn get_name(&self, client: &Client) -> u32;                         // wl_global_get_name (0 when filtered)
    pub fn set_withdrawn_listener(&self, f: Option<WithdrawnFunc>);        // wl_global_set_withdrawn_listener
}
pub type WithdrawnFunc = Rc<dyn Fn(&Global)>;
pub fn fixes_handle_ack_global_remove(fixes: &Resource, registry: &Resource, global_name: u32); // wl_fixes_handle_ack_global_remove
```

Validation happens in the core before any dispatcher sees a request: unknown
object → `INVALID_OBJECT`; bad opcode or `since` above the resource version →
`INVALID_METHOD`; argument kinds, nullability, typed object arguments against
`types`, and new_id ranges → `INVALID_METHOD`. Before calling the dispatcher
the core clones the dispatcher `Rc` and the `Resource`. Calls on a destroyed
resource are ignored (as libwayland with an inert resource). OS failures are
`io::Error`; protocol violations go to the client as `wl_display.error`.

## 4. Event loop

```rust
pub struct EventLoop;  #[derive(Default)] pub struct EventLoopEvents { pub destroy: SignalT<()> }   // epoll_create1(CLOEXEC)
impl EventLoop {
    pub fn create() -> io::Result<EventLoop>;                               // wl_event_loop_create
    pub fn events(&self) -> &EventLoopEvents;
    pub fn get_fd(&self) -> BorrowedFd<'_>;                                 // wl_event_loop_get_fd
    pub fn dispatch(&self, timeout_ms: i32) -> io::Result<()>;              // wl_event_loop_dispatch: idle first, then epoll_wait, then idle
    pub fn dispatch_idle(&self);                                            // wl_event_loop_dispatch_idle
    pub fn add_fd(&self, fd: BorrowedFd<'_>, mask: FdMask, cb: impl Fn(RawFd, FdMask) -> i32 + 'static) -> io::Result<EventSource>; // epoll watches a dup (F_DUPFD_CLOEXEC); cb gets the caller's fd number
    pub fn add_timer(&self, cb: impl Fn() -> i32 + 'static) -> io::Result<EventSource>;            // one shared timerfd (CLOCK_MONOTONIC) + deadline heap
    pub fn add_signal(&self, signo: i32, cb: impl Fn(i32) -> i32 + 'static) -> io::Result<EventSource>; // signalfd + sigprocmask
    pub fn add_idle(&self, cb: impl FnOnce() + 'static) -> EventSource;      // one-shot; removed after it ran
    pub fn destroy(&self);                                                  // wl_event_loop_destroy
}
#[derive(Clone)] pub struct EventSource;   // wl_event_source: stays registered until remove(), no RAII
impl EventSource {
    pub fn fd_update(&self, mask: FdMask) -> io::Result<()>;                // wl_event_source_fd_update
    pub fn timer_update(&self, ms_delay: i32) -> io::Result<()>;            // wl_event_source_timer_update (0 disarms)
    pub fn check(&self);                                                    // wl_event_source_check
    pub fn remove(&self);                                                   // wl_event_source_remove (deferred to after dispatch when inside one)
}
```

## 5. shm

The compositor implements `wl_shm` itself (`crates/compositor/src/protocols/core/shm.rs`), so the core
registers no shm global (there is no `wl_display_init_shm`). It offers:

```rust
pub mod shm {
    pub struct ShmPool;
    impl ShmPool {
        pub fn map(fd: OwnedFd, size: usize) -> io::Result<ShmPool>;       // mmap PROT_READ|PROT_WRITE, MAP_SHARED
        pub fn resize(&mut self, size: usize) -> io::Result<()>;           // mremap or munmap+mmap
        pub fn data(&self) -> *mut u8;  pub fn len(&self) -> usize;  pub fn is_empty(&self) -> bool;
    }
    pub fn begin_access(pool: &ShmPool);  pub fn end_access(pool: &ShmPool); // wl_shm_buffer_begin/end_access: SIGBUS guard
}
```
The guard follows libwayland's `wayland-shm.c`: a process-wide `sigaction` SIGBUS
handler that maps anonymous zero pages over the faulting pool (`MAP_FIXED`),
with a thread-local access stack. POSIX only; identical on musl and glibc.

## 6. The three core interfaces without the scanner (`hyperwm_wayland_server::protocol`)

The core contains hand-written `Interface` tables for exactly `wl_display`,
`wl_registry` and `wl_callback`, in **exactly the shape the scanner emits**
(same names, same `Message` rows), plus their dispatch: `sync` → create a
wl_callback resource, post `done(serial)`, destroy it; `get_registry` →
registry resource plus `global` events for visible globals; `bind` → validate
name, interface and version, then call the global's bind closure;
`delete_id`/`error` events are sent by the core itself.

```rust
pub static WL_DISPLAY_INTERFACE: Interface;   pub static WL_REGISTRY_INTERFACE: Interface;   pub static WL_CALLBACK_INTERFACE: Interface;
```
The scanner, when generating `wayland.xml` on the server side, emits **no**
tables for these three but
`pub use hyperwm_wayland_server::protocol::{WL_DISPLAY_INTERFACE, WL_REGISTRY_INTERFACE, WL_CALLBACK_INTERFACE};`,
skips the `WlDisplay` and `WlRegistry` wrappers, and still emits the
`WlCallback` wrapper (the compositor creates frame callbacks with it). Nothing
depends on the scanner at build time, so there is no cycle; the scanner's
golden test asserts that its tables for the three interfaces equal the core's
statics field by field.

## 7. Scanner

Builder API, used from `build.rs`:
```rust
hyperwm_scanner::Generator::new()
    .side(Side::Server)                               // or Side::Client
    .runtime_path("::hyperwm_wayland_server")         // where wire/wrapper types come from
    .core_interfaces(&["wl_display", "wl_registry", "wl_callback"])  // section 6; default
    .protocol("protocols/wayland.xml")                // repeatable; cross-file `types` resolve inside one run
    .extern_protocol("wayland", "crate::wayland")     // interfaces from an earlier run, by module path
    .write(out_dir)?;                                 // <out_dir>/<xml stem in snake_case>.rs
```
Naming: module = XML stem in snake_case (`xdg-shell.xml` → `xdg_shell`);
server wrapper `C_wl_surface` → `WlSurface`; client wrapper `CC_wl_surface` →
`CcWlSurface`; table `wl_surface_interface` → `WL_SURFACE_INTERFACE`; enum →
`#[repr(transparent)] pub struct WlOutputTransform(pub u32)` with associated
consts whose `<IFACE>_<ENUM>_` prefix is stripped and a leading digit gets `_`
(`WlOutputTransform::_90`), `From<WlOutputTransform> for u32`, bitfield enums
also `BitOr`/`BitAnd`/`contains`. Generated modules start with the protocol's
copyright block and `// Generated by hyperwm-scanner 0.0.1 from <file> (server side). Do not edit.`
and carry `#![allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code)]`.

Argument typing:

| XML | request handler parameter | event sender parameter |
|---|---|---|
| `int` | `i32` | `i32` |
| `uint` with `enum=` from the same file | the enum newtype | the enum newtype |
| `uint` | `u32` | `u32` |
| `fixed` | `Fixed` | `Fixed` |
| `string` / `allow-null` | `&str` / `Option<&str>` | `&str` / `Option<&str>` |
| `object` with interface in this run / `allow-null` | `&Resource` / `Option<&Resource>` | `&WlOutput` / `Option<&WlOutput>`, plus `send_<ev>_raw(&Resource)` |
| `object` without interface | `&Resource` / `Option<&Resource>` | `&Resource` |
| `new_id` | `u32` (the id; the handler creates the wrapper with it) | `&WlFoo` (server-created wrapper, its id is sent) |
| `array` | `&[u8]` | `&[u8]` |
| `fd` | `OwnedFd` (handler owns it) | `BorrowedFd<'_>` (core dups) |

## 8. Server-side generated code, shown on `wl_surface`

Support types live in `hyperwm_wayland_server::wrapper` and implement the
delicate parts once (the generated wrapper's constructor,
the on-destroy call and the destructor):

```rust
pub trait Wrapper: Object + Sized + 'static {
    const INTERFACE: &'static Interface;
    fn base(&self) -> &WrapperBase<Self>;
    fn dispatch(&self, opcode: u16, args: Args);
}
pub struct WrapperBase<W: Wrapper> { /* resource: Mut<Option<Resource>>, client: Client, version: u32,
    data: Mut<Option<Box<dyn Any>>>, on_destroy: HandlerSlot<dyn Fn(&W)>, destroy_listener: Mut<ListenerHandle> */ }
pub type HandlerSlot<F> = Mut<Option<Rc<F>>>;   // cloned out before the call
impl<W: Wrapper> WrapperBase<W> {
    pub fn new(this: &Wp<W>, client: &Client, version: u32, id: u32) -> Self;  // Resource::create; user data = this.clone() (Wp<W>);
        // destroy listener: `if let Some(w) = this.try_pin() { w.base().on_destroy_called(&w) }`;
        // dispatcher: `if let Some(w) = this.try_pin() { w.dispatch(opcode, args) }` (the pin keeps the wrapper alive:
        // a handler may drop the wrapper's owner mid-call; destruction waits for the pin)
    pub fn from_resource(resource: &Resource) -> Sp<W>;      // checked: interface + user_data::<Wp<W>>().lock(); null otherwise
    pub fn set_on_destroy(&self, h: impl Fn(&W) + 'static);
    pub fn set_data<T: 'static>(&self, data: T);  pub fn data<T: Clone + 'static>(&self) -> Option<T>;  // setData(this) stores a Wp<Owner>
    pub fn resource(&self) -> Option<Resource>;              // None after the client destroyed it (the resource is gone)
    pub fn client(&self) -> Client;  pub fn version(&self) -> u32;
    pub fn error(&self, code: impl Into<u32>, message: &str);  pub fn no_memory(&self);
    pub fn post(&self, opcode: u16, args: Vec<RawArgument>);  // `if (!pResource) return; wl_resource_post_event(..)`
    pub fn object_id<O: Wrapper>(object: Option<&O>) -> u32;  // `arg ? arg->pResource : nullptr` → id or 0
    pub fn destructor(&self);   // ~C<Iface>: drop the listener; if the resource is still ours: clear user data, resource.destroy() (sends delete_id)
    fn on_destroy_called(&self, this: &W);  // clear user data, drop the listener, resource = None, call on_destroy
}
```

Generated (verbatim shape; `WlSurfaceRequests` has one slot per request):
```rust
pub static WL_SURFACE_INTERFACE: Interface = Interface { name: "wl_surface", version: 6,
    requests: &[Message { name: "destroy", signature: "", types: &[] },
                Message { name: "attach", signature: "?oii", types: &[Some(&WL_BUFFER_INTERFACE), None, None] }, /* ... */],
    events:   &[Message { name: "enter", signature: "o", types: &[Some(&WL_OUTPUT_INTERFACE)] }, /* ... */] };
#[repr(transparent)] #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)] pub struct WlSurfaceError(pub u32);
impl WlSurfaceError { pub const INVALID_SCALE: Self = Self(0); /* ... */ pub const INVALID_OFFSET: Self = Self(3); }
impl From<WlSurfaceError> for u32 { .. }

#[derive(Default)]
struct WlSurfaceRequests {
    destroy: HandlerSlot<dyn Fn(&WlSurface)>,
    attach:  HandlerSlot<dyn Fn(&WlSurface, Option<&Resource>, i32, i32)>,
    frame:   HandlerSlot<dyn Fn(&WlSurface, u32)>,
    set_buffer_transform: HandlerSlot<dyn Fn(&WlSurface, WlOutputTransform)>, /* ... */
}
pub struct WlSurface { base: WrapperBase<WlSurface>, requests: WlSurfaceRequests }
impl Wrapper for WlSurface {
    const INTERFACE: &'static Interface = &WL_SURFACE_INTERFACE;
    fn base(&self) -> &WrapperBase<Self> { &self.base }
    fn dispatch(&self, opcode: u16, mut args: Args) {
        match opcode {
            0 => { if let Some(h) = self.requests.destroy.get() { h(self) } }
            1 => { let buffer = args.object(); let x = args.int(); let y = args.int();
                   if let Some(h) = self.requests.attach.get() { h(self, buffer.as_ref(), x, y) } }
            /* ... */ _ => {}
        }
    }
}
impl Object for WlSurface { fn destructor(&self) { self.base.destructor() } }   // ~CWlSurface
impl WlSurface {
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlSurface> {   // makeShared<CWlSurface>(client, version, id)
        make_shared_cyclic(|this| WlSurface { base: WrapperBase::new(this, client, version, id), requests: Default::default() })
    }
    pub fn from_resource(resource: &Resource) -> Sp<WlSurface> { WrapperBase::from_resource(resource) }
    // set a listener for when this resource is _being_ destroyed
    pub fn set_on_destroy(&self, h: impl Fn(&WlSurface) + 'static);
    pub fn set_data<T: 'static>(&self, data: T);  pub fn data<T: Clone + 'static>(&self) -> Option<T>;
    pub fn resource(&self) -> Option<Resource>;  pub fn client(&self) -> Client;  pub fn version(&self) -> u32;
    pub fn error(&self, code: impl Into<u32>, message: &str);  pub fn no_memory(&self);
    // --------------- Requests --------------- //
    pub fn set_destroy(&self, h: impl Fn(&WlSurface) + 'static);
    pub fn set_attach(&self, h: impl Fn(&WlSurface, Option<&Resource>, i32, i32) + 'static);
    pub fn set_frame(&self, h: impl Fn(&WlSurface, u32) + 'static);  /* set_<request> for every request */
    // --------------- Events --------------- //
    pub fn send_enter(&self, output: &WlOutput);  pub fn send_enter_raw(&self, output: &Resource);
    pub fn send_leave(&self, output: &WlOutput);  pub fn send_leave_raw(&self, output: &Resource);
    pub fn send_preferred_buffer_scale(&self, factor: i32);
    pub fn send_preferred_buffer_transform(&self, transform: WlOutputTransform);
}
```
Lifetime contract (tested in the compile test and in
the core's `tests/dispatch.rs`):
- The compositor object owns the `Sp<WlSurface>` wrapper of its resource.
- The core's dispatcher and destroy listener hold only `Wp<WlSurface>`.
- During a request the dispatcher holds a pin, so a handler may erase its owner
  (the protocol object destroys the resource); the wrapper's destructor runs after the handler.
- Dropping the wrapper while its resource is alive destroys the resource,
  which sends `delete_id`.
- When the client destroys the object or disconnects, the core fires the
  destroy listener: `on_destroy_called` clears `resource()` and the user data,
  then calls the `set_on_destroy` handler.
- `from_resource` chains: `wayland::WlSurface::from_resource(res).data::<Wp<WlSurfaceResource>>()`.

A typical handler:
```rust
let t = this.clone();
s.resource.set_attach(move |r, buffer, x, y| {
    let this = t.pin();
    if this.resource.version() >= 5 && (x != 0 || y != 0) { r.error(wayland::WlSurfaceError::INVALID_OFFSET, "..."); return; } ... });
```

## 9. Client-side generated code (for the nested Wayland backend and tests)

Runtime `hyperwm-wayland-client` (later), mirroring `wayland-client-core.h`:
`Connection::connect(name: Option<&str>)` / `connect_to_fd(OwnedFd)`,
`display()` (proxy 1), `get_fd`, `flush`, `dispatch`, `dispatch_pending`,
`roundtrip`, `prepare_read`/`read_events`/`cancel_read`, `disconnect`,
`EventQueue`, and `Proxy { id, interface, version }` with
`marshal(opcode, args: Vec<RawArgument>, new_interface: Option<&'static Interface>, version) -> Option<Proxy>`
(`wl_proxy_marshal_flags`), `set_dispatcher`, `destroy`. Support type
`ProxyBase<W>` in `hyperwm_wayland_client::proxy` plays the role of `WrapperBase`.

```rust
pub struct CcWlSurface { base: ProxyBase<CcWlSurface>, events: CcWlSurfaceEvents }
impl CcWlSurface {
    pub fn new(proxy: Proxy) -> Sp<CcWlSurface>;            // CCWlSurface(wl_proxy*): installs the event dispatcher (Wp)
    pub fn set_data<T: 'static>(&self, data: T);  pub fn data<T: Clone + 'static>(&self) -> Option<T>;
    pub fn proxy(&self) -> Option<Proxy>;  pub fn resource(&self) -> Option<Proxy>;  pub fn version(&self) -> u32;
    // --------------- Events (incoming) --------------- //
    pub fn set_enter(&self, h: impl Fn(&CcWlSurface, Option<&Proxy>) + 'static);
    pub fn set_preferred_buffer_scale(&self, h: impl Fn(&CcWlSurface, i32) + 'static);   /* + leave, preferred_buffer_transform */
    // --------------- Requests (outgoing) --------------- //
    pub fn send_destroy(&self);                              // destructor request: marks destroyed
    pub fn send_attach(&self, buffer: Option<&CcWlBuffer>, x: i32, y: i32);
    pub fn send_frame(&self) -> Option<Proxy>;              // new_id returns the proxy: CcWlCallback::new(s.send_frame()?)
    /* damage, set_opaque_region, set_input_region, commit, set_buffer_transform, set_buffer_scale, damage_buffer, offset */
}
impl Object for CcWlSurface { fn destructor(&self) { /* if !destroyed: send the destructor request if the interface has one, else proxy.destroy() */ } }
// untyped new_id (wl_registry.bind): pub fn send_bind(&self, name: u32, interface: &'static Interface, version: u32) -> Option<Proxy>
```

## 10. Tests the two implementations must share

- Core `tests/dispatch.rs` (socketpair, no `WAYLAND_DISPLAY`): registry and
  `global` events, `bind`, `sync`/`done`, a request dispatched through a
  hand-written `Wrapper` (the compile test's generated `WlSurface`), a protocol
  error from a handler, a destroy request whose handler erases its own owner,
  client disconnect firing `on_destroy_called`, and every validation error of
  section 3.
- Scanner `tests/golden.rs`: generated text for `wayland.xml` and
  `xdg-shell.xml` equals the committed files; `tests/core_tables.rs`: the three
  core interface tables equal `hyperwm_wayland_server::protocol`'s (dev-dependency
  on the core is allowed for tests only).
