# HyperWM coding conventions

Binding rules for everyone who writes HyperWM code. The goal is code in which
nobody makes an ownership decision ad hoc: the pointer model, the interior
mutability, signals, callbacks and globals follow a fixed lookup table, and a
mistake is a panic with a location, never undefined behavior. The canonical
primitives live in `hyperwm-utils` (`crates/utils/src/memory/`,
`crates/utils/src/signal/`); the server core and scanner contract is in
`docs/API.md`.

Decision record: of the two architect proposals, A (reference-counted pointers
implemented in `hyperwm-utils`, `Pinned`, uniform `Mut<T>`) is the base. From B
we take the crate layout for the Wayland core and scanner (no build-time
dependency of the core on the scanner, hand-written core interfaces, golden
tests), the unused-files table, `Signal::new` as `const fn`, `erase_if` on
locals, and the lint idea (`cargo xtask lint-idioms`). Rejected from B:
`Rc`/`Weak`/`Box` as the pointer model (every shared field would need a
nullable-or-not decision, every unique pointer a has-weak-refs decision,
self-pointers and constructor bodies would move, and 21 destroy-time listeners
that dereference the dying object could not be written), `Cell`-vs-`RefCell`
per field (a decision per member), dropping the `I` prefix of interface traits
(five `IFoo`/`Foo` collisions).

## 0. The checklist

1. One module is one `.rs` file (section 13), named after the type or the
   protocol it implements.
2. Use the tables below. Where a row says "panics", keep it: it is an
   observable failure with a location.
3. Every deviation from a table gets a comment on the line (one line, says
   what and why). Unfinished code gets a `// TODO: <what>`. Both are
   greppable; nothing else marks deviations.
4. Never hold a `Mut` borrow across a call that can reach another object
   (section 2). Never store a `Pinned` (section 1).
5. Build, `cargo test`, `cargo clippy --all-targets -- -D warnings`, and
   `cargo check --target x86_64-unknown-linux-gnu` must pass for every file
   you finish.

## 1. Smart pointers (`hyperwm_utils::memory`)

| Role | Rust |
|---|---|
| shared pointer | `Sp<T>` (nullable, `Deref`; a null deref panics) |
| weak pointer | `Wp<T>` (no `Deref`; `.pin()`, `.try_pin()`, `.lock()`) |
| unique pointer | `Up<T>` (`Deref` only, never `DerefMut`) |
| atomic shared and weak pointers | `Asp<T>` / `Awp<T>` (nullable wrappers over `Arc`/`sync::Weak`, same method names) |
| creating a shared object | `make_shared(T::new(args))` |
| creating a unique object | `make_unique(T::new(args))` |
| a constructor that captures or passes the object itself | `make_shared_cyclic(\|this\| T::new(this, args))` / `make_unique_cyclic(...)` |
| creating an atomic shared object | `make_atomic_shared(T::new(args))` |
| a null pointer | `Sp::null()` / `Sp::default()` (same for `Wp`, `Up`, `Asp`, `Awp`) |
| testing for null | `p.valid()` / `!p.valid()` / `p.is_null()` |
| calling through an `Sp` or `Up` local or plain field | `p.foo()` |
| calling through a `Wp`, or any pointer inside `Mut` or a global | `p.pin().foo()` (panics on null) |
| calling only when the weak pointer is alive | `if let Some(x) = wp.try_pin() { x.x }` |
| locking, expiry, validity | `wp.lock()` / `wp.expired()` / `wp.valid()` (`lock()` on a unique target returns null) |
| making a weak pointer | `sp.downgrade()` / `up.downgrade()` (also `Wp::from(&sp)`) |
| resetting | `p.reset()` on locals; `self.field.reset()` on `Mut` fields |
| the strong count | `p.strong_ref()` |
| comparing with an object | `p.points_to(self)` |
| an optional reference | `p.try_deref()` (`Option<&T>`); never spelled `get()` because that would shadow the pointee's `get()` |
| an address for logs | `p.addr()` |
| comparing any mix of `Sp`/`Wp`/`Up`, any `T`/`U`, hashing, ordering | `==` across `Sp`/`Wp`/`Up`, `Hash`, `Ord`: all keyed on the control block |
| converting a pointer to an interface pointer | `upcast!(p, dyn IBase)` (also for `Wp` and `Up`). Never on the constructor's own `this` inside `make_*_cyclic`: `upcast!` needs `try_pin`, which fails while the object is Constructing, so it returns a null `Wp` (a protocol built that way never receives binds). Pass `this.clone()` to the generic `WaylandProtocolBase::new` instead |
| a checked cast (down and across) | `dynamic_pointer_cast::<U, _>(&p)` (for `Sp` and `Wp`) |
| a cast to a type the caller knows | `reinterpret_pointer_cast::<U, _>(&p)` (checked; panics on a wrong type) |
| numeric conversions | `as` casts / `T::from` / `to_bits`/`from_bits` |
| a non-owning reference parameter | `&Foo`, or `Option<&Foo>` when it can be null |
| a back reference stored in a field, the object itself stored in a member | `Wp<Foo>` |

