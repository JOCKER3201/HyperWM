// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Callbacks are `Rc<dyn Fn>` (`FdCallback`, `TimerCallback`, and
// `Rc<dyn Fn()>` for post-dispatch hooks) and idles are `Box<dyn FnOnce()>`
// (docs/CONVENTIONS.md section 4); none of them can be empty, so no "without a
// callback" checks exist. Executor posts are `Box<dyn FnOnce() + Send>`.
// `IEventLoop::create()` is `<dyn IEventLoop>::create()`.
// Sources are kept in a `HashMap`; the backend wake function does not capture
// the backend pointer (see backend.rs). Panics leaving a callback unwind through
// the loop; scope guards restore the dispatch state on unwind.

use std::collections::{HashMap, VecDeque};
use std::os::fd::RawFd;
use std::rc::Rc;
use std::sync::Arc;

use super::backend::backend::{BackendEventType, EventLoopBackend, signal_wake_fd};
use super::event_mask::{EventMask, FdEventMask};
use super::executor::{ExecutorState, ILoopExecutor, LoopExecutor};
use super::fd_source::{FdCallback, FdSource, IFdSource};
use super::post_dispatch_hook::{IPostDispatchHook, PostDispatchHook};
use super::timer::{Duration, ITimer, Timer, TimerCallback, Timestamp};
use crate::animation::animated_variable::steady_now;
use crate::memory::{Asp, Castable, Mut, Object, Sp, Up, Wp, make_atomic_shared, make_shared};
use crate::os::FileDescriptor;
use crate::utils::ScopeGuard;
use crate::{impl_castable, upcast};

// A broken or permanently ready level-triggered source must not starve idles,
// post-dispatch hooks, or executor work forever.
const MAX_EVENTS_PER_DISPATCH: usize = 256;

fn validate_mask(mask: FdEventMask) -> Result<(), String> {
    if (mask & EventMask::Hup).is_set() || (mask & EventMask::Error).is_set() {
        return Err("HUP and ERROR are reported events and cannot be requested".to_string());
    }
    Ok(())
}

/// A strictly single-threaded event loop. Nothing in this event loop is thread-safe,
/// and everything is dispatched synchronously.
/// For executing on the loop from another thread, use an Executor.
pub trait IEventLoop: Castable {
    /// The event loop takes ownership of fd. HUP and ERROR are reported while the
    /// source is enabled and must not be included in mask. An empty mask disables the
    /// source completely. Readiness callbacks must make progress because
    /// dispatch() drains level-triggered events until quiet (with a fairness limit).
    fn add_fd(
        &self,
        fd: FileDescriptor,
        mask: FdEventMask,
        callback: FdCallback,
    ) -> Result<Sp<dyn IFdSource>, String>;

    /// Timers are weakly owned by the loop. Dropping the returned pointer cancels
    /// the timer. A fired timer is disarmed and can be rearmed from its callback.
    fn add_timer(&self, timeout: Option<Duration>, callback: TimerCallback) -> Sp<dyn ITimer>;

    /// Idles added by another idle are deferred to the next dispatch cycle.
    fn add_idle(&self, f: Box<dyn FnOnce()>);

    /// Hooks are weakly owned by the loop and run after the idle callback snapshot.
    fn add_post_dispatch(&self, callback: Rc<dyn Fn()>) -> Sp<dyn IPostDispatchHook>;

    /// This is the only event-loop object intended for cross-thread use.
    fn executor(&self) -> Asp<dyn ILoopExecutor>;

    /// The returned poll-readable descriptor remains owned by the event loop.
    fn fd(&self) -> RawFd;
    fn dispatch(&self) -> Result<(), String>;
    fn enter_loop(&self) -> Result<(), String>;
    /// To stop the loop from another thread, post a stop() call through executor().
    fn stop(&self);
}

impl dyn IEventLoop {
    pub fn create() -> Result<Sp<dyn IEventLoop>, String> {
        let loop_ = make_shared(EventLoop::new());
        loop_.set_self(loop_.downgrade());
        loop_.init()?;
        Ok(upcast!(loop_, dyn IEventLoop))
    }
}

