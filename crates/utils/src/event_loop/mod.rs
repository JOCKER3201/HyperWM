//! The event loop.
//!
//! A strictly single-threaded event loop with fd sources, timers, idles,
//! post-dispatch hooks and a thread-safe executor. Only the epoll backend
//! exists (docs/CONVENTIONS.md, section 14).

pub mod backend;
#[allow(clippy::module_inception)]
pub mod event_loop;
pub mod event_mask;
pub mod executor;
pub mod fd_source;
pub mod post_dispatch_hook;
pub mod timer;

pub use backend::backend::{BackendEvent, BackendEventType, EventLoopBackend};
pub use event_loop::{EventLoop, IEventLoop};
pub use event_mask::{EventMask, FdEventMask};
pub use executor::{ExecutorState, ILoopExecutor, LoopExecutor};
pub use fd_source::{FdCallback, FdSource, IFdSource};
pub use post_dispatch_hook::{IPostDispatchHook, PostDispatchHook};
pub use timer::{Duration, ITimer, Timer, TimerCallback, Timestamp};