**Lifetime model.** One non-atomic control block per object holds a strong
count (shared by `Sp`, `Up` and `Pinned`), a weak count and a lockable flag.
States: Constructing → Alive → InDestructor → (AwaitingDrop) → Dropping → Dead.

- `lock()` works only while Alive and lockable (never for `Up` targets).
- `try_pin()`/`pin()` work while Alive, InDestructor or AwaitingDrop, so they
  work for `Up` targets and inside the destructor.
- `valid()` is true until the data is gone. `expired()` is true from the start
  of destruction.
- When the strong count reaches 0, `Object::destructor(&self)` runs. If a pin
  exists when it finishes, the field drop waits for the last pin (this needs no
  comment; it is the global rule). While the fields drop, `try_pin()` returns
  `None`.
- `Sp`/`Wp`/`Up`/`Pinned` are `!Send`. Threads use `Asp`/`Awp` and channels.

**Rules**
- Every type stored in `Sp`/`Up` implements `Object`. Without destruction
  logic: `impl Object for Foo {}`. Common std types already implement it.
- Never store a `Pinned` in a struct, a collection or a closure. It lives for
  a statement or a short local scope (`let this = this.pin();` at the top of
  a closure body is the normal form).
- `Sp::deref` panics on null. Check for null first where the pointer can be
  null; do not add a check where it cannot.
- Constructors: `fn new(args) -> Self`, called inside `make_shared(...)`. If
  the body captures or hands out `this`, the signature is
  `fn new(this: &Wp<Self>, args) -> Self`, used with `make_shared_cyclic`, and
  closures capture `this.clone()`. The body works on a local `s` built from
  the field initialisers: `let s = Self { ... }; <body on s>; s`. `this`
  cannot be locked or pinned during construction; if a constructor body must
  call out with the object already shared, move those statements into
  `create()` right after `make_shared*` and say in a comment that the body
  needs a shared `this`.
- The object's weak pointer to itself is the field `self_: Mut<Wp<Self>>`.
  Assign it after creation: `p_ls.self_.set(p_ls.downgrade());`. Use:
  `self.self_.lock()`, or `self.self_.get()` to pass it on.

```rust
let p_ls: LayerSurfaceSp = make_shared_cyclic(|this| LayerSurface::new(this, resource.clone()));
p_ls.self_.set(p_ls.downgrade());
if p_monitor.mirror_of.valid() { p_monitor = state::monitor_state().monitors().at(0); }
return dynamic_pointer_cast::<LayerSurface, _>(&v);
```

## 2. Interior mutability: `Mut<T>`

Objects are mutated through shared pointers. **Every data member of a type
reachable through `Sp`/`Wp`/`Up`/a global is `Mut<T>`**, unless it is never
written after construction (plain field) or is itself interior-mutable
(`SignalT`, `Mut`, a generated wrapper held in `Sp`). Plain value structs
(such as the surface state) stay plain Rust structs with `pub` fields and are
mutated through the enclosing member's `Mut`.