pub struct EventLoop {
    backend: Mut<Up<EventLoopBackend>>,
    next_id: Mut<usize>,
    dispatching: Mut<bool>,
    running: Mut<bool>,
    pending_error: Mut<Option<String>>,

    self_: Mut<Wp<EventLoop>>,

    sources: Mut<HashMap<usize, Sp<FdSource>>>,
    timers: Mut<Vec<Wp<Timer>>>,
    post_hooks: Mut<Vec<Wp<PostDispatchHook>>>,
    idles: Mut<VecDeque<Box<dyn FnOnce()>>>,

    executor_state: Mut<Asp<ExecutorState>>,
    executor: Mut<Asp<dyn ILoopExecutor>>,
}

impl Default for EventLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl EventLoop {
    pub fn new() -> Self {
        Self {
            backend: Mut::new(Up::null()),
            next_id: Mut::new(1),
            dispatching: Mut::new(false),
            running: Mut::new(false),
            pending_error: Mut::new(None),
            self_: Mut::new(Wp::null()),
            sources: Mut::new(HashMap::new()),
            timers: Mut::new(Vec::new()),
            post_hooks: Mut::new(Vec::new()),
            idles: Mut::new(VecDeque::new()),
            executor_state: Mut::new(Asp::null()),
            executor: Mut::new(Asp::null()),
        }
    }

    pub fn set_self(&self, self_: Wp<EventLoop>) {
        self.self_.set(self_);
    }

    pub fn init(&self) -> Result<(), String> {
        let backend = EventLoopBackend::create()?;
        let wake_handle = backend.pin().wake_handle();
        self.backend.set(backend);

        let state = make_atomic_shared(ExecutorState::new());
        state.lock().wake = Some(Box::new(move || signal_wake_fd(&wake_handle)));
        self.executor_state.set(state.clone());

        let executor: Arc<dyn ILoopExecutor> = Arc::new(LoopExecutor::new(state));
        self.executor.set(Asp::from(executor));
        Ok(())
    }

    pub fn update_source_mask(&self, source: &FdSource, mask: FdEventMask) -> Result<(), String> {
        let found = self.sources.borrow().get(&source.id()).cloned();
        match found {
            Some(found) if found.points_to(source) => {}
            _ => return Err("file descriptor source has been removed".to_string()),
        }

        validate_mask(mask)?;

        let fd = source.fd().get();
        self.backend.pin().update_fd(source.id(), fd, mask)
    }

    pub fn remove_source(&self, source: &FdSource) {
        let found = self.sources.borrow().get(&source.id()).cloned();
        let keep_alive = match found {
            Some(found) if found.points_to(source) => found,
            _ => return,
        };

        let fd = source.fd().get();
        self.backend.pin().remove_fd(source.id(), fd);
        let removed = self.sources.borrow_mut().remove(&source.id());
        drop(removed);
        keep_alive.detach();
    }

    pub fn timer_changed(&self, cleanup: bool) {
        if !self.backend.valid() {
            return;
        }

        // A timer destructor calls this while its shared-pointer control block is still
        // active. Do not drop that timer's last weak reference from inside its destructor.
        if cleanup {
            self.timers.erase_if(|timer| timer.expired());
        }

        let mut next: Option<Timestamp> = None;
        for weak_timer in self.timers.snapshot() {
            let timer = weak_timer.lock();

            if timer.is_null() {
                continue;
            }
            let Some(expires_at) = timer.expires_at() else {
                continue;
            };

            if next.is_none_or(|next| expires_at < next) {
                next = Some(expires_at);
            }
        }

        let result = self.backend.pin().arm_timer(next);
        if let Err(error) = result {
            self.pending_error.set(Some(error));
            self.wake_idle();
        }
    }

