// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Captured locals are `Rc<Cell<_>>`; the mutable callback of
// `MutableCallbacksAndHangup` keeps its state in a `Cell`. A panic thrown by a
// callback is caught with `catch_unwind`. The last test posts `stop()` through
// the executor: the posted closure must be `Send`, so the weak pointer to the
// loop travels in a wrapper that is only ever used on the loop thread (the
// closure runs from `dispatch`).

use std::cell::{Cell, RefCell};
use std::os::fd::RawFd;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use hyperwm_utils::event_loop::{EventMask, FdEventMask, IEventLoop, IFdSource, ITimer};
use hyperwm_utils::memory::{Mut, Sp, Wp};
use hyperwm_utils::os::FileDescriptor;

struct Pipe {
    read: FileDescriptor,
    write: FileDescriptor,
}

fn fd(raw: RawFd) -> FileDescriptor {
    // SAFETY: `raw` is a descriptor created by the caller and owned by nothing else.
    unsafe { FileDescriptor::from_raw(raw) }
}

fn configure_fd(fd: RawFd) {
    // SAFETY: plain fcntl calls on an open descriptor.
    unsafe {
        let descriptor_flags = libc::fcntl(fd, libc::F_GETFD);
        assert!(descriptor_flags >= 0);
        assert_eq!(
            libc::fcntl(fd, libc::F_SETFD, descriptor_flags | libc::FD_CLOEXEC),
            0
        );

        let status_flags = libc::fcntl(fd, libc::F_GETFL);
        assert!(status_flags >= 0);
        assert_eq!(
            libc::fcntl(fd, libc::F_SETFL, status_flags | libc::O_NONBLOCK),
            0
        );
    }
}

fn make_pipe() -> Pipe {
    let mut fds = [-1; 2];
    // SAFETY: `fds` has room for two descriptors.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    configure_fd(fds[0]);
    configure_fd(fds[1]);
    Pipe {
        read: fd(fds[0]),
        write: fd(fds[1]),
    }
}

fn make_socket_pair() -> [FileDescriptor; 2] {
    let mut sockets = [-1; 2];
    // SAFETY: `sockets` has room for two descriptors.
    assert_eq!(
        unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, sockets.as_mut_ptr()) },
        0
    );
    configure_fd(sockets[0]);
    configure_fd(sockets[1]);
    [fd(sockets[0]), fd(sockets[1])]
}

fn readable(fd: RawFd) -> bool {
    readable_timeout(fd, 1000)
}

fn readable_timeout(fd: RawFd, timeout: i32) -> bool {
    let mut poll_fd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    unsafe { libc::poll(&mut poll_fd, 1, timeout) == 1 && (poll_fd.revents & libc::POLLIN) != 0 }
}

fn read_byte(fd: RawFd) -> isize {
    let mut byte = 0u8;
    // SAFETY: one-byte buffer.
    unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) }
}

fn write_bytes(fd: RawFd, bytes: &[u8]) -> isize {
    // SAFETY: valid buffer of `bytes.len()` bytes.
    unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) }
}

fn readable_mask() -> FdEventMask {
    EventMask::Readable.into()
}

fn new_loop() -> Sp<dyn IEventLoop> {
    <dyn IEventLoop>::create().expect("event loop")
}

#[test]
fn event_loop_fd_dispatch_and_ownership() {
    let mut loop_ = new_loop();

    let pipe = make_pipe();
    let read_fd = pipe.read.get();
    let calls = Rc::new(Cell::new(0));

    let c = calls.clone();
    let source = loop_
        .add_fd(
            pipe.read,
            readable_mask(),
            Rc::new(move |_, events| {
                assert!((events & EventMask::Readable).is_set());
                assert_eq!(read_byte(read_fd), 1);
                c.set(c.get() + 1);
            }),
        )
        .expect("source");

    assert_eq!(write_bytes(pipe.write.get(), b"ab"), 2);
    assert!(readable(loop_.fd()));
    assert!(loop_.dispatch().is_ok());
    assert_eq!(calls.get(), 2);

    source.remove();
    assert!(!source.fd().is_valid());
    // SAFETY: fcntl on a (now closed) descriptor only reports EBADF.
    assert_eq!(unsafe { libc::fcntl(read_fd, libc::F_GETFD) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EBADF)
    );
    assert!(source.set_mask(readable_mask()).is_err());

    loop_.reset();
}