| Operation | Rust |
|---|---|
| read | `self.foo.get()` (clones; cheap for Copy, `Sp`, `Wp`, `String` is fine) |
| write | `self.foo.set(v)` (the old value is dropped **after** the borrow ends) |
| exchange | `self.foo.replace(v)` |
| write a struct member | `self.foo.borrow_mut().bar = v;` (one statement, one borrow) |
| test a struct member | `if self.foo.borrow().bar {`: an `if` condition ends its temporaries before the block |
| call through a pointer member | `self.foo.pin().baz()`: the borrow ends inside `pin`, the pin lives for the statement |
| lock, test, expiry of a pointer member | `self.foo.lock()` / `self.foo.valid()` / `self.foo.expired()` |
| reset a pointer member | `self.foo.reset()` |
| vector push and pop | `self.vec.push(x)` / `self.vec.pop()` |
| indexing | `self.vec.at(i)` (by value) |
| removing matching elements | `self.vec.erase_if(pred)` (removed elements drop after the borrow ends) |
| any, find | `self.vec.any(p)` |
| find an element or an index | `self.vec.find(p)` / `self.vec.position(p)` |
| iterating while calling out | `for x in self.vec.snapshot() { ... }` |
| clear, length, emptiness | `self.vec.clear()` / `.len()` / `.is_empty()` |
| optional member | `self.opt.is_some()` |
| in constructors and `Drop` (`&mut self`) | `self.foo.get_mut()` (no borrow flag) |

**Borrow pitfalls (part of every agent prompt):**
- Temporaries live until the end of the statement, and in the heads of
  `if let`, `while let`, `match` and `for` they live for the **whole body**.
  Never write `for x in self.v.borrow().iter()` or
  `if let Some(p) = self.foo.borrow().as_ref()` when the body calls out. Bind
  an owned value first: `let v = self.v.snapshot();` / `let p = self.foo.get();`.
- Never bind a `Ref`/`RefMut` to a variable across a call to another object,
  a signal emission, a callback or the drop of a possibly-last `Sp`/`Up`.
- `drop(std::mem::take(&mut *cell.borrow_mut()))` drops **inside** the
  borrow; write `let old = ...; drop(old);`. The `Mut<Vec>` helpers do this.
- Closures given to `with`/`with_mut`/`erase_if`/`any`/`find` must not call out.
- Breaking a rule gives a `RefCell` "already borrowed" panic at the caller's
  line (`#[track_caller]`), never UB. `cargo xtask lint-idioms` (to be written
  by the xtask owner) greps for the dangerous forms: `.borrow()` or
  `.borrow_mut()` in a `for`/`if let`/`while let`/`match` head, a `let` bound
  to a borrow without a trailing `// leaf` comment, and `*x.borrow_mut() =`.

## 3. Signals and listeners (`hyperwm_utils::signal`)

| Use | Rust |
|---|---|
| a signal without, with one and with two arguments | `SignalT<()>` / `SignalT<A>` / `SignalT<(A, B)>` |
| listeners that modify the argument | `SignalT<T>` with `listen_mut(\|v\| ...)` + `emit_ref(&mut v)` |
| listeners that only read the argument | `SignalT<T>` (by value; handlers get `&T`) |
| the handle of a registered listener | `ListenerHandle` (= `Sp<SignalListener>`; dropping it unregisters) |
| emitting | `sig.emit(())` / `sig.emit(a)` / `sig.emit((a, b))` |
| a listener that calls back into the object | `self.listeners.borrow_mut().x = sig.listen(move \|_\| this.pin().on_x());` with `this: Wp<Self>` cloned before |
| a listener with an argument | `.listen(move \|r\| { let this = this.pin(); ... })` |
| a listener that lives as long as the signal | `sig.listen_static(f)` |
| forwarding to another signal (same arguments) | `sig.forward(this.map_ref(\|o\| &o.events.other))` (a `Wp` projected to the target signal) |
| forwarding to another signal (different arguments) | `sig.forward_with(target_wp, \|a\| b)` |
| the events of an object | plain field `events: FooEvents` with `#[derive(Default)]`, no `Mut` |
| the listeners of an object | `listeners: Mut<FooListeners>` (`#[derive(Default)]`, fields `ListenerHandle`) |
| several listeners | `Mut<Vec<ListenerHandle>>` |