    fn add_fd_internal(
        &self,
        fd: FileDescriptor,
        mask: FdEventMask,
        callback: FdCallback,
    ) -> Result<Sp<FdSource>, String> {
        if !fd.is_valid() {
            return Err("cannot add an invalid file descriptor".to_string());
        }
        validate_mask(mask)?;

        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let source = make_shared(FdSource::new(self.self_.get(), id, fd, mask, callback));
        let source_fd = source.fd().get();
        self.backend.pin().add_fd(id, source_fd, mask)?;

        self.sources.borrow_mut().insert(id, source.clone());
        Ok(source)
    }

    fn dispatch_cycle(&self, timeout: i32) -> Result<(), String> {
        let keep_alive = self.self_.lock();
        if keep_alive.is_null() {
            return Err("event loop is being destroyed".to_string());
        }
        if self.dispatching.get() {
            return Err("event loop dispatch is not reentrant".to_string());
        }

        let this = self.self_.get();
        let _dispatch_guard = ScopeGuard::new(move || {
            if let Some(this) = this.try_pin() {
                this.dispatching.set(false);
                if !this.idles.borrow().is_empty() {
                    this.wake_idle();
                }
            }
        });
        self.dispatching.set(true);

        if let Some(error) = self.pending_error.get() {
            return Err(error);
        }

        self.drain_ready(timeout)?;
        if let Some(error) = self.pending_error.get() {
            return Err(error);
        }

        self.dispatch_idles();
        self.dispatch_post_hooks();
        Ok(())
    }

    fn drain_ready(&self, mut timeout: i32) -> Result<(), String> {
        let mut dispatched: usize = 0;

        loop {
            let events = self
                .backend
                .pin()
                .wait(timeout, MAX_EVENTS_PER_DISPATCH - dispatched)?;
            if events.is_empty() {
                return Ok(());
            }

            timeout = 0;
            for event in events {
                if event.type_ == BackendEventType::Timer {
                    self.dispatch_timers();
                } else if event.type_ == BackendEventType::Wake {
                    self.drain_executor();
                } else {
                    let found = self.sources.borrow().get(&event.source_id).cloned();
                    let Some(source) = found else {
                        continue;
                    };

                    if !source.mask().is_set() {
                        continue;
                    }

                    let reported =
                        event.events & (source.mask() | EventMask::Hup | EventMask::Error);
                    {
                        let this = self.self_.get();
                        let id = event.source_id;
                        let guarded = source.clone();
                        let _rearm_guard = ScopeGuard::new(move || {
                            let Some(this) = this.try_pin() else {
                                return;
                            };
                            let current = this.sources.borrow().get(&id).cloned();

                            match current {
                                Some(current) if current == guarded => {}
                                _ => return,
                            }

                            let fd = guarded.fd().get();
                            let result = this.backend.pin().rearm_fd(id, fd, guarded.mask());
                            if let Err(error) = result {
                                this.pending_error.set(Some(error));
                                this.wake_idle();
                            }
                        });

                        if reported.is_set() {
                            source.call(reported);
                        }
                    }
                }

                if let Some(error) = self.pending_error.get() {
                    return Err(error);
                }

                dispatched += 1;
                if dispatched >= MAX_EVENTS_PER_DISPATCH {
                    return Ok(());
                }
            }
        }
    }

    fn dispatch_timers(&self) {
        let this = self.self_.get();
        let _rearm_guard = ScopeGuard::new(move || {
            if let Some(this) = this.try_pin() {
                this.timer_changed(true);
            }
        });
        let now = steady_now();
        let mut expired: Vec<Sp<Timer>> = Vec::new();

        for weak_timer in self.timers.snapshot() {
            let timer = weak_timer.lock();
            if timer.valid()
                && timer
                    .expires_at()
                    .is_some_and(|expires_at| expires_at <= now)
            {
                expired.push(timer);
            }
        }

        for timer in &expired {
            if timer.strong_ref() == 1 || !timer.expired() {
                continue;
            }

            timer.fire();
        }
    }

    fn dispatch_idles(&self) {
        let idles = self.idles.take();
        for idle in idles {
            idle();
        }
    }