#[test]
fn event_loop_dynamic_sources_and_masks() {
    let loop_ = new_loop();

    let first_pipe = make_pipe();
    let second_pipe = make_pipe();
    let first_fd = first_pipe.read.get();
    let second_fd = second_pipe.read.get();
    let calls = Rc::new(Cell::new(0));
    let second_source: Rc<RefCell<Option<Sp<dyn IFdSource>>>> = Rc::new(RefCell::new(None));
    let second_read = Rc::new(RefCell::new(Some(second_pipe.read)));

    assert_eq!(write_bytes(second_pipe.write.get(), b"x"), 1);

    let weak_loop = loop_.downgrade();
    let (c, ss, sr) = (calls.clone(), second_source.clone(), second_read.clone());
    let first_source = loop_.add_fd(
        first_pipe.read,
        readable_mask(),
        Rc::new(move |this, _| {
            assert_eq!(read_byte(first_fd), 1);
            c.set(c.get() + 1);
            this.remove();

            let c2 = c.clone();
            let read_end = sr.borrow_mut().take().expect("second read end");
            let added = weak_loop.pin().add_fd(
                read_end,
                readable_mask(),
                Rc::new(move |second, _| {
                    assert_eq!(read_byte(second_fd), 1);
                    c2.set(c2.get() + 1);
                    second.remove();
                }),
            );
            let added = added.expect("added source");
            *ss.borrow_mut() = Some(added);
        }),
    );
    assert!(first_source.is_ok());

    assert_eq!(write_bytes(first_pipe.write.get(), b"x"), 1);
    assert!(loop_.dispatch().is_ok());
    assert_eq!(calls.get(), 2);

    let [socket, _peer] = make_socket_pair();
    let writable_calls = Rc::new(Cell::new(0));

    let wc = writable_calls.clone();
    let writable = loop_
        .add_fd(
            socket,
            EventMask::Writable.into(),
            Rc::new(move |source, events| {
                assert!((events & EventMask::Writable).is_set());
                wc.set(wc.get() + 1);
                assert!(source.set_mask(EventMask::Empty.into()).is_ok());
            }),
        )
        .expect("writable source");
    assert!(loop_.dispatch().is_ok());
    assert_eq!(writable_calls.get(), 1);
    assert!(writable.set_mask(EventMask::Writable.into()).is_ok());
    assert!(loop_.dispatch().is_ok());
    assert_eq!(writable_calls.get(), 2);
    assert!(writable.set_mask(EventMask::Error.into()).is_err());
}

#[test]
fn event_loop_mutable_callbacks_and_hangup() {
    let loop_ = new_loop();

    let pipe = make_pipe();
    let read_fd = pipe.read.get();
    let states: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));
    let state = Cell::new(0);
    let s = states.clone();
    let source = loop_.add_fd(
        pipe.read,
        readable_mask(),
        Rc::new(move |_, _| {
            assert_eq!(read_byte(read_fd), 1);
            state.set(state.get() + 1);
            s.borrow_mut().push(state.get());
        }),
    );
    assert!(source.is_ok());

    assert_eq!(write_bytes(pipe.write.get(), b"ab"), 2);
    assert!(loop_.dispatch().is_ok());
    assert_eq!(*states.borrow(), vec![1, 2]);

    let [socket, peer] = make_socket_pair();
    let hung_up = Rc::new(Cell::new(false));
    let h = hung_up.clone();
    let hangup_source = loop_.add_fd(
        socket,
        readable_mask(),
        Rc::new(move |this, events| {
            h.set((events & EventMask::Hup).is_set());
            this.remove();
        }),
    );
    assert!(hangup_source.is_ok());
    // SAFETY: shutdown on an open socket.
    assert_eq!(unsafe { libc::shutdown(peer.get(), libc::SHUT_WR) }, 0);
    assert!(loop_.dispatch().is_ok());
    assert!(hung_up.get());
}

#[test]
fn event_loop_timers_and_idle_snapshots() {
    let loop_ = new_loop();

    let timer_calls = Rc::new(Cell::new(0));
    let tc = timer_calls.clone();
    let timer = loop_.add_timer(
        Some(Duration::ZERO),
        Rc::new(move |this| {
            tc.set(tc.get() + 1);
            if tc.get() == 1 {
                this.update_timeout(Some(Duration::from_secs(3600)));
            }
        }),
    );

    assert!(readable(loop_.fd()));
    assert!(loop_.dispatch().is_ok());
    assert_eq!(timer_calls.get(), 1);
    timer.update_timeout(Some(Duration::ZERO));
    assert!(readable(loop_.fd()));
    assert!(loop_.dispatch().is_ok());
    assert_eq!(timer_calls.get(), 2);

    let dropped_calls = Rc::new(Cell::new(0));
    let dc = dropped_calls.clone();
    let dropped = loop_.add_timer(
        Some(Duration::ZERO),
        Rc::new(move |_: &dyn ITimer| dc.set(dc.get() + 1)),
    );
    drop(dropped);
    assert!(loop_.dispatch().is_ok());
    assert_eq!(dropped_calls.get(), 0);

    let idle_calls = Rc::new(Cell::new(0));
    let ic = idle_calls.clone();
    let weak_loop = loop_.downgrade();
    loop_.add_idle(Box::new(move || {
        ic.set(ic.get() + 1);
        let ic2 = ic.clone();
        weak_loop
            .pin()
            .add_idle(Box::new(move || ic2.set(ic2.get() + 1)));
    }));

    assert!(loop_.dispatch().is_ok());
    assert_eq!(idle_calls.get(), 1);
    assert!(readable(loop_.fd()));
    assert!(loop_.dispatch().is_ok());
    assert_eq!(idle_calls.get(), 2);
}