Emission (covered by `tests/signal_signal.rs`): snapshot the statics, lock the
live listeners, skip any whose only strong ref is the snapshot (removed during
this emission), call, drop the snapshot, call the statics. Listeners added
during an emission run from the next one. Handlers are `Fn`; state they mutate
lives in `Mut`/`Cell`. If a handler destroys the signal's owner, destruction
waits for the emitter's pin and the remaining listeners still fire
(`signal_signal_destroyed`). A listener on `destroy` may still pin the dying
object through a `Wp` (`memory_destructor_phases`).

## 4. Callbacks and captures

- A callback that needs the object captures `let this = self.self_.get();` (a
  `Wp<Self>`) and uses `this.pin()` where the object must be alive,
  `this.try_pin()` where it may be gone. Objects without a self pointer get
  one (`self_: Mut<Wp<Self>>` set in `create()`), or are built with
  `make_*_cyclic`.
- A strong capture (`self.self_.lock()`) stays a strong `Sp` capture. A cycle
  is a leak and stays one.
- A stack-scoped, non-escaping closure (iterator predicates) is an ordinary
  borrowing closure.
- A stored callback is `Mut<Option<Rc<dyn Fn(Args) -> R>>>`. Call:
  `if let Some(f) = self.cb.get() { f(args) }` (the clone lets the callback
  replace or clear itself). Never `Box` for stored callbacks. A callback that
  is passed but not stored is `impl Fn(..)` / `&dyn Fn(..)`.
- There are no `void*` user pointers; closures capture. Type-erased data is
  `Rc<dyn Any>`.

## 5. Globals and singletons

- A process-wide object is declared with
  `global!(pub static G_COMPOSITOR: Compositor);` (a thread-local `Global<T>`;
  declared in the file that defines the type).
  - reading: `G_COMPOSITOR.pin().wl_display.get()`
  - creating: `G_COMPOSITOR.set(make_unique(..))`
  - testing and resetting: `G_COMPOSITOR.valid()`, `G_COMPOSITOR.reset()`
  - an unset `pin()` panics with the global's name
- A protocol object is a global in the file that defines it:
  `global!(pub static PROTO_COMPOSITOR: WlCompositorProtocol);`; use
  `PROTO_COMPOSITOR.pin().x`.
- A function singleton (`pub fn focus_state() -> Sp<FocusState>`) is backed by
  a `thread_local!` holding the `Sp`, created on first use.
- Never cache a global's pin or `Sp` in a field; fetch it again at each use.
- Teardown calls `reset()` explicitly, in a fixed order. Thread-local
  destructors are never relied on (their behavior differs between libcs).

## 6. Hierarchies and interfaces

- An interface or abstract base is a trait `IFoo: Castable`. **The `I`
  prefix is kept** (68 interfaces, 5 of which collide with concrete types).
- The data members of an abstract base go into `struct FooBase` (`IView` →
  `ViewBase`), embedded by value as field `base` (or `view` when several
  bases) in each concrete type; the trait gets `fn view_base(&self) -> &ViewBase;`.
- A required method is a required trait method. A method with a default body
  is a default method delegating to
  `pub fn i_view_<method>_base(this: &(impl IView + ?Sized))`; an override calls
  it where the base behaviour is wanted. A method that must not be overridden is
  a default trait method with the doc line `/// Not meant to be overridden.`
- Several bases: one embedded base struct per distinct base, one `impl` per
  trait, and `impl_castable!(LayerSurface: dyn IView, dyn IAlphaModifiable, dyn PopupOwner)`
  listing every base. `dynamic_pointer_cast` then handles downcasts and
  cross-casts.
- A base is built in the field initialiser: `view: ViewBase::new(WlSurface::create())`.
- Destructors: the type's own body runs first, then explicit base
  `foo_base_destructor(&self)` calls in reverse declaration order.