    fn dispatch_post_hooks(&self) {
        self.post_hooks.erase_if(|hook| hook.expired());

        let mut hooks: Vec<Sp<PostDispatchHook>> = Vec::new();
        for weak_hook in self.post_hooks.snapshot() {
            let hook = weak_hook.lock();
            if hook.valid() {
                hooks.push(hook);
            }
        }

        for hook in &hooks {
            if hook.strong_ref() > 1 {
                hook.call();
            }
        }
    }

    fn drain_executor(&self) {
        let callbacks = {
            let state = self.executor_state.get();
            let mut inner = state.lock();
            std::mem::take(&mut inner.callbacks)
        };

        for callback in callbacks {
            let callback: Box<dyn FnOnce()> = callback;
            self.add_idle(callback);
        }
    }

    fn wake_idle(&self) {
        if self.backend.valid() {
            self.backend.pin().signal_wake();
        }
    }

    fn detach_all(&self) {
        self.running.set(false);

        let mut discarded_callbacks = VecDeque::new();
        let state = self.executor_state.get();
        if state.valid() {
            let mut inner = state.lock();
            inner.active = false;
            std::mem::swap(&mut discarded_callbacks, &mut inner.callbacks);
            inner.wake = None;
        }
        drop(state);

        for weak_timer in self.timers.snapshot() {
            let timer = weak_timer.lock();
            if timer.valid() {
                timer.detach();
            }
        }

        self.backend.reset();

        let sources = self.sources.take();
        for source in sources.values() {
            source.detach();
        }
        drop(sources);

        self.timers.clear();
        self.post_hooks.clear();
        let idles = self.idles.take();
        drop(idles);
        self.executor.set(Asp::null());
        self.executor_state.set(Asp::null());
        drop(discarded_callbacks);
    }
}

impl IEventLoop for EventLoop {
    fn add_fd(
        &self,
        fd: FileDescriptor,
        mask: FdEventMask,
        callback: FdCallback,
    ) -> Result<Sp<dyn IFdSource>, String> {
        let source = self.add_fd_internal(fd, mask, callback)?;
        Ok(upcast!(source, dyn IFdSource))
    }

    fn add_timer(&self, timeout: Option<Duration>, callback: TimerCallback) -> Sp<dyn ITimer> {
        let timer = make_shared(Timer::new(self.self_.get(), timeout, callback));
        self.timers.push(timer.downgrade());
        self.timer_changed(true);
        upcast!(timer, dyn ITimer)
    }

    fn add_idle(&self, f: Box<dyn FnOnce()>) {
        self.idles.borrow_mut().push_back(f);
        if !self.dispatching.get() {
            self.wake_idle();
        }
    }

    fn add_post_dispatch(&self, callback: Rc<dyn Fn()>) -> Sp<dyn IPostDispatchHook> {
        let hook = make_shared(PostDispatchHook::new(callback));
        self.post_hooks.push(hook.downgrade());
        upcast!(hook, dyn IPostDispatchHook)
    }

    fn executor(&self) -> Asp<dyn ILoopExecutor> {
        self.executor.get()
    }

    fn fd(&self) -> RawFd {
        if self.backend.valid() {
            self.backend.pin().fd()
        } else {
            -1
        }
    }

    fn dispatch(&self) -> Result<(), String> {
        self.dispatch_cycle(0)
    }

    fn enter_loop(&self) -> Result<(), String> {
        let keep_alive = self.self_.lock();
        if keep_alive.is_null() {
            return Err("event loop is being destroyed".to_string());
        }
        if self.running.get() {
            return Err("event loop is already running".to_string());
        }

        let this = self.self_.get();
        let _running_guard = ScopeGuard::new(move || {
            if let Some(this) = this.try_pin() {
                this.running.set(false);
            }
        });
        self.running.set(true);
        while self.running.get() {
            self.dispatch_cycle(-1)?;
        }

        Ok(())
    }

    fn stop(&self) {
        self.running.set(false);
    }
}

impl Object for EventLoop {
    fn destructor(&self) {
        self.detach_all();
    }
}
impl_castable!(EventLoop: dyn IEventLoop);