#[test]
fn event_loop_ordering_and_post_dispatch_hooks() {
    let loop_ = new_loop();

    let order = Rc::new(RefCell::new(String::new()));
    let pipe = make_pipe();
    let read_fd = pipe.read.get();
    let (o, weak_loop) = (order.clone(), loop_.downgrade());
    let source = loop_.add_fd(
        pipe.read,
        readable_mask(),
        Rc::new(move |this, _| {
            assert_eq!(read_byte(read_fd), 1);
            o.borrow_mut().push('f');
            let o2 = o.clone();
            weak_loop
                .pin()
                .add_idle(Box::new(move || o2.borrow_mut().push('i')));
            this.remove();
        }),
    );
    assert!(source.is_ok());

    let o = order.clone();
    let hook = loop_.add_post_dispatch(Rc::new(move || o.borrow_mut().push('p')));

    assert_eq!(write_bytes(pipe.write.get(), b"x"), 1);
    assert!(loop_.dispatch().is_ok());
    assert_eq!(*order.borrow(), "fip");

    drop(hook);
    let o = order.clone();
    loop_.add_idle(Box::new(move || o.borrow_mut().push('x')));
    assert!(loop_.dispatch().is_ok());
    assert_eq!(*order.borrow(), "fipx");
}

#[test]
fn event_loop_executor_and_detached_handles() {
    let mut loop_ = new_loop();
    let executor = loop_.executor();

    let calls = Arc::new(AtomicI32::new(0));
    let (ex, c) = (executor.clone(), calls.clone());
    let worker = std::thread::spawn(move || {
        ex.post(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
    });
    worker.join().unwrap();

    assert!(readable(loop_.fd()));
    assert!(loop_.dispatch().is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let pipe = make_pipe();
    let source = loop_
        .add_fd(pipe.read, readable_mask(), Rc::new(|_, _| {}))
        .expect("source");
    let timer = loop_.add_timer(Some(Duration::from_secs(1)), Rc::new(|_: &dyn ITimer| {}));

    loop_.reset();
    assert!(!source.fd().is_valid());
    assert!(source.set_mask(readable_mask()).is_err());
    source.remove();
    timer.update_timeout(Some(Duration::from_millis(1)));
    drop(timer);

    let (ex, c) = (executor.clone(), calls.clone());
    let late_worker = std::thread::spawn(move || {
        ex.post(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
    });
    late_worker.join().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn event_loop_callback_can_release_last_loop_reference() {
    let loop_ = Rc::new(Mut::new(new_loop()));
    let raw_loop = loop_.downgrade();
    let called = Rc::new(Cell::new(false));

    let (c, l) = (called.clone(), loop_.clone());
    loop_.pin().add_idle(Box::new(move || {
        c.set(true);
        l.reset();
    }));

    assert!(raw_loop.pin().dispatch().is_ok());
    assert!(called.get());
    assert!(!loop_.valid());
}

#[test]
fn event_loop_callback_exceptions_restore_dispatch_state() {
    let loop_ = new_loop();

    let deferred_called = Rc::new(Cell::new(false));
    let (d, weak_loop) = (deferred_called.clone(), loop_.downgrade());
    loop_.add_idle(Box::new(move || {
        let d = d.clone();
        weak_loop.pin().add_idle(Box::new(move || d.set(true)));
        panic!("callback failure");
    }));

    let result = catch_unwind(AssertUnwindSafe(|| {
        let result = loop_.dispatch();
        let _ = result;
    }));
    assert!(result.is_err());
    assert!(readable(loop_.fd()));
    assert!(loop_.dispatch().is_ok());
    assert!(deferred_called.get());
}

/// A weak loop pointer that is moved to another thread but only ever used
/// by a closure that runs on the loop thread.
struct LoopThreadOnly(Wp<dyn IEventLoop>);

// SAFETY: the wrapped pointer is moved, never cloned or dropped, on the worker
// thread, and is used and dropped on the loop thread (see the file header).
unsafe impl Send for LoopThreadOnly {}

impl LoopThreadOnly {
    fn stop(self) {
        self.0.pin().stop();
    }
}

#[test]
fn event_loop_enter_loop_can_stop_through_executor() {
    let loop_ = new_loop();
    let executor = loop_.executor();
    let raw_loop = LoopThreadOnly(loop_.downgrade());

    let worker = std::thread::spawn(move || {
        executor.post(Box::new(move || raw_loop.stop()));
    });
    assert!(loop_.enter_loop().is_ok());
    worker.join().unwrap();
}

#[test]
fn event_loop_rejects_invalid_arguments() {
    let loop_ = new_loop();

    assert!(
        loop_
            .add_fd(FileDescriptor::new(), readable_mask(), Rc::new(|_, _| {}))
            .is_err()
    );

    let pipe = make_pipe();
    let hup: FdEventMask = EventMask::Hup.into();
    assert!(loop_.add_fd(pipe.read, hup, Rc::new(|_, _| {})).is_err());

    let hook: Sp<dyn hyperwm_utils::event_loop::IPostDispatchHook> =
        loop_.add_post_dispatch(Rc::new(|| {}));
    assert!(hook.valid());
}