- A constructor function is an associated `pub fn create(...) -> LayerSurfaceSp`.
- Pointer aliases stay aliases: `WindowSp` (= `Sp<Window>`), `WindowWp`
  (= `Wp<Window>`), `LayerSurfaceSp`, `MonitorSp`, ...
- Visibility: public → `pub`, crate-internal → `pub(crate)`, private → private.
- Generic code uses generics; operators use `std::ops`/`PartialEq`/`PartialOrd`;
  formatting uses `Display`.
- Overloads get one name plus a suffix naming the differing parameter
  (`destroy_resource_surface`, `destroy_resource_region`). Default arguments
  are written at the call sites.

## 7. Value types, enums, options

- Optional values are `Option<T>` (`unwrap_or`, `is_some()`, `.unwrap()`).
- A sum type is an `enum` with one variant per alternative (`if let`,
  `match`, `matches!`). Fallible results are `Result<T, E>`.
- Enums are `enum ViewType` with CamelCase variants after stripping the longest
  common prefix (`VIEW_TYPE_LAYER_SURFACE` → `ViewType::LayerSurface`).
  `#[repr(u8/u32)]` when the code does arithmetic or indexing on them.
- Flag sets are `bitflags`.
- Bit-field dirty sets (`updated.bits.buffer`, `updated.all`) are a struct of
  `bool`s with the same names plus `any()`/`clear()`.
- Protocol enums (generated) are **open newtypes** `pub struct WlOutputTransform(pub u32)`
  with associated consts; clients may send any value.
- Numeric types: `i32`, `u32`, `usize`, `f32`, `f64`. Conversions are explicit
  `as` casts (float→int saturates). Unsigned wrap that the logic relies on
  (serials, ids, hashes) uses `wrapping_*`. `vec[i]` panics; use `.get(i)` only
  where the index is checked. `clamp` with `lo > hi` possible uses
  `hyperwm_utils::math::clamp`.
- Parsing user input is not `str::parse`: leading whitespace, prefix parsing and
  error behaviour follow `hyperwm_utils::string::{stoi, stof, stol}` (returning
  `Result`); use them wherever user input is parsed.

## 8. Containers and algorithms

| Need | Rust |
|---|---|
| sequences | `Vec` / `VecDeque` (`VecDeque` when popping from the front) |
| ordered maps and sets | `BTreeMap` / `BTreeSet` |
| hashed maps and sets | `HashMap` / `HashSet`; `BTreeMap`, or sort, when iteration order is observable (IPC, config dumps) |
| fixed arrays and slices | `[T; N]` / `&[T]` |
| strings | `String`, `&str`; paths `PathBuf`/`&Path`; client strings decoded lossily |
| erasing from a local vector | `hyperwm_utils::memory::erase_if(&mut v, p)` (the predicate selects what is removed; `retain` is inverted) |
| find, any, all, count | `.iter().position(p)` / `.any` / `.all` / `.filter(p).count()` |
| sorting with a "less" predicate | `hyperwm_utils::misc::sort_by_less(&mut v, \|a, b\| a < b)` (stable; takes a boolean comparator as is) |
| reverse iteration | `.iter().rev()` |
| pushing a new shared element and keeping it | `let r = make_shared(..); v.push(r.clone());` |
| formatting | `format!` (`{:.2}`, `{}`; `Display` for custom types) |

## 9. Destruction

- Destruction logic is `impl Object for Foo { fn destructor(&self) { body } }`.
  Members are then dropped by Rust in declaration order; where the reverse order
  matters, `reset()`/`take()` them explicitly at the end of `destructor` in
  reverse order with a comment saying why.
- Pure resource wrappers that never call out (`os::FileDescriptor` over
  `OwnedFd`, mmaps, event sources) use `Drop`.
- A member held by value whose destruction calls out becomes `Up<Member>`
  (same lifetime, gets `Object::destructor`).
- A scope guard is `hyperwm_utils::ScopeGuard` (`Option<Box<dyn FnOnce()>>` run
  in `Drop`).
- There are no intrusive lists or arrays: lists are `Vec`, listeners are
  `ListenerHandle`, byte arrays are `Vec<u8>`, fixed-point numbers are `Fixed`.

## 10. Logging, asserts, errors

- Logging: `log!(Debug, "LayerSurface {:x} on {}", r.addr(), name)`. The macro
  passes `module_path!()` as the location. Format specs are Rust's.
- `rassert!(expr, fmt, ...)`: logs, runs the crash-reporter path, then
  `std::process::abort()`. A plain assertion is `rassert!(x, "?")`;
  `assert!` and `debug_assert!` otherwise.
- A recoverable failure is a `Result` with `?` at the same layer and `match` at
  the handling site. An unrecoverable failure is `panic!` with a message, or
  `std::process::exit(code)` where the program exits.
- Panics unwind in every profile (docs/ARCHITECTURE.md, section 2: the embedded
  shell's isolation needs unwinding). The crash reporter is a panic hook with
  `std::backtrace`.

## 11. Event loop and timers

- The event loop is `hyperwm_wayland_server::EventLoop` (docs/API.md).
- The event loop manager and its timers run on it: timerfd through `add_fd`,
  later work through `add_idle`, readable waiters through `add_fd`.
- A timer is `EventLoopTimer::new(timeout, Rc<dyn Fn(Sp<EventLoopTimer>)>)`;
  data is captured.
- Event sources are `Mut<Option<EventSource>>`, removed explicitly with
  `.remove()`. Sources are not RAII (an ignored idle handle must not cancel the
  callback).
- Time points are `SteadyTp` on
  `rustix::time::clock_gettime(ClockId::Monotonic)` (they convert to protocol
  milliseconds and timespecs); durations are `Duration`.
- Threads talk to the loop through an eventfd or pipe registered with
  `add_fd`, plus `std::sync::mpsc`. Only `Send` data crosses (`Asp`,
  `Arc<Mutex<_>>`).

## 12. Naming

- Types are PascalCase without prefixes: `Foo`, `FooState`, `FooKind`; traits
  keep `IFoo`; the generated client side of a protocol is `CcFoo`.
- Acronyms become words: `WlSurfaceResource`, `XdgToplevelResource`,
  `DrmSyncobj..`.
- Fields are snake_case (`foo_bar`); Rust keywords get a trailing `_` (`type_`,
  `move_`, `ref_`); the self pointer is `self_`.
- Functions and locals are snake_case (`on_commit`, `p_ls`); constants of a
  local scope are lowercase (`pmonitor`, `workspaceid`).
- Constants are SCREAMING_SNAKE (`const HYPERWM_VERSION`).
- Directories become modules by file path: `crate::desktop::view::layer_surface::LayerSurface`.
- **Generated protocol types are always written with their protocol module**
  (`wayland::WlSurface`, `xdg_shell::XdgToplevel`) and never glob-imported, so
  the desktop's `WlSurface` and the generated `wayland::WlSurface` never
  collide.

## 13. File layout, header comments, tests

- One Rust file per module (a header-only module also gets one). Directory names
  are snake_case; file names split CamelCase words and acronym runs
  (`xdg_shell`, `wl_surface`, `anr_manager`, `event_loop`):
  - `crates/compositor/src/desktop/view/layer_surface.rs`
  - `crates/compositor/src/protocols/core/compositor.rs`
  - `crates/compositor/src/managers/input/input_manager.rs`
  - `crates/backend/src/backend/drm/drm.rs`
  - `crates/utils/src/signal/signal.rs`
- A directory becomes `mod.rs`. Where a file name equals its directory name,
  the file is `<dir>/<name>.rs` with `#[allow(clippy::module_inception)] pub mod <name>;`.
  A file whose snake name is a Rust keyword gets a trailing `_` (`type_.rs`).
- Where a Rust idiom replaces a module of another language, there is no file for
  it, and the mapping is listed here so that it stays complete:

  | replaced | by |
  |---|---|
  | the control block and `Object` | `crates/utils/src/memory/impl_base.rs` |
  | shared, weak, unique and atomic pointers and casts | `memory/shared_ptr.rs`, `weak_ptr.rs`, `unique_ptr.rs`, `casts.rs`, `atomic.rs` |
  | pinned guards, the interior mutability cell, globals | `memory/pinned.rs`, `memory/mut_cell.rs`, `memory/global.rs` |
  | signals and listeners | `signal/listener.rs`, `signal/signal.rs` |
  | intrusive lists, arrays and signals of libwayland | `Vec`, `Vec<u8>`, `SignalT` |
  | the protocol code generator | `crates/scanner` (Rust text generator, docs/API.md) |

- Header of every file that is derived from third-party code (first lines):
```rust
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
```
  Use the SPDX identifier of the licence the origin carries (`BSD-3-Clause`,
  `MIT`, `HPND-sell-variant`, `Apache-2.0`). `NOTICE` names each origin and its
  copyright; the licence texts are in `LICENSES/`. The same two lines in the
  file's comment syntax (`//` for Rust, GLSL and C headers, `<!-- -->` for XML
  after the `<?xml ?>` declaration, `#` for TOML) head every other derived file.
  Lines that describe the file in HyperWM's terms or name its owner may follow
  after an empty comment line. Files that are HyperWM's own code carry no
  third-party notice.
- Tests:
  - A module's tests are `crates/<crate>/tests/<dir>_<file>.rs` (public API
    only), or a `#[cfg(test)] mod tests` at the bottom of the file when the test
    needs private items.
  - A test case is `#[test] fn suite_name()`. A suite whose cases share static
    helpers becomes one `#[test]` per helper, in helper order
    (`signal_listener_added`).
  - Assertions: `assert_eq!`, `assert!`, `assert!((a - b).abs() <= e)` for
    approximate values, `#[should_panic(expected = "...")]` or
    `assert!(r.is_err())` for failures, `fn setup() -> Fixture` for fixtures.
  - Captured locals become `Rc<Cell<_>>`.
  - Temporary files and sockets go under `env!("CARGO_TARGET_TMPDIR")`.
    Wayland tests use `Display::create_client` over a socketpair, never
    `WAYLAND_DISPLAY` or the real `XDG_RUNTIME_DIR`. Globals are thread-local,
    so every `#[test]` starts with empty `G_*` slots.

## 14. Portability (musl and glibc, no -isms)

- Only Rust std plus the POSIX/Linux parts of `rustix` (preferred) and `libc`:
  epoll, timerfd, eventfd, signalfd (`libc`; rustix has no wrapper),
  memfd_create, SO_PEERCRED, SCM_RIGHTS, flock, sigaction, mmap.
- `libc::ioctl`'s request type differs (`c_ulong` on glibc, `c_int` on musl):
  DRM/evdev ioctls go through `rustix::ioctl`. No `target_env` branches.
- Banned: execinfo `backtrace` (use `std::backtrace`), GNU `strerror_r`
  (`io::Error::from_raw_os_error`), `secure_getenv` (`std::env::var_os`),
  `dlvsym`/`RTLD_DEEPBIND`, `mallinfo`/`malloc_trim`/`mallopt` (the malloc
  threshold is a documented no-op), `program_invocation_name`
  (`std::env::args_os().next()`), glibc symbol versions, `qsort_r`, `wordexp`
  (the helper that expands words has a Rust implementation of the subset used).
- Seat and session code: a small trait with a pure Rust seatd protocol client
  and an `org.freedesktop.login1` D-Bus client (logind and elogind), both
  tested; no sd-bus, no systemd-only paths. `sd_notify` is a plain `sendto` on
  `$NOTIFY_SOCKET`, optional.
- Never rely on `dlclose` unloading (a no-op on musl), on thread-local
  destructors, or on locale (never `setlocale` for numerics).
- No shell scripts or make: generation runs from `build.rs`, tasks are
  `cargo xtask`. Stable Rust, nothing newer than 1.99. Prove both targets with
  `cargo check --target x86_64-unknown-linux-gnu` on the musl host.
- Miri over `crates/utils/src/memory` and `signal` is a required gate before
  the compositor crate starts (the only `unsafe` in the pointer model is there).
